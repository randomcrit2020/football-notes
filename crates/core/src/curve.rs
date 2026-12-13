//! Curves in a plane (pitch metres or screen pixels): Bézier evaluation, arc-length sampling,
//! dash intervals and wavy offsets.

use nalgebra::Vector2;

pub type V2 = Vector2<f64>;

pub fn v(p: [f64; 2]) -> V2 {
    V2::new(p[0], p[1])
}

/// Bézier point at `t` (de Casteljau) for any number of control points.
pub fn bezier(ctrl: &[V2], t: f64) -> V2 {
    let mut pts: Vec<V2> = ctrl.to_vec();
    for k in (1..pts.len()).rev() {
        for i in 0..k {
            pts[i] = pts[i] * (1.0 - t) + pts[i + 1] * t;
        }
    }
    pts[0]
}

/// A point along a sampled curve.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub p: V2,
    /// Unit tangent.
    pub tangent: V2,
    /// Arc length from the start.
    pub s: f64,
}

impl Sample {
    /// Unit normal, the tangent turned +90°.
    pub fn normal(&self) -> V2 {
        V2::new(-self.tangent.y, self.tangent.x)
    }
}

/// An arc-length parametrized polyline.
#[derive(Clone, Debug, Default)]
pub struct Path {
    pub samples: Vec<Sample>,
}

impl Path {
    /// Bézier through the control points, resampled every `step` units (at least 8 samples).
    pub fn bezier(ctrl: &[V2], step: f64) -> Path {
        let dense: Vec<V2> = (0..=512).map(|i| bezier(ctrl, i as f64 / 512.0)).collect();
        Path::polyline(&dense, step)
    }

    /// Straight segments through `points`, resampled every `step` units; corners are kept.
    pub fn polyline(points: &[V2], step: f64) -> Path {
        let pts: Vec<V2> = points.iter().copied().fold(Vec::new(), |mut acc, p| {
            if acc.last().is_none_or(|q: &V2| (p - q).norm() > 1e-9) {
                acc.push(p);
            }
            acc
        });
        if pts.len() < 2 {
            return Path::default();
        }
        let mut cum = vec![0.0];
        for w in pts.windows(2) {
            cum.push(cum.last().unwrap() + (w[1] - w[0]).norm());
        }
        let total = *cum.last().unwrap();
        let n = ((total / step.max(1e-6)).ceil() as usize).max(8);
        let mut samples = Vec::with_capacity(n + 1);
        let mut seg = 0;
        for i in 0..=n {
            let s = total * i as f64 / n as f64;
            while seg + 2 < cum.len() && cum[seg + 1] < s {
                seg += 1;
            }
            let len = cum[seg + 1] - cum[seg];
            let t = if len > 0.0 { ((s - cum[seg]) / len).clamp(0.0, 1.0) } else { 0.0 };
            let p = pts[seg] + (pts[seg + 1] - pts[seg]) * t;
            samples.push(Sample { p, tangent: (pts[seg + 1] - pts[seg]).normalize(), s });
        }
        // Smooth tangents: central differences (keeps curves smooth, corners stay crisp enough).
        let mut path = Path { samples };
        path.recompute_tangents();
        path
    }

    fn recompute_tangents(&mut self) {
        let n = self.samples.len();
        let pts: Vec<V2> = self.samples.iter().map(|s| s.p).collect();
        for i in 0..n {
            let a = pts[i.saturating_sub(1)];
            let b = pts[(i + 1).min(n - 1)];
            let d = b - a;
            if d.norm() > 1e-12 {
                self.samples[i].tangent = d.normalize();
            }
        }
    }

    pub fn length(&self) -> f64 {
        self.samples.last().map_or(0.0, |s| s.s)
    }

    /// Interpolated sample at arc length `s` (clamped).
    pub fn at(&self, s: f64) -> Sample {
        let s = s.clamp(0.0, self.length());
        let i = self.samples.partition_point(|x| x.s < s).clamp(1, self.samples.len() - 1);
        let (a, b) = (self.samples[i - 1], self.samples[i]);
        let t = if b.s > a.s { (s - a.s) / (b.s - a.s) } else { 0.0 };
        let tangent = (a.tangent * (1.0 - t) + b.tangent * t).try_normalize(1e-12).unwrap_or(a.tangent);
        Sample { p: a.p + (b.p - a.p) * t, tangent, s }
    }

