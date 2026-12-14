//! The open project plus everything the document alone can't do: files, models, rendering.
//! Every front end (MCP, HTTP, CLI, and later the GUI) calls [`App::call`].

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use football_notes_core::annotation::{Annotation, Label, LabelFrame, Layer, P2, Shape, Space};
use football_notes_core::command::{Command, CommandError, Response, Session};
use football_notes_core::document::{Document, Media, MediaKind};
use football_notes_core::players::{Class, Role};
use football_notes_core::style::{Color, Font, Style};
use football_notes_render::occlusion::occlusion_mask;
use football_notes_render::{Fonts, debug, image_from_pixmap, pixmap_from_image, render_document};
use football_notes_vision::calibrate;
use football_notes_vision::players::Players;
use football_notes_vision::pnlcalib::PnlCalib;
use football_notes_vision::runtime::{Provider, Runtime};
use image::RgbaImage;
use nalgebra::{Point2, Point3};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::catalog::{self, Source};
use crate::clip::{self, ClipData};
use crate::gallery::GalleryState;
use crate::players::{keep_manual_fixes, summary};

/// Commands that need more than the document: files, models, rendering.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum AppCommand {
    /// Starts a project from a frame image (PNG or JPEG) and, by default, finds the pitch and the
    /// camera in it. Returns a preview with the detected pitch lines. Nothing is written to disk
    /// until `save_project`.
    NewProject {
        /// Path of the frame image.
        image: String,
        /// Project file that `save_project` writes; default `<image name>.fnotes.json` next to
        /// the image.
        #[serde(default)]
        path: Option<String>,
        /// Find the pitch and the camera right away.
        #[serde(default = "yes")]
        calibrate: bool,
        /// Drop unsaved changes to the open project instead of refusing.
        #[serde(default)]
        discard_changes: bool,
    },
    /// Opens a `.fnotes.json` project file.
    OpenProject {
        path: String,
        /// Drop unsaved changes to the open project instead of refusing.
        #[serde(default)]
        discard_changes: bool,
    },
    /// Writes the project to its file, or to `path` (which then becomes its file).
    SaveProject {
        #[serde(default)]
        path: Option<String>,
    },
    /// The open project: file, frame and size, calibration, counts, undo state, unsaved changes.
    ProjectInfo,
    /// Finds the pitch and the camera in the frame (PnLCalib). Drawings in pitch space need it.
    /// Returns a preview with the pitch lines as the camera sees them. Undoable.
    Calibrate {
        /// Refine the camera with the detected pitch lines.
        #[serde(default = "yes")]
        lines: bool,
    },
    /// Finds the people and the ball, masks them, and splits the players into teams by shirt
    /// colour. Manual fixes (`assign_player`) survive a new run. Returns every player's id,
    /// team, role and position (`pitch`, metres) and a preview with the ids written above the
    /// players. Undoable.
    DetectPlayers {
        /// Trace player outlines with SAM 2.1 (otherwise YOLO's rougher masks).
        #[serde(default = "yes")]
        sam: bool,
    },
    /// Renders the frame with its drawings and returns a preview image. With `path`, also writes
    /// the full-size PNG there.
    Render {
        #[serde(default)]
        path: Option<String>,
        /// Preview width in pixels (default: the server's preview width).
        #[serde(default)]
        max_width: Option<u32>,
        /// Write each detection's id above it in the preview (never in the file).
        #[serde(default)]
        show_ids: bool,
    },
    /// Converts frame pixels to pitch metres, on the grass or at `height` metres.
    PixelToPitch {
        points: Vec<P2>,
        #[serde(default)]
        height: f64,
    },
    /// Converts pitch metres (at `height` metres above the grass) to frame pixels.
    PitchToPixel {
        points: Vec<P2>,
        #[serde(default)]
        height: f64,
    },
    /// Links a match from TheAnalyst (Opta) files: give any `theanalyst_<matchId>_*.json`, its
    /// sibling files are found. Sets the teams with their kit colours, sorts the found players
    /// into them again (fixes by hand stay), and keeps the line-ups for naming players.
    LoadMatch {
        path: String,
        #[serde(default)]
        scope: crate::matches::Scope,
    },
    /// The linked match (the frame's, else the gallery's): teams, kits and line-ups sorted by
    /// shirt number, each player's label text and the detection they are assigned to.
    MatchInfo,
    /// Removes the linked match (teams stay).
    UnlinkMatch {
        #[serde(default)]
        scope: crate::matches::Scope,
    },
    /// Reads players from pasted text (numbered lists, "Name (10)", CSV or tab-separated rows,
    /// "Team (4-3-3): a; b, c … Subs: …"). Changes nothing: check the rows (each may carry a
    /// `note`), then pass them to `set_roster`.
    ParseRoster { text: String },
    /// Sets one side's line-up (from `parse_roster` rows or typed ones), creating a match when
    /// none is linked. `name`, `code` and `kit` set the team's name, short code and colours.
    SetRoster {
        side: football_notes_core::fixture::Side,
        players: Vec<football_notes_data::roster::Row>,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        code: Option<String>,
        #[serde(default)]
        kit: Option<Vec<Color>>,
        #[serde(default)]
        scope: crate::matches::Scope,
    },
    /// Adds a name label on a detected player: the line-up player assigned to them
    /// (`assign_player` with `roster_id`) written with the label template, or `text`. The label
    /// follows template changes. Returns the label's id and text.
    LabelPlayer {
        id: String,
        /// A template for this label only, e.g. `{shirtNumber}. {lastName}`.
        #[serde(default)]
        template: Option<String>,
        #[serde(default)]
        text: Option<String>,
        #[serde(default)]
        style: Option<Value>,
    },
    /// Writes the picture for the web: a folder with `index.html` that stacks the frame, the
    /// drawings under the players (`under.svg`), the players cut out (`cutout.webp`) and the
    /// drawings over them (`over.svg`). Labels stay real text in their font (Google Fonts are
    /// linked). `single_file` writes one HTML file with everything inside (fonts embedded).
    /// `path` defaults to `<project>-web/` (or `<project>.html`) next to the project.
    ExportWeb {
        #[serde(default)]
        path: Option<String>,
        #[serde(default)]
        single_file: bool,
        /// `text` (searchable, the browser draws the letters) or `outlines` (exactly the PNG's
        /// letters).
        #[serde(default)]
        text: football_notes_render::svg::TextMode,
        /// The frame image's format (default jpeg; webp is lossless).
        #[serde(default)]
        format: Option<football_notes_core::gallery::ImageFormat>,
        /// Scale the frame image down to this width; the drawings stay sharp at any size.
        #[serde(default)]
        max_width: Option<u32>,
        #[serde(default)]
        title: Option<String>,
    },
    /// How the camera fits the pitch: its error, every keypoint and pitch line the model found
    /// (with how far each is from where the camera puts it), and the hand fixes.
    CameraInfo,
    /// Fixes the camera by hand when a pitch line is slightly off: move keypoints or line ends to
    /// where they really are, or pin a pitch marking (by name, such as "Near touchline") to a
    /// point it passes through. The camera is refitted after the edits, as one undo step.
    AdjustCamera { edits: Vec<crate::camera::CameraEdit> },
    /// Downloads a Google Fonts family (e.g. "Barlow Condensed") into the font cache now.
    /// Not needed before use: naming a family in a style downloads it when first drawn.
    InstallFont { family: String },
    /// The Google Fonts families downloaded so far, the cache folder, and families that could
    /// not be found.
    ListFonts,
    /// The camera shot of a video around frame `frame`: its first and last frame, between the
    /// hard cuts at most `before` and `after` seconds away (default 10). Use them for
    /// `make_clip`.
    FindShot {
        video: String,
        frame: u64,
        #[serde(default = "ten")]
        before: f64,
        #[serde(default = "ten")]
        after: f64,
    },
    /// Makes a clip of video frames `from`–`to` (both included; one camera shot, see
    /// `find_shot`) and opens it as a new project. Slow: the models look at every frame (about
    /// 0.2 s a frame on a GPU), then the camera of every frame is worked out for the shot as a
    /// whole and the players are followed through it. Writes the clip's data next to the video
    /// (`<video>-<from>-<to>.clip.json`); the project is written by `save_project`. In a clip,
    /// rings, labels and spotlights put on a player follow them, `clip_frame` moves through it
    /// and `export_clip` writes the video.
    MakeClip {
        video: String,
        from: u64,
        to: u64,
        /// Project file; default next to the clip's data.
        #[serde(default)]
        path: Option<String>,
        #[serde(default)]
        discard_changes: bool,
    },
    /// Opens a clip from its data file (`*.clip.json`, written by `make_clip`) as a new project.
    OpenClip {
        data: String,
        #[serde(default)]
        path: Option<String>,
        #[serde(default)]
        discard_changes: bool,
    },
    /// Shows clip frame `frame` (0 is the clip's first): its camera and players; the drawings
    /// that follow a player move with them and route trails grow. Not an undo step.
    ClipFrame { frame: usize },
    /// The clip: its frames, the frame shown, every player followed through it (track id, team,
    /// frames, where they are now: pitch metres, pixels and detection id) and which drawings
    /// follow whom, and the hand fixes made to the tracking.
    ClipInfo,
    /// For fixing the tracking of player `track` (fix_track): tracks that may be the same player
    /// (the same team, before or after it, ending or starting near it: `join`), and tracks near
    /// it in the frame shown that it may have swapped with (`swap`). Best first.
    TrackCandidates { track: u32 },
    /// Follows the players of the clip again from the people found in each frame (quick: the
    /// models are not run again), with the current tracking, and rewrites the clip's data file.
    /// Drawings keep following their players; the hand fixes are cleared, and undo starts afresh.
    RetrackClip,
    /// Makes drawing `id` follow a player through the clip: track `track`, or the player nearest
    /// the drawing in the frame shown. (A drawing with several points put between players follows
    /// each of them point by point by itself, `follow_points`; this makes it move as a whole,
    /// `points` goes back to point by point, and `stop` stops both.) `from_here` changes who it follows only from the frame
    /// shown on (when two players' tracks swapped); `stop` makes it stay put. A route trail is a
    /// drawing too: add_annotation {"type": "trail", "follow": [{"from": 0, "track": 7}],
    /// "from": <first frame>}. Undoable.
    FollowPlayer {
        id: String,
        #[serde(default)]
        track: Option<u32>,
        #[serde(default)]
        from_here: bool,
        #[serde(default)]
        stop: bool,
        /// Each point of the drawing (arrow ends, zone corners, link points…) follows the player
        /// it is on in the frame shown, instead of the whole drawing following one.
        #[serde(default)]
        points: bool,
        /// Only this point of the drawing (its index in clip_info's `follow_points`: arrow start
        /// and end, zone corners, link points, distance ends, spotlight holes): it moves onto
        /// the player (`track`, or the one nearest it) and follows them, or with `stop` stays on
        /// its spot of the pitch.
        #[serde(default)]
        point: Option<usize>,
    },
    /// Writes the clip, frames `from`–`to` (default all), with every drawing as an H.264 MP4.
    /// `path` defaults to `<project>.mp4`.
    ExportClip {
        #[serde(default)]
        path: Option<String>,
        #[serde(default)]
        from: Option<usize>,
        #[serde(default)]
        to: Option<usize>,
    },
}

