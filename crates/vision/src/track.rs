//! Following players through a shot: each frame's people matched to the previous frame's by where
//! they stand on the pitch (metres, so a camera pan or zoom doesn't move them), with their
//! running direction predicted and their team as a tie-breaker.

use serde::{Deserialize, Serialize};

/// A person found in one frame, on the pitch.
#[derive(Clone, Debug)]
pub struct Spot {
    /// Foot point on the grass, metres.
    pub pitch: [f64; 2],
    pub team: Option<String>,
    pub score: f32,
}

/// One player through the shot.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Track {
    pub id: usize,
    /// The team most of its detections were given.
    pub team: Option<String>,
    /// First frame (index into the shot).
    pub start: usize,
    /// Per frame from `start`: which of that frame's spots it is, if it was seen.
    pub spots: Vec<Option<usize>>,
    /// Per frame from `start`: where it was seen.
    pub raw: Vec<Option<[f64; 2]>>,
    /// Per frame from `start`: smoothed, with gaps filled. What to draw with.
    pub path: Vec<[f64; 2]>,
}

impl Track {
    /// One past its last frame.
    pub fn end(&self) -> usize {
        self.start + self.path.len()
    }

    pub fn at(&self, frame: usize) -> Option<[f64; 2]> {
        frame.checked_sub(self.start).and_then(|i| self.path.get(i)).copied()
    }

    pub fn spot_at(&self, frame: usize) -> Option<usize> {
        frame.checked_sub(self.start).and_then(|i| self.spots.get(i)).copied().flatten()
    }

    /// Frames it was actually seen in.
    pub fn hits(&self) -> usize {
        self.spots.iter().filter(|s| s.is_some()).count()
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// Match a spot this far (metres) from where the track is expected …
    pub gate: f64,
    /// … plus this much per frame the track has gone unseen …
    pub gate_growth: f64,
    /// … up to this.
    pub max_gate: f64,
    /// Added to the distance when the teams disagree (metres).
    pub team_penalty: f64,
    /// A track unseen for this many frames has ended.
    pub max_missed: usize,
    /// Tracks seen in fewer frames are dropped (false detections, people passing the edge).
    pub min_hits: usize,
    /// A spot below this score doesn't start a track (it can still continue one).
    pub start_score: f32,
    /// Smoothing of the path: Gaussian sigma in frames.
    pub smooth_sigma: f64,
    /// Before a spot starts a new track, it may still join a same-team track this far away
    /// (metres): feet jump when two players overlap and their boxes merge.
    pub rescue_gate: f64,
    /// Join a track that ended to one that starts up to this many frames later (a player
    /// leaving the picture and coming back, a long overlap) …
    pub stitch_gap: usize,
    /// … if the second starts within this much of the first's end, plus `stitch_speed` per frame
    /// between them (metres).
    pub stitch_reach: f64,
    pub stitch_speed: f64,
}

impl Default for Options {
    fn default() -> Self {
        Options { gate: 1.2, gate_growth: 0.08, max_gate: 4.0, team_penalty: 1.0, max_missed: 45, min_hits: 20, start_score: 0.35, smooth_sigma: 12.0, rescue_gate: 3.0, stitch_gap: 120, stitch_reach: 1.5, stitch_speed: 0.1 }
    }
}

struct Live {
    team_votes: Vec<(String, usize)>,
    start: usize,
    spots: Vec<Option<usize>>,
    raw: Vec<Option<[f64; 2]>>,
    pos: [f64; 2],
    /// Metres per frame.
    vel: [f64; 2],
    missed: usize,
}

impl Live {
    fn team(&self) -> Option<&str> {
        self.team_votes.iter().max_by_key(|(_, n)| *n).map(|(t, _)| t.as_str())
    }

