//! Team assignment from shirt colours.
//!
//! The shirt colour of each person is the median CIE Lab colour of the torso part of its mask
//! (rows 15–55% from the top), leaving out grass and near-black pixels. With kit colours (from
//! match data or set by hand) each person goes to the closest kit by CIEDE2000, and each kit
//! colour is then refitted to the frame to absorb white balance. Without kits the shirts are
//! grouped by similarity and the two largest groups become the teams. Locked detections (manual fixes) are never changed, and they pull
//! their team's colour towards themselves. People who match nothing well become `Other`
//! (referees, staff).

use football_notes_core::colorspace::{Grass, delta_e2000, hsv, lab, lab_to_rgb};
use football_notes_core::players::{Class, Detection, Role, Team};
use football_notes_core::style::Color;
use image::RgbImage;

#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// A shirt further than this (ΔE2000) from every refitted kit colour is `Other`.
    pub max_distance: f32,
    /// Without kits: shirt groups closer than this (average ΔE2000) are merged.
    pub group_distance: f32,
}

impl Default for Options {
    fn default() -> Self {
        Options { max_distance: 20.0, group_distance: 16.0 }
    }
}

/// Measures shirts and assigns teams. Returns the teams to keep: the given ones with their kit
/// colours refitted, or two new teams (`a`, `b`) when none were given.
pub fn assign(frame: &RgbImage, detections: &mut [Detection], teams: &[Team], opts: &Options) -> Vec<Team> {
    let colours: Vec<[f32; 3]> = frame.pixels().map(|p| hsv(p.0)).collect();
    let grass = Grass::learn(&colours, |_| true);
    let shirts: Vec<Option<[f32; 3]>> = detections.iter().map(|d| if d.class == Class::Person { shirt_lab(frame, d, grass) } else { None }).collect();
    for (d, s) in detections.iter_mut().zip(&shirts) {
        d.shirt = s.map(|c| {
            let [r, g, b] = lab_to_rgb(c);
            Color::rgb(r, g, b)
        });
    }
    let with_kits: Vec<&Team> = teams.iter().filter(|t| !t.kit.is_empty() && !t.measured).collect();
    if with_kits.len() >= 2 {
        assign_to_kits(detections, &shirts, teams, opts)
    } else {
        cluster(detections, &shirts, teams, opts)
    }
}

fn shirt_lab(frame: &RgbImage, d: &Detection, grass: Option<Grass>) -> Option<[f32; 3]> {
    let mut labs = Vec::new();
    // Grass-coloured but much brighter is a shirt (lime and yellow kits share grass's hue).
    let grass_l = grass.map(|g| g.lightness());
    let mut take = |x: u32, y: u32| {
        if x >= frame.width() || y >= frame.height() {
            return;
        }
        let p = frame.get_pixel(x, y).0;
        let c = hsv(p);
        let l = lab(p);
        let grassy = grass.is_some_and(|g| g.likeness(c) > 0.3) && grass_l.is_some_and(|gl| l[0] < gl + 18.0);
        if grassy || c[2] < 0.08 {
            return;
        }
        labs.push(l);
    };
    match &d.mask {
        Some(m) => {
            // The chest: the middle half of each torso row, so sleeves, arms and anyone beside
            // the player count less.
            let (top, bottom) = (m.y + m.h * 15 / 100, m.y + m.h * 55 / 100);
            let mut span = vec![(u32::MAX, 0u32); (bottom - top) as usize];
            m.for_each_on(|x, y| {
                if (top..bottom).contains(&y) {
                    let s = &mut span[(y - top) as usize];
                    *s = (s.0.min(x), s.1.max(x));
                }
            });
            m.for_each_on(|x, y| {
                if (top..bottom).contains(&y) {
                    let (a, b) = span[(y - top) as usize];
                    let q = (b - a) / 4;
                    if x >= a + q && x <= b - q {
                        take(x, y);
                    }
                }
            });
        }
        None => {
            let [x0, y0, x1, y1] = d.bbox;
            let (w, h) = (x1 - x0, y1 - y0);
            for y in (y0 + 0.15 * h) as u32..(y0 + 0.55 * h) as u32 {
                for x in (x0 + 0.3 * w) as u32..(x0 + 0.7 * w) as u32 {
                    take(x, y);
                }
            }
        }
    }
    if labs.len() < 6 {
        return None;
    }
    Some(dominant(&labs))
}

