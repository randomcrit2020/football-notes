//! The editor's panels: the top bar, the tool column, the inspector and the players list.

use football_notes_core::annotation::{Annotation, Layer, LabelFrame, LineKind, Shape, Space, ZoneKind};
use football_notes_core::players::{Class, Role};
use rune::{Color, El, ScrollSpec, Tx, col, el, row, text};
use rune::{PopupItem, PopupMenu};
use rune_kit::{Button, Checkbox, IconButton, Kit, NumberField, SegmentedControl, Slider, TextInput};
use serde_json::{Value, json};

use crate::edit::Tool;
use crate::files;
use crate::state::{Gui, Mode};
use crate::theme::*;

/// Undo: an arrow curling back to the left.
static UNDO: rune::Icon = rune::Icon {
    name: "fnotes-undo",
    view: 24.0,
    body: r#"<path d="M9 14 4 9l5-5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/><path d="M4 9h10.5a5.5 5.5 0 0 1 0 11H11" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Redo: the same arrow, curling to the right.
static REDO: rune::Icon = rune::Icon {
    name: "fnotes-redo",
    view: 24.0,
    body: r#"<path d="m15 14 5-5-5-5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/><path d="M20 9H9.5a5.5 5.5 0 0 0 0 11H13" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
pub fn top_bar(g: &Gui, k: &Kit) -> El {
    let title = match (&g.gallery, g.info.get("project").and_then(Value::as_str)) {
        (Some(gal), _) => gal["title"].as_str().unwrap_or("Gallery").to_string(),
        (None, Some(p)) => std::path::Path::new(p).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        _ => "football-notes".into(),
    };
    let can_undo = g.info.get("can_undo").and_then(Value::as_bool).unwrap_or(false);
    let can_redo = g.info.get("can_redo").and_then(Value::as_bool).unwrap_or(false);
    let mut bar = row()
        .key("top")
        .h(44.0)
        .px(10.0)
        .gap(6.0)
        .center_y()
        .fill(panel())
        .border_sides([0.0, 0.0, 1.0, 0.0], border())
        .child(Button::new("Open…").on_press(|_: &mut Gui, tx: &mut Tx| files::open_dialog(tx)).help("Open an image, video, project or gallery (Ctrl+O)").build(k).key("open"))
        .child(Button::new("New gallery…").on_press(|_: &mut Gui, tx: &mut Tx| files::new_gallery_dialog(tx)).build(k).key("new-gallery"))
        .child(Button::new("Save").disabled(!g.unsaved()).on_press(|g: &mut Gui| files::save(g)).help("Ctrl+S").build(k).key("save"))
        .child(el().w(8.0))
        .child(IconButton::new(&UNDO).label("Undo").side(28.0).disabled(!can_undo).on_press(|g: &mut Gui| g.exec_quiet("undo", Value::Null)).help("Undo (Ctrl+Z)").build(k).key("undo"))
        .child(IconButton::new(&REDO).label("Redo").side(28.0).disabled(!can_redo).on_press(|g: &mut Gui| g.exec_quiet("redo", Value::Null)).help("Redo (Ctrl+Y)").build(k).key("redo"))
        .child(el().w(8.0));
    if g.gallery.is_some() {
        let i = if g.mode == Mode::Editor { 0 } else { 1 };
        bar = bar.child(
            SegmentedControl::new(&["Editor", "Gallery"], Some(i))
                .on_pick(|g: &mut Gui, i: usize, _: &mut Tx| {
                    g.mode = if i == 0 { Mode::Editor } else { Mode::Gallery };
                    if g.mode == Mode::Gallery {
                        g.request_thumbnails();
                    }
                })
                .build(k)
                .key("mode"),
        );
    }
    bar.child(el().grow(1.0))
        .child(text(format!("{title}{}", if g.unsaved() { " •" } else { "" })).font(rune::TextStyle::new(13.0, 600.0)).color(text_color()).key("title"))
        .child(el().grow(1.0))
        .child(Button::new("Export…").disabled(!g.has_picture() && g.gallery.is_none()).on_press(|g: &mut Gui, tx: &mut Tx| files::export(g, tx)).build(k).key("export"))
}

pub fn tools(g: &Gui) -> El {
    let mut c = col().key("tools").w(118.0).py(8.0).px(6.0).gap(2.0).fill(panel()).border_sides([0.0, 1.0, 0.0, 0.0], border());
    for t in Tool::ALL {
        let on = g.tool.same(t);
        let t = if matches!(t, Tool::Zone(_)) { Tool::Zone(g.zone_shape) } else { t };
        let disabled = !g.has_picture();
        c = c.child(
            row()
                .key(format!("tool-{}", t.name().to_lowercase()))
                .role("button")
                .label(t.name())
                .h(30.0)
                .px(8.0)
                .radius(6.0)
                .center_y()
                .justify_between()
                .fill(if on { Color { a: 0.22, ..accent() } } else { Color::TRANSPARENT })
                .hover_fill(card_hover())
                .opacity(if disabled { 0.45 } else { 1.0 })
                .help(t.hint())
                .on_press(move |g: &mut Gui| {
                    g.cancel();
                    g.tool = t;
                })
                .child(text(t.name()).font(rune::TextStyle::new(13.0, if on { 600.0 } else { 400.0 })).color(if on { accent() } else { text_color() }))
                .child(small(t.key().to_uppercase())),
        );
        if on && let Tool::Zone(current) = g.tool {
            // How the zone is drawn: corner by corner, or one drag.
            let mut shapes = el().key("zone-shapes").w_full().auto_fill_columns(48.0).gaps(3.0, 3.0).pl(8.0).pb(4.0);
            for s in crate::edit::ZoneShape::ALL {
                let picked = s == current;
                shapes = shapes.child(
                    el().key(format!("zone-{}", s.name().to_lowercase()))
                        .role("button")
                        .label(s.name())
                        .h(22.0)
                        .radius(4.0)
                        .center()
                        .fill(if picked { Color { a: 0.22, ..accent() } } else { Color::TRANSPARENT })
                        .border(1.0, if picked { accent() } else { border() })
                        .hover_fill(card_hover())
                        .help(Tool::Zone(s).hint())
                        .on_press(move |g: &mut Gui| {
                            g.cancel();
                            g.zone_shape = s;
                            g.tool = Tool::Zone(s);
                        })
                        .child(text(s.name()).font(rune::TextStyle::new(11.0, if picked { 600.0 } else { 400.0 })).color(if picked { accent() } else { text_color() })),
                );
            }
            c = c.child(shapes);
        }
    }
    c
}

pub fn status_bar(g: &Gui) -> El {
    let left = if let Some(e) = &g.error {
        text(e.clone()).font(rune::TextStyle::new(12.0, 400.0)).color(warn()).truncate()
    } else if let Some(s) = crate::models_view::status(g) {
        text(s).font(rune::TextStyle::new(12.0, 400.0)).color(accent()).truncate()
    } else if !g.busy.is_empty() {
        text(format!("Working: {}…", g.busy.join(", ").replace('_', " "))).font(rune::TextStyle::new(12.0, 400.0)).color(accent()).truncate()
    } else if !g.status.is_empty() {
        small(g.status.clone()).truncate()
    } else {
        small(g.tool.hint()).truncate()
    };
    let right = if g.has_picture() {
        let cal = if g.calibrated() { format!("camera error {} px", g.info["rms_error"]) } else { "not calibrated".into() };
        format!("{} × {} · {} · {} drawings · zoom {:.0}%{}", g.picture_size.0, g.picture_size.1, cal, g.doc.annotations.len(), crate::state::ViewMap::new(g).scale * 100.0, if g.view_locked { " · view locked" } else { "" })
    } else {
        String::new()
    };
    row().key("status").h(26.0).px(10.0).gap(12.0).center_y().fill(panel()).border_sides([1.0, 0.0, 0.0, 0.0], border()).child(left.grow(1.0).min_w(0.0).shrink()).child(small(right))
}

/// The right-hand panel: every drawing in a list on top, then the selected drawing or player,
/// else the frame.
pub fn inspector(g: &Gui, k: &Kit) -> El {
    let body: Vec<El> = if g.video_shown() {
        vec![crate::video::note(g, k)]
    } else if g.tool == Tool::Camera && g.has_picture() {
        crate::camera_view::inspector(g, k)
    } else if !g.multi.is_empty() {
        many_inspector(g, k)
    } else if let Some(a) = g.selected_annotation() {
        drawing_inspector(g, a, k)
    } else if let Some(d) = g.selected_player.as_ref().and_then(|id| g.doc.detection(id)) {
        player_inspector(g, d, k)
    } else {
        frame_inspector(g, k)
    };
    let list = (!g.video_shown() && g.has_picture()).then(|| drawings_list(g, k));
    col()
        .key("inspector")
        .w(300.0)
        .h_full()
        .min_h(0.0)
        .fill(panel())
        .border_sides([0.0, 0.0, 0.0, 1.0], border())
        .children(list)
        .child(col().key("inspector-scroll").grow(1.0).min_h(0.0).scroll(ScrollSpec::default()).padding(14.0).children(body))
}

/// Drawings in the order they are seen: top layer first, and in each layer the last drawn first.
pub fn drawings_in_order(g: &Gui) -> Vec<&Annotation> {
    let mut out = Vec::new();
    for layer in [Layer::Top, Layer::OverPlayers, Layer::UnderPlayers] {
        out.extend(g.doc.annotations.iter().rev().filter(|a| a.layer == layer));
    }
    out
}

/// A short line saying what a drawing is: "Run arrow, 14 m", "Ring on (8) César Palacios".
pub fn describe_drawing(g: &Gui, a: &Annotation) -> String {
    let len = |p: [f64; 2], q: [f64; 2]| ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2)).sqrt();
    let metres = a.space == Space::Pitch;
    // The player whose feet a point is on, by line-up name when known.
    let player_at = |p: [f64; 2]| -> Option<String> {
        if !metres {
            return None;
        }
        let d = g.doc.detections.iter().filter(|d| d.class == Class::Person).filter_map(|d| d.pitch.map(|q| (d, len(p, q)))).filter(|(_, l)| *l < 1.2).min_by(|a, b| a.1.total_cmp(&b.1))?.0;
        let named = d.roster_id.as_deref().and_then(|r| g.doc.fixture.as_ref()?.player(r)).map(|(t, p)| football_notes_core::fixture::label_text("({shirtNumber}) {matchName}", t, p));
        Some(named.unwrap_or_else(|| format!("player {}", d.id)))
    };
    match &a.shape {
        Shape::Label(l) if l.text.trim().is_empty() => "Label (empty)".into(),
        Shape::Label(l) if l.on_grass && metres => format!("“{}” on the grass", l.text.trim()),
        Shape::Label(l) => format!("“{}”", l.text.trim()),
        Shape::Arrow(x) if x.head.length <= 0.0 => {
            let kind = match x.line {
                LineKind::Solid => "Line",
                LineKind::Dashed => "Dashed line",
                LineKind::Wavy => "Wavy line",
            };
            if metres { format!("{kind}, {:.0} m", len(x.start, x.end)) } else { kind.into() }
        }
        Shape::Arrow(x) => {
            let kind = match x.line {
                LineKind::Solid => "Pass",
                LineKind::Dashed => "Run",
                LineKind::Wavy => "Dribble",
            };
            if metres { format!("{kind} arrow, {:.0} m", len(x.start, x.end)) } else { format!("{kind} arrow") }
        }
        Shape::Ellipse(x) => match player_at(x.center) {
            Some(p) => format!("Ring on {p}"),
            None => "Ring".into(),
        },
        Shape::Cone(x) => match player_at(x.apex) {
            Some(p) => format!("Vision cone of {p}"),
            None => "Vision cone".into(),
        },
        Shape::Distance(x) if metres => format!("Distance {:.1} m", len(x.from, x.to)),
        Shape::Distance(_) => "Distance".into(),
        Shape::Zone(x) => match (x.kind, x.points.as_slice()) {
            (ZoneKind::Polygon, _) | (_, [] | [_]) => format!("Zone, {} corners", x.points.len()),
            (kind, [p, q, ..]) => {
                let (w, h) = ((q[0] - p[0]).abs(), (q[1] - p[1]).abs());
                let name = match kind {
                    ZoneKind::Rectangle => "Rectangle zone",
                    _ if (w - h).abs() < 0.05 * w.max(h) => "Circle zone",
                    _ => "Ellipse zone",
                };
                if metres { format!("{name}, {w:.0} × {h:.0} m") } else { name.into() }
            }
        },
        Shape::Link(x) => format!("Link, {} players", x.points.len()),
        Shape::Spotlight(x) => format!("Spotlight, {} {}", x.holes.len(), if x.holes.len() == 1 { "player" } else { "players" }),
        Shape::Freehand(_) => "Freehand".into(),
        Shape::Trail(x) => match x.line {
            football_notes_core::annotation::LineKind::Dashed => "Route trail, dashed".into(),
            _ => "Route trail".into(),
        },
    }
}

