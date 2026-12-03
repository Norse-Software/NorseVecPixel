//! Round brush. Dabs are blended source-over directly on the sRGB-encoded 8-bit data,
//! which is how most painting programs behave.

use crate::brushfx::{BrushTexture, DualBrush};
use crate::mixer::Mixer;
use crate::stabilise::Stabiliser;
use nvp_core::{LayerMask, MaskRecorder, StrokeRecorder, TILE_SIZE, TiledImage, TiledMask};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Brush {
    /// Radius in image pixels.
    pub radius: f32,
    /// 0.0 = fully soft edge, 1.0 = hard edge.
    pub hardness: f32,
    /// Opacity of each dab, 0..=1.
    pub opacity: f32,
    /// sRGB colour.
    pub color: [u8; 3],
    /// Remove paint (reduce alpha) instead of adding it.
    pub erase: bool,
    /// Height of the dab relative to its width, 0.05..=1 (1 = round).
    pub roundness: f32,
    /// Rotation of the dab in degrees (clockwise).
    pub angle: f32,
    /// How much of its opacity each dab applies, 0.01..=1; low values build up gradually.
    pub flow: f32,
}

impl Default for Brush {
    fn default() -> Self {
        Self {
            radius: 24.0,
            hardness: 0.8,
            opacity: 1.0,
            color: [0, 0, 0],
            erase: false,
            roundness: 1.0,
            angle: 0.0,
            flow: 1.0,
        }
    }
}

/// A greyscale picture used as the shape of a brush dab: 255 = full paint, 0 = none. Square,
/// stretched over the dab's bounding box.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tip {
    side: u32,
    data: Vec<u8>,
}

/// Biggest tip picture side accepted.
pub const MAX_TIP_SIDE: u32 = 512;

impl Tip {
    /// `data` is `side * side` values, row by row. `None` if the size is wrong or too big.
    pub fn new(side: u32, data: Vec<u8>) -> Option<Self> {
        ((2..=MAX_TIP_SIDE).contains(&side) && data.len() == (side * side) as usize)
            .then_some(Self { side, data })
    }

    pub fn side(&self) -> u32 {
        self.side
    }

    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// Bilinear value (0..=1) at `(u, v)` in -1..=1 across the tip; 0 outside.
    fn sample(&self, u: f32, v: f32) -> f32 {
        if !(-1.0..=1.0).contains(&u) || !(-1.0..=1.0).contains(&v) {
            return 0.0;
        }
        let max = (self.side - 1) as f32;
        let (fx, fy) = ((u + 1.0) * 0.5 * max, (v + 1.0) * 0.5 * max);
        let (x0, y0) = (fx.floor(), fy.floor());
        let (tx, ty) = (fx - x0, fy - y0);
        let at = |x: f32, y: f32| {
            let (x, y) = ((x as u32).min(self.side - 1), (y as u32).min(self.side - 1));
            f32::from(self.data[(y * self.side + x) as usize]) / 255.0
        };
        let top = at(x0, y0) * (1.0 - tx) + at(x0 + 1.0, y0) * tx;
        let bottom = at(x0, y0 + 1.0) * (1.0 - tx) + at(x0 + 1.0, y0 + 1.0) * tx;
        top * (1.0 - ty) + bottom * ty
    }
}

/// How a stroke is laid out, as opposed to what each dab looks like.
#[derive(Clone, Debug, PartialEq)]
pub struct BrushStyle {
    /// Distance between dabs as a fraction of the dab's diameter, 0.01..=3.
    pub spacing: f32,
    /// Random shrinking of each dab, 0..=1.
    pub size_jitter: f32,
    /// Random weakening of each dab, 0..=1.
    pub flow_jitter: f32,
    /// Random sideways shift of each dab in diameters, 0..=2.
    pub scatter: f32,
    /// The dab shape; `None` is the soft/hard round dab.
    pub tip: Option<std::sync::Arc<Tip>>,
    /// Smoothing of the path the brush follows.
    pub stabiliser: Stabiliser,
    /// Wet edges strength 0..=1 (0 = off): the stroke's middle thins, its rim darkens.
    pub wet_edges: f32,
    /// A paper texture modulating the paint.
    pub texture: Option<BrushTexture>,
    /// A second tip combined with the main one.
    pub dual: Option<DualBrush>,
    /// Mixer brush: picks up and mixes canvas colour (painting only).
    pub mixer: Option<Mixer>,
}

impl Default for BrushStyle {
    fn default() -> Self {
        Self {
            spacing: 0.15,
            size_jitter: 0.0,
            flow_jitter: 0.0,
            scatter: 0.0,
            tip: None,
            stabiliser: Stabiliser::default(),
            wet_edges: 0.0,
            texture: None,
            dual: None,
            mixer: None,
        }
    }
}

