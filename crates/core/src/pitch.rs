//! The pitch template: named keypoints and line segments in the canonical frame.
//!
//! Numbering follows PnLCalib's model outputs (keypoint channels 1–57, auxiliary line
//! intersections 58–73, line channels 1–23) so detections map straight onto it. Positions are
//! the standard markings of a 105 × 68 m pitch.

use nalgebra::Point3;

pub const LENGTH: f64 = 105.0;
pub const WIDTH: f64 = 68.0;
pub const GOAL_HEIGHT: f64 = 2.44;
pub const CENTRE_CIRCLE_RADIUS: f64 = 9.15;

/// Keypoints 1–57 as (x, y) with the origin at the corner of the far touchline and the left
/// goal line, `y` growing towards the near touchline (PnLCalib's layout).
const KEYPOINTS_CORNER: [[f64; 2]; 57] = [
    [0., 0.], [52.5, 0.], [105., 0.], [0., 13.84], [16.5, 13.84], [88.5, 13.84], [105., 13.84],
    [0., 24.84], [5.5, 24.84], [99.5, 24.84], [105., 24.84], [0., 30.34], [0., 30.34],
    [105., 30.34], [105., 30.34], [0., 37.66], [0., 37.66], [105., 37.66], [105., 37.66],
    [0., 43.16], [5.5, 43.16], [99.5, 43.16], [105., 43.16], [0., 54.16], [16.5, 54.16],
    [88.5, 54.16], [105., 54.16], [0., 68.], [52.5, 68.], [105., 68.], [16.5, 26.68],
    [52.5, 24.85], [88.5, 26.68], [16.5, 41.31], [52.5, 43.15], [88.5, 41.31], [19.99, 32.29],
    [43.68, 31.53], [61.31, 31.53], [85., 32.29], [19.99, 35.7], [43.68, 36.46], [61.31, 36.46],
    [85., 35.7], [11., 34.], [16.5, 34.], [20.15, 34.], [46.03, 27.53], [58.97, 27.53],
    [43.35, 34.], [52.5, 34.], [61.5, 34.], [46.03, 40.47], [58.97, 40.47], [84.85, 34.],
    [88.5, 34.], [94., 34.],
];

/// Auxiliary keypoints 58–73: intersections of extended lines (same layout as above).
const AUX_KEYPOINTS_CORNER: [[f64; 2]; 16] = [
    [5.5, 0.], [16.5, 0.], [88.5, 0.], [99.5, 0.], [5.5, 13.84], [99.5, 13.84], [16.5, 24.84],
    [88.5, 24.84], [16.5, 43.16], [88.5, 43.16], [5.5, 54.16], [99.5, 54.16], [5.5, 68.],
    [16.5, 68.], [88.5, 68.], [99.5, 68.],
];

/// Keypoints at the top of a goal post (crossbar height) rather than on the grass.
pub const GOAL_TOP_KEYPOINTS: [usize; 4] = [12, 15, 16, 19];

/// Line channels 1–23: name and end points as (x, y, height) in the corner layout.
pub const LINES: [(&str, [f64; 3], [f64; 3]); 23] = [
    ("Big rect. left bottom", [0., 54.16, 0.], [16.5, 54.16, 0.]),
    ("Big rect. left main", [16.5, 13.84, 0.], [16.5, 54.16, 0.]),
    ("Big rect. left top", [16.5, 13.84, 0.], [0., 13.84, 0.]),
    ("Big rect. right bottom", [88.5, 54.16, 0.], [105., 54.16, 0.]),
    ("Big rect. right main", [88.5, 13.84, 0.], [88.5, 54.16, 0.]),
    ("Big rect. right top", [88.5, 13.84, 0.], [105., 13.84, 0.]),
    ("Goal left crossbar", [0., 37.66, 2.44], [0., 30.34, 2.44]),
    ("Goal left post left", [0., 37.66, 0.], [0., 37.66, 2.44]),
    ("Goal left post right", [0., 30.34, 0.], [0., 30.34, 2.44]),
    ("Goal right crossbar", [105., 37.66, 2.44], [105., 30.34, 2.44]),
    ("Goal right post left", [105., 30.34, 0.], [105., 30.34, 2.44]),
    ("Goal right post right", [105., 37.66, 0.], [105., 37.66, 2.44]),
    ("Middle line", [52.5, 0., 0.], [52.5, 68., 0.]),
    ("Side line bottom", [0., 68., 0.], [105., 68., 0.]),
    ("Side line left", [0., 0., 0.], [0., 68., 0.]),
    ("Side line right", [105., 0., 0.], [105., 68., 0.]),
    ("Side line top", [0., 0., 0.], [105., 0., 0.]),
    ("Small rect. left bottom", [0., 43.16, 0.], [5.5, 43.16, 0.]),
    ("Small rect. left main", [5.5, 43.16, 0.], [5.5, 24.84, 0.]),
    ("Small rect. left top", [5.5, 24.84, 0.], [0., 24.84, 0.]),
    ("Small rect. right bottom", [99.5, 43.16, 0.], [105., 43.16, 0.]),
    ("Small rect. right main", [99.5, 43.16, 0.], [99.5, 24.84, 0.]),
    ("Small rect. right top", [99.5, 24.84, 0.], [105., 24.84, 0.]),
];

