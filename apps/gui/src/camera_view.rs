//! The Camera tool: how the camera fits the pitch, drawn over the frame, and fixed by hand.
//!
//! Yellow: the pitch markings where the camera puts them. Dots: the keypoints the model found
//! (green on the mark, orange off by a few pixels, hollow when the automatic fit left them out,
//! blue when moved by hand), each with a tick to where the camera puts it. Cyan: the pitch lines
//! the model found. Magenta: pins, markings dragged by hand onto the picture.
//!
//! Drag a dot or a line end to where it really is. A straight pitch line shows two square handles
//! when the pointer is on it: drag one to turn the line around the other, or drag the line itself
//! to move it sideways; either way it is held by two pins (magenta) that can be moved again.
//! Nothing is ever switched off; every fix can be put back from the panel.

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
    /// A pin on a curve (one point each).
    Pin(usize),
    /// A pitch marking (`pitch::marking_polylines` index): a straight one moves sideways keeping
    /// its direction; a curve gets a pin where it is dropped.
    Marking(usize),
    /// One of a straight marking's two handles (0 or 1): the line turns around the other one.
    Handle(usize, usize),
}

fn straight(marking: usize) -> bool {
    pitch::marking_polylines().get(marking).is_some_and(|m| m.len() == 2)
}

/// A straight marking's two handles (picture pixels), each with the pin it is, if any: its pins
/// when it has two, else points a quarter and three quarters along its part in the picture (with
/// one pin, that pin and the farther of those).
fn handles(v: &View, marking: usize) -> Option<[(Px, Option<usize>); 2]> {
    let m = &pitch::marking_polylines()[marking];
    if m.len() != 2 {
        return None;
    }
    let pins: Vec<usize> = v.cal.pins.iter().enumerate().filter(|(_, p)| p.marking == marking).map(|(i, _)| i).collect();
    if pins.len() >= 2 {
        return Some([(v.pic(v.cal.pins[pins[0]].image), Some(pins[0])), (v.pic(v.cal.pins[pins[1]].image), Some(pins[1]))]);
    }
    let (a, b) = v.cam.project_segment(&m[0], &m[1])?;
    let (a, b) = clip([a.x, a.y], [b.x, b.y], v.size[0], v.size[1])?;
    let along = |t: f64| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
    let (q1, q3) = (along(0.25), along(0.75));
    Some(match pins.first() {
        Some(&i) => {
            let p = v.pic(v.cal.pins[i].image);
            [(p, Some(i)), (if dist(q1, p) > dist(q3, p) { q1 } else { q3 }, None)]
        }
        None => [(q1, None), (q3, None)],
    })
}

/// The hand fix behind `grab`, if it is one: a pin (`Pin(index)`), a moved keypoint
/// (`Point(id)`) or a moved detected line (`LineEnd(id, 0)`).
fn manual(v: &View, grab: Grab) -> Option<Grab> {
    match grab {
        Grab::Handle(m, end) => handles(v, m)?[end].1.map(Grab::Pin),
        Grab::Pin(i) => Some(Grab::Pin(i)),
        Grab::Point(id) => v.cal.points.iter().find(|p| p.id == id && p.moved()).map(|_| Grab::Point(id)),
        Grab::LineEnd(id, _) => v.cal.lines.iter().find(|l| l.id == id && l.moved()).map(|_| Grab::LineEnd(id, 0)),
        Grab::Marking(_) => None,
    }
}

/// The edit that removes hand fix `sel` (a pin goes, a point or line goes back to where the
/// model found it).
fn removal(sel: Grab) -> Option<Value> {
    match sel {
        Grab::Pin(index) => Some(json!({"op": "unpin", "index": index})),
        Grab::Point(id) => Some(json!({"op": "reset_point", "id": id})),
        Grab::LineEnd(id, _) => Some(json!({"op": "reset_line", "id": id})),
        _ => None,
    }
}