fn ten() -> f64 {
    10.0
}

fn yes() -> bool {
    true
}

pub struct Config {
    /// Folder holding `pnlcalib/`, `yolo26/` and `sam2/`.
    pub models: PathBuf,
    pub providers: &'static [Provider],
    /// Width of preview images; 0 turns off the previews that follow changes.
    pub preview_width: u32,
}

#[derive(Clone, Debug)]
pub struct Image {
    pub data: Vec<u8>,
    pub mime: &'static str,
}

/// What a command returns: JSON, and for commands that change the picture, a preview.
#[derive(Clone, Debug)]
pub struct Output {
    pub value: Value,
    pub image: Option<Image>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    UnknownCommand,
    BadArguments,
    NotFound,
    Conflict,
    Invalid,
    /// A model or a file failed.
    Failed,
}

#[derive(Clone, Debug)]
pub struct ApiError {
    pub kind: ErrorKind,
    pub message: String,
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ApiError {}

impl ApiError {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> ApiError {
        ApiError { kind, message: message.into() }
    }
}

pub(crate) fn failed(e: impl std::fmt::Display) -> ApiError {
    ApiError::new(ErrorKind::Failed, e.to_string())
}

pub(crate) fn invalid(e: impl std::fmt::Display) -> ApiError {
    ApiError::new(ErrorKind::Invalid, e.to_string())
}

impl From<CommandError> for ApiError {
    fn from(e: CommandError) -> ApiError {
        let kind = match e {
            CommandError::NotFound(_) => ErrorKind::NotFound,
            CommandError::DuplicateId(_) => ErrorKind::Conflict,
            CommandError::Invalid(_) => ErrorKind::Invalid,
        };
        ApiError::new(kind, e.to_string())
    }
}

#[derive(Default)]
struct Models {
    rt: Option<Runtime>,
    calib: Option<PnlCalib>,
    players: Option<Players>,
}

struct Frame {
    path: PathBuf,
    image: RgbaImage,
}

/// The open clip's data and frames.
pub(crate) struct ClipCache {
    path: PathBuf,
    /// As the data file has it.
    raw: Arc<ClipData>,
    /// With the project's hand fixes (`fixes`) made: what is shown.
    fixes: Vec<football_notes_core::document::TrackFix>,
    data: Arc<ClipData>,
    frames: clip::Frames,
}

pub struct App {
    pub(crate) session: Session,
    /// The project file `save_project` writes.
    pub(crate) project: Option<PathBuf>,
    /// The document as last opened or saved (`None`: never saved).
    pub(crate) saved: Option<Document>,
    /// The open gallery; when the project is one of its entries, the other opened entries are
    /// kept here.
    pub(crate) gallery: Option<GalleryState>,
    frame: Option<Frame>,
    pub(crate) clip: Option<ClipCache>,
    models: Models,
    pub(crate) fonts: Option<Fonts>,
    /// Font families already looked for (so a missing one is downloaded at most once).
    font_tried: std::collections::HashSet<String>,
    /// Families that could not be had, with why.
    pub(crate) font_problems: std::collections::BTreeMap<String, String>,
    pub config: Config,
    /// Bumped after every call that may have changed the project or gallery.
    revision: u64,
    on_change: Option<Box<dyn Fn(u64) + Send>>,
}

impl App {
    pub fn new(config: Config) -> App {
        App { session: Session::default(), project: None, saved: Some(Document::default()), gallery: None, frame: None, clip: None, models: Models::default(), fonts: None, font_tried: Default::default(), font_problems: Default::default(), config, revision: 0, on_change: None }
    }

    pub fn doc(&self) -> &Document {
        &self.session.doc
    }

    pub fn project_path(&self) -> Option<&Path> {
        self.project.as_deref()
    }

    pub fn unsaved(&self) -> bool {
        self.saved.as_ref() != Some(&self.session.doc)
    }

    /// Opens a project file (dropping any unsaved changes).
    pub fn open(&mut self, path: &Path) -> Result<(), ApiError> {
        let doc = Document::load(path).map_err(|e| ApiError::new(ErrorKind::NotFound, e.to_string()))?;
        self.saved = Some(doc.clone());
        self.session = Session::new(doc);
        self.project = Some(path.to_path_buf());
        Ok(())
    }

