//! Room to paint on a moved layer.
//!
//! A pixel layer keeps its pixels in a fixed rectangle of its own pixel grid, starting at 0, 0.
//! Once the layer is moved, scaled or turned, parts of the canvas lie outside that rectangle
//! (to the left of it and above it in particular, where the grid has negative coordinates), and
//! a brush stroke there would be cut off. `ExtendLayer` grows the rectangle so it covers the
//! whole canvas: room to the right and below is simply added, room to the left and above moves
//! the content by whole tiles (no pixel is resampled) and shifts the layer's transform back by
//! the same amount, so nothing on the page moves.

use crate::document::{DocError, Document};
use crate::history::Command;
use crate::layer::{LayerId, LayerKind};
use crate::mask::LayerMask;
use crate::pixels::{TILE_SIZE, TiledImage};
use crate::transform::Transform;

/// The longest side a layer's storage is grown to. Beyond it a stroke is cut off as before (a
/// layer scaled down to a hundredth would need a hundred canvases of room).
pub const MAX_LAYER_SIDE: u32 = 100_000;

/// Grows a pixel layer's storage (see the module comment). One undo step on its own; the
/// program folds it into the stroke that needed the room.
pub struct ExtendLayer {
    layer: LayerId,
    /// Whole tiles added at the left and the top.
    left: u32,
    top: u32,
    width: u32,
    height: u32,
    old: Option<(TiledImage, Option<LayerMask>, Transform)>,
}

impl ExtendLayer {
    /// The step that gives `id` room for every canvas pixel, or `None` when it already has it
    /// or cannot get it (not a pixel layer, a warped layer, a transform that cannot be undone).
    pub fn for_canvas(doc: &Document, id: LayerId) -> Option<Self> {
        let layer = doc.layer(id)?;
        if layer.kind != LayerKind::Pixel || layer.warp.is_some() {
            return None;
        }
        let img = doc.pixels(id)?;
        let (iw, ih) = (img.width(), img.height());
        let inv = doc.effective_transform(id).inverse()?;
        let (cw, ch) = doc.canvas_size();
        let (cw, ch) = (cw as f32, ch as f32);
        let corners = [(0.0, 0.0), (cw, 0.0), (0.0, ch), (cw, ch)].map(|p| inv.apply(p));
        if corners
            .iter()
            .any(|(x, y)| !x.is_finite() || !y.is_finite())
        {
            return None;
        }
        let fold = |f: fn(f32, f32) -> f32, pick: fn(&(f32, f32)) -> f32| {
            corners.iter().map(pick).fold(pick(&corners[0]), f)
        };
        // A hundredth of a pixel is rounding, not room that is missing.
        let x0 = (fold(f32::min, |p| p.0) + 0.01).floor();
        let y0 = (fold(f32::min, |p| p.1) + 0.01).floor();
        let x1 = (fold(f32::max, |p| p.0) - 0.01).ceil();
        let y1 = (fold(f32::max, |p| p.1) - 0.01).ceil();
        let tiles_for = |need: f32, have: u32| -> u32 {
            if need <= 0.0 {
                return 0;
            }
            let room = MAX_LAYER_SIDE.saturating_sub(have) / TILE_SIZE;
            let want = (need.min(MAX_LAYER_SIDE as f32) as u32).div_ceil(TILE_SIZE);
            want.min(room)
        };
        let left = tiles_for(-x0, iw);
        let top = tiles_for(-y0, ih);
        let grow = |end: f32, have: u32, shift: u32| -> u32 {
            let base = have + shift * TILE_SIZE;
            let need =
                (end.clamp(0.0, MAX_LAYER_SIDE as f32) as u32).saturating_add(shift * TILE_SIZE);
            need.min(MAX_LAYER_SIDE).max(base)
        };
        let width = grow(x1, iw, left);
        let height = grow(y1, ih, top);
        if left == 0 && top == 0 && width == iw && height == ih {
            return None;
        }
        Some(Self {
            layer: id,
            left,
            top,
            width,
            height,
            old: None,
        })
    }

    /// The pixels added at the left and the top (the content moved right and down by these).
    pub fn shift(&self) -> (u32, u32) {
        (self.left * TILE_SIZE, self.top * TILE_SIZE)
    }

    /// The new size of the layer's storage.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }
}