/// What is under `p` for a right-click: the grab and the hand fix it is, if one.
pub fn target_at(g: &Gui, p: Px, scale: f32) -> Option<(Grab, Option<Grab>)> {
    let v = View::new(g)?;
    let grab = grab_at(&v, p, (GRAB / scale) as f64)?;
    Some((grab, manual(&v, grab)))
}

pub fn any_fixes(g: &Gui) -> bool {
    g.doc.calibration.as_ref().is_some_and(|c| !c.pins.is_empty() || c.points.iter().any(|p| p.moved()) || c.lines.iter().any(|l| l.moved()))
}

/// Removes hand fix `fix` (a pin goes; a point or line goes back to where the model found it).
pub fn remove_fix(g: &mut Gui, fix: Grab) {
    g.camera_selected = None;
    if let Some(edit) = removal(fix) {
        g.exec("adjust_camera", json!({"edits": [edit]}), None);
    }
}

/// Delete / Backspace in the Camera tool: removes the selected hand fix.
pub fn delete_selected(g: &mut Gui) {
    if let Some(edit) = g.camera_selected.take().and_then(removal) {
        g.exec("adjust_camera", json!({"edits": [edit]}), None);
    }
}

/// Where a hand fix is in the picture, for its selection ring.
fn manual_at(v: &View, sel: Grab) -> Option<Px> {
    match sel {
        Grab::Pin(i) => v.cal.pins.get(i).map(|p| v.pic(p.image)),
        Grab::Point(id) => v.cal.points.iter().find(|p| p.id == id).map(|p| v.pic(p.image)),
        Grab::LineEnd(id, _) => v.cal.lines.iter().find(|l| l.id == id).map(|l| v.pic([(l.a[0] + l.b[0]) / 2.0, (l.a[1] + l.b[1]) / 2.0])),
        _ => None,
    }
}

/// Where the two handles are while `grab` is dragged from `from` to `at`.
fn moved_handles(h: [(Px, Option<usize>); 2], grab: Grab, from: Px, at: Px) -> [Px; 2] {
    let mut pos = [h[0].0, h[1].0];
    match grab {
        Grab::Handle(_, end) => pos[end] = at,
        Grab::Marking(_) => {
            let d = [at[0] - from[0], at[1] - from[1]];
            pos = pos.map(|p| [p[0] + d[0], p[1] + d[1]]);
        }
        _ => {}
    }
    pos
}