    pub fn save(&mut self, path: Option<&Path>) -> Result<PathBuf, ApiError> {
        let path = match path {
            Some(p) => p.to_path_buf(),
            None => self.project.clone().ok_or_else(|| ApiError::new(ErrorKind::Invalid, "the project has no file yet: pass a path"))?,
        };
        self.session.doc.save(&path).map_err(|e| failed(format!("writing {}: {e}", path.display())))?;
        self.saved = Some(self.session.doc.clone());
        self.project = Some(path.clone());
        Ok(path)
    }

    /// Counts the calls that may have changed the project or gallery.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Called with the new revision after every call that may have changed something, from
    /// whichever thread made the call (the GUI uses it to follow HTTP and MCP calls).
    pub fn set_on_change(&mut self, f: impl Fn(u64) + Send + 'static) {
        self.on_change = Some(Box::new(f));
    }

    /// Runs one command by name. `args` is the command's argument object (or null). With
    /// `preview`, commands that change the picture also return a preview image.
    pub fn call(&mut self, name: &str, args: Value, preview: bool) -> Result<Output, ApiError> {
        let read_only = catalog::find(name).is_some_and(|t| t.read_only);
        let result = self.call_inner(name, args, preview);
        // A failed call can still have changed things (a grabbed frame, a file), so listeners
        // hear about every call that isn't read-only.
        if !read_only {
            self.revision += 1;
            if let Some(f) = &self.on_change {
                f(self.revision);
            }
        }
        result
    }

    /// A command run from inside another one (no revision bump of its own), with a preview.
    pub(crate) fn call_inner_for(&mut self, name: &str, args: Value) -> Result<Output, ApiError> {
        self.call_inner(name, args, true)
    }

    fn call_inner(&mut self, name: &str, args: Value, preview: bool) -> Result<Output, ApiError> {
        let tool = catalog::find(name).ok_or_else(|| ApiError::new(ErrorKind::UnknownCommand, format!("no command named {name:?}")))?;
        let mut obj = match args {
            Value::Object(m) => m,
            Value::Null => Map::new(),
            _ => return Err(ApiError::new(ErrorKind::BadArguments, "arguments must be a JSON object")),
        };
        obj.insert("command".into(), Value::String(name.into()));
        let bad = |e: serde_json::Error| ApiError::new(ErrorKind::BadArguments, format!("{name}: {e}"));
        match tool.source {
            Source::App => self.run_app(serde_json::from_value(Value::Object(obj)).map_err(bad)?),
            Source::Gallery => self.run_gallery(serde_json::from_value(Value::Object(obj)).map_err(bad)?),
            Source::Document => {
                if name == "add_annotation" {
                    self.apply_house_defaults(&mut obj);
                }
                // Labels in a gallery entry fall back to the gallery's template.
                if name == "set_label_template" && !obj.contains_key("default") && self.current_entry().is_some() {
                    let house = self.gallery.as_ref().and_then(|g| g.session.gallery.house.label_template.clone());
                    obj.insert("default".into(), json!(house));
                }
                // A split's new track gets the next free id.
                if name == "fix_track"
                    && let Some(fix) = obj.get_mut("fix").and_then(Value::as_object_mut)
                    && fix.get("kind").and_then(Value::as_str) == Some("split")
                    && fix.get("new").and_then(Value::as_u64).unwrap_or(0) == 0
                {
                    let next = self.clip_data()?.next_track();
                    fix.insert("new".into(), json!(next));
                }
                let cmd: Command = serde_json::from_value(Value::Object(obj)).map_err(bad)?;
                let mutates = cmd.mutates();
                let history = matches!(cmd, Command::Undo | Command::Redo);
                let clip_frame = self.session.doc.clip.as_ref().map(|c| c.frame);
                let before = (clip_frame.is_some() && mutates).then(|| self.session.doc.clone());
                let shown = self.clip.as_ref().map(|c| c.data.clone());
                let resp = self.session.dispatch(cmd)?;
                // In a clip: undo keeps the frame shown; edits attach drawings to players; hand
                // fixes to the players rebuild the tracks and move what follows them.
                if let Some(f) = clip_frame
                    && self.session.doc.clip.is_some()
                    && let Ok(data) = self.clip_data()
                {
                    let fixes = |d: &Document| d.clip.as_ref().map(|c| c.fixes.clone());
                    if history {
                        clip::show_frame(&mut self.session.doc, &data, f);
                    } else if let (Some(b), Some(old)) = (&before, &shown)
                        && fixes(b) != fixes(&self.session.doc)
                    {
                        clip::refix(b, &mut self.session.doc, old, &data);
                    } else if let Some(b) = &before {
                        clip::update_followers(b, &mut self.session.doc, &data);
                    }
                }
                let changed = match &resp {
                    Response::History { changed, .. } => *changed,
                    _ => mutates,
                };
                let image = if changed && preview && self.config.preview_width > 0 && self.session.doc.media.is_some() { self.preview(None, false).ok() } else { None };
                Ok(Output { value: serde_json::to_value(&resp).map_err(failed)?, image })
            }
        }
    }

    /// Runs `{"command": name, ...}` objects in order. All or nothing: if one fails, the project
    /// is put back as it was and the error says which one.
    pub fn call_batch(&mut self, items: Vec<Value>, preview: bool) -> Result<Vec<Value>, (usize, ApiError)> {
        let backup = (self.session.clone(), self.project.clone(), self.saved.clone(), self.gallery.clone());
        let mut out = Vec::new();
        let mut last_image = None;
        for (i, item) in items.into_iter().enumerate() {
            let result = split_command(item).and_then(|(name, args)| self.call(&name, args, false));
            match result {
                Ok(o) => {
                    out.push(o.value);
                    last_image = o.image.or(last_image);
                }
                Err(e) => {
                    (self.session, self.project, self.saved, self.gallery) = backup;
                    return Err((i, e));
                }
            }
        }
        if preview && self.config.preview_width > 0 && self.session.doc.media.is_some() {
            last_image = self.preview(None, false).ok().or(last_image);
        }
        if let Some(img) = last_image {
            out.push(json!({"preview": {"mime": img.mime, "bytes": img.data.len()}}));
        }
        Ok(out)
    }

