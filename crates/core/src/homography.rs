//! Plane-to-image homographies: normalized DLT, RANSAC, application.

use nalgebra::{DMatrix, Matrix3, Point2, SymmetricEigen, Vector3};
use serde::{Deserialize, Serialize};

/// Maps plane points (x, y) to image pixels.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Homography(pub Matrix3<f64>);

impl Homography {
    pub fn apply(&self, p: Point2<f64>) -> Option<Point2<f64>> {
        let v = self.0 * Vector3::new(p.x, p.y, 1.0);
        (v.z.abs() > 1e-12).then(|| Point2::new(v.x / v.z, v.y / v.z))
    }

    pub fn inverse(&self) -> Option<Homography> {
        self.0.try_inverse().map(Homography)
    }

    /// Least-squares fit (normalized DLT) through all correspondences; needs at least 4.
    pub fn fit(src: &[Point2<f64>], dst: &[Point2<f64>]) -> Option<Homography> {
        if src.len() < 4 || src.len() != dst.len() {
            return None;
        }
        let (ts, ns) = normalize(src);
        let (td, nd) = normalize(dst);
        let mut a = DMatrix::<f64>::zeros(2 * src.len(), 9);
        for (i, (s, d)) in ns.iter().zip(&nd).enumerate() {
            let (x, y, u, v) = (s.x, s.y, d.x, d.y);
            a.row_mut(2 * i).copy_from_slice(&[-x, -y, -1.0, 0.0, 0.0, 0.0, u * x, u * y, u]);
            a.row_mut(2 * i + 1).copy_from_slice(&[0.0, 0.0, 0.0, -x, -y, -1.0, v * x, v * y, v]);
        }
        let ata = a.transpose() * &a;
        let eig = SymmetricEigen::new(ata);
        let (min_i, _) = eig.eigenvalues.iter().enumerate().min_by(|a, b| a.1.total_cmp(b.1))?;
        let h = eig.eigenvectors.column(min_i);
        let hn = Matrix3::new(h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7], h[8]);
        let m = td.try_inverse()? * hn * ts;
        if !m.iter().all(|v| v.is_finite()) || m[(2, 2)].abs() < 1e-15 {
            return None;
        }
        Some(Homography(m / m[(2, 2)]))
    }

    /// RANSAC with a reprojection threshold in destination units, then a refit on the inliers.
    /// Deterministic (fixed-seed sampling). Returns the homography and the inlier mask.
    pub fn fit_ransac(src: &[Point2<f64>], dst: &[Point2<f64>], threshold: f64) -> Option<(Homography, Vec<bool>)> {
        let n = src.len();
        if n < 4 || n != dst.len() {
            return None;
        }
        let mut rng = SplitMix64(0x5eed_f00d);
        let mut best: Option<Vec<bool>> = None;
        let mut best_count = 0usize;
        let iterations = if n <= 7 { 200 } else { 2000 };
        for _ in 0..iterations {
            let idx = rng.sample4(n);
            let s: Vec<_> = idx.iter().map(|&i| src[i]).collect();
            let d: Vec<_> = idx.iter().map(|&i| dst[i]).collect();
            if collinear3(&s) || collinear3(&d) {
                continue;
            }
            let Some(h) = Homography::fit(&s, &d) else { continue };
            let mask = inliers(&h, src, dst, threshold);
            let count = mask.iter().filter(|&&m| m).count();
            if count > best_count {
                best_count = count;
                best = Some(mask);
                if count == n {
                    break;
                }
            }
        }
        let mask = best?;
        let (s, d): (Vec<_>, Vec<_>) = src.iter().zip(dst).zip(&mask).filter(|(_, m)| **m).map(|((s, d), _)| (*s, *d)).unzip();
        let h = Homography::fit(&s, &d)?;
        let mask = inliers(&h, src, dst, threshold);
        (mask.iter().filter(|&&m| m).count() >= 4).then_some((h, mask))
    }

    /// Root-mean-square reprojection error in destination units.
    pub fn rms_error(&self, src: &[Point2<f64>], dst: &[Point2<f64>]) -> f64 {
        let mut sum = 0.0;
        for (s, d) in src.iter().zip(dst) {
            sum += self.apply(*s).map_or(f64::INFINITY, |p| (p - d).norm_squared());
        }
        (sum / src.len().max(1) as f64).sqrt()
    }
}