impl BrushStyle {
    /// Whether strokes are worked out through the stroke buffer (wet edges, or a texture that
    /// is applied to the whole stroke).
    pub fn buffered(&self) -> bool {
        self.wet_edges > 0.0
            || self
                .texture
                .as_ref()
                .is_some_and(|t| !t.each_dab && t.clone().sanitized().active())
    }
}

impl Brush {
    /// Coverage (0..=1) of the dab at offset (`dx`, `dy`) from its centre: the dab is rotated
    /// by `angle` and squashed by `roundness`; a `tip` picture replaces the round shape.
    pub(crate) fn coverage_at(&self, tip: Option<&Tip>, dx: f32, dy: f32) -> f32 {
        self.coverage_flip(tip, dx, dy, false)
    }

    /// Like `coverage_at`; with `flip` the dab is mirrored across its own long axis (how a
    /// mirrored symmetry copy sees a tip picture).
    pub(crate) fn coverage_flip(&self, tip: Option<&Tip>, dx: f32, dy: f32, flip: bool) -> f32 {
        let r = self.radius.max(0.5);
        let q = self.roundness.clamp(0.05, 1.0);
        let (sin, cos) = self.angle.to_radians().sin_cos();
        // Into the dab's own axes.
        let u = dx * cos + dy * sin;
        let v = -dx * sin + dy * cos;
        let v = if flip { -v } else { v };
        if let Some(tip) = tip {
            return tip.sample(u / r, v / (r * q));
        }
        // Distance in "round" units: the minor axis is q times shorter.
        let dist = u.hypot(v / q);
        // One-pixel anti-aliased rim.
        let rim = (r - dist + 0.5).clamp(0.0, 1.0);
        if rim == 0.0 {
            return 0.0;
        }
        let d = dist / r;
        let h = self.hardness.clamp(0.0, 0.999);
        let falloff = if d <= h {
            1.0
        } else {
            let t = ((1.0 - d) / (1.0 - h)).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        falloff * rim
    }
}

/// Stamps one dab centred on (cx, cy), given in image pixels. With a `mask`, painting is
/// limited to the selected area (partly selected pixels get a proportional effect).
pub fn stamp(
    image: &mut TiledImage,
    rec: &mut StrokeRecorder,
    brush: &Brush,
    mask: Option<&TiledMask>,
    cx: f32,
    cy: f32,
) {
    stamp_with(image, rec, brush, None, mask, cx, cy);
}

/// Like `stamp`, with an optional tip picture as the dab shape.
pub fn stamp_with(
    image: &mut TiledImage,
    rec: &mut StrokeRecorder,
    brush: &Brush,
    tip: Option<&Tip>,
    mask: Option<&TiledMask>,
    cx: f32,
    cy: f32,
) {
    stamp_direct(image, rec, brush, tip, false, mask, cx, cy, |c, _, _| c);
}

/// The dab's pixel box and the tiles it reaches: `None` when it misses the image.
fn dab_box(width: u32, height: u32, r: f32, cx: f32, cy: f32) -> Option<DabBox> {
    let (w, h) = (width as f32, height as f32);
    let x0 = (cx - r - 1.0).floor().max(0.0);
    let y0 = (cy - r - 1.0).floor().max(0.0);
    let x1 = (cx + r + 1.0).ceil().min(w);
    let y1 = (cy + r + 1.0).ceil().min(h);
    if !(x0 < x1 && y0 < y1) {
        return None;
    }
    let ts = TILE_SIZE as f32;
    Some(DabBox {
        x0,
        y0,
        x1,
        y1,
        tx: ((x0 / ts) as u32, ((x1 - 1.0) / ts) as u32),
        ty: ((y0 / ts) as u32, ((y1 - 1.0) / ts) as u32),
    })
}

struct DabBox {
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    tx: (u32, u32),
    ty: (u32, u32),
}

impl DabBox {
    /// Whether the dab (radius `r` at `c`) can reach tile (tx, ty).
    fn reaches(&self, tx: u32, ty: u32, r: f32, cx: f32, cy: f32) -> bool {
        let ts = TILE_SIZE as f32;
        let (rx0, ry0) = (tx as f32 * ts, ty as f32 * ts);
        let nx = cx.clamp(rx0, rx0 + ts);
        let ny = cy.clamp(ry0, ry0 + ts);
        (nx - cx).hypot(ny - cy) <= r + 0.5
    }

