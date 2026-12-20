//! Gaussian and Laplacian pyramids and the multiband blend (Burt and Adelson, 1983): each
//! picture is split into bands of detail, the bands are mixed with the picture's weight map
//! blurred to the same scale, and the mixed bands are added back up. Seams between pictures
//! come out soft for the coarse bands and sharp for the fine ones.

use super::{MergeError, MergeResult, tick};
use crate::Watch;
use crate::par::par_chunks;

/// A picture of `ch` interleaved f32 channels.
#[derive(Clone, Debug)]
pub struct Buf {
    pub w: usize,
    pub h: usize,
    pub ch: usize,
    pub d: Vec<f32>,
}

impl Buf {
    pub fn zeros(w: usize, h: usize, ch: usize) -> Self {
        Self {
            w,
            h,
            ch,
            d: vec![0.0; w * h * ch],
        }
    }
}

const K5: [f32; 5] = [1.0 / 16.0, 4.0 / 16.0, 6.0 / 16.0, 4.0 / 16.0, 1.0 / 16.0];

/// The picture blurred with the 5-tap binomial kernel (edge pixels repeated).
pub fn blur5(b: &Buf) -> Buf {
    let (w, h, ch) = (b.w, b.h, b.ch);
    let mut tmp = vec![0.0f32; b.d.len()];
    let row = w * ch;
    par_chunks(&mut tmp, row.max(1), |first, chunk| {
        let y0 = first / row.max(1);
        for (ry, out) in chunk.chunks_mut(row).enumerate() {
            let src = &b.d[(y0 + ry) * row..(y0 + ry + 1) * row];
            for x in 0..w {
                for c in 0..ch {
                    let mut s = 0.0;
                    for (k, kw) in K5.iter().enumerate() {
                        let xx = (x + k).saturating_sub(2).min(w - 1);
                        s += kw * src[xx * ch + c];
                    }
                    out[x * ch + c] = s;
                }
            }
        }
    });
    let mut out = vec![0.0f32; b.d.len()];
    par_chunks(&mut out, row.max(1), |first, chunk| {
        let y0 = first / row.max(1);
        for (ry, o) in chunk.chunks_mut(row).enumerate() {
            let y = y0 + ry;
            for (k, kw) in K5.iter().enumerate() {
                let yy = (y + k).saturating_sub(2).min(h - 1);
                let src = &tmp[yy * row..(yy + 1) * row];
                for (a, s) in o.iter_mut().zip(src) {
                    *a += kw * s;
                }
            }
        }
    });
    Buf { w, h, ch, d: out }
}

/// Half the size (rounded up): blurred, then every second pixel.
pub fn down(b: &Buf) -> Buf {
    let blurred = blur5(b);
    let (nw, nh) = (b.w.div_ceil(2), b.h.div_ceil(2));
    let ch = b.ch;
    let mut d = vec![0.0f32; nw * nh * ch];
    par_chunks(&mut d, (nw * ch).max(1), |first, chunk| {
        let y0 = first / (nw * ch).max(1);
        for (ry, o) in chunk.chunks_mut(nw * ch).enumerate() {
            let y = ((y0 + ry) * 2).min(b.h - 1);
            for x in 0..nw {
                let sx = (x * 2).min(b.w - 1);
                for c in 0..ch {
                    o[x * ch + c] = blurred.d[(y * b.w + sx) * ch + c];
                }
            }
        }
    });
    Buf {
        w: nw,
        h: nh,
        ch,
        d,
    }
}

/// The picture enlarged to `tw` x `th` with bilinear weights.
pub fn up(b: &Buf, tw: usize, th: usize) -> Buf {
    let ch = b.ch;
    let mut d = vec![0.0f32; tw * th * ch];
    let (sx, sy) = (b.w as f32 / tw as f32, b.h as f32 / th as f32);
    par_chunks(&mut d, (tw * ch).max(1), |first, chunk| {
        let y0 = first / (tw * ch).max(1);
        for (ry, o) in chunk.chunks_mut(tw * ch).enumerate() {
            let fy = (((y0 + ry) as f32 + 0.5) * sy - 0.5).clamp(0.0, (b.h - 1) as f32);
            let iy = fy.floor() as usize;
            let iy1 = (iy + 1).min(b.h - 1);
            let ty = fy - iy as f32;
            for x in 0..tw {
                let fx = ((x as f32 + 0.5) * sx - 0.5).clamp(0.0, (b.w - 1) as f32);
                let ix = fx.floor() as usize;
                let ix1 = (ix + 1).min(b.w - 1);
                let tx = fx - ix as f32;
                for c in 0..ch {
                    let at = |xx: usize, yy: usize| b.d[(yy * b.w + xx) * ch + c];
                    let top = at(ix, iy) * (1.0 - tx) + at(ix1, iy) * tx;
                    let bot = at(ix, iy1) * (1.0 - tx) + at(ix1, iy1) * tx;
                    o[x * ch + c] = top * (1.0 - ty) + bot * ty;
                }
            }
        }
    });
    Buf {
        w: tw,
        h: th,
        ch,
        d,
    }
}

