//! Fixing the camera by hand: move the keypoints or line ends the model found, or drag a pitch
//! marking onto where it really is; the camera is refitted from the one in use after every fix.

use football_notes_core::command::Command;
use football_notes_core::document::{CalPin, Calibration};
use football_notes_core::pitch;
use football_notes_vision::calibrate;
use football_notes_vision::pnlcalib::{Detections, Keypoint, Line};
use nalgebra::Point2;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::app::{ApiError, App, Output, invalid};

/// A pitch marking by its number in `pitch::MARKING_NAMES` or by name ("Near touchline").
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum MarkingRef {
    Index(usize),
    Name(String),
}

impl MarkingRef {
    fn index(&self) -> Result<usize, ApiError> {
        match self {
            MarkingRef::Index(i) if *i < pitch::MARKING_NAMES.len() => Ok(*i),
            MarkingRef::Name(n) => pitch::MARKING_NAMES
                .iter()
                .position(|m| m.eq_ignore_ascii_case(n.trim()))
                .ok_or_else(|| invalid(format!("no pitch marking called {n:?}; they are: {}", pitch::MARKING_NAMES.join(", ")))),
            MarkingRef::Index(i) => Err(invalid(format!("pitch marking {i} does not exist (0–{})", pitch::MARKING_NAMES.len() - 1))),
        }
    }
}

/// One hand fix to the camera. Positions are frame pixels.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum CameraEdit {
    /// Moves keypoint `id` (as listed by `camera_info`) to where it really is.
    MovePoint { id: usize, to: [f64; 2] },
    /// Puts keypoint `id` back where the model found it.
    ResetPoint { id: usize },
    /// Moves one end (`end` 0 or 1) of the detected line `id`.
    MoveLineEnd { id: usize, end: usize, to: [f64; 2] },
    /// Puts the detected line `id` back where the model found it.
    ResetLine { id: usize },
    /// Says that a pitch marking passes through `at`: drag a line that is slightly off onto the
    /// real one (two pins along a line fix it best).
    Pin { marking: MarkingRef, at: [f64; 2] },
    /// Moves pin `index` (0-based, in `camera_info` order).
    MovePin { index: usize, to: [f64; 2] },
    /// Removes pin `index`.
    Unpin { index: usize },
    /// Undoes every hand fix: back to the automatic fit of what the model found.
    ResetAll,
}

fn apply(cal: &mut Calibration, e: &CameraEdit) -> Result<(), ApiError> {
    let point = |cal: &mut Calibration, id: usize| -> Result<usize, ApiError> {
        cal.points.iter().position(|p| p.id == id).ok_or_else(|| invalid(format!("keypoint {id} was not found in this frame")))
    };
    let line = |cal: &mut Calibration, id: usize| -> Result<usize, ApiError> {
        cal.lines.iter().position(|l| l.id == id).ok_or_else(|| invalid(format!("line {id} was not found in this frame")))
    };
    let pin = |cal: &Calibration, index: usize| -> Result<usize, ApiError> {
        (index < cal.pins.len()).then_some(index).ok_or_else(|| invalid(format!("there is no pin {index} ({} pins)", cal.pins.len())))
    };
    match e {
        CameraEdit::MovePoint { id, to } => {
            let i = point(cal, *id)?;
            cal.points[i].image = *to;
        }
        CameraEdit::ResetPoint { id } => {
            let i = point(cal, *id)?;
            cal.points[i].image = cal.points[i].detected;
        }
        CameraEdit::MoveLineEnd { id, end, to } => {
            let i = line(cal, *id)?;
            match end {
                0 => cal.lines[i].a = *to,
                1 => cal.lines[i].b = *to,
                _ => return Err(invalid("end is 0 or 1")),
            }
        }
        CameraEdit::ResetLine { id } => {
            let i = line(cal, *id)?;
            [cal.lines[i].a, cal.lines[i].b] = cal.lines[i].detected;
        }
        CameraEdit::Pin { marking, at } => cal.pins.push(CalPin { marking: marking.index()?, image: *at }),
        CameraEdit::MovePin { index, to } => {
            let i = pin(cal, *index)?;
            cal.pins[i].image = *to;
        }
        CameraEdit::Unpin { index } => {
            let i = pin(cal, *index)?;
            cal.pins.remove(i);
        }
        CameraEdit::ResetAll => {
            for p in &mut cal.points {
                p.image = p.detected;
            }
            for l in &mut cal.lines {
                [l.a, l.b] = l.detected;
            }
            cal.pins.clear();
        }
    }
    Ok(())
}

