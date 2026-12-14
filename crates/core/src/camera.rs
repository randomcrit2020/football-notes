//! Broadcast camera: a pinhole with square pixels and no skew, plus optional radial lens
//! distortion (one term).

use nalgebra::{Matrix3, Matrix3x4, Point2, Point3, Rotation3, Vector2, Vector3};
use serde::{Deserialize, Serialize};

use crate::homography::Homography;

/// A camera in the canonical pitch frame. World to camera: `Xc = R (Xw - C)`; camera axes are
/// x right, y down, z forward (OpenCV convention).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Camera {
    /// Focal length in pixels.
    pub focal: f64,
    /// Principal point in pixels.
    #[schemars(with = "[f64; 2]")]
    pub principal: Vector2<f64>,
    /// World-to-camera rotation matrix, 9 numbers in column-major order.
    #[schemars(with = "[f64; 9]")]
    pub rotation: Rotation3<f64>,
    /// Camera centre in metres.
    #[schemars(with = "[f64; 3]")]
    pub center: Point3<f64>,
    /// Radial lens distortion: a ray at normalised radius r (distance from the principal point
    /// over the focal length) lands at r·(1 + k1·r²). Negative bends straight lines near the edges
    /// outwards (barrel); zero is a perfect pinhole.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub k1: f64,
}

fn is_zero(v: &f64) -> bool {
    *v == 0.0
}

/// Closer than this (metres along the optical axis) counts as behind the camera.
pub const NEAR: f64 = 0.1;

impl Camera {
    /// A level camera (no tilt around its axis) at `center` looking at `target`.
    pub fn look_at(center: Point3<f64>, target: Point3<f64>, focal: f64, principal: Vector2<f64>) -> Camera {
        let forward = (target - center).normalize();
        let right = forward.cross(&Vector3::z()).normalize();
        let down = forward.cross(&right);
        let rotation = Rotation3::from_matrix_unchecked(Matrix3::from_rows(&[right.transpose(), down.transpose(), forward.transpose()]));
        Camera { focal, principal, rotation, center, k1: 0.0 }
    }

    /// Normalised image coordinates (before distortion) to pixels.
    fn distort(&self, x: f64, y: f64) -> Point2<f64> {
        let s = 1.0 + self.k1 * (x * x + y * y);
        Point2::new(self.focal * x * s + self.principal.x, self.focal * y * s + self.principal.y)
    }

    /// Pixels to normalised image coordinates, undoing the distortion.
    fn undistort(&self, px: Point2<f64>) -> (f64, f64) {
        let (xd, yd) = ((px.x - self.principal.x) / self.focal, (px.y - self.principal.y) / self.focal);
        if self.k1 == 0.0 {
            return (xd, yd);
        }
        let (mut x, mut y) = (xd, yd);
        for _ in 0..12 {
            let s = 1.0 + self.k1 * (x * x + y * y);
            let (nx, ny) = (xd / s, yd / s);
            let done = (nx - x).abs() + (ny - y).abs() < 1e-10;
            (x, y) = (nx, ny);
            if done {
                break;
            }
        }
        (x, y)
    }

    /// The pinhole part only (no distortion).
    pub fn intrinsics(&self) -> Matrix3<f64> {
        Matrix3::new(self.focal, 0.0, self.principal.x, 0.0, self.focal, self.principal.y, 0.0, 0.0, 1.0)
    }

    pub fn to_camera(&self, w: &Point3<f64>) -> Vector3<f64> {
        self.rotation * (w - self.center)
    }

    /// Image position of a world point, or `None` when it is behind the camera.
    pub fn project(&self, w: &Point3<f64>) -> Option<Point2<f64>> {
        let c = self.to_camera(w);
        (c.z > NEAR).then(|| self.distort(c.x / c.z, c.y / c.z))
    }

