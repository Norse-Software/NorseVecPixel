//! The Patch tool's pixel work: fill a region of a layer from another place of the same layer.
//!
//! The region is described by a weight per pixel (a selection, possibly shifted) and the source
//! of a pixel is the pixel `offset` away. With `heal` on, the copy is blended in by "membrane"
//! interpolation (the idea of seamless cloning, Perez, Gangnet and Blake, "Poisson Image
//! Editing", 2003): the difference between the destination and the source is known just OUTSIDE
//! the region, and inside it a smooth surface through those boundary differences (the solution
//! of Laplace's equation, found by successive over-relaxation on a coarse grid) is added to the
//! source. The source therefore keeps all of its texture while its colour and tone meet the
//! surroundings at the edge of the region. Without `heal` the source is copied as it is.
//!
//! Like the clone stamp, work is done on the sRGB-encoded values of 8-bit and 16-bit images and
//! on true linear values of 32-bit float images, and every pixel is computed from the picture as
//! it was before the call.

#![allow(clippy::needless_range_loop)]

use nvp_core::{Depth, StrokeRecorder, TILE_SIZE, TiledImage, TiledMask};

use crate::clone::{quantise, read, write};

/// Settings of one patch.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PatchParams {
    /// The source of the pixel (x, y) is (x + offset.0, y + offset.1).
    pub offset: (i32, i32),
    /// Blend the colour and tone of the surroundings into the copy.
    pub heal: bool,
    /// 0..1: how much of the result replaces what is there.
    pub strength: f32,
}

impl Default for PatchParams {
    fn default() -> Self {
        Self {
            offset: (0, 0),
            heal: true,
            strength: 1.0,
        }
    }
}

/// At most this many grid nodes along the longest side of the region when the membrane is solved.
const MAX_NODES: i64 = 128;

/// The smooth correction surface, on a grid of nodes `step` pixels apart.
struct Membrane {
    step: i64,
    x0: i64,
    y0: i64,
    nx: usize,
    ny: usize,
    value: Vec<[f32; 3]>,
    /// 0 unusable, 1 known (outside the region), 2 solved (inside it).
    state: Vec<u8>,
}

impl Membrane {
    fn build(
        image: &TiledImage,
        bounds: (i64, i64, i64, i64),
        weight: &dyn Fn(u32, u32) -> u8,
        offset: (i64, i64),
    ) -> Option<Self> {
        let (w, h) = (i64::from(image.width()), i64::from(image.height()));
        let (bx0, by0, bx1, by1) = bounds;
        let step = ((bx1 - bx0).max(by1 - by0) / MAX_NODES + 1).max(1);
        let (x0, y0) = (bx0 - step, by0 - step);
        let nx = ((bx1 - x0) / step + 2) as usize;
        let ny = ((by1 - y0) / step + 2) as usize;
        let mut value = vec![[0.0f32; 3]; nx * ny];
        let mut state = vec![0u8; nx * ny];
        let (mut sum, mut known) = ([0.0f64; 3], 0usize);
        for j in 0..ny {
            for i in 0..nx {
                let (px, py) = (x0 + i as i64 * step, y0 + j as i64 * step);
                if px < 0 || py < 0 || px >= w || py >= h {
                    continue;
                }
                let k = j * nx + i;
                if weight(px as u32, py as u32) > 0 {
                    state[k] = 2;
                    continue;
                }
                let (sx, sy) = (px + offset.0, py + offset.1);
                if sx < 0 || sy < 0 || sx >= w || sy >= h {
                    continue;
                }
                let dst = read(image, px as u32, py as u32);
                let src = read(image, sx as u32, sy as u32);
                if dst[3] <= 0.0 || src[3] <= 0.0 {
                    continue;
                }
                for c in 0..3 {
                    value[k][c] = dst[c] - src[c];
                    sum[c] += f64::from(value[k][c]);
                }
                known += 1;
                state[k] = 1;
            }
        }
        if known == 0 {
            return None;
        }
        let mean = sum.map(|s| (s / known as f64) as f32);
        for (v, &s) in value.iter_mut().zip(&state) {
            if s == 2 {
                *v = mean;
            }
        }
        let mut m = Self {
            step,
            x0,
            y0,
            nx,
            ny,
            value,
            state,
        };
        m.relax();
        Some(m)
    }

