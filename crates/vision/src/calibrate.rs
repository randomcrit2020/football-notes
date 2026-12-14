//! Camera from detected pitch keypoints and lines.
//!
//! Strategy (after PnLCalib's heuristic voting, rewritten): for several RANSAC thresholds, fit a
//! ground-plane homography, turn it into an initial camera (square pixels, principal point at the
//! image centre), refine focal length, rotation and position with Levenberg–Marquardt on all
//! inlier keypoints (goal-post tops included), then optionally with the detected lines too. Pick
//! the plain fit when it is good enough, otherwise the lowest error; reject implausible cameras.

use football_notes_core::camera::Camera;
use football_notes_core::homography::Homography;
use football_notes_core::lm;
use football_notes_core::pitch;
use nalgebra::{DVector, Point2, Point3, Rotation3, Vector2, Vector3};
use serde::{Deserialize, Serialize};

use crate::pnlcalib::{Detections, Line};

/// Weight of line residuals against point residuals in the line refinement (PnLCalib's alpha).
pub(crate) const LINE_WEIGHT: f64 = 0.7;
const RANSAC_THRESHOLDS: [f64; 6] = [0.0, 5.0, 10.0, 15.0, 25.0, 50.0];

#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// Also fit the detected lines.
    pub refine_with_lines: bool,
    /// Accept the plain (no RANSAC) fit when its error is at most this, in pixels of a 1080p frame.
    pub prefer_plain_below: f64,
    /// Reject results whose keypoint error exceeds this, in pixels of a 1080p frame.
    pub max_error: f64,
}