    /// The pixel range inside tile (tx, ty), in tile pixels.
    fn in_tile(&self, tx: u32, ty: u32) -> (u32, u32, u32, u32) {
        let ts = TILE_SIZE as f32;
        let (rx0, ry0) = (tx as f32 * ts, ty as f32 * ts);
        (
            (self.x0.max(rx0) - rx0) as u32,
            (self.x1.min(rx0 + ts) - rx0) as u32,
            (self.y0.max(ry0) - ry0) as u32,
            (self.y1.min(ry0 + ts) - ry0) as u32,
        )
    }
}

/// One dab painted straight onto the pixels (paint builds up dab over dab). `modify` changes
/// each pixel's coverage (before opacity): `modify(coverage, image x, image y)`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn stamp_direct<M: Fn(f32, f32, f32) -> f32>(
    image: &mut TiledImage,
    rec: &mut StrokeRecorder,
    brush: &Brush,
    tip: Option<&Tip>,
    flip: bool,
    mask: Option<&TiledMask>,
    cx: f32,
    cy: f32,
    modify: M,
) {
    let r = brush.radius.max(0.5);
    let Some(bx) = dab_box(image.width(), image.height(), r, cx, cy) else {
        return;
    };
    let ts = TILE_SIZE as f32;
    for ty in bx.ty.0..=bx.ty.1 {
        for tx in bx.tx.0..=bx.tx.1 {
            let (rx0, ry0) = (tx as f32 * ts, ty as f32 * ts);
            // Skip tiles the circle does not reach, so no empty tiles get created.
            if !bx.reaches(tx, ty, r, cx, cy) {
                continue;
            }
            if mask.is_some_and(|m| m.tile((tx, ty)).is_none()) {
                continue; // nothing is selected in this tile
            }
            rec.touch(image, (tx, ty));
            let (deep, float) = (image.is_deep(), image.is_float());
            let tile = image.tile_mut((tx, ty));
            // A 16-bit tile is painted on both planes, a float tile on its preview and its
            // float values, so no precision is lost per dab.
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
            let (px0, px1, py0, py1) = bx.in_tile(tx, ty);
            for py in py0..py1 {
                for px in px0..px1 {
                    let dx = rx0 + px as f32 + 0.5 - cx;
                    let dy = ry0 + py as f32 + 0.5 - cy;
                    let c = brush.coverage_flip(tip, dx, dy, flip);
                    if c <= 0.0 {
                        continue;
                    }
                    let c = modify(c * brush.flow, rx0 + px as f32, ry0 + py as f32);
                    let mut a_s = c * brush.opacity;
                    if let Some(m) = mask {
                        a_s *= f32::from(m.get(tx * TILE_SIZE + px, ty * TILE_SIZE + py)) / 255.0;
                    }
                    if a_s <= 0.0 {
                        continue;
                    }
                    let i = ((py * TILE_SIZE + px) * 4) as usize;
                    if let Some(fl) = fl.as_deref_mut() {
                        blend_float(&mut data[i..i + 4], &mut fl[i..i + 4], brush, a_s);
                    } else if let Some(lo) = lo.as_deref_mut() {
                        blend_deep(&mut data[i..i + 4], &mut lo[i..i + 4], brush, a_s);
                    } else if brush.erase {
                        let a = data[i + 3] as f32 * (1.0 - a_s);
                        data[i + 3] = a.round().clamp(0.0, 255.0) as u8;
                    } else {
                        blend_over(&mut data[i..i + 4], brush.color, a_s);
                    }
                }
            }
        }
    }
}

