//! The editor's state. The project itself lives in the shared [`App`]; the GUI keeps a snapshot
//! of it (document, gallery, rendered picture) plus view state (tool, selection, zoom, the
//! drawing being dragged). Every change goes through `App::call` on a worker thread, one at a
//! time and in order, so the window never waits for models or rendering.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use football_notes_api::{App, Shared};
use football_notes_core::annotation::Annotation;
use football_notes_core::command::merge_patch;
use football_notes_core::document::Document;
use football_notes_render::Fonts;
use football_notes_render::prim::{Group, Prim};
use image::RgbaImage;
use rune::{Pixels, TextEdit};
use serde_json::{Value, json};

use crate::edit::{self, Handle, Px, Tool};

pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// What the worker saw after a batch of commands.
pub struct Snapshot {
    pub doc: Document,
    pub info: Value,
    pub gallery: Option<Value>,
    pub entry: Option<String>,
    pub image: Option<RgbaImage>,
    pub groups: Vec<Group>,
    pub revision: u64,
}

/// Runs after a command finishes, on the UI thread, with the command's JSON result.
pub type After = Box<dyn FnOnce(&mut Gui, &Value) + Send>;

pub enum Job {
    Call { name: String, args: Value, after: Option<After>, quiet: bool },
    /// Take a new snapshot (another client changed the project).
    Refresh,
    Thumbnails { width: u32 },

}

pub enum Done {
    Call { name: String, result: Result<Value, String>, after: Option<After>, quiet: bool },
    Snapshot(Box<Snapshot>),
    Thumbnails(Vec<(String, RgbaImage)>),
    /// From the video thread: frame index, width, height and RGBA bytes.
    VideoFrame { seq: u64, frame: Result<(u64, u32, u32, crate::scrub::Frame), String>, starts: u32 },
    /// From a clip thread (finding a shot, making a clip, exporting one).
    Clip(crate::clip_view::Event),
    /// From the thread downloading the AI models.
    Models(crate::models_view::Event),
}

/// The worker thread (or, in tests, the same thread).
pub struct Worker {
    tx: Option<Sender<Job>>,
    inbox: Arc<Mutex<Vec<Done>>>,
    app: Shared,
    pub waker: Arc<Mutex<Option<Waker>>>,
    /// Revision the last snapshot showed; external changes beyond it trigger a refresh.
    pub seen: Arc<AtomicU64>,
}

impl Worker {
    /// `threaded: false` runs every job immediately (headless tests).
    pub fn new(app: Shared, threaded: bool) -> Worker {
        let inbox = Arc::new(Mutex::new(Vec::new()));
        let waker: Arc<Mutex<Option<Waker>>> = Arc::new(Mutex::new(None));
        let seen = Arc::new(AtomicU64::new(0));
        let tx = threaded.then(|| {
            let (tx, rx) = channel();
            let (app, inbox, waker, seen) = (app.clone(), inbox.clone(), waker.clone(), seen.clone());
            std::thread::Builder::new().name("football-notes worker".into()).spawn(move || run(rx, app, inbox, waker, seen)).expect("worker thread");
            tx
        });
        Worker { tx, inbox, app, waker, seen }
    }

    pub fn submit(&self, job: Job) {
        match &self.tx {
            Some(tx) => {
                let _ = tx.send(job);
            }
            None => {
                let mut app = self.app.lock().unwrap_or_else(|e| e.into_inner());
                let mut out = Vec::new();
                let wants = process(&mut app, job, &mut out);
                if wants {
                    out.push(Done::Snapshot(Box::new(snapshot(&mut app))));
                }
                self.inbox.lock().unwrap().extend(out);
            }
        }
    }

    pub fn take(&self) -> Vec<Done> {
        std::mem::take(&mut *self.inbox.lock().unwrap())
    }

    pub fn threaded(&self) -> bool {
        self.tx.is_some()
    }

    /// Where other threads (the video thread) deliver results.
    pub fn sink(&self) -> crate::scrub::Sink {
        crate::scrub::Sink { inbox: self.inbox.clone(), waker: self.waker.clone() }
    }
}

