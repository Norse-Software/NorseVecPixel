//! Closed-form matting (the "High quality" choice of Select and Mask).
//!
//! Written from Levin, Lischinski and Weiss, "A Closed-Form Solution to Natural Image Matting"
//! (IEEE PAMI 30(2), 2008). In every 3 x 3 window `w_k` alpha is taken to be a linear function of
//! the colour; eliminating the linear coefficients leaves the quadratic cost `a^T L a` with the
//! MATTING LAPLACIAN
//!
//! `L_ij = sum over windows k holding i and j of
//!          d_ij - (1 + (I_i - m_k)^T (S_k + eps / 9 I3)^-1 (I_j - m_k)) / 9`
//!
//! (`m_k`, `S_k` = mean and covariance of the window's colours). The known pixels of the trimap
//! are HARD constraints: only the unknown pixels `U` are solved, from
//!
//! `(L_UU + g I) a_U = -L_UK a_K + g a0`
//!
//! where `a0` is the fast (guided-filter) matte and `g` a tiny weight that keeps the system
//! positive definite where a part of the band touches no known pixel (it changes nothing
//! measurable elsewhere). The system is never built as a matrix: `L x` is worked out window by
//! window (sum and colour-weighted sum of `x` in the window, then back to the pixels), which is
//! the structure of the paper's equation (12). It is solved by our own conjugate-gradient method
//! with a Jacobi (diagonal) preconditioner (Hestenes and Stiefel 1952; Shewchuk, "An Introduction
//! to the Conjugate Gradient Method Without the Agonizing Pain", 1994).
//!
//! Only windows that hold an unknown pixel take part, so the work follows the size of the band,
//! not of the picture. A band with more than `MAX_UNKNOWN` pixels is solved on a reduced copy
//! (box averages) and brought back with a bilinear step and a colour-guided filter, like the
//! preview path of Select and Mask.
//!
//! Every pixel and every window is a pure function of read-only input, and the dot products of
//! the solver add fixed blocks in a fixed order, so the result does not depend on the number of
//! threads.

#![allow(clippy::needless_range_loop)]

use super::{TRI_BG, TRI_FG, TRI_UNKNOWN, bbox_where, rgb};
use crate::guided::guided_color;
use crate::par::par_chunks_min;

/// The paper's `eps`: regularises the colour covariance of a window (smaller = sharper mattes,
/// slower convergence).
pub const EPS: f64 = 1e-6;
/// Bands with more unknown pixels are solved on a reduced copy.
pub const MAX_UNKNOWN: usize = 750_000;
/// Iteration limit of the solver.
pub const MAX_ITER: usize = 800;
/// The solver stops when the residual is this small relative to the right-hand side.
pub const TOL: f64 = 1e-5;
/// Weight of the pull towards the fast matte.
const GAMMA: f64 = 1e-5;
/// Jobs with fewer items than this run on the calling thread.
const MIN_PAR: usize = 4096;
/// Block length of the dot products (fixed, so the sum order never changes).
const BLOCK: usize = 4096;
const NONE: u32 = u32::MAX;

/// The result of `closed_form_matte`.
#[derive(Clone, Debug)]
pub struct ClosedForm {
    /// Alpha for every pixel of the picture (known pixels exactly 0 or 1).
    pub alpha: Vec<f32>,
    /// Solver iterations used.
    pub iterations: usize,
    /// Final residual relative to the right-hand side.
    pub residual: f64,
    /// Reduction factor (1 = solved at full size).
    pub factor: usize,
}

/// `f(0) .. f(n - 1)` in order, spread over threads.
fn par_vec<T: Send + Default + Clone>(n: usize, f: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let mut out = vec![T::default(); n];
    par_chunks_min(&mut out, 256, MIN_PAR, |first, chunk| {
        for (j, o) in chunk.iter_mut().enumerate() {
            *o = f(first + j);
        }
    });
    out
}

