//! Cutout: the CPU reference (the GPU shader in `nvp-gpu` is tested against it).
//!
//! The look of a picture made of roughly cut pieces of coloured paper. Our own design from the
//! public description of such a filter (number of levels, edge simplicity, edge fidelity); it is
//! deterministic and LOCAL (every pixel only looks at a small neighbourhood, no palette of the
//! whole picture), so it works as a live filter layer and in a magnified render. Steps:
//!
//! 1. Smooth: Gaussian blur of `1.5 * simplicity` px on premultiplied colour (horizontal, then
//!    vertical; `nvp_core::filter::gaussian_kernel`).
//! 2. Edge fidelity: mix the blurred colour with a Kuwahara copy of the original (radius 1, the
//!    same quadrant rule as Oil Paint) by `fidelity / 3`, on premultiplied colour.
//! 3. Bands: the displayed brightness (Rec. 709 weights on sRGB-encoded values, clamped to
//!    0..1) of that mix gives the band `min(floor(Y * levels), levels - 1)`. A pixel that is
//!    fully transparent in the original has no band and never votes.
//! 4. Regions: every pixel takes the band most common in the disc of radius
//!    `r = 1 + round(simplicity)` around it (offsets with `dx^2 + dy^2 <= r^2 + r`, edges
//!    clamped). Ties go to the LOWEST band. This removes islands smaller than the disc and
//!    smooths region outlines.
//! 5. Region colour: the alpha-weighted mean ORIGINAL colour (sum of premultiplied colour over
//!    the sum of alpha) of the voting pixels of the winning band in the disc, then posterised
//!    per channel on displayed values to `2 * levels` values: `floor(e * (2L - 1) + 0.5) /
//!    (2L - 1)`. Alpha stays the pixel's own; fully transparent pixels are returned unchanged.
//!
//! Sums run rows top to bottom, left to right, as in the shader.

#![allow(clippy::needless_range_loop)]

use crate::filter::{clamp_index, kuwahara_premult_at, premultiply, unpremultiply};
use crate::par::par_map;
use crate::space::SpaceExt;
use nvp_core::BlendSpace;
use nvp_core::filter::{
    MAX_CUTOUT_FIDELITY, MAX_CUTOUT_LEVELS, cutout_blur_sigma, cutout_region_radius,
    gaussian_kernel,
};

type Px = [f32; 4];

/// The band of a pixel that does not vote (fully transparent in the original).
pub const NO_BAND: u8 = u8::MAX;

/// Displayed brightness (0..=1) of a premultiplied colour.
fn shown_brightness(pm: Px, sp: BlendSpace) -> f32 {
    let s = unpremultiply(pm);
    let e = [s[0], s[1], s[2]].map(|v| sp.enc(v.clamp(0.0, 1.0)));
    0.2126 * e[0] + 0.7152 * e[1] + 0.0722 * e[2]
}

/// The band (0..levels) of a displayed brightness.
pub fn band_of(brightness: f32, levels: u32) -> u8 {
    let l = levels.clamp(2, MAX_CUTOUT_LEVELS);
    ((brightness * l as f32).floor().max(0.0) as u32).min(l - 1) as u8
}

/// Posterises one displayed value to `2 * levels` values.
pub fn posterise(e: f32, levels: u32) -> f32 {
    let n = (2 * levels.clamp(2, MAX_CUTOUT_LEVELS) - 1) as f32;
    (e.clamp(0.0, 1.0) * n + 0.5).floor() / n
}

/// The band of every pixel (steps 1 to 3), `NO_BAND` where the original is fully transparent.
/// `sigma` is the blur's standard deviation, `kuwahara` the Kuwahara radius.
pub fn bands(
    src: &[Px],
    w: usize,
    h: usize,
    levels: u32,
    sigma: f32,
    kuwahara: isize,
    fidelity: u32,
) -> Vec<u8> {
    bands_in(
        src,
        w,
        h,
        levels,
        sigma,
        kuwahara,
        fidelity,
        BlendSpace::Linear,
    )
}

