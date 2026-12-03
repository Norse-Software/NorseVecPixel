//! Clone stamp and healing brush. Both copy pixels from another place on the same layer
//! (`offset` away from the dab): the clone stamp as they are, the healing brush keeps only the
//! texture of the source and takes the surrounding colour and brightness from the destination,
//! so the patch blends in. Work is done on the sRGB-encoded values of an 8-bit or 16-bit image
//! (like the round brush) and on the true linear values of a 32-bit float image.

use nvp_core::{Depth, StrokeRecorder, TILE_SIZE, TiledImage, TiledMask};

use crate::brush::Brush;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloneMode {
    Clone,
    Heal,
}

/// A pixel as floats, colour and alpha 0..1 (encoded for 8/16 bits, linear for float images).
pub(crate) fn read(img: &TiledImage, x: u32, y: u32) -> [f32; 4] {
    match img.depth() {
        Depth::U8 => img.pixel(x, y).map(|v| f32::from(v) / 255.0),
        Depth::U16 => img.pixel16(x, y).map(|v| f32::from(v) / 65535.0),
        Depth::F32 => img.pixel_f32(x, y),
    }
}

/// What `write` would store: the value rounded to the image's precision.
pub(crate) fn quantise(depth: Depth, p: [f32; 4]) -> [f32; 4] {
    let q = |scale: f32| p.map(|v| (v.clamp(0.0, 1.0) * scale).round() / scale);
    match depth {
        Depth::U8 => q(255.0),
        Depth::U16 => q(65535.0),
        Depth::F32 => [p[0], p[1], p[2], p[3].clamp(0.0, 1.0)],
    }
}

pub(crate) fn write(img: &mut TiledImage, x: u32, y: u32, p: [f32; 4]) {
    match img.depth() {
        Depth::U8 => img.set_pixel(x, y, p.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)),
        Depth::U16 => img.set_pixel16(
            x,
            y,
            p.map(|v| (v.clamp(0.0, 1.0) * 65535.0).round() as u16),
        ),
        Depth::F32 => img.set_pixel_f32(x, y, p),
    }
}

/// Running sums of alpha-weighted colour, for box means in constant time.
struct Sums {
    x0: i64,
    y0: i64,
    w: usize,
    h: usize,
    /// (w + 1) x (h + 1) tables: red, green, blue (each times alpha) and alpha.
    t: [Vec<f64>; 4],
}

impl Sums {
    fn of(img: &TiledImage, x0: i64, y0: i64, w: usize, h: usize) -> Self {
        let stride = w + 1;
        let mut t = [(); 4].map(|()| vec![0.0f64; stride * (h + 1)]);
        for y in 0..h {
            let mut row = [0.0f64; 4];
            for x in 0..w {
                let (px, py) = (x0 + x as i64, y0 + y as i64);
                let p = if px < 0 || py < 0 {
                    [0.0; 4]
                } else {
                    read(img, px as u32, py as u32)
                };
                let a = f64::from(p[3]);
                for c in 0..3 {
                    row[c] += f64::from(p[c]) * a;
                }
                row[3] += a;
                for c in 0..4 {
                    t[c][(y + 1) * stride + x + 1] = t[c][y * stride + x + 1] + row[c];
                }
            }
        }
        Self { x0, y0, w, h, t }
    }

    /// Alpha-weighted mean colour over the square of half-size `k` around image pixel (x, y),
    /// or `None` where nothing in it is visible.
    fn mean(&self, x: i64, y: i64, k: i64) -> Option<[f32; 3]> {
        let (lx, ly) = (x - self.x0, y - self.y0);
        let cx0 = (lx - k).clamp(0, self.w as i64) as usize;
        let cx1 = (lx + k + 1).clamp(0, self.w as i64) as usize;
        let cy0 = (ly - k).clamp(0, self.h as i64) as usize;
        let cy1 = (ly + k + 1).clamp(0, self.h as i64) as usize;
        let stride = self.w + 1;
        let sum = |c: usize| {
            self.t[c][cy1 * stride + cx1]
                - self.t[c][cy0 * stride + cx1]
                - self.t[c][cy1 * stride + cx0]
                + self.t[c][cy0 * stride + cx0]
        };
        let a = sum(3);
        (a > 1e-6).then(|| [0, 1, 2].map(|c| (sum(c) / a) as f32))
    }
}