    /// The part between arc lengths `s0` and `s1`, keeping the original sample spacing.
    pub fn slice(&self, s0: f64, s1: f64) -> Path {
        if self.samples.len() < 2 || s1 <= s0 {
            return Path::default();
        }
        let mut out = vec![self.at(s0)];
        out.extend(self.samples.iter().filter(|x| x.s > s0 && x.s < s1).copied());
        out.push(self.at(s1));
        Path { samples: out }
    }

    /// Displaces every sample sideways by `amplitude · sin(2π s / wavelength)`, easing in and
    /// out over one wavelength so the ends stay on the original line.
    pub fn wavy(&self, amplitude: f64, wavelength: f64) -> Path {
        let total = self.length();
        if wavelength <= 0.0 || total <= 0.0 {
            return self.clone();
        }
        let dense = Path::polyline(&self.samples.iter().map(|s| s.p).collect::<Vec<_>>(), wavelength / 16.0);
        let pts: Vec<V2> = dense
            .samples
            .iter()
            .map(|x| {
                let ease = (x.s / wavelength).min((total - x.s) / wavelength).clamp(0.0, 1.0);
                x.p + x.normal() * (amplitude * ease * (std::f64::consts::TAU * x.s / wavelength).sin())
            })
            .collect();
        Path::polyline(&pts, wavelength / 16.0)
    }
}

/// `(start, end)` arc-length intervals of dashes along a curve of length `total`, centred so the
/// pattern looks even at both ends.
pub fn dash_intervals(total: f64, on: f64, off: f64) -> Vec<(f64, f64)> {
    if on <= 0.0 || total <= 0.0 {
        return vec![(0.0, total)];
    }
    let period = on + off.max(0.0);
    let count = ((total + off) / period).floor().max(1.0);
    let used = count * period - off;
    let start = (total - used).max(0.0) / 2.0;
    (0..count as usize)
        .map(|i| {
            let a = start + i as f64 * period;
            (a, (a + on).min(total))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn straight_path_has_exact_length() {
        let p = Path::bezier(&[V2::new(0.0, 0.0), V2::new(30.0, 40.0)], 1.0);
        assert!((p.length() - 50.0).abs() < 1e-9);
        let mid = p.at(25.0);
        assert!((mid.p - V2::new(15.0, 20.0)).norm() < 1e-9);
        assert!((mid.tangent - V2::new(0.6, 0.8)).norm() < 1e-9);
    }

    #[test]
    fn quadratic_bezier_midpoint() {
        let c = [V2::new(0.0, 0.0), V2::new(10.0, 10.0), V2::new(20.0, 0.0)];
        assert_eq!(bezier(&c, 0.5), V2::new(10.0, 5.0));
        let p = Path::bezier(&c, 0.5);
        assert!(p.length() > 20.0 && p.length() < 2.0 * 14.15);
    }

    #[test]
    fn dashes_are_centred_and_inside() {
        let d = dash_intervals(10.0, 2.0, 1.0);
        assert_eq!(d.len(), 3);
        assert!((d[0].0 - (10.0 - 8.0) / 2.0).abs() < 1e-12);
        assert!(d.iter().all(|&(a, b)| a >= 0.0 && b <= 10.0 && b > a));
    }

    #[test]
    fn wavy_keeps_the_ends() {
        let p = Path::bezier(&[V2::new(0.0, 0.0), V2::new(20.0, 0.0)], 0.5).wavy(1.0, 4.0);
        let (first, last) = (p.samples[0].p, p.samples.last().unwrap().p);
        assert!(first.norm() < 1e-9 && (last - V2::new(20.0, 0.0)).norm() < 1e-6);
        assert!(p.samples.iter().any(|s| s.p.y > 0.9));
    }
}
