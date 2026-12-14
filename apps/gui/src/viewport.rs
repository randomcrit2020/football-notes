//! The viewport: the rendered picture, an overlay with the drawing being made or dragged (drawn
//! from the same flattened primitives the renderer paints, so it is already in perspective),
//! selection handles, and the pointer gestures.

use football_notes_core::annotation::Annotation;
use football_notes_render::hit;
use football_notes_render::prim::Prim;
use rune::{Color, Drag, El, LineCap, MagnifyEvent, Phase, Shape, SurfaceFit, Tx, WheelEvent, canvas, el};
use serde_json::json;

use crate::edit::{self, Tool};
use crate::state::{Gesture, Gui, NameDialog, ViewMap, ZOOM_MAX, ZOOM_MIN, select_new};
use crate::theme::{accent, border, panel, rgba, small, stage};
use rune::row;
use rune_kit::Button;

/// Pointer distance (viewport points) that grabs a handle or a drawing.
const GRAB: f32 = 9.0;

pub fn viewport(g: &Gui) -> El {
    let m = ViewMap::new(g);
    let (iw, ih) = (g.picture_size.0 as f32 * m.scale, g.picture_size.1 as f32 * m.scale);
    let picture = el().key("picture").absolute(m.origin[0], m.origin[1]).size(iw, ih).pixels_fit(&g.picture, SurfaceFit::Stretch);
    let overlay = canvas(overlay(g, &m))
        .key("overlay")
        .absolute(0.0, 0.0)
        .size(g.viewport[0], g.viewport[1])
        .on_drag(on_drag)
        .on_wheel(on_wheel)
        .on_magnify(on_magnify)
        .on_secondary_press_local(crate::context_menu::open)
        .on_hover_change(|g: &mut Gui, inside: bool, _: &mut Tx| {
            if !inside && !g.hover_from_list {
                g.hover_player = None;
            }
        })
        .on_pointer_move_local(|g: &mut Gui, e: rune::PointerEvent, _: &mut Tx| {
            // The player under the pointer shows their box and tag.
            if g.tool != Tool::Camera && g.gesture.is_none() {
                let p = ViewMap::new(g).to_frame([e.x, e.y]);
                g.hover_player = edit::Mapping::new(&g.doc).player_at(p).map(|d| d.id.clone());
                g.hover_from_list = false;
            }
            if g.tool == Tool::Camera && g.gesture.is_none() {
                let m = ViewMap::new(g);
                let p = m.to_frame([e.x, e.y]);
                g.hover = Some(p);
                if let Some(t) = crate::camera_view::hover_text(g, p, m.scale) {
                    g.status = t;
                }
                return;
            }
            // The Ring tool over a player: the ring a click would make.
            if g.tool == Tool::Ring && g.gesture.is_none() {
                let m = ViewMap::new(g);
                let p = m.to_frame([e.x, e.y]);
                if edit::Mapping::new(&g.doc).player_at(p).is_some() && crate::context_menu::drawing_at(g, p, m.scale).is_none() {
                    refresh_draft(g, Tool::Ring, &[p, p]);
                    g.ghost = true;
                } else if g.ghost {
                    g.preview.clear();
                    g.ghost = false;
                }
                return;
            }
            if let Some(Gesture::Draw { tool, points }) = &g.gesture
                && tool.is_multi_click()
            {
                let m = ViewMap::new(g);
                let p = m.to_frame([e.x, e.y]);
                g.hover = Some(p);
                let (tool, mut pts) = (*tool, points.clone());
                pts.push(p);
                refresh_draft(g, tool, &pts);
            }
        });
    el().key("viewport")
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .h_full()
        .clip_x()
        .clip_y()
        .fill(stage())
        .on_layout(|g: &mut Gui, r: [f32; 4]| g.viewport = [r[2].max(1.0), r[3].max(1.0)])
        .child(picture)
        .child(overlay)
        .children(player_tags(g, &m))
        .child(view_bar(g))
        .child(crate::help::button(g))
        .children(crate::help::panel(g))
}

