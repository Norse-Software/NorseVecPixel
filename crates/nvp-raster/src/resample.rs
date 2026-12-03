//! Cutting a rectangle out of a composited picture and scaling it, for export.
//!
//! Pictures here are linear light with straight alpha (what the compositors give); the work is
//! done on premultiplied colour so transparent pixels do not bleed into the edges.
//!
//! The `_in` variants average in the document's blend space (`nvp_core::BlendSpace`): an
//! sRGB-blended document averages sRGB-encoded values, as other programs do, so a shrunk fine
//! black and white pattern is mid grey (code 128) instead of the lighter linear-light average
//! (code 188). In and out are still linear light.

use crate::space::{SpaceExt, from_linear_all, to_linear_all};
use nvp_core::{BlendSpace, Resampler};

/// A rectangle on the canvas: x, y, width, height (may reach outside the canvas).
pub type Rect = (i32, i32, u32, u32);

fn premul(p: [f32; 4]) -> [f32; 4] {
    [p[0] * p[3], p[1] * p[3], p[2] * p[3], p[3]]
}

fn unpremul(p: [f32; 4]) -> [f32; 4] {
    if p[3] <= 1e-6 {
        [0.0; 4]
    } else {
        [p[0] / p[3], p[1] / p[3], p[2] / p[3], p[3]]
    }
}

/// The part of `pixels` (`cw` x `ch`, row by row) inside `rect`, made `scale` times as big.
/// Shrinking averages the pixels it covers; enlarging interpolates between them. What lies
/// outside the canvas is transparent. `None` for an empty result.
pub fn crop_scale(
    pixels: &[[f32; 4]],
    cw: u32,
    ch: u32,
    rect: Rect,
    scale: f32,
    max_side: u32,
) -> Option<(u32, u32, Vec<[f32; 4]>)> {
    let (_, _, rw, rh) = rect;
    if rw == 0
        || rh == 0
        || pixels.len() < cw as usize * ch as usize
        || scale.is_nan()
        || scale <= 0.0
    {
        return None;
    }
    let tw = ((rw as f32 * scale).round() as u32).clamp(1, max_side);
    let th = ((rh as f32 * scale).round() as u32).clamp(1, max_side);
    crop_resize(pixels, cw, ch, rect, tw, th).map(|p| (tw, th, p))
}

/// Like `crop_scale`, but to an exact size `tw` x `th` (the two sides may be scaled differently).
pub fn crop_resize(
    pixels: &[[f32; 4]],
    cw: u32,
    ch: u32,
    rect: Rect,
    tw: u32,
    th: u32,
) -> Option<Vec<[f32; 4]>> {
    crop_resize_with(pixels, cw, ch, rect, tw, th, Resampler::Auto)
}

/// For one axis: for every output index the first source index and the normalised weights.
/// Source indices are clamped into `lo..lo + len` (the rectangle's edge is repeated).
fn axis_taps(lo: i64, len: i64, out: u32, r: Resampler) -> Vec<(i64, Vec<f32>)> {
    let s = len as f32 / out as f32;
    // Shrinking widens the kernel so every source pixel counts.
    let fs = s.max(1.0);
    (0..out)
        .map(|o| {
            let centre = (o as f32 + 0.5) * s - 0.5;
            if r == Resampler::Nearest {
                let i = (((o as f32 + 0.5) * s).floor() as i64).clamp(0, len - 1);
                return (lo + i, vec![1.0]);
            }
            let reach = r.support() * fs;
            let first = (centre - reach).ceil() as i64;
            let last = (centre + reach).floor() as i64;
            let mut w: Vec<f32> = (first..=last)
                .map(|k| r.weight((k as f32 - centre) / fs))
                .collect();
            let sum: f32 = w.iter().sum();
            if sum.abs() > 1e-9 {
                w.iter_mut().for_each(|v| *v /= sum);
            } else {
                w = vec![1.0];
                return (lo + (centre.round() as i64).clamp(0, len - 1), w);
            }
            (first, w)
        })
        .collect()
}

