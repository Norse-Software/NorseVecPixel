//! Aligning pictures of the same scene (a hand-held bracket, a focus series, a stack of frames):
//! the moving picture is matched to a reference with a shift, a small turn and a small change of
//! scale (a similarity), found coarse to fine.
//!
//! 1. Both pictures are reduced to a pyramid of brightness planes (normalised to zero mean and
//!    unit spread, so a different exposure does not matter much).
//! 2. At the coarsest level the shift comes from phase correlation (Kuglin and Hines, 1975):
//!    the peak of the inverse transform of the normalised cross-power spectrum.
//! 3. At every level, from coarse to fine, the four parameters (scale, turn, shift) are refined
//!    by Gauss-Newton on the sum of squared differences (Lucas and Kanade, 1981; the
//!    parametrisation follows Baker and Matthews, 2004, and the use of a zero-mean, unit-norm
//!    image the enhanced correlation idea of Evangelidis and Psarakis, 2008).
//!
//! It copes with shifts of a good part of the picture and with turns up to about 8 degrees and
//! scale changes up to about 5 per cent; beyond that, or when the pictures share too little
//! (the score is the correlation after alignment), the alignment is refused.

use super::geom::{Homography, warp};
use super::{Img, MergeError, MergeResult, refuse};
use crate::Watch;
use crate::par::par_collect;

/// A similarity in coordinates centred on the picture: where a point of the REFERENCE lies in
/// the MOVING picture: `src = [[1 + a, -b], [b, 1 + a]] * ref + (tx, ty)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Similarity {
    pub a: f64,
    pub b: f64,
    pub tx: f64,
    pub ty: f64,
}

impl Similarity {
    pub const IDENTITY: Similarity = Similarity {
        a: 0.0,
        b: 0.0,
        tx: 0.0,
        ty: 0.0,
    };

    /// The same as a homography on pixel coordinates of a `w` x `h` picture (output to source).
    pub fn to_homography(&self, w: usize, h: usize) -> Homography {
        let (cx, cy) = (w as f64 / 2.0, h as f64 / 2.0);
        let (m00, m01, m10, m11) = (1.0 + self.a, -self.b, self.b, 1.0 + self.a);
        // src = M (p - c) + c + t
        Homography([
            m00,
            m01,
            cx - m00 * cx - m01 * cy + self.tx,
            m10,
            m11,
            cy - m10 * cx - m11 * cy + self.ty,
            0.0,
            0.0,
            1.0,
        ])
    }

    /// The turn in degrees and the scale factor.
    pub fn turn_and_scale(&self) -> (f64, f64) {
        (
            self.b.atan2(1.0 + self.a).to_degrees(),
            (1.0 + self.a).hypot(self.b),
        )
    }
}

/// The result of aligning one picture.
#[derive(Clone, Copy, Debug)]
pub struct Alignment {
    pub sim: Similarity,
    /// Correlation of the two pictures after aligning (0..1, 1 = same).
    pub score: f32,
}

/// A brightness plane with a mask of the pixels that hold something (1) or not (0).
#[derive(Clone)]
struct Plane {
    w: usize,
    h: usize,
    v: Vec<f32>,
    m: Vec<f32>,
}

impl Plane {
    fn of(img: &Img) -> Plane {
        let v = img.luma_encoded();
        // Clipped highlights and crushed shadows carry no detail to match: left out, so
        // exposure brackets align on the part of the picture they share.
        let m = (0..img.px.len())
            .map(|i| {
                if img.valid(i) && v[i] > 0.015 && v[i] < 0.985 {
                    1.0
                } else {
                    0.0
                }
            })
            .collect();
        Plane {
            w: img.w,
            h: img.h,
            v,
            m,
        }
    }

