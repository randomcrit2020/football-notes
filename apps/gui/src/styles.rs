//! Remembered and copied styles. A new drawing starts with the style of the last drawing of its
//! kind that was changed (colour, width, opacity, shadow, fill, text size, font, frame), so ten
//! passes in a row look alike without restyling each; the house style of a gallery is only the
//! start. Copy style / Paste style (Ctrl+Shift+C / V) carries one drawing's look to others.
//!
//! Kinds are the drawing types with lines (arrows without a head) apart from arrows, each on the
//! pitch or on the screen, since widths and text sizes are metres on one and pixels on the other.
//! In the app (not in tests) the remembered styles are kept in `styles.json` in the user's app
//! data, so they last from one session to the next.

use std::collections::HashMap;
use std::path::PathBuf;

use football_notes_core::annotation::{Annotation, Shape, Space};
use football_notes_core::command::merge_patch;
use serde_json::{Map, Value, json};

use crate::state::Gui;

/// Styles by kind, and where they are kept.
#[derive(Default)]
pub struct Remembered {
    pub by_kind: HashMap<String, Value>,
    pub file: Option<PathBuf>,
}

impl Remembered {
    /// The styles kept in the user's app data (none in tests).
    pub fn load() -> Remembered {
        let file = std::env::var_os("APPDATA").or_else(|| std::env::var_os("XDG_CONFIG_HOME")).map(|d| PathBuf::from(d).join("football-notes").join("styles.json"));
        let by_kind = file.as_ref().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        Remembered { by_kind, file }
    }

    fn save(&self) {
        let Some(f) = &self.file else { return };
        if let Some(dir) = f.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(s) = serde_json::to_string_pretty(&self.by_kind) {
            let _ = std::fs::write(f, s);
        }
    }
}

/// A style taken with Copy style, and the space its sizes are in.
#[derive(Clone, Debug)]
pub struct Copied {
    pub style: Value,
    pub space: Space,
}

/// "arrow/pitch", "line/screen", "label/screen", "grass-text/pitch"…: an arrow without a head is
/// a line, a label on the grass is text on the grass (so a name label never starts on the grass).
fn key(kind: &str, line: bool, grass: bool, space: &str) -> String {
    let name = match kind {
        "arrow" if line => "line",
        "label" if grass => "grass-text",
        k => k,
    };
    format!("{name}/{space}")
}

fn key_of(a: &Annotation) -> String {
    let line = matches!(&a.shape, Shape::Arrow(x) if x.head.length == 0.0);
    let grass = matches!(&a.shape, Shape::Label(x) if x.on_grass);
    key(a.shape.type_name(), line, grass, space_name(a.space))
}

fn space_name(s: Space) -> &'static str {
    match s {
        Space::Pitch => "pitch",
        Space::Screen => "screen",
    }
}

/// The look kept for `a`'s kind: its whole style, and a label's frame.
fn look(a: &Annotation) -> Value {
    let mut v = json!({"style": a.style});
    match &a.shape {
        Shape::Label(x) if x.on_grass => {
            v["grass_size"] = json!(x.grass_size);
            v["angle_deg"] = json!(x.angle_deg);
        }
        Shape::Label(x) => v["frame"] = json!(x.frame),
        Shape::Cone(x) => {
            v["spread"] = json!(x.spread);
            v["length"] = json!(x.length);
            v["fade"] = json!(x.fade);
        }
        _ => {}
    }
    v
}

/// Remembers `a`'s look for new drawings of its kind.
pub fn remember(g: &mut Gui, a: &Annotation) {
    let (k, v) = (key_of(a), look(a));
    if g.remembered.by_kind.get(&k) != Some(&v) {
        g.remembered.by_kind.insert(k, v);
        g.remembered.save();
    }
}

/// `add_annotation` arguments with the remembered look of their kind under what they give.
pub fn apply(g: &Gui, args: &mut Value) {
    let Some(ann) = args.get_mut("annotation").and_then(Value::as_object_mut) else { return };
    let kind = ann.get("type").and_then(Value::as_str).unwrap_or_default().to_string();
    let line = ann.get("head").and_then(|h| h.get("length")).and_then(Value::as_f64) == Some(0.0);
    let grass = ann.get("on_grass").and_then(Value::as_bool) == Some(true);
    let space = ann.get("space").and_then(Value::as_str).unwrap_or("pitch").to_string();
    let k = key(&kind, line, grass, &space);
    let Some(look) = g.remembered.by_kind.get(&k).cloned().or_else(|| first_look(&k)) else { return };
    let mut merged = look;
    merge_patch(&mut merged, &Value::Object(ann.clone()));
    if let Value::Object(m) = merged {
        *ann = m;
    }
}

