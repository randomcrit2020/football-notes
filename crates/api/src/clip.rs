//! Clips: one camera shot of a video, drawn on frame by frame.
//!
//! Making a clip runs the models over every frame (`detect`), then works out the camera of every
//! frame for the shot as a whole and follows the players from frame to frame (`solve`). What
//! comes out (`ClipData`) is kept in a `*.clip.json` file next to the project, and the project's
//! document holds the frame shown. Moving to another frame (`show_frame`) swaps in that frame's
//! camera and players, moves the drawings that follow a player, and regrows the route trails.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, Result, bail};
use football_notes_core::annotation::{Annotation, FollowSpan, P2, Shape, Space, Trail, track_at};
use football_notes_core::camera::Camera;
use football_notes_core::document::{Calibration, Document, TrackFix};
use football_notes_core::players::{Class, Detection, Team};
use football_notes_media::{FrameReader, VideoWriter};
use football_notes_render::occlusion::occlusion_mask;
use football_notes_render::{Fonts, render_document};
use football_notes_vision::calibrate;
use football_notes_vision::players::{Options as PlayerOptions, Players};
use football_notes_vision::pnlcalib::PnlCalib;
use football_notes_vision::runtime::{Provider, Runtime};
use football_notes_vision::shot::{self, FrameObs, ShotCameras, Source};
use football_notes_vision::teams;
use football_notes_vision::track::{self, Spot};
use image::{RgbImage, RgbaImage};
use nalgebra::{Point2, Point3};
use serde::{Deserialize, Serialize};

/// A new ring, label or spotlight this close (metres) to a followed player follows them; a
/// following drawing dragged this close to another player follows that one from then on.
pub const ATTACH_REACH: f64 = 1.5;

/// What the models found in each frame, before the shot is put together (the slow part).
#[derive(Clone, Serialize, Deserialize)]
pub struct Analysis {
    pub video: String,
    /// First and last video frame (both included).
    pub from: u64,
    pub to: u64,
    pub size: [u32; 2],
    pub fps: f64,
    pub frames: Vec<FrameObs>,
    pub detections: Vec<Vec<Detection>>,
    pub teams: Vec<Team>,
}

/// A clip's frames: the camera in each, the people found, and the players followed through it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ClipData {
    pub video: String,
    /// First and last video frame (both included).
    pub from: u64,
    pub to: u64,
    pub size: [u32; 2],
    pub fps: f64,
    /// Where the camera stands for the whole shot (metres).
    pub camera_position: [f64; 3],
    /// Each frame's camera (none where the pitch could not be placed).
    pub cameras: Vec<Option<Camera>>,
    /// Each frame's people. A followed player has the id `t<track>` in every frame they are seen.
    pub detections: Vec<Vec<Detection>>,
    pub teams: Vec<Team>,
    pub tracks: Vec<ClipTrack>,
}

/// One player followed through the clip.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ClipTrack {
    pub id: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team: Option<String>,
    /// The first clip frame they are followed in.
    pub start: usize,
    /// Where they are on the pitch (metres, smoothed) in each frame from `start` on.
    pub path: Vec<P2>,
}

/// The track a detection id `t<n>` names.
pub fn track_number(id: &str) -> Option<u32> {
    id.strip_prefix('t')?.parse().ok()
}

impl ClipTrack {
    /// One past the last frame.
    pub fn end(&self) -> usize {
        self.start + self.path.len()
    }

    pub fn at(&self, frame: usize) -> Option<P2> {
        frame.checked_sub(self.start).and_then(|i| self.path.get(i)).copied()
    }

    /// Where they are at `frame`; before or after their frames, where they were first or last.
    pub fn held(&self, frame: usize) -> P2 {
        self.path[frame.saturating_sub(self.start).min(self.path.len() - 1)]
    }
}

impl ClipData {
    pub fn len(&self) -> usize {
        self.cameras.len()
    }

    pub fn is_empty(&self) -> bool {
        self.cameras.is_empty()
    }

    pub fn track(&self, id: u32) -> Option<&ClipTrack> {
        self.tracks.iter().find(|t| t.id == id)
    }

    pub fn load(path: &Path) -> Result<ClipData> {
        let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        let data: ClipData = serde_json::from_slice(&bytes).with_context(|| format!("parsing {}", path.display()))?;
        if data.cameras.is_empty() || data.detections.len() != data.cameras.len() {
            bail!("{}: not a clip (no frames)", path.display());
        }
        Ok(data)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        std::fs::write(path, serde_json::to_vec(self)?).with_context(|| format!("writing {}", path.display()))
    }

    /// Follows the players again from the people found in each frame (quick: the models are not
    /// run again). Returns which new track each old one mostly became.
    pub fn retrack(&mut self) -> std::collections::HashMap<u32, u32> {
        let old: Vec<Vec<String>> = self.detections.iter().map(|f| f.iter().map(|d| d.id.clone()).collect()).collect();
        self.tracks = follow_players(&mut self.detections);
        let mut votes: std::collections::HashMap<(u32, u32), usize> = std::collections::HashMap::new();
        for (f, ids) in old.iter().enumerate() {
            for (j, id) in ids.iter().enumerate() {
                if let (Some(a), Some(b)) = (track_number(id), self.detections[f].get(j).and_then(|d| track_number(&d.id))) {
                    *votes.entry((a, b)).or_default() += 1;
                }
            }
        }
        let mut map: std::collections::HashMap<u32, (u32, usize)> = std::collections::HashMap::new();
        for ((a, b), n) in votes {
            let e = map.entry(a).or_insert((b, 0));
            if n > e.1 {
                *e = (b, n);
            }
        }
        map.into_iter().map(|(a, (b, _))| (a, b)).collect()
    }

