//! Web export: the picture as layers a browser stacks: the frame, the drawings under the players
//! (SVG), the players cut out of the frame (transparent WebP, cropped to where they are), and the
//! drawings over them (SVG). The SVGs use image pixels as their `viewBox`, so every layer scales
//! with the picture; labels stay real text in the same font, loaded from Google Fonts (or
//! embedded in a single-file page).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use base64::Engine;
use football_notes_core::annotation::Layer;
use football_notes_core::gallery::ImageFormat;
use football_notes_core::style::Font;
use football_notes_render::flatten::flatten_document;
use football_notes_render::occlusion::occlusion_mask;
use football_notes_render::prim::Group;
use football_notes_render::svg::{FontUse, Svg, TextMode, svg};
use image::RgbaImage;
use serde_json::{Value, json};

use crate::app::{ApiError, App, failed};
use crate::export::{encode, esc, scale_to, write_if_changed};

#[derive(Clone, Debug)]
pub struct WebOptions {
    pub text: TextMode,
    pub format: ImageFormat,
    pub quality: u8,
    pub max_width: Option<u32>,
}

impl Default for WebOptions {
    fn default() -> Self {
        WebOptions { text: TextMode::Text, format: ImageFormat::Jpeg, quality: 88, max_width: None }
    }
}

/// One picture's layers.
pub struct Parts {
    /// Frame size in pixels: the SVGs' `viewBox`.
    pub size: (u32, u32),
    /// Size of the frame image written (after `max_width`).
    pub shown: (u32, u32),
    pub frame: Vec<u8>,
    pub frame_name: String,
    pub frame_mime: &'static str,
    /// The players cut out: WebP bytes and where it sits, in percent of the frame (x, y, w, h).
    pub cutout: Option<(Vec<u8>, [f64; 4])>,
    pub under: Svg,
    pub over: Svg,
    pub skipped: Vec<Value>,
}

impl Parts {
    pub fn fonts(&self) -> BTreeSet<FontUse> {
        self.under.fonts.union(&self.over.fonts).cloned().collect()
    }
}

fn mime(format: ImageFormat) -> &'static str {
    match format {
        ImageFormat::Png => "image/png",
        ImageFormat::Jpeg => "image/jpeg",
        ImageFormat::Webp => "image/webp",
    }
}

/// The frame where `mask` marks players, transparent elsewhere, cropped to the players.
fn cutout(frame: &RgbaImage, mask: &image::GrayImage, k: f64) -> Option<(Vec<u8>, [f64; 4])> {
    let (w, h) = frame.dimensions();
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for (x, y, p) in mask.enumerate_pixels() {
        if p.0[0] > 0 {
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
        }
    }
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let mut img = RgbaImage::new(x1 - x0, y1 - y0);
    for (x, y, p) in img.enumerate_pixels_mut() {
        let src = frame.get_pixel(x + x0, y + y0).0;
        *p = image::Rgba([src[0], src[1], src[2], mask.get_pixel(x + x0, y + y0).0[0]]);
    }
    if k < 1.0 {
        let (sw, sh) = (((x1 - x0) as f64 * k).round().max(1.0) as u32, ((y1 - y0) as f64 * k).round().max(1.0) as u32);
        img = image::imageops::resize(&img, sw, sh, image::imageops::FilterType::Lanczos3);
    }
    let mut out = std::io::Cursor::new(Vec::new());
    image::codecs::webp::WebPEncoder::new_lossless(&mut out).encode(img.as_raw(), img.width(), img.height(), image::ExtendedColorType::Rgba8).ok()?;
    let pct = |v: u32, of: u32| (v as f64 / of as f64 * 100_000.0).round() / 1000.0;
    Some((out.into_inner(), [pct(x0, w), pct(y0, h), pct(x1 - x0, w), pct(y1 - y0, h)]))
}