    /// Half the size; a block counts as valid only when all of it is, and its brightness is the
    /// mean of the valid pixels in it.
    fn half(&self) -> Plane {
        let (nw, nh) = (self.w.div_ceil(2), self.h.div_ceil(2));
        let mut v = vec![0.0f32; nw * nh];
        let mut m = vec![0.0f32; nw * nh];
        for y in 0..nh {
            for x in 0..nw {
                let (mut s, mut n, mut all) = (0.0, 0.0, 1.0f32);
                for dy in 0..2 {
                    for dx in 0..2 {
                        let (xx, yy) = (x * 2 + dx, y * 2 + dy);
                        if xx < self.w && yy < self.h {
                            let i = yy * self.w + xx;
                            if self.m[i] > 0.5 {
                                s += self.v[i];
                                n += 1.0;
                            } else {
                                all = 0.0;
                            }
                        }
                    }
                }
                v[y * nw + x] = if n > 0.0 { s / n } else { 0.0 };
                m[y * nw + x] = all;
            }
        }
        Plane { w: nw, h: nh, v, m }
    }

    /// The mask shrunk by one pixel (gradients need their neighbours).
    fn eroded(&self) -> Plane {
        let mut m = self.m.clone();
        for y in 0..self.h {
            for x in 0..self.w {
                'n: for dy in -1i32..=1 {
                    for dx in -1i32..=1 {
                        let (xx, yy) = (x as i32 + dx, y as i32 + dy);
                        if xx < 0
                            || yy < 0
                            || xx >= self.w as i32
                            || yy >= self.h as i32
                            || self.m[yy as usize * self.w + xx as usize] < 0.5
                        {
                            m[y * self.w + x] = 0.0;
                            break 'n;
                        }
                    }
                }
            }
        }
        Plane { m, ..self.clone() }
    }

    /// Each valid pixel minus the mean and over the spread of the valid pixels within `r`
    /// pixels: a brightness ramp or a different tone curve (an exposure bracket) is taken out
    /// and the structure stays.
    fn local_normalised(&self, r: usize) -> Plane {
        let (w, h) = (self.w, self.h);
        let stride = w + 1;
        let mut s1 = vec![0.0f64; stride * (h + 1)];
        let mut s2 = vec![0.0f64; stride * (h + 1)];
        let mut sn = vec![0.0f64; stride * (h + 1)];
        for y in 0..h {
            let (mut a, mut b, mut c) = (0.0f64, 0.0f64, 0.0f64);
            for x in 0..w {
                let i = y * w + x;
                if self.m[i] > 0.5 {
                    let v = f64::from(self.v[i]);
                    a += v;
                    b += v * v;
                    c += 1.0;
                }
                let j = (y + 1) * stride + x + 1;
                s1[j] = s1[j - stride] + a;
                s2[j] = s2[j - stride] + b;
                sn[j] = sn[j - stride] + c;
            }
        }
        let mut v = vec![0.0f32; w * h];
        for y in 0..h {
            let (y0, y1) = (y.saturating_sub(r), (y + r + 1).min(h));
            for x in 0..w {
                let i = y * w + x;
                if self.m[i] <= 0.5 {
                    continue;
                }
                let (x0, x1) = (x.saturating_sub(r), (x + r + 1).min(w));
                let sum = |t: &[f64]| {
                    t[y1 * stride + x1] - t[y0 * stride + x1] - t[y1 * stride + x0]
                        + t[y0 * stride + x0]
                };
                let n = sum(&sn).max(1.0);
                let mean = sum(&s1) / n;
                let var = (sum(&s2) / n - mean * mean).max(0.0);
                v[i] = ((f64::from(self.v[i]) - mean) / (var.sqrt() + 0.15)) as f32;
            }
        }
        Plane {
            v,
            m: self.m.clone(),
            ..self.clone()
        }
    }

    /// Zero mean, unit spread over the valid pixels (a flat plane stays flat); invalid pixels
    /// are set to 0.
    fn normalised(&self) -> Plane {
        let (mut n, mut sum) = (0.0f64, 0.0f64);
        for (v, m) in self.v.iter().zip(&self.m) {
            if *m > 0.5 {
                n += 1.0;
                sum += f64::from(*v);
            }
        }
        let n = n.max(1.0);
        let mean = sum / n;
        let var = self
            .v
            .iter()
            .zip(&self.m)
            .filter(|(_, m)| **m > 0.5)
            .map(|(&x, _)| (f64::from(x) - mean).powi(2))
            .sum::<f64>()
            / n;
        let sd = var.sqrt().max(1e-6);
        Plane {
            w: self.w,
            h: self.h,
            v: self
                .v
                .iter()
                .zip(&self.m)
                .map(|(&x, &m)| {
                    if m > 0.5 {
                        ((f64::from(x) - mean) / sd) as f32
                    } else {
                        0.0
                    }
                })
                .collect(),
            m: self.m.clone(),
        }
    }

    fn at(&self, x: usize, y: usize) -> f32 {
        self.v[y * self.w + x]
    }

    fn lerp(&self, data: &[f32], x: f64, y: f64) -> f64 {
        let x0 = x.floor();
        let y0 = y.floor();
        let (fx, fy) = (x - x0, y - y0);
        let (x0, y0) = (x0 as usize, y0 as usize);
        let (x1, y1) = ((x0 + 1).min(self.w - 1), (y0 + 1).min(self.h - 1));
        let g = |xx: usize, yy: usize| f64::from(data[yy * self.w + xx]);
        (g(x0, y0) * (1.0 - fx) + g(x1, y0) * fx) * (1.0 - fy)
            + (g(x0, y1) * (1.0 - fx) + g(x1, y1) * fx) * fy
    }

    /// Bilinear value at (x, y); the caller keeps the point inside.
    fn bilinear(&self, x: f64, y: f64) -> f64 {
        self.lerp(&self.v, x, y)
    }

    /// Bilinear mask value (1 = every neighbour is valid).
    fn mask_at(&self, x: f64, y: f64) -> f64 {
        self.lerp(&self.m, x, y)
    }
}

