//! Clips. In the video view, "Make clip" snaps to the camera shot around the moment shown (its
//! ends can be moved), and making it runs in the background with its progress shown. The clip
//! then opens as a project: a timeline under the picture plays it and steps through it, rings,
//! labels and spotlights put on a player follow them (the inspector says whom, paints their
//! route, or moves them to another player when the tracking swapped two), and "Export video"
//! writes it as an MP4.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use football_notes_api::clip;
use football_notes_core::annotation::{Annotation, LineKind, Shape, Space, Trail, track_at};
use rune::{El, Key, KeyEvent, Tx, col, el, row};
use rune_kit::{Button, Checkbox, Kit, SegmentedControl, Slider};
use serde_json::{Value, json};

use crate::state::{Done, Gui, Mode};
use crate::theme::*;
use crate::video::clock;

/// What the clip threads report.
pub enum Event {
    /// The shot around the moment shown: first and last frame.
    Shot(Result<(u64, u64), String>),
    Progress { text: String, fraction: f64 },
    /// The clip's data file, ready to open.
    Made(Result<PathBuf, String>),
    /// The video written, its frames and the seconds it took.
    Exported(Result<(PathBuf, usize, f64), String>),
}

/// A clip playing: the frame it started from and when. A ticker thread wakes the window while it
/// plays; dropping this stops it.
pub struct Playing {
    since: Instant,
    from: usize,
    run: Arc<AtomicBool>,
}

impl Drop for Playing {
    fn drop(&mut self) {
        self.run.store(false, Ordering::SeqCst);
    }
}

/// The clip being chosen in the video view (video frames, both included).
pub struct Pick {
    pub from: u64,
    pub to: u64,
    /// Still looking for the shot's cuts.
    pub finding: bool,
}

/// Making or exporting a clip in the background.
pub struct Job {
    pub making: bool,
    pub text: String,
    pub fraction: f64,
    stop: Arc<AtomicBool>,
}

/// About how long making a clip takes, seconds a frame (models on a GPU, then the painted lines).
const SECONDS_A_FRAME: f64 = 0.26;

fn spawn(g: &mut Gui, work: impl FnOnce() -> Event + Send + 'static) {
    let sink = g.worker.sink();
    if g.worker.threaded() {
        std::thread::Builder::new().name("football-notes clip".into()).spawn(move || sink.send(Done::Clip(work()))).expect("clip thread");
    } else {
        sink.send(Done::Clip(work()));
        g.drain();
    }
}

/// The frame shown, or the one asked for.
pub fn frame(g: &Gui) -> Option<usize> {
    let c = g.doc.clip.as_ref()?;
    Some(g.clip_want.unwrap_or(c.frame))
}

/// Shows clip frame `frame`; while one is on its way, the newest asked for follows it.
pub fn goto(g: &mut Gui, frame: usize) {
    let Some(c) = &g.doc.clip else { return };
    let frame = frame.min(c.len() - 1);
    if g.clip_pending {
        g.clip_want = Some(frame);
        return;
    }
    g.clip_pending = true;
    g.exec_quiet("clip_frame", json!({"frame": frame}));
}

/// A `clip_frame` call finished.
pub fn frame_done(g: &mut Gui) {
    g.clip_pending = false;
    if let Some(f) = g.clip_want.take() {
        goto(g, f);
    }
}

fn step(g: &mut Gui, n: i64) {
    g.clip_play = None;
    if let Some(f) = frame(g) {
        goto(g, (f as i64 + n).max(0) as usize);
    }
}

pub fn toggle_play(g: &mut Gui) {
    if g.clip_play.take().is_some() {
        return;
    }
    let Some(c) = &g.doc.clip else { return };
    let (len, mut from) = (c.len(), frame(g).unwrap_or(0));
    if from + 1 >= len {
        from = 0;
        goto(g, 0);
    }
    let run = Arc::new(AtomicBool::new(true));
    if g.worker.threaded() {
        let (run, waker) = (run.clone(), g.worker.waker.clone());
        std::thread::Builder::new()
            .name("football-notes play".into())
            .spawn(move || {
                while run.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(15));
                    if let Some(w) = waker.lock().unwrap().as_ref() {
                        w();
                    }
                }
            })
            .expect("play thread");
    }
    g.clip_play = Some(Playing { since: Instant::now(), from, run });
}