/// `label_player` arguments with the remembered label style, in the space the label will be in
/// (on the pitch when the picture has a camera and the player a spot on it).
pub fn apply_label(g: &Gui, args: &mut Value) {
    if args.get("style").is_some() {
        return;
    }
    let id = args.get("id").and_then(Value::as_str).unwrap_or_default();
    let pitch = g.doc.calibration.is_some() && g.doc.detection(id).is_some_and(|d| d.pitch.is_some());
    if let Some(style) = g.remembered.by_kind.get(&key("label", false, false, if pitch { "pitch" } else { "screen" })).and_then(|l| l.get("style")) {
        args["style"] = style.clone();
    }
}

/// The look of a kind's first drawing, before any is changed, where the plain default does not
/// suit: a vision cone's sides are thin lines; text on the grass is a little see-through, like
/// paint, with no shadow.
fn first_look(key: &str) -> Option<Value> {
    match key {
        "cone/pitch" => Some(json!({"style": {"width": 0.1}})),
        "cone/screen" => Some(json!({"style": {"width": 2.0}, "length": 250.0})),
        "grass-text/pitch" => Some(json!({"style": {"shadow": false, "text_color": "#FFFFFFD9"}})),
        _ => None,
    }
}

/// Copy style: the selected drawing's look.
pub fn copy(g: &mut Gui) {
    let Some(a) = g.selected_annotation().cloned() else { return };
    g.copied_style = Some(Copied { style: serde_json::to_value(&a.style).unwrap_or_default(), space: a.space });
    g.status = format!("Style copied from this {}: select other drawings and press Ctrl+Shift+V", a.shape.type_name());
}

/// Paste style onto every selected drawing, as one undo step. Widths and text sizes are left
/// alone on drawings in the other space (metres against pixels).
pub fn paste(g: &mut Gui) {
    let Some(c) = g.copied_style.clone() else { return };
    let ids: Vec<String> = g.selection();
    let mut updates = Vec::new();
    for id in &ids {
        let Some(a) = g.doc.annotation(id) else { continue };
        let mut style = c.style.clone();
        if a.space != c.space
            && let Some(m) = style.as_object_mut()
        {
            m.remove("width");
            if let Some(f) = m.get_mut("font").and_then(Value::as_object_mut) {
                f.remove("size");
            }
        }
        updates.push(json!({"id": id, "patch": {"style": style}}));
    }
    if updates.is_empty() {
        return;
    }
    // Shown at once; the worker makes it one undo step.
    for u in &updates {
        if let Some(a) = g.doc.annotations.iter_mut().find(|a| Some(a.id.as_str()) == u["id"].as_str()) {
            let mut v = serde_json::to_value(&*a).unwrap_or_default();
            merge_patch(&mut v, &u["patch"]);
            if let Ok(b) = serde_json::from_value(v) {
                *a = b;
            }
        }
    }
    let n = updates.len();
    g.exec_quiet("update_annotations", json!({"updates": updates}));
    g.status = format!("Style pasted on {n} drawing{}", if n == 1 { "" } else { "s" });
}

/// Before a command is sent: a drawing whose look an `update_annotation(s)` changes (the
/// inspector, a handle, Paste style) is remembered for its kind.
pub fn on_update(g: &mut Gui, name: &str, args: &Value) {
    let updates: Vec<&Value> = match name {
        "update_annotation" => vec![args],
        "update_annotations" => args["updates"].as_array().map(|u| u.iter().collect()).unwrap_or_default(),
        _ => return,
    };
    for u in updates {
        if !changes_look(&u["patch"]) {
            continue;
        }
        let Some(a) = u["id"].as_str().and_then(|id| g.doc.annotation(id)) else { continue };
        let mut v = serde_json::to_value(a).unwrap_or_default();
        merge_patch(&mut v, &u["patch"]);
        if let Ok(a) = serde_json::from_value::<Annotation>(v) {
            remember(g, &a);
        }
    }
}

/// Whether a patch changes the look (so the drawing's kind should remember it).
fn changes_look(patch: &Value) -> bool {
    patch.as_object().is_some_and(|m: &Map<String, Value>| ["style", "frame", "spread", "length", "fade", "on_grass", "grass_size", "angle_deg"].iter().any(|k| m.contains_key(*k)))
}