/// Sum of `a_i b_i`, block by block in a fixed order.
fn dot(a: &[f64], b: &[f64]) -> f64 {
    let blocks = a.len().div_ceil(BLOCK);
    let parts = par_vec(blocks, |k| {
        let (s, e) = (k * BLOCK, ((k + 1) * BLOCK).min(a.len()));
        let mut t = 0.0f64;
        for i in s..e {
            t += a[i] * b[i];
        }
        t
    });
    parts.iter().sum()
}

/// One 3 x 3 window that holds an unknown pixel.
#[derive(Clone, Copy, Default)]
struct Win {
    /// Pixel index of the centre.
    centre: usize,
    mean: [f64; 3],
    /// `(S + eps / 9 I)^-1`, symmetric: xx, xy, xz, yy, yz, zz. In f64: the inverse is huge
    /// across the colour line of a window, and f32 rounding there destroys the small values
    /// along it that let alpha jump at a colour edge.
    inv: [f64; 6],
    /// Unknown-index of each of the nine pixels (row by row), `NONE` for known ones.
    slots: [u32; 9],
}

fn mul_sym(m: &[f64; 6], v: [f64; 3]) -> [f64; 3] {
    [
        m[0] * v[0] + m[1] * v[1] + m[2] * v[2],
        m[1] * v[0] + m[3] * v[1] + m[4] * v[2],
        m[2] * v[0] + m[4] * v[1] + m[5] * v[2],
    ]
}

/// Inverse of a symmetric 3 x 3 matrix (xx, xy, xz, yy, yz, zz); `None` when singular.
fn inv_sym(m: [f64; 6]) -> Option<[f64; 6]> {
    let [a, b, c, d, e, f] = m;
    let c00 = d * f - e * e;
    let c01 = c * e - b * f;
    let c02 = b * e - c * d;
    let det = a * c00 + b * c01 + c * c02;
    if !det.is_finite() || det.abs() < 1e-300 {
        return None;
    }
    let c11 = a * f - c * c;
    let c12 = b * c - a * e;
    let c22 = a * d - b * b;
    Some([c00, c01, c02, c11, c12, c22].map(|v| v / det))
}

/// The linear system over the unknown pixels.
struct System<'a> {
    image: &'a [[u8; 4]],
    w: usize,
    unknown: Vec<usize>,
    windows: Vec<Win>,
    /// Per unknown pixel: the windows that hold it.
    member_of: Vec<[u32; 9]>,
    /// Diagonal of `L_UU + g I`.
    diag: Vec<f64>,
}

impl<'a> System<'a> {
    fn offset(&self, m: usize) -> isize {
        (m as isize / 3 - 1) * self.w as isize + (m as isize % 3 - 1)
    }

    fn colour(&self, i: usize) -> [f64; 3] {
        rgb(self.image[i]).map(f64::from)
    }