    /// Successive over-relaxation of Laplace's equation on the solved nodes.
    fn relax(&mut self) {
        const OMEGA: f32 = 1.85;
        let iterations = (3 * self.nx.max(self.ny) + 30).min(600);
        for _ in 0..iterations {
            let mut change = 0.0f32;
            for j in 0..self.ny {
                for i in 0..self.nx {
                    let k = j * self.nx + i;
                    if self.state[k] != 2 {
                        continue;
                    }
                    let mut neighbours = [usize::MAX; 4];
                    if i > 0 {
                        neighbours[0] = k - 1;
                    }
                    if i + 1 < self.nx {
                        neighbours[1] = k + 1;
                    }
                    if j > 0 {
                        neighbours[2] = k - self.nx;
                    }
                    if j + 1 < self.ny {
                        neighbours[3] = k + self.nx;
                    }
                    let mut acc = [0.0f32; 3];
                    let mut n = 0.0f32;
                    for kk in neighbours {
                        if kk != usize::MAX && self.state[kk] != 0 {
                            for c in 0..3 {
                                acc[c] += self.value[kk][c];
                            }
                            n += 1.0;
                        }
                    }
                    if n == 0.0 {
                        continue;
                    }
                    for c in 0..3 {
                        let d = OMEGA * (acc[c] / n - self.value[k][c]);
                        self.value[k][c] += d;
                        change = change.max(d.abs());
                    }
                }
            }
            if change < 1e-5 {
                break;
            }
        }
    }

    /// The correction at pixel (x, y): bilinear between the usable nodes around it.
    fn at(&self, x: i64, y: i64) -> [f32; 3] {
        let fx = (x - self.x0) as f32 / self.step as f32;
        let fy = (y - self.y0) as f32 / self.step as f32;
        let (i0, j0) = (fx.floor() as i64, fy.floor() as i64);
        let (tx, ty) = (fx - i0 as f32, fy - j0 as f32);
        let mut acc = [0.0f32; 3];
        let mut total = 0.0f32;
        for (dj, wy) in [(0i64, 1.0 - ty), (1, ty)] {
            for (di, wx) in [(0i64, 1.0 - tx), (1, tx)] {
                let (i, j) = (i0 + di, j0 + dj);
                if i < 0 || j < 0 || i >= self.nx as i64 || j >= self.ny as i64 {
                    continue;
                }
                let k = j as usize * self.nx + i as usize;
                let wt = wx * wy;
                if self.state[k] == 0 || wt <= 0.0 {
                    continue;
                }
                for c in 0..3 {
                    acc[c] += self.value[k][c] * wt;
                }
                total += wt;
            }
        }
        if total <= 0.0 {
            [0.0; 3]
        } else {
            acc.map(|v| v / total)
        }
    }
}

