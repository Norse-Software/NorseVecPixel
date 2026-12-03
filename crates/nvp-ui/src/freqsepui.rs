//! Frequency separation: splits a layer into a blurred "low" layer (colour and tone) and a
//! "high" layer (fine detail) that stack back into the original.

use nvp_core::{
    Batch, BlendMode, BlendSpace, Command, Filter, LayerId, LayerKind, MoveLayer, PlaceImage,
    SetBlendMode, SetVisible,
};

use crate::app::Ui;

/// The two layers of a frequency separation.
#[derive(Clone, Copy, Debug)]
pub struct FreqSep {
    pub low: LayerId,
    pub high: LayerId,
    /// The largest difference, in 8-bit codes of the displayed colour, between the original and
    /// the two layers stacked, over the opaque pixels.
    pub max_error: f32,
}

/// The pixels of the two layers for the source `src` (linear, straight alpha): `low` is the
/// Gaussian blur of the colour (alpha unchanged), `high` holds `0.5 + (src - low) / 2` with the
/// source's alpha. Stacked with the high layer in Linear Light (`low + 2 * high - 1`) the two give
/// `src` back, because `|src - low| <= 1` keeps `high` inside 0..1. The blur and the difference
/// are worked out on the values the document's Linear Light blend sees (`space`: linear light,
/// or sRGB-encoded values in an sRGB-blended document), so the stack is exact in both spaces.
/// In and out are linear light.
pub fn split_in(
    src: &[[f32; 4]],
    w: usize,
    h: usize,
    radius: f32,
    space: BlendSpace,
) -> (Vec<[f32; 4]>, Vec<[f32; 4]>) {
    if space.is_encoded() {
        let mut working = src.to_vec();
        nvp_raster::space::from_linear_all(space, &mut working);
        let (mut low, mut high) = split_working(&working, w, h, radius, space);
        nvp_raster::space::to_linear_all(space, &mut low);
        nvp_raster::space::to_linear_all(space, &mut high);
        return (low, high);
    }
    split_working(src, w, h, radius, space)
}

fn split_working(
    src: &[[f32; 4]],
    w: usize,
    h: usize,
    radius: f32,
    space: BlendSpace,
) -> (Vec<[f32; 4]>, Vec<[f32; 4]>) {
    let blurred = nvp_raster::filter::apply_filter_in(
        &Filter::GaussianBlur { radius },
        src,
        w,
        h,
        false,
        space,
    );
    let mut low = Vec::with_capacity(src.len());
    let mut high = Vec::with_capacity(src.len());
    for (s, b) in src.iter().zip(&blurred) {
        if s[3] <= 0.0 {
            low.push([0.0; 4]);
            high.push([0.0; 4]);
            continue;
        }
        let l = [b[0], b[1], b[2], s[3]];
        let hi = std::array::from_fn(|c| {
            if c == 3 {
                s[3]
            } else {
                (0.5 + (s[c] - l[c]) / 2.0).clamp(0.0, 1.0)
            }
        });
        low.push(l);
        high.push(hi);
    }
    (low, high)
}