/// Resamples with the chosen filter. `Auto` is the plain `crop_resize`; the others are
/// separable (columns first, then rows) on premultiplied colour. A kernel with negative lobes
/// never goes outside the range of the pixels it looked at, so there is no ringing past black,
/// white or (for float pictures) the brightest value.
pub fn crop_resize_with(
    pixels: &[[f32; 4]],
    cw: u32,
    ch: u32,
    rect: Rect,
    tw: u32,
    th: u32,
    how: Resampler,
) -> Option<Vec<[f32; 4]>> {
    if how != Resampler::Auto {
        let (rx, ry, rw, rh) = rect;
        if rw == 0 || rh == 0 || tw == 0 || th == 0 || pixels.len() < cw as usize * ch as usize {
            return None;
        }
        let at = |x: i64, y: i64| -> [f32; 4] {
            if x < 0 || y < 0 || x >= i64::from(cw) || y >= i64::from(ch) {
                [0.0; 4]
            } else {
                premul(pixels[y as usize * cw as usize + x as usize])
            }
        };
        let xs = axis_taps(i64::from(rx), i64::from(rw), tw, how);
        let ys = axis_taps(i64::from(ry), i64::from(rh), th, how);
        let combine = |taps: &[f32], get: &dyn Fn(usize) -> [f32; 4]| -> [f32; 4] {
            let mut acc = [0.0f32; 4];
            let mut lo = [f32::MAX; 4];
            let mut hi = [f32::MIN; 4];
            for (i, &w) in taps.iter().enumerate() {
                let p = get(i);
                for c in 0..4 {
                    acc[c] += w * p[c];
                    lo[c] = lo[c].min(p[c]);
                    hi[c] = hi[c].max(p[c]);
                }
            }
            for c in 0..4 {
                acc[c] = acc[c].clamp(lo[c], hi[c]);
            }
            acc
        };
        // Pass 1: every row of the rectangle, `tw` wide.
        let rows = crate::par::par_map(tw as usize, rh as usize, |tx, y| {
            let (first, w) = &xs[tx];
            let y = i64::from(ry) + y as i64;
            combine(w, &|i| {
                let k = (*first - i64::from(rx) + i as i64).clamp(0, i64::from(rw) - 1);
                at(i64::from(rx) + k, y)
            })
        });
        // Pass 2: down the columns.
        let out = crate::par::par_map(tw as usize, th as usize, |tx, ty| {
            let (first, w) = &ys[ty];
            let p = combine(w, &|i| {
                let k = (*first - i64::from(ry) + i as i64).clamp(0, i64::from(rh) - 1);
                rows[k as usize * tw as usize + tx]
            });
            unpremul([p[0], p[1], p[2], p[3].clamp(0.0, 1.0)])
        });
        return Some(out);
    }
    let (rx, ry, rw, rh) = rect;
    if rw == 0 || rh == 0 || tw == 0 || th == 0 || pixels.len() < cw as usize * ch as usize {
        return None;
    }
    let (sx, sy) = (rw as f32 / tw as f32, rh as f32 / th as f32);
    let at = |x: i64, y: i64| -> [f32; 4] {
        if x < 0 || y < 0 || x >= i64::from(cw) || y >= i64::from(ch) {
            [0.0; 4]
        } else {
            premul(pixels[y as usize * cw as usize + x as usize])
        }
    };
    let out = crate::par::par_map(tw as usize, th as usize, |tx, ty| {
        let (tx, ty) = (tx as u32, ty as u32);
        let px = if sx > 1.0 + 1e-6 || sy > 1.0 + 1e-6 {
            // Box average over the source area this pixel covers (fractional edges).
            let (x0, x1) = (rx as f32 + tx as f32 * sx, rx as f32 + (tx + 1) as f32 * sx);
            let (y0, y1) = (ry as f32 + ty as f32 * sy, ry as f32 + (ty + 1) as f32 * sy);
            let mut acc = [0.0f32; 4];
            let mut wsum = 0.0;
            for yy in y0.floor() as i64..y1.ceil() as i64 {
                let wy = (y1.min(yy as f32 + 1.0) - y0.max(yy as f32)).max(0.0);
                for xx in x0.floor() as i64..x1.ceil() as i64 {
                    let wx = (x1.min(xx as f32 + 1.0) - x0.max(xx as f32)).max(0.0);
                    let w = wx * wy;
                    let p = at(xx, yy);
                    for c in 0..4 {
                        acc[c] += p[c] * w;
                    }
                    wsum += w;
                }
            }
            if wsum > 0.0 {
                acc.map(|v| v / wsum)
            } else {
                [0.0; 4]
            }
        } else if (sx - 1.0).abs() < 1e-6 && (sy - 1.0).abs() < 1e-6 {
            at(i64::from(rx) + i64::from(tx), i64::from(ry) + i64::from(ty))
        } else {
            // Enlarging: bilinear between the four nearest pixel centres.
            let fx = rx as f32 + (tx as f32 + 0.5) * sx - 0.5;
            let fy = ry as f32 + (ty as f32 + 0.5) * sy - 0.5;
            let (x0, y0) = (fx.floor(), fy.floor());
            let (ax, ay) = (fx - x0, fy - y0);
            // The edge of the rectangle is repeated, so a picture does not fade at its border.
            let cx = |x: i64| x.clamp(i64::from(rx), i64::from(rx) + i64::from(rw) - 1);
            let cy = |y: i64| y.clamp(i64::from(ry), i64::from(ry) + i64::from(rh) - 1);
            let (x0, y0) = (x0 as i64, y0 as i64);
            let (p00, p10, p01, p11) = (
                at(cx(x0), cy(y0)),
                at(cx(x0 + 1), cy(y0)),
                at(cx(x0), cy(y0 + 1)),
                at(cx(x0 + 1), cy(y0 + 1)),
            );
            let mut o = [0.0f32; 4];
            for c in 0..4 {
                let top = p00[c] + (p10[c] - p00[c]) * ax;
                let bottom = p01[c] + (p11[c] - p01[c]) * ax;
                o[c] = top + (bottom - top) * ay;
            }
            o
        };
        unpremul(px)
    });
    Some(out)
}

