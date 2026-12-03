//! The glyph cache: glyphs rasterised once per (face, glyph, size, quarter-pixel position, subpixel order) into
//! shelf-packed atlases (A8 for greyscale, RGB for LCD) and a store of colour bitmaps. Drawing a string is then a
//! lookup plus a coverage blit ([`crate::blend`]). The atlases keep raw coverage: gamma and contrast are applied when
//! blending, so one atlas serves every text colour, on a CPU and on a GPU that mirrors the atlases as textures.
//!
//! Sizes are in the caller's unit, quantised to quarter units; [`GlyphCache::with_em_scale`] says how many em px one
//! unit is (1.0: sizes are em sizes in px).

// Source: the original engine's `src/text.rs` (`Atlas`, `GKey`, `glyph_gid_as`). Added: bounds on glyph and atlas
// sizes (a glyph that does not fit draws as nothing; a full cache refuses new glyphs until it is cleared).

use crate::face::{valid_px, Bitmap, Face};
use crate::render::{RenderOpts, Subpixel};
use skrifa::GlyphId;
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// The width of the glyph atlases in px (a GPU mirrors them as textures of this width).
pub const ATLAS_W: usize = 1024;

/// Glyphs taller than this are not put in an atlas (they draw as nothing; the advance is kept).
pub const MAX_ATLAS_GLYPH_H: usize = 4096;

/// The cache stops taking glyphs when its atlases and colour bitmaps hold this many bytes; [`GlyphCache::clear`]
/// starts over ([`GlyphCache::is_full`] says when).
pub const MAX_CACHE_BYTES: usize = 256 << 20;

/// Quarter-pixel pen positions when the outline is not grid-fitted horizontally (no, slight or native hinting,
/// antialiased): even spacing at small sizes.
pub const SUBPIXEL_BINS: f32 = 4.0;

/// A glyph that draws nothing (draws as a glyph that is not there).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct GlyphKey {
    pub face: u16,
    pub gid: u32,
    /// The size in quarter units.
    pub size_q: u16,
    /// Quarter-pixel horizontal position (subpixel positioning), 0..4.
    pub sub: u8,
    /// The subpixel order the glyph was rasterised with (`Subpixel as u8`; 0 = greyscale), so screens with LCD and
    /// greyscale text share one cache. Gamma and contrast are not in the key (applied when blending).
    pub lcd: u8,
}

impl GlyphKey {
    /// The key of `gid` of face `face` at `px` (caller units), quarter-pixel position `sub` and order `subpixel`.
    pub fn new(face: u16, gid: u32, px: f32, sub: u8, subpixel: Subpixel) -> GlyphKey {
        GlyphKey { face, gid, size_q: size_q(px), sub, lcd: subpixel as u8 }
    }
}