fn overlay(g: &Gui, m: &ViewMap) -> Shape {
    let mut s = Shape::new();
    // The selected player's box, and the one under the pointer (in the picture or the list).
    let player_box = |s: Shape, id: &str, width: f32, alpha: f32| match g.doc.detection(id) {
        Some(d) => {
            let a = m.to_view([d.bbox[0], d.bbox[1]]);
            let b = m.to_view([d.bbox[2], d.bbox[3]]);
            s.stroke(vec![a, [b[0], a[1]], b, [a[0], b[1]], a], width + 2.0, Color { r: 0.0, g: 0.0, b: 0.0, a: 0.45 * alpha }).stroke(vec![a, [b[0], a[1]], b, [a[0], b[1]], a], width, Color { a: alpha, ..accent() })
        }
        None => s,
    };
    if let Some(id) = &g.selected_player {
        s = player_box(s, id, 1.5, 0.9);
    }
    if let Some(id) = g.hover_player.as_ref().filter(|h| g.selected_player.as_ref() != Some(*h)) {
        s = player_box(s, id, 1.5, 0.6);
    }
    if g.tool == Tool::Camera {
        return crate::camera_view::overlay(g, m, s);
    }
    // The drawing being made or dragged.
    s = prims_to_shape(s, &g.preview, m);
    // Points of a multi-click drawing.
    if let Some(Gesture::Draw { tool, points }) = &g.gesture
        && tool.is_multi_click()
    {
        for p in points {
            let v = m.to_view(*p);
            s = s.line(v, v, 9.0, LineCap::Round, accent());
        }
    }
    // Several selected: an outline each.
    let outline = |s: Shape, b: [f64; 4], a: f32| {
        let p0 = m.to_view([b[0] - 4.0, b[1] - 4.0]);
        let p1 = m.to_view([b[2] + 4.0, b[3] + 4.0]);
        s.stroke(vec![p0, [p1[0], p0[1]], p1, [p0[0], p1[1]], p0], 1.0, Color { a, ..accent() })
    };
    if !matches!(g.gesture, Some(Gesture::MoveMany { .. })) {
        for id in &g.multi {
            if let Some(b) = g.groups.iter().find(|x| &x.id == id).and_then(hit::bounds) {
                s = outline(s, b, 0.85);
            }
        }
    }
    if let Some(Gesture::Box { from, at, .. }) = &g.gesture {
        let (p0, p1) = (m.to_view(*from), m.to_view(*at));
        let rect = vec![p0, [p1[0], p0[1]], p1, [p0[0], p1[1]]];
        let mut closed = rect.clone();
        closed.push(p0);
        s = s.fill(rect, Color { a: 0.10, ..accent() }).stroke(closed, 1.0, Color { a: 0.9, ..accent() });
    }
    // Selection: outline and handles.
    if g.gesture.is_none()
        && let Some(a) = g.selected_annotation()
    {
        if let Some(b) = g.groups.iter().find(|x| x.id == a.id).and_then(hit::bounds) {
            let p0 = m.to_view([b[0] - 4.0, b[1] - 4.0]);
            let p1 = m.to_view([b[2] + 4.0, b[3] + 4.0]);
            s = s.stroke(vec![p0, [p1[0], p0[1]], p1, [p0[0], p1[1]], p0], 1.0, Color { a: 0.7, ..accent() });
        }
        // In a clip, a drawing with several points shows how each one moves: a round handle
        // with a ring when it follows a player, a square when it stays on the pitch.
        let pins = if g.doc.clip.is_some() && a.space == football_notes_core::annotation::Space::Pitch && a.follow.is_empty() { a.pins().len() } else { 0 };
        for (h, p) in edit::handles(a, &g.doc) {
            let v = m.to_view(p);
            let pin = match h {
                edit::Handle::Point(i) if pins > 1 => edit::pin_of(a, i),
                _ => None,
            };
            match pin {
                Some(i) if a.follow_points.get(i).is_some_and(|s| !s.is_empty()) => {
                    let ring: Vec<[f32; 2]> = (0..=24).map(|k| k as f32 / 24.0 * std::f32::consts::TAU).map(|t| [v[0] + 9.0 * t.cos(), v[1] + 9.0 * t.sin()]).collect();
                    s = s
                        .stroke(ring.clone(), 3.5, Color { r: 0.0, g: 0.0, b: 0.0, a: 0.6 })
                        .stroke(ring, 1.8, accent())
                        .line(v, v, 11.0, LineCap::Round, Color { r: 0.0, g: 0.0, b: 0.0, a: 0.6 })
                        .line(v, v, 8.0, LineCap::Round, accent());
                }
                Some(_) => {
                    let sq = |r: f32| vec![[v[0] - r, v[1] - r], [v[0] + r, v[1] - r], [v[0] + r, v[1] + r], [v[0] - r, v[1] + r]];
                    s = s.fill(sq(5.5), Color { r: 0.0, g: 0.0, b: 0.0, a: 0.6 }).fill(sq(4.0), Color { r: 1.0, g: 1.0, b: 1.0, a: 1.0 });
                }
                None => {
                    s = s.line(v, v, 11.0, LineCap::Round, Color { r: 0.0, g: 0.0, b: 0.0, a: 0.6 }).line(v, v, 8.0, LineCap::Round, accent());
                }
            }
        }
    }
    s
}

