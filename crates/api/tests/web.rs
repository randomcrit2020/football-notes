//! Web export end to end: bundle folders, single files, gallery pages.

mod common;

use std::path::{Path, PathBuf};

use football_notes_api::{App, Config};
use football_notes_vision::runtime::Provider;
use serde_json::{Value, json};

fn root(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("web-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn new_app(dir: &Path) -> App {
    App::new(Config { models: dir.join("no-models"), providers: &[Provider::Cpu], preview_width: 0 })
}

fn call(app: &mut App, name: &str, args: Value) -> Value {
    match app.call(name, args.clone(), false) {
        Ok(o) => o.value,
        Err(e) => panic!("{name} {args}: {}", e.message),
    }
}

fn s(p: &Path) -> String {
    p.display().to_string()
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

fn draw(app: &mut App) {
    call(app, "add_annotation", json!({"annotation": {"type": "ellipse", "center": [-30.0, 2.0], "style": {"color": "#F2C230", "width": 0.16}}}));
    call(app, "add_annotation", json!({"annotation": {"type": "arrow", "start": [-30.0, 2.0], "end": [-18.0, 9.0], "line": "dashed", "layer": "over_players"}}));
    call(app, "add_annotation", json!({"annotation": {"type": "label", "text": "(7) Saka & co", "target": [-30.0, 2.0], "layer": "top", "offset": [-30, 62]}}));
}

#[test]
fn a_bundle_and_a_single_file() {
    let dir = root("bundle");
    let project = common::project(&dir.join("src"));
    let mut app = new_app(&dir);
    call(&mut app, "open_project", json!({"path": s(&project)}));
    draw(&mut app);

    let v = call(&mut app, "export_web", json!({"title": "Saka's run"}));
    let out = PathBuf::from(v["path"].as_str().unwrap());
    assert!(out.ends_with("test-web"), "next to the project: {v}");
    for f in ["index.html", "frame.jpg", "under.svg", "over.svg"] {
        assert!(out.join(f).is_file(), "{f}: {v}");
    }
    assert!(v["cutout"].is_boolean());
    let under = read(&out.join("under.svg"));
    assert!(under.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 960 540\""), "{under}");
    assert!(under.contains("fill=\"#F2C230\""), "the ring is in the under layer");
    let over = read(&out.join("over.svg"));
    assert!(over.contains("stroke-") || over.contains("<path"), "the arrow is in the over layer");
    let html = read(&out.join("index.html"));
    assert!(html.contains("<title>Saka&#39;s run</title>") || html.contains("<title>Saka's run</title>"), "{html}");
    assert!(html.contains("src=\"frame.jpg\""));
    assert!(html.contains("aspect-ratio:960/540"));
    if v["fonts"].as_array().is_some_and(|f| !f.is_empty()) {
        assert!(html.contains(">(7) Saka &amp; co</text>"), "the label is real text in the page");
    }
    // Writing again changes nothing.
    assert_eq!(call(&mut app, "export_web", json!({"title": "Saka's run"}))["written"], false);

    // One self-contained file.
    let single = dir.join("out").join("saka.html");
    let v = call(&mut app, "export_web", json!({"path": s(&single), "text": "outlines"}));
    assert_eq!(v["files"].as_array().unwrap().len(), 1);
    let html = read(&single);
    assert!(html.contains("src=\"data:image/jpeg;base64,"));
    assert!(!html.contains("<text"), "outlines: no text elements");
    assert!(!html.contains("frame.jpg"));
    assert!(!app.unsaved() || app.doc().annotations.len() == 3);
}

#[test]
fn a_gallery_with_web_pages() {
    let dir = root("gallery");
    let projects: Vec<PathBuf> = ["a", "b"].iter().map(|n| common::project(&dir.join("src").join(n))).collect();
    let mut app = new_app(&dir);
    call(&mut app, "new_gallery", json!({"path": s(&dir.join("article")), "title": "Pressing"}));
    for (p, c) in projects.iter().zip(["The trap.", "The turnover."]) {
        call(&mut app, "add_entry", json!({"project": s(p), "caption": c, "alt": "Players closing down"}));
        draw(&mut app);
    }
    let v = call(&mut app, "export_gallery", json!({"web": true, "format": "jpeg"}));
    let out = PathBuf::from(v["dir"].as_str().unwrap());
    assert!(out.join("web").join("01-a").join("index.html").is_file() || out.join("web").join("01-test").join("index.html").is_file(), "{v}");
    let page = read(&PathBuf::from(v["article"]["web"].as_str().expect("article-web.html")));
    assert_eq!(page.matches("<figure class=\"fn-figure\"").count(), 2);
    assert!(page.contains("<figcaption>The turnover.</figcaption>"));
    assert!(page.contains("alt=\"Players closing down\""));
    // Two figures on one page: their SVG ids don't collide.
    let ids: Vec<&str> = page.match_indices(" id=\"").map(|(i, _)| &page[i + 5..i + 5 + page[i + 5..].find('"').unwrap()]).collect();
    let mut unique = ids.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(ids.len(), unique.len(), "{ids:?}");
}

/// The Fulham v Brentford sample with its players masked: open `target/tmp/web-sample/index.html`
/// in a browser to compare with the PNG next to it (skipped when the sample is missing).
#[test]
fn the_sample_frame() {
    let project = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples/projects/motd1212-ful-bre-3720.fnotes.json");
    if !project.exists() {
        eprintln!("skipped: no sample project");
        return;
    }
    let out = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp/web-sample");
    let _ = std::fs::remove_dir_all(&out);
    let mut app = new_app(&out);
    call(&mut app, "open_project", json!({"path": s(&project)}));
    // Broadcast-style markup on two players (not saved).
    let players: Vec<[f64; 2]> = app.doc().detections.iter().filter(|d| d.team.is_some()).filter_map(|d| d.pitch).take(2).collect();
    assert_eq!(players.len(), 2, "the sample has players");
    let (a, b) = (players[0], players[1]);
    call(&mut app, "install_font", json!({"family": "Barlow Condensed"})).get("family").map(|_| ()).unwrap_or(());
    call(&mut app, "add_annotation", json!({"annotation": {"type": "ellipse", "center": a, "style": {"color": "#F2C230", "width": 0.16}}}));
    call(&mut app, "add_annotation", json!({"annotation": {"type": "arrow", "start": a, "end": b, "line": "solid", "style": {"color": "#FFFFFF", "width": 0.35}}}));
    call(&mut app, "add_annotation", json!({"annotation": {"type": "label", "text": "(8) César Palacios", "target": a, "layer": "top", "offset": [-30, 62], "style": {"color": "#F2C230", "font": {"family": "Barlow Condensed", "size": 30, "weight": 700}}}}));
    call(&mut app, "add_annotation", json!({"annotation": {"type": "distance", "from": a, "to": b, "layer": "over_players"}}));
    let v = call(&mut app, "export_web", json!({"path": s(&out), "title": "Fulham v Brentford"}));
    call(&mut app, "render", json!({"path": s(&out.join("render.png")), "max_width": 0}));
    if !app.doc().detections.is_empty() && app.doc().annotations.iter().any(|a| a.layer == football_notes_core::annotation::Layer::UnderPlayers) {
        assert_eq!(v["cutout"], true, "{v}");
        assert!(out.join("cutout.webp").is_file());
    }
    let single = call(&mut app, "export_web", json!({"path": s(&out.join("single.html"))}));
    assert!(single["written"].as_bool().is_some());
    for _ in 0..4 {
        call(&mut app, "undo", Value::Null);
    }
    assert!(!app.unsaved(), "nothing written to the sample");
}
