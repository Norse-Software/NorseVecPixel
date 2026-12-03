//! How the anti-aliased edges of drawn content (shapes, text, tables) are mixed with what is
//! below them: like web browsers do, on sRGB-encoded values, so a thin dark
//! line keeps its full weight wherever it sits on the pixel grid.
//!
//! The rule, used by the CPU reference (`nvp-raster::composite`) and the GPU (`blend.wgsl`, mode
//! bit `EDGE_BIT` in `nvp-gpu`) alike:
//!
//! * Only for a layer whose pixels were DRAWN from a vector description (a shape, text or table
//!   layer, or a group holding only such layers plus adjustment/filter layers, e.g. the wrapper a
//!   layer style makes), with the Normal blend mode, not clipped, in a document that is not
//!   floating point (HDR values above white cannot be sRGB-encoded).
//! * The layer's OWN pixel alpha (what the rasteriser drew: edge coverage times the paint's alpha)
//!   is mixed in sRGB-encoded values ("source over" on encoded premultiplied colour).
//! * Everything that multiplies on top of that (the layer mask, blend ranges, layer opacity and
//!   fill opacity) stays in linear light: the encoded result is mixed with the backdrop by that
//!   weight on linear premultiplied colour.
//!
//! Consequences: a pixel the layer covers fully (alpha 1) gives exactly what plain linear
//! blending gives (interiors, layer opacity and masks of solid shapes look as before); so does
//! any pixel over a fully transparent backdrop (nothing to mix with). Only partly covered pixels
//! over something differ, which is exactly the anti-aliased edge (and semi-transparent paint,
//! which then looks as it does in the exported SVG/PDF shown by other programs).

use crate::blend::{BlendMode, blend_pixel};
use crate::pixels::{srgb_decode, srgb_encode};
use crate::{Document, LayerId, LayerKind};

impl Document {
    /// Whether layer `id`'s edges are mixed on sRGB-encoded values (see the module comment).
    pub fn blends_edges(&self, id: LayerId) -> bool {
        // In an sRGB-blended document everything already mixes on encoded values.
        if self.is_float() || self.blend_space().is_encoded() {
            return false;
        }
        let Some(layer) = self.layer(id) else {
            return false;
        };
        layer.blend == BlendMode::Normal && !layer.clipped && self.drawn_content(id)
    }

    /// Whether everything `id` shows was drawn from a vector description.
    fn drawn_content(&self, id: LayerId) -> bool {
        let Some(layer) = self.layer(id) else {
            return false;
        };
        match layer.kind {
            LayerKind::Pixel => {
                self.vector(id).is_some() || self.text(id).is_some() || self.table(id).is_some()
            }
            LayerKind::Group if !layer.group_mode.is_live() => {
                let mut drawn = false;
                for &c in &layer.children {
                    let Some(child) = self.layer(c).filter(|l| l.visible) else {
                        continue;
                    };
                    match child.kind {
                        LayerKind::Adjustment | LayerKind::LiveFilter => {}
                        _ if self.drawn_content(c) => drawn = true,
                        _ => return false,
                    }
                }
                drawn
            }
            _ => false,
        }
    }
}

