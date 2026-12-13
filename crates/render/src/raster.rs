//! Paints primitives with tiny-skia and composites the layer stack:
//! frame, `under_players`, player cutout, `over_players`, `top`.

use football_notes_core::annotation::Layer;
use football_notes_core::document::Document;
use football_notes_core::style::Color;
use image::{GrayImage, RgbaImage};
use tiny_skia::{
    FillRule, GradientStop, LinearGradient, Paint, PathBuilder, Pixmap, PixmapPaint, Point, Rect, SpreadMode, Stroke, Transform,
};

use crate::flatten::{Skipped, flatten_document};
use crate::prim::{Group, P, Prim};
use crate::text::Fonts;
use crate::{image_from_pixmap, pixmap_from_image};

pub struct Rendered {
    pub image: RgbaImage,
    /// Drawings left out (outside the view, no calibration, no font).
    pub skipped: Vec<Skipped>,
}

/// Renders the document's drawings over `frame`. `players` is an optional mask (255 = player)
/// used to put `under_players` drawings beneath the players.
pub fn render_document(doc: &Document, frame: &RgbaImage, players: Option<&GrayImage>, fonts: &mut Fonts) -> Rendered {
    let size = frame.dimensions();
    let (groups, mut skipped) = flatten_document(doc, size, fonts);
    let mut pm = pixmap_from_image(frame);
    for layer in [Layer::UnderPlayers, Layer::OverPlayers, Layer::Top] {
        if layer == Layer::OverPlayers
            && let Some(mask) = players
        {
            cutout(&mut pm, frame, mask);
        }
        for (_, g) in groups.iter().filter(|(l, _)| *l == layer) {
            if let Err(reason) = paint_group(&mut pm, g, fonts) {
                skipped.push(Skipped { id: g.id.clone(), reason });
            }
        }
    }
    Rendered { image: image_from_pixmap(&pm), skipped }
}

/// Puts the frame's own pixels back wherever the mask marks a player.
fn cutout(pm: &mut Pixmap, frame: &RgbaImage, mask: &GrayImage) {
    if mask.dimensions() != frame.dimensions() {
        return;
    }
    let data = pm.data_mut();
    for (i, (src, m)) in frame.pixels().zip(mask.pixels()).enumerate() {
        let a = m.0[0] as u32;
        if a == 0 {
            continue;
        }
        for c in 0..4 {
            let dst = &mut data[i * 4 + c];
            *dst = ((src.0[c] as u32 * a + *dst as u32 * (255 - a) + 127) / 255) as u8;
        }
    }
}

pub fn paint_group(pm: &mut Pixmap, g: &Group, fonts: &mut Fonts) -> Result<(), String> {
    if g.opacity <= 0.0 {
        return Ok(());
    }
    let mut missing_font = false;
    if g.opacity >= 0.999 {
        for p in &g.prims {
            missing_font |= !paint(pm, p, fonts);
        }
    } else {
        let mut layer = Pixmap::new(pm.width(), pm.height()).expect("non-empty");
        for p in &g.prims {
            missing_font |= !paint(&mut layer, p, fonts);
        }
        let paint = PixmapPaint { opacity: g.opacity as f32, ..PixmapPaint::default() };
        pm.draw_pixmap(0, 0, layer.as_ref(), &paint, Transform::identity(), None);
    }
    if missing_font { Err("no font available for text".into()) } else { Ok(()) }
}

fn color(c: Color) -> tiny_skia::Color {
    tiny_skia::Color::from_rgba8(c.r, c.g, c.b, c.a)
}

fn solid(c: Color) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(color(c));
    p.anti_alias = true;
    p
}

fn path_of(contours: &[Vec<P>], close: bool) -> Option<tiny_skia::Path> {
    let mut pb = PathBuilder::new();
    for c in contours.iter().filter(|c| c.len() >= 2) {
        pb.move_to(c[0].x as f32, c[0].y as f32);
        for p in &c[1..] {
            pb.line_to(p.x as f32, p.y as f32);
        }
        if close {
            pb.close();
        }
    }
    pb.finish()
}

