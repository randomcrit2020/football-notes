//! Editing without the window: pointer gestures in frame pixels become drawings, drawings get
//! handles, and handles move. Everything here is plain data, so it is tested without Rune.
//!
//! Drawings are made in pitch metres when the frame is calibrated (so they follow the
//! perspective), and in frame pixels otherwise.

use football_notes_core::annotation::{Annotation, Hole, LineKind, Shape, Space};
use football_notes_core::document::Document;
use football_notes_core::players::Class;
use nalgebra::{Point2, Point3};
use serde_json::{Value, json};

pub type Px = [f64; 2];

/// How the Zone tool draws: corner by corner, or one drag between opposite corners.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ZoneShape {
    #[default]
    Corners,
    Rectangle,
    Ellipse,
    Circle,
}

impl ZoneShape {
    pub const ALL: [ZoneShape; 4] = [ZoneShape::Corners, ZoneShape::Rectangle, ZoneShape::Ellipse, ZoneShape::Circle];

    pub fn name(self) -> &'static str {
        match self {
            ZoneShape::Corners => "Corners",
            ZoneShape::Rectangle => "Rectangle",
            ZoneShape::Ellipse => "Ellipse",
            ZoneShape::Circle => "Circle",
        }
    }
}

/// What a press-drag-release (or a series of clicks) in the viewport makes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Select,
    Ring,
    /// A vision cone: where a player is looking.
    Cone,
    Arrow(LineKind),
    /// A straight line between two points (an arrow without a head).
    Line,
    Zone(ZoneShape),
    Link,
    Distance,
    Label,
    /// Text painted flat on the pitch.
    GrassText,
    Spotlight,
    Freehand,
    /// Shows how the camera fits the pitch and fixes it by hand.
    Camera,
}

impl Tool {
    /// One button each; the Zone button stands for every zone shape.
    pub const ALL: [Tool; 15] = [
        Tool::Select,
        Tool::Ring,
        Tool::Cone,
        Tool::Arrow(LineKind::Solid),
        Tool::Arrow(LineKind::Dashed),
        Tool::Arrow(LineKind::Wavy),
        Tool::Line,
        Tool::Zone(ZoneShape::Corners),
        Tool::Link,
        Tool::Distance,
        Tool::Label,
        Tool::GrassText,
        Tool::Spotlight,
        Tool::Freehand,
        Tool::Camera,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Tool::Select => "Select",
            Tool::Ring => "Ring",
            Tool::Cone => "Vision",
            Tool::Arrow(LineKind::Solid) => "Pass",
            Tool::Arrow(LineKind::Dashed) => "Run",
            Tool::Arrow(LineKind::Wavy) => "Dribble",
            Tool::Line => "Line",
            Tool::Zone(_) => "Zone",
            Tool::Link => "Link",
            Tool::Distance => "Distance",
            Tool::Label => "Label",
            Tool::GrassText => "Pitch text",
            Tool::Spotlight => "Spotlight",
            Tool::Freehand => "Freehand",
            Tool::Camera => "Camera",
        }
    }

    /// Keyboard shortcut.
    pub fn key(self) -> &'static str {
        match self {
            Tool::Select => "v",
            Tool::Ring => "r",
            Tool::Cone => "e",
            Tool::Arrow(LineKind::Solid) => "p",
            Tool::Arrow(LineKind::Dashed) => "a",
            Tool::Arrow(LineKind::Wavy) => "w",
            Tool::Line => "n",
            Tool::Zone(_) => "z",
            Tool::Link => "k",
            Tool::Distance => "d",
            Tool::Label => "t",
            Tool::GrassText => "g",
            Tool::Spotlight => "s",
            Tool::Freehand => "f",
            Tool::Camera => "c",
        }
    }

    /// Tools built from clicked points (finished with Enter or a double click) rather than one
    /// drag.
    pub fn is_multi_click(self) -> bool {
        matches!(self, Tool::Zone(ZoneShape::Corners) | Tool::Link)
    }

    /// The same button: every zone shape is the Zone tool.
    pub fn same(self, other: Tool) -> bool {
        std::mem::discriminant(&self) == std::mem::discriminant(&other) && (!matches!(self, Tool::Arrow(_)) || self == other)
    }

    pub fn hint(self) -> &'static str {
        match self {
            Tool::Select => "Click a drawing to select it (Shift-click adds more); drag on empty space to select with a box; Ctrl-drag pans. Delete removes them.",
            Tool::Ring => "Click a player for a ring that fits them (or the grass); drag to size it. Right-click a ring to name it.",
            Tool::Cone => "Drag from a player the way they look (a click points it at the right-hand goal). Then drag the dots to turn, widen or lengthen it.",
            Tool::Arrow(_) => "Drag from start to end. Starting on a player starts at their feet.",
            Tool::Line => "Drag a straight line; its ends snap to players.",
            Tool::Zone(ZoneShape::Corners) => "Click the corners, then press Enter or double-click.",
            Tool::Zone(ZoneShape::Circle) => "Drag across the circle, from one side to the other.",
            Tool::Zone(_) => "Drag from one corner to the opposite one.",
            Tool::Link => "Click the players to link, then press Enter or double-click.",
            Tool::Distance => "Drag between two points (or players).",
            Tool::Label => "Click a player or a ring to name them; on a ring the line starts at its edge.",
            Tool::GrassText => "Click the grass where the text goes and type it: it is painted flat on the pitch. Turn and size it in the inspector, or drag its dots.",
            Tool::Spotlight => "Drag over the area to keep lit.",
            Tool::Freehand => "Draw with the mouse; hold Shift for a straight line.",
            Tool::Camera => "How the camera fits: drag a dot or a line end to where it really is, or a yellow pitch line onto the real one.",
        }
    }
}

