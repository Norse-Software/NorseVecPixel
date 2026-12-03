//! Local contrast and clarity: the CPU reference (the GPU shader is tested against it).
//!
//! Both add `amount` times the detail of the displayed brightness `L` (Rec. 709 weights on the
//! sRGB-encoded colour) to every colour channel, where the detail is `L` minus a blurred copy of
//! `L`. The blur works on straight brightness weighted by alpha, in two separable passes:
//!
//! * horizontal: `mean = sum(g_k r(L_q - L_p) a_q L_q) / den`, `den = sum(g_k r a_q)`;
//! * vertical: the same over the horizontal results, `mean_q` standing for `L_q` and `den_q` for
//!   `a_q`, and the range weight `r` measured against the pixel's own `L_p`.
//!
//! `g` is the Gaussian kernel of `nvp_core::filter::gaussian_kernel` and `r(d) = exp(-d^2 / (2
//! edges^2))` is the range weight that keeps the blur from crossing strong edges (a bilateral
//! filter, here in its separable approximation, which is what keeps halos off edges at a cost
//! of two passes; Tomasi and Manduchi 1998 for the filter, Pham and van Vliet 2005 for the
//! separable form). Clarity uses `r = 1` and weights the detail by `4 L (1 - L)`.

#![allow(clippy::needless_range_loop)]

use crate::par::par_map;
use crate::space::SpaceExt;
use nvp_core::BlendSpace;
use nvp_core::filter::gaussian_kernel;

type Px = [f32; 4];

/// Displayed brightness of a straight-alpha pixel in working values of `sp`.
pub(crate) fn brightness(p: Px, sp: BlendSpace) -> f32 {
    let e = [p[0], p[1], p[2]].map(|v| sp.enc(v));
    0.2126 * e[0] + 0.7152 * e[1] + 0.0722 * e[2]
}

fn range_weight(d: f32, edges: Option<f32>) -> f32 {
    match edges {
        Some(s) => (-(d * d) / (2.0 * s * s)).exp(),
        None => 1.0,
    }
}

/// The edge-preserving (or, with `edges == None`, plain) blur of the displayed brightness of
/// `src`, alpha-weighted. A pixel nothing can be said about keeps its own brightness.
pub fn blurred_brightness(
    src: &[Px],
    w: usize,
    h: usize,
    radius: f32,
    edges: Option<f32>,
    sp: BlendSpace,
) -> Vec<f32> {
    let kernel = gaussian_kernel(radius);
    let r = (kernel.len() / 2) as isize;
    let lum: Vec<f32> = src.iter().map(|p| brightness(*p, sp)).collect();
    let clamp = |i: isize, len: usize| i.clamp(0, len as isize - 1) as usize;
    let tmp: Vec<[f32; 2]> = par_map(w, h, |x, y| {
        let i = y * w + x;
        let lp = lum[i];
        // A transparent pixel has no brightness of its own to measure edges against.
        let opaque = src[i][3] > 0.0;
        let (mut num, mut den) = (0.0f32, 0.0f32);
        for (k, g) in kernel.iter().enumerate() {
            let q = y * w + clamp(x as isize + k as isize - r, w);
            let rw = if opaque {
                range_weight(lum[q] - lp, edges)
            } else {
                1.0
            };
            let wt = g * rw * src[q][3];
            num += wt * lum[q];
            den += wt;
        }
        [if den > 0.0 { num / den } else { lp }, den]
    });
    par_map(w, h, |x, y| {
        let i = y * w + x;
        let lp = lum[i];
        let opaque = src[i][3] > 0.0;
        let (mut num, mut den) = (0.0f32, 0.0f32);
        for (k, g) in kernel.iter().enumerate() {
            let q = clamp(y as isize + k as isize - r, h) * w + x;
            let [t, d] = tmp[q];
            let rw = if opaque {
                range_weight(t - lp, edges)
            } else {
                1.0
            };
            let wt = g * rw * d;
            num += wt * t;
            den += wt;
        }
        if den > 1e-6 { num / den } else { lp }
    })
}

/// Local contrast (`midtones == false`, edge-preserving blur of width `edges`) or clarity
/// (`midtones == true`, plain blur, detail weighted towards the mid tones).
pub fn local_tone(
    src: &[Px],
    w: usize,
    h: usize,
    radius: f32,
    amount: f32,
    edges: Option<f32>,
    midtones: bool,
) -> Vec<Px> {
    local_tone_in(
        src,
        w,
        h,
        radius,
        amount,
        edges,
        midtones,
        BlendSpace::Linear,
    )
}