/// How many levels a picture of this size gets (the smallest is at least about 8 pixels).
pub fn levels_for(w: usize, h: usize) -> usize {
    let m = w.min(h).max(1);
    let l = (usize::BITS - 1 - m.leading_zeros()) as usize; // floor(log2 m)
    l.saturating_sub(2).clamp(1, 7)
}

/// The Gaussian pyramid: `levels` pictures, the first is `b` itself.
pub fn gaussian(b: Buf, levels: usize) -> Vec<Buf> {
    let mut v = vec![b];
    while v.len() < levels {
        let n = down(v.last().expect("one level"));
        v.push(n);
    }
    v
}

/// The Laplacian pyramid of `b`: bands of detail from fine to coarse, the last entry is the
/// coarsest Gaussian level.
pub fn laplacian(b: Buf, levels: usize) -> Vec<Buf> {
    let g = gaussian(b, levels);
    let mut out = Vec::with_capacity(g.len());
    for k in 0..g.len() {
        if k + 1 == g.len() {
            out.push(g[k].clone());
        } else {
            let u = up(&g[k + 1], g[k].w, g[k].h);
            let mut l = g[k].clone();
            for (a, b) in l.d.iter_mut().zip(&u.d) {
                *a -= b;
            }
            out.push(l);
        }
    }
    out
}

/// Adds the bands back up into one picture (the inverse of [`laplacian`]).
pub fn collapse(mut pyr: Vec<Buf>) -> Buf {
    let mut r = pyr.pop().expect("a pyramid has a level");
    while let Some(mut l) = pyr.pop() {
        let u = up(&r, l.w, l.h);
        for (a, b) in l.d.iter_mut().zip(&u.d) {
            *a += b;
        }
        r = l;
    }
    r
}

/// Fills the pixels with weight 0 of a 3-channel picture with colour that fades in from the
/// ones around (push-pull: average up the pyramid, then fill down). Pixels with weight above 0
/// keep their colour.
pub fn fill_invalid(rgb: &mut Buf, weight: &[f32]) {
    debug_assert_eq!(rgb.ch, 3);
    let (w0, h0) = (rgb.w, rgb.h);
    if weight.iter().all(|&m| m > 0.0) {
        return;
    }
    // Pull: sums of colour (times validity) and validity per level.
    let mut sums: Vec<(usize, usize, Vec<f32>, Vec<f32>)> = Vec::new();
    let mut c: Vec<f32> = Vec::with_capacity(w0 * h0 * 3);
    let mut m: Vec<f32> = Vec::with_capacity(w0 * h0);
    for (i, &wt) in weight.iter().enumerate() {
        let v = if wt > 0.0 { 1.0 } else { 0.0 };
        c.extend([rgb.d[i * 3] * v, rgb.d[i * 3 + 1] * v, rgb.d[i * 3 + 2] * v]);
        m.push(v);
    }
    sums.push((w0, h0, c, m));
    while sums.last().is_some_and(|s| s.0 > 1 || s.1 > 1) {
        let (w, h, c, m) = sums.last().expect("a level");
        let (nw, nh) = (w.div_ceil(2), h.div_ceil(2));
        let mut nc = vec![0.0f32; nw * nh * 3];
        let mut nm = vec![0.0f32; nw * nh];
        for y in 0..*h {
            for x in 0..*w {
                let (i, j) = (y * w + x, (y / 2) * nw + x / 2);
                nm[j] += m[i];
                for k in 0..3 {
                    nc[j * 3 + k] += c[i * 3 + k];
                }
            }
        }
        sums.push((nw, nh, nc, nm));
    }
    // Push: the coarsest level is one average; finer ones keep their own average where they
    // have one and take the enlarged coarser fill elsewhere.
    let mut filled: Option<Buf> = None;
    for (w, h, c, m) in sums.iter().rev() {
        let mut f = Buf::zeros(*w, *h, 3);
        let coarse = filled.as_ref().map(|p| up(p, *w, *h));
        for i in 0..w * h {
            for k in 0..3 {
                f.d[i * 3 + k] = if m[i] > 0.0 {
                    c[i * 3 + k] / m[i]
                } else {
                    coarse.as_ref().map_or(0.0, |u| u.d[i * 3 + k])
                };
            }
        }
        filled = Some(f);
    }
    if let Some(f) = filled {
        for (i, &wt) in weight.iter().enumerate() {
            if wt <= 0.0 {
                rgb.d[i * 3..i * 3 + 3].copy_from_slice(&f.d[i * 3..i * 3 + 3]);
            }
        }
    }
}

