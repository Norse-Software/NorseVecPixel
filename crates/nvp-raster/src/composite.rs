//! CPU reference compositor. Slow and simple on purpose: it defines what the right answer is.
//! Output is linear RGB with straight alpha, one `[f32; 4]` per canvas pixel.
//!
//! Groups are isolated: their children are composited onto a transparent backdrop first,
//! and the result is then blended with the group's blend mode and opacity.
//!
//! A layer is only drawn and blended inside its bounding box (the tiles it has, through its
//! transform), so a small shape costs its own size, not the canvas. The result is bit for bit
//! the one of blending every layer over the whole canvas (`composite_reference`, kept as the
//! answer key): see `Blocks` for why skipping the rest of the canvas changes nothing.

use crate::par::{par_chunks, par_chunks_min, par_map};
use crate::space::SpaceExt;
use nvp_core::blend::blend_pixel;
use nvp_core::{
    BlendMode, BlendSpace, Document, LayerId, LayerKind, LayerMask, TiledImage, Transform,
};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

pub fn composite_document(doc: &Document) -> Vec<[f32; 4]> {
    let (w, h) = doc.canvas_size();
    // Layers with effects are drawn as groups with a filter (see `Document::for_render`).
    let shown = doc.for_render();
    let sp = doc.blend_space();
    let mut out = render_list(&shown, shown.roots(), w, h, None, sp);
    crate::space::to_linear_all(sp, &mut out);
    out
}

/// `composite_document` in the document's working space (see `crate::space`): sRGB-encoded
/// values in an sRGB-blended document. What the GPU's work textures hold.
pub fn composite_document_working(doc: &Document) -> Vec<[f32; 4]> {
    let (w, h) = doc.canvas_size();
    let shown = doc.for_render();
    render_list(&shown, shown.roots(), w, h, None, doc.blend_space())
}

/// Lets another thread follow a long composite and stop it: how many layers are drawn, how many
/// there are in all, and a flag that ends the work at the next layer.
#[derive(Debug, Default)]
pub struct Watch {
    cancel: AtomicBool,
    done: AtomicUsize,
    total: AtomicUsize,
}

impl Watch {
    pub fn new() -> Self {
        Self::default()
    }

    /// Asks the composite to stop; it does at the start of the next layer.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    /// (layers drawn, layers in all). Layers inside groups count; the total is known once the
    /// composite has started (0 before).
    pub fn progress(&self) -> (usize, usize) {
        (
            self.done.load(Ordering::Relaxed),
            self.total.load(Ordering::Relaxed),
        )
    }

    fn step(&self) {
        self.done.fetch_add(1, Ordering::Relaxed);
    }

    /// Sets the progress by hand (work that is not a layer composite: merges of pictures).
    pub fn set_progress(&self, done: usize, total: usize) {
        self.total.store(total, Ordering::Relaxed);
        self.done.store(done, Ordering::Relaxed);
    }
}

thread_local! {
    /// Tests turn the opening of plain groups off to compare with the group drawn as a picture
    /// of its own.
    static OPEN_GROUPS: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}

/// Whether plain groups are drawn straight onto what is below them (`nvp_core::passthrough`);
/// always, except in tests that compare with the other way.
pub(crate) fn opens_groups() -> bool {
    OPEN_GROUPS.with(std::cell::Cell::get)
}

/// The layers a composite will draw: visible ones, with what is inside visible groups.
fn count_drawn(doc: &Document, ids: &[LayerId]) -> usize {
    ids.iter()
        .filter_map(|&id| doc.layer(id))
        .filter(|l| l.visible)
        .map(|l| 1 + count_drawn(doc, &l.children))
        .sum()
}

/// `composite_document`, followed by `watch`: `None` when it was cancelled.
pub fn composite_document_watched(doc: &Document, watch: &Watch) -> Option<Vec<[f32; 4]>> {
    let (w, h) = doc.canvas_size();
    let shown = doc.for_render();
    watch
        .total
        .store(count_drawn(&shown, shown.roots()), Ordering::Relaxed);
    let sp = doc.blend_space();
    let mut out = render_list(&shown, shown.roots(), w, h, Some(watch), sp);
    crate::space::to_linear_all(sp, &mut out);
    (!watch.is_cancelled()).then_some(out)
}

/// Where canvas pixel (x, y) lands in a layer's own pixel grid, as a continuous position for
/// bilinear sampling: its centre mapped back through the inverse transform, minus half a pixel
/// so that integer coordinates are pixel centres. Written out exactly as the GPU shader does.
pub(crate) fn layer_position(inv: Transform, x: u32, y: u32) -> (f32, f32) {
    let (cx, cy) = (x as f32 + 0.5, y as f32 + 0.5);
    (
        inv.a * cx + inv.c * cy + inv.tx - 0.5,
        inv.b * cx + inv.d * cy + inv.ty - 0.5,
    )
}

/// The four pixels around `s` and their weights: `[(ix, iy, weight); 4]`.
pub(crate) fn bilinear_taps(s: (f32, f32)) -> [(i64, i64, f32); 4] {
    let (fx, fy) = (s.0.floor(), s.1.floor());
    let (u, v) = (s.0 - fx, s.1 - fy);
    let (ix, iy) = (fx as i64, fy as i64);
    [
        (ix, iy, (1.0 - u) * (1.0 - v)),
        (ix + 1, iy, u * (1.0 - v)),
        (ix, iy + 1, (1.0 - u) * v),
        (ix + 1, iy + 1, u * v),
    ]
}

/// A rectangle of canvas pixels, `x0..x1` by `y0..y1` (end exclusive).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Rect {
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
}

impl Rect {
    pub(crate) const EMPTY: Rect = Rect {
        x0: 0,
        y0: 0,
        x1: 0,
        y1: 0,
    };