fn pyramid(base: Plane) -> Vec<Plane> {
    let mut v = vec![base];
    while v.last().is_some_and(|p| p.w.max(p.h) > 128) && v.len() < 9 {
        let n = v.last().expect("a level").half();
        v.push(n);
    }
    v
}

// ----------------------------------------------------------------- phase correlation

fn fft(re: &mut [f64], im: &mut [f64], inverse: bool) {
    let n = re.len();
    // Bit reversal.
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let ang = 2.0 * std::f64::consts::PI / len as f64 * if inverse { 1.0 } else { -1.0 };
        let (wr, wi) = (ang.cos(), ang.sin());
        for start in (0..n).step_by(len) {
            let (mut cr, mut ci) = (1.0, 0.0);
            for k in 0..len / 2 {
                let (a, b) = (start + k, start + k + len / 2);
                let tr = re[b] * cr - im[b] * ci;
                let ti = re[b] * ci + im[b] * cr;
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
                let ncr = cr * wr - ci * wi;
                ci = cr * wi + ci * wr;
                cr = ncr;
            }
        }
        len <<= 1;
    }
    if inverse {
        for (r, i) in re.iter_mut().zip(im.iter_mut()) {
            *r /= n as f64;
            *i /= n as f64;
        }
    }
}

fn fft2(re: &mut [f64], im: &mut [f64], n: usize, inverse: bool) {
    for y in 0..n {
        fft(
            &mut re[y * n..(y + 1) * n],
            &mut im[y * n..(y + 1) * n],
            inverse,
        );
    }
    let mut cr = vec![0.0; n];
    let mut ci = vec![0.0; n];
    for x in 0..n {
        for y in 0..n {
            cr[y] = re[y * n + x];
            ci[y] = im[y * n + x];
        }
        fft(&mut cr, &mut ci, inverse);
        for y in 0..n {
            re[y * n + x] = cr[y];
            im[y * n + x] = ci[y];
        }
    }
}