    /// The clip with hand corrections made (`fixes`, in order): the people found are given to
    /// the right track in each frame, and the tracks they change are rebuilt from where those
    /// people stand (so routes and following drawings take the corrected way).
    pub fn with_fixes(&self, fixes: &[TrackFix]) -> ClipData {
        let mut out = self.clone();
        if fixes.is_empty() {
            return out;
        }
        let mut touched = std::collections::BTreeSet::new();
        let name = |t: u32| format!("t{t}");
        for fix in fixes {
            touched.extend(match *fix {
                TrackFix::Join { track, into } => [track, into],
                TrackFix::Swap { a, b, .. } => [a, b],
                TrackFix::Split { track, new, .. } => [track, new],
            });
            for (f, frame) in out.detections.iter_mut().enumerate() {
                match *fix {
                    TrackFix::Join { track, into } => {
                        let has = frame.iter().any(|d| d.id == name(into));
                        for d in frame.iter_mut().filter(|d| d.id == name(track)) {
                            // Both found in one frame: the one already there stays theirs.
                            d.id = if has { String::new() } else { name(into) };
                        }
                    }
                    TrackFix::Swap { a, b, from } if f >= from => {
                        for d in frame.iter_mut() {
                            if d.id == name(a) {
                                d.id = name(b);
                            } else if d.id == name(b) {
                                d.id = name(a);
                            }
                        }
                    }
                    TrackFix::Split { track, from, new } if f >= from => {
                        for d in frame.iter_mut().filter(|d| d.id == name(track)) {
                            d.id = name(new);
                        }
                    }
                    _ => {}
                }
            }
        }
        for id in touched {
            let team = self.track(id).and_then(|t| t.team.clone());
            out.tracks.retain(|t| t.id != id);
            let seen: Vec<(usize, P2, Option<String>)> = out
                .detections
                .iter()
                .enumerate()
                .filter_map(|(f, frame)| frame.iter().find(|d| d.id == name(id)).and_then(|d| Some((f, d.pitch?, d.team.clone()))))
                .collect();
            let (Some(first), Some(last)) = (seen.first(), seen.last()) else { continue };
            let (start, end) = (first.0, last.0 + 1);
            let mut raw = vec![None; end - start];
            for (f, p, _) in &seen {
                raw[f - start] = Some(*p);
            }
            let team = team.or_else(|| {
                let mut votes: Vec<(String, usize)> = Vec::new();
                for t in seen.iter().filter_map(|s| s.2.clone()) {
                    match votes.iter_mut().find(|(x, _)| *x == t) {
                        Some((_, n)) => *n += 1,
                        None => votes.push((t, 1)),
                    }
                }
                votes.into_iter().max_by_key(|(_, n)| *n).map(|(t, _)| t)
            });
            let path = track::smooth_path(&raw, track::Options::default().smooth_sigma).into_iter().map(|p| [(p[0] * 1000.0).round() / 1000.0, (p[1] * 1000.0).round() / 1000.0]).collect();
            out.tracks.push(ClipTrack { id, team, start, path });
        }
        out.tracks.sort_by_key(|t| t.id);
        out
    }

    /// An id for a new track (one past the highest).
    pub fn next_track(&self) -> u32 {
        self.tracks.iter().map(|t| t.id).max().unwrap_or(0) + 1
    }

    /// The player nearest `p` (metres) at `frame`, if one is within `reach` metres.
    pub fn nearest_track(&self, frame: usize, p: P2, reach: f64) -> Option<u32> {
        self.tracks
            .iter()
            .filter_map(|t| {
                let q = t.at(frame)?;
                Some((((q[0] - p[0]).powi(2) + (q[1] - p[1]).powi(2)).sqrt(), t.id))
            })
            .filter(|(d, _)| *d <= reach)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, id)| id)
    }

    /// Where a drawing following `spans` is pinned at `frame`.
    pub fn follow_position(&self, spans: &[FollowSpan], frame: usize) -> Option<P2> {
        self.track(track_at(spans, frame)?).map(|t| t.held(frame))
    }
}

/// How far making a clip has got.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Progress {
    Loading,
    /// Running the models over the frames.
    Frames { done: usize, total: usize },
    /// Finding the painted lines in every frame (two rounds).
    Lines { round: usize, done: usize, total: usize },
    Tracking,
}

impl Progress {
    pub fn describe(&self) -> String {
        match self {
            Progress::Loading => "Loading the models…".into(),
            Progress::Frames { done, total } => format!("Finding the pitch and the players: frame {done} of {total}"),
            Progress::Lines { round, done, total } => format!("Steadying the camera on the painted lines ({round} of 2): frame {done} of {total}"),
            Progress::Tracking => "Following the players…".into(),
        }
    }

    /// Rough share of the work done, 0–1 (the models take about two thirds).
    pub fn fraction(&self) -> f64 {
        match *self {
            Progress::Loading => 0.0,
            Progress::Frames { done, total } => 0.66 * done as f64 / total.max(1) as f64,
            Progress::Lines { round, done, total } => 0.66 + 0.16 * ((round - 1) as f64 + done as f64 / total.max(1) as f64),
            Progress::Tracking => 0.99,
        }
    }
}

/// Called as work goes on; returning false stops it.
pub type OnProgress<'a> = &'a mut dyn FnMut(Progress) -> bool;

fn rgb_of(rgba: &[u8], w: u32, h: u32) -> RgbImage {
    RgbImage::from_fn(w, h, |x, y| {
        let k = ((y * w + x) * 4) as usize;
        image::Rgb([rgba[k], rgba[k + 1], rgba[k + 2]])
    })
}

/// Runs the pitch and player models over frames `from`–`to` (both included) of `video`.
pub fn detect(video: &Path, from: u64, to: u64, models: &Path, providers: &'static [Provider], progress: OnProgress) -> Result<Analysis> {
    if to < from {
        bail!("the clip ends before it starts");
    }
    let probe = football_notes_media::probe(video)?;
    let (w, h, fps) = (probe.width, probe.height, probe.fps);
    let n = (to - from + 1) as usize;
    progress(Progress::Loading);
    let rt = Runtime::new()?;
    let mut net = PnlCalib::load(&rt, &models.join("pnlcalib"), providers).with_context(|| format!("loading the pitch model from {}", models.display()))?;
    let mut players = Players::load(&rt, models, providers).with_context(|| format!("loading the player models from {}", models.display()))?;
    let opts = PlayerOptions { sam: false, ..PlayerOptions::default() };
    let mut reader = FrameReader::open(video, from, fps, w, h)?;
    let mut frames = Vec::with_capacity(n);
    let mut detections = Vec::with_capacity(n);
    let mut team_list: Vec<Team> = Vec::new();
    for i in 0..n {
        let Some(rgba) = reader.read()? else { bail!("the video ends at frame {}", from + i as u64) };
        let rgb = rgb_of(&rgba, w, h);
        let det = net.detect(&rgb)?;
        let cal = calibrate::calibrate(&det, (w, h), calibrate::Options::default()).ok();
        let mut found = players.detect(&rgb, cal.as_ref().map(|c| &c.camera), &opts)?;
        team_list = teams::assign(&rgb, &mut found, &team_list, &teams::Options::default());
        frames.push(FrameObs { points: calibrate::correspondences(&det), lines: det.lines.clone(), calibration: cal, marks: Vec::new() });
        detections.push(found);
        if !progress(Progress::Frames { done: i + 1, total: n }) {
            bail!("stopped");
        }
    }
    Ok(Analysis { video: video.display().to_string(), from, to, size: [w, h], fps, frames, detections, teams: team_list })
}