const ROW_H: f32 = 26.0;

/// Every drawing, grouped by layer: click one to select it (hidden ones too), Hide/Show on each
/// row, Up/Down keys step through the list.
fn drawings_list(g: &Gui, _k: &Kit) -> El {
    let all = drawings_in_order(g);
    let hidden = all.iter().filter(|a| a.hidden).count();
    let mut head = row().key("drawings-head").gap(8.0).center_y().child(heading("Drawings").grow(1.0)).child(small(if hidden > 0 { format!("{} · {hidden} hidden", all.len()) } else { all.len().to_string() }));
    if hidden > 0 {
        head = head.child(
            text("Show all")
                .font(rune::TextStyle::new(12.0, 600.0))
                .color(accent())
                .key("show-all")
                .role("button")
                .label("Show all")
                .on_press(|g: &mut Gui| {
                    let ids: Vec<String> = g.doc.annotations.iter().filter(|a| a.hidden).map(|a| a.id.clone()).collect();
                    let patches: Vec<Value> = ids.iter().map(|id| json!({"id": id, "patch": {"hidden": false}})).collect();
                    g.exec_quiet("update_annotations", json!({"updates": patches}));
                }),
        );
    }
    let mut list = col().key("drawings").gap(1.0);
    let mut lines = 0usize;
    for layer in [Layer::Top, Layer::OverPlayers, Layer::UnderPlayers] {
        let in_layer: Vec<&&Annotation> = all.iter().filter(|a| a.layer == layer).collect();
        if in_layer.is_empty() {
            continue;
        }
        let name = match layer {
            Layer::Top => "Top",
            Layer::OverPlayers => "Over the players",
            Layer::UnderPlayers => "Under the players",
        };
        list = list.child(small(name).pt(if lines == 0 { 0.0 } else { 4.0 }).key(format!("drawings-layer-{}", layer_key(layer))));
        lines += 1;
        for a in in_layer {
            let on = g.selected.as_deref() == Some(a.id.as_str()) || g.multi.contains(&a.id);
            let desc = describe_drawing(g, a);
            let (id, id2) = (a.id.clone(), a.id.clone());
            let was_hidden = a.hidden;
            list = list.child(
                row()
                    .key(format!("drawing-{}", a.id))
                    .role("button")
                    .label(desc.clone())
                    .h(ROW_H)
                    .px(6.0)
                    .gap(8.0)
                    .radius(4.0)
                    .center_y()
                    .fill(if on { Color { a: 0.22, ..accent() } } else { Color::TRANSPARENT })
                    .hover_fill(card_hover())
                    .help(format!("{} ({})", capitalise(a.shape.type_name()), a.id))
                    .on_press(move |g: &mut Gui| {
                        g.cancel();
                        g.tool = Tool::Select;
                        g.selected_player = None;
                        g.select(Some(id.clone()));
                    })
                    .child(dot(rgba(a.style.color), 9.0).opacity(if a.hidden { 0.35 } else { 1.0 }))
                    .child(text(desc).font(rune::TextStyle::new(12.5, if on { 600.0 } else { 400.0 })).color(if a.hidden { muted() } else { text_color() }).truncate().grow(1.0).min_w(0.0).shrink())
                    .child(
                        text(if a.hidden { "Show" } else { "Hide" })
                            .font(rune::TextStyle::new(11.5, 500.0))
                            .color(if a.hidden { accent() } else { muted() })
                            .key(format!("toggle-{}", a.id))
                            .role("button")
                            .label(if a.hidden { "Show" } else { "Hide" })
                            .px(4.0)
                            .on_press(move |g: &mut Gui| set_hidden(g, &id2, !was_hidden)),
                    ),
            );
            lines += 1;
        }
    }
    let mut body = col().key("drawings-panel").px(14.0).pt(12.0).pb(8.0).gap(6.0).border_sides([0.0, 0.0, 1.0, 0.0], border()).child(head);
    if all.is_empty() {
        body = body.child(small("Nothing drawn yet. Pick a tool on the left, or click a player.").wrap());
    } else {
        // Up to about nine rows show; more scroll.
        let h = (lines as f32 * (ROW_H + 1.0)).min(9.5 * (ROW_H + 1.0));
        body = body.child(col().key("drawings-scroll").h(h).scroll(ScrollSpec::default()).child(list));
    }
    body
}

