//! A small dense Levenberg–Marquardt solver with a numeric Jacobian, enough for camera fits
//! (a handful of parameters, a few hundred residuals).

use nalgebra::{DMatrix, DVector};

#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub max_iterations: usize,
    /// Stop when the relative cost decrease falls below this.
    pub ftol: f64,
    /// Relative step for the central-difference Jacobian.
    pub diff_step: f64,
}

impl Default for Options {
    fn default() -> Self {
        Options { max_iterations: 200, ftol: 1e-10, diff_step: 1e-6 }
    }
}

#[derive(Clone, Debug)]
pub struct Solution {
    pub x: DVector<f64>,
    /// Sum of squared residuals at `x`.
    pub cost: f64,
    pub iterations: usize,
}

/// Minimizes `‖residuals(x)‖²` from `x0`. Non-finite residuals count as an infinite cost, so the
/// solver steps back from them.
pub fn minimize(residuals: impl Fn(&DVector<f64>) -> DVector<f64>, x0: DVector<f64>, opts: Options) -> Solution {
    let cost_of = |r: &DVector<f64>| if r.iter().all(|v| v.is_finite()) { r.norm_squared() } else { f64::INFINITY };
    let mut x = x0;
    let mut r = residuals(&x);
    let mut cost = cost_of(&r);
    let mut lambda = 1e-3;
    let mut iterations = 0;
    if !cost.is_finite() {
        return Solution { x, cost, iterations };
    }
    while iterations < opts.max_iterations {
        iterations += 1;
        let j = jacobian(&residuals, &x, r.len(), opts.diff_step);
        let jtj = j.transpose() * &j;
        let jtr = j.transpose() * &r;
        let mut improved = false;
        for _ in 0..12 {
            let mut a = jtj.clone();
            for i in 0..a.nrows() {
                a[(i, i)] += lambda * jtj[(i, i)].max(1e-12);
            }
            let Some(chol) = a.cholesky() else {
                lambda *= 10.0;
                continue;
            };
            let step = chol.solve(&(-&jtr));
            let x_new = &x + &step;
            let r_new = residuals(&x_new);
            let cost_new = cost_of(&r_new);
            if cost_new < cost {
                let rel = (cost - cost_new) / cost.max(1e-300);
                x = x_new;
                r = r_new;
                cost = cost_new;
                lambda = (lambda / 10.0).max(1e-12);
                improved = true;
                if rel < opts.ftol {
                    return Solution { x, cost, iterations };
                }
                break;
            }
            lambda *= 10.0;
        }
        if !improved {
            break;
        }
    }
    Solution { x, cost, iterations }
}

fn jacobian(f: &impl Fn(&DVector<f64>) -> DVector<f64>, x: &DVector<f64>, m: usize, rel_step: f64) -> DMatrix<f64> {
    let mut j = DMatrix::zeros(m, x.len());
    for k in 0..x.len() {
        let h = rel_step * x[k].abs().max(1.0);
        let mut xp = x.clone();
        let mut xm = x.clone();
        xp[k] += h;
        xm[k] -= h;
        let d = (f(&xp) - f(&xm)) / (2.0 * h);
        for i in 0..m {
            j[(i, k)] = if d[i].is_finite() { d[i] } else { 0.0 };
        }
    }
    j
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits_an_exponential() {
        // y = a * exp(b t)
        let ts: Vec<f64> = (0..20).map(|i| i as f64 * 0.1).collect();
        let ys: Vec<f64> = ts.iter().map(|t| 2.5 * (0.8 * t).exp()).collect();
        let res = |p: &DVector<f64>| DVector::from_iterator(ts.len(), ts.iter().zip(&ys).map(|(t, y)| p[0] * (p[1] * t).exp() - y));
        let sol = minimize(res, DVector::from_vec(vec![1.0, 0.1]), Options::default());
        assert!((sol.x[0] - 2.5).abs() < 1e-6 && (sol.x[1] - 0.8).abs() < 1e-6, "{:?}", sol.x);
    }
}