    pub(crate) fn full(w: u32, h: u32) -> Self {
        Self {
            x0: 0,
            y0: 0,
            x1: w,
            y1: h,
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.x0 >= self.x1 || self.y0 >= self.y1
    }

    pub(crate) fn width(&self) -> usize {
        self.x1.saturating_sub(self.x0) as usize
    }

    pub(crate) fn height(&self) -> usize {
        self.y1.saturating_sub(self.y0) as usize
    }

    pub(crate) fn union(self, o: Rect) -> Rect {
        if self.is_empty() {
            return o;
        }
        if o.is_empty() {
            return self;
        }
        Rect {
            x0: self.x0.min(o.x0),
            y0: self.y0.min(o.y0),
            x1: self.x1.max(o.x1),
            y1: self.y1.max(o.y1),
        }
    }

    fn contains(&self, x: u32, y: u32) -> bool {
        x >= self.x0 && x < self.x1 && y >= self.y0 && y < self.y1
    }
}

/// The canvas pixels where a pixel layer seen through `eff` can be anything but transparent:
/// the tiles it has, moved by `eff` (with a margin for the bilinear taps), cut to the canvas.
/// Outside it `pixel_layer_in` gives exactly `[0.0; 4]`.
pub(crate) fn layer_rect(img: &TiledImage, eff: Transform, w: u32, h: u32) -> Rect {
    let ts = nvp_core::TILE_SIZE;
    let mut keys = img.tiles().map(|(k, _)| k);
    let Some(first) = keys.next() else {
        return Rect::EMPTY;
    };
    let (mut tx0, mut ty0, mut tx1, mut ty1) = (first.0, first.1, first.0, first.1);
    for (tx, ty) in keys {
        tx0 = tx0.min(tx);
        ty0 = ty0.min(ty);
        tx1 = tx1.max(tx);
        ty1 = ty1.max(ty);
    }
    let lx0 = i64::from(tx0) * i64::from(ts);
    let ly0 = i64::from(ty0) * i64::from(ts);
    let lx1 = ((i64::from(tx1) + 1) * i64::from(ts)).min(i64::from(img.width()));
    let ly1 = ((i64::from(ty1) + 1) * i64::from(ts)).min(i64::from(img.height()));
    if lx0 >= lx1 || ly0 >= ly1 {
        return Rect::EMPTY;
    }
    let clamp_x = |v: i64| v.clamp(0, i64::from(w)) as u32;
    let clamp_y = |v: i64| v.clamp(0, i64::from(h)) as u32;
    if let Some((dx, dy)) = eff.integer_translation() {
        let (dx, dy) = (i64::from(dx), i64::from(dy));
        return Rect {
            x0: clamp_x(lx0 + dx),
            y0: clamp_y(ly0 + dy),
            x1: clamp_x(lx1 + dx),
            y1: clamp_y(ly1 + dy),
        };
    }
    if eff.inverse().is_none() {
        return Rect::EMPTY;
    }
    // A canvas pixel can only see the layer when its centre maps to within one pixel of the
    // tiles (the bilinear taps); two pixels of margin on both sides cover rounding.
    let (x0, y0, x1, y1) = (
        lx0 as f64 - 2.0,
        ly0 as f64 - 2.0,
        lx1 as f64 + 2.0,
        ly1 as f64 + 2.0,
    );
    let (a, b, c, d) = (
        f64::from(eff.a),
        f64::from(eff.b),
        f64::from(eff.c),
        f64::from(eff.d),
    );
    let (tx, ty) = (f64::from(eff.tx), f64::from(eff.ty));
    let (mut minx, mut miny, mut maxx, mut maxy) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for (px, py) in [(x0, y0), (x1, y0), (x0, y1), (x1, y1)] {
        let (cx, cy) = (a * px + c * py + tx, b * px + d * py + ty);
        minx = minx.min(cx);
        miny = miny.min(cy);
        maxx = maxx.max(cx);
        maxy = maxy.max(cy);
    }
    if !(minx.is_finite() && miny.is_finite() && maxx.is_finite() && maxy.is_finite()) {
        return Rect::full(w, h);
    }
    let lo = |v: f64| (v.floor() - 2.0).clamp(-1.0, 1.0e12) as i64;
    let hi = |v: f64| (v.ceil() + 2.0).clamp(-1.0, 1.0e12) as i64;
    Rect {
        x0: clamp_x(lo(minx)),
        y0: clamp_y(lo(miny)),
        x1: clamp_x(hi(maxx)),
        y1: clamp_y(hi(maxy)),
    }
}

/// A pixel layer seen through its transform, as linear straight-alpha pixels per canvas pixel.
/// Plain moves by whole pixels copy pixel for pixel; anything else is sampled bilinearly on
/// premultiplied colour, so transparent areas do not darken the edges.
///
/// `buf` is a spare buffer to reuse (its old content is ignored): a big canvas costs a lot to get
/// fresh memory for every layer.
#[cfg(test)]
fn pixel_layer(
    img: &TiledImage,
    eff: Transform,
    w: u32,
    h: u32,
    buf: Vec<[f32; 4]>,
) -> Vec<[f32; 4]> {
    pixel_layer_in(img, eff, w, Rect::full(w, h), buf, BlendSpace::Linear)
}

/// `pixel_layer` for the canvas pixels in `r` only: `r.width()` x `r.height()` pixels, row by
/// row. Every pixel is computed exactly as `pixel_layer` computes it.
///
/// The pixels are working values of `sp` (linear light, or sRGB-encoded values as stored).
pub(crate) fn pixel_layer_in(
    img: &TiledImage,
    eff: Transform,
    w: u32,
    r: Rect,
    mut buf: Vec<[f32; 4]>,
    sp: BlendSpace,
) -> Vec<[f32; 4]> {
    let rw = r.width();
    buf.clear();
    buf.resize(rw * r.height(), [0.0; 4]);
    if rw == 0 || r.height() == 0 {
        return buf;
    }
    if let Some((dx, dy)) = eff.integer_translation() {
        let (dx, dy) = (i64::from(dx), i64::from(dy));
        let (iw, ih) = (i64::from(img.width()), i64::from(img.height()));
        let ts = i64::from(nvp_core::TILE_SIZE);
        let (rx0, rx1) = (i64::from(r.x0), i64::from(r.x1).min(i64::from(w)));
        // Row by row, one tile lookup per run of pixels in the same tile; tiles that do not
        // exist stay transparent.
        par_chunks(&mut buf, rw, |first, chunk| {
            for (rr, row) in chunk.chunks_mut(rw).enumerate() {
                let y = i64::from(r.y0) + (first / rw + rr) as i64;
                let sy = y - dy;
                if sy < 0 || sy >= ih {
                    continue;
                }
                let mut x = dx.max(rx0);
                let x_end = (iw + dx).min(rx1);
                while x < x_end {
                    let sx = x - dx;
                    let run_end = (x + (ts - sx % ts)).min(x_end);
                    if let Some(tile) = img.tile(((sx / ts) as u32, (sy / ts) as u32)) {
                        let data = tile.data();
                        let base = ((sy % ts) * ts + sx % ts) as usize * 4;
                        let outs = row[(x - rx0) as usize..(run_end - rx0) as usize]
                            .iter_mut()
                            .enumerate();
                        if let Some(fl) = tile.float() {
                            // A floating-point tile: the true linear values.
                            for (k, out) in outs {
                                let i = base + k * 4;
                                *out = sp.of_linear([fl[i], fl[i + 1], fl[i + 2], fl[i + 3]]);
                            }
                        } else if let Some(lo) = tile.lo() {
                            // A 16-bit tile: the high byte and the low byte of each value.
                            for (k, out) in outs {
                                let i = base + k * 4;
                                let v =
                                    |c: usize| u16::from(data[i + c]) << 8 | u16::from(lo[i + c]);
                                *out = sp.px16([v(0), v(1), v(2), v(3)]);
                            }
                        } else {
                            for (k, out) in outs {
                                let i = base + k * 4;
                                *out = sp.px8([data[i], data[i + 1], data[i + 2], data[i + 3]]);
                            }
                        }
                    }
                    x = run_end;
                }
            }
        });
        return buf;
    }
    let Some(inv) = eff.inverse() else {
        return buf;
    };
    par_chunks(&mut buf, rw, |first, chunk| {
        for (j, out) in chunk.iter_mut().enumerate() {
            let (x, y) = (
                r.x0 as usize + (first + j) % rw,
                r.y0 as usize + (first + j) / rw,
            );
            let mut acc = [0.0f32; 4];
            for (ix, iy, weight) in bilinear_taps(layer_position(inv, x as u32, y as u32)) {
                if ix < 0 || iy < 0 {
                    continue;
                }
                let p = sp.pixel(img, ix as u32, iy as u32);
                let pm = [p[0] * p[3], p[1] * p[3], p[2] * p[3], p[3]];
                for c in 0..4 {
                    acc[c] += weight * pm[c];
                }
            }
            *out = if acc[3] > 0.0 {
                [acc[0] / acc[3], acc[1] / acc[3], acc[2] / acc[3], acc[3]]
            } else {
                [0.0; 4]
            };
        }
    });
    buf
}

/// The canvas pixels a 3D or motion-blurred layer can reach through its samples (all of the
/// canvas when part of it lies behind the horizon).
pub(crate) fn projected_rect(
    img: &TiledImage,
    space: &nvp_core::space3d::Shown,
    w: u32,
    h: u32,
) -> Rect {
    let r = (
        -2.0,
        -2.0,
        f64::from(img.width()) + 2.0,
        f64::from(img.height()) + 2.0,
    );
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for m in &space.maps {
        let Some(b) = m.bounds_of(r) else {
            return Rect::full(w, h);
        };
        x0 = x0.min(b.0);
        y0 = y0.min(b.1);
        x1 = x1.max(b.2);
        y1 = y1.max(b.3);
    }
    if !(x0.is_finite() && y0.is_finite() && x1.is_finite() && y1.is_finite()) {
        return Rect::EMPTY;
    }
    let cx = |v: f64| v.clamp(0.0, f64::from(w)) as u32;
    let cy = |v: f64| v.clamp(0.0, f64::from(h)) as u32;
    Rect {
        x0: cx(x0.floor() - 2.0),
        y0: cy(y0.floor() - 2.0),
        x1: cx(x1.ceil() + 2.0),
        y1: cy(y1.ceil() + 2.0),
    }
}

/// The canvas -> layer maps of a 3D or blurred layer as the GPU gets them (f32, rows first).
pub(crate) fn projected_rows(space: &nvp_core::space3d::Shown) -> Vec<[f32; 9]> {
    space
        .maps
        .iter()
        .take(nvp_core::space3d::MAX_BLUR_SAMPLES)
        .filter_map(|m| m.inverse().map(|i| i.to_f32()))
        .collect()
}

/// A 3D or motion-blurred layer as linear straight-alpha canvas pixels in `r`: for each pixel
/// the average over the samples of the bilinear, premultiplied lookup through each map (its
/// mask, if any, multiplied in), then the light's shade. Written out exactly as the GPU shader
/// (`space_sample` in blend.wgsl) computes it.
pub(crate) fn projected_layer_in(
    img: &TiledImage,
    mask: Option<&LayerMask>,
    space: &nvp_core::space3d::Shown,
    _w: u32,
    r: Rect,
    mut buf: Vec<[f32; 4]>,
    sp: BlendSpace,
) -> Vec<[f32; 4]> {
    let rw = r.width();
    buf.clear();
    buf.resize(rw * r.height(), [0.0; 4]);
    let rows = projected_rows(space);
    if rw == 0 || r.height() == 0 || rows.is_empty() {
        return buf;
    }
    let n = rows.len() as f32;
    let shade = space.shade;
    let mask_value = |ix: i64, iy: i64| -> f32 {
        let Some(m) = mask else { return 1.0 };
        if ix < 0 || iy < 0 {
            f32::from(m.default_value()) / 255.0
        } else {
            f32::from(m.value(ix as u32, iy as u32)) / 255.0
        }
    };
    par_chunks(&mut buf, rw, |first, chunk| {
        for (j, out) in chunk.iter_mut().enumerate() {
            let (x, y) = (
                r.x0 as usize + (first + j) % rw,
                r.y0 as usize + (first + j) / rw,
            );
            let (cx, cy) = (x as f32 + 0.5, y as f32 + 0.5);
            let mut acc = [0.0f32; 4];
            for m in &rows {
                let wv = m[6] * cx + m[7] * cy + m[8];
                if wv <= 1e-9 {
                    continue;
                }
                let s = (
                    (m[0] * cx + m[1] * cy + m[2]) / wv - 0.5,
                    (m[3] * cx + m[4] * cy + m[5]) / wv - 0.5,
                );
                let taps = bilinear_taps(s);
                let mut one = [0.0f32; 4];
                for (ix, iy, weight) in taps {
                    if ix < 0 || iy < 0 {
                        continue;
                    }
                    let p = sp.pixel(img, ix as u32, iy as u32);
                    let pm = [p[0] * p[3], p[1] * p[3], p[2] * p[3], p[3]];
                    for c in 0..4 {
                        one[c] += weight * pm[c];
                    }
                }
                if mask.is_some() {
                    let mv: f32 = taps
                        .iter()
                        .map(|&(ix, iy, weight)| weight * mask_value(ix, iy))
                        .sum();
                    for v in &mut one {
                        *v *= mv;
                    }
                }
                for c in 0..4 {
                    acc[c] += one[c];
                }
            }
            for v in &mut acc {
                *v /= n;
            }
            *out = if acc[3] > 0.0 {
                [
                    acc[0] / acc[3] * shade[0],
                    acc[1] / acc[3] * shade[1],
                    acc[2] / acc[3] * shade[2],
                    acc[3],
                ]
            } else {
                [0.0; 4]
            };
        }
    });
    buf
}

/// The mask value (0..=1) at canvas pixel (x, y) for a mask that moves with its layer.
pub(crate) fn mask_at(
    mask: &LayerMask,
    eff: Transform,
    inv: Option<Transform>,
    x: u32,
    y: u32,
) -> f32 {
    let value = |ix: i64, iy: i64| -> f32 {
        if ix < 0 || iy < 0 {
            f32::from(mask.default_value()) / 255.0
        } else {
            f32::from(mask.value(ix as u32, iy as u32)) / 255.0
        }
    };
    if let Some((dx, dy)) = eff.integer_translation() {
        return value(i64::from(x) - i64::from(dx), i64::from(y) - i64::from(dy));
    }
    let Some(inv) = inv else {
        return f32::from(mask.default_value()) / 255.0;
    };
    bilinear_taps(layer_position(inv, x, y))
        .iter()
        .map(|&(ix, iy, weight)| weight * value(ix, iy))
        .sum()
}

/// Linear straight-alpha pixels as an image of the given depth: a 16-bit or float image keeps
/// its precision (float even keeps values above white), an 8-bit one is rounded.
pub(crate) fn store_linear(
    linear: &[[f32; 4]],
    w: u32,
    h: u32,
    depth: nvp_core::Depth,
) -> TiledImage {
    let mut out = TiledImage::new(w, h);
    out.set_depth(depth);
    for (i, px) in linear.iter().enumerate() {
        if px[3] > 0.0 {
            let (x, y) = ((i % w as usize) as u32, (i / w as usize) as u32);
            if depth == nvp_core::Depth::U8 {
                out.set_pixel(x, y, nvp_color::linear_to_rgba8(*px));
            } else {
                out.set_pixel_f32(x, y, *px);
            }
        }
    }
    out
}

/// Working values of `sp` (straight alpha) as an image of the given depth, like
/// `store_linear`. In the sRGB space the encoded values are rounded straight to the stored
/// codes, so a whole-pixel move gives exactly the stored pixels back.
fn store_working(
    px: &[[f32; 4]],
    w: u32,
    h: u32,
    depth: nvp_core::Depth,
    sp: BlendSpace,
) -> TiledImage {
    if sp == BlendSpace::Linear {
        return store_linear(px, w, h, depth);
    }
    if depth == nvp_core::Depth::F32 {
        let mut linear = px.to_vec();
        crate::space::to_linear_all(sp, &mut linear);
        return store_linear(&linear, w, h, depth);
    }
    let mut out = TiledImage::new(w, h);
    out.set_depth(depth);
    for (i, p) in px.iter().enumerate() {
        if p[3] > 0.0 {
            let (x, y) = ((i % w as usize) as u32, (i / w as usize) as u32);
            if depth == nvp_core::Depth::U8 {
                out.set_pixel(x, y, p.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8));
            } else {
                out.set_pixel16(
                    x,
                    y,
                    p.map(|v| (v.clamp(0.0, 1.0) * 65535.0).round() as u16),
                );
            }
        }
    }
    out
}

/// The space a picture of `img` is resampled in: `sp`, except that a 32-bit float picture is
/// always worked on in linear light (float documents never blend on encoded values).
fn resample_space(img: &TiledImage, sp: BlendSpace) -> BlendSpace {
    if img.is_float() {
        BlendSpace::Linear
    } else {
        sp
    }
}

/// A pixel layer's picture with `t` baked in: the same pixels the compositor shows for a layer
/// with that transform, but stored as a plain `w` x `h` image (what falls outside is cut off).
/// Samples in linear light; see `bake_transform_in` for the document's own blend space.
pub fn bake_transform(img: &TiledImage, t: Transform, w: u32, h: u32) -> TiledImage {
    bake_transform_in(img, t, w, h, BlendSpace::Linear)
}

/// `bake_transform` in the blend space `sp` (`Document::blend_space`): an sRGB-blended
/// document samples sRGB-encoded values, the way its compositor draws a transformed layer, so a
/// shrunk fine pattern keeps its displayed brightness.
pub fn bake_transform_in(
    img: &TiledImage,
    t: Transform,
    w: u32,
    h: u32,
    sp: BlendSpace,
) -> TiledImage {
    let sp = resample_space(img, sp);
    let working = pixel_layer_in(img, t, w, Rect::full(w, h), Vec::new(), sp);
    store_working(&working, w, h, img.depth(), sp)
}

/// Like `bake_transform`, with a choice of resampling filter. `Auto` and `Bilinear` are the
/// plain `bake_transform` (what the compositors show); a plain move by whole pixels is exact
/// whatever the filter. Nearest takes the pixel under the centre; the cubic and Lanczos kernels
/// work on premultiplied colour, widen when the layer is shrunk, and never leave the range of the
/// pixels they looked at (no ringing past black, white or the brightest value).
pub fn bake_transform_with(
    img: &TiledImage,
    t: Transform,
    w: u32,
    h: u32,
    how: nvp_core::Resampler,
) -> TiledImage {
    bake_transform_with_in(img, t, w, h, how, BlendSpace::Linear)
}

/// `bake_transform_with` in the blend space `sp` (see `bake_transform_in`).
pub fn bake_transform_with_in(
    img: &TiledImage,
    t: Transform,
    w: u32,
    h: u32,
    how: nvp_core::Resampler,
    sp: BlendSpace,
) -> TiledImage {
    use nvp_core::Resampler;
    if matches!(how, Resampler::Auto | Resampler::Bilinear) || t.integer_translation().is_some() {
        return bake_transform_in(img, t, w, h, sp);
    }
    let Some(inv) = t.inverse() else {
        return TiledImage::new(w, h);
    };
    let sp = resample_space(img, sp);
    let (iw, ih) = (i64::from(img.width()), i64::from(img.height()));
    let get = |ix: i64, iy: i64| -> [f32; 4] {
        if ix < 0 || iy < 0 || ix >= iw || iy >= ih {
            return [0.0; 4];
        }
        let p = sp.pixel(img, ix as u32, iy as u32);
        [p[0] * p[3], p[1] * p[3], p[2] * p[3], p[3]]
    };
    // Source pixels per canvas pixel: more than 1 when the layer is shrunk.
    let shrink = (inv.a * inv.d - inv.b * inv.c).abs().sqrt().max(1.0);
    let reach = how.support() * shrink;
    let working: Vec<[f32; 4]> = par_map(w as usize, h as usize, |x, y| {
        let (px, py) = layer_position(inv, x as u32, y as u32);
        if how == Resampler::Nearest {
            let p = get((px + 0.5).floor() as i64, (py + 0.5).floor() as i64);
            return if p[3] > 0.0 {
                [p[0] / p[3], p[1] / p[3], p[2] / p[3], p[3]]
            } else {
                [0.0; 4]
            };
        }
        let (x0, x1) = ((px - reach).ceil() as i64, (px + reach).floor() as i64);
        let (y0, y1) = ((py - reach).ceil() as i64, (py + reach).floor() as i64);
        let wx: Vec<f32> = (x0..=x1)
            .map(|k| how.weight((k as f32 - px) / shrink))
            .collect();
        let wy: Vec<f32> = (y0..=y1)
            .map(|k| how.weight((k as f32 - py) / shrink))
            .collect();
        let norm: f32 = wx.iter().sum::<f32>() * wy.iter().sum::<f32>();
        if norm.abs() < 1e-9 {
            return [0.0; 4];
        }
        let mut acc = [0.0f32; 4];
        let (mut lo, mut hi) = ([f32::MAX; 4], [f32::MIN; 4]);
        for (j, &wyv) in wy.iter().enumerate() {
            for (i, &wxv) in wx.iter().enumerate() {
                let wgt = wxv * wyv;
                if wgt == 0.0 {
                    continue;
                }
                let p = get(x0 + i as i64, y0 + j as i64);
                for c in 0..4 {
                    acc[c] += wgt * p[c];
                    lo[c] = lo[c].min(p[c]);
                    hi[c] = hi[c].max(p[c]);
                }
            }
        }
        for c in 0..4 {
            acc[c] = (acc[c] / norm).clamp(lo[c].min(hi[c]), hi[c].max(lo[c]));
        }
        let a = acc[3].clamp(0.0, 1.0);
        if a > 0.0 {
            [acc[0] / a, acc[1] / a, acc[2] / a, a]
        } else {
            [0.0; 4]
        }
    });
    store_working(&working, w, h, img.depth(), sp)
}