fn layer_key(l: Layer) -> &'static str {
    match l {
        Layer::Top => "top",
        Layer::OverPlayers => "over",
        Layer::UnderPlayers => "under",
    }
}

/// Hides or shows a drawing (it stays in the document and in the list).
pub fn set_hidden(g: &mut Gui, id: &str, hidden: bool) {
    if let Some(a) = g.doc.annotations.iter_mut().find(|a| a.id == id) {
        a.hidden = hidden;
    }
    g.exec_quiet("update_annotation", json!({"id": id, "patch": {"hidden": hidden}}));
}

/// Moves the selection up or down the drawings list.
pub fn step_selection(g: &mut Gui, step: i64) -> bool {
    let ids: Vec<String> = drawings_in_order(g).iter().map(|a| a.id.clone()).collect();
    if ids.is_empty() {
        return false;
    }
    let i = match g.selected.as_ref().and_then(|s| ids.iter().position(|x| x == s)) {
        Some(i) => (i as i64 + step).clamp(0, ids.len() as i64 - 1) as usize,
        None if step > 0 => 0,
        None => ids.len() - 1,
    };
    g.selected_player = None;
    g.select(Some(ids[i].clone()));
    true
}


fn swatches(current: football_notes_core::style::Color, key: &str, apply: fn(&str) -> Value) -> El {
    let mut r = row().key(key.to_string()).gap(5.0).flex_wrap();
    for (i, h) in SWATCHES.iter().enumerate() {
        let c = hex(h);
        let on = rgba(current) == Color { a: c.a, ..rgba(current) } && (rgba(current).r - c.r).abs() < 0.01 && (rgba(current).g - c.g).abs() < 0.01 && (rgba(current).b - c.b).abs() < 0.01;
        let value = *h;
        r = r.child(
            el().key(format!("{key}-{i}"))
                .role("button")
                .label(value)
                .size(20.0, 20.0)
                .radius(10.0)
                .fill(c)
                .border(if on { 2.0 } else { 1.0 }, if on { accent() } else { border() })
                .on_press(move |g: &mut Gui| g.patch_selected(apply(value), true)),
        );
    }
    r
}

/// Keys of the number fields beside the sliders; each keeps its typing state in `Gui::numbers`.
pub const NUMBER_FIELDS: &[&str] = &["width", "opacity", "lift", "head", "radius", "font-size", "trail-fade", "direction", "spread", "length", "cone-fade", "turn-step", "grass-size", "grass-angle"];

/// How a slider and its number field show and set one value.
pub struct Number {
    pub key: &'static str,
    pub name: &'static str,
    pub value: f64,
    /// The slider's ends and step.
    pub slider: (f64, f64, f64),
    /// What may be typed: past the slider's ends, within these.
    pub limits: (f64, f64),
    pub decimals: u8,
    pub unit: &'static str,
    /// Applies a value; `true` when it is final (an undo step), false while dragging.
    pub set: fn(&mut Gui, f64, bool),
}

/// A slider with the exact number beside it: drag for a rough value, or type one and press
/// Enter (the arrow keys step it).
pub fn number_row(g: &Gui, k: &Kit, n: Number) -> El {
    let set = n.set;
    let slider = Slider::new(n.key, n.value.clamp(n.slider.0, n.slider.1) as f32)
        .range(n.slider.0 as f32..=n.slider.1 as f32)
        .step(n.slider.2 as f32)
        .value_text(String::new())
        .on_change(move |g: &mut Gui, v: f32, done: bool| set(g, v as f64, done))
        .build(k);
    let key = n.key;
    let number = NumberField::new(&g.numbers[key])
        .label(n.name)
        .range(n.limits.0..=n.limits.1)
        .step(n.slider.2)
        .decimals(n.decimals)
        .allow_empty(false)
        .controlled_value(Some(n.value))
        .suffix(n.unit)
        .on_edit(move |g: &mut Gui| g.numbers.get_mut(key).expect("a number field's state"))
        // Enter applies the number and leaves the field (leaving commits it), so Ctrl+Z after
        // it undoes the change to the drawing rather than the typing.
        .on_key(|_: &mut Gui, ev: &rune::KeyEvent, tx: &mut Tx| {
            if matches!(ev.key, rune::Key::Enter) {
                tx.blur();
                return true;
            }
            false
        })
        .on_commit(move |g: &mut Gui, v: Option<f64>| {
            if let Some(v) = v {
                set(g, v, true);
            }
        })
        .build(k)
        .key(format!("{key}-number"))
        .w(84.0);
    field(&format!("f-{key}"), n.name, row().gap(8.0).center_y().child(slider.grow(1.0).min_w(0.0)).child(number))
}