    fn new(image: &'a [[u8; 4]], trimap: &[u8], w: usize, h: usize) -> Self {
        let unknown: Vec<usize> = (0..w * h).filter(|i| trimap[*i] == TRI_UNKNOWN).collect();
        // Every window (wholly inside the picture) that holds an unknown pixel.
        let mut centres = Vec::with_capacity(unknown.len() * 3);
        for &u in &unknown {
            let (x, y) = (u % w, u / w);
            for cy in y.saturating_sub(1)..=(y + 1) {
                for cx in x.saturating_sub(1)..=(x + 1) {
                    if cx >= 1 && cy >= 1 && cx + 1 < w && cy + 1 < h {
                        centres.push(cy * w + cx);
                    }
                }
            }
        }
        centres.sort_unstable();
        centres.dedup();
        let mut sys = System {
            image,
            w,
            unknown,
            windows: Vec::new(),
            member_of: Vec::new(),
            diag: Vec::new(),
        };
        let windows = par_vec(centres.len(), |k| {
            let c = centres[k];
            let cols: [[f64; 3]; 9] =
                std::array::from_fn(|m| sys.colour((c as isize + sys.offset(m)) as usize));
            let mut mean = [0.0f64; 3];
            for p in &cols {
                for ch in 0..3 {
                    mean[ch] += p[ch] / 9.0;
                }
            }
            let mut cov = [0.0f64; 6];
            for p in &cols {
                let d = [p[0] - mean[0], p[1] - mean[1], p[2] - mean[2]];
                cov[0] += d[0] * d[0];
                cov[1] += d[0] * d[1];
                cov[2] += d[0] * d[2];
                cov[3] += d[1] * d[1];
                cov[4] += d[1] * d[2];
                cov[5] += d[2] * d[2];
            }
            let reg = EPS / 9.0;
            let mut s = cov.map(|v| v / 9.0);
            s[0] += reg;
            s[3] += reg;
            s[5] += reg;
            let inv = inv_sym(s).unwrap_or([0.0; 6]);
            let slots = std::array::from_fn(|m| {
                let i = (c as isize + sys.offset(m)) as usize;
                sys.unknown.binary_search(&i).map_or(NONE, |u| u as u32)
            });
            Win {
                centre: c,
                mean,
                inv,
                slots,
            }
        });
        sys.windows = windows;
        let member_of = par_vec(sys.unknown.len(), |u| {
            let i = sys.unknown[u];
            std::array::from_fn(|m| {
                // The window whose slot m is this pixel has its centre at i - offset(m).
                let c = i as isize - sys.offset(m);
                if c < 0 {
                    return NONE;
                }
                sys.windows
                    .binary_search_by_key(&(c as usize), |win| win.centre)
                    .map_or(NONE, |k| {
                        // A window that does not really hold the pixel (wrapped row) has a
                        // different slot there.
                        if sys.windows[k].slots[m] == u as u32 {
                            k as u32
                        } else {
                            NONE
                        }
                    })
            })
        });
        sys.member_of = member_of;
        let diag = par_vec(sys.unknown.len(), |u| {
            let col = sys.colour(sys.unknown[u]);
            let mut d = GAMMA;
            for &k in &sys.member_of[u] {
                if k == NONE {
                    continue;
                }
                let win = &sys.windows[k as usize];
                let dv = [0, 1, 2].map(|c| col[c] - win.mean[c]);
                let a = mul_sym(&win.inv, dv);
                let q = dv[0] * a[0] + dv[1] * a[1] + dv[2] * a[2];
                d += 1.0 - (1.0 + q) / 9.0;
            }
            d.max(GAMMA)
        });
        sys.diag = diag;
        sys
    }

    /// Per window: `(a, c)` with `a = inv v / 9`, `c = s / 9 - mean . a`, where `s` and `v` are
    /// the plain and colour-weighted sums of `value(slot, pixel)` over the window.
    fn window_terms(&self, value: impl Fn(u32, usize) -> f64 + Sync) -> Vec<[f64; 4]> {
        par_vec(self.windows.len(), |k| {
            let win = &self.windows[k];
            let mean = win.mean;
            let mut s = 0.0f64;
            let mut v = [0.0f64; 3];
            for m in 0..9 {
                let i = (win.centre as isize + self.offset(m)) as usize;
                let x = value(win.slots[m], i);
                if x == 0.0 {
                    continue;
                }
                let col = self.colour(i);
                s += x;
                for c in 0..3 {
                    v[c] += (col[c] - mean[c]) * x;
                }
            }
            let a = mul_sym(&win.inv, v).map(|t| t / 9.0);
            let c = s / 9.0 - (mean[0] * a[0] + mean[1] * a[1] + mean[2] * a[2]);
            [a[0], a[1], a[2], c]
        })
    }

    /// `sum over the windows of pixel u of (I_u . a_k + c_k)`.
    fn gather(&self, terms: &[[f64; 4]], u: usize) -> f64 {
        let col = self.colour(self.unknown[u]);
        let mut t = 0.0f64;
        for &k in &self.member_of[u] {
            if k != NONE {
                let a = terms[k as usize];
                t += col[0] * a[0] + col[1] * a[1] + col[2] * a[2] + a[3];
            }
        }
        t
    }