/// Whether every player shows their id tag: the IDs toggle, or while picking a player (one is
/// selected, or the pointer is over the players list). Not in the Camera tool or mid-drawing.
pub fn all_tags(g: &Gui) -> bool {
    g.tool != Tool::Camera && g.gesture.is_none() && (g.show_ids || g.selected_player.is_some() || g.hover_from_list)
}

/// Id tags over the players. With [`all_tags`] every player has one, which selects them when
/// clicked; named players' tags are dimmer, so the ones still to name stand out. The hovered (or
/// else the selected) player's tag also says who they are when matched to the line-up, and is
/// the only tag otherwise.
fn player_tags(g: &Gui, m: &ViewMap) -> Vec<El> {
    let focus = g.hover_player.as_ref().or(g.selected_player.as_ref());
    let text = |d: &football_notes_core::players::Detection| match crate::match_view::player_name(g, d) {
        Some(n) => format!("{} · {n}", d.id),
        None => d.id.clone(),
    };
    if !all_tags(g) {
        let Some(d) = focus.and_then(|id| g.doc.detection(id)) else { return Vec::new() };
        let at = m.to_view([d.bbox[0], d.bbox[1]]);
        return vec![tag(text(d), true, false).key("player-tag").inert().absolute(at[0].max(0.0), (at[1] - 20.0).max(0.0))];
    }
    let mut tags = Vec::new();
    for d in g.doc.detections.iter().filter(|d| d.class == football_notes_core::players::Class::Person) {
        let lit = focus == Some(&d.id);
        let named = crate::match_view::player_name(g, d).is_some();
        let at = m.to_view([(d.bbox[0] + d.bbox[2]) / 2.0, d.bbox[1]]);
        let (id, hover) = (d.id.clone(), d.id.clone());
        let el = tag(if lit { text(d) } else { d.id.clone() }, lit, named && !lit)
            .key(format!("player-tag-{}", d.id))
            .absolute((at[0] - 12.0).max(0.0), (at[1] - 19.0).max(0.0))
            .on_hover_change(move |g: &mut Gui, inside: bool, _: &mut Tx| {
                if inside {
                    g.hover_player = Some(hover.clone());
                    g.hover_from_list = false;
                } else if g.hover_player.as_deref() == Some(hover.as_str()) && !g.hover_from_list {
                    g.hover_player = None;
                }
            })
            .on_press(move |g: &mut Gui| {
                g.select(None);
                g.selected_player = Some(id.clone());
                g.roster_open = None;
            });
        tags.push((lit, el));
    }
    // The lit tag on top of its neighbours.
    tags.sort_by_key(|(lit, _)| *lit);
    tags.into_iter().map(|(_, el)| el).collect()
}

