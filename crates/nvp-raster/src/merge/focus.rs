//! Focus stacking: pictures of one scene focused at different depths become one picture that is
//! sharp everywhere.
//!
//! 1. Optionally align every picture to the middle one (focus breathing changes the scale a
//!    little, a hand shakes).
//! 2. A sharpness map per picture: the energy of the Laplacian of the displayed brightness
//!    (squared 4-neighbour second difference, after a light blur against noise), averaged over a
//!    window (the "Laplacian variance" focus measure; Pech-Pacheco et al., 2000, in the
//!    windowed form used in shape-from-focus, Nayar and Nakagawa, 1994).
//! 3. The weight of a picture at a pixel is its sharpness raised to a power and divided by the
//!    sum over the pictures, so the sharpest one dominates.
//! 4. The pictures are mixed either directly (weighted average) or band by band with the
//!    multiband blend, which avoids halos where the choice changes (Burt and Adelson, 1983;
//!    the use for focus stacks follows Mertens et al., 2007, for exposure fusion).

use super::align::align_all;
use super::pyramid::{Buf, blend, blur5, fill_invalid};
use super::{Img, MergeResult, check_inputs, tick};
use crate::Watch;
use crate::par::par_chunks;

/// The most pictures a focus stack takes.
pub const MAX_FOCUS: usize = 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusMethod {
    /// Band-by-band blend (best quality).
    Pyramid,
    /// Plain weighted average (fast).
    Weighted,
}

#[derive(Clone, Copy, Debug)]
pub struct FocusOptions {
    pub align: bool,
    /// Half the size of the window the sharpness is averaged over, in pixels (1..=32).
    pub radius: usize,
    /// How strongly the sharpest picture wins (1 = proportional to sharpness, 8 = almost a
    /// hard choice).
    pub selectivity: f32,
    pub method: FocusMethod,
    /// Also return the aligned pictures and a mask for each.
    pub keep_layers: bool,
}

impl Default for FocusOptions {
    fn default() -> Self {
        Self {
            align: true,
            radius: 4,
            selectivity: 3.0,
            method: FocusMethod::Pyramid,
            keep_layers: false,
        }
    }
}

pub struct FocusResult {
    pub image: Img,
    /// With `keep_layers`: the aligned pictures (the result's frame).
    pub aligned: Vec<Img>,
    /// With `keep_layers`: a mask for each aligned picture such that painting them bottom to top
    /// with these masks (Normal blend) gives the weighted result: the first is all 255.
    pub masks: Vec<Vec<u8>>,
}

/// A box blur of radius `r` of a plane (edge pixels repeated... no: the window shrinks at the
/// edge and the mean is taken over what is there).
fn box_blur(v: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    // Horizontal, by rows with a sliding sum.
    let mut tmp = vec![0.0f32; v.len()];
    par_chunks(&mut tmp, w, |first, chunk| {
        let y0 = first / w;
        for (ry, out) in chunk.chunks_mut(w).enumerate() {
            let row = &v[(y0 + ry) * w..(y0 + ry + 1) * w];
            let mut pre = Vec::with_capacity(w + 1);
            pre.push(0.0f64);
            for &x in row {
                pre.push(pre[pre.len() - 1] + f64::from(x));
            }
            for (x, o) in out.iter_mut().enumerate() {
                let (a, b) = (x.saturating_sub(r), (x + r + 1).min(w));
                *o = ((pre[b] - pre[a]) / (b - a) as f64) as f32;
            }
        }
    });
    // Vertical, from column prefix sums.
    let mut pre = vec![0.0f64; (h + 1) * w];
    for y in 0..h {
        for x in 0..w {
            pre[(y + 1) * w + x] = pre[y * w + x] + f64::from(tmp[y * w + x]);
        }
    }
    let mut out = vec![0.0f32; v.len()];
    par_chunks(&mut out, w, |first, chunk| {
        let y0 = first / w;
        for (ry, o) in chunk.chunks_mut(w).enumerate() {
            let y = y0 + ry;
            let (a, b) = (y.saturating_sub(r), (y + r + 1).min(h));
            let n = (b - a) as f64;
            for (x, o) in o.iter_mut().enumerate() {
                *o = ((pre[b * w + x] - pre[a * w + x]) / n) as f32;
            }
        }
    });
    out
}