/// The angle a vision cone looks at or text on the grass reads along, and its field.
fn angle_of(a: &Annotation) -> Option<(f64, &'static str)> {
    match &a.shape {
        Shape::Cone(c) => Some((c.direction, "direction")),
        Shape::Label(l) if l.on_grass => Some((l.angle_deg, "angle_deg")),
        _ => None,
    }
}

/// ↺ / ↻ by a typed step, and Turn around, for the selected cone or text on the grass. Keys
/// `{prefix}-left`, `{prefix}-right`, `{prefix}-back`.
fn turn_row(g: &Gui, k: &Kit, pitch: bool, prefix: &str) -> El {
    // On the pitch angles go from +x towards the far touchline, anticlockwise as the main camera
    // sees it; on the screen y points down, so they go clockwise.
    let sign = if pitch { 1.0 } else { -1.0 };
    // `by` steps (+1 anticlockwise, -1 clockwise), or `by` degrees when `whole` (Turn around).
    let turn = |by: f64, whole: bool| {
        move |g: &mut Gui| {
            let step = if whole { by } else { by * sign * g.turn_step };
            if let Some((now, field)) = g.selected_annotation().and_then(angle_of) {
                g.patch_selected(json!({field: round((now + step).rem_euclid(360.0), 1)}), true);
            }
        }
    };
    let step = NumberField::new(&g.numbers["turn-step"])
        .label("Turn by")
        .range(0.1..=180.0)
        .step(1.0)
        .decimals(1)
        .allow_empty(false)
        .controlled_value(Some(g.turn_step))
        .suffix(" °")
        .on_edit(|g: &mut Gui| g.numbers.get_mut("turn-step").expect("the step field"))
        .on_key(|_: &mut Gui, ev: &rune::KeyEvent, tx: &mut Tx| {
            if matches!(ev.key, rune::Key::Enter) {
                tx.blur();
                return true;
            }
            false
        })
        .on_commit(|g: &mut Gui, v: Option<f64>| {
            if let Some(v) = v {
                g.turn_step = v;
            }
        })
        .build(k)
        .key("turn-step-number")
        .w(76.0);
    row()
        .key(format!("{prefix}-turn"))
        .gap(6.0)
        .center_y()
        .child(Button::new("↺").on_press(turn(1.0, false)).help("Turn it anticlockwise by the degrees beside it").build(k).key(format!("{prefix}-left")))
        .child(Button::new("↻").on_press(turn(-1.0, false)).help("Turn it clockwise by the degrees beside it").build(k).key(format!("{prefix}-right")))
        .child(step)
        .child(Button::new("Turn around").on_press(turn(180.0, true)).build(k).key(format!("{prefix}-back")))
}

/// A vision cone's direction, spread, length and fade, with buttons to turn it.
fn cone_controls(g: &Gui, x: &football_notes_core::annotation::Cone, pitch: bool, k: &Kit) -> Vec<El> {
    // On the pitch angles go from +x towards the far touchline, anticlockwise as the main camera
    // sees it; on the screen y points down, so they go clockwise.
    vec![
        number_row(
            g,
            k,
            Number {
                key: "direction",
                name: "Rotation",
                value: round(x.direction.rem_euclid(360.0), 1),
                slider: (0.0, 360.0, 5.0),
                limits: (-360.0, 720.0),
                decimals: 1,
                unit: " °",
                set: |g, v, done| g.patch_selected(json!({"direction": round(v.rem_euclid(360.0), 1)}), done),
            },
        ),
        turn_row(g, k, pitch, "cone"),
        small(if pitch { "Rotation: type the angle (0° looks at the right-hand goal, 90° at the far touchline), or turn it by the step beside ↺ ↻, or drag the dot at its far end." } else { "Rotation: type the angle (0° looks right, 90° down), or turn it by the step beside ↺ ↻, or drag the dot at its far end." }).wrap().key("cone-hint"),
        number_row(
            g,
            k,
            Number { key: "spread", name: "Spread", value: x.spread, slider: (10.0, 180.0, 5.0), limits: (5.0, 350.0), decimals: 0, unit: " °", set: |g, v, done| g.patch_selected(json!({"spread": v.round()}), done) },
        ),
        number_row(
            g,
            k,
            Number {
                key: "length",
                name: "Length",
                value: x.length,
                slider: if pitch { (2.0, 40.0, 0.5) } else { (20.0, 1000.0, 10.0) },
                limits: if pitch { (0.5, 120.0) } else { (5.0, 5000.0) },
                decimals: if pitch { 1 } else { 0 },
                unit: if pitch { " m" } else { " px" },
                set: |g, v, done| g.patch_selected(json!({"length": round(v, 1)}), done),
            },
        ),
        number_row(
            g,
            k,
            Number {
                key: "cone-fade",
                name: "Fade",
                value: (x.fade * 100.0).round(),
                slider: (0.0, 100.0, 5.0),
                limits: (0.0, 100.0),
                decimals: 0,
                unit: " %",
                set: |g, v, done| g.patch_selected(json!({"fade": round(v / 100.0, 2)}), done),
            },
        ),
    ]
}

fn round(v: f64, decimals: i32) -> f64 {
    let p = 10f64.powi(decimals);
    (v * p).round() / p
}

