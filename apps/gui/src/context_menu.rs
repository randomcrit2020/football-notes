//! Right-click menus over the picture: what is under the pointer, and what can be done to it.
//! A drawing (edit its text, hide, duplicate, layer, order, delete), a player (name, ring,
//! team), a hand fix in the Camera tool (delete or put back), or empty space (the view).
//! Right-click during a multi-click drawing finishes it instead.

use football_notes_core::annotation::{Layer, Shape, Space};
use football_notes_render::hit;
use rune::{PointerEvent, PopupItem, PopupMenu, Tx};
use serde_json::json;

use crate::camera_view::{self, Grab};
use crate::edit::{self, Px, Tool};
use crate::state::{Gesture, Gui, NameDialog, ViewMap, select_new};

/// What a right-click landed on.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Drawing(String),
    Player(String),
    /// Camera tool: what is under the pointer, and the hand fix it is, if one.
    Camera(Grab, Option<Grab>),
    Empty,
}

/// Pointer distance (viewport points) that counts as on a drawing.
const GRAB: f32 = 9.0;

/// What is at frame point `p`.
pub fn target_at(g: &Gui, p: Px, scale: f32) -> Target {
    if g.tool == Tool::Camera {
        return match camera_view::target_at(g, p, scale) {
            Some((grab, fix)) => Target::Camera(grab, fix),
            None => Target::Empty,
        };
    }
    if let Some(id) = drawing_at(g, p, scale) {
        return Target::Drawing(id);
    }
    match edit::Mapping::new(&g.doc).player_at(p) {
        Some(d) => Target::Player(d.id.clone()),
        None => Target::Empty,
    }
}

/// The drawing under `p`: the selected one's handles first, then any drawing.
pub fn drawing_at(g: &Gui, p: Px, scale: f32) -> Option<String> {
    let reach = (GRAB / scale) as f64;
    if let Some(a) = g.selected_annotation()
        && edit::handles(a, &g.doc).iter().any(|(_, h)| ((h[0] - p[0]).powi(2) + (h[1] - p[1]).powi(2)).sqrt() <= reach)
    {
        return Some(a.id.clone());
    }
    hit::hit_test(g.groups.iter(), nalgebra::Point2::new(p[0], p[1]), reach).map(str::to_string)
}

/// Secondary press on the picture.
pub fn open(g: &mut Gui, e: PointerEvent, tx: &mut Tx) {
    if !g.has_picture() {
        return;
    }
    match &g.gesture {
        Some(Gesture::Draw { tool, .. }) if tool.is_multi_click() => {
            g.finish_points();
            return;
        }
        Some(_) => return,
        None => {}
    }
    let m = ViewMap::new(g);
    let p = m.to_frame([e.x, e.y]);
    let target = target_at(g, p, m.scale);
    // Over one of several selected drawings: a menu for all of them.
    if let Target::Drawing(id) = &target
        && g.multi.contains(id)
    {
        tx.popup_menu(many_menu(g), e.window(), |g: &mut Gui, picked, _| {
            if let Some(id) = picked {
                many_action(g, id);
            }
        });
        return;
    }
    // The menu acts on what it opened over: show that as selected.
    match &target {
        Target::Drawing(id) => {
            g.select(Some(id.clone()));
            g.selected_player = None;
        }
        Target::Player(id) => {
            g.select(None);
            g.selected_player = Some(id.clone());
        }
        Target::Camera(_, fix) => g.camera_selected = *fix,
        Target::Empty => {}
    }
    // On a point of a drawing in a clip: whether that point follows a player or stays put.
    let pin = pin_under(g, &target, p, m.scale);
    let menu = menu(g, &target, pin);
    tx.popup_menu(menu, e.window(), move |g: &mut Gui, picked, _| match (picked, pin) {
        (Some("pin-player"), Some((i, _))) => crate::clip_view::follow_pin(g, i, true),
        (Some("pin-pitch"), Some((i, _))) => crate::clip_view::follow_pin(g, i, false),
        (Some(id), _) => act(g, &target, p, id),
        (None, _) => {}
    });
}

/// The point of the selected clip drawing under `p` that can follow a player on its own, and
/// whether it does.
pub fn pin_under(g: &Gui, target: &Target, p: Px, scale: f32) -> Option<(usize, bool)> {
    let Target::Drawing(id) = target else { return None };
    let a = g.doc.annotation(id)?;
    if g.doc.clip.is_none() || a.space != Space::Pitch || !a.follow.is_empty() || a.pins().len() < 2 {
        return None;
    }
    let reach = (GRAB / scale) as f64;
    let (h, _) = edit::handles(a, &g.doc).into_iter().find(|(_, h)| ((h[0] - p[0]).powi(2) + (h[1] - p[1]).powi(2)).sqrt() <= reach)?;
    let edit::Handle::Point(i) = h else { return None };
    let i = edit::pin_of(a, i)?;
    Some((i, a.follow_points.get(i).is_some_and(|s| !s.is_empty())))
}