fn run(rx: Receiver<Job>, app: Shared, inbox: Arc<Mutex<Vec<Done>>>, waker: Arc<Mutex<Option<Waker>>>, seen: Arc<AtomicU64>) {
    while let Ok(first) = rx.recv() {
        // Take everything queued, so a burst of edits renders once.
        let mut jobs = vec![first];
        jobs.extend(rx.try_iter());
        let mut out = Vec::new();
        let mut wants = false;
        {
            let mut app = app.lock().unwrap_or_else(|e| e.into_inner());
            for job in jobs {
                let refresh = matches!(job, Job::Refresh);
                if refresh && app.revision() == seen.load(Ordering::SeqCst) {
                    continue; // nothing new since the last snapshot
                }
                wants |= process(&mut app, job, &mut out);
            }
            if wants {
                let s = snapshot(&mut app);
                seen.store(s.revision, Ordering::SeqCst);
                out.push(Done::Snapshot(Box::new(s)));
            }
        }
        if !out.is_empty() {
            inbox.lock().unwrap().extend(out);
            if let Some(w) = waker.lock().unwrap().as_ref() {
                w();
            }
        }
    }
}

/// Runs one job; true when a snapshot should follow.
fn process(app: &mut App, job: Job, out: &mut Vec<Done>) -> bool {
    match job {
        Job::Call { name, args, after, quiet } => {
            let result = app.call(&name, args, false).map(|o| o.value).map_err(|e| e.message);
            out.push(Done::Call { name, result, after, quiet });
            true
        }
        Job::Refresh => true,
        Job::Thumbnails { width } => {
            out.push(Done::Thumbnails(app.entry_thumbnails(width).unwrap_or_default()));
            false
        }
    }
}

fn snapshot(app: &mut App) -> Snapshot {
    let info = app.call("project_info", Value::Null, false).map(|o| o.value).unwrap_or_default();
    let gallery = app.call("gallery_info", Value::Null, false).ok().map(|o| o.value);
    let doc = app.doc().clone();
    let image = if doc.media.is_some() { app.render_image().ok() } else { None };
    let groups = if image.is_some() { app.flattened().unwrap_or_default() } else { Vec::new() };
    Snapshot { entry: app.open_entry_id(), doc, info, gallery, image, groups, revision: app.revision() }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Editor,
    Gallery,
}

/// A pointer gesture in progress in the viewport.
#[derive(Clone, Debug)]
pub enum Gesture {
    /// Making a new drawing: frame pixels so far.
    Draw { tool: Tool, points: Vec<Px> },
    /// Dragging one handle of the selected drawing.
    Handle { original: Annotation, handle: Handle, current: Annotation },
    /// Dragging the selected drawing as a whole.
    Move { original: Annotation, from: Px, current: Annotation },
    /// Dragging several selected drawings together.
    MoveMany { originals: Vec<Annotation>, from: Px, current: Vec<Annotation> },
    /// Panning the view (viewport points).
    Pan { start: [f32; 2], pan: [f32; 2] },
    /// Select tool: a selection box from `from` to `at` (frame pixels); Shift adds to the
    /// selection.
    Box { from: Px, at: Px, add: bool },
    /// Camera tool: dragging a keypoint, a detected line end, a pin or a pitch marking.
    Camera { grab: crate::camera_view::Grab, from: Px, at: Px, moved: bool },
}

/// The paste-a-line-up dialog: the text, read live into players.
pub struct PasteDialog {
    pub text: TextEdit,
}

/// The name dialog the label tool opens on a player.
/// Where a font typed into the label inspector comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CustomFont {
    /// Downloaded from Google Fonts on Enter.
    Google,
    /// Already on this computer.
    Installed,
}

pub struct NameDialog {
    pub target: Px,
    pub player: Option<String>,
    pub text: TextEdit,
    /// Editing this label's text instead of placing a new one.
    pub edit: Option<String>,
    /// Text painted on the grass (the Pitch text tool) rather than a name label.
    pub grass: bool,
}