/// Converts between frame pixels and the space new drawings use.
pub struct Mapping<'a> {
    doc: &'a Document,
}

impl<'a> Mapping<'a> {
    pub fn new(doc: &'a Document) -> Mapping<'a> {
        Mapping { doc }
    }

    pub fn space(&self) -> Space {
        if self.doc.calibration.is_some() { Space::Pitch } else { Space::Screen }
    }

    /// A frame pixel in `space` (pitch metres on the grass, or the pixel itself).
    pub fn to_space(&self, px: Px, space: Space) -> Option<Px> {
        match space {
            Space::Screen => Some(px),
            Space::Pitch => {
                let cam = self.doc.calibration.as_ref()?.camera;
                cam.unproject_to_height(Point2::new(px[0], px[1]), 0.0).map(|w| [w.x, w.y])
            }
        }
    }

    pub fn to_pixel(&self, p: Px, space: Space) -> Option<Px> {
        match space {
            Space::Screen => Some(p),
            Space::Pitch => {
                let cam = self.doc.calibration.as_ref()?.camera;
                cam.project(&Point3::new(p[0], p[1], 0.0)).map(|q| [q.x, q.y])
            }
        }
    }

    /// The person whose box contains `px` (the smallest box when they overlap).
    pub fn player_at(&self, px: Px) -> Option<&'a football_notes_core::players::Detection> {
        self.doc
            .detections
            .iter()
            .filter(|d| d.class == Class::Person && px[0] >= d.bbox[0] && px[0] <= d.bbox[2] && px[1] >= d.bbox[1] && px[1] <= d.bbox[3])
            .min_by(|a, b| area(a.bbox).total_cmp(&area(b.bbox)))
    }

    /// The visible ring (in `space`) under `px`: the pointer inside it or near its edge, the
    /// nearest centre winning. Its centre and radius.
    pub fn ring_at(&self, px: Px, space: Space) -> Option<(Px, f64)> {
        let p = self.to_space(px, space)?;
        let slack = if space == Space::Pitch { 0.5 } else { 10.0 };
        self.rings(space).filter(|(c, r)| dist(*c, p) <= r * 1.2 + slack).min_by(|a, b| dist(a.0, p).total_cmp(&dist(b.0, p)))
    }

    /// The visible ring around point `p` (already in `space`), such as a player's feet.
    pub fn ring_around(&self, p: Px, space: Space) -> Option<(Px, f64)> {
        self.rings(space).filter(|(c, r)| dist(*c, p) <= r.max(if space == Space::Pitch { 0.6 } else { 15.0 })).min_by(|a, b| dist(a.0, p).total_cmp(&dist(b.0, p)))
    }

