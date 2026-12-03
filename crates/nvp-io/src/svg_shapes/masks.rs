//! Layer masks and clipping masks in the SVG export.
//!
//! * A layer mask becomes an SVG `<mask>` holding the mask as an embedded greyscale picture
//!   (white shows, black hides; what lies outside the picture has the mask's default value),
//!   placed by the layer's own transform. The layer is wrapped in `<g mask>`; opacity, blend mode
//!   and effects stay on the outside, so they act on the masked layer as the compositor does.
//! * A clipped layer (`Layer::clipped`) shows only where its base layer (the nearest unclipped
//!   layer below it) has something. The base and the layers clipped to it are written as one
//!   isolated group that carries the base's opacity and blend mode; each clipped layer is wrapped
//!   in `<g mask>` of a `mask-type="alpha"` mask that is a `<use>` of the base. (The compositor
//!   draws clipped layers "atop" the base; on partly transparent edge pixels of the base the two
//!   differ by the usual second-order amount.)
//!
//! What still has no SVG form is named in a note: masks wider than `MAX_MASK_PIXELS`, masks of
//! live filter layers.

use std::fmt::Write as _;
use std::io::Cursor;

use nvp_core::{LayerId, LayerKind};

use super::{Writer, base64, matrix};

/// Largest mask (pixels) that is embedded as a picture.
const MAX_MASK_PIXELS: u64 = 40_000_000;