/// The shift `d` (in pixels) for which `reference(x) = moving(x - d)`, by phase correlation.
fn phase_shift(reference: &Plane, moving: &Plane) -> (f64, f64) {
    let n = reference
        .w
        .max(reference.h)
        .max(moving.w)
        .max(moving.h)
        .next_power_of_two();
    let load = |p: &Plane| {
        let mut re = vec![0.0f64; n * n];
        let im = vec![0.0f64; n * n];
        for y in 0..p.h {
            let wy = 0.5 - 0.5 * (2.0 * std::f64::consts::PI * (y as f64 + 0.5) / p.h as f64).cos();
            for x in 0..p.w {
                let wx =
                    0.5 - 0.5 * (2.0 * std::f64::consts::PI * (x as f64 + 0.5) / p.w as f64).cos();
                re[y * n + x] = f64::from(p.at(x, y)) * wx * wy;
            }
        }
        (re, im)
    };
    let (mut ar, mut ai) = load(reference);
    let (mut br, mut bi) = load(moving);
    fft2(&mut ar, &mut ai, n, false);
    fft2(&mut br, &mut bi, n, false);
    let mut cr = vec![0.0f64; n * n];
    let mut ci = vec![0.0f64; n * n];
    for i in 0..n * n {
        // A * conj(B), normalised to unit length.
        let r = ar[i] * br[i] + ai[i] * bi[i];
        let im = ai[i] * br[i] - ar[i] * bi[i];
        let m = r.hypot(im).max(1e-9);
        cr[i] = r / m;
        ci[i] = im / m;
    }
    fft2(&mut cr, &mut ci, n, true);
    let (mut best, mut at) = (f64::MIN, 0usize);
    for (i, &v) in cr.iter().enumerate() {
        if v > best {
            best = v;
            at = i;
        }
    }
    let (px, py) = ((at % n) as f64, (at / n) as f64);
    let wrap = |p: f64| if p > n as f64 / 2.0 { p - n as f64 } else { p };
    (wrap(px), wrap(py))
}

// -------------------------------------------------------------------- Gauss-Newton

/// Sums for one band of rows: the 4 x 4 normal matrix (upper triangle plus symmetry), the
/// gradient vector, the squared error and the number of samples.
#[derive(Clone, Copy, Default)]
struct Sums {
    h: [f64; 16],
    g: [f64; 4],
    err: f64,
    n: f64,
}

fn refine_level(r: &Plane, m: &Plane, p: &mut [f64; 4], iterations: usize) {
    let (w, h) = (r.w, r.h);
    if w < 8 || h < 8 {
        return;
    }
    let (cx, cy) = (w as f64 / 2.0, h as f64 / 2.0);
    // Gradient planes of the moving picture (central differences).
    let mut gx = vec![0.0f32; w * h];
    let mut gy = vec![0.0f32; w * h];
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            gx[y * w + x] = (m.at(x + 1, y) - m.at(x - 1, y)) * 0.5;
            gy[y * w + x] = (m.at(x, y + 1) - m.at(x, y - 1)) * 0.5;
        }
    }
    let gplane = |v: Vec<f32>| Plane {
        w,
        h,
        m: vec![1.0; v.len()],
        v,
    };
    let (gx, gy) = (gplane(gx), gplane(gy));
    let bands = (crate::par::threads() * 2).max(1);
    for _ in 0..iterations {
        let (a, b, tx, ty) = (p[0], p[1], p[2], p[3]);
        let parts = par_collect(bands, |band| {
            let mut s = Sums::default();
            let (y0, y1) = (band * h / bands, (band + 1) * h / bands);
            for y in y0..y1 {
                let v = y as f64 - cy;
                for x in 0..w {
                    let u = x as f64 - cx;
                    let sx = cx + (1.0 + a) * u - b * v + tx;
                    let sy = cy + b * u + (1.0 + a) * v + ty;
                    if sx < 1.0 || sy < 1.0 || sx > (w - 2) as f64 || sy > (h - 2) as f64 {
                        continue;
                    }
                    if r.m[y * w + x] < 0.5 || m.mask_at(sx, sy) < 0.999 {
                        continue;
                    }
                    let i = m.bilinear(sx, sy);
                    let ix = gx.bilinear(sx, sy);
                    let iy = gy.bilinear(sx, sy);
                    let e = i - f64::from(r.at(x, y));
                    let j = [ix * u + iy * v, -ix * v + iy * u, ix, iy];
                    for r_ in 0..4 {
                        for c in 0..4 {
                            s.h[r_ * 4 + c] += j[r_] * j[c];
                        }
                        s.g[r_] += j[r_] * e;
                    }
                    s.err += e * e;
                    s.n += 1.0;
                }
            }
            s
        });
        let mut t = Sums::default();
        for s in &parts {
            for k in 0..16 {
                t.h[k] += s.h[k];
            }
            for k in 0..4 {
                t.g[k] += s.g[k];
            }
            t.n += s.n;
        }
        if t.n < 64.0 {
            return;
        }
        // Levenberg damping keeps the step sane on flat pictures.
        for k in 0..4 {
            t.h[k * 4 + k] *= 1.0 + 1e-3;
            t.h[k * 4 + k] += 1e-6;
        }
        let rhs = [-t.g[0], -t.g[1], -t.g[2], -t.g[3]];
        let Some(dp) = super::geom::solve(&t.h, &rhs, 4) else {
            return;
        };
        for k in 0..4 {
            p[k] += dp[k];
        }
        // Keep the estimate inside what the method can honestly do.
        p[0] = p[0].clamp(-0.2, 0.2);
        p[1] = p[1].clamp(-0.35, 0.35);
        if dp[2].abs().max(dp[3].abs()) < 0.005 && dp[0].abs().max(dp[1].abs()) < 2e-6 {
            return;
        }
    }
}