    /// `(L_UU + g I) x`.
    fn apply(&self, x: &[f64]) -> Vec<f64> {
        let terms = self.window_terms(|slot, _| if slot == NONE { 0.0 } else { x[slot as usize] });
        par_vec(self.unknown.len(), |u| {
            let n = self.member_of[u].iter().filter(|k| **k != NONE).count() as f64;
            (n + GAMMA) * x[u] - self.gather(&terms, u)
        })
    }
}

/// The right-hand side `-L_UK a_K + g a0` of the system.
fn right_side(sys: &System, trimap: &[u8], a0: &[f64]) -> Vec<f64> {
    let known = sys.window_terms(|slot, i| {
        if slot == NONE && trimap[i] == TRI_FG {
            1.0
        } else {
            0.0
        }
    });
    par_vec(sys.unknown.len(), |u| sys.gather(&known, u) + GAMMA * a0[u])
}

/// Preconditioned conjugate gradients from `a0` (also the prior). Returns the unknowns'
/// values (not clamped), iterations and the relative residual.
fn conjugate_gradients(sys: &System, trimap: &[u8], a0: Vec<f64>) -> (Vec<f64>, usize, f64) {
    let n = sys.unknown.len();
    let b = right_side(sys, trimap, &a0);
    let mut x = a0;
    let ax = sys.apply(&x);
    let mut r: Vec<f64> = (0..n).map(|u| b[u] - ax[u]).collect();
    let mut z: Vec<f64> = (0..n).map(|u| r[u] / sys.diag[u]).collect();
    let mut p = z.clone();
    let mut rz = dot(&r, &z);
    let bnorm = dot(&b, &b).sqrt().max(1e-30);
    let mut iterations = 0;
    let mut res = dot(&r, &r).sqrt() / bnorm;
    while iterations < MAX_ITER && res > TOL {
        let ap = sys.apply(&p);
        let pap = dot(&p, &ap);
        if !(pap.is_finite() && pap > 0.0) {
            break;
        }
        let step = rz / pap;
        for u in 0..n {
            x[u] += step * p[u];
            r[u] -= step * ap[u];
            z[u] = r[u] / sys.diag[u];
        }
        let rz_new = dot(&r, &z);
        let beta = rz_new / rz.max(1e-300);
        rz = rz_new;
        for u in 0..n {
            p[u] = z[u] + beta * p[u];
        }
        iterations += 1;
        res = dot(&r, &r).sqrt() / bnorm;
    }
    (x, iterations, res)
}

/// Solves the closed-form matte at the given size. `start` = alpha of every pixel to start from
/// (and to pull towards, very weakly). Returns alpha for every pixel, iterations, residual.
fn solve(
    image: &[[u8; 4]],
    trimap: &[u8],
    start: &[f32],
    w: usize,
    h: usize,
) -> (Vec<f32>, usize, f64) {
    let mut out: Vec<f32> = (0..w * h)
        .map(|i| match trimap[i] {
            TRI_FG => 1.0,
            TRI_BG => 0.0,
            _ => start[i].clamp(0.0, 1.0),
        })
        .collect();
    let sys = System::new(image, trimap, w, h);
    if sys.unknown.is_empty() {
        return (out, 0, 0.0);
    }
    let a0: Vec<f64> = sys.unknown.iter().map(|i| f64::from(out[*i])).collect();
    let (x, iterations, res) = conjugate_gradients(&sys, trimap, a0);
    for (u, &i) in sys.unknown.iter().enumerate() {
        let v = x[u];
        out[i] = if v.is_finite() {
            v.clamp(0.0, 1.0) as f32
        } else {
            out[i]
        };
    }
    (out, iterations, res)
}

