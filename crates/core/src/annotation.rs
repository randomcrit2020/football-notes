//! Drawings. Pitch-space points are canonical metres `[x, y]` (origin at the centre spot, see
//! the crate docs); screen-space points are source-image pixels `[x, y]`.

use serde::{Deserialize, Serialize};

use crate::style::Style;

pub type P2 = [f64; 2];

/// `pitch`: points are metres on the pitch (origin at the centre spot, x towards the right-hand
/// goal, y towards the far touchline) and the drawing follows the perspective; `screen`: points
/// are frame pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Space {
    #[default]
    Pitch,
    Screen,
}

/// Where a drawing sits in the layer stack: frame, `under_players`, player cutout,
/// `over_players`, `top`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Layer {
    #[default]
    UnderPlayers,
    OverPlayers,
    Top,
}

/// A drawing: common fields plus a `type` (arrow, ellipse, zone, link, distance, label,
/// spotlight, freehand) with that type's own fields.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Annotation {
    /// Unique within the document; assigned on add when empty.
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub layer: Layer,
    #[serde(default)]
    pub space: Space,

    /// Hidden drawings stay in the document but are not rendered.
    #[serde(default, skip_serializing_if = "is_false")]
    pub hidden: bool,
    #[serde(default)]
    pub style: Style,
    #[serde(flatten)]
    pub shape: Shape,
}

fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Shape {
    Arrow(Arrow),
    Ellipse(Ellipse),
    Zone(Zone),
    Link(Link),
    Distance(Distance),
    Label(Label),
    Spotlight(Spotlight),
    Freehand(Freehand),
}