/// Paints one primitive; false when text could not be drawn for lack of a font.
fn paint(pm: &mut Pixmap, prim: &Prim, fonts: &mut Fonts) -> bool {
    match prim {
        Prim::Fill { contours, color: c, fade, blur } => {
            let Some(path) = path_of(contours, true) else { return true };
            let mut paint = solid(*c);
            if let Some([a, b]) = fade {
                let stops = vec![GradientStop::new(0.0, color(c.faded(0.0))), GradientStop::new(1.0, color(*c))];
                if let Some(shader) = LinearGradient::new(Point::from_xy(a.x as f32, a.y as f32), Point::from_xy(b.x as f32, b.y as f32), stops, SpreadMode::Pad, Transform::identity()) {
                    paint.shader = shader;
                }
            }
            fill(pm, &path, &paint, FillRule::Winding, *blur);
        }
        Prim::FillEvenOdd { contours, color: c, blur } => {
            if let Some(path) = path_of(contours, true) {
                fill(pm, &path, &solid(*c), FillRule::EvenOdd, *blur);
            }
        }
        Prim::Stroke { points, closed, width, color: c } => {
            if let Some(path) = path_of(std::slice::from_ref(points), *closed) {
                let stroke = Stroke { width: *width as f32, line_cap: tiny_skia::LineCap::Round, line_join: tiny_skia::LineJoin::Round, ..Stroke::default() };
                pm.stroke_path(&path, &solid(*c), &stroke, Transform::identity(), None);
            }
        }
        Prim::Text { text, at, font, color: c, background, padding } => {
            let Some(shape) = fonts.shape(text, font, font.size) else { return false };
            let content_h = shape.cap_height + shape.descent * 0.75;
            let (w, h) = (shape.advance + 2.0 * padding, content_h + 2.0 * padding);
            let (left, top) = (at.x - w / 2.0, at.y - h / 2.0);
            if let Some(bg) = background
                && let Some(rect) = rounded_rect(left, top, w, h, padding * 0.45)
            {
                pm.fill_path(&rect, &solid(*bg), FillRule::Winding, Transform::identity(), None);
            }
            let (ox, oy) = (left + padding, top + padding + shape.cap_height);
            let contours: Vec<Vec<P>> = shape.contours.iter().map(|c| c.iter().map(|q| P::new(q[0] + ox, q[1] + oy)).collect()).collect();
            if let Some(path) = path_of(&contours, true) {
                pm.fill_path(&path, &solid(*c), FillRule::Winding, Transform::identity(), None);
            }
        }
        Prim::Dim { holes, alpha, feather } => {
            let (w, h) = (pm.width() as f64, pm.height() as f64);
            let mut all = vec![vec![P::new(0.0, 0.0), P::new(w, 0.0), P::new(w, h), P::new(0.0, h)]];
            all.extend(holes.iter().cloned());
            if let Some(path) = path_of(&all, true) {
                let c = Color::rgba(0, 0, 0, (alpha * 255.0).round() as u8);
                fill(pm, &path, &solid(c), FillRule::EvenOdd, *feather);
            }
        }
    }
    true
}

fn rounded_rect(x: f64, y: f64, w: f64, h: f64, r: f64) -> Option<tiny_skia::Path> {
    let r = r.min(w / 2.0).min(h / 2.0) as f32;
    let (x, y, w, h) = (x as f32, y as f32, w as f32, h as f32);
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.quad_to(x + w, y, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.quad_to(x + w, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.quad_to(x, y + h, x, y + h - r);
    pb.line_to(x, y + r);
    pb.quad_to(x, y, x + r, y);
    pb.close();
    pb.finish()
}

/// Fills directly, or into a padded scratch region that is blurred and then composited.
fn fill(pm: &mut Pixmap, path: &tiny_skia::Path, paint: &Paint, rule: FillRule, blur: f64) {
    if blur < 0.5 {
        pm.fill_path(path, paint, rule, Transform::identity(), None);
        return;
    }
    let b = path.bounds();
    let pad = (blur * 3.0).ceil() as f32;
    let (iw, ih) = (pm.width() as f32, pm.height() as f32);
    let x0 = (b.left() - pad).floor().clamp(0.0, iw);
    let y0 = (b.top() - pad).floor().clamp(0.0, ih);
    let x1 = (b.right() + pad).ceil().clamp(0.0, iw);
    let y1 = (b.bottom() + pad).ceil().clamp(0.0, ih);
    let Some(_) = Rect::from_ltrb(x0, y0, x1, y1) else { return };
    let Some(mut scratch) = Pixmap::new((x1 - x0) as u32, (y1 - y0) as u32) else { return };
    scratch.fill_path(path, paint, rule, Transform::from_translate(-x0, -y0), None);
    crate::blur::gaussian_approx(&mut scratch, blur);
    pm.draw_pixmap(x0 as i32, y0 as i32, scratch.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
}
