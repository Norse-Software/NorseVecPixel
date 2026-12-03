//! Changing between 8 and 16 bits per channel.

use std::collections::HashMap;

use crate::document::{DocError, Document};
use crate::history::Command;
use crate::layer::LayerId;
use crate::pixels::{Depth, TiledImage};

/// Converts the whole document to 8 or 16 bits per channel. Going up loses nothing; going down
/// rounds every value, and undo brings the 16-bit values back.
pub struct ConvertDepth {
    to: Depth,
    /// The pictures as they were (tiles are shared, so this costs little until they change).
    before: Option<(Depth, HashMap<LayerId, TiledImage>)>,
}

impl ConvertDepth {
    /// To 16 bits (`true`) or 8 bits (`false`).
    pub fn new(deep: bool) -> Self {
        Self::to(if deep { Depth::U16 } else { Depth::U8 })
    }

    /// To any depth.
    pub fn to(depth: Depth) -> Self {
        Self {
            to: depth,
            before: None,
        }
    }
}

impl Command for ConvertDepth {
    fn label(&self) -> &str {
        match self.to {
            Depth::U8 => "Convert to 8 bits",
            Depth::U16 => "Convert to 16 bits",
            Depth::F32 => "Convert to 32 bits",
        }
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let was = doc.depth();
        let images: HashMap<LayerId, TiledImage> = doc
            .layer_slots()
            .iter()
            .flatten()
            .filter_map(|l| doc.pixels(l.id).map(|p| (l.id, p.clone())))
            .collect();
        self.before = Some((was, images));
        doc.set_depth(self.to);
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let Some((was, images)) = self.before.take() else {
            return Ok(());
        };
        doc.set_depth(was);
        for (id, img) in images {
            if let Some(slot) = doc.pixels_mut(id) {
                *slot = img;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn converting_to_float_and_back_undoes_cleanly() {
        let mut doc = Document::new(40, 30, 72.0);
        let a = doc.add_layer(None, "a", LayerKind::Pixel).unwrap();
        doc.pixels_mut(a)
            .unwrap()
            .set_pixel(3, 3, [10, 20, 30, 255]);
        let mut up = ConvertDepth::to(Depth::F32);
        up.apply(&mut doc).unwrap();
        assert!(doc.is_float() && doc.pixels(a).unwrap().is_float());
        let b = doc.add_layer(None, "b", LayerKind::Pixel).unwrap();
        assert!(
            doc.pixels(b).unwrap().is_float(),
            "new layers follow the document"
        );
        doc.pixels_mut(a)
            .unwrap()
            .set_pixel_f32(4, 4, [5.0, 0.0, 0.0, 1.0]);
        let mut down = ConvertDepth::new(false);
        down.apply(&mut doc).unwrap();
        assert_eq!(doc.pixels(a).unwrap().pixel(4, 4), [255, 0, 0, 255]);
        down.revert(&mut doc).unwrap();
        assert_eq!(
            doc.pixels(a).unwrap().pixel_f32(4, 4)[0],
            5.0,
            "the HDR value is back"
        );
        up.revert(&mut doc).unwrap();
        assert_eq!(doc.depth(), Depth::U8);
    }

    use super::*;
    use crate::layer::LayerKind;

    #[test]
    fn converting_up_and_down_changes_the_depth_and_undo_restores_everything() {
        let mut doc = Document::new(40, 30, 72.0);
        let a = doc.add_layer(None, "a", LayerKind::Pixel).unwrap();
        doc.pixels_mut(a)
            .unwrap()
            .set_pixel(3, 3, [10, 20, 30, 255]);
        let mut up = ConvertDepth::new(true);
        up.apply(&mut doc).unwrap();
        assert!(doc.is_deep() && doc.pixels(a).unwrap().is_deep());
        assert_eq!(
            doc.pixels(a).unwrap().pixel16(3, 3),
            [2570, 5140, 7710, 65535]
        );
        // A layer added now is deep from the start.
        let b = doc.add_layer(None, "b", LayerKind::Pixel).unwrap();
        assert!(doc.pixels(b).unwrap().is_deep());
        // A real 16-bit value, then down: rounded; undo of the down step brings it back.
        doc.pixels_mut(a)
            .unwrap()
            .set_pixel16(4, 4, [1000, 2000, 3000, 65535]);
        let mut down = ConvertDepth::new(false);
        down.apply(&mut doc).unwrap();
        assert!(!doc.is_deep() && !doc.pixels(a).unwrap().is_deep());
        assert_eq!(doc.pixels(a).unwrap().pixel(4, 4), [4, 8, 12, 255]);
        down.revert(&mut doc).unwrap();
        assert!(doc.is_deep());
        assert_eq!(
            doc.pixels(a).unwrap().pixel16(4, 4),
            [1000, 2000, 3000, 65535]
        );
        up.revert(&mut doc).unwrap();
        assert!(!doc.is_deep() && !doc.pixels(a).unwrap().is_deep());
        assert_eq!(doc.pixels(a).unwrap().pixel(3, 3), [10, 20, 30, 255]);
    }
}
