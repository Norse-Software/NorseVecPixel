//! The guided filter of He, Sun and Tang, "Guided Image Filtering" (ECCV 2010; TPAMI 2013),
//! written from the paper. It smooths an input `p` so that its edges follow those of a guide
//! image `I`: in every `(2r + 1)`-square window `k` the output is a linear function of the guide,
//! `q = a_k I + b_k`, fitted to `p` by least squares with a regulariser `eps` on `a_k`; each pixel
//! takes the mean of the `a` and `b` of the windows that cover it. Everything is box means, so the
//! cost does not depend on the radius.
//!
//! Three forms are offered:
//!
//! * `guided_gray`: a one-channel guide (used by Dehaze);
//! * `guided_color`: a colour guide (the paper's eq. 14 with a 3x3 covariance per window), the
//!   form matting needs, because a colour edge with the same brightness on both sides is still an
//!   edge;
//! * both take an optional per-pixel CONFIDENCE weight (0..1): the linear model of each window is
//!   fitted to the weighted pixels only. With the weights 1 on known pixels and 0 on unknown ones
//!   this is the "fit on the known part of a trimap, evaluate everywhere" matting step (the local
//!   linear colour model of Levin et al. 2008, solved per window instead of globally).
//!
//! Windows are clipped at the picture border (means over the pixels that exist), exactly as in the
//! paper's reference implementation. Big pictures are done in horizontal strips with a margin of
//! `2r + 1` rows, which gives exactly the same result as one pass (a pixel only depends on the
//! rows within `2r` of it) with bounded memory. Rows are spread over threads (`par`), so the
//! result does not depend on the number of threads.

#![allow(clippy::needless_range_loop)]

use crate::par::{par_chunks, par_lines};

/// Pictures with more pixels than this are filtered in strips.
const STRIP_PIXELS: usize = 1 << 21;

/// Box SUMS over the `(2r + 1)`-square window around each value, clipped at the edges. Running
/// sums in f64 along rows, then along columns.
pub fn box_sum(v: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    if w == 0 || h == 0 {
        return Vec::new();
    }
    // Rows.
    let rows: Vec<Vec<f32>> = par_lines(h, |y| {
        let line = &v[y * w..(y + 1) * w];
        let mut out = vec![0.0f32; w];
        let mut s: f64 = line[..=r.min(w - 1)].iter().map(|x| f64::from(*x)).sum();
        for x in 0..w {
            out[x] = s as f32;
            if x + r + 1 < w {
                s += f64::from(line[x + r + 1]);
            }
            if x >= r {
                s -= f64::from(line[x - r]);
            }
        }
        out
    });
    // Columns.
    let cols: Vec<Vec<f32>> = par_lines(w, |x| {
        let mut out = vec![0.0f32; h];
        let mut s: f64 = (0..=r.min(h - 1)).map(|y| f64::from(rows[y][x])).sum();
        for y in 0..h {
            out[y] = s as f32;
            if y + r + 1 < h {
                s += f64::from(rows[y + r + 1][x]);
            }
            if y >= r {
                s -= f64::from(rows[y - r][x]);
            }
        }
        out
    });
    let mut out = vec![0.0f32; w * h];
    par_chunks(&mut out, w, |first, chunk| {
        for (j, o) in chunk.iter_mut().enumerate() {
            let i = first + j;
            *o = cols[i % w][i / w];
        }
    });
    out
}

/// Box MEANS over the `(2r + 1)`-square window around each value (clipped at the edges).
pub fn box_mean(v: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let mut s = box_sum(v, w, h, r);
    for (i, x) in s.iter_mut().enumerate() {
        *x /= count(i % w, i / w, w, h, r);
    }
    s
}

/// How many pixels the clipped window around (x, y) holds.
fn count(x: usize, y: usize, w: usize, h: usize, r: usize) -> f32 {
    let cx = (x + r + 1).min(w) - x.saturating_sub(r);
    let cy = (y + r + 1).min(h) - y.saturating_sub(r);
    (cx * cy) as f32
}

/// Runs `f` on horizontal strips of a `w` x `h` picture: each call gets the first and last row of
/// the strip it may read (with margin) and returns the output of exactly those rows; the rows
/// `keep` of it (without margin) are copied into the result.
fn by_strips<T: Clone + Default>(
    w: usize,
    h: usize,
    margin: usize,
    f: impl Fn(usize, usize) -> Vec<T>,
) -> Vec<T> {
    if w * h <= STRIP_PIXELS {
        return f(0, h);
    }
    let rows = (STRIP_PIXELS / w.max(1)).max(margin * 2 + 16);
    let mut out = vec![T::default(); w * h];
    let mut y = 0;
    while y < h {
        let y1 = (y + rows).min(h);
        let (a, b) = (y.saturating_sub(margin), (y1 + margin).min(h));
        let part = f(a, b);
        out[y * w..y1 * w].clone_from_slice(&part[(y - a) * w..(y1 - a) * w]);
        y = y1;
    }
    out
}