/// How well the shot came together.
#[derive(Clone, Debug, Serialize)]
pub struct Report {
    /// Median samples of painted lines a frame, and how far the lines were from where the
    /// camera draws them (median RMS, 1080p pixels) before and after steadying on them.
    pub line_samples: usize,
    pub lines_before: f64,
    pub lines_after: f64,
    pub camera_position: [f64; 3],
    pub lens_distortion: f64,
    pub calibrated_alone: usize,
    pub fitted: usize,
    pub filled: usize,
    pub missing: usize,
    /// Median keypoint error of the fitted frames (1080p pixels).
    pub fit_error: f64,
    /// Frame-to-frame jitter at the picture centre (pixels): each frame alone, with one camera
    /// position for the shot, and smoothed.
    pub wobble_alone: f64,
    pub wobble_fitted: f64,
    pub wobble: f64,
    pub tracks: usize,
    pub whole_clip_tracks: usize,
    pub seconds: f64,
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v.get(v.len() / 2).copied().unwrap_or(f64::NAN)
}

/// RMS distance (1080p pixels) of marking samples from where `cam` draws their markings.
fn mark_rms(cam: &Camera, marks: &[shot::MarkSample], height: u32) -> Option<f64> {
    let markings = shot::ground_markings();
    let d: Vec<f64> = marks.iter().filter_map(|m| calibrate::marking_distance(cam, markings.get(m.marking)?, Point2::new(m.image[0], m.image[1]))).filter(|d| d.abs() < 15.0).collect();
    (!d.is_empty()).then(|| (d.iter().map(|x| x * x).sum::<f64>() / d.len() as f64).sqrt() * 1080.0 / height as f64)
}

/// The analysis put together: one camera per frame for the shot, then the players followed.
pub fn solve(video: &Path, an: &Analysis, progress: OnProgress) -> Result<(ClipData, Report)> {
    let t0 = Instant::now();
    let (w, h) = (an.size[0], an.size[1]);
    let n = an.frames.len();
    let first = shot::fit(&an.frames, (w, h), shot::Options::default()).context("the pitch was not found in any frame of the clip")?;
    // Twice: the painted lines under where the last round draws them (the second time from a
    // camera that already bends with the lens, so lines near the edges are found too).
    let mut cams = first.clone();
    let mut frames = an.frames.clone();
    for round in 1..=2 {
        let mut reader = FrameReader::open(video, an.from, an.fps, w, h)?;
        for (i, f) in frames.iter_mut().enumerate() {
            let Some(rgba) = reader.read()? else { bail!("the video ends early") };
            if let Some(cam) = cams.camera(i) {
                let avoid: Vec<[f64; 4]> = an.detections[i].iter().filter(|d| d.class == Class::Person).map(|d| d.bbox).collect();
                f.marks = shot::snap_markings(&rgb_of(&rgba, w, h), cam, &avoid);
            }
            if (i + 1) % 10 == 0 && !progress(Progress::Lines { round, done: i + 1, total: n }) {
                bail!("stopped");
            }
        }
        cams = shot::fit(&frames, (w, h), shot::Options::default()).context("the pitch was not found in any frame of the clip")?;
    }
    progress(Progress::Tracking);
    let line_off = |s: &ShotCameras| median(frames.iter().enumerate().filter_map(|(i, f)| mark_rms(s.camera(i)?, &f.marks, h)).collect());
    let (lines_before, lines_after) = (line_off(&first), line_off(&cams));

    // The players, on the pitch, followed from frame to frame.
    let mut detections = an.detections.clone();
    for (i, frame) in detections.iter_mut().enumerate() {
        for d in frame.iter_mut() {
            d.pitch = cams.camera(i).and_then(|cam| cam.unproject_to_height(Point2::new(d.foot[0], d.foot[1]), 0.0)).map(|p| [p.x, p.y]);
        }
    }
    let tracks = follow_players(&mut detections);

    let own: Vec<Option<Camera>> = an.frames.iter().map(|f| f.calibration.as_ref().map(|c| c.camera)).collect();
    let report = Report {
        line_samples: median(frames.iter().map(|f| f.marks.len() as f64).collect()) as usize,
        lines_before,
        lines_after,
        camera_position: cams.center,
        lens_distortion: cams.camera(0).map_or(0.0, |c| c.k1),
        calibrated_alone: own.iter().flatten().count(),
        fitted: cams.count(Source::Fitted),
        filled: cams.count(Source::Filled),
        missing: cams.count(Source::Missing),
        fit_error: median(cams.fit_error.iter().flatten().copied().collect()),
        wobble_alone: shot::wobble(&own),
        wobble_fitted: shot::wobble(&cams.fitted),
        wobble: shot::wobble(&cams.cameras),
        tracks: tracks.len(),
        whole_clip_tracks: tracks.iter().filter(|t| t.start == 0 && t.end() == n).count(),
        seconds: t0.elapsed().as_secs_f64(),
    };
    let data = ClipData { video: an.video.clone(), from: an.from, to: an.to, size: an.size, fps: an.fps, camera_position: cams.center, cameras: cams.cameras.clone(), detections, teams: an.teams.clone(), tracks };
    Ok((data, report))
}

/// Follows the people of every frame (their `pitch` places) from frame to frame: each one followed
/// gets the id `t<track>`, and the tracks are returned. Ids given by an earlier run are taken away
/// first.
pub fn follow_players(detections: &mut [Vec<Detection>]) -> Vec<ClipTrack> {
    let mut spot_of: Vec<Vec<usize>> = Vec::with_capacity(detections.len());
    let spots: Vec<Vec<Spot>> = detections
        .iter_mut()
        .map(|frame| {
            let mut idx = Vec::new();
            let mut s = Vec::new();
            for (j, d) in frame.iter_mut().enumerate() {
                if d.id.starts_with('t') && d.id[1..].parse::<u32>().is_ok() {
                    d.id.clear();
                }
                if let (Some(p), Class::Person) = (d.pitch, d.class) {
                    idx.push(j);
                    s.push(Spot { pitch: p, team: d.team.clone(), score: d.score });
                }
            }
            spot_of.push(idx);
            s
        })
        .collect();
    let found = track::track(&spots, track::Options::default());
    for t in &found {
        for f in t.start..t.end() {
            if let Some(j) = t.spot_at(f)
                && let Some(&k) = spot_of[f].get(j)
            {
                detections[f][k].id = format!("t{}", t.id);
            }
        }
    }
    found.iter().map(|t| ClipTrack { id: t.id as u32, team: t.team.clone(), start: t.start, path: t.path.iter().map(|p| [(p[0] * 1000.0).round() / 1000.0, (p[1] * 1000.0).round() / 1000.0]).collect() }).collect()
}