pub struct Video {
    pub path: PathBuf,
    pub duration: f64,
    /// Frames per second; frame steps and the fine timeline move by one frame.
    pub fps: f64,
    /// The current moment: the frame asked for, and its time.
    pub index: u64,
    pub time: f64,
    pub frame: Pixels,
    pub has_frame: bool,
    /// Index of the frame on screen (it lags `index` while frames decode).
    pub shown_index: u64,
    /// Last request sent to the video thread, and the newest answer shown.
    pub seq: u64,
    pub shown: u64,
    /// ffmpeg processes started so far (each is a ~200 ms jump; steps reuse one).
    pub starts: u32,
    pub scrub: crate::scrub::Scrub,
    /// Start of the fine timeline's window, in seconds.
    pub window: f64,
    /// The "go to" box.
    pub goto: TextEdit,
    /// Moments already taken from this video (added to the gallery), in seconds.
    pub taken: Vec<f64>,
    /// Hide the side panels so the frame gets the whole window.
    pub theatre: bool,
    /// Set aside while drawing on a gallery picture: still open (and quick to come back to), but
    /// the editor shows the picture.
    pub parked: bool,
}

impl Video {
    pub fn new(path: PathBuf, probe: football_notes_media::Probe, sink: crate::scrub::Sink, threaded: bool) -> Video {
        let scrub = crate::scrub::Scrub::new(path.clone(), probe, sink, threaded);
        Video {
            path,
            duration: scrub.frames as f64 / probe.fps,
            fps: probe.fps,
            index: 0,
            time: 0.0,
            frame: Pixels::new(),
            has_frame: false,
            shown_index: 0,
            seq: 0,
            shown: 0,
            starts: 0,
            scrub,
            window: 0.0,
            goto: TextEdit::new(""),
            taken: Vec::new(),
            theatre: false,
            parked: false,
        }
    }
}

pub struct Gui {
    pub worker: Worker,
    pub app: Shared,

    // Snapshot of the app.
    pub doc: Document,
    pub info: Value,
    pub gallery: Option<Value>,
    pub entry: Option<String>,
    pub groups: Vec<Group>,
    pub picture: Pixels,
    pub picture_size: (u32, u32),
    pub revision: u64,
    pub thumbs: HashMap<String, Pixels>,

    // View.
    pub mode: Mode,
    pub tool: Tool,
    pub selected: Option<String>,
    /// `drain` is applying results (commands started meanwhile wait for its next round).
    draining: bool,
    /// Several drawings selected together (a selection box, Shift-click); `selected` is then
    /// empty. Delete, copy, hide and joining links work on all of them.
    pub multi: Vec<String>,
    /// The shape the Zone tool draws (Z remembers it).
    pub zone_shape: crate::edit::ZoneShape,
    pub selected_player: Option<String>,
    pub gesture: Option<Gesture>,
    /// The drawing being made or dragged, flattened to frame pixels.
    pub preview: Vec<Prim>,
    /// Points of a multi-click drawing plus the pointer.
    pub hover: Option<Px>,
    pub zoom: f32,
    pub pan: [f32; 2],
    /// The view stays put: no panning by dragging and no wheel zoom (the zoom buttons still work).
    pub view_locked: bool,
    /// Camera tool: the hand fix picked by a click (Delete removes it).
    pub camera_selected: Option<crate::camera_view::Grab>,
    pub viewport: [f32; 2],
    pub busy: Vec<String>,
    pub status: String,
    pub error: Option<String>,
    pub name_dialog: Option<NameDialog>,
    pub label_text: TextEdit,
    pub caption: TextEdit,
    pub alt: TextEdit,
    pub caption_for: Option<String>,
    pub selected_entry: Option<String>,
    pub video: Option<Video>,
    pub fonts: Option<Fonts>,
    pub paste: Option<PasteDialog>,
    /// Match data goes to the whole gallery (when one is open), not just this frame.
    pub match_for_gallery: bool,
    pub roster_search: TextEdit,
    pub template: TextEdit,
    template_seen: String,
    pub font_family: TextEdit,
    /// The preview shows where a click would put a ring (the Ring tool over a player).
    pub ghost: bool,
    /// Drawings copied with Ctrl+C or the right-click menu.
    pub clipboard: Vec<football_notes_core::annotation::Annotation>,
    /// The look new drawings of each kind start with: the last one changed.
    pub remembered: crate::styles::Remembered,
    /// How far the ↺ / ↻ buttons turn a vision cone or text on the grass, degrees.
    pub turn_step: f64,
    /// A style taken with Copy style.
    pub copied_style: Option<crate::styles::Copied>,
    /// The number fields beside the inspector's sliders, by key.
    pub numbers: HashMap<&'static str, rune_kit::NumberFieldState>,
    /// The "?" panel of features and shortcuts is open.
    pub help_open: bool,
    /// The player whose line-up list is open again after they were named ("Change…").
    pub roster_open: Option<String>,
    /// The player under the pointer, in the picture or the players list: their box and tag show.
    pub hover_player: Option<String>,
    /// `hover_player` came from the players list (leaving a row clears only its own hover).
    pub hover_from_list: bool,
    /// Every player shows their id tag (I, or "IDs" in the view bar), to pick one directly.
    pub show_ids: bool,
    /// The label inspector shows a field for a font name typed in.
    pub font_custom: Option<CustomFont>,
    /// A clip playing.
    pub clip_play: Option<crate::clip_view::Playing>,
    /// A `clip_frame` call is on its way, and the frame to show once it is done.
    pub clip_pending: bool,
    pub clip_want: Option<usize>,
    /// The video view: the clip being chosen.
    pub clip_pick: Option<crate::clip_view::Pick>,
    /// Making or exporting a clip, in the background.
    pub clip_job: Option<crate::clip_view::Job>,
    /// In a clip: how the selected player's tracking could be fixed (track_candidates).
    pub clip_candidates: Option<crate::clip_view::Candidates>,
    /// The AI models: whether they are in place, and downloading them.
    pub models: crate::models_view::Models,
}

