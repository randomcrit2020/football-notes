//! The Camera tool: how the camera fits the pitch, drawn over the frame, and fixed by hand.
//!
//! Yellow: the pitch markings where the camera puts them. Dots: the keypoints the model found
//! (green on the mark, orange off by a few pixels, hollow when the automatic fit left them out,
//! blue when moved by hand), each with a tick to where the camera puts it. Cyan: the pitch lines
//! the model found. Magenta: pins, markings dragged by hand onto the picture.
//!
//! Drag a dot or a line end to where it really is, or grab a yellow marking and drop it on the
//! real line. Nothing is ever switched off; every fix can be put back from the panel.

use football_notes_core::Camera;
use football_notes_core::document::Calibration;
use football_notes_core::pitch;
use football_notes_vision::calibrate::marking_distance;
use nalgebra::{Point2, Point3};
use rune::{Color, El, LineCap, Shape};
use rune_kit::{Button, Kit};
use serde_json::{Value, json};

use crate::edit::Px;
use crate::state::{Gesture, Gui, ViewMap};
use crate::theme::*;

/// Pointer distance (viewport points) that grabs a dot, an end or a line.
const GRAB: f32 = 9.0;

#[cfg(test)]
#[test]
fn clipping() {
    assert_eq!(clip([-10.0, 5.0], [20.0, 5.0], 10.0, 10.0), Some(([0.0, 5.0], [10.0, 5.0])));
    assert_eq!(clip([2.0, 2.0], [3.0, 3.0], 10.0, 10.0), Some(([2.0, 2.0], [3.0, 3.0])));
    assert_eq!(clip([-5.0, -5.0], [-1.0, 20.0], 10.0, 10.0), None);
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Grab {
    Point(usize),
    LineEnd(usize, usize),
    Pin(usize),
    /// A pitch marking (`pitch::marking_polylines` index): dropping it makes a pin.
    Marking(usize),
}

/// The calibration and its camera in the picture's pixels (they match unless the picture was
/// rescaled), with the factor from calibration pixels to picture pixels.
struct View<'a> {
    cal: &'a Calibration,
    cam: Camera,
    k: [f64; 2],
    /// The picture's size: markings are drawn inside it only.
    size: [f64; 2],
}

/// The part of segment `a`–`b` inside the rectangle 0..w × 0..h (Liang–Barsky).
fn clip(a: Px, b: Px, w: f64, h: f64) -> Option<(Px, Px)> {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let (mut t0, mut t1) = (0.0f64, 1.0f64);
    for (p, q) in [(-dx, a[0]), (dx, w - a[0]), (-dy, a[1]), (dy, h - a[1])] {
        if p.abs() < 1e-12 {
            if q < 0.0 {
                return None;
            }
        } else {
            let r = q / p;
            if p < 0.0 {
                t0 = t0.max(r);
            } else {
                t1 = t1.min(r);
            }
        }
    }
    (t0 <= t1).then(|| ([a[0] + dx * t0, a[1] + dy * t0], [a[0] + dx * t1, a[1] + dy * t1]))
}