fn tag(text: String, lit: bool, dim: bool) -> El {
    row()
        .h(if lit { 18.0 } else { 16.0 })
        .px(if lit { 5.0 } else { 3.0 })
        .radius(4.0)
        .center_y()
        .fill(Color { a: if dim { 0.55 } else { 0.9 }, ..panel() })
        .border(1.0, Color { a: if lit { 0.9 } else if dim { 0.25 } else { 0.6 }, ..accent() })
        .child(
            rune::text(text)
                .font(rune::TextStyle::new(if lit { 11.0 } else { 10.0 }, 600.0))
                .color(Color { a: if dim { 0.6 } else { 1.0 }, ..crate::theme::text_color() }),
        )
}
/// Flattened primitives as canvas shapes, in viewport points.
pub fn prims_to_shape(mut s: Shape, prims: &[Prim], m: &ViewMap) -> Shape {
    let pts = |c: &[football_notes_render::prim::P]| c.iter().map(|p| m.to_view([p.x, p.y])).collect::<Vec<_>>();
    for prim in prims {
        match prim {
            Prim::Fill { contours, color, blur, .. } if *blur == 0.0 => {
                for c in contours {
                    s = s.fill(pts(c), rgba(*color));
                }
            }
            Prim::FillEvenOdd { contours, color, blur } if *blur == 0.0 => {
                for c in contours {
                    let mut v = pts(c);
                    if let Some(f) = v.first().copied() {
                        v.push(f);
                    }
                    s = s.stroke(v, 1.5, rgba(*color));
                }
            }
            Prim::Stroke { points, closed, width, color } => {
                let mut v = pts(points);
                if *closed && let Some(f) = v.first().copied() {
                    v.push(f);
                }
                s = s.stroke(v, (*width as f32 * m.scale).max(1.0), rgba(*color));
            }
            Prim::Text { text, at, font, .. } => {
                let w = text.chars().count() as f32 * font.size as f32 * 0.55 * m.scale;
                let h = font.size as f32 * 1.2 * m.scale;
                let c = m.to_view([at.x, at.y]);
                let (a, b) = ([c[0] - w / 2.0, c[1] - h / 2.0], [c[0] + w / 2.0, c[1] + h / 2.0]);
                s = s.stroke(vec![a, [b[0], a[1]], b, [a[0], b[1]], a], 1.0, Color { a: 0.8, ..accent() });
            }
            Prim::Dim { holes, .. } => {
                for c in holes {
                    let mut v = pts(c);
                    if let Some(f) = v.first().copied() {
                        v.push(f);
                    }
                    s = s.stroke(v, 1.5, accent());
                }
            }
            _ => {}
        }
    }
    s
}

/// Recomputes the preview of a drawing being made.
pub fn refresh_draft(g: &mut Gui, tool: Tool, points: &[edit::Px]) {
    let draft = edit::build(tool, points, &g.doc).and_then(|args| g.draft(&args));
    g.preview = match draft {
        Some(a) => g.flatten(&a),
        None => Vec::new(),
    };
}

fn on_drag(g: &mut Gui, d: &mut Drag, tx: &mut Tx) {
    if !g.has_picture() {
        return;
    }
    let m = ViewMap::new(g);
    let p = m.to_frame([d.x, d.y]);
    match d.phase {
        // The keys held when the button went down decide the gesture (Shift, Ctrl); Shift held
        // later still straightens a freehand stroke.
        Phase::Down => down(g, &m, p, [d.x, d.y], d.clicks, d.press_mods()),
        Phase::Move => drag_to(g, p, [d.x, d.y], tx.mods()),
        Phase::Up => up(g, p),
    }
}

fn down(g: &mut Gui, m: &ViewMap, p: edit::Px, view: [f32; 2], clicks: u32, mods: rune::Mods) {
    g.error = None;
    if g.ghost {
        g.preview.clear();
        g.ghost = false;
    }
    let tool = g.tool;
    match tool {
        Tool::Select => {
            let grab = (GRAB / m.scale) as f64;
            if grab_handle(g, m, p) {
                return;
            }
            let hit = hit::hit_test(g.groups.iter(), nalgebra::Point2::new(p[0], p[1]), grab).map(str::to_string);
            match hit.and_then(|id| g.doc.annotation(&id).cloned()) {
                Some(a) if mods.shift => {
                    // Shift-click adds a drawing to the selection, or takes it out.
                    let mut ids = g.selection();
                    match ids.iter().position(|x| *x == a.id) {
                        Some(i) => {
                            ids.remove(i);
                        }
                        None => ids.push(a.id.clone()),
                    }
                    set_selection(g, ids);
                }
                Some(a) if clicks >= 2 && matches!(a.shape, football_notes_core::annotation::Shape::Label(_)) => {
                    crate::context_menu::rename(g, &a.id);
                }
                Some(a) if g.multi.contains(&a.id) => {
                    // Dragging one of several selected drawings moves them all.
                    let originals: Vec<Annotation> = g.multi.iter().filter_map(|id| g.doc.annotation(id).cloned()).collect();
                    g.gesture = Some(Gesture::MoveMany { current: originals.clone(), originals, from: p });
                }
                Some(a) => {
                    g.select(Some(a.id.clone()));
                    g.selected_player = None;
                    g.gesture = Some(Gesture::Move { current: a.clone(), original: a, from: p });
                }
                None if mods.cmd || mods.ctrl => {
                    // Ctrl-drag pans.
                    g.clamp_pan();
                    g.gesture = (!g.view_locked).then_some(Gesture::Pan { start: view, pan: g.pan });
                }
                None => {
                    // A selection box; a click without dragging selects the player under it.
                    g.gesture = Some(Gesture::Box { from: p, at: p, add: mods.shift });
                }
            }
        }
        Tool::Camera => crate::camera_view::down(g, m, p, view),
        // In every drawing tool the selected drawing's points can be dragged, between drawings.
        _ if !matches!(g.gesture, Some(Gesture::Draw { .. })) && grab_handle(g, m, p) => {}
        tool if tool.is_multi_click() => {
            match &mut g.gesture {
                Some(Gesture::Draw { points, .. }) if clicks >= 2 => {
                    let _ = points;
                    g.finish_points();
                }
                Some(Gesture::Draw { points, .. }) => points.push(p),
                _ => g.gesture = Some(Gesture::Draw { tool, points: vec![p] }),
            }
        }
        tool => {
            g.gesture = Some(Gesture::Draw { tool, points: vec![p, p] });
            refresh_draft(g, tool, &[p, p]);
        }
    }
}