/// The shot of `video` around frame `at`: from the last hard cut before it to the next one after
/// it, looking at most `before` and `after` seconds away (with no cut that near, the window's edge
/// ends the shot). Returns the first and last frame, both included.
pub fn find_shot(video: &Path, fps: f64, at: u64, before: f64, after: f64) -> Result<(u64, u64)> {
    const W: u32 = 64;
    const H: u32 = 36;
    let start = at.saturating_sub((before.max(0.0) * fps).round() as u64);
    let want = (at - start) as usize + (after.max(0.0) * fps).round() as usize + 1;
    let mut reader = FrameReader::open(video, start, fps, W, H)?;
    // Each frame as an 8×6 grid of mean colours: steady under a pan, jumps at a cut.
    let mut cells: Vec<[f32; 144]> = Vec::with_capacity(want);
    while cells.len() < want {
        let Some(rgba) = reader.read()? else { break };
        let mut c = [0f32; 144];
        for y in 0..H as usize {
            for x in 0..W as usize {
                let k = (y * W as usize + x) * 4;
                let cell = (y / 6) * 8 + x / 8;
                for ch in 0..3 {
                    c[cell * 3 + ch] += rgba[k + ch] as f32 / 48.0;
                }
            }
        }
        cells.push(c);
    }
    if cells.is_empty() {
        bail!("no frames at {at}");
    }
    let at = (at - start) as usize;
    let at = at.min(cells.len() - 1);
    let diff: Vec<f32> = (0..cells.len()).map(|i| if i == 0 { 0.0 } else { cells[i].iter().zip(&cells[i - 1]).map(|(a, b)| (a - b).abs()).sum::<f32>() / 144.0 / 255.0 }).collect();
    let is_cut = |i: usize| {
        let d = diff[i];
        if d < 0.08 {
            return false;
        }
        let mut near: Vec<f32> = (i.saturating_sub(8)..(i + 9).min(diff.len())).filter(|&k| k != i && k > 0).map(|k| diff[k]).collect();
        near.sort_by(f32::total_cmp);
        let typical = near.get(near.len() / 2).copied().unwrap_or(0.0);
        d > 4.0 * typical.max(0.01)
    };
    let first = (1..=at).rev().find(|&i| is_cut(i)).unwrap_or(0);
    let last = (at + 1..cells.len()).find(|&i| is_cut(i)).map_or(cells.len() - 1, |i| i - 1);
    Ok((start + first as u64, start + last as u64))
}

/// Where `make_clip` keeps a clip's data: `<video name>-<from>-<to>.clip.json` next to it.
pub fn data_file(video: &Path, from: u64, to: u64) -> PathBuf {
    let stem = video.file_stem().and_then(|s| s.to_str()).unwrap_or("clip");
    video.with_file_name(format!("{stem}-{from}-{to}.clip.json"))
}

/// The route of a trail following `spans`, for clip frame `frame`: every other frame's position
/// from the trail's start (or its tail) up to `frame` (or where it stops growing).
pub fn trail_points(data: &ClipData, spans: &[FollowSpan], t: &Trail, frame: usize) -> Vec<P2> {
    let end = t.until.map_or(frame, |u| u.min(frame)).min(data.len().saturating_sub(1));
    if end < t.from || spans.is_empty() {
        return Vec::new();
    }
    let mut start = t.from;
    if t.tail > 0.0 {
        start = start.max(end.saturating_sub((t.tail * data.fps).round() as usize));
    }
    let mut pts: Vec<P2> = (start..=end).step_by(2).filter_map(|f| data.follow_position(spans, f)).collect();
    if (end - start) % 2 == 1
        && let Some(p) = data.follow_position(spans, end)
    {
        pts.push(p);
    }
    pts
}

/// Makes `doc` show clip frame `frame`: that frame's camera, players and video time, the drawings
/// that follow a player moved with them, and the trails regrown.
pub fn show_frame(doc: &mut Document, data: &ClipData, frame: usize) {
    let Some(clip) = doc.clip.as_mut() else { return };
    let last = data.len().saturating_sub(1);
    let (old, new) = (clip.frame.min(last), frame.min(last));
    clip.frame = new;
    if let Some(m) = doc.media.as_mut() {
        m.frame_time = Some(football_notes_media::frame_time(data.from + new as u64, data.fps));
    }
    let (old_cam, new_cam) = (data.cameras[old], data.cameras[new]);
    doc.calibration = new_cam.map(|c| Calibration::new("clip", data.size, c, 0.0));
    doc.detections = data.detections[new].clone();
    for a in &mut doc.annotations {
        if a.space == Space::Pitch && a.follow.is_empty() && !a.follow_points.is_empty() {
            if old != new {
                let steps: Vec<P2> = a
                    .follow_points
                    .iter()
                    .map(|spans| match (data.follow_position(spans, old), data.follow_position(spans, new)) {
                        (Some(p0), Some(p1)) => [p1[0] - p0[0], p1[1] - p0[1]],
                        _ => [0.0, 0.0],
                    })
                    .collect();
                a.move_pins(&steps);
            }
            continue;
        }
        if a.follow.is_empty() {
            continue;
        }
        if let Shape::Trail(t) = &mut a.shape {
            t.points = trail_points(data, &a.follow, t, new);
            continue;
        }
        if old == new {
            continue;
        }
        let (Some(p0), Some(p1)) = (data.follow_position(&a.follow, old), data.follow_position(&a.follow, new)) else { continue };
        match a.space {
            Space::Pitch => a.translate([p1[0] - p0[0], p1[1] - p0[1]]),
            Space::Screen => {
                let px = |c: Option<Camera>, p: P2| c.and_then(|c| c.project(&Point3::new(p[0], p[1], 0.0)));
                if let (Some(q0), Some(q1)) = (px(old_cam, p0), px(new_cam, p1)) {
                    a.translate([q1.x - q0.x, q1.y - q0.y]);
                }
            }
        }
    }
}

/// After the clip's players were corrected (`old` → `new`, and `before` → `doc` for who each
/// drawing follows): drawings that follow a player whose place in the frame shown changed move
/// with them, and the frame is shown again with the corrected players and routes.
pub fn refix(before: &Document, doc: &mut Document, old: &ClipData, new: &ClipData) {
    let Some(frame) = doc.clip.as_ref().map(|c| c.frame) else { return };
    let step = |a: &[FollowSpan], b: &[FollowSpan]| match (old.follow_position(a, frame), new.follow_position(b, frame)) {
        (Some(p), Some(q)) => [q[0] - p[0], q[1] - p[1]],
        _ => [0.0, 0.0],
    };
    for a in &mut doc.annotations {
        let Some(b) = before.annotation(&a.id) else { continue };
        if a.space != Space::Pitch || matches!(a.shape, Shape::Trail(_) | Shape::Cone(_)) {
            continue;
        }
        if !a.follow.is_empty() {
            a.translate(step(&b.follow, &a.follow));
        } else if !a.follow_points.is_empty() && a.follow_points.len() == b.follow_points.len() {
            let steps: Vec<P2> = b.follow_points.iter().zip(&a.follow_points).map(|(x, y)| step(x, y)).collect();
            a.move_pins(&steps);
        }
    }
    show_frame(doc, new, frame);
}

