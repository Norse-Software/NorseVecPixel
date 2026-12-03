//! Blending placed glyphs into a premultiplied RGBA buffer of sRGB bytes, through a colour's blend tables
//! ([`crate::gamma::Luts`]): one table load per pixel. LCD glyphs over pixels that are not opaque fall back to
//! greyscale from the mean coverage (a compositor would blend the fringes again).

// Source: the original engine's `src/text.rs` (`FontSystem::blit`, `div255`). Added: the buffer and clip are checked
// against each other instead of trusted (bad ones are an error, never a panic); the pixel arithmetic is unchanged.

use crate::atlas::{GlyphCache, GlyphKind, PlacedGlyph, ATLAS_W};
use crate::error::{Error, Result};
use crate::gamma::Luts;

/// `(v + 127) / 255` without a divide; exact for every `v` up to 255 · 255 + 255 (checked for all of them).
#[inline(always)]
pub fn div255(v: u32) -> u32 {
    ((v + 128) * 257) >> 16
}

/// A target: premultiplied RGBA bytes, `stride` bytes per row.
pub struct Target<'a> {
    pub data: &'a mut [u8],
    pub stride: usize,
}

impl Target<'_> {
    /// The rows and columns the buffer holds, or an error when the stride is shorter than a pixel.
    fn size(&self) -> Result<(i32, i32)> {
        if self.stride < 4 {
            return Err(Error::BadBuffer { len: self.data.len(), stride: self.stride, width: 0, height: 0 });
        }
        let w = (self.stride / 4).min(i32::MAX as usize) as i32;
        let h = (self.data.len() / self.stride).min(i32::MAX as usize) as i32;
        Ok((w, h))
    }
}

