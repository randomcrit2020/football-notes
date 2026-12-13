//! Right-click menus over the picture: what is under the pointer, and what can be done to it.
//! A drawing (edit its text, hide, duplicate, layer, order, delete), a player (name, ring,
//! team), a hand fix in the Camera tool (delete or put back), or empty space (the view).
//! Right-click during a multi-click drawing finishes it instead.

use football_notes_core::annotation::{Layer, Shape};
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
    let menu = menu(g, &target);
    tx.popup_menu(menu, e.window(), move |g: &mut Gui, picked, _| {
        if let Some(id) = picked {
            act(g, &target, p, id);
        }
    });
}

fn item(id: &str, title: &str) -> PopupItem {
    PopupItem::new(id, title)
}

/// The menu for `target`.
pub fn menu(g: &Gui, target: &Target) -> PopupMenu {
    let view = |m: PopupMenu| {
        m.item(item("fit", "Fit the picture (Ctrl+0)"))
            .item(item("actual", "Actual pixels (Ctrl+1)"))
            .item(item("lock", "Lock the view (L)").checked(g.view_locked))
    };
    match target {
        Target::Drawing(id) => {
            let Some(a) = g.doc.annotation(id) else { return view(PopupMenu::new()) };
            let mut m = PopupMenu::new();
            if matches!(a.shape, Shape::Label(_)) {
                m = m.item(item("rename", "Edit text…"));
            }
            let layer = PopupMenu::new()
                .item(item("layer-top", "Top").checked(a.layer == Layer::Top))
                .item(item("layer-over", "Over the players").checked(a.layer == Layer::OverPlayers))
                .item(item("layer-under", "Under the players").checked(a.layer == Layer::UnderPlayers));
            m.item(item("hide", "Hide"))
                .item(item("duplicate", "Duplicate"))
                .separator()
                .submenu("Layer", layer)
                .item(item("forward", "Bring forward"))
                .item(item("backward", "Send backward"))
                .separator()
                .item(item("delete", "Delete (Del)"))
        }
        Target::Player(id) => {
            let d = g.doc.detection(id);
            let label = d.and_then(|d| player_label(g, d));
            let mut m = PopupMenu::new();
            if label.is_some() {
                m = m.item(item("rename-player", "Edit name…"));
            }
            m = m.item(item("name", if label.is_some() { "Add another name label…" } else { "Name…" })).item(item("ring", "Ring"));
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
            if hidden {
                m = m.item(item("show-all", "Show hidden drawings"));
            }
            view(m)
        }
    }
}

/// The label naming detection `d`, if any (by the line-up player it names).
fn player_label<'a>(g: &'a Gui, d: &football_notes_core::players::Detection) -> Option<&'a football_notes_core::annotation::Annotation> {
    let rid = d.roster_id.as_ref()?;
    g.doc.annotations.iter().find(|a| matches!(&a.shape, Shape::Label(l) if l.roster_id.as_ref() == Some(rid)))
}

/// Opens the text dialog on label `id`.
pub fn rename(g: &mut Gui, id: &str) {
    let Some(a) = g.doc.annotation(id) else { return };
    let Shape::Label(l) = &a.shape else { return };
    let text = rune::TextEdit::new(&l.text);
    g.name_dialog = Some(NameDialog { target: [0.0, 0.0], player: None, text, edit: Some(id.to_string()) });
}

/// Does menu item `id` on `target` (`p`: where the menu opened, frame pixels).
pub fn act(g: &mut Gui, target: &Target, p: Px, id: &str) {
    match (target, id) {
        (_, "fit") => g.fit_view(),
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
        (Target::Drawing(d), _) => drawing_action(g, d, p, id),
        (Target::Player(pid), _) => player_action(g, pid, id),
        (Target::Camera(_, Some(fix)), "cam-delete") => camera_view::remove_fix(g, *fix),
        (_, "cam-reset") => g.exec("adjust_camera", json!({"edits": [{"op": "reset_all"}]}), None),
        (_, "calibrate") => g.exec("calibrate", json!({}), None),
        _ => {}
    }
}

fn drawing_action(g: &mut Gui, id: &str, p: Px, action: &str) {
    g.select(Some(id.to_string()));
    match action {
        "rename" => rename(g, id),
        "hide" => crate::panels::set_hidden(g, id, true),
        "duplicate" => {
            let Some(a) = g.doc.annotation(id).cloned() else { return };
            // A little down and to the right, so the copy is seen.
            let mut copy = edit::translate(&a, p, [p[0] + 24.0, p[1] + 24.0], &g.doc).unwrap_or(a);
            copy.id = String::new();
            g.exec("add_annotation", json!({"annotation": copy}), Some(Box::new(select_new)));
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
                g.name_dialog = Some(NameDialog { target: d.foot, player: Some(d.id.clone()), text: rune::TextEdit::new(""), edit: None });
            }
        }
        "ring" => {
            if let Some(args) = edit::build(Tool::Ring, &[d.foot, d.foot], &g.doc) {
                g.exec("add_annotation", args, Some(Box::new(select_new)));
            }
        }
        a if a.starts_with("team:") => g.exec_quiet("assign_player", json!({"id": pid, "team": &a[5..], "role": "outfield"})),
        a if a.starts_with("role:") => {
            let role = &a[5..];
            g.exec_quiet("assign_player", json!({"id": pid, "role": role, "team": if role == "goalkeeper" { d.team.clone() } else { None }}));
        }
        _ => {}
    }
}
