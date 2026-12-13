//! What hides `under_players` drawings.
//!
//! - **Grass key:** anything on the pitch that is not grass (players, the ball, the referee, goal
//!   frames, boards, on-screen graphics). The grass colour is learned from the frame itself.
//!   White pitch markings are known from the camera and count as grass, so drawings are not cut
//!   by the lines. It fails on kits the colour of the grass.
//! - **Player masks** from the segmentation model. Their edges are a few pixels loose, so at the
//!   rim only non-grass pixels are kept; the inside is kept whole (green kits included).
//!
//! `Occlusion::Auto` uses both.

use football_notes_core::camera::Camera;
use football_notes_core::colorspace::{Grass, hsv};
use football_notes_core::document::Document;
use football_notes_core::pitch;
use football_notes_core::players::Occlusion;
use image::{GrayImage, Luma, RgbaImage};
use nalgebra::{Point2, Point3};
use tiny_skia::{LineCap, Paint, PathBuilder, Pixmap, Stroke, Transform};

use crate::flatten::camera_for;

/// The mask the document asks for (255 = in front of `under_players` drawings), or `None` when
/// nothing hides them.
pub fn occlusion_mask(doc: &Document, frame: &RgbaImage) -> Option<GrayImage> {
    let cam = camera_for(doc, frame.dimensions());
    let err = doc.calibration.as_ref().map_or(5.0, |c| c.rms_error * frame.height() as f64 / c.image_size[1] as f64);
    let has_masks = doc.detections.iter().any(|d| d.mask.is_some());
    match doc.occlusion {
        Occlusion::None => None,
        Occlusion::GrassKey => grass_key(frame, cam.as_ref(), err),
        Occlusion::Players => has_masks.then(|| player_mask(doc, frame, cam.as_ref())),
        Occlusion::Auto => {
            let key = grass_key(frame, cam.as_ref(), err);
            if !has_masks {
                return key;
            }
            let mut players = player_mask(doc, frame, cam.as_ref());
            if let Some(key) = key {
                for (p, k) in players.pixels_mut().zip(key.pixels()) {
                    p.0[0] = p.0[0].max(k.0[0]);
                }
            }
            Some(players)
        }
    }
}

/// The detections' masks, tightened at the rim to the pixels that are not grass, with a soft
/// one-pixel edge.
pub fn player_mask(doc: &Document, frame: &RgbaImage, cam: Option<&Camera>) -> GrayImage {
    let (w, h) = frame.dimensions();
    let ground = ground_mask(w, h, cam);
    let grass = learn_grass(frame, ground.as_deref());
    let mut on = vec![false; (w * h) as usize];
    for m in doc.detections.iter().filter_map(|d| d.mask.as_ref()) {
        m.for_each_on(|x, y| {
            if x < w && y < h {
                on[(y * w + x) as usize] = true;
            }
        });
    }
    let core = erode(&erode(&on, w, h), w, h);
    let mut hard = vec![false; on.len()];
    for (i, px) in frame.pixels().enumerate() {
        hard[i] = on[i] && (core[i] || grass.is_none_or(|g| g.likeness(hsv([px[0], px[1], px[2]])) < 0.5));
    }
    soften(&hard, w, h)
}

fn learn_grass(frame: &RgbaImage, ground: Option<&[bool]>) -> Option<Grass> {
    let colours: Vec<[f32; 3]> = frame.pixels().map(|p| hsv([p[0], p[1], p[2]])).collect();
    Grass::learn(&colours, |i| ground.is_none_or(|g| g[i]))
}

/// 3×3 box filter of a binary mask, as 0..255.
fn soften(m: &[bool], w: u32, h: u32) -> GrayImage {
    let (wi, hi) = (w as i64, h as i64);
    GrayImage::from_fn(w, h, |x, y| {
        let mut n = 0u32;
        for dy in -1..=1i64 {
            for dx in -1..=1i64 {
                let (xx, yy) = ((x as i64 + dx).clamp(0, wi - 1), (y as i64 + dy).clamp(0, hi - 1));
                n += m[(yy * wi + xx) as usize] as u32;
            }
        }
        Luma([(n * 255 / 9) as u8])
    })
}

/// Returns a mask with 255 where something stands in front of the grass. `None` when the frame
/// shows too little grass to learn its colour.
pub fn grass_key(frame: &RgbaImage, cam: Option<&Camera>, calibration_error_px: f64) -> Option<GrayImage> {
    let (w, h) = frame.dimensions();
    let colours: Vec<[f32; 3]> = frame.pixels().map(|p| hsv([p[0], p[1], p[2]])).collect();
    let ground = ground_mask(w, h, cam);
    let reference = Grass::learn(&colours, |i| ground.as_ref().is_none_or(|g| g[i]))?;

    let mut grass: Vec<f32> = colours.iter().map(|c| reference.likeness(*c)).collect();
    if let Some(ground) = &ground {
        for (g, on_ground) in grass.iter_mut().zip(ground) {
            if !on_ground {
                *g = 0.0;
            }
        }
    }
    if let Some(cam) = cam {
        let lines = line_zone(w, h, cam, calibration_error_px);
        for ((g, c), near_line) in grass.iter_mut().zip(&colours).zip(lines.pixels()) {
            let whitish = c[1] < 0.35 && c[2] > reference.hsv[2] * 1.05;
            if near_line.alpha() > 0 && whitish {
                *g = 1.0;
            }
        }
    }

    // Remove isolated specks (grass texture, compression noise) from the hard mask, then keep
    // the soft edge of what survives.
    let hard: Vec<bool> = grass.iter().map(|g| *g < 0.5).collect();
    let opened = dilate(&erode(&hard, w, h), w, h);
    let keep = dilate(&opened, w, h);
    let mut mask = GrayImage::new(w, h);
    for (i, px) in mask.pixels_mut().enumerate() {
        let occ = if keep[i] { 1.0 - grass[i] } else { 0.0 };
        *px = Luma([(occ.clamp(0.0, 1.0) * 255.0).round() as u8]);
    }
    Some(mask)
}