/// Corner layout (x right, y towards the near touchline, height up) to the canonical frame.
fn from_corner(x: f64, y: f64, height: f64) -> Point3<f64> {
    Point3::new(x - LENGTH / 2.0, WIDTH / 2.0 - y, height)
}

/// World position of keypoint `id` (1–73) in the canonical frame.
pub fn keypoint(id: usize) -> Option<Point3<f64>> {
    let [x, y] = match id {
        1..=57 => KEYPOINTS_CORNER[id - 1],
        58..=73 => AUX_KEYPOINTS_CORNER[id - 58],
        _ => return None,
    };
    let height = if GOAL_TOP_KEYPOINTS.contains(&id) { GOAL_HEIGHT } else { 0.0 };
    Some(from_corner(x, y, height))
}

/// World end points of line channel `id` (1–23) in the canonical frame.
pub fn line(id: usize) -> Option<(Point3<f64>, Point3<f64>)> {
    let (_, a, b) = LINES.get(id.checked_sub(1)?)?;
    Some((from_corner(a[0], a[1], a[2]), from_corner(b[0], b[1], b[2])))
}

/// Readable names of `marking_polylines()`, in the same order.
pub const MARKING_NAMES: [&str; 26] = [
    "Left penalty box, near side",
    "Left penalty box, front",
    "Left penalty box, far side",
    "Right penalty box, near side",
    "Right penalty box, front",
    "Right penalty box, far side",
    "Left crossbar",
    "Left goal, near post",
    "Left goal, far post",
    "Right crossbar",
    "Right goal, far post",
    "Right goal, near post",
    "Halfway line",
    "Near touchline",
    "Left goal line",
    "Right goal line",
    "Far touchline",
    "Left six-yard box, near side",
    "Left six-yard box, front",
    "Left six-yard box, far side",
    "Right six-yard box, near side",
    "Right six-yard box, front",
    "Right six-yard box, far side",
    "Centre circle",
    "Left penalty arc",
    "Right penalty arc",
];

/// Points along the pitch markings for drawing an overlay: straight lines, the centre circle,
/// penalty arcs. Each polyline is in the canonical frame.
/// The markings, in the canonical frame: the 23 lines (same numbering as `line`, minus one),
/// then the centre circle and the two penalty arcs.
pub fn marking_polylines() -> Vec<Vec<Point3<f64>>> {
    let mut out: Vec<Vec<Point3<f64>>> = (1..=LINES.len()).filter_map(line).map(|(a, b)| vec![a, b]).collect();
    let r = CENTRE_CIRCLE_RADIUS;
    let arc = |cx: f64, from_deg: f64, to_deg: f64, n: usize| -> Vec<Point3<f64>> {
        (0..=n)
            .map(|i| {
                let t = (from_deg + (to_deg - from_deg) * i as f64 / n as f64).to_radians();
                Point3::new(cx + r * t.cos(), r * t.sin(), 0.0)
            })
            .collect()
    };
    out.push(arc(0.0, 0.0, 360.0, 96));
    // Penalty arcs: the part of the 9.15 m circle around each spot outside the penalty area.
    let spot = LENGTH / 2.0 - 11.0;
    let half = ((16.5f64 - 11.0) / r).acos().to_degrees();
    out.push(arc(-spot, -half, half, 32));
    out.push(arc(spot, 180.0 - half, 180.0 + half, 32));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn far_left_corner_and_goal_tops() {
        assert_eq!(keypoint(1).unwrap(), Point3::new(-52.5, 34.0, 0.0));
        assert_eq!(keypoint(30).unwrap(), Point3::new(52.5, -34.0, 0.0));
        let top = keypoint(12).unwrap();
        let base = keypoint(13).unwrap();
        assert_eq!((top.x, top.y, top.z), (base.x, base.y, GOAL_HEIGHT));
        assert!(keypoint(0).is_none() && keypoint(74).is_none());
    }

    #[test]
    fn lines_are_canonical() {
        let (a, b) = line(13).unwrap(); // middle line
        assert_eq!((a.x, b.x), (0.0, 0.0));
        assert_eq!((a.y, b.y), (34.0, -34.0));
        assert_eq!(line(7).unwrap().0.z, GOAL_HEIGHT);
    }
}