/// Box-reduces a picture, its trimap and its start alpha by `f`. A reduced pixel is unknown when
/// any of its pixels is, or when it covers both selected and unselected pixels.
fn reduce_all(
    image: &[[u8; 4]],
    trimap: &[u8],
    start: &[f32],
    w: usize,
    h: usize,
    f: usize,
) -> (Vec<[u8; 4]>, Vec<u8>, Vec<f32>, usize, usize) {
    let (nw, nh) = (w.div_ceil(f), h.div_ceil(f));
    let cells = crate::par::par_map(nw, nh, |x, y| {
        let mut s = [0.0f32; 3];
        let mut a = 0.0f32;
        let mut n = 0.0f32;
        let (mut fg, mut bg, mut un) = (false, false, false);
        for yy in y * f..((y + 1) * f).min(h) {
            for xx in x * f..((x + 1) * f).min(w) {
                let i = yy * w + xx;
                for c in 0..3 {
                    s[c] += f32::from(image[i][c]);
                }
                a += start[i];
                n += 1.0;
                match trimap[i] {
                    TRI_FG => fg = true,
                    TRI_BG => bg = true,
                    _ => un = true,
                }
            }
        }
        let n = n.max(1.0);
        let px = [
            (s[0] / n).round() as u8,
            (s[1] / n).round() as u8,
            (s[2] / n).round() as u8,
            255,
        ];
        let t = if un || (fg && bg) {
            TRI_UNKNOWN
        } else if fg {
            TRI_FG
        } else {
            TRI_BG
        };
        (px, t, a / n)
    });
    let mut img = Vec::with_capacity(cells.len());
    let mut tri = Vec::with_capacity(cells.len());
    let mut st = Vec::with_capacity(cells.len());
    for (p, t, a) in cells {
        img.push(p);
        tri.push(t);
        st.push(a);
    }
    (img, tri, st, nw, nh)
}

/// Alpha of the unknown pixels of `trimap` by closed-form matting (see the module notes);
/// known pixels come out exactly 0 or 1. `start` (alpha of every pixel, e.g. the fast matte) is
/// where the solver starts. Pictures and trimaps of the wrong size come back as `start`.
pub fn closed_form_matte(
    image: &[[u8; 4]],
    trimap: &[u8],
    start: &[f32],
    w: usize,
    h: usize,
) -> ClosedForm {
    closed_form_matte_with(image, trimap, start, w, h, MAX_UNKNOWN)
}

