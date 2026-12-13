//! People and the ball: YOLO26-seg detection, then SAM 2.1 masks prompted with the boxes.
//!
//! - YOLO26-seg (Ultralytics, AGPL-3.0), exported by `tools/export/export_yolo.py`: a 16:9
//!   frame letterboxed into 1280×736, NMS-free output of the top 1000 boxes.
//! - SAM 2.1 tiny (Meta, Apache-2.0), exported by `tools/export/export_sam2.py`. The encoder
//!   sees square tiles (two for a 16:9 frame) so distant players keep their detail; every box
//!   in a tile is decoded in one batch. YOLO's own mask is the fallback.

use std::path::Path;

use football_notes_core::camera::Camera;
use football_notes_core::pitch;
use football_notes_core::players::{Class, Detection, Mask};
use image::{RgbImage, imageops::FilterType};
use nalgebra::Point2;
use ort::session::Session;
use ort::value::Tensor;

use crate::runtime::{Provider, Runtime};
use crate::{Error, Result};

const YOLO_W: usize = 1280;
const YOLO_H: usize = 736;
const PROTO_W: usize = YOLO_W / 4;
const PROTO_H: usize = YOLO_H / 4;
const COEFS: usize = 32;
const ROW: usize = 6 + COEFS;
const PERSON: usize = 0;
const BALL: usize = 32;
const SAM_SIZE: usize = 1024;
const SAM_LOW: usize = 256;

#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub person_score: f32,
    pub ball_score: f32,
    /// Drop people standing further than this outside the pitch lines (metres), when calibrated.
    pub pitch_margin: f64,
    /// Use SAM for masks (otherwise YOLO's masks only).
    pub sam: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options { person_score: 0.25, ball_score: 0.2, pitch_margin: 4.0, sam: true }
    }
}

pub struct Players {
    yolo: Session,
    sam: Option<(Session, Session)>,
    pub provider: Provider,
}

/// A raw YOLO hit in frame pixels.
struct Hit {
    class: Class,
    score: f32,
    bbox: [f64; 4],
    mask: Option<Mask>,
}

impl Players {
    /// Loads `yolo26/yolo26l-seg.onnx` and, if present, `sam2/sam2_{encoder,decoder}.onnx`
    /// from `models`.
    pub fn load(rt: &Runtime, models: &Path, providers: &[Provider]) -> Result<Players> {
        let (yolo, provider) = rt.session(&models.join("yolo26").join("yolo26l-seg.onnx"), providers)?;
        let sam_dir = models.join("sam2");
        let sam = if sam_dir.join("sam2_encoder.onnx").is_file() {
            let (enc, _) = rt.session(&sam_dir.join("sam2_encoder.onnx"), &[provider])?;
            let (dec, _) = rt.session(&sam_dir.join("sam2_decoder.onnx"), &[provider])?;
            Some((enc, dec))
        } else {
            None
        };
        Ok(Players { yolo, sam, provider })
    }

    pub fn has_sam(&self) -> bool {
        self.sam.is_some()
    }

    /// Finds the people and the ball. With a camera, people off the pitch are dropped and each
    /// detection gets its pitch position.
    pub fn detect(&mut self, frame: &RgbImage, cam: Option<&Camera>, opts: &Options) -> Result<Vec<Detection>> {
        let mut hits = suppress_duplicates(self.yolo(frame, opts)?);
        let (w, h) = frame.dimensions();
        if let Some(cam) = cam {
            let (hx, hy) = (pitch::LENGTH / 2.0 + opts.pitch_margin, pitch::WIDTH / 2.0 + opts.pitch_margin);
            hits.retain(|d| {
                d.class == Class::Ball
                    || cam
                        .unproject_to_height(Point2::new((d.bbox[0] + d.bbox[2]) / 2.0, d.bbox[3]), 0.0)
                        .is_some_and(|p| p.x.abs() <= hx && p.y.abs() <= hy)
            });
        }
        // One ball at most: the most confident.
        if let Some(best) = hits.iter().filter(|d| d.class == Class::Ball).map(|d| d.score).reduce(f32::max) {
            let mut kept = false;
            hits.retain(|d| d.class != Class::Ball || (d.score == best && !std::mem::replace(&mut kept, true)));
        }
        if opts.sam && self.sam.is_some() {
            let boxes: Vec<[f64; 4]> = hits.iter().map(|d| d.bbox).collect();
            let masks = self.sam(frame, &boxes)?;
            for (d, m) in hits.iter_mut().zip(masks) {
                if m.is_some() {
                    d.mask = m;
                }
            }
        }
        Ok(hits
            .into_iter()
            .map(|d| {
                let foot = d.mask.as_ref().map_or([(d.bbox[0] + d.bbox[2]) / 2.0, d.bbox[3]], foot_of);
                let pitch = cam.and_then(|c| c.unproject_to_height(Point2::new(foot[0], foot[1]), 0.0)).map(|p| [p.x, p.y]);
                let bbox = [d.bbox[0].max(0.0), d.bbox[1].max(0.0), d.bbox[2].min(w as f64), d.bbox[3].min(h as f64)];
                Detection {
                    id: String::new(),
                    class: d.class,
                    score: d.score,
                    bbox,
                    foot,
                    pitch,
                    mask: d.mask,
                    team: None,
                    role: Default::default(),
                    locked: false,
                    margin: None,
                    shirt: None,
                    roster_id: None,
                }
            })
            .collect())
    }