    fn run_app(&mut self, cmd: AppCommand) -> Result<Output, ApiError> {
        match cmd {
            AppCommand::NewProject { image, path, calibrate, discard_changes } => {
                self.leave_current(discard_changes)?;
                let image_path = absolute(Path::new(&image));
                let size = image::image_dimensions(&image_path).map_err(|e| ApiError::new(ErrorKind::NotFound, format!("{}: {e}", image_path.display())))?;
                let project = match path {
                    Some(p) => absolute(Path::new(&p)),
                    None => {
                        let stem = image_path.file_stem().and_then(|s| s.to_str()).unwrap_or("frame");
                        image_path.with_file_name(format!("{stem}.fnotes.json"))
                    }
                };
                let doc = Document { media: Some(Media { path: image_path.display().to_string(), kind: MediaKind::Image, frame_time: None, source: None }), ..Document::default() };
                self.session = Session::new(doc);
                self.project = Some(project.clone());
                self.saved = None;
                let mut value = json!({"project": project.display().to_string(), "frame": image_path.display().to_string(), "size": [size.0, size.1]});
                let mut image = None;
                if calibrate {
                    match self.calibrate(true) {
                        Ok(out) => {
                            value["calibration"] = out.value;
                            image = out.image;
                        }
                        Err(e) => value["calibration"] = json!({"error": e.message}),
                    }
                }
                if image.is_none() {
                    image = self.preview(None, false).ok();
                }
                Ok(Output { value, image })
            }
            AppCommand::OpenProject { path, discard_changes } => {
                let path = absolute(Path::new(&path));
                if self.project.as_deref() == Some(path.as_path()) {
                    // Reopening the current project reloads it from disk.
                    self.check_unsaved(discard_changes)?;
                    self.open(&path)?;
                } else {
                    self.switch_to(&path, discard_changes)?;
                }
                let image = self.preview(None, false).ok();
                Ok(Output { value: self.info(), image })
            }
            AppCommand::SaveProject { path } => {
                let path = self.save(path.map(|p| absolute(Path::new(&p))).as_deref())?;
                Ok(Output { value: json!({"saved": path.display().to_string()}), image: None })
            }
            AppCommand::ProjectInfo => Ok(Output { value: self.info(), image: None }),
            AppCommand::Calibrate { lines } => self.calibrate(lines),
            AppCommand::DetectPlayers { sam } => self.detect_players(sam),
            AppCommand::Render { path, max_width, show_ids } => {
                let rendered = self.render_full()?;
                let mut value = json!({"size": [rendered.image.width(), rendered.image.height()]});
                if !rendered.skipped.is_empty() {
                    value["skipped"] = rendered.skipped.iter().map(|s| json!({"id": s.id, "reason": s.reason})).collect();
                }
                if !self.font_problems.is_empty() {
                    value["fonts_missing"] = json!(self.font_problems);
                }
                if let Some(p) = path {
                    let p = absolute(Path::new(&p));
                    rendered.image.save(&p).map_err(|e| failed(format!("writing {}: {e}", p.display())))?;
                    value["written"] = Value::String(p.display().to_string());
                }
                // No preview when previews are off and none was asked for (batch runs).
                let width = max_width.unwrap_or(self.config.preview_width);
                let image = match (width, show_ids) {
                    (0, _) => None,
                    (w, true) => Some(self.preview(Some(w), true)?),
                    (w, false) => Some(encode_preview(&rendered.image, w)?),
                };
                Ok(Output { value, image })
            }
            AppCommand::PixelToPitch { points, height } => {
                let cam = self.camera()?;
                let out: Vec<Value> = points
                    .iter()
                    .map(|p| match cam.unproject_to_height(Point2::new(p[0], p[1]), height) {
                        Some(w) => json!([round2(w.x), round2(w.y)]),
                        None => Value::Null,
                    })
                    .collect();
                Ok(Output { value: json!({"points": out, "note": "null: above the horizon"}), image: None })
            }
            AppCommand::PitchToPixel { points, height } => {
                let cam = self.camera()?;
                let out: Vec<Value> = points
                    .iter()
                    .map(|p| match cam.project(&Point3::new(p[0], p[1], height)) {
                        Some(px) => json!([round2(px.x), round2(px.y)]),
                        None => Value::Null,
                    })
                    .collect();
                Ok(Output { value: json!({"points": out, "note": "null: behind the camera"}), image: None })
            }
            AppCommand::LoadMatch { path, scope } => self.load_match(&path, scope),
            AppCommand::MatchInfo => self.match_info(),
            AppCommand::UnlinkMatch { scope } => self.unlink_match(scope),
            AppCommand::ParseRoster { text } => Ok(Output { value: crate::matches::parse_roster(&text), image: None }),
            AppCommand::SetRoster { side, players, name, code, kit, scope } => self.set_roster(side, name, code, kit, players, scope),
            AppCommand::LabelPlayer { id, template, text, style } => self.label_player(&id, template, text, style),
            AppCommand::InstallFont { family } => self.install_font(&family),
            AppCommand::CameraInfo => self.camera_info(),
            AppCommand::AdjustCamera { edits } => self.adjust_camera(&edits),
            AppCommand::ExportWeb { path, single_file, text, format, max_width, title } => self.export_web(path, single_file, text, format, max_width, title),
            AppCommand::ListFonts => self.list_fonts(),
            AppCommand::FindShot { video, frame, before, after } => {
                let video = absolute(Path::new(&video));
                let probe = football_notes_media::probe(&video).map_err(|e| ApiError::new(ErrorKind::NotFound, e.to_string()))?;
                let (from, to) = clip::find_shot(&video, probe.fps, frame, before, after).map_err(|e| failed(format!("{e:#}")))?;
                Ok(Output { value: json!({"from": from, "to": to, "frames": to - from + 1, "seconds": round2((to - from + 1) as f64 / probe.fps), "fps": probe.fps}), image: None })
            }
            AppCommand::MakeClip { video, from, to, path, discard_changes } => {
                self.check_unsaved(discard_changes || self.current_entry().is_some())?;
                let video = absolute(Path::new(&video));
                let fail = |e: anyhow::Error| failed(format!("{e:#}"));
                self.need_models()?;
        let an = clip::detect(&video, from, to, &self.config.models, self.config.providers, &mut |_| true).map_err(fail)?;
                let (data, report) = clip::solve(&video, &an, &mut |_| true).map_err(fail)?;
                let data_path = clip::data_file(&video, from, to);
                data.save(&data_path).map_err(fail)?;
                let mut out = self.open_clip(&data_path, path.map(|p| absolute(Path::new(&p))), discard_changes)?;
                out.value["report"] = json!(report);
                Ok(out)
            }
            AppCommand::OpenClip { data, path, discard_changes } => self.open_clip(&absolute(Path::new(&data)), path.map(|p| absolute(Path::new(&p))), discard_changes),
            AppCommand::ClipFrame { frame } => self.clip_frame(frame),
            AppCommand::ClipInfo => self.clip_info(),
            AppCommand::TrackCandidates { track } => self.track_candidates(track),
            AppCommand::RetrackClip => self.retrack_clip(),
            AppCommand::FollowPlayer { id, track, from_here, stop, points, point } => match point {
                Some(i) => self.follow_point(&id, i, track, from_here, stop),
                None => self.follow_player(&id, track, from_here, stop, points),
            },
            AppCommand::ExportClip { path, from, to } => self.export_clip(path, from, to),
        }
    }

    /// The open clip's data, loaded once and kept.
    pub fn clip_data(&mut self) -> Result<Arc<ClipData>, ApiError> {
        let path = self.session.doc.clip_data_path(self.project.as_deref()).ok_or_else(|| invalid("the project is not a clip: make one with make_clip"))?;
        if self.clip.as_ref().is_none_or(|c| c.path != path) {
            let data = Arc::new(ClipData::load(&path).map_err(|e| ApiError::new(ErrorKind::NotFound, format!("{e:#}")))?);
            let video = self.media_path().unwrap_or_else(|| PathBuf::from(&data.video));
            let frames = clip::Frames::new(video, &data);
            self.clip = Some(ClipCache { path, raw: data.clone(), fixes: Vec::new(), data, frames });
        }
        let fixes = self.session.doc.clip.as_ref().map(|c| c.fixes.clone()).unwrap_or_default();
        let cache = self.clip.as_mut().expect("just loaded");
        if cache.fixes != fixes {
            cache.data = Arc::new(cache.raw.with_fixes(&fixes));
            cache.fixes = fixes;
        }
        Ok(cache.data.clone())
    }

    fn open_clip(&mut self, data_path: &Path, project: Option<PathBuf>, discard: bool) -> Result<Output, ApiError> {
        let data = ClipData::load(data_path).map_err(|e| ApiError::new(ErrorKind::NotFound, format!("{e:#}")))?;
        self.leave_current(discard)?;
        let project = project.unwrap_or_else(|| {
            let name = data_path.file_name().and_then(|n| n.to_str()).unwrap_or("clip");
            data_path.with_file_name(format!("{}.fnotes.json", name.trim_end_matches(".json").trim_end_matches(".clip")))
        });
        let doc = Document {
            media: Some(Media { path: data.video.clone(), kind: MediaKind::Video, frame_time: None, source: None }),
            teams: data.teams.clone(),
            clip: Some(football_notes_core::document::Clip { data: data_path.display().to_string(), from: data.from, to: data.to, fps: data.fps, frame: 0, fixes: Vec::new() }),
            ..Document::default()
        };
        self.session = Session::new(doc);
        self.project = Some(project.clone());
        self.saved = None;
        self.clip = None;
        let data = self.clip_data()?;
        clip::show_frame(&mut self.session.doc, &data, 0);
        let mut value = self.clip_summary(&data);
        value["project"] = json!(project.display().to_string());
        let image = if self.config.preview_width > 0 { self.preview(None, true).ok() } else { None };
        Ok(Output { value, image })
    }

