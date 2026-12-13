//! `football-notes detect`: people, ball, masks and teams for project frames.

use std::path::Path;

use anyhow::{Context, Result};
use football_notes_api::App;
use football_notes_api::players::UNSURE_MARGIN;
use football_notes_core::document::Document;
use football_notes_core::players::{Class, Role};
use image::{Rgba, RgbaImage};

pub fn run(mut app: App, projects: &[std::path::PathBuf], sam: bool, overlay_dir: Option<&Path>) -> Result<()> {
    if let Some(dir) = overlay_dir {
        std::fs::create_dir_all(dir)?;
    }
    for project in projects {
        app.open(project)?;
        let out = app.call("detect_players", serde_json::json!({ "sam": sam }), false)?;
        app.save(None)?;
        let v = &out.value;
        let per_team: Vec<String> = v["teams"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|t| format!("{} {} ({})", t["id"].as_str().unwrap_or("?"), t["players"], t["kit"].as_str().unwrap_or("-")))
            .collect();
        let stem = project.file_name().and_then(|n| n.to_str()).unwrap_or("?").trim_end_matches(".fnotes.json");
        println!(
            "{stem:<36} people {:>2}  ball {}  {}  other {}  unsure {}  [{} ms]{}",
            v["people"],
            if v["ball"] == true { "yes" } else { "no " },
            per_team.join("  "),
            v["other"],
            v["unsure"],
            v["ms"],
            v["masks"].as_str().map(|m| format!("  masks: {m}")).unwrap_or_default()
        );
        if let Some(dir) = overlay_dir {
            let doc = app.doc();
            let frame_path = doc.media_path(Some(project)).context("the project has no media")?;
            let frame = image::open(&frame_path).with_context(|| format!("reading {}", frame_path.display()))?;
            overlay(&frame.to_rgba8(), doc).save(dir.join(format!("{stem}-players.png")))?;
        }
    }
    Ok(())
}
/// Masks tinted with their team's kit colour (magenta: other, white: ball), boxes, foot points.
fn overlay(frame: &RgbaImage, doc: &Document) -> RgbaImage {
    let mut img = frame.clone();
    for d in &doc.detections {
        let colour = match (d.class, d.team.as_ref().and_then(|t| doc.teams.iter().find(|x| &x.id == t))) {
            (Class::Ball, _) => [255, 255, 255],
            (_, Some(t)) => t.kit.first().map_or([255, 255, 0], |c| [c.r, c.g, c.b]),
            _ if d.role == Role::Other => [255, 0, 255],
            _ => [255, 255, 0],
        };
        if let Some(m) = &d.mask {
            m.for_each_on(|x, y| {
                if x < img.width() && y < img.height() {
                    let p = img.get_pixel_mut(x, y);
                    for c in 0..3 {
                        p.0[c] = ((p.0[c] as u16 * 2 + colour[c] as u16 * 3) / 5) as u8;
                    }
                }
            });
        }
        let [x0, y0, x1, y1] = d.bbox.map(|v| v.round() as i64);
        let mut put = |x: i64, y: i64, c: [u8; 3]| {
            if x >= 0 && y >= 0 && (x as u32) < img.width() && (y as u32) < img.height() {
                img.put_pixel(x as u32, y as u32, Rgba([c[0], c[1], c[2], 255]));
            }
        };
        let edge = if d.margin.is_some_and(|m| m < UNSURE_MARGIN) { [255, 60, 60] } else { colour };
        for x in x0..=x1 {
            put(x, y0, edge);
            put(x, y1, edge);
        }
        for y in y0..=y1 {
            put(x0, y, edge);
            put(x1, y, edge);
        }
        let (fx, fy) = (d.foot[0].round() as i64, d.foot[1].round() as i64);
        for dy in -2..=2 {
            for dx in -2..=2 {
                put(fx + dx, fy + dy, [255, 0, 0]);
            }
        }
    }
    img
}