    fn yolo(&mut self, frame: &RgbImage, opts: &Options) -> Result<Vec<Hit>> {
        let (w, h) = frame.dimensions();
        let s = (YOLO_W as f64 / w as f64).min(YOLO_H as f64 / h as f64);
        let (nw, nh) = ((w as f64 * s).round() as u32, (h as f64 * s).round() as u32);
        let (px, py) = ((YOLO_W as u32 - nw) / 2, (YOLO_H as u32 - nh) / 2);
        let resized = image::imageops::resize(frame, nw, nh, FilterType::Triangle);
        let plane = YOLO_W * YOLO_H;
        let mut input = vec![114.0 / 255.0; 3 * plane];
        for (x, y, p) in resized.enumerate_pixels() {
            let i = (y + py) as usize * YOLO_W + (x + px) as usize;
            for c in 0..3 {
                input[c * plane + i] = p[c] as f32 / 255.0;
            }
        }
        let tensor = Tensor::from_array(([1usize, 3, YOLO_H, YOLO_W], input)).map_err(rt_err)?;
        let outputs = self.yolo.run(ort::inputs!["images" => tensor]).map_err(rt_err)?;
        let (shape0, rows) = outputs["output0"].try_extract_tensor::<f32>().map_err(rt_err)?;
        let (shape1, protos) = outputs["output1"].try_extract_tensor::<f32>().map_err(rt_err)?;
        if shape0.len() != 3 || shape0[2] as usize != ROW || shape1.iter().copied().collect::<Vec<_>>() != [1, COEFS as i64, PROTO_H as i64, PROTO_W as i64] {
            return Err(Error::Output(format!("yolo shapes {shape0:?} {shape1:?}")));
        }
        let to_frame = |x: f32, y: f32| ((x as f64 - px as f64) / s, (y as f64 - py as f64) / s);
        let mut hits = Vec::new();
        for r in rows.as_chunks::<ROW>().0 {
            let (score, class) = (r[4], r[5].round() as usize);
            let class = match class {
                PERSON if score >= opts.person_score => Class::Person,
                BALL if score >= opts.ball_score => Class::Ball,
                _ => continue,
            };
            let (x0, y0) = to_frame(r[0], r[1]);
            let (x1, y1) = to_frame(r[2], r[3]);
            if x1 - x0 < 2.0 || y1 - y0 < 2.0 {
                continue;
            }
            let bbox = [x0, y0, x1, y1];
            let mask = yolo_mask(&r[6..], protos, bbox, (w, h), s, (px as f64, py as f64));
            hits.push(Hit { class, score, bbox, mask });
        }
        Ok(hits)
    }