/// The automatic fit of what the model found (no hand fixes), when the points are kept.
fn automatic(cal: &Calibration) -> Option<Calibration> {
    let size = (cal.image_size[0], cal.image_size[1]);
    let det = Detections {
        keypoints: cal.points.iter().map(|p| Keypoint { id: p.id, pos: Point2::new(p.detected[0], p.detected[1]), score: 1.0, from_lines: false }).collect(),
        lines: cal.lines.iter().map(|l| Line { id: l.id, a: Point2::new(l.detected[0][0], l.detected[0][1]), b: Point2::new(l.detected[1][0], l.detected[1][1]), score: [1.0; 2] }).collect(),
    };
    let fit = calibrate::calibrate(&det, size, calibrate::Options::default()).ok()?;
    Some(calibrate::to_document(&det, &fit, size, &cal.model))
}

/// What the camera fit looks like: error, keypoints and lines with how far each is from where
/// the camera puts it, and the pins.
pub fn describe(cal: &Calibration) -> Value {
    let to_1080 = 1080.0 / cal.image_size[1] as f64;
    let cam = &cal.camera;
    let r1 = |v: f64| (v * 10.0).round() / 10.0;
    let markings = pitch::marking_polylines();
    let points: Vec<Value> = cal
        .points
        .iter()
        .map(|p| {
            let off = pitch::keypoint(p.id).and_then(|w| cam.project(&w)).map(|q| r1((q - Point2::new(p.image[0], p.image[1])).norm()));
            json!({"id": p.id, "at": [r1(p.image[0]), r1(p.image[1])], "used": p.used || p.moved(), "moved": p.moved(), "off_px": off})
        })
        .collect();
    let lines: Vec<Value> = cal
        .lines
        .iter()
        .map(|l| {
            let name = pitch::MARKING_NAMES.get(l.id - 1).copied().unwrap_or("?");
            json!({"id": l.id, "name": name, "ends": [[r1(l.a[0]), r1(l.a[1])], [r1(l.b[0]), r1(l.b[1])]], "used": l.used || l.moved(), "moved": l.moved()})
        })
        .collect();
    let pins: Vec<Value> = cal
        .pins
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let off = markings.get(p.marking).and_then(|m| calibrate::marking_distance(cam, m, Point2::new(p.image[0], p.image[1]))).map(|d| r1(d.abs()));
            json!({"index": i, "marking": pitch::MARKING_NAMES.get(p.marking), "at": [r1(p.image[0]), r1(p.image[1])], "off_px": off})
        })
        .collect();
    json!({
        "model": cal.model,
        "rms_error": r1(cal.rms_error),
        "rms_error_1080p": r1(cal.rms_error * to_1080),
        "camera": {"position_m": [r1(cam.center.x), r1(cam.center.y), r1(cam.center.z)], "focal_px": cam.focal.round()},
        "points": points,
        "lines": lines,
        "pins": pins,
        "hand_fixes": cal.points.iter().filter(|p| p.moved()).count() + cal.lines.iter().filter(|l| l.moved()).count() + cal.pins.len(),
    })
}

impl App {
    fn calibration(&self) -> Result<Calibration, ApiError> {
        self.session.doc.calibration.clone().ok_or_else(|| invalid("no camera yet: run calibrate first"))
    }

    pub(crate) fn camera_info(&self) -> Result<Output, ApiError> {
        let cal = self.calibration()?;
        let mut v = describe(&cal);
        if cal.points.is_empty() && cal.lines.is_empty() {
            v["note"] = json!("this camera was found before keypoints were kept: run calibrate again to see and move them; pins work either way");
        }
        Ok(Output { value: v, image: None })
    }

    pub(crate) fn adjust_camera(&mut self, edits: &[CameraEdit]) -> Result<Output, ApiError> {
        let mut cal = self.calibration()?;
        for e in edits {
            apply(&mut cal, e)?;
        }
        let reset = matches!(edits.last(), Some(CameraEdit::ResetAll));
        let fitted = if reset && let Some(auto) = automatic(&cal) {
            auto
        } else {
            let size = (cal.image_size[0], cal.image_size[1]);
            let (camera, rms) = calibrate::refit(&cal.camera, &cal, size).ok_or_else(|| invalid("no sensible camera fits that: move it again, or undo"))?;
            Calibration { camera, rms_error: rms, ..cal }
        };
        self.session.dispatch(Command::SetCalibration { calibration: Some(fitted.clone()) })?;
        Ok(Output { value: describe(&fitted), image: None })
    }
}
