//! The viewport: the rendered picture, an overlay with the drawing being made or dragged (drawn
//! from the same flattened primitives the renderer paints, so it is already in perspective),
//! selection handles, and the pointer gestures.

use football_notes_render::hit;
use football_notes_render::prim::Prim;
use rune::{Color, Drag, El, LineCap, MagnifyEvent, Phase, Shape, SurfaceFit, Tx, WheelEvent, canvas, el};
use serde_json::json;

use crate::edit::{self, Tool};
use crate::state::{Gesture, Gui, NameDialog, ViewMap, select_new};
use crate::theme::{accent, rgba, stage};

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
        .on_pointer_move_local(|g: &mut Gui, e: rune::PointerEvent, _: &mut Tx| {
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
}

fn overlay(g: &Gui, m: &ViewMap) -> Shape {
    let mut s = Shape::new();
    // The selected player's box.
    if let Some(d) = g.selected_player.as_ref().and_then(|id| g.doc.detection(id)) {
        let a = m.to_view([d.bbox[0], d.bbox[1]]);
        let b = m.to_view([d.bbox[2], d.bbox[3]]);
        s = s.stroke(vec![a, [b[0], a[1]], b, [a[0], b[1]], a], 1.5, Color { a: 0.9, ..accent() });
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
    // Selection: outline and handles.
    if g.gesture.is_none()
        && let Some(a) = g.selected_annotation()
    {
        if let Some(b) = g.groups.iter().find(|x| x.id == a.id).and_then(hit::bounds) {
            let p0 = m.to_view([b[0] - 4.0, b[1] - 4.0]);
            let p1 = m.to_view([b[2] + 4.0, b[3] + 4.0]);
            s = s.stroke(vec![p0, [p1[0], p0[1]], p1, [p0[0], p1[1]], p0], 1.0, Color { a: 0.7, ..accent() });
        }
        for (_, p) in edit::handles(a, &g.doc) {
            let v = m.to_view(p);
            s = s.line(v, v, 11.0, LineCap::Round, Color { r: 0.0, g: 0.0, b: 0.0, a: 0.6 }).line(v, v, 8.0, LineCap::Round, accent());
        }
    }
    s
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

fn on_drag(g: &mut Gui, d: &mut Drag, _tx: &mut Tx) {
    if !g.has_picture() {
        return;
    }
    let m = ViewMap::new(g);
    let p = m.to_frame([d.x, d.y]);
    match d.phase {
        Phase::Down => down(g, &m, p, [d.x, d.y], d.clicks),
        Phase::Move => drag_to(g, p, [d.x, d.y]),
        Phase::Up => up(g, p),
    }
}

fn down(g: &mut Gui, m: &ViewMap, p: edit::Px, view: [f32; 2], clicks: u32) {
    g.error = None;
    match g.tool {
        Tool::Select => {
            let grab = (GRAB / m.scale) as f64;
            // A handle of the selected drawing?
            if let Some(a) = g.selected_annotation().cloned() {
                let near = edit::handles(&a, &g.doc).into_iter().find(|(_, h)| ((h[0] - p[0]).powi(2) + (h[1] - p[1]).powi(2)).sqrt() <= grab);
                if let Some((handle, _)) = near {
                    g.gesture = Some(Gesture::Handle { current: a.clone(), original: a, handle });
                    return;
                }
            }
            let hit = hit::hit_test(g.groups.iter(), nalgebra::Point2::new(p[0], p[1]), grab).map(str::to_string);
            match hit.and_then(|id| g.doc.annotation(&id).cloned()) {
                Some(a) => {
                    g.select(Some(a.id.clone()));
                    g.selected_player = None;
                    g.gesture = Some(Gesture::Move { current: a.clone(), original: a, from: p });
                }
                None => {
                    // A player? Select them; otherwise pan.
                    let player = edit::Mapping::new(&g.doc).player_at(p).map(|d| d.id.clone());
                    g.select(None);
                    g.selected_player = player;
                    g.gesture = Some(Gesture::Pan { start: view, pan: g.pan });
                }
            }
        }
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

fn drag_to(g: &mut Gui, p: edit::Px, view: [f32; 2]) {
    let Some(gesture) = g.gesture.clone() else { return };
    match gesture {
        Gesture::Draw { tool, mut points } => {
            if tool.is_multi_click() {
                return;
            }
            if tool == Tool::Freehand {
                points.push(p);
            } else {
                *points.last_mut().expect("starts with two") = p;
            }
            refresh_draft(g, tool, &points);
            g.gesture = Some(Gesture::Draw { tool, points });
        }
        Gesture::Handle { original, handle, .. } => {
            if let Some(a) = edit::move_handle(&original, handle, p, &g.doc) {
                g.preview = g.flatten(&a);
                g.gesture = Some(Gesture::Handle { original, handle, current: a });
            }
        }
        Gesture::Move { original, from, .. } => {
            if let Some(a) = edit::translate(&original, from, p, &g.doc) {
                g.preview = g.flatten(&a);
                g.gesture = Some(Gesture::Move { original, from, current: a });
            }
        }
        Gesture::Pan { start, pan } => g.pan = [pan[0] + view[0] - start[0], pan[1] + view[1] - start[1]],
    }
}

fn up(g: &mut Gui, p: edit::Px) {
    let Some(gesture) = g.gesture.take() else { return };
    match gesture {
        Gesture::Draw { tool, points } if tool.is_multi_click() => {
            g.gesture = Some(Gesture::Draw { tool, points });
        }
        Gesture::Draw { tool: Tool::Label, .. } => {
            g.preview.clear();
            let hit = edit::Mapping::new(&g.doc).player_at(p).map(|d| (d.id.clone(), d.roster_id.is_some()));
            if let Some((id, true)) = &hit {
                // Who this is is known: the label says it.
                g.exec("label_player", json!({"id": id}), Some(Box::new(select_new)));
                return;
            }
            g.name_dialog = Some(NameDialog { target: p, player: hit.map(|h| h.0), text: rune::TextEdit::new("") });
        }
        Gesture::Draw { tool, points } => match edit::build(tool, &points, &g.doc) {
            Some(args) => g.exec("add_annotation", args, Some(Box::new(select_new))),
            None => g.preview.clear(),
        },
        Gesture::Handle { original, current, .. } | Gesture::Move { original, current, .. } => {
            let patch = edit::diff(&original, &current);
            if patch.as_object().is_some_and(|o| !o.is_empty()) {
                // Show the moved drawing until the new picture arrives.
                if let Some(i) = g.doc.annotations.iter().position(|a| a.id == current.id) {
                    g.doc.annotations[i] = current.clone();
                }
                g.exec_quiet("update_annotation", json!({"id": current.id, "patch": patch}));
            } else {
                g.preview.clear();
            }
        }
        Gesture::Pan { .. } => {}
    }
}

/// Places a label with `text` from the name dialog.
pub fn place_label(g: &mut Gui, text: String) {
    let Some(d) = g.name_dialog.take() else { return };
    if text.trim().is_empty() {
        return;
    }
    if let Some(mut args) = edit::build(Tool::Label, &[d.target], &g.doc) {
        args["annotation"]["text"] = json!(text.trim());
        g.exec("add_annotation", args, Some(Box::new(select_new)));
    }
}

fn zoom_at(g: &mut Gui, factor: f32, at: [f32; 2]) {
    let m = ViewMap::new(g);
    let before = m.to_frame(at);
    g.zoom = (g.zoom * factor).clamp(0.25, 12.0);
    let m2 = ViewMap::new(g);
    let after = m2.to_view(before);
    g.pan[0] += at[0] - after[0];
    g.pan[1] += at[1] - after[1];
}

fn on_wheel(g: &mut Gui, e: WheelEvent, _tx: &mut Tx) -> bool {
    if !g.has_picture() {
        return false;
    }
    let factor = (1.0 - e.dy * if e.precise { 0.004 } else { 0.0015 }).clamp(0.5, 2.0);
    zoom_at(g, factor, [e.x, e.y]);
    true
}

fn on_magnify(g: &mut Gui, e: MagnifyEvent, _tx: &mut Tx) -> bool {
    if !g.has_picture() {
        return false;
    }
    zoom_at(g, (1.0 + e.delta).clamp(0.5, 2.0), [e.x, e.y]);
    true
}