/// `px` in quarter units, 1..=65535 (0 for NaN).
pub fn size_q(px: f32) -> u16 {
    (px * 4.0).round().clamp(1.0, 65535.0) as u16
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlyphKind {
    Empty,
    /// In the A8 atlas.
    Mask,
    /// In the RGB (subpixel) atlas.
    Lcd,
    /// A colour bitmap (index into the colour store).
    Color(u32),
}

/// A cached glyph: where its bitmap is in its atlas, its size, the offset of its top-left from the pen on the
/// baseline (y down), and its advance in em px.
#[derive(Clone, Copy, Debug)]
pub struct Glyph {
    pub ax: u16,
    pub ay: u16,
    pub w: u16,
    pub h: u16,
    pub xoff: i16,
    pub yoff: i16,
    pub advance: f32,
    pub kind: GlyphKind,
}

pub const EMPTY: Glyph = Glyph { ax: 0, ay: 0, w: 0, h: 0, xoff: 0, yoff: 0, advance: 0.0, kind: GlyphKind::Empty };

/// One glyph of a text run, placed where a blit draws it (target px of its bitmap's top-left; the bitmap's place in
/// its atlas). A GPU painter draws the same quads from the mirrored atlas.
#[derive(Clone, Copy, Debug)]
pub struct PlacedGlyph {
    pub x: i32,
    pub y: i32,
    pub w: u16,
    pub h: u16,
    pub ax: u16,
    pub ay: u16,
    pub kind: GlyphKind,
}

/// A growing shelf-packed atlas, `bpp` bytes per pixel.
pub(crate) struct Atlas {
    pub(crate) data: Vec<u8>,
    pub(crate) h: usize,
    pub(crate) bpp: usize,
    shelf_x: usize,
    shelf_y: usize,
    shelf_h: usize,
    /// Rows written since a GPU mirror last took them (`take_dirty`).
    dirty: Option<(usize, usize)>,
}

impl Atlas {
    pub(crate) fn new(bpp: usize, h: usize) -> Atlas {
        Atlas { data: vec![0; ATLAS_W * h * bpp], h, bpp, shelf_x: 0, shelf_y: 0, shelf_h: 0, dirty: None }
    }

    /// Room for a `w` x `h` bitmap: the place it would go and the atlas height that needs (`None`: it never fits).
    fn plan(&self, w: usize, h: usize) -> Option<(usize, usize, usize)> {
        if w + 1 > ATLAS_W || h > MAX_ATLAS_GLYPH_H {
            return None;
        }
        let (mut sx, mut sy) = (self.shelf_x, self.shelf_y);
        // Shelf packing with a 1 px gutter.
        if sx + w + 1 > ATLAS_W {
            sy += self.shelf_h + 1;
            sx = 0;
        }
        let mut ah = self.h.max(1);
        while sy + h + 1 > ah {
            ah = ah.checked_mul(2)?;
        }
        Some((sx, sy, ah))
    }

    /// Bytes the atlas would hold after taking a `w` x `h` bitmap.
    fn bytes_after(&self, w: usize, h: usize) -> Option<usize> {
        self.plan(w, h).map(|(_, _, ah)| ATLAS_W * ah * self.bpp)
    }

    fn put(&mut self, w: usize, h: usize, src: &[u8]) -> Option<(usize, usize)> {
        let (ax, ay, ah) = self.plan(w, h)?;
        let row = w * self.bpp;
        if src.len() < row * h {
            return None;
        }
        if ah != self.h {
            self.h = ah;
            self.data.resize(ATLAS_W * self.h * self.bpp, 0);
        }
        if ax == 0 && ay != self.shelf_y {
            self.shelf_h = 0;
        }
        for r in 0..h {
            let dst = ((ay + r) * ATLAS_W + ax) * self.bpp;
            if let (Some(d), Some(s)) = (self.data.get_mut(dst..dst + row), src.get(r * row..r * row + row)) {
                d.copy_from_slice(s);
            }
        }
        self.shelf_x = ax + w + 1;
        self.shelf_y = ay;
        self.shelf_h = self.shelf_h.max(h);
        self.dirty = Some(match self.dirty {
            Some((a, b)) => (a.min(ay), b.max(ay + h)),
            None => (ay, ay + h),
        });
        Some((ax, ay))
    }
}

/// Counters of a [`GlyphCache`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CacheStats {
    pub glyphs: usize,
    pub bytes: usize,
    pub rasterised: u64,
    /// Glyphs left out because they did not fit (too large, or the cache was full).
    pub refused: u64,
    pub full: bool,
}

/// The glyph cache and its atlases.
pub struct GlyphCache {
    glyphs: HashMap<GlyphKey, Glyph>,
    pub(crate) mask: Atlas,
    pub(crate) lcd: Atlas,
    pub(crate) colors: Vec<Vec<u8>>,
    em_scale: f32,
    /// Glyphs rasterised since the start (not cache hits).
    pub rasterised: u64,
    refused: u64,
    full: bool,
}

impl Default for GlyphCache {
    fn default() -> Self {
        GlyphCache::new()
    }
}

impl GlyphCache {
    /// Sizes are em sizes in px.
    pub fn new() -> GlyphCache {
        GlyphCache::with_em_scale(1.0)
    }

    /// One size unit is `em_scale` em px (a finite number above 0; anything else is 1.0).
    pub fn with_em_scale(em_scale: f32) -> GlyphCache {
        GlyphCache {
            glyphs: HashMap::new(),
            mask: Atlas::new(1, 256),
            lcd: Atlas::new(3, 16),
            colors: Vec::new(),
            em_scale: if em_scale.is_finite() && em_scale > 0.0 { em_scale } else { 1.0 },
            rasterised: 0,
            refused: 0,
            full: false,
        }
    }