/// One dab of a BUFFERED stroke: the dab's coverage (after `modify`) is accumulated in
/// `buffer`, and every pixel it reaches is worked out again from the pixel as it was before the
/// stroke (kept by `rec`) and `finish(accumulated coverage, image x, image y)` times opacity
/// and selection. So the stroke's opacity is a ceiling, and wet edges / a whole-stroke texture
/// (`finish`) never compound. Depth-aware like `stamp_direct` (the same blend functions).
#[allow(clippy::too_many_arguments)]
pub(crate) fn stamp_buffered<M: Fn(f32, f32, f32) -> f32, F: Fn(f32, f32, f32) -> f32>(
    image: &mut TiledImage,
    rec: &mut StrokeRecorder,
    buffer: &mut crate::brushfx::StrokeBuffer,
    brush: &Brush,
    tip: Option<&Tip>,
    flip: bool,
    mask: Option<&TiledMask>,
    cx: f32,
    cy: f32,
    modify: M,
    finish: F,
) {
    let r = brush.radius.max(0.5);
    let Some(bx) = dab_box(image.width(), image.height(), r, cx, cy) else {
        return;
    };
    let ts = TILE_SIZE as f32;
    for ty in bx.ty.0..=bx.ty.1 {
        for tx in bx.tx.0..=bx.tx.1 {
            let (rx0, ry0) = (tx as f32 * ts, ty as f32 * ts);
            if !bx.reaches(tx, ty, r, cx, cy) {
                continue;
            }
            if mask.is_some_and(|m| m.tile((tx, ty)).is_none()) {
                continue;
            }
            rec.touch(image, (tx, ty));
            let (deep, float) = (image.is_deep(), image.is_float());
            let tile = image.tile_mut((tx, ty));
            let (deep, float) = (deep || tile.is_deep(), float || tile.is_float());
            let Some(orig) = rec.original((tx, ty)) else {
                continue; // cannot happen: touched just above
            };
            let cover = buffer.tile((tx, ty));
            let (data, mut lo, mut fl) = if float {
                let (d, f) = tile.float_planes_mut();
                (d, None, Some(f))
            } else if deep {
                let (hi, lo) = tile.planes_mut();
                (hi, Some(lo), None)
            } else {
                (tile.data_mut(), None, None)
            };
            let (px0, px1, py0, py1) = bx.in_tile(tx, ty);
            for py in py0..py1 {
                for px in px0..px1 {
                    let dx = rx0 + px as f32 + 0.5 - cx;
                    let dy = ry0 + py as f32 + 0.5 - cy;
                    let c = brush.coverage_flip(tip, dx, dy, flip);
                    if c <= 0.0 {
                        continue;
                    }
                    let (ix, iy) = (rx0 + px as f32, ry0 + py as f32);
                    let a = modify(c * brush.flow, ix, iy).clamp(0.0, 1.0);
                    if a <= 0.0 {
                        continue;
                    }
                    let k = (py * TILE_SIZE + px) as usize;
                    let s = cover[k] + a * (1.0 - cover[k]);
                    cover[k] = s;
                    let mut a_out = finish(s, ix, iy).clamp(0.0, 1.0) * brush.opacity;
                    if let Some(m) = mask {
                        a_out *= f32::from(m.get(tx * TILE_SIZE + px, ty * TILE_SIZE + py)) / 255.0;
                    }
                    let i = k * 4;
                    // Back to the pixel as it was before the stroke, then lay the stroke on it.
                    restore(
                        orig,
                        i,
                        &mut data[i..i + 4],
                        lo.as_deref_mut(),
                        fl.as_deref_mut(),
                    );
                    if a_out <= 0.0 {
                        continue;
                    }
                    if let Some(fl) = fl.as_deref_mut() {
                        blend_float(&mut data[i..i + 4], &mut fl[i..i + 4], brush, a_out);
                    } else if let Some(lo) = lo.as_deref_mut() {
                        blend_deep(&mut data[i..i + 4], &mut lo[i..i + 4], brush, a_out);
                    } else if brush.erase {
                        let al = data[i + 3] as f32 * (1.0 - a_out);
                        data[i + 3] = al.round().clamp(0.0, 255.0) as u8;
                    } else {
                        blend_over(&mut data[i..i + 4], brush.color, a_out);
                    }
                }
            }
        }
    }
}

/// Puts pixel `i` (byte offset) back to its value in `orig` (the tile before the stroke; `None`
/// = transparent), in whichever planes the current tile has.
fn restore(
    orig: Option<&nvp_core::Tile>,
    i: usize,
    data: &mut [u8],
    lo: Option<&mut [u8]>,
    fl: Option<&mut [f32]>,
) {
    let Some(t) = orig else {
        data.fill(0);
        if let Some(lo) = lo {
            lo[i..i + 4].fill(0);
        }
        if let Some(fl) = fl {
            fl[i..i + 4].fill(0.0);
        }
        return;
    };
    let hi = &t.data()[i..i + 4];
    data.copy_from_slice(hi);
    if let Some(lo) = lo {
        // A tile without a low plane is an exactly widened 8-bit tile (v * 257 = v, v).
        match t.lo() {
            Some(l) => lo[i..i + 4].copy_from_slice(&l[i..i + 4]),
            None => lo[i..i + 4].copy_from_slice(hi),
        }
    }
    if let Some(fl) = fl {
        match t.float() {
            Some(f) => fl[i..i + 4].copy_from_slice(&f[i..i + 4]),
            None => {
                for c in 0..3 {
                    fl[i + c] = nvp_core::decode8(hi[c]);
                }
                fl[i + 3] = f32::from(hi[3]) / 255.0;
            }
        }
    }
}

/// The same for a floating-point pixel: the sums are done in linear light, on the true values
/// (which may be above 1); the preview bytes follow.
fn blend_float(preview: &mut [u8], fl: &mut [f32], brush: &Brush, a_s: f32) {
    let out = if brush.erase {
        [fl[0], fl[1], fl[2], fl[3] * (1.0 - a_s)]
    } else {
        let ab = fl[3];
        let ar = a_s + ab * (1.0 - a_s);
        if ar <= 0.0 {
            return;
        }
        let colour =
            |c: usize| (nvp_core::decode8(brush.color[c]) * a_s + fl[c] * ab * (1.0 - a_s)) / ar;
        [colour(0), colour(1), colour(2), ar]
    };
    fl.copy_from_slice(&out);
    preview.copy_from_slice(&nvp_core::preview_of(out));
}

