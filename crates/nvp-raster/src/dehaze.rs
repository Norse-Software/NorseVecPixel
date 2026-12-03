//! Haze removal, written from He, Sun and Tang, "Single Image Haze Removal Using Dark Channel
//! Prior" (CVPR 2009 / TPAMI 2011), with the guided filter of He, Sun and Tang, "Guided Image
//! Filtering" (ECCV 2010, shared with matting in `guided.rs`) in place of soft matting. CPU only.
//!
//! A hazy image is modelled as `I = J t + A (1 - t)`: `J` the scene, `A` the atmospheric light,
//! `t` the transmission. In haze-free outdoor images the minimum over colour channels and a
//! small patch (the dark channel) of `J` is near zero, so `t = 1 - w * dark(I / A)`. The
//! scene is `J = (I - A) / max(t, t0) + A`. All of it works on displayed (sRGB-encoded) values.
//!
//! * `A`: among the 0.1 % of pixels with the brightest dark channel, the pixel with the highest
//!   brightness gives the light (ties go to the lower index, so the result is deterministic).
//! * `t`: refined with a guided filter whose guide is the brightness of the image, radius
//!   `4 * patch` and `eps = 1e-3`.
//! * Fully transparent pixels take no part (they count as bright in the minimum and are
//!   never candidates for `A`) and are left as they are.

#![allow(clippy::needless_range_loop)]

use crate::space::SpaceExt;
use nvp_core::BlendSpace;

type Px = [f32; 4];

/// Smallest transmission the recovery divides by (the paper's `t0`).
const T0: f32 = 0.1;
/// The guided filter's regulariser.
const EPS: f32 = 1e-3;

/// Minimum over the `(2 * r + 1)`-square window around each value (clipped at the edges).
fn min_filter(v: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let mut tmp = vec![0.0f32; v.len()];
    for y in 0..h {
        for x in 0..w {
            let lo = x.saturating_sub(r);
            let hi = (x + r).min(w - 1);
            tmp[y * w + x] = v[y * w + lo..=y * w + hi]
                .iter()
                .fold(f32::INFINITY, |a, b| a.min(*b));
        }
    }
    let mut out = vec![0.0f32; v.len()];
    for y in 0..h {
        let lo = y.saturating_sub(r);
        let hi = (y + r).min(h - 1);
        for x in 0..w {
            out[y * w + x] = (lo..=hi).fold(f32::INFINITY, |a, yy| a.min(tmp[yy * w + x]));
        }
    }
    out
}

/// The atmospheric light (displayed values) estimated from the image: see the module notes.
pub fn estimate_light(enc: &[[f32; 3]], seen: &[bool], dark: &[f32]) -> [f32; 3] {
    let mut idx: Vec<usize> = (0..enc.len()).filter(|i| seen[*i]).collect();
    if idx.is_empty() {
        return [1.0; 3];
    }
    // Brightest dark channel first; equal values keep the lower index first.
    idx.sort_by(|a, b| dark[*b].total_cmp(&dark[*a]).then(a.cmp(b)));
    let count = (idx.len() / 1000).max(1);
    let mut best = idx[0];
    let sum = |i: usize| enc[i][0] + enc[i][1] + enc[i][2];
    for &i in &idx[..count] {
        if sum(i) > sum(best) {
            best = i;
        }
    }
    enc[best]
}

/// Removes haze from `src` (linear, straight alpha). `light` is the atmospheric light in
/// displayed values, or `None` to estimate it.
pub fn dehaze(
    src: &[Px],
    w: usize,
    h: usize,
    strength: f32,
    patch: usize,
    light: Option<[f32; 3]>,
) -> Vec<Px> {
    dehaze_in(src, w, h, strength, patch, light, BlendSpace::Linear)
}

