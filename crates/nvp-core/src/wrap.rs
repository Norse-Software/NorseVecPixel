//! Text wrap: a layer can push text away. Text frames lay their lines out around the bounding
//! box of every visible layer that has a wrap setting (a margin of free space is kept around it).

use crate::document::{DocError, Document};
use crate::history::Command;
use crate::layer::LayerId;

/// Largest margin around a wrapped layer.
pub const MAX_WRAP_MARGIN: f32 = 500.0;

/// "Text wraps around this layer."
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextWrap {
    /// Free space kept between the layer's box and the text, in pixels.
    pub margin: f32,
}

impl Default for TextWrap {
    fn default() -> Self {
        Self { margin: 12.0 }
    }
}

impl TextWrap {
    pub fn sanitize(&mut self) {
        self.margin = if self.margin.is_finite() {
            self.margin.clamp(0.0, MAX_WRAP_MARGIN)
        } else {
            12.0
        };
    }
}

/// Turns text wrap around a layer on, off or changes its margin.
pub struct SetWrap {
    layer: LayerId,
    new: Option<TextWrap>,
    old: Option<Option<TextWrap>>,
}

impl SetWrap {
    pub fn new(layer: LayerId, wrap: Option<TextWrap>) -> Self {
        Self {
            layer,
            new: wrap,
            old: None,
        }
    }
}

impl Command for SetWrap {
    fn label(&self) -> &str {
        "Text wrap"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        self.old = Some(doc.set_wrap(self.layer, self.new)?);
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let old = self.old.take().expect("revert without apply");
        doc.set_wrap(self.layer, old)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::{AddTextLayer, History, RemoveLayer};
    use crate::{FrameData, LayerKind, TextData, TiledImage, Transform};

    #[test]
    fn a_wrapped_layer_is_an_obstacle_in_the_frames_own_coordinates() {
        let mut doc = Document::new(500, 500, 72.0);
        let mut h = History::new();
        let mut add = AddTextLayer::new("t", None, TextData::default(), TiledImage::new(100, 100))
            .frame(FrameData::fixed(300.0, 200.0))
            .at(Transform::translate(40.0, 60.0));
        add.apply(&mut doc).unwrap();
        let frame = add.id().unwrap();
        h.record(Box::new(add));
        let pad = doc.text(frame).unwrap().padding() as f32;

        let pic = doc.add_layer(None, "Picture", LayerKind::Pixel).unwrap();
        doc.pixels_mut(pic)
            .unwrap()
            .fill_rect(200, 100, 50, 40, [255, 0, 0, 255]);
        assert!(doc.obstacles_for(frame).is_empty(), "no wrap, no obstacle");

        h.execute(
            Box::new(SetWrap::new(pic, Some(TextWrap { margin: 10.0 }))),
            &mut doc,
        )
        .unwrap();
        let o = doc.obstacles_for(frame);
        assert_eq!(o.len(), 1);
        // Canvas box (200,100)-(250,140), grown by 10, minus the frame's place (40,60) and the
        // room around its text box.
        let want = (200.0 - 10.0 - 40.0 - pad, 100.0 - 10.0 - 60.0 - pad);
        assert!(
            (o[0].x0 - want.0).abs() < 0.01 && (o[0].y0 - want.1).abs() < 0.01,
            "{o:?}"
        );
        assert!((o[0].x1 - (250.0 + 10.0 - 40.0 - pad)).abs() < 0.01);
        // The frames handed to the text engine carry them; the stored record does not.
        assert_eq!(doc.chain_frames(frame).0[0].obstacles, o);
        assert!(doc.frame(frame).unwrap().obstacles.is_empty());

        // Hidden layers do not push text.
        doc.layer_mut(pic).unwrap().visible = false;
        assert!(doc.obstacles_for(frame).is_empty());
        doc.layer_mut(pic).unwrap().visible = true;

        // Undo, redo, and delete with undo.
        h.undo(&mut doc).unwrap();
        assert!(doc.wrap(pic).is_none());
        h.redo(&mut doc).unwrap();
        h.execute(Box::new(RemoveLayer::new(pic)), &mut doc)
            .unwrap();
        assert!(doc.obstacles_for(frame).is_empty());
        h.undo(&mut doc).unwrap();
        assert_eq!(doc.wrap(pic), Some(TextWrap { margin: 10.0 }));
    }
}
