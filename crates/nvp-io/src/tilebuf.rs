//! Shared pieces of the importers that build layers out of small tiles (KRA, XCF): a picture
//! buffer for the part of a layer that lies on the canvas, and a mask writer.

use nvp_core::{Document, LayerId, LayerMask, TILE_SIZE};

/// One decoded tile: straight-alpha RGBA, sRGB-encoded, `w * h * 4` values.
pub(crate) enum Tile {
    U8(Vec<u8>),
    U16(Vec<u16>),
}

/// The pixels of one layer inside the canvas. Tiles are written with `put`; parts outside the
/// canvas are dropped. The depth is the document's: 8-bit tiles are widened exactly in a 16-bit
/// document and 16-bit tiles are rounded in an 8-bit one.
pub(crate) struct LayerBuf {
    x0: i64,
    y0: i64,
    w: usize,
    h: usize,
    d8: Vec<u8>,
    d16: Vec<u16>,
    deep: bool,
    /// Set when a tile had visible pixels outside the canvas (they were dropped).
    pub cut: bool,
}

impl LayerBuf {
    /// A buffer for the layer rectangle `(x0, y0, x1, y1)` (canvas coordinates, may reach beyond
    /// the canvas) cut to the canvas. `None` when nothing of it is on the canvas.
    pub fn new(canvas: (u32, u32), rect: (i64, i64, i64, i64), deep: bool) -> Option<Self> {
        let (cw, ch) = (i64::from(canvas.0), i64::from(canvas.1));
        let x0 = rect.0.max(0);
        let y0 = rect.1.max(0);
        let x1 = rect.2.min(cw);
        let y1 = rect.3.min(ch);
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let (w, h) = ((x1 - x0) as usize, (y1 - y0) as usize);
        let n = w.checked_mul(h)?.checked_mul(4)?;
        let (d8, d16) = if deep {
            (Vec::new(), vec![0u16; n])
        } else {
            (vec![0u8; n], Vec::new())
        };
        Some(Self {
            x0,
            y0,
            w,
            h,
            d8,
            d16,
            deep,
            cut: false,
        })
    }

    /// Whether a tile at `(left, top)` of size `tw` x `th` touches the buffer.
    pub fn wants(&self, left: i64, top: i64, tw: i64, th: i64) -> bool {
        left < self.x0 + self.w as i64
            && top < self.y0 + self.h as i64
            && left + tw > self.x0
            && top + th > self.y0
    }

    /// Fills the whole buffer with one pixel.
    pub fn fill(&mut self, px: &Tile) {
        match (px, self.deep) {
            (Tile::U8(p), false) if p.len() >= 4 => {
                for c in self.d8.as_chunks_mut::<4>().0.iter_mut() {
                    c.copy_from_slice(&p[..4]);
                }
            }
            (Tile::U16(p), true) if p.len() >= 4 => {
                for c in self.d16.as_chunks_mut::<4>().0.iter_mut() {
                    c.copy_from_slice(&p[..4]);
                }
            }
            (Tile::U8(p), true) if p.len() >= 4 => {
                let v = [p[0], p[1], p[2], p[3]].map(|b| u16::from(b) * 257);
                for c in self.d16.as_chunks_mut::<4>().0.iter_mut() {
                    c.copy_from_slice(&v);
                }
            }
            (Tile::U16(p), false) if p.len() >= 4 => {
                let v = [p[0], p[1], p[2], p[3]].map(to8);
                for c in self.d8.as_chunks_mut::<4>().0.iter_mut() {
                    c.copy_from_slice(&v);
                }
            }
            _ => {}
        }
    }