/// `dehaze` on working values of `sp` (see `crate::space`).
pub fn dehaze_in(
    src: &[Px],
    w: usize,
    h: usize,
    strength: f32,
    patch: usize,
    light: Option<[f32; 3]>,
    sp: BlendSpace,
) -> Vec<Px> {
    if w == 0 || h == 0 {
        return src.to_vec();
    }
    let seen: Vec<bool> = src.iter().map(|p| p[3] > 0.0).collect();
    let enc: Vec<[f32; 3]> = src
        .iter()
        .map(|p| [p[0], p[1], p[2]].map(|c| sp.enc(c).clamp(0.0, 1.0)))
        .collect();
    // The dark channel of the image; unseen pixels count as bright so they pull nothing down.
    let channel_min: Vec<f32> = enc
        .iter()
        .zip(&seen)
        .map(|(e, s)| if *s { e[0].min(e[1]).min(e[2]) } else { 1.0 })
        .collect();
    let dark = min_filter(&channel_min, w, h, patch);
    let a = light
        .unwrap_or_else(|| estimate_light(&enc, &seen, &dark))
        .map(|c| c.clamp(0.05, 1.0));
    // Raw transmission from the dark channel of I / A.
    let normalised: Vec<f32> = enc
        .iter()
        .zip(&seen)
        .map(|(e, s)| {
            if *s {
                (e[0] / a[0]).min(e[1] / a[1]).min(e[2] / a[2])
            } else {
                1.0
            }
        })
        .collect();
    let dark_n = min_filter(&normalised, w, h, patch);
    let t_raw: Vec<f32> = dark_n
        .iter()
        .map(|d| (1.0 - strength * d).clamp(0.0, 1.0))
        .collect();
    // Refine with the guided filter, the brightness of the image as the guide.
    let guide: Vec<f32> = enc
        .iter()
        .map(|e| 0.2126 * e[0] + 0.7152 * e[1] + 0.0722 * e[2])
        .collect();
    let t = crate::guided::guided_gray(&guide, &t_raw, None, w, h, (4 * patch).max(1), EPS);
    src.iter()
        .enumerate()
        .map(|(i, s)| {
            if !seen[i] {
                return *s;
            }
            let t = t[i].clamp(T0, 1.0);
            let mut out = *s;
            for c in 0..3 {
                let j = (enc[i][c] - a[c]) / t + a[c];
                out[c] = sp.dec(j.clamp(0.0, 1.0));
            }
            out
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[allow(unused_imports)]
    use nvp_color::{linear_to_srgb, srgb_to_linear};

    /// A scene with a dark pixel in every patch and bright patches, seen through haze:
    /// `I = J t + A (1 - t)` on displayed values.
    fn hazy(w: usize, h: usize, t: f32, a: f32) -> (Vec<Px>, Vec<Px>) {
        let scene: Vec<[f32; 3]> = (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                let bright = 0.35 + 0.5 * (((x / 5 + y / 5) % 3) as f32 / 2.0);
                if y < h / 8 {
                    // A sky: as bright as the air light itself, with no dark pixels.
                    [a, a, a]
                } else if (x + 2 * y) % 5 == 0 {
                    [0.02, 0.03, 0.02]
                } else {
                    [bright, bright * 0.9, bright * 0.7]
                }
            })
            .collect();
        let lin = |e: [f32; 3]| -> Px {
            [
                srgb_to_linear(e[0]),
                srgb_to_linear(e[1]),
                srgb_to_linear(e[2]),
                1.0,
            ]
        };
        let hazy: Vec<Px> = scene
            .iter()
            .map(|j| lin([0, 1, 2].map(|c| j[c] * t + a * (1.0 - t))))
            .collect();
        let clear: Vec<Px> = scene.iter().map(|j| lin(*j)).collect();
        (hazy, clear)
    }

    fn mean_abs_error(a: &[Px], b: &[Px]) -> f32 {
        let mut s = 0.0;
        for (p, q) in a.iter().zip(b) {
            for c in 0..3 {
                s += (linear_to_srgb(p[c]) - linear_to_srgb(q[c])).abs();
            }
        }
        s / (a.len() * 3) as f32
    }

    fn spread(v: &[Px]) -> f32 {
        let e: Vec<f32> = v.iter().map(|p| linear_to_srgb(p[1])).collect();
        let m = e.iter().sum::<f32>() / e.len() as f32;
        (e.iter().map(|x| (x - m) * (x - m)).sum::<f32>() / e.len() as f32).sqrt()
    }

    #[test]
    fn the_atmospheric_light_is_found_and_haze_is_taken_out() {
        let (w, h) = (60, 40);
        let (hazy, clear) = hazy(w, h, 0.5, 0.9);
        let enc: Vec<[f32; 3]> = hazy
            .iter()
            .map(|p| [p[0], p[1], p[2]].map(linear_to_srgb))
            .collect();
        let seen = vec![true; w * h];
        let cm: Vec<f32> = enc.iter().map(|e| e[0].min(e[1]).min(e[2])).collect();
        let dark = min_filter(&cm, w, h, 3);
        let a = estimate_light(&enc, &seen, &dark);
        for c in a {
            assert!((c - 0.9).abs() < 0.12, "estimated light {a:?}");
        }
        let out = dehaze(&hazy, w, h, 0.95, 3, None);
        assert!(
            spread(&out) > spread(&hazy) * 1.5,
            "contrast {} -> {}",
            spread(&hazy),
            spread(&out)
        );
        assert!(
            mean_abs_error(&out, &clear) < mean_abs_error(&hazy, &clear) * 0.5,
            "closer to the haze-free scene: {} vs {}",
            mean_abs_error(&out, &clear),
            mean_abs_error(&hazy, &clear)
        );
    }

    #[test]
    fn a_given_light_is_used_and_no_strength_changes_little() {
        let (w, h) = (40, 30);
        let (hazy, _) = hazy(w, h, 0.5, 0.9);
        let given = dehaze(&hazy, w, h, 0.9, 3, Some([0.9; 3]));
        let auto = dehaze(&hazy, w, h, 0.9, 3, None);
        assert!(mean_abs_error(&given, &auto) < 0.08);
        // Strength 0 means t = 1 everywhere: the picture comes back.
        let none = dehaze(&hazy, w, h, 0.0, 3, Some([0.9; 3]));
        assert!(mean_abs_error(&none, &hazy) < 0.01);
    }

    #[test]
    fn transparent_pixels_are_left_alone_and_the_result_is_repeatable() {
        let (w, h) = (30, 20);
        let (mut img, _) = hazy(w, h, 0.5, 0.9);
        img[5 * w + 5] = [0.0; 4];
        img[6 * w + 6][3] = 0.5;
        let a = dehaze(&img, w, h, 0.9, 2, None);
        let b = dehaze(&img, w, h, 0.9, 2, None);
        assert_eq!(a, b);
        assert_eq!(a[5 * w + 5], [0.0; 4]);
        assert_eq!(a[6 * w + 6][3], 0.5);
        assert!(a.iter().all(|p| p.iter().all(|v| v.is_finite())));
    }
}
