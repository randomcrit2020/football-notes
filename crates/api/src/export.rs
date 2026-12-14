//! Gallery export: one image per entry in gallery order, an article snippet (Markdown and HTML)
//! and a contact sheet.

use std::path::Path;

use football_notes_core::annotation::{Annotation, Label, LabelFrame, Layer, Shape, Space};
use football_notes_core::document::Document;
use football_notes_core::gallery::{Entry, ImageFormat};
use football_notes_core::style::{Color, Font, Style};
use image::RgbaImage;
use serde_json::{Value, json};

use crate::app::{ApiError, App, Output, failed};

const THUMB_WIDTH: u32 = 400;

struct Exported {
    number: usize,
    entry: Entry,
    file: String,
    size: (u32, u32),
    thumb: RgbaImage,
    /// The entry's live figure for `article-web.html`, and the fonts it uses.
    web: Option<(String, std::collections::BTreeSet<football_notes_render::svg::FontUse>)>,
}

pub(crate) fn export_gallery(app: &mut App, wanted: &[String], dir: Option<String>, format: Option<ImageFormat>, max_width: Option<u32>, web: Option<bool>) -> Result<Output, ApiError> {
    let g = app.gal()?;
    let mut settings = g.session.gallery.export.clone();
    if let Some(d) = dir {
        settings.dir = d;
    }
    if let Some(f) = format {
        settings.format = f;
    }
    if max_width.is_some() {
        settings.max_width = max_width;
    }
    if let Some(w) = web {
        settings.web = w;
    }
    let out_dir = g.resolve(&settings.dir);
    let title = g.session.gallery.title.clone();
    let all = g.session.gallery.entries.clone();
    let ids = g.ids(wanted)?;
    let whole = wanted.is_empty() || ids.len() == all.len();
    let digits = all.len().to_string().len().max(2);
    std::fs::create_dir_all(&out_dir).map_err(|e| failed(format!("creating {}: {e}", out_dir.display())))?;

    let results = app.for_entries(&ids, |app, id| -> Result<(Exported, bool, Vec<Value>), ApiError> {
        let number = all.iter().position(|e| e.id == id).expect("known entry") + 1;
        let entry = all[number - 1].clone();
        let rendered = app.render_full()?;
        let skipped: Vec<Value> = rendered.skipped.iter().map(|s| json!({"id": s.id, "reason": s.reason})).collect();
        let img = scale_to(&rendered.image, settings.max_width);
        let bytes = encode(&img, settings.format, settings.quality)?;
        let file = format!("{number:0digits$}-{}.{}", entry.slug, settings.format.extension());
        let written = write_if_changed(&out_dir.join(&file), &bytes)?;
        let thumb = scale_to(&rendered.image, Some(THUMB_WIDTH));
        let mut web = None;
        let mut written = written;
        if settings.web {
            // The web page uses a photo format for the frame; PNG stays PNG.
            let format = if settings.format == ImageFormat::Png { ImageFormat::Jpeg } else { settings.format };
            let opts = crate::web::WebOptions { format, quality: settings.quality, max_width: settings.max_width, ..Default::default() };
            let parts = app.web_parts(&opts)?;
            let name = format!("{number:0digits$}-{}", entry.slug);
            let w = crate::web::write_bundle(&parts, &out_dir.join("web").join(&name), &entry.caption, &entry.alt, &entry.caption)?;
            written |= w.changed;
            web = Some((crate::web::figure_html(&parts, &entry.slug, Some(&format!("web/{name}/")), &entry.alt, &entry.caption), parts.fonts()));
        }
        Ok((Exported { number, entry, file, size: img.dimensions(), thumb, web }, written, skipped))
    })?;

    let mut files = Vec::new();
    let mut done = Vec::new();
    for (id, r) in results {
        match r {
            Ok((ex, written, skipped)) => {
                let mut v = json!({"number": ex.number, "id": id, "file": out_dir.join(&ex.file).display().to_string(), "size": [ex.size.0, ex.size.1], "written": written});
                if !skipped.is_empty() {
                    v["skipped"] = json!(skipped);
                }
                files.push(v);
                done.push(ex);
            }
            Err(e) => files.push(json!({"id": id, "error": e.message})),
        }
    }

    let mut value = json!({"dir": out_dir.display().to_string(), "files": files});
    // The article and contact sheet cover the whole gallery, so they are written only when
    // every entry exported.
    if whole && done.len() == all.len() && !done.is_empty() {
        let md = write_if_changed(&out_dir.join("article.md"), article_md(&title, &done).as_bytes())?;
        let html = write_if_changed(&out_dir.join("article.html"), article_html(&title, &done).as_bytes())?;
        let sheet = contact_sheet(app, &title, &done)?;
        let mut png = std::io::Cursor::new(Vec::new());
        sheet.write_to(&mut png, image::ImageFormat::Png).map_err(failed)?;
        let cs = write_if_changed(&out_dir.join("contact-sheet.png"), &png.into_inner())?;
        value["article"] = json!({"markdown": out_dir.join("article.md").display().to_string(), "html": out_dir.join("article.html").display().to_string(), "written": md || html});
        value["contact_sheet"] = json!({"file": out_dir.join("contact-sheet.png").display().to_string(), "written": cs});
        if done.iter().all(|e| e.web.is_some()) && settings.web {
            let fonts: std::collections::BTreeSet<_> = done.iter().flat_map(|e| e.web.as_ref().expect("checked").1.iter().cloned()).collect();
            let figures: Vec<String> = done.iter().map(|e| e.web.as_ref().expect("checked").0.clone()).collect();
            let page = crate::web::page_html(&title, &crate::web::links_head(&crate::web::font_links(&fonts)), &figures);
            let w = write_if_changed(&out_dir.join("article-web.html"), page.as_bytes())?;
            value["article"]["web"] = json!(out_dir.join("article-web.html").display().to_string());
            value["article"]["written"] = json!(value["article"]["written"].as_bool().unwrap_or(false) || w);
        }
    } else if !whole {
        value["note"] = json!("article and contact sheet are written only when the whole gallery is exported");
    }
    let image = if app.config.preview_width > 0 && value.get("contact_sheet").is_some() {
        let sheet = image::open(out_dir.join("contact-sheet.png")).map_err(failed)?.to_rgba8();
        crate::app::encode_preview(&sheet, app.config.preview_width).ok()
    } else {
        None
    };
    Ok(Output { value, image })
}