/// The same as `blend_over` (and the erase of `stamp_with`) for a 16-bit pixel whose high and
/// low bytes are in `hi` and `lo`: the sums are done on 16-bit values.
fn blend_deep(hi: &mut [u8], lo: &mut [u8], brush: &Brush, a_s: f32) {
    let old: [f32; 4] =
        std::array::from_fn(|c| f32::from(u16::from(hi[c]) << 8 | u16::from(lo[c])));
    let out: [f32; 4] = if brush.erase {
        [old[0], old[1], old[2], old[3] * (1.0 - a_s)]
    } else {
        let ab = old[3] / 65535.0;
        let ar = a_s + ab * (1.0 - a_s);
        if ar <= 0.0 {
            return;
        }
        let colour = |c: usize| {
            let src = f32::from(brush.color[c]) * 257.0;
            (src * a_s + old[c] * ab * (1.0 - a_s)) / ar
        };
        [colour(0), colour(1), colour(2), ar * 65535.0]
    };
    for c in 0..4 {
        let x = out[c].round().clamp(0.0, 65535.0) as u16;
        hi[c] = (x >> 8) as u8;
        lo[c] = x as u8;
    }
}

/// Source-over of a colour with alpha `a_s` onto one RGBA8 pixel (straight alpha).
fn blend_over(dst: &mut [u8], color: [u8; 3], a_s: f32) {
    let ab = dst[3] as f32 / 255.0;
    let ar = a_s + ab * (1.0 - a_s);
    if ar <= 0.0 {
        return;
    }
    for c in 0..3 {
        let v = (color[c] as f32 * a_s + dst[c] as f32 * ab * (1.0 - a_s)) / ar;
        dst[c] = v.round().clamp(0.0, 255.0) as u8;
    }
    dst[3] = (ar * 255.0).round().clamp(0.0, 255.0) as u8;
}

/// Stamps one dab on a layer mask, moving the mask values towards `value` (0 hides, 255
/// reveals) in proportion to the brush coverage and opacity. `selection` limits the effect.
pub fn stamp_mask(
    layer_mask: &mut LayerMask,
    rec: &mut MaskRecorder,
    brush: &Brush,
    selection: Option<&TiledMask>,
    value: u8,
    cx: f32,
    cy: f32,
) {
    stamp_mask_with(layer_mask, rec, brush, None, selection, value, cx, cy);
}

/// Like `stamp_mask`, with an optional tip picture as the dab shape.
#[allow(clippy::too_many_arguments)]
pub fn stamp_mask_with(
    layer_mask: &mut LayerMask,
    rec: &mut MaskRecorder,
    brush: &Brush,
    tip: Option<&Tip>,
    selection: Option<&TiledMask>,
    value: u8,
    cx: f32,
    cy: f32,
) {
    stamp_mask_core(
        layer_mask,
        rec,
        brush,
        tip,
        false,
        selection,
        value,
        cx,
        cy,
        |c, _, _| c,
    );
}