/// The menu for several selected drawings.
pub fn many_menu(g: &Gui) -> PopupMenu {
    let n = g.multi.len();
    PopupMenu::new()
        .item(item("join-links", "Join into one link").enabled(can_join(g)))
        .separator()
        .item(item("copy", &format!("Copy {n} drawings")))
        .item(item("paste-style", &format!("Paste style on all {n} (Ctrl+Shift+V)")).enabled(g.copied_style.is_some()))
        .item(item("duplicate", "Duplicate"))
        .item(item("hide", "Hide"))
        .separator()
        .item(item("delete", &format!("Delete {n} drawings")))
}

pub fn many_action(g: &mut Gui, action: &str) {
    let ids = g.selection();
    match action {
        "join-links" => join_links(g),
        "copy" => copy_many(g, &ids),
        "paste-style" => crate::styles::paste(g),
        "duplicate" => {
            let copies: Vec<_> = ids.iter().filter_map(|id| g.doc.annotation(id).cloned()).collect();
            place_copies(g, copies, None);
        }
        "hide" => {
            let updates: Vec<_> = ids.iter().map(|id| json!({"id": id, "patch": {"hidden": true}})).collect();
            g.select(None);
            g.exec_quiet("update_annotations", json!({"updates": updates}));
        }
        "delete" => delete_many(g, &ids),
        _ => {}
    }
}

/// Whether the selection is two or more links on the same ground (pitch or screen).
pub fn can_join(g: &Gui) -> bool {
    let ids = g.selection();
    let links: Vec<_> = ids.iter().filter_map(|id| g.doc.annotation(id)).filter(|a| matches!(a.shape, Shape::Link(_))).collect();
    links.len() >= 2 && links.len() == ids.len() && links.iter().all(|a| a.space == links[0].space)
}

/// Joins the selected links into one (the first selected keeps its style).
pub fn join_links(g: &mut Gui) {
    if !can_join(g) {
        g.error = Some("Select two or more links to join".into());
        return;
    }
    let ids = g.selection();
    g.exec(
        "join_links",
        json!({"ids": ids}),
        Some(Box::new(|g: &mut Gui, v: &serde_json::Value| {
            select_new(g, v);
            g.status = "Joined into one link".into();
        })),
    );
}

/// Copies several drawings (Ctrl+C with several selected).
pub fn copy_many(g: &mut Gui, ids: &[String]) {
    let copies: Vec<_> = ids.iter().filter_map(|id| g.doc.annotation(id).cloned()).collect();
    if !copies.is_empty() {
        g.status = format!("Copied {} drawings", copies.len());
        g.clipboard = copies;
    }
}

/// Deletes several drawings in one undo step.
pub fn delete_many(g: &mut Gui, ids: &[String]) {
    if ids.is_empty() {
        return;
    }
    let n = ids.len();
    g.select(None);
    g.exec("delete_annotations", json!({"ids": ids}), Some(Box::new(move |g: &mut Gui, _: &serde_json::Value| g.status = format!("Deleted {n} drawings (Ctrl+Z brings them back)"))));
}

fn item(id: &str, title: &str) -> PopupItem {
    PopupItem::new(id, title)
}