impl Gui {
    pub fn new(app: Shared, threaded: bool) -> Gui {
        let worker = Worker::new(app.clone(), threaded);
        let models = crate::models_view::Models::new(app.lock().unwrap_or_else(|e| e.into_inner()).config.models.clone());
        let mut g = Gui {
            worker,
            app,
            doc: Document::default(),
            info: Value::Null,
            gallery: None,
            entry: None,
            groups: Vec::new(),
            picture: Pixels::new(),
            picture_size: (0, 0),
            revision: 0,
            thumbs: HashMap::new(),
            mode: Mode::Editor,
            tool: Tool::Select,
            selected: None,
            draining: false,
            multi: Vec::new(),
            zone_shape: crate::edit::ZoneShape::Corners,
            selected_player: None,
            gesture: None,
            preview: Vec::new(),
            hover: None,
            zoom: 1.0,
            pan: [0.0, 0.0],
            view_locked: false,
            camera_selected: None,
            viewport: [960.0, 540.0],
            busy: Vec::new(),
            status: String::new(),
            error: None,
            name_dialog: None,
            label_text: TextEdit::new(""),
            caption: TextEdit::new(""),
            alt: TextEdit::new(""),
            caption_for: None,
            selected_entry: None,
            video: None,
            fonts: None,
            paste: None,
            match_for_gallery: true,
            roster_search: TextEdit::new(""),
            template: TextEdit::new(""),
            template_seen: String::new(),
            font_family: TextEdit::new(""),
            font_custom: None,
            ghost: false,
            clipboard: Vec::new(),
            remembered: Default::default(),
            copied_style: None,
            turn_step: 15.0,
            numbers: crate::panels::NUMBER_FIELDS.iter().map(|k| (*k, rune_kit::NumberFieldState::new(None))).collect(),
            help_open: false,
            roster_open: None,
            hover_player: None,
            show_ids: false,
            hover_from_list: false,
            clip_play: None,
            clip_pending: false,
            clip_want: None,
            clip_pick: None,
            clip_job: None,
            clip_candidates: None,
            models,
        };
        g.worker.submit(Job::Refresh);
        g.drain();
        g
    }

    /// Runs a command on the worker. `after` runs with its result once it succeeds.
    pub fn exec(&mut self, name: &str, mut args: Value, after: Option<After>) {
        if matches!(name, "calibrate" | "detect_players") && crate::models_view::ask_if_missing(self) {
            return;
        }
        match name {
            "add_annotation" => crate::styles::apply(self, &mut args),
            "label_player" => crate::styles::apply_label(self, &mut args),
            _ => crate::styles::on_update(self, name, &args),
        }
        self.busy.push(name.to_string());
        self.worker.submit(Job::Call { name: name.into(), args, after, quiet: false });
        if !self.worker.threaded() {
            self.drain();
        }
    }

