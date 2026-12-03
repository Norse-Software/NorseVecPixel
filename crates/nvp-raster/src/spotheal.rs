//! Spot healing: remove a small blemish with a source patch that is found automatically.
//!
//! For a dab at a point the program tries a ring of candidate source places around it (three
//! distances, eight directions each, all farther away than the brush is wide) and scores each by
//! how well the texture AROUND the dab matches the texture around the candidate (sum of squared
//! differences over two rings of sample points, outside the brush). The best candidate wins.
//! Then the patch is copied like the healing brush does it: the source keeps its texture and
//! takes over the surrounding colour and brightness of the destination, here measured on a ring
//! just outside the brush so the blemish itself does not leak into the average.

use nvp_core::{Depth, StrokeRecorder, TILE_SIZE, TiledImage, TiledMask};

use crate::brush::Brush;
use crate::clone::{quantise, read, write};

/// Angles of the sample points on each ring.
const RING_POINTS: usize = 16;
/// Candidate directions per distance.
const DIRECTIONS: usize = 8;
/// Candidate distances in brush radii.
const DISTANCES: [f32; 3] = [2.2, 3.0, 4.0];

fn in_bounds(img: &TiledImage, x: i64, y: i64) -> bool {
    x >= 0 && y >= 0 && x < i64::from(img.width()) && y < i64::from(img.height())
}

/// Sample points of the texture around a dab: two rings outside the brush.
fn ring_points(r: f32) -> Vec<(f32, f32)> {
    let mut pts = Vec::with_capacity(RING_POINTS * 2);
    for (k, scale) in [1.2f32, 1.7].into_iter().enumerate() {
        for i in 0..RING_POINTS {
            let a = (i as f32 + 0.5 * k as f32) / RING_POINTS as f32 * std::f32::consts::TAU;
            pts.push((a.cos() * r * scale, a.sin() * r * scale));
        }
    }
    pts
}

/// The offset (to add to the dab position) of the best-matching source patch, or `None` when
/// no candidate fits inside the picture.
pub fn best_offset(image: &TiledImage, cx: f32, cy: f32, radius: f32) -> Option<(i32, i32)> {
    let r = radius.max(1.0);
    let pts = ring_points(r);
    let mut best: Option<(f32, (i32, i32))> = None;
    for (di, dist) in DISTANCES.iter().enumerate() {
        for k in 0..DIRECTIONS {
            // Every other distance is turned half a step so the directions interleave.
            let a = (k as f32 + 0.5 * (di % 2) as f32) / DIRECTIONS as f32 * std::f32::consts::TAU;
            let off = (
                (a.cos() * dist * r).round() as i32,
                (a.sin() * dist * r).round() as i32,
            );
            let (scx, scy) = (cx + off.0 as f32, cy + off.1 as f32);
            // The whole source patch (brush plus the outer ring) must lie in the picture.
            let reach = (r * 1.7).ceil() as i64 + 1;
            let (ix, iy) = (scx.round() as i64, scy.round() as i64);
            if !in_bounds(image, ix - reach, iy - reach)
                || !in_bounds(image, ix + reach, iy + reach)
            {
                continue;
            }
            let mut sum = 0.0f32;
            let mut n = 0u32;
            for (px, py) in &pts {
                let (dx, dy) = ((cx + px).round() as i64, (cy + py).round() as i64);
                let (sx, sy) = ((scx + px).round() as i64, (scy + py).round() as i64);
                if !in_bounds(image, dx, dy) {
                    continue;
                }
                let d = read(image, dx as u32, dy as u32);
                let s = read(image, sx as u32, sy as u32);
                for c in 0..4 {
                    let diff = d[c] - s[c];
                    sum += diff * diff;
                }
                n += 1;
            }
            if n < (pts.len() as u32) / 2 {
                continue;
            }
            let score = sum / n as f32;
            if best.is_none_or(|(b, _)| score < b) {
                best = Some((score, off));
            }
        }
    }
    best.map(|(_, o)| o)
}