/// While playing: asks for the frame due now (frames that take longer to draw are skipped, so the
/// clip keeps its pace). True when something on screen changed.
pub fn tick(g: &mut Gui) -> bool {
    want_candidates(g);
    let Some(p) = &g.clip_play else { return false };
    let Some(c) = &g.doc.clip else {
        g.clip_play = None;
        return true;
    };
    let (last, shown) = (c.len() - 1, c.frame);
    let due = (p.from + (p.since.elapsed().as_secs_f64() * c.fps) as usize).min(last);
    if !g.clip_pending && due != shown {
        goto(g, due);
    }
    if due == last && shown == last && !g.clip_pending {
        g.clip_play = None;
        return true;
    }
    false
}

#[cfg(test)]
pub fn rewind_play_for_tests(g: &mut Gui, seconds: f64) {
    if let Some(p) = &mut g.clip_play {
        p.since -= Duration::from_secs_f64(seconds);
    }
}

/// Keys in a clip: Space plays and pauses, `,` and `.` step one frame (`<` `>` ten), Home and
/// End go to the ends.
pub fn on_key(g: &mut Gui, ev: &KeyEvent) -> bool {
    if g.doc.clip.is_none() || g.mode != Mode::Editor || g.video_shown() || !g.has_picture() || ev.mods.cmd || ev.mods.alt {
        return false;
    }
    match &ev.key {
        Key::Text(t) if t == " " => toggle_play(g),
        Key::Text(t) if t == "," => step(g, -1),
        Key::Text(t) if t == "." => step(g, 1),
        Key::Text(t) if t == "<" => step(g, -10),
        Key::Text(t) if t == ">" => step(g, 10),
        Key::Home if g.gesture.is_none() => step(g, i64::MIN / 2),
        Key::End if g.gesture.is_none() => step(g, i64::MAX / 2),
        _ => return false,
    }
    true
}

pub(crate) fn progress_bar(key: &str, fraction: f64) -> El {
    let f = fraction.clamp(0.0, 1.0) as f32;
    row()
        .key(key)
        .h(6.0)
        .grow(1.0)
        .min_w(60.0)
        .radius(3.0)
        .fill(card())
        .child(el().key(format!("{key}-done")).grow(f + 1e-3).h(6.0).radius(3.0).fill(accent()))
        .child(el().key(format!("{key}-left")).grow(1.0 - f + 1e-3))
}

fn job_row(job: &Job, k: &Kit) -> El {
    row()
        .key("clip-job")
        .gap(10.0)
        .center_y()
        .child(small(job.text.clone()).truncate().min_w(0.0).shrink())
        .child(progress_bar("clip-job-bar", job.fraction))
        .child(small(format!("{:.0}%", job.fraction * 100.0)).w(40.0))
        .child(
            Button::new("Stop")
                .on_press(|g: &mut Gui| {
                    if let Some(j) = &g.clip_job {
                        j.stop.store(true, Ordering::SeqCst);
                    }
                })
                .build(k)
                .key("clip-job-stop"),
        )
}