    fn rings(&self, space: Space) -> impl Iterator<Item = (Px, f64)> + 'a {
        self.doc.annotations.iter().filter(move |a| a.space == space && !a.hidden).filter_map(|a| match &a.shape {
            Shape::Ellipse(e) => Some((e.center, e.radius)),
            _ => None,
        })
    }

    /// Where a label pointing at `px` attaches: a ring (its centre, and its radius as the gap, so
    /// the pointer line starts at the ring), a ringed player's ring, a player's feet, or the point.
    pub fn label_anchor(&self, px: Px, space: Space) -> Option<(Px, Option<f64>)> {
        if let Some((c, r)) = self.ring_at(px, space) {
            return Some((c, Some(r)));
        }
        let at = self.snap(px, space)?;
        if self.player_at(px).is_some()
            && let Some((c, r)) = self.ring_around(at, space)
        {
            return Some((c, Some(r)));
        }
        Some((at, None))
    }

    /// A ring that fits around player `d`: a little wider than their box at their feet.
    pub fn ring_radius(&self, d: &football_notes_core::players::Detection, space: Space) -> Option<f64> {
        let half = match space {
            Space::Pitch => {
                let a = self.to_space([d.bbox[0], d.foot[1]], space)?;
                let b = self.to_space([d.bbox[2], d.foot[1]], space)?;
                return Some((dist(a, b) / 2.0 * 1.25).clamp(0.5, 1.6));
            }
            Space::Screen => (d.bbox[2] - d.bbox[0]) / 2.0,
        };
        Some((half * 1.25).clamp(10.0, 80.0))
    }

    /// The person standing in the ring centred at `center` (in `space`), if any.
    pub fn player_in_ring(&self, center: Px, radius: f64, space: Space) -> Option<&'a football_notes_core::players::Detection> {
        self.doc
            .detections
            .iter()
            .filter(|d| d.class == Class::Person)
            .filter_map(|d| {
                let at = match space {
                    Space::Pitch => d.pitch.or_else(|| self.to_space(d.foot, space))?,
                    Space::Screen => d.foot,
                };
                let r = dist(at, center);
                (r <= radius.max(if space == Space::Pitch { 0.6 } else { 15.0 })).then_some((d, r))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(d, _)| d)
    }

    /// `px` in `space`, snapped to a player's feet when it lands on a player.
    pub fn snap(&self, px: Px, space: Space) -> Option<Px> {
        if let Some(d) = self.player_at(px) {
            return match space {
                Space::Pitch => d.pitch.or_else(|| self.to_space(d.foot, space)),
                Space::Screen => Some(d.foot),
            };
        }
        self.to_space(px, space)
    }
}

fn area(b: [f64; 4]) -> f64 {
    (b[2] - b[0]) * (b[3] - b[1])
}

fn dist(a: Px, b: Px) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
}

/// Rounds coordinates to centimetres (or tenths of a pixel), so saved files stay tidy.
fn tidy(p: Px, space: Space) -> Value {
    let k = if space == Space::Pitch { 100.0 } else { 10.0 };
    json!([(p[0] * k).round() / k, (p[1] * k).round() / k])
}