/// The guided filter with a one-channel guide. `weight` (same length, 0..1) marks how much each
/// pixel counts in the fit; `None` = all equally. Where no weighted pixel is near, the output is
/// `p` itself.
pub fn guided_gray(
    guide: &[f32],
    p: &[f32],
    weight: Option<&[f32]>,
    w: usize,
    h: usize,
    r: usize,
    eps: f32,
) -> Vec<f32> {
    by_strips(w, h, 2 * r + 1, |a, b| {
        let (s, e) = (a * w, b * w);
        gray_part(
            &guide[s..e],
            &p[s..e],
            weight.map(|v| &v[s..e]),
            w,
            b - a,
            r,
            eps,
        )
    })
}

fn gray_part(
    guide: &[f32],
    p: &[f32],
    weight: Option<&[f32]>,
    w: usize,
    h: usize,
    r: usize,
    eps: f32,
) -> Vec<f32> {
    let n = w * h;
    let wt: Vec<f32> = match weight {
        Some(v) => v.to_vec(),
        None => vec![1.0; n],
    };
    let prod = |f: &dyn Fn(usize) -> f32| -> Vec<f32> { (0..n).map(f).collect() };
    let sw = box_sum(&wt, w, h, r);
    let si = box_sum(&prod(&|i| wt[i] * guide[i]), w, h, r);
    let sp = box_sum(&prod(&|i| wt[i] * p[i]), w, h, r);
    let sii = box_sum(&prod(&|i| wt[i] * guide[i] * guide[i]), w, h, r);
    let sip = box_sum(&prod(&|i| wt[i] * guide[i] * p[i]), w, h, r);
    let mut a = vec![0.0f32; n];
    let mut b = vec![0.0f32; n];
    let mut valid = vec![0.0f32; n];
    for i in 0..n {
        if sw[i] < 1e-3 {
            continue;
        }
        let mi = si[i] / sw[i];
        let mp = sp[i] / sw[i];
        let var = (sii[i] / sw[i] - mi * mi).max(0.0);
        let cov = sip[i] / sw[i] - mi * mp;
        // With weights, a window that saw only one kind of known pixel has no spread and only
        // extrapolates a constant: it counts less than one that saw both (see `color_part`).
        let c = if weight.is_some() { var + 1e-6 } else { 1.0 };
        a[i] = c * cov / (var + eps);
        b[i] = c * (mp - cov / (var + eps) * mi);
        valid[i] = c;
    }
    let ma = box_sum(&a, w, h, r);
    let mb = box_sum(&b, w, h, r);
    let mv = box_sum(&valid, w, h, r);
    (0..n)
        .map(|i| {
            if mv[i] < 1e-7 {
                p[i]
            } else {
                (ma[i] * guide[i] + mb[i]) / mv[i]
            }
        })
        .collect()
}

/// The guided filter with a colour guide (three channels, values about 0..1). `weight` as for
/// `guided_gray`.
pub fn guided_color(
    guide: &[[f32; 3]],
    p: &[f32],
    weight: Option<&[f32]>,
    w: usize,
    h: usize,
    r: usize,
    eps: f32,
) -> Vec<f32> {
    by_strips(w, h, 2 * r + 1, |a, b| {
        let (s, e) = (a * w, b * w);
        color_part(
            &guide[s..e],
            &p[s..e],
            weight.map(|v| &v[s..e]),
            w,
            b - a,
            r,
            eps,
        )
    })
}

/// Solves `m x = v` for a symmetric 3x3 `m` (given as xx, xy, xz, yy, yz, zz) by the adjugate.
fn solve3(m: [f32; 6], v: [f32; 3]) -> Option<[f32; 3]> {
    let [a, b, c, d, e, f] = m.map(f64::from);
    let v = v.map(f64::from);
    let c00 = d * f - e * e;
    let c01 = c * e - b * f;
    let c02 = b * e - c * d;
    let c11 = a * f - c * c;
    let c12 = b * c - a * e;
    let c22 = a * d - b * b;
    let det = a * c00 + b * c01 + c * c02;
    if det.abs() < 1e-30 || !det.is_finite() {
        return None;
    }
    Some([
        ((c00 * v[0] + c01 * v[1] + c02 * v[2]) / det) as f32,
        ((c01 * v[0] + c11 * v[1] + c12 * v[2]) / det) as f32,
        ((c02 * v[0] + c12 * v[1] + c22 * v[2]) / det) as f32,
    ])
}

