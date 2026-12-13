//! Helpers around player detection shared by every front end.

use football_notes_core::document::Document;
use football_notes_core::players::{Class, Detection, Role};
use serde_json::{Value, json};

/// A detection whose team match was this close (ΔE2000 margin) is worth checking.
pub const UNSURE_MARGIN: f32 = 8.0;

pub fn iou(a: &[f64; 4], b: &[f64; 4]) -> f64 {
    let (w, h) = ((a[2].min(b[2]) - a[0].max(b[0])).max(0.0), (a[3].min(b[3]) - a[1].max(b[1])).max(0.0));
    let inter = w * h;
    let area = |r: &[f64; 4]| (r[2] - r[0]) * (r[3] - r[1]);
    inter / (area(a) + area(b) - inter).max(1e-9)
}

/// Carries locked team/role fixes (and ids) over to the new detections they overlap.
pub fn keep_manual_fixes(old: &[Detection], new: &mut [Detection]) {
    for o in old.iter().filter(|o| o.locked) {
        if let Some(n) = new.iter_mut().filter(|n| n.class == o.class && !n.locked).max_by(|a, b| iou(&a.bbox, &o.bbox).total_cmp(&iou(&b.bbox, &o.bbox)))
            && iou(&n.bbox, &o.bbox) > 0.5
        {
            n.team = o.team.clone();
            n.role = o.role;
            n.locked = true;
            n.id = o.id.clone();
        }
    }
}

fn r2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// Counts per team plus every detection's id, team, role and position.
pub fn summary(doc: &Document) -> Value {
    let teams: Vec<Value> = doc
        .teams
        .iter()
        .map(|t| {
            let n = doc.detections.iter().filter(|d| d.team.as_deref() == Some(t.id.as_str())).count();
            json!({"id": t.id, "name": t.name, "kit": t.kit.first().map(|c| c.to_hex()), "players": n})
        })
        .collect();
    let players: Vec<Value> = doc
        .detections
        .iter()
        .map(|d| {
            let mut v = json!({
                "id": d.id,
                "class": d.class,
                "role": d.role,
                "foot_px": [r2(d.foot[0]), r2(d.foot[1])],
            });
            if let Some(t) = &d.team {
                v["team"] = json!(t);
            }
            if let Some(p) = d.pitch {
                v["pitch"] = json!([r2(p[0]), r2(p[1])]);
            }
            if d.locked {
                v["locked"] = json!(true);
            }
            if d.team.is_some() && d.margin.is_some_and(|m| m < UNSURE_MARGIN) {
                v["unsure"] = json!(true);
            }
            v
        })
        .collect();
    json!({
        "people": doc.detections.iter().filter(|d| d.class == Class::Person).count(),
        "ball": doc.detections.iter().any(|d| d.class == Class::Ball),
        "teams": teams,
        "other": doc.detections.iter().filter(|d| d.role == Role::Other).count(),
        "unsure": doc.detections.iter().filter(|d| d.team.is_some() && d.margin.is_some_and(|m| m < UNSURE_MARGIN)).count(),
        "detections": players,
    })
}