pub(crate) fn scale_to(img: &RgbaImage, max_width: Option<u32>) -> RgbaImage {
    match max_width {
        Some(w) if w > 0 && img.width() > w => {
            let h = (img.height() as f64 * w as f64 / img.width() as f64).round().max(1.0) as u32;
            image::imageops::resize(img, w, h, image::imageops::FilterType::Lanczos3)
        }
        _ => img.clone(),
    }
}

pub(crate) fn encode(img: &RgbaImage, format: ImageFormat, quality: u8) -> Result<Vec<u8>, ApiError> {
    let mut out = std::io::Cursor::new(Vec::new());
    let rgb = image::DynamicImage::ImageRgba8(img.clone()).to_rgb8();
    match format {
        ImageFormat::Png => rgb.write_to(&mut out, image::ImageFormat::Png).map_err(failed)?,
        ImageFormat::Jpeg => image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality.clamp(1, 100)).encode_image(&rgb).map_err(failed)?,
        ImageFormat::Webp => image::codecs::webp::WebPEncoder::new_lossless(&mut out).encode(rgb.as_raw(), rgb.width(), rgb.height(), image::ExtendedColorType::Rgb8).map_err(failed)?,
    }
    Ok(out.into_inner())
}

/// Writes `bytes` unless the file already holds exactly them; true when written.
pub(crate) fn write_if_changed(path: &Path, bytes: &[u8]) -> Result<bool, ApiError> {
    if std::fs::read(path).is_ok_and(|old| old == bytes) {
        return Ok(false);
    }
    std::fs::write(path, bytes).map_err(|e| failed(format!("writing {}: {e}", path.display())))?;
    Ok(true)
}

fn article_md(title: &str, done: &[Exported]) -> String {
    let mut s = String::new();
    if !title.is_empty() {
        s += &format!("# {title}\n\n");
    }
    for ex in done {
        let alt = ex.entry.alt.replace(['[', ']'], "").replace('\n', " ");
        s += &format!("![{alt}]({})\n", ex.file);
        if !ex.entry.caption.is_empty() {
            s += &format!("*{}*\n", ex.entry.caption.trim());
        }
        s += "\n";
    }
    s
}

