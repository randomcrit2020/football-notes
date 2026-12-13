//! Pixel colour maths shared by the grass key and team assignment: HSV, CIE Lab, CIEDE2000.

/// Hue in degrees (0..360), saturation and value in 0..1.
pub fn hsv([r, g, b]: [u8; 3]) -> [f32; 3] {
    let (r, g, b) = (r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let hue = if d < 1e-6 {
        0.0
    } else if max == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    let sat = if max > 0.0 { d / max } else { 0.0 };
    [hue, sat, max]
}

/// sRGB (D65) to CIE L*a*b*.
pub fn lab([r, g, b]: [u8; 3]) -> [f32; 3] {
    let lin = |c: u8| {
        let c = c as f32 / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    let (r, g, b) = (lin(r), lin(g), lin(b));
    let x = (0.4124 * r + 0.3576 * g + 0.1805 * b) / 0.95047;
    let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    let z = (0.0193 * r + 0.1192 * g + 0.9505 * b) / 1.08883;
    let f = |t: f32| if t > 0.008856 { t.cbrt() } else { 7.787 * t + 16.0 / 116.0 };
    let (fx, fy, fz) = (f(x), f(y), f(z));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

/// CIE L*a*b* back to sRGB (clamped).
pub fn lab_to_rgb([l, a, b]: [f32; 3]) -> [u8; 3] {
    let fy = (l + 16.0) / 116.0;
    let (fx, fz) = (fy + a / 500.0, fy - b / 200.0);
    let inv = |t: f32| if t.powi(3) > 0.008856 { t.powi(3) } else { (t - 16.0 / 116.0) / 7.787 };
    let (x, y, z) = (inv(fx) * 0.95047, inv(fy), inv(fz) * 1.08883);
    let r = 3.2406 * x - 1.5372 * y - 0.4986 * z;
    let g = -0.9689 * x + 1.8758 * y + 0.0415 * z;
    let bl = 0.0557 * x - 0.2040 * y + 1.0570 * z;
    let enc = |c: f32| {
        let c = c.clamp(0.0, 1.0);
        let s = if c <= 0.0031308 { 12.92 * c } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
        (s * 255.0).round() as u8
    };
    [enc(r), enc(g), enc(bl)]
}

/// CIEDE2000 colour difference (kL = kC = kH = 1).
pub fn delta_e2000(c1: [f32; 3], c2: [f32; 3]) -> f32 {
    let (l1, a1, b1) = (c1[0] as f64, c1[1] as f64, c1[2] as f64);
    let (l2, a2, b2) = (c2[0] as f64, c2[1] as f64, c2[2] as f64);
    let cb = ((a1 * a1 + b1 * b1).sqrt() + (a2 * a2 + b2 * b2).sqrt()) / 2.0;
    let g = 0.5 * (1.0 - (cb.powi(7) / (cb.powi(7) + 25f64.powi(7))).sqrt());
    let (a1p, a2p) = (a1 * (1.0 + g), a2 * (1.0 + g));
    let (c1p, c2p) = ((a1p * a1p + b1 * b1).sqrt(), (a2p * a2p + b2 * b2).sqrt());
    let hp = |b: f64, a: f64| if b == 0.0 && a == 0.0 { 0.0 } else { b.atan2(a).to_degrees().rem_euclid(360.0) };
    let (h1p, h2p) = (hp(b1, a1p), hp(b2, a2p));
    let dl = l2 - l1;
    let dc = c2p - c1p;
    let dh = if c1p * c2p == 0.0 {
        0.0
    } else if (h2p - h1p).abs() <= 180.0 {
        h2p - h1p
    } else if h2p - h1p > 180.0 {
        h2p - h1p - 360.0
    } else {
        h2p - h1p + 360.0
    };
    let dhh = 2.0 * (c1p * c2p).sqrt() * (dh.to_radians() / 2.0).sin();
    let lb = (l1 + l2) / 2.0;
    let cbp = (c1p + c2p) / 2.0;
    let hbp = if c1p * c2p == 0.0 {
        h1p + h2p
    } else if (h1p - h2p).abs() <= 180.0 {
        (h1p + h2p) / 2.0
    } else if h1p + h2p < 360.0 {
        (h1p + h2p + 360.0) / 2.0
    } else {
        (h1p + h2p - 360.0) / 2.0
    };
    let t = 1.0 - 0.17 * (hbp - 30.0).to_radians().cos() + 0.24 * (2.0 * hbp).to_radians().cos()
        + 0.32 * (3.0 * hbp + 6.0).to_radians().cos()
        - 0.20 * (4.0 * hbp - 63.0).to_radians().cos();
    let dtheta = 30.0 * (-((hbp - 275.0) / 25.0).powi(2)).exp();
    let rc = 2.0 * (cbp.powi(7) / (cbp.powi(7) + 25f64.powi(7))).sqrt();
    let sl = 1.0 + 0.015 * (lb - 50.0).powi(2) / (20.0 + (lb - 50.0).powi(2)).sqrt();
    let sc = 1.0 + 0.045 * cbp;
    let sh = 1.0 + 0.015 * cbp * t;
    let rt = -(2.0 * dtheta).to_radians().sin() * rc;
    let (x, y, z) = (dl / sl, dc / sc, dhh / sh);
    (x * x + y * y + z * z + rt * y * z).sqrt() as f32
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The grass colour of one frame, learned from its pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grass {
    /// Median hue, saturation and value of the grass.
    pub hsv: [f32; 3],
}

impl Grass {
    /// Learns the grass colour from HSV pixels (only those where `consider` is true). `None`
    /// when fewer than 2% of the pixels are green.
    pub fn learn(hsv: &[[f32; 3]], consider: impl Fn(usize) -> bool) -> Option<Grass> {
        let mut hist = [[0u32; 256]; 3];
        let mut n = 0u32;
        for (i, c) in hsv.iter().enumerate() {
            if consider(i) && (45.0..=175.0).contains(&c[0]) && c[1] > 0.15 && c[2] > 0.1 {
                hist[0][((c[0] / 360.0 * 255.0) as usize).min(255)] += 1;
                hist[1][((c[1] * 255.0) as usize).min(255)] += 1;
                hist[2][((c[2] * 255.0) as usize).min(255)] += 1;
                n += 1;
            }
        }
        if (n as usize) < hsv.len() / 50 {
            return None;
        }
        let median = |h: &[u32; 256]| {
            let mut acc = 0;
            for (i, c) in h.iter().enumerate() {
                acc += c;
                if acc * 2 >= n {
                    return (i as f32 + 0.5) / 255.0;
                }
            }
            1.0
        };
        Some(Grass { hsv: [median(&hist[0]) * 360.0, median(&hist[1]), median(&hist[2])] })
    }

    /// 1 for the grass colour (sunlit and shaded stripes, player shadows), 0 for anything else.
    /// CIELAB lightness (0–100) of the grass colour.
    pub fn lightness(&self) -> f32 {
        let [h, s, v] = self.hsv;
        let c = v * s;
        let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
        let (r, g, b) = match (h / 60.0) as u32 % 6 {
            0 => (c, x, 0.0),
            1 => (x, c, 0.0),
            2 => (0.0, c, x),
            3 => (0.0, x, c),
            4 => (x, 0.0, c),
            _ => (c, 0.0, x),
        };
        let m = v - c;
        let to8 = |u: f32| ((u + m) * 255.0).round().clamp(0.0, 255.0) as u8;
        lab([to8(r), to8(g), to8(b)])[0]
    }

    pub fn likeness(&self, c: [f32; 3]) -> f32 {
        let g = self.hsv;
        let dh = (c[0] - g[0]).abs();
        let dh = dh.min(360.0 - dh);
        let hue = 1.0 - smoothstep(20.0, 32.0, dh);
        let sat = smoothstep(0.30 * g[1], 0.50 * g[1], c[1]);
        let val = smoothstep(0.22 * g[2], 0.38 * g[2], c[2]) * (1.0 - smoothstep(1.6 * g[2], 2.0 * g[2], c[2]));
        hue * sat * val
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ciede2000_reference_pairs() {
        // Sharma, Wu & Dalal (2005) test data, pairs 1, 7 and 17.
        let cases = [
            ([50.0, 2.6772, -79.7751], [50.0, 0.0, -82.7485], 2.0425),
            ([50.0, 0.0, 0.0], [50.0, -1.0, 2.0], 2.3669),
            ([50.0, 2.5, 0.0], [73.0, 25.0, -18.0], 27.1492),
        ];
        for (a, b, want) in cases {
            assert!((delta_e2000(a, b) - want).abs() < 1e-3, "{a:?} {b:?}: {} vs {want}", delta_e2000(a, b));
        }
    }

    #[test]
    fn lab_round_trip() {
        for c in [[255, 255, 255], [10, 120, 200], [200, 30, 40], [0, 0, 0]] {
            let back = lab_to_rgb(lab(c));
            for k in 0..3 {
                assert!((back[k] as i32 - c[k] as i32).abs() <= 1, "{c:?} -> {back:?}");
            }
        }
    }
}