/// A layer mask with `t` baked in; outside the old mask the new one has the old default.
pub fn bake_mask_transform(mask: &LayerMask, t: Transform, w: u32, h: u32) -> LayerMask {
    let default = mask.default_value();
    let mut out = if default == 255 {
        LayerMask::reveal_all(w, h)
    } else {
        LayerMask::hide_all(w, h)
    };
    let inv = t.inverse();
    let values: Vec<u8> = par_map(w as usize, h as usize, |x, y| {
        (mask_at(mask, t, inv, x as u32, y as u32) * 255.0).round() as u8
    });
    for y in 0..h {
        for x in 0..w {
            let v = values[(y as usize) * (w as usize) + x as usize];
            if v != default {
                let key = (x / nvp_core::TILE_SIZE, y / nvp_core::TILE_SIZE);
                let idx = ((y % nvp_core::TILE_SIZE) * nvp_core::TILE_SIZE
                    + x % nvp_core::TILE_SIZE) as usize;
                out.tile_for_edit(key)[idx] = v;
            }
        }
    }
    out
}

/// The layers `ids` (bottom first, with whatever is inside groups) composited on a transparent
/// canvas of the document's size: what the picture would look like if only they were visible.
/// Linear light, premultiplied alpha, like `composite_document`.
pub fn composite_layers(doc: &Document, ids: &[LayerId]) -> Vec<[f32; 4]> {
    let (w, h) = doc.canvas_size();
    let mut shown = doc.for_render();
    let mut ids: Vec<LayerId> = ids.iter().map(|&i| doc.render_id(&shown, i)).collect();
    // A clipped layer is drawn together with its base (through the group that holds both);
    // asked for without its base it is drawn alone, not clipped.
    let covered: Vec<LayerId> = ids.clone();
    let mut alone = Vec::new();
    ids.retain(|&id| {
        let Some(l) = shown.layer(id).filter(|l| l.clipped) else {
            return true;
        };
        if l.parent.is_some_and(|p| covered.contains(&p)) {
            return false;
        }
        alone.push(id);
        true
    });
    for id in alone {
        if let std::borrow::Cow::Owned(d) = &mut shown
            && let Some(l) = d.layer_mut(id)
        {
            l.clipped = false;
        }
    }
    let sp = doc.blend_space();
    let mut out = render_list(&shown, &ids, w, h, None, sp);
    crate::space::to_linear_all(sp, &mut out);
    out
}

fn render_list(
    doc: &Document,
    ids: &[LayerId],
    w: u32,
    h: u32,
    watch: Option<&Watch>,
    sp: BlendSpace,
) -> Vec<[f32; 4]> {
    render_list_bounded(doc, ids, w, h, watch, sp).0
}

/// `render_list`, and the rectangle outside which every pixel of the result is still exactly
/// `[0.0; 4]` (the transparent start).
fn render_list_bounded(
    doc: &Document,
    ids: &[LayerId],
    w: u32,
    h: u32,
    watch: Option<&Watch>,
    sp: BlendSpace,
) -> (Vec<[f32; 4]>, Rect) {
    render_onto(
        doc,
        ids,
        w,
        h,
        vec![[0.0f32; 4]; (w as usize) * (h as usize)],
        Rect::EMPTY,
        watch,
        sp,
    )
}

/// A live group (see `nvp_core::livegroup`): each stacked child drawn alone, the pictures
/// combined pixel by pixel, then the group's adjustment and filter layers applied to that.
fn render_stack(
    doc: &Document,
    id: LayerId,
    w: u32,
    h: u32,
    watch: Option<&Watch>,
    sp: BlendSpace,
) -> Vec<[f32; 4]> {
    let Some(mode) = doc.layer(id).map(|l| l.group_mode) else {
        return vec![[0.0f32; 4]; (w as usize) * (h as usize)];
    };
    let (stacked, after) = doc.stack_members(id);
    let pictures: Vec<Vec<[f32; 4]>> = stacked
        .iter()
        .map(|&c| render_list(doc, &[c], w, h, watch, sp))
        .collect();
    let combined = crate::stack::stack_combine(mode, &pictures, w, h);
    render_onto(doc, &after, w, h, combined, Rect::full(w, h), watch, sp).0
}

/// An adjustment applied to working values of `sp`. Adjustments take linear light (and mostly work
/// on displayed values inside), so the encoded values of an sRGB-blended document are decoded
/// first and encoded again after. Mirrored by `adjust.wgsl` (`encoded`).
pub(crate) fn adjust_in(
    adj: &nvp_core::Adjustment,
    lut: Option<&[[f32; 4]]>,
    rgb: [f32; 3],
    hdr: bool,
    sp: BlendSpace,
) -> [f32; 3] {
    if sp.is_encoded() {
        let lin = rgb.map(nvp_color::srgb_to_linear);
        adj.apply_range(lut, lin, hdr)
            .map(nvp_color::linear_to_srgb)
    } else {
        adj.apply_range(lut, rgb, hdr)
    }
}

/// Square blocks of the picture being composited, and what is known about each.
///
/// Outside its rectangle a layer (or a group's picture) is exactly transparent, and blending a
/// transparent pixel leaves most backdrop pixels exactly as they are: a transparent backdrop is
/// skipped, and for an ordinary blend mode the result is `[(a c) / a, ..., a]`, which is the
/// backdrop again when that division gives `c` back (always for opaque pixels). Blocks where
/// every pixel is such a fixed point need no work outside a layer's rectangle; the others are
/// blended with the transparent pixel exactly as the full-canvas compositor did, so the result
/// is the same to the bit.
struct Blocks {
    across: u32,
    down: u32,
    /// Every pixel is `[0.0; 4]`.
    zero: Vec<bool>,
    /// Every pixel is unchanged by a transparent pixel in an ordinary blend mode.
    fixed: Vec<bool>,
}

const BLOCK: u32 = 32;

/// Pixels of work below which a step runs on the calling thread: starting threads for every
/// small layer would cost more than the layer.
const MIN_WORK: usize = 65_536;

/// The `min_len` for `par_chunks_min` that makes `work` pixels run on threads only when there
/// are enough of them (the slice handed over may be much longer than the work).
fn threshold(work: usize) -> usize {
    if work < MIN_WORK { usize::MAX } else { 0 }
}

/// Whether blending a transparent pixel (`[0.0; 4]`) over `px`, with a mode other than the
/// four non-separable ones, leaves `px` exactly as it is (see `Blocks`).
fn is_fixed(px: &[f32; 4]) -> bool {
    if *px == [0.0; 4] {
        return true;
    }
    let a = px[3];
    a > 0.0
        && a.is_finite()
        && px[..3]
            .iter()
            .all(|&c| c.is_finite() && c.is_sign_positive() && (a * c) / a == c)
}

impl Blocks {
    fn new(w: u32, h: u32) -> Self {
        let (across, down) = (w.div_ceil(BLOCK), h.div_ceil(BLOCK));
        let n = (across as usize) * (down as usize);
        Self {
            across,
            down,
            zero: vec![true; n],
            fixed: vec![true; n],
        }
    }

    /// The blocks that `r` touches, as (bx0, by0, bx1, by1), end exclusive.
    fn span(&self, r: Rect) -> (u32, u32, u32, u32) {
        if r.is_empty() {
            return (0, 0, 0, 0);
        }
        (
            r.x0 / BLOCK,
            r.y0 / BLOCK,
            r.x1.div_ceil(BLOCK).min(self.across),
            r.y1.div_ceil(BLOCK).min(self.down),
        )
    }

    /// Looks at every pixel of the blocks `r` touches again.
    fn refresh(&mut self, out: &[[f32; 4]], w: u32, h: u32, r: Rect) {
        let (bx0, by0, bx1, by1) = self.span(r);
        if bx0 >= bx1 || by0 >= by1 {
            return;
        }
        let width = w as usize;
        let look = |k: usize| -> Vec<(bool, bool)> {
            let by = by0 + k as u32;
            let (y0, y1) = (by * BLOCK, ((by + 1) * BLOCK).min(h));
            (bx0..bx1)
                .map(|bx| {
                    let (x0, x1) = (bx * BLOCK, ((bx + 1) * BLOCK).min(w));
                    let (mut zero, mut fixed) = (true, true);
                    for y in y0..y1 {
                        let row = &out
                            [y as usize * width + x0 as usize..y as usize * width + x1 as usize];
                        for px in row {
                            if zero && *px != [0.0; 4] {
                                zero = false;
                            }
                            if !is_fixed(px) {
                                fixed = false;
                                break;
                            }
                        }
                        if !fixed {
                            break;
                        }
                    }
                    if !fixed {
                        // The zero flag is only needed exactly for blocks that are not fixed.
                        zero = (y0..y1).all(|y| {
                            out[y as usize * width + x0 as usize..y as usize * width + x1 as usize]
                                .iter()
                                .all(|p| *p == [0.0; 4])
                        });
                    }
                    (zero, fixed)
                })
                .collect()
        };
        let n = (by1 - by0) as usize;
        let work = n * (bx1 - bx0) as usize * (BLOCK * BLOCK) as usize;
        let rows: Vec<Vec<(bool, bool)>> = if work < MIN_WORK {
            (0..n).map(look).collect()
        } else {
            crate::par::par_lines(n, look)
        };
        for (k, row) in rows.into_iter().enumerate() {
            let by = by0 + k as u32;
            for (j, (zero, fixed)) in row.into_iter().enumerate() {
                let i = (by * self.across + bx0 + j as u32) as usize;
                self.zero[i] = zero;
                self.fixed[i] = fixed;
            }
        }
    }

    fn refresh_all(&mut self, out: &[[f32; 4]], w: u32, h: u32) {
        self.refresh(out, w, h, Rect::full(w, h));
    }
}

/// How one layer is blended onto what is below, pixel by pixel.
struct Blender<'a> {
    mask: Option<&'a LayerMask>,
    eff: Transform,
    inv: Option<Transform>,
    blend: BlendMode,
    opacity: f32,
    clipped: bool,
    blend_if: Option<nvp_core::BlendIf>,
    edges: bool,
    /// The pixels are sRGB-encoded working values (an sRGB-blended document).
    encoded: bool,
}

impl Blender<'_> {
    /// Blends the layer's pixel `s` at canvas pixel (x, y) onto `dst`.
    #[inline]
    fn blend(&self, x: u32, y: u32, mut s: [f32; 4], dst: &mut [f32; 4]) {
        // Nothing to add over nothing: the result would be transparent anyway.
        if s[3] == 0.0 && *dst == [0.0; 4] {
            return;
        }
        let cover = s[3];
        let mut weight = 1.0;
        if let Some(m) = self.mask {
            // The mask scales the layer's own alpha, before opacity and blending. It moves
            // with the layer.
            let v = mask_at(m, self.eff, self.inv, x, y);
            s[3] *= v;
            weight *= v;
        }
        if let Some(bi) = &self.blend_if {
            // Where the layer's own brightness or the backdrop's is outside the ranges it
            // fades away.
            let (own, below) = ([s[0], s[1], s[2]], [dst[0], dst[1], dst[2]]);
            let v = if self.encoded {
                bi.weight_encoded(own, below)
            } else {
                bi.weight(own, below)
            };
            s[3] *= v;
            weight *= v;
        }
        *dst = if self.edges {
            nvp_core::edges::blend_pixel_edges(*dst, s, cover, weight, self.opacity)
        } else if self.clipped {
            nvp_core::blend::blend_pixel_atop(self.blend, *dst, s, self.opacity)
        } else {
            blend_pixel(self.blend, *dst, s, self.opacity)
        };
    }

    /// Whether a transparent pixel leaves every fixed backdrop pixel as it is (see `Blocks`).
    fn keeps_fixed_pixels(&self) -> bool {
        use BlendMode::{Color, Hue, Luminosity, Saturation};
        self.opacity.is_finite()
            && (self.edges || !matches!(self.blend, Hue | Saturation | Color | Luminosity))
    }
}