impl<'a> View<'a> {
    fn new(g: &'a Gui) -> Option<View<'a>> {
        let cal = g.doc.calibration.as_ref()?;
        let cam = football_notes_render::flatten::camera_for(&g.doc, g.picture_size)?;
        let k = [g.picture_size.0 as f64 / cal.image_size[0] as f64, g.picture_size.1 as f64 / cal.image_size[1] as f64];
        Some(View { cal, cam, k, size: [g.picture_size.0 as f64, g.picture_size.1 as f64] })
    }

    fn pic(&self, p: [f64; 2]) -> Px {
        [p[0] * self.k[0], p[1] * self.k[1]]
    }

    fn cal_px(&self, p: Px) -> [f64; 2] {
        [(p[0] / self.k[0] * 10.0).round() / 10.0, (p[1] / self.k[1] * 10.0).round() / 10.0]
    }

    /// Picture pixels a point is off by that still counts as on the mark (4 px of a 1080p frame).
    fn good(&self) -> f64 {
        4.0 * self.k[1] * self.cal.image_size[1] as f64 / 1080.0
    }

    fn project(&self, w: &Point3<f64>) -> Option<Px> {
        self.cam.project(w).map(|p| [p.x, p.y])
    }

    fn marking(&self, m: &[Point3<f64>]) -> Vec<Vec<Px>> {
        // Each segment on its own: a part behind the camera is cut, not joined across.
        let mut runs: Vec<Vec<Px>> = Vec::new();
        for w in m.windows(2) {
            if let Some((a, b)) = self.cam.project_segment(&w[0], &w[1])
                && let Some((a, b)) = clip([a.x, a.y], [b.x, b.y], self.size[0], self.size[1])
            {
                match runs.last_mut() {
                    Some(run) if run.last().is_some_and(|l| (l[0] - a[0]).abs() < 0.5 && (l[1] - a[1]).abs() < 0.5) => run.push(b),
                    _ => runs.push(vec![a, b]),
                }
            }
        }
        runs
    }
}

fn dist(a: Px, b: Px) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
}

/// What is under `p` (picture pixels): pins, then dots, then line ends, then markings.
fn grab_at(v: &View, p: Px, reach: f64) -> Option<Grab> {
    let near = |q: Px| dist(q, p) <= reach;
    if let Some(i) = v.cal.pins.iter().position(|x| near(v.pic(x.image))) {
        return Some(Grab::Pin(i));
    }
    if let Some(x) = v.cal.points.iter().filter(|x| near(v.pic(x.image))).min_by(|a, b| dist(v.pic(a.image), p).total_cmp(&dist(v.pic(b.image), p))) {
        return Some(Grab::Point(x.id));
    }
    for l in &v.cal.lines {
        for (end, q) in [l.a, l.b].into_iter().enumerate() {
            if near(v.pic(q)) {
                return Some(Grab::LineEnd(l.id, end));
            }
        }
    }
    let at = Point2::new(p[0], p[1]);
    pitch::marking_polylines()
        .iter()
        .enumerate()
        .filter_map(|(i, m)| marking_distance(&v.cam, m, at).map(|d| (i, d.abs())))
        .filter(|(i, d)| *d <= reach && on_screen_part(v, &pitch::marking_polylines()[*i], p, reach))
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| Grab::Marking(i))
}

/// For a straight marking the distance is to the infinite line: only count a grab near the
/// drawn segment.
fn on_screen_part(v: &View, m: &[Point3<f64>], p: Px, reach: f64) -> bool {
    if m.len() != 2 {
        return true;
    }
    let Some((a, b)) = v.cam.project_segment(&m[0], &m[1]) else { return false };
    let d = b - a;
    let t = (Point2::new(p[0], p[1]) - a).dot(&d) / d.norm_squared().max(1e-9);
    let len = d.norm().max(1e-9);
    t >= -reach / len && t <= 1.0 + reach / len
}

pub fn down(g: &mut Gui, m: &ViewMap, p: Px, view: [f32; 2]) {
    let reach = (GRAB / m.scale) as f64;
    let grab = View::new(g).and_then(|v| grab_at(&v, p, reach));
    g.gesture = Some(match grab {
        Some(grab) => Gesture::Camera { grab, from: p, at: p, moved: false },
        None if g.view_locked => return,
        None => {
            g.clamp_pan();
            Gesture::Pan { start: view, pan: g.pan }
        }
    });
}

pub fn release(g: &mut Gui, grab: Grab, at: Px, moved: bool) {
    if !moved {
        return;
    }
    let Some(v) = View::new(g) else { return };
    let to = v.cal_px(at);
    let edit = match grab {
        Grab::Point(id) => json!({"op": "move_point", "id": id, "to": to}),
        Grab::LineEnd(id, end) => json!({"op": "move_line_end", "id": id, "end": end, "to": to}),
        Grab::Pin(index) => json!({"op": "move_pin", "index": index, "to": to}),
        Grab::Marking(marking) => json!({"op": "pin", "marking": marking, "at": to}),
    };
    g.exec("adjust_camera", json!({"edits": [edit]}), None);
}