/// Pixels whose ray meets the grass inside the pitch (plus a margin); `None` without a camera.
fn ground_mask(w: u32, h: u32, cam: Option<&Camera>) -> Option<Vec<bool>> {
    let cam = cam?;
    let (hx, hy) = (pitch::LENGTH / 2.0 + 4.0, pitch::WIDTH / 2.0 + 4.0);
    let mut out = vec![false; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            if let Some(p) = cam.unproject_to_height(Point2::new(x as f64 + 0.5, y as f64 + 0.5), 0.0) {
                out[(y * w + x) as usize] = p.x.abs() <= hx && p.y.abs() <= hy;
            }
        }
    }
    Some(out)
}
/// A band around every ground marking, wide enough for the line and the calibration error.
fn line_zone(w: u32, h: u32, cam: &Camera, error_px: f64) -> Pixmap {
    let mut pm = Pixmap::new(w, h).expect("non-empty frame");
    let mut paint = Paint::default();
    paint.set_color_rgba8(255, 255, 255, 255);
    let slack = 2.0 * error_px.max(3.0);
    for line in pitch::marking_polylines().into_iter().filter(|l| l.iter().all(|p| p.z == 0.0)) {
        for seg in line.windows(2) {
            const STEPS: usize = 24;
            for i in 0..STEPS {
                let a = seg[0] + (seg[1] - seg[0]) * (i as f64 / STEPS as f64);
                let b = seg[0] + (seg[1] - seg[0]) * ((i + 1) as f64 / STEPS as f64);
                let (Some(pa), Some(pb)) = (cam.project(&a), cam.project(&b)) else { continue };
                // Pixel size of 0.3 m across the line here.
                let dir = (b - a).normalize();
                let off = Point3::new(a.x - dir.y * 0.3, a.y + dir.x * 0.3, 0.0);
                let line_px = cam.project(&off).map_or(4.0, |q| (q - pa).norm());
                let width = (2.0 * line_px + slack).min(80.0);
                let mut pb_ = PathBuilder::new();
                pb_.move_to(pa.x as f32, pa.y as f32);
                pb_.line_to(pb.x as f32, pb.y as f32);
                if let Some(path) = pb_.finish() {
                    let stroke = Stroke { width: width as f32, line_cap: LineCap::Round, ..Stroke::default() };
                    pm.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
                }
            }
        }
    }
    // The goal frame stands on the goal line but must still hide drawings behind it.
    let clear = Paint { blend_mode: tiny_skia::BlendMode::Clear, ..Paint::default() };
    for (a, b) in (1..=pitch::LINES.len()).filter_map(pitch::line).filter(|(a, b)| a.z > 0.0 || b.z > 0.0) {
        let (Some(pa), Some(pb)) = (cam.project(&a), cam.project(&b)) else { continue };
        let post_px = cam.project(&Point3::new(a.x, a.y + 0.25, a.z)).map_or(4.0, |q| (q - pa).norm());
        let mut path = PathBuilder::new();
        path.move_to(pa.x as f32, pa.y as f32);
        path.line_to(pb.x as f32, pb.y as f32);
        if let Some(path) = path.finish() {
            let stroke = Stroke { width: (2.0 * post_px + slack) as f32, line_cap: LineCap::Round, ..Stroke::default() };
            pm.stroke_path(&path, &clear, &stroke, Transform::identity(), None);
        }
    }
    pm
}

fn erode(m: &[bool], w: u32, h: u32) -> Vec<bool> {
    morph(m, w, h, true)
}

fn dilate(m: &[bool], w: u32, h: u32) -> Vec<bool> {
    morph(m, w, h, false)
}

/// 3×3 erosion (`all`) or dilation.
fn morph(m: &[bool], w: u32, h: u32, all: bool) -> Vec<bool> {
    let (w, h) = (w as i64, h as i64);
    let at = |x: i64, y: i64| m[(y.clamp(0, h - 1) * w + x.clamp(0, w - 1)) as usize];
    let mut out = vec![false; m.len()];
    for y in 0..h {
        for x in 0..w {
            let mut hit = all;
            'n: for dy in -1..=1 {
                for dx in -1..=1 {
                    if at(x + dx, y + dy) != all {
                        hit = !all;
                        break 'n;
                    }
                }
            }
            out[(y * w + x) as usize] = hit;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;
    use nalgebra::Vector2;

    #[test]
    fn players_are_masked_and_grass_is_not() {
        let cam = Camera::look_at(Point3::new(0.0, -60.0, 20.0), Point3::new(0.0, 0.0, 0.0), 1000.0, Vector2::new(480.0, 270.0));
        let mut frame = RgbaImage::from_pixel(960, 540, Rgba([58, 135, 62, 255]));
        for y in 250..300 {
            for x in 470..490 {
                frame.put_pixel(x, y, Rgba([200, 30, 40, 255]));
            }
        }
        let m = grass_key(&frame, Some(&cam), 3.0).unwrap();
        assert_eq!(m.get_pixel(480, 275).0[0], 255);
        assert_eq!(m.get_pixel(300, 400).0[0], 0);
    }

    #[test]
    fn no_grass_no_mask() {
        let frame = RgbaImage::from_pixel(64, 64, Rgba([120, 120, 120, 255]));
        assert!(grass_key(&frame, None, 3.0).is_none());
    }
}