/// The sharpness of every pixel of `img` (0 where the picture has nothing).
pub fn sharpness(img: &Img, radius: usize) -> Vec<f32> {
    let (w, h) = (img.w, img.h);
    let y = Buf {
        w,
        h,
        ch: 1,
        d: img.luma_encoded(),
    };
    let y = blur5(&y); // a little smoothing so noise is not mistaken for detail
    let at = |x: isize, yy: isize| -> f32 {
        let x = x.clamp(0, w as isize - 1) as usize;
        let yy = yy.clamp(0, h as isize - 1) as usize;
        y.d[yy * w + x]
    };
    let mut e = vec![0.0f32; w * h];
    par_chunks(&mut e, w, |first, chunk| {
        for (j, o) in chunk.iter_mut().enumerate() {
            let i = first + j;
            let (px, py) = ((i % w) as isize, (i / w) as isize);
            let lap = 4.0 * at(px, py)
                - at(px - 1, py)
                - at(px + 1, py)
                - at(px, py - 1)
                - at(px, py + 1);
            *o = lap * lap;
        }
    });
    let mut s = box_blur(&e, w, h, radius.clamp(1, 32));
    for (i, v) in s.iter_mut().enumerate() {
        if !img.valid(i) {
            *v = 0.0;
        }
    }
    s
}

/// The normalised weights of every picture from their sharpness maps.
fn weights_from(sharp: &[Vec<f32>], valid: &[Vec<bool>], selectivity: f32) -> Vec<Vec<f32>> {
    let n = sharp.len();
    let len = sharp[0].len();
    let mut out: Vec<Vec<f32>> = (0..n).map(|_| vec![0.0f32; len]).collect();
    let pow = selectivity.clamp(1.0, 8.0);
    for i in 0..len {
        let mut max = 0.0f32;
        let mut count = 0usize;
        for k in 0..n {
            if valid[k][i] {
                count += 1;
                max = max.max(sharp[k][i]);
            }
        }
        if count == 0 {
            continue;
        }
        if max < 1e-10 {
            // Nothing sharp anywhere: share equally.
            for k in 0..n {
                if valid[k][i] {
                    out[k][i] = 1.0 / count as f32;
                }
            }
            continue;
        }
        let mut sum = 0.0;
        for k in 0..n {
            if valid[k][i] {
                let v = (sharp[k][i] / max).powf(pow);
                out[k][i] = v;
                sum += v;
            }
        }
        for o in out.iter_mut() {
            o[i] /= sum;
        }
    }
    out
}

