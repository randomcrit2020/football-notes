//! Match data end to end: pasted line-ups, naming players, label templates, the gallery's match,
//! and (when the files are on this machine) a real TheAnalyst match on a real frame.

mod common;

use std::path::{Path, PathBuf};

use football_notes_api::{App, Config, ErrorKind};
use football_notes_core::annotation::Shape;
use football_notes_core::players::Role;
use football_notes_vision::runtime::Provider;
use serde_json::{Value, json};

fn root(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("matches-{name}-{}", std::process::id()));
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

fn label_texts(app: &App) -> Vec<String> {
    app.doc().annotations.iter().filter_map(|a| if let Shape::Label(l) = &a.shape { Some(l.text.clone()) } else { None }).collect()
}

/// Two people standing in the synthetic frame.
fn two_players() -> Value {
    let person = |id: &str, x: f64| json!({"id": id, "class": "person", "bbox": [x - 10.0, 200.0, x + 10.0, 260.0], "foot": [x, 260.0], "pitch": [-30.0 + x / 100.0, 2.0]});
    json!([person("p1", 400.0), person("p2", 500.0)])
}

#[test]
fn pasted_line_ups_and_labels() {
    let dir = root("pasted");
    let project = common::project(&dir.join("src"));
    let mut app = new_app(&dir);
    call(&mut app, "open_project", json!({"path": s(&project)}));
    call(&mut app, "set_detections", json!({"detections": two_players()}));

    // Paste, check, set.
    let parsed = call(&mut app, "parse_roster", json!({"text": "Arsenal (4-3-3): 1 Raya; 4 White, 2 Saliba, 6 Gabriel (c)\nSubs: 32 Neto, 19 Trossard"}));
    let group = &parsed["groups"][0];
    assert_eq!(group["team"], "Arsenal");
    assert_eq!(group["rows"].as_array().unwrap().len(), 6);
    assert!(app.doc().fixture.is_none(), "parse_roster changes nothing");
    let v = call(&mut app, "set_roster", json!({"side": "home", "name": "Arsenal", "code": "ars", "kit": ["#EF0107"], "players": group["rows"]}));
    assert_eq!(v["match"]["teams"][0]["players"], 6);
    let m = app.doc().fixture.clone().unwrap();
    assert_eq!(m.source, "manual");
    assert_eq!(m.teams[0].code, "ARS");
    assert_eq!(app.doc().teams.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["home"]);
    call(&mut app, "set_roster", json!({"side": "away", "name": "Chelsea", "players": [{"shirt_number": 10, "name": "Cole Palmer"}]}));
    assert_eq!(app.doc().fixture.as_ref().unwrap().title(), "Arsenal vs Chelsea");

    // The match's player list, by shirt number, with label text.
    let info = call(&mut app, "match_info", Value::Null);
    let home = &info["match"]["teams"][0]["players"];
    assert_eq!(home[0]["match_name"], "Raya");
    assert_eq!(home[1]["label"], "(2) Saliba");
    assert_eq!(info["label_template"], "({shirtNumber}) {matchName}");

    // Who is who: assigning a line-up player sets the team; a player sits on one detection only.
    call(&mut app, "assign_player", json!({"id": "p1", "roster_id": "home-saliba"}));
    assert_eq!(app.doc().detection("p1").unwrap().team.as_deref(), Some("home"));
    call(&mut app, "assign_player", json!({"id": "p2", "roster_id": "home-saliba"}));
    assert_eq!(app.doc().detection("p1").unwrap().roster_id, None);
    call(&mut app, "assign_player", json!({"id": "p1", "roster_id": "home-raya"}));
    assert_eq!(app.doc().detection("p1").unwrap().role, Role::Outfield, "pasted without (GK), so not known as a goalkeeper");
}

