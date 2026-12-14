//! The project document (`*.fnotes.json`).

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::annotation::Annotation;
use crate::camera::Camera;
use crate::fixture::Match;
use crate::players::{Detection, Occlusion, Team};

pub const FORMAT_VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    #[default]
    Image,
    Video,
}

/// The frame being marked up. Referenced by path, never embedded.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Media {
    pub path: String,
    #[serde(default)]
    pub kind: MediaKind,
    /// Seconds into a video.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_time: Option<f64>,
    /// The video an image was grabbed from (at `frame_time`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PitchSize {
    pub length: f64,
    pub width: f64,
}

impl Default for PitchSize {
    fn default() -> Self {
        PitchSize { length: crate::pitch::LENGTH, width: crate::pitch::WIDTH }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Calibration {
    /// Which model or tool produced it (`pnlcalib`, `manual`).
    pub model: String,
    /// Pixel size of the frame the camera belongs to.
    pub image_size: [u32; 2],
    pub camera: Camera,
    /// RMS keypoint error in pixels.
    #[serde(default)]
    pub rms_error: f64,
    /// The pitch keypoints the model found, with any moved by hand.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub points: Vec<CalPoint>,
    /// The pitch lines the model found, with any ends moved by hand.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lines: Vec<CalLine>,
    /// Pitch markings dragged by hand onto where they really are.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pins: Vec<CalPin>,
}

impl Calibration {
    pub fn new(model: &str, image_size: [u32; 2], camera: Camera, rms_error: f64) -> Calibration {
        Calibration { model: model.into(), image_size, camera, rms_error, points: Vec::new(), lines: Vec::new(), pins: Vec::new() }
    }
}

/// A pitch keypoint (`pitch::keypoint` id) seen in the frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct CalPoint {
    pub id: usize,
    /// Where it is (pixels): where the model found it, or where it was moved to.
    pub image: [f64; 2],
    /// Where the model found it.
    pub detected: [f64; 2],
    /// The fit uses it. The automatic fit leaves out points that disagree with the rest; a
    /// point moved by hand is always used.
    #[serde(default = "yes")]
    pub used: bool,
}

impl CalPoint {
    pub fn moved(&self) -> bool {
        self.image != self.detected
    }
}

/// A pitch line (`pitch::line` id) seen in the frame, as a segment.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct CalLine {
    pub id: usize,
    pub a: [f64; 2],
    pub b: [f64; 2],
    pub detected: [[f64; 2]; 2],
    #[serde(default = "yes")]
    pub used: bool,
}

impl CalLine {
    pub fn moved(&self) -> bool {
        [self.a, self.b] != self.detected
    }
}

/// A hand fix: pitch marking `marking` (`pitch::marking_polylines` index) passes through
/// `image`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct CalPin {
    pub marking: usize,
    pub image: [f64; 2],
}

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Document {
    pub version: u32,
    #[serde(default)]
    pub media: Option<Media>,
    #[serde(default)]
    pub pitch: PitchSize,
    #[serde(default)]
    pub calibration: Option<Calibration>,
    #[serde(default)]
    pub annotations: Vec<Annotation>,
    #[serde(default = "default_theme")]
    pub theme: String,
    /// People and the ball found in the frame.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub detections: Vec<Detection>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub teams: Vec<Team>,
    #[serde(default)]
    pub occlusion: Occlusion,
    /// The match this frame comes from: teams, kits and line-ups.
    #[serde(rename = "match", default, skip_serializing_if = "Option::is_none")]
    pub fixture: Option<Match>,
    /// What player labels say (see `fixture::label_text`); the gallery's, or
    /// `({shirtNumber}) {matchName}`, when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label_template: Option<String>,
    /// Set when the project is a clip: a stretch of the video in `media`, drawn on frame by frame.
    /// The calibration, detections and drawings are then those of the frame shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip: Option<Clip>,
}