/// After an edit of a clip's drawings (`before` → `doc`): a new ring, label or spotlight put on
/// a followed player follows them (a vision cone does not: it stays where it was drawn); a following drawing dragged onto another player follows that
/// one from the frame shown on (fixing two players' tracks swapping), and trails that followed
/// the same player as it change with it; trails are regrown.
pub fn update_followers(before: &Document, doc: &mut Document, data: &ClipData) {
    let Some(frame) = doc.clip.as_ref().map(|c| c.frame) else { return };
    let mut changed: Vec<(Vec<FollowSpan>, Vec<FollowSpan>)> = Vec::new();
    for a in &mut doc.annotations {
        if a.space != Space::Pitch || matches!(a.shape, Shape::Trail(_) | Shape::Cone(_)) {
            continue;
        }
        // Several points: each follows its own player, unless the drawing follows one as a whole.
        if a.follow.is_empty() && a.pins().len() > 1 {
            pin_followers(a, before.annotation(&a.id), data, frame);
            continue;
        }
        let Some(p) = a.anchor() else { continue };
        match before.annotation(&a.id) {
            None if a.follow.is_empty() && a.pins().len() == 1 => {
                if let Some(t) = data.nearest_track(frame, p, ATTACH_REACH) {
                    a.follow = vec![FollowSpan { from: 0, track: t }];
                }
            }
            Some(b) if !a.follow.is_empty() && a.follow == b.follow && b.anchor() != Some(p) => {
                let Some(t) = data.nearest_track(frame, p, ATTACH_REACH) else { continue };
                if track_at(&a.follow, frame) == Some(t) {
                    continue;
                }
                let old = a.follow.clone();
                a.follow.retain(|s| s.from < frame);
                a.follow.push(FollowSpan { from: if a.follow.is_empty() { 0 } else { frame }, track: t });
                changed.push((old, a.follow.clone()));
            }
            _ => {}
        }
    }
    for a in &mut doc.annotations {
        if let Shape::Trail(t) = &mut a.shape {
            if let Some((_, new)) = changed.iter().find(|(old, _)| *old == a.follow) {
                a.follow = new.clone();
            }
            t.points = trail_points(data, &a.follow, t, frame);
        }
    }
}

/// The players at each of the drawing's points in clip frame `frame` (an empty list where nobody
/// is), for [`Annotation::follow_points`].
pub fn players_at_pins(a: &Annotation, data: &ClipData, frame: usize) -> Vec<Vec<FollowSpan>> {
    a.pins().iter().map(|p| data.nearest_track(frame, *p, ATTACH_REACH).map(|t| vec![FollowSpan { from: 0, track: t }]).unwrap_or_default()).collect()
}

/// Which player each point of a drawing with several points follows. A new drawing (or one whose
/// points were added, removed or joined) follows the players its points are on. A point dragged
/// onto another player follows them from the frame shown on, one dragged onto a player starts
/// following them, and one dragged away from everyone stays where it is put.
fn pin_followers(a: &mut Annotation, old: Option<&Annotation>, data: &ClipData, frame: usize) {
    let pins = a.pins();
    match old {
        None if a.follow_points.len() == pins.len() => {} // given on purpose
        Some(o) if o.follow_points == a.follow_points && o.pins().len() == pins.len() => {
            let before = o.pins();
            a.follow_points.resize(pins.len(), Vec::new());
            for (i, p) in pins.iter().enumerate() {
                if before[i] == *p {
                    continue;
                }
                let spans = &mut a.follow_points[i];
                match data.nearest_track(frame, *p, ATTACH_REACH) {
                    None => spans.clear(),
                    Some(t) if track_at(spans, frame) == Some(t) => {}
                    Some(t) => {
                        spans.retain(|s| s.from < frame);
                        spans.push(FollowSpan { from: if spans.is_empty() { 0 } else { frame }, track: t });
                    }
                }
            }
        }
        Some(o) if o.follow_points != a.follow_points => {} // set on purpose
        _ => a.follow_points = players_at_pins(a, data, frame),
    }
    if a.follow_points.iter().all(Vec::is_empty) {
        a.follow_points.clear();
    }
}
/// A route trail for a drawing that follows a player: from the frame shown on, in the
/// drawing's colour.
pub fn trail_for(a: &Annotation, frame: usize) -> Annotation {
    let mut style = football_notes_core::style::Style { width: 0.45, shadow: false, opacity: 0.85, ..Default::default() };
    style.color = a.style.color;
    Annotation {
        id: String::new(),
        layer: Default::default(),
        space: Space::Pitch,
        hidden: false,
        style,
        follow: a.follow.clone(),
        follow_points: Vec::new(),
        shape: Shape::Trail(Trail { from: frame, until: None, tail: 0.0, line: Default::default(), fade: 0.35, head: false, points: Vec::new() }),
    }
}

/// The clip's frames as the project shows them: read on through one open ffmpeg, the last few
/// kept for stepping back.
pub struct Frames {
    video: PathBuf,
    from: u64,
    fps: f64,
    size: (u32, u32),
    reader: Option<FrameReader>,
    recent: VecDeque<(usize, RgbaImage)>,
}

impl Frames {
    const KEEP: usize = 24;

    pub fn new(video: PathBuf, data: &ClipData) -> Frames {
        Frames { video, from: data.from, fps: data.fps, size: (data.size[0], data.size[1]), reader: None, recent: VecDeque::new() }
    }

    pub fn get(&mut self, i: usize) -> Result<RgbaImage> {
        if let Some((_, img)) = self.recent.iter().find(|(k, _)| *k == i) {
            return Ok(img.clone());
        }
        let want = self.from + i as u64;
        // Reading on is a few milliseconds a frame; a new ffmpeg is about 200 ms.
        let reopen = self.reader.as_ref().is_none_or(|r| r.next > want || want - r.next > 30);
        if reopen {
            self.reader = Some(FrameReader::open(&self.video, want, self.fps, self.size.0, self.size.1)?);
        }
        let r = self.reader.as_mut().expect("open");
        loop {
            let k = (r.next - self.from) as usize;
            let Some(rgba) = r.read()? else { bail!("the video ends before frame {want}") };
            let img = RgbaImage::from_raw(self.size.0, self.size.1, rgba).context("frame size")?;
            self.recent.push_back((k, img));
            if self.recent.len() > Self::KEEP {
                self.recent.pop_front();
            }
            if k == i {
                return Ok(self.recent.back().expect("just pushed").1.clone());
            }
        }
    }
}