fn color_part(
    guide: &[[f32; 3]],
    p: &[f32],
    weight: Option<&[f32]>,
    w: usize,
    h: usize,
    r: usize,
    eps: f32,
) -> Vec<f32> {
    let n = w * h;
    let wt: Vec<f32> = match weight {
        Some(v) => v.to_vec(),
        None => vec![1.0; n],
    };
    let bs = |f: &(dyn Fn(usize) -> f32 + Sync)| -> Vec<f32> {
        let mut v = vec![0.0f32; n];
        par_chunks(&mut v, w, |first, chunk| {
            for (j, o) in chunk.iter_mut().enumerate() {
                *o = f(first + j);
            }
        });
        box_sum(&v, w, h, r)
    };
    let sw = bs(&|i| wt[i]);
    let si: [Vec<f32>; 3] = [0, 1, 2].map(|c| bs(&|i| wt[i] * guide[i][c]));
    let sp = bs(&|i| wt[i] * p[i]);
    // Second moments: xx, xy, xz, yy, yz, zz.
    const PAIRS: [(usize, usize); 6] = [(0, 0), (0, 1), (0, 2), (1, 1), (1, 2), (2, 2)];
    let sii: [Vec<f32>; 6] = PAIRS.map(|(c, d)| bs(&|i| wt[i] * guide[i][c] * guide[i][d]));
    let sip: [Vec<f32>; 3] = [0, 1, 2].map(|c| bs(&|i| wt[i] * guide[i][c] * p[i]));
    // a (three numbers) and b per window, plus whether the window had anything to fit.
    let mut coef = vec![[0.0f32; 5]; n];
    par_chunks(&mut coef, w, |first, chunk| {
        for (j, o) in chunk.iter_mut().enumerate() {
            let i = first + j;
            let wsum = sw[i];
            if wsum < 1e-3 {
                continue;
            }
            let mi = [0, 1, 2].map(|c| si[c][i] / wsum);
            let mp = sp[i] / wsum;
            let mut cov = [0.0f32; 6];
            for (k, (c, d)) in PAIRS.iter().enumerate() {
                cov[k] = sii[k][i] / wsum - mi[*c] * mi[*d];
            }
            cov[0] += eps;
            cov[3] += eps;
            cov[5] += eps;
            let cip = [0, 1, 2].map(|c| sip[c][i] / wsum - mi[c] * mp);
            let a = solve3(cov, cip).unwrap_or([0.0; 3]);
            let b = mp - a[0] * mi[0] - a[1] * mi[1] - a[2] * mi[2];
            // With weights, a window whose known pixels all have one colour can only say
            // "constant" and is wrong for an unknown pixel of another colour inside it; such
            // windows count by the spread of their known colours (plus a little, so that where
            // no window saw a spread they still average as usual).
            let c = if weight.is_some() {
                cov[0] + cov[3] + cov[5] - 3.0 * eps + 1e-6
            } else {
                1.0
            }
            .max(1e-6);
            *o = [c * a[0], c * a[1], c * a[2], c * b, c];
        }
    });
    let means: [Vec<f32>; 5] = [0, 1, 2, 3, 4].map(|k| bs(&|i| coef[i][k]));
    let mut out = vec![0.0f32; n];
    par_chunks(&mut out, w, |first, chunk| {
        for (j, o) in chunk.iter_mut().enumerate() {
            let i = first + j;
            let v = means[4][i];
            *o = if v < 1e-7 {
                p[i]
            } else {
                (means[0][i] * guide[i][0]
                    + means[1][i] * guide[i][1]
                    + means[2][i] * guide[i][2]
                    + means[3][i])
                    / v
            };
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn box_means_are_exact_also_at_the_corners() {
        let (w, h) = (9, 7);
        let v: Vec<f32> = (0..w * h).map(|i| (i % 5) as f32).collect();
        let m = box_mean(&v, w, h, 1);
        let mut s = 0.0;
        for y in 2..=4 {
            for x in 3..=5 {
                s += v[y * w + x];
            }
        }
        assert!((m[3 * w + 4] - s / 9.0).abs() < 1e-5);
        assert!((m[0] - (v[0] + v[1] + v[w] + v[w + 1]) / 4.0).abs() < 1e-5);
        // A radius larger than the picture: every value is the mean of all.
        let all = v.iter().sum::<f32>() / v.len() as f32;
        assert!(
            box_mean(&v, w, h, 50)
                .iter()
                .all(|x| (x - all).abs() < 1e-4)
        );
    }

    #[test]
    fn a_flat_input_stays_flat_and_the_output_follows_the_guide() {
        let (w, h) = (20, 12);
        let flat = vec![0.4f32; w * h];
        let out = guided_gray(&flat, &flat, None, w, h, 2, 1e-3);
        assert!(out.iter().all(|x| (x - 0.4).abs() < 1e-5));
        // A guide with a step and a noisy input: the output steps where the guide does.
        let guide: Vec<f32> = (0..w * h)
            .map(|i| if i % w < 10 { 0.1 } else { 0.9 })
            .collect();
        let p: Vec<f32> = (0..w * h)
            .map(|i| guide[i] + if i % 3 == 0 { 0.05 } else { -0.03 })
            .collect();
        let out = guided_gray(&guide, &p, None, w, h, 3, 1e-4);
        let row = 6 * w;
        assert!(
            out[row + 8] < 0.2 && out[row + 11] > 0.8,
            "{:?}",
            &out[row..row + w]
        );
        // The colour guide gives the same with three equal channels.
        let g3: Vec<[f32; 3]> = guide.iter().map(|g| [*g; 3]).collect();
        let out3 = guided_color(&g3, &p, None, w, h, 3, 1e-4);
        assert!(out3[row + 8] < 0.2 && out3[row + 11] > 0.8);
    }

    #[test]
    fn a_colour_edge_of_equal_brightness_is_kept_by_the_colour_guide() {
        let (w, h) = (24, 10);
        // Red and green of the same mean: a grey guide cannot see the edge, a colour one can.
        let guide: Vec<[f32; 3]> = (0..w * h)
            .map(|i| {
                if i % w < 12 {
                    [0.6, 0.2, 0.2]
                } else {
                    [0.2, 0.6, 0.2]
                }
            })
            .collect();
        let p: Vec<f32> = (0..w * h)
            .map(|i| if i % w < 12 { 1.0 } else { 0.0 })
            .collect();
        let out = guided_color(&guide, &p, None, w, h, 4, 1e-4);
        let row = 5 * w;
        assert!(
            out[row + 10] > 0.95 && out[row + 13] < 0.05,
            "{:?}",
            &out[row..row + w]
        );
    }

    #[test]
    fn weights_fit_the_model_on_the_known_pixels_only() {
        let (w, h) = (30, 8);
        let guide: Vec<[f32; 3]> = (0..w * h)
            .map(|i| if i % w < 15 { [0.9; 3] } else { [0.1; 3] })
            .collect();
        // The input is wrong in the middle (an unknown band of value 0.5), right outside it.
        let p: Vec<f32> = (0..w * h)
            .map(|i| match i % w {
                x if x < 10 => 1.0,
                x if x >= 20 => 0.0,
                _ => 0.5,
            })
            .collect();
        let weight: Vec<f32> = p
            .iter()
            .map(|v| if *v == 0.5 { 0.0 } else { 1.0 })
            .collect();
        let out = guided_color(&guide, &p, Some(&weight), w, h, 8, 1e-4);
        let row = 4 * w;
        // The band takes its values from the colours: 1 where the guide is bright, 0 where dark.
        assert!(
            out[row + 14] > 0.95 && out[row + 15] < 0.05,
            "{:?}",
            &out[row..row + w]
        );
    }

    #[test]
    fn strips_give_the_same_result_as_one_pass() {
        // Wide enough to go through `by_strips` with several strips.
        let (w, h) = (2100, 1100);
        let guide: Vec<f32> = (0..w * h)
            .map(|i| (((i % w) / 7 + (i / w) / 5) % 4) as f32 / 3.0)
            .collect();
        let p: Vec<f32> = (0..w * h).map(|i| ((i * 31) % 17) as f32 / 16.0).collect();
        let r = 3;
        let whole = gray_part(&guide, &p, None, w, h, r, 1e-3);
        let strips = guided_gray(&guide, &p, None, w, h, r, 1e-3);
        let worst = whole
            .iter()
            .zip(&strips)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(worst < 1e-4, "strips differ by {worst}");
    }

    #[test]
    fn the_symmetric_solver_inverts() {
        let m = [4.0, 1.0, 0.5, 3.0, 0.2, 2.0];
        let x = [0.3, -1.2, 2.0];
        let v = [
            m[0] * x[0] + m[1] * x[1] + m[2] * x[2],
            m[1] * x[0] + m[3] * x[1] + m[4] * x[2],
            m[2] * x[0] + m[4] * x[1] + m[5] * x[2],
        ];
        let got = solve3(m, v).unwrap();
        for c in 0..3 {
            assert!((got[c] - x[c]).abs() < 1e-5);
        }
        assert!(solve3([0.0; 6], [1.0; 3]).is_none());
    }
}
