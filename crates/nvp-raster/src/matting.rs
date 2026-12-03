//! Select and Mask: an image-aware refinement of a selection's edge.
//!
//! The pipeline (`select_and_mask`), all pure and deterministic:
//!
//! 1. **Trimap** (`trimap`): pixels within `radius` of the selection's edge (and every pixel that
//!    is already partly selected) are UNKNOWN, the rest stay selected / not selected. The distance
//!    to the edge is the exact Euclidean distance transform of Felzenszwalb and Huttenlocher
//!    ("Distance Transforms of Sampled Functions", Theory of Computing 8, 2012). **Smart radius**
//!    gives every part of the edge its own band width: the image gradient energy near the edge
//!    (a 5 px window) is compared with the energy over the whole band; a hard image edge keeps its
//!    energy close (band of about 1.5 px), a soft edge or fine detail (hair, fur) spreads it out
//!    (band up to `radius`). Our own heuristic. The band never takes more than half of the
//!    local depth of a part (the deepest distance to the edge within twice the band), so a part
//!    narrower than the band keeps a known core and the matte cannot lose it.
//! 2. **Matte** (`guided_matte`): inside the band, alpha comes from the colour-guided filter of He,
//!    Sun and Tang (ECCV 2010) fitted on the KNOWN pixels only (`guided::guided_color` with
//!    weights): every window maps colour linearly to alpha, as in the local colour-line model of
//!    Levin, Lischinski and Weiss ("A Closed-Form Solution to Natural Image Matting", 2008), and
//!    unknown pixels get the alpha their colour says.
//! 3. The existing edge tools (`selecttools::refine_selection`: smooth, feather, contrast, shift)
//!    on the result.
//! 4. **Decontaminate colours** (`decontaminate`): the foreground colour `F` of edge pixels is
//!    estimated from `I = a F + (1 - a) B` by the multilevel method of Germer, Uelwer, Conrad and
//!    Harmeling ("Fast Multi-Level Foreground Estimation", ICPR 2020), written from the paper:
//!    coarse to fine over `ceil(log2(max side))` levels, each level a few sweeps of a per-pixel
//!    2x2 least-squares solve with neighbour smoothness weighted by `eps_r + omega |da|`. Sweeps
//!    are Jacobi (every pixel reads the previous sweep), so threads give the same result.
//!
//! With `MatteQuality::High` step 2 is followed by closed-form matting (`closed_form`, Levin,
//! Lischinski and Weiss 2008) over the band, started from the guided-filter matte.
//!
//! Colours are worked on as displayed (sRGB-encoded) values 0..1.

#![allow(clippy::needless_range_loop)]

use nvp_core::TiledMask;

pub mod closed_form;
pub use closed_form::{ClosedForm, closed_form_matte};

use crate::guided::{box_sum, guided_color};
use crate::par::{par_chunks, par_map};
use crate::selecttools::{RefineParams, mask_from_fn, refine_selection};

/// New colours for a rectangle of the picture: x0, y0, width, height and RGB8 row by row.
pub type Patch = (usize, usize, usize, usize, Vec<[u8; 3]>);

/// Trimap values.
pub const TRI_BG: u8 = 0;
pub const TRI_UNKNOWN: u8 = 128;
pub const TRI_FG: u8 = 255;

/// The largest edge radius in pixels.
pub const MAX_RADIUS: f32 = 250.0;

const INF: f32 = 1e20;

// ------------------------------------------------------------------ distance transform

/// One dimension of the squared distance transform: the lower envelope of parabolas rooted at
/// `f` (Felzenszwalb and Huttenlocher, section 3).
fn dt1(f: &[f32], out: &mut [f32]) {
    let n = f.len();
    if n == 0 {
        return;
    }
    // In f64: squares of positions on big pictures do not fit the precision of f32.
    let big = f64::from(INF);
    let val = |q: usize| f64::from(f[q]) + (q as f64) * (q as f64);
    let mut v = vec![0usize; n];
    let mut z = vec![0.0f64; n + 1];
    let mut k = 0usize;
    z[0] = -big;
    z[1] = big;
    for q in 1..n {
        let mut s = (val(q) - val(v[k])) / (2.0 * (q - v[k]) as f64);
        while k > 0 && s <= z[k] {
            k -= 1;
            s = (val(q) - val(v[k])) / (2.0 * (q - v[k]) as f64);
        }
        k += 1;
        v[k] = q;
        z[k] = s;
        z[k + 1] = big;
    }
    let mut k = 0;
    for q in 0..n {
        while z[k + 1] < q as f64 {
            k += 1;
        }
        let d = q as f64 - v[k] as f64;
        out[q] = (d * d + f64::from(f[v[k]])) as f32;
    }
}

/// The Euclidean distance from every pixel to the nearest pixel where `seed` is true (0 on the
/// seeds; a huge number everywhere when there is no seed).
pub fn distance_to(seed: &[bool], w: usize, h: usize) -> Vec<f32> {
    if w == 0 || h == 0 {
        return Vec::new();
    }
    // Columns first, then rows.
    let cols: Vec<Vec<f32>> = crate::par::par_lines(w, |x| {
        let f: Vec<f32> = (0..h)
            .map(|y| if seed[y * w + x] { 0.0 } else { INF })
            .collect();
        let mut out = vec![0.0f32; h];
        dt1(&f, &mut out);
        out
    });
    let mut out = vec![0.0f32; w * h];
    par_chunks(&mut out, w, |first, chunk| {
        let y0 = first / w;
        for (r, row) in chunk.chunks_mut(w).enumerate() {
            let y = y0 + r;
            let f: Vec<f32> = (0..w).map(|x| cols[x][y]).collect();
            dt1(&f, row);
            for v in row.iter_mut() {
                *v = if *v >= INF * 0.5 { INF } else { v.sqrt() };
            }
        }
    });
    out
}

// ------------------------------------------------------------------ trimap

/// The colour of a pixel of an RGBA8 picture as 0..1 values.
fn rgb(px: [u8; 4]) -> [f32; 3] {
    [px[0], px[1], px[2]].map(|c| f32::from(c) / 255.0)
}

/// Sobel gradient magnitude (largest of the three channels), so that the gradient summed across a
/// step edge equals its contrast.
fn gradient(image: &[[u8; 4]], w: usize, h: usize) -> Vec<f32> {
    par_map(w, h, |x, y| {
        let at = |dx: i64, dy: i64| -> [f32; 3] {
            let xx = (x as i64 + dx).clamp(0, w as i64 - 1) as usize;
            let yy = (y as i64 + dy).clamp(0, h as i64 - 1) as usize;
            rgb(image[yy * w + xx])
        };
        let mut best = 0.0f32;
        for c in 0..3 {
            let gx = (at(1, -1)[c] + 2.0 * at(1, 0)[c] + at(1, 1)[c])
                - (at(-1, -1)[c] + 2.0 * at(-1, 0)[c] + at(-1, 1)[c]);
            let gy = (at(-1, 1)[c] + 2.0 * at(0, 1)[c] + at(1, 1)[c])
                - (at(-1, -1)[c] + 2.0 * at(0, -1)[c] + at(1, -1)[c]);
            best = best.max((gx * gx + gy * gy).sqrt() / 8.0);
        }
        best
    })
}