/// Starts dragging a handle of the selected drawing if one is under `p`.
fn grab_handle(g: &mut Gui, m: &ViewMap, p: edit::Px) -> bool {
    let grab = (GRAB / m.scale) as f64;
    let Some(a) = g.selected_annotation().cloned() else { return false };
    let near = edit::handles(&a, &g.doc).into_iter().find(|(_, h)| ((h[0] - p[0]).powi(2) + (h[1] - p[1]).powi(2)).sqrt() <= grab);
    match near {
        Some((handle, _)) => {
            g.gesture = Some(Gesture::Handle { current: a.clone(), original: a, handle });
            true
        }
        None => false,
    }
}

/// A click (no drag) in a drawing tool on a drawing selects it instead of drawing (except a
/// ring in the Label tool: that click labels it).
fn click_selects(g: &mut Gui, tool: Tool, points: &[edit::Px], p: edit::Px) -> bool {
    let m = ViewMap::new(g);
    let still = points.iter().all(|q| ((q[0] - p[0]).powi(2) + (q[1] - p[1]).powi(2)).sqrt() * (m.scale as f64) < 4.0);
    if !still {
        return false;
    }
    let hit = crate::context_menu::drawing_at(g, p, m.scale);
    let ring = hit.as_ref().and_then(|id| g.doc.annotation(id)).is_some_and(|a| matches!(a.shape, football_notes_core::annotation::Shape::Ellipse(_)));
    match hit {
        Some(_) if tool == Tool::Label && ring => false,
        Some(id) => {
            g.preview.clear();
            g.select(Some(id));
            g.selected_player = None;
            true
        }
        None => false,
    }
}

/// The preview of a drawing being dragged, with the labels attached to it (a ring's).
fn show_moving(g: &mut Gui, original: &Annotation, a: &Annotation) {
    let mut prims = g.flatten(a);
    for l in edit::followers(original, a, &g.doc) {
        prims.extend(g.flatten(&l));
    }
    g.preview = prims;
}

fn drag_to(g: &mut Gui, p: edit::Px, view: [f32; 2], mods: rune::Mods) {
    let Some(gesture) = g.gesture.clone() else { return };
    match gesture {
        Gesture::Draw { tool, mut points } => {
            if tool.is_multi_click() {
                return;
            }
            if tool == Tool::Freehand && mods.shift {
                // Shift: a straight stroke from where it started.
                points.truncate(1);
                points.push(p);
            } else if tool == Tool::Freehand {
                points.push(p);
            } else {
                *points.last_mut().expect("starts with two") = p;
            }
            refresh_draft(g, tool, &points);
            g.gesture = Some(Gesture::Draw { tool, points });
        }
        Gesture::Handle { original, handle, .. } => {
            // A link's end snaps onto another link's end: released there, they join.
            let target = link_end_target(g, &original, handle, p);
            let at = target.as_ref().map(|t| t.1).unwrap_or(p);
            if let Some(a) = edit::move_handle(&original, handle, at, &g.doc) {
                show_moving(g, &original, &a);
                g.gesture = Some(Gesture::Handle { original, handle, current: a });
            }
            if target.is_some() {
                g.status = "Release to join the two links into one".into();
            }
        }
        Gesture::MoveMany { originals, from, .. } => {
            let moved: Vec<Annotation> = originals.iter().filter_map(|a| edit::translate(a, from, p, &g.doc)).collect();
            if moved.len() == originals.len() {
                g.preview = moved.iter().flat_map(|a| g.flatten(a)).collect();
                g.gesture = Some(Gesture::MoveMany { originals, from, current: moved });
            }
        }
        Gesture::Box { from, add, .. } => g.gesture = Some(Gesture::Box { from, at: p, add }),
        Gesture::Move { original, from, .. } => {
            if let Some(a) = edit::translate(&original, from, p, &g.doc) {
                show_moving(g, &original, &a);
                g.gesture = Some(Gesture::Move { original, from, current: a });
            }
        }
        Gesture::Pan { start, pan } => {
            g.pan = [pan[0] + view[0] - start[0], pan[1] + view[1] - start[1]];
            g.clamp_pan();
        }
        Gesture::Camera { grab, from, moved, .. } => {
            let moved = moved || ((p[0] - from[0]).powi(2) + (p[1] - from[1]).powi(2)).sqrt() * (ViewMap::new(g).scale as f64) > 3.0;
            g.gesture = Some(Gesture::Camera { grab, from, at: p, moved });
        }
    }
}