/// The `add_annotation` argument a finished gesture makes, or `None` when the gesture is too
/// small or lands off the pitch. `points` are frame pixels: press and release for drags, every
/// click for multi-click tools, every sample for freehand.
pub fn build(tool: Tool, points: &[Px], doc: &Document) -> Option<Value> {
    let m = Mapping::new(doc);
    let space = m.space();
    let first = *points.first()?;
    let last = *points.last()?;
    let dragged = dist(first, last) > 6.0;
    let sp = match space {
        Space::Pitch => "pitch",
        Space::Screen => "screen",
    };
    let shape = match tool {
        Tool::Select | Tool::Camera => return None,
        Tool::Ring => {
            let center = m.snap(first, space)?;
            // Dragging sets the radius; a click on a player fits the ring to them, elsewhere
            // the default (1 m, or 30 px on screen).
            let radius = if dragged {
                let edge = m.to_space(last, space)?;
                dist(center, edge).max(0.3)
            } else if let Some(r) = m.player_at(first).and_then(|d| m.ring_radius(d, space)) {
                r
            } else if space == Space::Pitch {
                1.0
            } else {
                30.0
            };
            json!({"type": "ellipse", "center": tidy(center, space), "radius": (radius * 100.0).round() / 100.0})
        }
        Tool::Cone => {
            let apex = m.snap(first, space)?;
            let pitch = space == Space::Pitch;
            if !dragged {
                // Pointing at the right-hand goal, as long as the last cone (or the default).
                return Some(json!({"annotation": {"type": "cone", "apex": tidy(apex, space), "direction": 0.0, "space": sp}}));
            }
            let end = m.to_space(last, space)?;
            let d = [end[0] - apex[0], end[1] - apex[1]];
            let length = dist(apex, end).max(if pitch { 2.0 } else { 20.0 });
            json!({"type": "cone", "apex": tidy(apex, space), "direction": (d[1].atan2(d[0]).to_degrees() * 10.0).round() / 10.0, "length": (length * 10.0).round() / 10.0})
        }
        Tool::Arrow(line) => {
            if !dragged {
                return None;
            }
            let start = m.snap(first, space)?;
            let end = m.to_space(last, space)?;
            json!({"type": "arrow", "start": tidy(start, space), "end": tidy(end, space), "line": line})
        }
        Tool::Line => {
            if !dragged {
                return None;
            }
            json!({"type": "arrow", "start": tidy(m.snap(first, space)?, space), "end": tidy(m.snap(last, space)?, space), "head": {"length": 0.0}})
        }
        Tool::Distance => {
            if !dragged {
                return None;
            }
            json!({"type": "distance", "from": tidy(m.snap(first, space)?, space), "to": tidy(m.snap(last, space)?, space)})
        }
        Tool::Zone(shape @ (ZoneShape::Rectangle | ZoneShape::Ellipse | ZoneShape::Circle)) => {
            if !dragged {
                return None;
            }
            let a = m.to_space(first, space)?;
            let mut b = m.to_space(last, space)?;
            if shape == ZoneShape::Circle {
                // A square box (in metres on the pitch) holds a circle.
                let side = (b[0] - a[0]).abs().max((b[1] - a[1]).abs());
                b = [a[0] + side.copysign(b[0] - a[0]), a[1] + side.copysign(b[1] - a[1])];
            }
            let kind = if shape == ZoneShape::Rectangle { "rectangle" } else { "ellipse" };
            json!({"type": "zone", "kind": kind, "points": [tidy(a, space), tidy(b, space)]})
        }
        Tool::Zone(ZoneShape::Corners) => {
            let pts: Option<Vec<Value>> = points.iter().map(|p| m.to_space(*p, space).map(|q| tidy(q, space))).collect();
            let pts = pts?;
            if pts.len() < 3 {
                return None;
            }
            json!({"type": "zone", "points": pts})
        }
        Tool::Link => {
            let pts: Option<Vec<Value>> = points.iter().map(|p| m.snap(*p, space).map(|q| tidy(q, space))).collect();
            let pts = pts?;
            if pts.len() < 2 {
                return None;
            }
            json!({"type": "link", "points": pts})
        }
        Tool::Freehand => {
            let pts: Option<Vec<Value>> = thin(points, 3.0).iter().map(|p| m.to_space(*p, space).map(|q| tidy(q, space))).collect();
            let pts = pts?;
            if pts.len() < 2 {
                return None;
            }
            json!({"type": "freehand", "points": pts})
        }
        Tool::Spotlight => {
            let center = m.to_space(first, space)?;
            let radius = if dragged { dist(center, m.to_space(last, space)?).max(0.5) } else if space == Space::Pitch { 3.0 } else { 80.0 };
            json!({"type": "spotlight", "holes": [{"kind": "circle", "center": tidy(center, space), "radius": (radius * 100.0).round() / 100.0}]})
        }
        Tool::Label => {
            // Text comes from the player picker; this only places it. On a ring (or a ringed
            // player) the pointer line starts at the ring.
            let (target, ring) = m.label_anchor(first, space)?;
            let mut v = json!({"type": "label", "text": "Name", "target": tidy(target, space), "layer": "top"});
            if let Some(r) = ring {
                v["gap"] = json!(r);
            }
            v
        }
        Tool::GrassText => {
            // Only on a pitch the camera is known for; under the players, like the paint.
            if space != Space::Pitch {
                return None;
            }
            json!({"type": "label", "text": "Text", "target": tidy(m.to_space(first, space)?, space), "on_grass": true, "pointer": false, "layer": "under_players"})
        }
    };
    let mut v = shape;
    v["space"] = json!(sp);
    Some(json!({ "annotation": v }))
}

/// Drops samples closer than `min` pixels to the last kept one.
fn thin(points: &[Px], min: f64) -> Vec<Px> {
    let mut out: Vec<Px> = Vec::new();
    for p in points {
        if out.last().is_none_or(|q| dist(*q, *p) >= min) {
            out.push(*p);
        }
    }
    if let (Some(l), Some(o)) = (points.last(), out.last())
        && l != o
    {
        out.push(*l);
    }
    out
}