/// Merges the pictures (same size) into one sharp everywhere.
pub fn stack(imgs: &[Img], opts: &FocusOptions, watch: &Watch) -> MergeResult<FocusResult> {
    check_inputs(imgs, 2, MAX_FOCUS, true, "A focus stack")?;
    if !opts.selectivity.is_finite() {
        return Err(super::refuse("the selectivity is not a number"));
    }
    let n = imgs.len();
    let total = n * 3 + 1;
    let mut work: Vec<Img>;
    let src: &[Img] = if opts.align {
        work = imgs.to_vec();
        align_all(&mut work, n / 2, watch, 0, total)?;
        &work
    } else {
        imgs
    };
    let (w, h) = (src[0].w, src[0].h);
    let mut sharp = Vec::with_capacity(n);
    let mut valid = Vec::with_capacity(n);
    for (i, im) in src.iter().enumerate() {
        tick(watch, n + i, total)?;
        sharp.push(sharpness(im, opts.radius));
        valid.push((0..w * h).map(|p| im.valid(p)).collect::<Vec<bool>>());
    }
    let weights = weights_from(&sharp, &valid, opts.selectivity);
    drop(sharp);
    let mut alpha = vec![0.0f32; w * h];
    for im in src {
        for (a, p) in alpha.iter_mut().zip(&im.px) {
            *a = a.max(p[3]);
        }
    }
    let rgb = match opts.method {
        FocusMethod::Weighted => {
            let mut out = Buf::zeros(w, h, 3);
            for (i, im) in src.iter().enumerate() {
                tick(watch, n * 2 + i, total)?;
                for (p, (px, wt)) in out.d.chunks_mut(3).zip(im.px.iter().zip(&weights[i])) {
                    for c in 0..3 {
                        p[c] += px[c] * wt;
                    }
                }
            }
            out
        }
        FocusMethod::Pyramid => blend(
            n,
            w,
            h,
            |i| {
                let im = &src[i];
                let mut b = Buf::zeros(w, h, 3);
                for (p, px) in b.d.chunks_mut(3).zip(&im.px) {
                    p.copy_from_slice(&px[..3]);
                }
                let wt: Vec<f32> = (0..w * h)
                    .map(|p| if im.valid(p) { 1.0 } else { 0.0 })
                    .collect();
                fill_invalid(&mut b, &wt);
                Ok(b)
            },
            &weights,
            watch,
            n * 2,
            total,
        )?,
    };
    let mut px = Vec::with_capacity(w * h);
    for (i, c) in rgb.d.chunks(3).enumerate() {
        px.push(if alpha[i] > 0.0 {
            [c[0], c[1], c[2], alpha[i]]
        } else {
            [0.0; 4]
        });
    }
    let (aligned, masks) = if opts.keep_layers {
        let mut cum = vec![0.0f32; w * h];
        let mut masks = Vec::with_capacity(n);
        for wt in &weights {
            let mut m = vec![0u8; w * h];
            for i in 0..w * h {
                cum[i] += wt[i];
                m[i] = if cum[i] > 1e-9 {
                    ((wt[i] / cum[i]).clamp(0.0, 1.0) * 255.0).round() as u8
                } else {
                    255
                };
            }
            masks.push(m);
        }
        (src.to_vec(), masks)
    } else {
        (Vec::new(), Vec::new())
    };
    tick(watch, total, total)?;
    Ok(FocusResult {
        image: Img { w, h, px },
        aligned,
        masks,
    })
}

#[cfg(test)]
mod tests {
    use super::super::MergeError;
    use super::super::testpics::*;
    use super::*;

    /// The scene blurred in the part where `blurred(x)` is true (a crude focus plane).
    fn focused(base: &Img, sharp_cols: std::ops::Range<usize>) -> Img {
        let b = blur5(&Buf {
            w: base.w,
            h: base.h,
            ch: 3,
            d: base.px.iter().flat_map(|p| [p[0], p[1], p[2]]).collect(),
        });
        let b = blur5(&blur5(&blur5(&blur5(&b))));
        let mut out = base.clone();
        for y in 0..base.h {
            for x in 0..base.w {
                if !sharp_cols.contains(&x) {
                    let i = y * base.w + x;
                    out.px[i] = [b.d[i * 3], b.d[i * 3 + 1], b.d[i * 3 + 2], 1.0];
                }
            }
        }
        out
    }

    fn error(a: &Img, b: &Img, x0: usize, x1: usize) -> f32 {
        let mut s = 0.0;
        let mut n = 0.0;
        for y in 8..a.h - 8 {
            for x in x0..x1 {
                let i = y * a.w + x;
                s += (a.px[i][1] - b.px[i][1]).abs();
                n += 1.0;
            }
        }
        s / n
    }

