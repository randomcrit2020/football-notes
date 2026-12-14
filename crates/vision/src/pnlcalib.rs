//! PnLCalib keypoint and line detectors: preprocessing, heatmap decoding and keypoint completion.
//!
//! The networks are PnLCalib's HRNetV2-W48 models (Gutiérrez-Pérez & Agudo, arXiv:2404.08401;
//! weights CC BY 4.0), exported to ONNX by `tools/export/export_pnlcalib.py`. The decoding here
//! reproduces the original Python post-processing so results match the reference outputs.

use std::path::Path;

use image::{RgbImage, imageops::FilterType};
use nalgebra::Point2;
use ort::session::Session;
use ort::value::Tensor;
use serde::Serialize;

use crate::runtime::{Provider, Runtime};
use crate::{Error, Result};

pub const INPUT_W: usize = 960;
pub const INPUT_H: usize = 540;
const HEAT_W: usize = INPUT_W / 2;
const HEAT_H: usize = INPUT_H / 2;
pub const KEYPOINT_CHANNELS: usize = 57;
pub const LINE_CHANNELS: usize = 23;
pub const KEYPOINT_THRESHOLD: f32 = 0.3434;
pub const LINE_THRESHOLD: f32 = 0.7867;

/// A detected keypoint (1–57) or a completed one (1–30 from line intersections, 58–72 auxiliary).
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Keypoint {
    pub id: usize,
    /// Position in source-image pixels.
    pub pos: Point2<f64>,
    pub score: f32,
    /// True when derived from two detected lines instead of the keypoint heatmap.
    pub from_lines: bool,
}

/// A detected line (1–23): its two visible extremities in source-image pixels.
#[derive(Clone, Copy, Debug, Serialize, serde::Deserialize)]
pub struct Line {
    pub id: usize,
    pub a: Point2<f64>,
    pub b: Point2<f64>,
    pub score: [f32; 2],
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Detections {
    pub keypoints: Vec<Keypoint>,
    pub lines: Vec<Line>,
}

pub struct PnlCalib {
    keypoints: Session,
    lines: Session,
    pub provider: Provider,
}

impl PnlCalib {
    /// Loads `pnlcalib_kp.onnx` and `pnlcalib_lines.onnx` from `dir`.
    pub fn load(rt: &Runtime, dir: &Path, providers: &[Provider]) -> Result<PnlCalib> {
        let (keypoints, provider) = rt.session(&dir.join("pnlcalib_kp.onnx"), providers)?;
        let (lines, _) = rt.session(&dir.join("pnlcalib_lines.onnx"), &[provider])?;
        Ok(PnlCalib { keypoints, lines, provider })
    }