/// Normal "source over" of a drawn layer's pixel. `src` is its straight-alpha linear colour with
/// the alpha the plain rule would use (own alpha times mask and blend-range factors), `cover` the
/// layer's OWN pixel alpha (what was drawn), `weight` the mask and blend-range factors, `opacity`
/// the layer opacity. Partly covered pixels over something are mixed on sRGB-encoded values;
/// every other pixel gives exactly `blend_pixel(Normal, backdrop, src, opacity)`. Mirrored by
/// `edge_over` in `blend.wgsl`.
pub fn blend_pixel_edges(
    backdrop: [f32; 4],
    src: [f32; 4],
    cover: f32,
    weight: f32,
    opacity: f32,
) -> [f32; 4] {
    let ab = backdrop[3];
    if cover <= 0.0 || cover >= 1.0 || ab <= 0.0 {
        return blend_pixel(BlendMode::Normal, backdrop, src, opacity);
    }
    // Source over on encoded premultiplied colour, with the layer's own alpha.
    let pa = cover + ab * (1.0 - cover);
    let over: [f32; 3] = std::array::from_fn(|i| {
        srgb_decode(
            (cover * srgb_encode(src[i]) + (1.0 - cover) * ab * srgb_encode(backdrop[i])) / pa,
        )
    });
    // The rest of the layer's alpha mixes that with the backdrop in linear light.
    let t = weight * opacity;
    let ra = ab + t * (pa - ab);
    if ra <= 0.0 {
        return [0.0; 4];
    }
    let c = |i: usize| (ab * backdrop[i] + t * (pa * over[i] - ab * backdrop[i])) / ra;
    [c(0), c(1), c(2), ra]
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn full_cover_and_empty_backdrops_are_plain_linear_blending() {
        let b = [0.2, 0.5, 0.9, 1.0];
        for s in [[0.1, 0.7, 0.3, 1.0], [0.1, 0.7, 0.3, 0.0]] {
            for (w, o) in [(1.0, 1.0), (0.5, 0.3), (0.0, 1.0)] {
                let faded = [s[0], s[1], s[2], s[3] * w];
                let want = blend_pixel(BlendMode::Normal, b, faded, o);
                assert_eq!(blend_pixel_edges(b, faded, s[3], w, o), want);
            }
        }
        let s = [0.1, 0.7, 0.3, 0.4];
        let want = blend_pixel(BlendMode::Normal, [0.0; 4], [0.1, 0.7, 0.3, 0.2], 0.5);
        let faded = [0.1, 0.7, 0.3, 0.2];
        assert_eq!(blend_pixel_edges([0.0; 4], faded, s[3], 0.5, 0.5), want);
    }

    /// The call as the compositor makes it: alpha `cover * weight` for the plain rule.
    fn edge(b: [f32; 4], s: [f32; 4], weight: f32, opacity: f32) -> [f32; 4] {
        blend_pixel_edges(b, [s[0], s[1], s[2], s[3] * weight], s[3], weight, opacity)
    }

    #[test]
    fn half_covered_black_over_white_shows_half_the_encoded_value() {
        let out = edge([1.0; 4], [0.0, 0.0, 0.0, 0.5], 1.0, 1.0);
        assert!((srgb_encode(out[0]) - 0.5).abs() < 1e-5, "{out:?}");
        assert_eq!(out[3], 1.0);
        // White over black the same way round (light lines are not made heavier either).
        let out = edge([0.0, 0.0, 0.0, 1.0], [1.0, 1.0, 1.0, 0.25], 1.0, 1.0);
        assert!((srgb_encode(out[0]) - 0.25).abs() < 1e-5, "{out:?}");
        // Opacity and mask still fade in linear light: half of the encoded mix, in linear.
        let full = edge([1.0; 4], [0.0, 0.0, 0.0, 0.5], 1.0, 1.0);
        let half = edge([1.0; 4], [0.0, 0.0, 0.0, 0.5], 0.5, 1.0);
        assert!((half[0] - (1.0 + full[0]) / 2.0).abs() < 1e-6);
        let half_o = edge([1.0; 4], [0.0, 0.0, 0.0, 0.5], 1.0, 0.5);
        assert!((half_o[0] - half[0]).abs() < 1e-6);
    }

    #[test]
    fn a_partly_transparent_backdrop_keeps_the_alpha_of_source_over() {
        let out = edge([1.0, 0.0, 0.0, 0.5], [0.0, 0.0, 1.0, 0.5], 1.0, 1.0);
        assert!((out[3] - 0.75).abs() < 1e-6);
        // Encoded premultiplied: red 0.5 * 0.5 / 0.75, blue 0.5 / 0.75.
        assert!((srgb_encode(out[0]) - 1.0 / 3.0).abs() < 1e-5, "{out:?}");
        assert!((srgb_encode(out[2]) - 2.0 / 3.0).abs() < 1e-5, "{out:?}");
    }

    #[test]
    fn only_normal_drawn_layers_in_non_float_documents_blend_their_edges() {
        let mut doc = Document::new(8, 8, 72.0);
        let px = doc.add_layer(None, "pixels", LayerKind::Pixel).unwrap();
        let shape = doc.add_layer(None, "shape", LayerKind::Pixel).unwrap();
        let data = crate::vector::VectorData::default();
        doc.replace_vector(shape, Some(data)).ok();
        let g = doc.add_layer(None, "group", LayerKind::Group).unwrap();
        let inner = doc.add_layer(Some(g), "inner", LayerKind::Pixel).unwrap();
        doc.replace_vector(inner, Some(crate::vector::VectorData::default()))
            .ok();
        assert!(!doc.blends_edges(px));
        assert!(doc.blends_edges(shape));
        assert!(doc.blends_edges(g));
        doc.layer_mut(shape).unwrap().blend = BlendMode::Multiply;
        assert!(!doc.blends_edges(shape));
        // A photo in the group: the group is not all drawn any more.
        let photo = doc.add_layer(Some(g), "photo", LayerKind::Pixel).unwrap();
        assert!(!doc.blends_edges(g));
        doc.layer_mut(photo).unwrap().visible = false;
        assert!(doc.blends_edges(g));
        doc.set_depth(crate::Depth::F32);
        assert!(!doc.blends_edges(g) && !doc.blends_edges(inner));
    }
}
