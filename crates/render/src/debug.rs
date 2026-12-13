//! Diagnostic overlays: the pitch template seen through a camera, detected points and lines.

use football_notes_core::camera::Camera;
use football_notes_core::pitch;
use nalgebra::Point2;
use tiny_skia::{Color, Paint, PathBuilder, Pixmap, Stroke, Transform};

fn paint(rgba: [u8; 4]) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(Color::from_rgba8(rgba[0], rgba[1], rgba[2], rgba[3]));
    p.anti_alias = true;
    p
}

fn stroke_segments(pm: &mut Pixmap, segs: &[(Point2<f64>, Point2<f64>)], width: f32, rgba: [u8; 4]) {
    let mut pb = PathBuilder::new();
    for (a, b) in segs {
        pb.move_to(a.x as f32, a.y as f32);
        pb.line_to(b.x as f32, b.y as f32);
    }
    if let Some(path) = pb.finish() {
        let stroke = Stroke { width, ..Stroke::default() };
        pm.stroke_path(&path, &paint(rgba), &stroke, Transform::identity(), None);
    }
}

/// Draws every pitch marking (lines, circle, arcs, goal frames) as the camera sees it.
pub fn draw_pitch(pm: &mut Pixmap, cam: &Camera, width: f32, rgba: [u8; 4]) {
    let mut segs = Vec::new();
    for poly in pitch::marking_polylines() {
        // Subdivide so clipping at the camera plane stays accurate for long lines.
        for pair in poly.windows(2) {
            let n = 16;
            for i in 0..n {
                let a = pair[0] + (pair[1] - pair[0]) * (i as f64 / n as f64);
                let b = pair[0] + (pair[1] - pair[0]) * ((i + 1) as f64 / n as f64);
                if let Some(s) = cam.project_segment(&a, &b) {
                    segs.push(s);
                }
            }
        }
    }
    stroke_segments(pm, &segs, width, rgba);
}

/// Small rings at image positions.
pub fn draw_points(pm: &mut Pixmap, pts: &[Point2<f64>], radius: f32, rgba: [u8; 4]) {
    let mut pb = PathBuilder::new();
    for p in pts {
        pb.push_circle(p.x as f32, p.y as f32, radius);
    }
    if let Some(path) = pb.finish() {
        pm.stroke_path(&path, &paint(rgba), &Stroke { width: 2.0, ..Stroke::default() }, Transform::identity(), None);
    }
}

pub fn draw_segments(pm: &mut Pixmap, segs: &[(Point2<f64>, Point2<f64>)], width: f32, rgba: [u8; 4]) {
    stroke_segments(pm, segs, width, rgba);
}