    pub fn em_scale(&self) -> f32 {
        self.em_scale
    }

    /// Forgets every glyph and starts the atlases over (a GPU mirror must upload them anew).
    pub fn clear(&mut self) {
        self.glyphs.clear();
        self.mask = Atlas::new(1, 256);
        self.lcd = Atlas::new(3, 16);
        self.colors.clear();
        self.full = false;
    }

    /// The cache reached [`MAX_CACHE_BYTES`] and takes no new glyphs until [`GlyphCache::clear`].
    pub fn is_full(&self) -> bool {
        self.full
    }

    pub fn get(&self, key: &GlyphKey) -> Option<Glyph> {
        self.glyphs.get(key).copied()
    }

    /// The glyph `gid` of `face` (cached under id `face_id`) at `px` caller units, quarter-pixel position `sub`
    /// (0..4), rasterised with `opts` in subpixel order `opts.subpixel`. Glyphs that cannot be made (a size out of
    /// range, too large for the atlas, the cache full) are empty.
    pub fn glyph(&mut self, face: &mut Face, face_id: u16, gid: u32, px: f32, sub: u8, opts: &RenderOpts) -> Glyph {
        let key = GlyphKey::new(face_id, gid, px, sub, opts.subpixel);
        if let Some(g) = self.glyphs.get(&key) {
            return *g;
        }
        let em = key.size_q as f32 / 4.0 * self.em_scale;
        if !valid_px(em) {
            return EMPTY;
        }
        self.rasterised += 1;
        let r = face.rasterise_em(GlyphId::new(gid), em, opts, sub as f32 / SUBPIXEL_BINS);
        let (w, h) = (r.w, r.h);
        let fits = |g: Glyph| Glyph { kind: GlyphKind::Empty, ..g };
        let place = |ax: usize, ay: usize, kind| Glyph {
            ax: ax as u16,
            ay: ay as u16,
            w: w as u16,
            h: h as u16,
            xoff: r.xoff.clamp(i16::MIN as i32, i16::MAX as i32) as i16,
            yoff: r.yoff.clamp(i16::MIN as i32, i16::MAX as i32) as i16,
            advance: 0.0,
            kind,
        };
        let g = match &r.bitmap {
            _ if w == 0 || h == 0 => Glyph { kind: GlyphKind::Empty, ..EMPTY },
            _ if w > u16::MAX as usize || h > u16::MAX as usize => return self.refuse(r.advance),
            Bitmap::Mask(m) => {
                if !self.room(self.mask.bytes_after(w, h)) {
                    return self.refuse(r.advance);
                }
                match self.mask.put(w, h, m) {
                    Some((ax, ay)) => place(ax, ay, GlyphKind::Mask),
                    None => fits(EMPTY),
                }
            }
            Bitmap::Lcd(m) => {
                if !self.room(self.lcd.bytes_after(w, h)) {
                    return self.refuse(r.advance);
                }
                match self.lcd.put(w, h, m) {
                    Some((ax, ay)) => place(ax, ay, GlyphKind::Lcd),
                    None => fits(EMPTY),
                }
            }
            Bitmap::Color(m) => {
                if !self.room(Some(self.bytes() + m.len())) {
                    return self.refuse(r.advance);
                }
                self.colors.push(m.clone());
                place(0, 0, GlyphKind::Color(self.colors.len() as u32 - 1))
            }
        };
        let g = Glyph { advance: r.advance, ..g };
        self.glyphs.insert(key, g);
        g
    }

    /// Whether the cache may grow to `after` bytes (atlas growth counts the whole new atlas).
    fn room(&mut self, after: Option<usize>) -> bool {
        let Some(after) = after else { return true };
        let other = self.bytes();
        if after > MAX_CACHE_BYTES || other > MAX_CACHE_BYTES {
            self.full = true;
            return false;
        }
        true
    }

    /// A glyph that is not kept: empty, with its advance; tried again after a clear.
    fn refuse(&mut self, advance: f32) -> Glyph {
        self.refused += 1;
        Glyph { advance, ..EMPTY }
    }