/// `crop_scale`, averaging in the blend space `space` (pixels in and out are linear light).
pub fn crop_scale_in(
    pixels: &[[f32; 4]],
    cw: u32,
    ch: u32,
    rect: Rect,
    scale: f32,
    max_side: u32,
    space: BlendSpace,
) -> Option<(u32, u32, Vec<[f32; 4]>)> {
    let (_, _, rw, rh) = rect;
    if rw == 0 || rh == 0 || scale.is_nan() || scale <= 0.0 {
        return None;
    }
    let tw = ((rw as f32 * scale).round() as u32).clamp(1, max_side);
    let th = ((rh as f32 * scale).round() as u32).clamp(1, max_side);
    crop_resize_in(pixels, cw, ch, rect, tw, th, Resampler::Auto, space).map(|p| (tw, th, p))
}

/// `crop_resize_with`, averaging and interpolating in the blend space `space`: linear light as
/// before, or sRGB-encoded values for an sRGB-blended document. Pixels in and out are linear
/// light with straight alpha.
#[allow(clippy::too_many_arguments)]
pub fn crop_resize_in(
    pixels: &[[f32; 4]],
    cw: u32,
    ch: u32,
    rect: Rect,
    tw: u32,
    th: u32,
    how: Resampler,
    space: BlendSpace,
) -> Option<Vec<[f32; 4]>> {
    if space == BlendSpace::Linear {
        return crop_resize_with(pixels, cw, ch, rect, tw, th, how);
    }
    let mut working = pixels.to_vec();
    from_linear_all(space, &mut working);
    let mut out = crop_resize_with(&working, cw, ch, rect, tw, th, how)?;
    to_linear_all(space, &mut out);
    Some(out)
}

/// `flatten_on`, mixing in the blend space `space` (an sRGB-blended document mixes encoded
/// values, like a layer over a background layer of that colour on its canvas).
pub fn flatten_on_in(pixels: &mut [[f32; 4]], bg: [u8; 3], space: BlendSpace) {
    if space == BlendSpace::Linear {
        flatten_on(pixels, bg);
        return;
    }
    let b = bg.map(|v| f32::from(v) / 255.0);
    for p in pixels {
        let w = space.of_linear(*p);
        let a = w[3].clamp(0.0, 1.0);
        let mixed: [f32; 4] = std::array::from_fn(|c| {
            if c == 3 {
                1.0
            } else {
                w[c] * a + b[c] * (1.0 - a)
            }
        });
        *p = space.to_linear(mixed);
    }
}