fn up(g: &mut Gui, p: edit::Px) {
    let Some(gesture) = g.gesture.take() else { return };
    match gesture {
        Gesture::Draw { tool, points } if tool.is_multi_click() => {
            g.gesture = Some(Gesture::Draw { tool, points });
        }
        Gesture::Draw { tool, points } if click_selects(g, tool, &points, p) => {}
        Gesture::Draw { tool: Tool::GrassText, .. } => {
            g.preview.clear();
            if g.doc.calibration.is_none() {
                g.status = "Text on the grass needs the camera: calibrate the picture first (the Camera tool shows how it fits).".into();
                return;
            }
            g.name_dialog = Some(NameDialog { target: p, player: None, text: rune::TextEdit::new(""), edit: None, grass: true });
        }
        Gesture::Draw { tool: Tool::Label, .. } => {
            g.preview.clear();
            let m = edit::Mapping::new(&g.doc);
            let ringed = m.ring_at(p, m.space()).and_then(|(c, r)| m.player_in_ring(c, r, m.space()));
            let hit = m.player_at(p).or(ringed).map(|d| (d.id.clone(), d.roster_id.is_some()));
            if let Some((id, true)) = &hit {
                // Who this is is known: the label says it.
                g.exec("label_player", json!({"id": id}), Some(Box::new(select_new)));
                return;
            }
            g.name_dialog = Some(NameDialog { target: p, player: hit.map(|h| h.0), text: rune::TextEdit::new(""), edit: None, grass: false });
        }
        Gesture::Draw { tool, points } => match edit::build(tool, &points, &g.doc) {
            Some(args) => g.exec("add_annotation", args, Some(Box::new(select_new))),
            None => g.preview.clear(),
        },
        Gesture::Handle { original, handle, current } if link_end_target(g, &original, handle, edit::handles(&current, &g.doc).iter().find(|h| h.0 == handle).map(|h| h.1).unwrap_or(p)).is_some() => {
            // Dropped on another link's end: move the end there, then join them (two undo steps:
            // the join, then the move).
            let at = edit::handles(&current, &g.doc).iter().find(|h| h.0 == handle).map(|h| h.1).unwrap_or(p);
            let (other, _) = link_end_target(g, &original, handle, at).expect("checked");
            let id = current.id.clone();
            let patch = edit::diff(&original, &current);
            g.exec(
                "update_annotations",
                json!({"updates": [{"id": id, "patch": patch}]}),
                Some(Box::new(move |g: &mut Gui, _: &serde_json::Value| {
                    g.exec("join_links", json!({"ids": [id, other]}), Some(Box::new(|g: &mut Gui, v: &serde_json::Value| {
                        select_new(g, v);
                        g.status = "Joined into one link (Ctrl+Z splits them again)".into();
                    })));
                })),
            );
        }
        Gesture::MoveMany { originals, current, .. } => {
            let updates: Vec<serde_json::Value> = originals.iter().zip(&current).map(|(o, c)| json!({"id": c.id, "patch": edit::diff(o, c)})).filter(|u| u["patch"].as_object().is_some_and(|o| !o.is_empty())).collect();
            if updates.is_empty() {
                g.preview.clear();
            } else {
                for a in &current {
                    if let Some(i) = g.doc.annotations.iter().position(|x| x.id == a.id) {
                        g.doc.annotations[i] = a.clone();
                    }
                }
                g.exec_quiet("update_annotations", json!({"updates": updates}));
            }
        }
        Gesture::Box { from, at, add } => box_select(g, from, at, add),
        Gesture::Handle { original, current, .. } | Gesture::Move { original, current, .. } => {
            let patch = edit::diff(&original, &current);
            if patch.as_object().is_some_and(|o| !o.is_empty()) {
                // A ring's labels follow it, in the same undo step.
                let followers = edit::followers(&original, &current, &g.doc);
                let mut updates = vec![json!({"id": current.id, "patch": patch})];
                for l in &followers {
                    if let Some(before) = g.doc.annotation(&l.id) {
                        updates.push(json!({"id": l.id, "patch": edit::diff(before, l)}));
                    }
                }
                // Show the moved drawings until the new picture arrives.
                for a in std::iter::once(&current).chain(&followers) {
                    if let Some(i) = g.doc.annotations.iter().position(|x| x.id == a.id) {
                        g.doc.annotations[i] = a.clone();
                    }
                }
                g.exec_quiet("update_annotations", json!({"updates": updates}));
            } else {
                g.preview.clear();
            }
        }
        Gesture::Pan { .. } => {}
        Gesture::Camera { grab, from, at, moved } => crate::camera_view::release(g, grab, from, at, moved),
    }
}