/// Google Fonts stylesheet links for the downloaded Google families among `fonts`.
pub fn font_links(fonts: &BTreeSet<FontUse>) -> Vec<String> {
    let mut by_family: BTreeMap<&str, Vec<(bool, u16)>> = BTreeMap::new();
    for (family, weight, italic) in fonts {
        by_family.entry(family.as_str()).or_default().push((*italic, *weight));
    }
    by_family.into_iter().filter_map(|(family, used)| crate::fonts::cached_faces(family).map(|f| crate::fonts::css_url(&f, &used))).collect()
}

impl App {
    /// The open frame's layers.
    pub fn web_parts(&mut self, opts: &WebOptions) -> Result<Parts, ApiError> {
        let frame = self.frame()?.clone();
        let size = frame.dimensions();
        self.ensure_fonts(None);
        let doc = self.session.doc.clone();
        let fonts = self.fonts();
        let (groups, skipped) = flatten_document(&doc, size, fonts);
        let layer = |l: &[Layer]| -> Vec<&Group> { groups.iter().filter(|(x, _)| l.contains(x)).map(|(_, g)| g).collect() };
        let under = svg(&layer(&[Layer::UnderPlayers]), size, fonts, opts.text, "u", "");
        let over = svg(&layer(&[Layer::OverPlayers, Layer::Top]), size, fonts, opts.text, "o", "");
        let mut skipped: Vec<Value> = skipped.iter().map(|s| json!({"id": s.id, "reason": s.reason})).collect();
        for id in under.skipped.iter().chain(&over.skipped) {
            skipped.push(json!({"id": id, "reason": "no font available for text"}));
        }
        let shown = scale_to(&frame, opts.max_width);
        let k = shown.width() as f64 / size.0 as f64;
        // Players only need cutting out where something is drawn beneath them: the mask is kept
        // only where the under-players drawings paint.
        let under_groups = layer(&[Layer::UnderPlayers]);
        let cut = if under_groups.is_empty() {
            None
        } else {
            occlusion_mask(&doc, &frame).and_then(|mut m| {
                let mut cover = tiny_skia::Pixmap::new(size.0, size.1)?;
                for g in &under_groups {
                    let _ = football_notes_render::raster::paint_group(&mut cover, g, fonts);
                }
                for (p, c) in m.pixels_mut().zip(cover.pixels()) {
                    if c.alpha() == 0 {
                        p.0[0] = 0;
                    }
                }
                cutout(&frame, &m, k)
            })
        };
        Ok(Parts {
            size,
            shown: shown.dimensions(),
            frame: encode(&shown, opts.format, opts.quality)?,
            frame_name: format!("frame.{}", opts.format.extension()),
            frame_mime: mime(opts.format),
            cutout: cut,
            under,
            over,
            skipped,
        })
    }

    /// `@font-face` rules embedding the downloaded Google fonts among `fonts` (for a single file).
    pub fn embedded_fonts(&mut self, fonts: &BTreeSet<FontUse>) -> String {
        let mut css = String::new();
        let mut seen: Vec<(usize, bool)> = Vec::new();
        for (family, weight, italic) in fonts {
            let Some(faces) = crate::fonts::cached_faces(family) else { continue };
            let font = Font { family: family.clone(), weight: *weight, italic: *italic, ..Font::default() };
            let Some(data) = self.fonts().exact_face(&font) else { continue };
            let key = (std::sync::Arc::as_ptr(&data) as usize, *italic);
            if seen.contains(&key) {
                continue;
            }
            seen.push(key);
            let weights = match faces.wght {
                Some((lo, hi)) => format!("{lo} {hi}"),
                None => weight.to_string(),
            };
            let b64 = base64::engine::general_purpose::STANDARD.encode(data.as_slice());
            css += &format!(
                "@font-face{{font-family:'{}';src:url(data:font/ttf;base64,{b64}) format('truetype');font-weight:{weights};font-style:{};font-display:swap}}\n",
                family.replace('\'', ""),
                if *italic { "italic" } else { "normal" }
            );
        }
        css
    }
}

