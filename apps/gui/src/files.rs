//! Opening, saving and exporting: file dialogs, dropped files, and what each kind of file does.

use std::path::{Path, PathBuf};

use rune::{FileDialogOptions, PopupItem, PopupMenu, Tx};
use serde_json::{Value, json};

use crate::state::{Gui, Mode, Video};

const IMAGES: &[&str] = &["png", "jpg", "jpeg", "webp"];
const VIDEOS: &[&str] = &["mp4", "mkv", "mov", "ts", "m2ts", "webm", "avi", "m4v"];

fn ext(p: &Path) -> String {
    p.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase()
}

fn is_gallery(p: &Path) -> bool {
    p.to_string_lossy().ends_with(".fnotes-gallery.json") || (p.is_dir() && std::fs::read_dir(p).is_ok_and(|mut d| d.any(|e| e.is_ok_and(|e| e.path().to_string_lossy().ends_with(".fnotes-gallery.json")))))
}

pub fn open_dialog(tx: &mut Tx) {
    let opts = FileDialogOptions::new()
        .filter("Frames, videos, projects, galleries", &["png", "jpg", "jpeg", "webp", "mp4", "mkv", "mov", "ts", "webm", "json"])
        .filter("All files", &["*"]);
    tx.open_file(opts, |g: &mut Gui, r, _: &mut Tx| match r {
        Ok(Some(p)) => open(g, &p),
        Ok(None) => {}
        Err(e) => g.error = Some(format!("open: {e}")),
    });
}

pub fn new_gallery_dialog(tx: &mut Tx) {
    tx.open_folder(FileDialogOptions::new(), |g: &mut Gui, r, _: &mut Tx| match r {
        Ok(Some(dir)) => {
            let title = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            g.exec(
                "new_gallery",
                json!({"path": dir, "title": title}),
                Some(Box::new(|g: &mut Gui, _: &Value| {
                    g.mode = Mode::Gallery;
                    g.status = "New gallery: add pictures with Add images… or drop them here".into();
                })),
            );
        }
        Ok(None) => {}
        Err(e) => g.error = Some(format!("new gallery: {e}")),
    });
}

/// Opens one file the way its kind asks: a gallery, a project, a video, or a frame image (added
/// to the open gallery, if there is one).
pub fn open(g: &mut Gui, p: &Path) {
    let p = p.to_path_buf();
    if is_gallery(&p) {
        g.exec("open_gallery", json!({"path": p}), Some(Box::new(|g: &mut Gui, _: &Value| g.mode = Mode::Gallery)));
    } else if p.to_string_lossy().ends_with(".fnotes.json") {
        g.mode = Mode::Editor;
        g.exec("open_project", json!({"path": p}), None);
    } else if p.to_string_lossy().ends_with(".clip.json") {
        g.mode = Mode::Editor;
        g.video = None;
        g.exec("open_clip", json!({"data": p}), None);
    } else if VIDEOS.contains(&ext(&p).as_str()) {
        open_video(g, p);
    } else if IMAGES.contains(&ext(&p).as_str()) {
        g.mode = Mode::Editor;
        if g.gallery.is_some() {
            g.exec("add_entry", json!({"image": p}), None);
        } else {
            g.exec("new_project", json!({"image": p}), None);
        }
    } else {
        g.error = Some(format!("can't open {}: not a frame, video, project or gallery", p.display()));
    }
}

pub fn open_many(g: &mut Gui, paths: &[PathBuf]) {
    // Several images into a gallery become entries; anything else opens the first file.
    let images: Vec<&PathBuf> = paths.iter().filter(|p| IMAGES.contains(&ext(p).as_str())).collect();
    if g.gallery.is_some() && images.len() > 1 {
        for p in images {
            g.exec("add_entry", json!({"image": p, "open": false}), None);
        }
        g.request_thumbnails();
    } else if let Some(p) = paths.first() {
        open(g, p);
    }
}

pub fn open_video(g: &mut Gui, path: PathBuf) {
    match football_notes_media::probe(&path) {
        Ok(probe) => {
            g.video = Some(Video::new(path, probe, g.worker.sink(), g.worker.threaded()));
            g.mode = Mode::Editor;
            crate::video::seek(g, 0.0);
            g.status = "Find the moment, then take the frame (Enter)".into();
        }
        Err(e) => g.error = Some(e.to_string()),
    }
}

pub fn save(g: &mut Gui) {
    if g.gallery.is_some() {
        g.exec("save_gallery", Value::Null, None);
    } else if g.info.get("project").is_some_and(|p| !p.is_null()) {
        g.exec("save_project", json!({}), None);
    }
}

/// Exports the frame as a PNG or a web page (one `.html` file with the layers, live text and
/// fonts inside). With a gallery open it asks first: this picture, or the whole gallery
/// (numbered images and the article). Neither needs saving first: what is on screen is exported.
pub fn export(g: &mut Gui, tx: &mut Tx) {
    if g.gallery.is_some() {
        if !g.has_picture() {
            g.exec("export_gallery", json!({}), None);
            return;
        }
        let menu = PopupMenu::new().item(PopupItem::new("picture", "This picture (PNG or web page)…")).item(PopupItem::new("gallery", "The whole gallery (images and article)"));
        tx.popup_menu(menu, "export", |g: &mut Gui, picked, tx| match picked {
            Some("picture") => export_picture(g, tx),
            Some("gallery") => g.exec("export_gallery", json!({}), None),
            _ => {}
        });
        return;
    }
    export_picture(g, tx);
}

/// The open picture as a PNG or a web page.
fn export_picture(g: &mut Gui, tx: &mut Tx) {
    let name = g
        .info
        .get("project")
        .and_then(Value::as_str)
        .and_then(|p| Path::new(p).file_name())
        .map(|n| n.to_string_lossy().replace(".fnotes.json", ".png"))
        .unwrap_or_else(|| "frame.png".into());
    let opts = FileDialogOptions { file_name: Some(name), ..FileDialogOptions::new() }.filter("PNG image", &["png"]).filter("Web page (layers, live text)", &["html"]);
    tx.save_file(opts, |g: &mut Gui, r, _: &mut Tx| match r {
        Ok(Some(p)) if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("html") || e.eq_ignore_ascii_case("htm")) => g.exec("export_web", json!({"path": p, "single_file": true}), None),
        Ok(Some(p)) => g.exec("render", json!({"path": p, "max_width": 0}), None),
        Ok(None) => {}
        Err(e) => g.error = Some(format!("export: {e}")),
    });
}

pub fn add_images_dialog(tx: &mut Tx) {
    tx.open_files(FileDialogOptions::new().filter("Images", IMAGES), |g: &mut Gui, r, _: &mut Tx| match r {
        Ok(Some(paths)) => {
            for p in &paths {
                g.exec("add_entry", json!({"image": p, "open": false}), None);
            }
            g.request_thumbnails();
        }
        Ok(None) => {}
        Err(e) => g.error = Some(format!("add images: {e}")),
    });
}
