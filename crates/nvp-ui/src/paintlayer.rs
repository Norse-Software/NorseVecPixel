//! Where the Brush and the Flood Fill put their paint when the selected layer cannot take it.
//!
//! A shape, a text, a table, a picture frame, a group, an adjustment or nothing at all being
//! selected is no reason to paint somewhere unseen or to turn the selected layer into pixels:
//! a new, empty pixel layer is made right above the selected one, selected, and the paint goes
//! there. The new layer and the paint are one undo step.

use nvp_core::{Command, LayerId, LayerKind, SelectOp, StrokeRecorder};

use crate::app::Ui;

/// How many layers made for paint are remembered for Undo and Redo (`Ui::paint_layers`).
const KEEP_PAINT_LAYERS: usize = 64;

/// Where paint goes for the layer that is selected now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaintTarget {
    /// A plain pixel layer that can be painted on.
    Layer(LayerId),
    /// A plain pixel layer that cannot take paint now (hidden or locked): why.
    Blocked(String),
    /// Anything else (or nothing): the paint goes on a new pixel layer above it.
    NewLayer,
}

impl Ui {
    /// Whether `id` is a pixel layer that holds only pixels: not a shape, text, table or
    /// picture frame (those are pixel layers drawn from their settings).
    pub fn is_plain_pixel_layer(&self, id: LayerId) -> bool {
        self.doc
            .layer(id)
            .is_some_and(|l| l.kind == LayerKind::Pixel)
            && self.doc.text(id).is_none()
            && self.doc.vector(id).is_none()
            && self.doc.table(id).is_none()
            && self.doc.imageframe(id).is_none()
    }

    /// Where the Brush and the Flood Fill put paint for the selected layer.
    pub fn paint_target(&self) -> PaintTarget {
        let Some(id) = self.selected else {
            return PaintTarget::NewLayer;
        };
        let Some(layer) = self.doc.layer(id) else {
            return PaintTarget::NewLayer;
        };
        if !self.is_plain_pixel_layer(id) {
            return PaintTarget::NewLayer;
        }
        if layer.locked {
            PaintTarget::Blocked(format!(
                "\"{}\" is locked: unlock it to paint on it",
                layer.name
            ))
        } else if !layer.visible {
            PaintTarget::Blocked(format!(
                "\"{}\" is hidden: show it to paint on it",
                layer.name
            ))
        } else {
            PaintTarget::Layer(id)
        }
    }

    /// Makes a new, empty pixel layer right above the selected layer (above the group that
    /// gives it effects of its own, so those effects keep acting on it alone; on top of
    /// everything when nothing is selected) and selects it. The commands are applied but not
    /// recorded: the caller folds them into the step of the paint. Returns the layer and the
    /// commands, or a reason.
    pub fn new_paint_layer(&mut self) -> Result<(LayerId, Vec<Box<dyn Command>>), String> {
        if !self.has_document {
            return Err("Create or open a document first".into());
        }
        let anchor = self.selected.filter(|&id| self.doc.layer(id).is_some());
        // A layer (or one of its effects) inside the group made for its own effects: the new
        // layer goes above that group.
        let anchor = anchor.map(|id| match self.doc.layer(id).and_then(|l| l.parent) {
            Some(p) if crate::layertree::effect_wrapper(&self.doc, p).is_some() => p,
            _ => id,
        });
        let parent = anchor.and_then(|id| self.doc.layer(id).and_then(|l| l.parent));
        self.layer_counter += 1;
        let name = format!("Pixel layer {}", self.layer_counter);
        let mut add = nvp_core::AddLayer::new(parent, name, LayerKind::Pixel);
        add.apply(&mut self.doc)
            .map_err(|e| format!("Could not add a layer to paint on: {e}"))?;
        let new = add.id().ok_or("Could not add a layer to paint on")?;
        let mut done: Vec<Box<dyn Command>> = vec![Box::new(add)];
        if let Some(anchor) = anchor {
            let siblings = match parent {
                Some(p) => self
                    .doc
                    .layer(p)
                    .map(|g| g.children.clone())
                    .unwrap_or_default(),
                None => self.doc.roots().to_vec(),
            };
            if let Some(at) = siblings.iter().position(|&c| c == anchor) {
                let mut mv = nvp_core::MoveLayer::new(new, parent, at + 1);
                if mv.apply(&mut self.doc).is_ok() {
                    done.push(Box::new(mv));
                }
            }
        }
        self.select_only(new);
        self.edit_mask = false;
        Ok((new, done))
    }

    /// Remembers that a recorded paint step made layer `new` while `previous` was selected, so
    /// Undo selects `previous` again and Redo selects `new` ([`Ui::follow_paint_layers`]).
    pub(crate) fn note_paint_layer(&mut self, new: LayerId, previous: Option<LayerId>) {
        self.paint_layers.retain(|(id, _)| *id != new);
        self.paint_layers.push((new, previous));
        if self.paint_layers.len() > KEEP_PAINT_LAYERS {
            self.paint_layers.remove(0);
        }
    }

    /// Which of the remembered paint layers are in the document now (taken before an undo or
    /// redo, for [`Ui::follow_paint_layers`]).
    pub(crate) fn paint_layers_present(&self) -> Vec<bool> {
        self.paint_layers
            .iter()
            .map(|(id, _)| self.doc.layer(*id).is_some())
            .collect()
    }