/// A `<figure>` stacking the layers. `assets` is where the image files are (a folder prefix);
/// `None` puts them inline as data URLs.
pub fn figure_html(p: &Parts, id: &str, assets: Option<&str>, alt: &str, caption: &str) -> String {
    let src = |name: &str, bytes: &[u8], mime: &str| match assets {
        Some(prefix) => format!("{prefix}{name}"),
        None => format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)),
    };
    let ns = |s: &str| s.replace("<svg ", &format!("<svg class=\"fn-layer\" aria-hidden=\"true\" preserveAspectRatio=\"none\" data-fn=\"{}\" ", esc(id)));
    let mut s = format!("<figure class=\"fn-figure\" id=\"{}\" style=\"max-width:{}px\">\n<div class=\"fn-stack\" style=\"aspect-ratio:{}/{}\">\n", esc(id), p.shown.0, p.size.0, p.size.1);
    s += &format!("<img class=\"fn-frame\" src=\"{}\" alt=\"{}\" width=\"{}\" height=\"{}\">\n", src(&p.frame_name, &p.frame, p.frame_mime), esc(alt), p.shown.0, p.shown.1);
    // Ids inside the SVGs (gradients, filters) get the figure's id so several figures share a page.
    let scoped = |svg: &str, layer: &str| ns(svg).replace("id=\"", &format!("id=\"{}-", esc(id))).replace("url(#", &format!("url(#{}-", esc(id))).replace("data-fn=", &format!("data-layer=\"{layer}\" data-fn="));
    s += &scoped(&p.under.markup, "under");
    s += "\n";
    if let Some((bytes, [x, y, w, h])) = &p.cutout {
        s += &format!("<img class=\"fn-cutout\" src=\"{}\" alt=\"\" style=\"left:{x}%;top:{y}%;width:{w}%;height:{h}%\">\n", src("cutout.webp", bytes, "image/webp"));
    }
    s += &scoped(&p.over.markup, "over");
    s += "\n</div>\n";
    if !caption.trim().is_empty() {
        s += &format!("<figcaption>{}</figcaption>\n", esc(caption.trim()));
    }
    s += "</figure>\n";
    s
}

pub const CSS: &str = ".fn-figure{margin:2rem auto;width:100%}.fn-stack{position:relative;width:100%;overflow:hidden;background:#111}.fn-stack>img,.fn-stack>svg{position:absolute;display:block;margin:0}.fn-frame,.fn-layer{left:0;top:0;width:100%;height:100%}.fn-layer{pointer-events:none;overflow:visible}.fn-layer text{pointer-events:auto}.fn-figure figcaption{font-size:.95rem;color:#444;margin-top:.5rem;line-height:1.45}";