/// A draggable point of a drawing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    /// Point `i` of the drawing's geometry, in the order of [`points`].
    Point(usize),
    /// A ring's or circular hole's edge (sets the radius).
    Radius(usize),
    /// A label's text position (sets the offset, in pixels).
    LabelText,
    /// A vision cone's far middle (sets the direction and the length), or the dot that turns
    /// text on the grass.
    Aim,
    /// A vision cone's far corner (sets the spread).
    Spread,
}

/// The drawing's editable points in its own space.
pub fn points(a: &Annotation) -> Vec<Px> {
    match &a.shape {
        Shape::Arrow(x) => {
            let mut v = vec![x.start];
            v.extend(x.controls.iter().copied());
            v.push(x.end);
            v
        }
        Shape::Ellipse(x) => vec![x.center],
        Shape::Cone(x) => vec![x.apex],
        Shape::Zone(x) => x.points.clone(),
        Shape::Link(x) => x.points.clone(),
        Shape::Distance(x) => vec![x.from, x.to],
        Shape::Label(x) => vec![x.target],
        Shape::Spotlight(x) => x
            .holes
            .iter()
            .flat_map(|h| match h {
                Hole::Circle { center, .. } => vec![*center],
                Hole::Polygon { points } => points.clone(),
            })
            .collect(),
        Shape::Freehand(x) => x.points.clone(),
        Shape::Trail(_) => Vec::new(),
    }
}

fn set_points(a: &mut Annotation, pts: &[Px]) {
    let mut it = pts.iter().copied();
    let mut next = |p: &mut Px| {
        if let Some(q) = it.next() {
            *p = q;
        }
    };
    match &mut a.shape {
        Shape::Arrow(x) => {
            next(&mut x.start);
            x.controls.iter_mut().for_each(&mut next);
            next(&mut x.end);
        }
        Shape::Ellipse(x) => next(&mut x.center),
        Shape::Cone(x) => next(&mut x.apex),
        Shape::Zone(x) => x.points.iter_mut().for_each(next),
        Shape::Link(x) => x.points.iter_mut().for_each(next),
        Shape::Distance(x) => {
            next(&mut x.from);
            next(&mut x.to);
        }
        Shape::Label(x) => next(&mut x.target),
        Shape::Spotlight(x) => {
            for h in &mut x.holes {
                match h {
                    Hole::Circle { center, .. } => next(center),
                    Hole::Polygon { points } => points.iter_mut().for_each(&mut next),
                }
            }
        }
        Shape::Freehand(x) => x.points.iter_mut().for_each(next),
        Shape::Trail(_) => {}
    }
}

/// Which of [`Annotation::pins`] (the points that can each follow a player in a clip) point
/// handle `i` belongs to: an arrow's bend points belong to none, a polygon hole's corners to
/// that hole.
pub fn pin_of(a: &Annotation, i: usize) -> Option<usize> {
    match &a.shape {
        Shape::Arrow(x) => match i {
            0 => Some(0),
            _ if i == x.controls.len() + 1 => Some(1),
            _ => None,
        },
        Shape::Spotlight(x) => {
            let mut n = 0;
            for (hole, h) in x.holes.iter().enumerate() {
                n += match h {
                    Hole::Circle { .. } => 1,
                    Hole::Polygon { points } => points.len(),
                };
                if i < n {
                    return Some(hole);
                }
            }
            None
        }
        Shape::Freehand(_) | Shape::Trail(_) | Shape::Cone(_) => None,
        _ => Some(i),
    }
}

/// What to call pin `i` of the drawing in the inspector.
pub fn pin_name(a: &Annotation, i: usize) -> String {
    match &a.shape {
        Shape::Arrow(_) => ["Start", "End"].get(i).unwrap_or(&"End").to_string(),
        Shape::Distance(_) => ["From", "To"].get(i).unwrap_or(&"To").to_string(),
        Shape::Zone(_) => format!("Corner {}", i + 1),
        Shape::Spotlight(_) => format!("Hole {}", i + 1),
        _ => format!("Point {}", i + 1),
    }
}