/// The menu for `target`.
/// The menu for `target`; on point `pin` of a clip drawing (and whether it follows a player),
/// that point's choices first.
pub fn menu(g: &Gui, target: &Target, pin: Option<(usize, bool)>) -> PopupMenu {
    let view = |m: PopupMenu| {
        m.item(item("fit", "Fit the picture (Ctrl+0)"))
            .item(item("actual", "Actual pixels (Ctrl+1)"))
            .item(item("lock", "Lock the view (L)").checked(g.view_locked))
    };
    match target {
        Target::Drawing(id) => {
            let Some(a) = g.doc.annotation(id) else { return view(PopupMenu::new()) };
            let mut m = PopupMenu::new();
            if let Some((i, on)) = pin {
                let name = edit::pin_name(a, i);
                m = m
                    .item(item("pin-player", &format!("{name}: follow the player here")).checked(on))
                    .item(item("pin-pitch", &format!("{name}: stay on the pitch")).checked(!on))
                    .separator();
            }
            let attached = !edit::attached_labels(a, &g.doc).is_empty();
            match &a.shape {
                Shape::Label(_) => m = m.item(item("rename", "Edit text…")),
                Shape::Ellipse(e) => {
                    m = m
                        .item(item("ring-name", if attached { "Edit name…" } else { "Add a name label…" }))
                        .item(item("ring-spotlight", "Spotlight it"))
                        .item(item("ring-glow", "Glow").checked(e.glow))
                        .separator();
                }
                _ => {}
            }
            let layer = PopupMenu::new()
                .item(item("layer-top", "Top").checked(a.layer == Layer::Top))
                .item(item("layer-over", "Over the players").checked(a.layer == Layer::OverPlayers))
                .item(item("layer-under", "Under the players").checked(a.layer == Layer::UnderPlayers));
            m = m
                .item(item("copy-style", "Copy style (Ctrl+Shift+C)"))
                .item(item("paste-style", "Paste style (Ctrl+Shift+V)").enabled(g.copied_style.is_some()))
                .separator()
                .item(item("copy", "Copy (Ctrl+C)"))
                .item(item("duplicate", "Duplicate (Ctrl+D)"))
                .item(item("hide", "Hide"))
                .separator()
                .submenu("Layer", layer)
                .item(item("forward", "Bring forward"))
                .item(item("backward", "Send backward"))
                .separator()
                .item(item("delete", "Delete (Del)"));
            if attached {
                m = m.item(item("delete-with-label", "Delete with its label"));
            }
            m
        }
        Target::Player(id) => {
            let d = g.doc.detection(id);
            let label = d.and_then(|d| player_label(g, d));
            let mut m = PopupMenu::new();
            if label.is_some() {
                m = m.item(item("rename-player", "Edit name…"));
            }
            m = m.item(item("name", if label.is_some() { "Add another name label…" } else { "Name…" }));
            let ringed = d.is_some_and(|d| player_ring(g, d).is_some());
            if !ringed {
                m = m.item(item("ring", "Ring")).item(item("ring-and-name", "Ring and name…"));
            }
            m = m.item(item("spotlight", "Spotlight"));
            let mut team = PopupMenu::new();
            for t in &g.doc.teams {
                let name = if t.name.is_empty() { format!("Team {}", t.id) } else { t.name.clone() };
                team = team.item(item(&format!("team:{}", t.id), &name).checked(d.is_some_and(|d| d.team.as_deref() == Some(t.id.as_str()) && d.role == football_notes_core::players::Role::Outfield)));
            }
            team = team.separator().item(item("role:goalkeeper", "Goalkeeper")).item(item("role:referee", "Referee")).item(item("role:other", "Not a player"));
            m.separator().submenu("Team", team)
        }
        Target::Camera(grab, fix) => {
            let mut m = PopupMenu::new();
            match fix {
                Some(Grab::Pin(_)) => m = m.item(item("cam-delete", "Delete this point (Del)")),
                Some(_) => m = m.item(item("cam-delete", "Put back where the model found it (Del)")),
                None if matches!(grab, Grab::Marking(_)) => m = m.item(item("cam-hint", "Drag the line, or a square handle, to place it").enabled(false)),
                None => m = m.item(item("cam-hint", "Drag it to where it really is").enabled(false)),
            }
            m.separator()
                .item(item("cam-reset", "Back to the automatic fit").enabled(camera_view::any_fixes(g)))
                .item(item("calibrate", "Find the camera again"))
        }
        Target::Empty => {
            let hidden = g.doc.annotations.iter().any(|a| a.hidden);
            let mut m = PopupMenu::new();
            if g.tool != Tool::Select {
                m = m.item(item("tool-select", "Select and move (V)"));
            }
            if !g.clipboard.is_empty() {
                m = m.item(item("paste", "Paste here (Ctrl+V)"));
            }
            if hidden {
                m = m.item(item("show-all", "Show hidden drawings"));
            }
            view(m)
        }
    }
}

/// The label naming detection `d`, if any (by the line-up player it names).
pub fn player_label<'a>(g: &'a Gui, d: &football_notes_core::players::Detection) -> Option<&'a football_notes_core::annotation::Annotation> {
    let rid = d.roster_id.as_ref()?;
    g.doc.annotations.iter().find(|a| matches!(&a.shape, Shape::Label(l) if l.roster_id.as_ref() == Some(rid)))
}

