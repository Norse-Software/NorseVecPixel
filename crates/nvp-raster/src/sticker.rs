//! Sticker outline: the CPU reference (the GPU jump-flood passes in `nvp-gpu` are tested against
//! it).
//!
//! One or two rings of solid colour around the alpha of a picture, laid BEHIND it, the way a die-cut
//! sticker has a white border and a cut line. The shape is every pixel whose alpha is at least
//! `STICKER_ALPHA_CUT`. For every pixel the distance `d` to the nearest shape pixel (centre to
//! centre) is worked out EXACTLY: the Euclidean distance transform of Felzenszwalb and
//! Huttenlocher (`matting::distance_to`) for round corners, and for hard (square) corners the
//! largest axis distance, which a two-pass 8-neighbour chamfer with unit weights gives exactly.
//! A ring of `width` covers `clamp(width + 0.5 - d, 0, 1)`: one soft pixel at its rim. The second
//! ring lies beneath the first and reaches `width2` further. Colours are laid as premultiplied
//! colour behind the picture (`under * (1 - alpha)`), like the outer glow.
//!
//! Our own design from the public idea of a sticker border; the distance transforms are
//! textbook (see PROVENANCE).

use crate::filter::{premultiply, unpremultiply};
use crate::matting::distance_to;
use crate::par::par_chunks;
use crate::space::SpaceExt;
use nvp_core::BlendSpace;
use nvp_core::filter::{STICKER_ALPHA_CUT, StickerOutline};

type Px = [f32; 4];

/// What the distance of a pixel is when there is no shape at all.
pub const FAR: f32 = 1e20;

/// The distance from every pixel to the nearest shape pixel of `src` (alpha at or above the
/// cut): exact, `corners` 0 = Euclidean, 1 = largest axis distance.
pub fn distance_field(src: &[Px], w: usize, h: usize, corners: u32) -> Vec<f32> {
    let seed: Vec<bool> = src.iter().map(|p| p[3] >= STICKER_ALPHA_CUT).collect();
    if corners == 0 {
        return distance_to(&seed, w, h);
    }
    chebyshev(&seed, w, h)
}

/// Largest-axis distance to the nearest seed: a forward and a backward sweep of the
/// 8-neighbourhood with unit weights is exact for this metric.
fn chebyshev(seed: &[bool], w: usize, h: usize) -> Vec<f32> {
    let mut d: Vec<f32> = seed.iter().map(|s| if *s { 0.0 } else { FAR }).collect();
    let at = |d: &[f32], x: isize, y: isize| {
        if x < 0 || y < 0 || x >= w as isize || y >= h as isize {
            FAR
        } else {
            d[y as usize * w + x as usize]
        }
    };
    for y in 0..h as isize {
        for x in 0..w as isize {
            let i = y as usize * w + x as usize;
            let m = at(&d, x - 1, y)
                .min(at(&d, x - 1, y - 1))
                .min(at(&d, x, y - 1))
                .min(at(&d, x + 1, y - 1));
            d[i] = d[i].min(m + 1.0);
        }
    }
    for y in (0..h as isize).rev() {
        for x in (0..w as isize).rev() {
            let i = y as usize * w + x as usize;
            let m = at(&d, x + 1, y)
                .min(at(&d, x + 1, y + 1))
                .min(at(&d, x, y + 1))
                .min(at(&d, x - 1, y + 1));
            d[i] = d[i].min(m + 1.0);
        }
    }
    d
}

/// Coverage of a ring reaching `reach` pixels from the shape at distance `d`: one soft pixel at
/// the rim; none for a ring of no width.
pub fn ring_coverage(d: f32, reach: f32) -> f32 {
    if reach <= 0.0 {
        0.0
    } else {
        (reach + 0.5 - d).clamp(0.0, 1.0)
    }
}