    #[test]
    fn a_stack_of_two_focus_planes_is_sharp_on_both_sides() {
        let (w, h) = (192, 96);
        let base = detailed(w, h, 6);
        let left = focused(&base, 0..96);
        let right = focused(&base, 96..192);
        for method in [FocusMethod::Pyramid, FocusMethod::Weighted] {
            let opts = FocusOptions {
                align: false,
                method,
                ..Default::default()
            };
            let r = stack(&[left.clone(), right.clone()], &opts, &Watch::new()).unwrap();
            let blurry = error(&left, &base, 110, 180);
            let got_right = error(&r.image, &base, 110, 180);
            let got_left = error(&r.image, &base, 12, 80);
            assert!(blurry > 0.02, "{blurry}");
            assert!(
                got_right < blurry / 3.0,
                "{method:?} right {got_right} vs blurry {blurry}"
            );
            assert!(got_left < blurry / 3.0, "{method:?} left {got_left}");
        }
    }

    #[test]
    fn the_masks_stack_back_into_the_result() {
        let (w, h) = (96, 64);
        let base = detailed(w, h, 7);
        let a = focused(&base, 0..48);
        let b = focused(&base, 48..96);
        let opts = FocusOptions {
            align: false,
            method: FocusMethod::Weighted,
            keep_layers: true,
            ..Default::default()
        };
        let r = stack(&[a, b], &opts, &Watch::new()).unwrap();
        assert_eq!(r.masks.len(), 2);
        assert!(r.masks[0].iter().all(|&m| m == 255));
        // Painting the second over the first through its mask reproduces the weighted mean.
        for i in (0..w * h).step_by(7) {
            let m = f32::from(r.masks[1][i]) / 255.0;
            for c in 0..3 {
                let v = r.aligned[0].px[i][c] * (1.0 - m) + r.aligned[1].px[i][c] * m;
                assert!((v - r.image.px[i][c]).abs() < 0.01, "pixel {i}");
            }
        }
    }

    #[test]
    fn a_shaken_series_is_aligned_first() {
        let (w, h) = (192, 128);
        let base = detailed(w, h, 9);
        let a = focused(&base, 0..96);
        let b = shifted(&focused(&base, 96..192), 4, -3);
        let opts = FocusOptions {
            method: FocusMethod::Weighted,
            ..Default::default()
        };
        let r = stack(&[a.clone(), b], &opts, &Watch::new()).unwrap();
        // Away from the borders the aligned stack matches the scene on the right side too.
        let world = shifted(&base, 4, -3);
        let got = error(&r.image, &world, 120, 170);
        let blurry = error(&a, &base, 120, 170);
        assert!(got < blurry / 2.0, "{got} vs {blurry}");
    }

    #[test]
    fn nonsense_is_refused_and_flat_pictures_do_not_divide_by_zero() {
        let flat = Img {
            w: 40,
            h: 40,
            px: vec![[0.5, 0.5, 0.5, 1.0]; 1600],
        };
        let w = Watch::new();
        let r = stack(
            &[flat.clone(), flat.clone()],
            &FocusOptions {
                align: false,
                ..Default::default()
            },
            &w,
        )
        .unwrap();
        assert!(
            r.image
                .px
                .iter()
                .all(|p| (p[0] - 0.5).abs() < 1e-3 && p[3] == 1.0)
        );
        assert!(stack(std::slice::from_ref(&flat), &FocusOptions::default(), &w).is_err());
        assert!(
            stack(
                &[flat.clone(), Img::empty(4, 4)],
                &FocusOptions::default(),
                &w
            )
            .is_err()
        );
        let bad = FocusOptions {
            selectivity: f32::NAN,
            ..Default::default()
        };
        assert!(stack(&[flat.clone(), flat.clone()], &bad, &w).is_err());
        let stop = Watch::new();
        stop.cancel();
        assert_eq!(
            stack(&[flat.clone(), flat], &FocusOptions::default(), &stop).err(),
            Some(MergeError::Cancelled)
        );
    }
}
