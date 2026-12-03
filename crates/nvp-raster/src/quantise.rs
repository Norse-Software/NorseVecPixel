//! Reducing a picture to a palette: median-cut palette extraction, nearest-colour mapping
//! onto a fixed palette, and two dithers (Floyd-Steinberg error diffusion and ordered Bayer).
//!
//! This is the CPU reference; there is no GPU path because the result is applied for good (with
//! undo) and never kept as a live layer. Every function is a pure function of its input:
//! no randomness, no thread-dependent order, so the same picture and settings always give the
//! same indices. Pixels are sRGB 8-bit RGBA with straight alpha. A pixel with alpha below half
//! counts as transparent: it maps to the palette's transparent entry (when it has one) and takes
//! no part in the error diffusion.

use std::collections::BTreeMap;

use nvp_core::{Palette, StrokeRecorder, TILE_SIZE, TiledImage, TiledMask};

/// How the error of rounding to the palette is spread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dither {
    /// Plain nearest colour.
    None,
    /// Floyd-Steinberg error diffusion, left to right, `strength` 0..=100 (percent of the error
    /// that is passed on).
    FloydSteinberg { strength: u8 },
    /// Ordered dither with a Bayer matrix of `size` 2, 4 or 8 and `strength` 0..=100.
    Bayer { size: u8, strength: u8 },
}

impl Dither {
    /// A short word for messages, file names and the API.
    pub fn name(self) -> &'static str {
        match self {
            Dither::None => "none",
            Dither::FloydSteinberg { .. } => "floyd-steinberg",
            Dither::Bayer { .. } => "bayer",
        }
    }
}

fn luma(c: [u8; 3]) -> u32 {
    u32::from(c[0]) * 299 + u32::from(c[1]) * 587 + u32::from(c[2]) * 114
}

/// Median-cut palette of at most `n` colours (2..=256) from `pixels`. Fully transparent and
/// mostly transparent pixels (alpha below half) are left out of the count; when there are any,
/// entry 0 of the result is a transparent colour and `n - 1` colours are cut. The result is
/// sorted by brightness, then by value, so it does not depend on the order of the pixels.
pub fn median_cut(pixels: &[[u8; 4]], n: usize, name: &str) -> Palette {
    let n = n.clamp(2, nvp_core::palette::MAX_COLOURS);
    let mut hist: BTreeMap<[u8; 3], u32> = BTreeMap::new();
    let mut any_transparent = false;
    for p in pixels {
        if p[3] < 128 {
            any_transparent = true;
        } else {
            *hist.entry([p[0], p[1], p[2]]).or_insert(0) += 1;
        }
    }
    let want = if any_transparent { n - 1 } else { n };
    let mut boxes: Vec<Vec<([u8; 3], u32)>> = vec![hist.into_iter().collect()];
    if boxes[0].is_empty() {
        boxes.clear();
    }
    while boxes.len() < want {
        // Split the box that holds the most pixels among those with more than one colour.
        let pick = boxes
            .iter()
            .enumerate()
            .filter(|(_, b)| b.len() > 1)
            .max_by_key(|(i, b)| {
                (
                    b.iter().map(|(_, c)| u64::from(*c)).sum::<u64>(),
                    usize::MAX - i,
                )
            })
            .map(|(i, _)| i);
        let Some(i) = pick else { break };
        let mut b = boxes.swap_remove(i);
        let range = |ch: usize| {
            let (lo, hi) = b.iter().fold((255u8, 0u8), |(lo, hi), (c, _)| {
                (lo.min(c[ch]), hi.max(c[ch]))
            });
            hi - lo
        };
        // Longest axis; weighted a little so green (which the eye sees best) wins close calls.
        let axis = (0..3)
            .max_by_key(|&ch| (u32::from(range(ch)) * [3, 4, 2][ch], usize::MAX - ch))
            .unwrap_or(0);
        b.sort_by_key(|(c, _)| (c[axis], c[(axis + 1) % 3], c[(axis + 2) % 3]));
        let total: u64 = b.iter().map(|(_, c)| u64::from(*c)).sum();
        let mut acc = 0u64;
        let mut cut = 1;
        for (k, (_, c)) in b.iter().enumerate() {
            acc += u64::from(*c);
            if acc * 2 >= total {
                cut = (k + 1).clamp(1, b.len() - 1);
                break;
            }
        }
        let tail = b.split_off(cut);
        boxes.push(b);
        boxes.push(tail);
    }
    let mut colours: Vec<[u8; 3]> = boxes
        .iter()
        .map(|b| {
            let total: u64 = b.iter().map(|(_, c)| u64::from(*c)).sum::<u64>().max(1);
            let mean = |ch: usize| -> u8 {
                let s: u64 = b
                    .iter()
                    .map(|(c, k)| u64::from(c[ch]) * u64::from(*k))
                    .sum();
                ((s + total / 2) / total) as u8
            };
            [mean(0), mean(1), mean(2)]
        })
        .collect();
    colours.sort_by_key(|c| (luma(*c), *c));
    colours.dedup();
    let mut out: Vec<[u8; 4]> = Vec::with_capacity(colours.len() + 1);
    if any_transparent {
        out.push([0, 0, 0, 0]);
    }
    out.extend(colours.into_iter().map(|c| [c[0], c[1], c[2], 255]));
    Palette::new(name, out)
}