fn inliers(h: &Homography, src: &[Point2<f64>], dst: &[Point2<f64>], threshold: f64) -> Vec<bool> {
    src.iter().zip(dst).map(|(s, d)| h.apply(*s).is_some_and(|p| (p - d).norm() <= threshold)).collect()
}

/// Hartley normalization: centroid to the origin, mean distance sqrt(2).
fn normalize(pts: &[Point2<f64>]) -> (Matrix3<f64>, Vec<Point2<f64>>) {
    let n = pts.len() as f64;
    let (cx, cy) = pts.iter().fold((0.0, 0.0), |(x, y), p| (x + p.x / n, y + p.y / n));
    let mean_d = pts.iter().map(|p| ((p.x - cx).powi(2) + (p.y - cy).powi(2)).sqrt()).sum::<f64>() / n;
    let s = if mean_d > 1e-12 { std::f64::consts::SQRT_2 / mean_d } else { 1.0 };
    let t = Matrix3::new(s, 0.0, -s * cx, 0.0, s, -s * cy, 0.0, 0.0, 1.0);
    (t, pts.iter().map(|p| Point2::new(s * (p.x - cx), s * (p.y - cy))).collect())
}

fn collinear3(p: &[Point2<f64>]) -> bool {
    let area = |a: Point2<f64>, b: Point2<f64>, c: Point2<f64>| ((b - a).perp(&(c - a))).abs();
    let scale = p.iter().map(|q| q.coords.norm()).fold(1.0, f64::max);
    let eps = 1e-9 * scale * scale;
    for i in 0..4 {
        for j in i + 1..4 {
            for k in j + 1..4 {
                if area(p[i], p[j], p[k]) <= eps {
                    return true;
                }
            }
        }
    }
    false
}

/// Small deterministic PRNG so calibration results are reproducible.
struct SplitMix64(u64);

impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn sample4(&mut self, n: usize) -> [usize; 4] {
        let mut out = [usize::MAX; 4];
        let mut k = 0;
        while k < 4 {
            let v = (self.next() % n as u64) as usize;
            if !out[..k].contains(&v) {
                out[k] = v;
                k += 1;
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn truth() -> Homography {
        Homography(Matrix3::new(12.0, 3.0, 960.0, -0.5, -4.0, 540.0, 0.001, 0.004, 1.0))
    }

    fn grid() -> Vec<Point2<f64>> {
        let mut v = Vec::new();
        for x in [-50.0, -30.0, -10.0, 10.0, 35.0] {
            for y in [-30.0, 0.0, 25.0] {
                v.push(Point2::new(x, y));
            }
        }
        v
    }

    #[test]
    fn fit_recovers_exact_homography() {
        let src = grid();
        let dst: Vec<_> = src.iter().map(|p| truth().apply(*p).unwrap()).collect();
        let h = Homography::fit(&src, &dst).unwrap();
        assert!(h.rms_error(&src, &dst) < 1e-6);
    }

    #[test]
    fn ransac_rejects_outliers() {
        let src = grid();
        let mut dst: Vec<_> = src.iter().map(|p| truth().apply(*p).unwrap()).collect();
        dst[2].x += 80.0;
        dst[7].y -= 120.0;
        let (h, mask) = Homography::fit_ransac(&src, &dst, 3.0).unwrap();
        assert!(!mask[2] && !mask[7]);
        assert_eq!(mask.iter().filter(|&&m| m).count(), src.len() - 2);
        let (s, d): (Vec<_>, Vec<_>) = src.iter().zip(&dst).zip(&mask).filter(|(_, m)| **m).map(|((s, d), _)| (*s, *d)).unzip();
        assert!(h.rms_error(&s, &d) < 1e-6);
    }
}
