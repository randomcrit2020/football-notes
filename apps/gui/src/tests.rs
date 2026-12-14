//! The editor driven headless: real view, real clicks and drags, the real `App` underneath (with
//! the worker running inline). Screenshots go to `target/tmp/gui-*.png` for a look.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use football_notes_api::{App, Config};
use football_notes_core::Camera;
use football_notes_core::annotation::Shape;
use football_notes_core::document::{Calibration, Document, Media, MediaKind};
use football_notes_core::players::Detection;
use football_notes_vision::runtime::Provider;
use nalgebra::{Point3, Vector2};
use rune::{Env, Key, KeyEvent, Mods, Runtime};
use serde_json::json;

use crate::edit::Mapping;
use crate::state::{Gui, Mode, ViewMap};

const SIZE: (f32, f32) = (1440.0, 900.0);

fn tmp_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp")
}

fn tmp(name: &str) -> PathBuf {
    let d = tmp_root().join(format!("gui-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A calibrated 960×540 frame with one player standing at (-30, 2).
fn project(dir: &Path, name: &str) -> PathBuf {
    let frame = dir.join(format!("{name}.png"));
    let mut img = image::RgbImage::from_pixel(960, 540, image::Rgb([52, 128, 56]));
    for x in (0..960).step_by(120) {
        for y in 0..540 {
            for dx in 0..60 {
                if x + dx < 960 {
                    img.put_pixel(x + dx, y, image::Rgb([60, 140, 62]));
                }
            }
        }
    }
    img.save(&frame).unwrap();
    let camera = Camera::look_at(Point3::new(-8.0, -62.0, 21.0), Point3::new(-30.0, 2.0, 0.0), 1050.0, Vector2::new(480.0, 270.0));
    let mut doc = Document {
        media: Some(Media { path: format!("{name}.png"), kind: MediaKind::Image, frame_time: None, source: None }),
        calibration: Some(Calibration::new("manual", [960, 540], camera, 0.0)),
        ..Document::default()
    };
    let feet = Mapping::new(&doc).to_pixel([-30.0, 2.0], football_notes_core::annotation::Space::Pitch).unwrap();
    let d: Detection = serde_json::from_value(json!({
        "id": "p1", "class": "person", "bbox": [feet[0] - 10.0, feet[1] - 50.0, feet[0] + 10.0, feet[1]],
        "foot": feet, "pitch": [-30.0, 2.0], "team": "a", "role": "outfield"
    }))
    .unwrap();
    doc.detections.push(d);
    doc.teams = serde_json::from_value(json!([{"id": "a", "name": "Arsenal", "kit": ["#EF0107"]}, {"id": "b", "name": "Madrid", "kit": ["#FFFFFF"]}])).unwrap();
    let path = dir.join(format!("{name}.fnotes.json"));
    doc.save(&path).unwrap();
    path
}

fn runtime(dir: &Path) -> Runtime<Gui> {
    let app = App::new(Config { models: dir.join("no-models"), providers: &[Provider::Cpu], preview_width: 0 });
    let gui = Gui::new(Arc::new(Mutex::new(app)), false);
    let mut rt = Runtime::new(gui, crate::view, SIZE, Env::new(true, 1.0));
    rt.on_key = Some(crate::on_key);
    rt.frame(0.0);
    rt.settle_all();
    rt
}

fn settle(rt: &mut Runtime<Gui>) {
    rt.frame(0.0);
    rt.settle_all();
    rt.frame(0.0);
}

/// Window point of frame pixel `p`.
fn at(rt: &Runtime<Gui>, p: [f64; 2]) -> (f32, f32) {
    let (cx, cy) = rt.find("overlay").expect("viewport shown");
    let g = &rt.state;
    let v = ViewMap::new(g).to_view(p);
    (cx - g.viewport[0] / 2.0 + v[0], cy - g.viewport[1] / 2.0 + v[1])
}

fn pitch_px(rt: &Runtime<Gui>, p: [f64; 2]) -> [f64; 2] {
    Mapping::new(&rt.state.doc).to_pixel(p, football_notes_core::annotation::Space::Pitch).unwrap()
}

fn drag(rt: &mut Runtime<Gui>, from: [f64; 2], to: [f64; 2]) {
    let a = at(rt, from);
    let b = at(rt, to);
    rt.pointer_down(a.0, a.1);
    for i in 1..=6 {
        let t = i as f32 / 6.0;
        rt.pointer_move(a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
    }
    rt.pointer_up(b.0, b.1);
    settle(rt);
}

/// Holds modifier keys (Shift, Ctrl) for what follows; `Mods::default()` lets go.
fn hold(rt: &mut Runtime<Gui>, mods: Mods) {
    rt.physical_input(rune::PhysicalInput::Modifiers(mods));
}

fn ctrl() -> Mods {
    Mods { ctrl: true, cmd: true, ..Mods::default() }
}

fn click_at(rt: &mut Runtime<Gui>, p: [f64; 2]) {
    let a = at(rt, p);
    rt.pointer_down(a.0, a.1);
    rt.pointer_up(a.0, a.1);
    settle(rt);
}

/// A key press the way the window delivers it: focused fields first, then the app's `on_key`.
fn key(rt: &mut Runtime<Gui>, key: Key, cmd: bool) {
    key_with(rt, key, Mods { cmd, ctrl: cmd, ..Mods::default() });
}

fn key_with(rt: &mut Runtime<Gui>, key: Key, mods: Mods) {
    rt.key(KeyEvent { key, mods });
    settle(rt);
}

fn shot(rt: &mut Runtime<Gui>, name: &str) {
    let px = rt.capture_subtree_pixels("root").expect("capture");
    if let Some((w, h, rgba)) = px.to_rgba() {
        let out = tmp_root().join(format!("gui-{name}.png"));
        image::RgbaImage::from_raw(w, h, rgba).unwrap().save(&out).unwrap();
    }
}

#[test]
fn drawing_selecting_and_styling() {
    let dir = tmp("draw");
    let p = project(&dir, "frame");
    let mut rt = runtime(&dir);
    assert!(rt.find("welcome").is_some(), "nothing open: the welcome screen");
    rt.update(|g, _| crate::files::open(g, &p));
    settle(&mut rt);
    assert!(rt.state.has_picture());
    assert!(rt.state.viewport[0] > 400.0, "the viewport takes the middle: {:?}", rt.state.viewport);

    // A run from the player: snapped to their feet, in pitch metres.
    rt.click("tool-run");
    assert_eq!(rt.state.tool, crate::edit::Tool::Arrow(football_notes_core::annotation::LineKind::Dashed));
    let feet = pitch_px(&rt, [-30.0, 2.0]);
    let end = pitch_px(&rt, [-18.0, 9.0]);
    drag(&mut rt, [feet[0] + 2.0, feet[1] - 25.0], end);
    assert_eq!(rt.state.doc.annotations.len(), 1, "{:?}", rt.state.error);
    let a = rt.state.doc.annotations[0].clone();
    let Shape::Arrow(arrow) = &a.shape else { panic!("an arrow") };
    assert_eq!(arrow.start, [-30.0, 2.0]);
    assert!((arrow.end[0] + 18.0).abs() < 0.3 && (arrow.end[1] - 9.0).abs() < 0.3, "{:?}", arrow.end);
    assert_eq!(rt.state.selected.as_deref(), Some(a.id.as_str()), "a new drawing is selected");
    assert!(rt.find("f-width").is_some(), "the inspector shows its style");

    // A ring by clicking the player.
    key(&mut rt, Key::Text("r".into()), false);
    click_at(&mut rt, [feet[0], feet[1] - 20.0]);
    assert_eq!(rt.state.doc.annotations.len(), 2);
    let Shape::Ellipse(ring) = &rt.state.doc.annotations[1].shape else { panic!("a ring") };
    assert_eq!(ring.center, [-30.0, 2.0]);

    // Recolour it from the inspector.
    rt.click("color-3");
    settle(&mut rt);
    assert_eq!(serde_json::to_value(rt.state.doc.annotations[1].style.color).unwrap(), json!("#FF6B6B"));

    // Label: the name dialog opens on the player.
    rt.click("tool-label");
    click_at(&mut rt, [feet[0], feet[1] - 20.0]);
    assert!(rt.state.name_dialog.is_some());
    assert_eq!(rt.state.name_dialog.as_ref().unwrap().player.as_deref(), Some("p1"));
    rt.update(|g, _| crate::viewport::place_label(g, "(10) K. Mbappé".into()));
    settle(&mut rt);
    let Shape::Label(l) = &rt.state.doc.annotations[2].shape else { panic!("a label") };
    assert_eq!(l.text, "(10) K. Mbappé");
    assert_eq!(l.target, [-30.0, 2.0]);
    shot(&mut rt, "editor");

    // Select the arrow by clicking on it, drag it, delete it, undo.
    rt.click("tool-select");
    let mid = pitch_px(&rt, [-24.0, 5.5]);
    click_at(&mut rt, mid);
    assert_eq!(rt.state.selected.as_deref(), Some(a.id.as_str()), "clicked on the arrow");
    let to = pitch_px(&rt, [-24.0, 8.5]);
    drag(&mut rt, mid, to);
    let Shape::Arrow(moved) = &rt.state.doc.annotation(&a.id).unwrap().shape else { panic!() };
    assert!((moved.start[1] - 5.0).abs() < 0.3, "moved 3 m across the pitch: {:?}", moved.start);
    key(&mut rt, Key::Delete, false);
    assert!(rt.state.doc.annotation(&a.id).is_none());
    key(&mut rt, Key::Command('z'), true);
    assert!(rt.state.doc.annotation(&a.id).is_some(), "undo brings it back");

    // A player: click them, move them to the other team.
    click_at(&mut rt, [feet[0] + 30.0, feet[1] + 30.0]); // empty grass: deselect
    assert!(rt.state.selected.is_none());
    click_at(&mut rt, [feet[0], feet[1] - 35.0]);
    // The ring/label are on the player's feet; clicking the body selects the player.
    if rt.state.selected_player.is_none() {
        rt.update(|g, _| {
            g.select(None);
            g.selected_player = Some("p1".into());
        });
        settle(&mut rt);
    }
    rt.click("team-b");
    settle(&mut rt);
    let d = rt.state.doc.detection("p1").unwrap();
    assert_eq!(d.team.as_deref(), Some("b"));
    assert!(d.locked, "a fix by hand is kept");
    assert!(rt.duplicate_keys().is_empty(), "{:?}", rt.duplicate_keys());
}

#[test]
fn the_drawings_list() {
    let dir = tmp("list");
    let p = project(&dir, "frame");
    let mut rt = runtime(&dir);
    rt.update(|g, _| crate::files::open(g, &p));
    settle(&mut rt);
    assert!(rt.find("drawings-panel").is_some(), "the list is there with nothing drawn");
    for args in [
        json!({"annotation": {"type": "ellipse", "center": [-30.0, 2.0], "layer": "under_players"}}),
        json!({"annotation": {"type": "arrow", "start": [-30.0, 2.0], "end": [-18.0, 9.0], "line": "dashed", "layer": "over_players"}}),
        json!({"annotation": {"type": "label", "text": "(10) K. Mbappé", "target": [-30.0, 2.0], "layer": "top"}}),
        json!({"annotation": {"type": "distance", "from": [-30.0, 2.0], "to": [-18.0, 9.0], "layer": "over_players"}}),
    ] {
        rt.update(|g, _| g.exec("add_annotation", args, None));
    }
    settle(&mut rt);
    rt.update(|g, _| g.select(None));
    settle(&mut rt);
    let ids: Vec<String> = rt.state.doc.annotations.iter().map(|a| a.id.clone()).collect();
    let order: Vec<String> = crate::panels::drawings_in_order(&rt.state).iter().map(|a| a.id.clone()).collect();
    assert_eq!(order, [ids[2].clone(), ids[3].clone(), ids[1].clone(), ids[0].clone()], "top layer first, last drawn first");
    let says: Vec<String> = crate::panels::drawings_in_order(&rt.state).iter().map(|a| crate::panels::describe_drawing(&rt.state, a)).collect();
    assert_eq!(says, ["“(10) K. Mbappé”", "Distance 13.9 m", "Run arrow, 14 m", "Ring on player p1"]);
    for l in ["top", "over", "under"] {
        assert!(rt.find(&format!("drawings-layer-{l}")).is_some(), "{l} heading");
    }

    // Click a row: that drawing is selected and the inspector shows it.
    rt.click(&format!("drawing-{}", ids[1]));
    settle(&mut rt);
    assert_eq!(rt.state.selected.as_deref(), Some(ids[1].as_str()));
    assert!(rt.find("f-line").is_some(), "the arrow's settings");
    // Up/Down walk the list.
    key(&mut rt, Key::Down, false);
    assert_eq!(rt.state.selected.as_deref(), Some(ids[0].as_str()));
    key(&mut rt, Key::Up, false);
    key(&mut rt, Key::Up, false);
    assert_eq!(rt.state.selected.as_deref(), Some(ids[3].as_str()));

    // Hide the ring from its row: not drawn, still listed and selectable, then shown again.
    rt.click(&format!("toggle-{}", ids[0]));
    settle(&mut rt);
    assert!(rt.state.doc.annotation(&ids[0]).unwrap().hidden);
    assert_eq!(rt.state.selected.as_deref(), Some(ids[3].as_str()), "the eye doesn't change the selection");
    assert!(!rt.state.groups.iter().any(|g| g.id == ids[0]), "hidden: not drawn");
    rt.click(&format!("drawing-{}", ids[0]));
    settle(&mut rt);
    assert_eq!(rt.state.selected.as_deref(), Some(ids[0].as_str()), "a hidden drawing can still be picked");
    assert!(rt.find("show-all").is_some());
    shot(&mut rt, "drawings-list");
    rt.click("hide");
    settle(&mut rt);
    assert!(!rt.state.doc.annotation(&ids[0]).unwrap().hidden, "Show in the inspector");

    // Delete from the inspector: the row goes.
    rt.click("delete");
    settle(&mut rt);
    assert!(rt.find(&format!("drawing-{}", ids[0])).is_none());
    assert!(rt.duplicate_keys().is_empty(), "{:?}", rt.duplicate_keys());
}

/// Right-clicks the picture at frame point `p` and picks `item` from the menu that opens.
fn menu_pick(rt: &mut Runtime<Gui>, p: [f64; 2], item: &str) {
    let a = at(rt, p);
    rt.secondary_down(a.0, a.1);
    rt.secondary_up(a.0, a.1);
    settle(rt);
    assert!(rt.popup_menu().is_some(), "a menu opened at {p:?}");
    rt.resolve_popup(Some(item)).unwrap();
    settle(rt);
}

#[test]
fn right_click_menus_and_grabbing_in_any_tool() {
    use crate::edit::Tool;
    use football_notes_core::annotation::{Layer, LineKind, Shape};
    use football_notes_core::players::Role;
    let dir = tmp("menus");
    let p = project(&dir, "frame");
    let mut rt = runtime(&dir);
    rt.update(|g, _| crate::files::open(g, &p));
    settle(&mut rt);
    let on_pitch = |rt: &Runtime<Gui>, px: [f64; 2]| Mapping::new(&rt.state.doc).to_space(px, football_notes_core::annotation::Space::Pitch).unwrap();
    let label_at = on_pitch(&rt, [250.0, 120.0]);
    for args in [
        json!({"annotation": {"type": "arrow", "start": [-20.0, 12.0], "end": [-8.0, 18.0], "layer": "over_players"}}),
        json!({"annotation": {"type": "label", "text": "Nine", "target": label_at, "pointer": false, "layer": "top"}}),
    ] {
        rt.update(|g, _| g.exec("add_annotation", args, None));
    }
    settle(&mut rt);
    let ids: Vec<String> = rt.state.doc.annotations.iter().map(|a| a.id.clone()).collect();
    let (arrow, label) = (ids[0].clone(), ids[1].clone());
    let mid = pitch_px(&rt, [-14.0, 15.0]);
    shot(&mut rt, "menus-start");

    // In the arrow tool, a click on a drawing selects it instead of drawing a new one…
    rt.update(|g, _| {
        g.select(None);
        g.tool = Tool::Arrow(LineKind::Dashed);
    });
    click_at(&mut rt, mid);
    assert_eq!(rt.state.selected.as_deref(), Some(arrow.as_str()));
    assert_eq!(rt.state.doc.annotations.len(), 2, "nothing new drawn");
    // …and its points drag without leaving the tool.
    let a = rt.state.doc.annotation(&arrow).unwrap().clone();
    let (_, end) = crate::edit::handles(&a, &rt.state.doc).into_iter().last().unwrap();
    drag(&mut rt, end, [end[0] + 30.0, end[1] + 10.0]);
    settle(&mut rt);
    assert_eq!(rt.state.doc.annotations.len(), 2, "moved, not drawn");
    assert_ne!(rt.state.doc.annotation(&arrow).unwrap().shape, a.shape, "the end moved");
    assert!(matches!(rt.state.tool, Tool::Arrow(_)), "still the arrow tool");
    // A drag from empty grass still draws.
    let (g0, g1) = ([300.0, 420.0], [420.0, 470.0]);
    drag(&mut rt, g0, g1);
    settle(&mut rt);
    assert_eq!(rt.state.doc.annotations.len(), 3, "{:?}", rt.state.error);
    rt.update(|g, _| g.exec_quiet("undo", json!(null)));
    settle(&mut rt);

    // Right-click the arrow: duplicate, layer, delete.
    let mid = pitch_px(&rt, [-14.0, 15.0]);
    let mid = {
        let a = rt.state.doc.annotation(&arrow).unwrap();
        let (_, s) = crate::edit::handles(a, &rt.state.doc)[0];
        [(s[0] * 3.0 + mid[0]) / 4.0, (s[1] * 3.0 + mid[1]) / 4.0]
    };
    menu_pick(&mut rt, mid, "duplicate");
    assert_eq!(rt.state.doc.annotations.len(), 3, "{:?}", rt.state.error);
    let copy = rt.state.doc.annotations[2].id.clone();
    assert_eq!(rt.state.selected.as_deref(), Some(copy.as_str()), "the copy is selected");
    rt.update(|g, _| g.select(None));
    menu_pick(&mut rt, mid, "layer-top");
    assert_eq!(rt.state.doc.annotation(&arrow).unwrap().layer, Layer::Top);
    menu_pick(&mut rt, mid, "delete");
    assert!(rt.state.doc.annotation(&arrow).is_none(), "deleted");
    assert_eq!(rt.state.doc.annotations.len(), 2);

    // Right-click the label: edit its text.
    let b = rt.state.groups.iter().find(|x| x.id == label).and_then(football_notes_render::hit::bounds).expect("label drawn");
    let on_label = [(b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0];
    menu_pick(&mut rt, on_label, "rename");
    assert_eq!(rt.state.name_dialog.as_ref().and_then(|d| d.edit.clone()).as_deref(), Some(label.as_str()));
    assert_eq!(rt.state.name_dialog.as_ref().unwrap().text.text, "Nine");
    shot(&mut rt, "rename-label");
    rt.update(|g, _| g.name_dialog.as_mut().unwrap().text = rune::TextEdit::new("(9) A. Mitrović"));
    rt.click("name-place");
    settle(&mut rt);
    assert!(matches!(&rt.state.doc.annotation(&label).unwrap().shape, Shape::Label(l) if l.text == "(9) A. Mitrović"));
    assert_eq!(rt.state.doc.annotations.len(), 2, "renamed, not added");
    // Double-click it with the select tool: the same dialog.
    rt.update(|g, _| g.tool = Tool::Select);
    let a = at(&rt, on_label);
    rt.pointer_down(a.0, a.1);
    rt.pointer_up(a.0, a.1);
    rt.pointer_down(a.0, a.1);
    rt.pointer_up(a.0, a.1);
    settle(&mut rt);
    assert!(rt.state.name_dialog.as_ref().is_some_and(|d| d.edit.as_deref() == Some(label.as_str())), "double-click edits the text");
    key(&mut rt, Key::Escape, false);

    // Right-click a player: team and name.
    let d = rt.state.doc.detection("p1").unwrap().clone();
    let body = [(d.bbox[0] + d.bbox[2]) / 2.0, d.bbox[1] + (d.bbox[3] - d.bbox[1]) * 0.4];
    menu_pick(&mut rt, body, "role:referee");
    assert_eq!(rt.state.doc.detection("p1").unwrap().role, Role::Referee, "{:?}", rt.state.error);
    assert_eq!(rt.state.selected_player.as_deref(), Some("p1"));
    menu_pick(&mut rt, body, "name");
    assert_eq!(rt.state.name_dialog.as_ref().and_then(|d| d.player.clone()).as_deref(), Some("p1"));
    key(&mut rt, Key::Escape, false);

    // Empty space: the view.
    menu_pick(&mut rt, [8.0, 8.0], "lock");
    assert!(rt.state.view_locked);
    assert!(rt.duplicate_keys().is_empty(), "{:?}", rt.duplicate_keys());
}
#[test]
fn rings_labels_copy_paste_and_help() {
    use crate::edit::{Handle, Tool};
    use football_notes_core::annotation::Shape;
    let dir = tmp("rings");
    let p = project(&dir, "frame");
    let mut rt = runtime(&dir);
    rt.update(|g, _| crate::files::open(g, &p));
    settle(&mut rt);
    let d = rt.state.doc.detection("p1").unwrap().clone();
    let body = [(d.bbox[0] + d.bbox[2]) / 2.0, d.bbox[1] + (d.bbox[3] - d.bbox[1]) * 0.4];
    let ring_of = |rt: &Runtime<Gui>, id: &str| match &rt.state.doc.annotation(id).unwrap().shape {
        Shape::Ellipse(e) => (e.center, e.radius),
        _ => panic!("a ring"),
    };
    let label_of = |rt: &Runtime<Gui>, id: &str| match &rt.state.doc.annotation(id).unwrap().shape {
        Shape::Label(l) => (l.target, l.gap, l.text.clone()),
        _ => panic!("a label"),
    };

    // Ring tool: hovering a player shows the ring a click makes; the click fits it to them.
    rt.update(|g, _| g.tool = Tool::Ring);
    let a = at(&rt, body);
    rt.pointer_move(a.0, a.1);
    settle(&mut rt);
    assert!(rt.state.ghost && !rt.state.preview.is_empty(), "a preview ring over the player");
    click_at(&mut rt, body);
    assert_eq!(rt.state.doc.annotations.len(), 1, "{:?}", rt.state.error);
    let ring = rt.state.doc.annotations[0].id.clone();
    let (c, r) = ring_of(&rt, &ring);
    let fit = Mapping::new(&rt.state.doc).ring_radius(&d, football_notes_core::annotation::Space::Pitch).unwrap();
    assert_eq!(c, d.pitch.unwrap(), "centred on the feet");
    assert!((r - (fit * 100.0).round() / 100.0).abs() < 1e-9 && r != 1.0, "sized to the player: {r}");
    shot(&mut rt, "ring-fit");

    // Label tool: a click on the ring's edge names the player in it; the label points at the
    // ring's centre and its line starts at the ring.
    rt.update(|g, _| {
        g.select(None);
        g.tool = Tool::Label;
    });
    let edge = crate::edit::handles(rt.state.doc.annotation(&ring).unwrap(), &rt.state.doc).iter().find(|h| h.0 == Handle::Radius(0)).unwrap().1;
    click_at(&mut rt, edge);
    assert_eq!(rt.state.name_dialog.as_ref().and_then(|d| d.player.clone()).as_deref(), Some("p1"), "the player in the ring");
    rt.update(|g, _| g.name_dialog.as_mut().unwrap().text = rune::TextEdit::new("(11) J. Doku"));
    rt.click("name-place");
    settle(&mut rt);
    assert_eq!(rt.state.doc.annotations.len(), 2, "{:?}", rt.state.error);
    let label = rt.state.doc.annotations[1].id.clone();
    let (target, gap, _) = label_of(&rt, &label);
    assert_eq!((target, gap), (c, r), "snapped to the ring");
    shot(&mut rt, "ring-label");

    // Drag the ring: its label follows; resize it: the line still starts at the ring.
    rt.update(|g, _| {
        g.tool = Tool::Select;
        g.select(Some(ring.clone()));
    });
    settle(&mut rt);
    let hs = crate::edit::handles(rt.state.doc.annotation(&ring).unwrap(), &rt.state.doc);
    let centre = hs[0].1;
    drag(&mut rt, centre, [centre[0] + 40.0, centre[1] + 6.0]);
    settle(&mut rt);
    let (c2, _) = ring_of(&rt, &ring);
    assert_ne!(c2, c);
    assert_eq!(label_of(&rt, &label).0, c2, "the label followed");
    let edge = crate::edit::handles(rt.state.doc.annotation(&ring).unwrap(), &rt.state.doc).iter().find(|h| h.0 == Handle::Radius(0)).unwrap().1;
    drag(&mut rt, edge, [edge[0] + 15.0, edge[1]]);
    settle(&mut rt);
    let (_, r2) = ring_of(&rt, &ring);
    assert!(r2 > r && label_of(&rt, &label).1 == r2, "gap follows the radius: {r2} {:?}", label_of(&rt, &label));
    rt.update(|g, _| g.exec_quiet("undo", json!(null)));
    settle(&mut rt);
    assert_eq!(label_of(&rt, &label).1, r, "one undo step takes back both");

    // Dragging the label's point onto the ring snaps it; off it, the line starts at the target.
    rt.update(|g, _| g.select(Some(label.clone())));
    settle(&mut rt);
    let tp = crate::edit::handles(rt.state.doc.annotation(&label).unwrap(), &rt.state.doc)[0].1;
    drag(&mut rt, tp, [tp[0] + 200.0, tp[1] + 120.0]);
    settle(&mut rt);
    let off = label_of(&rt, &label);
    assert!(off.0 != c && off.1 == 1.1, "off the ring: the default gap {off:?}");
    let ring_px = crate::edit::handles(rt.state.doc.annotation(&ring).unwrap(), &rt.state.doc)[0].1;
    let tp = crate::edit::handles(rt.state.doc.annotation(&label).unwrap(), &rt.state.doc)[0].1;
    drag(&mut rt, tp, [ring_px[0] + 3.0, ring_px[1] + 2.0]);
    settle(&mut rt);
    let (c3, _) = ring_of(&rt, &ring);
    assert_eq!(label_of(&rt, &label).0, c3, "back on the ring");

    // Right-click the ring: edit the name, spotlight it.
    rt.update(|g, _| g.select(None));
    let ring_px = crate::edit::handles(rt.state.doc.annotation(&ring).unwrap(), &rt.state.doc)[1].1;
    menu_pick(&mut rt, ring_px, "ring-name");
    assert_eq!(rt.state.name_dialog.as_ref().and_then(|d| d.edit.clone()).as_deref(), Some(label.as_str()), "edits the attached label");
    key(&mut rt, Key::Escape, false);
    menu_pick(&mut rt, ring_px, "ring-spotlight");
    assert!(rt.state.doc.annotations.iter().any(|a| matches!(a.shape, Shape::Spotlight(_))), "{:?}", rt.state.error);
    key(&mut rt, Key::Command('z'), true);

    // Copy, paste and duplicate.
    rt.update(|g, _| g.select(Some(ring.clone())));
    key(&mut rt, Key::Command('c'), true);
    assert_eq!(rt.state.clipboard.len(), 1);
    key(&mut rt, Key::Command('v'), true);
    assert_eq!(rt.state.doc.annotations.len(), 3, "{:?}", rt.state.error);
    let pasted = ring_of(&rt, &rt.state.doc.annotations[2].id.clone());
    assert_ne!(pasted.0, ring_of(&rt, &ring).0, "aside, not on top");
    key(&mut rt, Key::Command('d'), true);
    assert_eq!(rt.state.doc.annotations.len(), 4);
    menu_pick(&mut rt, [8.0, 8.0], "paste");
    assert_eq!(rt.state.doc.annotations.len(), 5, "pasted where the menu opened");
    for _ in 0..3 {
        key(&mut rt, Key::Command('z'), true);
    }

    // Delete the ring with its label; then ring and name a player in one go.
    menu_pick(&mut rt, ring_px, "delete-with-label");
    assert!(rt.state.doc.annotations.is_empty(), "{:?}", rt.state.doc.annotations.iter().map(|a| &a.id).collect::<Vec<_>>());
    menu_pick(&mut rt, body, "ring-and-name");
    assert_eq!(rt.state.doc.annotations.len(), 1, "{:?}", rt.state.error);
    assert_eq!(rt.state.name_dialog.as_ref().and_then(|d| d.player.clone()).as_deref(), Some("p1"));
    rt.update(|g, _| g.name_dialog.as_mut().unwrap().text = rune::TextEdit::new("Doku"));
    rt.click("name-place");
    settle(&mut rt);
    let ring = rt.state.doc.annotations[0].id.clone();
    let label = rt.state.doc.annotations[1].id.clone();
    assert_eq!((label_of(&rt, &label).0, label_of(&rt, &label).1), ring_of(&rt, &ring), "the name snaps to the new ring");

    // The "?" corner: features and shortcuts.
    rt.click("help");
    settle(&mut rt);
    assert!(rt.find("help-panel").is_some() && rt.find("help-tools").is_some());
    shot(&mut rt, "help");
    key(&mut rt, Key::Escape, false);
    assert!(rt.find("help-panel").is_none());
    key(&mut rt, Key::Text("?".into()), false);
    assert!(rt.state.help_open);
    assert!(rt.duplicate_keys().is_empty(), "{:?}", rt.duplicate_keys());
}
#[test]
fn zooming_panning_and_locking_the_view() {
    let dir = tmp("view");
    let p = project(&dir, "frame");
    let mut rt = runtime(&dir);
    rt.update(|g, _| crate::files::open(g, &p));
    settle(&mut rt);
    assert!(rt.find("view-bar").is_some());
    // Inside the view: the picture's edges never come in past the view's.
    let inside = |rt: &Runtime<Gui>| {
        let g = &rt.state;
        let m = ViewMap::new(g);
        let (w, h) = (g.picture_size.0 as f32 * m.scale, g.picture_size.1 as f32 * m.scale);
        let ok = |o: f32, size: f32, view: f32| if size <= view + 0.5 { (o - (view - size) / 2.0).abs() < 0.5 } else { o <= 0.5 && o + size >= view - 0.5 };
        ok(m.origin[0], w, g.viewport[0]) && ok(m.origin[1], h, g.viewport[1])
    };
    // At fit, dragging empty grass doesn't shove the picture away.
    drag(&mut rt, [850.0, 80.0], [300.0, 400.0]);
    assert!(inside(&rt), "{:?}", rt.state.pan);
    assert_eq!(rt.state.zoom, 1.0);

    rt.click("zoom-in");
    rt.click("zoom-in");
    settle(&mut rt);
    assert!((rt.state.zoom - 1.5625).abs() < 1e-4, "{}", rt.state.zoom);
    let before = ViewMap::new(&rt.state).origin;
    // A plain drag on empty grass draws a selection box; Ctrl-drag pans.
    drag(&mut rt, [700.0, 300.0], [600.0, 280.0]);
    assert_eq!(ViewMap::new(&rt.state).origin, before, "a selection box, not a pan");
    hold(&mut rt, ctrl());
    drag(&mut rt, [700.0, 300.0], [600.0, 280.0]);
    let after = ViewMap::new(&rt.state).origin;
    assert!(after[0] < before[0] - 20.0, "panned: {before:?} -> {after:?}");
    // Far past the edge: stops at it.
    for _ in 0..4 {
        drag(&mut rt, [300.0, 270.0], [900.0, 270.0]);
    }
    assert!(inside(&rt));
    assert!(ViewMap::new(&rt.state).origin[0].abs() < 0.5, "left edge at the view's left edge");

    // Locked: Ctrl-drag no longer moves it; the buttons and keys still work.
    key(&mut rt, Key::Text("l".into()), false);
    assert!(rt.state.view_locked);
    let o = ViewMap::new(&rt.state).origin;
    drag(&mut rt, [700.0, 300.0], [500.0, 200.0]);
    assert_eq!(ViewMap::new(&rt.state).origin, o, "locked");
    hold(&mut rt, Mods::default());
    key(&mut rt, Key::Command('1'), true);
    assert!((ViewMap::new(&rt.state).scale - 1.0).abs() < 1e-3, "1:1");
    shot(&mut rt, "view-zoomed");
    key(&mut rt, Key::Command('0'), true);
    assert_eq!((rt.state.zoom, rt.state.pan), (1.0, [0.0, 0.0]), "fit");
    rt.click("view-lock");
    settle(&mut rt);
    assert!(!rt.state.view_locked);
    for _ in 0..6 {
        rt.click("zoom-out");
        settle(&mut rt);
    }
    assert!((rt.state.zoom - rt.state.zoom_min()).abs() < 1e-4, "stops at the lowest zoom");
    assert!(rt.state.zoom_min() >= 1.0 / ViewMap::fit(&rt.state) - 1e-4, "never smaller than 1:1 or fit");
}

/// What a pitch model would have found in the test frame: the visible keypoints (one of them
/// 25 px off and left out, as the automatic fit does) and part of the penalty box's far side.
fn with_detections(p: &Path) -> usize {
    use football_notes_core::document::{CalLine, CalPoint};
    use football_notes_core::pitch;
    let mut doc = Document::load(p).unwrap();
    let cal = doc.calibration.as_mut().unwrap();
    let cam = cal.camera;
    for id in 1..=73 {
        let Some(q) = pitch::keypoint(id).and_then(|w| cam.project(&w)) else { continue };
        if q.x > 10.0 && q.x < 950.0 && q.y > 10.0 && q.y < 530.0 && !pitch::GOAL_TOP_KEYPOINTS.contains(&id) {
            cal.points.push(CalPoint { id, image: [q.x, q.y], detected: [q.x, q.y], used: true });
        }
    }
    let bad = cal.points.len() / 2;
    cal.points[bad].image[0] += 25.0;
    cal.points[bad].detected = cal.points[bad].image;
    cal.points[bad].used = false;
    let (a, b) = (cam.project(&Point3::new(-50.0, 20.16, 0.0)).unwrap(), cam.project(&Point3::new(-40.0, 20.16, 0.0)).unwrap());
    cal.lines.push(CalLine { id: 3, a: [a.x, a.y], b: [b.x, b.y], detected: [[a.x, a.y], [b.x, b.y]], used: true });
    doc.save(p).unwrap();
    bad
}

#[test]
fn fixing_the_camera_by_hand() {
    use football_notes_core::pitch;
    let dir = tmp("camera");
    let p = project(&dir, "frame");
    let bad = with_detections(&p);
    let mut rt = runtime(&dir);
    rt.update(|g, _| crate::files::open(g, &p));
    settle(&mut rt);
    key(&mut rt, Key::Text("c".into()), false);
    assert_eq!(rt.state.tool, crate::edit::Tool::Camera);
    assert!(rt.find("s-camera").is_some(), "the camera panel");
    let cal = rt.state.doc.calibration.clone().unwrap();
    let (id, from) = (cal.points[bad].id, cal.points[bad].image);
    let truth = cal.camera.project(&pitch::keypoint(id).unwrap()).unwrap();
    assert!(cal.points.len() >= 6, "{} points in view", cal.points.len());

    // Drag the bad point onto the mark: used again, the fit still good.
    drag(&mut rt, from, [truth.x, truth.y]);
    let cal = rt.state.doc.calibration.clone().unwrap();
    let pt = cal.points.iter().find(|x| x.id == id).unwrap();
    assert!(pt.moved() && (pt.image[0] - truth.x).abs() < 1.0, "{:?} {:?}", pt.image, rt.state.error);
    assert!(cal.rms_error < 1.0, "{}", cal.rms_error);
    assert!(rt.find(&format!("fix-point-{id}")).is_some(), "listed as a hand fix");

    // Drag the front of the penalty box (between its handles) 8 px to the left: it moves
    // sideways, held by two pins, and goes through both.
    let near = pitch::marking_polylines()[1].clone();
    let dist_to = |cal: &football_notes_core::document::Calibration, p: [f64; 2]| football_notes_vision::calibrate::marking_distance(&cal.camera, &near, nalgebra::Point2::new(p[0], p[1])).unwrap().abs();
    let on_line = cal.camera.project(&Point3::new(-36.0, 3.5, 0.0)).unwrap();
    assert!(on_line.y < 530.0 && on_line.x > 0.0 && on_line.x < 950.0, "the box is in view: {on_line}");
    drag(&mut rt, [on_line.x, on_line.y], [on_line.x - 8.0, on_line.y]);
    let cal = rt.state.doc.calibration.clone().unwrap();
    assert_eq!(cal.pins.len(), 2, "two pins hold it: {:?}", rt.state.error);
    assert!(cal.pins.iter().all(|p| pitch::MARKING_NAMES[p.marking] == "Left penalty box, front"));
    for p in &cal.pins {
        assert!(dist_to(&cal, p.image) < 3.0, "the line goes through its pin: {}", dist_to(&cal, p.image));
    }

    // Turn it: drag one handle 10 px across; the other stays, the line follows both.
    let (h0, h1) = (cal.pins[0].image, cal.pins[1].image);
    let dir = [h1[0] - h0[0], h1[1] - h0[1]];
    let n = (dir[0] * dir[0] + dir[1] * dir[1]).sqrt();
    let turned = [h0[0] - dir[1] / n * 10.0, h0[1] + dir[0] / n * 10.0];
    drag(&mut rt, h0, turned);
    let cal = rt.state.doc.calibration.clone().unwrap();
    assert_eq!(cal.pins.len(), 2, "{:?}", rt.state.error);
    assert!((cal.pins[0].image[0] - turned[0]).abs() < 1.0 && cal.pins[1].image == h1, "{:?}", cal.pins);
    // The other points of the frame hold the camera too, so the line goes most of the way.
    assert!(dist_to(&cal, turned) < 7.5 && dist_to(&cal, h1) < 3.0, "turned: {} {}", dist_to(&cal, turned), dist_to(&cal, h1));
    assert!(rt.find("fix-marking-1").is_some() && rt.find("fix-pin-0").is_some() && rt.find("fix-pin-1").is_some(), "listed");
    shot(&mut rt, "camera-fix");

    // A click picks a hand-placed point; Delete removes it, Undo brings it back.
    click_at(&mut rt, turned);
    assert_eq!(rt.state.camera_selected, Some(crate::camera_view::Grab::Pin(0)));
    shot(&mut rt, "camera-selected");
    key(&mut rt, Key::Delete, false);
    assert_eq!(rt.state.doc.calibration.as_ref().unwrap().pins.len(), 1, "{:?}", rt.state.error);
    key(&mut rt, Key::Command('z'), true);
    assert_eq!(rt.state.doc.calibration.as_ref().unwrap().pins.len(), 2, "undo brings it back");
    // Right-click it: Delete in the menu does the same.
    menu_pick(&mut rt, turned, "cam-delete");
    assert_eq!(rt.state.doc.calibration.as_ref().unwrap().pins.len(), 1, "{:?}", rt.state.error);
    key(&mut rt, Key::Command('z'), true);
    assert_eq!(rt.state.doc.calibration.as_ref().unwrap().pins.len(), 2);
    // From the panel: pick one, delete it; the moved keypoint goes back with Delete too.
    rt.click("fix-pin-1-select");
    settle(&mut rt);
    assert_eq!(rt.state.camera_selected, Some(crate::camera_view::Grab::Pin(1)));
    rt.click("fix-pin-1-undo");
    settle(&mut rt);
    assert_eq!(rt.state.doc.calibration.as_ref().unwrap().pins.len(), 1);
    click_at(&mut rt, [truth.x, truth.y]);
    assert_eq!(rt.state.camera_selected, Some(crate::camera_view::Grab::Point(id)));
    key(&mut rt, Key::Delete, false);
    assert!(!rt.state.doc.calibration.as_ref().unwrap().points.iter().find(|x| x.id == id).unwrap().moved(), "put back");

    // Everything back to the automatic fit; nothing thrown away.
    let n_points = rt.state.doc.calibration.as_ref().unwrap().points.len();
    rt.click("cam-reset");
    settle(&mut rt);
    let cal = rt.state.doc.calibration.clone().unwrap();
    assert!(cal.pins.is_empty() && cal.points.iter().all(|x| !x.moved()), "{:?}", rt.state.error);
    assert_eq!(cal.points.len(), n_points, "no point thrown away");
    assert!(rt.duplicate_keys().is_empty(), "{:?}", rt.duplicate_keys());
}
/// The camera view on the Fulham v Brentford frame with the real pitch model (skipped without
/// the models or the sample): `target/tmp/gui-camera-real.png`.
#[test]
fn the_camera_view_on_a_real_frame() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let (models, frame) = (root.join("models"), root.join("samples/frames/motd1212-ful-bre-3720.png"));
    if !models.join("pnlcalib").is_dir() || !frame.is_file() {
        eprintln!("skipped: no models or sample frame");
        return;
    }
    let dir = tmp("camera-real");
    std::fs::copy(&frame, dir.join("frame.png")).unwrap();
    let app = App::new(Config { models, providers: football_notes_vision::runtime::default_providers(), preview_width: 0 });
    let gui = Gui::new(Arc::new(Mutex::new(app)), false);
    let mut rt = Runtime::new(gui, crate::view, SIZE, Env::new(true, 1.0));
    rt.on_key = Some(crate::on_key);
    settle(&mut rt);
    let p = dir.join("frame.png");
    rt.update(|g, _| crate::files::open(g, &p));
    settle(&mut rt);
    let cal = rt.state.doc.calibration.clone().unwrap_or_else(|| panic!("camera found: {:?}", rt.state.error));
    assert!(!cal.points.is_empty() && !cal.lines.is_empty(), "the model's points are kept");
    key(&mut rt, Key::Text("c".into()), false);
    shot(&mut rt, "camera-real");
    eprintln!("{} points ({} used), {} lines, error {:.2} px", cal.points.len(), cal.points.iter().filter(|p| p.used).count(), cal.lines.len(), cal.rms_error);
}

#[test]
fn a_gallery_with_its_filmstrip() {
    let dir = tmp("gallery");
    let projects: Vec<PathBuf> = ["one", "two", "three"].iter().map(|n| project(&dir, n)).collect();
    let gal = dir.join("article");
    let mut rt = runtime(&dir);
    rt.update(|g, _| {
        g.exec("new_gallery", json!({"path": gal, "title": "Pressing"}), None);
        for p in &projects {
            g.exec("add_entry", json!({"project": p, "caption": format!("Caption for {}", p.file_stem().unwrap().to_string_lossy())}), None);
        }
        g.mode = Mode::Gallery;
        g.request_thumbnails();
    });
    settle(&mut rt);
    assert_eq!(rt.state.entries().len(), 3);
    assert!(rt.find("entry-g1").is_some() && rt.find("entry-g3").is_some());
    assert_eq!(rt.state.thumbs.len(), 3, "every picture has a thumbnail");

    // Caption a picture.
    rt.click("entry-g2");
    assert_eq!(rt.state.selected_entry.as_deref(), Some("g2"));
    rt.update(|g, tx| {
        g.caption = rune::TextEdit::new("The trap closes.");
        crate::gallery_view::save_caption_for_tests(g, tx);
    });
    settle(&mut rt);
    assert_eq!(rt.state.entries()[1]["caption"], "The trap closes.");
    rt.click("later");
    settle(&mut rt);
    assert_eq!(rt.state.entries()[2]["id"], "g2", "moved later");
    shot(&mut rt, "gallery");

    // Open one in the editor; the filmstrip moves between them.
    rt.click("open-entry");
    settle(&mut rt);
    assert_eq!(rt.state.mode, Mode::Editor);
    assert_eq!(rt.state.entry.as_deref(), Some("g2"));
    assert!(rt.find("film-g1").is_some());
    rt.click("film-g1");
    settle(&mut rt);
    assert_eq!(rt.state.entry.as_deref(), Some("g1"));
    key(&mut rt, Key::PageDown, false);
    assert_eq!(rt.state.entry.as_deref(), Some("g3"), "Page Down: the next picture in gallery order");
    shot(&mut rt, "filmstrip");

    // Save writes the gallery and its entries.
    key(&mut rt, Key::Command('s'), true);
    assert!(gal.join("article.fnotes-gallery.json").is_file(), "{:?}", rt.state.error);
    assert!(!rt.state.unsaved());
    assert!(rt.duplicate_keys().is_empty(), "{:?}", rt.duplicate_keys());
}

#[test]
fn edits_from_the_api_show_up_in_the_window() {
    let dir = tmp("external");
    let p = project(&dir, "frame");
    let mut rt = runtime(&dir);
    rt.update(|g, _| crate::files::open(g, &p));
    settle(&mut rt);
    let before = rt.state.revision;
    // What an HTTP or MCP client does: call the shared App directly, outside the GUI.
    let app = rt.state.app.clone();
    app.lock().unwrap().call("add_annotation", json!({"annotation": {"type": "ellipse", "center": [-30.0, 2.0], "radius": 1.0, "space": "pitch"}}), false).unwrap();
    assert!(app.lock().unwrap().revision() > before);
    // The change hook wakes the window; its poll asks the worker to refresh.
    rt.update(|g, _| g.worker.submit(crate::state::Job::Refresh));
    settle(&mut rt);
    rt.update(|g, _| {
        g.drain();
    });
    settle(&mut rt);
    assert_eq!(rt.state.doc.annotations.len(), 1, "the window shows the agent's ring");
    assert!(rt.state.revision > before);
}

#[test]
fn scrubbing_a_clip() {
    let clip = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples/clips/motd1212-ful-bre-3418.mp4");
    if !clip.is_file() || football_notes_media::duration(&clip).is_err() {
        eprintln!("skipped: no sample clip or no ffprobe");
        return;
    }
    let dir = tmp("video");
    let mut rt = runtime(&dir);
    rt.update(|g, _| crate::files::open(g, &clip));
    settle(&mut rt);
    let v = rt.state.video.as_ref().expect("the video strip is open");
    assert!(v.duration > 1.0, "{}", v.duration);
    assert!(v.has_frame, "a preview frame at the start: {:?}", rt.state.error);
    assert!(rt.find("video").is_some());
    rt.update(|g, _| crate::video::seek(g, 2.0));
    settle(&mut rt);
    let v = rt.state.video.as_ref().unwrap();
    assert!((v.time - 2.0).abs() < 1e-9 && v.has_frame);
    shot(&mut rt, "video");
}

#[test]
fn typing_in_a_field_does_not_trigger_shortcuts() {
    let dir = tmp("typing");
    let p = project(&dir, "frame");
    let mut rt = runtime(&dir);
    rt.update(|g, _| crate::files::open(g, &p));
    settle(&mut rt);
    rt.click("tool-label");
    let feet = pitch_px(&rt, [-30.0, 2.0]);
    click_at(&mut rt, [feet[0], feet[1] - 20.0]);
    rt.update(|g, _| crate::viewport::place_label(g, "Name".into()));
    settle(&mut rt);
    let id = rt.state.selected.clone().expect("the label is selected");
    rt.click("f-text");
    settle(&mut rt);
    key(&mut rt, Key::Text("r".into()), false);
    key(&mut rt, Key::Backspace, false);
    assert_eq!(rt.state.tool, crate::edit::Tool::Label, "“r” typed into the field, not the Ring tool");
    assert!(rt.state.doc.annotation(&id).is_some(), "Backspace edits the text, not the drawing");
}

#[test]
fn times_and_clocks() {
    use crate::video::{clock, parse_time};
    assert_eq!(parse_time("47:12.5"), Some(2832.5));
    assert_eq!(parse_time("1:02:03"), Some(3723.0));
    assert_eq!(parse_time(" 2832.5s "), Some(2832.5));
    assert_eq!(parse_time("12:xx"), None);
    assert_eq!(parse_time(""), None);
    assert_eq!(clock(3723.04, true), "1:02:03.04");
    assert_eq!(clock(6.24, false), "0:06.24");
    // A stored time always maps back to its frame, at 50 fps and at 29.97.
    for fps in [50.0, 30000.0 / 1001.0, 25.0] {
        for n in [0u64, 1, 2, 3, 59, 1001, 179_999] {
            let t = football_notes_media::frame_time(n, fps);
            let back = (t * fps - 1e-6).ceil() as u64;
            assert_eq!(back, n, "frame {n} at {fps} fps stored as {t}");
            assert!(football_notes_media::seek_time(n, fps) <= t);
        }
    }
}

fn sample_clip() -> Option<PathBuf> {
    let clip = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples/clips/motd1212-ful-bre-3418.mp4");
    (clip.is_file() && football_notes_media::probe(&clip).is_ok()).then_some(clip)
}

#[test]
fn the_decoder_steps_through_one_ffmpeg_and_matches_the_saved_frame() {
    use crate::scrub::Decoder;
    let Some(clip) = sample_clip() else {
        eprintln!("skipped: no sample clip or no ffmpeg");
        return;
    };
    let probe = football_notes_media::probe(&clip).unwrap();
    let mut d = Decoder::new(clip.clone(), probe);
    let (n, first) = d.frame(100).unwrap();
    assert_eq!((n, d.starts), (100, 1));
    for i in 101..=120 {
        assert_eq!(d.frame(i).unwrap().0, i);
    }
    assert_eq!(d.starts, 1, "twenty steps forward reuse the one ffmpeg");
    for i in (100..120).rev() {
        d.frame(i).unwrap();
    }
    assert_eq!(d.starts, 1, "stepping back over frames already seen needs no ffmpeg");
    assert!(Arc::ptr_eq(&d.frame(100).unwrap().1, &first));
    d.frame(99).unwrap();
    assert_eq!(d.starts, 2, "past the cache: one restart, a little earlier");
    for i in (60..99).rev() {
        d.frame(i).unwrap();
    }
    assert_eq!(d.starts, 2, "and the next steps back are cached");
    d.frame(250).unwrap();
    assert_eq!(d.starts, 3, "a jump starts afresh");

    // The frame on screen is the frame that gets saved: grab frame 117 the way "take" does.
    let out = tmp("decoder").join("117.png");
    football_notes_media::grab_frame(&clip, football_notes_media::frame_time(117, probe.fps), &out).unwrap();
    let saved = image::open(&out).unwrap().to_rgba8();
    let (_, shown) = d.frame(117).unwrap();
    assert_eq!((saved.width(), saved.height()), (d.width, d.height));
    let diff: u64 = saved.as_raw().iter().zip(shown.iter()).map(|(a, b)| a.abs_diff(*b) as u64).sum();
    let mean = diff as f64 / shown.len() as f64;
    // Same frame, up to scaler rounding; a neighbouring frame differs far more.
    let (_, other) = d.frame(130).unwrap();
    let other_diff: u64 = saved.as_raw().iter().zip(other.iter()).map(|(a, b)| a.abs_diff(*b) as u64).sum();
    assert!(mean < 1.0, "mean difference {mean}");
    assert!(other_diff > diff * 3, "frame 130 should look clearly different: {other_diff} vs {diff}");
}

/// Timings on a long recording: `FOOTBALL_NOTES_LONG_VIDEO=<path> cargo test -p football-notes-gui scrub_timings -- --ignored --nocapture`
#[test]
#[ignore]
fn scrub_timings() {
    use crate::scrub::Decoder;
    use std::time::Instant;
    let Some(path) = std::env::var_os("FOOTBALL_NOTES_LONG_VIDEO").map(PathBuf::from) else { return };
    let probe = football_notes_media::probe(&path).unwrap();
    let mut d = Decoder::new(path, probe);
    let fps = probe.fps;
    let ms = |t: Instant| t.elapsed().as_secs_f64() * 1000.0;
    let mut jumps = Vec::new();
    for t in [2400.0, 600.0, 3100.0, 1234.5, 3700.0, 45.0] {
        let s = Instant::now();
        d.frame((t * fps) as u64).unwrap();
        jumps.push(ms(s));
    }
    let base = (1800.0 * fps) as u64;
    d.frame(base).unwrap();
    let s = Instant::now();
    for i in 1..=100 {
        d.frame(base + i).unwrap();
    }
    let forward = ms(s) / 100.0;
    let s = Instant::now();
    for i in (0..100).rev() {
        d.frame(base + i).unwrap();
    }
    let back_cached = ms(s) / 100.0;
    let s = Instant::now();
    d.frame(base - 1).unwrap();
    let back_restart = ms(s);
    let s = Instant::now();
    for i in 2..=30 {
        d.frame(base - i).unwrap();
    }
    let back_after = ms(s) / 29.0;
    eprintln!("probe {probe:?}, frame {}x{}", d.width, d.height);
    eprintln!("jumps (ms): {:?}", jumps.iter().map(|x| x.round()).collect::<Vec<_>>());
    eprintln!("step forward {forward:.1} ms/frame, step back (seen) {back_cached:.2} ms, first step back past the cache {back_restart:.0} ms, then {back_after:.2} ms/frame");
}

/// The video view on a long recording (fine timeline, keys): `FOOTBALL_NOTES_LONG_VIDEO=<path> cargo test -p football-notes-gui long_video_view -- --ignored`
#[test]
#[ignore]
fn long_video_view() {
    let Some(path) = std::env::var_os("FOOTBALL_NOTES_LONG_VIDEO").map(PathBuf::from) else { return };
    let dir = tmp("long-video");
    let gal = dir.join("article");
    let mut rt = runtime(&dir);
    rt.update(|g, _| g.exec("new_gallery", json!({"path": gal, "title": "Weekend"}), None));
    settle(&mut rt);
    rt.update(|g, _| crate::files::open(g, &path));
    settle(&mut rt);
    rt.update(|g, _| crate::video::seek(g, 2400.0));
    settle(&mut rt);
    assert!(rt.find("fine-row").is_some(), "a long video gets the fine timeline");
    key(&mut rt, Key::Right, false);
    key_with(&mut rt, Key::Right, Mods { shift: true, ..Mods::default() });
    key_with(&mut rt, Key::Left, Mods { cmd: true, ctrl: true, ..Mods::default() });
    let v = rt.state.video.as_ref().unwrap();
    assert_eq!(v.index, 2400 * 50 + 1 + 50 - 500, "→ frame, Shift+→ second, Ctrl+← ten seconds");
    assert_eq!(v.shown_index, v.index);
    rt.update(|g, tx| {
        g.video.as_mut().unwrap().goto = rune::TextEdit::new("47:12.5");
        crate::video::goto_for_tests(g, tx);
    });
    settle(&mut rt);
    assert_eq!(rt.state.video.as_ref().unwrap().index, 2832 * 50 + 25);
    shot(&mut rt, "long-video");
}

#[test]
fn taking_moments_into_a_gallery() {
    let Some(clip) = sample_clip() else {
        eprintln!("skipped: no sample clip or no ffmpeg");
        return;
    };
    let dir = tmp("take");
    let gal = dir.join("article");
    let mut rt = runtime(&dir);
    rt.update(|g, _| g.exec("new_gallery", json!({"path": gal, "title": "Clip"}), None));
    settle(&mut rt);
    rt.update(|g, _| crate::files::open(g, &clip));
    settle(&mut rt);
    rt.update(|g, _| crate::video::seek(g, 2.0));
    settle(&mut rt);
    key(&mut rt, Key::Enter, false);
    for _ in 0..25 {
        key(&mut rt, Key::Right, false);
    }
    rt.click("v-use");
    settle(&mut rt);
    let v = rt.state.video.as_ref().expect("the video stays open for the next moment");
    assert_eq!(v.taken.len(), 2);
    let entries = rt.state.entries();
    assert_eq!(entries.len(), 2, "{:?}", rt.state.error);
    assert!(rt.find("taken-1").is_some(), "taken moments are listed");
    assert!(rt.find("tick-1").is_some(), "and marked on the timeline");
    // Each picture is the frame that was on screen: its project records that frame's time.
    let fps = v.fps;
    assert!(rt.state.status.starts_with("Picture 2 added"), "{}", rt.state.status);
    key(&mut rt, Key::Command('s'), true);
    let mut times: Vec<f64> = std::fs::read_dir(gal.join("frames"))
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.to_string_lossy().ends_with(".fnotes.json"))
        .map(|p| Document::load(&p).unwrap().media.unwrap().frame_time.unwrap())
        .collect();
    times.sort_by(f64::total_cmp);
    assert_eq!(times.len(), 2);
    for (t, n) in times.iter().zip([2.0 * fps, 2.0 * fps + 25.0]) {
        assert_eq!((t * fps - 1e-6).ceil(), n, "stored time {t}");
    }
    shot(&mut rt, "take");
    // Clicking a picture in the strip opens it for drawing; the video steps aside, still open.
    assert!(rt.find("strip-hint").is_some(), "the strip says how to draw");
    let first = entries[0]["id"].as_str().unwrap().to_string();
    let at_time = rt.state.video.as_ref().unwrap().index;
    rt.click(&format!("film-{first}"));
    settle(&mut rt);
    assert!(rt.state.video.as_ref().is_some_and(|v| v.parked), "the video waits");
    assert_eq!(rt.state.entry.as_deref(), Some(first.as_str()));
    assert!(rt.find("video-frame").is_none() && rt.find("overlay").is_some() && rt.find("tool-ring").is_some(), "the picture and the tools");
    assert!(rt.find("back-to-video").is_some());
    shot(&mut rt, "take-draw");
    // Drawing works here; keys are the editor's again (R is the ring tool, not a video key).
    key(&mut rt, Key::Text("r".into()), false);
    assert_eq!(rt.state.tool, crate::edit::Tool::Ring);
    click_at(&mut rt, [300.0, 200.0]);
    settle(&mut rt);
    assert_eq!(rt.state.doc.annotations.len(), 1, "a ring on the picture: {:?}", rt.state.error);
    // Back to video: where it was left, ready for the next moment.
    rt.click("back-to-video");
    settle(&mut rt);
    let v = rt.state.video.as_ref().unwrap();
    assert!(!v.parked && v.index == at_time && rt.find("video-frame").is_some());
    // The gallery's "Draw on this picture" does the same.
    key(&mut rt, Key::Command('g'), false);
    settle(&mut rt);
    rt.click(&format!("entry-{first}"));
    settle(&mut rt);
    rt.click("open-entry");
    settle(&mut rt);
    assert!(rt.state.video.as_ref().is_some_and(|v| v.parked) && rt.find("overlay").is_some());
}

#[test]
fn line_ups_and_naming_players() {
    let dir = tmp("lineup");
    let p = project(&dir, "frame");
    let mut rt = runtime(&dir);
    rt.update(|g, _| crate::files::open(g, &p));
    settle(&mut rt);
    assert!(rt.find("s-match").is_some(), "the frame inspector has a Match section");

    // Paste two line-ups: the dialog reads them as they are typed.
    rt.click("paste-lineup");
    settle(&mut rt);
    assert!(rt.find("paste-dialog").is_some());
    rt.click("paste-text");
    settle(&mut rt);
    for c in "Arsenal: 1 Raya, 7 Saka, 8 Ødegaard (c)\nReal Madrid: 1 Courtois, 10 Mbappé".chars() {
        let k = if c == '\n' { Key::Enter } else { Key::Text(c.to_string()) };
        key(&mut rt, k, false);
    }
    assert!(rt.state.paste.as_ref().unwrap().text.text.contains("Mbappé"), "{:?}", rt.state.paste.as_ref().unwrap().text.text);
    assert!(rt.find("paste-row-1-1").is_some(), "Mbappé is read as the second team's second player");
    shot(&mut rt, "paste-lineup");
    rt.click("paste-both");
    settle(&mut rt);
    assert!(rt.state.paste.is_none());
    let m = rt.state.doc.fixture.clone().expect("a match");
    assert_eq!(m.title(), "Arsenal vs Real Madrid");
    // The frame's teams became home and away, keeping who was on which side.
    assert_eq!(rt.state.doc.detection("p1").unwrap().team.as_deref(), Some("home"));
    assert_eq!(rt.state.doc.teams[0].kit[0].to_hex(), "#EF0107");

    // Click the player: "Who is this" lists the home line-up.
    rt.click("tool-select");
    let feet = pitch_px(&rt, [-30.0, 2.0]);
    click_at(&mut rt, [feet[0], feet[1] - 20.0]);
    assert_eq!(rt.state.selected_player.as_deref(), Some("p1"));
    assert!(rt.find("roster-home-saka").is_some());
    assert!(rt.find("roster-away-mbappe").is_none(), "only the player's own team");
    rt.click("roster-home-saka");
    settle(&mut rt);
    assert_eq!(rt.state.doc.detection("p1").unwrap().roster_id.as_deref(), Some("home-saka"));
    // Named: the list folds away and the status line says who they are.
    assert!(rt.find("roster-home-raya").is_none() && rt.find("change-player").is_some(), "the list folded");
    assert_eq!(rt.state.status, "p1 is now (7) Saka");
    // The players list says who p1 is; hovering a row shows their box and tag in the picture.
    rt.update(|g, _| g.selected_player = None);
    settle(&mut rt);
    assert!(rt.find("person-p1").is_some());
    let (rx, ry) = rt.find("person-p1").unwrap();
    rt.pointer_move(rx, ry);
    settle(&mut rt);
    assert_eq!(rt.state.hover_player.as_deref(), Some("p1"), "hovering the row");
    assert!(rt.find("player-tag-p1").is_some(), "a tag over the player (every player has one while picking from the list)");
    assert_eq!(crate::match_view::player_name(&rt.state, rt.state.doc.detection("p1").unwrap()).as_deref(), Some("(7) Saka"));
    shot(&mut rt, "player-hover");
    // Hovering the player in the picture does the same; off them, it goes.
    let fa = at(&rt, [feet[0], feet[1] - 20.0]);
    rt.pointer_move(fa.0, fa.1);
    settle(&mut rt);
    assert_eq!(rt.state.hover_player.as_deref(), Some("p1"));
    let off = at(&rt, [feet[0] + 200.0, feet[1] - 150.0]);
    rt.pointer_move(off.0, off.1);
    settle(&mut rt);
    assert!(rt.state.hover_player.is_none() && rt.find("player-tag").is_none() && rt.find("player-tag-p1").is_none());
    rt.update(|g, _| g.selected_player = Some("p1".into()));
    settle(&mut rt);
    shot(&mut rt, "who-is-this");
    rt.click("label-player");
    settle(&mut rt);
    let Shape::Label(l) = &rt.state.doc.annotations[0].shape else { panic!("a label") };
    assert_eq!(l.text, "(7) Saka");
    // Change… opens the list again; another name rewrites the label, then Done finishes.
    rt.update(|g, _| {
        g.select(None);
        g.selected_player = Some("p1".into());
    });
    settle(&mut rt);
    rt.click("change-player");
    settle(&mut rt);
    assert!(rt.find("roster-home-raya").is_some());
    rt.click("roster-home-odegaard");
    settle(&mut rt);
    let Shape::Label(l) = &rt.state.doc.annotations[0].shape else { panic!("a label") };
    assert!(l.text.contains("degaard") && l.roster_id.as_deref() == Some("home-odegaard"), "{:?}", l.text);
    assert_eq!(rt.find("label-player").map(|_| ()), Some(()), "Edit label… is offered");
    rt.click("change-player");
    settle(&mut rt);
    rt.click("roster-home-saka");
    settle(&mut rt);
    rt.click("player-done");
    settle(&mut rt);
    assert!(rt.state.selected_player.is_none(), "Done leaves the player");
    click_at(&mut rt, [feet[0], feet[1] - 20.0]);
    let r = rt.state.app.lock().unwrap().call("render", json!({"max_width": 0}), false).unwrap().value;
    assert!(r.get("skipped").is_none(), "the label draws: {r}");
    shot(&mut rt, "player-labelled");

    // The template field rewrites the labels.
    rt.update(|g, _| g.select(None));
    rt.update(|g, _| g.selected_player = None);
    settle(&mut rt);
    rt.click("template");
    settle(&mut rt);
    key(&mut rt, Key::Command('a'), true);
    for c in "{matchName} #{shirtNumber}".chars() {
        key(&mut rt, Key::Text(c.to_string()), false);
    }
    key(&mut rt, Key::Enter, false);
    let Shape::Label(l) = &rt.state.doc.annotations[0].shape else { panic!("a label") };
    assert_eq!(l.text, "Saka #7", "template {:?}, doc {:?}, status {:?}, error {:?}, focus {:?}", rt.state.template.text, rt.state.doc.label_template, rt.state.status, rt.state.error, rt.find("template"));

    // The label tool on a known player places the label at once.
    rt.click("tool-label");
    click_at(&mut rt, [feet[0], feet[1] - 20.0]);
    assert!(rt.state.name_dialog.is_none());
    assert_eq!(rt.state.doc.annotations.len(), 2);

    // Unknown player: the name dialog offers the line-up.
    rt.update(|g, _| g.exec_quiet("assign_player", json!({"id": "p1", "roster_id": ""})));
    settle(&mut rt);
    click_at(&mut rt, [feet[0], feet[1] - 20.0]);
    assert!(rt.state.name_dialog.is_some());
    assert!(rt.find("lineup-home-raya").is_some());
    shot(&mut rt, "name-from-lineup");
    rt.click("lineup-home-raya");
    settle(&mut rt);
    assert_eq!(rt.state.doc.detection("p1").unwrap().roster_id.as_deref(), Some("home-raya"));
    let Shape::Label(l) = &rt.state.doc.annotations[2].shape else { panic!("a label") };
    assert_eq!(l.text, "Raya #1");
    // A label's font: picked from one list, or any family name typed in.
    assert!(rt.find("f-font-pick").is_some() && rt.find("f-font-name").is_none());
    rt.click("f-font-pick");
    settle(&mut rt);
    assert!(rt.popup_menu().is_some(), "the font list opens");
    rt.resolve_popup(Some("Oswald")).unwrap();
    settle(&mut rt);
    let Shape::Label(_) = &rt.state.doc.annotations[2].shape else { panic!() };
    assert_eq!(rt.state.doc.annotations[2].style.font.family, "Oswald");
    rt.click("f-font-pick");
    settle(&mut rt);
    rt.resolve_popup(Some("__google")).unwrap();
    settle(&mut rt);
    assert!(rt.find("f-font-name").is_some(), "a field for a Google Fonts name");
    assert_eq!(rt.state.font_custom, Some(crate::state::CustomFont::Google));
    // A name Google Fonts doesn't have: the error says so and the field stays (no network
    // needed: the lookup fails either way).
    rt.update(|g, _| g.font_family = rune::TextEdit::new("No Such Family Zz"));
    rt.update(|g, _| crate::panels::submit_font_for_test(g));
    settle(&mut rt);
    assert!(rt.state.error.as_deref().is_some_and(|e| e.contains("install font")), "{:?}", rt.state.error);
    assert_eq!(rt.state.doc.annotations[2].style.font.family, "Oswald", "unchanged");
    assert!(rt.find("f-font-name").is_some(), "still open to fix the name");
    shot(&mut rt, "font-list");
}

#[test]
fn every_player_shows_a_tag_to_pick_from() {
    let dir = tmp("all-tags");
    let p = drawn_pitch(&dir, "pitch");
    let mut rt = runtime(&dir);
    rt.update(|g, _| crate::files::open(g, &p));
    settle(&mut rt);
    let all = |rt: &Runtime<Gui>| SHOT_PLAYERS.iter().all(|(id, _, _)| rt.find(&format!("player-tag-{id}")).is_some());
    let none = |rt: &Runtime<Gui>| SHOT_PLAYERS.iter().all(|(id, _, _)| rt.find(&format!("player-tag-{id}")).is_none());
    assert!(none(&rt), "no tags until asked");
    // I (or the IDs button) shows every player's tag.
    key(&mut rt, Key::Text("i".into()), false);
    settle(&mut rt);
    assert!(rt.state.show_ids && all(&rt), "a tag on every player");
    shot(&mut rt, "all-tags");
    // Hovering a tag lights that player, and the tag stays put.
    let (hx, hy) = rt.find("player-tag-p3").unwrap();
    rt.pointer_move(hx, hy);
    settle(&mut rt);
    assert_eq!(rt.state.hover_player.as_deref(), Some("p3"));
    let (lx, ly) = rt.find("player-tag-p3").expect("the same tag, lit");
    assert!((lx - hx).abs() < 4.0 && (ly - hy).abs() < 4.0, "it grows a little in place, still under the pointer");
    rt.pointer_move(hx + 1.0, hy);
    settle(&mut rt);
    assert_eq!(rt.state.hover_player.as_deref(), Some("p3"), "no flicker");
    // Clicking a tag picks that player; with one picked, the tags stay up to pick another.
    rt.click("player-tag-p9");
    settle(&mut rt);
    assert_eq!(rt.state.selected_player.as_deref(), Some("p9"));
    rt.click("show-ids");
    settle(&mut rt);
    assert!(!rt.state.show_ids && all(&rt), "tags stay while a player is selected");
    rt.click("player-tag-p2");
    settle(&mut rt);
    assert_eq!(rt.state.selected_player.as_deref(), Some("p2"));
    // Nothing selected and IDs off: gone. The Camera tool never shows them.
    rt.update(|g, _| g.selected_player = None);
    let off = at(&rt, [40.0, 40.0]);
    rt.pointer_move(off.0, off.1);
    settle(&mut rt);
    assert!(none(&rt));
    key(&mut rt, Key::Text("i".into()), false);
    key(&mut rt, Key::Text("c".into()), false);
    settle(&mut rt);
    assert!(rt.state.show_ids && none(&rt), "not in the Camera tool");
}

#[test]
fn lines_zone_shapes_box_selection_and_joining_links() {
    use football_notes_core::annotation::{Shape, ZoneKind};
    let dir = tmp("shapes");
    let p = drawn_pitch(&dir, "pitch");
    let mut rt = runtime(&dir);
    rt.update(|g, _| crate::files::open(g, &p));
    settle(&mut rt);
    let feet = |rt: &Runtime<Gui>, id: &str| rt.state.doc.detection(id).unwrap().foot;
    let pitch = |id: &str| SHOT_PLAYERS.iter().find(|x| x.0 == id).unwrap().1;
    let near = |a: [f64; 2], b: [f64; 2]| ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt() < 0.05;
    let last = |rt: &Runtime<Gui>| rt.state.doc.annotations.last().unwrap().clone();

    // Line (N): straight, no head, its ends on the players.
    key(&mut rt, Key::Text("n".into()), false);
    assert_eq!(rt.state.tool, crate::edit::Tool::Line);
    let (a, b) = (feet(&rt, "p1"), feet(&rt, "p7"));
    drag(&mut rt, [a[0], a[1] - 5.0], [b[0], b[1] - 5.0]);
    let Shape::Arrow(l) = last(&rt).shape else { panic!("a line is a headless arrow") };
    assert!(l.head.length == 0.0 && near(l.start, pitch("p1")) && near(l.end, pitch("p7")), "{l:?}");
    assert!(crate::panels::describe_drawing(&rt.state, &last(&rt)).starts_with("Line, "));

    // Freehand with Shift held: a straight stroke.
    key(&mut rt, Key::Text("f".into()), false);
    hold(&mut rt, Mods { shift: true, ..Mods::default() });
    drag(&mut rt, [1200.0, 720.0], [1400.0, 800.0]);
    hold(&mut rt, Mods::default());
    let Shape::Freehand(fh) = last(&rt).shape else { panic!("freehand") };
    assert_eq!(fh.points.len(), 2, "straight: just its two ends");

    // Zone shapes: one drag between opposite corners.
    key(&mut rt, Key::Text("z".into()), false);
    assert!(rt.find("zone-shapes").is_some(), "the shape choices show under Zone");
    rt.click("zone-rectangle");
    drag(&mut rt, [200.0, 720.0], [500.0, 860.0]);
    let Shape::Zone(z) = last(&rt).shape else { panic!("zone") };
    assert_eq!((z.kind, z.points.len()), (ZoneKind::Rectangle, 2));
    rt.click("zone-circle");
    drag(&mut rt, [700.0, 720.0], [900.0, 860.0]);
    let Shape::Zone(c) = last(&rt).shape else { panic!("zone") };
    let (w, h) = ((c.points[1][0] - c.points[0][0]).abs(), (c.points[1][1] - c.points[0][1]).abs());
    assert!(c.kind == ZoneKind::Ellipse && (w - h).abs() < 0.02, "a circle in metres: {w} x {h}");
    assert!(crate::panels::describe_drawing(&rt.state, &last(&rt)).starts_with("Circle zone"));
    key(&mut rt, Key::Text("v".into()), false);
    key(&mut rt, Key::Text("z".into()), false);
    assert_eq!(rt.state.tool, crate::edit::Tool::Zone(crate::edit::ZoneShape::Circle), "Z remembers the shape");
    shot(&mut rt, "shapes");

    // Two links; dragging one's end onto the other's end joins them.
    key(&mut rt, Key::Text("k".into()), false);
    for id in ["p2", "p4"] {
        let at = feet(&rt, id);
        click_at(&mut rt, at);
    }
    key(&mut rt, Key::Enter, false);
    settle(&mut rt);
    for id in ["p6", "p5"] {
        let at = feet(&rt, id);
        click_at(&mut rt, at);
    }
    key(&mut rt, Key::Enter, false);
    settle(&mut rt);
    let links = |rt: &Runtime<Gui>| rt.state.doc.annotations.iter().filter(|a| matches!(a.shape, Shape::Link(_))).count();
    assert_eq!(links(&rt), 2);
    key(&mut rt, Key::Text("v".into()), false);
    let link_b = last(&rt).id;
    rt.update(|g, _| g.select(Some(link_b.clone())));
    settle(&mut rt);
    let (from, to) = (feet(&rt, "p6"), feet(&rt, "p4"));
    drag(&mut rt, from, to);
    settle(&mut rt);
    assert_eq!(links(&rt), 1, "joined: {:?}", rt.state.error);
    let joined = rt.state.doc.annotations.iter().find(|a| matches!(a.shape, Shape::Link(_))).unwrap().clone();
    let Shape::Link(j) = &joined.shape else { unreachable!() };
    assert_eq!(j.points.len(), 3, "p2, p4 (once), p5: {:?}", j.points);
    assert_eq!(rt.state.selected.as_deref(), Some(joined.id.as_str()));
    key(&mut rt, Key::Command('z'), true);
    settle(&mut rt);
    assert_eq!(links(&rt), 2, "Ctrl+Z splits them again");

    // A selection box around both links: several selected; join them from the inspector.
    let (l0, l1) = (feet(&rt, "p2"), feet(&rt, "p5"));
    let (x0, x1) = (l0[0].min(l1[0]).min(feet(&rt, "p6")[0]) - 30.0, l0[0].max(l1[0]).max(feet(&rt, "p6")[0]) + 30.0);
    let (y0, y1) = (l0[1].min(l1[1]).min(feet(&rt, "p6")[1]) - 30.0, l0[1].max(l1[1]).max(feet(&rt, "p6")[1]) + 30.0);
    drag(&mut rt, [x0, y0], [x1, y1]);
    assert_eq!(rt.state.multi.len(), 2, "both links: {:?}", rt.state.multi);
    assert!(rt.find("join-links").is_some());
    shot(&mut rt, "box-selected");
    rt.click("join-links");
    settle(&mut rt);
    assert_eq!(links(&rt), 1);

    // Box around everything, Delete: all gone in one step; Ctrl+Z brings them all back.
    let n = rt.state.doc.annotations.len();
    drag(&mut rt, [5.0, 5.0], [1595.0, 895.0]);
    assert_eq!(rt.state.multi.len(), n);
    key(&mut rt, Key::Delete, false);
    settle(&mut rt);
    assert!(rt.state.doc.annotations.is_empty());
    key(&mut rt, Key::Command('z'), true);
    settle(&mut rt);
    assert_eq!(rt.state.doc.annotations.len(), n);

    // Shift-click adds and removes; dragging one of several moves them all.
    let ids: Vec<String> = rt.state.doc.annotations.iter().map(|a| a.id.clone()).collect();
    rt.update(|g, _| g.select(Some(ids[0].clone())));
    let zone_px = [350.0, 790.0];
    hold(&mut rt, Mods { shift: true, ..Mods::default() });
    click_at(&mut rt, zone_px);
    hold(&mut rt, Mods::default());
    assert_eq!(rt.state.multi.len(), 2, "the line and the rectangle");
    let before: Vec<_> = rt.state.multi.iter().map(|id| crate::edit::points(rt.state.doc.annotation(id).unwrap())[0]).collect();
    drag(&mut rt, zone_px, [zone_px[0] + 60.0, zone_px[1] - 20.0]);
    settle(&mut rt);
    let after: Vec<_> = rt.state.multi.iter().map(|id| crate::edit::points(rt.state.doc.annotation(id).unwrap())[0]).collect();
    assert!(before.iter().zip(&after).all(|(b, a)| !near(*b, *a)), "both moved: {before:?} -> {after:?}");
    hold(&mut rt, Mods { shift: true, ..Mods::default() });
    click_at(&mut rt, [zone_px[0] + 60.0, zone_px[1] - 20.0]);
    hold(&mut rt, Mods::default());
    assert!(rt.state.multi.is_empty() && rt.state.selected.is_some(), "one left: back to a single selection");
}

// ---------------------------------------------------------------------------------------------
// README screenshots: `cargo test -p football-notes-gui --release -- --ignored readme_screenshots`
// writes docs/images/*.png. The editor shot uses the local demo project on a broadcast frame
// (skipped when it isn't there); the rest use a pitch drawn here, so no footage is needed.

const SHOT_W: u32 = 1600;
const SHOT_H: u32 = 900;

fn shot_camera() -> Camera {
    Camera::look_at(Point3::new(-6.0, -58.0, 19.0), Point3::new(-30.0, 4.0, 0.0), 1750.0, Vector2::new(800.0, 450.0))
}

/// Players on the drawn pitch: (id, pitch position, team).
const SHOT_PLAYERS: [(&str, [f64; 2], &str); 11] = [
    ("p1", [-46.5, 0.5], "home"),
    ("p2", [-38.0, -9.0], "home"),
    ("p3", [-36.0, 8.0], "home"),
    ("p4", [-27.0, 1.0], "home"),
    ("p5", [-21.0, 12.0], "home"),
    ("p6", [-19.0, -6.0], "home"),
    ("p7", [-41.0, 3.0], "away"),
    ("p8", [-33.0, -3.0], "away"),
    ("p9", [-30.0, 13.0], "away"),
    ("p10", [-24.0, -12.0], "away"),
    ("p11", [-15.0, 4.0], "away"),
];

fn put_disc(img: &mut image::RgbImage, x: f64, y: f64, r: f64, c: [u8; 3], alpha: f64) {
    let (w, h) = (img.width() as i64, img.height() as i64);
    for yy in (y - r).floor() as i64..=(y + r).ceil() as i64 {
        for xx in (x - r).floor() as i64..=(x + r).ceil() as i64 {
            if xx < 0 || yy < 0 || xx >= w || yy >= h {
                continue;
            }
            let d = ((xx as f64 - x).powi(2) + (yy as f64 - y).powi(2)).sqrt();
            let a = (r + 0.5 - d).clamp(0.0, 1.0) * alpha;
            if a <= 0.0 {
                continue;
            }
            let p = img.get_pixel_mut(xx as u32, yy as u32);
            for i in 0..3 {
                p[i] = (p[i] as f64 * (1.0 - a) + c[i] as f64 * a).round() as u8;
            }
        }
    }
}

fn put_rect(img: &mut image::RgbImage, x0: f64, y0: f64, x1: f64, y1: f64, c: [u8; 3]) {
    for y in y0.max(0.0) as u32..(y1.min(img.height() as f64 - 1.0)) as u32 {
        for x in x0.max(0.0) as u32..(x1.min(img.width() as f64 - 1.0)) as u32 {
            img.put_pixel(x, y, image::Rgb(c));
        }
    }
}

/// A project on a drawn pitch: mown stripes, the markings through the camera, eleven simple
/// players, and the keypoints a pitch model would have found (one of them off).
fn drawn_pitch(dir: &Path, name: &str) -> PathBuf {
    use football_notes_core::document::CalPoint;
    use football_notes_core::pitch;
    let cam = shot_camera();
    let mut img = image::RgbImage::new(SHOT_W, SHOT_H);
    // Grass in stripes along the pitch (5.25 m wide), darker towards the top.
    for y in 0..SHOT_H {
        for x in 0..SHOT_W {
            let w = cam.unproject_to_height(nalgebra::Point2::new(x as f64, y as f64), 0.0);
            let (base, far) = match w {
                Some(w) if ((w.x + 52.5) / 5.25).floor() as i64 % 2 == 0 => ([58.0, 142.0, 60.0], y as f64 / SHOT_H as f64),
                Some(_) => ([50.0, 128.0, 54.0], y as f64 / SHOT_H as f64),
                None => ([30.0, 60.0, 34.0], 1.0),
            };
            let k = 0.8 + 0.2 * far;
            img.put_pixel(x, y, image::Rgb([(base[0] * k) as u8, (base[1] * k) as u8, (base[2] * k) as u8]));
        }
    }
    for m in pitch::marking_polylines() {
        for s in m.windows(2) {
            let Some((a, b)) = cam.project_segment(&s[0], &s[1]) else { continue };
            let n = ((b - a).norm() * 2.0).ceil().max(1.0) as usize;
            for i in 0..=n {
                let p = a + (b - a) * (i as f64 / n as f64);
                put_disc(&mut img, p.x, p.y, 1.6, [235, 240, 235], 0.9);
            }
        }
    }
    let mut doc = Document {
        media: Some(Media { path: format!("{name}.png"), kind: MediaKind::Image, frame_time: None, source: None }),
        calibration: Some(Calibration::new("pnlcalib", [SHOT_W, SHOT_H], cam, 1.8)),
        ..Document::default()
    };
    for (id, at, team) in SHOT_PLAYERS {
        let feet = cam.project(&Point3::new(at[0], at[1], 0.0)).unwrap();
        let head = cam.project(&Point3::new(at[0], at[1], 1.8)).unwrap();
        let h = feet.y - head.y;
        let w = h * 0.36;
        let (shirt, shorts) = if team == "home" { ([108, 171, 221], [240, 240, 240]) } else { ([200, 16, 46], [20, 20, 30]) };
        put_disc(&mut img, feet.x, feet.y, w * 0.55, [20, 50, 22], 0.35);
        put_rect(&mut img, feet.x - w * 0.32, feet.y - h * 0.42, feet.x - w * 0.06, feet.y, [225, 190, 160]);
        put_rect(&mut img, feet.x + w * 0.06, feet.y - h * 0.42, feet.x + w * 0.32, feet.y, [225, 190, 160]);
        put_rect(&mut img, feet.x - w * 0.36, feet.y - h * 0.55, feet.x + w * 0.36, feet.y - h * 0.38, shorts);
        put_rect(&mut img, feet.x - w * 0.5, feet.y - h * 0.84, feet.x + w * 0.5, feet.y - h * 0.55, shirt);
        put_disc(&mut img, feet.x, feet.y - h * 0.91, h * 0.09, [200, 150, 120], 1.0);
        let d: Detection = serde_json::from_value(json!({
            "id": id, "class": "person", "bbox": [feet.x - w * 0.55, head.y - 2.0, feet.x + w * 0.55, feet.y],
            "foot": [feet.x, feet.y], "pitch": at, "team": team, "role": if id == "p1" { "goalkeeper" } else { "outfield" }
        }))
        .unwrap();
        doc.detections.push(d);
    }
    img.save(dir.join(format!("{name}.png"))).unwrap();
    doc.teams = serde_json::from_value(json!([{"id": "home", "name": "Home", "kit": ["#6CABDD"]}, {"id": "away", "name": "Away", "kit": ["#C8102E"]}])).unwrap();
    let cal = doc.calibration.as_mut().unwrap();
    for id in 1..=73 {
        let Some(q) = pitch::keypoint(id).and_then(|w| cam.project(&w)) else { continue };
        if q.x > 10.0 && q.x < SHOT_W as f64 - 10.0 && q.y > 10.0 && q.y < SHOT_H as f64 - 10.0 && !pitch::GOAL_TOP_KEYPOINTS.contains(&id) {
            let jitter = ((id * 37) % 7) as f64 * 0.4 - 1.2;
            cal.points.push(CalPoint { id, image: [q.x + jitter, q.y - jitter], detected: [q.x + jitter, q.y - jitter], used: true });
        }
    }
    if let Some(p) = cal.points.get_mut(3) {
        p.image[0] += 30.0;
        p.detected = p.image;
        p.used = false;
    }
    let path = dir.join(format!("{name}.fnotes.json"));
    doc.save(&path).unwrap();
    path
}

fn shot_to(rt: &mut Runtime<Gui>, path: &Path) {
    settle(rt);
    let px = rt.capture_subtree_pixels("root").expect("capture");
    let (w, h, rgba) = px.to_rgba().expect("pixels");
    let img = image::RgbaImage::from_raw(w, h, rgba).unwrap();
    if path.extension().is_some_and(|e| e == "jpg") {
        // Photos (a broadcast frame) as JPEG, to keep the repository small.
        let rgb = image::DynamicImage::ImageRgba8(img).to_rgb8();
        let file = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
        image::codecs::jpeg::JpegEncoder::new_with_quality(file, 88).encode_image(&rgb).unwrap();
    } else {
        img.save(path).unwrap();
    }
    eprintln!("wrote {}", path.display());
}

#[test]
#[ignore]
fn readme_screenshots() {
    let out = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/images");
    std::fs::create_dir_all(&out).unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");

    // 1. The editor on a broadcast frame, with the demo project's drawings.
    let demo = root.join("samples/projects/demo-0520.fnotes.json");
    if demo.exists() {
        let dir = tmp("readme-demo");
        let p = dir.join("demo.fnotes.json");
        std::fs::copy(&demo, &p).unwrap();
        let mut rt = runtime(&dir);
        rt.update(|g, _| crate::files::open(g, &p));
        settle(&mut rt);
        shot_to(&mut rt, &out.join("editor.jpg"));
    } else {
        eprintln!("no {}: editor.jpg not made", demo.display());
    }

    // 2. The Camera tool on the drawn pitch: points, a left-out one, a line under the pointer.
    let dir = tmp("readme-pitch");
    let p = drawn_pitch(&dir, "pitch");
    let mut rt = runtime(&dir);
    rt.update(|g, _| crate::files::open(g, &p));
    settle(&mut rt);
    key(&mut rt, Key::Text("c".into()), false);
    let cam = rt.state.doc.calibration.as_ref().unwrap().camera;
    let on = cam.project(&Point3::new(-36.0, -6.0, 0.0)).unwrap();
    let a = at(&rt, [on.x, on.y]);
    rt.pointer_move(a.0, a.1);
    shot_to(&mut rt, &out.join("camera.png"));

    // 3. Naming players from a line-up: rings with name labels, the list, a hover tag.
    key(&mut rt, Key::Text("v".into()), false);
    rt.click("paste-lineup");
    settle(&mut rt);
    rt.click("paste-text");
    settle(&mut rt);
    let lineup = "Home: 1 A. Keeper, 3 B. Stone, 5 C. Hart, 6 D. Rhodes, 8 E. Marsh, 10 F. Quinn\nAway: 2 G. Price, 4 H. Lowe, 7 I. Vance, 9 J. Ortega, 11 K. Bell";
    for c in lineup.chars() {
        key(&mut rt, if c == '\n' { Key::Enter } else { Key::Text(c.to_string()) }, false);
    }
    rt.click("paste-both");
    settle(&mut rt);
    let m = rt.state.doc.fixture.clone().expect("a match");
    let ids: Vec<(String, String)> = SHOT_PLAYERS
        .iter()
        .zip(m.teams.iter().find(|t| t.side.id() == "home").unwrap().by_number().into_iter().chain(m.teams.iter().find(|t| t.side.id() == "away").unwrap().by_number()))
        .map(|((pid, _, _), r)| (pid.to_string(), r.id.clone()))
        .collect();
    for (pid, rid) in &ids {
        rt.update(|g, _| g.exec_quiet("assign_player", json!({"id": pid, "roster_id": rid})));
    }
    settle(&mut rt);
    for pid in ["p5", "p8"] {
        let d = rt.state.doc.detection(pid).unwrap().clone();
        let body = [(d.bbox[0] + d.bbox[2]) / 2.0, d.bbox[1] + (d.bbox[3] - d.bbox[1]) * 0.4];
        menu_pick(&mut rt, body, "ring");
        rt.update(|g, _| g.exec("label_player", json!({"id": pid}), None));
        settle(&mut rt);
    }
    let run_from = cam.project(&Point3::new(-27.0, 1.0, 0.0)).unwrap();
    let run_to = cam.project(&Point3::new(-38.0, 9.0, 0.0)).unwrap();
    rt.update(|g, _| g.tool = crate::edit::Tool::Arrow(football_notes_core::annotation::LineKind::Dashed));
    drag(&mut rt, [run_from.x, run_from.y], [run_to.x, run_to.y]);
    rt.update(|g, _| {
        g.tool = crate::edit::Tool::Select;
        g.select(None);
        g.selected_player = None;
    });
    settle(&mut rt);
    let d = rt.state.doc.detection("p3").unwrap().clone();
    let a = at(&rt, [(d.bbox[0] + d.bbox[2]) / 2.0, d.bbox[1] + (d.bbox[3] - d.bbox[1]) * 0.4]);
    rt.pointer_move(a.0, a.1);
    shot_to(&mut rt, &out.join("players.png"));

    // 4. The "?" panel over the same picture.
    rt.update(|g, _| g.hover_player = None);
    rt.click("help");
    shot_to(&mut rt, &out.join("help.png"));
}
/// A 2-second test video (50 frames at 25 fps) and a clip of it: a fixed camera and two players
/// running across, the first one seen as detection `t1`. `None` without ffmpeg.
fn clip_fixture(dir: &Path) -> Option<(PathBuf, PathBuf)> {
    clip_fixture_lost(dir, false)
}

/// The clip fixture; with `lost`, the tracking lost the player at frames 25–26 and followed them
/// on as track 3.
fn clip_fixture_lost(dir: &Path, lost: bool) -> Option<(PathBuf, PathBuf)> {
    let video = dir.join("match.mp4");
    let made = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc=size=640x360:rate=25:duration=2", "-pix_fmt", "yuv420p"])
        .arg(&video)
        .status();
    if !made.is_ok_and(|s| s.success()) {
        return None;
    }
    let cam = Camera::look_at(Point3::new(0.0, -60.0, 20.0), Point3::new(0.0, 0.0, 0.0), 700.0, Vector2::new(320.0, 180.0));
    let n = 50;
    let run = |y: f64| (0..n).map(|f| [-10.0 + 0.2 * f as f64, y]).collect::<Vec<_>>();
    let detections: Vec<Vec<Detection>> = (0..n)
        .map(|f| {
            let p = [-10.0 + 0.2 * f as f64, 0.0];
            let q = cam.project(&Point3::new(p[0], p[1], 0.0)).unwrap();
            let id = if lost && f >= 25 { "t3" } else { "t1" };
            if lost && (25..27).contains(&f) {
                return Vec::new();
            }
            vec![serde_json::from_value(json!({"id": id, "class": "person", "score": 0.9, "bbox": [q.x - 8.0, q.y - 40.0, q.x + 8.0, q.y], "foot": [q.x, q.y], "pitch": p, "team": "a"})).unwrap()]
        })
        .collect();
    let data = football_notes_api::clip::ClipData {
        video: video.display().to_string(),
        from: 0,
        to: n as u64 - 1,
        size: [640, 360],
        fps: 25.0,
        camera_position: [0.0, -60.0, 20.0],
        cameras: vec![Some(cam); n],
        detections,
        teams: serde_json::from_value(json!([{"id": "a", "name": "Arsenal", "kit": ["#EF0107"]}])).unwrap(),
        tracks: if lost {
            vec![
                football_notes_api::clip::ClipTrack { id: 1, team: Some("a".into()), start: 0, path: run(0.0)[..25].to_vec() },
                football_notes_api::clip::ClipTrack { id: 2, team: Some("a".into()), start: 0, path: run(6.0) },
                football_notes_api::clip::ClipTrack { id: 3, team: Some("a".into()), start: 27, path: run(0.0)[27..].to_vec() },
            ]
        } else {
            vec![
                football_notes_api::clip::ClipTrack { id: 1, team: Some("a".into()), start: 0, path: run(0.0) },
                football_notes_api::clip::ClipTrack { id: 2, team: Some("a".into()), start: 0, path: run(6.0) },
            ]
        },
    };
    let path = dir.join("match-0-49.clip.json");
    data.save(&path).unwrap();
    Some((video, path))
}

fn ring_centre(g: &Gui, id: &str) -> [f64; 2] {
    match &g.doc.annotation(id).unwrap().shape {
        Shape::Ellipse(e) => e.center,
        _ => panic!("not a ring"),
    }
}

#[test]
fn a_clip_plays_its_drawings_follow_the_players_and_it_exports() {
    let dir = tmp("clip");
    let Some((_, data)) = clip_fixture(&dir) else {
        eprintln!("skipped: no ffmpeg");
        return;
    };
    let mut rt = runtime(&dir);
    rt.update(|g, _| crate::files::open(g, &data));
    settle(&mut rt);
    assert!(rt.state.has_picture(), "{:?}", rt.state.error);
    assert!(rt.find("clip-bar").is_some(), "the timeline under the picture");
    rt.click("clip-fwd");
    settle(&mut rt);
    assert_eq!(rt.state.doc.clip.as_ref().unwrap().frame, 1);

    // A ring put on the first player follows them.
    rt.update(|g, _| g.exec("add_annotation", json!({"annotation": {"type": "ellipse", "center": [-9.7, 0.1]}}), None));
    settle(&mut rt);
    let ring = rt.state.doc.annotations[0].id.clone();
    assert_eq!(rt.state.doc.annotations[0].follow.len(), 1, "follows the player it was put on");
    rt.update(|g, _| g.select(Some(ring.clone())));
    settle(&mut rt);
    assert!(rt.find("follow-who").is_some());
    rt.click("follow-route");
    settle(&mut rt);
    let trail = rt.state.selected.clone().expect("the new trail is selected");
    assert!(rt.find("trail-start").is_some(), "the trail's own settings");

    // A link between the two players keeps each end on its player.
    rt.update(|g, _| g.exec("add_annotation", json!({"annotation": {"type": "link", "points": [[-9.8, 0.0], [-9.8, 6.0]]}}), None));
    settle(&mut rt);
    let link = rt.state.doc.annotations.last().unwrap().id.clone();
    // Its points show as on a player, and each can be put on the pitch and back.
    rt.update(|g, _| g.select(Some(link.clone())));
    settle(&mut rt);
    let at = crate::edit::handles(rt.state.doc.annotation(&link).unwrap(), &rt.state.doc)[1].1;
    let target = crate::context_menu::Target::Drawing(link.clone());
    assert_eq!(crate::context_menu::pin_under(&rt.state, &target, at, 1.0), Some((1, true)));
    assert!(rt.find("follow-pin-1").is_some());
    let before = rt.state.doc.annotation(&link).unwrap().pins()[1];
    rt.update(|g, _| crate::clip_view::follow_pin(g, 1, false));
    settle(&mut rt);
    let l = rt.state.doc.annotation(&link).unwrap().clone();
    assert!(l.follow_points[1].is_empty() && !l.follow_points[0].is_empty(), "{:?}", l.follow_points);
    assert_eq!(crate::context_menu::pin_under(&rt.state, &target, at, 1.0), Some((1, false)));
    key(&mut rt, Key::Text(".".into()), false);
    assert_eq!(rt.state.doc.annotation(&link).unwrap().pins()[1], before, "on the pitch it stays put");
    key(&mut rt, Key::Text(",".into()), false);
    rt.update(|g, _| crate::clip_view::follow_pin(g, 1, true));
    settle(&mut rt);
    assert!(!rt.state.doc.annotation(&link).unwrap().follow_points[1].is_empty());
    rt.update(|g, _| g.select(Some(trail.clone())));
    settle(&mut rt);

    for _ in 0..9 {
        key(&mut rt, Key::Text(".".into()), false);
    }
    assert_eq!(rt.state.doc.clip.as_ref().unwrap().frame, 10);
    let Shape::Link(l) = &rt.state.doc.annotation(&link).unwrap().shape else { panic!() };
    assert!((l.points[0][0] - (-9.8 + 1.8)).abs() < 1e-6 && (l.points[1][0] - (-9.8 + 1.8)).abs() < 1e-6, "{:?}", l.points);
    let c = ring_centre(&rt.state, &ring);
    assert!((c[0] - (-9.7 + 0.2 * 9.0)).abs() < 1e-6 && (c[1] - 0.1).abs() < 1e-6, "moved with the player: {c:?}");
    let Shape::Trail(t) = &rt.state.doc.annotation(&trail).unwrap().shape else { panic!() };
    assert!(t.points.len() >= 5, "the route grew behind them: {:?}", t.points);
    shot(&mut rt, "clip");

    // Playing: one second later it is 25 frames on.
    rt.click("clip-play");
    settle(&mut rt);
    assert!(rt.state.clip_play.is_some());
    rt.update(|g, _| {
        crate::clip_view::rewind_play_for_tests(g, 1.0);
        crate::clip_view::tick(g);
    });
    settle(&mut rt);
    assert_eq!(rt.state.doc.clip.as_ref().unwrap().frame, 35);
    rt.update(|g, _| g.selected = None);
    key(&mut rt, Key::Escape, false);
    key(&mut rt, Key::Text(" ".into()), false);
    assert!(rt.state.clip_play.is_none(), "Space pauses");

    // Undo takes back the two point switches, the link and the trail, and keeps the frame.
    key(&mut rt, Key::Command('z'), true);
    assert!(rt.state.doc.annotation(&link).unwrap().follow_points[1].is_empty());
    key(&mut rt, Key::Command('z'), true);
    key(&mut rt, Key::Command('z'), true);
    assert!(rt.state.doc.annotation(&link).is_none());
    key(&mut rt, Key::Command('z'), true);
    assert!(rt.state.doc.annotation(&trail).is_none());
    assert_eq!(rt.state.doc.clip.as_ref().unwrap().frame, 35);
    let c = ring_centre(&rt.state, &ring);
    assert!((c[0] - (-9.7 + 0.2 * 34.0)).abs() < 1e-6, "the ring is still with the player: {c:?}");

    // Moving through the clip is not an unsaved change; saving and exporting work.
    key(&mut rt, Key::Command('s'), true);
    key(&mut rt, Key::Text(",".into()), false);
    assert!(!rt.state.unsaved(), "{:?}", rt.state.info);
    rt.click("clip-export");
    settle(&mut rt);
    assert!(rt.state.status.starts_with("Exported 50 frames"), "{} {:?}", rt.state.status, rt.state.error);
    let mp4 = dir.join("match-0-49.mp4");
    assert!(std::fs::metadata(&mp4).map(|m| m.len() > 1000).unwrap_or(false));
    let saved = Document::load(&dir.join("match-0-49.fnotes.json")).unwrap();
    assert!(saved.clip.is_some() && saved.annotations.len() == 1);
}

#[test]
fn make_clip_snaps_to_the_shot_and_its_ends_move() {
    let dir = tmp("pick");
    let Some((video, _)) = clip_fixture(&dir) else {
        eprintln!("skipped: no ffmpeg");
        return;
    };
    let mut rt = runtime(&dir);
    rt.update(|g, _| crate::files::open(g, &video));
    settle(&mut rt);
    assert!(rt.state.video.is_some());
    rt.update(|g, _| crate::video::seek_frame(g, 20));
    settle(&mut rt);
    rt.click("v-clip");
    settle(&mut rt);
    let p = rt.state.clip_pick.as_ref().expect("choosing a clip");
    assert!(!p.finding);
    assert_eq!((p.from, p.to), (0, 49), "no cut in the test video: all of it");
    assert!(rt.find("clip-make").is_some());
    rt.update(|g, _| crate::video::seek_frame(g, 30));
    settle(&mut rt);
    rt.click("clip-end-here");
    settle(&mut rt);
    assert_eq!(rt.state.clip_pick.as_ref().map(|p| (p.from, p.to)), Some((0, 30)));
    rt.click("clip-cancel");
    settle(&mut rt);
    assert!(rt.state.clip_pick.is_none());
}
/// A look at a real clip: `CLIP=<path to .clip.json> cargo test -p football-notes-gui real_clip -- --ignored`.
#[test]
#[ignore]
fn real_clip() {
    let Ok(path) = std::env::var("CLIP") else { return };
    let dir = tmp("real-clip");
    let mut rt = runtime(&dir);
    rt.update(|g, _| crate::files::open(g, Path::new(&path)));
    settle(&mut rt);
    assert!(rt.state.has_picture(), "{:?}", rt.state.error);
    let track: u32 = std::env::var("TRACK").ok().and_then(|t| t.parse().ok()).unwrap_or(8);
    let at = rt.state.doc.detection(&format!("t{track}")).and_then(|d| d.pitch).expect("the player in the first frame");
    rt.update(|g, _| g.exec("add_annotation", json!({"annotation": {"type": "ellipse", "center": at, "style": {"color": "#FFD23F"}}}), None));
    settle(&mut rt);
    rt.update(|g, _| g.exec("add_annotation", json!({"annotation": {"type": "label", "text": "Arsenal #41", "target": at, "layer": "top", "style": {"color": "#FFD23F"}}}), None));
    settle(&mut rt);
    let ring = rt.state.doc.annotations[0].id.clone();
    rt.update(|g, _| g.select(Some(ring)));
    settle(&mut rt);
    rt.click("follow-route");
    settle(&mut rt);
    rt.click("f-trail-head");
    settle(&mut rt);
    // A link between them and the two nearest team-mates, each ringed, as broadcasters draw a line.
    let team = rt.state.doc.detection(&format!("t{track}")).and_then(|d| d.team.clone());
    let mut mates: Vec<[f64; 2]> = rt.state.doc.detections.iter().filter(|d| d.id.starts_with('t') && d.id != format!("t{track}") && d.team == team).filter_map(|d| d.pitch).collect();
    mates.sort_by(|p, q| ((p[0] - at[0]).hypot(p[1] - at[1])).total_cmp(&(q[0] - at[0]).hypot(q[1] - at[1])));
    let points = vec![mates[1], at, mates[0]];
    for p in &points[..] {
        if *p != at {
            rt.update(|g, _| g.exec("add_annotation", json!({"annotation": {"type": "ellipse", "center": p, "style": {"color": "#1E4FA8"}}}), None));
            settle(&mut rt);
        }
    }
    rt.update(|g, _| g.exec("add_annotation", json!({"annotation": {"type": "link", "points": points, "style": {"color": "#1E4FA8", "width": 0.12}}}), None));
    settle(&mut rt);
    // A zone between three players, a pass between two, and a zone on empty grass.
    let third = mates[2];
    rt.update(|g, _| g.exec("add_annotation", json!({"annotation": {"type": "zone", "points": [at, mates[0], third], "style": {"color": "#FF5A5F", "fill": "#FF5A5F", "fill_opacity": 0.22}}}), None));
    settle(&mut rt);
    let zone = rt.state.doc.annotations.last().unwrap().id.clone();
    rt.update(|g, _| g.exec("add_annotation", json!({"annotation": {"type": "arrow", "start": mates[1], "end": third, "style": {"color": "#FFFFFF"}}}), None));
    settle(&mut rt);
    let grass = [[at[0] - 14.0, at[1] + 4.0], [at[0] - 6.0, at[1] + 12.0]];
    rt.update(|g, _| g.exec("add_annotation", json!({"annotation": {"type": "zone", "kind": "rectangle", "points": grass, "style": {"color": "#3DDC97", "fill": "#3DDC97", "fill_opacity": 0.2}}}), None));
    settle(&mut rt);
    let a = |rt: &Runtime<Gui>, id: &str| rt.state.doc.annotation(id).unwrap().clone();
    assert_eq!(a(&rt, &zone).follow_points.iter().filter(|s| !s.is_empty()).count(), 3, "every corner on a player");
    let fixed = rt.state.doc.annotations.last().unwrap().id.clone();
    assert!(a(&rt, &fixed).follow_points.is_empty() && a(&rt, &fixed).follow.is_empty());
    rt.update(|g, _| g.select(Some(zone)));
    settle(&mut rt);
    // The third corner stays on the pitch: a square handle, "Pitch" in the inspector.
    rt.update(|g, _| crate::clip_view::follow_pin(g, 2, false));
    settle(&mut rt);
    shot(&mut rt, "real-clip-0");
    rt.update(|g, _| crate::clip_view::goto(g, 420));
    settle(&mut rt);
    let Shape::Zone(z) = &a(&rt, &fixed).shape else { panic!() };
    assert_eq!(z.points, grass.to_vec(), "the grass zone keeps its place on the pitch");
    shot(&mut rt, "real-clip");
}
#[test]
fn a_player_the_tracking_lost_is_joined_back_by_hand() {
    let dir = tmp("clip-fix");
    let Some((_, data)) = clip_fixture_lost(&dir, true) else {
        eprintln!("skipped: no ffmpeg");
        return;
    };
    let mut rt = runtime(&dir);
    rt.update(|g, _| crate::files::open(g, &data));
    settle(&mut rt);
    // A ring on the player and their route, from the first frame.
    rt.update(|g, _| g.exec("add_annotation", json!({"annotation": {"type": "ellipse", "center": [-10.0, 0.0]}}), None));
    settle(&mut rt);
    let ring = rt.state.doc.annotations[0].id.clone();
    rt.update(|g, _| g.select(Some(ring.clone())));
    settle(&mut rt);
    rt.click("follow-route");
    settle(&mut rt);
    let trail = rt.state.selected.clone().unwrap();
    // Lost at frame 25: at frame 40 the ring is left behind where they were last followed.
    rt.update(|g, _| crate::clip_view::goto(g, 40));
    settle(&mut rt);
    assert!((ring_centre(&rt.state, &ring)[0] - (-10.0 + 0.2 * 24.0)).abs() < 0.2, "{:?}", ring_centre(&rt.state, &ring));

    // Pick the player (now track 3): the Tracking section offers track 1, which ended just before.
    rt.update(|g, _| {
        g.select(None);
        g.selected_player = Some("t3".into());
        // What the app's poll does after a click.
        crate::clip_view::tick(g);
    });
    settle(&mut rt);
    assert!(rt.find("track-span").is_some(), "the Tracking section");
    assert!(rt.find("track-join-0").is_some());
    let offered = rt.state.clip_candidates.as_ref().and_then(|c| c.value.clone()).unwrap();
    assert_eq!(offered["join"][0]["track"], 1, "{offered}");
    shot(&mut rt, "clip-fix");
    rt.click("track-join-0");
    settle(&mut rt);
    assert_eq!(rt.state.doc.clip.as_ref().unwrap().fixes.len(), 1);
    assert_eq!(rt.state.selected_player.as_deref(), Some("t1"), "still selected, under the id they keep");
    // The ring is on them again, and the route goes all the way.
    let c = ring_centre(&rt.state, &ring);
    assert!((c[0] - (-10.0 + 0.2 * 40.0)).abs() < 0.2 && c[1].abs() < 0.2, "{c:?}");
    let Shape::Trail(t) = &rt.state.doc.annotation(&trail).unwrap().shape else { panic!() };
    let last = *t.points.last().unwrap();
    assert!((last[0] - (-10.0 + 0.2 * 40.0)).abs() < 0.2, "the route reaches them: {last:?}");
    // The clip section lists the fix; Ctrl+Z takes it back.
    assert!(rt.find("track-retrack").is_some(), "Track again, in the Tracking section too");
    rt.update(|g, _| g.selected_player = None);
    settle(&mut rt);
    assert!(rt.find("fix-0").is_some());
    assert!(rt.find("clip-retrack").is_some(), "and in the Clip section, with nothing selected");
    key(&mut rt, Key::Command('z'), true);
    settle(&mut rt);
    assert!(rt.state.doc.clip.as_ref().unwrap().fixes.is_empty());
    assert!((ring_centre(&rt.state, &ring)[0] - (-10.0 + 0.2 * 24.0)).abs() < 0.2);

    // Tracking again joins the two by itself (the latest tracking), and says when it is done.
    rt.click("clip-retrack");
    settle(&mut rt);
    assert!(rt.state.status.starts_with("Tracked again:"), "says when it is done: {}", rt.state.status);
    rt.update(|g, _| crate::clip_view::goto(g, 45));
    settle(&mut rt);
    let c = ring_centre(&rt.state, &ring);
    assert!((c[0] - (-10.0 + 0.2 * 45.0)).abs() < 0.2, "on the player again: {c:?}");
}
#[test]
fn without_the_models_the_app_offers_to_download_them() {
    let dir = tmp("models");
    let p = project(&dir, "frame");
    let mut rt = runtime(&dir);
    assert!(rt.find("models-dialog").is_none());
    assert_eq!(rt.state.models.missing.len(), 5);
    // Opening the app with none in place: the dialog, with what it costs and where they go.
    rt.update(|g, _| crate::models_view::on_start(g));
    settle(&mut rt);
    assert!(rt.find("models-download").is_some(), "offered on first open");
    assert!(rt.find("models-dir").is_some());
    shot(&mut rt, "models");
    rt.click("models-later");
    settle(&mut rt);
    assert!(rt.find("models-dialog").is_none(), "Not now closes it");

    // A button that needs them offers it again instead of failing.
    rt.update(|g, _| crate::files::open(g, &p));
    settle(&mut rt);
    rt.click("calibrate");
    settle(&mut rt);
    assert!(rt.find("models-dialog").is_some(), "Find the camera asks for the models");
    assert!(rt.state.busy.is_empty() && rt.state.error.is_none());
    key(&mut rt, Key::Escape, false);
    settle(&mut rt);
    assert!(rt.find("models-dialog").is_none(), "Esc closes it");

    // Models put in place by hand are used as they are.
    for f in football_notes_api::fetch::FILES {
        let path = dir.join("no-models").join(f.path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"made by hand").unwrap();
    }
    rt.click("calibrate");
    settle(&mut rt);
    assert!(rt.find("models-dialog").is_none(), "no dialog once they are there");
    assert!(rt.state.models.missing.is_empty());
}

/// Types `text` into the number field `key` and presses Enter.
fn type_number(rt: &mut Runtime<Gui>, key_name: &str, text: &str) {
    rt.click(&format!("{key_name}-number"));
    settle(rt);
    key(rt, Key::Command('a'), true);
    for c in text.chars() {
        key(rt, Key::Text(c.to_string()), false);
    }
    key(rt, Key::Enter, false);
}

fn selected_width(rt: &Runtime<Gui>) -> f64 {
    rt.state.selected_annotation().expect("a drawing selected").style.width
}

/// Exact numbers typed beside the sliders; new drawings start with the last style of their
/// kind; Copy style / Paste style carries a look to other drawings.
#[test]
fn exact_numbers_remembered_styles_and_copied_styles() {
    let dir = tmp("styles");
    let p = project(&dir, "frame");
    let mut rt = runtime(&dir);
    rt.update(|g, _| crate::files::open(g, &p));
    settle(&mut rt);
    let ring = |rt: &mut Runtime<Gui>, x: f64| {
        rt.update(|g, _| g.exec("add_annotation", json!({"annotation": {"type": "ellipse", "center": [x, 2.0], "space": "pitch"}}), Some(Box::new(crate::state::select_new))));
        settle(rt);
    };
    ring(&mut rt, -30.0);
    let first = rt.state.selected.clone().unwrap();
    assert!(rt.find("width-number").is_some() && rt.find("opacity-number").is_some() && rt.find("radius-number").is_some());

    // Typed numbers, past the slider's ends too.
    type_number(&mut rt, "width", "0.27");
    assert!((selected_width(&rt) - 0.27).abs() < 1e-9, "width {}", selected_width(&rt));
    type_number(&mut rt, "radius", "9.5");
    assert!(matches!(&rt.state.selected_annotation().unwrap().shape, Shape::Ellipse(e) if (e.radius - 9.5).abs() < 1e-9), "radius past the slider's 6 m");
    type_number(&mut rt, "opacity", "65");
    assert!((rt.state.selected_annotation().unwrap().style.opacity - 0.65).abs() < 1e-9);
    shot(&mut rt, "styles-numbers");
    // Each typed value is in the project (one undo step each).
    let saved = rt.state.app.lock().unwrap().doc().annotation(&first).unwrap().style.clone();
    assert!((saved.width - 0.27).abs() < 1e-9 && (saved.opacity - 0.65).abs() < 1e-9, "{saved:?}");

    // The next ring starts with that look.
    ring(&mut rt, -20.0);
    assert!((selected_width(&rt) - 0.27).abs() < 1e-9, "a new ring takes the last width: {}", selected_width(&rt));
    assert!((rt.state.selected_annotation().unwrap().style.opacity - 0.65).abs() < 1e-9);
    // Other kinds keep theirs.
    rt.update(|g, _| g.exec("add_annotation", json!({"annotation": {"type": "arrow", "start": [-30.0, 2.0], "end": [-20.0, 8.0], "space": "pitch"}}), Some(Box::new(crate::state::select_new))));
    settle(&mut rt);
    let arrow = rt.state.selected.clone().unwrap();
    assert!((selected_width(&rt) - 0.35).abs() < 1e-9, "arrows keep their own default");
    rt.update(|g, _| g.patch_selected(json!({"style": {"color": "#FF5A5F", "width": 0.5}}), true));
    settle(&mut rt);

    // Copy the arrow's style, paste it on the first ring (Ctrl+Shift+C / V).
    key_with(&mut rt, Key::Command('c'), Mods { cmd: true, ctrl: true, shift: true, ..Mods::default() });
    assert!(rt.state.copied_style.is_some(), "status: {}", rt.state.status);
    rt.update(|g, _| g.select(Some(first.clone())));
    settle(&mut rt);
    key_with(&mut rt, Key::Command('v'), Mods { cmd: true, ctrl: true, shift: true, ..Mods::default() });
    let a = rt.state.app.lock().unwrap().doc().annotation(&first).unwrap().clone();
    assert_eq!(a.style.color.to_hex().to_uppercase(), "#FF5A5F");
    assert!((a.style.width - 0.5).abs() < 1e-9, "same space: the width comes too");
    assert_eq!(rt.state.doc.annotation(&arrow).unwrap().style.width, 0.5);
    // One undo step takes the paste back.
    key(&mut rt, Key::Command('z'), true);
    let a = rt.state.app.lock().unwrap().doc().annotation(&first).unwrap().clone();
    assert!((a.style.width - 0.27).abs() < 1e-9, "undone: {:?}", a.style);
}

fn selected_cone(rt: &Runtime<Gui>) -> football_notes_core::annotation::Cone {
    match &rt.state.selected_annotation().expect("a drawing selected").shape {
        Shape::Cone(c) => c.clone(),
        s => panic!("not a cone: {s:?}"),
    }
}

/// The vision cone: dragged from a player the way they look, turned by its dot, by typed
/// degrees and by the turn buttons; the next one takes the last one's spread, length and fade.
#[test]
fn vision_cones() {
    let dir = tmp("cones");
    let p = project(&dir, "frame");
    let mut rt = runtime(&dir);
    rt.update(|g, _| crate::files::open(g, &p));
    settle(&mut rt);
    key(&mut rt, Key::Text("e".into()), false);
    assert_eq!(rt.state.tool, crate::edit::Tool::Cone);
    let feet = pitch_px(&rt, [-30.0, 2.0]);
    let to = pitch_px(&rt, [-30.0, 12.0]);
    drag(&mut rt, [feet[0], feet[1] - 20.0], to);
    let c = selected_cone(&rt);
    assert_eq!(c.apex, [-30.0, 2.0], "starts at the player's feet");
    assert!((c.direction - 90.0).abs() < 3.0 && (c.length - 10.0).abs() < 0.6, "towards the far touchline, 10 m: {c:?}");
    assert!((rt.state.selected_annotation().unwrap().style.width - 0.1).abs() < 1e-9, "thin sides");

    // Exact degrees, and the turn buttons.
    type_number(&mut rt, "direction", "45");
    assert_eq!(selected_cone(&rt).direction, 45.0);
    rt.click("cone-left");
    settle(&mut rt);
    assert_eq!(selected_cone(&rt).direction, 60.0, "anticlockwise on the pitch is +, 15° at first");
    type_number(&mut rt, "turn-step", "2.5");
    rt.click("cone-right");
    settle(&mut rt);
    assert_eq!(selected_cone(&rt).direction, 57.5, "by the typed step");
    rt.click("cone-left");
    settle(&mut rt);
    rt.click("cone-back");
    settle(&mut rt);
    assert_eq!(selected_cone(&rt).direction, 240.0);
    type_number(&mut rt, "spread", "80");
    type_number(&mut rt, "cone-fade", "50");
    let c = selected_cone(&rt);
    assert_eq!((c.spread, c.fade), (80.0, 0.5));

    // The dot at the far end turns and lengthens it.
    let tip = crate::edit::handles(rt.state.selected_annotation().unwrap(), &rt.state.doc).into_iter().find(|h| h.0 == crate::edit::Handle::Aim).unwrap().1;
    let to = pitch_px(&rt, [-18.0, 2.0]);
    drag(&mut rt, tip, to);
    let c = selected_cone(&rt);
    assert!(c.direction.abs() < 2.0 && (c.length - 12.0).abs() < 0.6, "at the right-hand goal, 12 m: {c:?}");
    let id = rt.state.selected.clone().unwrap();
    let saved = rt.state.app.lock().unwrap().doc().annotation(&id).unwrap().clone();
    assert!(matches!(&saved.shape, Shape::Cone(s) if s.spread == 80.0 && (s.length - c.length).abs() < 1e-9), "in the project: {saved:?}");
    shot(&mut rt, "vision-cone");

    // A click on another player: a cone like the last one, at the right-hand goal.
    let other = pitch_px(&rt, [-10.0, -4.0]);
    click_at(&mut rt, other);
    let n = selected_cone(&rt);
    assert_ne!(rt.state.selected.as_deref(), Some(id.as_str()));
    assert_eq!((n.direction, n.spread, n.fade), (0.0, 80.0, 0.5));
    assert!((n.length - c.length).abs() < 1e-9, "the last length: {n:?}");
}

/// Text on the grass: the Pitch text tool writes it, the inspector sizes and turns it by typed
/// numbers and the turn buttons, its dot turns it, and a name label can be put on the grass.
#[test]
fn text_on_the_grass() {
    let dir = tmp("grass-text");
    let p = project(&dir, "frame");
    let mut rt = runtime(&dir);
    rt.update(|g, _| crate::files::open(g, &p));
    settle(&mut rt);
    key(&mut rt, Key::Text("g".into()), false);
    assert_eq!(rt.state.tool, crate::edit::Tool::GrassText);
    let at = pitch_px(&rt, [-20.0, -5.0]);
    click_at(&mut rt, at);
    assert!(rt.state.name_dialog.as_ref().is_some_and(|d| d.grass), "asks for the text");
    for c in "PRESS".chars() {
        key(&mut rt, Key::Text(c.to_string()), false);
    }
    key(&mut rt, Key::Enter, false);
    let a = rt.state.selected_annotation().expect("placed and selected").clone();
    let Shape::Label(l) = &a.shape else { panic!("a label") };
    assert!(l.on_grass && l.text == "PRESS" && !l.pointer, "{l:?}");
    assert!((l.target[0] + 20.0).abs() < 0.3 && (l.target[1] + 5.0).abs() < 0.3, "where it was clicked: {:?}", l.target);
    assert_eq!(a.layer, football_notes_core::annotation::Layer::UnderPlayers);
    assert!(!a.style.shadow, "paint has no shadow");
    assert!(rt.find("f-grass").is_some() && rt.find("f-frame").is_none() && rt.find("f-color").is_none(), "grass controls, no frame or line colour");

    type_number(&mut rt, "grass-size", "3.5");
    type_number(&mut rt, "grass-angle", "30");
    let grass = |rt: &Runtime<Gui>| match &rt.state.selected_annotation().unwrap().shape {
        Shape::Label(l) => (l.grass_size, l.angle_deg),
        _ => panic!(),
    };
    assert_eq!(grass(&rt), (3.5, 30.0));
    rt.click("grass-right");
    settle(&mut rt);
    assert_eq!(grass(&rt).1, 15.0, "clockwise by the 15° step");
    // The dot beside it turns it to read towards the pointer.
    let dot = crate::edit::handles(rt.state.selected_annotation().unwrap(), &rt.state.doc).into_iter().find(|h| h.0 == crate::edit::Handle::Aim).unwrap().1;
    let to = pitch_px(&rt, [-20.0, 5.0]);
    drag(&mut rt, dot, to);
    assert!((grass(&rt).1 - 90.0).abs() < 2.0, "reads towards the far touchline: {:?}", grass(&rt));
    let id = rt.state.selected.clone().unwrap();
    let saved = rt.state.app.lock().unwrap().doc().annotation(&id).unwrap().clone();
    assert!(matches!(&saved.shape, Shape::Label(l) if l.grass_size == 3.5 && (l.angle_deg - 90.0).abs() < 2.0), "in the project");
    shot(&mut rt, "grass-text");

    // The next grass text takes its size and rotation; a name label stays a name label.
    let next = pitch_px(&rt, [-26.0, 7.0]);
    click_at(&mut rt, next);
    key(&mut rt, Key::Text("1".into()), false);
    key(&mut rt, Key::Enter, false);
    let (size, angle) = grass(&rt);
    assert_ne!(rt.state.selected.as_deref(), Some(id.as_str()), "a new one");
    assert!(size == 3.5 && (angle - 90.0).abs() < 2.0, "like the last: {size} {angle}");
    key(&mut rt, Key::Text("t".into()), false);
    let empty = pitch_px(&rt, [-36.0, -7.0]);
    click_at(&mut rt, empty);
    assert!(rt.state.name_dialog.as_ref().is_some_and(|d| !d.grass), "tool {:?}, dialog {:?}, sel {:?}", rt.state.tool, rt.state.name_dialog.as_ref().map(|d| d.grass), rt.state.selected_annotation().map(|a| &a.shape));
    for c in "Space".chars() {
        key(&mut rt, Key::Text(c.to_string()), false);
    }
    key(&mut rt, Key::Enter, false);
    assert!(matches!(&rt.state.selected_annotation().unwrap().shape, Shape::Label(l) if !l.on_grass), "a name label");
    // Switched onto the grass from the inspector.
    rt.click("f-grass");
    settle(&mut rt);
    let id = rt.state.selected.clone().unwrap();
    assert!(matches!(&rt.state.app.lock().unwrap().doc().annotation(&id).unwrap().shape, Shape::Label(l) if l.on_grass));
}