/// The Bayer matrix of `size` (2, 4 or 8) as thresholds in 0..size*size.
fn bayer(size: usize) -> Vec<u32> {
    let mut m = vec![0u32];
    let mut s = 1;
    while s < size {
        let mut next = vec![0u32; (s * 2) * (s * 2)];
        for y in 0..s {
            for x in 0..s {
                let v = m[y * s + x] * 4;
                next[y * 2 * s * 2 + x * 2] = v;
                next[y * 2 * s * 2 + x * 2 + 1] = v + 2;
                next[(y * 2 + 1) * s * 2 + x * 2] = v + 3;
                next[(y * 2 + 1) * s * 2 + x * 2 + 1] = v + 1;
            }
        }
        m = next;
        s *= 2;
    }
    m
}

/// Maps every pixel of a `w` x `h` picture to a palette index. Empty palette: all zeros.
pub fn quantise_pixels(
    pixels: &[[u8; 4]],
    w: usize,
    h: usize,
    palette: &Palette,
    dither: Dither,
) -> Vec<u8> {
    let mut out = vec![0u8; w * h];
    if palette.is_empty() || pixels.len() != w * h {
        return out;
    }
    let pal = palette.colours();
    // Cache of nearest-colour answers: pixel art repeats colours a lot.
    let mut cache: std::collections::HashMap<[u8; 4], u8> = std::collections::HashMap::new();
    let mut nearest = |c: [u8; 4]| -> u8 {
        *cache
            .entry(c)
            .or_insert_with(|| palette.nearest(c).unwrap_or(0) as u8)
    };
    match dither {
        Dither::None => {
            for (o, p) in out.iter_mut().zip(pixels) {
                *o = nearest(*p);
            }
        }
        Dither::Bayer { size, strength } => {
            let size = match size {
                0..=2 => 2,
                3..=4 => 4,
                _ => 8,
            };
            let m = bayer(size);
            let cells = (size * size) as f32;
            let levels = (pal.len() as f32).cbrt().ceil().max(2.0);
            let spread = 255.0 / (levels - 1.0) * f32::from(strength.min(100)) / 100.0;
            for y in 0..h {
                for x in 0..w {
                    let p = pixels[y * w + x];
                    if p[3] < 128 {
                        out[y * w + x] = nearest(p);
                        continue;
                    }
                    let t = (m[(y % size) * size + x % size] as f32 + 0.5) / cells - 0.5;
                    let shift = t * spread;
                    let adj = |v: u8| (f32::from(v) + shift).round().clamp(0.0, 255.0) as u8;
                    out[y * w + x] = nearest([adj(p[0]), adj(p[1]), adj(p[2]), p[3]]);
                }
            }
        }
        Dither::FloydSteinberg { strength } => {
            let k = f32::from(strength.min(100)) / 100.0;
            // Carried error per pixel and channel.
            let mut err = vec![[0f32; 3]; w * h];
            for y in 0..h {
                for x in 0..w {
                    let i = y * w + x;
                    let p = pixels[i];
                    if p[3] < 128 {
                        out[i] = nearest(p);
                        continue;
                    }
                    let adj = |c: usize| (f32::from(p[c]) + err[i][c]).round().clamp(0.0, 255.0);
                    let want = [adj(0) as u8, adj(1) as u8, adj(2) as u8, p[3]];
                    let idx = nearest(want);
                    out[i] = idx;
                    let got = pal[idx as usize];
                    let e = [
                        (adj(0) - f32::from(got[0])) * k,
                        (adj(1) - f32::from(got[1])) * k,
                        (adj(2) - f32::from(got[2])) * k,
                    ];
                    let mut give = |dx: isize, dy: usize, wgt: f32| {
                        let nx = x as isize + dx;
                        if nx < 0 || nx >= w as isize || y + dy >= h {
                            return;
                        }
                        let j = (y + dy) * w + nx as usize;
                        for c in 0..3 {
                            err[j][c] += e[c] * wgt;
                        }
                    };
                    give(1, 0, 7.0 / 16.0);
                    give(-1, 1, 3.0 / 16.0);
                    give(0, 1, 5.0 / 16.0);
                    give(1, 1, 1.0 / 16.0);
                }
            }
        }
    }
    out
}