/// The trimap of a selection (`alpha`, 0..1 per pixel): `TRI_UNKNOWN` within `radius` of the edge
/// and wherever the selection is partly selected, `TRI_FG` / `TRI_BG` elsewhere. With `smart`
/// (the picture), each part of the edge gets its own band width (see the module notes).
pub fn trimap(
    alpha: &[f32],
    w: usize,
    h: usize,
    radius: f32,
    smart: Option<&[[u8; 4]]>,
) -> Vec<u8> {
    let radius = radius.clamp(0.0, MAX_RADIUS);
    let inside: Vec<bool> = alpha.iter().map(|a| *a >= 0.5).collect();
    let outside: Vec<bool> = inside.iter().map(|i| !i).collect();
    let (d_in, d_out) = if radius > 0.0 {
        (distance_to(&outside, w, h), distance_to(&inside, w, h))
    } else {
        (Vec::new(), Vec::new())
    };
    let field = match smart {
        Some(img) if radius > 1.5 => Some(smart_radius(img, &inside, w, h, radius)),
        _ => None,
    };
    // The distance of every pixel to the edge, on its own side.
    let edge: Vec<f32> = if radius > 0.0 {
        (0..w * h)
            .map(|i| if inside[i] { d_in[i] } else { d_out[i] } - 0.5)
            .collect()
    } else {
        Vec::new()
    };
    // How far the deepest pixel nearby lies from the edge (about half the local thickness of
    // the object or of the gap). The band never takes more than half of it, so a part of the
    // selection narrower than the band keeps a known core in its middle (without one the matte
    // has nothing to say "selected" and the part vanishes).
    let deep = if radius > 0.0 {
        // Twice the band, so that next to a part thick enough for the whole band the deepest
        // pixel found is at least twice the band away from the edge (nothing changes there).
        // Each side is looked at on its own.
        let reach = 2 * radius.ceil() as usize;
        let side = |want: bool| {
            let v: Vec<f32> = (0..w * h)
                .map(|i| if inside[i] == want { edge[i] } else { 0.0 })
                .collect();
            max_filter(&v, w, h, reach)
        };
        let (deep_in, deep_out) = (side(true), side(false));
        (0..w * h)
            .map(|i| if inside[i] { deep_in[i] } else { deep_out[i] })
            .collect()
    } else {
        Vec::new()
    };
    let mut out = vec![TRI_BG; w * h];
    par_chunks(&mut out, w, |first, chunk| {
        for (j, o) in chunk.iter_mut().enumerate() {
            let i = first + j;
            let a = alpha[i];
            if a > 0.02 && a < 0.98 {
                *o = TRI_UNKNOWN;
                continue;
            }
            if radius > 0.0 {
                let edge = edge[i];
                let r = field
                    .as_ref()
                    .map_or(radius, |f| f[i])
                    .min(0.5 * deep[i].min(INF));
                if edge < r {
                    *o = TRI_UNKNOWN;
                    continue;
                }
            }
            *o = if inside[i] { TRI_FG } else { TRI_BG };
        }
    });
    out
}

/// The largest value of `v` in the (2r + 1) square window around every pixel (cut at the
/// picture's border). Separable, with the running maxima of van Herk and Gil and Werman, so the
/// cost does not grow with `r`.
fn max_filter(v: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    if r == 0 || w == 0 || h == 0 {
        return v.to_vec();
    }
    // One line of `n` values read with `get(k)`; written to `put(k, value)`.
    fn line(n: usize, r: usize, get: impl Fn(usize) -> f32, mut put: impl FnMut(usize, f32)) {
        let span = 2 * r + 1;
        let len = n + 2 * r;
        let at = |k: usize| {
            if k < r || k - r >= n {
                f32::NEG_INFINITY
            } else {
                get(k - r)
            }
        };
        let mut fwd = vec![f32::NEG_INFINITY; len];
        let mut bwd = vec![f32::NEG_INFINITY; len];
        for k in 0..len {
            fwd[k] = if k % span == 0 {
                at(k)
            } else {
                fwd[k - 1].max(at(k))
            };
        }
        for k in (0..len).rev() {
            bwd[k] = if k % span == span - 1 || k + 1 == len {
                at(k)
            } else {
                bwd[k + 1].max(at(k))
            };
        }
        // The window of output k covers padded k .. k + 2r.
        for k in 0..n {
            put(k, bwd[k].max(fwd[k + 2 * r]));
        }
    }
    let mut rows = vec![0.0f32; w * h];
    par_chunks(&mut rows, w, |first, chunk| {
        for (y, row) in chunk.chunks_mut(w).enumerate() {
            let base = first + y * w;
            line(w, r, |k| v[base + k], |k, m| row[k] = m);
        }
    });
    let mut out = vec![0.0f32; w * h];
    for x in 0..w {
        line(h, r, |k| rows[k * w + x], |k, m| out[k * w + x] = m);
    }
    out
}

/// The band half-width to use at every pixel: the width found at the nearby edge pixels.
fn smart_radius(image: &[[u8; 4]], inside: &[bool], w: usize, h: usize, radius: f32) -> Vec<f32> {
    let g = gradient(image, w, h);
    let rr = radius.ceil() as usize;
    let near = box_sum(&g, w, h, 2);
    let wide = box_sum(&g, w, h, rr);
    // Edge pixels: selected pixels with an unselected 4-neighbour.
    let edge: Vec<f32> = par_map(w, h, |x, y| {
        let i = y * w + x;
        let off = |xx: usize, yy: usize| !inside[yy * w + xx];
        let is_edge = inside[i]
            && ((x > 0 && off(x - 1, y))
                || (x + 1 < w && off(x + 1, y))
                || (y > 0 && off(x, y - 1))
                || (y + 1 < h && off(x, y + 1)));
        if is_edge { 1.0 } else { 0.0 }
    });
    let local: Vec<f32> = par_map(w, h, |x, y| {
        let i = y * w + x;
        if edge[i] == 0.0 {
            return 0.0;
        }
        // Means over the two windows (clipped at the border).
        let cn = window_count(x, y, w, h, 2);
        let cw = window_count(x, y, w, h, rr);
        let (en, ew) = (near[i] / cn, wide[i] / cw);
        let span = (2 * rr + 1) as f32;
        let spread = if en < 1e-4 {
            span
        } else {
            (ew / en * span).min(span)
        };
        (0.5 * spread - 1.0).clamp(1.5, radius)
    });
    let num = box_sum(&local, w, h, rr);
    let den = box_sum(&edge, w, h, rr);
    (0..w * h)
        .map(|i| {
            if den[i] < 0.5 {
                radius
            } else {
                num[i] / den[i]
            }
        })
        .collect()
}