/// The timeline under a clip's picture.
pub fn bar(g: &Gui, k: &Kit) -> Option<El> {
    let c = g.doc.clip.as_ref()?;
    if !g.has_picture() || g.video_shown() {
        return None;
    }
    let (n, f) = (c.len(), frame(g).unwrap_or(0));
    let long = c.time(n - 1) >= 3600.0;
    let playing = g.clip_play.is_some();
    let timeline = el().key("clip-time-slot").grow(1.0).min_w(0.0).child(
        Slider::new("clip-time", f as f32)
            .range(0.0..=(n - 1).max(1) as f32)
            .step(1.0)
            .fill()
            .value_text(format!("{} / {n}", f + 1))
            .on_change(|g: &mut Gui, v: f32, _done: bool| {
                g.clip_play = None;
                goto(g, v.round().max(0.0) as usize);
            })
            .build(k),
    );
    let controls = row()
        .key("clip-controls")
        .gap(6.0)
        .center_y()
        .child(Button::new(if playing { "Pause" } else { "Play" }).on_press(|g: &mut Gui| toggle_play(g)).help("Space").build(k).key("clip-play"))
        .child(Button::new("−1").on_press(|g: &mut Gui| step(g, -1)).help("One frame back (,)").build(k).key("clip-back"))
        .child(Button::new("+1").on_press(|g: &mut Gui| step(g, 1)).help("One frame on (.)").build(k).key("clip-fwd"))
        .child(timeline)
        .child(rune::text(clock(c.time(f), long)).font(rune::TextStyle::new(15.0, 600.0)).color(text_color()).key("clip-clock"))
        .child(small(format!("{:.1} s clip", n as f64 / c.fps)).key("clip-length"))
        .child(Button::new("Export video…").on_press(|g: &mut Gui, _: &mut Tx| export(g)).help("Writes the clip with its drawings as an MP4 next to the project").build(k).key("clip-export"));
    let mut out = col().key("clip-bar").gap(6.0).padding(10.0).fill(panel()).border_sides([1.0, 0.0, 0.0, 0.0], border()).child(controls);
    if let Some(job) = g.clip_job.as_ref().filter(|j| !j.making) {
        out = out.child(job_row(job, k));
    }
    Some(out)
}

/// The video view: "Make clip" finds the camera shot around the moment shown.
pub fn start_pick(g: &mut Gui) {
    let Some(v) = &g.video else { return };
    let (path, fps, at) = (v.path.clone(), v.fps, v.index);
    g.clip_pick = Some(Pick { from: at, to: at, finding: true });
    spawn(g, move || Event::Shot(clip::find_shot(&path, fps, at, 10.0, 10.0).map_err(|e| format!("{e:#}"))));
}

fn set_end(g: &mut Gui, start: bool) {
    let Some(at) = g.video.as_ref().map(|v| v.index) else { return };
    if let Some(p) = &mut g.clip_pick {
        if start {
            p.from = at;
            p.to = p.to.max(at);
        } else {
            p.to = at;
            p.from = p.from.min(at);
        }
    }
}

/// Makes the chosen clip in the background, then opens it.
pub fn make(g: &mut Gui) {
    if g.video.is_some() && g.clip_pick.is_some() && crate::models_view::ask_if_missing(g) {
        return;
    }
    let (Some(v), Some(p)) = (&g.video, &g.clip_pick) else { return };
    if g.clip_job.is_some() || p.finding {
        return;
    }
    if g.unsaved() {
        g.error = Some("The open project has unsaved changes: save it (Ctrl+S) first, the clip opens as a new project".into());
        return;
    }
    let (video, from, to) = (v.path.clone(), p.from, p.to);
    let (models, providers) = {
        let app = g.app.lock().unwrap_or_else(|e| e.into_inner());
        (app.config.models.clone(), app.config.providers)
    };
    let stop = Arc::new(AtomicBool::new(false));
    g.clip_job = Some(Job { making: true, text: clip::Progress::Loading.describe(), fraction: 0.0, stop: stop.clone() });
    let sink = g.worker.sink();
    spawn(g, move || {
        let mut last = Instant::now() - Duration::from_secs(1);
        let mut report = |p: clip::Progress| {
            if last.elapsed() > Duration::from_millis(150) {
                sink.send(Done::Clip(Event::Progress { text: p.describe(), fraction: p.fraction() }));
                last = Instant::now();
            }
            !stop.load(Ordering::SeqCst)
        };
        let mut work = || -> anyhow::Result<PathBuf> {
            let an = clip::detect(&video, from, to, &models, providers, &mut report)?;
            let (data, _) = clip::solve(&video, &an, &mut report)?;
            let path = clip::data_file(&video, from, to);
            data.save(&path)?;
            Ok(path)
        };
        Event::Made(work().map_err(|e| format!("{e:#}")))
    });
}

