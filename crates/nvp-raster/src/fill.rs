//! Filling and clearing areas given by a mask.

use nvp_core::{StrokeRecorder, TILE_SIZE, TiledImage, TiledMask};

/// Fills the masked area with `color` (or, with `erase`, removes paint there). Mask values
/// scale the effect, `opacity` scales it further. Records the touched tiles for undo.
pub fn fill_mask(
    image: &mut TiledImage,
    rec: &mut StrokeRecorder,
    mask: &TiledMask,
    color: [u8; 3],
    opacity: f32,
    erase: bool,
) {
    let (width, height) = (image.width(), image.height());
    let keys: Vec<_> = mask.tiles().map(|(k, _)| k).collect();
    for key in keys {
        let Some(m) = mask.tile(key) else { continue };
        if m.iter().all(|&v| v == 0) {
            continue;
        }
        rec.touch(image, key);
        let (deep, float) = (image.is_deep(), image.is_float());
        let tile = image.tile_mut(key);
        let (deep, float) = (deep || tile.is_deep(), float || tile.is_float());
        let (data, mut lo, mut fl) = if float {
            let (d, f) = tile.float_planes_mut();
            (d, None, Some(f))
        } else if deep {
            let (hi, lo) = tile.planes_mut();
            (hi, Some(lo), None)
        } else {
            (tile.data_mut(), None, None)
        };
        for ly in 0..TILE_SIZE {
            for lx in 0..TILE_SIZE {
                let (x, y) = (key.0 * TILE_SIZE + lx, key.1 * TILE_SIZE + ly);
                if x >= width || y >= height {
                    continue;
                }
                let i = (ly * TILE_SIZE + lx) as usize;
                let a_s = f32::from(m[i]) / 255.0 * opacity;
                if a_s <= 0.0 {
                    continue;
                }
                if let Some(fl) = fl.as_deref_mut() {
                    // Float pixel: linear light, true values.
                    let q = &mut fl[i * 4..i * 4 + 4];
                    let out = if erase {
                        [q[0], q[1], q[2], q[3] * (1.0 - a_s)]
                    } else {
                        let ab = q[3];
                        let ar = a_s + ab * (1.0 - a_s);
                        let c = |k: usize| {
                            (nvp_core::decode8(color[k]) * a_s + q[k] * ab * (1.0 - a_s)) / ar
                        };
                        [c(0), c(1), c(2), ar]
                    };
                    q.copy_from_slice(&out);
                    data[i * 4..i * 4 + 4].copy_from_slice(&nvp_core::preview_of(out));
                    continue;
                }
                if let Some(lo) = lo.as_deref_mut() {
                    // 16-bit pixel: the sums are done on 16-bit values.
                    let v = |c: usize| {
                        f32::from(u16::from(data[i * 4 + c]) << 8 | u16::from(lo[i * 4 + c]))
                    };
                    let mut out = [0f32; 4];
                    if erase {
                        out = [v(0), v(1), v(2), v(3) * (1.0 - a_s)];
                    } else {
                        let ab = v(3) / 65535.0;
                        let ar = a_s + ab * (1.0 - a_s);
                        for c in 0..3 {
                            out[c] =
                                (f32::from(color[c]) * 257.0 * a_s + v(c) * ab * (1.0 - a_s)) / ar;
                        }
                        out[3] = ar * 65535.0;
                    }
                    for c in 0..4 {
                        let x = out[c].round().clamp(0.0, 65535.0) as u16;
                        data[i * 4 + c] = (x >> 8) as u8;
                        lo[i * 4 + c] = x as u8;
                    }
                    continue;
                }
                let px = &mut data[i * 4..i * 4 + 4];
                if erase {
                    px[3] = (f32::from(px[3]) * (1.0 - a_s)).round().clamp(0.0, 255.0) as u8;
                } else {
                    let ab = f32::from(px[3]) / 255.0;
                    let ar = a_s + ab * (1.0 - a_s);
                    for c in 0..3 {
                        let v =
                            (f32::from(color[c]) * a_s + f32::from(px[c]) * ab * (1.0 - a_s)) / ar;
                        px[c] = v.round().clamp(0.0, 255.0) as u8;
                    }
                    px[3] = (ar * 255.0).round().clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_core::LayerId;

    #[test]
    fn fills_only_the_mask_and_can_be_undone() {
        let mut doc = nvp_core::Document::new(300, 300, 72.0);
        let id = doc
            .add_layer(None, "p", nvp_core::LayerKind::Pixel)
            .expect("layer");
        let mask = TiledMask::rect(300, 300, 100, 100, 200, 200);
        let mut rec = StrokeRecorder::new(id);
        {
            let img = doc.pixels_mut(id).expect("pixels");
            fill_mask(img, &mut rec, &mask, [10, 20, 30], 1.0, false);
        }
        let img = doc.pixels(id).expect("pixels");
        assert_eq!(img.pixel(150, 150), [10, 20, 30, 255]);
        assert_eq!(img.pixel(99, 150), [0; 4]);
        assert_eq!(img.pixel(200, 150), [0; 4]);

        let cmd = rec.finish(img).expect("something was painted");
        let mut history = nvp_core::History::new();
        history.record(Box::new(cmd));
        history.undo(&mut doc).expect("undo");
        assert_eq!(doc.pixels(id).expect("pixels").pixel(150, 150), [0; 4]);
    }

    #[test]
    fn erase_clears_alpha_and_partial_masks_scale_the_effect() {
        let mut img = TiledImage::new(10, 10);
        img.fill_rect(0, 0, 10, 10, [50, 60, 70, 200]);
        let mut mask = TiledMask::new(10, 10);
        mask.set(1, 1, 255);
        mask.set(2, 1, 128);
        let mut rec = StrokeRecorder::new(LayerId(0));
        fill_mask(&mut img, &mut rec, &mask, [0; 3], 1.0, true);
        assert_eq!(img.pixel(1, 1)[3], 0);
        let half = img.pixel(2, 1)[3];
        assert!((half as i32 - 100).abs() <= 1, "half erased: {half}");
        assert_eq!(img.pixel(3, 1)[3], 200, "unmasked pixels keep their alpha");
        assert_eq!(&img.pixel(1, 1)[..3], &[50, 60, 70], "erase keeps colour");
    }
}