    /// One mask per box (`None` where SAM found nothing useful).
    fn sam(&mut self, frame: &RgbImage, boxes: &[[f64; 4]]) -> Result<Vec<Option<Mask>>> {
        let (w, h) = frame.dimensions();
        let (enc, dec) = self.sam.as_mut().expect("checked by caller");
        // Square tiles of the frame's height; a box goes to the tile where it sits most centrally.
        let tiles: Vec<[u32; 4]> = if w as f64 > h as f64 * 1.2 { vec![[0, 0, h, h], [w - h, 0, h, h]] } else { vec![[0, 0, w, h]] };
        let full = [0, 0, w, h];
        let mut groups: Vec<([u32; 4], Vec<usize>)> = Vec::new();
        for (i, b) in boxes.iter().enumerate() {
            let fits = |t: &[u32; 4]| b[0] >= t[0] as f64 && b[2] <= (t[0] + t[2]) as f64 && b[1] >= t[1] as f64 && b[3] <= (t[1] + t[3]) as f64;
            let centrality = |t: &[u32; 4]| {
                let cx = (b[0] + b[2]) / 2.0 - t[0] as f64;
                cx.min(t[2] as f64 - cx)
            };
            let tile = tiles.iter().filter(|t| fits(t)).max_by(|a, b| centrality(a).total_cmp(&centrality(b))).copied().unwrap_or(full);
            match groups.iter_mut().find(|(t, _)| *t == tile) {
                Some((_, v)) => v.push(i),
                None => groups.push((tile, vec![i])),
            }
        }
        let mut out = vec![None; boxes.len()];
        for (tile, members) in groups {
            let [tx, ty, tw, th] = tile;
            let crop = image::imageops::crop_imm(frame, tx, ty, tw, th).to_image();
            let resized = image::imageops::resize(&crop, SAM_SIZE as u32, SAM_SIZE as u32, FilterType::Triangle);
            let plane = SAM_SIZE * SAM_SIZE;
            let (mean, std) = ([0.485f32, 0.456, 0.406], [0.229f32, 0.224, 0.225]);
            let mut input = vec![0f32; 3 * plane];
            for (i, p) in resized.pixels().enumerate() {
                for c in 0..3 {
                    input[c * plane + i] = (p[c] as f32 / 255.0 - mean[c]) / std[c];
                }
            }
            let tensor = Tensor::from_array(([1usize, 3, SAM_SIZE, SAM_SIZE], input)).map_err(rt_err)?;
            let feats = enc.run(ort::inputs!["image" => tensor]).map_err(rt_err)?;
            let take = |name: &str| -> Result<(Vec<i64>, Vec<f32>)> {
                let (s, d) = feats[name].try_extract_tensor::<f32>().map_err(rt_err)?;
                Ok((s.iter().copied().collect(), d.to_vec()))
            };
            let (embed, hr0, hr1) = (take("image_embed")?, take("high_res_feats_0")?, take("high_res_feats_1")?);
            let (sx, sy) = (SAM_SIZE as f64 / tw as f64, SAM_SIZE as f64 / th as f64);
            let n = members.len();
            let mut coords = Vec::with_capacity(n * 4);
            for &i in &members {
                let b = boxes[i];
                coords.extend([(b[0] - tx as f64) * sx, (b[1] - ty as f64) * sy, (b[2] - tx as f64) * sx, (b[3] - ty as f64) * sy].map(|v| v as f32));
            }
            let labels: Vec<f32> = std::iter::repeat_n([2.0f32, 3.0], n).flatten().collect();
            let as_tensor = |(shape, data): (Vec<i64>, Vec<f32>)| Tensor::from_array((shape.iter().map(|&d| d as usize).collect::<Vec<_>>(), data)).map_err(rt_err);
            let res = dec
                .run(ort::inputs![
                    "image_embed" => as_tensor(embed)?,
                    "high_res_feats_0" => as_tensor(hr0)?,
                    "high_res_feats_1" => as_tensor(hr1)?,
                    "point_coords" => Tensor::from_array(([n, 2usize, 2], coords)).map_err(rt_err)?,
                    "point_labels" => Tensor::from_array(([n, 2usize], labels)).map_err(rt_err)?,
                ])
                .map_err(rt_err)?;
            let (_, logits) = res["masks"].try_extract_tensor::<f32>().map_err(rt_err)?;
            let (_, iou) = res["iou"].try_extract_tensor::<f32>().map_err(rt_err)?;
            for (k, &i) in members.iter().enumerate() {
                if iou[k] < 0.5 {
                    continue;
                }
                let grid = &logits[k * SAM_LOW * SAM_LOW..(k + 1) * SAM_LOW * SAM_LOW];
                out[i] = sam_mask(grid, boxes[i], tile, (w, h));
            }
        }
        Ok(out)
    }
}

fn iou(a: &[f64; 4], b: &[f64; 4]) -> f64 {
    let (w, h) = ((a[2].min(b[2]) - a[0].max(b[0])).max(0.0), (a[3].min(b[3]) - a[1].max(b[1])).max(0.0));
    let inter = w * h;
    let area = |r: &[f64; 4]| (r[2] - r[0]) * (r[3] - r[1]);
    inter / (area(a) + area(b) - inter).max(1e-9)
}

/// The NMS-free head still repeats a box now and then: keep the best of near-identical boxes.
fn suppress_duplicates(mut hits: Vec<Hit>) -> Vec<Hit> {
    hits.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut kept: Vec<Hit> = Vec::new();
    for h in hits {
        if !kept.iter().any(|k| k.class == h.class && iou(&k.bbox, &h.bbox) > 0.8) {
            kept.push(h);
        }
    }
    kept
}