/// Writes the open clip with its drawings as `<project>.mp4`, in the background.
pub fn export(g: &mut Gui) {
    if g.clip_job.is_some() {
        return;
    }
    let Some(project) = g.info.get("project").and_then(Value::as_str).map(PathBuf::from) else {
        g.error = Some("The clip has no project file".into());
        return;
    };
    let doc = g.doc.clone();
    let (Some(data_path), Some(video)) = (doc.clip_data_path(Some(&project)), doc.media_path(Some(&project))) else { return };
    let name = project.file_name().and_then(|n| n.to_str()).unwrap_or("clip").trim_end_matches(".json").trim_end_matches(".fnotes").to_string();
    let out = project.with_file_name(format!("{name}.mp4"));
    g.clip_play = None;
    let stop = Arc::new(AtomicBool::new(false));
    g.clip_job = Some(Job { making: false, text: "Exporting the video…".into(), fraction: 0.0, stop: stop.clone() });
    let sink = g.worker.sink();
    spawn(g, move || {
        let t = Instant::now();
        let work = || -> anyhow::Result<(PathBuf, usize, f64)> {
            let data = clip::ClipData::load(&data_path)?;
            let mut fonts = football_notes_api::fonts::load();
            let mut last = Instant::now() - Duration::from_secs(1);
            clip::export(&doc, &data, &video, &out, None, &mut fonts, &mut |done, total| {
                if last.elapsed() > Duration::from_millis(150) || done == total {
                    sink.send(Done::Clip(Event::Progress { text: format!("Exporting the video: frame {done} of {total}"), fraction: done as f64 / total as f64 }));
                    last = Instant::now();
                }
                !stop.load(Ordering::SeqCst)
            })?;
            Ok((out, data.len(), t.elapsed().as_secs_f64()))
        };
        Event::Exported(work().map_err(|e| format!("{e:#}")))
    });
}

pub fn on_event(g: &mut Gui, e: Event) {
    match e {
        Event::Shot(Ok((from, to))) => {
            if let Some(p) = &mut g.clip_pick {
                *p = Pick { from, to, finding: false };
            }
        }
        Event::Shot(Err(e)) => {
            g.clip_pick = None;
            g.error = Some(format!("finding the shot: {e}"));
        }
        Event::Progress { text, fraction } => {
            if let Some(j) = &mut g.clip_job {
                j.text = text;
                j.fraction = fraction;
            }
        }
        Event::Made(result) => {
            g.clip_job = None;
            match result {
                Ok(path) => {
                    g.clip_pick = None;
                    g.video = None;
                    g.mode = Mode::Editor;
                    g.exec("open_clip", json!({"data": path, "discard_changes": false}), Some(Box::new(|g: &mut Gui, _: &Value| {
                        g.status = "Clip ready: Space plays it. Put a ring or a label on a player and it follows them; the inspector paints their route".into();
                    })));
                }
                Err(e) if e.contains("stopped") => g.status = "Stopped making the clip".into(),
                Err(e) => g.error = Some(format!("making the clip: {e}")),
            }
        }
        Event::Exported(result) => {
            g.clip_job = None;
            match result {
                Ok((path, n, secs)) => g.status = format!("Exported {n} frames to {} in {secs:.0} s", path.display()),
                Err(e) if e.contains("stopped") => g.status = "Stopped exporting".into(),
                Err(e) => g.error = Some(format!("exporting the clip: {e}")),
            }
        }
    }
}

