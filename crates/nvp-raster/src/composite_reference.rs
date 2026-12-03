//! The compositor as it was before it learnt to work on each layer's bounding box: every layer
//! is drawn over the whole canvas. Kept, unchanged, as the answer key for
//! `composite::composite_document` (the two must agree bit for bit) and for timing comparisons.
//! Not used by the program.

use crate::composite::{bilinear_taps, layer_position, mask_at};
use crate::par::par_chunks;
use crate::space::SpaceExt;
use nvp_core::blend::blend_pixel;
use nvp_core::{BlendSpace, Document, LayerId, LayerKind, TiledImage, Transform};

/// `composite_document` drawn the old way: every layer over the whole canvas.
pub fn composite_document(doc: &Document) -> Vec<[f32; 4]> {
    let (w, h) = doc.canvas_size();
    let shown = doc.for_render();
    let sp = doc.blend_space();
    let mut out = render_list(&shown, shown.roots(), w, h, sp);
    crate::space::to_linear_all(sp, &mut out);
    out
}

/// A pixel layer seen through its transform, as linear straight-alpha pixels per canvas pixel.
/// Plain moves by whole pixels copy pixel for pixel; anything else is sampled bilinearly on
/// premultiplied colour, so transparent areas do not darken the edges.
///
/// `buf` is a spare buffer to reuse (its old content is ignored): a big canvas costs a lot to get
/// fresh memory for every layer.
fn pixel_layer(
    img: &TiledImage,
    eff: Transform,
    w: u32,
    h: u32,
    mut buf: Vec<[f32; 4]>,
    sp: BlendSpace,
) -> Vec<[f32; 4]> {
    if let Some((dx, dy)) = eff.integer_translation() {
        buf.clear();
        buf.resize((w as usize) * (h as usize), [0.0; 4]);
        let (dx, dy) = (i64::from(dx), i64::from(dy));
        let (iw, ih) = (i64::from(img.width()), i64::from(img.height()));
        let ts = i64::from(nvp_core::TILE_SIZE);
        let width = w as usize;
        // Row by row, one tile lookup per run of pixels in the same tile; tiles that do not
        // exist stay transparent.
        par_chunks(&mut buf, width, |first, chunk| {
            for (r, row) in chunk.chunks_mut(width).enumerate() {
                let y = (first / width + r) as i64;
                let sy = y - dy;
                if sy < 0 || sy >= ih {
                    continue;
                }
                let mut x = dx.max(0);
                let x_end = (iw + dx).min(i64::from(w));
                while x < x_end {
                    let sx = x - dx;
                    let run_end = (x + (ts - sx % ts)).min(x_end);
                    if let Some(tile) = img.tile(((sx / ts) as u32, (sy / ts) as u32)) {
                        let data = tile.data();
                        let base = ((sy % ts) * ts + sx % ts) as usize * 4;
                        let outs = row[x as usize..run_end as usize].iter_mut().enumerate();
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
        buf.clear();
        buf.resize((w as usize) * (h as usize), [0.0; 4]);
        return buf;
    };
    buf.clear();
    buf.resize((w as usize) * (h as usize), [0.0; 4]);
    let width = w as usize;
    par_chunks(&mut buf, width, |first, chunk| {
        for (j, out) in chunk.iter_mut().enumerate() {
            let (x, y) = ((first + j) % width, (first + j) / width);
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

fn render_list(doc: &Document, ids: &[LayerId], w: u32, h: u32, sp: BlendSpace) -> Vec<[f32; 4]> {
    render_onto(
        doc,
        ids,
        w,
        h,
        vec![[0.0f32; 4]; (w as usize) * (h as usize)],
        sp,
    )
}

/// A live group (see `nvp_core::livegroup`): each stacked child drawn alone, the pictures
/// combined pixel by pixel, then the group's adjustment and filter layers applied to that.
fn render_stack(doc: &Document, id: LayerId, w: u32, h: u32, sp: BlendSpace) -> Vec<[f32; 4]> {
    let Some(mode) = doc.layer(id).map(|l| l.group_mode) else {
        return vec![[0.0f32; 4]; (w as usize) * (h as usize)];
    };
    let (stacked, after) = doc.stack_members(id);
    let pictures: Vec<Vec<[f32; 4]>> = stacked
        .iter()
        .map(|&c| render_list(doc, &[c], w, h, sp))
        .collect();
    let combined = crate::stack::stack_combine(mode, &pictures, w, h);
    render_onto(doc, &after, w, h, combined, sp)
}

/// Composites `ids` (bottom first) onto `out`.
fn render_onto(
    doc: &Document,
    ids: &[LayerId],
    w: u32,
    h: u32,
    mut out: Vec<[f32; 4]>,
    sp: BlendSpace,
) -> Vec<[f32; 4]> {
    let mut spare: Vec<[f32; 4]> = Vec::new();
    // Plain groups open up as in `composite::render_onto` (the two agree bit for bit).
    let open = crate::composite::opens_groups();
    for step in doc.draw_steps(ids, &|_| open) {
        let nvp_core::DrawStep::Layer(id) = step else {
            continue;
        };
        let Some(layer) = doc.layer(id) else { continue };
        if !layer.visible {
            continue;
        }
        let src: Vec<[f32; 4]> = match layer.kind {
            LayerKind::Pixel => {
                let Some(shown) = crate::warp::display_image(doc, id) else {
                    continue;
                };
                pixel_layer(
                    shown.image(),
                    doc.display_transform(id),
                    w,
                    h,
                    std::mem::take(&mut spare),
                    sp,
                )
            }
            LayerKind::Group if layer.group_mode.is_live() => render_stack(doc, id, w, h, sp),
            LayerKind::Group => render_list(doc, &layer.children, w, h, sp),
            LayerKind::Fill => {
                let Some(fill) = doc.fill(id) else { continue };
                crate::fill_layer::fill_pixels_in(fill, w, h, sp)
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
                        let corrected = crate::composite::adjust_in(
                            adj,
                            lut.as_deref(),
                            [px[0], px[1], px[2]],
                            hdr,
                            sp,
                        );
                        for c in 0..3 {
                            px[c] += (corrected[c] - px[c]) * weight;
                        }
                    }
                });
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
        let inv = eff.inverse();
        let (blend, opacity) = (layer.blend, layer.opacity);
        let clipped = layer.clipped;
        let blend_if = layer.blend_if.filter(|b| !b.is_open());
        // Drawn content (shapes, text) mixes its edges on encoded values (`nvp_core::edges`).
        let edges = doc.blends_edges(id);
        let width = w as usize;
        par_chunks(&mut out, width, |first, chunk| {
            for (j, dst) in chunk.iter_mut().enumerate() {
                let i = first + j;
                let mut s = src[i];
                // Nothing to add over nothing: the result would be transparent anyway.
                if s[3] == 0.0 && *dst == [0.0; 4] {
                    continue;
                }
                let cover = s[3];
                let mut weight = 1.0;
                if let Some(m) = mask {
                    // The mask scales the layer's own alpha, before opacity and blending. It
                    // moves with the layer.
                    let (x, y) = ((i % width) as u32, (i / width) as u32);
                    let v = mask_at(m, eff, inv, x, y);
                    s[3] *= v;
                    weight *= v;
                }
                if let Some(bi) = &blend_if {
                    // Where the layer's own brightness or the backdrop's is outside the ranges
                    // it fades away.
                    let (own, below) = ([s[0], s[1], s[2]], [dst[0], dst[1], dst[2]]);
                    let v = if sp.is_encoded() {
                        bi.weight_encoded(own, below)
                    } else {
                        bi.weight(own, below)
                    };
                    s[3] *= v;
                    weight *= v;
                }
                *dst = if edges {
                    nvp_core::edges::blend_pixel_edges(*dst, s, cover, weight, opacity)
                } else if clipped {
                    nvp_core::blend::blend_pixel_atop(blend, *dst, s, opacity)
                } else {
                    blend_pixel(blend, *dst, s, opacity)
                };
            }
        });
        spare = src;
    }
    out
}