    fn vote(&mut self, team: &Option<String>) {
        if let Some(t) = team {
            match self.team_votes.iter_mut().find(|(x, _)| x == t) {
                Some((_, n)) => *n += 1,
                None => self.team_votes.push((t.clone(), 1)),
            }
        }
    }
}

/// Tracks through `frames` (each frame's spots), longest-lived first by start.
pub fn track(frames: &[Vec<Spot>], opts: Options) -> Vec<Track> {
    let mut live: Vec<Live> = Vec::new();
    let mut done: Vec<Live> = Vec::new();
    for (f, spots) in frames.iter().enumerate() {
        // Every pair within reach, cheapest first.
        let mut pairs: Vec<(f64, usize, usize)> = Vec::new();
        for (k, t) in live.iter().enumerate() {
            let ahead = (t.missed + 1) as f64;
            let pred = [t.pos[0] + t.vel[0] * ahead, t.pos[1] + t.vel[1] * ahead];
            let gate = (opts.gate + opts.gate_growth * t.missed as f64).min(opts.max_gate);
            for (j, s) in spots.iter().enumerate() {
                let d = ((s.pitch[0] - pred[0]).powi(2) + (s.pitch[1] - pred[1]).powi(2)).sqrt();
                if d > gate {
                    continue;
                }
                let clash = matches!((t.team(), s.team.as_deref()), (Some(a), Some(b)) if a != b);
                pairs.push((d + if clash { opts.team_penalty } else { 0.0 }, k, j));
            }
        }
        pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut track_taken = vec![false; live.len()];
        let mut spot_taken = vec![false; spots.len()];
        for (_, k, j) in pairs {
            if track_taken[k] || spot_taken[j] {
                continue;
            }
            track_taken[k] = true;
            spot_taken[j] = true;
            let t = &mut live[k];
            let s = &spots[j];
            let gap = (t.missed + 1) as f64;
            let step = [(s.pitch[0] - t.pos[0]) / gap, (s.pitch[1] - t.pos[1]) / gap];
            // Foot points jump around (legs, boxes): the velocity follows slowly.
            t.vel = [0.85 * t.vel[0] + 0.15 * step[0], 0.85 * t.vel[1] + 0.15 * step[1]];
            t.pos = s.pitch;
            t.missed = 0;
            t.spots.push(Some(j));
            t.raw.push(Some(s.pitch));
            t.vote(&s.team);
        }
        // Second chance, wider, for what is left: same team only.
        let mut rescue: Vec<(f64, usize, usize)> = Vec::new();
        for (k, t) in live.iter().enumerate().filter(|(k, _)| !track_taken[*k]) {
            let ahead = (t.missed + 1) as f64;
            let pred = [t.pos[0] + t.vel[0] * ahead, t.pos[1] + t.vel[1] * ahead];
            for (j, s) in spots.iter().enumerate().filter(|(j, _)| !spot_taken[*j]) {
                let d = ((s.pitch[0] - pred[0]).powi(2) + (s.pitch[1] - pred[1]).powi(2)).sqrt();
                let same = matches!((t.team(), s.team.as_deref()), (Some(a), Some(b)) if a == b) || (t.team().is_none() && s.team.is_none());
                if same && d <= opts.rescue_gate {
                    rescue.push((d, k, j));
                }
            }
        }
        rescue.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (_, k, j) in rescue {
            if track_taken[k] || spot_taken[j] {
                continue;
            }
            track_taken[k] = true;
            spot_taken[j] = true;
            let t = &mut live[k];
            // A jump: take the place, keep the velocity.
            t.pos = spots[j].pitch;
            t.missed = 0;
            t.spots.push(Some(j));
            t.raw.push(Some(spots[j].pitch));
            t.vote(&spots[j].team);
        }
        for (k, t) in live.iter_mut().enumerate() {
            if !track_taken[k] {
                t.missed += 1;
                t.spots.push(None);
                t.raw.push(None);
            }
        }
        let (ended, going): (Vec<Live>, Vec<Live>) = live.into_iter().partition(|t| t.missed > opts.max_missed);
        done.extend(ended);
        live = going;
        for (j, s) in spots.iter().enumerate() {
            if !spot_taken[j] && s.score >= opts.start_score {
                let mut t = Live { team_votes: Vec::new(), start: f, spots: vec![Some(j)], raw: vec![Some(s.pitch)], pos: s.pitch, vel: [0.0; 2], missed: 0 };
                t.vote(&s.team);
                live.push(t);
            }
        }
    }
    done.extend(live);
    for t in &mut done {
        while t.spots.last().is_some_and(|s| s.is_none()) {
            t.spots.pop();
            t.raw.pop();
        }
    }
    let done = stitch(done, &opts);
    let mut out: Vec<Track> = done
        .into_iter()
        .filter_map(|t| {
            let hits = t.spots.iter().filter(|s| s.is_some()).count();
            (hits >= opts.min_hits).then(|| Track { id: 0, team: t.team().map(String::from), start: t.start, path: smooth_path(&t.raw, opts.smooth_sigma), spots: t.spots, raw: t.raw })
        })
        .collect();
    out.sort_by_key(|t| t.start);
    for (i, t) in out.iter_mut().enumerate() {
        t.id = i + 1;
    }
    out
}

/// Joins tracks that are one player: the second starts soon after the first ends, near where it
/// ended, on the same team. Closest pairs first; each track joins at most one before and one
/// after.
fn stitch(mut tracks: Vec<Live>, opts: &Options) -> Vec<Live> {
    loop {
        let mut best: Option<(f64, usize, usize)> = None;
        for (a, ta) in tracks.iter().enumerate() {
            let end = ta.start + ta.spots.len();
            let Some(last) = ta.raw.iter().rev().flatten().next() else { continue };
            for (b, tb) in tracks.iter().enumerate() {
                if a == b || tb.start < end || tb.start - end > opts.stitch_gap {
                    continue;
                }
                if ta.team() != tb.team() {
                    continue;
                }
                let Some(first) = tb.raw.iter().flatten().next() else { continue };
                let gap = (tb.start - end + 1) as f64;
                let d = ((first[0] - last[0]).powi(2) + (first[1] - last[1]).powi(2)).sqrt();
                if d <= opts.stitch_reach + opts.stitch_speed * gap {
                    // Prefer close in space and time.
                    let cost = d + 0.02 * gap;
                    if best.is_none_or(|x| cost < x.0) {
                        best = Some((cost, a, b));
                    }
                }
            }
        }
        let Some((_, a, b)) = best else { return tracks };
        let tb = tracks.remove(b);
        let a = if b < a { a - 1 } else { a };
        let ta = &mut tracks[a];
        let end = ta.start + ta.spots.len();
        for _ in end..tb.start {
            ta.spots.push(None);
            ta.raw.push(None);
        }
        ta.spots.extend(tb.spots);
        ta.raw.extend(tb.raw);
        for (team, n) in tb.team_votes {
            match ta.team_votes.iter_mut().find(|(x, _)| *x == team) {
                Some((_, m)) => *m += n,
                None => ta.team_votes.push((team, n)),
            }
        }
    }
}

/// Gaps filled with straight lines, then a weighted straight-line fit over time read at each
/// frame (no lag at the ends).
fn smooth_path(raw: &[Option<[f64; 2]>], sigma: f64) -> Vec<[f64; 2]> {
    let n = raw.len();
    let known: Vec<usize> = (0..n).filter(|&i| raw[i].is_some()).collect();
    let mut filled = vec![[0.0; 2]; n];
    for i in 0..n {
        filled[i] = match raw[i] {
            Some(p) => p,
            None => {
                let a = known.iter().rev().find(|&&k| k < i).copied();
                let b = known.iter().find(|&&k| k > i).copied();
                match (a, b) {
                    (Some(a), Some(b)) => {
                        let t = (i - a) as f64 / (b - a) as f64;
                        let (pa, pb) = (raw[a].expect("known"), raw[b].expect("known"));
                        [pa[0] + (pb[0] - pa[0]) * t, pa[1] + (pb[1] - pa[1]) * t]
                    }
                    (Some(a), None) => raw[a].expect("known"),
                    (None, Some(b)) => raw[b].expect("known"),
                    (None, None) => [0.0; 2],
                }
            }
        };
    }
    if sigma <= 0.0 {
        return filled;
    }
    let reach = (3.0 * sigma).ceil() as usize;
    (0..n)
        .map(|i| {
            let (mut s0, mut s1, mut s2) = (0.0, 0.0, 0.0);
            let (mut m0, mut m1) = ([0.0; 2], [0.0; 2]);
            for j in i.saturating_sub(reach)..(i + reach + 1).min(n) {
                let d = j as f64 - i as f64;
                // Seen frames count fully, filled ones a little.
                let w = (-(d * d) / (2.0 * sigma * sigma)).exp() * if raw[j].is_some() { 1.0 } else { 0.2 };
                s0 += w;
                s1 += w * d;
                s2 += w * d * d;
                for c in 0..2 {
                    m0[c] += w * filled[j][c];
                    m1[c] += w * d * filled[j][c];
                }
            }
            let det = s0 * s2 - s1 * s1;
            let at = |c: usize| if det.abs() < 1e-9 { m0[c] / s0 } else { (s2 * m0[c] - s1 * m1[c]) / det };
            [at(0), at(1)]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(seed: &mut u64) -> f64 {
        *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((*seed >> 33) as f64 / (1u64 << 31) as f64 - 0.5) * 2.0
    }

    /// Two players from opposite teams running past each other 1.5 m apart, a third standing,
    /// with noisy feet and some frames missed.
    fn scene(n: usize) -> (Vec<Vec<Spot>>, Vec<Vec<usize>>) {
        let mut seed = 11;
        let mut frames = Vec::new();
        let mut truth = Vec::new();
        for f in 0..n {
            let t = f as f64 / 60.0;
            let players = [([-10.0 + 6.0 * t, 0.75], "a"), ([10.0 - 6.0 * t, -0.75], "b"), ([0.0, 12.0], "a")];
            let mut spots = Vec::new();
            let mut who = Vec::new();
            for (k, (p, team)) in players.iter().enumerate() {
                // Player 0 is hidden for 20 frames around the crossing; everyone drops a frame now and then.
                if (k == 0 && (95..115).contains(&f)) || (f + k * 7) % 13 == 0 {
                    continue;
                }
                spots.push(Spot { pitch: [p[0] + 0.25 * noise(&mut seed), p[1] + 0.25 * noise(&mut seed)], team: Some(team.to_string()), score: 0.8 });
                who.push(k);
            }
            frames.push(spots);
            truth.push(who);
        }
        (frames, truth)
    }

    #[test]
    fn a_jump_or_a_trip_out_of_the_picture_keeps_the_track() {
        let n = 300;
        let mut frames = Vec::new();
        for f in 0..n {
            let x = -5.0 + 3.0 * f as f64 / 60.0;
            let mut spots = Vec::new();
            // Frames 60–70: the feet jump 2 m (a merged box). Frames 150–220: out of the picture.
            let y = if (60..70).contains(&f) { 2.0 } else { 0.0 };
            if !(150..220).contains(&f) {
                spots.push(Spot { pitch: [x, y], team: Some("a".into()), score: 0.8 });
            }
            // Someone else, far away, the whole time.
            spots.push(Spot { pitch: [10.0, 20.0], team: Some("b".into()), score: 0.8 });
            frames.push(spots);
        }
        let tracks = track(&frames, Options::default());
        assert_eq!(tracks.len(), 2, "{:?}", tracks.iter().map(|t| (t.start, t.end())).collect::<Vec<_>>());
        let runner = tracks.iter().find(|t| t.team.as_deref() == Some("a")).unwrap();
        assert_eq!((runner.start, runner.end()), (0, n));
    }

    #[test]
    fn players_keep_their_track_through_a_crossing_and_a_gap() {
        let n = 200;
        let (frames, truth) = scene(n);
        let tracks = track(&frames, Options::default());
        assert_eq!(tracks.len(), 3, "{:?}", tracks.iter().map(|t| (t.start, t.path.len(), t.team.clone())).collect::<Vec<_>>());
        for t in &tracks {
            // Every spot a track took belongs to the same true player.
            let owners: std::collections::BTreeSet<usize> = (t.start..t.end()).filter_map(|f| t.spot_at(f).map(|j| truth[f][j])).collect();
            assert_eq!(owners.len(), 1, "track {} mixes players {owners:?}", t.id);
        }
        let runner = tracks.iter().find(|t| (t.start..t.end()).any(|f| t.spot_at(f).is_some_and(|j| truth[f][j] == 0))).expect("player 0 tracked");
        assert!(runner.start <= 1 && runner.end() >= n - 2, "{}..{}", runner.start, runner.end());
        // Smoothed: within 15 cm of the true line, including through the gap.
        for f in [10, 100, 190] {
            let p = runner.at(f).unwrap();
            let want = [-10.0 + 6.0 * f as f64 / 60.0, 0.75];
            assert!(((p[0] - want[0]).powi(2) + (p[1] - want[1]).powi(2)).sqrt() < 0.15, "frame {f}: {p:?} vs {want:?}");
        }
    }
}