/// The clip being chosen, under the video's controls.
pub fn pick_bar(g: &Gui, k: &Kit) -> Option<El> {
    let v = g.video.as_ref()?;
    let p = g.clip_pick.as_ref()?;
    if let Some(job) = g.clip_job.as_ref().filter(|j| j.making) {
        return Some(col().key("clip-pick").gap(6.0).child(small("Making the clip. The models look at every frame; the clip opens when it is done.").wrap()).child(job_row(job, k)));
    }
    if p.finding {
        return Some(row().key("clip-pick").child(small("Finding the camera shot around this moment…")));
    }
    let long = v.duration >= 3600.0;
    let n = p.to - p.from + 1;
    let secs = n as f64 / v.fps;
    let minutes = (n as f64 * SECONDS_A_FRAME / 60.0).ceil();
    Some(
        col()
            .key("clip-pick")
            .gap(6.0)
            .child(
                row()
                    .key("clip-pick-range")
                    .gap(10.0)
                    .center_y()
                    .child(label("Clip"))
                    .child(rune::text(format!("{} → {}", clock(p.from as f64 / v.fps, long), clock(p.to as f64 / v.fps, long))).font(rune::TextStyle::new(15.0, 600.0)).color(text_color()).key("clip-pick-times"))
                    .child(small(format!("{secs:.1} s · {n} frames · about {minutes:.0} min to make")).key("clip-pick-size")),
            )
            .child(
                row()
                    .key("clip-pick-buttons")
                    .gap(6.0)
                    .center_y()
                    .child(Button::new("Start here").on_press(|g: &mut Gui| set_end(g, true)).help("The clip starts at the frame shown").build(k).key("clip-start-here"))
                    .child(Button::new("End here").on_press(|g: &mut Gui| set_end(g, false)).help("The clip ends at the frame shown").build(k).key("clip-end-here"))
                    .child(
                        Button::new("Go to start")
                            .on_press(|g: &mut Gui| {
                                if let Some(f) = g.clip_pick.as_ref().map(|p| p.from) {
                                    crate::video::seek_frame(g, f as i64);
                                }
                            })
                            .build(k)
                            .key("clip-go-start"),
                    )
                    .child(el().grow(1.0))
                    .child(Button::new("Make clip").on_press(|g: &mut Gui| make(g)).help("Finds the camera and the players in every frame, then opens the clip").build(k).key("clip-make"))
                    .child(Button::new("Cancel").on_press(|g: &mut Gui| g.clip_pick = None).build(k).key("clip-cancel")),
            )
            .child(small("The clip is one camera shot: it starts and ends at the cuts around the moment shown, at most 10 s either side. Move its ends with Start here and End here.").wrap()),
    )
}

/// A route trail behind the player drawing `a` follows, from the frame shown on.
fn paint_route(g: &mut Gui) {
    let (Some(a), Some(f)) = (g.selected_annotation().cloned(), frame(g)) else { return };
    let trail = clip::trail_for(&a, f);
    g.exec(
        "add_annotation",
        json!({"annotation": trail}),
        Some(Box::new(|g: &mut Gui, r: &Value| {
            if let Some(id) = r["id"].as_str() {
                g.select(Some(id.to_string()));
            }
        })),
    );
}

/// Point `i` of the selected drawing follows the player there (moving onto them) or stays on the
/// pitch.
pub fn follow_pin(g: &mut Gui, i: usize, player: bool) {
    follow(g, if player { json!({"point": i}) } else { json!({"point": i, "stop": true}) });
}

fn follow(g: &mut Gui, args: Value) {
    let Some(id) = g.selected.clone() else { return };
    let mut args = args;
    args["id"] = json!(id);
    g.exec("follow_player", args, None);
}