/// `bands` on working values of `sp` (see `crate::space`).
#[allow(clippy::too_many_arguments)]
pub fn bands_in(
    src: &[Px],
    w: usize,
    h: usize,
    levels: u32,
    sigma: f32,
    kuwahara: isize,
    fidelity: u32,
    sp: BlendSpace,
) -> Vec<u8> {
    let premult: Vec<Px> = src.iter().map(|p| premultiply(*p)).collect();
    let kernel = gaussian_kernel(sigma);
    let r = (kernel.len() / 2) as isize;
    let tmp: Vec<Px> = par_map(w, h, |x, y| {
        let mut acc = [0.0f32; 4];
        for (k, wt) in kernel.iter().enumerate() {
            let p = premult[y * w + clamp_index(x as isize + k as isize - r, w)];
            for c in 0..4 {
                acc[c] += wt * p[c];
            }
        }
        acc
    });
    let t = fidelity.clamp(1, MAX_CUTOUT_FIDELITY) as f32 / 3.0;
    par_map(w, h, |x, y| {
        if src[y * w + x][3] <= 0.0 {
            return [f32::from(NO_BAND), 0.0, 0.0, 0.0];
        }
        let mut smooth = [0.0f32; 4];
        for (k, wt) in kernel.iter().enumerate() {
            let p = tmp[clamp_index(y as isize + k as isize - r, h) * w + x];
            for c in 0..4 {
                smooth[c] += wt * p[c];
            }
        }
        let edge = kuwahara_premult_at(&premult, w, h, x, y, kuwahara);
        let mixed: Px = std::array::from_fn(|c| smooth[c] + (edge[c] - smooth[c]) * t);
        [
            f32::from(band_of(shown_brightness(mixed, sp), levels)),
            0.0,
            0.0,
            0.0,
        ]
    })
    .into_iter()
    .map(|p| p[0] as u8)
    .collect()
}

/// Steps 4 and 5: the majority band in the disc of radius `radius` and its mean original colour.
pub fn regions(src: &[Px], band: &[u8], w: usize, h: usize, levels: u32, radius: isize) -> Vec<Px> {
    regions_in(src, band, w, h, levels, radius, BlendSpace::Linear)
}

/// `regions` on working values of `sp` (see `crate::space`).
pub fn regions_in(
    src: &[Px],
    band: &[u8],
    w: usize,
    h: usize,
    levels: u32,
    radius: isize,
    sp: BlendSpace,
) -> Vec<Px> {
    let levels = levels.clamp(2, MAX_CUTOUT_LEVELS);
    let premult: Vec<Px> = src.iter().map(|p| premultiply(*p)).collect();
    let limit = radius * radius + radius;
    par_map(w, h, |x, y| {
        let own = src[y * w + x];
        if own[3] <= 0.0 {
            return own;
        }
        let mut counts = [0u32; MAX_CUTOUT_LEVELS as usize];
        let mut sums = [[0.0f32; 4]; MAX_CUTOUT_LEVELS as usize];
        for dy in -radius..=radius {
            for dx in -radius..=radius {
                if dx * dx + dy * dy > limit {
                    continue;
                }
                let i = clamp_index(y as isize + dy, h) * w + clamp_index(x as isize + dx, w);
                let b = band[i];
                if b == NO_BAND {
                    continue;
                }
                let b = usize::from(b);
                counts[b] += 1;
                for c in 0..4 {
                    sums[b][c] += premult[i][c];
                }
            }
        }
        // Ties go to the lowest band: only a strictly larger count takes over.
        let mut win = 0usize;
        for b in 1..levels as usize {
            if counts[b] > counts[win] {
                win = b;
            }
        }
        let s = sums[win];
        if s[3] <= 0.0 {
            return own;
        }
        let colour: [f32; 3] = std::array::from_fn(|c| {
            sp.dec(posterise(sp.enc((s[c] / s[3]).clamp(0.0, 1.0)), levels))
        });
        [colour[0], colour[1], colour[2], own[3]]
    })
}