/// Blends `placed` (from one text run, bitmaps in `cache`) in colour `rgba` (straight) with tables `luts` into `t`,
/// clipped to `clip` (x0, y0, x1, y1; clamped to the buffer). `opaque_lcd_only`: LCD glyphs over pixels that are not
/// opaque become greyscale (the normal case; `false` draws fringes everywhere).
pub fn blit(
    t: &mut Target<'_>,
    clip: (i32, i32, i32, i32),
    placed: &[PlacedGlyph],
    cache: &GlyphCache,
    luts: &Luts,
    rgba: [u8; 4],
    opaque_lcd_only: bool,
) -> Result<()> {
    let (bw, bh) = t.size()?;
    let (cx0, cy0) = (clip.0.max(0), clip.1.max(0));
    let (cx1, cy1) = (clip.2.min(bw), clip.3.min(bh));
    let stride = t.stride;
    let data = &mut *t.data;
    let gray = &luts.gray;
    for pg in placed {
        let (gx, gy) = (pg.x, pg.y);
        let (x0, y0) = (gx.max(cx0), gy.max(cy0));
        let (x1, y1) = (gx.saturating_add(pg.w as i32).min(cx1), gy.saturating_add(pg.h as i32).min(cy1));
        if x0 >= x1 || y0 >= y1 {
            continue;
        }
        let n = (x1 - x0) as usize;
        for y in y0..y1 {
            let drow = y as usize * stride + x0 as usize * 4;
            let (sy, sx) = ((y - gy) as usize, (x0 - gx) as usize);
            let Some(dst) = data.get_mut(drow..drow + n * 4) else { continue };
            match pg.kind {
                GlyphKind::Empty => {}
                GlyphKind::Mask => {
                    let arow = (pg.ay as usize + sy) * ATLAS_W + pg.ax as usize + sx;
                    let Some(cov) = cache.mask.data.get(arow..arow + n) else { continue };
                    let (r, g, b) = (rgba[0] as u32, rgba[1] as u32, rgba[2] as u32);
                    for (c, d) in cov.iter().zip(dst.as_chunks_mut::<4>().0) {
                        let a = gray[*c as usize] as u32;
                        if a == 0 {
                            continue;
                        }
                        let inv = 255 - a;
                        d[0] = div255(r * a + d[0] as u32 * inv) as u8;
                        d[1] = div255(g * a + d[1] as u32 * inv) as u8;
                        d[2] = div255(b * a + d[2] as u32 * inv) as u8;
                        d[3] = (a + div255(d[3] as u32 * inv)) as u8;
                    }
                }
                GlyphKind::Lcd => {
                    let Some(lcd) = luts.lcd.as_deref() else { continue };
                    let arow = ((pg.ay as usize + sy) * ATLAS_W + pg.ax as usize + sx) * 3;
                    let Some(cov) = cache.lcd.data.get(arow..arow + n * 3) else { continue };
                    for (cv, d) in cov.as_chunks::<3>().0.iter().zip(dst.as_chunks_mut::<4>().0) {
                        if *cv == [0, 0, 0] {
                            continue;
                        }
                        if d[3] != 255 && opaque_lcd_only {
                            // No colour fringes over a background that is not opaque (it is blended again later):
                            // greyscale from the mean coverage.
                            let c = (cv[0] as u32 + cv[1] as u32 + cv[2] as u32 + 1) / 3;
                            let a = gray[c as usize] as u32;
                            let inv = 255 - a;
                            for ch in 0..3 {
                                d[ch] = ((rgba[ch] as u32 * a + d[ch] as u32 * inv + 127) / 255) as u8;
                            }
                            d[3] = (a + (d[3] as u32 * inv + 127) / 255) as u8;
                            continue;
                        }
                        let mut amax = 0u32;
                        for ch in 0..3 {
                            let a = lcd[ch][cv[ch] as usize] as u32;
                            amax = amax.max(a);
                            d[ch] = ((rgba[ch] as u32 * a + d[ch] as u32 * (255 - a) + 127) / 255) as u8;
                        }
                        d[3] = (amax + (d[3] as u32 * (255 - amax) + 127) / 255) as u8;
                    }
                }
                GlyphKind::Color(ci) => {
                    let Some(src) = cache.colors.get(ci as usize) else { continue };
                    let srow = (sy * pg.w as usize + sx) * 4;
                    let Some(src) = src.get(srow..srow + n * 4) else { continue };
                    // Premultiplied source, faded with the text's alpha.
                    let k = rgba[3] as u32;
                    for (p, d) in src.as_chunks::<4>().0.iter().zip(dst.as_chunks_mut::<4>().0) {
                        let sa = (p[3] as u32 * k + 127) / 255;
                        if sa == 0 {
                            continue;
                        }
                        let inv = 255 - sa;
                        for ch in 0..3 {
                            d[ch] = ((p[ch] as u32 * k + 127) / 255 + (d[ch] as u32 * inv + 127) / 255).min(255) as u8;
                        }
                        d[3] = (sa + (d[3] as u32 * inv + 127) / 255).min(255) as u8;
                    }
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn div255_is_exact() {
        for v in 0..=(255 * 255 + 255) {
            assert_eq!(div255(v), (v + 127) / 255, "{v}");
        }
    }

    #[test]
    fn bad_buffers_and_clips_never_panic() {
        let cache = GlyphCache::new();
        let luts = Luts { gray: [255; 256], lcd: None };
        let placed = [PlacedGlyph { x: -5, y: -5, w: 60000, h: 60000, ax: 1000, ay: 60000, kind: GlyphKind::Mask }];
        let mut data = vec![0u8; 10];
        assert!(blit(&mut Target { data: &mut data, stride: 0 }, (0, 0, 10, 10), &placed, &cache, &luts, [255; 4], true).is_err());
        assert!(blit(&mut Target { data: &mut data, stride: 3 }, (0, 0, 10, 10), &placed, &cache, &luts, [255; 4], true).is_err());
        for clip in [(0, 0, i32::MAX, i32::MAX), (i32::MIN, i32::MIN, 0, 0), (5, 5, 1, 1)] {
            assert!(blit(&mut Target { data: &mut data, stride: 8 }, clip, &placed, &cache, &luts, [255; 4], true).is_ok());
        }
    }
}