/// The palette's colours for a list of indices.
pub fn indices_to_pixels(indices: &[u8], palette: &Palette) -> Vec<[u8; 4]> {
    let pal = palette.colours();
    indices
        .iter()
        .map(|&i| pal.get(i as usize).copied().unwrap_or([0, 0, 0, 0]))
        .collect()
}

/// The 8-bit RGBA pixels of a whole layer image (16-bit and float images give their 8-bit
/// preview).
pub fn image_pixels(img: &TiledImage) -> Vec<[u8; 4]> {
    let (w, h) = (img.width(), img.height());
    let mut v = Vec::with_capacity(w as usize * h as usize);
    for y in 0..h {
        for x in 0..w {
            v.push(img.pixel(x, y));
        }
    }
    v
}

/// Maps the pixels of `img` onto `palette` for good, only where `region` (a selection) is at
/// least half selected. The tiles it changes are noted in `rec` for undo. Returns how many
/// pixels changed.
pub fn quantise_image(
    img: &mut TiledImage,
    rec: &mut StrokeRecorder,
    palette: &Palette,
    dither: Dither,
    region: Option<&TiledMask>,
) -> usize {
    if palette.is_empty() {
        return 0;
    }
    let (w, h) = (img.width() as usize, img.height() as usize);
    let src = image_pixels(img);
    let idx = quantise_pixels(&src, w, h, palette, dither);
    let pal = palette.colours();
    let mut changed = 0;
    for y in 0..h {
        for x in 0..w {
            if region.is_some_and(|m| m.get(x as u32, y as u32) < 128) {
                continue;
            }
            let i = y * w + x;
            let new = pal.get(idx[i] as usize).copied().unwrap_or([0, 0, 0, 0]);
            let old = src[i];
            // A fully transparent pixel is the same whatever its colour channels hold.
            if new == old || (new[3] == 0 && old[3] == 0) {
                continue;
            }
            rec.touch(img, (x as u32 / TILE_SIZE, y as u32 / TILE_SIZE));
            img.set_pixel(x as u32, y as u32, new);
            changed += 1;
        }
    }
    changed
}