/// The line through `a` and `b` across the whole picture.
fn across(v: &View, a: Px, b: Px) -> Option<(Px, Px)> {
    let d = [b[0] - a[0], b[1] - a[1]];
    let n = (d[0] * d[0] + d[1] * d[1]).sqrt();
    if n < 1e-6 {
        return None;
    }
    let far = (v.size[0] + v.size[1]) * 2.0 / n;
    clip([a[0] - d[0] * far, a[1] - d[1] * far], [a[0] + d[0] * far, a[1] + d[1] * far], v.size[0], v.size[1])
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

/// What is under `p` (picture pixels): handles of hand-placed lines and pins, then dots, then
/// line ends, then markings (and the handles of the one under the pointer).
fn grab_at(v: &View, p: Px, reach: f64) -> Option<Grab> {
    let near = |q: Px| dist(q, p) <= reach;
    let mut pinned: Vec<usize> = v.cal.pins.iter().map(|x| x.marking).filter(|m| straight(*m)).collect();
    pinned.dedup();
    for m in pinned {
        if let Some(h) = handles(v, m)
            && let Some(end) = (0..2).find(|e| near(h[*e].0))
        {
            return Some(Grab::Handle(m, end));
        }
    }
    if let Some(i) = v.cal.pins.iter().position(|x| !straight(x.marking) && near(v.pic(x.image))) {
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
        .map(|(i, _)| match handles(v, i).and_then(|h| (0..2).find(|e| dist(h[*e].0, p) <= reach * 1.5)) {
            Some(end) => Grab::Handle(i, end),
            None => Grab::Marking(i),
        })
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
    if grab.is_none() {
        g.camera_selected = None;
    }
    g.gesture = Some(match grab {
        Some(grab) => Gesture::Camera { grab, from: p, at: p, moved: false },
        None if g.view_locked => return,
        None => {
            g.clamp_pan();
            Gesture::Pan { start: view, pan: g.pan }
        }
    });
}

pub fn release(g: &mut Gui, grab: Grab, from: Px, at: Px, moved: bool) {
    let Some(v) = View::new(g) else { return };
    if !moved {
        // A click picks a hand-placed point (Delete removes it).
        let sel = manual(&v, grab);
        g.camera_selected = sel;
        return;
    }
    let to = v.cal_px(at);
    let edits = match grab {
        Grab::Point(id) => vec![json!({"op": "move_point", "id": id, "to": to})],
        Grab::LineEnd(id, end) => vec![json!({"op": "move_line_end", "id": id, "end": end, "to": to})],
        Grab::Pin(index) => vec![json!({"op": "move_pin", "index": index, "to": to})],
        Grab::Handle(m, _) | Grab::Marking(m) if straight(m) => {
            // Two pins hold the line: the ones it has move, missing ones are added (after the
            // moves, so the indices stay right).
            let Some(h) = handles(&v, m) else { return };
            let pos = moved_handles(h, grab, from, at);
            let mut moves = Vec::new();
            let mut adds = Vec::new();
            for k in 0..2 {
                match h[k].1 {
                    Some(index) => moves.push(json!({"op": "move_pin", "index": index, "to": v.cal_px(pos[k])})),
                    None => adds.push(json!({"op": "pin", "marking": m, "at": v.cal_px(pos[k])})),
                }
            }
            moves.into_iter().chain(adds).collect()
        }
        Grab::Handle(m, _) | Grab::Marking(m) => vec![json!({"op": "pin", "marking": m, "at": to})],
    };
    g.camera_selected = None;
    g.exec("adjust_camera", json!({"edits": edits}), None);
}

const YELLOW: Color = Color { r: 1.0, g: 0.86, b: 0.1, a: 0.9 };
const CYAN: Color = Color { r: 0.25, g: 0.85, b: 1.0, a: 0.95 };
const GREEN: Color = Color { r: 0.25, g: 0.9, b: 0.4, a: 1.0 };
const ORANGE: Color = Color { r: 1.0, g: 0.55, b: 0.1, a: 1.0 };
const BLUE: Color = Color { r: 0.35, g: 0.55, b: 1.0, a: 1.0 };
const MAGENTA: Color = Color { r: 1.0, g: 0.3, b: 0.9, a: 1.0 };
const GREY: Color = Color { r: 0.75, g: 0.75, b: 0.75, a: 0.9 };
const SHADOW: Color = Color { r: 0.0, g: 0.0, b: 0.0, a: 0.65 };

fn square(s: Shape, c: [f32; 2], r: f32, col: Color) -> Shape {
    let pts = |r: f32| vec![[c[0] - r, c[1] - r], [c[0] + r, c[1] - r], [c[0] + r, c[1] + r], [c[0] - r, c[1] + r], [c[0] - r, c[1] - r]];
    s.stroke(pts(r), 4.0, SHADOW).stroke(pts(r), 2.0, col)
}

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
    let marking_of = |g: Option<Grab>| match g {
        Some(Grab::Marking(m) | Grab::Handle(m, _)) => Some(m),
        _ => None,
    };
    let held = marking_of(dragging.map(|d| d.0));
    let lit = held.or(marking_of(hover));
    // The markings where the camera puts them; the one held follows the pointer.
    for (i, mk) in pitch::marking_polylines().iter().enumerate() {
        let on = lit == Some(i);
        for run in v.marking(mk) {
            s = s.stroke(run.iter().map(|p| view(*p)).collect::<Vec<_>>(), if on { 2.5 } else { 1.5 }, Color { a: if held == Some(i) { 0.35 } else { YELLOW.a }, ..YELLOW });
            if let Some((Grab::Marking(x), from, at)) = dragging
                && x == i
                && !straight(i)
            {
                let d = [at[0] - from[0], at[1] - from[1]];
                s = s.stroke(run.iter().map(|p| view([p[0] + d[0], p[1] + d[1]])).collect::<Vec<_>>(), 2.5, YELLOW);
            }
        }
    }
    // Straight lines held by two handles: hand-placed ones (magenta, through their pins), the one
    // under the pointer (yellow squares on it), and the one being dragged (its new line).
    let mut shown: Vec<usize> = v.cal.pins.iter().map(|p| p.marking).filter(|m| straight(*m)).collect();
    shown.extend(lit.filter(|m| straight(*m)));
    shown.sort();
    shown.dedup();
    for m in shown {
        let Some(h) = handles(&v, m) else { continue };
        let pos = match dragging {
            Some((grab, from, at)) if held == Some(m) => moved_handles(h, grab, from, at),
            _ => [h[0].0, h[1].0],
        };
        let placed = h.iter().all(|x| x.1.is_some()) || held == Some(m);
        if placed && let Some((a, b)) = across(&v, pos[0], pos[1]) {
            s = s.line(view(a), view(b), if held == Some(m) { 2.5 } else { 1.5 }, LineCap::Round, if held == Some(m) { YELLOW } else { Color { a: 0.85, ..MAGENTA } });
        }
        for (end, p) in pos.into_iter().enumerate() {
            let c = if h[end].1.is_some() { MAGENTA } else { YELLOW };
            let big = hover == Some(Grab::Handle(m, end)) || matches!(dragging, Some((Grab::Handle(x, e), _, _)) if x == m && e == end);
            s = square(s, view(p), if big { 7.0 } else { 5.0 }, c);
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
    // Pins on curves (straight lines' pins are their handles, above).
    for (i, p) in v.cal.pins.iter().enumerate().filter(|(_, p)| !straight(p.marking)) {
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
    // The selected hand fix: a white ring.
    if dragging.is_none()
        && let Some(at) = g.camera_selected.and_then(|sel| manual_at(&v, sel))
    {
        let c = view(at);
        let ring = |r: f32| (0..=24).map(|i| {
            let t = i as f32 / 24.0 * std::f32::consts::TAU;
            [c[0] + r * t.cos(), c[1] + r * t.sin()]
        }).collect::<Vec<_>>();
        s = s.stroke(ring(12.0), 4.5, SHADOW).stroke(ring(12.0), 2.5, Color::WHITE);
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
        Grab::Handle(m, _) => format!("{}: drag this handle to turn the line around the other one.", pitch::MARKING_NAMES[m]),
        Grab::Marking(i) if straight(i) => format!("{}: drag to move it sideways, or drag a square handle to turn it.", pitch::MARKING_NAMES[i]),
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
        swatch(YELLOW, false, "Pitch lines where the camera puts them: drag one to move it sideways, or a square handle to turn it", "leg-marking"),
        swatch(GREEN, false, "Point found and on the mark", "leg-good"),
        swatch(ORANGE, false, "Point found, a few pixels off", "leg-off"),
        swatch(GREY, true, "Left out by the automatic fit (move it to use it)", "leg-out"),
        swatch(BLUE, false, "Moved by hand", "leg-moved"),
        swatch(CYAN, false, "Line found by the model: drag its ends", "leg-line"),
        swatch(MAGENTA, false, "Lines placed by hand, held by two square handles", "leg-pin"),
    ];
    // Hand fixes, each one can be put back.
    let sel = g.camera_selected;
    let mut fixes = Vec::new();
    for p in cal.points.iter().filter(|p| p.moved()) {
        let id = p.id;
        fixes.push(fix_row(k, format!("fix-point-{id}"), format!("Keypoint {id} moved"), Grab::Point(id), sel, "Put back"));
    }
    for l in cal.lines.iter().filter(|l| l.moved()) {
        let id = l.id;
        let name = pitch::MARKING_NAMES.get(id - 1).copied().unwrap_or("Line");
        fixes.push(fix_row(k, format!("fix-line-{id}"), format!("{name} (found) moved"), Grab::LineEnd(id, 0), sel, "Put back"));
    }
    // Pins by marking: a straight line placed by hand is one fix (its two pins).
    let markings = pitch::marking_polylines();
    let mut seen: Vec<usize> = cal.pins.iter().map(|p| p.marking).collect();
    seen.sort();
    seen.dedup();
    for m in seen {
        let idx: Vec<usize> = cal.pins.iter().enumerate().filter(|(_, p)| p.marking == m).map(|(i, _)| i).collect();
        let off = idx
            .iter()
            .filter_map(|&i| markings.get(m).and_then(|mk| marking_distance(&cal.camera, mk, Point2::new(cal.pins[i].image[0], cal.pins[i].image[1]))).map(f64::abs))
            .fold(0.0f64, f64::max);
        let text = match (straight(m), idx.len()) {
            (true, 1) => format!("{}: one point (drag a handle to set its direction) · {off:.1} px", pitch::MARKING_NAMES[m]),
            (true, _) => format!("{}: placed by hand · {off:.1} px", pitch::MARKING_NAMES[m]),
            (false, n) => format!("{}: {n} {} · {off:.1} px", pitch::MARKING_NAMES[m], if n == 1 { "pin" } else { "pins" }),
        };
        // Highest index first, so each removal leaves the rest where they are.
        let edits: Vec<Value> = idx.iter().rev().map(|i| json!({"op": "unpin", "index": i})).collect();
        fixes.push(group_row(k, format!("fix-marking-{m}"), text, edits));
        for (n, &i) in idx.iter().enumerate() {
            let p = cal.pins[i].image;
            fixes.push(fix_row(k, format!("fix-pin-{i}"), format!("    point {} at {:.0}, {:.0}", n + 1, p[0], p[1]), Grab::Pin(i), sel, "Delete"));
        }
    }
    let mut hand = vec![small(if fixes.is_empty() { "None yet. Drag a point, a line end, a yellow line or its square handles." } else { "Click a hand-placed point here or in the picture to select it; Delete removes it. Each change refits the camera; Undo takes one back." }).wrap()];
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

/// One hand fix: click it to select it in the picture; the button removes it.
fn fix_row(k: &Kit, key: String, text: String, fix: Grab, sel: Option<Grab>, action: &str) -> El {
    let on = sel == Some(fix);
    rune::row()
        .key(key.clone())
        .gap(8.0)
        .px(4.0)
        .radius(4.0)
        .center_y()
        .fill(if on { Color { a: 0.22, ..accent() } } else { Color::TRANSPARENT })
        .hover_fill(card_hover())
        .child(
            label(text)
                .wrap()
                .grow(1.0)
                .min_w(0.0)
                .shrink()
                .role("button")
                .key(format!("{key}-select"))
                .on_press(move |g: &mut Gui| g.camera_selected = Some(fix)),
        )
        .child(
            Button::new(action.to_string())
                .on_press(move |g: &mut Gui| {
                    g.camera_selected = None;
                    if let Some(edit) = removal(fix) {
                        g.exec("adjust_camera", json!({"edits": [edit]}), None);
                    }
                })
                .build(k)
                .key(format!("{key}-undo")),
        )
}

/// A line placed by hand (its pins listed below it): the button removes them all.
fn group_row(k: &Kit, key: String, text: String, edits: Vec<Value>) -> El {
    rune::row()
        .key(key.clone())
        .gap(8.0)
        .center_y()
        .child(label(text).wrap().grow(1.0).min_w(0.0).shrink())
        .child(
            Button::new("Remove")
                .on_press(move |g: &mut Gui| {
                    g.camera_selected = None;
                    g.exec("adjust_camera", json!({"edits": edits.clone()}), None);
                })
                .build(k)
                .key(format!("{key}-undo")),
        )
}