impl Ui {
    /// Splits the selected layer in two as one undo step: `<name> low` (a blur of `radius`
    /// pixels) and `<name> high` (the detail, blend mode Linear Light) above it; the original
    /// is hidden, so the picture looks the same. Works on what the layer looks like on the page
    /// (transform, mask and styles baked in). In an 8-bit document the detail layer is
    /// quantised, which shows in dark areas: convert to 16 bits first for an exact result.
    pub fn frequency_separation(&mut self, radius: f32) -> Result<FreqSep, String> {
        if !self.has_document {
            return Err("There is no document".into());
        }
        self.settle();
        if !(0.5..=nvp_core::filter::MAX_BLUR).contains(&radius) {
            return Err("The radius must be between 0.5 and 100 pixels".into());
        }
        let id = self.selected.ok_or("Select a layer first")?;
        let layer = self.doc.layer(id).ok_or("Select a layer first")?;
        if matches!(
            layer.kind,
            LayerKind::Adjustment | LayerKind::LiveFilter | LayerKind::Group
        ) {
            return Err("Select a layer with pixels (not a group, adjustment or filter)".into());
        }
        let (name, parent) = (layer.name.clone(), layer.parent);
        let siblings = match parent {
            Some(p) => self.doc.layer(p).map(|l| l.children.clone()),
            None => Some(self.doc.roots().to_vec()),
        }
        .unwrap_or_default();
        let above = siblings
            .iter()
            .position(|s| *s == id)
            .map_or(siblings.len(), |p| p + 1);
        let (w, h) = self.doc.canvas_size();
        let src = nvp_raster::composite_layers(&self.doc, &[id]);
        let (low, high) = split_in(&src, w as usize, h as usize, radius, self.doc.blend_space());
        let flat = |v: &[[f32; 4]]| {
            v.iter()
                .flat_map(|p| p.iter().copied())
                .collect::<Vec<f32>>()
        };

        let mut done: Vec<Box<dyn Command>> = Vec::new();
        let place = |doc: &mut nvp_core::Document,
                     done: &mut Vec<Box<dyn Command>>,
                     label: String,
                     data: Vec<f32>,
                     at: usize|
         -> Result<LayerId, String> {
            let before = doc.walk();
            let mut cmd: Box<dyn Command> =
                Box::new(PlaceImage::new32(label, parent, (w, h), data));
            cmd.apply(doc).map_err(|e| e.to_string())?;
            done.push(cmd);
            let new = doc
                .walk()
                .into_iter()
                .find(|i| !before.contains(i))
                .ok_or("The new layer is missing")?;
            let mut mv: Box<dyn Command> = Box::new(MoveLayer::new(new, parent, at));
            mv.apply(doc).map_err(|e| e.to_string())?;
            done.push(mv);
            Ok(new)
        };
        let result = (|| {
            let low_id = place(
                &mut self.doc,
                &mut done,
                format!("{name} low"),
                flat(&low),
                above,
            )?;
            let high_id = place(
                &mut self.doc,
                &mut done,
                format!("{name} high"),
                flat(&high),
                above + 1,
            )?;
            for c in [
                Box::new(SetBlendMode::new(high_id, BlendMode::LinearLight)) as Box<dyn Command>,
                Box::new(SetVisible::new(id, false)),
            ] {
                let mut c = c;
                c.apply(&mut self.doc).map_err(|e| e.to_string())?;
                done.push(c);
            }
            Ok::<(LayerId, LayerId), String>((low_id, high_id))
        })();
        let (low_id, high_id) = match result {
            Ok(x) => x,
            Err(e) => {
                for mut c in done.into_iter().rev() {
                    let _ = c.revert(&mut self.doc);
                }
                return Err(format!("Cannot separate: {e}"));
            }
        };

        // Measure what the stack looks like against the original.
        let stacked = nvp_raster::composite_layers(&self.doc, &[low_id, high_id]);
        let max_error = src
            .iter()
            .zip(&stacked)
            .filter(|(s, _)| s[3] >= 1.0)
            .map(|(s, t)| {
                (0..3)
                    .map(|c| {
                        (nvp_color::linear_to_srgb(s[c]) - nvp_color::linear_to_srgb(t[c])).abs()
                            * 255.0
                    })
                    .fold(0.0f32, f32::max)
            })
            .fold(0.0f32, f32::max);
        self.history
            .record(Box::new(Batch::applied("Frequency separation", done)));
        self.select_only(high_id);
        if self.doc.depth() == nvp_core::Depth::U8 && max_error > 2.0 {
            self.message = Some(format!(
                "Frequency separation made (off by up to {max_error:.0} of 255 in dark detail: convert to 16 bits first for an exact result)"
            ));
        }
        Ok(FreqSep {
            low: low_id,
            high: high_id,
            max_error,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn textured_doc(depth: nvp_core::Depth) -> (Ui, LayerId) {
        let mut ui = Ui::demo();
        ui.doc.set_depth(depth);
        let id = ui
            .doc
            .add_layer(None, "Photo", LayerKind::Pixel)
            .expect("layer");
        let (w, h) = ui.doc.canvas_size();
        if let Some(img) = ui.doc.pixels_mut(id) {
            for y in 0..h.min(60) {
                for x in 0..w.min(60) {
                    let n = ((x * 37 + y * 91) % 23) as u8 * 3;
                    img.set_pixel(x, y, [90 + n, (40 + x * 3 % 160) as u8, 200 - n, 255]);
                }
            }
        }
        ui.select_only(id);
        (ui, id)
    }

    #[test]
    fn the_two_layers_stack_back_into_the_original_in_a_float_document() {
        let (mut ui, id) = textured_doc(nvp_core::Depth::F32);
        let steps = ui.history.labels().count();
        let sep = ui.frequency_separation(4.0).expect("separation");
        assert_eq!(ui.history.labels().count(), steps + 1, "one undo step");
        assert!(sep.max_error < 0.5, "error {} codes of 255", sep.max_error);
        let high = ui.doc.layer(sep.high).unwrap();
        assert_eq!(high.blend, nvp_core::BlendMode::LinearLight);
        assert!(!ui.doc.layer(id).unwrap().visible, "the original is hidden");
        assert!(ui.doc.layer(sep.low).unwrap().visible);
        // The low layer is a blur: smoother than the original.
        let lo = ui.doc.pixels(sep.low).unwrap();
        let orig = ui.doc.pixels(id).unwrap();
        let rough = |img: &nvp_core::TiledImage| {
            (1..50)
                .map(|x| {
                    let a = img.pixel(x, 20);
                    let b = img.pixel(x + 1, 20);
                    (i32::from(a[0]) - i32::from(b[0])).abs()
                })
                .sum::<i32>()
        };
        assert!(rough(lo) < rough(orig) / 2);
        // Undo takes both layers away and shows the original again.
        ui.undo();
        assert!(ui.doc.layer(sep.low).is_none() && ui.doc.layer(sep.high).is_none());
        assert!(ui.doc.layer(id).unwrap().visible);
        ui.redo();
        assert!(ui.doc.layer(sep.high).is_some());
    }

    #[test]
    fn sixteen_bit_documents_are_exact_to_a_code_and_8_bit_ones_say_how_far_off_they_are() {
        let (mut ui, _) = textured_doc(nvp_core::Depth::U16);
        let sep = ui.frequency_separation(5.0).expect("separation");
        assert!(sep.max_error < 1.0, "16 bit: {}", sep.max_error);
        let (mut ui8, _) = textured_doc(nvp_core::Depth::U8);
        let sep8 = ui8.frequency_separation(5.0).expect("separation");
        assert!(
            sep8.max_error.is_finite() && sep8.max_error < 60.0,
            "{}",
            sep8.max_error
        );
    }

    #[test]
    fn in_an_srgb_blended_document_the_two_layers_stack_back_even_in_8_bits() {
        for depth in [nvp_core::Depth::U8, nvp_core::Depth::U16] {
            let (mut ui, _) = textured_doc(depth);
            let mut setup = ui.doc.colour().clone();
            setup.blend = BlendSpace::Srgb;
            ui.doc.set_colour(setup);
            let sep = ui.frequency_separation(5.0).expect("separation");
            // The split is made on the encoded values the Linear Light blend sees there: the
            // 8-bit detail layer is off by at most a code or two, not tens of codes in the dark.
            let limit = if depth == nvp_core::Depth::U8 {
                2.5
            } else {
                1.0
            };
            assert!(sep.max_error < limit, "{depth:?}: {}", sep.max_error);
        }
        // The same picture split in linear light but stacked in sRGB would be far off.
        let src: Vec<[f32; 4]> = (0..64)
            .map(|i| nvp_color::rgba8_to_linear([(i * 4) as u8, 20, 200, 255]))
            .collect();
        let (lo, hi) = split_in(&src, 8, 8, 2.0, BlendSpace::Srgb);
        for i in 0..64 {
            for c in 0..3 {
                let e = |v: f32| nvp_color::linear_to_srgb(v);
                let back = e(lo[i][c]) + 2.0 * e(hi[i][c]) - 1.0;
                assert!((back - e(src[i][c])).abs() < 1e-4, "pixel {i} channel {c}");
            }
        }
    }

    #[test]
    fn nonsense_is_refused_and_changes_nothing() {
        let (mut ui, id) = textured_doc(nvp_core::Depth::U8);
        let steps = ui.history.labels().count();
        assert!(ui.frequency_separation(0.1).is_err());
        assert!(ui.frequency_separation(1000.0).is_err());
        ui.selected = None;
        assert!(ui.frequency_separation(4.0).is_err());
        let group = ui.doc.add_layer(None, "G", LayerKind::Group).unwrap();
        ui.select_only(group);
        assert!(ui.frequency_separation(4.0).is_err());
        assert_eq!(ui.history.labels().count(), steps);
        assert!(ui.doc.layer(id).unwrap().visible);
    }
}