/// Writes clip frames `range` (default all) of `doc` with every drawing as an H.264 MP4.
/// `progress` hears frames done and the total; returning false stops.
pub fn export(doc: &Document, data: &ClipData, video: &Path, out: &Path, range: Option<(usize, usize)>, fonts: &mut Fonts, progress: &mut dyn FnMut(usize, usize) -> bool) -> Result<()> {
    let last = data.len() - 1;
    let (a, b) = range.unwrap_or((0, last));
    let (a, b) = (a.min(last), b.min(last));
    if b < a {
        bail!("the range ends before it starts");
    }
    let (w, h) = (data.size[0], data.size[1]);
    let mut reader = FrameReader::open(video, data.from + a as u64, data.fps, w, h)?;
    let mut writer = VideoWriter::create(out, w, h, data.fps)?;
    let mut d = doc.clone();
    let total = b - a + 1;
    for i in a..=b {
        let Some(rgba) = reader.read()? else { bail!("the video ends before frame {}", data.from + i as u64) };
        let frame = RgbaImage::from_raw(w, h, rgba).context("frame size")?;
        show_frame(&mut d, data, i);
        let mask = occlusion_mask(&d, &frame);
        let img = render_document(&d, &frame, mask.as_ref(), fonts).image;
        writer.write(img.as_raw())?;
        if !progress(i - a + 1, total) {
            bail!("stopped");
        }
    }
    writer.finish()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use football_notes_core::document::{Clip, Media, MediaKind};
    use serde_json::json;

    /// A clip of 100 frames from a fixed camera with two players running across.
    pub(crate) fn data() -> ClipData {
        let cam = Camera::look_at(Point3::new(0.0, -60.0, 20.0), Point3::new(0.0, 0.0, 0.0), 1000.0, nalgebra::Vector2::new(640.0, 360.0));
        let n = 100;
        let run = |id: u32, y: f64| ClipTrack { id, team: Some("a".into()), start: 0, path: (0..n).map(|f| [-10.0 + 0.2 * f as f64, y]).collect() };
        ClipData {
            video: "clip.mp4".into(),
            from: 1000,
            to: 1000 + n as u64 - 1,
            size: [1280, 720],
            fps: 50.0,
            camera_position: [0.0, -60.0, 20.0],
            cameras: vec![Some(cam); n],
            detections: vec![Vec::new(); n],
            teams: Vec::new(),
            tracks: vec![run(1, 0.0), run(2, 5.0)],
        }
    }

    pub(crate) fn doc(data: &ClipData) -> Document {
        let mut doc = Document {
            media: Some(Media { path: data.video.clone(), kind: MediaKind::Video, frame_time: None, source: None }),
            clip: Some(Clip { data: "clip.clip.json".into(), from: data.from, to: data.to, fps: data.fps, frame: 0, fixes: Vec::new() }),
            ..Document::default()
        };
        show_frame(&mut doc, data, 0);
        doc
    }

    fn add(doc: &mut Document, data: &ClipData, v: serde_json::Value) {
        let before = doc.clone();
        let mut a: Annotation = serde_json::from_value(v).unwrap();
        a.id = format!("a{}", doc.annotations.len() + 1);
        doc.annotations.push(a);
        update_followers(&before, doc, data);
    }

    #[test]
    fn rings_put_on_a_player_follow_them_and_trails_grow_behind() {
        let data = data();
        let mut doc = doc(&data);
        add(&mut doc, &data, json!({"type": "ellipse", "center": [-10.3, 0.2]}));
        add(&mut doc, &data, json!({"type": "ellipse", "center": [20.0, 20.0]}));
        assert_eq!(doc.annotations[0].follow, vec![FollowSpan { from: 0, track: 1 }]);
        assert!(doc.annotations[1].follow.is_empty(), "nobody near");
        // A vision cone on the same player stays where it is drawn.
        let mut with_cone = doc.clone();
        add(&mut with_cone, &data, json!({"type": "cone", "apex": [-10.3, 0.2], "direction": 0.0}));
        assert!(with_cone.annotations[2].follow.is_empty() && with_cone.annotations[2].follow_points.is_empty());
        show_frame(&mut with_cone, &data, 50);
        assert!(matches!(&with_cone.annotations[2].shape, Shape::Cone(c) if c.apex == [-10.3, 0.2]));
        let trail = trail_for(&doc.annotations[0], 10);
        doc.annotations.push(Annotation { id: "t".into(), ..trail });

        show_frame(&mut doc, &data, 50);
        let Shape::Ellipse(e) = &doc.annotations[0].shape else { panic!() };
        // Moved 50 frames × 0.2 m, keeping its offset from the player.
        assert!((e.center[0] - (-0.3)).abs() < 1e-9 && (e.center[1] - 0.2).abs() < 1e-9, "{:?}", e.center);
        let Shape::Ellipse(e) = &doc.annotations[1].shape else { panic!() };
        assert_eq!(e.center, [20.0, 20.0]);
        let Shape::Trail(t) = &doc.annotations[2].shape else { panic!() };
        assert_eq!(t.points.first(), Some(&[-8.0, 0.0]), "starts at frame 10");
        assert!((t.points.last().unwrap()[0] - 0.0).abs() < 1e-9, "ends where the player is now");
        assert!((doc.media.as_ref().unwrap().frame_time.unwrap() - 1050.0 / 50.0).abs() < 1e-3);

        // Before the trail starts there is nothing to paint; going back puts the ring back.
        show_frame(&mut doc, &data, 5);
        let Shape::Trail(t) = &doc.annotations[2].shape else { panic!() };
        assert!(t.points.is_empty());
        show_frame(&mut doc, &data, 0);
        let Shape::Ellipse(e) = &doc.annotations[0].shape else { panic!() };
        assert!((e.center[0] - (-10.3)).abs() < 1e-9);
    }

    #[test]
    fn dragging_a_label_onto_the_other_player_follows_them_from_that_frame() {
        let data = data();
        let mut doc = doc(&data);
        add(&mut doc, &data, json!({"type": "label", "text": "Saka", "target": [-10.0, 0.0]}));
        doc.annotations.push(Annotation { id: "t".into(), ..trail_for(&doc.annotations[0], 0) });
        show_frame(&mut doc, &data, 40);
        // The tracker swapped them at frame 40: drag the label to the other player.
        let before = doc.clone();
        doc.annotations[0].translate([0.0, 5.0]);
        update_followers(&before, &mut doc, &data);
        assert_eq!(doc.annotations[0].follow, vec![FollowSpan { from: 0, track: 1 }, FollowSpan { from: 40, track: 2 }]);
        assert_eq!(doc.annotations[1].follow, doc.annotations[0].follow, "the trail changes with it");
        show_frame(&mut doc, &data, 60);
        let Shape::Label(l) = &doc.annotations[0].shape else { panic!() };
        assert!((l.target[1] - 5.0).abs() < 1e-9 && (l.target[0] - 2.0).abs() < 1e-9, "{:?}", l.target);
        show_frame(&mut doc, &data, 20);
        let Shape::Label(l) = &doc.annotations[0].shape else { panic!() };
        assert!(l.target[1].abs() < 1e-9, "before the fix, still the first player: {:?}", l.target);
    }

    #[test]
    fn a_link_between_players_keeps_each_end_on_its_player() {
        let data = data();
        let mut doc = doc(&data);
        // Track 1 runs along y = 0, track 2 along y = 5; the third point is on nobody.
        add(&mut doc, &data, json!({"type": "link", "points": [[-10.0, 0.0], [-10.2, 5.1], [0.0, 20.0]]}));
        assert_eq!(doc.annotations[0].follow_points, vec![vec![FollowSpan { from: 0, track: 1 }], vec![FollowSpan { from: 0, track: 2 }], vec![]]);
        assert!(doc.annotations[0].follow.is_empty());
        show_frame(&mut doc, &data, 30);
        let Shape::Link(l) = &doc.annotations[0].shape else { panic!() };
        assert!((l.points[0][0] - (-4.0)).abs() < 1e-9 && (l.points[1][0] - (-4.2)).abs() < 1e-9, "{:?}", l.points);
        assert_eq!(l.points[2], [0.0, 20.0], "the free point stays");

        // Dragging the free point onto player 1 links it to them from now on; joining or adding
        // points re-reads who is where.
        let before = doc.clone();
        let Shape::Link(l) = &mut doc.annotations[0].shape else { panic!() };
        l.points[2] = [-4.1, 0.2];
        update_followers(&before, &mut doc, &data);
        assert_eq!(doc.annotations[0].follow_points[2], vec![FollowSpan { from: 0, track: 1 }]);
        let before = doc.clone();
        let Shape::Link(l) = &mut doc.annotations[0].shape else { panic!() };
        l.points.push([-4.0, 5.0]);
        update_followers(&before, &mut doc, &data);
        assert_eq!(doc.annotations[0].follow_points.len(), 4);
        assert_eq!(doc.annotations[0].follow_points[3], vec![FollowSpan { from: 0, track: 2 }]);
    }

    #[test]
    fn arrows_zones_distances_and_spotlights_follow_point_by_point() {
        let data = data();
        let mut doc = doc(&data);
        // Track 1 runs along y = 0 and track 2 along y = 5, both +0.2 m a frame.
        add(&mut doc, &data, json!({"type": "arrow", "start": [-10.0, 0.0], "end": [-10.0, 5.0], "controls": [[-12.0, 2.5]]}));
        add(&mut doc, &data, json!({"type": "zone", "points": [[-10.0, 0.0], [-10.0, 5.0], [20.0, 20.0]]}));
        add(&mut doc, &data, json!({"type": "distance", "from": [-10.0, 0.0], "to": [30.0, -20.0]}));
        add(&mut doc, &data, json!({"type": "spotlight", "holes": [{"kind": "circle", "center": [-10.0, 0.0], "radius": 1.0}, {"kind": "circle", "center": [-10.0, 5.0], "radius": 1.0}]}));
        add(&mut doc, &data, json!({"type": "zone", "kind": "rectangle", "points": [[20.0, 20.0], [30.0, 30.0]]}));
        let span = |t| vec![FollowSpan { from: 0, track: t }];
        assert_eq!(doc.annotations[0].follow_points, vec![span(1), span(2)]);
        assert_eq!(doc.annotations[1].follow_points, vec![span(1), span(2), vec![]]);
        assert_eq!(doc.annotations[2].follow_points, vec![span(1), vec![]]);
        assert_eq!(doc.annotations[3].follow_points, vec![span(1), span(2)]);
        assert!(doc.annotations[3].follow.is_empty(), "two holes follow one each, not the first as a whole");
        assert!(doc.annotations[4].follow_points.is_empty(), "a zone on empty grass stays on the grass");

        show_frame(&mut doc, &data, 30);
        let Shape::Arrow(x) = &doc.annotations[0].shape else { panic!() };
        assert!((x.start[0] - (-4.0)).abs() < 1e-9 && (x.end[0] - (-4.0)).abs() < 1e-9 && (x.controls[0][0] - (-6.0)).abs() < 1e-9, "{x:?}");
        let Shape::Zone(z) = &doc.annotations[1].shape else { panic!() };
        assert_eq!(z.points[2], [20.0, 20.0]);
        assert!((z.points[0][0] - (-4.0)).abs() < 1e-9);
        let Shape::Distance(d) = &doc.annotations[2].shape else { panic!() };
        assert!((d.from[0] - (-4.0)).abs() < 1e-9 && d.to == [30.0, -20.0]);
        let Shape::Zone(z) = &doc.annotations[4].shape else { panic!() };
        assert_eq!(z.points, vec![[20.0, 20.0], [30.0, 30.0]]);

        // A corner dragged away from everyone stays on the grass from then on.
        let before = doc.clone();
        let Shape::Zone(z) = &mut doc.annotations[1].shape else { panic!() };
        z.points[0] = [0.0, -15.0];
        update_followers(&before, &mut doc, &data);
        assert_eq!(doc.annotations[1].follow_points, vec![vec![], span(2), vec![]]);
        show_frame(&mut doc, &data, 0);
        let Shape::Zone(z) = &doc.annotations[1].shape else { panic!() };
        assert_eq!(z.points[0], [0.0, -15.0]);
    }

    /// `CLIP_DATA=<a .clip.json> cargo test -p football-notes-api retrack_real -- --ignored --nocapture`:
    /// follows the players of a real clip again and lists pairs of tracks that look like one
    /// player followed twice.
    #[test]
    #[ignore]
    fn retrack_real() {
        let Ok(path) = std::env::var("CLIP_DATA") else { return };
        let mut data = ClipData::load(Path::new(&path)).unwrap();
        let twins = |d: &ClipData| {
            let mut out = Vec::new();
            for a in &d.tracks {
                for b in d.tracks.iter().filter(|b| b.id > a.id && b.team == a.team) {
                    let (from, to) = (a.start.max(b.start), a.end().min(b.end()));
                    if to < from + 20 {
                        continue;
                    }
                    let mean = (from..to).map(|f| (a.held(f)[0] - b.held(f)[0]).hypot(a.held(f)[1] - b.held(f)[1])).sum::<f64>() / (to - from) as f64;
                    // Frames both are seen in, and how far apart they are then.
                    let (sa, sb) = (format!("t{}", a.id), format!("t{}", b.id));
                    let both: Vec<f64> = (from..to)
                        .filter_map(|f| {
                            let p = d.detections[f].iter().find(|x| x.id == sa)?.pitch?;
                            let q = d.detections[f].iter().find(|x| x.id == sb)?.pitch?;
                            Some((p[0] - q[0]).hypot(p[1] - q[1]))
                        })
                        .collect();
                    let together = both.iter().sum::<f64>() / both.len().max(1) as f64;
                    let turns = both.len() <= ((to - from) / 10).max(2);
                    let apart = both.len() >= 3 && together > 1.2;
                    if !apart && (mean < 1.0 || (turns && mean < 1.6)) {
                        out.push((a.id, b.id, from, to, (mean * 100.0).round() / 100.0, both.len(), (together * 100.0).round() / 100.0));
                    }
                }
            }
            out
        };
        let before = (data.tracks.len(), twins(&data));
        let map = data.retrack();
        let n = data.len();
        let whole = data.tracks.iter().filter(|t| t.start == 0 && t.end() == n).count();
        println!("before: {} tracks, twins {:?}", before.0, before.1);
        println!("after: {} tracks ({} whole clip), twins {:?}", data.tracks.len(), whole, twins(&data));
        let mut m: Vec<_> = map.into_iter().collect();
        m.sort();
        println!("old -> new: {m:?}");
        if let Ok(out) = std::env::var("CLIP_OUT") {
            data.save(Path::new(&out)).unwrap();
        }
        // Left for a person to judge: pairs that might be one player. None may be plainly one.
        assert!(twins(&data).iter().all(|t| t.4 > 0.8), "{:?}", twins(&data));
    }

    /// Two players with the tracking's mistakes: P (y = 0) is lost for frames 50–54 and comes back
    /// as track 3; from frame 70 tracks 1 and 2 have swapped them.
    fn mistaken() -> ClipData {
        let mut data = data();
        let det = |id: String, p: P2| serde_json::from_value::<Detection>(json!({"id": id, "class": "person", "score": 0.9, "bbox": [0, 0, 1, 1], "foot": [0, 0], "pitch": p, "team": "a"})).unwrap();
        for (f, slot) in data.detections.iter_mut().enumerate() {
            let x = -10.0 + 0.2 * f as f64;
            let (p, q) = (if f >= 70 { "t2" } else if f >= 55 { "t3" } else { "t1" }, if f >= 70 { "t3" } else { "t2" });
            let mut frame = vec![det(q.into(), [x, 5.0])];
            if !(50..55).contains(&f) {
                frame.push(det(p.into(), [x, 0.0]));
            }
            *slot = frame;
        }
        // Each track as the tracker left it.
        let fixed = data.with_fixes(&(1..=3).map(|track| TrackFix::Split { track, from: 1000, new: 9 }).collect::<Vec<_>>());
        data.tracks = (1..=3).filter_map(|id| fixed.track(id).cloned()).collect();
        data
    }

    #[test]
    fn fixing_the_tracking_rebuilds_the_paths_and_moves_the_drawings() {
        let data = mistaken();
        assert_eq!((data.track(1).unwrap().start, data.track(1).unwrap().end()), (0, 50));
        // P really is: track 1, then 3 (lost and found), then 2 (swapped).
        let fixes = vec![TrackFix::Swap { a: 2, b: 3, from: 70 }, TrackFix::Join { track: 3, into: 1 }];
        let fixed = data.with_fixes(&fixes);
        let p = fixed.track(1).unwrap();
        assert_eq!((p.start, p.end()), (0, 100), "P is track 1 the whole clip");
        assert!(fixed.track(3).is_none());
        for f in [10, 52, 60, 90] {
            let at = p.at(f).unwrap();
            assert!((at[0] - (-10.0 + 0.2 * f as f64)).abs() < 0.05 && at[1].abs() < 0.05, "frame {f}: {at:?}");
            let q = fixed.track(2).unwrap().at(f).unwrap();
            assert!((q[1] - 5.0).abs() < 0.05, "Q stays track 2: frame {f}: {q:?}");
        }

        // In a project: a ring on P at frame 60 followed track 3; after the fixes it follows
        // track 1 and is still on P, and a trail behind P grows through the whole clip.
        let mut doc = doc(&data);
        show_frame(&mut doc, &data, 60);
        add(&mut doc, &data, json!({"type": "ellipse", "center": [2.0, 0.0]}));
        assert_eq!(doc.annotations[0].follow, vec![FollowSpan { from: 0, track: 3 }]);
        let mut session = football_notes_core::command::Session::new(doc);
        for fix in &fixes {
            let before = session.doc.clone();
            let old = data.with_fixes(&before.clip.as_ref().unwrap().fixes);
            session.dispatch(football_notes_core::command::Command::FixTrack { fix: fix.clone() }).unwrap();
            let new = data.with_fixes(&session.doc.clip.as_ref().unwrap().fixes);
            refix(&before, &mut session.doc, &old, &new);
        }
        let doc = &mut session.doc;
        assert_eq!(doc.annotations[0].follow, vec![FollowSpan { from: 0, track: 1 }]);
        show_frame(doc, &fixed, 90);
        let Shape::Ellipse(e) = &doc.annotations[0].shape else { panic!() };
        // (Within the offset the ring had from the wrong track where it was put.)
        assert!((e.center[0] - 8.0).abs() < 0.15 && e.center[1].abs() < 0.15, "on P at frame 90: {:?}", e.center);
    }

    #[test]
    fn a_trail_can_keep_only_its_tail_and_stop_growing() {
        let data = data();
        let spans = [FollowSpan { from: 0, track: 1 }];
        let t = Trail { from: 0, until: Some(60), tail: 0.4, line: Default::default(), fade: 0.3, head: true, points: Vec::new() };
        let pts = trail_points(&data, &spans, &t, 90);
        // Stopped at 60, the last 0.4 s (20 frames) of it.
        assert!((pts.first().unwrap()[0] - (-10.0 + 0.2 * 40.0)).abs() < 1e-9);
        assert!((pts.last().unwrap()[0] - (-10.0 + 0.2 * 60.0)).abs() < 1e-9);
    }
}