    /// Like `exec`, without a busy marker or status line (small edits).
    /// [`exec_quiet`](Gui::exec_quiet), with something to do with the result.
    pub fn exec_quiet_then(&mut self, name: &str, args: Value, after: After) {
        crate::styles::on_update(self, name, &args);
        self.worker.submit(Job::Call { name: name.into(), args, after: Some(after), quiet: true });
        if !self.worker.threaded() {
            self.drain();
        }
    }

    pub fn exec_quiet(&mut self, name: &str, args: Value) {
        crate::styles::on_update(self, name, &args);
        self.worker.submit(Job::Call { name: name.into(), args, after: None, quiet: true });
        if !self.worker.threaded() {
            self.drain();
        }
    }

    pub fn request_thumbnails(&mut self) {
        if self.gallery.is_some() {
            self.worker.submit(Job::Thumbnails { width: 360 });
            if !self.worker.threaded() {
                self.drain();
            }
        }
    }

    /// Applies finished work in the order it finished; true when anything changed. A command
    /// started from an `After` is applied after the rest of the batch that ran it (without a
    /// worker thread it finishes at once: applying it inside the batch would let the batch's
    /// older snapshot overwrite it).
    pub fn drain(&mut self) -> bool {
        if self.draining {
            return false;
        }
        self.draining = true;
        let mut any = false;
        loop {
            let done = self.worker.take();
            if done.is_empty() {
                break;
            }
            any = true;
            self.apply_done(done);
        }
        self.draining = false;
        any
    }

    fn apply_done(&mut self, done: Vec<Done>) {
        for d in done {
            match d {
                Done::Call { name, result, after, quiet } => {
                    if let Some(i) = self.busy.iter().position(|b| *b == name) {
                        self.busy.remove(i);
                    }
                    if name == "clip_frame" {
                        crate::clip_view::frame_done(self);
                    }
                    match result {
                        Ok(v) => {
                            self.error = None;
                            if !quiet {
                                self.status = describe(&name, &v);
                            }
                            if let Some(f) = after {
                                f(self, &v);
                            }
                        }
                        Err(e) => self.error = Some(format!("{}: {e}", name.replace('_', " "))),
                    }
                }
                Done::Snapshot(s) => self.apply(*s),
                Done::Thumbnails(list) => {
                    self.thumbs.clear();
                    for (id, img) in list {
                        let p = Pixels::new();
                        p.set(img.width(), img.height(), img.into_raw());
                        self.thumbs.insert(id, p);
                    }
                }
                Done::VideoFrame { seq, frame, starts } => {
                    // Newer than what's on screen: while dragging, frames keep arriving for
                    // moments the slider has already passed, and each is still better than none.
                    if let Some(v) = &mut self.video
                        && seq > v.shown
                    {
                        v.starts = starts;
                        match frame {
                            Ok((index, w, h, bytes)) => {
                                v.frame.set(w, h, bytes.as_ref().clone());
                                v.has_frame = true;
                                v.shown = seq;
                                v.shown_index = index;
                            }
                            Err(e) => self.error = Some(e),
                        }
                    }
                }
                Done::Clip(e) => crate::clip_view::on_event(self, e),
                Done::Models(e) => crate::models_view::on_event(self, e),
            }
        }
    }

    fn apply(&mut self, s: Snapshot) {
        let entry_changed = s.entry != self.entry || s.info.get("project") != self.info.get("project");
        let had_gallery = self.gallery.is_some();
        self.doc = s.doc;
        self.info = s.info;
        self.gallery = s.gallery;
        self.entry = s.entry;
        self.groups = s.groups;
        self.revision = s.revision;
        if let Some(img) = s.image {
            let size = img.dimensions();
            if size != self.picture_size {
                self.zoom = 1.0;
                self.pan = [0.0, 0.0];
            }
            self.picture_size = size;
            // The open entry's thumbnail follows its picture.
            if let Some(id) = &self.entry {
                let h = (size.1 as f64 * 360.0 / size.0.max(1) as f64).round().max(1.0) as u32;
                let small = image::imageops::resize(&img, 360, h, image::imageops::FilterType::Triangle);
                let p = self.thumbs.entry(id.clone()).or_default();
                p.set(small.width(), small.height(), small.into_raw());
            }
            self.picture.set(size.0, size.1, img.into_raw());
        } else if self.doc.media.is_none() {
            self.picture_size = (0, 0);
        }
        if self.selected.as_ref().is_some_and(|id| self.doc.annotation(id).is_none()) {
            self.selected = None;
        }
        if entry_changed {
            self.selected = None;
            self.selected_player = None;
            self.gesture = None;
        }
        self.sync_label_text();
        if self.gallery.is_some() && !had_gallery {
            self.request_thumbnails();
        }
        if self.gallery.is_none() {
            self.thumbs.clear();
            self.selected_entry = None;
        }
        // The drawing being dragged is now in the picture.
        if self.gesture.is_none() {
            self.preview.clear();
        }
    }