fn drawing_inspector(g: &Gui, a: &Annotation, k: &Kit) -> Vec<El> {
    let kind = a.shape.type_name();
    let pitch = a.space == Space::Pitch;
    let title = match &a.shape {
        Shape::Cone(_) => "Vision cone".to_string(),
        Shape::Label(l) if l.on_grass && pitch => "Text on the grass".to_string(),
        _ => capitalise(kind),
    };
    let mut out = vec![row().key("sel-head").gap(8.0).pb(12.0).center_y().child(text(title).font(rune::TextStyle::new(15.0, 600.0)).color(text_color()).grow(1.0)).child(small(a.id.clone()))];
    // Style.
    let grass = matches!(&a.shape, Shape::Label(l) if l.on_grass) && pitch;
    let mut style = Vec::new();
    if !grass {
        style.push(field("f-color", "Colour", swatches(a.style.color, "color", |h| json!({"style": {"color": h}}))));
    }
    let (lo, hi, step) = match (&a.shape, pitch) {
        (Shape::Arrow(_) | Shape::Trail(_), true) => (0.05, 1.0, 0.01),
        (_, true) => (0.04, 0.6, 0.01),
        (_, false) => (1.0, 24.0, 0.5),
    };
    if !matches!(a.shape, Shape::Label(_) | Shape::Spotlight(_)) {
        style.push(number_row(
            g,
            k,
            Number {
                key: "width",
                name: "Width",
                value: a.style.width,
                slider: (lo, hi, step),
                // A cone's sides may be left out (0).
                limits: match (matches!(a.shape, Shape::Cone(_)), pitch) {
                    (true, _) => (0.0, if pitch { 5.0 } else { 200.0 }),
                    (false, true) => (0.01, 5.0),
                    (false, false) => (0.5, 200.0),
                },
                decimals: if pitch { 2 } else { 1 },
                unit: if pitch { " m" } else { " px" },
                set: |g, v, done| g.patch_selected(json!({"style": {"width": round(v, 2)}}), done),
            },
        ));
    }
    style.push(number_row(
        g,
        k,
        Number {
            key: "opacity",
            name: "Opacity",
            value: (a.style.opacity * 100.0).round(),
            slider: (10.0, 100.0, 5.0),
            limits: (0.0, 100.0),
            decimals: 0,
            unit: " %",
            set: |g, v, done| g.patch_selected(json!({"style": {"opacity": round(v / 100.0, 2)}}), done),
        },
    ));
    // (A vision cone lies flat on the grass, with no shadow.)
    style.extend((!matches!(a.shape, Shape::Cone(_))).then(|| {
        Checkbox::new(a.style.shadow)
            .label("Shadow")
            .on_toggle(|g: &mut Gui| {
                let on = g.selected_annotation().is_some_and(|a| a.style.shadow);
                g.patch_selected(json!({"style": {"shadow": !on}}), true);
            })
            .build(k)
            .key("f-shadow")
    }));
    if matches!(a.shape, Shape::Zone(_)) {
        style.push(field("f-fill", "Fill", swatches(a.style.fill.unwrap_or(a.style.color), "fill", |h| json!({"style": {"fill": format!("{h}55")}}))));
    }
    out.push(section("s-style", "Style", style));

    // Shape.
    let mut shape = Vec::new();
    match &a.shape {
        Shape::Arrow(x) => {
            let i = match x.line {
                LineKind::Solid => 0,
                LineKind::Dashed => 1,
                LineKind::Wavy => 2,
            };
            shape.push(field(
                "f-line",
                "Line",
                SegmentedControl::new(&["Pass", "Run", "Dribble"], Some(i))
                    .on_pick(|g: &mut Gui, i: usize, _: &mut Tx| g.patch_selected(json!({"line": (["solid", "dashed", "wavy"][i])}), true))
                    .build(k),
            ));
            if pitch {
                shape.push(number_row(
                    g,
                    k,
                    Number { key: "lift", name: "Lift", value: x.lift, slider: (0.0, 10.0, 0.5), limits: (0.0, 40.0), decimals: 1, unit: " m", set: |g, v, done| g.patch_selected(json!({"lift": round(v, 2)}), done) },
                ));
            }
            shape.push(number_row(
                g,
                k,
                Number {
                    key: "head",
                    name: "Head",
                    value: x.head.length,
                    slider: (0.0, 8.0, 0.25),
                    limits: (0.0, 20.0),
                    decimals: 2,
                    unit: " ×",
                    set: |g, v, done| g.patch_selected(json!({"head": {"length": round(v, 2)}}), done),
                },
            ));
            shape.push(
                Button::new(if x.controls.is_empty() { "Add a bend" } else { "Make straight" })
                    .on_press(|g: &mut Gui| {
                        let Some(Shape::Arrow(x)) = g.selected_annotation().map(|a| a.shape.clone()) else { return };
                        let controls = if x.controls.is_empty() { json!([[(x.start[0] + x.end[0]) / 2.0 + (x.end[1] - x.start[1]) * 0.15, (x.start[1] + x.end[1]) / 2.0 - (x.end[0] - x.start[0]) * 0.15]]) } else { json!([]) };
                        g.patch_selected(json!({"controls": controls}), true);
                    })
                    .build(k)
                    .key("f-bend"),
            );
        }
        Shape::Ellipse(x) => shape.push(number_row(
            g,
            k,
            Number {
                key: "radius",
                name: "Radius",
                value: x.radius,
                slider: if pitch { (0.3, 6.0, 0.05) } else { (5.0, 200.0, 1.0) },
                limits: if pitch { (0.05, 40.0) } else { (1.0, 2000.0) },
                decimals: if pitch { 2 } else { 0 },
                unit: if pitch { " m" } else { " px" },
                set: |g, v, done| g.patch_selected(json!({"radius": round(v, 2)}), done),
            },
        )),
        Shape::Cone(x) => shape.extend(cone_controls(g, x, pitch, k)),
        Shape::Label(x) => {
            shape.push(
                TextInput::new(&g.label_text)
                    .placeholder("Text")
                    .on_edit(|g: &mut Gui| &mut g.label_text)
                    .on_submit(|g: &mut Gui, _: &mut Tx| {
                        let t = g.label_text.text.clone();
                        g.patch_selected(json!({"text": t}), true);
                    })
                    .build(k)
                    .key("f-text"),
            );
            shape.push(small("Press Enter to apply."));
            if pitch {
                shape.push(
                    Checkbox::new(x.on_grass)
                        .label("On the grass")
                        .on_toggle(|g: &mut Gui| {
                            let on = matches!(g.selected_annotation().map(|a| &a.shape), Some(Shape::Label(l)) if l.on_grass);
                            g.patch_selected(json!({"on_grass": !on}), true);
                        })
                        .build(k)
                        .key("f-grass"),
                );
            }
            if x.on_grass && pitch {
                shape.push(number_row(
                    g,
                    k,
                    Number { key: "grass-size", name: "Size", value: x.grass_size, slider: (0.5, 8.0, 0.1), limits: (0.1, 40.0), decimals: 1, unit: " m", set: |g, v, done| g.patch_selected(json!({"grass_size": round(v, 2)}), done) },
                ));
                shape.push(number_row(
                    g,
                    k,
                    Number {
                        key: "grass-angle",
                        name: "Rotation",
                        value: round(x.angle_deg.rem_euclid(360.0), 1),
                        slider: (0.0, 360.0, 5.0),
                        limits: (-360.0, 720.0),
                        decimals: 1,
                        unit: " °",
                        set: |g, v, done| g.patch_selected(json!({"angle_deg": round(v.rem_euclid(360.0), 1)}), done),
                    },
                ));
                shape.push(turn_row(g, k, pitch, "grass"));
                shape.push(small("0° reads towards the right-hand goal, 90° towards the far touchline. Or drag the dot beside it; drag the other dot to move it.").wrap().key("grass-hint"));
            } else {

                shape.push(field(
                    "f-frame",
                    "Frame",
                    SegmentedControl::new(&["Underline", "Box"], Some(if x.frame == LabelFrame::Underline { 0 } else { 1 }))
                        .on_pick(|g: &mut Gui, i: usize, _: &mut Tx| g.patch_selected(json!({"frame": (["underline", "box"][i])}), true))
                        .build(k),
                ));
                shape.push(number_row(
                    g,
                    k,
                    Number {
                        key: "font-size",
                        name: "Size",
                        value: a.style.font.size,
                        slider: (12.0, 64.0, 1.0),
                        limits: (4.0, 400.0),
                        decimals: 1,
                        unit: if pitch { " m" } else { " px" },
                        set: |g, v, done| g.patch_selected(json!({"style": {"font": {"size": round(v, 1)}}}), done),
                    },
                ));
            }
            // One dropdown: the fonts in use and a few suggestions, or any other name typed in.
            let family = a.style.font.family.clone();
            let fonts = font_choices(g, &family);
            shape.push(field(
                "f-font",
                "Font",
                Button::new(format!("{family}  ▾"))
                    .on_press(move |_: &mut Gui, tx: &mut Tx| {
                        let menu = PopupMenu::picker(fonts.iter().map(|f| (f.clone(), f.clone())), &family)
                            .separator()
                            .item(PopupItem::new(GOOGLE_FONT, "Google Font…"))
                            .item(PopupItem::new(OTHER_FONT, "Font on this computer…"));
                        tx.popup_menu(menu, "f-font-pick", |g: &mut Gui, picked, _| pick_font(g, picked));
                    })
                    .help("Any installed font or Google Fonts name; Google Fonts download once, on first use")
                    .build(k)
                    .key("f-font-pick"),
            ));
            if let Some(source) = g.font_custom {
                let google = source == crate::state::CustomFont::Google;
                shape.push(small(if google { "A family name from fonts.google.com, as \"Barlow Condensed\". Enter downloads it once." } else { "The name of a font installed on this computer. Enter applies it." }).wrap());
                shape.push(
                    TextInput::new(&g.font_family)
                        .placeholder(if google { "Google Fonts family" } else { "Font name" })
                        .on_edit(|g: &mut Gui| &mut g.font_family)
                        .on_submit(|g: &mut Gui, _: &mut Tx| submit_font(g))
                        .build(k)
                        .key("f-font-name"),
                );
            }
            shape.push(field("f-text-color", "Text", swatches(a.style.text_color, "text-color", |h| json!({"style": {"text_color": h}}))));
        }
        Shape::Trail(x) => shape.extend(crate::clip_view::trail_controls(g, x, k)),
        _ => {}
    }
    if !shape.is_empty() {
        out.push(section("s-shape", "Shape", shape));
    }
    out.extend(crate::clip_view::follow_section(g, a, k));

    // Layer and order.
    let layer = match a.layer {
        Layer::UnderPlayers => 0,
        Layer::OverPlayers => 1,
        Layer::Top => 2,
    };
    out.push(section(
        "s-layer",
        "Layer",
        [
            SegmentedControl::new(&["Under", "Over", "Top"], Some(layer))
                .on_pick(|g: &mut Gui, i: usize, _: &mut Tx| g.patch_selected(json!({"layer": (["under_players", "over_players", "top"][i])}), true))
                .build(k)
                .key("f-layer"),
            row()
                .key("order")
                .gap(6.0)
                .child(Button::new("Backward").on_press(|g: &mut Gui| reorder(g, -1)).build(k).key("backward"))
                .child(Button::new("Forward").on_press(|g: &mut Gui| reorder(g, 1)).build(k).key("forward")),
        ],
    ));
    let hidden = a.hidden;
    let mut actions = vec![
        Button::new(if hidden { "Show" } else { "Hide" })
            .on_press(move |g: &mut Gui| {
                if let Some(id) = g.selected.clone() {
                    set_hidden(g, &id, !hidden);
                }
            })
            .help("Hidden drawings stay in the list and the project but are not drawn or exported")
            .build(k)
            .key("hide"),
        Button::new("Delete").on_press(delete_selected).help("Delete").build(k).key("delete"),
    ];
    let style_row = row()
        .key("style-copy")
        .gap(6.0)
        .child(Button::new("Copy style").on_press(crate::styles::copy).help("Ctrl+Shift+C: this drawing's colour, width, opacity, text and shadow, to paste on others").build(k).key("copy-style"))
        .child(Button::new("Paste style").disabled(g.copied_style.is_none()).on_press(crate::styles::paste).help("Ctrl+Shift+V: the copied style on the selected drawings").build(k).key("paste-style"));
    if g.gallery.is_some() {
        actions.push(
            Button::new(format!("Use as house {kind} style"))
                .on_press(|g: &mut Gui| {
                    let Some(a) = g.selected_annotation() else { return };
                    let kind = a.shape.type_name().to_string();
                    let style = serde_json::to_value(&a.style).unwrap_or_default();
                    g.exec("set_house_style", json!({"styles": {kind: style}}), None);
                })
                .help("New drawings of this type in every picture of the gallery start with this style")
                .build(k)
                .key("house-style"),
        );
    }
    actions.insert(0, style_row);
    out.push(section("s-actions", "Actions", actions));
    out
}