    fn clip_summary(&self, data: &ClipData) -> Value {
        let c = self.session.doc.clip.as_ref().expect("a clip");
        json!({
            "video": data.video,
            "from": c.from,
            "to": c.to,
            "fps": c.fps,
            "frames": c.len(),
            "frame": c.frame,
            "time": round2(c.time(c.frame) * 100.0) / 100.0,
            "players_followed": data.tracks.len(),
        })
    }

    fn clip_frame(&mut self, frame: usize) -> Result<Output, ApiError> {
        let data = self.clip_data()?;
        clip::show_frame(&mut self.session.doc, &data, frame);
        // The saved copy moves too, so moving through the clip is not an unsaved change.
        if let Some(s) = self.saved.as_mut()
            && s.clip.is_some()
        {
            clip::show_frame(s, &data, frame);
        }
        let c = self.session.doc.clip.as_ref().expect("a clip");
        let value = json!({"frame": c.frame, "frames": c.len(), "video_frame": c.from + c.frame as u64, "time": c.time(c.frame)});
        let image = if self.config.preview_width > 0 { self.preview(None, false).ok() } else { None };
        Ok(Output { value, image })
    }

    fn clip_info(&mut self) -> Result<Output, ApiError> {
        let data = self.clip_data()?;
        let doc = &self.session.doc;
        let frame = doc.clip.as_ref().expect("a clip").frame;
        let cam = data.cameras[frame];
        let tracks: Vec<Value> = data
            .tracks
            .iter()
            .map(|t| {
                let now = t.at(frame);
                let detection = doc.detections.iter().find(|d| d.id == format!("t{}", t.id)).map(|d| d.id.clone());
                json!({
                    "track": t.id,
                    "team": t.team,
                    "frames": [t.start, t.end() - 1],
                    "pitch": now.map(|p| [round2(p[0]), round2(p[1])]),
                    "pixel": now.and_then(|p| cam?.project(&Point3::new(p[0], p[1], 0.0))).map(|q| [round2(q.x), round2(q.y)]),
                    "detection": detection,
                })
            })
            .collect();
        let following: Vec<Value> = doc
            .annotations
            .iter()
            .filter_map(|a| {
                if !a.follow.is_empty() {
                    Some(json!({"id": a.id, "type": a.shape.type_name(), "follow": a.follow, "track_now": football_notes_core::annotation::track_at(&a.follow, frame)}))
                } else if !a.follow_points.is_empty() {
                    let now: Vec<_> = a.follow_points.iter().map(|s| football_notes_core::annotation::track_at(s, frame)).collect();
                    Some(json!({"id": a.id, "type": a.shape.type_name(), "follow_points": a.follow_points, "tracks_now": now}))
                } else {
                    None
                }
            })
            .collect();
        let mut value = self.clip_summary(&data);
        value["camera_position"] = json!(data.camera_position.map(round2));
        value["tracks"] = json!(tracks);
        value["following"] = json!(following);
        value["fixes"] = json!(doc.clip.as_ref().map(|c| c.fixes.clone()).unwrap_or_default());
        Ok(Output { value, image: None })
    }

    fn follow_player(&mut self, id: &str, track: Option<u32>, from_here: bool, stop: bool, points: bool) -> Result<Output, ApiError> {
        let data = self.clip_data()?;
        let frame = self.session.doc.clip.as_ref().expect("a clip").frame;
        let a = self.session.doc.annotation(id).ok_or_else(|| ApiError::new(ErrorKind::NotFound, format!("no drawing {id}")))?.clone();
        if matches!(a.shape, Shape::Cone(_)) && !stop {
            return Err(invalid("a vision cone stays where it is drawn: it shows where a player looked at that moment"));
        }
        if points && !stop {
            if a.space != Space::Pitch || a.pins().len() < 2 {
                return Err(invalid("only a drawing on the pitch with several points follows point by point"));
            }
            let each = clip::players_at_pins(&a, &data, frame);
            if each.iter().all(Vec::is_empty) {
                return Err(invalid("none of the drawing's points is on a followed player in this frame"));
            }
            self.session.dispatch(Command::UpdateAnnotation { id: id.into(), patch: json!({"follow": [], "follow_points": each}) })?;
            return Ok(Output { value: json!({"id": id, "follow_points": each}), image: None });
        }
        let follow = if stop {
            Vec::new()
        } else {
            let t = match track {
                Some(t) => data.track(t).map(|t| t.id).ok_or_else(|| invalid(format!("no player track {t}: clip_info lists them")))?,
                None => {
                    let p = a.anchor().filter(|_| a.space == Space::Pitch).ok_or_else(|| invalid("pass a track: the drawing has no point on the pitch"))?;
                    data.nearest_track(frame, p, 4.0).ok_or_else(|| invalid("no followed player near the drawing in this frame: pass a track"))?
                }
            };
            let mut f = if from_here { a.follow.iter().copied().filter(|s| s.from < frame).collect() } else { Vec::new() };
            f.push(football_notes_core::annotation::FollowSpan { from: if f.is_empty() { 0 } else { frame }, track: t });
            f
        };
        // A drawing follows as a whole or point by point, not both.
        self.session.dispatch(Command::UpdateAnnotation { id: id.into(), patch: json!({"follow": follow, "follow_points": []}) })?;
        // Route trails that followed the same player as the drawing change with it.
        let doc = &mut self.session.doc;
        if !stop && !matches!(a.shape, Shape::Trail(_)) {
            for t in doc.annotations.iter_mut().filter(|t| matches!(t.shape, Shape::Trail(_)) && !a.follow.is_empty() && t.follow == a.follow) {
                t.follow = follow.clone();
            }
        }
        clip::show_frame(doc, &data, frame);
        Ok(Output { value: json!({"id": id, "follow": follow}), image: None })
    }

    /// One point of a drawing with several points: onto a player and following them, or left
    /// on the pitch.
    fn follow_point(&mut self, id: &str, i: usize, track: Option<u32>, from_here: bool, stop: bool) -> Result<Output, ApiError> {
        let data = self.clip_data()?;
        let frame = self.session.doc.clip.as_ref().expect("a clip").frame;
        let mut a = self.session.doc.annotation(id).ok_or_else(|| ApiError::new(ErrorKind::NotFound, format!("no drawing {id}")))?.clone();
        let pins = a.pins();
        if a.space != Space::Pitch || pins.len() < 2 {
            return Err(invalid("only a drawing on the pitch with several points has points of its own to follow: use follow_player without point"));
        }
        let p = *pins.get(i).ok_or_else(|| invalid(format!("the drawing has {} points (0 to {})", pins.len(), pins.len() - 1)))?;
        let mut each = if a.follow_points.len() == pins.len() { a.follow_points.clone() } else { vec![Vec::new(); pins.len()] };
        if stop {
            each[i].clear();
        } else {
            let t = match track {
                Some(t) => data.track(t).map(|t| t.id).ok_or_else(|| invalid(format!("no player track {t}: clip_info lists them")))?,
                None => data.nearest_track(frame, p, 4.0).ok_or_else(|| invalid("no followed player near that point in this frame: pass a track"))?,
            };
            let spans = &mut each[i];
            if !from_here {
                spans.clear();
            }
            spans.retain(|s| s.from < frame);
            spans.push(football_notes_core::annotation::FollowSpan { from: if spans.is_empty() { 0 } else { frame }, track: t });
            // Onto the player's feet, where it will stay.
            if let Some(q) = data.follow_position(spans, frame) {
                let mut steps = vec![[0.0, 0.0]; pins.len()];
                steps[i] = [q[0] - p[0], q[1] - p[1]];
                a.move_pins(&steps);
            }
        }
        if each.iter().all(Vec::is_empty) {
            each.clear();
        }
        a.follow = Vec::new();
        a.follow_points = each.clone();
        self.session.dispatch(Command::ReplaceAnnotation { annotation: a })?;
        Ok(Output { value: json!({"id": id, "point": i, "follow_points": each}), image: None })
    }