/// Blends `n` pictures with the multiband method. `get(i)` gives picture `i` as a 3-channel
/// buffer (invalid areas already filled, see [`fill_invalid`]); `weights[i]` is its per-pixel
/// weight, and the weights of all pictures sum to 1 at every pixel that any picture covers.
/// Progress is reported from `base` of `total` steps, one step per picture.
#[allow(clippy::too_many_arguments)]
pub fn blend(
    n: usize,
    w: usize,
    h: usize,
    mut get: impl FnMut(usize) -> MergeResult<Buf>,
    weights: &[Vec<f32>],
    watch: &Watch,
    base: usize,
    total: usize,
) -> MergeResult<Buf> {
    let levels = levels_for(w, h);
    let mut acc: Vec<Buf> = Vec::new();
    for i in 0..n {
        tick(watch, base + i, total)?;
        let img = get(i)?;
        if img.w != w || img.h != h || img.ch != 3 {
            return Err(MergeError::Refused("a picture changed size".into()));
        }
        let lap = laplacian(img, levels);
        let wp = gaussian(
            Buf {
                w,
                h,
                ch: 1,
                d: weights[i].clone(),
            },
            levels,
        );
        if acc.is_empty() {
            acc = lap.iter().map(|l| Buf::zeros(l.w, l.h, 3)).collect();
        }
        for ((a, l), g) in acc.iter_mut().zip(&lap).zip(&wp) {
            for p in 0..l.w * l.h {
                let gw = g.d[p];
                for c in 0..3 {
                    a.d[p * 3 + c] += l.d[p * 3 + c] * gw;
                }
            }
        }
    }
    let mut out = collapse(acc);
    for v in &mut out.d {
        *v = v.max(0.0);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp(w: usize, h: usize) -> Buf {
        let mut b = Buf::zeros(w, h, 3);
        for y in 0..h {
            for x in 0..w {
                for c in 0..3 {
                    b.d[(y * w + x) * 3 + c] =
                        ((x * 7 + y * 13 + c * 5) % 31) as f32 / 31.0 + x as f32 / w as f32;
                }
            }
        }
        b
    }

    #[test]
    fn collapsing_the_laplacian_pyramid_gives_the_picture_back() {
        let b = ramp(67, 45);
        let levels = levels_for(b.w, b.h);
        assert!(levels >= 3);
        let back = collapse(laplacian(b.clone(), levels));
        let err =
            b.d.iter()
                .zip(&back.d)
                .map(|(a, b)| (a - b).abs())
                .fold(0.0f32, f32::max);
        assert!(err < 1e-4, "{err}");
    }

    #[test]
    fn holes_are_filled_from_their_surroundings_and_valid_pixels_stay() {
        let (w, h) = (16, 16);
        let mut b = Buf::zeros(w, h, 3);
        let mut wt = vec![0.0f32; w * h];
        for y in 0..h {
            for x in 0..w / 2 {
                wt[y * w + x] = 1.0;
                b.d[(y * w + x) * 3..(y * w + x) * 3 + 3].copy_from_slice(&[0.8, 0.4, 0.2]);
            }
        }
        fill_invalid(&mut b, &wt);
        for i in 0..w * h {
            let v = &b.d[i * 3..i * 3 + 3];
            assert!(
                (v[0] - 0.8).abs() < 1e-5 && (v[2] - 0.2).abs() < 1e-5,
                "{i}: {v:?}"
            );
        }
    }

    #[test]
    fn a_multiband_blend_of_two_identical_pictures_is_that_picture() {
        let b = ramp(48, 40);
        let n = b.w * b.h;
        let weights = vec![vec![0.3f32; n], vec![0.7f32; n]];
        let watch = Watch::new();
        let out = blend(2, b.w, b.h, |_| Ok(b.clone()), &weights, &watch, 0, 2).unwrap();
        let err =
            b.d.iter()
                .zip(&out.d)
                .map(|(a, b)| (a - b).abs())
                .fold(0.0f32, f32::max);
        assert!(err < 1e-3, "{err}");
    }
}