const OTHER_FONT: &str = "__other";
const GOOGLE_FONT: &str = "__google";

/// Enter in the font name field: a Google Font downloads first (an unknown name says so and
/// keeps the field open), then the label uses it.
#[cfg(test)]
pub fn submit_font_for_test(g: &mut Gui) {
    submit_font(g)
}

fn submit_font(g: &mut Gui) {
    let f = g.font_family.text.trim().to_string();
    if f.is_empty() {
        return;
    }
    match g.font_custom {
        Some(crate::state::CustomFont::Google) => g.exec(
            "install_font",
            json!({"family": f}),
            Some(Box::new(|g: &mut Gui, v: &Value| {
                let family = v["family"].as_str().unwrap_or_default().to_string();
                g.font_custom = None;
                g.patch_selected(json!({"style": {"font": {"family": family}}}), true);
            })),
        ),
        _ => {
            g.font_custom = None;
            g.patch_selected(json!({"style": {"font": {"family": f}}}), true);
        }
    }
}

/// Suggested label fonts.
const FONTS: [&str; 6] = ["Barlow Condensed", "Oswald", "Roboto Condensed", "Bebas Neue", "Segoe UI", "Times New Roman"];

/// The font list: `current`, the families other drawings use, then the suggestions.
pub fn font_choices(g: &Gui, current: &str) -> Vec<String> {
    let mut out = vec![current.to_string()];
    for a in &g.doc.annotations {
        out.push(a.style.font.family.clone());
    }
    out.extend(FONTS.iter().map(|f| f.to_string()));
    out.extend(football_notes_api::fonts::downloaded());
    let mut seen = std::collections::HashSet::new();
    out.retain(|f| !f.is_empty() && seen.insert(f.clone()));
    out
}

pub fn pick_font(g: &mut Gui, picked: Option<&str>) {
    match picked {
        Some(OTHER_FONT) => g.font_custom = Some(crate::state::CustomFont::Installed),
        Some(GOOGLE_FONT) => {
            g.font_custom = Some(crate::state::CustomFont::Google);
            g.font_family = rune::TextEdit::new("");
        }
        Some(f) => {
            g.font_custom = None;
            g.patch_selected(json!({"style": {"font": {"family": f}}}), true);
        }
        None => {}
    }
}

pub fn reorder(g: &mut Gui, step: i64) {
    let Some(id) = g.selected.clone() else { return };
    let Some(i) = g.doc.annotations.iter().position(|a| a.id == id) else { return };
    let to = (i as i64 + step).clamp(0, g.doc.annotations.len() as i64 - 1) as usize;
    if to != i {
        g.exec_quiet("reorder_annotation", json!({"id": id, "index": to}));
    }
}