    /// Projects the part of segment `a`–`b` that lies in front of the camera.
    pub fn project_segment(&self, a: &Point3<f64>, b: &Point3<f64>) -> Option<(Point2<f64>, Point2<f64>)> {
        let (ca, cb) = (self.to_camera(a), self.to_camera(b));
        let (a, b) = match (ca.z > NEAR, cb.z > NEAR) {
            (true, true) => (*a, *b),
            (false, false) => return None,
            (front_a, _) => {
                let t = (NEAR * 1.01 - ca.z) / (cb.z - ca.z);
                let cut = a + (b - a) * t;
                if front_a { (*a, cut) } else { (cut, *b) }
            }
        };
        Some((self.project(&a)?, self.project(&b)?))
    }

    /// The 3×4 projection matrix `K R [I | -C]` (the pinhole part: no distortion).
    pub fn projection_matrix(&self) -> Matrix3x4<f64> {
        let rt = self.rotation.matrix();
        let t = -(rt * self.center.coords);
        let mut ext = Matrix3x4::zeros();
        ext.fixed_view_mut::<3, 3>(0, 0).copy_from(rt);
        ext.set_column(3, &t);
        self.intrinsics() * ext
    }

    /// Homography from the grass (z = 0) to the image (the pinhole part: no distortion).
    pub fn ground_homography(&self) -> Homography {
        let p = self.projection_matrix();
        Homography(Matrix3::from_columns(&[p.column(0).into_owned(), p.column(1).into_owned(), p.column(3).into_owned()]))
    }

    /// Where the image point `px` meets the plane z = `height`, if the ray goes that way.
    pub fn unproject_to_height(&self, px: Point2<f64>, height: f64) -> Option<Point3<f64>> {
        let (x, y) = self.undistort(px);
        let d_cam = Vector3::new(x, y, 1.0);
        let d = self.rotation.inverse() * d_cam;
        if d.z.abs() < 1e-12 {
            return None;
        }
        let t = (height - self.center.z) / d.z;
        (t > 0.0).then(|| self.center + d * t)
    }

    /// Initial camera from a ground homography, assuming square pixels and a known principal
    /// point (Hartley & Zisserman, algorithm 8.2 and example 8.1, with the closed form for a single
    /// focal length).
    pub fn from_ground_homography(h: &Homography, principal: Vector2<f64>, image_size: (f64, f64)) -> Option<Camera> {
        // Work in normalized pixels around the principal point for conditioning.
        let s = 1.0 / image_size.0.max(image_size.1);
        let t = Matrix3::new(s, 0.0, -s * principal.x, 0.0, s, -s * principal.y, 0.0, 0.0, 1.0);
        let hn = t * h.0;
        let (h11, h21, h31) = (hn[(0, 0)], hn[(1, 0)], hn[(2, 0)]);
        let (h12, h22, h32) = (hn[(0, 1)], hn[(1, 1)], hn[(2, 1)]);
        // Unknown u = 1/f²: h1ᵀωh2 = 0 and h1ᵀωh1 = h2ᵀωh2 with ω = diag(u, u, 1).
        let (a1, b1) = (h11 * h12 + h21 * h22, -(h31 * h32));
        let (a2, b2) = (h11 * h11 + h21 * h21 - h12 * h12 - h22 * h22, -(h31 * h31 - h32 * h32));
        let u = (a1 * b1 + a2 * b2) / (a1 * a1 + a2 * a2);
        if !(u.is_finite() && u > 0.0) {
            return None;
        }
        Camera::from_ground_homography_with_focal(h, principal, image_size, 1.0 / (u.sqrt() * s))
    }

    /// Like [`Camera::from_ground_homography`] with the focal length (pixels) given, for when the
    /// closed form fails on few or noisy points.
    pub fn from_ground_homography_with_focal(h: &Homography, principal: Vector2<f64>, image_size: (f64, f64), focal: f64) -> Option<Camera> {
        let s = 1.0 / image_size.0.max(image_size.1);
        let t = Matrix3::new(s, 0.0, -s * principal.x, 0.0, s, -s * principal.y, 0.0, 0.0, 1.0);
        let hn = t * h.0;
        let f_norm = focal * s;
        let k_inv = Matrix3::new(1.0 / f_norm, 0.0, 0.0, 0.0, 1.0 / f_norm, 0.0, 0.0, 0.0, 1.0);
        let m = k_inv * hn;
        // A homography's overall sign is arbitrary; one sign puts the camera above the grass with
        // the pitch in front of it, the other mirrors it underground. Keep the first.
        let cam = Camera::pose_from_normalized(&m, principal, focal)?;
        if cam.center.z >= 0.0 { Some(cam) } else { Camera::pose_from_normalized(&-m, principal, focal) }
    }

