//! Which drawing is under a point, and where a drawing is: for selecting and outlining drawings
//! in an editor. Works on the flattened primitives, so it matches what is painted.

use crate::prim::{Group, P, Prim};

/// Distance from `p` to the segment `a`–`b`.
fn seg_dist(p: P, a: P, b: P) -> f64 {
    let ab = b - a;
    let len2 = ab.norm_squared();
    let t = if len2 > 0.0 { ((p - a).dot(&ab) / len2).clamp(0.0, 1.0) } else { 0.0 };
    (p - (a + ab * t)).norm()
}

fn polyline_dist(p: P, pts: &[P], closed: bool) -> f64 {
    let n = pts.len();
    match n {
        0 => f64::INFINITY,
        1 => (p - pts[0]).norm(),
        _ => {
            let segs = if closed { n } else { n - 1 };
            (0..segs).map(|i| seg_dist(p, pts[i], pts[(i + 1) % n])).fold(f64::INFINITY, f64::min)
        }
    }
}

/// Winding number of `c` around `p` (non-zero: inside).
fn winding(p: P, c: &[P]) -> i32 {
    let mut w = 0;
    for i in 0..c.len() {
        let (a, b) = (c[i], c[(i + 1) % c.len()]);
        let cross = (b.x - a.x) * (p.y - a.y) - (p.x - a.x) * (b.y - a.y);
        if a.y <= p.y {
            if b.y > p.y && cross > 0.0 {
                w += 1;
            }
        } else if b.y <= p.y && cross < 0.0 {
            w -= 1;
        }
    }
    w
}

/// The rough box of a text primitive (no shaping: about 0.55 em per character).
fn text_box(text: &str, at: P, size: f64, padding: f64) -> [f64; 4] {
    let w = text.chars().count() as f64 * size * 0.55 + 2.0 * padding;
    let h = size * 1.25 + 2.0 * padding;
    [at.x - w / 2.0, at.y - h / 2.0, at.x + w / 2.0, at.y + h / 2.0]
}

/// How far `p` is from the primitive's painted area (0 inside).
fn prim_dist(p: P, prim: &Prim) -> f64 {
    match prim {
        Prim::Fill { contours, blur, .. } | Prim::FillEvenOdd { contours, blur, .. } => {
            if *blur > 0.0 {
                return f64::INFINITY; // shadows and glows are not the drawing
            }
            let even_odd = matches!(prim, Prim::FillEvenOdd { .. });
            let w: i32 = contours.iter().map(|c| winding(p, c)).sum();
            let inside = if even_odd { contours.iter().filter(|c| winding(p, c) != 0).count() % 2 == 1 } else { w != 0 };
            if inside { 0.0 } else { contours.iter().map(|c| polyline_dist(p, c, true)).fold(f64::INFINITY, f64::min) }
        }
        Prim::Stroke { points, closed, width, .. } => (polyline_dist(p, points, *closed) - width / 2.0).max(0.0),
        Prim::Text { text, at, font, padding, .. } => {
            let b = text_box(text, *at, font.size, *padding);
            let dx = (b[0] - p.x).max(p.x - b[2]).max(0.0);
            let dy = (b[1] - p.y).max(p.y - b[3]).max(0.0);
            (dx * dx + dy * dy).sqrt()
        }
        // A spotlight covers the whole frame; it is picked at its holes' edges.
        Prim::Dim { holes, .. } => holes.iter().map(|c| polyline_dist(p, c, true)).fold(f64::INFINITY, f64::min),
    }
}

/// The topmost group within `tolerance` pixels of `p`. `groups` are in paint order (last on top).
pub fn hit_test<'a>(groups: impl DoubleEndedIterator<Item = &'a Group>, p: P, tolerance: f64) -> Option<&'a str> {
    groups.rev().find(|g| g.prims.iter().any(|prim| prim_dist(p, prim) <= tolerance)).map(|g| g.id.as_str())
}

/// The box `[x0, y0, x1, y1]` around a group's primitives, or `None` when it paints nothing.
pub fn bounds(g: &Group) -> Option<[f64; 4]> {
    let mut b = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
    let mut add = |x: f64, y: f64, r: f64| {
        b[0] = b[0].min(x - r);
        b[1] = b[1].min(y - r);
        b[2] = b[2].max(x + r);
        b[3] = b[3].max(y + r);
    };
    for prim in &g.prims {
        match prim {
            Prim::Fill { contours, blur, .. } | Prim::FillEvenOdd { contours, blur, .. } if *blur == 0.0 => contours.iter().flatten().for_each(|q| add(q.x, q.y, 0.0)),
            Prim::Stroke { points, width, .. } => points.iter().for_each(|q| add(q.x, q.y, width / 2.0)),
            Prim::Text { text, at, font, padding, .. } => {
                let t = text_box(text, *at, font.size, *padding);
                add(t[0], t[1], 0.0);
                add(t[2], t[3], 0.0);
            }
            Prim::Dim { holes, .. } => holes.iter().flatten().for_each(|q| add(q.x, q.y, 0.0)),
            _ => {}
        }
    }
    (b[0] <= b[2]).then_some(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use football_notes_core::style::{Color, Font};

    fn p(x: f64, y: f64) -> P {
        P::new(x, y)
    }

    fn group(id: &str, prims: Vec<Prim>) -> Group {
        Group { id: id.into(), prims, opacity: 1.0 }
    }

    #[test]
    fn picks_the_topmost_drawing() {
        let square = vec![p(0.0, 0.0), p(100.0, 0.0), p(100.0, 100.0), p(0.0, 100.0)];
        let zone = group("zone", vec![Prim::Fill { contours: vec![square], color: Color::WHITE, fade: None, blur: 0.0 }]);
        let line = group("arrow", vec![Prim::Stroke { points: vec![p(-50.0, 50.0), p(150.0, 50.0)], closed: false, width: 6.0, color: Color::WHITE }]);
        let label = group("label", vec![Prim::Text { text: "(10) K. Mbappé".into(), at: p(300.0, 300.0), font: Font { size: 20.0, ..Font::default() }, color: Color::WHITE, background: None, padding: 0.0 }]);
        let groups = [zone, line, label];
        assert_eq!(hit_test(groups.iter(), p(50.0, 52.0), 4.0), Some("arrow"), "the arrow is painted over the zone");
        assert_eq!(hit_test(groups.iter(), p(50.0, 20.0), 4.0), Some("zone"));
        assert_eq!(hit_test(groups.iter(), p(-45.0, 56.0), 4.0), Some("arrow"), "within the tolerance of the stroke's edge");
        assert_eq!(hit_test(groups.iter(), p(-45.0, 70.0), 4.0), None);
        assert_eq!(hit_test(groups.iter(), p(330.0, 305.0), 4.0), Some("label"));
        let b = bounds(&groups[1]).unwrap();
        assert_eq!(b, [-53.0, 47.0, 153.0, 53.0]);
    }

    #[test]
    fn rings_are_hollow() {
        let circle = |r: f64| (0..32).map(|i| { let t = i as f64 / 32.0 * std::f64::consts::TAU; p(r * t.cos(), r * t.sin()) }).collect::<Vec<_>>();
        let ring = group("ring", vec![Prim::FillEvenOdd { contours: vec![circle(50.0), circle(40.0)], color: Color::WHITE, blur: 0.0 }]);
        assert_eq!(hit_test([&ring].into_iter(), p(45.0, 0.0), 1.0), Some("ring"));
        assert_eq!(hit_test([&ring].into_iter(), p(0.0, 0.0), 1.0), None, "the middle of a ring is not the ring");
    }
}