/// `closed_form_matte` with the band size above which a reduced copy is solved.
pub fn closed_form_matte_with(
    image: &[[u8; 4]],
    trimap: &[u8],
    start: &[f32],
    w: usize,
    h: usize,
    max_unknown: usize,
) -> ClosedForm {
    let n = w * h;
    if image.len() != n || trimap.len() != n || start.len() != n || n == 0 {
        return ClosedForm {
            alpha: start.to_vec(),
            iterations: 0,
            residual: 0.0,
            factor: 1,
        };
    }
    let unknown = trimap.iter().filter(|t| **t == TRI_UNKNOWN).count();
    let max_unknown = max_unknown.max(16);
    if unknown <= max_unknown {
        let (alpha, iterations, residual) = solve(image, trimap, start, w, h);
        return ClosedForm {
            alpha,
            iterations,
            residual,
            factor: 1,
        };
    }
    let f = ((unknown as f64 / max_unknown as f64).sqrt().ceil() as usize).max(2);
    let (img, tri, st, nw, nh) = reduce_all(image, trimap, start, w, h, f);
    let (small, iterations, residual) = solve(&img, &tri, &st, nw, nh);
    // Back to full size: bilinear, then a colour-guided filter over the band.
    let sample = |x: usize, y: usize| -> f32 {
        let fx = ((x as f32 + 0.5) / f as f32 - 0.5).clamp(0.0, (nw - 1) as f32);
        let fy = ((y as f32 + 0.5) / f as f32 - 0.5).clamp(0.0, (nh - 1) as f32);
        let (x0, y0) = (fx.floor() as usize, fy.floor() as usize);
        let (x1, y1) = ((x0 + 1).min(nw - 1), (y0 + 1).min(nh - 1));
        let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
        let at = |x: usize, y: usize| small[y * nw + x];
        let top = at(x0, y0) * (1.0 - tx) + at(x1, y0) * tx;
        let bot = at(x0, y1) * (1.0 - tx) + at(x1, y1) * tx;
        top * (1.0 - ty) + bot * ty
    };
    let mut alpha: Vec<f32> = crate::par::par_map(w, h, |x, y| match trimap[y * w + x] {
        TRI_FG => 1.0,
        TRI_BG => 0.0,
        _ => sample(x, y),
    });
    let r = (2 * f).clamp(2, 32);
    if let Some((x0, y0, x1, y1)) = bbox_where(w, h, 2 * r + 1, |i| trimap[i] == TRI_UNKNOWN) {
        let (cw, ch) = (x1 - x0, y1 - y0);
        let at = |x: usize, y: usize| (y0 + y) * w + x0 + x;
        let guide: Vec<[f32; 3]> = crate::par::par_map(cw, ch, |x, y| rgb(image[at(x, y)]));
        let p: Vec<f32> = crate::par::par_map(cw, ch, |x, y| alpha[at(x, y)]);
        let q = guided_color(&guide, &p, None, cw, ch, r, 1e-4);
        for y in 0..ch {
            for x in 0..cw {
                let i = at(x, y);
                if trimap[i] == TRI_UNKNOWN {
                    alpha[i] = q[y * cw + x].clamp(0.0, 1.0);
                }
            }
        }
    }
    ClosedForm {
        alpha,
        iterations,
        residual,
        factor: f,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Hair-like strands: thin soft vertical strands of a foreground colour that changes from
    /// top to bottom, reaching from the left (selected) part into a band, over a background
    /// that also changes. Returns the picture, the true alpha and the trimap.
    fn strands(w: usize, h: usize) -> (Vec<[u8; 4]>, Vec<f32>, Vec<u8>) {
        let mut img = Vec::with_capacity(w * h);
        let mut truth = Vec::with_capacity(w * h);
        let mut tri = Vec::with_capacity(w * h);
        let (band0, band1) = (w / 3, 2 * w / 3);
        for y in 0..h {
            let ty = y as f32 / h as f32;
            let fg = [0.85 - 0.3 * ty, 0.55 + 0.2 * ty, 0.2 + 0.1 * ty];
            let bg = [0.1 + 0.15 * ty, 0.2, 0.75 - 0.2 * ty];
            for x in 0..w {
                let a = if x < band0 {
                    1.0
                } else if x >= band1 {
                    0.0
                } else {
                    // Strands every 7 rows, 2.5 px wide, fading out to the right.
                    let reach = (band1 - x) as f32 / (band1 - band0) as f32;
                    let d = ((y % 7) as f32 - 3.0).abs();
                    let strand = (1.0 - d / 2.5).clamp(0.0, 1.0);
                    (strand * reach.powf(0.7)).clamp(0.0, 1.0)
                };
                let c = [0, 1, 2].map(|k| ((a * fg[k] + (1.0 - a) * bg[k]) * 255.0).round() as u8);
                img.push([c[0], c[1], c[2], 255]);
                truth.push(a);
                tri.push(if x < band0 - 2 {
                    TRI_FG
                } else if x >= band1 + 2 {
                    TRI_BG
                } else {
                    TRI_UNKNOWN
                });
            }
        }
        (img, truth, tri)
    }

    fn band_error(alpha: &[f32], truth: &[f32], tri: &[u8]) -> f32 {
        let mut s = 0.0;
        let mut n = 0.0;
        for i in 0..alpha.len() {
            if tri[i] == TRI_UNKNOWN {
                s += (alpha[i] - truth[i]).abs();
                n += 1.0;
            }
        }
        s / n
    }

    #[test]
    fn hair_like_strands_are_recovered_and_the_known_pixels_stay() {
        let (w, h) = (90, 70);
        let (img, truth, tri) = strands(w, h);
        // Start from a poor guess: a hard edge in the middle of the band.
        let start: Vec<f32> = (0..w * h)
            .map(|i| if i % w < w / 2 { 1.0 } else { 0.0 })
            .collect();
        let cf = closed_form_matte(&img, &tri, &start, w, h);
        assert_eq!(cf.factor, 1);
        assert!(cf.residual <= TOL * 1.0001, "residual {}", cf.residual);
        let err = band_error(&cf.alpha, &truth, &tri);
        let err0 = band_error(&start, &truth, &tri);
        // The fast matte on the same band, for comparison.
        let fast = super::super::guided_matte(&img, &start, &tri, w, h, 15.0);
        let err_fast = band_error(&fast, &truth, &tri);
        // Measured: closed form 0.003, guided 0.38, start 0.37.
        assert!(err < 0.02, "mean error in the band {err} (start {err0})");
        assert!(
            4.0 * err < err_fast,
            "closed form {err} vs guided {err_fast}"
        );
        // The strands are really there: alternate rows differ along a column in the band.
        let x = w / 2;
        let on = cf.alpha[3 * w + x];
        let off = cf.alpha[6 * w + x];
        assert!(on > off + 0.3, "strand {on}, gap {off}");
        // Hard constraints.
        for i in 0..w * h {
            match tri[i] {
                TRI_FG => assert_eq!(cf.alpha[i], 1.0),
                TRI_BG => assert_eq!(cf.alpha[i], 0.0),
                _ => assert!((0.0..=1.0).contains(&cf.alpha[i])),
            }
        }
    }

    #[test]
    fn the_solution_satisfies_the_linear_system() {
        let (w, h) = (40, 30);
        let (img, _, tri) = strands(w, h);
        let sys = System::new(&img, &tri, w, h);
        let a0 = vec![0.5f64; sys.unknown.len()];
        let (x, _, res) = conjugate_gradients(&sys, &tri, a0.clone());
        assert!(res <= TOL * 1.0001, "residual {res}");
        // Checked again from scratch: |A x - b| / |b|.
        let b = right_side(&sys, &tri, &a0);
        let ax = sys.apply(&x);
        let num: f64 = ax.iter().zip(&b).map(|(p, q)| (p - q).powi(2)).sum();
        let den: f64 = b.iter().map(|q| q * q).sum();
        assert!((num / den).sqrt() <= TOL * 1.01);
        // The operator is symmetric: u . A v == v . A u.
        let u: Vec<f64> = (0..x.len())
            .map(|i| ((i * 37) % 11) as f64 / 11.0)
            .collect();
        let v: Vec<f64> = (0..x.len()).map(|i| ((i * 13) % 7) as f64 / 7.0).collect();
        let (uav, vau) = (dot(&u, &sys.apply(&v)), dot(&v, &sys.apply(&u)));
        assert!(
            (uav - vau).abs() <= 1e-6 * uav.abs().max(1.0),
            "{uav} vs {vau}"
        );
    }

    #[test]
    fn the_result_does_not_depend_on_the_thread_count() {
        let (w, h) = (300, 240);
        let (img, _, tri) = strands(w, h);
        let start = vec![0.5f32; w * h];
        let mut runs = Vec::new();
        for t in [1usize, 0, 5] {
            crate::par::set_threads(t);
            runs.push(closed_form_matte(&img, &tri, &start, w, h).alpha);
        }
        crate::par::set_threads(0);
        for r in &runs[1..] {
            assert!(
                r.iter()
                    .zip(&runs[0])
                    .all(|(a, b)| a.to_bits() == b.to_bits()),
                "different results with other thread counts"
            );
        }
    }

    #[test]
    fn a_big_band_is_solved_reduced_and_still_follows_the_picture() {
        let (w, h) = (120, 90);
        let (img, truth, tri) = strands(w, h);
        let start = vec![0.5f32; w * h];
        let cf = closed_form_matte_with(&img, &tri, &start, w, h, 1000);
        assert!(cf.factor >= 2, "factor {}", cf.factor);
        let err = band_error(&cf.alpha, &truth, &tri);
        assert!(err < 0.15, "mean error {err}");
        for i in 0..w * h {
            match tri[i] {
                TRI_FG => assert_eq!(cf.alpha[i], 1.0),
                TRI_BG => assert_eq!(cf.alpha[i], 0.0),
                _ => {}
            }
        }
    }

    #[test]
    fn odd_input_comes_back_unharmed() {
        // Wrong sizes: start returned.
        let r = closed_form_matte(&[[0; 4]; 3], &[TRI_UNKNOWN; 4], &[0.3; 4], 2, 2);
        assert_eq!(r.alpha, vec![0.3; 4]);
        // Too small for any window: unknown pixels keep the start.
        let r = closed_form_matte(
            &[[9; 4]; 4],
            &[TRI_UNKNOWN, TRI_FG, TRI_BG, TRI_UNKNOWN],
            &[0.4; 4],
            2,
            2,
        );
        assert_eq!(r.alpha, vec![0.4, 1.0, 0.0, 0.4]);
        // No unknown pixel: the trimap itself.
        let r = closed_form_matte(&[[9; 4]; 9], &[TRI_FG; 9], &[0.2; 9], 3, 3);
        assert_eq!(r.alpha, vec![1.0; 9]);
        assert_eq!(r.iterations, 0);
        // A band touching no known pixel stays finite and in range.
        let img: Vec<[u8; 4]> = (0..400).map(|i| [(i % 256) as u8, 40, 200, 255]).collect();
        let r = closed_form_matte(&img, &[TRI_UNKNOWN; 400], &[0.25; 400], 20, 20);
        assert!(
            r.alpha
                .iter()
                .all(|a| a.is_finite() && (0.0..=1.0).contains(a))
        );
    }

    /// Timing on a 12 MP picture with an elliptic band:
    /// `cargo test --release -p nvp-raster --lib closed_form_timing -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn closed_form_timing() {
        let (w, h) = (4000usize, 3000usize);
        let img: Vec<[u8; 4]> = (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                let d =
                    ((x as f32 - 2000.0) / 1400.0).powi(2) + ((y as f32 - 1500.0) / 1000.0).powi(2);
                let v = if d < 1.0 { 200 } else { 40 } + ((x * 7 + y * 13) % 23) as u8;
                [v, v / 2, 255 - v, 255]
            })
            .collect();
        for half in [10.0f32, 30.0] {
            let tri: Vec<u8> = (0..w * h)
                .map(|i| {
                    let (x, y) = ((i % w) as f32, (i / w) as f32);
                    let d =
                        (((x - 2000.0) / 1380.0).powi(2) + ((y - 1500.0) / 980.0).powi(2)).sqrt();
                    let px = (d - 1.0) * 1100.0;
                    if px.abs() < half {
                        TRI_UNKNOWN
                    } else if px < 0.0 {
                        TRI_FG
                    } else {
                        TRI_BG
                    }
                })
                .collect();
            let start: Vec<f32> = tri
                .iter()
                .map(|t| if *t == TRI_BG { 0.0 } else { 1.0 })
                .collect();
            let t = std::time::Instant::now();
            let cf = closed_form_matte(&img, &tri, &start, w, h);
            println!(
                "band half-width {half}: {} unknown, {:?}, {} iterations, residual {:.2e}, factor {}",
                tri.iter().filter(|v| **v == TRI_UNKNOWN).count(),
                t.elapsed(),
                cf.iterations,
                cf.residual,
                cf.factor
            );
        }
    }
}