const YELLOW: Color = Color { r: 1.0, g: 0.86, b: 0.1, a: 0.9 };
const CYAN: Color = Color { r: 0.25, g: 0.85, b: 1.0, a: 0.95 };
const GREEN: Color = Color { r: 0.25, g: 0.9, b: 0.4, a: 1.0 };
const ORANGE: Color = Color { r: 1.0, g: 0.55, b: 0.1, a: 1.0 };
const BLUE: Color = Color { r: 0.35, g: 0.55, b: 1.0, a: 1.0 };
const MAGENTA: Color = Color { r: 1.0, g: 0.3, b: 0.9, a: 1.0 };
const GREY: Color = Color { r: 0.75, g: 0.75, b: 0.75, a: 0.9 };
const SHADOW: Color = Color { r: 0.0, g: 0.0, b: 0.0, a: 0.65 };

fn dot(s: Shape, v: [f32; 2], size: f32, c: Color, hollow: bool) -> Shape {
    let s = s.line(v, v, size + 3.0, LineCap::Round, SHADOW).line(v, v, size, LineCap::Round, c);
    if hollow { s.line(v, v, size - 4.0, LineCap::Round, SHADOW) } else { s }
}

pub fn overlay(g: &Gui, m: &ViewMap, mut s: Shape) -> Shape {
    let Some(v) = View::new(g) else { return s };
    let dragging = match &g.gesture {
        Some(Gesture::Camera { grab, from, at, .. }) => Some((*grab, *from, *at)),
        _ => None,
    };
    let hover = g.hover.and_then(|p| grab_at(&v, p, (GRAB / m.scale) as f64));
    let view = |p: Px| m.to_view(p);
    // The markings where the camera puts them; the one held follows the pointer.
    for (i, mk) in pitch::marking_polylines().iter().enumerate() {
        let held = matches!(dragging, Some((Grab::Marking(x), _, _)) if x == i);
        let lit = held || hover == Some(Grab::Marking(i));
        for run in v.marking(mk) {
            s = s.stroke(run.iter().map(|p| view(*p)).collect::<Vec<_>>(), if lit { 2.5 } else { 1.5 }, Color { a: if held { 0.35 } else { YELLOW.a }, ..YELLOW });
            if let Some((Grab::Marking(x), from, at)) = dragging
                && x == i
            {
                let d = [at[0] - from[0], at[1] - from[1]];
                s = s.stroke(run.iter().map(|p| view([p[0] + d[0], p[1] + d[1]])).collect::<Vec<_>>(), 2.5, YELLOW);
            }
        }
    }
    // Detected lines.
    for l in &v.cal.lines {
        let (mut a, mut b) = (v.pic(l.a), v.pic(l.b));
        if let Some((Grab::LineEnd(id, end), _, at)) = dragging
            && id == l.id
        {
            if end == 0 { a = at } else { b = at }
        }
        let c = if l.moved() { BLUE } else if l.used { CYAN } else { GREY };
        s = s.line(view(a), view(b), if l.used || l.moved() { 2.0 } else { 1.0 }, LineCap::Round, c);
        for (end, q) in [a, b].into_iter().enumerate() {
            let big = hover == Some(Grab::LineEnd(l.id, end));
            s = dot(s, view(q), if big { 9.0 } else { 6.0 }, c, false);
        }
    }
    // Keypoints, each with a tick to where the camera puts it.
    for p in &v.cal.points {
        let mut at = v.pic(p.image);
        if let Some((Grab::Point(id), _, to)) = dragging
            && id == p.id
        {
            at = to;
        }
        if p.moved() {
            s = s.line(view(v.pic(p.detected)), view(at), 1.0, LineCap::Round, Color { a: 0.5, ..GREY });
        }
        let off = pitch::keypoint(p.id).and_then(|w| v.project(&w));
        if let Some(q) = off {
            s = s.line(view(at), view(q), 1.0, LineCap::Round, Color { r: 1.0, g: 1.0, b: 1.0, a: 0.75 });
        }
        let err = off.map_or(f64::INFINITY, |q| dist(q, at));
        let (c, hollow) = if p.moved() {
            (BLUE, false)
        } else if !p.used {
            (GREY, true)
        } else if err <= v.good() {
            (GREEN, false)
        } else {
            (ORANGE, false)
        };
        let big = hover == Some(Grab::Point(p.id)) || matches!(dragging, Some((Grab::Point(id), _, _)) if id == p.id);
        s = dot(s, view(at), if big { 12.0 } else { 9.0 }, c, hollow);
    }
    // Pins.
    for (i, p) in v.cal.pins.iter().enumerate() {
        let mut at = v.pic(p.image);
        if let Some((Grab::Pin(x), _, to)) = dragging
            && x == i
        {
            at = to;
        }
        let c = view(at);
        s = s.line([c[0] - 6.0, c[1] - 6.0], [c[0] + 6.0, c[1] + 6.0], 2.0, LineCap::Round, MAGENTA).line([c[0] - 6.0, c[1] + 6.0], [c[0] + 6.0, c[1] - 6.0], 2.0, LineCap::Round, MAGENTA);
        s = dot(s, c, if hover == Some(Grab::Pin(i)) { 9.0 } else { 6.0 }, MAGENTA, false);
    }
    s
}

