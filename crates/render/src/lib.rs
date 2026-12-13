//! Compositor, perspective shapes, text, and PNG/SVG/HTML export.

pub mod blur;
pub mod debug;
pub mod flatten;
pub mod hit;
pub mod occlusion;
pub mod prim;
pub mod raster;
pub mod svg;
pub mod text;

pub use raster::{Rendered, render_document};
pub use text::Fonts;

use image::RgbaImage;
use tiny_skia::Pixmap;

/// Copies an image into a pixmap (premultiplying alpha).
pub fn pixmap_from_image(img: &RgbaImage) -> Pixmap {
    let mut pm = Pixmap::new(img.width(), img.height()).expect("non-empty image");
    for (dst, src) in pm.pixels_mut().iter_mut().zip(img.pixels()) {
        let [r, g, b, a] = src.0;
        *dst = tiny_skia::ColorU8::from_rgba(r, g, b, a).premultiply();
    }
    pm
}

pub fn image_from_pixmap(pm: &Pixmap) -> RgbaImage {
    let mut img = RgbaImage::new(pm.width(), pm.height());
    for (dst, src) in img.pixels_mut().zip(pm.pixels()) {
        let c = src.demultiply();
        dst.0 = [c.red(), c.green(), c.blue(), c.alpha()];
    }
    img
}