/// Opens the text dialog on label `id`.
pub fn rename(g: &mut Gui, id: &str) {
    let Some(a) = g.doc.annotation(id) else { return };
    let Shape::Label(l) = &a.shape else { return };
    let text = rune::TextEdit::new(&l.text);
    g.name_dialog = Some(NameDialog { target: [0.0, 0.0], player: None, text, edit: Some(id.to_string()), grass: false });
}

/// Does menu item `id` on `target` (`p`: where the menu opened, frame pixels).
pub fn act(g: &mut Gui, target: &Target, p: Px, id: &str) {
    match (target, id) {
        (_, "fit") => g.fit_view(),
        (Target::Drawing(_), "copy-style") => crate::styles::copy(g),
        (Target::Drawing(_), "paste-style") => crate::styles::paste(g),
        (_, "actual") => g.actual_pixels(),
        (_, "lock") => g.view_locked = !g.view_locked,
        (_, "tool-select") => {
            g.cancel();
            g.tool = Tool::Select;
        }
        (_, "show-all") => {
            let updates: Vec<_> = g.doc.annotations.iter().filter(|a| a.hidden).map(|a| json!({"id": a.id, "patch": {"hidden": false}})).collect();
            g.exec_quiet("update_annotations", json!({"updates": updates}));
        }
        (_, "paste") => paste(g, Some(p)),
        (Target::Drawing(d), _) => drawing_action(g, d, id),
        (Target::Player(pid), _) => player_action(g, pid, id),
        (Target::Camera(_, Some(fix)), "cam-delete") => camera_view::remove_fix(g, *fix),
        (_, "cam-reset") => g.exec("adjust_camera", json!({"edits": [{"op": "reset_all"}]}), None),
        (_, "calibrate") => g.exec("calibrate", json!({}), None),
        _ => {}
    }
}

fn drawing_action(g: &mut Gui, id: &str, action: &str) {
    g.select(Some(id.to_string()));
    match action {
        "rename" => rename(g, id),
        "hide" => crate::panels::set_hidden(g, id, true),
        "duplicate" => duplicate(g, id),
        "copy" => copy(g, id),
        "ring-name" => name_ring(g, id),
        "ring-glow" => {
            if let Some(Shape::Ellipse(e)) = g.doc.annotation(id).map(|a| &a.shape) {
                let glow = !e.glow;
                g.patch_selected(json!({"glow": glow}), true);
            }
        }
        "ring-spotlight" => {
            if let Some((a, Shape::Ellipse(e))) = g.doc.annotation(id).map(|a| (a, &a.shape)) {
                let (space, center, radius) = (a.space, e.center, e.radius);
                spotlight(g, space, center, radius * 1.8);
            }
        }
        "delete-with-label" => {
            let Some(ring) = g.doc.annotation(id).cloned() else { return };
            let mut ids: Vec<String> = edit::attached_labels(&ring, &g.doc).iter().map(|a| a.id.clone()).collect();
            ids.push(id.to_string());
            g.select(None);
            for id in ids {
                g.exec_quiet("delete_annotation", json!({"id": id}));
            }
        }
        "layer-top" => g.patch_selected(json!({"layer": "top"}), true),
        "layer-over" => g.patch_selected(json!({"layer": "over_players"}), true),
        "layer-under" => g.patch_selected(json!({"layer": "under_players"}), true),
        "forward" => crate::panels::reorder(g, 1),
        "backward" => crate::panels::reorder(g, -1),
        "delete" => {
            g.select(None);
            g.exec_quiet("delete_annotation", json!({"id": id}));
        }
        _ => {}
    }
}

fn player_action(g: &mut Gui, pid: &str, action: &str) {
    let Some(d) = g.doc.detection(pid).cloned() else { return };
    g.selected_player = Some(pid.to_string());
    match action {
        "rename-player" => {
            if let Some(id) = player_label(g, &d).map(|a| a.id.clone()) {
                rename(g, &id);
            }
        }
        "name" => {
            if d.roster_id.is_some() {
                g.exec("label_player", json!({"id": pid}), Some(Box::new(select_new)));
            } else {
                g.name_dialog = Some(NameDialog { target: d.foot, player: Some(d.id.clone()), text: rune::TextEdit::new(""), edit: None, grass: false });
            }
        }
        "ring" => {
            if let Some(args) = edit::build(Tool::Ring, &[d.foot, d.foot], &g.doc) {
                g.exec("add_annotation", args, Some(Box::new(select_new)));
            }
        }
        "ring-and-name" => {
            if let Some(args) = edit::build(Tool::Ring, &[d.foot, d.foot], &g.doc) {
                // The name comes after the ring (the worker runs them in order), so the label
                // snaps to it.
                g.exec("add_annotation", args, Some(Box::new(select_new)));
                if d.roster_id.is_some() {
                    g.exec("label_player", json!({"id": pid}), Some(Box::new(select_new)));
                } else {
                    g.name_dialog = Some(NameDialog { target: d.foot, player: Some(d.id.clone()), text: rune::TextEdit::new(""), edit: None, grass: false });
                }
            }
        }
        "spotlight" => {
            let m = edit::Mapping::new(&g.doc);
            let space = m.space();
            let Some(at) = m.snap(d.foot, space) else { return };
            let r = m.ring_radius(&d, space).unwrap_or(if space == Space::Pitch { 1.0 } else { 30.0 });
            spotlight(g, space, at, r * 1.8);
        }
        a if a.starts_with("team:") => g.exec_quiet("assign_player", json!({"id": pid, "team": &a[5..], "role": "outfield"})),
        a if a.starts_with("role:") => {
            let role = &a[5..];
            g.exec_quiet("assign_player", json!({"id": pid, "role": role, "team": if role == "goalkeeper" { d.team.clone() } else { None }}));
        }
        _ => {}
    }
}