/// Normalised correlation of the reference with the moving plane warped by `p`.
fn correlation(r: &Plane, m: &Plane, p: &[f64; 4]) -> f32 {
    let (w, h) = (r.w, r.h);
    let (cx, cy) = (w as f64 / 2.0, h as f64 / 2.0);
    let (mut sr, mut sm, mut srr, mut smm, mut srm, mut n) = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
    for y in (0..h).step_by(2) {
        let v = y as f64 - cy;
        for x in (0..w).step_by(2) {
            let u = x as f64 - cx;
            let sx = cx + (1.0 + p[0]) * u - p[1] * v + p[2];
            let sy = cy + p[1] * u + (1.0 + p[0]) * v + p[3];
            if sx < 1.0 || sy < 1.0 || sx > (w - 2) as f64 || sy > (h - 2) as f64 {
                continue;
            }
            if r.m[y * w + x] < 0.5 || m.mask_at(sx, sy) < 0.999 {
                continue;
            }
            let a = f64::from(r.at(x, y));
            let b = m.bilinear(sx, sy);
            sr += a;
            sm += b;
            srr += a * a;
            smm += b * b;
            srm += a * b;
            n += 1.0;
        }
    }
    if n < 16.0 {
        return 0.0;
    }
    let cov = srm - sr * sm / n;
    let vr = srr - sr * sr / n;
    let vm = smm - sm * sm / n;
    if vr <= 1e-9 || vm <= 1e-9 {
        return 0.0;
    }
    (cov / (vr * vm).sqrt()).clamp(-1.0, 1.0) as f32
}

/// The lowest correlation after aligning that is accepted.
pub const MIN_SCORE: f32 = 0.5;
/// The same after local normalising, where tone differences lower the correlation.
const MIN_SCORE_LOCAL: f32 = 0.3;

/// Finds the similarity that puts `moving` onto `reference` (both `w` x `h`).
pub fn estimate(reference: &Img, moving: &Img, watch: &Watch) -> MergeResult<Alignment> {
    if reference.w != moving.w || reference.h != moving.h {
        return Err(refuse("pictures to align must have the same size"));
    }
    if reference.w < 32 || reference.h < 32 {
        return Err(refuse("pictures smaller than 32 pixels cannot be aligned"));
    }
    let first = estimate_with(reference, moving, watch, false);
    match first {
        // A different tone curve (an exposure bracket) is taken out by local normalising.
        Err(MergeError::Refused(_)) => estimate_with(reference, moving, watch, true),
        other => other,
    }
}