/// What the pointer would grab, for the status line.
pub fn hover_text(g: &Gui, p: Px, scale: f32) -> Option<String> {
    let v = View::new(g)?;
    Some(match grab_at(&v, p, (GRAB / scale) as f64)? {
        Grab::Point(id) => {
            let x = v.cal.points.iter().find(|x| x.id == id)?;
            let off = pitch::keypoint(id).and_then(|w| v.project(&w)).map(|q| dist(q, v.pic(x.image)));
            let state = if x.moved() { "moved by hand" } else if x.used { "used" } else { "left out by the automatic fit" };
            format!("Keypoint {id}: {state}, {:.1} px from the camera's point. Drag it to where it really is.", off.unwrap_or(f64::NAN))
        }
        Grab::LineEnd(id, _) => format!("Detected {}: drag an end onto the real line.", pitch::MARKING_NAMES.get(id - 1).copied().unwrap_or("line").to_lowercase()),
        Grab::Pin(i) => format!("Pin on the {}: drag to move it; remove it from the panel.", pitch::MARKING_NAMES[v.cal.pins[i].marking].to_lowercase()),
        Grab::Marking(i) => format!("{}: drag it onto the real line.", pitch::MARKING_NAMES[i]),
    })
}

fn swatch(c: Color, hollow: bool, text: &str, key: &str) -> El {
    let d = rune::el().size(10.0, 10.0).radius(5.0).fill(if hollow { Color::TRANSPARENT } else { c }).border(if hollow { 2.0 } else { 0.0 }, c);
    rune::row().key(key.to_string()).gap(8.0).center_y().child(d).child(small(text.to_string()).wrap().grow(1.0).min_w(0.0).shrink())
}