    fn track_candidates(&mut self, id: u32) -> Result<Output, ApiError> {
        let data = self.clip_data()?;
        let frame = self.session.doc.clip.as_ref().expect("a clip").frame;
        let t = data.track(id).ok_or_else(|| invalid(format!("no player track {id}: clip_info lists them")))?;
        let d = |p: P2, q: P2| (p[0] - q[0]).hypot(p[1] - q[1]);
        let secs = |frames: usize| round2(frames as f64 / data.fps);
        let mut join: Vec<(f64, Value)> = data
            .tracks
            .iter()
            .filter(|o| o.id != id && o.team == t.team)
            .filter_map(|o| {
                // Before it or after it, overlapping a little at most.
                let (gap, dist, when) = if o.end() <= t.start + 10 && o.start < t.start {
                    (t.start.saturating_sub(o.end()), d(o.held(t.start), t.path[0]), "before")
                } else if o.start + 10 >= t.end() && o.end() > t.end() {
                    (o.start.saturating_sub(t.end()), d(o.path[0], t.held(t.end())), "after")
                } else {
                    return None;
                };
                (dist <= 8.0 + 0.15 * gap as f64).then(|| (dist + 0.02 * gap as f64, json!({"track": o.id, "team": o.team, "frames": [o.start, o.end() - 1], "when": when, "gap_seconds": secs(gap), "distance": round2(dist)})))
            })
            .collect();
        join.sort_by(|a, b| a.0.total_cmp(&b.0));
        let here = t.at(frame);
        let mut swap: Vec<(f64, Value)> = match here {
            Some(p) => data
                .tracks
                .iter()
                .filter(|o| o.id != id)
                .filter_map(|o| Some((d(o.at(frame)?, p), o)))
                .filter(|(dist, _)| *dist <= 4.0)
                .map(|(dist, o)| (dist, json!({"track": o.id, "team": o.team, "distance": round2(dist)})))
                .collect(),
            None => Vec::new(),
        };
        swap.sort_by(|a, b| a.0.total_cmp(&b.0));
        let take = |v: Vec<(f64, Value)>| v.into_iter().take(4).map(|x| x.1).collect::<Vec<_>>();
        Ok(Output { value: json!({"track": id, "team": t.team, "frames": [t.start, t.end() - 1], "frame": frame, "join": take(join), "swap": take(swap)}), image: None })
    }

    fn retrack_clip(&mut self) -> Result<Output, ApiError> {
        let old = self.clip_data()?;
        let path = self.clip.as_ref().expect("loaded").path.clone();
        let mut raw = (*self.clip.as_ref().expect("loaded").raw).clone();
        let before_tracks = raw.tracks.len();
        let map = raw.retrack();
        raw.save(&path).map_err(|e| ApiError::new(ErrorKind::Failed, format!("{e:#}")))?;
        let before = self.session.doc.clone();
        let mut doc = before.clone();
        let mut moved = 0;
        for a in &mut doc.annotations {
            for s in a.follow.iter_mut().chain(a.follow_points.iter_mut().flatten()) {
                if let Some(&n) = map.get(&s.track) {
                    moved += usize::from(n != s.track);
                    s.track = n;
                }
            }
        }
        let cleared = doc.clip.as_ref().map_or(0, |c| c.fixes.len());
        if let Some(c) = doc.clip.as_mut() {
            c.fixes.clear();
        }
        self.clip = None;
        self.session = Session::new(doc);
        let data = self.clip_data()?;
        clip::refix(&before, &mut self.session.doc, &old, &data);
        let n = data.len();
        Ok(Output {
            value: json!({"tracks_before": before_tracks, "tracks": data.tracks.len(), "whole_clip_tracks": data.tracks.iter().filter(|t| t.start == 0 && t.end() == n).count(), "drawings_moved_to_new_ids": moved, "fixes_cleared": cleared}),
            image: None,
        })
    }

    fn export_clip(&mut self, path: Option<String>, from: Option<usize>, to: Option<usize>) -> Result<Output, ApiError> {
        let data = self.clip_data()?;
        let base = self.project.clone().or_else(|| self.media_path()).ok_or_else(|| invalid("the project has no file"))?;
        let out = match path {
            Some(p) => absolute(Path::new(&p)),
            None => {
                let name = base.file_name().and_then(|n| n.to_str()).unwrap_or("clip").trim_end_matches(".json").trim_end_matches(".fnotes").to_string();
                base.with_file_name(format!("{name}.mp4"))
            }
        };
        let video = self.media_path().ok_or_else(|| invalid("the clip has no video"))?;
        self.ensure_fonts(None);
        let doc = self.session.doc.clone();
        let fonts = self.fonts.get_or_insert_with(crate::fonts::load);
        let t = Instant::now();
        let range = (from.unwrap_or(0), to.unwrap_or(data.len() - 1));
        clip::export(&doc, &data, &video, &out, Some(range), fonts, &mut |_, _| true).map_err(|e| failed(format!("{e:#}")))?;
        Ok(Output { value: json!({"written": out.display().to_string(), "frames": range.1.min(data.len() - 1) + 1 - range.0, "seconds": round2(t.elapsed().as_secs_f64())}), image: None })
    }

    pub(crate) fn check_unsaved(&self, discard: bool) -> Result<(), ApiError> {
        if self.unsaved() && !discard {
            return Err(ApiError::new(ErrorKind::Conflict, "the open project has unsaved changes: save_project first, or pass discard_changes"));
        }
        Ok(())
    }

    pub(crate) fn info(&self) -> Value {
        let doc = &self.session.doc;
        json!({
            "project": self.project.as_ref().map(|p| p.display().to_string()),
            "frame": self.media_path().map(|p| p.display().to_string()),
            "size": doc.calibration.as_ref().map(|c| c.image_size),
            "calibrated": doc.calibration.is_some(),
            "rms_error": doc.calibration.as_ref().map(|c| round2(c.rms_error)),
            "pitch": [doc.pitch.length, doc.pitch.width],
            "annotations": doc.annotations.len(),
            "people": doc.detections.iter().filter(|d| d.class == Class::Person).count(),
            "ball": doc.detections.iter().any(|d| d.class == Class::Ball),
            "teams": doc.teams.iter().map(|t| json!({"id": t.id, "name": t.name, "kit": t.kit})).collect::<Vec<_>>(),
            "occlusion": doc.occlusion,
            "clip": doc.clip.as_ref().map(|c| json!({"from": c.from, "to": c.to, "fps": c.fps, "frames": c.len(), "frame": c.frame})),
            "can_undo": self.session.can_undo(),
            "can_redo": self.session.can_redo(),
            "unsaved_changes": self.unsaved(),
        })
    }

    fn media_path(&self) -> Option<PathBuf> {
        self.session.doc.media_path(self.project.as_deref())
    }

    fn camera(&self) -> Result<football_notes_core::Camera, ApiError> {
        self.session.doc.calibration.as_ref().map(|c| c.camera).ok_or_else(|| invalid("the frame is not calibrated: run calibrate first"))
    }