/// Selects `ids`: none, one (the usual inspector), or several together.
pub fn set_selection(g: &mut Gui, ids: Vec<String>) {
    match ids.len() {
        0 => g.select(None),
        1 => g.select(ids.into_iter().next()),
        n => {
            g.select(None);
            g.multi = ids;
            g.status = format!("{n} drawings selected");
        }
    }
    g.selected_player = None;
}

/// A finished selection box: the drawings wholly inside it (or, if none is, those it touches).
/// A click without dragging selects the player under it, or nothing.
fn box_select(g: &mut Gui, from: edit::Px, at: edit::Px, add: bool) {
    let scale = ViewMap::new(g).scale as f64;
    if ((at[0] - from[0]).powi(2) + (at[1] - from[1]).powi(2)).sqrt() * scale < 4.0 {
        if !add {
            let player = edit::Mapping::new(&g.doc).player_at(at).map(|d| d.id.clone());
            g.select(None);
            g.selected_player = player;
        }
        return;
    }
    let (x0, x1) = (from[0].min(at[0]), from[0].max(at[0]));
    let (y0, y1) = (from[1].min(at[1]), from[1].max(at[1]));
    let visible = |id: &str| g.doc.annotation(id).is_some_and(|a| !a.hidden);
    let bounds: Vec<(String, [f64; 4])> = g.groups.iter().filter(|x| visible(&x.id)).filter_map(|x| hit::bounds(x).map(|b| (x.id.clone(), b))).collect();
    let mut ids: Vec<String> = bounds.iter().filter(|(_, b)| b[0] >= x0 && b[2] <= x1 && b[1] >= y0 && b[3] <= y1).map(|(id, _)| id.clone()).collect();
    if ids.is_empty() {
        ids = bounds.iter().filter(|(_, b)| b[0] <= x1 && b[2] >= x0 && b[1] <= y1 && b[3] >= y0).map(|(id, _)| id.clone()).collect();
    }
    if add {
        let mut all = g.selection();
        all.extend(ids.into_iter().filter(|id| !g.selection().contains(id)));
        ids = all;
    }
    set_selection(g, ids);
}

/// While dragging an end of link `a` to `px`: another visible link whose end is within reach,
/// and where that end is (frame pixels).
fn link_end_target(g: &Gui, a: &Annotation, handle: edit::Handle, px: edit::Px) -> Option<(String, edit::Px)> {
    use football_notes_core::annotation::Shape;
    let Shape::Link(l) = &a.shape else { return None };
    let edit::Handle::Point(i) = handle else { return None };
    if i != 0 && i + 1 != l.points.len() {
        return None;
    }
    let reach = (GRAB * 1.6 / ViewMap::new(g).scale) as f64;
    let m = &edit::Mapping::new(&g.doc);
    g.doc
        .annotations
        .iter()
        .filter(|o| o.id != a.id && !o.hidden && o.space == a.space)
        .filter_map(|o| match &o.shape {
            Shape::Link(x) => Some((o, [x.points[0], *x.points.last()?])),
            _ => None,
        })
        .flat_map(|(o, ends)| ends.into_iter().filter_map(move |e| m.to_pixel(e, o.space).map(|q| (o.id.clone(), q))))
        .map(|(id, q)| (((q[0] - px[0]).powi(2) + (q[1] - px[1]).powi(2)).sqrt(), id, q))
        .filter(|(d, _, _)| *d <= reach)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, id, q)| (id, q))
}