/// Who a drawing in a clip follows, and the buttons to change it.
pub fn follow_section(g: &Gui, a: &Annotation, k: &Kit) -> Option<El> {
    let c = g.doc.clip.as_ref()?;
    // A vision cone shows where a player looked at one moment: it stays where it is drawn.
    if a.space != Space::Pitch || matches!(a.shape, Shape::Cone(_)) {
        return None;
    }
    let f = frame(g).unwrap_or(c.frame);
    let trail = matches!(a.shape, Shape::Trail(_));
    let mut body = Vec::new();
    let pins = a.pins().len();
    if a.follow.is_empty() && pins > 1 && !trail {
        // Each point on its own: on a player (and moving with them) or on the pitch.
        body.push(small("Each point moves with a player (round handle) or stays on its spot of the pitch (square handle). Right-click a point to switch it too.").wrap().key("follow-who"));
        for i in 0..pins {
            let spans = a.follow_points.get(i).filter(|s| !s.is_empty());
            let player = spans.and_then(|s| track_at(s, f)).map_or("Player".to_string(), |t| format!("Player {t}"));
            let labels = [player.as_str(), "Pitch"];
            body.push(field(
                &format!("follow-pin-{i}"),
                &crate::edit::pin_name(a, i),
                SegmentedControl::new(&labels, Some(if spans.is_some() { 0 } else { 1 }))
                    .on_pick(move |g: &mut Gui, j: usize, _: &mut Tx| follow_pin(g, i, j == 0))
                    .build(k),
            ));
        }
        body.push(small("Player puts the point on the player nearest it. Dragging a point onto a player attaches it too; dragging it away from everyone leaves it on the pitch.").wrap());
        if a.follow_points.iter().any(|s| !s.is_empty()) {
            body.push(Button::new("Everything on the pitch").on_press(|g: &mut Gui| follow(g, json!({"stop": true}))).help("No point follows anyone").build(k).key("follow-stop"));
        } else {
            body.push(Button::new("Follow the players at its points").on_press(|g: &mut Gui| follow(g, json!({"points": true}))).help("Each point on a player moves with them").build(k).key("follow-points"));
        }
        body.push(Button::new("Move as a whole with one player").on_press(|g: &mut Gui| follow(g, json!({}))).help("The whole drawing keeps its shape and moves with the player nearest it").build(k).key("follow-start"));
        return Some(section("s-follow", "Follow", body));
    }
    let now = track_at(&a.follow, f);
    let player = now.map_or("Player".to_string(), |t| format!("Player {t}"));
    let labels = [player.as_str(), "Pitch"];
    body.push(field(
        "follow-mode",
        "Moves with",
        SegmentedControl::new(&labels, Some(if now.is_some() { 0 } else { 1 }))
            .on_pick(|g: &mut Gui, j: usize, _: &mut Tx| follow(g, if j == 0 { json!({}) } else { json!({"stop": true}) }))
            .build(k),
    ));
    match now {
        Some(t) => {
            let seen = g.doc.detection(&format!("t{t}"));
            let team = seen.and_then(|d| d.team.as_ref()).and_then(|id| g.doc.teams.iter().find(|x| &x.id == id)).map(|x| format!(" ({})", x.name)).unwrap_or_default();
            let switches = a.follow.len() - 1;
            let mut line = format!("Follows player {t}{team}");
            if seen.is_none() {
                line.push_str(", out of view in this frame");
            }
            if switches > 0 {
                line.push_str(&format!("; moved to another player {switches} time{}", if switches == 1 { "" } else { "s" }));
            }
            body.push(small(line).wrap().key("follow-who"));
            if !trail {
                body.push(Button::new("Paint their route").on_press(|g: &mut Gui| paint_route(g)).help("A trail on the grass behind them as they run, from this frame on").build(k).key("follow-route"));
            }
            body.push(
                Button::new("Follow the player here from now on")
                    .on_press(|g: &mut Gui| follow(g, json!({"from_here": true})))
                    .help("When the tracking swapped two players: put the drawing on the right one, then press this (dragging it onto them does the same)")
                    .build(k)
                    .key("follow-here"),
            );
            if pins > 1 {
                body.push(Button::new("Point by point instead").on_press(|g: &mut Gui| follow(g, json!({"points": true}))).help("Each point on a player moves with them; the others stay on the pitch").build(k).key("follow-points"));
            }
        }
        None => body.push(small("Stays on the same spot of the pitch while the clip plays. Player puts it on the player nearest it.").wrap()),
    }
    Some(section("s-follow", "Follow", body))
}