impl Shape {
    pub fn type_name(&self) -> &'static str {
        match self {
            Shape::Arrow(_) => "arrow",
            Shape::Ellipse(_) => "ellipse",
            Shape::Zone(_) => "zone",
            Shape::Link(_) => "link",
            Shape::Distance(_) => "distance",
            Shape::Label(_) => "label",
            Shape::Spotlight(_) => "spotlight",
            Shape::Freehand(_) => "freehand",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LineKind {
    /// Passes.
    #[default]
    Solid,
    /// Runs.
    Dashed,
    /// Dribbles.
    Wavy,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
/// The arrowhead. Sizes are multiples of the shaft width (`style.width`), so a narrow arrow gets
/// a small head; raise `length` and `width` for a bigger head on a narrow shaft.
pub struct Head {
    /// Length and full width as multiples of the shaft width. Zero length: no head.
    pub length: f64,
    pub width: f64,
    /// How far the back edge is notched towards the tip, as a fraction of the head length.
    pub notch: f64,
}

impl Default for Head {
    fn default() -> Self {
        Head { length: 3.2, width: 3.2, notch: 0.12 }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Arrow {
    pub start: P2,
    pub end: P2,
    /// Up to two Bézier control points; none is a straight arrow.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub controls: Vec<P2>,
    #[serde(default)]
    pub line: LineKind,
    /// Peak height of the smooth bump the arrow follows (metres, pitch space only).
    #[serde(default)]
    pub lift: f64,
    /// Roll of the whole arrow about its centreline: 0° lies flat on the grass, 90° stands
    /// upright like a banner (pitch space only).
    #[serde(default)]
    pub roll_deg: f64,
    #[serde(default)]
    pub head: Head,
    /// 0 keeps the shaft width constant; 1 narrows the tail to a point.
    #[serde(default)]
    pub taper: f64,
    /// Fraction of the length over which the tail fades in.
    #[serde(default)]
    pub fade: f64,
    /// Dash and gap lengths for dashed arrows, as multiples of the shaft width.
    #[serde(default = "default_dash")]
    pub dash: [f64; 2],
    /// Amplitude and wavelength for wavy arrows, as multiples of the shaft width.
    #[serde(default = "default_wave")]
    pub wave: [f64; 2],
}

pub fn default_dash() -> [f64; 2] {
    [2.8, 1.9]
}

fn default_wave() -> [f64; 2] {
    [0.8, 4.2]
}

impl Arrow {
    pub fn straight(start: P2, end: P2) -> Arrow {
        Arrow {
            start,
            end,
            controls: Vec::new(),
            line: LineKind::Solid,
            lift: 0.0,
            roll_deg: 0.0,
            head: Head::default(),
            taper: 0.0,
            fade: 0.0,
            dash: default_dash(),
            wave: default_wave(),
        }
    }

    /// Control polygon: start, controls, end.
    pub fn control_points(&self) -> Vec<P2> {
        let mut v = vec![self.start];
        v.extend(self.controls.iter().take(2).copied());
        v.push(self.end);
        v
    }
}

/// A ring on the grass around a player's foot point.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Ellipse {
    pub center: P2,
    /// Ring radius (pitch: metres, screen: pixels).
    #[serde(default = "default_radius")]
    pub radius: f64,
    /// Soft glow around the ring.
    #[serde(default)]
    pub glow: bool,
}

fn default_radius() -> f64 {
    1.1
}

/// How a zone's points make its outline.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ZoneKind {
    /// The points are the corners, in order (at least three).
    #[default]
    Polygon,
    /// Two opposite corners of a rectangle whose sides run along the axes: on the pitch, along
    /// the touchline and the goal line.
    Rectangle,
    /// Two opposite corners of the rectangle the ellipse fits in; equal sides make a circle.
    Ellipse,
}

impl ZoneKind {
    fn is_polygon(&self) -> bool {
        *self == ZoneKind::Polygon
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Zone {
    pub points: Vec<P2>,
    #[serde(default, skip_serializing_if = "ZoneKind::is_polygon")]
    pub kind: ZoneKind,
}

impl Zone {
    /// The outline as corners in the zone's space: the points themselves, a rectangle's four
    /// corners, or an ellipse sampled smoothly enough to draw.
    pub fn outline(&self) -> Vec<P2> {
        match (self.kind, self.points.as_slice()) {
            (ZoneKind::Polygon, _) | (_, [] | [_]) => self.points.clone(),
            (ZoneKind::Rectangle, [a, b, ..]) => vec![*a, [b[0], a[1]], *b, [a[0], b[1]]],
            (ZoneKind::Ellipse, [a, b, ..]) => {
                let (cx, cy) = ((a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0);
                let (rx, ry) = ((b[0] - a[0]).abs() / 2.0, (b[1] - a[1]).abs() / 2.0);
                (0..72).map(|i| i as f64 / 72.0 * std::f64::consts::TAU).map(|t| [cx + rx * t.cos(), cy + ry * t.sin()]).collect()
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Link {
    pub points: Vec<P2>,
    #[serde(default)]
    pub dashed: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Distance {
    pub from: P2,
    pub to: P2,
    #[serde(default = "default_decimals")]
    pub decimals: u8,
}

fn default_decimals() -> u8 {
    1
}

/// How a screen label is drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LabelFrame {
    /// Broadcast style: plain text on a thin underline in the drawing colour, with a leader
    /// line from the player. Hides little of the picture.
    #[default]
    Underline,
    /// Text in a filled box (`style.fill`).
    Box,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Label {
    pub text: String,
    /// What the label points at (a player's foot point, usually).
    pub target: P2,
    /// Where the label sits relative to the projected target, in pixels. Underline labels: the
    /// end of the underline nearest the player (the text runs away from the player, to the left
    /// when x is negative). Box labels: the centre of the box.
    #[serde(default = "default_label_offset")]
    pub offset: P2,
    /// Draw the leader line from the player to the label.
    #[serde(default = "default_true")]
    pub pointer: bool,
    #[serde(default)]
    pub frame: LabelFrame,
    /// The leader starts this far from the target (metres on the pitch, pixels on the screen),
    /// so it touches a ring of that radius instead of the player's feet.
    #[serde(default = "default_label_gap")]
    pub gap: f64,
    /// Paint the text flat on the grass in perspective instead of a screen box.
    #[serde(default)]
    pub on_grass: bool,
    /// Reading direction on the grass, degrees from +x towards +y.
    #[serde(default)]
    pub angle_deg: f64,
    /// Cap height of text on the grass, metres.
    #[serde(default = "default_grass_size")]
    pub grass_size: f64,
    /// The line-up player this label names: changing the label template rewrites its text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roster_id: Option<String>,
}

fn default_grass_size() -> f64 {
    2.4
}

fn default_label_offset() -> P2 {
    [-30.0, 62.0]
}

fn default_label_gap() -> f64 {
    1.1
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Hole {
    Circle { center: P2, radius: f64 },
    Polygon { points: Vec<P2> },
}

/// Dims everything outside the holes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Spotlight {
    pub holes: Vec<Hole>,
    /// Darkness outside the holes, 0–1.
    #[serde(default = "default_dim")]
    pub dim: f64,
    /// Soft edge, pixels.
    #[serde(default = "default_feather")]
    pub feather: f64,
}

fn default_dim() -> f64 {
    0.55
}

fn default_feather() -> f64 {
    10.0
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Freehand {
    pub points: Vec<P2>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minimal_json_fills_defaults() {
        let a: Annotation = serde_json::from_str(r#"{"type":"arrow","start":[0,0],"end":[10,5],"line":"dashed"}"#).unwrap();
        assert_eq!(a.layer, Layer::UnderPlayers);
        assert_eq!(a.space, Space::Pitch);
        let Shape::Arrow(arrow) = &a.shape else { panic!() };
        assert_eq!(arrow.line, LineKind::Dashed);
        assert_eq!(arrow.head, Head::default());
        let back = serde_json::to_value(&a).unwrap();
        assert_eq!(back["type"], "arrow");
        assert_eq!(back["style"]["color"], "#FFFFFF");
    }

    #[test]
    fn spotlight_holes_are_tagged() {
        let a: Annotation =
            serde_json::from_str(r#"{"type":"spotlight","layer":"over_players","holes":[{"kind":"circle","center":[1,2],"radius":3}]}"#).unwrap();
        let Shape::Spotlight(s) = &a.shape else { panic!() };
        assert_eq!(s.holes[0], Hole::Circle { center: [1.0, 2.0], radius: 3.0 });
        assert_eq!(s.dim, 0.55);
    }
}
