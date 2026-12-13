//! Project-file subcommands: apply commands, render, locate.

use std::io::Read;
use std::path::Path;

use anyhow::{Context, Result, bail};
use football_notes_api::App;
use football_notes_core::document::{self, Document, Media, MediaKind};
use football_notes_render::occlusion::occlusion_mask;
use football_notes_render::{Fonts, render_document};
use football_notes_vision::calibrate::Calibration;
use nalgebra::Point2;

/// A fresh project for a calibrated frame.
pub fn new_project(image: &Path, size: (u32, u32), cal: &Calibration) -> Document {
    let path = std::fs::canonicalize(image).unwrap_or_else(|_| image.to_path_buf());
    let path = path.display().to_string();
    // Drop Windows' verbatim prefix so the path stays readable and portable in JSON.
    let path = path.strip_prefix(r"\\?\").map(str::to_string).unwrap_or(path);
    Document {
        media: Some(Media { path, kind: MediaKind::Image, frame_time: None, source: None }),
        calibration: Some(document::Calibration { model: "pnlcalib".into(), image_size: [size.0, size.1], camera: cal.camera, rms_error: cal.rms_error }),
        ..Document::default()
    }
}

pub fn apply(mut app: App, project: &Path, commands: &Path, output: Option<&Path>) -> Result<()> {
    app.open(project)?;
    let text = if commands == Path::new("-") {
        let mut s = String::new();
        std::io::stdin().read_to_string(&mut s)?;
        s
    } else {
        std::fs::read_to_string(commands).with_context(|| format!("reading {}", commands.display()))?
    };
    let value: serde_json::Value = serde_json::from_str(&text).context("commands are not valid JSON")?;
    let list = match value {
        serde_json::Value::Array(items) => items,
        one => vec![one],
    };
    match app.call_batch(list, false) {
        Ok(results) => {
            for r in results {
                println!("{}", serde_json::to_string(&r)?);
            }
        }
        Err((i, e)) => bail!("command {} failed: {e} (nothing was saved)", i + 1),
    }
    let out = app.save(Some(output.unwrap_or(project)))?;
    eprintln!("saved {}", out.display());
    Ok(())
}

pub fn render(project: &Path, output: &Path, mask: Option<&Path>, auto_mask: bool, save_mask: Option<&Path>, fonts_extra: &[std::path::PathBuf]) -> Result<()> {
    let doc = Document::load(project)?;
    let media = doc.media.as_ref().context("the project has no media")?;
    if media.kind == MediaKind::Video {
        bail!("rendering video frames is not supported yet; export the frame as an image first");
    }
    let frame_path = doc.media_path(Some(project)).expect("media present");
    let frame = image::open(&frame_path).with_context(|| format!("reading {}", frame_path.display()))?.to_rgba8();
    let mask = match mask {
        Some(p) => Some(image::open(p).with_context(|| format!("reading {}", p.display()))?.to_luma8()),
        None if auto_mask => {
            let m = occlusion_mask(&doc, &frame);
            if m.is_none() && doc.occlusion != football_notes_core::players::Occlusion::None {
                eprintln!("note: nothing to occlude with (no grass found, no player masks); under_players drawings go over everything");
            }
            m
        }
        None => None,
    };
    if let (Some(path), Some(m)) = (save_mask, &mask) {
        m.save(path).with_context(|| format!("writing {}", path.display()))?;
    }
    let mut fonts = Fonts::system();
    for f in fonts_extra {
        fonts.load_file(f).with_context(|| format!("loading font {}", f.display()))?;
    }
    // Font families the drawings name: from the cache, or downloaded from Google Fonts.
    let mut families = std::collections::BTreeSet::new();
    football_notes_api::fonts::families_in(&serde_json::to_value(&doc.annotations)?, &mut families);
    let mut problems = std::collections::BTreeMap::new();
    football_notes_api::fonts::ensure(&mut fonts, &families, &mut Default::default(), &mut problems);
    for (family, why) in &problems {
        eprintln!("note: font {family:?} not available ({why}); using a fallback");
    }
    let out = render_document(&doc, &frame, mask.as_ref(), &mut fonts);
    for s in &out.skipped {
        eprintln!("skipped {}: {}", s.id, s.reason);
    }
    out.image.save(output).with_context(|| format!("writing {}", output.display()))?;
    eprintln!("wrote {} ({} drawings)", output.display(), doc.annotations.iter().filter(|a| !a.hidden).count() - out.skipped.len());
    Ok(())
}

pub fn locate(project: &Path, pixels: &[String]) -> Result<()> {
    let doc = Document::load(project)?;
    let cal = doc.calibration.as_ref().context("the project is not calibrated")?;
    for p in pixels {
        let (x, y) = p.split_once(',').with_context(|| format!("{p:?}: expected x,y"))?;
        let px = Point2::new(x.trim().parse::<f64>()?, y.trim().parse::<f64>()?);
        match cal.camera.unproject_to_height(px, 0.0) {
            Some(w) => println!("{p} -> [{:.2}, {:.2}]", w.x, w.y),
            None => println!("{p} -> above the horizon"),
        }
    }
    Ok(())
}