/// Handles with their position in frame pixels (where to draw and grab them). Freehand
/// drawings have no point handles (they move as a whole).
pub fn handles(a: &Annotation, doc: &Document) -> Vec<(Handle, Px)> {
    let m = Mapping::new(doc);
    let mut out = Vec::new();
    if !matches!(a.shape, Shape::Freehand(_)) {
        for (i, p) in points(a).into_iter().enumerate() {
            if let Some(px) = m.to_pixel(p, a.space) {
                out.push((Handle::Point(i), px));
            }
        }
    }
    let ring = |center: Px, radius: f64| m.to_pixel([center[0] + radius, center[1]], a.space);
    match &a.shape {
        Shape::Ellipse(x) => out.extend(ring(x.center, x.radius).map(|p| (Handle::Radius(0), p))),
        Shape::Cone(x) => {
            out.extend(m.to_pixel(x.tip(), a.space).map(|p| (Handle::Aim, p)));
            out.extend(m.to_pixel(x.at(x.spread / 2.0, x.length), a.space).map(|p| (Handle::Spread, p)));
        }
        Shape::Spotlight(x) => {
            for (i, h) in x.holes.iter().enumerate() {
                if let Hole::Circle { center, radius } = h {
                    out.extend(ring(*center, *radius).map(|p| (Handle::Radius(i), p)));
                }
            }
        }
        Shape::Label(x) if x.on_grass && a.space == Space::Pitch => out.extend(m.to_pixel(grass_turn_point(x), a.space).map(|p| (Handle::Aim, p))),
        Shape::Label(x) => {
            if let Some(t) = m.to_pixel(x.target, a.space) {
                out.push((Handle::LabelText, [t[0] + x.offset[0], t[1] + x.offset[1]]));
            }
        }
        _ => {}
    }
    out
}

/// The drawing with `handle` moved to frame pixel `px`.
pub fn move_handle(a: &Annotation, handle: Handle, px: Px, doc: &Document) -> Option<Annotation> {
    let m = Mapping::new(doc);
    let mut out = a.clone();
    match handle {
        Handle::Point(_) if matches!(a.shape, Shape::Label(_)) => {
            // A label's point snaps onto rings and players, and starts its line at the ring.
            let (target, ring) = m.label_anchor(px, a.space)?;
            let Shape::Label(x) = &mut out.shape else { return None };
            x.target = target;
            x.gap = ring.unwrap_or(LABEL_GAP);
        }
        Handle::Point(i) => {
            let mut pts = points(a);
            *pts.get_mut(i)? = m.to_space(px, a.space)?;
            set_points(&mut out, &pts);
        }
        Handle::Radius(i) => {
            let p = m.to_space(px, a.space)?;
            match &mut out.shape {
                Shape::Ellipse(x) => x.radius = dist(x.center, p).max(0.2),
                Shape::Spotlight(x) => {
                    if let Some(Hole::Circle { center, radius }) = x.holes.get_mut(i) {
                        *radius = dist(*center, p).max(0.3);
                    }
                }
                _ => return None,
            }
        }
        Handle::Aim => {
            let p = m.to_space(px, a.space)?;
            match &mut out.shape {
                Shape::Cone(x) => {
                    let d = [p[0] - x.apex[0], p[1] - x.apex[1]];
                    x.direction = (d[1].atan2(d[0]).to_degrees() * 10.0).round() / 10.0;
                    x.length = (dist(x.apex, p).max(if a.space == Space::Pitch { 1.0 } else { 10.0 }) * 10.0).round() / 10.0;
                }
                // Text on the grass turns to read towards the dot.
                Shape::Label(x) => x.angle_deg = ((p[1] - x.target[1]).atan2(p[0] - x.target[0]).to_degrees() * 10.0).round() / 10.0,
                _ => return None,
            }
        }
        Handle::Spread => {
            let p = m.to_space(px, a.space)?;
            let Shape::Cone(x) = &mut out.shape else { return None };
            let off = (p[1] - x.apex[1]).atan2(p[0] - x.apex[0]).to_degrees() - x.direction;
            let off = (off + 540.0).rem_euclid(360.0) - 180.0;
            x.spread = (off.abs() * 2.0).clamp(5.0, 350.0).round();
        }
        Handle::LabelText => {
            let Shape::Label(x) = &mut out.shape else { return None };
            let t = m.to_pixel(x.target, a.space)?;
            x.offset = [(px[0] - t[0]).round(), (px[1] - t[1]).round()];
        }
    }
    Some(out)
}