fn window_count(x: usize, y: usize, w: usize, h: usize, r: usize) -> f32 {
    let cx = (x + r + 1).min(w) - x.saturating_sub(r);
    let cy = (y + r + 1).min(h) - y.saturating_sub(r);
    (cx * cy) as f32
}

// ------------------------------------------------------------------ matte

/// The smallest rectangle (x0, y0, x1, y1) holding every pixel where `pick` is true, grown by
/// `pad` and cut to the picture.
fn bbox_where(
    w: usize,
    h: usize,
    pad: usize,
    pick: impl Fn(usize) -> bool,
) -> Option<(usize, usize, usize, usize)> {
    let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
    for y in 0..h {
        for x in 0..w {
            if pick(y * w + x) {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x + 1);
                y1 = y1.max(y + 1);
            }
        }
    }
    (x0 != usize::MAX).then(|| {
        (
            x0.saturating_sub(pad),
            y0.saturating_sub(pad),
            (x1 + pad).min(w),
            (y1 + pad).min(h),
        )
    })
}

/// Alpha for every pixel: known pixels of the trimap keep 0 or 1, unknown ones get the alpha of
/// the colour-guided filter fitted on the known pixels around them. `radius` is the band
/// radius the trimap was made with (it sets the filter's window).
pub fn guided_matte(
    image: &[[u8; 4]],
    alpha: &[f32],
    trimap: &[u8],
    w: usize,
    h: usize,
    radius: f32,
) -> Vec<f32> {
    // Windows as wide as the band, so that a window centred in it reaches known pixels on both
    // sides.
    let r = radius.clamp(0.0, MAX_RADIUS).ceil() as usize + 2;
    let mut out: Vec<f32> = trimap
        .iter()
        .zip(alpha)
        .map(|(t, a)| match *t {
            TRI_FG => 1.0,
            TRI_BG => 0.0,
            _ => *a,
        })
        .collect();
    let Some((x0, y0, x1, y1)) = bbox_where(w, h, 2 * r + 1, |i| trimap[i] == TRI_UNKNOWN) else {
        return out;
    };
    let (cw, ch) = (x1 - x0, y1 - y0);
    let at = |x: usize, y: usize| (y0 + y) * w + x0 + x;
    let guide: Vec<[f32; 3]> = par_map(cw, ch, |x, y| rgb(image[at(x, y)]));
    let p: Vec<f32> = (0..cw * ch).map(|i| out[at(i % cw, i / cw)]).collect();
    let weight: Vec<f32> = (0..cw * ch)
        .map(|i| {
            if trimap[at(i % cw, i / cw)] == TRI_UNKNOWN {
                0.0
            } else {
                1.0
            }
        })
        .collect();
    let q = guided_color(&guide, &p, Some(&weight), cw, ch, r, 1e-4);
    for y in 0..ch {
        for x in 0..cw {
            let i = at(x, y);
            if trimap[i] == TRI_UNKNOWN {
                // A small dead zone at both ends, so flat areas come out exactly 0 or 1.
                out[i] = ((q[y * cw + x] - 0.02) / 0.96).clamp(0.0, 1.0);
            }
        }
    }
    out
}

// ------------------------------------------------------------------ foreground estimation

/// Smoothness weights of the multilevel estimator (the paper's defaults).
const EPS_R: f32 = 5e-3;
const OMEGA: f32 = 0.1;

/// Nearest-neighbour resampling of a `w` x `h` picture to `nw` x `nh`.
fn resize_nearest<T: Copy + Send + Sync + Default>(
    v: &[T],
    w: usize,
    h: usize,
    nw: usize,
    nh: usize,
) -> Vec<T> {
    par_map(nw, nh, |x, y| {
        let sx = ((x * w) / nw).min(w - 1);
        let sy = ((y * h) / nh).min(h - 1);
        v[sy * w + sx]
    })
}

/// The foreground colour of every pixel, estimated from the picture and its alpha by the
/// multilevel method (see the module notes). Pixels with alpha 1 come out as the picture.
pub fn estimate_foreground(image: &[[f32; 3]], alpha: &[f32], w: usize, h: usize) -> Vec<[f32; 3]> {
    if w == 0 || h == 0 {
        return Vec::new();
    }
    let n = w * h;
    let mean = {
        let mut s = [0.0f64; 3];
        for p in image {
            for c in 0..3 {
                s[c] += f64::from(p[c]);
            }
        }
        s.map(|v| (v / n as f64) as f32)
    };
    let levels = (w.max(h) as f32).log2().ceil().max(1.0) as u32;
    let mut f = vec![mean; 1];
    let mut b = vec![mean; 1];
    let (mut pw, mut ph) = (1usize, 1usize);
    for level in 0..=levels {
        let t = level as f32 / levels as f32;
        let lw = ((w as f32).powf(t).round() as usize).clamp(1, w);
        let lh = ((h as f32).powf(t).round() as usize).clamp(1, h);
        let img = resize_nearest(image, w, h, lw, lh);
        let al = resize_nearest(alpha, w, h, lw, lh);
        f = resize_nearest(&f, pw, ph, lw, lh);
        b = resize_nearest(&b, pw, ph, lw, lh);
        let sweeps = if lw <= 32 && lh <= 32 { 10 } else { 3 };
        for _ in 0..sweeps {
            let (nf, nb) = sweep(&img, &al, &f, &b, lw, lh);
            f = nf;
            b = nb;
        }
        pw = lw;
        ph = lh;
    }
    f
}