/// A route trail's own settings.
pub fn trail_controls(g: &Gui, x: &Trail, k: &Kit) -> Vec<El> {
    let f = frame(g).unwrap_or(0);
    let tail = if x.tail <= 0.0 { 0 } else if x.tail <= 2.5 { 1 } else { 2 };
    let mut out = vec![
        field(
            "f-trail-line",
            "Line",
            SegmentedControl::new(&["Solid", "Dashed"], Some(if x.line == LineKind::Dashed { 1 } else { 0 }))
                .on_pick(|g: &mut Gui, i: usize, _: &mut Tx| g.patch_selected(json!({"line": (["solid", "dashed"][i])}), true))
                .build(k),
        ),
        field(
            "f-trail-tail",
            "Tail",
            SegmentedControl::new(&["Whole", "2 s", "4 s"], Some(tail))
                .on_pick(|g: &mut Gui, i: usize, _: &mut Tx| g.patch_selected(json!({"tail": ([0.0, 2.0, 4.0][i])}), true))
                .build(k),
        ),
        crate::panels::number_row(
            g,
            k,
            crate::panels::Number {
                key: "trail-fade",
                name: "Fade",
                value: (x.fade * 100.0).round(),
                slider: (0.0, 100.0, 5.0),
                limits: (0.0, 100.0),
                decimals: 0,
                unit: " %",
                set: |g, v, done| g.patch_selected(json!({"fade": (v / 100.0 * 100.0).round() / 100.0}), done),
            },
        ),
        Checkbox::new(x.head)
            .label("Arrowhead at the player")
            .on_toggle(|g: &mut Gui| {
                let on = matches!(g.selected_annotation().map(|a| &a.shape), Some(Shape::Trail(t)) if t.head);
                g.patch_selected(json!({"head": !on}), true);
            })
            .build(k)
            .key("f-trail-head"),
    ];
    let span = match x.until {
        Some(u) => format!("Frames {}–{}", x.from + 1, u + 1),
        None => format!("From frame {} on", x.from + 1),
    };
    out.push(small(span).key("trail-span"));
    out.push(
        row()
            .key("trail-ends")
            .gap(6.0)
            .child(Button::new("Start here").on_press(move |g: &mut Gui| g.patch_selected(json!({"from": f}), true)).help("The route starts at the frame shown").build(k).key("trail-start"))
            .child(if x.until.is_some() {
                Button::new("Keep growing").on_press(|g: &mut Gui| g.patch_selected(json!({"until": null}), true)).build(k).key("trail-until")
            } else {
                Button::new("Stop here").on_press(move |g: &mut Gui| g.patch_selected(json!({"until": f}), true)).help("The route stops growing at the frame shown").build(k).key("trail-until")
            }),
    );
    out
}

/// How the selected player's tracking could be fixed, for which player, frame and fixes.
pub struct Candidates {
    pub key: (String, usize, String),
    pub value: Option<Value>,
}

/// Asks the app what the selected player's tracking could be fixed with, when that changes.
fn want_candidates(g: &mut Gui) {
    let Some(c) = &g.doc.clip else { return };
    let Some(id) = g.selected_player.clone() else { return };
    let Some(track) = clip::track_number(&id) else { return };
    if g.clip_play.is_some() || g.doc.detection(&id).is_none() {
        return;
    }
    let key = (id, c.frame, format!("{:?}", c.fixes));
    if g.clip_candidates.as_ref().is_some_and(|x| x.key == key) {
        return;
    }
    g.clip_candidates = Some(Candidates { key: key.clone(), value: None });
    g.exec_quiet_then(
        "track_candidates",
        json!({"track": track}),
        Box::new(move |g: &mut Gui, v: &Value| {
            if let Some(x) = g.clip_candidates.as_mut().filter(|x| x.key == key) {
                x.value = Some(v.clone());
            }
        }),
    );
}

/// Makes a fix to the tracking; afterwards the player stays selected under the id they keep.
fn fix(g: &mut Gui, fix: Value, keep: u32) {
    g.exec(
        "fix_track",
        json!({"fix": fix}),
        Some(Box::new(move |g: &mut Gui, _: &Value| {
            g.selected_player = Some(format!("t{keep}"));
        })),
    );
}