fn rt_err<E: std::fmt::Display>(e: E) -> Error {
    Error::Runtime(e.to_string())
}

/// The box grown by a margin and clipped to the frame, as integer pixel bounds.
fn region(b: [f64; 4], margin: f64, (w, h): (u32, u32)) -> (u32, u32, u32, u32) {
    let (mx, my) = ((b[2] - b[0]) * margin + 2.0, (b[3] - b[1]) * margin + 2.0);
    let x0 = (b[0] - mx).floor().clamp(0.0, w as f64) as u32;
    let y0 = (b[1] - my).floor().clamp(0.0, h as f64) as u32;
    let x1 = (b[2] + mx).ceil().clamp(0.0, w as f64) as u32;
    let y1 = (b[3] + my).ceil().clamp(0.0, h as f64) as u32;
    (x0, y0, x1, y1)
}

/// Bilinear sample of a row-major grid at fractional cell coordinates (edges clamped).
fn bilinear(grid: impl Fn(usize, usize) -> f32, gw: usize, gh: usize, u: f64, v: f64) -> f32 {
    let u = u.clamp(0.0, (gw - 1) as f64);
    let v = v.clamp(0.0, (gh - 1) as f64);
    let (x0, y0) = (u.floor() as usize, v.floor() as usize);
    let (x1, y1) = ((x0 + 1).min(gw - 1), (y0 + 1).min(gh - 1));
    let (fx, fy) = ((u - x0 as f64) as f32, (v - y0 as f64) as f32);
    let top = grid(x0, y0) * (1.0 - fx) + grid(x1, y0) * fx;
    let bottom = grid(x0, y1) * (1.0 - fx) + grid(x1, y1) * fx;
    top * (1.0 - fy) + bottom * fy
}

/// Tight mask from a bitmap over a region; `None` if empty.
fn tight(x0: u32, y0: u32, rw: u32, rh: u32, on: &[bool]) -> Option<Mask> {
    let (mut ax, mut ay, mut bx, mut by) = (u32::MAX, u32::MAX, 0, 0);
    for y in 0..rh {
        for x in 0..rw {
            if on[(y * rw + x) as usize] {
                ax = ax.min(x);
                ay = ay.min(y);
                bx = bx.max(x);
                by = by.max(y);
            }
        }
    }
    if ax == u32::MAX {
        return None;
    }
    let (tw, th) = (bx - ax + 1, by - ay + 1);
    let mut bits = Vec::with_capacity((tw * th) as usize);
    for y in ay..=by {
        for x in ax..=bx {
            bits.push(on[(y * rw + x) as usize]);
        }
    }
    Some(Mask::from_bitmap(x0 + ax, y0 + ay, tw, th, &bits))
}

/// YOLO mask: mask coefficients times the prototypes, upsampled bilinearly, cut to the box.
fn yolo_mask(coefs: &[f32], protos: &[f32], bbox: [f64; 4], size: (u32, u32), s: f64, (px, py): (f64, f64)) -> Option<Mask> {
    let (x0, y0, x1, y1) = region(bbox, 0.0, size);
    let (rw, rh) = (x1 - x0, y1 - y0);
    if rw == 0 || rh == 0 {
        return None;
    }
    // Proto cells covering the box, plus one around for interpolation.
    let cell = |x: f64, y: f64| ((x * s + px) / 4.0 - 0.5, (y * s + py) / 4.0 - 0.5);
    let (u0, v0) = cell(x0 as f64, y0 as f64);
    let (u1, v1) = cell(x1 as f64, y1 as f64);
    let (cu0, cv0) = ((u0.floor() as i64 - 1).max(0) as usize, (v0.floor() as i64 - 1).max(0) as usize);
    let (cu1, cv1) = ((u1.ceil() as usize + 1).min(PROTO_W - 1), (v1.ceil() as usize + 1).min(PROTO_H - 1));
    let (gw, gh) = (cu1 - cu0 + 1, cv1 - cv0 + 1);
    let mut logits = vec![0f32; gw * gh];
    for gy in 0..gh {
        for gx in 0..gw {
            let idx = (cv0 + gy) * PROTO_W + cu0 + gx;
            logits[gy * gw + gx] = (0..COEFS).map(|k| coefs[k] * protos[k * PROTO_W * PROTO_H + idx]).sum();
        }
    }
    let mut on = vec![false; (rw * rh) as usize];
    for y in 0..rh {
        for x in 0..rw {
            let (u, v) = cell(x0 as f64 + x as f64 + 0.5, y0 as f64 + y as f64 + 0.5);
            let l = bilinear(|a, b| logits[b * gw + a], gw, gh, u - cu0 as f64, v - cv0 as f64);
            on[(y * rw + x) as usize] = l > 0.0;
        }
    }
    tight(x0, y0, rw, rh, &on)
}

