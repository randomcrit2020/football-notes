//! Drawings to flat primitives: perspective geometry through the camera.

use football_notes_core::annotation::{self, Annotation, Arrow, Hole, LabelFrame, Layer, LineKind, Shape, Space};
use football_notes_core::camera::Camera;
use football_notes_core::curve::{Path, V2, dash_intervals, v};
use football_notes_core::document::Document;
use football_notes_core::style::{Color, Style};
use nalgebra::{Point3, Vector2, Vector3};

use crate::prim::{Group, P, Prim, orient};
use crate::text::Fonts;

/// A drawing that could not be flattened, and why.
#[derive(Clone, Debug, PartialEq)]
pub struct Skipped {
    pub id: String,
    pub reason: String,
}

/// Maps plane points (pitch metres plus a height, or screen pixels) to image pixels.
#[derive(Clone, Copy)]
struct Mapper<'a> {
    cam: Option<&'a Camera>,
}

impl Mapper<'_> {
    fn map(&self, p: V2, h: f64) -> Option<P> {
        self.map3(Vector3::new(p.x, p.y, h))
    }

    fn map3(&self, w: Vector3<f64>) -> Option<P> {
        let out = match self.cam {
            Some(c) => c.project(&Point3::from(w))?,
            None => P::new(w.x, w.y),
        };
        (out.x.abs() < 1e6 && out.y.abs() < 1e6).then_some(out)
    }

    fn is_pitch(&self) -> bool {
        self.cam.is_some()
    }
}

/// The document's camera, rescaled when the frame has a different size than the calibration.
pub fn camera_for(doc: &Document, size: (u32, u32)) -> Option<Camera> {
    let cal = doc.calibration.as_ref()?;
    let mut cam = cal.camera;
    let (sx, sy) = (size.0 as f64 / cal.image_size[0] as f64, size.1 as f64 / cal.image_size[1] as f64);
    if (sx - 1.0).abs() > 1e-9 || (sy - 1.0).abs() > 1e-9 {
        cam.focal *= sy;
        cam.principal = Vector2::new(cam.principal.x * sx, cam.principal.y * sy);
    }
    Some(cam)
}

/// Every visible drawing of the document as primitive groups, in painting order.
pub fn flatten_document(doc: &Document, size: (u32, u32), fonts: &mut Fonts) -> (Vec<(Layer, Group)>, Vec<Skipped>) {
    let cam = camera_for(doc, size);
    let mut groups = Vec::new();
    let mut skipped = Vec::new();
    for a in doc.annotations.iter().filter(|a| !a.hidden) {
        match flatten(a, cam.as_ref(), size, fonts) {
            Ok(prims) => groups.push((a.layer, Group { id: a.id.clone(), prims, opacity: a.style.opacity.clamp(0.0, 1.0) })),
            Err(reason) => skipped.push(Skipped { id: a.id.clone(), reason }),
        }
    }
    (groups, skipped)
}

pub fn flatten(a: &Annotation, cam: Option<&Camera>, size: (u32, u32), fonts: &mut Fonts) -> Result<Vec<Prim>, String> {
    let m = match a.space {
        Space::Pitch => Mapper { cam: Some(cam.ok_or("pitch drawing but the frame is not calibrated")?) },
        Space::Screen => Mapper { cam: None },
    };
    let k = Ctx { m, st: &a.style, px: size.1 as f64 / 1080.0 };
    match &a.shape {
        Shape::Arrow(x) => k.arrow(x),
        Shape::Ellipse(x) => k.ellipse(x),
        Shape::Zone(x) => k.zone(x),
        Shape::Link(x) => k.link(x),
        Shape::Distance(x) => k.distance(x),
        Shape::Label(x) => k.label(x, fonts),
        Shape::Spotlight(x) => k.spotlight(x),
        Shape::Freehand(x) => k.freehand(x),
        Shape::Trail(x) => k.trail(x),
        Shape::Cone(x) => k.cone(x),
    }
}

struct Ctx<'a> {
    m: Mapper<'a>,
    st: &'a Style,
    /// Pixel scale relative to a 1080-line frame, for shadows and other screen effects.
    px: f64,
}

const SHADOW: Color = Color::rgba(0, 0, 0, 110);