/// One Jacobi sweep of the per-pixel least-squares solve.
fn sweep(
    img: &[[f32; 3]],
    al: &[f32],
    f: &[[f32; 3]],
    b: &[[f32; 3]],
    w: usize,
    h: usize,
) -> (Vec<[f32; 3]>, Vec<[f32; 3]>) {
    let fb: Vec<([f32; 3], [f32; 3])> = par_map(w, h, |x, y| {
        let i = y * w + x;
        let a = al[i];
        let mut wsum = 0.0f32;
        let mut sf = [0.0f32; 3];
        let mut sb = [0.0f32; 3];
        let mut add = |j: usize| {
            let wt = EPS_R + OMEGA * (a - al[j]).abs();
            wsum += wt;
            for c in 0..3 {
                sf[c] += wt * f[j][c];
                sb[c] += wt * b[j][c];
            }
        };
        if x > 0 {
            add(i - 1);
        }
        if x + 1 < w {
            add(i + 1);
        }
        if y > 0 {
            add(i - w);
        }
        if y + 1 < h {
            add(i + w);
        }
        let a11 = a * a + wsum;
        let a12 = a * (1.0 - a);
        let a22 = (1.0 - a) * (1.0 - a) + wsum;
        let det = a11 * a22 - a12 * a12;
        let mut nf = f[i];
        let mut nb = b[i];
        if det.abs() > 1e-12 {
            for c in 0..3 {
                let r1 = a * img[i][c] + sf[c];
                let r2 = (1.0 - a) * img[i][c] + sb[c];
                nf[c] = ((a22 * r1 - a12 * r2) / det).clamp(0.0, 1.0);
                nb[c] = ((a11 * r2 - a12 * r1) / det).clamp(0.0, 1.0);
            }
        }
        (nf, nb)
    });
    fb.into_iter().unzip()
}

/// Colours with the background taken out of the edge: inside the rectangle around every partly
/// selected pixel the foreground is estimated, and partly selected pixels move `amount` (0..1) of
/// the way from the picture's colour to it. Returns the rectangle (x0, y0, width, height) and its
/// new colours (RGB8), or `None` when nothing is partly selected.
pub fn decontaminate(
    image: &[[u8; 4]],
    alpha: &[f32],
    w: usize,
    h: usize,
    amount: f32,
) -> Option<Patch> {
    let soft = |a: f32| a > 0.002 && a < 0.998;
    let (x0, y0, x1, y1) = bbox_where(w, h, 16, |i| soft(alpha[i]))?;
    let (cw, ch) = (x1 - x0, y1 - y0);
    let at = |x: usize, y: usize| (y0 + y) * w + x0 + x;
    let img: Vec<[f32; 3]> = par_map(cw, ch, |x, y| rgb(image[at(x, y)]));
    let al: Vec<f32> = par_map(cw, ch, |x, y| alpha[at(x, y)]);
    let fg = estimate_foreground(&img, &al, cw, ch);
    let amount = amount.clamp(0.0, 1.0);
    let colours = par_map(cw, ch, |x, y| {
        let i = y * cw + x;
        let k = if al[i] >= 0.998 { 0.0 } else { amount };
        [0, 1, 2].map(|c| {
            let v = img[i][c] + k * (fg[i][c] - img[i][c]);
            (v.clamp(0.0, 1.0) * 255.0).round() as u8
        })
    });
    Some((x0, y0, cw, ch, colours))
}

// ------------------------------------------------------------------ the whole pipeline

/// How the alpha of the edge band is worked out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum MatteQuality {
    /// The colour-guided filter fitted on the known pixels (fast, live).
    #[default]
    Fast,
    /// Closed-form matting over the band, started from the fast matte (slower, finer hair).
    High,
}

impl MatteQuality {
    pub const ALL: [MatteQuality; 2] = [MatteQuality::Fast, MatteQuality::High];
    /// The names agents use.
    pub const CODES: [&'static str; 2] = ["fast", "high"];

    pub fn label(self) -> &'static str {
        match self {
            MatteQuality::Fast => "Fast",
            MatteQuality::High => "High quality",
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            MatteQuality::Fast => "fast",
            MatteQuality::High => "high",
        }
    }

    pub fn from_code(code: &str) -> Option<MatteQuality> {
        MatteQuality::ALL.into_iter().find(|q| q.code() == code)
    }
}

/// Every setting of Select and Mask.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MatteParams {
    /// Width of the edge band looked at, in pixels (0 = no image-aware step).
    pub radius: f32,
    /// Let each part of the edge choose its own band width.
    pub smart: bool,
    /// The mask-only edge tools applied after the matte.
    pub refine: RefineParams,
    /// Take the background's colour out of the edge pixels (only for outputs with new pixels).
    pub decontaminate: bool,
    /// How much (0..1).
    pub amount: f32,
    /// Fast (guided filter) or high quality (closed-form matting) alpha in the band.
    pub quality: MatteQuality,
}

impl Default for MatteParams {
    fn default() -> Self {
        Self {
            radius: 0.0,
            smart: false,
            refine: RefineParams::default(),
            decontaminate: false,
            amount: 1.0,
            quality: MatteQuality::Fast,
        }
    }
}

impl MatteParams {
    /// The same settings for a picture `scale` times as big (radius and pixel distances scaled).
    pub fn scaled(&self, scale: f32) -> Self {
        let s = |v: u32| ((v as f32 * scale).round() as u32).min(if v > 0 { u32::MAX } else { 0 });
        let mut p = *self;
        p.radius = self.radius * scale;
        p.refine.smooth = s(self.refine.smooth).max(u32::from(self.refine.smooth > 0));
        p.refine.feather = s(self.refine.feather).max(u32::from(self.refine.feather > 0));
        p.refine.shift = (self.refine.shift as f32 * scale).round() as i32;
        p
    }
}

/// The result of `select_and_mask`.
pub struct Matte {
    pub mask: TiledMask,
    /// The trimap (`TRI_*` per pixel), for showing the edge band.
    pub trimap: Vec<u8>,
    /// Decontaminated colours of a rectangle (x0, y0, width, height, RGB8), when asked for.
    pub colours: Option<Patch>,
}

/// The selection as dense alpha values 0..1.
pub fn mask_alpha(mask: &TiledMask) -> Vec<f32> {
    let (w, h) = (mask.width() as usize, mask.height() as usize);
    par_map(w, h, |x, y| f32::from(mask.get(x as u32, y as u32)) / 255.0)
}

/// Refines `mask` against `image` (RGBA8, sRGB, straight alpha, as big as the mask): trimap,
/// matte, the edge tools, then (if asked) decontaminated colours.
pub fn select_and_mask(image: &[[u8; 4]], mask: &TiledMask, p: &MatteParams) -> Matte {
    select_and_mask_banded(image, mask, p, None)
}