    /// Every selected drawing's id: the several selected together, or the one.
    pub fn selection(&self) -> Vec<String> {
        if self.multi.is_empty() { self.selected.iter().cloned().collect() } else { self.multi.clone() }
    }

    pub fn selected_annotation(&self) -> Option<&Annotation> {
        self.selected.as_ref().and_then(|id| self.doc.annotation(id))
    }

    /// Keeps the pan inside what the picture allows at this zoom.
    pub fn clamp_pan(&mut self) {
        let lim = pan_limit(self, ViewMap::fit(self) * self.zoom);
        self.pan = [self.pan[0].clamp(-lim[0], lim[0]), self.pan[1].clamp(-lim[1], lim[1])];
    }

    /// Zooms by `factor` keeping the frame point under viewport point `at` (default: the centre)
    /// where it is.
    pub fn zoom_by(&mut self, factor: f32, at: Option<[f32; 2]>) {
        self.zoom_to(self.zoom * factor, at);
    }

    /// The lowest zoom: fit, or actual pixels when the picture is smaller than the view.
    pub fn zoom_min(&self) -> f32 {
        (1.0 / ViewMap::fit(self)).min(ZOOM_MIN)
    }

    pub fn zoom_to(&mut self, zoom: f32, at: Option<[f32; 2]>) {
        let at = at.unwrap_or([self.viewport[0] / 2.0, self.viewport[1] / 2.0]);
        self.clamp_pan();
        let before = ViewMap::new(self).to_frame(at);
        self.zoom = zoom.clamp(self.zoom_min(), ZOOM_MAX);
        let after = ViewMap::new(self).to_view(before);
        self.pan[0] += at[0] - after[0];
        self.pan[1] += at[1] - after[1];
        self.clamp_pan();
    }

    /// The whole picture in view.
    pub fn fit_view(&mut self) {
        self.zoom = 1.0;
        self.pan = [0.0, 0.0];
    }

    /// One frame pixel to one screen point.
    pub fn actual_pixels(&mut self) {
        let z = 1.0 / ViewMap::fit(self);
        self.zoom_to(z, None);
    }

    pub fn select(&mut self, id: Option<String>) {
        self.selected = id;
        self.multi.clear();
        self.sync_label_text();
    }

    /// Keeps the inspector's label text field in step with the selected label.
    pub fn sync_label_text(&mut self) {
        if let Some(a) = self.selected_annotation()
            && let football_notes_core::annotation::Shape::Label(l) = &a.shape
        {
            let family = a.style.font.family.clone();
            if self.label_text.text != l.text {
                self.label_text = TextEdit::new(l.text.clone());
            }
            if self.font_family.text != family {
                self.font_family = TextEdit::new(family);
            }
        }
        // The template field follows the template in force when that changes (not while typing).
        let template = crate::match_view::template_in_force(self);
        if template != self.template_seen {
            self.template = TextEdit::new(template.clone());
            self.template_seen = template;
        }
    }

    /// Changes the selected drawing: shown at once, sent when `send`.
    pub fn patch_selected(&mut self, patch: Value, send: bool) {
        let Some(id) = self.selected.clone() else { return };
        if let Some(i) = self.doc.annotations.iter().position(|a| a.id == id) {
            let mut v = serde_json::to_value(&self.doc.annotations[i]).unwrap_or_default();
            merge_patch(&mut v, &patch);
            if let Ok(a) = serde_json::from_value(v) {
                self.doc.annotations[i] = a;
            }
        }
        if send {
            self.exec_quiet("update_annotation", json!({"id": id, "patch": patch}));
        }
    }