impl Ctx<'_> {
    fn step(&self) -> f64 {
        if self.m.is_pitch() { 0.2 } else { 2.0 }
    }

    fn width(&self) -> f64 {
        self.st.width.max(1e-3)
    }

    /// A band of varying width along `path`, at varying height, as one closed contour.
    fn ribbon(&self, path: &Path, width: impl Fn(f64) -> f64, height: impl Fn(f64) -> f64) -> Option<Vec<P>> {
        self.ribbon3d(path, width, height, 0.0, 0.0)
    }

    /// Like `ribbon`, but rolled about its centreline by `roll` (0 lies on the grass, π/2 stands
    /// upright) and raised by `raise` metres.
    fn ribbon3d(&self, path: &Path, width: impl Fn(f64) -> f64, height: impl Fn(f64) -> f64, roll: f64, raise: f64) -> Option<Vec<P>> {
        if path.samples.len() < 2 {
            return None;
        }
        let (c, s) = (roll.cos(), roll.sin());
        let mut left = Vec::with_capacity(path.samples.len() * 2);
        let mut right = Vec::with_capacity(path.samples.len());
        for p in &path.samples {
            let n = p.normal();
            let side = Vector3::new(n.x * c, n.y * c, s) * (width(p.s) / 2.0);
            let centre = Vector3::new(p.p.x, p.p.y, height(p.s) + raise);
            left.push(self.m.map3(centre + side)?);
            right.push(self.m.map3(centre - side)?);
        }
        right.reverse();
        left.extend(right);
        Some(orient(left))
    }
    fn polygon(&self, pts: &[V2]) -> Option<Vec<P>> {
        let mut closed = pts.to_vec();
        closed.push(pts[0]);
        let path = Path::polyline(&closed, self.step() * 2.0);
        let mut out: Vec<P> = path.samples.iter().map(|s| self.m.map(s.p, 0.0)).collect::<Option<_>>()?;
        out.pop();
        Some(orient(out))
    }

    fn circle(&self, c: V2, r: f64) -> Option<Vec<P>> {
        let pts: Vec<V2> = (0..96).map(|i| c + V2::new(r * (i as f64 * std::f64::consts::TAU / 96.0).cos(), r * (i as f64 * std::f64::consts::TAU / 96.0).sin())).collect();
        let out: Vec<P> = pts.iter().map(|p| self.m.map(*p, 0.0)).collect::<Option<_>>()?;
        Some(orient(out))
    }

    fn shadow_of(&self, contours: &[Vec<P>]) -> Prim {
        let (dx, dy) = (1.5 * self.px, 2.5 * self.px);
        let moved = contours.iter().map(|c| c.iter().map(|p| P::new(p.x + dx, p.y + dy)).collect()).collect();
        Prim::Fill { contours: moved, color: SHADOW, fade: None, blur: 2.5 * self.px }
    }

    fn outline(&self, contours: &[Vec<P>], out: &mut Vec<Prim>) {
        if let Some(o) = &self.st.outline {
            for c in contours {
                out.push(Prim::Stroke { points: c.clone(), closed: true, width: o.width * self.px, color: o.color });
            }
        }
    }

    fn arrow(&self, a: &Arrow) -> Result<Vec<Prim>, String> {
        let ctrl: Vec<V2> = a.control_points().into_iter().map(v).collect();
        let w = self.width();
        let path = Path::bezier(&ctrl, self.step());
        let len = path.length();
        if len < 1e-6 {
            return Err("arrow has zero length".into());
        }
        let pitch = self.m.is_pitch();
        let lift = if pitch { a.lift.max(0.0) } else { 0.0 };
        let height = |s: f64| {
            let u = (s / len).clamp(0.0, 1.0);
            lift * 4.0 * u * (1.0 - u)
        };
        let roll = if pitch { a.roll_deg.clamp(0.0, 90.0).to_radians() } else { 0.0 };
        let hw = if a.head.length > 0.0 { a.head.width.max(1.0) * w } else { 0.0 };
        // A rolled arrow is lifted so its lower edge stays on (or above) the grass.
        let raise = hw.max(w) / 2.0 * roll.sin();
        let mut hl = if hw > 0.0 { (a.head.length * w).min(len * 0.5) } else { 0.0 };
        if hl > 0.0 && pitch {
            hl = self.legible_head_length(&path, len, hl, hw, roll, raise, &height);
        }
        // A flat head overlaps the shaft a little (the fill unites them).
        let shaft_end = len - hl * 0.8;
        let taper = a.taper.clamp(0.0, 1.0);
        let width_at = |s: f64| w * (1.0 - taper * (1.0 - (s / len).clamp(0.0, 1.0)));

        let base = path.slice(0.0, shaft_end);
        let (shaft, to_arrow) = match a.line {
            LineKind::Wavy => {
                let wp = base.wavy(a.wave[0] * w, a.wave[1] * w);
                let k = if wp.length() > 0.0 { shaft_end / wp.length() } else { 1.0 };
                (wp, k)
            }
            _ => (base, 1.0),
        };
        let pieces: Vec<Path> = match a.line {
            LineKind::Dashed => dash_intervals(shaft.length(), a.dash[0] * w, a.dash[1] * w).into_iter().map(|(s0, s1)| shaft.slice(s0, s1)).collect(),
            _ => vec![shaft],
        };
        let ribbons = |h: &dyn Fn(f64) -> f64, roll: f64, raise: f64, k: f64| -> Vec<Vec<P>> {
            pieces.iter().filter_map(|p| self.ribbon3d(p, |s| width_at(s * to_arrow) * k, |s| h(s * to_arrow), roll, raise)).collect()
        };
        let mut contours = ribbons(&height, roll, raise, 1.0);
        if hl > 0.0
            && let Some(head) = self.head(&path, len, hl, hw, a.head.notch, roll, raise, &height)
        {
            contours.push(orient(head));
        }
        if contours.is_empty() {
            return Err("arrow is outside the camera view".into());
        }

        let mut out = Vec::new();
        if self.st.shadow {
            if lift > 0.01 || roll > 0.1 {
                // A raised or standing arrow casts its shadow straight down onto the grass; a
                // standing one casts a thinner shadow.
                let k = roll.cos().max(0.35);
                let mut ground = ribbons(&|_| 0.0, 0.0, 0.0, k);
                if hl > 0.0
                    && let Some(head) = self.head(&path, len, hl, hw * k, a.head.notch, 0.0, 0.0, &|_| 0.0)
                {
                    ground.push(orient(head));
                }
                out.push(Prim::Fill { contours: ground, color: Color::rgba(0, 0, 0, 70), fade: None, blur: 3.0 * self.px });
            } else {
                out.push(self.shadow_of(&contours));
            }
        }
        let fade = (a.fade > 0.0)
            .then(|| {
                let s = len * a.fade.clamp(0.0, 1.0);
                Some([self.m.map(path.at(0.0).p, height(0.0) + raise)?, self.m.map(path.at(s).p, height(s) + raise)?])
            })
            .flatten();
        self.outline(&contours, &mut out);
        out.push(Prim::Fill { contours, color: self.st.color, fade, blur: 0.0 });
        Ok(out)
    }

    /// The arrowhead's 3D corners: tip, one barb, the notch, the other barb.
    #[allow(clippy::too_many_arguments)]
    fn head_points(&self, path: &Path, len: f64, hl: f64, hw: f64, notch: f64, roll: f64, raise: f64, height: &dyn Fn(f64) -> f64) -> [Vector3<f64>; 4] {
        let (tip, b) = (path.at(len), path.at(len - hl));
        let up = Vector3::new(0.0, 0.0, raise);
        let t3 = Vector3::new(tip.p.x, tip.p.y, height(len)) + up;
        let b3 = Vector3::new(b.p.x, b.p.y, height(len - hl)) + up;
        let n = b.normal();
        let side = Vector3::new(n.x * roll.cos(), n.y * roll.cos(), roll.sin()) * (hw / 2.0);
        let notch = b3 + (t3 - b3) * notch.clamp(0.0, 0.8);
        [t3, b3 + side, notch, b3 - side]
    }

    #[allow(clippy::too_many_arguments)]
    fn head(&self, path: &Path, len: f64, hl: f64, hw: f64, notch: f64, roll: f64, raise: f64, height: &dyn Fn(f64) -> f64) -> Option<Vec<P>> {
        self.head_points(path, len, hl, hw, notch, roll, raise, height).iter().map(|p| self.m.map3(*p)).collect()
    }

    /// A head pointing away from the camera is foreshortened into a flat sliver. It is made
    /// longer on the grass (up to 2.5×) until it looks at least 0.8 times as long as it is wide.
    #[allow(clippy::too_many_arguments)]
    fn legible_head_length(&self, path: &Path, len: f64, hl: f64, hw: f64, roll: f64, raise: f64, height: &dyn Fn(f64) -> f64) -> f64 {
        const MIN_ASPECT: f64 = 0.8;
        let max = (hl * 2.5).min(len * 0.5);
        let mut cur = hl;
        for _ in 0..3 {
            let Some(q) = self.head(path, len, cur, hw, 0.0, roll, raise, height) else { return cur };
            let base = P::new((q[1].x + q[3].x) / 2.0, (q[1].y + q[3].y) / 2.0);
            let (l, wd) = ((q[0] - base).norm(), (q[1] - q[3]).norm());
            if l >= MIN_ASPECT * wd * 0.98 || l < 1e-6 {
                break;
            }
            cur = (cur * MIN_ASPECT * wd / l).min(max);
        }
        cur
    }
    fn ellipse(&self, e: &annotation::Ellipse) -> Result<Vec<Prim>, String> {
        let (c, r, w) = (v(e.center), e.radius, self.width());
        let none = || "ellipse is outside the camera view".to_string();
        let outer = self.circle(c, r + w / 2.0).ok_or_else(none)?;
        let inner = self.circle(c, (r - w / 2.0).max(0.0)).ok_or_else(none)?;
        let mut out = Vec::new();
        if e.glow {
            let go = self.circle(c, r + w * 1.5).ok_or_else(none)?;
            let gi = self.circle(c, (r - w * 1.5).max(0.0)).ok_or_else(none)?;
            out.push(Prim::FillEvenOdd { contours: vec![go, gi], color: self.st.color.faded(0.7), blur: 6.0 * self.px });
        }
        if let Some(fill) = self.st.fill {
            out.push(Prim::Fill { contours: vec![inner.clone()], color: fill, fade: None, blur: 0.0 });
        }
        if self.st.shadow && !e.glow {
            out.push(Prim::FillEvenOdd {
                contours: vec![outer.iter().map(|p| P::new(p.x + self.px, p.y + 1.5 * self.px)).collect(), inner.iter().map(|p| P::new(p.x + self.px, p.y + 1.5 * self.px)).collect()],
                color: SHADOW,
                blur: 2.0 * self.px,
            });
        }
        let ring = vec![outer, inner];
        self.outline(&ring, &mut out);
        out.push(Prim::FillEvenOdd { contours: ring, color: self.st.color, blur: 0.0 });
        Ok(out)
    }

    /// A wedge on the grass, full at the player and fading towards the far edge, with its two
    /// sides drawn as lines.
    fn cone(&self, c: &annotation::Cone) -> Result<Vec<Prim>, String> {
        let none = || "vision cone is outside the camera view".to_string();
        let pts: Vec<V2> = c.outline(3.0).into_iter().map(v).collect();
        let poly = self.polygon(&pts).ok_or_else(none)?;
        let apex = self.m.map(v(c.apex), 0.0).ok_or_else(none)?;
        let tip = self.m.map(v(c.tip()), 0.0).ok_or_else(none)?;
        // Alpha falls linearly from the apex; at the far edge it is 1 - fade.
        let fade = (c.fade > 0.0).then(|| [apex + (tip - apex) / c.fade.clamp(0.01, 1.0), apex]);
        let mut out = vec![Prim::Fill { contours: vec![poly], color: self.st.fill.unwrap_or(self.st.color.faded(0.55)), fade, blur: 0.0 }];
        if self.st.width > 0.0 {
            let w = self.width();
            let sides: Vec<Vec<P>> = [-c.spread / 2.0, c.spread / 2.0]
                .iter()
                .filter_map(|&a| self.ribbon(&Path::polyline(&[v(c.apex), v(c.at(a, c.length))], self.step()), |_| w, |_| 0.0))
                .collect();
            self.outline(&sides, &mut out);
            out.push(Prim::Fill { contours: sides, color: self.st.color, fade, blur: 0.0 });
        }
        Ok(out)
    }

    fn zone(&self, z: &annotation::Zone) -> Result<Vec<Prim>, String> {
        let pts: Vec<V2> = z.outline().into_iter().map(v).collect();
        let poly = self.polygon(&pts).ok_or("zone is outside the camera view")?;
        let mut out = vec![Prim::Fill { contours: vec![poly], color: self.st.fill.unwrap_or(self.st.color.faded(0.28)), fade: None, blur: 0.0 }];
        if self.st.width > 0.0 {
            let mut closed = pts.clone();
            closed.push(pts[0]);
            closed.push(pts[1]);
            let path = Path::polyline(&closed, self.step());
            let w = self.width();
            if let Some(band) = self.ribbon(&path, |_| w, |_| 0.0) {
                out.push(Prim::Fill { contours: vec![band], color: self.st.color, fade: None, blur: 0.0 });
            }
        }
        Ok(out)
    }

    fn line_pieces(&self, pts: &[V2], dashed: bool) -> Vec<Vec<P>> {
        let w = self.width();
        let path = Path::polyline(pts, self.step());
        let pieces: Vec<Path> = if dashed {
            let d = annotation::default_dash();
            dash_intervals(path.length(), d[0] * w, d[1] * w).into_iter().map(|(a, b)| path.slice(a, b)).collect()
        } else {
            vec![path]
        };
        pieces.iter().filter_map(|p| self.ribbon(p, |_| w, |_| 0.0)).collect()
    }

    fn link(&self, l: &annotation::Link) -> Result<Vec<Prim>, String> {
        let pts: Vec<V2> = l.points.iter().copied().map(v).collect();
        let contours = self.line_pieces(&pts, l.dashed);
        if contours.is_empty() {
            return Err("link is outside the camera view".into());
        }
        let mut out = Vec::new();
        if self.st.shadow {
            out.push(self.shadow_of(&contours));
        }
        self.outline(&contours, &mut out);
        out.push(Prim::Fill { contours, color: self.st.color, fade: None, blur: 0.0 });
        Ok(out)
    }

    fn distance(&self, d: &annotation::Distance) -> Result<Vec<Prim>, String> {
        let (a, b) = (v(d.from), v(d.to));
        let dir = (b - a).try_normalize(1e-9).ok_or("distance has zero length")?;
        let n = V2::new(-dir.y, dir.x);
        let w = self.width();
        let tick = 2.5 * w;
        let mut contours = self.line_pieces(&[a, b], false);
        contours.extend(self.line_pieces(&[a - n * tick, a + n * tick], false));
        contours.extend(self.line_pieces(&[b - n * tick, b + n * tick], false));
        let mid = self.m.map((a + b) / 2.0, 0.0).ok_or("distance is outside the camera view")?;
        let unit = if self.m.is_pitch() { "m" } else { "px" };
        let text = format!("{:.*} {unit}", d.decimals as usize, (b - a).norm());
        let size = self.st.font.size;
        let mut out = Vec::new();
        if self.st.shadow {
            out.push(self.shadow_of(&contours));
        }
        out.push(Prim::Fill { contours, color: self.st.color, fade: None, blur: 0.0 });
        out.push(Prim::Text {
            text,
            at: P::new(mid.x, mid.y - size * 0.95),
            font: self.st.font.clone(),
            color: self.st.text_color,
            background: Some(self.st.fill.unwrap_or(Color::rgba(0, 0, 0, 170))),
            padding: size * 0.3,
        });
        Ok(out)
    }

    fn label(&self, l: &annotation::Label, fonts: &mut Fonts) -> Result<Vec<Prim>, String> {
        let target = v(l.target);
        if l.on_grass && self.m.is_pitch() {
            let shape = fonts.shape(&l.text, &self.st.font, 1.0).ok_or("no font available for text")?;
            let k = l.grass_size / shape.cap_height.max(1e-6);
            let a = l.angle_deg.to_radians();
            let (d, n) = (V2::new(a.cos(), a.sin()), V2::new(-a.sin(), a.cos()));
            let contours: Vec<Vec<P>> = shape
                .contours
                .iter()
                .filter_map(|c| {
                    c.iter()
                        .map(|q| {
                            let (x, y) = ((q[0] - shape.advance / 2.0) * k, (q[1] + shape.cap_height / 2.0) * k);
                            self.m.map(target + d * x - n * y, 0.0)
                        })
                        .collect::<Option<Vec<P>>>()
                })
                .collect();
            if contours.is_empty() {
                return Err("label is outside the camera view".into());
            }
            let mut out = Vec::new();
            if self.st.shadow {
                out.push(self.shadow_of(&contours));
            }
            self.outline(&contours, &mut out);
            // Glyph contours carry their own winding (holes in letters), so no re-orienting.
            out.push(Prim::Fill { contours, color: self.st.text_color, fade: None, blur: 0.0 });
            return Ok(out);
        }
        let at = self.m.map(target, 0.0).ok_or("label target is outside the camera view")?;
        let elbow = P::new(at.x + l.offset[0], at.y + l.offset[1]);
        // Where the leader starts: on a ring of radius `gap` around the target, on the side
        // facing the label.
        let start = if l.gap <= 0.0 {
            at
        } else if self.m.is_pitch() {
            (0..48)
                .filter_map(|i| {
                    let t = i as f64 * std::f64::consts::TAU / 48.0;
                    self.m.map(target + V2::new(t.cos(), t.sin()) * l.gap, 0.0)
                })
                .min_by(|a, b| (a - elbow).norm().total_cmp(&(b - elbow).norm()))
                .unwrap_or(at)
        } else {
            let d = elbow - at;
            if d.norm() > l.gap { at + d.normalize() * l.gap } else { at }
        };
        let font = &self.st.font;
        let mut out = Vec::new();
        match l.frame {
            LabelFrame::Box => {
                if l.pointer {
                    out.push(Prim::Stroke { points: vec![start, elbow], closed: false, width: 2.5 * self.px, color: self.st.color });
                }
                out.push(Prim::Text {
                    text: l.text.clone(),
                    at: elbow,
                    font: font.clone(),
                    color: self.st.text_color,
                    background: Some(self.st.fill.unwrap_or(Color::rgba(0, 0, 0, 185))),
                    padding: font.size * 0.35,
                });
            }
            LabelFrame::Underline => {
                let shape = fonts.shape(&l.text, font, font.size).ok_or("no font available for text")?;
                let pad = font.size * 0.12;
                let len = shape.advance + 2.0 * pad;
                let (x0, x1) = if l.offset[0] <= 0.0 { (elbow.x - len, elbow.x) } else { (elbow.x, elbow.x + len) };
                let lw = 2.2 * self.px;
                // One stroke: the underline, then through the elbow to the player.
                let line = match (l.pointer, l.offset[0] <= 0.0) {
                    (false, _) => vec![P::new(x0, elbow.y), P::new(x1, elbow.y)],
                    (true, true) => vec![P::new(x0, elbow.y), P::new(x1, elbow.y), start],
                    (true, false) => vec![start, P::new(x0, elbow.y), P::new(x1, elbow.y)],
                };
                // Prim::Text centres its (padded) text box on `at`; place the baseline just above
                // the underline.
                let baseline = elbow.y - font.size * 0.2;
                let h = shape.cap_height + shape.descent * 0.75;
                let center = P::new((x0 + x1) / 2.0, baseline - shape.cap_height + h / 2.0);
                if self.st.shadow {
                    let d = V2::new(1.2, 1.6) * self.px;
                    out.push(Prim::Stroke { points: line.iter().map(|p| p + d).collect(), closed: false, width: lw, color: SHADOW });
                    out.push(Prim::Text { text: l.text.clone(), at: center + d, font: font.clone(), color: SHADOW, background: None, padding: 0.0 });
                }
                out.push(Prim::Stroke { points: line, closed: false, width: lw, color: self.st.color });
                out.push(Prim::Text { text: l.text.clone(), at: center, font: font.clone(), color: self.st.text_color, background: None, padding: 0.0 });
            }
        }
        Ok(out)
    }

    fn spotlight(&self, s: &annotation::Spotlight) -> Result<Vec<Prim>, String> {
        let holes: Vec<Vec<P>> = s
            .holes
            .iter()
            .filter_map(|h| match h {
                Hole::Circle { center, radius } => self.circle(v(*center), *radius),
                Hole::Polygon { points } if points.len() >= 3 => self.polygon(&points.iter().copied().map(v).collect::<Vec<_>>()),
                Hole::Polygon { .. } => None,
            })
            .collect();
        Ok(vec![Prim::Dim { holes, alpha: s.dim.clamp(0.0, 1.0), feather: s.feather.max(0.0) }])
    }

    /// A player's route behind them: a band along the points (solid or dashed) whose old end
    /// fades in, with an optional arrowhead at the player.
    fn trail(&self, t: &annotation::Trail) -> Result<Vec<Prim>, String> {
        let pts: Vec<V2> = t.points.iter().copied().map(v).collect();
        let path = Path::polyline(&pts, self.step());
        let len = path.length();
        // Before the route starts (or while the player stands still) there is nothing to paint.
        if pts.len() < 2 || len < 1e-3 {
            return Ok(Vec::new());
        }
        let w = self.width();
        let hw = if t.head { 3.2 * w } else { 0.0 };
        let hl = if t.head { (3.2 * w).min(len * 0.5) } else { 0.0 };
        let shaft = path.slice(0.0, len - hl * 0.8);
        let pieces: Vec<Path> = match t.line {
            LineKind::Dashed => {
                let d = annotation::default_dash();
                dash_intervals(shaft.length(), d[0] * w, d[1] * w).into_iter().map(|(a, b)| shaft.slice(a, b)).collect()
            }
            _ => vec![shaft],
        };
        let mut contours: Vec<Vec<P>> = pieces.iter().filter_map(|p| self.ribbon(p, |_| w, |_| 0.0)).collect();
        if hl > 0.0
            && let Some(head) = self.head(&path, len, hl, hw, 0.12, 0.0, 0.0, &|_| 0.0)
        {
            contours.push(orient(head));
        }
        if contours.is_empty() {
            return Err("trail is outside the camera view".into());
        }
        let mut out = Vec::new();
        if self.st.shadow {
            out.push(self.shadow_of(&contours));
        }
        let fade = (t.fade > 0.0).then(|| Some([self.m.map(path.at(0.0).p, 0.0)?, self.m.map(path.at(len * t.fade.clamp(0.0, 1.0)).p, 0.0)?])).flatten();
        self.outline(&contours, &mut out);
        out.push(Prim::Fill { contours, color: self.st.color, fade, blur: 0.0 });
        Ok(out)
    }

    fn freehand(&self, f: &annotation::Freehand) -> Result<Vec<Prim>, String> {
        let pts: Vec<V2> = f.points.iter().copied().map(v).collect();
        let contours = self.line_pieces(&pts, false);
        if contours.is_empty() {
            return Err("freehand stroke is outside the camera view".into());
        }
        let mut out = Vec::new();
        self.outline(&contours, &mut out);
        out.push(Prim::Fill { contours, color: self.st.color, fade: None, blur: 0.0 });
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nalgebra::Point3;

    fn cam() -> Camera {
        Camera::look_at(Point3::new(0.0, -60.0, 20.0), Point3::new(0.0, 0.0, 0.0), 1000.0, Vector2::new(480.0, 270.0))
    }

    fn arrow(json: &str) -> Vec<Prim> {
        let a: Annotation = serde_json::from_str(json).unwrap();
        flatten(&a, Some(&cam()), (960, 540), &mut Fonts::empty()).unwrap()
    }

    fn top_of(prims: &[Prim]) -> f64 {
        let Some(Prim::Fill { contours, .. }) = prims.last() else { panic!("no fill") };
        contours.iter().flatten().map(|p| p.y).fold(f64::INFINITY, f64::min)
    }

    #[test]
    fn a_vision_cone_is_a_wedge_that_fades_from_the_player() {
        let prims = arrow(r#"{"type":"cone","apex":[0,0],"direction":90,"spread":60,"length":20,"style":{"width":0.1}}"#);
        let [Prim::Fill { contours: wedge, fade: Some([gone, full]), .. }, Prim::Fill { contours: sides, fade: Some(_), .. }] = prims.as_slice() else { panic!("{prims:?}") };
        assert_eq!(sides.len(), 2, "its two sides");
        let apex = cam().project(&Point3::new(0.0, 0.0, 0.0)).unwrap();
        assert!((full.x - apex.x).abs() < 1e-6 && (full.y - apex.y).abs() < 1e-6, "full at the player");
        // Looking at the far touchline: up the frame, and fading that way (past the far edge,
        // since 0.75 leaves some at the edge).
        let far = cam().project(&Point3::new(0.0, 20.0, 0.0)).unwrap();
        assert!(far.y < apex.y && gone.y < far.y, "apex {apex:?} far {far:?} gone {gone:?}");
        let top = wedge[0].iter().map(|p| p.y).fold(f64::INFINITY, f64::min);
        assert!(top < far.y + 1.0 && top > far.y - 30.0, "reaches 20 m: {top} vs {far:?}");
        // Painted: strong at the player, faint at the far edge.
        let mut pm = tiny_skia::Pixmap::new(960, 540).unwrap();
        let g = crate::prim::Group { id: "c".into(), prims: prims.clone(), opacity: 1.0 };
        crate::raster::paint_group(&mut pm, &g, &mut Fonts::empty()).unwrap();
        let alpha = |p: P| pm.pixel(p.x as u32, p.y as u32).unwrap().alpha();
        let near = apex + (far - apex) * 0.15;
        let farther = apex + (far - apex) * 0.9;
        assert!(alpha(near) > alpha(farther) + 30, "near {} far {}", alpha(near), alpha(farther));
        // Width 0: no sides; fade 0: even.
        let plain = arrow(r#"{"type":"cone","apex":[0,0],"direction":90,"fade":0,"style":{"width":0}}"#);
        assert!(matches!(plain.as_slice(), [Prim::Fill { fade: None, .. }]));
    }

    #[test]
    fn lift_raises_the_arrow_and_drops_a_shadow() {
        let flat = arrow(r#"{"type":"arrow","start":[-10,0],"end":[10,0]}"#);
        let lifted = arrow(r#"{"type":"arrow","start":[-10,0],"end":[10,0],"lift":3}"#);
        assert!(top_of(&lifted) < top_of(&flat) - 20.0);
        // The shadow of a raised arrow stays on the grass, where the flat arrow is.
        let Prim::Fill { contours, .. } = &lifted[0] else { panic!() };
        let shadow_top = contours.iter().flatten().map(|p| p.y).fold(f64::INFINITY, f64::min);
        assert!((shadow_top - top_of(&flat)).abs() < 3.0);
    }

    #[test]
    fn upright_head_stands_above_the_grass() {
        let flat = arrow(r#"{"type":"arrow","start":[-10,0],"end":[10,0],"style":{"shadow":false}}"#);
        let upright = arrow(r#"{"type":"arrow","start":[-10,0],"end":[10,0],"roll_deg":90,"style":{"shadow":false}}"#);
        assert!(top_of(&upright) < top_of(&flat) - 10.0);
    }

    #[test]
    fn dashed_arrow_is_split_into_pieces() {
        let prims = arrow(r#"{"type":"arrow","line":"dashed","start":[-10,0],"end":[10,0],"style":{"shadow":false}}"#);
        let Some(Prim::Fill { contours, .. }) = prims.last() else { panic!() };
        assert!(contours.len() > 10, "{} pieces", contours.len());
    }

    #[test]
    fn far_side_is_drawn_narrower() {
        let a: Annotation = serde_json::from_str(r#"{"type":"link","points":[[0,-30],[0,30]],"style":{"shadow":false}}"#).unwrap();
        let prims = flatten(&a, Some(&cam()), (960, 540), &mut Fonts::empty()).unwrap();
        let Some(Prim::Fill { contours, .. }) = prims.last() else { panic!() };
        let c = &contours[0];
        let width_near_y = |y: f64| {
            let xs: Vec<f64> = c.iter().filter(|p| (p.y - y).abs() < 3.0).map(|p| p.x).collect();
            xs.iter().cloned().fold(f64::MIN, f64::max) - xs.iter().cloned().fold(f64::MAX, f64::min)
        };
        let (lo, hi) = (c.iter().map(|p| p.y).fold(f64::MAX, f64::min), c.iter().map(|p| p.y).fold(f64::MIN, f64::max));
        assert!(width_near_y(hi - 2.0) > 2.0 * width_near_y(lo + 2.0));
    }
}