    /// Writes a tile whose top-left corner is at canvas position `(left, top)`.
    pub fn put(&mut self, left: i64, top: i64, tw: usize, th: usize, tile: &Tile) {
        let len = match tile {
            Tile::U8(v) => v.len(),
            Tile::U16(v) => v.len(),
        };
        if len < tw * th * 4 {
            return;
        }
        let ya = top.max(self.y0);
        let yb = (top + th as i64).min(self.y0 + self.h as i64);
        let xa = left.max(self.x0);
        let xb = (left + tw as i64).min(self.x0 + self.w as i64);
        if xb <= xa || yb <= ya {
            return;
        }
        if !self.cut && (xa != left || ya != top || xb != left + tw as i64 || yb != top + th as i64)
        {
            let alpha = |x: i64, y: i64| -> bool {
                let i = (((y - top) as usize) * tw + (x - left) as usize) * 4 + 3;
                match tile {
                    Tile::U8(v) => v[i] != 0,
                    Tile::U16(v) => v[i] != 0,
                }
            };
            'scan: for y in top..top + th as i64 {
                for x in left..left + tw as i64 {
                    if (x < xa || x >= xb || y < ya || y >= yb) && alpha(x, y) {
                        self.cut = true;
                        break 'scan;
                    }
                }
            }
        }
        let n = (xb - xa) as usize * 4;
        for y in ya..yb {
            let src = (((y - top) as usize) * tw + (xa - left) as usize) * 4;
            let dst = (((y - self.y0) as usize) * self.w + (xa - self.x0) as usize) * 4;
            match (tile, self.deep) {
                (Tile::U8(v), false) => self.d8[dst..dst + n].copy_from_slice(&v[src..src + n]),
                (Tile::U16(v), true) => self.d16[dst..dst + n].copy_from_slice(&v[src..src + n]),
                (Tile::U8(v), true) => {
                    for i in 0..n {
                        self.d16[dst + i] = u16::from(v[src + i]) * 257;
                    }
                }
                (Tile::U16(v), false) => {
                    for i in 0..n {
                        self.d8[dst + i] = to8(v[src + i]);
                    }
                }
            }
        }
    }

    /// Runs `f` over the pixels as 8-bit (8-bit documents) or 16-bit (16-bit documents) values.
    pub fn convert(
        &mut self,
        f8: impl FnOnce(&mut [u8]) -> bool,
        f16: impl FnOnce(&mut [u16]) -> bool,
    ) -> bool {
        if self.deep {
            f16(&mut self.d16)
        } else {
            f8(&mut self.d8)
        }
    }

    /// Writes the buffer into the layer's pixels.
    pub fn finish(self, doc: &mut Document, id: LayerId) {
        let Some(img) = doc.pixels_mut(id) else {
            return;
        };
        let (x, y, w, h) = (self.x0 as u32, self.y0 as u32, self.w as u32, self.h as u32);
        if self.deep {
            img.blit_rgba16(x, y, w, h, &self.d16);
        } else {
            img.blit_rgba8(x, y, w, h, &self.d8);
        }
    }
}

/// 16 bits to 8 with rounding.
pub(crate) fn to8(v: u16) -> u8 {
    ((u32::from(v) + 128) / 257) as u8
}

/// Writes a block of mask values (`tw` x `th`, 255 = visible) whose top-left corner is at canvas
/// position `(left, top)`. Parts outside the canvas are dropped.
pub(crate) fn put_mask(
    mask: &mut LayerMask,
    canvas: (u32, u32),
    left: i64,
    top: i64,
    tw: usize,
    th: usize,
    vals: &[u8],
) {
    if vals.len() < tw * th {
        return;
    }
    let t = i64::from(TILE_SIZE);
    let xa = left.max(0);
    let ya = top.max(0);
    let xb = (left + tw as i64).min(i64::from(canvas.0));
    let yb = (top + th as i64).min(i64::from(canvas.1));
    if xb <= xa || yb <= ya {
        return;
    }
    for ty in (ya / t)..=((yb - 1) / t) {
        for tx in (xa / t)..=((xb - 1) / t) {
            let tile = mask.tile_for_edit((tx as u32, ty as u32));
            for cy in (ty * t).max(ya)..((ty + 1) * t).min(yb) {
                for cx in (tx * t).max(xa)..((tx + 1) * t).min(xb) {
                    let v = vals[((cy - top) as usize) * tw + (cx - left) as usize];
                    tile[((cy % t) * t + cx % t) as usize] = v;
                }
            }
        }
    }
}

/// The sRGB encoding of a linear-light value 0..1.
pub(crate) fn srgb_encode(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}