/// A layer's pixels: `data` holds the canvas rectangle `rect`, row by row.
struct Src {
    data: Vec<[f32; 4]>,
    rect: Rect,
}

/// Blends `src` onto `out`: every pixel of `inside` (where the layer may have something) from
/// `src`, and outside it a transparent pixel, which only has to be blended where `blocks` says
/// the backdrop could change. Bit for bit what blending the whole canvas gives.
fn blend_layer(
    out: &mut [[f32; 4]],
    w: u32,
    h: u32,
    src: &Src,
    inside: Rect,
    b: &Blender,
    blocks: &mut Blocks,
) {
    let width = w as usize;
    if !inside.is_empty() {
        let sw = src.rect.width();
        let rows = &mut out[inside.y0 as usize * width..inside.y1 as usize * width];
        let work = inside.width() * inside.height();
        par_chunks_min(rows, width, threshold(work), |first, chunk| {
            for (rr, row) in chunk.chunks_mut(width).enumerate() {
                let y = inside.y0 + (first / width + rr) as u32;
                let srow = (y - src.rect.y0) as usize * sw;
                for x in inside.x0..inside.x1 {
                    let s = src.data[srow + (x - src.rect.x0) as usize];
                    b.blend(x, y, s, &mut row[x as usize]);
                }
            }
        });
    }
    // Outside: the blocks a transparent pixel may change.
    let keeps = b.keeps_fixed_pixels();
    let needs = |i: usize| {
        if keeps {
            !blocks.fixed[i]
        } else {
            !blocks.zero[i]
        }
    };
    let (ib0, jb0, ib1, jb1) = blocks.span(inside);
    let full_inside = |bx: u32, by: u32| {
        bx >= ib0
            && bx < ib1
            && by >= jb0
            && by < jb1
            && bx * BLOCK >= inside.x0
            && ((bx + 1) * BLOCK).min(w) <= inside.x1
            && by * BLOCK >= inside.y0
            && ((by + 1) * BLOCK).min(h) <= inside.y1
    };
    let mut todo: Vec<(u32, u32)> = Vec::new();
    for by in 0..blocks.down {
        for bx in 0..blocks.across {
            if needs((by * blocks.across + bx) as usize) && !full_inside(bx, by) {
                todo.push((bx, by));
            }
        }
    }
    if !todo.is_empty() {
        let (first_row, last_row) = (todo[0].1, todo[todo.len() - 1].1);
        let flags: Vec<bool> = (0..blocks.zero.len()).map(needs).collect();
        let across = blocks.across;
        let y0 = first_row * BLOCK;
        let y1 = ((last_row + 1) * BLOCK).min(h);
        let rows = &mut out[y0 as usize * width..y1 as usize * width];
        let work = todo.len() * (BLOCK * BLOCK) as usize;
        par_chunks_min(rows, width, threshold(work), |first, chunk| {
            for (rr, row) in chunk.chunks_mut(width).enumerate() {
                let y = y0 + (first / width + rr) as u32;
                let by = y / BLOCK;
                for bx in 0..across {
                    if !flags[(by * across + bx) as usize] {
                        continue;
                    }
                    for x in bx * BLOCK..((bx + 1) * BLOCK).min(w) {
                        if !inside.contains(x, y) {
                            b.blend(x, y, [0.0; 4], &mut row[x as usize]);
                        }
                    }
                }
            }
        });
    }
    blocks.refresh(out, w, h, inside);
    for (bx, by) in todo {
        let r = Rect {
            x0: bx * BLOCK,
            y0: by * BLOCK,
            x1: ((bx + 1) * BLOCK).min(w),
            y1: ((by + 1) * BLOCK).min(h),
        };
        blocks.refresh(out, w, h, r);
    }
}