/// `local_tone` on working values of `sp` (see `crate::space`).
#[allow(clippy::too_many_arguments)]
pub fn local_tone_in(
    src: &[Px],
    w: usize,
    h: usize,
    radius: f32,
    amount: f32,
    edges: Option<f32>,
    midtones: bool,
    sp: BlendSpace,
) -> Vec<Px> {
    let blurred = blurred_brightness(src, w, h, radius, edges, sp);
    src.iter()
        .zip(&blurred)
        .map(|(s, b)| {
            if s[3] <= 0.0 {
                return *s;
            }
            let l = brightness(*s, sp);
            let mut gain = amount;
            if midtones {
                gain *= 4.0 * l * (1.0 - l);
            }
            let delta = gain * (l - b);
            let mut out = *s;
            for c in 0..3 {
                out[c] = sp.dec((sp.enc(s[c]) + delta).clamp(0.0, 1.0));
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

    fn grey(v: f32) -> Px {
        let l = srgb_to_linear(v);
        [l, l, l, 1.0]
    }

    fn enc(p: Px) -> f32 {
        linear_to_srgb(p[0])
    }

    /// A dark left half and a bright right half with a faint ripple on both.
    fn step(w: usize, h: usize) -> Vec<Px> {
        (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                let ripple = if (x + y) % 2 == 0 { 0.02 } else { -0.02 };
                grey((if x < w / 2 { 0.25 } else { 0.75 }) + ripple)
            })
            .collect()
    }

    #[test]
    fn flat_pictures_and_zero_amounts_are_left_alone() {
        let flat = vec![grey(0.4); 20 * 12];
        for midtones in [false, true] {
            let out = local_tone(&flat, 20, 12, 5.0, 2.0, Some(0.3), midtones);
            for (a, b) in flat.iter().zip(&out) {
                assert!((enc(*a) - enc(*b)).abs() < 1e-4);
            }
        }
        let img = step(20, 12);
        let same = local_tone(&img, 20, 12, 5.0, 0.0, Some(0.3), false);
        for (a, b) in img.iter().zip(&same) {
            assert!((enc(*a) - enc(*b)).abs() < 1e-5);
        }
    }

    #[test]
    fn local_contrast_adds_punch_to_detail_and_sign_reverses_it() {
        let (w, h) = (40, 12);
        let img = step(w, h);
        // The ripple in the dark half: distance from the local mean grows with the amount.
        let ripple = |v: &[Px]| (enc(v[6 * w + 10]) - enc(v[6 * w + 11])).abs();
        let more = local_tone(&img, w, h, 4.0, 1.5, Some(0.3), false);
        let less = local_tone(&img, w, h, 4.0, -0.8, Some(0.3), false);
        assert!(
            ripple(&more) > ripple(&img) * 1.5,
            "{} {}",
            ripple(&more),
            ripple(&img)
        );
        assert!(ripple(&less) < ripple(&img) * 0.6);
    }

    #[test]
    fn edge_protection_keeps_halos_off_a_strong_edge() {
        let (w, h) = (40, 8);
        let img = step(w, h);
        // How far a pixel two steps from the big edge is moved (a halo), plain and protected.
        let moved = |edges: f32| {
            let out = local_tone(&img, w, h, 6.0, 2.0, Some(edges), false);
            let (a, b) = (enc(img[4 * w + 18]), enc(out[4 * w + 18]));
            (a - b).abs()
        };
        let plain = moved(1.0);
        let protected = moved(0.05);
        assert!(plain > 0.05, "a plain blur gives a visible halo: {plain}");
        assert!(
            protected < plain * 0.3,
            "protected {protected} against plain {plain}"
        );
    }

    #[test]
    fn clarity_works_on_the_mid_tones_and_spares_shadows_and_highlights() {
        let (w, h) = (24, 24);
        let textured = |base: f32| -> Vec<Px> {
            (0..w * h)
                .map(|i| {
                    grey(
                        base + if (i % w + i / w) % 2 == 0 {
                            0.015
                        } else {
                            -0.015
                        },
                    )
                })
                .collect()
        };
        let change = |base: f32| {
            let img = textured(base);
            let out = local_tone(&img, w, h, 6.0, 2.0, None, true);
            let i = 12 * w + 12;
            (enc(out[i]) - enc(img[i])).abs()
        };
        let mid = change(0.5);
        assert!(mid > 0.02, "{mid}");
        assert!(change(0.03) < mid * 0.25);
        assert!(change(0.97) < mid * 0.25);
    }

    #[test]
    fn transparent_pixels_stay_and_alpha_is_kept() {
        let (w, h) = (16, 8);
        let mut img = step(w, h);
        img[3 * w + 2] = [0.0; 4];
        img[4 * w + 9][3] = 0.4;
        let out = local_tone(&img, w, h, 3.0, 1.0, Some(0.3), false);
        assert_eq!(out[3 * w + 2], [0.0; 4]);
        for (a, b) in img.iter().zip(&out) {
            assert_eq!(a[3], b[3]);
        }
    }
}