/// Puts the picture on a solid colour (sRGB 0..=255): no transparency is left.
pub fn flatten_on(pixels: &mut [[f32; 4]], bg: [u8; 3]) {
    let b = bg.map(|v| nvp_color::srgb_to_linear(f32::from(v) / 255.0));
    for p in pixels {
        let a = p[3];
        for c in 0..3 {
            p[c] = p[c] * a + b[c] * (1.0 - a);
        }
        p[3] = 1.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(v: f32) -> u8 {
        nvp_color::linear_to_rgba8([v, v, v, 1.0])[0]
    }

    #[test]
    fn a_shrunk_black_and_white_checker_is_128_in_srgb_documents_and_188_in_linear_ones() {
        let px = checker(8, 8);
        for how in [Resampler::Auto, Resampler::Bilinear, Resampler::Lanczos] {
            let lin =
                crop_resize_in(&px, 8, 8, (0, 0, 8, 8), 2, 2, how, BlendSpace::Linear).unwrap();
            let enc = crop_resize_in(&px, 8, 8, (0, 0, 8, 8), 2, 2, how, BlendSpace::Srgb).unwrap();
            // The box average is exact; the wider kernels weigh the 4 x 4 block a little
            // unevenly (a code or two either way).
            let (lin_ok, enc_ok) = if how == Resampler::Auto {
                (188..=188, 127..=128)
            } else {
                (184..=192, 123..=133)
            };
            assert!(
                lin_ok.contains(&code(lin[0][0])),
                "{how:?} linear {}",
                code(lin[0][0])
            );
            assert!(
                enc_ok.contains(&code(enc[0][0])),
                "{how:?} srgb {}",
                code(enc[0][0])
            );
            // Linear documents keep exactly what they had.
            assert_eq!(
                lin,
                crop_resize_with(&px, 8, 8, (0, 0, 8, 8), 2, 2, how).unwrap()
            );
        }
        let (_, _, half) =
            crop_scale_in(&px, 8, 8, (0, 0, 8, 8), 0.5, 99, BlendSpace::Srgb).unwrap();
        assert!((127..=128).contains(&code(half[5][1])));
        // Scale one in sRGB mode gives the pixels back (to the 8-bit code).
        let (_, _, same) =
            crop_scale_in(&px, 8, 8, (0, 0, 8, 8), 1.0, 99, BlendSpace::Srgb).unwrap();
        for (a, b) in px.iter().zip(&same) {
            assert_eq!(
                nvp_color::linear_to_rgba8(*a),
                nvp_color::linear_to_rgba8(*b)
            );
        }
    }

    #[test]
    fn flattening_mixes_in_the_documents_blend_space() {
        let half_black = [0.0, 0.0, 0.0, 0.5];
        let mut lin = vec![half_black];
        flatten_on_in(&mut lin, [255, 255, 255], BlendSpace::Linear);
        let mut enc = vec![half_black];
        flatten_on_in(&mut enc, [255, 255, 255], BlendSpace::Srgb);
        assert_eq!(code(lin[0][0]), 188);
        assert!(
            (127..=128).contains(&code(enc[0][0])),
            "{}",
            code(enc[0][0])
        );
        assert_eq!(enc[0][3], 1.0);
        // Opaque pixels and the background colour itself are unchanged.
        let red = nvp_color::rgba8_to_linear([200, 30, 10, 255]);
        let mut px = vec![red, [0.0; 4]];
        flatten_on_in(&mut px, [10, 20, 30], BlendSpace::Srgb);
        assert_eq!(nvp_color::linear_to_rgba8(px[0]), [200, 30, 10, 255]);
        assert_eq!(nvp_color::linear_to_rgba8(px[1]), [10, 20, 30, 255]);
    }

    fn checker(w: u32, h: u32) -> Vec<[f32; 4]> {
        (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                if (x + y) % 2 == 0 {
                    [1.0, 1.0, 1.0, 1.0]
                } else {
                    [0.0, 0.0, 0.0, 1.0]
                }
            })
            .collect()
    }

    #[test]
    fn a_crop_at_scale_one_is_exact_and_outside_is_transparent() {
        let px = checker(4, 4);
        let (w, h, out) = crop_scale(&px, 4, 4, (1, 1, 2, 2), 1.0, 1000).unwrap();
        assert_eq!((w, h), (2, 2));
        assert_eq!(out[0], px[5]);
        let (w, h, out) = crop_scale(&px, 4, 4, (3, 3, 3, 3), 1.0, 1000).unwrap();
        assert_eq!((w, h), (3, 3));
        assert_eq!(out[0], px[15]);
        assert_eq!(out[1][3], 0.0, "beyond the canvas");
        assert!(crop_scale(&px, 4, 4, (0, 0, 0, 3), 1.0, 1000).is_none());
    }

    #[test]
    fn shrinking_averages_and_enlarging_interpolates() {
        let px = checker(4, 4);
        let (w, _, out) = crop_scale(&px, 4, 4, (0, 0, 4, 4), 0.5, 1000).unwrap();
        assert_eq!(w, 2);
        assert!((out[0][0] - 0.5).abs() < 1e-6, "a checker averages to grey");
        let (w, h, out) = crop_scale(&px, 4, 4, (0, 0, 2, 1), 4.0, 1000).unwrap();
        assert_eq!((w, h), (8, 4));
        assert!(
            out[3][0] > 0.0 && out[3][0] < 1.0,
            "smooth between white and black"
        );
    }

    #[test]
    fn transparent_edges_do_not_darken_when_shrinking() {
        let mut px = vec![[0.0f32; 4]; 16];
        for p in px.iter_mut().take(8) {
            *p = [1.0, 0.5, 0.25, 1.0];
        }
        let (_, _, out) = crop_scale(&px, 4, 4, (0, 0, 4, 4), 0.5, 1000).unwrap();
        // Top row cells are fully opaque and keep their colour.
        assert!((out[0][0] - 1.0).abs() < 1e-6 && (out[0][3] - 1.0).abs() < 1e-6);
        // Bottom cells are empty.
        assert_eq!(out[2][3], 0.0);
    }

    #[test]
    fn the_output_side_is_capped() {
        let px = checker(4, 4);
        let (w, h, _) = crop_scale(&px, 4, 4, (0, 0, 4, 4), 16.0, 20).unwrap();
        assert_eq!((w, h), (20, 20));
    }

    #[test]
    fn every_filter_keeps_a_flat_colour_and_the_size() {
        let px = vec![[0.25, 0.5, 0.75, 1.0]; 64];
        for r in Resampler::ALL {
            for (tw, th) in [(3, 5), (8, 8), (20, 17)] {
                let out = crop_resize_with(&px, 8, 8, (0, 0, 8, 8), tw, th, r).unwrap();
                assert_eq!(out.len(), (tw * th) as usize);
                for p in out {
                    for c in 0..4 {
                        assert!((p[c] - [0.25, 0.5, 0.75, 1.0][c]).abs() < 1e-4, "{r:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn one_to_one_is_exact_for_every_filter() {
        let px = checker(6, 6);
        for r in Resampler::ALL {
            let out = crop_resize_with(&px, 6, 6, (0, 0, 6, 6), 6, 6, r).unwrap();
            for (a, b) in out.iter().zip(&px) {
                for c in 0..4 {
                    assert!((a[c] - b[c]).abs() < 1e-5, "{r:?}");
                }
            }
        }
    }

    #[test]
    fn nearest_makes_blocks_and_bicubic_stays_in_range() {
        let px = checker(2, 2);
        let out = crop_resize_with(&px, 2, 2, (0, 0, 2, 2), 4, 4, Resampler::Nearest).unwrap();
        assert_eq!(out[0], px[0]);
        assert_eq!(out[1], px[0]);
        assert_eq!(out[2], px[1]);
        // A hard edge enlarged with Lanczos does not overshoot.
        let edge: Vec<[f32; 4]> = (0..8)
            .map(|i| {
                if i < 4 {
                    [0.0, 0.0, 0.0, 1.0]
                } else {
                    [1.0, 1.0, 1.0, 1.0]
                }
            })
            .collect();
        for r in [Resampler::Bicubic, Resampler::Lanczos] {
            let out = crop_resize_with(&edge, 8, 1, (0, 0, 8, 1), 32, 1, r).unwrap();
            assert!(out.iter().all(|p| p[0] >= 0.0 && p[0] <= 1.0), "{r:?}");
            assert!(out[0][0] < 0.01 && out[31][0] > 0.99);
        }
    }

    #[test]
    fn sharper_filters_keep_more_contrast_than_bilinear() {
        // A fine stripe pattern enlarged a little: Lanczos keeps more of the stripes.
        let px: Vec<[f32; 4]> = (0..64)
            .map(|i| {
                if (i / 2) % 2 == 0 {
                    [1.0, 1.0, 1.0, 1.0]
                } else {
                    [0.0, 0.0, 0.0, 1.0]
                }
            })
            .collect();
        let energy = |r| {
            let o = crop_resize_with(&px, 64, 1, (0, 0, 64, 1), 96, 1, r).unwrap();
            o.iter().map(|p| (p[0] - 0.5).powi(2)).sum::<f32>() / o.len() as f32
        };
        assert!(energy(Resampler::Lanczos) > energy(Resampler::Bilinear));
    }

    #[test]
    fn flatten_puts_the_picture_on_a_colour() {
        let mut px = vec![[0.0, 0.0, 0.0, 0.0], [1.0, 1.0, 1.0, 1.0]];
        flatten_on(&mut px, [255, 0, 0]);
        assert_eq!(px[0], [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(px[1], [1.0, 1.0, 1.0, 1.0]);
    }
}