pub(crate) fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn article_html(title: &str, done: &[Exported]) -> String {
    let mut s = String::from("<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
    s += &format!("<title>{}</title>\n", esc(title));
    s += "<style>body{max-width:960px;margin:2rem auto;padding:0 1rem;font-family:Georgia,serif;line-height:1.5}figure{margin:2rem 0}img{width:100%;height:auto;display:block}figcaption{font-size:.95rem;color:#444;margin-top:.5rem}</style>\n</head>\n<body>\n";
    if !title.is_empty() {
        s += &format!("<h1>{}</h1>\n", esc(title));
    }
    s += "<!-- Each figure below can be pasted into a post on its own. -->\n";
    for ex in done {
        s += &format!(
            "<figure id=\"{}\">\n  <img src=\"{}\" alt=\"{}\" width=\"{}\" height=\"{}\" loading=\"lazy\">\n",
            esc(&ex.entry.slug),
            esc(&ex.file),
            esc(&ex.entry.alt),
            ex.size.0,
            ex.size.1
        );
        if !ex.entry.caption.is_empty() {
            s += &format!("  <figcaption>{}</figcaption>\n", esc(ex.entry.caption.trim()));
        }
        s += "</figure>\n";
    }
    s += "</body>\n</html>\n";
    s
}

/// All entries on one page, numbered, with their captions.
fn contact_sheet(app: &mut App, title: &str, done: &[Exported]) -> Result<RgbaImage, ApiError> {
    const COLS: u32 = 3;
    const PAD: u32 = 24;
    const CAPTION: u32 = 46;
    const HEADER: u32 = 64;
    let cols = COLS.min(done.len() as u32).max(1);
    let thumb_h = done.iter().map(|e| e.thumb.height()).max().unwrap_or(225);
    let rows = (done.len() as u32).div_ceil(cols);
    let w = PAD + cols * (THUMB_WIDTH + PAD);
    let h = HEADER + rows * (thumb_h + CAPTION + PAD) + PAD;
    let mut sheet = RgbaImage::from_pixel(w, h, image::Rgba([246, 245, 241, 255]));
    let mut doc = Document::default();
    let text = |id: String, s: String, at: [f64; 2], size: f64, weight: u16| Annotation {
        id,
        layer: Layer::Top,
        space: Space::Screen,
        hidden: false,
        follow: Vec::new(),
        follow_points: Vec::new(),
        style: Style {
            color: Color::rgba(0, 0, 0, 0),
            width: 1.0,
            shadow: false,
            fill: Some(Color::rgba(0, 0, 0, 0)),
            font: Font { size, weight, ..Font::default() },
            text_color: Color::rgb(30, 30, 30),
            ..Style::default()
        },
        shape: Shape::Label(Label { text: s, target: at, offset: [0.0, 0.0], pointer: false, frame: LabelFrame::Box, gap: 0.0, on_grass: false, angle_deg: 0.0, grass_size: 2.4, roster_id: None }),
    };
    if !title.is_empty() {
        doc.annotations.push(text("title".into(), title.to_string(), [w as f64 / 2.0, HEADER as f64 / 2.0 + 4.0], 26.0, 700));
    }
    for (i, ex) in done.iter().enumerate() {
        let (c, r) = (i as u32 % cols, i as u32 / cols);
        let x = PAD + c * (THUMB_WIDTH + PAD);
        let y = HEADER + r * (thumb_h + CAPTION + PAD);
        image::imageops::overlay(&mut sheet, &ex.thumb, x as i64, y as i64);
        let caption = if ex.entry.caption.is_empty() { ex.entry.slug.clone() } else { ex.entry.caption.trim().to_string() };
        let line = shorten(&format!("{}. {caption}", ex.number), 48);
        doc.annotations.push(text(format!("c{i}"), line, [(x + THUMB_WIDTH / 2) as f64, (y + ex.thumb.height()) as f64 + 22.0], 16.0, 400));
    }
    Ok(app.draw_overlay(&doc, &sheet))
}

fn shorten(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let cut: String = s.chars().take(max - 1).collect();
    let cut = cut.rsplit_once(' ').map(|(a, _)| a.to_string()).filter(|a| a.chars().count() > max / 2).unwrap_or(cut);
    format!("{}…", cut.trim_end_matches([',', '.', ';', ':', ' ']))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captions_are_shortened_at_words() {
        assert_eq!(shorten("short", 48), "short");
        let s = shorten("1. Rice jumps on the pass into Valverde while Odegaard screens the pivot", 48);
        assert!(s.ends_with('…') && s.chars().count() <= 48, "{s}");
        assert!(!s.contains("pivo"));
    }

    #[test]
    fn html_is_escaped() {
        assert_eq!(esc("<a href=\"x\">&"), "&lt;a href=&quot;x&quot;&gt;&amp;");
    }
}