/// How many distinct colours (and whether any transparent pixel) a picture holds, counting at
/// most `limit + 1` colours.
pub fn count_colours(pixels: &[[u8; 4]], limit: usize) -> usize {
    let mut seen = std::collections::HashSet::new();
    for p in pixels {
        let p = if p[3] == 0 { [0, 0, 0, 0] } else { *p };
        seen.insert(p);
        if seen.len() > limit {
            break;
        }
    }
    seen.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A smooth RGB ramp, `w` x `h`.
    fn ramp(w: usize, h: usize) -> Vec<[u8; 4]> {
        (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                [
                    (x * 255 / (w - 1)) as u8,
                    (y * 255 / (h - 1)) as u8,
                    ((x + y) * 255 / (w + h - 2)) as u8,
                    255,
                ]
            })
            .collect()
    }

    #[test]
    fn median_cut_is_deterministic_independent_of_order_and_of_size() {
        let px = ramp(40, 40);
        let a = median_cut(&px, 16, "a");
        assert_eq!(a.len(), 16);
        assert_eq!(a, median_cut(&px, 16, "a"));
        let mut rev = px.clone();
        rev.reverse();
        assert_eq!(a.colours(), median_cut(&rev, 16, "a").colours());
        assert_eq!(a.deduplicated().len(), 16, "no repeats");
        // Sorted by brightness.
        let l: Vec<u32> = a
            .colours()
            .iter()
            .map(|c| luma([c[0], c[1], c[2]]))
            .collect();
        assert!(l.windows(2).all(|w| w[0] <= w[1]));
    }

    #[test]
    fn median_cut_keeps_the_exact_colours_of_a_picture_that_fits() {
        let px = [
            [10, 20, 30, 255],
            [200, 100, 50, 255],
            [10, 20, 30, 255],
            [0, 0, 0, 0],
        ];
        let p = median_cut(&px, 8, "x");
        assert_eq!(p.len(), 3, "two colours and the transparent entry");
        assert_eq!(p.colours()[0], [0, 0, 0, 0]);
        assert!(p.colours().contains(&[10, 20, 30, 255]));
        assert!(p.colours().contains(&[200, 100, 50, 255]));
    }

    #[test]
    fn nearest_mapping_is_exact_for_palette_colours_and_idempotent() {
        let pal = Palette::builtin("Dusk 16").unwrap();
        let px = ramp(32, 32);
        let idx = quantise_pixels(&px, 32, 32, &pal, Dither::None);
        let once = indices_to_pixels(&idx, &pal);
        let again = quantise_pixels(&once, 32, 32, &pal, Dither::None);
        assert_eq!(indices_to_pixels(&again, &pal), once);
        assert!(once.iter().all(|c| pal.colours().contains(c)));
    }

    #[test]
    fn every_dither_is_deterministic_and_only_uses_palette_colours() {
        let pal = Palette::builtin("RGBI 16").unwrap();
        let px = ramp(30, 20);
        for d in [
            Dither::None,
            Dither::FloydSteinberg { strength: 100 },
            Dither::Bayer {
                size: 4,
                strength: 100,
            },
            Dither::Bayer {
                size: 8,
                strength: 50,
            },
        ] {
            let a = quantise_pixels(&px, 30, 20, &pal, d);
            assert_eq!(a, quantise_pixels(&px, 30, 20, &pal, d), "{d:?}");
            assert!(a.iter().all(|&i| (i as usize) < pal.len()));
        }
    }

    #[test]
    fn dithering_keeps_the_average_brightness_a_plain_mapping_loses() {
        // A flat 30 % grey on black and white: plain mapping gives all black (mean 0), the
        // dithers give about 30 % white.
        let pal = Palette::builtin("Black and white").unwrap();
        let (w, h) = (64, 64);
        let px = vec![[77u8, 77, 77, 255]; w * h];
        let white = |idx: &[u8]| idx.iter().filter(|&&i| i == 1).count() as f32 / idx.len() as f32;
        assert_eq!(white(&quantise_pixels(&px, w, h, &pal, Dither::None)), 0.0);
        for d in [
            Dither::FloydSteinberg { strength: 100 },
            Dither::Bayer {
                size: 8,
                strength: 100,
            },
            Dither::Bayer {
                size: 2,
                strength: 100,
            },
        ] {
            let f = white(&quantise_pixels(&px, w, h, &pal, d));
            // A 2x2 matrix has only five levels (steps of 0.25), so it is coarser.
            let tol = if matches!(d, Dither::Bayer { size: 2, .. }) {
                0.1
            } else {
                0.05
            };
            assert!((f - 0.30).abs() < tol, "{d:?}: {f}");
        }
        // Strength 0 is a plain mapping.
        assert_eq!(
            quantise_pixels(
                &px,
                w,
                h,
                &pal,
                Dither::Bayer {
                    size: 4,
                    strength: 0
                }
            ),
            quantise_pixels(&px, w, h, &pal, Dither::None)
        );
    }

    #[test]
    fn pixels_that_are_already_in_the_palette_do_not_change_under_any_dither() {
        let pal = Palette::builtin("Grey 4").unwrap();
        let px: Vec<[u8; 4]> = (0..64).map(|i| pal.colours()[i % 4]).collect();
        for d in [
            Dither::None,
            Dither::FloydSteinberg { strength: 100 },
            Dither::Bayer {
                size: 4,
                strength: 0,
            },
        ] {
            let idx = quantise_pixels(&px, 8, 8, &pal, d);
            assert_eq!(indices_to_pixels(&idx, &pal), px, "{d:?}");
        }
    }

    #[test]
    fn ordered_dither_repeats_with_the_period_of_its_matrix() {
        let pal = Palette::builtin("Black and white").unwrap();
        let px = vec![[100u8, 100, 100, 255]; 16 * 16];
        let idx = quantise_pixels(
            &px,
            16,
            16,
            &pal,
            Dither::Bayer {
                size: 4,
                strength: 100,
            },
        );
        for y in 0..12 {
            for x in 0..12 {
                assert_eq!(idx[y * 16 + x], idx[(y + 4) * 16 + x]);
                assert_eq!(idx[y * 16 + x], idx[y * 16 + x + 4]);
            }
        }
    }

    #[test]
    fn transparent_pixels_take_the_transparent_entry_and_spread_no_error() {
        let pal = Palette::new("t", [[0, 0, 0, 0], [0, 0, 0, 255], [255, 255, 255, 255]]);
        let mut px = vec![[128u8, 128, 128, 255]; 16];
        px[5] = [200, 0, 0, 0];
        let idx = quantise_pixels(&px, 4, 4, &pal, Dither::FloydSteinberg { strength: 100 });
        assert_eq!(idx[5], 0);
        let plain = quantise_pixels(&px, 4, 4, &pal, Dither::None);
        assert_eq!(plain[5], 0);
        assert!(plain.iter().enumerate().all(|(i, &v)| i == 5 || v != 0));
    }

    #[test]
    fn quantise_image_changes_only_the_selection_and_is_undoable_by_the_recorder() {
        let mut img = TiledImage::new(8, 8);
        for y in 0..8 {
            for x in 0..8 {
                img.set_pixel(x, y, [100 + x as u8, 100, 100, 255]);
            }
        }
        let before = image_pixels(&img);
        let pal = Palette::new("p", [[0, 0, 0, 255], [255, 255, 255, 255]]);
        let mut sel = TiledMask::new(8, 8);
        for y in 0..8 {
            for x in 0..4 {
                sel.set(x, y, 255);
            }
        }
        let mut rec = StrokeRecorder::new(nvp_core::LayerId(1));
        let n = quantise_image(&mut img, &mut rec, &pal, Dither::None, Some(&sel));
        assert_eq!(n, 32);
        let after = image_pixels(&img);
        for y in 0..8usize {
            for x in 0..8usize {
                if x < 4 {
                    assert!(pal.colours().contains(&after[y * 8 + x]));
                } else {
                    assert_eq!(after[y * 8 + x], before[y * 8 + x]);
                }
            }
        }
        assert!(rec.finish(&img).is_some(), "something to undo");
    }

    #[test]
    fn count_colours_stops_at_the_limit() {
        let px = ramp(20, 20);
        assert!(count_colours(&px, 10) > 10);
        assert_eq!(count_colours(&[[1, 2, 3, 255]; 5], 10), 1);
    }
}