/// The panel while the Camera tool is on.
pub fn inspector(g: &Gui, k: &Kit) -> Vec<El> {
    let Some(cal) = g.doc.calibration.as_ref() else {
        return vec![section(
            "s-camera",
            "Camera",
            [
                small("No camera yet: find it first.").wrap(),
                Button::new("Find the camera").on_press(|g: &mut Gui| g.exec("calibrate", json!({}), None)).build(k).key("calibrate"),
            ],
        )];
    };
    let to_1080 = 1080.0 / cal.image_size[1] as f64;
    let used = cal.points.iter().filter(|p| p.used || p.moved()).count();
    let left_out = cal.points.iter().filter(|p| !p.used && !p.moved()).count();
    let c = cal.camera.center;
    let mut fit = vec![
        row_kv("cam-error", "Error", format!("{:.1} px on {} points ({:.1} px at 1080p)", cal.rms_error, used, cal.rms_error * to_1080)),
        row_kv("cam-points", "Found", format!("{} points ({} left out), {} {}", cal.points.len(), left_out, cal.lines.len(), if cal.lines.len() == 1 { "line" } else { "lines" })),
        row_kv("cam-position", "Camera", format!("{:.0} m along, {:.0} m back, {:.0} m up", c.x, -c.y, c.z)),
        row_kv("cam-focal", "Focal", format!("{:.0} px", cal.camera.focal)),
    ];
    if cal.points.is_empty() && cal.lines.is_empty() {
        fit.push(small("This camera was found before points were kept. Find it again to see and move them; dragging the yellow lines works either way.").wrap());
    }
    fit.push(
        Button::new("Find the camera again")
            .on_press(|g: &mut Gui| g.exec("calibrate", json!({}), None))
            .help("Runs the pitch model again: hand fixes are replaced")
            .build(k)
            .key("calibrate"),
    );
    let legend = vec![
        swatch(YELLOW, false, "Pitch lines where the camera puts them: drag one onto the real line", "leg-marking"),
        swatch(GREEN, false, "Point found and on the mark", "leg-good"),
        swatch(ORANGE, false, "Point found, a few pixels off", "leg-off"),
        swatch(GREY, true, "Left out by the automatic fit (move it to use it)", "leg-out"),
        swatch(BLUE, false, "Moved by hand", "leg-moved"),
        swatch(CYAN, false, "Line found by the model: drag its ends", "leg-line"),
        swatch(MAGENTA, false, "Pin: a line dragged by hand", "leg-pin"),
    ];
    // Hand fixes, each one can be put back.
    let mut fixes = Vec::new();
    for p in cal.points.iter().filter(|p| p.moved()) {
        let id = p.id;
        fixes.push(fix_row(k, format!("fix-point-{id}"), format!("Keypoint {id} moved"), json!({"op": "reset_point", "id": id}), "Put back"));
    }
    for l in cal.lines.iter().filter(|l| l.moved()) {
        let id = l.id;
        let name = pitch::MARKING_NAMES.get(id - 1).copied().unwrap_or("Line");
        fixes.push(fix_row(k, format!("fix-line-{id}"), format!("{name} (found) moved"), json!({"op": "reset_line", "id": id}), "Put back"));
    }
    let markings = pitch::marking_polylines();
    for (i, p) in cal.pins.iter().enumerate() {
        let off = markings.get(p.marking).and_then(|m| marking_distance(&cal.camera, m, Point2::new(p.image[0], p.image[1]))).map(f64::abs).unwrap_or(f64::NAN);
        fixes.push(fix_row(k, format!("fix-pin-{i}"), format!("{} pinned · {off:.1} px", pitch::MARKING_NAMES[p.marking]), json!({"op": "unpin", "index": i}), "Remove"));
    }
    let mut hand = vec![small(if fixes.is_empty() { "None yet. Drag a point, a line end or a yellow line." } else { "Each fix refits the camera; Undo takes one back." }).wrap()];
    let any = !fixes.is_empty();
    hand.extend(fixes);
    if any {
        hand.push(Button::new("Back to the automatic fit").on_press(|g: &mut Gui| g.exec("adjust_camera", json!({"edits": [{"op": "reset_all"}]}), None)).build(k).key("cam-reset"));
    }
    vec![section("s-camera", "Camera fit", fit), section("s-fixes", "Hand fixes", hand), section("s-legend", "What you see", legend)]
}

fn row_kv(key: &str, name: &str, value: String) -> El {
    rune::row().key(key.to_string()).gap(8.0).child(small(name.to_string()).w(56.0)).child(label(value).wrap().grow(1.0).min_w(0.0).shrink())
}

fn fix_row(k: &Kit, key: String, text: String, edit: Value, action: &str) -> El {
    rune::row()
        .key(key.clone())
        .gap(8.0)
        .center_y()
        .child(label(text).wrap().grow(1.0).min_w(0.0).shrink())
        .child(Button::new(action.to_string()).on_press(move |g: &mut Gui| g.exec("adjust_camera", json!({"edits": [edit.clone()]}), None)).build(k).key(format!("{key}-undo")))
}
