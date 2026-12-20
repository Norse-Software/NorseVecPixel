//! Stickers: a die-cut border round a picture on a transparent canvas.
//!
//! The border is the live `Filter::StickerOutline` (`nvp_raster::sticker` is the reference, the
//! GPU jump flood the fast path), so it stays editable; this module only adds the layout around
//! it: the picture's layer gets the outline (in a group of its own, as for any live filter) and
//! the canvas is cut to the sticker's size plus a margin, transparent all round.

use nvp_core::filter::StickerOutline;
use nvp_core::{AddFilterLayer, Filter, LayerId, LayerKind, history::MAX_CANVAS_SIDE};

use crate::app::Ui;
use crate::crop::CropBox;

/// What `Ui::make_sticker` should do.
#[derive(Clone, Copy, Debug)]
pub struct StickerSpec {
    pub outline: StickerOutline,
    /// Transparent room left round the outer edge of the outline, in pixels.
    pub margin: u32,
    /// Cut the canvas to the sticker (else the canvas stays as it is).
    pub fit_canvas: bool,
    /// Make that canvas square (stickers are often posted as squares), the sticker centred.
    pub square: bool,
}

impl Default for StickerSpec {
    fn default() -> Self {
        StickerSpec {
            outline: StickerOutline::standard(),
            margin: 8,
            fit_canvas: true,
            square: false,
        }
    }
}

/// What `Ui::make_sticker` made.
#[derive(Clone, Copy, Debug)]
pub struct StickerMade {
    /// The outline's filter layer.
    pub filter: LayerId,
    /// The group that holds the picture and its outline.
    pub group: Option<LayerId>,
    /// The canvas afterwards.
    pub canvas: (u32, u32),
}

/// The canvas box that holds `bounds` (x0, y0, x1, y1 in canvas pixels) with `room` pixels all
/// round it, square when asked; `None` when it would be too big for a canvas.
pub fn sticker_box(bounds: (f32, f32, f32, f32), room: f32, square: bool) -> Option<CropBox> {
    let finite = [bounds.0, bounds.1, bounds.2, bounds.3, room]
        .iter()
        .all(|v| v.is_finite());
    if !finite {
        return None;
    }
    let mut b = CropBox {
        x0: (bounds.0 - room).floor() as i32,
        y0: (bounds.1 - room).floor() as i32,
        x1: (bounds.2 + room).ceil() as i32,
        y1: (bounds.3 + room).ceil() as i32,
    };
    if square {
        let side = b.width().max(b.height());
        let (cx, cy) = ((b.x0 + b.x1) / 2, (b.y0 + b.y1) / 2);
        b = CropBox {
            x0: cx - side / 2,
            y0: cy - side / 2,
            x1: cx - side / 2 + side,
            y1: cy - side / 2 + side,
        };
    }
    let (w, h) = (b.width(), b.height());
    (w >= 1 && h >= 1 && w as u32 <= MAX_CANVAS_SIDE && h as u32 <= MAX_CANVAS_SIDE).then_some(b)
}

impl Ui {
    /// Gives `layer` a sticker outline and cuts the canvas to the sticker. Records ordinary undo
    /// steps (the caller folds them, as `api_run` does). Nothing changes on an error.
    pub fn make_sticker(
        &mut self,
        layer: LayerId,
        spec: &StickerSpec,
    ) -> Result<StickerMade, String> {
        let Some(l) = self.doc.layer(layer) else {
            return Err("that layer does not exist".into());
        };
        if matches!(l.kind, LayerKind::Adjustment | LayerKind::LiveFilter) {
            return Err("an adjustment or filter layer has no picture to outline".into());
        }
        let Some(rect) = self.doc.canvas_bounds(layer) else {
            return Err("the layer has no pixels to outline".into());
        };
        if rect.width() <= 0.0 || rect.height() <= 0.0 {
            return Err("the layer is empty: there is nothing to outline".into());
        }
        let room = spec.outline.reach() + spec.margin as f32;
        let target = if spec.fit_canvas {
            Some(
                sticker_box((rect.x0, rect.y0, rect.x1, rect.y1), room, spec.square)
                    .ok_or("the sticker would not fit in a canvas")?,
            )
        } else {
            None
        };
        self.select_only(layer);
        let filter = Filter::StickerOutline(spec.outline);
        let Some(new) = self.add_effect_layer("Sticker outline", move |parent| {
            Box::new(AddFilterLayer::new(parent, "Sticker outline", filter))
        }) else {
            return Err(self
                .message
                .clone()
                .unwrap_or_else(|| "could not add the outline".into()));
        };
        if let Some(b) = target {
            self.crop_canvas(b);
        }
        Ok(StickerMade {
            filter: new,
            group: self.doc.layer(new).and_then(|l| l.parent),
            canvas: self.doc.canvas_size(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sticker_box_holds_the_picture_and_the_room_and_can_be_square() {
        let b = sticker_box((10.2, 20.7, 50.1, 40.0), 12.0, false).unwrap();
        assert_eq!((b.x0, b.y0, b.x1, b.y1), (-2, 8, 63, 52));
        let s = sticker_box((10.2, 20.7, 50.1, 40.0), 12.0, true).unwrap();
        assert_eq!(s.width(), s.height());
        assert!(s.x0 <= b.x0 && s.x1 >= b.x1 && s.y0 <= b.y0 && s.y1 >= b.y1);
        assert!(sticker_box((0.0, 0.0, 1e9, 10.0), 1.0, false).is_none());
        assert!(sticker_box((f32::NAN, 0.0, 5.0, 5.0), 1.0, false).is_none());
    }
}