    /// Rotation and centre from `K⁻¹ H` (columns r0·λ, r1·λ, t·λ), orthonormalizing the rotation.
    fn pose_from_normalized(m: &Matrix3<f64>, principal: Vector2<f64>, focal: f64) -> Option<Camera> {
        let l1 = 1.0 / m.column(0).norm();
        let l2 = 1.0 / m.column(1).norm();
        let r0 = m.column(0) * l1;
        let r1 = m.column(1) * l2;
        let r2 = r0.cross(&r1);
        let r = Matrix3::from_columns(&[r0, r1, r2]);
        let svd = r.svd(true, true);
        let (u_m, v_t) = (svd.u?, svd.v_t?);
        let mut rot = u_m * v_t;
        if rot.determinant() < 0.0 {
            let mut u_fix = u_m;
            u_fix.column_mut(2).neg_mut();
            rot = u_fix * v_t;
        }
        let tvec = m.column(2) * (l1 * l2).sqrt();
        let rotation = Rotation3::from_matrix_unchecked(rot);
        let center = Point3::from(-(rotation.inverse() * tvec));
        let cam = Camera { focal, principal, rotation, center, k1: 0.0 };
        cam.center.coords.iter().all(|v| v.is_finite()).then_some(cam)
    }

    /// RMS reprojection error in pixels over world/image correspondences.
    pub fn rms_error(&self, world: &[Point3<f64>], image: &[Point2<f64>]) -> f64 {
        let sum: f64 = world.iter().zip(image).map(|(w, i)| self.project(w).map_or(f64::INFINITY, |p| (p - i).norm_squared())).sum();
        (sum / world.len().max(1) as f64).sqrt()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A main-camera-like setup: high on the near side, looking at the left penalty area.
    pub(crate) fn broadcast_camera() -> Camera {
        Camera::look_at(Point3::new(-5.0, -60.0, 22.0), Point3::new(-35.0, 5.0, 0.0), 2100.0, Vector2::new(960.0, 540.0))
    }

    #[test]
    fn near_touchline_projects_below_far_touchline() {
        let cam = broadcast_camera();
        let near = cam.project(&Point3::new(-35.0, -34.0, 0.0)).unwrap();
        let far = cam.project(&Point3::new(-35.0, 34.0, 0.0)).unwrap();
        assert!(near.y > far.y, "near {near} far {far}");
    }

    #[test]
    fn homography_initialization_recovers_the_camera() {
        let cam = broadcast_camera();
        let h = cam.ground_homography();
        let est = Camera::from_ground_homography(&h, cam.principal, (1920.0, 1080.0)).unwrap();
        assert!((est.focal - cam.focal).abs() < 1e-6 * cam.focal, "{} vs {}", est.focal, cam.focal);
        assert!((est.center - cam.center).norm() < 1e-6, "{} vs {}", est.center, cam.center);
    }

    #[test]
    fn distortion_round_trips_and_bends_the_edges() {
        let cam = Camera { k1: -0.3, ..broadcast_camera() };
        let w = Point3::new(-50.0, 20.0, 0.0);
        let px = cam.project(&w).unwrap();
        let back = cam.unproject_to_height(px, 0.0).unwrap();
        assert!((back - w).norm() < 1e-6, "{back}");
        // Barrel: a point off-centre is drawn nearer the centre than the pinhole puts it.
        let pin = broadcast_camera().project(&w).unwrap();
        assert!((px - Point2::new(960.0, 540.0)).norm() < (pin - Point2::new(960.0, 540.0)).norm());
    }

    #[test]
    fn unproject_inverts_project() {
        let cam = broadcast_camera();
        let w = Point3::new(-40.0, 10.0, 0.0);
        let back = cam.unproject_to_height(cam.project(&w).unwrap(), 0.0).unwrap();
        assert!((back - w).norm() < 1e-9);
    }
}