/// `select_and_mask` with a painted edge band (the Refine Edge brush): where `band` is 128 or
/// more the pixel is unknown whatever the radius says, where it is 1..127 the pixel is known
/// (selected or not as the selection says); 0 leaves the trimap alone.
pub fn select_and_mask_banded(
    image: &[[u8; 4]],
    mask: &TiledMask,
    p: &MatteParams,
    band: Option<&TiledMask>,
) -> Matte {
    let (w, h) = (mask.width() as usize, mask.height() as usize);
    let alpha = mask_alpha(mask);
    let radius = p.radius.clamp(0.0, MAX_RADIUS);
    let usable = image.len() == w * h && w > 0 && h > 0;
    let mut tri = trimap(
        &alpha,
        w,
        h,
        radius,
        if p.smart && usable { Some(image) } else { None },
    );
    let mut painted = false;
    if let Some(b) = band.filter(|b| b.width() == mask.width() && b.height() == mask.height()) {
        let ts = nvp_core::pixels::TILE_SIZE as usize;
        for (key, data) in b.tiles() {
            let (tx, ty) = (key.0 as usize * ts, key.1 as usize * ts);
            for (k, v) in data.iter().enumerate() {
                let (x, y) = (tx + k % ts, ty + k / ts);
                if *v == 0 || x >= w || y >= h {
                    continue;
                }
                let i = y * w + x;
                tri[i] = if *v >= 128 {
                    painted = true;
                    TRI_UNKNOWN
                } else if alpha[i] >= 0.5 {
                    TRI_FG
                } else {
                    TRI_BG
                };
            }
        }
    }
    let unknown = tri.contains(&TRI_UNKNOWN);
    let matted = if usable && unknown && (radius > 0.0 || painted) {
        // A painted band needs windows wide enough to reach across it (a Refine Hair stroke can
        // make it wider than the radius).
        let r = if painted {
            radius
                .max(12.0)
                .max(band_half_width(&tri, w, h).min(MAX_RADIUS))
        } else {
            radius
        };
        let fast = guided_matte(image, &alpha, &tri, w, h, r);
        match p.quality {
            MatteQuality::Fast => fast,
            MatteQuality::High => closed_form_matte(image, &tri, &fast, w, h).alpha,
        }
    } else {
        alpha.clone()
    };
    // Last resort: a matte that lost every selected pixel of a selection that had some says
    // nothing useful, so the rough selection is kept instead of an empty one.
    let lost = matted.iter().all(|a| *a < 0.5) && alpha.iter().any(|a| *a >= 0.5);
    let matted = if lost { alpha } else { matted };
    let m = mask_from_fn(w as u32, h as u32, |i| {
        (matted[i].clamp(0.0, 1.0) * 255.0).round() as u8
    });
    let mask = if p.refine.is_identity() {
        m
    } else {
        refine_selection(&m, &p.refine)
    };
    let colours = if p.decontaminate && usable {
        decontaminate(image, &mask_alpha(&mask), w, h, p.amount)
    } else {
        None
    };
    Matte {
        mask,
        trimap: tri,
        colours,
    }
}

/// The largest distance from an unknown pixel of a trimap to the nearest known one (half the
/// width of the widest part of the band).
pub fn band_half_width(trimap: &[u8], w: usize, h: usize) -> f32 {
    let known: Vec<bool> = trimap.iter().map(|t| *t != TRI_UNKNOWN).collect();
    let d = distance_to(&known, w, h);
    d.iter()
        .zip(trimap)
        .filter(|(_, t)| **t == TRI_UNKNOWN)
        .map(|(v, _)| *v)
        .filter(|v| *v < INF * 0.5)
        .fold(0.0f32, f32::max)
}

/// The distance from every pixel to the selection's edge (the 50 % line between selected and
/// unselected pixels; 0.5 for the pixels right next to it). A huge number everywhere when the
/// selection has no edge.
pub fn edge_distance(mask: &TiledMask) -> Vec<f32> {
    let (w, h) = (mask.width() as usize, mask.height() as usize);
    let inside: Vec<bool> = mask_alpha(mask).iter().map(|a| *a >= 0.5).collect();
    let outside: Vec<bool> = inside.iter().map(|i| !i).collect();
    let d_in = distance_to(&outside, w, h);
    let d_out = distance_to(&inside, w, h);
    (0..w * h)
        .map(|i| {
            let d = if inside[i] { d_in[i] } else { d_out[i] };
            if d >= INF * 0.5 { INF } else { d - 0.5 }
        })
        .collect()
}

/// How many pixels of a `w` x `h` picture make one of its copy reduced to `max_side`.
pub fn reduce_factor(w: usize, h: usize, max_side: usize) -> usize {
    w.max(h).div_ceil(max_side.max(1)).max(1)
}

/// A mask reduced by `f` (box averages; the reduced pixel x covers x * f .. (x + 1) * f).
pub fn reduce_mask(mask: &TiledMask, f: usize) -> TiledMask {
    let (w, h) = (mask.width() as usize, mask.height() as usize);
    if f <= 1 {
        return mask.clone();
    }
    let (nw, nh) = (w.div_ceil(f), h.div_ceil(f));
    mask_from_fn(nw as u32, nh as u32, |i| {
        let (x, y) = (i % nw, i / nw);
        let mut s = 0u32;
        let mut n = 0u32;
        for yy in y * f..((y + 1) * f).min(h) {
            for xx in x * f..((x + 1) * f).min(w) {
                s += u32::from(mask.get(xx as u32, yy as u32));
                n += 1;
            }
        }
        ((s + n / 2) / n.max(1)) as u8
    })
}