/// Places a label with `text` from the name dialog.
pub fn place_label(g: &mut Gui, text: String) {
    let Some(d) = g.name_dialog.take() else { return };
    if text.trim().is_empty() {
        return;
    }
    if let Some(id) = d.edit {
        g.select(Some(id.clone()));
        g.patch_selected(json!({"text": text.trim()}), true);
        return;
    }
    if let Some(mut args) = edit::build(if d.grass { Tool::GrassText } else { Tool::Label }, &[d.target], &g.doc) {
        args["annotation"]["text"] = json!(text.trim());
        g.exec("add_annotation", args, Some(Box::new(select_new)));
    }
}

/// Mouse wheel: zoom at the pointer. Trackpad two-finger scroll: pan (pinch zooms). Shift +
/// wheel: pan sideways.
fn on_wheel(g: &mut Gui, e: WheelEvent, _tx: &mut Tx) -> bool {
    if !g.has_picture() || g.view_locked {
        return false;
    }
    if e.precise && !e.mods.ctrl {
        g.pan[0] += e.dx;
        g.pan[1] += e.dy;
        g.clamp_pan();
    } else if e.mods.shift {
        g.pan[0] += if e.dx != 0.0 { e.dx } else { e.dy };
        g.clamp_pan();
    } else {
        // Wheel up (content moving down, dy > 0) zooms in.
        let factor = (1.0 + e.dy * if e.precise { 0.004 } else { 0.0015 }).clamp(0.5, 2.0);
        g.zoom_by(factor, Some([e.x, e.y]));
    }
    true
}

fn on_magnify(g: &mut Gui, e: MagnifyEvent, _tx: &mut Tx) -> bool {
    if !g.has_picture() || g.view_locked {
        return false;
    }
    g.zoom_by((1.0 + e.delta).clamp(0.5, 2.0), Some([e.x, e.y]));
    true
}

/// The view bar over the picture's bottom-left corner: zoom out/in, the zoom, fit, actual
/// pixels, and the lock.
fn view_bar(g: &Gui) -> El {
    let k = crate::theme::kit();
    let pct = (ViewMap::new(g).scale * 100.0).round();
    row()
        .key("view-bar")
        .absolute(12.0, (g.viewport[1] - 46.0).max(0.0))
        .gap(4.0)
        .padding(4.0)
        .radius(8.0)
        .center_y()
        .fill(Color { a: 0.88, ..panel() })
        .border(1.0, border())
        .child(Button::new("−").disabled(g.zoom <= g.zoom_min() + 1e-3).on_press(|g: &mut Gui| g.zoom_by(1.0 / 1.25, None)).help("Zoom out (Ctrl+−)").build(&k).key("zoom-out"))
        .child(small(format!("{pct:.0}%")).w(44.0).key("zoom-value"))
        .child(Button::new("+").disabled(g.zoom >= ZOOM_MAX - 1e-3).on_press(|g: &mut Gui| g.zoom_by(1.25, None)).help("Zoom in (Ctrl++)").build(&k).key("zoom-in"))
        .child(Button::new("Fit").pressed(g.zoom <= ZOOM_MIN + 1e-3).on_press(|g: &mut Gui| g.fit_view()).help("Whole picture (Ctrl+0)").build(&k).key("zoom-fit"))
        .child(Button::new("1:1").on_press(|g: &mut Gui| g.actual_pixels()).help("Actual pixels (Ctrl+1)").build(&k).key("zoom-actual"))
        .child(
            Button::new("IDs")
                .pressed(g.show_ids)
                .on_press(|g: &mut Gui| g.show_ids = !g.show_ids)
                .help("Show every player's id tag; click one to pick that player (I)")
                .build(&k)
                .key("show-ids"),
        )
        .child(
            Button::new(if g.view_locked { "Locked" } else { "Lock" })
                .pressed(g.view_locked)
                .on_press(|g: &mut Gui| g.view_locked = !g.view_locked)
                .help("Keep the view still: Ctrl-drag and the wheel no longer move or zoom it (L)")
                .build(&k)
                .key("view-lock"),
        )
}