    /// The drawing `a` flattened to frame pixels (for previews).
    pub fn flatten(&mut self, a: &Annotation) -> Vec<Prim> {
        let size = self.picture_size;
        let cam = football_notes_render::flatten::camera_for(&self.doc, size);
        let fonts = self.fonts.get_or_insert_with(football_notes_api::fonts::load);
        // A Google Font the app downloaded (the worker does that when it draws) is in the cache.
        let family = &a.style.font.family;
        if matches!(a.shape, football_notes_core::annotation::Shape::Label(_)) && !family.is_empty() && !fonts.has_family(family) {
            football_notes_api::fonts::load_cached(fonts, family);
        }
        football_notes_render::flatten::flatten(a, cam.as_ref(), size, fonts).unwrap_or_default()
    }

    /// A new drawing as `build` makes it, with the house style, for previewing.
    pub fn draft(&self, args: &Value) -> Option<Annotation> {
        // As `exec` sends it: the remembered look of its kind, under what the tool gave.
        let mut args = args.clone();
        crate::styles::apply(self, &mut args);
        let mut v = args.get("annotation")?.clone();
        let kind = v.get("type").and_then(Value::as_str).unwrap_or_default().to_string();
        if let Some(styles) = self.gallery.as_ref().and_then(|g| g.pointer("/house/styles")) {
            let mut style = json!({});
            for k in ["all", kind.as_str()] {
                if let Some(p) = styles.get(k) {
                    merge_patch(&mut style, p);
                }
            }
            if let Some(given) = v.get("style") {
                merge_patch(&mut style, given);
            }
            v["style"] = style;
        }
        serde_json::from_value(v).ok()
    }

    pub fn has_picture(&self) -> bool {
        self.picture_size.0 > 0
    }

    pub fn calibrated(&self) -> bool {
        self.doc.calibration.is_some()
    }

    pub fn unsaved(&self) -> bool {
        self.info.get("unsaved_changes").and_then(Value::as_bool).unwrap_or(false)
            || self.gallery.as_ref().and_then(|g| g.get("unsaved_changes")).and_then(Value::as_bool).unwrap_or(false)
    }

    pub fn entries(&self) -> Vec<Value> {
        self.gallery.as_ref().and_then(|g| g.get("entries")).and_then(Value::as_array).cloned().unwrap_or_default()
    }

    /// The video picker is what the editor shows (a video is open and not set aside).
    pub fn video_shown(&self) -> bool {
        self.mode == Mode::Editor && self.video.as_ref().is_some_and(|v| !v.parked)
    }

    /// Opens a gallery picture for drawing: the editor shows it, and an open video steps aside
    /// ("Back to video" brings it back where it was).
    pub fn draw_entry(&mut self, id: &str) {
        self.mode = Mode::Editor;
        if let Some(v) = &mut self.video {
            v.parked = true;
        }
        if self.entry.as_deref() != Some(id) {
            self.exec("open_entry", json!({"id": id}), None);
        }
    }

    /// Shows the open video again, at the moment it was left.
    pub fn back_to_video(&mut self) {
        self.mode = Mode::Editor;
        self.cancel();
        if let Some(v) = &mut self.video {
            v.parked = false;
        }
    }

    /// Opens the entry `step` places after the open one (filmstrip, Page Up/Down).
    pub fn step_entry(&mut self, step: i64) {
        let entries = self.entries();
        if entries.is_empty() {
            return;
        }
        let at = self.entry.as_ref().and_then(|id| entries.iter().position(|e| e["id"] == json!(id)));
        let next = match at {
            Some(i) => (i as i64 + step).clamp(0, entries.len() as i64 - 1) as usize,
            None => 0,
        };
        if Some(next) != at
            && let Some(id) = entries[next]["id"].as_str()
        {
            let id = id.to_string();
            self.draw_entry(&id);
        }
    }

    /// Ends whatever gesture is in progress without making anything.
    pub fn cancel(&mut self) {
        self.gesture = None;
        self.preview.clear();
        self.hover = None;
    }