/// A reduced copy of a picture and its selection whose longer side is at most `max_side` (box
/// averages; straight colours averaged by alpha weight). Returns the copies, their size and the
/// scale (reduced / full). Pictures that already fit come back as they are (scale 1).
pub fn reduce(
    image: &[[u8; 4]],
    mask: &TiledMask,
    max_side: usize,
) -> (Vec<[u8; 4]>, TiledMask, usize, usize, f32) {
    let (w, h) = (mask.width() as usize, mask.height() as usize);
    let f = reduce_factor(w, h, max_side);
    if f <= 1 || w == 0 || h == 0 {
        return (image.to_vec(), mask.clone(), w, h, 1.0);
    }
    let (nw, nh) = (w.div_ceil(f), h.div_ceil(f));
    let img = par_map(nw, nh, |x, y| {
        let mut s = [0.0f32; 4];
        let mut n = 0.0f32;
        for yy in y * f..((y + 1) * f).min(h) {
            for xx in x * f..((x + 1) * f).min(w) {
                let px = image.get(yy * w + xx).copied().unwrap_or([0; 4]);
                let a = f32::from(px[3]);
                for c in 0..3 {
                    s[c] += f32::from(px[c]) * a;
                }
                s[3] += a;
                n += 1.0;
            }
        }
        if s[3] <= 0.0 {
            return [0; 4];
        }
        [
            (s[0] / s[3]).round() as u8,
            (s[1] / s[3]).round() as u8,
            (s[2] / s[3]).round() as u8,
            (s[3] / n).round() as u8,
        ]
    });
    (img, reduce_mask(mask, f), nw, nh, 1.0 / f as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn brute(seed: &[bool], w: usize, h: usize) -> Vec<f32> {
        (0..w * h)
            .map(|i| {
                let (x, y) = ((i % w) as f32, (i / w) as f32);
                (0..w * h)
                    .filter(|j| seed[*j])
                    .map(|j| {
                        let (sx, sy) = ((j % w) as f32, (j / w) as f32);
                        ((x - sx).powi(2) + (y - sy).powi(2)).sqrt()
                    })
                    .fold(INF, f32::min)
            })
            .collect()
    }

    #[test]
    fn the_distance_transform_is_exact() {
        let (w, h) = (23, 17);
        for seed_rule in [3usize, 7, 41, 97] {
            let seed: Vec<bool> = (0..w * h)
                .map(|i| (i * 2654435761usize) % seed_rule == 1)
                .collect();
            let got = distance_to(&seed, w, h);
            let want = brute(&seed, w, h);
            for i in 0..w * h {
                if want[i] >= INF {
                    assert!(got[i] >= INF);
                } else {
                    assert!(
                        (got[i] - want[i]).abs() < 1e-3,
                        "{i}: {} vs {}",
                        got[i],
                        want[i]
                    );
                }
            }
        }
        assert!(distance_to(&[false; 12], 4, 3).iter().all(|d| *d >= INF));
    }

    /// A `w` x `h` picture with colour `left` where x < `edge` and `right` elsewhere, with a
    /// linear ramp of `soft` pixels centred on the edge.
    fn two_colours(
        w: usize,
        h: usize,
        edge: f32,
        soft: f32,
        left: [u8; 3],
        right: [u8; 3],
    ) -> (Vec<[u8; 4]>, Vec<f32>) {
        let mut img = Vec::new();
        let mut cover = Vec::new();
        for _y in 0..h {
            for x in 0..w {
                let t = if soft <= 0.0 {
                    if (x as f32) < edge { 0.0 } else { 1.0 }
                } else {
                    ((x as f32 + 0.5 - (edge - soft / 2.0)) / soft).clamp(0.0, 1.0)
                };
                let c = [0, 1, 2].map(|k| {
                    (f32::from(left[k]) * (1.0 - t) + f32::from(right[k]) * t).round() as u8
                });
                img.push([c[0], c[1], c[2], 255]);
                cover.push(1.0 - t);
            }
        }
        (img, cover)
    }

    fn mask_left_of(w: usize, h: usize, x_edge: usize) -> TiledMask {
        mask_from_fn(w as u32, h as u32, |i| if i % w < x_edge { 255 } else { 0 })
    }

    #[test]
    fn the_band_has_the_radius_and_soft_pixels_are_unknown() {
        let (w, h) = (40, 10);
        let mut alpha: Vec<f32> = (0..w * h)
            .map(|i| if i % w < 20 { 1.0 } else { 0.0 })
            .collect();
        alpha[5 * w + 2] = 0.5;
        let t = trimap(&alpha, w, h, 4.0, None);
        let row: Vec<u8> = t[3 * w..4 * w].to_vec();
        // Edge between x = 19 and 20: distances 0.5, 1.5, ... from it.
        for x in 0..w {
            let d = if x < 20 {
                19.5 - x as f32
            } else {
                x as f32 - 19.5
            };
            let want = if d < 4.0 {
                TRI_UNKNOWN
            } else if x < 20 {
                TRI_FG
            } else {
                TRI_BG
            };
            assert_eq!(row[x], want, "x = {x}");
        }
        assert_eq!(
            t[5 * w + 2],
            TRI_UNKNOWN,
            "an already soft pixel is unknown"
        );
        // Radius 0: only the soft pixel.
        let t0 = trimap(&alpha, w, h, 0.0, None);
        assert_eq!(t0.iter().filter(|v| **v == TRI_UNKNOWN).count(), 1);
    }

    #[test]
    fn smart_radius_narrows_the_band_on_hard_edges_and_keeps_it_on_soft_ones() {
        let (w, h) = (80, 20);
        let alpha: Vec<f32> = (0..w * h)
            .map(|i| if i % w < 40 { 1.0 } else { 0.0 })
            .collect();
        let band = |img: &[[u8; 4]]| {
            let t = trimap(&alpha, w, h, 16.0, Some(img));
            t[10 * w..11 * w]
                .iter()
                .filter(|v| **v == TRI_UNKNOWN)
                .count()
        };
        let (hard, _) = two_colours(w, h, 40.0, 0.0, [230, 230, 230], [20, 20, 20]);
        let (soft, _) = two_colours(w, h, 40.0, 24.0, [230, 230, 230], [20, 20, 20]);
        let (nh, ns) = (band(&hard), band(&soft));
        assert!(nh <= 4, "hard edge band {nh}");
        assert!(ns >= 16, "soft edge band {ns}");
        // Without smart radius both have the full band.
        assert_eq!(
            trimap(&alpha, w, h, 16.0, None)[10 * w..11 * w]
                .iter()
                .filter(|v| **v == TRI_UNKNOWN)
                .count(),
            32
        );
    }

    #[test]
    fn a_hard_image_edge_gives_a_hard_matte_even_when_the_selection_misses_it() {
        let (w, h) = (60, 16);
        let (img, _) = two_colours(w, h, 27.0, 0.0, [200, 60, 40], [30, 90, 200]);
        // The selection's edge is 3 px right of the image edge.
        let mask = mask_left_of(w, h, 30);
        let p = MatteParams {
            radius: 8.0,
            ..MatteParams::default()
        };
        let out = select_and_mask(&img, &mask, &p);
        for x in 0..w {
            let v = out.mask.get(x as u32, 8);
            let want = if x < 27 { 255 } else { 0 };
            assert!(
                (i32::from(v) - want).abs() <= 3,
                "x = {x}: {v} (want {want})"
            );
        }
    }

    #[test]
    fn a_soft_image_edge_gives_a_matte_that_follows_it() {
        let (w, h) = (64, 16);
        let (img, cover) = two_colours(w, h, 32.0, 12.0, [240, 240, 240], [10, 10, 10]);
        let mask = mask_left_of(w, h, 32);
        let p = MatteParams {
            radius: 12.0,
            ..MatteParams::default()
        };
        let out = select_and_mask(&img, &mask, &p);
        let mut prev = 256;
        for x in 0..w {
            let v = i32::from(out.mask.get(x as u32, 8));
            assert!(v <= prev, "not falling at x = {x}");
            prev = v;
            let want = cover[8 * w + x] * 255.0;
            assert!((v as f32 - want).abs() < 30.0, "x = {x}: {v} vs {want}");
        }
        // There really are partial values in the ramp.
        assert!((100..160).contains(&out.mask.get(32, 8)));
    }

    #[test]
    fn decontaminated_edge_pixels_lose_the_background_tint() {
        let (w, h) = (48, 12);
        let fgc = [0.9f32, 0.15, 0.1];
        let bgc = [0.1f32, 0.2, 0.9];
        let mut img = Vec::new();
        let mut alpha = Vec::new();
        for _y in 0..h {
            for x in 0..w {
                let a = ((28.0 - x as f32) / 16.0).clamp(0.0, 1.0);
                let c =
                    [0, 1, 2].map(|k| ((a * fgc[k] + (1.0 - a) * bgc[k]) * 255.0).round() as u8);
                img.push([c[0], c[1], c[2], 255]);
                alpha.push(a);
            }
        }
        let (x0, y0, cw, _ch, colours) = decontaminate(&img, &alpha, w, h, 1.0).unwrap();
        // A half-covered pixel was half blue; now it is close to the foreground red.
        let x = 20;
        assert!((alpha[6 * w + x] - 0.5).abs() < 0.01);
        let c = colours[(6 - y0) * cw + (x - x0)];
        let before = img[6 * w + x];
        assert!(c[2] < before[2] / 2, "blue {} -> {}", before[2], c[2]);
        assert!(c[0] > before[0], "red {} -> {}", before[0], c[0]);
        let err: f32 = (0..3)
            .map(|k| (f32::from(c[k]) / 255.0 - fgc[k]).abs())
            .sum();
        assert!(err < 0.3, "foreground estimate off by {err}: {c:?}");
        // Amount 0 changes nothing; a hard mask has nothing to clean.
        let (_, _, _, _, same) = decontaminate(&img, &alpha, w, h, 0.0).unwrap();
        assert_eq!(
            same[(6 - y0) * cw + (x - x0)],
            [before[0], before[1], before[2]]
        );
        let hard: Vec<f32> = alpha.iter().map(|a| a.round()).collect();
        assert!(decontaminate(&img, &hard, w, h, 1.0).is_none());
    }

    #[test]
    fn the_pipeline_runs_the_edge_tools_and_is_repeatable() {
        let (w, h) = (50, 30);
        let (img, _) = two_colours(w, h, 25.0, 0.0, [250, 250, 250], [0, 0, 0]);
        let mask = mask_left_of(w, h, 25);
        let p = MatteParams {
            radius: 4.0,
            smart: true,
            refine: RefineParams {
                shift: 3,
                ..RefineParams::default()
            },
            decontaminate: true,
            amount: 1.0,
            quality: MatteQuality::Fast,
        };
        let a = select_and_mask(&img, &mask, &p);
        let b = select_and_mask(&img, &mask, &p);
        assert_eq!(a.mask.bounds(), b.mask.bounds());
        assert_eq!(a.mask.bounds(), Some((0, 0, 28, 30)), "shifted 3 px right");
        // Without radius only the edge tools run: the same as refine_selection.
        let plain = select_and_mask(
            &img,
            &mask,
            &MatteParams {
                refine: p.refine,
                ..MatteParams::default()
            },
        );
        let want = refine_selection(&mask, &p.refine);
        for x in 0..w as u32 {
            assert_eq!(plain.mask.get(x, 10), want.get(x, 10));
        }
        assert!(plain.colours.is_none());
    }

    #[test]
    fn a_painted_band_is_matted_and_a_painted_keep_is_not() {
        let (w, h) = (60, 16);
        let (img, _) = two_colours(w, h, 24.0, 0.0, [220, 200, 40], [20, 40, 160]);
        let mask = mask_left_of(w, h, 30);
        // No radius: the selection stays where it was ...
        let p = MatteParams::default();
        let plain = select_and_mask_banded(&img, &mask, &p, None);
        assert_eq!(plain.mask.get(26, 8), 255);
        // ... a band painted over x 18..36 snaps the edge to the picture's edge at 24.
        let band = mask_from_fn(w as u32, h as u32, |i| {
            if (18..36).contains(&(i % w)) { 255 } else { 0 }
        });
        let out = select_and_mask_banded(&img, &mask, &p, Some(&band));
        assert!(out.mask.get(26, 8) < 10, "{}", out.mask.get(26, 8));
        assert!(out.mask.get(22, 8) > 245);
        // Painting "keep" over a radius band takes it out again.
        let keep = mask_from_fn(w as u32, h as u32, |_| 1);
        let r = MatteParams {
            radius: 10.0,
            ..MatteParams::default()
        };
        let kept = select_and_mask_banded(&img, &mask, &r, Some(&keep));
        assert!(!kept.trimap.contains(&TRI_UNKNOWN));
        assert_eq!(kept.mask.get(26, 8), 255);
    }

    #[test]
    fn high_quality_follows_soft_and_hard_edges_and_keeps_known_pixels() {
        let (w, h) = (64, 16);
        let (img, cover) = two_colours(w, h, 32.0, 12.0, [240, 240, 240], [10, 10, 10]);
        let mask = mask_left_of(w, h, 32);
        let p = MatteParams {
            radius: 12.0,
            quality: MatteQuality::High,
            ..MatteParams::default()
        };
        let out = select_and_mask(&img, &mask, &p);
        for x in 0..w {
            let v = out.mask.get(x as u32, 8);
            let want = cover[8 * w + x] * 255.0;
            assert!((f32::from(v) - want).abs() < 20.0, "x = {x}: {v} vs {want}");
            match out.trimap[8 * w + x] {
                TRI_FG => assert_eq!(v, 255),
                TRI_BG => assert_eq!(v, 0),
                _ => {}
            }
        }
        // A hard image edge the selection misses by 3 px.
        let (img, _) = two_colours(60, 16, 27.0, 0.0, [200, 60, 40], [30, 90, 200]);
        let out = select_and_mask(
            &img,
            &mask_left_of(60, 16, 30),
            &MatteParams {
                radius: 8.0,
                quality: MatteQuality::High,
                ..MatteParams::default()
            },
        );
        for x in 0..60 {
            let v = i32::from(out.mask.get(x as u32, 8));
            let want = if x < 27 { 255 } else { 0 };
            assert!((v - want).abs() <= 3, "x = {x}: {v}");
        }
        // Flat areas inside the band come out fully selected / unselected.
        let (img, _) = two_colours(200, 120, 100.0, 0.0, [210, 40, 30], [30, 60, 200]);
        let out = select_and_mask(
            &img,
            &mask_left_of(200, 120, 104),
            &MatteParams {
                radius: 8.0,
                quality: MatteQuality::High,
                ..MatteParams::default()
            },
        );
        for x in 90..115 {
            let v = i32::from(out.mask.get(x, 60));
            let want = if x < 100 { 255 } else { 0 };
            assert!((v - want).abs() <= 1, "x = {x}: {v}");
        }
        assert_eq!(MatteQuality::from_code("high"), Some(MatteQuality::High));
        assert_eq!(MatteQuality::from_code("slow"), None);
    }

    #[test]
    fn edge_distance_and_band_width() {
        let (w, h) = (20, 4);
        let d = edge_distance(&mask_left_of(w, h, 10));
        assert!((d[9] - 0.5).abs() < 1e-5 && (d[10] - 0.5).abs() < 1e-5);
        assert!((d[5] - 4.5).abs() < 1e-5 && (d[16] - 6.5).abs() < 1e-5);
        let tri: Vec<u8> = (0..w * h)
            .map(|i| {
                if (6..14).contains(&(i % w)) {
                    TRI_UNKNOWN
                } else {
                    TRI_FG
                }
            })
            .collect();
        assert!((band_half_width(&tri, w, h) - 4.0).abs() < 1e-5);
    }

    /// Timing on a 12 MP picture with an ellipse selection:
    /// `cargo test --release -p nvp-raster --lib matting_timing -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn matting_timing() {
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
        let mask = TiledMask::ellipse(w as u32, h as u32, 620.0, 520.0, 3380.0, 2480.0);
        for (radius, smart, deco) in [
            (10.0, false, false),
            (30.0, true, false),
            (30.0, true, true),
        ] {
            let p = MatteParams {
                radius,
                smart,
                decontaminate: deco,
                ..MatteParams::default()
            };
            let t = std::time::Instant::now();
            let m = select_and_mask(&img, &mask, &p);
            println!(
                "radius {radius} smart {smart} decontaminate {deco}: {:?} (band {} px)",
                t.elapsed(),
                m.trimap.iter().filter(|v| **v == TRI_UNKNOWN).count()
            );
        }
        let t = std::time::Instant::now();
        let (small, sm, _, _, s) = reduce(&img, &mask, 1024);
        let p = MatteParams {
            radius: 30.0,
            smart: true,
            ..MatteParams::default()
        }
        .scaled(s);
        let _ = select_and_mask(&small, &sm, &p);
        println!("reduced preview incl. reduction: {:?}", t.elapsed());
    }

    #[test]
    fn reduced_copies_and_scaled_settings() {
        let (w, h) = (300, 120);
        let (img, _) = two_colours(w, h, 150.0, 0.0, [255, 0, 0], [0, 0, 255]);
        let mask = mask_left_of(w, h, 150);
        let (small, m, nw, nh, s) = reduce(&img, &mask, 100);
        assert_eq!((nw, nh), (100, 40));
        assert!((s - 1.0 / 3.0).abs() < 1e-6);
        assert_eq!(small.len(), nw * nh);
        assert_eq!(m.get(10, 10), 255);
        assert_eq!(m.get(90, 10), 0);
        assert_eq!(small[10 * nw + 10], [255, 0, 0, 255]);
        let p = MatteParams {
            radius: 30.0,
            refine: RefineParams {
                smooth: 1,
                feather: 9,
                contrast: 0.5,
                shift: -6,
            },
            ..MatteParams::default()
        };
        let q = p.scaled(s);
        assert!((q.radius - 10.0).abs() < 1e-4);
        assert_eq!(q.refine.feather, 3);
        assert_eq!(q.refine.smooth, 1, "a setting that is on stays on");
        assert_eq!(q.refine.shift, -2);
        // Small pictures are not reduced.
        let (_, _, a, b, one) = reduce(&small, &m, 1024);
        assert_eq!((a, b, one), (100, 40, 1.0));
    }

    /// A picture of a narrow object (an ellipse or a rectangle) on a plain background and the
    /// object as the rough selection.
    fn narrow_object(ellipse: bool) -> (Vec<[u8; 4]>, TiledMask, usize, usize) {
        let (w, h) = (240usize, 120usize);
        let (cx, cy, rx, ry) = (120.0f32, 60.0f32, 80.0f32, 20.0f32);
        let inside = |x: usize, y: usize| {
            let (dx, dy) = ((x as f32 + 0.5 - cx) / rx, (y as f32 + 0.5 - cy) / ry);
            if ellipse {
                dx * dx + dy * dy <= 1.0
            } else {
                dx.abs() <= 1.0 && dy.abs() <= 1.0
            }
        };
        let img = par_map(w, h, |x, y| {
            if inside(x, y) {
                [200, 60, 40, 255]
            } else {
                [40, 90, 200, 255]
            }
        });
        let mask = mask_from_fn(w as u32, h as u32, |i| {
            if inside(i % w, i / w) { 255 } else { 0 }
        });
        (img, mask, w, h)
    }

    #[test]
    fn a_radius_near_half_the_objects_height_never_gives_an_empty_selection() {
        for ellipse in [true, false] {
            let (img, mask, w, h) = narrow_object(ellipse);
            let object: usize = (0..w * h)
                .filter(|i| mask.get((i % w) as u32, (i / w) as u32) >= 128)
                .count();
            for radius in [15.0f32, 19.0, 20.0, 25.0, 40.0, 75.0] {
                for smart in [false, true] {
                    for quality in MatteQuality::ALL {
                        let p = MatteParams {
                            radius,
                            smart,
                            quality,
                            ..MatteParams::default()
                        };
                        let out = select_and_mask(&img, &mask, &p);
                        let what = format!(
                            "ellipse {ellipse}, radius {radius}, smart {smart}, {quality:?}"
                        );
                        assert!(out.trimap.contains(&TRI_FG), "{what}: no known core");
                        // The object is kept, nothing much leaks out.
                        let mut kept = 0usize;
                        let mut leaked = 0usize;
                        for i in 0..w * h {
                            let (x, y) = ((i % w) as u32, (i / w) as u32);
                            let v = out.mask.get(x, y);
                            if mask.get(x, y) >= 128 {
                                kept += usize::from(v >= 128);
                            } else {
                                leaked += usize::from(v >= 128);
                            }
                        }
                        assert!(kept * 10 >= object * 9, "{what}: kept {kept} of {object}");
                        assert!(leaked * 20 <= object, "{what}: leaked {leaked}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_running_maximum_equals_a_brute_force_window() {
        let (w, h) = (23usize, 17usize);
        let v: Vec<f32> = (0..w * h)
            .map(|i| ((i * 7919) % 101) as f32 - 50.0)
            .collect();
        for r in [0usize, 1, 2, 5, 30] {
            let m = max_filter(&v, w, h, r);
            for y in 0..h {
                for x in 0..w {
                    let mut best = f32::NEG_INFINITY;
                    for yy in y.saturating_sub(r)..(y + r + 1).min(h) {
                        for xx in x.saturating_sub(r)..(x + r + 1).min(w) {
                            best = best.max(v[yy * w + xx]);
                        }
                    }
                    assert_eq!(m[y * w + x], best, "r {r} at {x},{y}");
                }
            }
        }
    }
}