/// Stamps one clone/heal dab centred on (`cx`, `cy`); pixels are taken from `offset` away.
/// Colour is mixed in with the brush's coverage and opacity, and limited to the selection.
#[allow(clippy::too_many_arguments)]
pub fn clone_dab(
    image: &mut TiledImage,
    rec: &mut StrokeRecorder,
    brush: &Brush,
    selection: Option<&TiledMask>,
    mode: CloneMode,
    offset: (i32, i32),
    cx: f32,
    cy: f32,
) {
    let r = brush.radius.max(0.5);
    let (w, h) = (image.width() as i64, image.height() as i64);
    let x0 = ((cx - r - 1.0).floor() as i64).max(0);
    let y0 = ((cy - r - 1.0).floor() as i64).max(0);
    let x1 = ((cx + r + 1.0).ceil() as i64).min(w);
    let y1 = ((cy + r + 1.0).ceil() as i64).min(h);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let (ox, oy) = (i64::from(offset.0), i64::from(offset.1));
    // Averaging window for healing: wide enough to wash out a blemish the size of the brush.
    let k = ((r * 0.5) as i64).clamp(2, 40);
    let (src_sums, dst_sums) = if mode == CloneMode::Heal {
        let (rw, rh) = ((x1 - x0 + 2 * k) as usize, (y1 - y0 + 2 * k) as usize);
        (
            Some(Sums::of(image, x0 - k + ox, y0 - k + oy, rw, rh)),
            Some(Sums::of(image, x0 - k, y0 - k, rw, rh)),
        )
    } else {
        (None, None)
    };

    let depth = image.depth();
    let mut writes: Vec<(u32, u32, [f32; 4])> = Vec::new();
    for y in y0..y1 {
        for x in x0..x1 {
            let (sx, sy) = (x + ox, y + oy);
            if sx < 0 || sy < 0 || sx >= w || sy >= h {
                continue; // nothing to copy from out there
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
            let mut colour = [src[0], src[1], src[2]];
            if let (Some(ss), Some(ds)) = (&src_sums, &dst_sums)
                && let (Some(sm), Some(dm)) = (ss.mean(sx, sy, k), ds.mean(x, y, k))
            {
                for c in 0..3 {
                    let v = colour[c] - sm[c] + dm[c];
                    // Float images keep values above white; the others stay in range.
                    colour[c] = if depth == Depth::F32 {
                        v.max(0.0)
                    } else {
                        v.clamp(0.0, 1.0)
                    };
                }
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
    // Everything above read the picture as it was before this dab.
    for (x, y, px) in writes {
        rec.touch(image, (x / TILE_SIZE, y / TILE_SIZE));
        write(image, x, y, px);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_core::LayerId;

    fn hard(radius: f32) -> Brush {
        Brush {
            radius,
            hardness: 1.0,
            opacity: 1.0,
            ..Brush::default()
        }
    }

    #[test]
    fn clone_keeps_sixteen_bit_steps_and_float_highlights() {
        for depth in [Depth::U16, Depth::F32] {
            let mut img = TiledImage::new(100, 60);
            img.set_depth(depth);
            for y in 0..60 {
                for x in 0..100 {
                    match depth {
                        // Steps finer than one 8-bit level.
                        Depth::U16 => img.set_pixel16(x, y, [1000 + x as u16 * 3, 7, 9, 65535]),
                        _ => img.set_pixel_f32(x, y, [x as f32 * 0.1, 0.5, 2.0, 1.0]),
                    }
                }
            }
            let before = img.clone();
            let mut rec = StrokeRecorder::new(LayerId(1));
            clone_dab(
                &mut img,
                &mut rec,
                &hard(5.0),
                None,
                CloneMode::Clone,
                (40, 0),
                20.0,
                30.0,
            );
            match depth {
                Depth::U16 => {
                    assert_eq!(img.pixel16(20, 30), before.pixel16(60, 30));
                    assert_ne!(img.pixel16(20, 30)[0] & 0xFF, 0, "the low byte survived");
                }
                _ => {
                    assert_eq!(img.pixel_f32(20, 30), before.pixel_f32(60, 30));
                    assert!(img.pixel_f32(20, 30)[2] > 1.9, "above white is kept");
                }
            }
            assert_eq!(img.pixel_f32(50, 30), before.pixel_f32(50, 30));
            assert!(rec.finish(&img).is_some());
        }
    }

    #[test]
    fn healing_a_float_image_keeps_the_texture_and_the_highlights() {
        let mut img = TiledImage::new(120, 60);
        img.set_depth(Depth::F32);
        for y in 0..60 {
            for x in 0..120 {
                // The left half is dim, the right half bright (above white) with a ripple.
                let base = if x < 60 { 0.2 } else { 3.0 };
                let ripple = if (x + y) % 2 == 0 { 0.05 } else { -0.05 };
                img.set_pixel_f32(x, y, [base + ripple, base, base, 1.0]);
            }
        }
        let mut rec = StrokeRecorder::new(LayerId(1));
        // Heal a dim spot with a patch taken from the bright side.
        clone_dab(
            &mut img,
            &mut rec,
            &hard(8.0),
            None,
            CloneMode::Heal,
            (60, 0),
            30.0,
            30.0,
        );
        let centre = img.pixel_f32(30, 30);
        assert!(
            centre[0] < 0.5 && centre[1] < 0.5,
            "the patch takes the surrounding brightness: {centre:?}"
        );
    }

    #[test]
    fn clone_copies_the_source_pixels_exactly() {
        let mut img = TiledImage::new(100, 60);
        for y in 0..60 {
            for x in 0..100 {
                img.set_pixel(x, y, [(x * 2) as u8, (y * 4) as u8, 77, 255]);
            }
        }
        let before = img.clone();
        let mut rec = StrokeRecorder::new(LayerId(1));
        clone_dab(
            &mut img,
            &mut rec,
            &hard(5.0),
            None,
            CloneMode::Clone,
            (40, 0),
            20.0,
            30.0,
        );
        // Centre of the dab shows what was 40 pixels to the right.
        assert_eq!(img.pixel(20, 30), before.pixel(60, 30));
        assert_eq!(img.pixel(18, 28), before.pixel(58, 28));
        // Far outside the dab nothing changed, and the change is recorded for undo.
        assert_eq!(img.pixel(50, 30), before.pixel(50, 30));
        assert!(rec.finish(&img).is_some());
    }

    #[test]
    fn clone_respects_selection_opacity_and_image_edges() {
        let mut img = TiledImage::new(60, 40);
        img.fill_rect(0, 0, 60, 40, [10, 10, 10, 255]);
        img.fill_rect(30, 0, 30, 40, [250, 250, 250, 255]);
        let mut rec = StrokeRecorder::new(LayerId(1));
        let sel = TiledMask::rect(60, 40, 0, 0, 20, 40);
        let mut half = hard(8.0);
        half.opacity = 0.5;
        clone_dab(
            &mut img,
            &mut rec,
            &half,
            Some(&sel),
            CloneMode::Clone,
            (30, 0),
            20.0,
            20.0,
        );
        let inside = img.pixel(15, 20)[0];
        assert!((125..=135).contains(&inside), "half-way mix, got {inside}");
        assert_eq!(img.pixel(24, 20)[0], 10, "outside the selection");
        // A source that lies off the image is skipped, not a panic.
        clone_dab(
            &mut img,
            &mut rec,
            &hard(8.0),
            None,
            CloneMode::Clone,
            (500, -500),
            5.0,
            5.0,
        );
        clone_dab(
            &mut img,
            &mut rec,
            &hard(8.0),
            None,
            CloneMode::Heal,
            (-500, 500),
            5.0,
            5.0,
        );
    }

    #[test]
    fn heal_keeps_the_texture_but_takes_the_surrounding_brightness() {
        // Destination: flat mid grey. Source: a bright checkerboard.
        let mut img = TiledImage::new(200, 80);
        img.fill_rect(0, 0, 100, 80, [100, 100, 100, 255]);
        for y in 0..80 {
            for x in 100..200 {
                let v = if (x / 2 + y / 2) % 2 == 0 { 230 } else { 170 };
                img.set_pixel(x, y, [v, v, v, 255]);
            }
        }
        let mut rec = StrokeRecorder::new(LayerId(1));
        clone_dab(
            &mut img,
            &mut rec,
            &hard(24.0),
            None,
            CloneMode::Heal,
            (100, 0),
            50.0,
            40.0,
        );
        let patch: Vec<f32> = (40..60)
            .flat_map(|x| (30..50).map(move |y| (x, y)))
            .map(|(x, y)| f32::from(img.pixel(x, y)[0]))
            .collect();
        let mean = patch.iter().sum::<f32>() / patch.len() as f32;
        let spread = patch.iter().map(|v| (v - mean).abs()).sum::<f32>() / patch.len() as f32;
        assert!(
            (mean - 100.0).abs() < 8.0,
            "brightness comes from the destination: {mean}"
        );
        assert!(spread > 10.0, "texture comes from the source: {spread}");
        // A plain clone of the same place would have been bright.
        let mut plain = TiledImage::new(200, 80);
        plain.fill_rect(100, 0, 100, 80, [200, 200, 200, 255]);
        let mut rec2 = StrokeRecorder::new(LayerId(1));
        clone_dab(
            &mut plain,
            &mut rec2,
            &hard(24.0),
            None,
            CloneMode::Clone,
            (100, 0),
            50.0,
            40.0,
        );
        assert_eq!(plain.pixel(50, 40)[0], 200);
    }

    #[test]
    fn heal_on_a_seamless_surface_changes_nothing_visible() {
        let mut img = TiledImage::new(120, 60);
        img.fill_rect(0, 0, 120, 60, [90, 120, 200, 255]);
        let before = img.clone();
        let mut rec = StrokeRecorder::new(LayerId(1));
        clone_dab(
            &mut img,
            &mut rec,
            &hard(15.0),
            None,
            CloneMode::Heal,
            (60, 0),
            30.0,
            30.0,
        );
        assert_eq!(img.pixel(30, 30), before.pixel(30, 30));
        assert!(
            rec.finish(&img).is_none(),
            "no pixel changed, so no undo step"
        );
    }
}