/// SAM mask: the 256² low-resolution logits of a tile, sampled bilinearly around the box.
fn sam_mask(logits: &[f32], bbox: [f64; 4], tile: [u32; 4], size: (u32, u32)) -> Option<Mask> {
    let [tx, ty, tw, th] = tile;
    let (x0, y0, x1, y1) = region(bbox, 0.08, size);
    let x0 = x0.max(tx);
    let y0 = y0.max(ty);
    let x1 = x1.min(tx + tw);
    let y1 = y1.min(ty + th);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let (rw, rh) = (x1 - x0, y1 - y0);
    let (kx, ky) = (SAM_LOW as f64 / tw as f64, SAM_LOW as f64 / th as f64);
    let mut on = vec![false; (rw * rh) as usize];
    for y in 0..rh {
        for x in 0..rw {
            let u = (x0 + x - tx) as f64 * kx + 0.5 * kx - 0.5;
            let v = (y0 + y - ty) as f64 * ky + 0.5 * ky - 0.5;
            on[(y * rw + x) as usize] = bilinear(|a, b| logits[b * SAM_LOW + a], SAM_LOW, SAM_LOW, u, v) > 0.0;
        }
    }
    keep_largest_blob(&mut on, rw, rh);
    tight(x0, y0, rw, rh, &on)
}

/// Removes everything but the largest 4-connected blob (bits of neighbouring players).
fn keep_largest_blob(on: &mut [bool], w: u32, h: u32) {
    let (w, h) = (w as usize, h as usize);
    let mut label = vec![0u32; on.len()];
    let mut sizes = vec![0usize];
    let mut stack = Vec::new();
    for start in 0..on.len() {
        if !on[start] || label[start] != 0 {
            continue;
        }
        let id = sizes.len() as u32;
        sizes.push(0);
        stack.push(start);
        label[start] = id;
        while let Some(i) = stack.pop() {
            sizes[id as usize] += 1;
            let (x, y) = (i % w, i / w);
            let mut visit = |j: usize| {
                if on[j] && label[j] == 0 {
                    label[j] = id;
                    stack.push(j);
                }
            };
            if x > 0 {
                visit(i - 1);
            }
            if x + 1 < w {
                visit(i + 1);
            }
            if y > 0 {
                visit(i - w);
            }
            if y + 1 < h {
                visit(i + w);
            }
        }
    }
    if sizes.len() <= 2 {
        return;
    }
    let best = (1..sizes.len()).max_by_key(|&k| sizes[k]).unwrap() as u32;
    for (b, l) in on.iter_mut().zip(&label) {
        *b = *l == best;
    }
}

/// Bottom centre of a mask: the mean x of its lowest few rows, at its lowest row.
fn foot_of(m: &Mask) -> [f64; 2] {
    let bits = m.to_bitmap();
    let rows = (m.h / 20).max(2);
    let (mut sum, mut n) = (0f64, 0usize);
    for y in m.h.saturating_sub(rows)..m.h {
        for x in 0..m.w {
            if bits[(y * m.w + x) as usize] {
                sum += x as f64;
                n += 1;
            }
        }
    }
    let cx = if n > 0 { sum / n as f64 } else { m.w as f64 / 2.0 };
    [m.x as f64 + cx + 0.5, (m.y + m.h) as f64]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn largest_blob_wins() {
        let (w, h) = (6u32, 3u32);
        #[rustfmt::skip]
        let mut on = vec![
            true, true, false, false, false, true,
            true, true, false, false, false, false,
            true, false, false, false, false, false,
        ];
        keep_largest_blob(&mut on, w, h);
        assert_eq!(on.iter().filter(|b| **b).count(), 5);
        assert!(!on[5]);
    }

    #[test]
    fn foot_is_at_the_bottom_centre() {
        let mut bits = vec![false; 4 * 10];
        for y in 0..10 {
            bits[y * 4 + 1] = true;
            bits[y * 4 + 2] = true;
        }
        let f = foot_of(&Mask::from_bitmap(100, 50, 4, 10, &bits));
        assert_eq!(f, [102.0, 60.0]);
    }
}