/// Composites `ids` (bottom first) onto `out`, whose pixels outside `bound` are all exactly
/// `[0.0; 4]`. Returns the picture and the new such bound.
///
/// Every layer is only drawn and blended where it can have something (`layer_rect`, or the
/// bound of a group's picture); `blend_layer` keeps the result identical to blending every
/// layer over the whole canvas (`composite_reference`).
#[allow(clippy::too_many_arguments)]
fn render_onto(
    doc: &Document,
    ids: &[LayerId],
    w: u32,
    h: u32,
    mut out: Vec<[f32; 4]>,
    mut bound: Rect,
    watch: Option<&Watch>,
    sp: BlendSpace,
) -> (Vec<[f32; 4]>, Rect) {
    let full = Rect::full(w, h);
    let mut blocks = Blocks::new(w, h);
    if !bound.is_empty() {
        blocks.refresh(&out, w, h, bound);
    }
    let mut spare: Vec<[f32; 4]> = Vec::new();
    // Plain groups are drawn straight onto what is below them (`nvp_core::passthrough`).
    let open = opens_groups();
    for step in doc.draw_steps(ids, &|_| open) {
        if watch.is_some_and(Watch::is_cancelled) {
            return (out, bound);
        }
        let id = match step {
            nvp_core::DrawStep::Layer(id) => id,
            nvp_core::DrawStep::Opened(_) => {
                if let Some(w) = watch {
                    w.step();
                }
                continue;
            }
        };
        let Some(layer) = doc.layer(id) else { continue };
        if !layer.visible {
            continue;
        }
        if let Some(w) = watch {
            w.step();
        }
        // The layer's pixels, and the rectangle outside which they are exactly transparent.
        let (src, inside) = match layer.kind {
            LayerKind::Pixel if doc.shown_space(id).is_some() => {
                // A 3D or motion-blurred layer: its own mask is folded into the samples.
                let Some(picture) = crate::warp::display_image(doc, id) else {
                    continue;
                };
                let Some(space) = doc.shown_space(id) else {
                    continue;
                };
                let mask = doc
                    .mask(id)
                    .filter(|_| layer.mask_enabled && layer.warp.is_none());
                let rect = projected_rect(picture.image(), space, w, h);
                let data = projected_layer_in(
                    picture.image(),
                    mask,
                    space,
                    w,
                    rect,
                    std::mem::take(&mut spare),
                    sp,
                );
                let src = Src { data, rect };
                let blender = Blender {
                    mask: None,
                    eff: Transform::IDENTITY,
                    inv: None,
                    blend: layer.blend,
                    opacity: layer.opacity,
                    clipped: layer.clipped,
                    blend_if: layer.blend_if.filter(|b| !b.is_open()),
                    edges: false,
                    encoded: sp.is_encoded(),
                };
                blend_layer(&mut out, w, h, &src, rect, &blender, &mut blocks);
                bound = bound.union(rect);
                spare = src.data;
                continue;
            }
            LayerKind::Pixel if doc.puppet(id).is_some() => {
                // A puppet's mesh is drawn straight onto the canvas grid (its points through
                // the layer's transform), one resampling like the GPU's mesh pass.
                let Some(shown) = crate::puppet::render_on_canvas(doc, id) else {
                    continue;
                };
                let t =
                    nvp_core::Transform::translate(shown.offset.0 as f32, shown.offset.1 as f32);
                let rect = layer_rect(&shown.image, t, w, h);
                let data = pixel_layer_in(&shown.image, t, w, rect, std::mem::take(&mut spare), sp);
                (Src { data, rect }, rect)
            }
            LayerKind::Pixel => {
                let Some(shown) = crate::warp::display_image(doc, id) else {
                    continue;
                };
                let t = doc.display_transform(id);
                let rect = layer_rect(shown.image(), t, w, h);
                let data =
                    pixel_layer_in(shown.image(), t, w, rect, std::mem::take(&mut spare), sp);
                (Src { data, rect }, rect)
            }
            LayerKind::Group if layer.group_mode.is_live() => (
                Src {
                    data: render_stack(doc, id, w, h, watch, sp),
                    rect: full,
                },
                full,
            ),
            LayerKind::Group => {
                let (data, inner) = render_list_bounded(doc, &layer.children, w, h, watch, sp);
                (Src { data, rect: full }, inner)
            }
            LayerKind::Fill => {
                let Some(fill) = doc.fill(id) else { continue };
                (
                    Src {
                        data: crate::fill_layer::fill_pixels_in(fill, w, h, sp),
                        rect: full,
                    },
                    full,
                )
            }
            LayerKind::Adjustment => {
                // Acts on what is below: the corrected colour is mixed in by opacity x mask.
                let Some(adj) = doc.adjustment(id) else {
                    continue;
                };
                let mask = doc.mask(id).filter(|_| layer.mask_enabled);
                let lut = adj.lut();
                let width = w as usize;
                let hdr = doc.is_float();
                par_chunks(&mut out, width, |first, chunk| {
                    for (j, px) in chunk.iter_mut().enumerate() {
                        let i = first + j;
                        let weight = layer.opacity
                            * mask.map_or(1.0, |m| {
                                let (x, y) = ((i % width) as u32, (i / width) as u32);
                                f32::from(m.value(x, y)) / 255.0
                            });
                        if weight <= 0.0 {
                            continue;
                        }
                        // Adjustments take linear light (and mostly work on displayed values
                        // inside): an sRGB-blended document's values are decoded and encoded.
                        let corrected =
                            adjust_in(adj, lut.as_deref(), [px[0], px[1], px[2]], hdr, sp);
                        for c in 0..3 {
                            px[c] += (corrected[c] - px[c]) * weight;
                        }
                    }
                });
                bound = full;
                blocks.refresh_all(&out, w, h);
                continue;
            }
            LayerKind::LiveFilter => {
                // Filters what is below; the result is mixed in by opacity x mask, on
                // premultiplied colour so alpha changes (blurred edges) mix correctly.
                let Some(filter) = doc.filter(id) else {
                    continue;
                };
                if filter.is_identity() {
                    continue;
                }
                let filtered = crate::filter::apply_filter_in(
                    filter,
                    &out,
                    w as usize,
                    h as usize,
                    doc.is_float(),
                    sp,
                );
                let mask = doc.mask(id).filter(|_| layer.mask_enabled);
                let width = w as usize;
                par_chunks(&mut out, width, |first, chunk| {
                    for (j, px) in chunk.iter_mut().enumerate() {
                        let i = first + j;
                        let f = &filtered[i];
                        let weight = layer.opacity
                            * mask.map_or(1.0, |m| {
                                let (x, y) = ((i % width) as u32, (i / width) as u32);
                                f32::from(m.value(x, y)) / 255.0
                            });
                        if weight <= 0.0 {
                            continue;
                        }
                        let (a, b) = (
                            crate::filter::premultiply(*px),
                            crate::filter::premultiply(*f),
                        );
                        let mixed = std::array::from_fn(|c| a[c] + (b[c] - a[c]) * weight);
                        *px = crate::filter::unpremultiply(mixed);
                    }
                });
                bound = full;
                blocks.refresh_all(&out, w, h);
                continue;
            }
            // Other layer kinds have no pixel content yet.
            _ => continue,
        };
        // A warped layer's mask is already in its picture (`display_image` bends it with the
        // pixels), so it is not applied again.
        let mask = doc
            .mask(id)
            .filter(|_| layer.mask_enabled && layer.warp.is_none());
        let eff = doc.effective_transform(id);
        let blender = Blender {
            mask,
            eff,
            inv: eff.inverse(),
            blend: layer.blend,
            opacity: layer.opacity,
            clipped: layer.clipped,
            blend_if: layer.blend_if.filter(|b| !b.is_open()),
            // Drawn content (shapes, text) mixes its edges on encoded values (`nvp_core::edges`).
            edges: doc.blends_edges(id),
            encoded: sp.is_encoded(),
        };
        blend_layer(&mut out, w, h, &src, inside, &blender, &mut blocks);
        bound = bound.union(inside);
        if src.rect != full {
            spare = src.data;
        }
    }
    (out, bound)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_float_layer_keeps_values_above_one_through_normal_and_multiply() {
        let mut d = Document::new(4, 2, 72.0);
        d.set_depth(nvp_core::Depth::F32);
        let base = d.add_layer(None, "base", LayerKind::Pixel).unwrap();
        d.pixels_mut(base)
            .unwrap()
            .set_pixel_f32(0, 0, [4.0, 2.0, 0.5, 1.0]);
        let out = composite_document(&d);
        assert_eq!(
            out[0],
            [4.0, 2.0, 0.5, 1.0],
            "a bright pixel is not clipped"
        );
        // Multiply by a 0.5 grey halves it; Normal on top with opacity 0.5 mixes in linear light.
        let top = d.add_layer(None, "top", LayerKind::Pixel).unwrap();
        d.pixels_mut(top)
            .unwrap()
            .set_pixel_f32(0, 0, [0.5, 0.5, 0.5, 1.0]);
        d.layer_mut(top).unwrap().blend = nvp_core::BlendMode::Multiply;
        assert_eq!(composite_document(&d)[0], [2.0, 1.0, 0.25, 1.0]);
        d.layer_mut(top).unwrap().blend = nvp_core::BlendMode::Normal;
        d.layer_mut(top).unwrap().opacity = 0.5;
        assert_eq!(composite_document(&d)[0], [2.25, 1.25, 0.5, 1.0]);
        // Through a half-pixel move (bilinear) the values are still not clipped.
        d.layer_mut(base).unwrap().transform = nvp_core::Transform::translate(0.5, 0.0);
        assert!(composite_document(&d)[1][0] > 1.0);
    }

    #[test]
    fn a_sixteen_bit_layer_composites_with_its_full_precision() {
        let mut d = Document::new(4, 2, 72.0);
        let id = d.add_layer(None, "deep", LayerKind::Pixel).unwrap();
        d.set_deep(true);
        // Two values that are the same in 8 bits but not in 16.
        d.pixels_mut(id)
            .unwrap()
            .set_pixel16(0, 0, [0x7F00, 0x7F80, 0x7FFF, 65535]);
        d.pixels_mut(id)
            .unwrap()
            .set_pixel16(1, 0, [0x7F00, 0x7F00, 0x7F00, 32768]);
        let out = composite_document(&d);
        let want = nvp_color::rgba16_to_linear([0x7F00, 0x7F80, 0x7FFF, 65535]);
        assert_eq!(out[0], want);
        assert!(
            out[0][0] < out[0][1] && out[0][1] < out[0][2],
            "steps finer than 8 bits"
        );
        // Half transparent: premultiplied-over-nothing keeps alpha 32768/65535.
        assert!((out[1][3] - 32768.0 / 65535.0).abs() < 1e-6);
        // The same pixels seen through a half-pixel move (bilinear path) stay close.
        d.layer_mut(id).unwrap().transform = nvp_core::Transform::translate(0.0, 0.0);
        let moved = {
            let mut m = d.clone();
            m.layer_mut(id).unwrap().transform = nvp_core::Transform::translate(0.5, 0.0);
            composite_document(&m)
        };
        assert!(moved[1][0] > 0.0 && moved[1][0] < want[0] + 1e-3);
    }

    use super::*;
    use nvp_core::BlendMode;

    fn doc_with(layers: &[([u8; 4], BlendMode, f32)]) -> Document {
        let mut d = Document::new(4, 4, 72.0);
        for (i, (color, mode, opacity)) in layers.iter().enumerate() {
            let id = d
                .add_layer(None, format!("l{i}"), LayerKind::Pixel)
                .unwrap();
            d.pixels_mut(id).unwrap().fill_rect(0, 0, 4, 4, *color);
            let l = d.layer_mut(id).unwrap();
            l.blend = *mode;
            l.opacity = *opacity;
        }
        d
    }

    /// A seeded generator for the documents below.
    struct Lcg(u64);

    impl Lcg {
        fn next(&mut self) -> u32 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (self.0 >> 33) as u32
        }
        fn below(&mut self, n: u32) -> u32 {
            self.next() % n.max(1)
        }
        fn unit(&mut self) -> f32 {
            self.next() as f32 / (1u64 << 31) as f32
        }
    }

    /// A small picture with soft edges (anti-aliased like a drawn shape) at a random place.
    fn blob(d: &mut Document, id: LayerId, r: &mut Lcg, float: bool) {
        let (w, h) = d.canvas_size();
        let (cx, cy) = (r.below(w + 40) as f32 - 20.0, r.below(h + 40) as f32 - 20.0);
        let rad = 3.0 + r.below(40) as f32 + r.unit();
        let col = [r.unit(), r.unit(), r.unit()];
        let paint = 0.4 + 0.6 * r.unit();
        let img = d.pixels_mut(id).unwrap();
        let (y0, y1) = (
            (cy - rad - 2.0).max(0.0) as u32,
            (cy + rad + 2.0).max(0.0) as u32,
        );
        let (x0, x1) = (
            (cx - rad - 2.0).max(0.0) as u32,
            (cx + rad + 2.0).max(0.0) as u32,
        );
        for y in y0..y1.min(h) {
            for x in x0..x1.min(w) {
                let dist = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
                let a = (rad - dist + 0.5).clamp(0.0, 1.0) * paint;
                if a <= 0.0 {
                    continue;
                }
                if float {
                    img.set_pixel_f32(x, y, [col[0] * 3.0, col[1], col[2], a]);
                } else {
                    let e = |v: f32| (v * 255.0) as u8;
                    img.set_pixel(x, y, [e(col[0]), e(col[1]), e(col[2]), e(a).max(1)]);
                }
            }
        }
    }

    /// Bit patterns, so -0.0 and NaN count as what they are.
    fn bits(px: &[[f32; 4]]) -> Vec<[u32; 4]> {
        px.iter().map(|p| p.map(f32::to_bits)).collect()
    }

    fn random_document(seed: u64, depth: nvp_core::Depth) -> Document {
        use nvp_core::{Adjustment, BlendIf, FillData, Filter, LayerMask, VectorData};
        let mut r = Lcg(seed);
        let mut d = Document::new(300 + r.below(40), 200 + r.below(90), 72.0);
        d.set_depth(depth);
        let float = depth == nvp_core::Depth::F32;
        if r.below(2) == 0 {
            // A background, opaque or not.
            let bg = d.add_layer(None, "bg", LayerKind::Pixel).unwrap();
            let (w, h) = d.canvas_size();
            let a = if r.below(2) == 0 { 255 } else { 180 };
            d.pixels_mut(bg)
                .unwrap()
                .fill_rect(0, 0, w, h, [200, 180, 150, a]);
        }
        let mut groups: Vec<LayerId> = Vec::new();
        for n in 0..40 {
            let parent = if !groups.is_empty() && r.below(3) == 0 {
                Some(groups[r.below(groups.len() as u32) as usize])
            } else {
                None
            };
            let id = match r.below(20) {
                0 => {
                    let g = d
                        .add_layer(parent, format!("g{n}"), LayerKind::Group)
                        .unwrap();
                    if r.below(6) == 0 {
                        d.layer_mut(g).unwrap().group_mode = nvp_core::GroupMode::Maximum;
                    }
                    groups.push(g);
                    g
                }
                1 => d
                    .add_adjustment_layer(parent, "adj", Adjustment::Invert)
                    .unwrap(),
                2 if r.below(3) == 0 => d
                    .add_filter_layer(parent, "blur", Filter::GaussianBlur { radius: 2.0 })
                    .unwrap(),
                3 if r.below(3) == 0 => d
                    .add_fill_layer(
                        parent,
                        "fill",
                        FillData::Solid {
                            color: [0.2, 0.5, 0.9],
                            alpha: 0.3,
                        },
                    )
                    .unwrap(),
                _ => {
                    let id = d
                        .add_layer(parent, format!("p{n}"), LayerKind::Pixel)
                        .unwrap();
                    for _ in 0..1 + r.below(2) {
                        blob(&mut d, id, &mut r, float);
                    }
                    if r.below(3) == 0 {
                        // Drawn content: edges mixed on encoded values.
                        d.replace_vector(id, Some(VectorData::default())).unwrap();
                    }
                    id
                }
            };
            let modes = BlendMode::ALL;
            let l = d.layer_mut(id).unwrap();
            if r.below(3) == 0 {
                l.blend = modes[r.below(modes.len() as u32) as usize];
            }
            if r.below(3) == 0 {
                l.opacity = r.unit();
            }
            if r.below(6) == 0 {
                l.clipped = true;
            }
            match r.below(8) {
                0 => {
                    l.transform =
                        Transform::translate(r.below(60) as f32 - 30.0, r.below(40) as f32);
                }
                1 => l.transform = Transform::translate(r.unit() * 20.0, r.unit() * 9.0),
                2 => {
                    l.transform = Transform::rotate_about(r.unit() * 90.0, (150.0, 100.0))
                        .then(Transform::scale_about(0.5 + r.unit(), 1.3, (10.0, 10.0)));
                }
                _ => {}
            }
            if r.below(7) == 0 {
                l.blend_if = Some(BlendIf {
                    this: [10.0, 60.0, 200.0, 250.0],
                    under: [0.0, 30.0, 255.0, 255.0],
                });
            }
            if r.below(6) == 0 {
                let (w, h) = d.canvas_size();
                let mut m = LayerMask::reveal_all(w, h);
                for x in 0..w.min(256) {
                    m.tile_for_edit((0, 0))[x as usize * 211 % 65536] = (x % 255) as u8;
                }
                let _ = d.set_mask(id, Some(m));
            }
        }
        d
    }

    #[test]
    fn working_on_bounding_boxes_gives_the_full_canvas_result_bit_for_bit() {
        for seed in 0..60u64 {
            for depth in [
                nvp_core::Depth::U8,
                nvp_core::Depth::U16,
                nvp_core::Depth::F32,
            ] {
                for space in BlendSpace::ALL {
                    let mut d = random_document(seed * 7 + 3, depth);
                    let mut setup = d.colour().clone();
                    setup.blend = space;
                    d.set_colour(setup);
                    let new = composite_document(&d);
                    let old = crate::composite_reference::composite_document(&d);
                    let (nb, ob) = (bits(&new), bits(&old));
                    if let Some(i) = nb.iter().zip(&ob).position(|(a, b)| a != b) {
                        let (w, _) = d.canvas_size();
                        panic!(
                            "seed {seed} {depth:?} {space:?}: pixel ({}, {}) {:?} vs {:?}",
                            i % w as usize,
                            i / w as usize,
                            new[i],
                            old[i]
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn layer_rectangles_hold_everything_a_layer_shows() {
        let mut r = Lcg(99);
        for _ in 0..200 {
            let mut d = Document::new(280, 190, 72.0);
            let id = d.add_layer(None, "p", LayerKind::Pixel).unwrap();
            blob(&mut d, id, &mut r, false);
            let t = match r.below(4) {
                0 => Transform::translate(r.below(300) as f32 - 150.0, r.below(200) as f32 - 100.0),
                1 => Transform::translate(r.unit() * 50.0 - 25.0, r.unit() * 30.0),
                2 => Transform::rotate_about(r.unit() * 360.0, (140.0, 95.0)),
                _ => Transform::scale_about(0.2 + 3.0 * r.unit(), 0.3 + r.unit(), (100.0, 50.0)),
            };
            let img = d.pixels(id).unwrap();
            let full = pixel_layer(img, t, 280, 190, Vec::new());
            let rect = layer_rect(img, t, 280, 190);
            let part = pixel_layer_in(img, t, 280, rect, Vec::new(), BlendSpace::Linear);
            for (i, px) in full.iter().enumerate() {
                let (x, y) = ((i % 280) as u32, (i / 280) as u32);
                if rect.contains(x, y) {
                    let j = (y - rect.y0) as usize * rect.width() + (x - rect.x0) as usize;
                    assert_eq!(px.map(f32::to_bits), part[j].map(f32::to_bits));
                } else {
                    assert_eq!(*px, [0.0; 4], "({x}, {y}) outside {rect:?} under {t:?}");
                }
            }
        }
    }

    #[test]
    fn many_small_layers_over_a_big_canvas_match_the_full_canvas_compositor() {
        // Like an imported drawing: a background, then hundreds of small shapes, some in groups.
        let mut r = Lcg(5);
        let mut d = Document::new(1200, 700, 72.0);
        let bg = d.add_layer(None, "bg", LayerKind::Pixel).unwrap();
        d.pixels_mut(bg)
            .unwrap()
            .fill_rect(0, 0, 1200, 700, [10, 30, 60, 255]);
        let g = d.add_layer(None, "g", LayerKind::Group).unwrap();
        for n in 0..300 {
            let parent = (n % 2 == 0).then_some(g);
            let id = d
                .add_layer(parent, format!("s{n}"), LayerKind::Pixel)
                .unwrap();
            blob(&mut d, id, &mut r, false);
            if n % 3 == 0 {
                d.replace_vector(id, Some(nvp_core::VectorData::default()))
                    .unwrap();
            }
            if n % 7 == 0 {
                d.layer_mut(id).unwrap().opacity = 0.6;
            }
        }
        let new = composite_document(&d);
        let old = crate::composite_reference::composite_document(&d);
        assert!(bits(&new) == bits(&old), "the pictures differ");
    }

    /// `composite_document` with plain groups drawn as pictures of their own.
    fn with_closed_groups(d: &Document) -> Vec<[f32; 4]> {
        OPEN_GROUPS.with(|o| o.set(false));
        let out = composite_document(d);
        OPEN_GROUPS.with(|o| o.set(true));
        out
    }

    #[test]
    fn plain_groups_drawn_straight_onto_the_backdrop_look_like_groups_of_their_own() {
        let mut opened = 0;
        for seed in 0..40u64 {
            for depth in [
                nvp_core::Depth::U8,
                nvp_core::Depth::U16,
                nvp_core::Depth::F32,
            ] {
                for space in BlendSpace::ALL {
                    let mut r = Lcg(seed * 31 + 1);
                    let mut d = Document::new(220, 150, 72.0);
                    d.set_depth(depth);
                    let mut setup = d.colour().clone();
                    setup.blend = space;
                    d.set_colour(setup);
                    let bg = d.add_layer(None, "bg", LayerKind::Pixel).unwrap();
                    blob(&mut d, bg, &mut r, depth == nvp_core::Depth::F32);
                    // Groups like a placed SVG file (drawn shapes), groups of pixel layers
                    // with opacity and masks, and nested ones.
                    for g in 0..4 {
                        let parent = (g == 3).then(|| d.roots()[d.roots().len() - 1]);
                        let group = d
                            .add_layer(parent, format!("g{g}"), LayerKind::Group)
                            .unwrap();
                        let drawn = g % 2 == 0;
                        for n in 0..(2 + r.below(5)) {
                            let id = d
                                .add_layer(Some(group), format!("s{n}"), LayerKind::Pixel)
                                .unwrap();
                            blob(&mut d, id, &mut r, depth == nvp_core::Depth::F32);
                            if drawn {
                                d.replace_vector(id, Some(nvp_core::VectorData::default()))
                                    .unwrap();
                            } else if r.below(3) == 0 {
                                d.layer_mut(id).unwrap().opacity = 0.2 + r.unit() * 0.7;
                            }
                            if r.below(4) == 0 {
                                d.layer_mut(id).unwrap().transform =
                                    Transform::rotate_about(r.unit() * 40.0, (100.0, 70.0));
                            }
                        }
                        if r.below(3) == 0 {
                            d.layer_mut(group).unwrap().transform =
                                Transform::translate(r.unit() * 9.0, r.below(5) as f32);
                        }
                        if d.passes_through(group) {
                            opened += 1;
                        }
                    }
                    let open = composite_document(&d);
                    let closed = with_closed_groups(&d);
                    // The reference opens them too (and still agrees bit for bit).
                    let reference = crate::composite_reference::composite_document(&d);
                    assert!(
                        bits(&open) == bits(&reference),
                        "seed {seed}: reference differs"
                    );
                    for (i, (a, b)) in open.iter().zip(&closed).enumerate() {
                        let tol = 2e-5 * b.iter().fold(1.0f32, |m, v| m.max(v.abs()));
                        assert!(
                            a.iter().zip(b).all(|(x, y)| (x - y).abs() <= tol),
                            "seed {seed} {depth:?} {space:?} pixel {i}: {a:?} vs {b:?}"
                        );
                    }
                }
            }
        }
        assert!(opened > 200, "only {opened} groups were opened");
    }

    #[test]
    fn a_watched_composite_counts_its_layers_and_stops_when_cancelled() {
        let mut d = doc_with(&[
            ([255, 0, 0, 255], BlendMode::Normal, 1.0),
            ([0, 0, 255, 128], BlendMode::Multiply, 0.5),
        ]);
        let g = d.add_layer(None, "g", LayerKind::Group).unwrap();
        let inner = d.add_layer(Some(g), "in", LayerKind::Pixel).unwrap();
        d.pixels_mut(inner)
            .unwrap()
            .fill_rect(1, 1, 2, 2, [0, 255, 0, 255]);
        let hidden = d.add_layer(None, "hidden", LayerKind::Pixel).unwrap();
        d.layer_mut(hidden).unwrap().visible = false;
        let watch = Watch::new();
        let out = composite_document_watched(&d, &watch).unwrap();
        assert_eq!(out, composite_document(&d), "the same picture");
        assert_eq!(
            watch.progress(),
            (4, 4),
            "two layers, a group and its child"
        );

        let stopped = Watch::new();
        stopped.cancel();
        assert!(composite_document_watched(&d, &stopped).is_none());
        assert_eq!(stopped.progress().0, 0, "nothing was drawn");
    }

    #[test]
    fn empty_document_is_transparent() {
        let d = Document::new(3, 2, 72.0);
        let out = composite_document(&d);
        assert_eq!(out.len(), 6);
        assert!(out.iter().all(|p| *p == [0.0; 4]));
    }

    #[test]
    fn opaque_normal_layer_covers_the_one_below() {
        let d = doc_with(&[
            ([255, 0, 0, 255], BlendMode::Normal, 1.0),
            ([0, 0, 255, 255], BlendMode::Normal, 1.0),
        ]);
        assert_eq!(composite_document(&d)[0], [0.0, 0.0, 1.0, 1.0]);
    }

    #[test]
    fn hidden_layers_are_skipped() {
        let mut d = doc_with(&[([255, 0, 0, 255], BlendMode::Normal, 1.0)]);
        let id = d.roots()[0];
        d.layer_mut(id).unwrap().visible = false;
        assert_eq!(composite_document(&d)[0], [0.0; 4]);
    }

    #[test]
    fn masks_hide_parts_of_layers_and_groups_and_can_be_disabled() {
        use nvp_core::LayerMask;
        let mut d = Document::new(4, 1, 72.0);
        let p = d.add_layer(None, "p", LayerKind::Pixel).unwrap();
        d.pixels_mut(p)
            .unwrap()
            .fill_rect(0, 0, 4, 1, [255, 0, 0, 255]);
        let mut m = LayerMask::reveal_all(4, 1);
        m.tile_for_edit((0, 0))[1] = 0;
        m.tile_for_edit((0, 0))[2] = 128;
        d.set_mask(p, Some(m)).unwrap();

        let alpha = |d: &Document| {
            composite_document(d)
                .iter()
                .map(|p| p[3])
                .collect::<Vec<_>>()
        };
        let a = alpha(&d);
        assert_eq!(a[1], 0.0);
        assert!((a[2] - 128.0 / 255.0).abs() < 1e-6);
        assert_eq!((a[0], a[3]), (1.0, 1.0));

        d.layer_mut(p).unwrap().mask_enabled = false;
        assert_eq!(alpha(&d), vec![1.0; 4]);
        d.layer_mut(p).unwrap().mask_enabled = true;

        // A "hide all" mask on a group hides the group's whole content.
        let g = d.add_layer(None, "g", LayerKind::Group).unwrap();
        let q = d.add_layer(Some(g), "q", LayerKind::Pixel).unwrap();
        d.pixels_mut(q)
            .unwrap()
            .fill_rect(0, 0, 4, 1, [0, 0, 255, 255]);
        d.set_mask(g, Some(LayerMask::hide_all(4, 1))).unwrap();
        assert_eq!(
            composite_document(&d)[0],
            [1.0, 0.0, 0.0, 1.0],
            "only the red layer shows"
        );
    }

    #[test]
    fn applying_a_mask_does_not_change_the_picture() {
        use nvp_core::{ApplyMask, History, LayerMask};
        let mut d = Document::new(300, 40, 72.0);
        let below = d.add_layer(None, "below", LayerKind::Pixel).unwrap();
        d.pixels_mut(below)
            .unwrap()
            .fill_rect(0, 0, 300, 40, [240, 240, 60, 255]);
        let p = d.add_layer(None, "p", LayerKind::Pixel).unwrap();
        d.pixels_mut(p)
            .unwrap()
            .fill_rect(0, 0, 300, 40, [30, 60, 220, 255]);
        let mut m = LayerMask::reveal_all(300, 40);
        for x in 0..300u32 {
            m.tile_for_edit((x / 256, 0))[(x % 256) as usize] = (x * 255 / 299) as u8;
        }
        d.set_mask(p, Some(m)).unwrap();
        d.layer_mut(p).unwrap().opacity = 0.9;

        let before = composite_document(&d);
        let mut h = History::new();
        h.execute(Box::new(ApplyMask::new(p)), &mut d).unwrap();
        assert!(d.mask(p).is_none());
        let after = composite_document(&d);
        for (i, (a, b)) in before.iter().zip(&after).enumerate() {
            for c in 0..4 {
                assert!(
                    (a[c] - b[c]).abs() < 2.0 / 255.0,
                    "pixel {i} channel {c}: {} vs {}",
                    a[c],
                    b[c]
                );
            }
        }
    }

    #[test]
    fn adjustment_layers_change_what_is_below_and_only_that() {
        use nvp_core::{Adjustment, LayerMask};
        let mut d = Document::new(4, 1, 72.0);
        let below = d.add_layer(None, "below", LayerKind::Pixel).unwrap();
        d.pixels_mut(below)
            .unwrap()
            .fill_rect(0, 0, 4, 1, [200, 100, 50, 255]);
        let inv = d
            .add_adjustment_layer(None, "invert", Adjustment::Invert)
            .unwrap();
        let above = d.add_layer(None, "above", LayerKind::Pixel).unwrap();
        d.pixels_mut(above)
            .unwrap()
            .fill_rect(3, 0, 1, 1, [10, 20, 30, 255]);

        let plain = {
            let mut e = Document::new(4, 1, 72.0);
            let l = e.add_layer(None, "below", LayerKind::Pixel).unwrap();
            e.pixels_mut(l)
                .unwrap()
                .fill_rect(0, 0, 4, 1, [200, 100, 50, 255]);
            composite_document(&e)[0]
        };
        let out = composite_document(&d);
        let inverted = Adjustment::Invert.apply([plain[0], plain[1], plain[2]]);
        assert!((out[0][0] - inverted[0]).abs() < 1e-5 && (out[0][2] - inverted[2]).abs() < 1e-5);
        assert_eq!(out[0][3], 1.0, "alpha is never touched");
        // A layer above the adjustment is not affected by it.
        assert_eq!(
            &out[3][..3],
            &nvp_color::rgba8_to_linear([10, 20, 30, 255])[..3]
        );

        // Half opacity mixes the corrected and the original colour (in linear light).
        d.layer_mut(inv).unwrap().opacity = 0.5;
        let half = composite_document(&d)[0];
        for c in 0..3 {
            assert!((half[c] - (plain[c] + (inverted[c] - plain[c]) * 0.5)).abs() < 1e-5);
        }

        // A mask limits the correction to the revealed part.
        d.layer_mut(inv).unwrap().opacity = 1.0;
        let mut m = LayerMask::hide_all(4, 1);
        m.tile_for_edit((0, 0))[1] = 255;
        d.set_mask(inv, Some(m)).unwrap();
        let masked = composite_document(&d);
        assert!(
            (masked[0][0] - plain[0]).abs() < 1e-6,
            "hidden part unchanged"
        );
        assert!(
            (masked[1][0] - inverted[0]).abs() < 1e-5,
            "revealed part corrected"
        );

        // Hidden adjustment layers do nothing; inside a group they only affect that group.
        d.layer_mut(inv).unwrap().visible = false;
        assert!((composite_document(&d)[1][0] - plain[0]).abs() < 1e-6);
        let g = d.add_layer(None, "g", LayerKind::Group).unwrap();
        d.add_adjustment_layer(Some(g), "inside", Adjustment::Invert)
            .unwrap();
        assert!(
            (composite_document(&d)[1][0] - plain[0]).abs() < 1e-6,
            "the group is empty: nothing below it inside"
        );
    }

    #[test]
    fn live_filter_layers_act_on_what_is_below_with_opacity_and_mask() {
        use nvp_core::{Filter, LayerMask};
        let mut d = Document::new(30, 5, 72.0);
        let below = d.add_layer(None, "below", LayerKind::Pixel).unwrap();
        d.pixels_mut(below)
            .unwrap()
            .fill_rect(0, 0, 15, 5, [255, 0, 0, 255]);
        let blur = d
            .add_filter_layer(None, "blur", Filter::GaussianBlur { radius: 3.0 })
            .unwrap();
        let above = d.add_layer(None, "above", LayerKind::Pixel).unwrap();
        d.pixels_mut(above)
            .unwrap()
            .fill_rect(0, 0, 2, 5, [0, 0, 255, 255]);

        let blurred = composite_document(&d);
        // The hard red/transparent edge became a soft one; alpha at the old edge is now partial.
        assert!(blurred[2 * 30 + 15][3] > 0.2 && blurred[2 * 30 + 15][3] < 0.8);
        // The layer above the filter is sharp.
        assert_eq!(
            blurred[2 * 30][..3],
            nvp_color::rgba8_to_linear([0, 0, 255, 255])[..3]
        );

        // Opacity 0 = no effect; the same as a plain document.
        d.layer_mut(blur).unwrap().opacity = 0.0;
        let none = composite_document(&d);
        assert_eq!(none[2 * 30 + 14][3], 1.0, "last red pixel is still opaque");
        assert_eq!(
            none[2 * 30 + 15][3],
            0.0,
            "and the pixel after it still empty"
        );

        // A mask that reveals only the left part: the right part stays unfiltered.
        d.layer_mut(blur).unwrap().opacity = 1.0;
        let mut m = LayerMask::hide_all(30, 5);
        for x in 0..10 {
            m.tile_for_edit((0, 0))[(2 * 256 + x) as usize] = 255;
        }
        d.set_mask(blur, Some(m)).unwrap();
        let masked = composite_document(&d);
        assert_eq!(masked[2 * 30 + 15][3], 0.0, "hidden part is not filtered");

        // An identity filter never changes anything.
        d.set_filter(blur, Filter::Pixelate { size: 1 }).unwrap();
        d.set_mask(blur, None).unwrap();
        assert_eq!(composite_document(&d)[2 * 30 + 15][3], 0.0);
    }

    fn doc_with_image(
        w: u32,
        h: u32,
        f: impl Fn(u32, u32) -> [u8; 4],
    ) -> (Document, nvp_core::LayerId) {
        let mut d = Document::new(w, h, 72.0);
        let l = d.add_layer(None, "p", LayerKind::Pixel).unwrap();
        for y in 0..h {
            for x in 0..w {
                d.pixels_mut(l).unwrap().set_pixel(x, y, f(x, y));
            }
        }
        (d, l)
    }

    #[test]
    fn whole_pixel_moves_shift_the_picture_exactly() {
        let (mut d, l) = doc_with_image(8, 6, |x, y| [(x * 30) as u8, (y * 40) as u8, 7, 255]);
        let plain = composite_document(&d);
        d.layer_mut(l).unwrap().transform = Transform::translate(3.0, -2.0);
        let moved = composite_document(&d);
        for y in 0..6usize {
            for x in 0..8usize {
                let (sx, sy) = (x as i64 - 3, y as i64 + 2);
                let expected = if (0..8).contains(&sx) && (0..6).contains(&sy) {
                    plain[sy as usize * 8 + sx as usize]
                } else {
                    [0.0; 4]
                };
                assert_eq!(moved[y * 8 + x], expected, "({x},{y})");
            }
        }
    }

    #[test]
    fn a_quarter_turn_permutes_pixels_and_a_flip_mirrors_them() {
        let (mut d, l) = doc_with_image(8, 8, |x, y| [(x * 30) as u8, (y * 30) as u8, 0, 255]);
        let plain = composite_document(&d);
        // Clockwise quarter turn about the canvas centre: the pixel at (x, y) goes to (7-y, x).
        d.layer_mut(l).unwrap().transform = Transform::rotate_about(90.0, (4.0, 4.0));
        let turned = composite_document(&d);
        for y in 0..8usize {
            for x in 0..8usize {
                let got = turned[x * 8 + (7 - y)];
                let want = plain[y * 8 + x];
                assert!(
                    (0..4).all(|c| (got[c] - want[c]).abs() < 1e-3),
                    "({x},{y}): {got:?} vs {want:?}"
                );
            }
        }
        // Mirror left-right about the centre.
        d.layer_mut(l).unwrap().transform = Transform::scale_about(-1.0, 1.0, (4.0, 4.0));
        let mirrored = composite_document(&d);
        for y in 0..8usize {
            for x in 0..8usize {
                let (got, want) = (mirrored[y * 8 + (7 - x)], plain[y * 8 + x]);
                assert!((0..4).all(|c| (got[c] - want[c]).abs() < 1e-3), "({x},{y})");
            }
        }
    }

    #[test]
    fn scaling_interpolates_and_keeps_transparent_edges_clean() {
        // A 2x2 opaque red block scaled up 4x about the origin covers canvas 0..8. Its border
        // fades out over one source pixel, and the fade stays red: only alpha falls.
        let mut d = Document::new(16, 16, 72.0);
        let l = d.add_layer(None, "p", LayerKind::Pixel).unwrap();
        d.pixels_mut(l)
            .unwrap()
            .fill_rect(0, 0, 2, 2, [255, 0, 0, 255]);
        d.layer_mut(l).unwrap().transform = Transform::scale_about(4.0, 4.0, (0.0, 0.0));
        let out = composite_document(&d);
        let at = |x: usize, y: usize| out[y * 16 + x];
        assert_eq!(at(4, 4)[3], 1.0, "inside the block");
        let edge = at(8, 4); // s.x = 1.625: 37.5 % opaque pixel, 62.5 % empty
        assert!((edge[3] - 0.375).abs() < 1e-4, "soft edge: {edge:?}");
        assert!(
            edge[0] > 0.9999 && edge[1] < 1e-5 && edge[2] < 1e-5,
            "still pure red: {edge:?}"
        );
        assert_eq!(at(11, 4)[3], 0.0, "beyond the fade");
        assert_eq!(at(4, 12)[3], 0.0);
    }

    #[test]
    fn group_transforms_move_their_children_and_masks_follow_their_layers() {
        use nvp_core::LayerMask;
        let mut d = Document::new(10, 4, 72.0);
        let g = d.add_layer(None, "g", LayerKind::Group).unwrap();
        let p = d.add_layer(Some(g), "p", LayerKind::Pixel).unwrap();
        d.pixels_mut(p)
            .unwrap()
            .fill_rect(0, 0, 3, 4, [0, 200, 0, 255]);
        d.layer_mut(g).unwrap().transform = Transform::translate(5.0, 0.0);
        let out = composite_document(&d);
        assert_eq!(out[0][3], 0.0);
        assert_eq!(out[5][3], 1.0, "first column of the child is now at x = 5");
        assert_eq!(out[8][3], 0.0);

        // A mask hiding layer column 1: after the move it hides canvas column 1 + 5 = 6.
        let mut m = LayerMask::reveal_all(10, 4);
        for y in 0..4 {
            m.tile_for_edit((0, 0))[y * 256 + 1] = 0;
        }
        d.set_mask(p, Some(m)).unwrap();
        let out = composite_document(&d);
        assert_eq!((out[5][3], out[6][3], out[7][3]), (1.0, 0.0, 1.0));

        // Rotated with a mask: still consistent (the mask value and the pixel come from the
        // same spot in the layer).
        d.layer_mut(g).unwrap().transform =
            Transform::translate(5.0, 0.0).then(Transform::rotate_about(0.0, (0.0, 0.0)));
        assert_eq!(composite_document(&d)[6][3], 0.0);
    }

    #[test]
    fn group_opacity_applies_to_the_group_as_a_whole() {
        // Two opaque layers in a half-transparent group: the lower one must NOT shine through.
        let mut d = Document::new(2, 2, 72.0);
        let g = d.add_layer(None, "g", LayerKind::Group).unwrap();
        d.layer_mut(g).unwrap().opacity = 0.5;
        for color in [[255, 0, 0, 255], [0, 0, 255, 255]] {
            let p = d.add_layer(Some(g), "p", LayerKind::Pixel).unwrap();
            d.pixels_mut(p).unwrap().fill_rect(0, 0, 2, 2, color);
        }
        let px = composite_document(&d)[0];
        assert_eq!(px, [0.0, 0.0, 1.0, 0.5]);
    }

    #[test]
    fn a_clipped_layer_only_shows_where_its_base_has_pixels() {
        let mut d = Document::new(8, 4, 72.0);
        let base = d.add_layer(None, "base", LayerKind::Pixel).unwrap();
        d.pixels_mut(base)
            .unwrap()
            .fill_rect(0, 0, 4, 4, [255, 0, 0, 255]);
        let top = d.add_layer(None, "top", LayerKind::Pixel).unwrap();
        d.pixels_mut(top)
            .unwrap()
            .fill_rect(0, 0, 8, 4, [0, 0, 255, 255]);
        let free = composite_document(&d);
        assert_eq!(free[7][3], 1.0, "unclipped: blue covers all");
        d.layer_mut(top).unwrap().clipped = true;
        let clipped = composite_document(&d);
        assert_eq!(clipped[7], [0.0; 4], "outside the base: nothing");
        assert_eq!(clipped[0], free[0], "inside the base: same as unclipped");
        // Base opacity fades the whole clip group, and Multiply works against the base.
        d.layer_mut(base).unwrap().opacity = 0.5;
        d.layer_mut(top).unwrap().blend = nvp_core::BlendMode::Multiply;
        let out = composite_document(&d);
        assert!((out[0][3] - 0.5).abs() < 1e-6);
        assert_eq!(out[0][0], 0.0, "red x blue = black");
        assert_eq!(out[7][3], 0.0);
        // Hiding the base hides what is clipped to it; asking for the clipped layer alone
        // draws it unclipped.
        let alone = composite_layers(&d, &[top]);
        assert_eq!(alone[7][3], 1.0);
        d.layer_mut(base).unwrap().visible = false;
        assert!(composite_document(&d).iter().all(|p| p[3] == 0.0));
        // The lowest layer cannot be clipped.
        let mut e = Document::new(2, 1, 72.0);
        let only = e.add_layer(None, "only", LayerKind::Pixel).unwrap();
        e.pixels_mut(only)
            .unwrap()
            .fill_rect(0, 0, 2, 1, [9, 9, 9, 255]);
        e.layer_mut(only).unwrap().clipped = true;
        assert_eq!(composite_document(&e)[0][3], 1.0);
    }

    #[test]
    fn a_clipped_adjustment_only_changes_its_base() {
        let mut d = Document::new(8, 2, 72.0);
        let under = d.add_layer(None, "under", LayerKind::Pixel).unwrap();
        d.pixels_mut(under)
            .unwrap()
            .fill_rect(0, 0, 8, 2, [100, 100, 100, 255]);
        let base = d.add_layer(None, "base", LayerKind::Pixel).unwrap();
        d.pixels_mut(base)
            .unwrap()
            .fill_rect(0, 0, 4, 2, [100, 100, 100, 255]);
        let inv = d
            .add_adjustment_layer(None, "inv", nvp_core::Adjustment::Invert)
            .unwrap();
        let plain = composite_document(&d);
        assert_ne!(plain[7], [0.0; 4]);
        d.layer_mut(inv).unwrap().clipped = true;
        let out = composite_document(&d);
        // Left half: the base is inverted; right half: the layer below shows through unchanged.
        assert!(out[0][0] > 0.3, "inverted grey");
        assert_eq!(out[7], composite_layers(&d, &[under])[7]);
    }

    #[test]
    fn blend_ranges_hide_bright_or_dark_parts_of_the_layer_or_of_what_is_below() {
        use nvp_core::BlendIf;
        let mut d = Document::new(8, 1, 72.0);
        let under = d.add_layer(None, "under", LayerKind::Pixel).unwrap();
        // The backdrop is dark on the left half, light on the right half.
        for x in 0..8u32 {
            let v = if x < 4 { 20 } else { 230 };
            d.pixels_mut(under).unwrap().set_pixel(x, 0, [v, v, v, 255]);
        }
        let top = d.add_layer(None, "top", LayerKind::Pixel).unwrap();
        // The layer itself goes from dark to light across the row.
        for x in 0..8u32 {
            let v = (x * 36) as u8;
            d.pixels_mut(top).unwrap().set_pixel(x, 0, [v, v, v, 255]);
        }
        let plain = composite_document(&d);
        // Hide the layer's light end: red above 150 fades out completely by 200.
        d.layer_mut(top).unwrap().blend_if = Some(BlendIf {
            this: [0.0, 0.0, 60.0, 120.0],
            under: [0.0, 0.0, 255.0, 255.0],
        });
        let out = composite_document(&d);
        let backdrop = composite_layers(&d, &[under]);
        assert_eq!(out[0], plain[0], "dark pixels are as before");
        assert_eq!(
            out[7], backdrop[7],
            "the brightest pixel of the layer is gone"
        );
        // Only show where the backdrop is dark.
        d.layer_mut(top).unwrap().blend_if = Some(BlendIf {
            this: [0.0, 0.0, 255.0, 255.0],
            under: [0.0, 0.0, 100.0, 150.0],
        });
        let out = composite_document(&d);
        assert_eq!(out[2], plain[2], "over the dark backdrop the layer shows");
        assert_eq!(out[6], backdrop[6], "over the light backdrop it does not");
    }

    #[test]
    fn fill_opacity_fades_the_pixels_but_not_the_styles() {
        use nvp_core::{LayerEffects, OuterGlow};
        let mut d = Document::new(40, 40, 72.0);
        let id = d.add_layer(None, "shape", LayerKind::Pixel).unwrap();
        d.pixels_mut(id)
            .unwrap()
            .fill_rect(15, 15, 10, 10, [255, 0, 0, 255]);
        // Without effects fill opacity is just opacity.
        d.layer_mut(id).unwrap().fill_opacity = 0.5;
        let half = composite_document(&d);
        assert!((half[20 * 40 + 20][3] - 0.5).abs() < 1e-6);
        // With a glow: the shape fades, the glow outside stays as strong as at full fill.
        let glow = LayerEffects {
            outer_glow: Some(OuterGlow {
                color: [0.0, 1.0, 0.0],
                opacity: 1.0,
                size: 3.0,
                spread: 1.0,
            }),
            ..Default::default()
        };
        d.set_effects(id, Some(glow)).unwrap();
        d.layer_mut(id).unwrap().fill_opacity = 1.0;
        let full = composite_document(&d);
        d.layer_mut(id).unwrap().fill_opacity = 0.5;
        let faded = composite_document(&d);
        let (inside, outside) = (20 * 40 + 20, 20 * 40 + 27);
        assert!(
            (faded[inside][3] - 0.5).abs() < 1e-5,
            "the shape is half there"
        );
        assert!(faded[outside][3] > 0.2, "the glow shows");
        assert!(
            (faded[outside][3] - full[outside][3]).abs() < 1e-5,
            "the glow outside is not faded"
        );
        // At fill 0 only the glow is left: nothing inside, the glow around.
        d.layer_mut(id).unwrap().fill_opacity = 0.0;
        let none = composite_document(&d);
        assert!(none[inside][3] < 1e-5);
        assert!(none[outside][3] > 0.2);
    }

    #[test]
    fn a_clipped_layer_with_effects_still_clips() {
        use nvp_core::{LayerEffects, OuterGlow};
        let mut d = Document::new(30, 10, 72.0);
        let base = d.add_layer(None, "base", LayerKind::Pixel).unwrap();
        d.pixels_mut(base)
            .unwrap()
            .fill_rect(0, 0, 10, 10, [0, 0, 255, 255]);
        let top = d.add_layer(None, "top", LayerKind::Pixel).unwrap();
        d.pixels_mut(top)
            .unwrap()
            .fill_rect(0, 0, 30, 10, [255, 255, 0, 255]);
        d.layer_mut(top).unwrap().clipped = true;
        d.set_effects(
            top,
            Some(LayerEffects {
                outer_glow: Some(OuterGlow::standard()),
                ..Default::default()
            }),
        )
        .unwrap();
        let out = composite_document(&d);
        assert_eq!(out[5][3], 1.0, "inside the base");
        assert_eq!(out[25], [0.0; 4], "outside the base nothing shows");
    }

    #[test]
    fn baking_a_shrunk_checker_averages_in_the_documents_blend_space() {
        use nvp_core::{Depth, Resampler};
        for depth in [Depth::U8, Depth::U16] {
            let mut img = TiledImage::new(16, 16);
            img.set_depth(depth);
            for y in 0..16 {
                for x in 0..16 {
                    let v = if (x + y) % 2 == 0 { 255 } else { 0 };
                    img.set_pixel(x, y, [v, v, v, 255]);
                }
            }
            let half = Transform::scale_about(0.5, 0.5, (0.0, 0.0));
            for how in [Resampler::Auto, Resampler::Bicubic, Resampler::Lanczos] {
                let lin = bake_transform_with_in(&img, half, 8, 8, how, BlendSpace::Linear);
                let enc = bake_transform_with_in(&img, half, 8, 8, how, BlendSpace::Srgb);
                assert_eq!(lin.pixel(3, 3)[0], 188, "{depth:?} {how:?} linear");
                let e = enc.pixel(3, 3)[0];
                assert!((127..=128).contains(&e), "{depth:?} {how:?} srgb {e}");
                // The linear space is the old function, pixel for pixel.
                let old = bake_transform_with(&img, half, 8, 8, how);
                assert_eq!(lin.pixel(3, 3), old.pixel(3, 3));
                assert_eq!(enc.depth(), depth);
            }
        }
        // A whole-pixel move in sRGB mode gives the stored codes back exactly (8 and 16 bit).
        let mut img = TiledImage::new(8, 8);
        img.set_depth(Depth::U16);
        img.set_pixel16(2, 3, [1234, 40000, 65535, 32768]);
        let moved = bake_transform_in(&img, Transform::translate(1.0, 1.0), 8, 8, BlendSpace::Srgb);
        assert_eq!(moved.pixel16(3, 4), [1234, 40000, 65535, 32768]);
        // A float picture always works in linear light.
        let mut f = TiledImage::new(4, 4);
        f.set_depth(Depth::F32);
        f.set_pixel_f32(0, 0, [2.0, 0.0, 0.0, 1.0]);
        f.set_pixel_f32(1, 0, [0.0, 0.0, 0.0, 1.0]);
        f.set_pixel_f32(0, 1, [2.0, 0.0, 0.0, 1.0]);
        f.set_pixel_f32(1, 1, [0.0, 0.0, 0.0, 1.0]);
        let s = Transform::scale_about(0.5, 0.5, (0.0, 0.0));
        assert_eq!(
            bake_transform_in(&f, s, 2, 2, BlendSpace::Srgb).pixel_f32(0, 0),
            bake_transform(&f, s, 2, 2).pixel_f32(0, 0)
        );
    }

    #[test]
    fn baking_with_every_filter_keeps_the_shape_and_stays_in_range() {
        use nvp_core::Resampler;
        let mut img = TiledImage::new(40, 30);
        img.fill_rect(8, 6, 14, 10, [200, 60, 30, 255]);
        let t = Transform::rotate_about(20.0, (15.0, 11.0));
        let reference = bake_transform(&img, t, 40, 30);
        for how in Resampler::ALL {
            let b = bake_transform_with(&img, t, 40, 30, how);
            // The middle of the rectangle is still the colour, the far corner still empty.
            let mid = b.pixel(15, 11);
            assert!(
                mid[0] > 190 && mid[3] == 255,
                "{how:?}: the middle is {mid:?}"
            );
            assert_eq!(b.pixel(39, 29)[3], 0, "{how:?}");
            // And it covers about the same area as the bilinear one.
            let area = |i: &TiledImage| {
                (0..30u32)
                    .flat_map(|y| (0..40u32).map(move |x| (x, y)))
                    .map(|(x, y)| i64::from(i.pixel(x, y)[3]))
                    .sum::<i64>()
            };
            let (a, r) = (area(&b), area(&reference));
            assert!(
                ((a - r) as f64).abs() / (r as f64) < 0.1,
                "{how:?}: {a} vs {r}"
            );
        }
        // A move by whole pixels is exact whatever the filter.
        let shifted = Transform::translate(3.0, 2.0);
        let exact = bake_transform_with(&img, shifted, 40, 30, Resampler::Lanczos);
        assert_eq!(exact.pixel(12, 9), [200, 60, 30, 255]);
        // Shrinking widens the kernel: a half-size copy of a solid block stays solid inside.
        let half = Transform::scale_about(0.5, 0.5, (0.0, 0.0));
        let small = bake_transform_with(&img, half, 40, 30, Resampler::Lanczos);
        assert!(small.pixel(7, 5)[3] > 240);
        // A float layer keeps values above white when baked, and the depth.
        let mut hdr = TiledImage::new(40, 30);
        hdr.set_depth(nvp_core::Depth::F32);
        for y in 0..30 {
            for x in 0..40 {
                hdr.set_pixel_f32(x, y, [4.0, 2.0, 1.0, 1.0]);
            }
        }
        let rot = Transform::rotate_about(10.0, (20.0, 15.0));
        for baked in [
            bake_transform(&hdr, rot, 40, 30),
            bake_transform_with(&hdr, rot, 40, 30, Resampler::Bicubic),
        ] {
            assert_eq!(baked.depth(), nvp_core::Depth::F32);
            assert!((baked.pixel_f32(20, 15)[0] - 4.0).abs() < 1e-3);
        }
    }

    #[test]
    fn baking_a_transform_keeps_the_picture() {
        let mut d = Document::new(40, 30, 72.0);
        let id = d.add_layer(None, "p", LayerKind::Pixel).unwrap();
        d.pixels_mut(id)
            .unwrap()
            .fill_rect(8, 6, 14, 10, [200, 60, 30, 255]);
        let t = Transform::rotate_about(20.0, (15.0, 11.0));
        d.layer_mut(id).unwrap().transform = t;
        let before = composite_document(&d);

        let baked = bake_transform(d.pixels(id).unwrap(), t, 40, 30);
        *d.pixels_mut(id).unwrap() = baked;
        d.layer_mut(id).unwrap().transform = Transform::IDENTITY;
        let after = composite_document(&d);

        let worst = before
            .iter()
            .zip(&after)
            .flat_map(|(a, b)| (0..4).map(move |c| (a[c] - b[c]).abs()))
            .fold(0.0f32, f32::max);
        assert!(worst < 0.01, "baking changed the picture by {worst}");
    }

    #[test]
    fn applying_a_filter_for_good_matches_the_live_filter_layer() {
        use nvp_core::Filter;
        let build = || {
            let mut d = Document::new(24, 18, 72.0);
            let id = d.add_layer(None, "p", LayerKind::Pixel).unwrap();
            let img = d.pixels_mut(id).unwrap();
            for y in 0..18 {
                for x in 0..24 {
                    let on = (x / 3 + y / 3) % 2 == 0;
                    img.set_pixel(
                        x,
                        y,
                        if on {
                            [230, 40, 20, 255]
                        } else {
                            [20, 60, 200, 200]
                        },
                    );
                }
            }
            (d, id)
        };
        for filter in [
            Filter::GaussianBlur { radius: 2.0 },
            Filter::Pixelate { size: 4 },
            Filter::Vignette {
                amount: 0.6,
                radius: 0.5,
                softness: 0.5,
            },
        ] {
            let (mut live, _) = build();
            live.add_filter_layer(None, "f", filter).unwrap();
            let expected = composite_document(&live);

            let (mut baked, id) = build();
            let mut rec = nvp_core::StrokeRecorder::new(id);
            let img = baked.pixels_mut(id).unwrap();
            crate::filter::filter_pixels(img, &mut rec, &filter, None);
            assert!(rec.finish(baked.pixels(id).unwrap()).is_some());
            let got = composite_document(&baked);

            let worst = expected
                .iter()
                .zip(&got)
                .flat_map(|(a, b)| (0..4).map(move |c| (a[c] - b[c]).abs()))
                .fold(0.0f32, f32::max);
            assert!(worst < 0.012, "{filter:?}: differs by {worst}");
        }
    }

    #[test]
    fn a_selection_limits_a_filter_with_soft_edges() {
        use nvp_core::{Filter, TiledMask};
        let mut d = Document::new(20, 10, 72.0);
        let id = d.add_layer(None, "p", LayerKind::Pixel).unwrap();
        let img = d.pixels_mut(id).unwrap();
        for y in 0..10 {
            for x in 0..20 {
                img.set_pixel(
                    x,
                    y,
                    if x % 2 == 0 {
                        [255, 255, 255, 255]
                    } else {
                        [0, 0, 0, 255]
                    },
                );
            }
        }
        let before: Vec<_> = (0..20).map(|x| d.pixels(id).unwrap().pixel(x, 5)).collect();
        let sel = TiledMask::rect(20, 10, 0, 0, 10, 10);
        let mut rec = nvp_core::StrokeRecorder::new(id);
        let img = d.pixels_mut(id).unwrap();
        crate::filter::filter_pixels(
            img,
            &mut rec,
            &Filter::GaussianBlur { radius: 1.5 },
            Some(&sel),
        );
        let after: Vec<_> = (0..20).map(|x| d.pixels(id).unwrap().pixel(x, 5)).collect();
        assert_ne!(
            &after[2..8],
            &before[2..8],
            "inside the selection it is blurred"
        );
        assert_eq!(&after[10..], &before[10..], "outside it is untouched");
    }

    #[test]
    fn a_glow_on_a_layer_shows_around_its_shape_and_follows_its_blend_and_opacity() {
        use nvp_core::{LayerEffects, OuterGlow};
        let mut d = Document::new(60, 60, 72.0);
        let bg = d.add_layer(None, "bg", LayerKind::Pixel).unwrap();
        d.pixels_mut(bg)
            .unwrap()
            .fill_rect(0, 0, 60, 60, [0, 0, 0, 255]);
        let logo = d.add_layer(None, "logo", LayerKind::Pixel).unwrap();
        d.pixels_mut(logo)
            .unwrap()
            .fill_rect(25, 25, 10, 10, [0, 0, 255, 255]);
        let plain = composite_document(&d);
        d.set_effects(
            logo,
            Some(LayerEffects {
                outer_glow: Some(OuterGlow {
                    color: [1.0, 1.0, 0.0],
                    opacity: 1.0,
                    size: 4.0,
                    spread: 0.5,
                }),
                ..Default::default()
            }),
        )
        .unwrap();
        let glowing = composite_document(&d);
        let at = |v: &Vec<[f32; 4]>, x: usize, y: usize| v[y * 60 + x];
        // Inside the shape nothing changes; just outside it the black page lights up yellow.
        assert_eq!(at(&glowing, 30, 30), at(&plain, 30, 30));
        let near = at(&glowing, 37, 30);
        assert!(
            near[0] > 0.05 && near[1] > 0.05 && near[2] < near[0],
            "{near:?}"
        );
        assert_eq!(at(&plain, 37, 30)[0], 0.0);
        // The glow is part of the layer: half opacity halves it too.
        d.layer_mut(logo).unwrap().opacity = 0.5;
        let half = at(&composite_document(&d), 37, 30);
        assert!(
            half[0] < near[0] * 0.75 && half[0] > 0.0,
            "{half:?} vs {near:?}"
        );
        // Hiding the layer hides its glow.
        d.layer_mut(logo).unwrap().visible = false;
        assert_eq!(composite_document(&d), {
            let mut e = d.clone();
            e.set_effects(logo, None).unwrap();
            composite_document(&e)
        });
        // Drawing the layer alone (as export does) includes the glow.
        d.layer_mut(logo).unwrap().visible = true;
        d.layer_mut(logo).unwrap().opacity = 1.0;
        let alone = composite_layers(&d, &[logo]);
        assert!(alone[30 * 60 + 37][3] > 0.05);
    }
}