/// The ring around detection `d`, if one is drawn.
fn player_ring(g: &Gui, d: &football_notes_core::players::Detection) -> Option<(Px, f64)> {
    let m = edit::Mapping::new(&g.doc);
    let space = m.space();
    m.ring_around(m.snap(d.foot, space)?, space)
}

/// Names the player in ring `id`: edits the label already attached, labels a player known from
/// the line-up, or asks for the name. The label points at the ring and starts at its edge.
pub fn name_ring(g: &mut Gui, id: &str) {
    let Some(ring) = g.doc.annotation(id).cloned() else { return };
    let Shape::Ellipse(e) = &ring.shape else { return };
    if let Some(l) = edit::attached_labels(&ring, &g.doc).first().map(|a| a.id.clone()) {
        rename(g, &l);
        return;
    }
    let m = edit::Mapping::new(&g.doc);
    let player = m.player_in_ring(e.center, e.radius, ring.space).map(|d| (d.id.clone(), d.roster_id.is_some()));
    let Some(at) = m.to_pixel(e.center, ring.space) else { return };
    match player {
        Some((pid, true)) => g.exec("label_player", json!({"id": pid}), Some(Box::new(select_new))),
        other => g.name_dialog = Some(NameDialog { target: at, player: other.map(|p| p.0), text: rune::TextEdit::new(""), edit: None, grass: false }),
    }
}

/// Adds a spotlight with one round hole.
fn spotlight(g: &mut Gui, space: Space, center: Px, radius: f64) {
    let sp = if space == Space::Pitch { "pitch" } else { "screen" };
    let r = (radius * 100.0).round() / 100.0;
    g.exec("add_annotation", json!({"annotation": {"type": "spotlight", "space": sp, "holes": [{"kind": "circle", "center": center, "radius": r}]}}), Some(Box::new(select_new)));
}

/// Copies drawing `id` (Ctrl+C).
pub fn copy(g: &mut Gui, id: &str) {
    if let Some(a) = g.doc.annotation(id) {
        g.clipboard = vec![a.clone()];
        g.status = format!("Copied: {}", crate::panels::describe_drawing(g, a));
    }
}

/// A copy of drawing `id` beside it (Ctrl+D).
pub fn duplicate(g: &mut Gui, id: &str) {
    if let Some(a) = g.doc.annotation(id).cloned() {
        place_copies(g, vec![a], None);
    }
}

/// Pastes the copied drawings (Ctrl+V): where they were (in another picture of a gallery, the
/// same place on the pitch), a little aside if that spot is taken, or at `at` from the menu.
pub fn paste(g: &mut Gui, at: Option<Px>) {
    let copies = g.clipboard.clone();
    place_copies(g, copies, at);
}

fn place_copies(g: &mut Gui, copies: Vec<football_notes_core::annotation::Annotation>, at: Option<Px>) {
    for a in copies {
        let first = edit::handles(&a, &g.doc).first().map(|h| h.1);
        let taken = g.doc.annotations.iter().any(|x| x.shape == a.shape);
        let moved = match (at, first) {
            (Some(p), Some(h)) => edit::translate(&a, h, p, &g.doc),
            (None, Some(h)) if taken => edit::translate(&a, h, [h[0] + 24.0, h[1] + 24.0], &g.doc),
            _ => None,
        };
        let mut copy = moved.unwrap_or(a);
        copy.id = String::new();
        g.exec("add_annotation", json!({"annotation": copy}), Some(Box::new(select_new)));
    }
}