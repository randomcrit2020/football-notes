//! Three box-blur passes approximating a Gaussian, on premultiplied RGBA.

use tiny_skia::Pixmap;

/// Blurs in place with standard deviation about `sigma` pixels.
pub fn gaussian_approx(pm: &mut Pixmap, sigma: f64) {
    // Three boxes of width w give variance 3(w²-1)/12.
    let w = (4.0 * sigma * sigma + 1.0).sqrt();
    let r = ((w - 1.0) / 2.0).round().max(1.0) as usize;
    let (width, height) = (pm.width() as usize, pm.height() as usize);
    let data = pm.data_mut();
    let mut tmp = vec![0u8; data.len()];
    for _ in 0..3 {
        box_pass(data, &mut tmp, width, height, r, true);
        box_pass(&tmp, data, width, height, r, false);
    }
}

/// One box pass along rows (`horizontal`) or columns, edges clamped.
fn box_pass(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize, horizontal: bool) {
    let (lines, len) = if horizontal { (h, w) } else { (w, h) };
    let idx = |line: usize, i: usize| if horizontal { (line * w + i) * 4 } else { (i * w + line) * 4 };
    let norm = 1.0 / (2 * r + 1) as f32;
    for line in 0..lines {
        let mut acc = [0f32; 4];
        let at = |i: isize| idx(line, i.clamp(0, len as isize - 1) as usize);
        for i in -(r as isize)..=(r as isize) {
            let p = at(i);
            for c in 0..4 {
                acc[c] += src[p + c] as f32;
            }
        }
        for i in 0..len {
            let d = idx(line, i);
            for c in 0..4 {
                dst[d + c] = (acc[c] * norm).round().clamp(0.0, 255.0) as u8;
            }
            let (add, sub) = (at(i as isize + r as isize + 1), at(i as isize - r as isize));
            for c in 0..4 {
                acc[c] += src[add + c] as f32 - src[sub + c] as f32;
            }
        }
    }
}