/// Where the dot that turns text on the grass sits: along its reading direction, past the
/// middle of the text.
pub fn grass_turn_point(l: &football_notes_core::annotation::Label) -> Px {
    let t = l.angle_deg.to_radians();
    let r = l.grass_size * 2.0 + 1.0;
    [l.target[0] + r * t.cos(), l.target[1] + r * t.sin()]
}

/// A label's gap when it points at no ring (the document default).
const LABEL_GAP: f64 = 1.1;

/// The labels attached to ring `before` (pointing at its centre), moved and resized to follow
/// it as `after`. Not a ring, or nothing attached: empty.
pub fn followers(before: &Annotation, after: &Annotation, doc: &Document) -> Vec<Annotation> {
    let (Shape::Ellipse(b), Shape::Ellipse(a)) = (&before.shape, &after.shape) else { return Vec::new() };
    if b.center == a.center && b.radius == a.radius {
        return Vec::new();
    }
    attached_labels(before, doc)
        .into_iter()
        .map(|l| {
            let mut l = l.clone();
            if let Shape::Label(x) = &mut l.shape {
                x.target = a.center;
                if (x.gap - b.radius).abs() < 0.05 * b.radius.max(1.0) {
                    x.gap = a.radius;
                }
            }
            l
        })
        .collect()
}

/// The labels pointing at ring `ring`'s centre.
pub fn attached_labels<'d>(ring: &Annotation, doc: &'d Document) -> Vec<&'d Annotation> {
    let Shape::Ellipse(e) = &ring.shape else { return Vec::new() };
    let eps = if ring.space == Space::Pitch { 0.05 } else { 1.0 };
    doc.annotations.iter().filter(|a| a.space == ring.space && matches!(&a.shape, Shape::Label(l) if dist(l.target, e.center) <= eps)).collect()
}

/// The drawing dragged as a whole from frame pixel `from` to `to`: in pitch space every point
/// moves by the same distance on the grass, so the drawing keeps its shape on the pitch.
pub fn translate(a: &Annotation, from: Px, to: Px, doc: &Document) -> Option<Annotation> {
    let m = Mapping::new(doc);
    let (f, t) = (m.to_space(from, a.space)?, m.to_space(to, a.space)?);
    let d = [t[0] - f[0], t[1] - f[1]];
    let pts: Vec<Px> = points(a).iter().map(|p| [p[0] + d[0], p[1] + d[1]]).collect();
    let mut out = a.clone();
    set_points(&mut out, &pts);
    Some(out)
}