/// In a clip, for the selected player: how long they are followed, and the fixes for where the
/// tracking lost them or swapped them with someone.
pub fn track_section(g: &Gui, d: &football_notes_core::players::Detection, k: &Kit) -> Option<El> {
    let c = g.doc.clip.as_ref()?;
    let track = clip::track_number(&d.id)?;
    let f = c.frame;
    let secs = |i: u64| format!("{:.1} s", i as f64 / c.fps);
    let mut body = Vec::new();
    let v = g.clip_candidates.as_ref().and_then(|x| x.value.as_ref()).filter(|v| v["track"] == track && v["frame"] == f);
    let Some(v) = v else {
        body.push(small("Looking at the tracking…"));
        body.push(retrack_button(k).key("track-retrack"));
        return Some(section("s-track", "Tracking", body));
    };
    let (start, end) = (v["frames"][0].as_u64().unwrap_or(0), v["frames"][1].as_u64().unwrap_or(0));
    let whole = start == 0 && end + 1 >= c.len() as u64;
    body.push(small(format!("Followed as track {track} from {} to {} of the clip{}.", secs(start), secs(end + 1), if whole { ", all of it" } else { "" })).wrap().key("track-span"));
    if !whole {
        body.push(small("Where the tracking lost them, another track may be them: pick it to join the two.").wrap());
    }
    let join = v["join"].as_array().cloned().unwrap_or_default();
    if !join.is_empty() {
        body.push(small("Same player as").key("track-join-title"));
        for (i, o) in join.iter().enumerate() {
            let other = o["track"].as_u64().unwrap_or(0) as u32;
            let before = o["when"] == "before";
            let text = format!(
                "Track {other}, {} {} ({} m)",
                if before { "ends" } else { "starts" },
                match o["gap_seconds"].as_f64().unwrap_or(0.0) {
                    s if s < 0.05 => "as this starts".to_string(),
                    s if before => format!("{s:.1} s before"),
                    s => format!("{s:.1} s after"),
                },
                o["distance"].as_f64().map_or("?".into(), |x| format!("{x:.1}"))
            );
            // The one that starts first keeps its id.
            let (from, into) = if before { (track, other) } else { (other, track) };
            body.push(
                Button::new(text)
                    .on_press(move |g: &mut Gui| fix(g, json!({"kind": "join", "track": from, "into": into}), into))
                    .help("They are one player: their routes become one and drawings on either follow both")
                    .build(k)
                    .key(format!("track-join-{i}")),
            );
        }
    }
    let swap = v["swap"].as_array().cloned().unwrap_or_default();
    if !swap.is_empty() {
        body.push(small("Swapped with, from this frame").key("track-swap-title"));
        for (i, o) in swap.iter().enumerate() {
            let other = o["track"].as_u64().unwrap_or(0) as u32;
            let text = format!("Track {other} ({} m away)", o["distance"].as_f64().map_or("?".into(), |x| format!("{x:.1}")));
            body.push(
                Button::new(text)
                    .on_press(move |g: &mut Gui| fix(g, json!({"kind": "swap", "a": track, "b": other, "from": f}), other))
                    .help("From this frame on the tracking had them the wrong way round: they are exchanged")
                    .build(k)
                    .key(format!("track-swap-{i}")),
            );
        }
    }
    body.push(
        Button::new("Someone else from this frame on")
            .on_press(move |g: &mut Gui| fix(g, json!({"kind": "split", "track": track, "from": f}), track))
            .help("The tracking jumped to another person here: the rest becomes a track of its own")
            .build(k)
            .key("track-split"),
    );
    body.push(small("Routes and drawings that follow them are redrawn after a fix; Ctrl+Z takes it back.").wrap());
    body.push(retrack_button(k).key("track-retrack"));
    Some(section("s-track", "Tracking", body))
}

/// What a hand fix did, in words.
pub fn describe_fix(f: &football_notes_core::document::TrackFix, fps: f64) -> String {
    use football_notes_core::document::TrackFix;
    match f {
        TrackFix::Join { track, into } => format!("Track {track} is track {into}"),
        TrackFix::Swap { a, b, from } => format!("Tracks {a} and {b} swapped at {:.1} s", *from as f64 / fps),
        TrackFix::Split { track, from, new } => format!("Track {track} is someone else from {:.1} s (track {new})", *from as f64 / fps),
    }
}

/// The clip's hand fixes, each with a button to take it back, and tracking again from scratch.
pub fn fixes_list(g: &Gui, k: &Kit) -> Vec<El> {
    let Some(c) = &g.doc.clip else { return Vec::new() };
    let mut out = Vec::new();
    for (i, f) in c.fixes.iter().enumerate() {
        out.push(
            row()
                .key(format!("fix-{i}"))
                .gap(6.0)
                .center_y()
                .child(small(describe_fix(f, c.fps)).grow(1.0).wrap())
                .child(Button::new("Take back").on_press(move |g: &mut Gui| g.exec("remove_track_fix", json!({"index": i}), None)).build(k).key(format!("fix-remove-{i}"))),
        );
    }
    out.push(retrack_button(k).key("clip-retrack"));
    out
}

/// Follows the clip's players again with the latest tracking.
fn retrack_button(k: &Kit) -> El {
    Button::new("Track the players again")
        .on_press(|g: &mut Gui| g.exec("retrack_clip", json!({}), None))
        .help("Follows the players again with the latest tracking (a second or two; the models are not run again). For a clip made with an older version. Drawings keep their players; hand fixes are cleared.")
        .build(k)
}