    /// After an undo (`undone`) or redo: a step that took away a layer made for paint selects
    /// the layer that was selected before it was made; a step that brought it back selects it.
    pub(crate) fn follow_paint_layers(&mut self, before: &[bool], undone: bool) {
        let found =
            self.paint_layers
                .iter()
                .zip(before)
                .rev()
                .find_map(|(&(new, previous), &was)| {
                    let now = self.doc.layer(new).is_some();
                    match (undone, was, now) {
                        (true, true, false) => {
                            Some(previous.filter(|&p| self.doc.layer(p).is_some()))
                        }
                        (false, false, true) => Some(Some(new)),
                        _ => None,
                    }
                });
        match found {
            Some(Some(id)) => self.select_only(id),
            Some(None) => {
                self.selected = None;
                self.extra_selected.clear();
            }
            None => return,
        }
        self.edit_mask = false;
    }

    /// The note shown when paint went on a new layer above `anchor_name` (or on top).
    fn new_layer_note(anchor_name: Option<String>, what: &str) -> String {
        match anchor_name {
            Some(n) => format!("{what} on a new pixel layer above \"{n}\" (Ctrl+Z undoes both)"),
            None => format!("{what} on a new pixel layer (Ctrl+Z undoes both)"),
        }
    }

    /// Before a Brush stroke starts when the selected layer cannot take paint: makes the new
    /// layer, records it as an undo step that the stroke's step takes in
    /// (`canvas::finish_stroke`), and says so. Returns the layer.
    pub(crate) fn start_paint_on_new_layer(&mut self) -> Option<LayerId> {
        let anchor_name = self
            .selected
            .and_then(|id| self.doc.layer(id))
            .map(|l| l.name.clone());
        let before = self.history.len();
        let previous = self.selected;
        match self.new_paint_layer() {
            Ok((id, done)) => {
                self.history
                    .record(Box::new(nvp_core::Batch::applied("New layer", done)));
                if self.paint_room.is_none() {
                    self.paint_room = Some(before);
                }
                self.paint_made_layer = Some(previous);
                self.message = Some(Self::new_layer_note(anchor_name, "Painting"));
                Some(id)
            }
            Err(e) => {
                self.message = Some(e);
                None
            }
        }
    }

    /// The Flood Fill tool at canvas pixel (`x`, `y`). On a plain pixel layer it fills the
    /// area of similar colour of that layer. With anything else selected (a shape, text,
    /// table, picture frame, group, adjustment, or nothing) it fills the area of similar colour
    /// of the picture as it is seen (all layers) on a new pixel layer above the selected one:
    /// one undo step, with a note.
    pub fn flood_fill_at(&mut self, x: u32, y: u32) {
        self.end_quick_mask();
        if !self.has_document {
            self.message = Some("Create or open a document first".into());
            return;
        }
        let (w, h) = self.doc.canvas_size();
        if x >= w || y >= h {
            return;
        }
        self.anim_cel_paint_redirect();
        match self.paint_target() {
            PaintTarget::Blocked(why) => self.message = Some(why),
            PaintTarget::Layer(layer) => match self.wand_at(layer, x, y) {
                Some(region) => self.fill_region(Some(region), false, "Bucket fill"),
                None => self.message = Some("Select a pixel layer first".into()),
            },
            PaintTarget::NewLayer => self.flood_fill_new_layer(x, y),
        }
    }

    /// The picture as it is seen (every visible layer), as an 8-bit image on the canvas grid.
    fn seen_picture(&self) -> nvp_core::TiledImage {
        let (w, h) = self.doc.canvas_size();
        let px = self.picture_pixels(None);
        let mut bytes = Vec::with_capacity(px.len() * 4);
        for p in px {
            let straight = if p[3] > 0.0 {
                [p[0] / p[3], p[1] / p[3], p[2] / p[3], p[3]]
            } else {
                [0.0; 4]
            };
            bytes.extend_from_slice(&nvp_color::linear_to_rgba8(straight));
        }
        let mut img = nvp_core::TiledImage::new(w, h);
        img.blit_rgba8(0, 0, w, h, &bytes);
        img
    }

    fn flood_fill_new_layer(&mut self, x: u32, y: u32) {
        let anchor_name = self
            .selected
            .and_then(|id| self.doc.layer(id))
            .map(|l| l.name.clone());
        let seen = self.seen_picture();
        let mut region =
            nvp_raster::magic_wand(&seen, x, y, self.wand_tolerance, self.wand_contiguous);
        if let Some(sel) = self.doc.selection() {
            region.combine(sel, SelectOp::Intersect);
        }
        if region.is_empty() {
            self.message = Some("Nothing to fill there".into());
            return;
        }
        let previous = self.selected;
        let (layer, mut done) = match self.new_paint_layer() {
            Ok(v) => v,
            Err(e) => {
                self.message = Some(e);
                return;
            }
        };
        let mut rec = StrokeRecorder::new(layer);
        let (color, opacity) = (self.brush.color, self.brush.opacity);
        if let Some(img) = self.doc.pixels_mut(layer) {
            nvp_raster::fill_mask(img, &mut rec, &region, color, opacity, false);
        }
        match self.doc.pixels(layer).and_then(|img| rec.finish(img)) {
            Some(cmd) => {
                done.push(Box::new(cmd.labelled("Bucket fill")));
                self.history
                    .record(Box::new(nvp_core::Batch::applied("Bucket fill", done)));
                self.note_paint_layer(layer, previous);
                self.message = Some(Self::new_layer_note(anchor_name, "Filled"));
            }
            None => {
                // Nothing was painted: take the new layer away again.
                for mut c in done.into_iter().rev() {
                    let _ = c.revert(&mut self.doc);
                }
                self.selected = previous;
                self.message = Some("Nothing to fill there".into());
            }
        }
    }
}