    pub fn detect(&mut self, frame: &RgbImage) -> Result<Detections> {
        let input = preprocess(frame);
        let kp_heat = run(&mut self.keypoints, &input, KEYPOINT_CHANNELS + 1)?;
        let line_heat = run(&mut self.lines, &input, LINE_CHANNELS + 1)?;
        let raw_kp = decode_keypoints(&kp_heat, KEYPOINT_THRESHOLD);
        let raw_lines = decode_lines(&line_heat, LINE_THRESHOLD);
        let completed = complete_keypoints(&raw_kp, &raw_lines);
        let (sx, sy) = (frame.width() as f64 / INPUT_W as f64, frame.height() as f64 / INPUT_H as f64);
        let scale = |p: Point2<f64>| Point2::new(p.x * sx, p.y * sy);
        Ok(Detections {
            keypoints: completed.into_iter().map(|k| Keypoint { pos: scale(k.pos), ..k }).collect(),
            lines: raw_lines.into_iter().map(|l| Line { a: scale(l.a), b: scale(l.b), ..l }).collect(),
        })
    }
}

/// RGB, resized to 960×540, CHW float in 0..1 (the models apply no further normalization).
pub fn preprocess(frame: &RgbImage) -> Vec<f32> {
    let resized = if frame.dimensions() == (INPUT_W as u32, INPUT_H as u32) {
        frame.clone()
    } else {
        image::imageops::resize(frame, INPUT_W as u32, INPUT_H as u32, FilterType::Triangle)
    };
    let plane = INPUT_W * INPUT_H;
    let mut out = vec![0f32; 3 * plane];
    for (i, px) in resized.pixels().enumerate() {
        for c in 0..3 {
            out[c * plane + i] = px[c] as f32 / 255.0;
        }
    }
    out
}

fn run(session: &mut Session, input: &[f32], channels: usize) -> Result<Vec<f32>> {
    let tensor = Tensor::from_array(([1usize, 3, INPUT_H, INPUT_W], input.to_vec())).map_err(|e| Error::Runtime(e.to_string()))?;
    let outputs = session.run(ort::inputs!["image" => tensor]).map_err(|e| Error::Runtime(e.to_string()))?;
    let (shape, data) = outputs["heatmaps"].try_extract_tensor::<f32>().map_err(|e| Error::Runtime(e.to_string()))?;
    let dims: Vec<i64> = shape.iter().copied().collect();
    if dims != [1, channels as i64, HEAT_H as i64, HEAT_W as i64] {
        return Err(Error::Output(format!("heatmaps shape {dims:?}")));
    }
    Ok(data.to_vec())
}

/// Local maxima over a 3×3 window. `pad` is the value assumed outside the heatmap: PnLCalib
/// pads keypoint heatmaps with 1.0 (so border pixels never win) and line heatmaps with -inf.
fn peaks(channel: &[f32], pad: f32, k: usize) -> Vec<(usize, usize, f32)> {
    let (w, h) = (HEAT_W, HEAT_H);
    // Separable 3×3 max filter: horizontal pass, then vertical.
    let mut row_max = vec![0f32; w * h];
    for r in 0..h {
        let row = &channel[r * w..(r + 1) * w];
        for c in 0..w {
            let left = if c > 0 { row[c - 1] } else { pad };
            let right = if c + 1 < w { row[c + 1] } else { pad };
            row_max[r * w + c] = row[c].max(left).max(right);
        }
    }
    let mut best: Vec<(usize, usize, f32)> = Vec::with_capacity(k + 1);
    for r in 0..h {
        for c in 0..w {
            let up = if r > 0 { row_max[(r - 1) * w + c] } else { pad.max(row_max[r * w + c]) };
            let down = if r + 1 < h { row_max[(r + 1) * w + c] } else { pad.max(row_max[r * w + c]) };
            let pooled = row_max[r * w + c].max(up).max(down);
            let v = channel[r * w + c];
            // Non-maxima are zeroed before top-k in the original, so they can only fill empty slots.
            let score = if v >= pooled { v } else { 0.0 };
            if best.len() < k || score > best[best.len() - 1].2 {
                best.push((r, c, score));
                best.sort_by(|a, b| b.2.total_cmp(&a.2));
                best.truncate(k);
            }
        }
    }
    best
}

fn channel(heat: &[f32], i: usize) -> &[f32] {
    &heat[i * HEAT_H * HEAT_W..(i + 1) * HEAT_H * HEAT_W]
}

/// Keypoints from the first 57 channels, positions in 960×540 input pixels.
pub fn decode_keypoints(heat: &[f32], threshold: f32) -> Vec<Keypoint> {
    (0..KEYPOINT_CHANNELS)
        .filter_map(|i| {
            let (r, c, s) = peaks(channel(heat, i), 1.0, 1)[0];
            (s > threshold).then(|| Keypoint { id: i + 1, pos: Point2::new(c as f64 * 2.0, r as f64 * 2.0), score: s, from_lines: false })
        })
        .collect()
}

/// Line extremities from the first 23 channels (the two strongest peaks), in input pixels.
pub fn decode_lines(heat: &[f32], threshold: f32) -> Vec<Line> {
    (0..LINE_CHANNELS)
        .filter_map(|i| {
            let p = peaks(channel(heat, i), f32::NEG_INFINITY, 2);
            let pt = |(r, c, _): (usize, usize, f32)| Point2::new(c as f64 * 2.0, r as f64 * 2.0);
            (p[0].2 > threshold && p[1].2 > threshold).then(|| Line { id: i + 1, a: pt(p[0]), b: pt(p[1]), score: [p[0].2, p[1].2] })
        })
        .collect()
}

/// Line ids (1-based, see `football_notes_core::pitch::LINES`) whose intersection gives keypoints
/// 1–30, in order.
const KEYPOINT_FROM_LINES: [(usize, usize); 30] = [
    (17, 15), (17, 13), (16, 17), (15, 3), (3, 2), (6, 5), (16, 6), (15, 20), (20, 19), (23, 22),
    (16, 23), (7, 9), (15, 9), (16, 11), (10, 11), (7, 8), (15, 8), (16, 12), (10, 12), (15, 18),
    (18, 19), (21, 22), (16, 21), (15, 1), (1, 2), (5, 4), (16, 4), (15, 14), (14, 13), (14, 16),
];

/// Line pairs giving auxiliary keypoints 58–72. (The original defines a 16th pair, for 73, but
/// its loop stops one short; kept identical.)
const AUX_FROM_LINES: [(usize, usize); 15] = [
    (19, 17), (2, 17), (5, 17), (22, 17), (19, 3), (6, 22), (20, 2), (23, 5), (18, 2), (21, 5),
    (19, 1), (22, 4), (19, 14), (2, 14), (5, 14),
];

/// Intersection of the lines through each pair of points, as PnLCalib computes it (least-squares
/// line per pair, nudged to avoid vertical lines).
fn intersect(a: &Line, b: &Line) -> Point2<f64> {
    let fit = |l: &Line| {
        let (x1, y1, x2, y2) = (l.a.x, l.a.y, l.b.x + 1e-7, l.b.y);
        let slope = (y2 - y1) / (x2 - x1);
        let intercept = (y1 + y2) / 2.0 - slope * (x1 + x2) / 2.0;
        (slope, intercept)
    };
    let (m1, b1) = fit(a);
    let (m2, b2) = fit(b);
    let x = (b2 - b1) / (m1 - m2 + 1e-7);
    Point2::new(x, m1 * x + b1)
}

/// Adds keypoints 1–30 missing from the heatmaps (when both their lines were found) and the
/// auxiliary keypoints, keeping only those inside the 960×540 input.
pub fn complete_keypoints(keypoints: &[Keypoint], lines: &[Line]) -> Vec<Keypoint> {
    let line = |id: usize| lines.iter().find(|l| l.id == id);
    let inside = |p: &Point2<f64>| p.x > 0.0 && p.x < INPUT_W as f64 && p.y > 0.0 && p.y < INPUT_H as f64;
    let mut out: Vec<Keypoint> = keypoints.to_vec();
    for (i, &(la, lb)) in KEYPOINT_FROM_LINES.iter().enumerate() {
        let id = i + 1;
        if keypoints.iter().any(|k| k.id == id) {
            continue;
        }
        if let (Some(a), Some(b)) = (line(la), line(lb)) {
            let p = intersect(a, b);
            if inside(&p) {
                out.push(Keypoint { id, pos: Point2::new(p.x.round(), p.y.round()), score: 1.0, from_lines: true });
            }
        }
    }
    for (i, &(la, lb)) in AUX_FROM_LINES.iter().enumerate() {
        if let (Some(a), Some(b)) = (line(la), line(lb)) {
            let p = intersect(a, b);
            if inside(&p) {
                out.push(Keypoint { id: 58 + i, pos: Point2::new(p.x.round(), p.y.round()), score: 1.0, from_lines: true });
            }
        }
    }
    out.sort_by_key(|k| k.id);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use football_notes_core::pitch::LINES;

    #[test]
    fn line_tables_match_the_named_pairs() {
        let id = |name: &str| LINES.iter().position(|l| l.0 == name).unwrap() + 1;
        assert_eq!(KEYPOINT_FROM_LINES[0], (id("Side line top"), id("Side line left")));
        assert_eq!(KEYPOINT_FROM_LINES[11], (id("Goal left crossbar"), id("Goal left post right")));
        assert_eq!(KEYPOINT_FROM_LINES[29], (id("Side line bottom"), id("Side line right")));
        assert_eq!(AUX_FROM_LINES[5], (id("Big rect. right top"), id("Small rect. right main")));
        assert_eq!(AUX_FROM_LINES[14], (id("Big rect. right main"), id("Side line bottom")));
    }

    #[test]
    fn keypoint_peaks_ignore_the_border_and_lines_do_not() {
        let mut heat = vec![0f32; (KEYPOINT_CHANNELS + 1) * HEAT_H * HEAT_W];
        heat[0] = 0.9; // channel 0, corner pixel: suppressed by the 1.0 padding
        heat[10 * HEAT_W + 20] = 0.8;
        let kps = decode_keypoints(&heat, KEYPOINT_THRESHOLD);
        assert_eq!(kps.len(), 1);
        assert_eq!((kps[0].pos.x, kps[0].pos.y), (40.0, 20.0));

        let mut lh = vec![0f32; (LINE_CHANNELS + 1) * HEAT_H * HEAT_W];
        lh[0] = 0.95;
        lh[100 * HEAT_W + 200] = 0.9;
        let lines = decode_lines(&lh, LINE_THRESHOLD);
        assert_eq!(lines.len(), 1);
        assert_eq!((lines[0].a.x, lines[0].a.y, lines[0].b.x, lines[0].b.y), (0.0, 0.0, 400.0, 200.0));
    }

    #[test]
    fn completion_intersects_side_lines() {
        let l = |id, a: (f64, f64), b: (f64, f64)| Line { id, a: Point2::new(a.0, a.1), b: Point2::new(b.0, b.1), score: [1.0; 2] };
        // Side line top (17): y = 100; middle line (13): x = 480.
        let lines = [l(17, (100.0, 100.0), (900.0, 100.0)), l(13, (480.0, 50.0), (480.0, 500.0))];
        let out = complete_keypoints(&[], &lines);
        let k2 = out.iter().find(|k| k.id == 2).unwrap();
        assert_eq!((k2.pos.x, k2.pos.y), (480.0, 100.0));
    }
}