fn estimate_with(
    reference: &Img,
    moving: &Img,
    watch: &Watch,
    local: bool,
) -> MergeResult<Alignment> {
    let prep = |p: &Plane| {
        let e = p.eroded();
        if local { e.local_normalised(4) } else { e }.normalised()
    };
    let rp: Vec<Plane> = pyramid(Plane::of(reference)).iter().map(prep).collect();
    let mp: Vec<Plane> = pyramid(Plane::of(moving)).iter().map(prep).collect();
    let top = rp.len() - 1;
    let (dx, dy) = phase_shift(&rp[top], &mp[top]);
    // reference(x) = moving(x - d): the source of a reference pixel is x - d.
    let mut p = [0.0, 0.0, -dx, -dy];
    for level in (0..=top).rev() {
        if watch.is_cancelled() {
            return Err(MergeError::Cancelled);
        }
        refine_level(&rp[level], &mp[level], &mut p, 40);
        if level > 0 {
            p[2] *= 2.0;
            p[3] *= 2.0;
        }
    }
    // Score at the first level small enough to be quick; compare with doing nothing.
    let sl = (0..=top)
        .find(|&l| rp[l].w.max(rp[l].h) <= 1200)
        .unwrap_or(top);
    let scale = f64::from(1u32 << sl);
    let at_level = [p[0], p[1], p[2] / scale, p[3] / scale];
    let found = correlation(&rp[sl], &mp[sl], &at_level);
    let none = correlation(&rp[sl], &mp[sl], &[0.0; 4]);
    let (sim, score) = if found + 0.02 >= none {
        (
            Similarity {
                a: p[0],
                b: p[1],
                tx: p[2],
                ty: p[3],
            },
            found,
        )
    } else {
        (Similarity::IDENTITY, none)
    };
    let need = if local { MIN_SCORE_LOCAL } else { MIN_SCORE };
    if score < need || sim.a.abs() > 0.1 || sim.b.abs() > 0.15 {
        return Err(refuse(format!(
            "the pictures could not be aligned (they share too little, or are turned or scaled too far; match {:.2}, turn {:.1} degrees, scale {:.3})",
            score,
            sim.turn_and_scale().0,
            sim.turn_and_scale().1
        )));
    }
    Ok(Alignment { sim, score })
}

/// `moving` moved onto the grid of the reference: pixels it does not reach are transparent.
pub fn apply(moving: &Img, sim: &Similarity) -> Img {
    warp(
        moving,
        &sim.to_homography(moving.w, moving.h),
        moving.w,
        moving.h,
    )
}

/// The alignment of every picture to `imgs[reference]` (the reference's is the identity),
/// without moving any pixels.
pub fn estimate_all(imgs: &[Img], reference: usize, watch: &Watch) -> MergeResult<Vec<Alignment>> {
    super::check_inputs(imgs, 2, super::MAX_IMAGES, true, "Aligning")?;
    let n = imgs.len();
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        super::tick(watch, i, n)?;
        if i == reference {
            out.push(Alignment {
                sim: Similarity::IDENTITY,
                score: 1.0,
            });
            continue;
        }
        out.push(
            estimate(&imgs[reference], &imgs[i], watch).map_err(|e| match e {
                MergeError::Refused(s) => refuse(format!("picture {}: {s}", i + 1)),
                other => other,
            })?,
        );
    }
    super::tick(watch, n, n)?;
    Ok(out)
}