/// The median of the larger of two colour clusters, so a teammate or opponent overlapping the
/// torso (or a big shirt number) does not shift the shirt colour.
fn dominant(labs: &[[f32; 3]]) -> [f32; 3] {
    let lightest = labs.iter().copied().max_by(|a, b| a[0].total_cmp(&b[0])).unwrap();
    let darkest = labs.iter().copied().min_by(|a, b| a[0].total_cmp(&b[0])).unwrap();
    let mut centres = [lightest, darkest];
    let d2 = |a: &[f32; 3], b: &[f32; 3]| (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f32>();
    let mut parts: [Vec<[f32; 3]>; 2] = [Vec::new(), Vec::new()];
    for _ in 0..6 {
        parts = [Vec::new(), Vec::new()];
        for c in labs {
            let i = (d2(c, &centres[1]) < d2(c, &centres[0])) as usize;
            parts[i].push(*c);
        }
        for (centre, part) in centres.iter_mut().zip(&parts) {
            if !part.is_empty() {
                *centre = median_lab(part);
            }
        }
    }
    let big = if parts[0].len() >= parts[1].len() { 0 } else { 1 };
    // One colour with light and shade (ΔE 10–20 between the halves): use everything. Two
    // different shirts overlapping are much further apart.
    if delta_e2000(centres[0], centres[1]) < 25.0 { median_lab(labs) } else { centres[big] }
}

fn median_lab(labs: &[[f32; 3]]) -> [f32; 3] {
    let mut out = [0f32; 3];
    for (k, o) in out.iter_mut().enumerate() {
        let mut v: Vec<f32> = labs.iter().map(|c| c[k]).collect();
        v.sort_by(|a, b| a.total_cmp(b));
        *o = v[v.len() / 2];
    }
    out
}

fn color_lab(c: Color) -> [f32; 3] {
    lab([c.r, c.g, c.b])
}

fn lab_color(c: [f32; 3]) -> Color {
    let [r, g, b] = lab_to_rgb(c);
    Color::rgb(r, g, b)
}

/// Nearest and runner-up distances to a set of references.
fn nearest(c: [f32; 3], refs: &[[f32; 3]]) -> (usize, f32, f32) {
    let mut best = (0, f32::INFINITY, f32::INFINITY);
    for (i, r) in refs.iter().enumerate() {
        let d = delta_e2000(c, *r);
        if d < best.1 {
            best = (i, d, best.1);
        } else if d < best.2 {
            best.2 = d;
        }
    }
    best
}

fn assign_to_kits(detections: &mut [Detection], shirts: &[Option<[f32; 3]>], teams: &[Team], opts: &Options) -> Vec<Team> {
    // References: each team's shirt, then goalkeeper shirts.
    struct Ref {
        team: usize,
        keeper: bool,
        lab: [f32; 3],
    }
    let mut refs: Vec<Ref> = Vec::new();
    for (t, team) in teams.iter().enumerate() {
        if let Some(k) = team.kit.first() {
            refs.push(Ref { team: t, keeper: false, lab: color_lab(*k) });
        }
        refs.extend(team.goalkeeper.iter().map(|k| Ref { team: t, keeper: true, lab: color_lab(*k) }));
    }
    for round in 0..3 {
        let labs: Vec<[f32; 3]> = refs.iter().map(|r| r.lab).collect();
        let mut members: Vec<Vec<[f32; 3]>> = vec![Vec::new(); refs.len()];
        for (d, s) in detections.iter_mut().zip(shirts) {
            let Some(s) = *s else { continue };
            if d.locked {
                if let Some(i) = d.team.as_ref().and_then(|t| teams.iter().position(|x| &x.id == t)) {
                    let keeper = d.role == Role::Goalkeeper;
                    if let Some(r) = refs.iter().position(|r| r.team == i && r.keeper == keeper) {
                        members[r].push(s);
                    }
                }
                continue;
            }
            let (i, best, second) = nearest(s, &labs);
            d.margin = Some(second - best);
            // Loose at first, while the kit colours still carry the broadcast's lighting error;
            // strict once they have been refitted to this frame.
            let limit = if round == 2 { opts.max_distance } else { 35.0 };
            if best > limit {
                d.team = None;
                d.role = Role::Other;
                continue;
            }
            d.team = Some(teams[refs[i].team].id.clone());
            d.role = if refs[i].keeper { Role::Goalkeeper } else { Role::Outfield };
            members[i].push(s);
        }
        if round == 2 {
            break;
        }
        // Refit each outfield kit to this frame's lighting: the median of its members.
        for (r, m) in refs.iter_mut().zip(&members) {
            if !r.keeper && m.len() >= 3 {
                r.lab = median_lab(m);
            }
        }
    }
    // The given kit colours are kept; the refit only steers assignment.
    teams.to_vec()
}

/// Two teams from the shirt colours alone. Shirts are grouped bottom-up (average linkage on
/// CIEDE2000) until groups differ by more than `group_distance`; the two largest groups are the
/// teams, and people in small groups (keepers, referees, staff) are `Other`. Locked detections
/// keep their team and name the group they fall in.
fn cluster(detections: &mut [Detection], shirts: &[Option<[f32; 3]>], teams: &[Team], opts: &Options) -> Vec<Team> {
    let idx: Vec<usize> = (0..detections.len()).filter(|&i| shirts[i].is_some()).collect();
    let pts: Vec<[f32; 3]> = idx.iter().map(|&i| shirts[i].unwrap()).collect();
    let ids: Vec<String> = if teams.len() == 2 { teams.iter().map(|t| t.id.clone()).collect() } else { vec!["a".into(), "b".into()] };
    if pts.len() < 2 {
        return teams.to_vec();
    }
    let n = pts.len();
    let dist: Vec<Vec<f32>> = (0..n).map(|i| (0..n).map(|j| delta_e2000(pts[i], pts[j])).collect()).collect();
    let mut groups: Vec<Vec<usize>> = (0..n).map(|i| vec![i]).collect();
    loop {
        let mut best = (0, 0, f32::INFINITY);
        for a in 0..groups.len() {
            for b in a + 1..groups.len() {
                let sum: f32 = groups[a].iter().flat_map(|&i| groups[b].iter().map(move |&j| (i, j))).map(|(i, j)| dist[i][j]).sum();
                let avg = sum / (groups[a].len() * groups[b].len()) as f32;
                if avg < best.2 {
                    best = (a, b, avg);
                }
            }
        }
        if best.2 > opts.group_distance {
            break;
        }
        let merged = groups.remove(best.1);
        groups[best.0].extend(merged);
    }
    groups.sort_by_key(|g| std::cmp::Reverse(g.len()));
    let mut team_groups: Vec<&Vec<usize>> = groups.iter().take(2).filter(|g| g.len() >= 2).collect();
    let mut centres: Vec<[f32; 3]> = team_groups.iter().map(|g| median_lab(&g.iter().map(|&i| pts[i]).collect::<Vec<_>>())).collect();
    // Which team id each group gets: the one most of its locked members carry, else in order.
    let mut names: Vec<String> = Vec::new();
    for g in &team_groups {
        let mut votes: Vec<(String, usize)> = Vec::new();
        for &k in g.iter() {
            let d = &detections[idx[k]];
            if let (true, Some(t)) = (d.locked, d.team.clone()) {
                match votes.iter_mut().find(|(id, _)| *id == t) {
                    Some(v) => v.1 += 1,
                    None => votes.push((t, 1)),
                }
            }
        }
        votes.sort_by_key(|v| std::cmp::Reverse(v.1));
        let pick = votes.into_iter().map(|v| v.0).find(|t| ids.contains(t) && !names.contains(t));
        names.push(pick.unwrap_or_else(|| ids.iter().find(|t| !names.contains(t)).cloned().unwrap_or_default()));
    }
    // No hand-fixed players to go by: keep the teams already known (from earlier frames, or an
    // earlier run) on the kits nearest theirs. Naming by group size would swap the teams whenever
    // the other one has more players in view.
    let any_locked = team_groups.iter().any(|g| g.iter().any(|&k| detections[idx[k]].locked));
    let kits: Vec<[f32; 3]> = teams.iter().filter_map(|t| t.kit.first().map(|c| color_lab(*c))).collect();
    if !any_locked && ids.len() == 2 && kits.len() == 2 && teams.len() == 2 {
        match centres.len() {
            2 => {
                let straight = delta_e2000(centres[0], kits[0]) + delta_e2000(centres[1], kits[1]);
                let crossed = delta_e2000(centres[0], kits[1]) + delta_e2000(centres[1], kits[0]);
                names = if straight <= crossed { vec![ids[0].clone(), ids[1].clone()] } else { vec![ids[1].clone(), ids[0].clone()] };
            }
            1 => names = vec![ids[(delta_e2000(centres[0], kits[1]) < delta_e2000(centres[0], kits[0])) as usize].clone()],
            _ => {}
        }
    }
    if names.len() == 2 && ids.iter().position(|t| *t == names[0]) > ids.iter().position(|t| *t == names[1]) {
        names.swap(0, 1);
        centres.swap(0, 1);
        team_groups.swap(0, 1);
    }
    let group_of = |k: usize| team_groups.iter().position(|g| g.contains(&k));
    for (k, &i) in idx.iter().enumerate() {
        let d = &mut detections[i];
        if d.locked {
            continue;
        }
        let (near, best, second) = nearest(pts[k], &centres);
        d.margin = Some(second - best);
        match group_of(k) {
            Some(gi) => {
                d.team = Some(names[gi].clone());
                d.role = Role::Outfield;
                d.margin = Some(if centres.len() == 2 { delta_e2000(pts[k], centres[1 - gi]) - delta_e2000(pts[k], centres[gi]) } else { second - best });
            }
            None if best <= opts.group_distance => {
                // A lone shirt that is still close to a team (e.g. in shadow) joins it.
                d.team = Some(names[near].clone());
                d.role = Role::Outfield;
            }
            None => {
                d.team = None;
                d.role = Role::Other;
            }
        }
    }
    names
        .iter()
        .zip(&centres)
        .map(|(id, c)| {
            let old = teams.iter().find(|t| &t.id == id);
            Team {
                id: id.clone(),
                name: old.map_or_else(|| format!("Team {}", id.to_uppercase()), |t| t.name.clone()),
                kit: vec![lab_color(*c)],
                goalkeeper: old.map_or_else(Vec::new, |t| t.goalkeeper.clone()),
                measured: true,
            }
        })
        .collect()
}
#[cfg(test)]
mod tests {
    use super::*;
    use football_notes_core::players::Mask;
    use image::Rgb;

    /// A frame of grass with solid-coloured "players" in a row.
    fn scene(kits: &[[u8; 3]]) -> (RgbImage, Vec<Detection>) {
        let mut img = RgbImage::from_pixel(60 + 40 * kits.len() as u32, 100, Rgb([60, 140, 64]));
        let mut dets = Vec::new();
        for (i, k) in kits.iter().enumerate() {
            let x0 = 30 + 40 * i as u32;
            for y in 20..80 {
                for x in x0..x0 + 16 {
                    img.put_pixel(x, y, Rgb(*k));
                }
            }
            let mask = Mask::from_bitmap(x0, 20, 16, 60, &vec![true; 16 * 60]);
            dets.push(Detection {
                id: format!("p{}", i + 1),
                class: Class::Person,
                score: 0.9,
                bbox: [x0 as f64, 20.0, (x0 + 16) as f64, 80.0],
                foot: [(x0 + 8) as f64, 80.0],
                pitch: None,
                mask: Some(mask),
                team: None,
                role: Role::Unknown,
                locked: false,
                margin: None,
                shirt: None,
                roster_id: None,
            });
        }
        (img, dets)
    }

    #[test]
    fn known_teams_keep_their_names_when_the_other_team_has_more_players_in_view() {
        let (img, mut dets) = scene(&[NAVY, NAVY, YELLOW, YELLOW, YELLOW]);
        let teams = assign(&img, &mut dets, &[], &Options::default());
        let yellow_team = dets[2].team.clone().unwrap();
        // Next frame: more navy shirts than yellow now.
        let (img, mut dets) = scene(&[YELLOW, NAVY, NAVY, YELLOW, NAVY]);
        assign(&img, &mut dets, &teams, &Options::default());
        assert_eq!(dets[0].team.as_ref(), Some(&yellow_team));
        assert_eq!(dets[3].team.as_ref(), Some(&yellow_team));
        assert!(dets[1].team.as_ref() != Some(&yellow_team));
    }

    const SKY: [u8; 3] = [108, 171, 221];
    const NAVY: [u8; 3] = [20, 30, 60];
    const YELLOW: [u8; 3] = [230, 220, 40];

    #[test]
    fn clusters_two_teams_and_leaves_the_odd_one_out() {
        let (img, mut dets) = scene(&[SKY, NAVY, SKY, NAVY, SKY, NAVY, SKY, YELLOW]);
        let teams = assign(&img, &mut dets, &[], &Options::default());
        assert_eq!(teams.len(), 2);
        let team_of = |i: usize| dets[i].team.clone();
        assert_eq!(team_of(0), team_of(2));
        assert_eq!(team_of(1), team_of(3));
        assert_ne!(team_of(0), team_of(1));
        assert_eq!(dets[7].role, Role::Other);
        assert_eq!(dets[7].team, None);
    }

    #[test]
    fn kits_decide_the_team_and_locks_are_respected() {
        let (img, mut dets) = scene(&[SKY, NAVY, SKY, NAVY]);
        let teams = vec![
            Team { id: "mci".into(), name: "Man City".into(), kit: vec![Color::rgb(108, 171, 221)], goalkeeper: vec![], measured: false },
            Team { id: "che".into(), name: "Chelsea".into(), kit: vec![Color::rgb(3, 70, 148)], goalkeeper: vec![], measured: false },
        ];
        dets[3].team = Some("mci".into());
        dets[3].locked = true;
        assign(&img, &mut dets, &teams, &Options::default());
        assert_eq!(dets[0].team.as_deref(), Some("mci"));
        assert_eq!(dets[1].team.as_deref(), Some("che"));
        assert_eq!(dets[3].team.as_deref(), Some("mci"), "locked stays");
        assert!(dets[0].margin.unwrap() > 10.0);
    }
}