impl Default for Options {
    fn default() -> Self {
        Options { refine_with_lines: true, prefer_plain_below: 5.0, max_error: 12.0 }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Calibration {
    pub camera: Camera,
    /// RMS keypoint reprojection error in source pixels.
    pub rms_error: f64,
    pub ransac_threshold: f64,
    pub inliers: usize,
    pub lines_used: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum Failure {
    /// Fewer than four usable ground keypoints.
    TooFewKeypoints(usize),
    /// Every fit failed or gave a camera that cannot film a pitch.
    NoPlausibleCamera,
    /// The best camera still misses the keypoints by this much (1080p pixels).
    ErrorTooHigh(f64),
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failure::TooFewKeypoints(n) => write!(f, "pitch not found: {n} usable keypoints, need 4"),
            Failure::NoPlausibleCamera => write!(f, "pitch not found: no plausible camera"),
            Failure::ErrorTooHigh(e) => write!(f, "pitch not found: best fit is off by {e:.1} px"),
        }
    }
}

/// A pitch point (canonical metres) seen at an image position (source pixels).
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Correspondence {
    pub world: Point3<f64>,
    pub image: Point2<f64>,
}

struct Corr {
    world: Vec<Point3<f64>>,
    image: Vec<Point2<f64>>,
    ground: Vec<bool>,
}

/// Calibrates from PnLCalib detections (keypoints and lines).
pub fn calibrate(det: &Detections, image_size: (u32, u32), opts: Options) -> Result<Calibration, Failure> {
    calibrate_points(&correspondences(det), &det.lines, image_size, opts)
}

/// The detected keypoints with their places on the pitch.
pub fn correspondences(det: &Detections) -> Vec<Correspondence> {
    det.keypoints.iter().filter_map(|k| pitch::keypoint(k.id).map(|world| Correspondence { world, image: k.pos })).collect()
}

/// Calibrates from any keypoint model's correspondences, plus optional PnLCalib lines.
pub fn calibrate_points(points: &[Correspondence], lines: &[Line], image_size: (u32, u32), opts: Options) -> Result<Calibration, Failure> {
    let (w, h) = (image_size.0 as f64, image_size.1 as f64);
    let to_1080 = 1080.0 / h;
    let principal = Vector2::new(w / 2.0, h / 2.0);
    let corr = Corr {
        world: points.iter().map(|p| p.world).collect(),
        image: points.iter().map(|p| p.image).collect(),
        ground: points.iter().map(|p| p.world.z == 0.0).collect(),
    };
    let ground_idx: Vec<usize> = (0..corr.world.len()).filter(|&i| corr.ground[i]).collect();
    if ground_idx.len() < 4 {
        return Err(Failure::TooFewKeypoints(ground_idx.len()));
    }
    let src: Vec<Point2<f64>> = ground_idx.iter().map(|&i| corr.world[i].xy()).collect();
    let dst: Vec<Point2<f64>> = ground_idx.iter().map(|&i| corr.image[i]).collect();

    let mut candidates: Vec<Calibration> = Vec::new();
    for &t in &RANSAC_THRESHOLDS {
        let (hom, mask) = if t == 0.0 {
            match Homography::fit(&src, &dst) {
                Some(hm) => (hm, vec![true; src.len()]),
                None => continue,
            }
        } else {
            // Threshold given for 1080p; scale to this frame.
            match Homography::fit_ransac(&src, &dst, t / to_1080) {
                Some(r) => r,
                None => continue,
            }
        };
        // Initial cameras: the closed-form focal length, plus a sweep for when it fails or is
        // thrown off by few or noisy points. Each is refined on the ground inliers.
        let ground_w: Vec<_> = ground_idx.iter().zip(&mask).filter(|(_, m)| **m).map(|(&i, _)| corr.world[i]).collect();
        let ground_i: Vec<_> = ground_idx.iter().zip(&mask).filter(|(_, m)| **m).map(|(&i, _)| corr.image[i]).collect();
        let mut inits: Vec<Camera> = Camera::from_ground_homography(&hom, principal, (w, h)).into_iter().collect();
        for k in [0.8, 1.2, 1.7, 2.4, 3.4, 4.8, 6.8] {
            inits.extend(Camera::from_ground_homography_with_focal(&hom, principal, (w, h), k * w));
        }
        let Some(init) = inits
            .iter()
            .map(|c| refine_points(c, &ground_w, &ground_i))
            .filter(|c| c.focal > 0.0)
            .min_by(|a, b| a.rms_error(&ground_w, &ground_i).total_cmp(&b.rms_error(&ground_w, &ground_i)))
        else {
            continue;
        };
        // Inliers: ground points that passed, plus goal tops that the initial camera explains.
        let mut use_pt = vec![false; corr.world.len()];
        for (k, &i) in ground_idx.iter().enumerate() {
            use_pt[i] = mask[k];
        }
        for i in 0..corr.world.len() {
            if !corr.ground[i] {
                let ok = init.project(&corr.world[i]).is_some_and(|p| (p - corr.image[i]).norm() * to_1080 <= t.max(25.0));
                use_pt[i] = ok;
            }
        }
        let world: Vec<_> = (0..use_pt.len()).filter(|&i| use_pt[i]).map(|i| corr.world[i]).collect();
        let image: Vec<_> = (0..use_pt.len()).filter(|&i| use_pt[i]).map(|i| corr.image[i]).collect();
        if world.len() < 4 {
            continue;
        }
        let mut cam = refine_points(&init, &world, &image);
        let mut lines_used = 0;
        if opts.refine_with_lines && !lines.is_empty() {
            let base_err = cam.rms_error(&world, &image);
            let lines = line_consensus(&cam, lines, 100.0 / to_1080);
            if !lines.is_empty() {
                let refined = refine_with_lines(&cam, &world, &image, &lines);
                // Lines may pull the points a little; refuse a large trade-off.
                if refined.rms_error(&world, &image) <= (base_err * 1.5).max(3.0 / to_1080) {
                    cam = refined;
                    lines_used = lines.len();
                }
            }
        }
        if !plausible(&cam, w) {
            continue;
        }
        let rms_error = cam.rms_error(&world, &image);
        if rms_error.is_finite() {
            candidates.push(Calibration { camera: cam, rms_error, ransac_threshold: t, inliers: world.len(), lines_used });
        }
    }
    if candidates.is_empty() {
        return Err(Failure::NoPlausibleCamera);
    }
    let pick = candidates
        .iter()
        .find(|c| c.ransac_threshold == 0.0 && c.rms_error * to_1080 <= opts.prefer_plain_below)
        .or_else(|| candidates.iter().min_by(|a, b| a.rms_error.total_cmp(&b.rms_error)))
        .cloned()
        .expect("non-empty");
    if pick.rms_error * to_1080 > opts.max_error {
        return Err(Failure::ErrorTooHigh(pick.rms_error * to_1080));
    }
    Ok(pick)
}

/// A broadcast main camera: sensible zoom, above the grass, not inside the pitch.
pub(crate) fn plausible(cam: &Camera, image_width: f64) -> bool {
    let c = cam.center;
    let focal_ok = cam.focal > 0.5 * image_width && cam.focal < 30.0 * image_width;
    let height_ok = c.z > 2.0 && c.z < 120.0;
    let inside = c.x.abs() < pitch::LENGTH / 2.0 - 2.0 && c.y.abs() < pitch::WIDTH / 2.0 - 2.0;
    focal_ok && height_ok && !inside && c.coords.norm() < 400.0
}

fn pack(cam: &Camera) -> DVector<f64> {
    let r = cam.rotation.scaled_axis();
    DVector::from_vec(vec![cam.focal, r.x, r.y, r.z, cam.center.x, cam.center.y, cam.center.z])
}

/// Focal length, rotation and position from `x`; principal point and distortion from `like`.
fn unpack(x: &DVector<f64>, like: &Camera) -> Camera {
    Camera {
        focal: x[0],
        principal: like.principal,
        rotation: Rotation3::from_scaled_axis(Vector3::new(x[1], x[2], x[3])),
        center: Point3::new(x[4], x[5], x[6]),
        k1: like.k1,
    }
}

fn point_residuals(cam: &Camera, world: &[Point3<f64>], image: &[Point2<f64>], out: &mut Vec<f64>, weight: f64) {
    for (wp, ip) in world.iter().zip(image) {
        match cam.project(wp) {
            Some(p) => {
                out.push(weight * (p.x - ip.x));
                out.push(weight * (p.y - ip.y));
            }
            None => {
                out.push(f64::INFINITY);
                out.push(f64::INFINITY);
            }
        }
    }
}

fn refine_points(init: &Camera, world: &[Point3<f64>], image: &[Point2<f64>]) -> Camera {
    let f = |x: &DVector<f64>| {
        let cam = unpack(x, init);
        let mut r = Vec::with_capacity(2 * world.len());
        point_residuals(&cam, world, image, &mut r, 1.0);
        DVector::from_vec(r)
    };
    let sol = lm::minimize(f, pack(init), lm::Options::default());
    let cam = unpack(&sol.x, init);
    if cam.rms_error(world, image) <= init.rms_error(world, image) { cam } else { *init }
}

/// A detected line with its world segment.
pub(crate) struct LineObs {
    pub a: Point2<f64>,
    pub b: Point2<f64>,
    pub world: (Point3<f64>, Point3<f64>),
}

/// Signed distance from `p` to the infinite line through `l1`–`l2`.
pub(crate) fn line_distance(l1: Point2<f64>, l2: Point2<f64>, p: Point2<f64>) -> f64 {
    let d = l2 - l1;
    let n = d.norm();
    if n < 1e-9 { 0.0 } else { d.perp(&(p - l1)) / n }
}

pub(crate) fn line_consensus(cam: &Camera, lines: &[Line], threshold: f64) -> Vec<LineObs> {
    lines
        .iter()
        .filter_map(|l| {
            let world = pitch::line(l.id)?;
            let (p1, p2) = cam.project_segment(&world.0, &world.1)?;
            (line_distance(p1, p2, l.a).abs() <= threshold && line_distance(p1, p2, l.b).abs() <= threshold)
                .then_some(LineObs { a: l.a, b: l.b, world })
        })
        .collect()
}

fn refine_with_lines(init: &Camera, world: &[Point3<f64>], image: &[Point2<f64>], lines: &[LineObs]) -> Camera {
    let f = |x: &DVector<f64>| {
        let cam = unpack(x, init);
        let mut r = Vec::with_capacity(2 * (world.len() + lines.len()));
        point_residuals(&cam, world, image, &mut r, 1.0 - LINE_WEIGHT);
        for l in lines {
            match cam.project_segment(&l.world.0, &l.world.1) {
                Some((p1, p2)) => {
                    r.push(LINE_WEIGHT * line_distance(p1, p2, l.a));
                    r.push(LINE_WEIGHT * line_distance(p1, p2, l.b));
                }
                None => {
                    r.push(f64::INFINITY);
                    r.push(f64::INFINITY);
                }
            }
        }
        DVector::from_vec(r)
    };
    let sol = lm::minimize(f, pack(init), lm::Options::default());
    unpack(&sol.x, init)
}

/// A keypoint further than this from where the camera puts it (1080p pixels) was left out of
/// the fit (or should be).
pub const OUTLIER_PX: f64 = 15.0;
/// A detected line whose ends are further than this from the camera's line (1080p pixels).
const LINE_OUTLIER_PX: f64 = 20.0;
/// How much more a hand fix counts than one detected point.
const HAND_WEIGHT: f64 = 10.0;

/// The project's calibration: the camera, plus every keypoint and line the model found and
/// whether the fit uses it, so they can be shown and moved by hand.
pub fn to_document(det: &Detections, cal: &Calibration, image_size: (u32, u32), model: &str) -> football_notes_core::document::Calibration {
    use football_notes_core::document::{CalLine, CalPoint};
    let to_1080 = 1080.0 / image_size.1 as f64;
    let mut doc = football_notes_core::document::Calibration::new(model, [image_size.0, image_size.1], cal.camera, cal.rms_error);
    for k in &det.keypoints {
        let Some(world) = pitch::keypoint(k.id) else { continue };
        let used = cal.camera.project(&world).is_some_and(|p| (p - k.pos).norm() * to_1080 <= OUTLIER_PX);
        let at = [k.pos.x, k.pos.y];
        doc.points.push(CalPoint { id: k.id, image: at, detected: at, used });
    }
    for l in &det.lines {
        let Some(world) = pitch::line(l.id) else { continue };
        let used = cal.camera.project_segment(&world.0, &world.1).is_some_and(|(p1, p2)| {
            line_distance(p1, p2, l.a).abs() * to_1080 <= LINE_OUTLIER_PX && line_distance(p1, p2, l.b).abs() * to_1080 <= LINE_OUTLIER_PX
        });
        let (a, b) = ([l.a.x, l.a.y], [l.b.x, l.b.y]);
        doc.lines.push(CalLine { id: l.id, a, b, detected: [a, b], used });
    }
    doc
}

/// Distance from `p` to a marking as the camera sees it: to the infinite line for a straight
/// marking through a pinhole camera, otherwise to the nearest piece of the marking (cut into
/// pieces of at most 3 m, so a line that lens distortion bends is followed). Signed by the side
/// of the marking `p` is on. `None` when it is behind the camera.
pub fn marking_distance(cam: &Camera, marking: &[Point3<f64>], p: Point2<f64>) -> Option<f64> {
    if marking.len() == 2 && cam.k1 == 0.0 {
        let (a, b) = cam.project_segment(&marking[0], &marking[1])?;
        return Some(line_distance(a, b, p));
    }
    let mut best: Option<f64> = None;
    for w in marking.windows(2) {
        let pieces = ((w[1] - w[0]).norm() / 3.0).ceil().max(1.0) as usize;
        for i in 0..pieces {
            let a3 = w[0] + (w[1] - w[0]) * (i as f64 / pieces as f64);
            let b3 = w[0] + (w[1] - w[0]) * ((i + 1) as f64 / pieces as f64);
            let Some((a, b)) = cam.project_segment(&a3, &b3) else { continue };
            let d = b - a;
            let t = if d.norm_squared() < 1e-12 { 0.0 } else { ((p - a).dot(&d) / d.norm_squared()).clamp(0.0, 1.0) };
            let dist = (a + d * t - p).norm();
            if best.is_none_or(|x| dist < x.abs()) {
                best = Some(if d.perp(&(p - a)) < 0.0 { -dist } else { dist });
            }
        }
    }
    best
}
/// The camera after hand fixes, refined from `init` (the camera in use) so a small move makes a
/// small change: used keypoints and lines as found, points and lines moved by hand and markings
/// dragged onto the picture (pins) counting several times as much. `None` when the result is
/// not a camera that can film a pitch.
pub fn refit(init: &Camera, cal: &football_notes_core::document::Calibration, image_size: (u32, u32)) -> Option<(Camera, f64)> {
    let markings = pitch::marking_polylines();
    let mut world = Vec::new();
    let mut image = Vec::new();
    let mut weight = Vec::new();
    for p in cal.points.iter().filter(|p| p.used || p.moved()) {
        let Some(w) = pitch::keypoint(p.id) else { continue };
        world.push(w);
        image.push(Point2::new(p.image[0], p.image[1]));
        weight.push(if p.moved() { HAND_WEIGHT } else { 1.0 });
    }
    let lines: Vec<(Vec<Point3<f64>>, Point2<f64>, f64)> = cal
        .lines
        .iter()
        .filter(|l| l.used || l.moved())
        .filter_map(|l| {
            let (a, b) = pitch::line(l.id)?;
            let w = if l.moved() { HAND_WEIGHT } else { LINE_WEIGHT };
            Some([(vec![a, b], Point2::new(l.a[0], l.a[1]), w), (vec![a, b], Point2::new(l.b[0], l.b[1]), w)])
        })
        .flatten()
        .chain(cal.pins.iter().filter_map(|p| Some((markings.get(p.marking)?.clone(), Point2::new(p.image[0], p.image[1]), HAND_WEIGHT))))
        .collect();
    if world.is_empty() && lines.is_empty() {
        return None;
    }
    let f = |x: &DVector<f64>| {
        let cam = unpack(x, init);
        let mut r = Vec::with_capacity(2 * world.len() + lines.len());
        for ((wp, ip), w) in world.iter().zip(&image).zip(&weight) {
            match cam.project(wp) {
                Some(p) => {
                    r.push(w * (p.x - ip.x));
                    r.push(w * (p.y - ip.y));
                }
                None => {
                    r.push(f64::INFINITY);
                    r.push(f64::INFINITY);
                }
            }
        }
        for (m, p, w) in &lines {
            r.push(marking_distance(&cam, m, *p).map_or(f64::INFINITY, |d| w * d));
        }
        DVector::from_vec(r)
    };
    let sol = lm::minimize(f, pack(init), lm::Options::default());
    let cam = unpack(&sol.x, init);
    if !plausible(&cam, image_size.0 as f64) || !cam.focal.is_finite() {
        return None;
    }
    let rms = if world.is_empty() { 0.0 } else { cam.rms_error(&world, &image) };
    Some((cam, rms))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pnlcalib::Keypoint;
    use nalgebra::Matrix3;

    fn camera() -> Camera {
        let center = Point3::new(-5.0, -62.0, 18.0);
        let target = Point3::new(-38.0, 2.0, 0.0);
        let fwd = (target - center).normalize();
        let right = fwd.cross(&Vector3::z()).normalize();
        let down = fwd.cross(&right);
        Camera {
            focal: 3200.0,
            principal: Vector2::new(960.0, 540.0),
            rotation: Rotation3::from_matrix_unchecked(Matrix3::from_rows(&[right.transpose(), down.transpose(), fwd.transpose()])),
            center,
            k1: 0.0,
        }
    }

    fn synthetic(cam: &Camera, noise: f64) -> Detections {
        let mut det = Detections::default();
        let mut s = 1u64;
        let mut jitter = || {
            s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((s >> 33) as f64 / (1u64 << 31) as f64 - 0.5) * 2.0 * noise
        };
        for id in 1..=73 {
            let wp = pitch::keypoint(id).unwrap();
            if let Some(p) = cam.project(&wp)
                && p.x > 0.0
                && p.x < 1920.0
                && p.y > 0.0
                && p.y < 1080.0
            {
                det.keypoints.push(Keypoint { id, pos: Point2::new(p.x + jitter(), p.y + jitter()), score: 0.9, from_lines: false });
            }
        }
        for id in [2, 3, 15] {
            let (a, b) = pitch::line(id).unwrap();
            let (pa, pb) = cam.project_segment(&a, &b).unwrap();
            det.lines.push(Line { id, a: pa + (pb - pa) * 0.2, b: pa + (pb - pa) * 0.8, score: [0.9; 2] });
        }
        det
    }

    #[test]
    fn recovers_a_known_camera() {
        let truth = camera();
        let det = synthetic(&truth, 1.5);
        assert!(det.keypoints.len() >= 6, "only {} keypoints visible", det.keypoints.len());
        let cal = calibrate(&det, (1920, 1080), Options::default()).unwrap();
        assert!(cal.rms_error < 2.5, "rms {}", cal.rms_error);
        assert!((cal.camera.focal - truth.focal).abs() / truth.focal < 0.05, "focal {}", cal.camera.focal);
        assert!((cal.camera.center - truth.center).norm() < 3.0, "center {}", cal.camera.center);
    }

    #[test]
    fn survives_an_outlier() {
        let truth = camera();
        let mut det = synthetic(&truth, 1.0);
        det.keypoints[1].pos.x += 150.0;
        let cal = calibrate(&det, (1920, 1080), Options::default()).unwrap();
        assert!(cal.ransac_threshold > 0.0);
        assert!((cal.camera.center - truth.center).norm() < 3.0, "center {}", cal.camera.center);
    }

    #[test]
    fn hand_fixes_move_the_camera() {
        let truth = camera();
        let mut det = synthetic(&truth, 0.5);
        // One keypoint badly off: the automatic fit leaves it out but keeps it.
        det.keypoints[2].pos.x += 120.0;
        let cal = calibrate(&det, (1920, 1080), Options::default()).unwrap();
        let mut doc = to_document(&det, &cal, (1920, 1080), "pnlcalib");
        assert_eq!(doc.points.len(), det.keypoints.len(), "every point kept");
        assert!(!doc.points[2].used, "the bad point is left out");
        assert!(doc.points.iter().enumerate().all(|(i, p)| i == 2 || p.used));
        assert!(doc.lines.iter().all(|l| l.used));
        // Moving it to where it really is: used again, and the camera barely changes.
        let true_pos = truth.project(&pitch::keypoint(doc.points[2].id).unwrap()).unwrap();
        doc.points[2].image = [true_pos.x, true_pos.y];
        let (cam, rms) = refit(&cal.camera, &doc, (1920, 1080)).unwrap();
        assert!(rms < 2.0, "{rms}");
        assert!((cam.center - truth.center).norm() < 3.0);

        // A pin: the near touchline dragged 6 px down at two places pulls the camera with it.
        let near = pitch::marking_polylines()[13].clone();
        let before = cam.project(&Point3::new(-20.0, -34.0, 0.0)).unwrap();
        let mut pinned = doc.clone();
        pinned.points.iter_mut().for_each(|p| p.used = false);
        pinned.lines.clear();
        for x in [-35.0, -5.0] {
            let p = cam.project(&Point3::new(x, -34.0, 0.0)).unwrap();
            pinned.pins.push(football_notes_core::document::CalPin { marking: 13, image: [p.x, p.y + 6.0] });
        }
        // Keep the other markings where they were with the points that remain.
        pinned.points.iter_mut().filter(|p| pitch::keypoint(p.id).unwrap().y > -30.0).for_each(|p| p.used = true);
        let (moved, _) = refit(&cam, &pinned, (1920, 1080)).unwrap();
        for pin in &pinned.pins {
            let d = marking_distance(&moved, &near, Point2::new(pin.image[0], pin.image[1])).unwrap();
            assert!(d.abs() < 2.0, "the touchline goes through the pin: {d}");
        }
        let after = moved.project(&Point3::new(-20.0, -34.0, 0.0)).unwrap();
        assert!(after.y - before.y > 3.0, "{before} -> {after}");
    }

    #[test]
    fn too_few_points_is_not_found() {
        let det = Detections::default();
        assert_eq!(calibrate(&det, (1920, 1080), Options::default()).unwrap_err(), Failure::TooFewKeypoints(0));
    }
}