impl Writer<'_> {
    /// Defines the `<mask>` of layer `id` and returns its id; `None` when the layer has no mask
    /// that shows (none, switched off, or one that shows everything and has no painted tiles).
    pub(super) fn mask_ref(&mut self, id: LayerId) -> Option<String> {
        let layer = self.doc.layer(id)?;
        if !layer.mask_enabled {
            return None;
        }
        let mask = self.doc.mask(id)?;
        let name = layer.name.clone();
        let transform = layer.transform;
        let (w, h) = (mask.width(), mask.height());
        let painted = mask.tiles().next().is_some();
        if !painted && mask.default_value() == 255 {
            return None;
        }
        let default = mask.default_value();
        self.next_id += 1;
        let mid = format!("mk{}", self.next_id);
        let mut body = String::new();
        let fill = if default >= 128 { "#fff" } else { "#000" };
        let _ = write!(
            body,
            "<rect x=\"-100000\" y=\"-100000\" width=\"200000\" height=\"200000\" fill=\"{fill}\"/>"
        );
        if painted {
            if !self.opts.embed_pictures {
                self.notes.push(format!(
                    "The mask of '{name}' was left out (pictures are not embedded)."
                ));
                return None;
            }
            if u64::from(w) * u64::from(h) > MAX_MASK_PIXELS || w == 0 || h == 0 {
                self.notes.push(format!(
                    "The mask of '{name}' is too large to embed and was left out."
                ));
                return None;
            }
            let mut grey = Vec::with_capacity(w as usize * h as usize);
            for y in 0..h {
                for x in 0..w {
                    grey.push(mask.value(x, y));
                }
            }
            let img = image::GrayImage::from_raw(w, h, grey)?;
            let mut png = Cursor::new(Vec::new());
            if img.write_to(&mut png, image::ImageFormat::Png).is_err() {
                self.notes
                    .push(format!("Could not encode the mask of '{name}'."));
                return None;
            }
            let _ = write!(
                body,
                "<image width=\"{w}\" height=\"{h}\" href=\"data:image/png;base64,{}\"/>",
                base64(png.get_ref())
            );
        }
        let _ = write!(
            self.defs,
            "<mask id=\"{mid}\" maskUnits=\"userSpaceOnUse\" x=\"-100000\" y=\"-100000\" \
             width=\"200000\" height=\"200000\"><g transform=\"{}\">{body}</g></mask>",
            matrix(transform)
        );
        Some(mid)
    }

    /// The end (exclusive) of the clipping run that starts with `ids[i]`: `i + 1` when `ids[i]`
    /// has nothing clipped to it. Follows `Document::group_clip_runs`: a base is not itself
    /// clipped and is no adjustment or filter layer; a clipped layer first in its list is an
    /// ordinary layer.
    pub(super) fn clip_run_end(&self, ids: &[LayerId], i: usize) -> usize {
        let clipped = |id: LayerId| self.doc.layer(id).is_some_and(|l| l.clipped);
        let usable = self.doc.layer(ids[i]).is_some_and(|l| {
            !l.clipped && !matches!(l.kind, LayerKind::Adjustment | LayerKind::LiveFilter)
        });
        if !usable {
            return i + 1;
        }
        let mut j = i + 1;
        while j < ids.len() && clipped(ids[j]) {
            j += 1;
        }
        j
    }

    /// Writes a base layer and the layers clipped to it.
    pub(super) fn clip_run(&mut self, run: &[LayerId]) {
        let base = run[0];
        let Some(b) = self.doc.layer(base) else {
            return;
        };
        if !b.visible && !self.opts.include_hidden {
            return;
        }
        let mut attrs = String::from(" isolation=\"isolate\"");
        if !b.visible {
            attrs.push_str(" display=\"none\"");
        }
        if b.opacity < 1.0 {
            let _ = write!(attrs, " opacity=\"{}\"", super::num(b.opacity));
        }
        if let Some(css) = super::css_blend(b.blend) {
            let _ = write!(attrs, " style=\"mix-blend-mode:{css}\"");
        } else if b.blend != nvp_core::BlendMode::Normal {
            self.notes.push(format!(
                "Blend mode of '{}' has no SVG equivalent and was left out.",
                b.name
            ));
        }
        self.next_id += 1;
        let bid = format!("cb{}", self.next_id);
        let mid = format!("cm{}", self.next_id);
        let _ = write!(
            self.defs,
            "<mask id=\"{mid}\" mask-type=\"alpha\" maskUnits=\"userSpaceOnUse\" x=\"-100000\" \
             y=\"-100000\" width=\"200000\" height=\"200000\"><use href=\"#{bid}\"/></mask>"
        );
        let _ = writeln!(self.out, "<g{attrs}>");
        let _ = writeln!(self.out, "<g id=\"{bid}\">");
        self.plain_look = true;
        self.layer(base);
        self.plain_look = false;
        self.out.push_str("</g>\n");
        for &c in &run[1..] {
            self.clip_with = Some(mid.clone());
            self.layer(c);
            self.clip_with = None;
        }
        self.out.push_str("</g>\n");
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{red_doc, svg_vs_composite};
    use super::super::to_svg;
    use nvp_core::{
        AddVectorLayer, BlendMode, Document, History, LayerId, LayerMask, Node, Paint,
        SetBlendMode, SetClipped, SetMask, SetOpacity, SubPath, TiledImage, Transform, VectorData,
    };

    fn add_rect(
        doc: &mut Document,
        name: &'static str,
        r: (f32, f32, f32, f32),
        c: [u8; 4],
    ) -> LayerId {
        let (x, y, w, h) = r;
        let mut img = TiledImage::new(w as u32, h as u32);
        img.fill_rect(0, 0, w as u32, h as u32, c);
        let data = VectorData {
            paths: vec![SubPath {
                nodes: vec![
                    Node::corner(x, y),
                    Node::corner(x + w, y),
                    Node::corner(x + w, y + h),
                    Node::corner(x, y + h),
                ],
                closed: true,
            }],
            fill: Some(Paint::Solid(c)),
            stroke: None,
            origin: (x as i32, y as i32),
            ..VectorData::default()
        };
        let mut history = History::new();
        history
            .execute(
                Box::new(AddVectorLayer::new(
                    name,
                    None,
                    data,
                    img,
                    Transform::translate(x, y),
                )),
                doc,
            )
            .expect("add");
        *doc.roots().last().expect("layer")
    }

    fn run(doc: &mut Document, c: impl nvp_core::Command + 'static) {
        History::new().execute(Box::new(c), doc).expect("command");
    }

    #[test]
    fn a_layer_mask_is_a_mask_element_that_resvg_draws_like_the_compositor() {
        let (mut doc, id) = red_doc();
        // The layer's grid starts at (50, 40) on the page; hide its left third, fade the middle,
        // keep the right.
        let mut mask = LayerMask::reveal_all(200, 140);
        let tile = mask.tile_for_edit((0, 0));
        for y in 0..256usize {
            for x in 0..256usize {
                tile[y * 256 + x] = match x {
                    0..=32 => 0,
                    33..=66 => ((x - 33) * 255 / 33) as u8,
                    _ => 255,
                };
            }
        }
        run(&mut doc, SetMask::new("mask", id, Some(mask)));
        let (svg, notes) = to_svg(&doc);
        assert!(svg.contains("<mask") && svg.contains("<image"), "{svg}");
        assert!(notes.is_empty(), "{notes:?}");
        let (mean, max) = svg_vs_composite(&doc, &svg);
        assert!(mean < 0.6 && max < 12.0, "mean {mean} max {max}");
    }

    #[test]
    fn a_mask_that_hides_everything_by_default_keeps_the_painted_part_only() {
        let (mut doc, id) = red_doc();
        let mut mask = LayerMask::hide_all(200, 140);
        for y in 10..50usize {
            for x in 20..70usize {
                mask.tile_for_edit((0, 0))[y * 256 + x] = 255;
            }
        }
        run(&mut doc, SetMask::new("mask", id, Some(mask)));
        let (svg, _) = to_svg(&doc);
        let (mean, max) = svg_vs_composite(&doc, &svg);
        assert!(mean < 0.6 && max < 12.0, "mean {mean} max {max}");
        // A mask that shows everything and was never painted needs no element at all.
        let (mut doc2, id2) = red_doc();
        run(
            &mut doc2,
            SetMask::new("mask", id2, Some(LayerMask::reveal_all(200, 140))),
        );
        assert!(!to_svg(&doc2).0.contains("<mask"));
    }

    #[test]
    fn layers_clipped_to_a_base_show_only_where_the_base_has_pixels() {
        let mut doc = Document::new(200, 140, 72.0);
        add_rect(
            &mut doc,
            "base",
            (50.0, 40.0, 100.0, 60.0),
            [220, 30, 30, 255],
        );
        let top = add_rect(
            &mut doc,
            "top",
            (0.0, 0.0, 200.0, 140.0),
            [30, 30, 220, 255],
        );
        let half = add_rect(
            &mut doc,
            "half",
            (0.0, 60.0, 200.0, 40.0),
            [30, 200, 30, 255],
        );
        run(&mut doc, SetClipped::new(top, true));
        run(&mut doc, SetClipped::new(half, true));
        let (svg, notes) = to_svg(&doc);
        assert!(
            svg.contains("mask-type=\"alpha\"") && svg.contains("<use"),
            "{svg}"
        );
        assert!(notes.is_empty(), "{notes:?}");
        let (mean, max) = svg_vs_composite(&doc, &svg);
        assert!(mean < 0.6 && max < 12.0, "mean {mean} max {max}");
    }

    #[test]
    fn the_base_opacity_and_a_clipped_blend_mode_carry_over() {
        let mut doc = Document::new(200, 140, 72.0);
        let base = add_rect(
            &mut doc,
            "base",
            (50.0, 40.0, 100.0, 60.0),
            [220, 30, 30, 255],
        );
        let top = add_rect(
            &mut doc,
            "top",
            (0.0, 0.0, 200.0, 140.0),
            [230, 200, 40, 255],
        );
        run(&mut doc, SetClipped::new(top, true));
        run(&mut doc, SetBlendMode::new(top, BlendMode::Multiply));
        run(&mut doc, SetOpacity::new(base, 0.6));
        let (svg, _) = to_svg(&doc);
        let (mean, max) = svg_vs_composite(&doc, &svg);
        assert!(mean < 0.8 && max < 25.0, "mean {mean} max {max}");
    }

    #[test]
    fn what_is_exported_with_masks_and_clips_can_be_imported_again() {
        let mut doc = Document::new(200, 140, 72.0);
        add_rect(
            &mut doc,
            "base",
            (50.0, 40.0, 100.0, 60.0),
            [220, 30, 30, 255],
        );
        let top = add_rect(
            &mut doc,
            "top",
            (0.0, 0.0, 200.0, 140.0),
            [30, 30, 220, 255],
        );
        run(&mut doc, SetClipped::new(top, true));
        let mut mask = LayerMask::hide_all(200, 140);
        for y in 0..40usize {
            for x in 0..60usize {
                mask.tile_for_edit((0, 0))[y * 256 + x] = 255;
            }
        }
        run(&mut doc, SetMask::new("mask", top, Some(mask)));
        let (svg, notes) = to_svg(&doc);
        assert!(notes.is_empty(), "{notes:?}");
        let found = crate::svg_shapes::import_shapes_from_bytes(svg.as_bytes()).expect("import");
        assert!(found.stats().shapes >= 2, "{:?}", found.stats());
        assert!(found.stats().masks >= 1, "{:?}", found.stats());
    }

    #[test]
    fn a_clipped_layer_with_no_base_is_an_ordinary_layer() {
        let mut doc = Document::new(200, 140, 72.0);
        let only = add_rect(
            &mut doc,
            "only",
            (50.0, 40.0, 100.0, 60.0),
            [220, 30, 30, 255],
        );
        run(&mut doc, SetClipped::new(only, true));
        let (svg, _) = to_svg(&doc);
        assert!(!svg.contains("mask-type"));
        let (mean, _) = svg_vs_composite(&doc, &svg);
        assert!(mean < 0.6, "{mean}");
    }
}
