//! Galleries end to end, without models: synthetic calibrated projects, entries, house style,
//! copying, saving, reopening and exporting.

mod common;

use std::path::{Path, PathBuf};

use football_notes_api::{App, Config, ErrorKind};
use football_notes_core::annotation::Shape;
use football_notes_core::document::Document;
use football_notes_vision::runtime::Provider;
use serde_json::{Value, json};

fn root(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("gallery-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn new_app(dir: &Path, preview: u32) -> App {
    App::new(Config { models: dir.join("no-models"), providers: &[Provider::Cpu], preview_width: preview })
}

fn call(app: &mut App, name: &str, args: Value) -> Value {
    match app.call(name, args.clone(), true) {
        Ok(o) => o.value,
        Err(e) => panic!("{name} {args}: {}", e.message),
    }
}

fn hex(s: &str) -> football_notes_core::style::Color {
    serde_json::from_value(json!(s)).unwrap()
}

fn s(p: &Path) -> String {
    p.display().to_string()
}

#[test]
fn an_article_gallery() {
    let dir = root("article");
    let projects: Vec<PathBuf> = ["a", "b", "c"].iter().map(|n| common::project(&dir.join("src").join(n))).collect();
    let gal_dir = dir.join("pressing");
    let mut app = new_app(&dir, 160);

    // A gallery needs to be open first.
    assert_eq!(app.call("gallery_info", Value::Null, false).unwrap_err().kind, ErrorKind::Invalid);
    let v = call(&mut app, "new_gallery", json!({"path": s(&gal_dir), "title": "How the press worked"}));
    assert!(v["gallery"].as_str().unwrap().ends_with("pressing.fnotes-gallery.json"));

    // Three existing projects and one plain image.
    for (p, caption) in projects.iter().zip(["Rice jumps on the pass.", "The trap closes.", "Second ball."]) {
        let out = app.call("add_entry", json!({"project": s(p), "caption": caption}), true).unwrap();
        assert!(out.image.is_some(), "add_entry returns a preview");
    }
    let image = dir.join("src").join("a").join("frame.png");
    let v = call(&mut app, "add_entry", json!({"image": s(&image), "calibrate": false, "slug": "Wide Shot!", "alt": "The whole pitch"}));
    assert_eq!(v["id"], "g4");
    assert_eq!(v["slug"], "wide-shot");
    assert!(v["project"].as_str().unwrap().contains("frames"), "new entries live in the gallery's frames folder: {v}");
    // The same project cannot be added twice.
    assert_eq!(app.call("add_entry", json!({"project": s(&projects[0])}), false).unwrap_err().kind, ErrorKind::Conflict);

    // House style: new drawings in any entry start from it.
    call(&mut app, "set_house_style", json!({"styles": {"ellipse": {"color": "#F2C230", "width": 0.16}, "label": {"color": "#F2C230", "font": {"family": "Times New Roman", "weight": 400}}}}));
    assert!(app.call("set_house_style", json!({"styles": {"arrow": {"color": "red"}}}), false).is_err(), "bad colours are refused");

    call(&mut app, "open_entry", json!({"id": "g1"}));
    let ring = call(&mut app, "add_annotation", json!({"annotation": {"type": "ellipse", "center": [-30.0, 2.0]}}));
    let ring_id = ring["id"].as_str().unwrap().to_string();
    call(&mut app, "add_annotation", json!({"annotation": {"type": "label", "text": "(41) D. Rice", "target": [-30.0, 2.0], "layer": "top", "style": {"font": {"size": 30}}}}));
    let doc = app.doc().clone();
    let ellipse = &doc.annotations[0];
    assert_eq!(ellipse.style.color, hex("#F2C230"));
    assert!((ellipse.style.width - 0.16).abs() < 1e-9);
    let label = &doc.annotations[1];
    assert_eq!(label.style.font.family, "Times New Roman");
    assert_eq!(label.style.font.size, 30.0, "the caller's own style wins over the house style");

    // Switching entries keeps unsaved work in memory.
    call(&mut app, "open_entry", json!({"id": "g2"}));
    assert!(app.doc().annotations.is_empty());
    call(&mut app, "open_entry", json!({"id": "g1"}));
    assert_eq!(app.doc().annotations.len(), 2);

    // Copy the ring to two other entries: same spot on the pitch.
    let v = call(&mut app, "copy_annotations", json!({"from": "g1", "ids": [ring_id], "to": ["g2", "g3"]}));
    assert_eq!(v["copied"]["g2"].as_array().unwrap().len(), 1, "{v}");
    assert_eq!(app.project_path().unwrap(), projects[0], "the open entry stays open");

    // Order and captions, with undo.
    let v = call(&mut app, "move_entry", json!({"id": "g4", "index": 0}));
    assert_eq!(v["order"], json!(["g4", "g1", "g2", "g3"]));
    call(&mut app, "set_caption", json!({"id": "g4", "caption": "Where it started."}));
    call(&mut app, "set_caption", json!({"id": "g4", "caption": "Typo."}));
    call(&mut app, "undo_gallery", Value::Null);
    let info = call(&mut app, "gallery_info", Value::Null);
    assert_eq!(info["entries"][0]["caption"], "Where it started.");
    assert_eq!(info["entries"][1]["open"], true);
    assert_eq!(info["entries"][1]["unsaved"], true);
    assert_eq!(info["entries"][2]["annotations"], 1);
    assert_eq!(info["unsaved_changes"], true);

    // Change the house style and restyle everything already drawn.
    call(&mut app, "set_house_style", json!({"styles": {"ellipse": {"color": "#FFFFFF"}}}));
    let v = call(&mut app, "apply_house_style", json!({"types": ["ellipse"]}));
    assert_eq!(v["restyled"]["g1"], 1);
    assert_eq!(v["restyled"]["g3"], 1);
    assert_eq!(app.doc().annotations[0].style.color, hex("#FFFFFF"));

    // Save writes the gallery file and every entry with changes, open or not.
    let v = call(&mut app, "save_gallery", Value::Null);
    assert_eq!(v["entries_written"], 4, "{v}");
    let g3: Document = Document::load(&projects[2]).unwrap();
    let Shape::Ellipse(e) = &g3.annotations[0].shape else { panic!("ring expected") };
    assert_eq!(e.center, [-30.0, 2.0]);
    assert_eq!(g3.annotations[0].style.color, hex("#FFFFFF"));

    // Export: numbered files in gallery order, the article and a contact sheet.
    let out = app.call("export_gallery", json!({"format": "webp", "max_width": 480}), true).unwrap();
    assert!(out.image.is_some(), "the contact sheet comes back as the preview");
    let v = out.value;
    let files: Vec<String> = v["files"].as_array().unwrap().iter().map(|f| f["file"].as_str().unwrap().to_string()).collect();
    let names: Vec<String> = files.iter().map(|f| Path::new(f).file_name().unwrap().to_string_lossy().into_owned()).collect();
    assert_eq!(names, ["01-wide-shot.webp", "02-test.webp", "03-test-2.webp", "04-test-3.webp"]);
    assert_eq!(image::image_dimensions(&files[1]).unwrap(), (480, 270));
    let export = gal_dir.join("export");
    let md = std::fs::read_to_string(export.join("article.md")).unwrap();
    assert!(md.starts_with("# How the press worked\n\n![The whole pitch](01-wide-shot.webp)\n*Where it started.*"), "{md}");
    let html = std::fs::read_to_string(export.join("article.html")).unwrap();
    assert!(html.contains("<img src=\"02-test.webp\" alt=\"\" width=\"480\" height=\"270\""), "{html}");
    assert!(html.find("Rice jumps").unwrap() < html.find("The trap closes").unwrap());
    let sheet = image::image_dimensions(export.join("contact-sheet.png")).unwrap();
    assert!(sheet.0 > 1200 && sheet.1 > 400, "{sheet:?}");
    // Nothing changed: nothing is rewritten.
    let v = call(&mut app, "export_gallery", json!({"format": "webp", "max_width": 480}));
    assert!(v["files"].as_array().unwrap().iter().all(|f| f["written"] == false), "{v}");
    // One entry alone: no article.
    let v = call(&mut app, "export_gallery", json!({"entries": ["g2"], "format": "jpeg"}));
    assert_eq!(v["files"].as_array().unwrap().len(), 1);
    assert!(v.get("article").is_none());

    // A fresh app reopens it all.
    let mut again = new_app(&dir, 0);
    let info = call(&mut again, "open_gallery", json!({"path": s(&gal_dir)}));
    assert_eq!(info["title"], "How the press worked");
    assert_eq!(info["entries"].as_array().unwrap().len(), 4);
    assert_eq!(info["house"]["styles"]["ellipse"]["color"], "#FFFFFF");
    call(&mut again, "open_entry", json!({"id": "g4"}));
    assert_eq!(again.doc().media.as_ref().unwrap().path, s(&image).replace('\\', "/"), "an image outside the gallery folder is referenced, not copied");
    let removed = call(&mut again, "remove_entry", json!({"id": "g4"}));
    assert_eq!(removed["removed"], "g4");
    assert_eq!(again.project_path().unwrap().file_name().unwrap(), "wide-shot.fnotes.json", "a removed open entry stays open as a project");
}

#[test]
fn frames_from_a_video() {
    let dir = root("video");
    std::fs::create_dir_all(&dir).unwrap();
    let video = dir.join("clip.mp4");
    let made = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc=size=320x180:rate=25:duration=3", "-pix_fmt", "yuv420p"])
        .arg(&video)
        .status();
    if !made.is_ok_and(|s| s.success()) {
        eprintln!("ffmpeg not available: skipping");
        return;
    }
    let mut app = new_app(&dir, 0);
    call(&mut app, "new_gallery", json!({"path": s(&dir.join("g"))}));
    let a = call(&mut app, "add_entry", json!({"video": s(&video), "time": 0.5, "calibrate": false}));
    let b = call(&mut app, "add_entry", json!({"video": s(&video), "time": 2.0, "calibrate": false}));
    assert_eq!(a["slug"], "clip-1s");
    assert_eq!(b["slug"], "clip-2s");
    let media = app.doc().media.clone().unwrap();
    assert_eq!(media.path, "clip-2s.png", "grabbed frames sit next to their project");
    assert_eq!(media.frame_time, Some(2.0));
    assert!(media.source.unwrap().ends_with("clip.mp4"));
    assert_eq!(image::image_dimensions(dir.join("g").join("frames").join("clip-2s.png")).unwrap(), (320, 180));
    let err = app.call("add_entry", json!({"video": s(&video), "time": 60.0, "calibrate": false}), false).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Invalid, "{}", err.message);
    assert_eq!(call(&mut app, "gallery_info", Value::Null)["entries"].as_array().unwrap().len(), 2, "a failed add leaves no entry");
    // Batch processing reports each entry's failure (no models here) instead of stopping.
    let v = call(&mut app, "process_entries", json!({"detect_players": false}));
    assert!(v["entries"]["g1"]["calibration"]["error"].is_string() && v["entries"]["g2"]["calibration"]["error"].is_string(), "{v}");
    // Closing a gallery with unsaved entries needs consent.
    assert_eq!(app.call("new_gallery", json!({"path": s(&dir.join("other"))}), false).unwrap_err().kind, ErrorKind::Conflict);
}

