//! Flat 2D primitives in image pixels: what every drawing becomes after projection. The raster
//! backend paints them; an SVG backend can write them out unchanged.

use football_notes_core::style::{Color, Font};
use nalgebra::Point2;

pub type P = Point2<f64>;

#[derive(Clone, Debug, PartialEq)]
pub enum Prim {
    /// Filled contours (non-zero winding, so overlapping parts are painted once).
    Fill {
        contours: Vec<Vec<P>>,
        color: Color,
        /// Alpha ramps from 0 at the first point to full at the second.
        fade: Option<[P; 2]>,
        /// Gaussian-like blur radius in pixels (shadows, glows).
        blur: f64,
    },
    /// Even-odd filled contours (rings: outer and inner contour).
    FillEvenOdd { contours: Vec<Vec<P>>, color: Color, blur: f64 },
    Stroke { points: Vec<P>, closed: bool, width: f64, color: Color },
    /// Screen text centred on `at`.
    Text { text: String, at: P, font: Font, color: Color, background: Option<Color>, padding: f64 },
    /// Darkens everything outside the holes.
    Dim { holes: Vec<Vec<P>>, alpha: f64, feather: f64 },
}

/// One drawing's primitives, painted as a group so its opacity applies once.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub id: String,
    pub prims: Vec<Prim>,
    pub opacity: f64,
}

/// Signed area (positive for counter-clockwise in a y-up frame).
pub fn signed_area(c: &[P]) -> f64 {
    let n = c.len();
    (0..n).map(|i| c[i].x * c[(i + 1) % n].y - c[(i + 1) % n].x * c[i].y).sum::<f64>() / 2.0
}

/// Makes every contour wind the same way, so a non-zero fill unites them.
pub fn orient(mut c: Vec<P>) -> Vec<P> {
    if signed_area(&c) < 0.0 {
        c.reverse();
    }
    c
}