/// The sticker outline of `src` (straight alpha, working values of `sp`).
pub fn sticker_in(src: &[Px], w: usize, h: usize, s: &StickerOutline, sp: BlendSpace) -> Vec<Px> {
    if s.is_identity() || w == 0 || h == 0 {
        return src.to_vec();
    }
    let d = distance_field(src, w, h, s.corners);
    let ring1 = if s.opacity > 0.0 { s.width } else { 0.0 };
    let reach2 = if s.opacity2 > 0.0 && s.width2 > 0.0 {
        s.width + s.width2
    } else {
        0.0
    };
    let lin1 = s.color.map(|v| sp.dec(v));
    let lin2 = s.color2.map(|v| sp.dec(v));
    let mut out = src.to_vec();
    par_chunks(&mut out, w, |first, chunk| {
        for (j, px) in chunk.iter_mut().enumerate() {
            let dist = d[first + j];
            let a1 = ring_coverage(dist, ring1) * s.opacity;
            let a2 = ring_coverage(dist, reach2) * s.opacity2;
            let r1 = [lin1[0] * a1, lin1[1] * a1, lin1[2] * a1, a1];
            let r2 = [lin2[0] * a2, lin2[1] * a2, lin2[2] * a2, a2];
            let over = premultiply(*px);
            let k = (1.0 - a1) * (1.0 - px[3]);
            let k1 = 1.0 - px[3];
            *px = unpremultiply([
                over[0] + r1[0] * k1 + r2[0] * k,
                over[1] + r1[1] * k1 + r2[1] * k,
                over[2] + r1[2] * k1 + r2[2] * k,
                over[3] + r1[3] * k1 + r2[3] * k,
            ]);
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(w: usize, h: usize, x0: usize, y0: usize, x1: usize, y1: usize) -> Vec<Px> {
        (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                if x >= x0 && x < x1 && y >= y0 && y < y1 {
                    [0.8, 0.2, 0.2, 1.0]
                } else {
                    [0.0; 4]
                }
            })
            .collect()
    }

    #[test]
    fn the_distance_field_is_the_exact_euclidean_distance_to_the_nearest_shape_pixel() {
        let (w, h) = (23, 17);
        let mut src = square(w, h, 0, 0, 0, 0);
        for (x, y) in [(5usize, 4usize), (17, 12), (2, 15)] {
            src[y * w + x] = [1.0, 1.0, 1.0, 1.0];
        }
        let d = distance_field(&src, w, h, 0);
        for y in 0..h {
            for x in 0..w {
                let want = [(5i32, 4i32), (17, 12), (2, 15)]
                    .iter()
                    .map(|(sx, sy)| {
                        let (dx, dy) = (x as i32 - sx, y as i32 - sy);
                        ((dx * dx + dy * dy) as f32).sqrt()
                    })
                    .fold(f32::MAX, f32::min);
                assert!((d[y * w + x] - want).abs() < 1e-3, "{x},{y}");
            }
        }
    }

    #[test]
    fn the_hard_corner_distance_is_the_largest_axis_distance() {
        let (w, h) = (21, 19);
        let mut src = square(w, h, 0, 0, 0, 0);
        for (x, y) in [(3usize, 3usize), (15, 14)] {
            src[y * w + x] = [1.0, 1.0, 1.0, 1.0];
        }
        let d = distance_field(&src, w, h, 1);
        for y in 0..h {
            for x in 0..w {
                let want = [(3i32, 3i32), (15, 14)]
                    .iter()
                    .map(|(sx, sy)| (x as i32 - sx).abs().max((y as i32 - sy).abs()) as f32)
                    .fold(f32::MAX, f32::min);
                assert_eq!(d[y * w + x], want, "{x},{y}");
            }
        }
    }

    #[test]
    fn a_picture_without_a_shape_or_an_outline_of_no_width_is_returned_as_it_is() {
        let src = square(8, 8, 0, 0, 0, 0);
        let s = StickerOutline::standard();
        assert_eq!(sticker_in(&src, 8, 8, &s, BlendSpace::Linear), src);
        let src = square(8, 8, 2, 2, 5, 5);
        let none = StickerOutline { width: 0.0, ..s };
        assert_eq!(sticker_in(&src, 8, 8, &none, BlendSpace::Linear), src);
    }

    #[test]
    fn the_ring_lies_behind_the_picture_and_ends_one_soft_pixel_at_its_width() {
        let (w, h) = (40, 40);
        let src = square(w, h, 15, 15, 25, 25);
        let s = StickerOutline {
            width: 5.0,
            ..StickerOutline::standard()
        };
        let out = sticker_in(&src, w, h, &s, BlendSpace::Linear);
        // The picture is untouched.
        assert_eq!(out[20 * w + 20], src[20 * w + 20]);
        // On the axis: distance 1..4 is fully white, 5 (the width) is half, 6 nothing.
        for dist in 1..=4usize {
            let p = out[20 * w + 24 + dist];
            assert!((p[3] - 1.0).abs() < 1e-6 && p[0] > 0.99, "{dist}: {p:?}");
        }
        assert!(
            (out[20 * w + 29][3] - 0.5).abs() < 1e-6,
            "{:?}",
            out[20 * w + 29]
        );
        assert_eq!(out[20 * w + 30][3], 0.0);
        // A round corner: the diagonal ends sooner than the straight sides.
        assert!(out[(25 + 4) * w + 29][3] < 0.9);
        let hard = StickerOutline { corners: 1, ..s };
        let sq = sticker_in(&src, w, h, &hard, BlendSpace::Linear);
        assert!(
            (sq[(24 + 4) * w + 24 + 4][3] - 1.0).abs() < 1e-6,
            "square corner is filled"
        );
    }

    #[test]
    fn two_rings_stack_and_the_inner_one_covers_the_outer() {
        let (w, h) = (40, 40);
        let src = square(w, h, 15, 15, 25, 25);
        let s = StickerOutline {
            width: 4.0,
            width2: 3.0,
            opacity2: 1.0,
            color2: [0.0, 0.0, 0.0],
            ..StickerOutline::standard()
        };
        let out = sticker_in(&src, w, h, &s, BlendSpace::Linear);
        let inner = out[20 * w + 26];
        let outer = out[20 * w + 30];
        let beyond = out[20 * w + 33];
        assert!(inner[0] > 0.99 && inner[3] > 0.99, "{inner:?}");
        assert!(outer[0] < 0.01 && outer[3] > 0.99, "{outer:?}");
        assert_eq!(beyond[3], 0.0);
    }

    #[test]
    fn a_semi_transparent_ring_shows_the_outer_one_through_it() {
        let (w, h) = (30, 12);
        let src = square(w, h, 10, 4, 14, 8);
        let s = StickerOutline {
            width: 3.0,
            opacity: 0.5,
            width2: 2.0,
            opacity2: 1.0,
            color2: [0.0, 0.0, 0.0],
            ..StickerOutline::standard()
        };
        let out = sticker_in(&src, w, h, &s, BlendSpace::Linear);
        let p = out[5 * w + 15];
        // Half white over black: premultiplied (0.5, 0.5, 0.5, 1); straight colour 0.5.
        assert!(
            (p[3] - 1.0).abs() < 1e-6 && (p[0] - 0.5).abs() < 1e-5,
            "{p:?}"
        );
    }

    #[test]
    fn hostile_sizes_and_numbers_do_not_panic() {
        let s = StickerOutline::from_params(&[
            f32::NAN,
            9.0,
            -3.0,
            5.0,
            1e9,
            2.0,
            2.0,
            2.0,
            2.0,
            1e9,
            7.0,
        ])
        .unwrap();
        assert_eq!(s.width, 256.0);
        let src = vec![[1.0, 0.0, 0.0, 1.0]];
        let out = sticker_in(&src, 1, 1, &s, BlendSpace::Srgb);
        assert_eq!(out.len(), 1);
        assert!(sticker_in(&[], 0, 0, &s, BlendSpace::Linear).is_empty());
    }
}