/// A gallery open with a picture that isn't one of its entries, changed and not saved: exporting
/// the gallery works, and the picture comes back as it was, changes and undo included.
#[test]
fn exporting_a_gallery_keeps_an_unsaved_picture_that_is_not_in_it() {
    let dir = root("outside");
    let a = common::project(&dir.join("src").join("a"));
    let b = common::project(&dir.join("src").join("b"));
    let outside = common::project(&dir.join("src").join("outside"));
    let mut app = new_app(&dir, 0);
    call(&mut app, "new_gallery", json!({"path": s(&dir.join("gal")), "title": "Two"}));
    call(&mut app, "add_entry", json!({"project": s(&a)}));
    call(&mut app, "add_entry", json!({"project": s(&b)}));
    call(&mut app, "save_gallery", json!({}));
    call(&mut app, "open_project", json!({"path": s(&outside), "discard_changes": true}));
    call(&mut app, "add_annotation", json!({"annotation": {"type": "ellipse", "center": [-30.0, 2.0]}}));
    assert!(app.unsaved());
    let before = app.doc().clone();

    let v = call(&mut app, "export_gallery", json!({}));
    assert_eq!(v["files"].as_array().map(Vec::len), Some(2), "{v}");
    assert_eq!(app.doc(), &before, "the picture is back, unsaved change and all");
    assert!(app.unsaved());
    let info = call(&mut app, "project_info", json!({}));
    assert!(info["project"].as_str().unwrap().contains("outside"), "{info}");
    call(&mut app, "undo", json!({}));
    assert!(app.doc().annotations.len() < before.annotations.len(), "its undo history too");
}