    /// The project's frame, loaded once and kept.
    pub(crate) fn frame(&mut self) -> Result<&RgbaImage, ApiError> {
        let media = self.session.doc.media.as_ref().ok_or_else(|| invalid("the project has no frame: start with new_project"))?;
        if media.kind == MediaKind::Video {
            let Some(c) = self.session.doc.clip.as_ref() else { return Err(invalid("a video project needs a clip: make one with make_clip")) };
            let (i, n) = (c.frame, c.from + c.frame as u64);
            let key = PathBuf::from(format!("{}#{n}", self.media_path().expect("media present").display()));
            if self.frame.as_ref().is_none_or(|f| f.path != key) {
                self.clip_data()?;
                let image = self.clip.as_mut().expect("loaded").frames.get(i).map_err(|e| failed(format!("{e:#}")))?;
                self.frame = Some(Frame { path: key, image });
            }
            return Ok(&self.frame.as_ref().expect("just loaded").image);
        }
        let path = self.media_path().expect("media present");
        if self.frame.as_ref().is_none_or(|f| f.path != path) {
            let image = image::open(&path).map_err(|e| ApiError::new(ErrorKind::NotFound, format!("reading {}: {e}", path.display())))?.to_rgba8();
            self.frame = Some(Frame { path, image });
        }
        Ok(&self.frame.as_ref().expect("just loaded").image)
    }

    fn runtime(models: &mut Models) -> Result<&Runtime, ApiError> {
        if models.rt.is_none() {
            models.rt = Some(Runtime::new().map_err(failed)?);
        }
        Ok(models.rt.as_ref().expect("just made"))
    }

    /// An error saying how to get the AI models, when any is missing.
    fn need_models(&self) -> Result<(), ApiError> {
        let missing = crate::fetch::missing(&self.config.models);
        if missing.is_empty() {
            return Ok(());
        }
        Err(failed(format!(
            "the AI models aren't downloaded yet ({} missing from {}). The app offers to download them ({}); from the command line: football-notes models --download",
            missing.len(),
            self.config.models.display(),
            crate::fetch::megabytes(crate::fetch::bytes(&missing))
        )))
    }

    pub(crate) fn calibrate(&mut self, lines: bool) -> Result<Output, ApiError> {
        self.need_models()?;
        let rgb = image::DynamicImage::ImageRgba8(self.frame()?.clone()).to_rgb8();
        if self.models.calib.is_none() {
            let dir = self.config.models.join("pnlcalib");
            let rt = Self::runtime(&mut self.models)?;
            self.models.calib = Some(PnlCalib::load(rt, &dir, self.config.providers).map_err(|e| failed(format!("loading the pitch model from {}: {e}", dir.display())))?);
        }
        let net = self.models.calib.as_mut().expect("loaded");
        let t = Instant::now();
        let det = net.detect(&rgb).map_err(failed)?;
        let cal = calibrate::calibrate(&det, rgb.dimensions(), calibrate::Options { refine_with_lines: lines, ..calibrate::Options::default() })
            .map_err(|e| invalid(format!("pitch not found: {e}")))?;
        let calibration = calibrate::to_document(&det, &cal, rgb.dimensions(), "pnlcalib");
        self.session.dispatch(Command::SetCalibration { calibration: Some(calibration) })?;
        let value = json!({
            "rms_error": round2(cal.rms_error),
            "keypoints": det.keypoints.len(),
            "lines": det.lines.len(),
            "camera_position": [round2(cal.camera.center.x), round2(cal.camera.center.y), round2(cal.camera.center.z)],
            "ms": t.elapsed().as_millis() as u64,
        });
        let mut pm = pixmap_from_image(self.frame()?);
        debug::draw_pitch(&mut pm, &cal.camera, 2.0, [255, 230, 0, 230]);
        let image = if self.config.preview_width > 0 { encode_preview(&image_from_pixmap(&pm), self.config.preview_width).ok() } else { None };
        Ok(Output { value, image })
    }

    pub(crate) fn detect_players(&mut self, sam: bool) -> Result<Output, ApiError> {
        self.need_models()?;
        let rgb = image::DynamicImage::ImageRgba8(self.frame()?.clone()).to_rgb8();
        if self.models.players.is_none() {
            let dir = self.config.models.clone();
            let rt = Self::runtime(&mut self.models)?;
            self.models.players = Some(Players::load(rt, &dir, self.config.providers).map_err(|e| failed(format!("loading the player models from {}: {e}", dir.display())))?);
        }
        let net = self.models.players.as_mut().expect("loaded");
        let cam = football_notes_render::flatten::camera_for(&self.session.doc, rgb.dimensions());
        let t = Instant::now();
        let opts = football_notes_vision::players::Options { sam: sam && net.has_sam(), ..Default::default() };
        let mut found = net.detect(&rgb, cam.as_ref(), &opts).map_err(failed)?;
        keep_manual_fixes(&self.session.doc.detections, &mut found);
        // Kit colours: the frame's own, else the gallery's house teams.
        let kits = if self.session.doc.teams.is_empty() { self.house_teams() } else { self.session.doc.teams.clone() };
        let teams = football_notes_vision::teams::assign(&rgb, &mut found, &kits, &Default::default());
        self.session.dispatch(Command::SetDetections { detections: found, teams: Some(teams) })?;
        let mut value = summary(&self.session.doc);
        value["ms"] = json!(t.elapsed().as_millis() as u64);
        if !opts.sam {
            value["masks"] = json!(if sam { "yolo (SAM 2.1 not found)" } else { "yolo" });
        }
        let image = if self.config.preview_width > 0 { self.preview(None, true).ok() } else { None };
        Ok(Output { value, image })
    }

    pub(crate) fn render_full(&mut self) -> Result<football_notes_render::Rendered, ApiError> {
        self.render_doc(None)
    }

    fn render_doc(&mut self, doc: Option<&Document>) -> Result<football_notes_render::Rendered, ApiError> {
        self.frame()?;
        self.ensure_fonts(doc);
        let frame = &self.frame.as_ref().expect("loaded").image;
        let doc = doc.unwrap_or(&self.session.doc);
        let fonts = self.fonts.get_or_insert_with(crate::fonts::load);
        let mask = occlusion_mask(doc, frame);
        Ok(render_document(doc, frame, mask.as_ref(), fonts))
    }

    /// The frame's size in pixels.
    pub fn frame_size(&mut self) -> Result<(u32, u32), ApiError> {
        Ok(self.frame()?.dimensions())
    }

    /// The frame with every drawing, at full size (what `render` writes).
    pub fn render_image(&mut self) -> Result<RgbaImage, ApiError> {
        Ok(self.render_full()?.image)
    }