impl Command for ExtendLayer {
    fn label(&self) -> &str {
        "Make room on the layer"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let id = self.layer;
        let img = doc.pixels(id).ok_or(DocError::NoSuchLayer(id))?;
        let (iw, ih) = (img.width(), img.height());
        let grown = img.shifted_tiles(self.left, self.top, self.width, self.height);
        let (sx, sy) = self.shift();
        let mask = doc.mask(id).map(|m| {
            // A mask as big as the pixels stays as big; another keeps its own size, moved.
            let mw = if m.width() == iw {
                self.width
            } else {
                m.width() + sx
            };
            let mh = if m.height() == ih {
                self.height
            } else {
                m.height() + sy
            };
            m.shifted_tiles(self.left, self.top, mw, mh)
        });
        let old_image = doc.replace_pixels(id, grown)?;
        let old_mask = match mask {
            Some(m) => doc.set_mask(id, Some(m))?,
            None => None,
        };
        let layer = doc.layer_mut(id).ok_or(DocError::NoSuchLayer(id))?;
        let old_transform = layer.transform;
        layer.transform = Transform::translate(-(sx as f32), -(sy as f32)).then(old_transform);
        self.old = Some((old_image, old_mask, old_transform));
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let id = self.layer;
        let (image, mask, transform) = self.old.take().expect("revert without apply");
        doc.replace_pixels(id, image)?;
        if mask.is_some() {
            doc.set_mask(id, mask)?;
        }
        let layer = doc.layer_mut(id).ok_or(DocError::NoSuchLayer(id))?;
        layer.transform = transform;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::{AddLayer, History};

    fn doc_with_layer() -> (Document, LayerId, History) {
        let mut doc = Document::new(1000, 800, 72.0);
        let mut h = History::default();
        h.execute(
            Box::new(AddLayer::new(None, "Paint", LayerKind::Pixel)),
            &mut doc,
        )
        .unwrap();
        let id = *doc.walk().last().unwrap();
        (doc, id, h)
    }

    #[test]
    fn a_layer_scaled_down_and_moved_right_gets_room_on_the_left_without_moving() {
        let (mut doc, id, mut h) = doc_with_layer();
        doc.pixels_mut(id)
            .unwrap()
            .set_pixel(10, 20, [255, 0, 0, 255]);
        let t =
            Transform::scale_about(0.5, 0.5, (0.0, 0.0)).then(Transform::translate(600.0, 300.0));
        doc.layer_mut(id).unwrap().transform = t;
        let on_page = t.apply((10.5, 20.5));
        let ext = ExtendLayer::for_canvas(&doc, id).expect("room needed");
        // 600 / 0.5 = 1200 layer pixels to the left: five tiles.
        assert_eq!(ext.shift(), (5 * TILE_SIZE, 3 * TILE_SIZE));
        h.execute(Box::new(ext), &mut doc).unwrap();
        let img = doc.pixels(id).unwrap();
        let (x, y) = (10 + 5 * TILE_SIZE, 20 + 3 * TILE_SIZE);
        assert_eq!(img.pixel(x, y), [255, 0, 0, 255]);
        let now = doc
            .effective_transform(id)
            .apply((x as f32 + 0.5, y as f32 + 0.5));
        assert!((now.0 - on_page.0).abs() < 1e-3 && (now.1 - on_page.1).abs() < 1e-3);
        // Every canvas corner maps inside the storage now.
        let inv = doc.effective_transform(id).inverse().unwrap();
        for p in [(0.0, 0.0), (1000.0, 0.0), (0.0, 800.0), (1000.0, 800.0)] {
            let (lx, ly) = inv.apply(p);
            assert!(lx >= 0.0 && ly >= 0.0, "{p:?} -> {lx} {ly}");
            assert!(lx <= img.width() as f32 && ly <= img.height() as f32);
        }
        assert!(ExtendLayer::for_canvas(&doc, id).is_none());
        h.undo(&mut doc).unwrap();
        assert_eq!(doc.layer(id).unwrap().transform, t);
        assert_eq!(doc.pixels(id).unwrap().width(), 1000);
        assert_eq!(doc.pixels(id).unwrap().pixel(10, 20), [255, 0, 0, 255]);
    }

    #[test]
    fn an_untransformed_canvas_sized_layer_needs_no_room() {
        let (doc, id, _) = doc_with_layer();
        assert!(ExtendLayer::for_canvas(&doc, id).is_none());
    }

    #[test]
    fn a_mask_moves_with_the_pixels() {
        let (mut doc, id, mut h) = doc_with_layer();
        let mut m = LayerMask::reveal_all(1000, 800);
        m.tile_for_edit((0, 0))[0] = 7;
        doc.set_mask(id, Some(m)).unwrap();
        doc.layer_mut(id).unwrap().transform = Transform::translate(300.0, 0.0);
        let ext = ExtendLayer::for_canvas(&doc, id).unwrap();
        assert_eq!(ext.shift(), (2 * TILE_SIZE, 0));
        h.execute(Box::new(ext), &mut doc).unwrap();
        let m = doc.mask(id).unwrap();
        assert_eq!(m.value(2 * TILE_SIZE, 0), 7);
        assert_eq!(m.value(0, 0), 255);
        assert_eq!(m.width(), doc.pixels(id).unwrap().width());
    }
}
