//! Gives the open document the painter of sharper pictures (`nvp_core::sharp`): text, tables and
//! picture frames that are shown larger than their stored pixels (scaled on their own, or inside
//! a scaled or turned group) are drawn again larger, the way the detail render draws them, so the
//! canvas at or below 100 % and every export show them sharp. The stored pixels, the editing and
//! the file stay as they are.

use std::sync::Arc;

use nvp_core::sharp::SharpPainter;
use nvp_core::{Document, LayerId, TiledImage, Transform};

use crate::app::Ui;

/// Draws with the program's fonts.
pub struct FontPainter {
    fonts: crate::textui::Fonts,
}

impl FontPainter {
    /// A painter drawing with `fonts` (templates built away from the open document).
    pub fn new(fonts: crate::textui::Fonts) -> Self {
        FontPainter { fonts }
    }
}

impl SharpPainter for FontPainter {
    fn paint(&self, doc: &Document, id: LayerId, k: f32) -> Option<TiledImage> {
        let pixels = doc.pixels(id)?;
        let w = (pixels.width() as f32 * k).ceil() as u32;
        let h = (pixels.height() as f32 * k).ceil() as u32;
        if w == 0 || h == 0 {
            return None;
        }
        let to_target = Transform::scale_about(k, k, (0.0, 0.0));
        let pic = crate::detail::layer_picture(doc, id, self.fonts.get(), to_target, (w, h))?;
        let mut img = TiledImage::new(w, h);
        // The picture's part that lies inside the target, row by row.
        let (ox, oy) = pic.origin;
        let (pw, ph) = (pic.size.0 as i64, pic.size.1 as i64);
        let x0 = i64::from(ox).max(0);
        let x1 = (i64::from(ox) + pw).min(i64::from(w));
        if x1 <= x0 {
            return Some(img);
        }
        for py in 0..ph {
            let y = i64::from(oy) + py;
            if y < 0 || y >= i64::from(h) {
                continue;
            }
            let start = ((py * pw + (x0 - i64::from(ox))) * 4) as usize;
            let end = start + ((x1 - x0) * 4) as usize;
            let row = pic.rgba.get(start..end)?;
            img.blit_rgba8(x0 as u32, y as u32, (x1 - x0) as u32, 1, row);
        }
        Some(img)
    }
}

impl Ui {
    /// Makes sure the open document draws its sharper pictures with this program's fonts. Cheap
    /// when it already does; called every frame and before exports.
    pub fn ensure_sharp_painter(&mut self) {
        let fresh = self
            .sharp_painter
            .as_ref()
            .is_none_or(|p| !Arc::ptr_eq(&p.fonts, &self.fonts));
        if fresh {
            self.sharp_painter = Some(Arc::new(FontPainter {
                fonts: self.fonts.clone(),
            }));
        }
        let Some(p) = &self.sharp_painter else {
            return;
        };
        let painter: Arc<dyn SharpPainter> = p.clone();
        if !self.doc.has_sharp_painter(&painter) {
            self.doc.set_sharp_painter(Some(painter));
        }
        // The same painter draws animated shapes and text again (`nvp_core::anim::pose`).
        if !self.doc.anim().is_empty() && !self.doc.has_anim_painter() {
            let anim: Arc<dyn nvp_core::anim::AnimPainter> = p.clone();
            self.doc.set_anim_painter(Some(anim));
        }
    }
}

impl std::fmt::Debug for FontPainter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FontPainter")
    }
}

/// Animated shapes and text: their pixels drawn again after `pose` set their look.
impl nvp_core::anim::AnimPainter for FontPainter {
    fn repaint(&self, doc: &mut Document, layers: &[LayerId]) {
        use nvp_core::Command as _;
        for &id in layers {
            if let Some(data) = doc.vector(id).cloned() {
                let old = data.origin;
                let (cw, ch) = doc.canvas_size();
                let m = crate::vectorui::CLIP_MARGIN;
                // The canvas window in shape space when the layer only moves by whole pixels;
                // otherwise the whole shape.
                let clip = doc
                    .effective_transform(id)
                    .integer_translation()
                    .map(|(dx, dy)| {
                        (
                            -m - dx + old.0,
                            -m - dy + old.1,
                            cw as i32 + m - dx + old.0,
                            ch as i32 + m - dy + old.1,
                        )
                    });
                let Ok((new, img)) = Ui::render_shape(&data, clip) else {
                    continue;
                };
                let t = doc.layer(id).map_or(Transform::IDENTITY, |l| l.transform);
                let moved = Transform::translate(
                    (new.origin.0 - old.0) as f32,
                    (new.origin.1 - old.1) as f32,
                )
                .then(t);
                let _ = nvp_core::SetVector::edit(id, "Animate shape", new, img, moved).apply(doc);
            } else if let (Some(lib), Some(data), Some(frame)) = (
                self.fonts.get(),
                doc.text(id).cloned(),
                doc.frame(id).cloned(),
            ) {
                let shown = doc.rendered_text(id, &data);
                if let Ok(mut pics) = nvp_text::render_all(lib, &shown, &[&frame])
                    && !pics.is_empty()
                {
                    let r = pics.remove(0);
                    let mut img = TiledImage::new(r.width, r.height);
                    img.blit_rgba8(0, 0, r.width, r.height, &r.rgba);
                    let _ = doc.replace_pixels(id, img);
                }
            }
        }
    }

    fn repaint_masks(&self, doc: &mut Document, layers: &[LayerId]) {
        for &id in layers {
            if let Some(mask) = derived_mask(doc, id) {
                let _ = doc.set_mask(id, Some(mask));
            }
        }
    }
}

/// The mask a layer's animated mask recipe makes, at the size of the layer's pixels (or the
/// canvas for layers without pixels).
pub(crate) fn derived_mask(doc: &Document, id: LayerId) -> Option<nvp_core::LayerMask> {
    let shape = doc.layer(id)?.mask_shape.as_deref()?;
    let (w, h) = doc
        .pixels(id)
        .map(|p| (p.width(), p.height()))
        .unwrap_or_else(|| doc.canvas_size());
    Some(nvp_vector::mask_of_shape(shape, w, h))
}