/// The Cutout filter at canvas scale (see the module notes).
pub fn cutout(
    src: &[Px],
    w: usize,
    h: usize,
    levels: u32,
    simplicity: f32,
    fidelity: u32,
) -> Vec<Px> {
    cutout_in(src, w, h, levels, simplicity, fidelity, BlendSpace::Linear)
}

/// `cutout` on working values of `sp` (see `crate::space`).
pub fn cutout_in(
    src: &[Px],
    w: usize,
    h: usize,
    levels: u32,
    simplicity: f32,
    fidelity: u32,
    sp: BlendSpace,
) -> Vec<Px> {
    let band = bands_in(
        src,
        w,
        h,
        levels,
        cutout_blur_sigma(simplicity),
        1,
        fidelity,
        sp,
    );
    regions_in(
        src,
        &band,
        w,
        h,
        levels,
        cutout_region_radius(simplicity) as isize,
        sp,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_color::srgb_to_linear as dec;
    #[allow(unused_imports)]
    use nvp_color::{linear_to_srgb, srgb_to_linear};

    fn grey(e: f32, a: f32) -> Px {
        let v = dec(e);
        [v, v, v, a]
    }

    fn distinct(img: &[Px]) -> usize {
        let mut seen: Vec<[u32; 4]> = img.iter().map(|p| p.map(f32::to_bits)).collect();
        seen.sort_unstable();
        seen.dedup();
        seen.len()
    }

    #[test]
    fn bands_and_posterising_follow_the_formulas() {
        assert_eq!(band_of(0.0, 4), 0);
        assert_eq!(band_of(0.249, 4), 0);
        assert_eq!(band_of(0.25, 4), 1);
        assert_eq!(band_of(1.0, 4), 3, "white is in the top band, not past it");
        assert_eq!(band_of(0.99, 2), 1);
        assert_eq!(band_of(-0.5, 3), 0);
        // 2 * levels values: 0, 1/7 ... 1 for four levels.
        assert_eq!(posterise(0.0, 4), 0.0);
        assert_eq!(posterise(1.0, 4), 1.0);
        assert!((posterise(0.2, 4) - 1.0 / 7.0).abs() < 1e-6);
        assert!(
            (posterise(0.5 / 7.0, 4) - 1.0 / 7.0).abs() < 1e-6,
            "half rounds up"
        );
    }

    #[test]
    fn a_flat_picture_stays_one_flat_colour_and_alpha_is_kept() {
        let (w, h) = (12, 9);
        let src = vec![grey(0.4, 0.7); w * h];
        for (levels, simplicity, fidelity) in [(2, 0.0, 1), (5, 3.0, 2), (8, 10.0, 3)] {
            let out = cutout(&src, w, h, levels, simplicity, fidelity);
            assert_eq!(distinct(&out), 1, "{levels} {simplicity} {fidelity}");
            assert!(out.iter().all(|p| p[3] == 0.7));
            let e = linear_to_srgb(out[0][0]);
            assert!((e - posterise(0.4, levels)).abs() < 1e-4, "{e}");
        }
    }

    #[test]
    fn a_ramp_gets_no_more_regions_than_levels_allow() {
        let (w, h) = (64, 6);
        let src: Vec<Px> = (0..w * h)
            .map(|i| grey((i % w) as f32 / (w - 1) as f32, 1.0))
            .collect();
        for levels in 2..=MAX_CUTOUT_LEVELS {
            let band = bands(&src, w, h, levels, 0.0, 1, 1);
            assert!(band.iter().all(|b| u32::from(*b) < levels));
            let used: std::collections::BTreeSet<u8> = band.iter().copied().collect();
            assert_eq!(
                used.len() as u32,
                levels,
                "every band of a full ramp is used"
            );
            let out = cutout(&src, w, h, levels, 0.0, 1);
            // Region means vary a little inside a band; posterising keeps the count small.
            let row: Vec<f32> = out[..w].iter().map(|p| p[0]).collect();
            let mut values = row.clone();
            values.sort_by(f32::total_cmp);
            values.dedup();
            assert!(
                values.len() as u32 <= 2 * levels,
                "{levels}: {} values",
                values.len()
            );
            // Darker stays darker: the output follows the ramp.
            assert!(
                row.windows(2).all(|p| p[0] <= p[1] + 1e-6),
                "{levels}: {row:?}"
            );
        }
    }

    #[test]
    fn an_island_smaller_than_the_region_disc_vanishes() {
        let (w, h) = (21, 21);
        let mut src = vec![grey(0.15, 1.0); w * h];
        // A bright 2 x 2 island in a dark field.
        for y in 9..11 {
            for x in 9..11 {
                src[y * w + x] = grey(0.9, 1.0);
            }
        }
        let out = cutout(&src, w, h, 4, 2.0, 3);
        let expect = linear_to_srgb(out[0][0]);
        for p in &out {
            assert!((linear_to_srgb(p[0]) - expect).abs() < 1e-4, "island left");
        }
        // A large bright block survives.
        let mut big = vec![grey(0.15, 1.0); w * h];
        for y in 4..17 {
            for x in 4..17 {
                big[y * w + x] = grey(0.9, 1.0);
            }
        }
        let out = cutout(&big, w, h, 4, 2.0, 3);
        assert!(linear_to_srgb(out[10 * w + 10][0]) > 0.8);
        assert!(linear_to_srgb(out[0][0]) < 0.2);
    }

    #[test]
    fn ties_go_to_the_lowest_band_and_transparent_pixels_do_not_vote() {
        // Rows of period three: dark, bright, transparent. Every 3 x 3 disc of an opaque pixel
        // holds three dark and three bright votes (the transparent row does not count).
        let (w, h) = (9, 9);
        let src: Vec<Px> = (0..w * h)
            .map(|i| match (i / w) % 3 {
                0 => grey(0.1, 1.0),
                1 => grey(0.9, 1.0),
                _ => [0.3, 0.6, 0.9, 0.0],
            })
            .collect();
        let band = bands(&src, w, h, 2, 0.0, 1, 1);
        for y in 0..h {
            let want = [0, 1, NO_BAND][y % 3];
            assert!(
                band[y * w..(y + 1) * w].iter().all(|b| *b == want),
                "row {y}"
            );
        }
        let out = regions(&src, &band, w, h, 2, 1);
        for y in 1..h - 1 {
            for x in 0..w {
                let p = out[y * w + x];
                if y % 3 == 2 {
                    assert_eq!(p, src[y * w + x], "transparent pixels are left alone");
                } else {
                    assert!(
                        linear_to_srgb(p[0]) < 0.2,
                        "({x}, {y}) tie went to the dark band"
                    );
                    assert_eq!(p[3], 1.0);
                }
            }
        }
    }

    #[test]
    fn half_transparent_pixels_keep_their_alpha_and_get_the_region_colour() {
        let (w, h) = (8, 8);
        let src: Vec<Px> = (0..w * h)
            .map(|i| grey(0.6, if i % 2 == 0 { 1.0 } else { 0.25 }))
            .collect();
        let out = cutout(&src, w, h, 3, 1.0, 2);
        for (o, s) in out.iter().zip(&src) {
            assert_eq!(o[3], s[3]);
            assert!((linear_to_srgb(o[0]) - posterise(0.6, 3)).abs() < 1e-4);
        }
    }

    #[test]
    fn the_result_does_not_depend_on_the_thread_count() {
        let (w, h) = (300, 240);
        let src: Vec<Px> = (0..w * h)
            .map(|i| {
                let (x, y) = ((i % w) as f32, (i / w) as f32);
                [
                    (x / w as f32).powi(2),
                    ((x + y) * 0.013).sin().abs(),
                    (y / h as f32),
                    if (x as usize / 17 + y as usize / 13).is_multiple_of(5) {
                        0.0
                    } else {
                        1.0
                    },
                ]
            })
            .collect();
        crate::par::set_threads(1);
        let one = cutout(&src, w, h, 5, 3.0, 2);
        crate::par::set_threads(0);
        let all = cutout(&src, w, h, 5, 3.0, 2);
        assert_eq!(one, all);
    }
}