/// The JSON merge patch that turns `before` into `after` (only the fields that changed).
pub fn diff(before: &Annotation, after: &Annotation) -> Value {
    fn walk(a: &Value, b: &Value) -> Option<Value> {
        match (a, b) {
            (Value::Object(x), Value::Object(y)) => {
                let mut out = serde_json::Map::new();
                for (k, vb) in y {
                    match x.get(k) {
                        Some(va) => {
                            if let Some(d) = walk(va, vb) {
                                out.insert(k.clone(), d);
                            }
                        }
                        None => {
                            out.insert(k.clone(), vb.clone());
                        }
                    }
                }
                for k in x.keys() {
                    if !y.contains_key(k) {
                        out.insert(k.clone(), Value::Null);
                    }
                }
                (!out.is_empty()).then_some(Value::Object(out))
            }
            _ => (a != b).then(|| b.clone()),
        }
    }
    let a = serde_json::to_value(before).unwrap_or_default();
    let b = serde_json::to_value(after).unwrap_or_default();
    walk(&a, &b).unwrap_or_else(|| json!({}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use football_notes_core::Camera;
    use football_notes_core::document::Calibration;
    use football_notes_core::players::Detection;
    use nalgebra::Vector2;

    fn calibrated() -> Document {
        let camera = Camera::look_at(Point3::new(-8.0, -62.0, 21.0), Point3::new(-30.0, 2.0, 0.0), 1050.0, Vector2::new(480.0, 270.0));
        Document { calibration: Some(Calibration::new("manual", [960, 540], camera, 0.0)), ..Document::default() }
    }

    fn px_of(doc: &Document, p: Px) -> Px {
        Mapping::new(doc).to_pixel(p, Space::Pitch).unwrap()
    }

    #[test]
    fn a_drag_makes_a_pitch_arrow_starting_at_a_players_feet() {
        let mut doc = calibrated();
        let feet = px_of(&doc, [-30.0, 2.0]);
        let d: Detection = serde_json::from_value(json!({
            "id": "p3", "class": "person",
            "bbox": [feet[0] - 12.0, feet[1] - 60.0, feet[0] + 12.0, feet[1]],
            "foot": feet, "pitch": [-30.0, 2.0]
        }))
        .unwrap();
        doc.detections.push(d);
        let end = px_of(&doc, [-20.0, 8.0]);
        let v = build(Tool::Arrow(LineKind::Dashed), &[[feet[0] + 3.0, feet[1] - 30.0], end], &doc).unwrap();
        let a = &v["annotation"];
        assert_eq!(a["type"], "arrow");
        assert_eq!(a["space"], "pitch");
        assert_eq!(a["line"], "dashed");
        assert_eq!(a["start"], json!([-30.0, 2.0]), "snapped to the player's feet");
        assert_eq!(a["end"], json!([-20.0, 8.0]));
        // A click is not an arrow.
        assert!(build(Tool::Arrow(LineKind::Solid), &[end, end], &doc).is_none());
    }

    #[test]
    fn rings_zones_and_screen_drawings() {
        let doc = calibrated();
        let c = px_of(&doc, [-30.0, 2.0]);
        let ring = build(Tool::Ring, &[c, c], &doc).unwrap();
        assert_eq!(ring["annotation"]["radius"], 1.0);
        let edge = px_of(&doc, [-28.0, 2.0]);
        let ring = build(Tool::Ring, &[c, edge], &doc).unwrap();
        assert_eq!(ring["annotation"]["radius"], 2.0);
        let corners: Vec<Px> = [[-35.0, 0.0], [-25.0, 0.0], [-25.0, 10.0]].iter().map(|p| px_of(&doc, *p)).collect();
        let zone = build(Tool::Zone(ZoneShape::Corners), &corners, &doc).unwrap();
        assert_eq!(zone["annotation"]["points"][2], json!([-25.0, 10.0]));
        assert!(build(Tool::Zone(ZoneShape::Corners), &corners[..2], &doc).is_none(), "a zone needs three corners");
        // Uncalibrated frames draw in pixels.
        let plain = Document::default();
        let v = build(Tool::Arrow(LineKind::Solid), &[[10.0, 10.0], [200.0, 50.0]], &plain).unwrap();
        assert_eq!(v["annotation"]["space"], "screen");
        assert_eq!(v["annotation"]["end"], json!([200.0, 50.0]));
    }

    #[test]
    fn handles_move_and_drawings_translate_on_the_grass() {
        let doc = calibrated();
        let a: Annotation = serde_json::from_value(json!({"id": "a1", "type": "arrow", "start": [-30.0, 2.0], "end": [-20.0, 8.0], "controls": [[-25.0, 2.0]]})).unwrap();
        let hs = handles(&a, &doc);
        assert_eq!(hs.len(), 3);
        assert_eq!(hs[0].0, Handle::Point(0));
        let moved = move_handle(&a, Handle::Point(2), px_of(&doc, [-18.0, 10.0]), &doc).unwrap();
        let Shape::Arrow(x) = &moved.shape else { panic!() };
        assert!((x.end[0] + 18.0).abs() < 1e-6 && (x.end[1] - 10.0).abs() < 1e-6, "{:?}", x.end);
        assert_eq!(x.controls[0], [-25.0, 2.0], "other points stay");

        let t = translate(&a, px_of(&doc, [-30.0, 2.0]), px_of(&doc, [-29.0, 4.0]), &doc).unwrap();
        let Shape::Arrow(x) = &t.shape else { panic!() };
        assert!((x.start[0] + 29.0).abs() < 1e-6 && (x.end[1] - 10.0).abs() < 1e-6);

        let patch = diff(&a, &t);
        assert!(patch.get("style").is_none(), "only geometry changed: {patch}");
        assert!(patch["start"].is_array() && patch["end"].is_array());

        let ring: Annotation = serde_json::from_value(json!({"type": "ellipse", "center": [-30.0, 2.0]})).unwrap();
        let r = move_handle(&ring, Handle::Radius(0), px_of(&doc, [-27.5, 2.0]), &doc).unwrap();
        let Shape::Ellipse(e) = &r.shape else { panic!() };
        assert!((e.radius - 2.5).abs() < 1e-6);
    }
}