/// Fills the pixels whose `weight` is above zero (inside `bounds`, `(x0, y0, x1, y1)` with the
/// end exclusive) from the places `params.offset` away. `weight` is the coverage 0..255 of the
/// region, so a soft edge blends. Pixels whose source lies outside the picture or is transparent
/// are left alone. Returns whether any pixel changed; the changed tiles are noted in `rec`.
pub fn patch_fill(
    image: &mut TiledImage,
    rec: &mut StrokeRecorder,
    bounds: (u32, u32, u32, u32),
    weight: &dyn Fn(u32, u32) -> u8,
    params: &PatchParams,
) -> bool {
    let (w, h) = (i64::from(image.width()), i64::from(image.height()));
    let x0 = i64::from(bounds.0).max(0);
    let y0 = i64::from(bounds.1).max(0);
    let x1 = i64::from(bounds.2).min(w);
    let y1 = i64::from(bounds.3).min(h);
    let strength = params.strength.clamp(0.0, 1.0);
    if x0 >= x1 || y0 >= y1 || strength <= 0.0 {
        return false;
    }
    let offset = (i64::from(params.offset.0), i64::from(params.offset.1));
    let membrane = if params.heal {
        Membrane::build(image, (x0, y0, x1, y1), weight, offset)
    } else {
        None
    };
    let depth = image.depth();
    let mut writes: Vec<(u32, u32, [f32; 4])> = Vec::new();
    for y in y0..y1 {
        for x in x0..x1 {
            let m = weight(x as u32, y as u32);
            if m == 0 {
                continue;
            }
            let (sx, sy) = (x + offset.0, y + offset.1);
            if sx < 0 || sy < 0 || sx >= w || sy >= h {
                continue;
            }
            let src = read(image, sx as u32, sy as u32);
            if src[3] <= 0.0 {
                continue;
            }
            let mut colour = [src[0], src[1], src[2]];
            if let Some(mb) = &membrane {
                let d = mb.at(x, y);
                for c in 0..3 {
                    let v = colour[c] + d[c];
                    colour[c] = if depth == Depth::F32 {
                        v.max(0.0)
                    } else {
                        v.clamp(0.0, 1.0)
                    };
                }
            }
            let cover = f32::from(m) / 255.0 * strength;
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
    let changed = !writes.is_empty();
    for (x, y, px) in writes {
        rec.touch(image, (x / TILE_SIZE, y / TILE_SIZE));
        write(image, x, y, px);
    }
    changed
}

/// Patches with a selection as the region: the pixels of `selection` moved by `shift` are filled
/// from `params.offset` away. "Source" patching (the selection is the flaw, dragged to clean
/// pixels by `d`) is `shift = (0, 0)`, `offset = d`; "Destination" patching (the selection holds
/// the clean pixels, dragged onto the flaw by `d`) is `shift = d`, `offset = -d`.
pub fn patch_selection(
    image: &mut TiledImage,
    rec: &mut StrokeRecorder,
    selection: &TiledMask,
    shift: (i32, i32),
    params: &PatchParams,
) -> bool {
    let Some((bx0, by0, bx1, by1)) = selection.bounds() else {
        return false;
    };
    let clamp = |v: i64, max: u32| v.clamp(0, i64::from(max)) as u32;
    let bounds = (
        clamp(i64::from(bx0) + i64::from(shift.0), image.width()),
        clamp(i64::from(by0) + i64::from(shift.1), image.height()),
        clamp(i64::from(bx1) + i64::from(shift.0), image.width()),
        clamp(i64::from(by1) + i64::from(shift.1), image.height()),
    );
    let (sw, sh) = (i64::from(selection.width()), i64::from(selection.height()));
    let weight = |x: u32, y: u32| {
        let (mx, my) = (
            i64::from(x) - i64::from(shift.0),
            i64::from(y) - i64::from(shift.1),
        );
        if mx < 0 || my < 0 || mx >= sw || my >= sh {
            0
        } else {
            selection.get(mx as u32, my as u32)
        }
    };
    patch_fill(image, rec, bounds, &weight, params)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_core::LayerId;

    fn rec() -> StrokeRecorder {
        StrokeRecorder::new(LayerId(1))
    }

    fn filled(w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 4]) -> TiledImage {
        let mut img = TiledImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                img.set_pixel(x, y, f(x, y));
            }
        }
        img
    }

    fn rect_mask(w: u32, h: u32, x0: u32, y0: u32, x1: u32, y1: u32) -> TiledMask {
        TiledMask::rect(w, h, x0, y0, x1, y1)
    }

    #[test]
    fn plain_copy_takes_the_source_exactly_and_only_inside_the_region() {
        let mut img = filled(100, 60, |x, _| {
            if x < 50 {
                [200, 0, 0, 255]
            } else {
                [0, 0, 200, 255]
            }
        });
        let before = img.clone();
        let sel = rect_mask(100, 60, 10, 10, 20, 20);
        let p = PatchParams {
            offset: (60, 0),
            heal: false,
            strength: 1.0,
        };
        let mut r = rec();
        assert!(patch_selection(&mut img, &mut r, &sel, (0, 0), &p));
        assert_eq!(img.pixel(15, 15), [0, 0, 200, 255]);
        assert_eq!(img.pixel(9, 15), before.pixel(9, 15));
        assert_eq!(img.pixel(20, 15), before.pixel(20, 15));
        assert!(r.finish(&img).is_some());
    }

    #[test]
    fn healing_a_flat_patch_takes_the_colour_of_the_surroundings() {
        // Left half bg A with a dark flaw, right half bg B: heal makes the flaw A-coloured.
        let a = [180u8, 120, 60, 255];
        let b = [100u8, 140, 200, 255];
        let mut img = filled(120, 60, |x, y| {
            if x < 60 {
                if (25..35).contains(&x) && (25..35).contains(&y) {
                    [10, 10, 10, 255]
                } else {
                    a
                }
            } else {
                b
            }
        });
        let sel = rect_mask(120, 60, 22, 22, 38, 38);
        let p = PatchParams {
            offset: (60, 0),
            ..PatchParams::default()
        };
        assert!(patch_selection(&mut img, &mut rec(), &sel, (0, 0), &p));
        for (x, y) in [(30, 30), (24, 24), (36, 36), (23, 30)] {
            let px = img.pixel(x, y);
            for c in 0..3 {
                assert!(
                    (i32::from(px[c]) - i32::from(a[c])).abs() <= 2,
                    "pixel {x},{y} channel {c}: {px:?} vs {a:?}"
                );
            }
        }
    }

    #[test]
    fn healing_across_a_gradient_meets_the_edge_without_a_step() {
        let mut img = filled(160, 60, |x, y| {
            let v = (x as f32 * 1.2) as u8;
            if (40..50).contains(&x) && (25..35).contains(&y) {
                [255, 255, 255, 255]
            } else {
                [v, v, v, 255]
            }
        });
        let before = img.clone();
        let sel = rect_mask(160, 60, 36, 21, 54, 39);
        // Source far to the right where the grey level is much higher.
        let p = PatchParams {
            offset: (80, 0),
            ..PatchParams::default()
        };
        assert!(patch_selection(&mut img, &mut rec(), &sel, (0, 0), &p));
        // Next to the region the result continues the surroundings.
        for y in [23, 30, 37] {
            for (inner, outer) in [(37, 35), (52, 54)] {
                let inside = i32::from(img.pixel(inner, y)[0]);
                let outside = i32::from(before.pixel(outer, y)[0]);
                assert!(
                    (inside - outside).abs() <= 6,
                    "step at row {y}: {inside} vs {outside}"
                );
            }
        }
    }

    #[test]
    fn healing_keeps_the_texture_of_the_source() {
        // Source carries a checker texture of 20 levels on a bright base; the destination is flat.
        let mut img = filled(120, 60, |x, y| {
            if x < 60 {
                [60, 60, 60, 255]
            } else {
                let t = if (x + y) % 2 == 0 { 20 } else { 0 };
                [200 + t, 200 + t, 200 + t, 255]
            }
        });
        let sel = rect_mask(120, 60, 20, 20, 40, 40);
        let p = PatchParams {
            offset: (60, 0),
            ..PatchParams::default()
        };
        assert!(patch_selection(&mut img, &mut rec(), &sel, (0, 0), &p));
        let a = i32::from(img.pixel(30, 30)[0]);
        let b = i32::from(img.pixel(31, 30)[0]);
        assert_eq!((a - b).abs(), 20, "the checker survives: {a} {b}");
        assert!(
            ((a + b) / 2 - 60).abs() <= 3,
            "the mean follows the surroundings: {a} {b}"
        );
    }

    #[test]
    fn a_soft_edge_blends_and_strength_scales() {
        let mut img = filled(80, 40, |x, _| {
            if x < 40 {
                [0, 0, 0, 255]
            } else {
                [200, 200, 200, 255]
            }
        });
        let mut sel = rect_mask(80, 40, 10, 10, 20, 20);
        sel.set(10, 15, 128);
        let p = PatchParams {
            offset: (40, 0),
            heal: false,
            strength: 1.0,
        };
        let mut half = img.clone();
        patch_selection(&mut half, &mut rec(), &sel, (0, 0), &p);
        let v = half.pixel(10, 15)[0];
        assert!((i32::from(v) - 100).abs() <= 2, "{v}");
        let p2 = PatchParams { strength: 0.5, ..p };
        patch_selection(&mut img, &mut rec(), &sel, (0, 0), &p2);
        let v = img.pixel(15, 15)[0];
        assert!((i32::from(v) - 100).abs() <= 2, "{v}");
        let none = PatchParams { strength: 0.0, ..p };
        assert!(!patch_selection(&mut img, &mut rec(), &sel, (0, 0), &none));
    }

    #[test]
    fn destination_mode_fills_the_shifted_region_from_the_selection() {
        let mut img = filled(100, 60, |x, y| {
            if (10..20).contains(&x) && (10..20).contains(&y) {
                [0, 200, 0, 255]
            } else {
                [100, 100, 100, 255]
            }
        });
        let before = img.clone();
        let sel = rect_mask(100, 60, 10, 10, 20, 20);
        let d = (50, 20);
        let p = PatchParams {
            offset: (-d.0, -d.1),
            heal: false,
            strength: 1.0,
        };
        assert!(patch_selection(&mut img, &mut rec(), &sel, d, &p));
        assert_eq!(img.pixel(60, 30), [0, 200, 0, 255]);
        assert_eq!(img.pixel(69, 39), [0, 200, 0, 255]);
        assert_eq!(img.pixel(70, 40), [100, 100, 100, 255]);
        assert_eq!(
            img.pixel(15, 15),
            before.pixel(15, 15),
            "the selection itself is untouched"
        );
    }

    #[test]
    fn a_source_outside_the_picture_changes_nothing() {
        let mut img = filled(40, 40, |_, _| [9, 9, 9, 255]);
        let sel = rect_mask(40, 40, 5, 5, 10, 10);
        let p = PatchParams {
            offset: (500, 0),
            ..PatchParams::default()
        };
        assert!(!patch_selection(&mut img, &mut rec(), &sel, (0, 0), &p));
    }

    #[test]
    fn a_big_region_uses_the_coarse_grid_and_still_matches_the_edges() {
        let mut img = filled(700, 300, |x, y| {
            if x < 350 {
                if (100..250).contains(&x) && (100..200).contains(&y) {
                    return [255, 0, 0, 255];
                }
                [50, 80, 110, 255]
            } else {
                [200, 180, 160, 255]
            }
        });
        let sel = rect_mask(700, 300, 50, 50, 300, 250);
        let p = PatchParams {
            offset: (350, 0),
            ..PatchParams::default()
        };
        assert!(patch_selection(&mut img, &mut rec(), &sel, (0, 0), &p));
        for (x, y) in [(51, 51), (175, 150), (298, 248)] {
            let px = img.pixel(x, y);
            assert!((i32::from(px[0]) - 50).abs() <= 3, "{px:?}");
            assert!((i32::from(px[2]) - 110).abs() <= 3, "{px:?}");
        }
    }

    #[test]
    fn sixteen_bit_steps_and_float_highlights_survive() {
        for depth in [Depth::U16, Depth::F32] {
            let mut img = TiledImage::new(100, 60);
            img.set_depth(depth);
            for y in 0..60 {
                for x in 0..100 {
                    match depth {
                        Depth::U16 => img.set_pixel16(x, y, [1000 + x as u16 * 3, 7, 9, 65535]),
                        _ => img.set_pixel_f32(x, y, [x as f32 * 0.1, 0.5, 2.0, 1.0]),
                    }
                }
            }
            let before = img.clone();
            let sel = rect_mask(100, 60, 10, 20, 30, 40);
            let p = PatchParams {
                offset: (40, 0),
                heal: false,
                strength: 1.0,
            };
            assert!(patch_selection(&mut img, &mut rec(), &sel, (0, 0), &p));
            match depth {
                Depth::U16 => {
                    assert_eq!(img.pixel16(20, 30), before.pixel16(60, 30));
                    assert_ne!(img.pixel16(20, 30)[0] & 0xFF, 0, "the low byte survived");
                }
                _ => {
                    assert_eq!(img.pixel_f32(20, 30), before.pixel_f32(60, 30));
                    assert!(img.pixel_f32(20, 30)[2] > 1.9);
                }
            }
        }
    }

    #[test]
    fn healing_a_float_image_keeps_working_above_white() {
        let mut f = TiledImage::new(100, 40);
        f.set_depth(Depth::F32);
        for y in 0..40 {
            for x in 0..100 {
                let v = if x < 50 { 0.2 } else { 4.0 };
                f.set_pixel_f32(x, y, [v, v, v, 1.0]);
            }
        }
        let sel = rect_mask(100, 40, 10, 10, 20, 20);
        let p = PatchParams {
            offset: (50, 0),
            ..PatchParams::default()
        };
        assert!(patch_selection(&mut f, &mut rec(), &sel, (0, 0), &p));
        assert!((f.pixel_f32(15, 15)[0] - 0.2).abs() < 0.02);
        // And a bright destination takes a dim source up above white.
        let mut g = TiledImage::new(100, 40);
        g.set_depth(Depth::F32);
        for y in 0..40 {
            for x in 0..100 {
                let v = if x < 50 { 4.0 } else { 0.2 };
                let v = if (12..18).contains(&x) && (12..18).contains(&y) {
                    9.0
                } else {
                    v
                };
                g.set_pixel_f32(x, y, [v, v, v, 1.0]);
            }
        }
        assert!(patch_selection(&mut g, &mut rec(), &sel, (0, 0), &p));
        assert!((g.pixel_f32(15, 15)[0] - 4.0).abs() < 0.05);
    }
}
