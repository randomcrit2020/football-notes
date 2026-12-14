//! One camera for every frame of a broadcast shot, steady enough to draw on.
//!
//! Calibrating each frame on its own is noisy in a way that shows in video: distance and zoom
//! trade off against each other, so the camera's position wanders by metres from frame to frame
//! and anything drawn on the grass shimmers. But the main camera stays put during a shot; it only
//! turns and zooms. So:
//!
//! 1. one position for the whole shot, fitted to many frames together;
//! 2. per frame, only the direction and zoom (four numbers instead of seven, so two pitch points
//!    are enough where a frame on its own needs four);
//! 3. frames that still fail are filled in between their neighbours;
//! 4. a light smoothing over time takes out the remaining jitter (it looks both ways, so it
//!    doesn't lag behind a pan).
//!
//! Pitch keypoints alone leave the far lines to extrapolation: as points come into view and go,
//! the touchlines slide by a few pixels. So a second round snaps every visible marking to the
//! white line under it ([`snap_markings`]) and fits to those samples as well.

use football_notes_core::camera::Camera;
use football_notes_core::lm;
use football_notes_core::pitch;
use image::RgbImage;
use nalgebra::{DVector, Point2, Point3, Rotation3, UnitQuaternion, Vector3};
use serde::{Deserialize, Serialize};

use crate::calibrate::{Calibration, Correspondence, LINE_WEIGHT, LineObs, OUTLIER_PX, line_consensus, line_distance, marking_distance, plausible};
use crate::pnlcalib::Line;

/// A frame's camera with the pitch points it explains (world, image) and its marking samples
/// (marking index, image).
type Sample = (Camera, Vec<Point3<f64>>, Vec<Point2<f64>>, Vec<(usize, Point2<f64>)>);

/// What the pitch model saw in one frame.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct FrameObs {
    pub points: Vec<Correspondence>,
    pub lines: Vec<Line>,
    /// The frame calibrated on its own, when that worked.
    pub calibration: Option<Calibration>,
    /// Points on the painted lines (see [`snap_markings`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub marks: Vec<MarkSample>,
}

/// A point of a painted pitch marking found in the picture.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct MarkSample {
    /// Index into `pitch::marking_polylines()`.
    pub marking: usize,
    pub image: [f64; 2],
}

/// How much one marking sample counts against one keypoint coordinate.
const MARK_WEIGHT: f64 = 0.5;
/// Marking samples further off than this (pixels) count less and less (Huber loss), so a sample
/// on the wrong white thing can't pull the camera.
const MARK_HUBER: f64 = 2.0;

/// A marking sample's residual under a Huber loss (as a least-squares residual).
fn mark_residual(d: f64) -> f64 {
    let a = d.abs();
    MARK_WEIGHT * if a <= MARK_HUBER { d } else { d.signum() * (2.0 * MARK_HUBER * a - MARK_HUBER * MARK_HUBER).sqrt() }
}

/// Where a frame's camera came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// Fitted to the frame's own pitch points and lines.
    Fitted,
    /// In between neighbouring frames (too little pitch visible, or the fit disagreed with them).
    Filled,
    /// None: too far from any frame that worked.
    Missing,
}

#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// Smoothing over time: Gaussian sigma in frames.
    pub smooth_sigma: f64,
    /// Fill gaps up to this many frames.
    pub max_fill: usize,
    /// Reject a frame's fit above this RMS error (pixels of a 1080p frame).
    pub max_error: f64,
    /// Reject a frame's fit that turns more than this (degrees) away from its neighbours.
    pub max_turn_deg: f64,
    /// … or zooms by more than this fraction.
    pub max_zoom: f64,
}