#[test]
fn naming_and_templates() {
    let dir = root("naming");
    let project = common::project(&dir.join("src"));
    let mut app = new_app(&dir);
    call(&mut app, "open_project", json!({"path": s(&project)}));
    call(&mut app, "set_detections", json!({"detections": two_players()}));
    call(&mut app, "set_roster", json!({"side": "home", "name": "Fulham", "players": [{"shirt_number": 1, "name": "B. Leno", "goalkeeper": true}, {"shirt_number": 8, "name": "César Palacios"}]}));

    assert_eq!(app.call("label_player", json!({"id": "p1"}), false).unwrap_err().kind, ErrorKind::Invalid, "nobody assigned yet");
    call(&mut app, "assign_player", json!({"id": "p1", "roster_id": "home-cesar-palacios"}));
    call(&mut app, "assign_player", json!({"id": "p2", "roster_id": "home-b-leno"}));
    assert_eq!(app.doc().detection("p2").unwrap().role, Role::Goalkeeper);
    let v = call(&mut app, "label_player", json!({"id": "p1"}));
    assert_eq!(v["text"], "(8) César Palacios");
    call(&mut app, "label_player", json!({"id": "p2", "template": "{shirtNumber}. {matchName}"}));
    call(&mut app, "label_player", json!({"id": "p2", "text": "Keeper"}));
    assert_eq!(label_texts(&app), ["(8) César Palacios", "1. B. Leno", "Keeper"]);
    // A label on a calibrated frame sits on the pitch, at the player.
    let first = &app.doc().annotations[0];
    assert_eq!(first.space, football_notes_core::annotation::Space::Pitch);

    // A new template rewrites the linked labels (not the plain one), as one undo step.
    call(&mut app, "set_label_template", json!({"template": "{team} {shirtNumber}"}));
    assert_eq!(label_texts(&app), ["Fulham 8", "Fulham 1", "Keeper"]);
    call(&mut app, "undo", Value::Null);
    assert_eq!(label_texts(&app), ["(8) César Palacios", "1. B. Leno", "Keeper"], "undo puts the texts back");

    // Renaming in the line-up renames the labels.
    call(&mut app, "set_roster", json!({"side": "home", "players": [{"shirt_number": 1, "name": "B. Leno"}, {"shirt_number": 18, "name": "César Palacios"}]}));
    assert_eq!(label_texts(&app)[0], "(18) César Palacios");
    // Removing the match forgets who is who.
    call(&mut app, "unlink_match", Value::Null);
    assert!(app.doc().detections.iter().all(|d| d.roster_id.is_none()));
    assert_eq!(label_texts(&app)[0], "(18) César Palacios", "label text stays");
}

#[test]
fn the_gallery_match() {
    let dir = root("gallery");
    let projects: Vec<PathBuf> = ["a", "b"].iter().map(|n| common::project(&dir.join("src").join(n))).collect();
    let mut app = new_app(&dir);
    call(&mut app, "new_gallery", json!({"path": s(&dir.join("gal")), "title": "Match"}));
    for p in &projects {
        call(&mut app, "add_entry", json!({"project": s(p)}));
    }
    let v = call(&mut app, "set_roster", json!({"side": "home", "name": "Fulham", "kit": ["#FFFFFF"], "players": [{"shirt_number": 8, "name": "César Palacios"}], "scope": "gallery"}));
    assert_eq!(v["entries"].as_array().unwrap().len(), 2, "{v}");
    call(&mut app, "set_roster", json!({"side": "away", "name": "Brentford", "kit": ["#1F1F38"], "players": [{"shirt_number": 1, "name": "C. Kelleher"}], "scope": "gallery"}));
    let info = call(&mut app, "gallery_info", Value::Null);
    assert_eq!(info["house"]["match"]["teams"][1]["name"], "Brentford", "{info}");
    // New entries get the match.
    let image = dir.join("src").join("a").join("frame.png");
    call(&mut app, "add_entry", json!({"image": s(&image), "calibrate": false, "open": true}));
    assert_eq!(app.doc().fixture.as_ref().unwrap().title(), "Fulham vs Brentford");

    // The gallery's template applies to entries without their own.
    call(&mut app, "open_entry", json!({"id": "g1"}));
    call(&mut app, "set_detections", json!({"detections": two_players()}));
    call(&mut app, "assign_player", json!({"id": "p1", "roster_id": "home-cesar-palacios"}));
    call(&mut app, "label_player", json!({"id": "p1"}));
    call(&mut app, "set_house_style", json!({"label_template": "{matchName}"}));
    assert_eq!(label_texts(&app), ["César Palacios"]);
    assert_eq!(call(&mut app, "match_info", Value::Null)["label_template"], "{matchName}");
    call(&mut app, "set_label_template", json!({"template": "#{shirtNumber}"}));
    assert_eq!(label_texts(&app), ["#8"], "the frame's own template wins");
    call(&mut app, "set_label_template", json!({"template": null}));
    assert_eq!(label_texts(&app), ["César Palacios"], "back to the gallery's");
}