    /// The frame alone, without drawings.
    fn export_web(
        &mut self,
        path: Option<String>,
        single_file: bool,
        text: football_notes_render::svg::TextMode,
        format: Option<football_notes_core::gallery::ImageFormat>,
        max_width: Option<u32>,
        title: Option<String>,
    ) -> Result<Output, ApiError> {
        let single = single_file || path.as_deref().is_some_and(|p| p.to_lowercase().ends_with(".html") || p.to_lowercase().ends_with(".htm"));
        let base = self.project.clone().or_else(|| self.media_path()).ok_or_else(|| invalid("the project has no frame: start with new_project"))?;
        let stem = base.file_name().and_then(|n| n.to_str()).unwrap_or("picture").trim_end_matches(".json").trim_end_matches(".fnotes").to_string();
        let stem = std::path::Path::new(&stem).file_stem().and_then(|s| s.to_str()).unwrap_or("picture").to_string();
        let out = match path {
            Some(p) => absolute(Path::new(&p)),
            None if single => base.with_file_name(format!("{stem}.html")),
            None => base.with_file_name(format!("{stem}-web")),
        };
        // A gallery entry brings its caption and alt text.
        let (mut alt, mut caption) = (String::new(), String::new());
        if let (Some(id), Some(g)) = (self.current_entry(), &self.gallery)
            && let Some(e) = g.session.gallery.entries.iter().find(|e| e.id == id)
        {
            (alt, caption) = (e.alt.clone(), e.caption.clone());
        }
        let title = title.unwrap_or_else(|| stem.clone());
        let opts = crate::web::WebOptions { text, format: format.unwrap_or(football_notes_core::gallery::ImageFormat::Jpeg), max_width, ..Default::default() };
        let parts = self.web_parts(&opts)?;
        let written = if single { crate::web::write_single(self, &parts, &out, &title, &alt, &caption)? } else { crate::web::write_bundle(&parts, &out, &title, &alt, &caption)? };
        let mut value = json!({
            "path": out.display().to_string(),
            "files": written.files.iter().map(|f| f.display().to_string()).collect::<Vec<_>>(),
            "written": written.changed,
            "fonts": parts.fonts().iter().map(|(f, w, i)| json!({"family": f, "weight": w, "italic": i, "google": crate::fonts::cached_faces(f).is_some()})).collect::<Vec<_>>(),
            "cutout": parts.cutout.is_some(),
        });
        if !parts.skipped.is_empty() {
            value["skipped"] = json!(parts.skipped);
        }
        Ok(Output { value, image: None })
    }

    pub(crate) fn frame_rgb(&mut self) -> Result<image::RgbImage, ApiError> {
        Ok(image::DynamicImage::ImageRgba8(self.frame()?.clone()).to_rgb8())
    }

    /// The fonts drawings use: the system's and the downloaded Google Fonts.
    pub fn fonts(&mut self) -> &mut Fonts {
        self.fonts.get_or_insert_with(crate::fonts::load)
    }

    /// Before drawing `doc`: every font family its drawings (and the house style) name is
    /// loaded, from the cache or downloaded from Google Fonts.
    pub(crate) fn ensure_fonts(&mut self, doc: Option<&Document>) {
        let mut families = std::collections::BTreeSet::new();
        let anns = serde_json::to_value(&doc.unwrap_or(&self.session.doc).annotations).unwrap_or_default();
        crate::fonts::families_in(&anns, &mut families);
        if let Some(g) = &self.gallery {
            crate::fonts::families_in(&serde_json::to_value(&g.session.gallery.house.styles).unwrap_or_default(), &mut families);
        }
        if families.is_empty() {
            return;
        }
        let fonts = self.fonts.get_or_insert_with(crate::fonts::load);
        crate::fonts::ensure(fonts, &families, &mut self.font_tried, &mut self.font_problems);
    }

    pub fn frame_image(&mut self) -> Result<RgbaImage, ApiError> {
        Ok(self.frame()?.clone())
    }

    /// The drawings flattened to frame pixels, in paint order: for hit-testing and outlines.
    pub fn flattened(&mut self) -> Result<Vec<football_notes_render::prim::Group>, ApiError> {
        let size = self.frame_size()?;
        self.ensure_fonts(None);
        let fonts = self.fonts.get_or_insert_with(crate::fonts::load);
        let (mut layers, _) = football_notes_render::flatten::flatten_document(&self.session.doc, size, fonts);
        layers.sort_by_key(|(layer, _)| *layer); // stable: document order within a layer
        Ok(layers.into_iter().map(|(_, g)| g).collect())
    }

    /// `doc`'s drawings (screen space, no players) over `base`.
    pub(crate) fn draw_overlay(&mut self, doc: &Document, base: &RgbaImage) -> RgbaImage {
        self.ensure_fonts(Some(doc));
        let fonts = self.fonts.get_or_insert_with(crate::fonts::load);
        render_document(doc, base, None, fonts).image
    }

    /// A small JPEG of the current picture; with `ids`, each detection's id is written above it.
    pub fn preview(&mut self, max_width: Option<u32>, ids: bool) -> Result<Image, ApiError> {
        let rendered = if ids {
            let doc = with_id_tags(&self.session.doc);
            self.render_doc(Some(&doc))?
        } else {
            self.render_full()?
        };
        encode_preview(&rendered.image, max_width.unwrap_or(self.config.preview_width).max(64))
    }

    /// The full-size render as PNG bytes.
    pub fn render_png(&mut self) -> Result<Vec<u8>, ApiError> {
        let rendered = self.render_full()?;
        let mut out = std::io::Cursor::new(Vec::new());
        rendered.image.write_to(&mut out, image::ImageFormat::Png).map_err(failed)?;
        Ok(out.into_inner())
    }
}

/// `{"command": "x", ...}` → ("x", the rest).
pub fn split_command(item: Value) -> Result<(String, Value), ApiError> {
    let Value::Object(mut m) = item else {
        return Err(ApiError::new(ErrorKind::BadArguments, "each command must be an object with a \"command\" field"));
    };
    match m.remove("command") {
        Some(Value::String(name)) => Ok((name, Value::Object(m))),
        _ => Err(ApiError::new(ErrorKind::BadArguments, "missing \"command\" field")),
    }
}

/// A copy of the document with a small screen label above each detection, on top of everything.
fn with_id_tags(doc: &Document) -> Document {
    let mut out = doc.clone();
    let style = Style {
        color: Color::rgba(0, 0, 0, 0),
        width: 1.0,
        shadow: false,
        fill: Some(Color::rgba(0, 0, 0, 170)),
        font: Font { size: 17.0, weight: 700, ..Font::default() },
        text_color: Color::WHITE,
        ..Style::default()
    };
    for d in &doc.detections {
        let colour = d.team.as_ref().and_then(|t| doc.teams.iter().find(|x| &x.id == t)).and_then(|t| t.kit.first().copied());
        let text_color = match (d.role, colour) {
            (Role::Other | Role::Referee, _) => Color::rgb(255, 120, 255),
            (_, Some(c)) => Color { a: 255, ..c },
            _ => Color::WHITE,
        };
        out.annotations.push(Annotation {
            id: format!("__id_{}", d.id),
            layer: Layer::Top,
            space: Space::Screen,
            hidden: false,
            follow: Vec::new(),
            follow_points: Vec::new(),
            style: Style { text_color, ..style.clone() },
            shape: Shape::Label(Label {
                text: d.id.clone(),
                target: [(d.bbox[0] + d.bbox[2]) / 2.0, d.bbox[1]],
                offset: [0.0, -13.0],
                pointer: false,
                frame: LabelFrame::Box,
                gap: 0.0,
                on_grass: false,
                angle_deg: 0.0,
                grass_size: 2.4,
                roster_id: None,
            }),
        });
    }
    out
}

pub(crate) fn encode_preview(img: &RgbaImage, max_width: u32) -> Result<Image, ApiError> {
    let small = if img.width() > max_width {
        let h = (img.height() as f64 * max_width as f64 / img.width() as f64).round().max(1.0) as u32;
        image::imageops::resize(img, max_width, h, image::imageops::FilterType::Triangle)
    } else {
        img.clone()
    };
    let rgb = image::DynamicImage::ImageRgba8(small).to_rgb8();
    let mut out = std::io::Cursor::new(Vec::new());
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 85).encode_image(&rgb).map_err(failed)?;
    Ok(Image { data: out.into_inner(), mime: "image/jpeg" })
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// Absolute, without Windows' verbatim prefix, so project files stay readable.
pub(crate) fn absolute(p: &Path) -> PathBuf {
    let abs = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    let s = abs.display().to_string();
    match s.strip_prefix(r"\\?\") {
        Some(rest) => PathBuf::from(rest),
        None => abs,
    }
}