pub fn delete_selected(g: &mut Gui) {
    if g.tool == Tool::Camera {
        crate::camera_view::delete_selected(g);
        return;
    }
    if !g.multi.is_empty() {
        let ids = g.multi.clone();
        crate::context_menu::delete_many(g, &ids);
        return;
    }
    if let Some(id) = g.selected.take() {
        g.exec_quiet("delete_annotation", json!({"id": id}));
    }
}

/// Several drawings selected together: what they are, and what can be done to all of them.
fn many_inspector(g: &Gui, k: &Kit) -> Vec<El> {
    let n = g.multi.len();
    let lines: Vec<El> = g.multi.iter().filter_map(|id| g.doc.annotation(id)).enumerate().map(|(i, a)| small(describe_drawing(g, a)).truncate().key(format!("many-{i}"))).collect();
    let mut actions = Vec::new();
    if crate::context_menu::can_join(g) {
        actions.push(Button::new("Join into one link").on_press(|g: &mut Gui| crate::context_menu::join_links(g)).help("One link through all their players; ends on the same player join there").build(k).key("join-links"));
    }
    for (label, id, help) in [("Copy", "copy", "Ctrl+C"), ("Duplicate", "duplicate", "Ctrl+D"), ("Hide", "hide", "They stay in the project"), ("Delete", "delete", "Delete")] {
        actions.push(Button::new(label).on_press(move |g: &mut Gui| crate::context_menu::many_action(g, id)).help(help).build(k).key(format!("many-{id}")));
    }
    if g.copied_style.is_some() {
        actions.insert(0, Button::new(format!("Paste style on all {n}")).on_press(crate::styles::paste).help("Ctrl+Shift+V: the copied colour, width, opacity and text on every selected drawing").build(k).key("many-paste-style"));
    }
    vec![
        section("s-many", &format!("{n} drawings selected"), lines),
        section("s-many-actions", "Actions", actions),
        small("Drag one to move them all. Shift-click a drawing to add or remove it; Esc deselects.").wrap().key("many-hint"),
    ]
}

fn player_inspector(g: &Gui, d: &football_notes_core::players::Detection, k: &Kit) -> Vec<El> {
    let team = d.team.as_ref().and_then(|t| g.doc.teams.iter().find(|x| &x.id == t));
    let mut info = vec![row()
        .key("player-head")
        .gap(8.0)
        .center_y()
        .child(dot(team.and_then(|t| t.kit.first().copied()).map(rgba).unwrap_or(muted()), 12.0))
        .child(label(format!("Player {}", d.id)).grow(1.0))
        .child(small(if d.locked { "fixed by hand" } else { "automatic" }))
        .child(
            Button::new("Done")
                .on_press(|g: &mut Gui| {
                    g.selected_player = None;
                    g.roster_open = None;
                })
                .help("Finish with this player (Esc, or click empty grass)")
                .build(k)
                .key("player-done"),
        )];
    info.push(small("Esc or a click on empty grass finishes; click another player to switch.").wrap());
    if let Some(p) = d.pitch {
        info.push(small(format!("On the pitch at {:.1}, {:.1} m", p[0], p[1])));
    }
    let mut teams = Vec::new();
    for t in &g.doc.teams {
        let id = t.id.clone();
        let pid = d.id.clone();
        let name = if t.name.is_empty() { format!("Team {}", t.id) } else { t.name.clone() };
        teams.push(
            Button::new(name)
                .leading(dot(t.kit.first().copied().map(rgba).unwrap_or(muted()), 10.0))
                .pressed(d.team.as_deref() == Some(t.id.as_str()) && d.role == Role::Outfield)
                .on_press(move |g: &mut Gui| g.exec_quiet("assign_player", json!({"id": pid, "team": id, "role": "outfield"})))
                .build(k)
                .key(format!("team-{}", t.id)),
        );
    }
    let roles = [("goalkeeper", "Goalkeeper"), ("referee", "Referee"), ("other", "Not a player")];
    for (role, name) in roles {
        let pid = d.id.clone();
        let team = d.team.clone();
        teams.push(
            Button::new(name)
                .on_press(move |g: &mut Gui| g.exec_quiet("assign_player", json!({"id": pid, "role": role, "team": if role == "goalkeeper" { team.clone() } else { None }})))
                .build(k)
                .key(format!("role-{role}")),
        );
    }
    let pid = d.id.clone();
    let quick = vec![
        Button::new("Ring")
            .on_press(move |g: &mut Gui| {
                let Some(d) = g.doc.detection(&pid) else { return };
                let foot = d.foot;
                if let Some(args) = crate::edit::build(Tool::Ring, &[foot, foot], &g.doc) {
                    g.exec("add_annotation", args, Some(Box::new(crate::state::select_new)));
                }
            })
            .build(k)
            .key("quick-ring"),
        Button::new("Name…")
            .on_press(|g: &mut Gui| {
                let Some(d) = g.selected_player.as_ref().and_then(|id| g.doc.detection(id)) else { return };
                if d.roster_id.is_some() {
                    let id = d.id.clone();
                    g.exec("label_player", json!({"id": id}), Some(Box::new(crate::state::select_new)));
                    return;
                }
                g.name_dialog = Some(crate::state::NameDialog { target: d.foot, player: Some(d.id.clone()), text: rune::TextEdit::new(""), edit: None, grass: false });
            })
            .build(k)
            .key("quick-name"),
    ];
    let mut out = vec![section("s-player", "Player", info)];
    out.extend(crate::clip_view::track_section(g, d, k));
    out.extend(crate::match_view::roster_section(g, d, k));
    out.push(section("s-team", "Team", [col().key("team-buttons").gap(6.0).children(teams)]));
    out.push(section("s-quick", "Draw", [row().key("quick").gap(6.0).children(quick)]));
    out
}

fn frame_inspector(g: &Gui, k: &Kit) -> Vec<El> {
    if !g.has_picture() {
        return vec![section("s-start", "Start", [small("Open a frame image, a video, a project or a gallery, or drop one on the window.").wrap()])];
    }
    let people = g.doc.detections.iter().filter(|d| d.class == Class::Person).count();
    let mut frame = vec![
        Button::new(if g.calibrated() { "Find the camera again" } else { "Find the camera" })
            .on_press(|g: &mut Gui| g.exec("calibrate", json!({}), None))
            .build(k)
            .key("calibrate"),
        Button::new(if people > 0 { "Find players again" } else { "Find players" })
            .disabled(!g.calibrated())
            .on_press(|g: &mut Gui| g.exec("detect_players", json!({}), None))
            .help("Finds people and the ball, masks them and splits them into teams")
            .build(k)
            .key("detect"),
    ];
    if !g.calibrated() {
        frame.push(small("Without the camera, drawings are flat on the screen.").wrap());
    }
    let first = match &g.doc.clip {
        // A clip found the camera and the players in every frame when it was made.
        Some(c) => section(
            "s-clip",
            "Clip",
            [
                small(format!("{} frames, {:.1} s, from video frame {}. Space plays it; , and . step one frame.", c.len(), c.len() as f64 / c.fps, c.from)).wrap(),
                small("Drawings stay on the grass as the camera moves. A ring, label or spotlight put on a player follows them, and arrow ends, link points and zone corners put on players follow those players. Select a drawing to paint a player's route behind them, or to move it to another player where the tracking swapped two.").wrap(),
                small("Tracking wrong somewhere? Click the player (I shows every id): their Tracking section joins tracks that are one player, or swaps two from that frame.").wrap(),
            ]
            .into_iter()
            .chain(crate::clip_view::fixes_list(g, k))
            .collect::<Vec<_>>(),
        ),
        None => section("s-frame", "Frame", frame),
    };
    let mut out = vec![first, crate::match_view::match_section(g, k)];
    if people > 0 {
        out.push(section("s-players", "Players", players_list(g)));
    }
    out
}