/// A whole page around figures. `fonts_head` is the font `<link>`s or an embedded `<style>`.
pub fn page_html(title: &str, fonts_head: &str, figures: &[String]) -> String {
    let mut s = String::from("<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
    s += &format!("<title>{}</title>\n{fonts_head}<style>body{{max-width:1100px;margin:2rem auto;padding:0 1rem;font-family:Georgia,serif;line-height:1.5;color:#222}}{CSS}</style>\n</head>\n<body>\n", esc(title));
    if !title.is_empty() {
        s += &format!("<h1>{}</h1>\n", esc(title));
    }
    s += "<!-- Each figure is self-contained: copy it with the style rules (.fn-*) into a post. -->\n";
    for f in figures {
        s += f;
    }
    s += "</body>\n</html>\n";
    s
}

/// `<link>` tags for Google Fonts stylesheets.
pub fn links_head(links: &[String]) -> String {
    if links.is_empty() {
        return String::new();
    }
    let mut s = String::from("<link rel=\"preconnect\" href=\"https://fonts.googleapis.com\">\n<link rel=\"preconnect\" href=\"https://fonts.gstatic.com\" crossorigin>\n");
    for l in links {
        s += &format!("<link rel=\"stylesheet\" href=\"{}\">\n", esc(l));
    }
    s
}

/// A standalone SVG file: the layer with its fonts imported, for use outside the page.
fn standalone(svg: &str, links: &[String]) -> String {
    let imports: String = links.iter().map(|l| format!("@import url('{l}');")).collect();
    let head = if imports.is_empty() { String::new() } else { format!("<style>{imports}</style>") };
    match svg.find('>') {
        Some(i) => format!("{}{head}{}", &svg[..=i], &svg[i + 1..]),
        None => svg.to_string(),
    }
}

/// What was written.
pub struct Written {
    pub files: Vec<PathBuf>,
    pub changed: bool,
}

/// Writes a bundle folder: `index.html`, the frame, `cutout.webp`, `under.svg`, `over.svg`.
pub fn write_bundle(p: &Parts, dir: &Path, title: &str, alt: &str, caption: &str) -> Result<Written, ApiError> {
    std::fs::create_dir_all(dir).map_err(|e| failed(format!("creating {}: {e}", dir.display())))?;
    let links = font_links(&p.fonts());
    let mut files = vec![(dir.join(&p.frame_name), p.frame.clone())];
    if let Some((bytes, _)) = &p.cutout {
        files.push((dir.join("cutout.webp"), bytes.clone()));
    }
    files.push((dir.join("under.svg"), standalone(&p.under.markup, &links).into_bytes()));
    files.push((dir.join("over.svg"), standalone(&p.over.markup, &links).into_bytes()));
    let figure = figure_html(p, "picture", Some(""), alt, caption);
    files.push((dir.join("index.html"), page_html(title, &links_head(&links), &[figure]).into_bytes()));
    // A cutout left from an earlier export with players would now be stale.
    if p.cutout.is_none() {
        let _ = std::fs::remove_file(dir.join("cutout.webp"));
    }
    let mut changed = false;
    for (path, bytes) in &files {
        changed |= write_if_changed(path, bytes)?;
    }
    Ok(Written { files: files.into_iter().map(|f| f.0).collect(), changed })
}

/// Writes one self-contained HTML file: images inline, Google fonts embedded.
pub fn write_single(app: &mut App, p: &Parts, path: &Path, title: &str, alt: &str, caption: &str) -> Result<Written, ApiError> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| failed(format!("creating {}: {e}", d.display())))?;
    }
    let css = app.embedded_fonts(&p.fonts());
    // Fonts that could not be embedded still come from Google.
    let head = if css.is_empty() { links_head(&font_links(&p.fonts())) } else { format!("<style>\n{css}</style>\n") };
    let figure = figure_html(p, "picture", None, alt, caption);
    let changed = write_if_changed(path, page_html(title, &head, &[figure]).as_bytes())?;
    Ok(Written { files: vec![path.to_path_buf()], changed })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standalone_svgs_import_their_fonts() {
        let s = standalone("<svg viewBox=\"0 0 2 2\"><g/></svg>", &["https://fonts.googleapis.com/css2?family=Oswald:wght@200..700&display=swap".into()]);
        assert_eq!(s, "<svg viewBox=\"0 0 2 2\"><style>@import url('https://fonts.googleapis.com/css2?family=Oswald:wght@200..700&display=swap');</style><g/></svg>");
        assert_eq!(standalone("<svg><g/></svg>", &[]), "<svg><g/></svg>");
    }

    #[test]
    fn cutouts_are_cropped_to_the_players() {
        let frame = RgbaImage::from_pixel(100, 50, image::Rgba([10, 200, 30, 255]));
        let mut mask = image::GrayImage::new(100, 50);
        for y in 10..30 {
            for x in 40..50 {
                mask.put_pixel(x, y, image::Luma([255]));
            }
        }
        let (bytes, at) = cutout(&frame, &mask, 1.0).unwrap();
        assert_eq!(at, [40.0, 20.0, 10.0, 40.0]);
        let img = image::load_from_memory(&bytes).unwrap().to_rgba8();
        assert_eq!(img.dimensions(), (10, 20));
        assert_eq!(img.get_pixel(0, 0).0, [10, 200, 30, 255]);
        assert!(cutout(&frame, &image::GrayImage::new(100, 50), 1.0).is_none());
    }
}