/// `stamp_mask_with` with a mirrored tip (`flip`) and a per-pixel coverage change (`modify`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn stamp_mask_core<M: Fn(f32, f32, f32) -> f32>(
    layer_mask: &mut LayerMask,
    rec: &mut MaskRecorder,
    brush: &Brush,
    tip: Option<&Tip>,
    flip: bool,
    selection: Option<&TiledMask>,
    value: u8,
    cx: f32,
    cy: f32,
    modify: M,
) {
    let r = brush.radius.max(0.5);
    let Some(bx) = dab_box(layer_mask.width(), layer_mask.height(), r, cx, cy) else {
        return;
    };
    let ts = TILE_SIZE as f32;
    for ty in bx.ty.0..=bx.ty.1 {
        for tx in bx.tx.0..=bx.tx.1 {
            let (rx0, ry0) = (tx as f32 * ts, ty as f32 * ts);
            if !bx.reaches(tx, ty, r, cx, cy) {
                continue;
            }
            if selection.is_some_and(|m| m.tile((tx, ty)).is_none()) {
                continue;
            }
            rec.touch(layer_mask, (tx, ty));
            let data = layer_mask.tile_for_edit((tx, ty));
            let (px0, px1, py0, py1) = bx.in_tile(tx, ty);
            for py in py0..py1 {
                for px in px0..px1 {
                    let dx = rx0 + px as f32 + 0.5 - cx;
                    let dy = ry0 + py as f32 + 0.5 - cy;
                    let c = brush.coverage_flip(tip, dx, dy, flip);
                    if c <= 0.0 {
                        continue;
                    }
                    let c = modify(c * brush.flow, rx0 + px as f32, ry0 + py as f32);
                    let mut a_s = c * brush.opacity;
                    if let Some(m) = selection {
                        a_s *= f32::from(m.get(tx * TILE_SIZE + px, ty * TILE_SIZE + py)) / 255.0;
                    }
                    if a_s <= 0.0 {
                        continue;
                    }
                    let v = &mut data[(py * TILE_SIZE + px) as usize];
                    let old = f32::from(*v);
                    *v = (old + (f32::from(value) - old) * a_s)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn painting_on_a_float_image_blends_in_linear_light_and_keeps_bright_values() {
        let mut img = TiledImage::new_float(32, 32);
        img.set_pixel_f32(16, 16, [8.0, 8.0, 8.0, 1.0]); // an HDR highlight
        let brush = Brush {
            color: [255, 255, 255],
            radius: 6.0,
            hardness: 1.0,
            opacity: 0.5,
            flow: 1.0,
            ..Brush::default()
        };
        let mut rec = StrokeRecorder::new(nvp_core::LayerId(0));
        stamp(&mut img, &mut rec, &brush, None, 16.0, 16.0);
        // Half of white (1.0) over 8.0 in linear light: 4.5.
        let p = img.pixel_f32(16, 16);
        assert!((p[0] - 4.5).abs() < 1e-4, "{p:?}");
        // On an empty spot: the colour decoded to linear, alpha 0.5.
        let q = img.pixel_f32(12, 16);
        assert!(
            (q[3] - 0.5).abs() < 1e-3 && (q[0] - 1.0).abs() < 1e-4,
            "{q:?}"
        );
        // The 8-bit view follows.
        assert_eq!(img.pixel(16, 16)[0], 255);
        // Erase takes alpha away.
        let eraser = Brush {
            erase: true,
            opacity: 1.0,
            ..brush
        };
        stamp(&mut img, &mut rec, &eraser, None, 16.0, 16.0);
        assert!(img.pixel_f32(16, 16)[3] < 1e-3);
    }

    #[test]
    fn a_dab_on_a_sixteen_bit_image_keeps_fine_steps() {
        // Paint 40 faint dabs of the same colour over each other: on 8 bits the rounding of each
        // dab stalls or jumps, on 16 bits the result is smooth and equals the exact sum.
        let brush = Brush {
            color: [200, 100, 50],
            radius: 4.0,
            hardness: 1.0,
            opacity: 0.01,
            flow: 1.0,
            ..Brush::default()
        };
        let mut deep = TiledImage::new_deep(32, 32);
        let mut shallow = TiledImage::new(32, 32);
        let mut rec = StrokeRecorder::new(nvp_core::LayerId(0));
        for _ in 0..40 {
            stamp(&mut deep, &mut rec, &brush, None, 16.0, 16.0);
            stamp(&mut shallow, &mut rec, &brush, None, 16.0, 16.0);
        }
        let a = f64::from(deep.pixel16(16, 16)[3]) / 65535.0;
        let exact = 1.0 - 0.99f64.powi(40);
        assert!((a - exact).abs() < 1e-3, "{a} vs {exact}");
        // The 8-bit result drifts further away because every dab is rounded.
        let a8 = f64::from(shallow.pixel(16, 16)[3]) / 255.0;
        assert!((a - exact).abs() < (a8 - exact).abs() + 1e-9);
        // The colour of the deep result is the brush colour widened.
        let c = deep.pixel16(16, 16);
        assert!(
            c[0].abs_diff(200 * 257) <= 2 && c[1].abs_diff(100 * 257) <= 2,
            "{c:?}"
        );
    }

    use super::*;
    use crate::stroke::StrokePath;
    use nvp_core::LayerId;

    fn red() -> Brush {
        Brush {
            radius: 10.0,
            hardness: 1.0,
            opacity: 1.0,
            color: [255, 0, 0],
            ..Brush::default()
        }
    }

    #[test]
    fn hard_dab_paints_a_disc() {
        let mut img = TiledImage::new(100, 100);
        let mut rec = StrokeRecorder::new(LayerId(0));
        stamp(&mut img, &mut rec, &red(), None, 50.0, 50.0);
        assert_eq!(img.pixel(50, 50), [255, 0, 0, 255]);
        assert_eq!(img.pixel(58, 50), [255, 0, 0, 255]);
        assert_eq!(img.pixel(65, 50), [0; 4]);
        assert_eq!(img.pixel(50, 65), [0; 4]);
    }

    #[test]
    fn dab_across_tile_borders_creates_only_needed_tiles() {
        let mut img = TiledImage::new(1024, 1024);
        let mut rec = StrokeRecorder::new(LayerId(0));
        stamp(&mut img, &mut rec, &red(), None, 256.0, 256.0);
        assert_eq!(img.tiles().count(), 4, "centre on a corner touches 4 tiles");
        stamp(&mut img, &mut rec, &red(), None, 900.0, 900.0);
        assert_eq!(img.tiles().count(), 5);
    }

    #[test]
    fn half_opacity_mixes_with_existing_paint() {
        let mut img = TiledImage::new(64, 64);
        img.fill_rect(0, 0, 64, 64, [0, 0, 255, 255]);
        let mut rec = StrokeRecorder::new(LayerId(0));
        let brush = Brush {
            opacity: 0.5,
            ..red()
        };
        stamp(&mut img, &mut rec, &brush, None, 32.0, 32.0);
        let p = img.pixel(32, 32);
        assert!((p[0] as i32 - 128).abs() <= 1 && (p[2] as i32 - 128).abs() <= 1);
        assert_eq!(p[3], 255);
    }

    #[test]
    fn eraser_reduces_alpha_and_keeps_colour() {
        let mut img = TiledImage::new(64, 64);
        img.fill_rect(0, 0, 64, 64, [10, 20, 30, 255]);
        let mut rec = StrokeRecorder::new(LayerId(0));
        let eraser = Brush {
            erase: true,
            opacity: 0.5,
            ..red()
        };
        stamp(&mut img, &mut rec, &eraser, None, 32.0, 32.0);
        let p = img.pixel(32, 32);
        assert_eq!(&p[..3], &[10, 20, 30]);
        assert!((p[3] as i32 - 128).abs() <= 1);
        assert_eq!(img.pixel(0, 0), [10, 20, 30, 255], "far pixels untouched");
    }

    #[test]
    fn selection_limits_painting_and_creates_no_tiles_elsewhere() {
        let mut img = TiledImage::new(1024, 512);
        let mut rec = StrokeRecorder::new(LayerId(0));
        // Only the left half of tile (0,0) is selected.
        let sel = TiledMask::rect(1024, 512, 0, 0, 128, 256);
        let big = Brush {
            radius: 100.0,
            ..red()
        };
        // The dab (x 100..300, y 150..350) straddles the selection edge and four tiles.
        stamp(&mut img, &mut rec, &big, Some(&sel), 200.0, 250.0);
        assert_eq!(
            img.pixel(110, 230),
            [255, 0, 0, 255],
            "inside the selection"
        );
        assert_eq!(img.pixel(130, 230), [0; 4], "outside the selection");
        assert_eq!(img.pixel(200, 300), [0; 4]);
        assert_eq!(
            img.tiles().count(),
            1,
            "unselected tiles are not even created"
        );
    }

    #[test]
    fn mask_stamp_hides_reveals_and_respects_the_selection() {
        let mut m = LayerMask::reveal_all(600, 300);
        let mut rec = MaskRecorder::new(LayerId(0));
        let brush = Brush {
            radius: 20.0,
            hardness: 1.0,
            opacity: 1.0,
            ..red()
        };
        stamp_mask(&mut m, &mut rec, &brush, None, 0, 100.0, 100.0);
        assert_eq!(m.value(100, 100), 0, "painted hidden");
        assert_eq!(m.value(300, 100), 255, "elsewhere unchanged");
        assert_eq!(m.value(100, 150), 255);

        // Revealing again with half opacity lands half way.
        let half = Brush {
            opacity: 0.5,
            ..brush
        };
        stamp_mask(&mut m, &mut rec, &half, None, 255, 100.0, 100.0);
        assert!((i32::from(m.value(100, 100)) - 128).abs() <= 1);

        // A selection that excludes the dab keeps it from doing anything, and from touching
        // (or creating) tiles.
        let mut m2 = LayerMask::reveal_all(600, 300);
        let sel = TiledMask::rect(600, 300, 400, 0, 500, 100);
        let mut rec2 = MaskRecorder::new(LayerId(0));
        stamp_mask(&mut m2, &mut rec2, &brush, Some(&sel), 0, 100.0, 100.0);
        assert_eq!(m2.value(100, 100), 255);
        assert!(m2.tiles().next().is_none());
        assert!(
            rec2.finish(&m2).is_none(),
            "nothing recorded, nothing to undo"
        );
    }

    #[test]
    fn mask_stroke_path_leaves_no_gaps() {
        let mut m = LayerMask::reveal_all(400, 100);
        let mut rec = MaskRecorder::new(LayerId(0));
        let mut path = StrokePath::new();
        let brush = Brush {
            radius: 4.0,
            ..red()
        };
        path.add_mask_point(&mut m, &mut rec, &brush, None, 0, 10.0, 50.0);
        path.add_mask_point(&mut m, &mut rec, &brush, None, 0, 300.0, 50.0);
        for x in 10..=300 {
            assert_eq!(m.value(x, 50), 0, "gap at x={x}");
        }
    }

    #[test]
    fn dabs_outside_the_image_are_harmless() {
        let mut img = TiledImage::new(50, 50);
        let mut rec = StrokeRecorder::new(LayerId(0));
        stamp(&mut img, &mut rec, &red(), None, -500.0, 20.0);
        stamp(&mut img, &mut rec, &red(), None, 5000.0, 20.0);
        assert_eq!(img.tiles().count(), 0);
    }

    #[test]
    fn stroke_path_leaves_no_gaps() {
        let mut img = TiledImage::new(400, 100);
        let mut rec = StrokeRecorder::new(LayerId(0));
        let mut path = StrokePath::new();
        let brush = Brush {
            radius: 4.0,
            ..red()
        };
        path.add_point(&mut img, &mut rec, &brush, None, 10.0, 50.0);
        path.add_point(&mut img, &mut rec, &brush, None, 300.0, 50.0);
        for x in 10..=300 {
            assert_eq!(img.pixel(x, 50)[3], 255, "gap at x={x}");
        }
    }

    #[test]
    fn roundness_and_angle_shape_the_dab() {
        let flat = Brush {
            radius: 20.0,
            roundness: 0.25,
            ..red()
        };
        let mut img = TiledImage::new(100, 100);
        let mut rec = StrokeRecorder::new(LayerId(0));
        stamp(&mut img, &mut rec, &flat, None, 50.0, 50.0);
        assert_eq!(img.pixel(65, 50), [255, 0, 0, 255], "long along x");
        assert_eq!(img.pixel(50, 62), [0; 4], "short along y");
        assert_eq!(img.pixel(50, 53), [255, 0, 0, 255]);

        let turned = Brush {
            angle: 90.0,
            ..flat
        };
        let mut img = TiledImage::new(100, 100);
        stamp(&mut img, &mut rec, &turned, None, 50.0, 50.0);
        assert_eq!(img.pixel(50, 65), [255, 0, 0, 255], "now long along y");
        assert_eq!(img.pixel(62, 50), [0; 4]);
    }

    #[test]
    fn flow_scales_each_dab_and_dabs_build_up() {
        let mut img = TiledImage::new(64, 64);
        let mut rec = StrokeRecorder::new(LayerId(0));
        let faint = Brush {
            flow: 0.25,
            ..red()
        };
        stamp(&mut img, &mut rec, &faint, None, 32.0, 32.0);
        let once = img.pixel(32, 32)[3];
        assert!((once as i32 - 64).abs() <= 1, "{once}");
        stamp(&mut img, &mut rec, &faint, None, 32.0, 32.0);
        assert!(img.pixel(32, 32)[3] > once + 30, "a second dab adds more");
    }

    #[test]
    fn a_tip_picture_is_the_dab_shape() {
        // A tip that is solid in its left half only.
        let side = 16u32;
        let data: Vec<u8> = (0..side * side)
            .map(|i| if i % side < side / 2 { 255 } else { 0 })
            .collect();
        let tip = Tip::new(side, data).unwrap();
        let b = Brush {
            radius: 20.0,
            ..red()
        };
        let mut img = TiledImage::new(100, 100);
        let mut rec = StrokeRecorder::new(LayerId(0));
        stamp_with(&mut img, &mut rec, &b, Some(&tip), None, 50.0, 50.0);
        assert!(img.pixel(40, 50)[3] > 200, "left half painted");
        assert_eq!(img.pixel(60, 50)[3], 0, "right half empty");
        assert_eq!(img.pixel(40, 80)[3], 0, "outside the tip");

        assert!(Tip::new(1, vec![0]).is_none());
        assert!(Tip::new(4, vec![0; 15]).is_none());
        assert!(
            Tip::new(
                MAX_TIP_SIDE + 1,
                vec![0; ((MAX_TIP_SIDE + 1) * (MAX_TIP_SIDE + 1)) as usize]
            )
            .is_none()
        );
    }

    #[test]
    fn spacing_changes_how_many_dabs_a_stroke_lays() {
        let dots = |spacing: f32| {
            let mut img = TiledImage::new(400, 60);
            let mut rec = StrokeRecorder::new(LayerId(0));
            let style = BrushStyle {
                spacing,
                ..BrushStyle::default()
            };
            let mut path = StrokePath::with_style(style);
            let b = Brush {
                radius: 4.0,
                hardness: 1.0,
                ..red()
            };
            path.add_point(&mut img, &mut rec, &b, None, 10.0, 30.0);
            path.add_point(&mut img, &mut rec, &b, None, 300.0, 30.0);
            // Count painted columns on the centre row, in runs.
            let row: Vec<bool> = (0..400).map(|x| img.pixel(x, 30)[3] > 0).collect();
            row.windows(2).filter(|w| !w[0] && w[1]).count()
        };
        assert_eq!(dots(0.15), 1, "tight spacing makes one continuous line");
        assert!(dots(3.0) > 10, "wide spacing leaves separate dots");
    }

    #[test]
    fn jitter_and_scatter_vary_dabs_but_replay_identically() {
        let style = BrushStyle {
            size_jitter: 0.8,
            flow_jitter: 0.5,
            scatter: 1.0,
            spacing: 0.5,
            ..BrushStyle::default()
        };
        let paint = || {
            let mut img = TiledImage::new(300, 120);
            let mut rec = StrokeRecorder::new(LayerId(0));
            let mut path = StrokePath::with_style(style.clone());
            let b = Brush {
                radius: 6.0,
                ..red()
            };
            path.add_point(&mut img, &mut rec, &b, None, 20.0, 60.0);
            path.add_point(&mut img, &mut rec, &b, None, 250.0, 60.0);
            img
        };
        let (a, b) = (paint(), paint());
        let same = (0..300).all(|x| (0..120).all(|y| a.pixel(x, y) == b.pixel(x, y)));
        assert!(same, "the same stroke gives the same picture");
        // Scatter put paint away from the centre line.
        // A radius-6 dab on the line reaches y 54..66 at most.
        assert!((0..300).any(|x| (0..54).chain(67..120).any(|y| a.pixel(x, y)[3] > 0)));
    }
}