/// Aligns `imgs[i]` for every `i != reference` onto `imgs[reference]`, in place. Returns the
/// alignments (the reference's is the identity). Fails if any picture cannot be aligned, saying
/// which.
pub fn align_all(
    imgs: &mut [Img],
    reference: usize,
    watch: &Watch,
    base: usize,
    total: usize,
) -> MergeResult<Vec<Alignment>> {
    let mut out = Vec::with_capacity(imgs.len());
    for i in 0..imgs.len() {
        super::tick(watch, base + i, total)?;
        if i == reference {
            out.push(Alignment {
                sim: Similarity::IDENTITY,
                score: 1.0,
            });
            continue;
        }
        let al = estimate(&imgs[reference], &imgs[i], watch).map_err(|e| match e {
            MergeError::Refused(s) => refuse(format!("picture {}: {s}", i + 1)),
            other => other,
        })?;
        imgs[i] = apply(&imgs[i], &al.sim);
        out.push(al);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::super::testpics::*;
    use super::*;

    #[test]
    fn the_fft_round_trips_and_phase_correlation_finds_a_shift() {
        let mut re: Vec<f64> = (0..16).map(|i| (i * i % 7) as f64).collect();
        let mut im = vec![0.0; 16];
        let orig = re.clone();
        fft(&mut re, &mut im, false);
        fft(&mut re, &mut im, true);
        for (a, b) in re.iter().zip(&orig) {
            assert!((a - b).abs() < 1e-9);
        }
        let base = scene(96, 80, 5);
        let moved = shifted(&base, 7, -4);
        // moved(x, y) = base(x - 7, y + 4): the reference (moved) is the base shifted by (7, -4).
        let (dx, dy) = phase_shift(
            &Plane::of(&moved).normalised(),
            &Plane::of(&base).normalised(),
        );
        assert_eq!((dx, dy), (7.0, -4.0));
    }

    #[test]
    fn a_shifted_turned_and_scaled_picture_is_aligned_to_a_fraction_of_a_pixel() {
        let (w, h) = (320, 240);
        let base = scene(w, h, 11);
        // Reference = base; moving = base seen through a known similarity.
        let truth = Similarity {
            a: 0.02,
            b: 0.025,
            tx: 9.3,
            ty: -6.6,
        };
        // moving(q) = base(truth^-1 q), so the source of a reference point p is truth(p).
        let moving = warp(&base, &truth.to_homography(w, h).inverse().unwrap(), w, h);
        let watch = Watch::new();
        let al = estimate(&base, &moving, &watch).unwrap();
        // Where points of the reference land in the moving picture: truth against estimate.
        let truth_h = truth.to_homography(w, h);
        let eh = al.sim.to_homography(w, h);
        for (x, y) in [
            (20.0, 20.0),
            (300.0, 30.0),
            (30.0, 220.0),
            (290.0, 220.0),
            (160.0, 120.0),
        ] {
            let a = truth_h.apply(x, y).unwrap();
            let b = eh.apply(x, y).unwrap();
            let d = (a.0 - b.0).hypot(a.1 - b.1);
            assert!(d < 0.4, "({x},{y}) off by {d} px");
        }
        assert!(al.score > 0.9, "{}", al.score);
        let (turn, scale) = al.sim.turn_and_scale();
        assert!(
            (turn - 1.404).abs() < 0.1 && (scale - 1.0203).abs() < 0.004,
            "{turn} {scale}"
        );
    }

    #[test]
    fn alignment_works_across_an_exposure_difference() {
        let (w, h) = (256, 192);
        let base = scene(w, h, 3);
        let mut dark = shifted(&base, -5, 3);
        for p in &mut dark.px {
            for c in 0..3 {
                p[c] = (p[c] * 0.3).min(1.0);
            }
        }
        let al = estimate(&base, &dark, &Watch::new()).unwrap();
        // dark(x, y) = base(x + 5, y - 3), so the source of a reference pixel is (x - 5, y + 3).
        assert!(
            (al.sim.tx + 5.0).abs() < 0.5 && (al.sim.ty - 3.0).abs() < 0.5,
            "{:?}",
            al.sim
        );
    }

    #[test]
    fn unrelated_pictures_and_bad_sizes_are_refused() {
        let a = scene(128, 96, 1);
        let b = scene(128, 96, 99);
        let r = estimate(&a, &b, &Watch::new());
        assert!(matches!(r, Err(MergeError::Refused(_))), "{r:?}");
        let small = scene(128, 64, 1);
        assert!(estimate(&a, &small, &Watch::new()).is_err());
        let tiny = Img::empty(8, 8);
        assert!(estimate(&tiny, &tiny, &Watch::new()).is_err());
        let w = Watch::new();
        w.cancel();
        assert_eq!(estimate(&a, &a, &w).unwrap_err(), MergeError::Cancelled);
    }
}