/// A stretch of a video, one camera shot, drawn on frame by frame. What the models found in each
/// frame (cameras, players and their tracks) is kept in the `data` file next to the project.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Clip {
    /// The clip's data file (`*.clip.json`), relative to the project's folder when relative.
    pub data: String,
    /// First and last video frame of the clip (both included).
    pub from: u64,
    pub to: u64,
    /// Frames per second.
    pub fps: f64,
    /// The frame shown, counted from `from`.
    #[serde(default)]
    pub frame: usize,
    /// Corrections to the players followed, in order (see [`TrackFix`]); the clip's tracks are
    /// rebuilt with them from the people found in each frame.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fixes: Vec<TrackFix>,
}

/// A correction to who is who in a clip, where the tracking got it wrong.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TrackFix {
    /// Track `track` is the player of track `into` (the tracking lost them and started again):
    /// its frames become `into`'s, and drawings that followed it follow `into`.
    Join { track: u32, into: u32 },
    /// From clip frame `from` on, tracks `a` and `b` swapped players: they are exchanged there.
    Swap { a: u32, b: u32, from: usize },
    /// From clip frame `from` on, track `track` is someone else: that part becomes track `new`.
    Split { track: u32, from: usize, new: u32 },
}

impl Clip {
    /// Frames in the clip.
    pub fn len(&self) -> usize {
        (self.to.saturating_sub(self.from) + 1) as usize
    }

    pub fn is_empty(&self) -> bool {
        false
    }

    /// Seconds into the video of clip frame `i`.
    pub fn time(&self, i: usize) -> f64 {
        (self.from + i as u64) as f64 / self.fps
    }
}

fn default_theme() -> String {
    "classic".into()
}

impl Default for Document {
    fn default() -> Self {
        Document {
            version: FORMAT_VERSION,
            media: None,
            pitch: PitchSize::default(),
            calibration: None,
            annotations: Vec::new(),
            theme: default_theme(),
            detections: Vec::new(),
            teams: Vec::new(),
            occlusion: Occlusion::default(),
            fixture: None,
            label_template: None,
            clip: None,
        }
    }
}

fn resolve(path: &str, project_file: Option<&Path>) -> std::path::PathBuf {
    let p = Path::new(path);
    match project_file.and_then(Path::parent) {
        Some(dir) if p.is_relative() => dir.join(p),
        _ => p.to_path_buf(),
    }
}

#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    #[error("reading {0}: {1}")]
    Io(String, std::io::Error),
    #[error("parsing {0}: {1}")]
    Json(String, serde_json::Error),
    #[error("{0}: format version {1} is newer than this build understands ({FORMAT_VERSION})")]
    TooNew(String, u32),
}

impl Document {
    pub fn load(path: &Path) -> Result<Document, LoadError> {
        let name = path.display().to_string();
        let text = std::fs::read_to_string(path).map_err(|e| LoadError::Io(name.clone(), e))?;
        let doc: Document = serde_json::from_str(&text).map_err(|e| LoadError::Json(name.clone(), e))?;
        if doc.version > FORMAT_VERSION {
            return Err(LoadError::TooNew(name, doc.version));
        }
        Ok(doc)
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let text = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        std::fs::write(path, text + "\n")
    }

    /// The media path, resolved against the project file's folder when relative.
    pub fn media_path(&self, project_file: Option<&Path>) -> Option<std::path::PathBuf> {
        Some(resolve(&self.media.as_ref()?.path, project_file))
    }

    /// The clip's data file, resolved against the project file's folder when relative.
    pub fn clip_data_path(&self, project_file: Option<&Path>) -> Option<std::path::PathBuf> {
        Some(resolve(&self.clip.as_ref()?.data, project_file))
    }

    pub fn detection(&self, id: &str) -> Option<&Detection> {
        self.detections.iter().find(|d| d.id == id)
    }

    pub fn annotation(&self, id: &str) -> Option<&Annotation> {
        self.annotations.iter().find(|a| a.id == id)
    }
}