impl Default for Options {
    fn default() -> Self {
        Options { smooth_sigma: 3.0, max_fill: 90, max_error: 10.0, max_turn_deg: 0.8, max_zoom: 0.06 }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ShotCameras {
    /// The camera's position for the whole shot, metres.
    pub center: [f64; 3],
    /// The camera for each frame, smoothed: what to draw with.
    pub cameras: Vec<Option<Camera>>,
    /// Each frame's own fit with the shared position, before filling and smoothing.
    pub fitted: Vec<Option<Camera>>,
    pub source: Vec<Source>,
    /// RMS error of each frame's fit, pixels of a 1080p frame.
    pub fit_error: Vec<Option<f64>>,
    /// RMS distance of the frame's marking samples from the markings, pixels of a 1080p frame.
    #[serde(default)]
    pub mark_error: Vec<Option<f64>>,
}

impl ShotCameras {
    pub fn camera(&self, frame: usize) -> Option<&Camera> {
        self.cameras.get(frame).and_then(|c| c.as_ref())
    }

    pub fn count(&self, source: Source) -> usize {
        self.source.iter().filter(|s| **s == source).count()
    }
}

/// The cameras of a shot from what the pitch model saw in each of its frames. `None` when no
/// frame calibrated on its own (nothing to start from).
pub fn fit(obs: &[FrameObs], image_size: (u32, u32), opts: Options) -> Option<ShotCameras> {
    let n = obs.len();
    let to_1080 = 1080.0 / image_size.1 as f64;
    let width = image_size.0 as f64;

    // 1. The shared position, from frames that calibrated well on their own.
    let own: Vec<usize> = (0..n).filter(|&i| obs[i].calibration.is_some()).collect();
    if own.is_empty() {
        return None;
    }
    let mut good: Vec<usize> = own.iter().copied().filter(|&i| obs[i].calibration.as_ref().is_some_and(|c| c.inliers >= 6)).collect();
    if good.len() < 3 {
        good = own.clone();
    }
    let median = |k: usize| {
        let mut v: Vec<f64> = good.iter().map(|&i| obs[i].calibration.as_ref().expect("calibrated").camera.center[k]).collect();
        v.sort_by(f64::total_cmp);
        v[v.len() / 2]
    };
    let start = Point3::new(median(0), median(1), median(2));
    let markings = ground_markings();
    // With painted-line samples, the lens distortion is fitted too (from fewer frames: each is
    // slower to fit).
    let with_marks = obs.iter().any(|o| !o.marks.is_empty());
    let step = good.len().div_ceil(if with_marks { 30 } else { 60 });
    let sample: Vec<Sample> = good
        .iter()
        .step_by(step)
        .filter_map(|&i| {
            let cam = obs[i].calibration.as_ref()?.camera;
            let (w, im) = points_near(&obs[i], &cam, OUTLIER_PX / to_1080);
            let marks: Vec<(usize, Point2<f64>)> = obs[i]
                .marks
                .iter()
                .map(|m| (m.marking, Point2::new(m.image[0], m.image[1])))
                .filter(|(k, at)| markings.get(*k).is_some_and(|poly| marking_distance(&cam, poly, *at).is_some_and(|d| d.abs() * to_1080 <= 24.0)))
                .collect();
            (w.len() >= 4).then_some((cam, w, im, marks))
        })
        .collect();
    let (center, k1) = if sample.len() >= 3 { fit_center(&sample, start, &markings, with_marks) } else { (start, 0.0) };

    // 2. Each frame's direction and zoom: first from its own calibration, then outwards from
    //    neighbours for frames that didn't calibrate on their own.
    let mut fitted: Vec<Option<(Camera, f64, Option<f64>)>> = vec![None; n];
    for &i in &own {
        let cam = Camera { k1, ..obs[i].calibration.as_ref().expect("calibrated").camera };
        fitted[i] = solve(&obs[i], &markings, &cam, center, OUTLIER_PX / to_1080, to_1080, width, opts.max_error);
    }
    const REACH: usize = 30;
    for pass in 0..2 {
        let order: Vec<usize> = if pass == 0 { (0..n).collect() } else { (0..n).rev().collect() };
        let mut last: Option<(usize, Camera)> = None;
        for i in order {
            match fitted[i] {
                Some((c, _, _)) => last = Some((i, c)),
                None => {
                    if let Some((j, c)) = last
                        && j.abs_diff(i) <= REACH
                        && let Some(r) = solve(&obs[i], &markings, &c, center, 40.0 / to_1080, to_1080, width, opts.max_error)
                    {
                        fitted[i] = Some(r);
                        last = Some((i, r.0));
                    }
                }
            }
        }
    }

    // Fits that turn or zoom away from their neighbours are wrong (a mislabelled keypoint):
    // drop them, to be filled in between.
    let raw: Vec<Option<Camera>> = fitted.iter().map(|f| f.map(|(c, _, _)| c)).collect();
    let mut kept = raw.clone();
    for i in 0..n {
        let Some(c) = raw[i] else { continue };
        // Halfway between frames i−d and i+d is where a steady pan puts frame i.
        let mids: Vec<(UnitQuaternion<f64>, f64)> = (1..=6)
            .filter_map(|d| Some((raw[i.checked_sub(d)?]?, (*raw.get(i + d)?)?)))
            .map(|(a, b)| (quat(&a).slerp(&quat(&b), 0.5), (a.focal * b.focal).sqrt()))
            .collect();
        if mids.len() < 3 {
            continue;
        }
        let mut turns: Vec<f64> = mids.iter().map(|(q, _)| q.angle_to(&quat(&c)).to_degrees()).collect();
        let mut zooms: Vec<f64> = mids.iter().map(|(_, f)| (c.focal / f).ln().abs()).collect();
        turns.sort_by(f64::total_cmp);
        zooms.sort_by(f64::total_cmp);
        if turns[turns.len() / 2] > opts.max_turn_deg || zooms[zooms.len() / 2] > opts.max_zoom {
            kept[i] = None;
        }
    }

    // 3. Fill gaps; 4. smooth.
    let (filled, source) = fill(&kept, opts.max_fill);
    let cameras = smooth(&filled, &source, opts.smooth_sigma);
    Some(ShotCameras {
        center: [center.x, center.y, center.z],
        fit_error: fitted.iter().map(|f| f.map(|(_, e, _)| e)).collect(),
        mark_error: fitted.iter().map(|f| f.and_then(|(_, _, m)| m)).collect(),
        fitted: kept,
        source,
        cameras,
    })
}

/// The frame's pitch points that `cam` puts within `tol` pixels of where they were seen.
fn points_near(obs: &FrameObs, cam: &Camera, tol: f64) -> (Vec<Point3<f64>>, Vec<Point2<f64>>) {
    obs.points.iter().filter(|p| cam.project(&p.world).is_some_and(|q| (q - p.image).norm() <= tol)).map(|p| (p.world, p.image)).unzip()
}

/// Direction and zoom for one frame with the camera at `center`, starting from `init`: fit the
/// points `init` explains (within `tol`), drop those still off, refit with the lines and the
/// marking samples. The camera, its RMS point error and RMS marking error (1080p pixels), or
/// `None` when the frame doesn't pin it down.
#[allow(clippy::too_many_arguments)]
fn solve(obs: &FrameObs, markings: &[Vec<Point3<f64>>], init: &Camera, center: Point3<f64>, tol: f64, to_1080: f64, width: f64, max_error: f64) -> Option<(Camera, f64, Option<f64>)> {
    let (w, im) = points_near(obs, init, tol);
    let start = Camera { center, ..*init };
    let lines_near = |cam: &Camera| line_consensus(cam, &obs.lines, 60.0 / to_1080);
    let mut cam = if w.len() >= 2 {
        direction_fit(&start, &w, &im, &[], &[])
    } else {
        // One point or none: only with lines (each gives two equations).
        let lines = lines_near(init);
        if 2 * (w.len() + lines.len()) < 6 {
            return None;
        }
        direction_fit(&start, &w, &im, &lines, &[])
    };
    let (w, im) = points_near(obs, &cam, OUTLIER_PX / to_1080);
    let lines = lines_near(&cam);
    if 2 * (w.len() + lines.len()) < 6 || (w.len() < 2 && lines.len() < 2) {
        return None;
    }
    cam = direction_fit(&cam, &w, &im, &lines, &[]);
    // The painted lines: samples near where the camera puts their marking, twice (the second
    // time only those that fit well).
    let mut mark_err = None;
    if !obs.marks.is_empty() {
        // Tolerances in pixels of a 1080p frame.
        for tol in [24.0, 6.0] {
            let near: Vec<(&[Point3<f64>], Point2<f64>)> = obs
                .marks
                .iter()
                .filter_map(|m| {
                    let poly = markings.get(m.marking)?;
                    let at = Point2::new(m.image[0], m.image[1]);
                    marking_distance(&cam, poly, at).is_some_and(|d| d.abs() * to_1080 <= tol).then_some((poly.as_slice(), at))
                })
                .collect();
            if near.len() < 6 {
                break;
            }
            cam = direction_fit(&cam, &w, &im, &lines, &near);
            let sq: f64 = near.iter().filter_map(|(poly, at)| marking_distance(&cam, poly, *at)).map(|d| d * d).sum();
            mark_err = Some((sq / near.len() as f64).sqrt() * to_1080);
        }
    }
    let err = if w.is_empty() { 0.0 } else { cam.rms_error(&w, &im) * to_1080 };
    let line_err = lines.iter().filter_map(|l| cam.project_segment(&l.world.0, &l.world.1).map(|(a, b)| line_distance(a, b, l.a).abs().max(line_distance(a, b, l.b).abs()))).fold(0.0, f64::max) * to_1080;
    (err <= max_error && line_err <= 3.0 * max_error && plausible(&cam, width)).then_some((cam, err, mark_err))
}
/// Least squares over focal length and a turn of `init`, the position held.
fn direction_fit(init: &Camera, world: &[Point3<f64>], image: &[Point2<f64>], lines: &[LineObs], marks: &[(&[Point3<f64>], Point2<f64>)]) -> Camera {
    let (r0, principal, center) = (init.rotation, init.principal, init.center);
    let make = |x: &DVector<f64>| Camera { focal: x[0], principal, rotation: Rotation3::from_scaled_axis(Vector3::new(x[1], x[2], x[3])) * r0, center, k1: init.k1 };
    let point_weight = if lines.is_empty() { 1.0 } else { 1.0 - LINE_WEIGHT };
    let f = |x: &DVector<f64>| {
        let cam = make(x);
        let mut r = Vec::with_capacity(2 * (world.len() + lines.len()));
        for (wp, ip) in world.iter().zip(image) {
            match cam.project(wp) {
                Some(p) => r.extend([point_weight * (p.x - ip.x), point_weight * (p.y - ip.y)]),
                None => r.extend([f64::INFINITY; 2]),
            }
        }
        for l in lines {
            match cam.project_segment(&l.world.0, &l.world.1) {
                Some((a, b)) => r.extend([LINE_WEIGHT * line_distance(a, b, l.a), LINE_WEIGHT * line_distance(a, b, l.b)]),
                None => r.extend([f64::INFINITY; 2]),
            }
        }
        for (poly, at) in marks {
            r.push(marking_distance(&cam, poly, *at).map_or(f64::INFINITY, mark_residual));
        }
        DVector::from_vec(r)
    };
    let sol = lm::minimize(f, DVector::from_vec(vec![init.focal, 0.0, 0.0, 0.0]), lm::Options { max_iterations: 60, ..lm::Options::default() });
    make(&sol.x)
}

/// The position (and, `with_k1`, the lens distortion) that lets every sampled frame fit best with
/// only its direction and zoom free.
fn fit_center(frames: &[Sample], start: Point3<f64>, markings: &[Vec<Point3<f64>>], with_k1: bool) -> (Point3<f64>, f64) {
    let f = |x: &DVector<f64>| {
        let c = Point3::new(x[0], x[1], x[2]);
        let k1 = if with_k1 { x[3] } else { 0.0 };
        let mut r = Vec::new();
        for (cam, w, im, marks) in frames {
            let polys: Vec<(&[Point3<f64>], Point2<f64>)> = if with_k1 { marks.iter().map(|(k, at)| (markings[*k].as_slice(), *at)).collect() } else { Vec::new() };
            let fit = direction_fit(&Camera { center: c, k1, ..*cam }, w, im, &[], &polys);
            for (wp, ip) in w.iter().zip(im) {
                match fit.project(wp) {
                    Some(p) => r.extend([p.x - ip.x, p.y - ip.y]),
                    None => r.extend([f64::INFINITY; 2]),
                }
            }
            for (poly, at) in &polys {
                r.push(marking_distance(&fit, poly, *at).map_or(f64::INFINITY, mark_residual));
            }
        }
        DVector::from_vec(r)
    };
    let x0 = if with_k1 { vec![start.x, start.y, start.z, 0.0] } else { vec![start.x, start.y, start.z] };
    // The inner fits stop at a tolerance, so the outer derivatives need steps well above it.
    let sol = lm::minimize(f, DVector::from_vec(x0), lm::Options { max_iterations: 25, ftol: 1e-9, diff_step: 2e-3 });
    let c = Point3::new(sol.x[0], sol.x[1], sol.x[2]);
    let k1 = if with_k1 { sol.x[3].clamp(-1.0, 1.0) } else { 0.0 };
    if c.coords.iter().all(|v| v.is_finite()) && k1.is_finite() { (c, k1) } else { (start, 0.0) }
}
/// The pitch markings painted on the grass (`pitch::marking_polylines()` indices kept; goal
/// frames left empty).
pub fn ground_markings() -> Vec<Vec<Point3<f64>>> {
    pitch::marking_polylines().into_iter().map(|p| if p.iter().all(|q| q.z == 0.0) { p } else { Vec::new() }).collect()
}

/// Points on the painted lines near where `cam` draws them: along every visible marking, every
/// ~18 pixels, the white line found within a few pixels across it (the brightest thin ridge of the
/// darkest channel: white is bright in all three, grass isn't). `avoid` are boxes (players) where
/// white socks and shirts could pass for a line.
pub fn snap_markings(frame: &RgbImage, cam: &Camera, avoid: &[[f64; 4]]) -> Vec<MarkSample> {
    let (w, h) = frame.dimensions();
    let scale = h as f64 / 720.0;
    let reach = (14.0 * scale).round() as i32;
    let side = (3.0 * scale).max(2.0);
    let white = |x: f64, y: f64| -> Option<f64> {
        if x < 1.0 || y < 1.0 || x >= w as f64 - 2.0 || y >= h as f64 - 2.0 {
            return None;
        }
        let (x0, y0) = (x.floor(), y.floor());
        let (fx, fy) = (x - x0, y - y0);
        let at = |xx: u32, yy: u32| frame.get_pixel(xx, yy).0.iter().copied().min().unwrap_or(0) as f64;
        let (xi, yi) = (x0 as u32, y0 as u32);
        Some(at(xi, yi) * (1.0 - fx) * (1.0 - fy) + at(xi + 1, yi) * fx * (1.0 - fy) + at(xi, yi + 1) * (1.0 - fx) * fy + at(xi + 1, yi + 1) * fx * fy)
    };
    let mut out = Vec::new();
    let markings = ground_markings();
    // Near a crossing or a corner the search could find the other marking: skip those places.
    let crowded = |mi: usize, p: Point2<f64>| {
        markings.iter().enumerate().any(|(j, other)| j != mi && other.len() >= 2 && marking_near(cam, other, p, reach as f64 + side + 3.0))
    };
    for (mi, poly) in markings.iter().enumerate() {
        if poly.len() < 2 {
            continue;
        }
        for seg in poly.windows(2) {
            // Subdivide on the pitch so the samples follow perspective, then thin them out in
            // the picture.
            let steps = 64;
            let mut last: Option<Point2<f64>> = None;
            for k in 0..=steps {
                let wp = seg[0] + (seg[1] - seg[0]) * (k as f64 / steps as f64);
                let Some(p) = cam.project(&wp) else { continue };
                if last.is_some_and(|l| (p - l).norm() < 18.0 * scale) {
                    continue;
                }
                // Direction of the marking here, and across it.
                let ahead = seg[0] + (seg[1] - seg[0]) * ((k as f64 + 0.5) / steps as f64);
                let Some(q) = cam.project(&ahead) else { continue };
                let along = q - p;
                if along.norm() < 1e-6 {
                    continue;
                }
                let along = along.normalize();
                let across = nalgebra::Vector2::new(-along.y, along.x);
                if avoid.iter().any(|b| p.x >= b[0] - 4.0 && p.x <= b[2] + 4.0 && p.y >= b[1] - 4.0 && p.y <= b[3] + 4.0) || crowded(mi, p) {
                    continue;
                }
                // Ridge response across the marking: centre minus the mean of both sides.
                let mut best: Option<(f64, i32)> = None;
                let mut resp = Vec::with_capacity((2 * reach + 1) as usize);
                for o in -reach..=reach {
                    let c = p + across * o as f64;
                    let (l, r) = (c - across * side, c + across * side);
                    let v = match (white(c.x, c.y), white(l.x, l.y), white(r.x, r.y)) {
                        (Some(c), Some(l), Some(r)) => Some((c - (l + r) / 2.0, c - l.max(r))),
                        _ => None,
                    };
                    resp.push(v);
                    if let Some((ridge, _)) = v
                        && best.is_none_or(|b| ridge > b.0)
                    {
                        best = Some((ridge, o));
                    }
                }
                let Some((ridge, o)) = best else { continue };
                let (_, edge) = resp[(o + reach) as usize].expect("best is measured");
                // A clear, thin, bright line: brighter than both sides, and the only such ridge.
                if ridge < 22.0 || edge < 10.0 || o.abs() == reach {
                    continue;
                }
                let rival = resp.iter().enumerate().filter(|(i, _)| (*i as i32 - reach - o).abs() > (side.ceil() as i32 + 1)).filter_map(|(_, v)| v.map(|v| v.0)).fold(f64::MIN, f64::max);
                if rival > 0.7 * ridge {
                    continue;
                }
                // Sub-pixel peak from the neighbours.
                let get = |d: i32| resp.get((o + reach + d) as usize).copied().flatten().map(|v| v.0);
                let sub = match (get(-1), get(1)) {
                    (Some(a), Some(b)) if (a - 2.0 * ridge + b).abs() > 1e-9 => (0.5 * (a - b) / (a - 2.0 * ridge + b)).clamp(-0.5, 0.5),
                    _ => 0.0,
                };
                let at = p + across * (o as f64 + sub);
                out.push(MarkSample { marking: mi, image: [at.x, at.y] });
                last = Some(p);
            }
        }
    }
    out
}

/// Whether the camera draws the marking within `dist` pixels of `p` (as a segment, not the
/// infinite line).
fn marking_near(cam: &Camera, poly: &[Point3<f64>], p: Point2<f64>, dist: f64) -> bool {
    poly.windows(2).filter_map(|w| cam.project_segment(&w[0], &w[1])).any(|(a, b)| {
        let d = b - a;
        let t = if d.norm_squared() < 1e-12 { 0.0 } else { ((p - a).dot(&d) / d.norm_squared()).clamp(0.0, 1.0) };
        (a + d * t - p).norm() <= dist
    })
}

fn quat(c: &Camera) -> UnitQuaternion<f64> {
    UnitQuaternion::from_rotation_matrix(&c.rotation)
}

/// Gaps filled in between their neighbours (turn and zoom interpolated), or held from the one
/// side there is, up to `max_fill` frames away.
fn fill(cams: &[Option<Camera>], max_fill: usize) -> (Vec<Option<Camera>>, Vec<Source>) {
    let n = cams.len();
    let mut out = cams.to_vec();
    let mut source: Vec<Source> = cams.iter().map(|c| if c.is_some() { Source::Fitted } else { Source::Missing }).collect();
    let mut i = 0;
    while i < n {
        if cams[i].is_some() {
            i += 1;
            continue;
        }
        let gap_end = (i..n).find(|&j| cams[j].is_some()).unwrap_or(n);
        let before = i.checked_sub(1).and_then(|j| cams[j].map(|c| (j, c)));
        let after = cams.get(gap_end).copied().flatten().map(|c| (gap_end, c));
        for k in i..gap_end {
            let c = match (before, after) {
                (Some((a, ca)), Some((b, cb))) if b - a <= max_fill + 1 => {
                    let t = (k - a) as f64 / (b - a) as f64;
                    let rotation = quat(&ca).slerp(&quat(&cb), t).to_rotation_matrix();
                    Some(Camera { focal: (ca.focal.ln() * (1.0 - t) + cb.focal.ln() * t).exp(), rotation, ..ca })
                }
                (Some((a, ca)), None) if k - a <= max_fill => Some(ca),
                (None, Some((b, cb))) if b - k <= max_fill => Some(cb),
                (Some((a, ca)), Some((b, cb))) => {
                    // Too long to bridge: hold each side up to the limit.
                    if k - a <= max_fill {
                        Some(ca)
                    } else if b - k <= max_fill {
                        Some(cb)
                    } else {
                        None
                    }
                }
                _ => None,
            };
            if c.is_some() {
                out[k] = c;
                source[k] = Source::Filled;
            }
        }
        i = gap_end;
    }
    (out, source)
}

/// Gaussian smoothing of turn and zoom over time; filled frames count less than fitted ones.
fn smooth(cams: &[Option<Camera>], source: &[Source], sigma: f64) -> Vec<Option<Camera>> {
    if sigma <= 0.0 {
        return cams.to_vec();
    }
    let n = cams.len();
    let reach = (3.0 * sigma).ceil() as usize;
    (0..n)
        .map(|i| {
            let ci = cams[i]?;
            let qi = quat(&ci);
            // A weighted straight-line fit over time, read at frame i: a plain average would lag
            // at the ends of the shot (the window is one-sided there).
            let (mut s0, mut s1, mut s2) = (0.0, 0.0, 0.0);
            let (mut a0, mut a1) = (Vector3::zeros(), Vector3::zeros());
            let (mut f0, mut f1) = (0.0, 0.0);
            for j in i.saturating_sub(reach)..(i + reach + 1).min(n) {
                let Some(cj) = cams[j] else { continue };
                let d = j as f64 - i as f64;
                let w = (-(d * d) / (2.0 * sigma * sigma)).exp() * if source[j] == Source::Fitted { 1.0 } else { 0.3 };
                let v = (qi.inverse() * quat(&cj)).scaled_axis();
                let lf = cj.focal.ln();
                s0 += w;
                s1 += w * d;
                s2 += w * d * d;
                a0 += v * w;
                a1 += v * (w * d);
                f0 += lf * w;
                f1 += lf * w * d;
            }
            let det = s0 * s2 - s1 * s1;
            let at_zero = |m0: f64, m1: f64| if det.abs() < 1e-9 { m0 / s0 } else { (s2 * m0 - s1 * m1) / det };
            let axis = Vector3::new(at_zero(a0.x, a1.x), at_zero(a0.y, a1.y), at_zero(a0.z, a1.z));
            let rotation = (qi * UnitQuaternion::from_scaled_axis(axis)).to_rotation_matrix();
            Some(Camera { focal: at_zero(f0, f1).exp(), rotation, ..ci })
        })
        .collect()
}

/// How much the picture wobbles: the mean second difference, in pixels, of where the ground
/// under the image centre lands in consecutive frames. A steady pan gives about zero; jitter
/// between frames shows up directly.
pub fn wobble(cams: &[Option<Camera>]) -> f64 {
    let mut sum = 0.0;
    let mut count = 0;
    for w in cams.windows(3) {
        let (Some(a), Some(b), Some(c)) = (w[0], w[1], w[2]) else { continue };
        let centre = Point2::new(b.principal.x, b.principal.y);
        let Some(g) = b.unproject_to_height(centre, 0.0) else { continue };
        let (Some(pa), Some(pb), Some(pc)) = (a.project(&g), b.project(&g), c.project(&g)) else { continue };
        sum += (pa.coords - 2.0 * pb.coords + pc.coords).norm();
        count += 1;
    }
    if count == 0 { 0.0 } else { sum / count as f64 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use football_notes_core::pitch;
    use nalgebra::Vector2;

    const SIZE: (u32, u32) = (1280, 720);

    /// A main camera panning from the left penalty area to the centre while zooming out a little.
    fn truth(i: usize, n: usize) -> Camera {
        let t = i as f64 / (n - 1) as f64;
        let target = Point3::new(-30.0 + 30.0 * t, 5.0 - 3.0 * t, 0.0);
        Camera::look_at(Point3::new(0.0, -66.0, 16.0), target, 2600.0 - 300.0 * t, Vector2::new(640.0, 360.0))
    }

    fn noise(seed: &mut u64) -> f64 {
        *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((*seed >> 33) as f64 / (1u64 << 31) as f64 - 0.5) * 2.0
    }

    fn observe(cam: &Camera, px_noise: f64, seed: &mut u64, keep: usize) -> FrameObs {
        let mut points = Vec::new();
        for id in 1..=73 {
            let w = pitch::keypoint(id).unwrap();
            if let Some(p) = cam.project(&w)
                && (20.0..1260.0).contains(&p.x)
                && (20.0..700.0).contains(&p.y)
            {
                points.push(Correspondence { world: w, image: Point2::new(p.x + px_noise * noise(seed), p.y + px_noise * noise(seed)) });
            }
        }
        points.truncate(keep);
        let calibration = crate::calibrate::calibrate_points(&points, &[], SIZE, Default::default()).ok();
        FrameObs { points, lines: Vec::new(), calibration, marks: Vec::new() }
    }

    #[test]
    fn one_position_for_the_shot_steadies_the_picture() {
        let n = 120;
        let mut seed = 7;
        let obs: Vec<FrameObs> = (0..n).map(|i| observe(&truth(i, n), 1.5, &mut seed, 99)).collect();
        let own: Vec<Option<Camera>> = obs.iter().map(|o| o.calibration.as_ref().map(|c| c.camera)).collect();
        assert!(own.iter().filter(|c| c.is_some()).count() > n * 3 / 4, "most frames calibrate on their own");
        let shot = fit(&obs, SIZE, Options::default()).unwrap();
        let c = Point3::from(shot.center);
        assert!((c - Point3::new(0.0, -66.0, 16.0)).norm() < 2.0, "shared position {c}");
        assert_eq!(shot.count(Source::Missing), 0);
        let (before, after) = (wobble(&own), wobble(&shot.cameras));
        assert!(after < before / 3.0, "wobble {before:.2} px -> {after:.2} px");
        // And it still matches the true cameras where the pitch is.
        for i in [0, n / 2, n - 1] {
            let g = Point3::new(-20.0, 0.0, 0.0);
            let (p, q) = (truth(i, n).project(&g).unwrap(), shot.cameras[i].unwrap().project(&g).unwrap());
            assert!((p - q).norm() < 3.0, "frame {i}: {p} vs {q}");
        }
    }

    #[test]
    fn frames_with_two_or_three_points_still_get_a_camera() {
        let n = 60;
        let mut seed = 3;
        // Frames 20–39 see only three points: not enough on their own.
        let obs: Vec<FrameObs> = (0..n).map(|i| observe(&truth(i, n), 1.0, &mut seed, if (20..40).contains(&i) { 3 } else { 99 })).collect();
        assert!(obs[20..40].iter().all(|o| o.calibration.is_none()));
        let shot = fit(&obs, SIZE, Options::default()).unwrap();
        assert!(shot.source[20..40].iter().all(|s| *s == Source::Fitted), "{:?}", &shot.source[20..40]);
        let g = Point3::new(-15.0, 3.0, 0.0);
        let (p, q) = (truth(30, n).project(&g).unwrap(), shot.cameras[30].unwrap().project(&g).unwrap());
        assert!((p - q).norm() < 4.0, "{p} vs {q}");
    }

    /// Grass with the markings painted 3 px wide as `cam` sees them.
    fn painted(cam: &Camera) -> RgbImage {
        let mut img = RgbImage::from_pixel(SIZE.0, SIZE.1, image::Rgb([52, 128, 60]));
        for poly in ground_markings() {
            for seg in poly.windows(2) {
                for k in 0..=2000 {
                    let wp = seg[0] + (seg[1] - seg[0]) * (k as f64 / 2000.0);
                    let Some(p) = cam.project(&wp) else { continue };
                    for dy in -1..=1 {
                        for dx in -1..=1 {
                            let (x, y) = (p.x.round() as i64 + dx, p.y.round() as i64 + dy);
                            if x >= 0 && y >= 0 && x < SIZE.0 as i64 && y < SIZE.1 as i64 {
                                img.put_pixel(x as u32, y as u32, image::Rgb([235, 238, 230]));
                            }
                        }
                    }
                }
            }
        }
        img
    }

    #[test]
    fn painted_lines_pull_the_camera_onto_them() {
        let n = 30;
        let mut seed = 9;
        // Few, noisy keypoints: the far lines come out a few pixels off from them alone.
        let truths: Vec<Camera> = (0..n).map(|i| truth(i, n)).collect();
        let mut obs: Vec<FrameObs> = truths.iter().map(|c| observe(c, 3.0, &mut seed, 5)).collect();
        let first = fit(&obs, SIZE, Options::default()).unwrap();
        for (i, o) in obs.iter_mut().enumerate() {
            o.marks = snap_markings(&painted(&truths[i]), first.cameras[i].as_ref().unwrap(), &[]);
        }
        assert!(obs.iter().all(|o| o.marks.len() > 20), "{:?}", obs.iter().map(|o| o.marks.len()).collect::<Vec<_>>());
        // The samples lie on the true lines.
        let markings = ground_markings();
        for m in &obs[n / 2].marks {
            let d = marking_distance(&truths[n / 2], &markings[m.marking], Point2::new(m.image[0], m.image[1])).unwrap();
            assert!(d.abs() < 1.0, "sample {d:.2} px off its marking");
        }
        let second = fit(&obs, SIZE, Options::default()).unwrap();
        // Where the far touchline crosses the picture: off before, on it after.
        let far = |cam: &Camera| cam.project(&Point3::new(-20.0, 34.0, 0.0)).unwrap();
        let off = |shot: &ShotCameras| (0..n).map(|i| (far(&truths[i]) - far(shot.cameras[i].as_ref().unwrap())).norm()).fold(0.0, f64::max);
        let (before, after) = (off(&first), off(&second));
        assert!(after < 1.5 && after < before, "far touchline off by {before:.2} px, then {after:.2} px");
    }

    #[test]
    fn lens_distortion_is_fitted_from_the_painted_lines() {
        let n = 30;
        let mut seed = 21;
        let truths: Vec<Camera> = (0..n).map(|i| Camera { k1: -0.25, ..truth(i, n) }).collect();
        let mut obs: Vec<FrameObs> = truths.iter().map(|c| observe(c, 1.0, &mut seed, 99)).collect();
        let mut second = fit(&obs, SIZE, Options::default()).unwrap();
        // Two rounds: the second searches from a camera that already bends a little.
        for _ in 0..2 {
            for (i, o) in obs.iter_mut().enumerate() {
                o.marks = snap_markings(&painted(&truths[i]), second.cameras[i].as_ref().unwrap(), &[]);
            }
            second = fit(&obs, SIZE, Options::default()).unwrap();
        }
        let k1 = second.cameras[n / 2].unwrap().k1;
        assert!((k1 + 0.25).abs() < 0.06, "k1 {k1}");
        // Near the picture's edge the lines are where they are painted.
        let edge = Point2::new(60.0, 500.0);
        for i in [0, n / 2, n - 1] {
            let g = truths[i].unproject_to_height(edge, 0.0).unwrap();
            let q = second.cameras[i].unwrap().project(&g).unwrap();
            assert!((q - edge).norm() < 2.0, "frame {i}: {q} vs {edge}");
        }
    }

    #[test]
    fn frames_seeing_nothing_are_filled_in_between() {
        let n = 60;
        let mut seed = 5;
        let obs: Vec<FrameObs> = (0..n).map(|i| observe(&truth(i, n), 1.0, &mut seed, if (25..35).contains(&i) { 0 } else { 99 })).collect();
        let shot = fit(&obs, SIZE, Options::default()).unwrap();
        assert!(shot.source[25..35].iter().all(|s| *s == Source::Filled));
        let g = Point3::new(-15.0, 3.0, 0.0);
        let (p, q) = (truth(30, n).project(&g).unwrap(), shot.cameras[30].unwrap().project(&g).unwrap());
        assert!((p - q).norm() < 10.0, "{p} vs {q}");
    }
}