/// Alpha-weighted mean colour of the ring pixels around (`cx`, `cy`).
fn ring_mean(image: &TiledImage, cx: f32, cy: f32, r: f32) -> Option<[f32; 3]> {
    let (mut acc, mut wsum) = ([0.0f32; 3], 0.0f32);
    for (px, py) in ring_points(r) {
        let (x, y) = ((cx + px).round() as i64, (cy + py).round() as i64);
        if !in_bounds(image, x, y) {
            continue;
        }
        let p = read(image, x as u32, y as u32);
        for c in 0..3 {
            acc[c] += p[c] * p[3];
        }
        wsum += p[3];
    }
    (wsum > 1e-6).then(|| acc.map(|v| v / wsum))
}

/// Stamps one spot-healing dab centred on (`cx`, `cy`): finds the source itself and returns the
/// offset it used (`None` = nothing fitted, nothing was changed).
#[allow(clippy::too_many_arguments)]
pub fn spot_heal_dab(
    image: &mut TiledImage,
    rec: &mut StrokeRecorder,
    brush: &Brush,
    selection: Option<&TiledMask>,
    cx: f32,
    cy: f32,
) -> Option<(i32, i32)> {
    let r = brush.radius.max(0.5);
    let off = best_offset(image, cx, cy, r)?;
    let (w, h) = (i64::from(image.width()), i64::from(image.height()));
    let (ox, oy) = (i64::from(off.0), i64::from(off.1));
    // Colour correction: what the destination's surroundings are minus the source's.
    let dm = ring_mean(image, cx, cy, r);
    let sm = ring_mean(image, cx + off.0 as f32, cy + off.1 as f32, r);
    let shift = match (dm, sm) {
        (Some(d), Some(s)) => [d[0] - s[0], d[1] - s[1], d[2] - s[2]],
        _ => [0.0; 3],
    };
    let x0 = ((cx - r - 1.0).floor() as i64).max(0);
    let y0 = ((cy - r - 1.0).floor() as i64).max(0);
    let x1 = ((cx + r + 1.0).ceil() as i64).min(w);
    let y1 = ((cy + r + 1.0).ceil() as i64).min(h);
    let depth = image.depth();
    let mut writes: Vec<(u32, u32, [f32; 4])> = Vec::new();
    for y in y0..y1 {
        for x in x0..x1 {
            let (sx, sy) = (x + ox, y + oy);
            if sx < 0 || sy < 0 || sx >= w || sy >= h {
                continue;
            }
            let mut cover = brush.coverage_at(None, x as f32 + 0.5 - cx, y as f32 + 0.5 - cy)
                * brush.opacity
                * brush.flow;
            if let Some(m) = selection {
                cover *= f32::from(m.get(x as u32, y as u32)) / 255.0;
            }
            if cover <= 0.0 {
                continue;
            }
            let src = read(image, sx as u32, sy as u32);
            if src[3] <= 0.0 {
                continue;
            }
            let mut colour = [0.0f32; 3];
            for c in 0..3 {
                let v = src[c] + shift[c];
                colour[c] = if depth == Depth::F32 {
                    v.max(0.0)
                } else {
                    v.clamp(0.0, 1.0)
                };
            }
            let a_s = cover * src[3];
            let dst = read(image, x as u32, y as u32);
            let ab = dst[3];
            let ar = a_s + ab * (1.0 - a_s);
            if ar <= 0.0 {
                continue;
            }
            let mut out = [0.0f32; 4];
            for c in 0..3 {
                out[c] = (colour[c] * a_s + dst[c] * ab * (1.0 - a_s)) / ar;
            }
            out[3] = ar;
            if quantise(depth, out) != quantise(depth, dst) {
                writes.push((x as u32, y as u32, out));
            }
        }
    }
    for (x, y, px) in writes {
        rec.touch(image, (x / TILE_SIZE, y / TILE_SIZE));
        write(image, x, y, px);
    }
    Some(off)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn brush(radius: f32) -> Brush {
        Brush {
            radius,
            hardness: 1.0,
            opacity: 1.0,
            flow: 1.0,
            ..Brush::default()
        }
    }

    fn fill(img: &mut TiledImage, f: impl Fn(u32, u32) -> [u8; 4]) {
        for y in 0..img.height() {
            for x in 0..img.width() {
                img.set_pixel(x, y, f(x, y));
            }
        }
    }

    fn dot(x: u32, y: u32) -> bool {
        let (dx, dy) = (x as i32 - 40, y as i32 - 40);
        dx * dx + dy * dy <= 9
    }

    #[test]
    fn a_dark_dot_on_flat_colour_is_healed_to_the_flat_colour() {
        let mut img = TiledImage::new(80, 80);
        fill(&mut img, |x, y| {
            if dot(x, y) {
                [20, 20, 20, 255]
            } else {
                [200, 120, 60, 255]
            }
        });
        let mut rec = StrokeRecorder::new(nvp_core::LayerId(1));
        let off = spot_heal_dab(&mut img, &mut rec, &brush(8.0), None, 40.5, 40.5);
        assert!(off.is_some());
        for (x, y) in [(40, 40), (39, 41), (42, 40)] {
            let p = img.pixel(x, y);
            for (c, want) in [200u8, 120, 60].into_iter().enumerate() {
                assert!(p[c].abs_diff(want) <= 2, "{x},{y}: {p:?}");
            }
        }
        assert!(rec.finish(&img).is_some());
    }

    #[test]
    fn stripes_are_continued_along_the_stripes() {
        let stripe = |x: u32| {
            if x % 8 < 4 {
                [230, 230, 230, 255]
            } else {
                [40, 40, 40, 255]
            }
        };
        let mut clean = TiledImage::new(100, 100);
        fill(&mut clean, |x, _| stripe(x));
        let mut img = clean.clone();
        for y in 0..100 {
            for x in 0..100 {
                let (dx, dy) = (x as i32 - 50, y as i32 - 50);
                if dx * dx + dy * dy <= 9 {
                    img.set_pixel(x, y, [255, 0, 0, 255]);
                }
            }
        }
        let b = brush(8.0);
        // The reference "flat fill": the mean colour of the ring around the blemish.
        let mean = ring_mean(&img, 50.5, 50.5, 8.0).unwrap();
        let flat = [mean[0], mean[1], mean[2]].map(|v| (v * 255.0).round());
        let err = |p: [u8; 4], want: [u8; 4]| -> f32 {
            (0..3)
                .map(|c| (f32::from(p[c]) - f32::from(want[c])).abs())
                .sum()
        };
        let mut healed = img.clone();
        let mut rec = StrokeRecorder::new(nvp_core::LayerId(1));
        spot_heal_dab(&mut healed, &mut rec, &b, None, 50.5, 50.5).unwrap();
        let (mut e_heal, mut e_flat) = (0.0, 0.0);
        for y in 44..57 {
            for x in 44..57 {
                let want = clean.pixel(x, y);
                e_heal += err(healed.pixel(x, y), want);
                let f = [flat[0] as u8, flat[1] as u8, flat[2] as u8, 255];
                e_flat += err(f, want);
            }
        }
        assert!(e_heal * 4.0 < e_flat, "healed {e_heal} vs flat {e_flat}");
    }

    #[test]
    fn no_fitting_source_changes_nothing() {
        let mut img = TiledImage::new(12, 12);
        fill(&mut img, |_, _| [10, 20, 30, 255]);
        let mut rec = StrokeRecorder::new(nvp_core::LayerId(1));
        assert!(spot_heal_dab(&mut img, &mut rec, &brush(8.0), None, 6.0, 6.0).is_none());
        assert!(rec.finish(&img).is_none());
    }

    #[test]
    fn the_selection_limits_the_repair() {
        let mut img = TiledImage::new(80, 80);
        fill(&mut img, |x, y| {
            if dot(x, y) {
                [20, 20, 20, 255]
            } else {
                [200, 120, 60, 255]
            }
        });
        let none = TiledMask::new(80, 80);
        let mut rec = StrokeRecorder::new(nvp_core::LayerId(1));
        spot_heal_dab(&mut img, &mut rec, &brush(8.0), Some(&none), 40.5, 40.5);
        assert_eq!(img.pixel(40, 40), [20, 20, 20, 255]);
    }
}