fn players_list(g: &Gui) -> Vec<El> {
    let mut rows = Vec::new();
    for t in &g.doc.teams {
        let n = g.doc.detections.iter().filter(|d| d.team.as_deref() == Some(t.id.as_str())).count();
        rows.push(row().key(format!("team-sum-{}", t.id)).gap(8.0).center_y().child(dot(t.kit.first().copied().map(rgba).unwrap_or(muted()), 10.0)).child(label(if t.name.is_empty() { format!("Team {}", t.id) } else { t.name.clone() }).grow(1.0)).child(small(n.to_string())));
    }
    let mut list = col().key("people").gap(2.0);
    for d in g.doc.detections.iter().filter(|d| d.class == Class::Person) {
        let colour = d.team.as_ref().and_then(|t| g.doc.teams.iter().find(|x| &x.id == t)).and_then(|t| t.kit.first().copied()).map(rgba).unwrap_or(muted());
        let role = match d.role {
            Role::Goalkeeper => "goalkeeper",
            Role::Referee => "referee",
            Role::Other => "other",
            _ => "",
        };
        let id = d.id.clone();
        let hover = d.id.clone();
        let name = crate::match_view::player_name(g, d);
        let lit = g.hover_player.as_deref() == Some(d.id.as_str()) || g.selected_player.as_deref() == Some(d.id.as_str());
        list = list.child(
            row()
                .key(format!("person-{}", d.id))
                .role("button")
                .label(name.clone().unwrap_or_else(|| d.id.clone()))
                .h(24.0)
                .px(6.0)
                .gap(8.0)
                .radius(4.0)
                .center_y()
                .fill(if lit { card_hover() } else { Color::TRANSPARENT })
                .hover_fill(card_hover())
                .on_hover_change(move |g: &mut Gui, inside: bool, _: &mut Tx| {
                    if inside {
                        g.hover_player = Some(hover.clone());
                        g.hover_from_list = true;
                    } else if g.hover_from_list && g.hover_player.as_deref() == Some(hover.as_str()) {
                        g.hover_player = None;
                    }
                })
                .on_press(move |g: &mut Gui| {
                    g.select(None);
                    g.selected_player = Some(id.clone());
                })
                .child(dot(colour, 9.0))
                .child(small(d.id.clone()).w(30.0))
                .child(match &name {
                    Some(n) => label(n.clone()).grow(1.0).min_w(0.0).truncate(),
                    None => small(role).grow(1.0),
                })
                .child(small(if name.is_some() && !role.is_empty() { role } else if d.locked { "fixed" } else { "" })),
        );
    }
    rows.push(small("Hover a row to see who it is in the picture; click to name them or change their team.").wrap());
    rows.push(list);
    rows
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

/// The dialog the label tool opens: the label's text, with names already used offered.
pub fn name_dialog(g: &Gui, k: &Kit) -> Option<El> {
    let d = g.name_dialog.as_ref()?;
    let mut used: Vec<String> = g.doc.annotations.iter().filter_map(|a| if let Shape::Label(l) = &a.shape { Some(l.text.clone()) } else { None }).collect();
    used.sort();
    used.dedup();
    let mut suggestions = row().key("name-used").gap(6.0).flex_wrap();
    for (i, n) in used.iter().take(12).enumerate() {
        let name = n.clone();
        suggestions = suggestions.child(Button::new(n.clone()).on_press(move |g: &mut Gui| crate::viewport::place_label(g, name.clone())).build(k).key(format!("used-{i}")));
    }
    // With a match, the line-up: a click says who the player is and labels them.
    let choices = d.player.as_deref().map(|p| crate::match_view::name_choices(g, p)).unwrap_or_default();
    let mut lineup = row().key("name-lineup").gap(6.0).flex_wrap();
    for (text, rid) in choices.iter().take(30) {
        let key = format!("lineup-{rid}");
        let (rid, pid) = (rid.clone(), d.player.clone().unwrap_or_default());
        lineup = lineup.child(
            Button::new(text.clone())
                .on_press(move |g: &mut Gui| {
                    g.name_dialog = None;
                    g.exec_quiet("assign_player", json!({"id": pid, "roster_id": rid}));
                    g.exec("label_player", json!({"id": pid}), Some(Box::new(crate::state::select_new)));
                })
                .build(k)
                .key(key),
        );
    }
    let title = match (&d.edit, &d.player) {
        _ if d.grass => "Text on the grass".into(),
        (Some(_), _) => "Edit the label's text".into(),
        (None, Some(p)) => format!("Name player {p}"),
        (None, None) => "Label text".into(),
    };
    let card = col()
        .key("name-card")
        .w(if choices.is_empty() { 380.0 } else { 520.0 })
        .padding(18.0)
        .gap(10.0)
        .radius(10.0)
        .fill(card())
        .border(1.0, border())
        .child(label(title))
        .children((!choices.is_empty()).then(|| small("From the line-up:")))
        .children((!choices.is_empty()).then_some(lineup))
        .child(small(if d.grass { "Painted flat on the pitch, as PRESS or 1v1. Enter places it." } else if d.edit.is_some() { "Enter saves it." } else if choices.is_empty() { "For example (10) K. Mbappé. Enter places it." } else { "Or type the text. Enter places it." }))
        .child(
            TextInput::new(&d.text)
                .placeholder(if d.grass { "PRESS" } else { "(10) K. Mbappé" })
                .on_edit(|g: &mut Gui| &mut g.name_dialog.as_mut().expect("dialog open").text)
                .on_submit(|g: &mut Gui, _: &mut Tx| {
                    let t = g.name_dialog.as_ref().map(|d| d.text.text.clone()).unwrap_or_default();
                    crate::viewport::place_label(g, t);
                })
                .build(k)
                .key("name-input"),
        )
        .children((!used.is_empty() && d.edit.is_none()).then_some(suggestions))
        .child(
            row()
                .key("name-actions")
                .gap(6.0)
                .justify_end()
                .child(Button::new("Cancel").on_press(|g: &mut Gui| g.name_dialog = None).build(k).key("name-cancel"))
                .child(
                    Button::new(if d.edit.is_some() { "Save" } else { "Place" })
                        .on_press(|g: &mut Gui| {
                            let t = g.name_dialog.as_ref().map(|d| d.text.text.clone()).unwrap_or_default();
                            crate::viewport::place_label(g, t);
                        })
                        .build(k)
                        .key("name-place"),
                ),
        );
    Some(el().key("name-dialog").absolute(0.0, 0.0).w_full().h_full().center().fill(Color { r: 0.0, g: 0.0, b: 0.0, a: 0.45 }).child(card.modal(true, |g: &mut Gui| g.name_dialog = None)))
}