    /// Finishes a multi-click drawing (Enter or double click).
    pub fn finish_points(&mut self) {
        if let Some(Gesture::Draw { tool, points }) = self.gesture.take() {
            self.preview.clear();
            self.hover = None;
            if let Some(args) = edit::build(tool, &points, &self.doc) {
                self.exec("add_annotation", args, Some(Box::new(select_new)));
            }
        }
    }
}

/// `after` for `add_annotation`: select what was just made.
pub fn select_new(g: &mut Gui, v: &Value) {
    if let Some(id) = v.get("id").and_then(Value::as_str) {
        g.select(Some(id.to_string()));
    }
}

/// A short status line for a finished command.
fn describe(name: &str, v: &Value) -> String {
    if let Some(s) = crate::match_view::describe(name, v) {
        return s;
    }
    match name {
        "calibrate" => format!("Camera found (error {} px)", v["rms_error"]),
        "detect_players" => format!("{} people found, {} unsure", v["people"], v["unsure"].as_array().map_or(0, Vec::len)),
        "save_project" | "save_gallery" => format!("Saved {}", v["saved"].as_str().unwrap_or_default()),
        "export_gallery" => format!("Exported to {}", v["dir"].as_str().unwrap_or_default()),
            "export_web" => format!("Web page written: {}", v["path"].as_str().unwrap_or_default()),
        "render" => format!("Wrote {}", v["written"].as_str().unwrap_or_default()),
        "add_entry" => format!("Added {}", v["slug"].as_str().unwrap_or_default()),
        "retrack_clip" => format!(
            "Tracked again: {} players followed (was {}), {} through the whole clip{}",
            v["tracks"],
            v["tracks_before"],
            v["whole_clip_tracks"],
            match v["fixes_cleared"].as_u64() {
                Some(n) if n > 0 => format!("; {n} hand fixes cleared"),
                _ => String::new(),
            }
        ),
        "fix_track" => "Tracking fixed: routes and drawings redrawn (Ctrl+Z takes it back)".into(),
        "remove_track_fix" => "Fix taken back".into(),
        _ => name.replace('_', " "),
    }
}

/// A frame pixel from viewport point `p`, and back.
pub struct ViewMap {
    pub scale: f32,
    pub origin: [f32; 2],
}

/// Zoom range: the whole picture in view (1) up to 16 times that.
pub const ZOOM_MIN: f32 = 1.0;
pub const ZOOM_MAX: f32 = 16.0;

/// How far the picture may be panned from centred at `scale`: none along a side where it fits,
/// else up to its edge (the picture never leaves the view).
fn pan_limit(g: &Gui, scale: f32) -> [f32; 2] {
    let (iw, ih) = (g.picture_size.0.max(1) as f32 * scale, g.picture_size.1.max(1) as f32 * scale);
    [((iw - g.viewport[0]) / 2.0).max(0.0), ((ih - g.viewport[1]) / 2.0).max(0.0)]
}

impl ViewMap {
    pub fn new(g: &Gui) -> ViewMap {
        let (iw, ih) = (g.picture_size.0.max(1) as f32, g.picture_size.1.max(1) as f32);
        let scale = Self::fit(g) * g.zoom;
        let lim = pan_limit(g, scale);
        let pan = [g.pan[0].clamp(-lim[0], lim[0]), g.pan[1].clamp(-lim[1], lim[1])];
        let origin = [(g.viewport[0] - iw * scale) / 2.0 + pan[0], (g.viewport[1] - ih * scale) / 2.0 + pan[1]];
        ViewMap { scale, origin }
    }

    /// Scale at which the whole picture fits the view.
    pub fn fit(g: &Gui) -> f32 {
        let (iw, ih) = (g.picture_size.0.max(1) as f32, g.picture_size.1.max(1) as f32);
        (g.viewport[0] / iw).min(g.viewport[1] / ih).max(1e-3)
    }

    pub fn to_frame(&self, p: [f32; 2]) -> Px {
        [((p[0] - self.origin[0]) / self.scale) as f64, ((p[1] - self.origin[1]) / self.scale) as f64]
    }

    pub fn to_view(&self, p: Px) -> [f32; 2] {
        [p[0] as f32 * self.scale + self.origin[0], p[1] as f32 * self.scale + self.origin[1]]
    }
}