const ANALYST: &str = r"Y:\Notebooks\soccerdata\TheAnalyst_data\EPL\2026\theanalyst_59uetp1np8jwtpme47ah0vm6s_match.json";

/// Fulham v Brentford from TheAnalyst on the sample frame from that match (skipped when the files
/// are not on this machine).
#[test]
fn a_real_match_on_a_real_frame() {
    let project = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples/projects/motd1212-ful-bre-3720.fnotes.json");
    if !Path::new(ANALYST).exists() || !project.exists() {
        eprintln!("skipped: needs {ANALYST} and the sample project");
        return;
    }
    let dir = root("real");
    let mut app = new_app(&dir);
    call(&mut app, "open_project", json!({"path": s(&project)}));
    let before = app.doc().clone();
    let count = |doc: &football_notes_core::document::Document, t: &str| doc.detections.iter().filter(|d| d.team.as_deref() == Some(t)).count();
    // Team b is the white shirts (Fulham), team a the dark ones (Brentford).
    let (white, dark) = (count(&before, "b"), count(&before, "a"));

    let v = call(&mut app, "load_match", json!({"path": ANALYST}));
    assert_eq!(v["match"]["title"], "Fulham vs Brentford");
    assert_eq!(v["reassigned"], true);
    let doc = app.doc().clone();
    let doc = &doc;
    assert_eq!(doc.teams.iter().map(|t| (t.id.as_str(), t.name.as_str())).collect::<Vec<_>>(), [("home", "Fulham"), ("away", "Brentford")]);
    assert_eq!(doc.teams[0].kit[0].to_hex(), "#FFFFFF");
    let (home, away) = (count(doc, "home"), count(doc, "away"));
    assert!(home.abs_diff(white) <= 1 && away.abs_diff(dark) <= 1, "white {white} → home {home}, dark {dark} → away {away}");

    let info = call(&mut app, "match_info", Value::Null);
    let fulham = info["match"]["teams"][0]["players"].as_array().unwrap();
    assert!(fulham.len() >= 18, "starters and subs");
    assert_eq!(fulham.iter().filter(|p| p["starter"] == true).count(), 11);
    let leno = &fulham[0];
    assert_eq!(leno["shirt_number"], 1);
    let someone = doc.detections.iter().find(|d| d.team.as_deref() == Some("home")).unwrap().id.clone();
    let outfield = fulham.iter().find(|p| p["starter"] == true && p["position"] != "Goalkeeper").unwrap();
    call(&mut app, "assign_player", json!({"id": someone, "roster_id": outfield["id"]}));
    let v = call(&mut app, "label_player", json!({"id": someone}));
    assert_eq!(v["text"], outfield["label"]);

    // All of it undoes.
    for _ in 0..3 {
        call(&mut app, "undo", Value::Null);
    }
    assert_eq!(app.doc(), &before);
    assert!(!app.unsaved(), "nothing written to the sample");
}

/// A label naming a Google Font: the first render downloads it into the font cache, later ones
/// load it from there. Run with `cargo test -p football-notes-api --test matches -- --ignored`.
#[test]
#[ignore = "needs the network the first time"]
fn google_fonts_by_name() {
    let dir = root("fonts");
    let project = common::project(&dir.join("src"));
    let mut app = new_app(&dir);
    call(&mut app, "open_project", json!({"path": s(&project)}));
    call(&mut app, "add_annotation", json!({"annotation": {"type": "label", "text": "(8) César Palacios", "target": [-30.0, 2.0], "layer": "top", "style": {"font": {"family": "Barlow Condensed", "weight": 700}}}}));
    let v = call(&mut app, "render", json!({"max_width": 0}));
    assert!(v.get("fonts_missing").is_none(), "{v}");
    assert!(app.fonts().has_family("Barlow Condensed"));
    let fonts = call(&mut app, "list_fonts", Value::Null);
    assert!(fonts["downloaded"].as_array().unwrap().iter().any(|f| f == "Barlow Condensed"), "{fonts}");
    // A family Google Fonts doesn't have falls back, and says so.
    call(&mut app, "add_annotation", json!({"annotation": {"type": "label", "text": "x", "target": [-20.0, 2.0], "style": {"font": {"family": "No Such Font Xyz"}}}}));
    let v = call(&mut app, "render", json!({"max_width": 0}));
    assert!(v["fonts_missing"]["No Such Font Xyz"].is_string(), "{v}");
}