    /// Rasterises `gids` of `face` ahead of time at all `bins` quarter-pixel positions until `budget` is spent; the
    /// glyphs are the ones a draw would make under the same keys. Returns how many of `gids` were done (call again
    /// with the rest).
    pub fn prefetch(&mut self, face: &mut Face, face_id: u16, gids: &[u32], px: f32, bins: u8, opts: &RenderOpts, budget: Duration) -> usize {
        let t = Instant::now();
        for (i, &gid) in gids.iter().enumerate() {
            if self.full {
                return gids.len();
            }
            for sub in 0..bins.clamp(1, 4) {
                self.glyph(face, face_id, gid, px, sub, opts);
            }
            if t.elapsed() >= budget {
                return i + 1;
            }
        }
        gids.len()
    }

    /// Bytes held by the atlases and colour bitmaps.
    pub fn bytes(&self) -> usize {
        self.mask.data.len() + self.lcd.data.len() + self.colors.iter().map(|c| c.len()).sum::<usize>()
    }

    pub fn len(&self) -> usize {
        self.glyphs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.glyphs.is_empty()
    }

    pub fn stats(&self) -> CacheStats {
        CacheStats { glyphs: self.glyphs.len(), bytes: self.bytes(), rasterised: self.rasterised, refused: self.refused, full: self.full }
    }

    /// An atlas for a GPU mirror: its pixels, width, height (rows allocated) and bytes per pixel (A8: 1, LCD: 3). Raw
    /// coverage: gamma and contrast are applied when blending, never stored here.
    pub fn atlas_data(&self, lcd: bool) -> (&[u8], usize, usize, usize) {
        let a = if lcd { &self.lcd } else { &self.mask };
        (&a.data, ATLAS_W, a.h, a.bpp)
    }

    /// The rows (y0..y1) written into an atlas since the last call (a GPU mirror uploads them).
    pub fn take_atlas_dirty(&mut self, lcd: bool) -> Option<(usize, usize)> {
        if lcd {
            self.lcd.dirty.take()
        } else {
            self.mask.dirty.take()
        }
    }

    /// The premultiplied RGBA bitmap of colour glyph `i` (`GlyphKind::Color(i)`, `w` x `h`).
    pub fn color_bitmap(&self, i: u32) -> Option<&[u8]> {
        self.colors.get(i as usize).map(|v| &v[..])
    }

    /// The A8 coverage of a [`GlyphKind::Mask`] glyph, row by row (`w` x `h`).
    pub fn mask_rows<'a>(&'a self, g: &Glyph) -> impl Iterator<Item = &'a [u8]> + 'a {
        let (ax, ay, w) = (g.ax as usize, g.ay as usize, g.w as usize);
        let n = if g.kind == GlyphKind::Mask { g.h as usize } else { 0 };
        (0..n).filter_map(move |r| self.mask.data.get((ay + r) * ATLAS_W + ax..(ay + r) * ATLAS_W + ax + w))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shelves_pack_and_grow() {
        let mut a = Atlas::new(1, 4);
        let px = vec![7u8; 10 * 3];
        assert_eq!(a.put(10, 3, &px), Some((0, 0)));
        assert_eq!(a.put(10, 3, &px), Some((11, 0)));
        assert_eq!(a.dirty, Some((0, 3)));
        assert!(a.h >= 4);
        // A full shelf starts the next one under the tallest glyph.
        let wide = vec![1u8; 1010 * 2];
        assert_eq!(a.put(1010, 2, &wide), Some((0, 4)));
        assert!(a.h >= 7 && a.data.len() == ATLAS_W * a.h);
        // Too wide, too tall or short data: refused, nothing written.
        assert_eq!(a.put(ATLAS_W, 1, &vec![0; ATLAS_W]), None);
        assert_eq!(a.put(1, MAX_ATLAS_GLYPH_H + 1, &vec![0; MAX_ATLAS_GLYPH_H + 1]), None);
        assert_eq!(a.put(5, 5, &[0; 3]), None);
    }

    #[test]
    fn size_keys() {
        assert_eq!(size_q(13.0), 52);
        assert_eq!(size_q(13.1), 52);
        assert_eq!(size_q(1e9), 65535);
        assert_eq!(size_q(-3.0), 1);
        assert_eq!(size_q(f32::NAN), 0);
    }
}
