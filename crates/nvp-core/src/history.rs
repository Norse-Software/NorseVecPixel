//! Undo/redo as the command pattern. Every change to the document goes through `Command`.

use crate::adjust::Adjustment;
use crate::blend::BlendMode;
use crate::document::{DocError, Document, Page, Removed};
use crate::filter::Filter;
use crate::layer::{LayerId, LayerKind};
use crate::mask::LayerMask;
use crate::pixels::{TILE_SIZE, Tile, TileKey};
use crate::selection::TiledMask;
use crate::transform::Transform;

pub trait Command {
    fn label(&self) -> &str;
    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError>;
    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError>;
}

/// Gives every step a number no other step of any history has, so a place in a history (the
/// newest step done) can be recognised again after undo and redo.
static NEXT_STEP: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn next_step() -> u64 {
    NEXT_STEP.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

#[derive(Default)]
pub struct History {
    done: Vec<Box<dyn Command>>,
    undone: Vec<Box<dyn Command>>,
    /// The numbers of the steps in `done` and `undone`, in the same order.
    done_ids: Vec<u64>,
    undone_ids: Vec<u64>,
    /// The number of the newest step that was forgotten (0 = none): the state with nothing left
    /// to undo.
    floor: u64,
    /// The state the document was saved in (`mark_saved`), with the caller's extra check value.
    saved: Option<(u64, u64)>,
    /// The most steps kept to undo (0 = no limit): the oldest are forgotten first.
    limit: usize,
}

impl History {
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets how many steps can be undone (0 = no limit). Older steps are dropped at once.
    pub fn set_limit(&mut self, limit: usize) {
        self.limit = limit;
        self.trim();
    }

    fn trim(&mut self) {
        if self.limit > 0 && self.done.len() > self.limit {
            let extra = self.done.len() - self.limit;
            self.done.drain(..extra);
            if let Some(&last) = self.done_ids.get(extra - 1) {
                self.floor = last;
            }
            self.done_ids.drain(..extra);
        }
    }

    /// Runs the command. On failure neither document nor history changes.
    /// A new command discards the redo stack.
    pub fn execute(
        &mut self,
        mut cmd: Box<dyn Command>,
        doc: &mut Document,
    ) -> Result<(), DocError> {
        cmd.apply(doc)?;
        self.push(cmd);
        Ok(())
    }

    fn push(&mut self, cmd: Box<dyn Command>) {
        self.done.push(cmd);
        self.done_ids.push(next_step());
        self.undone.clear();
        self.undone_ids.clear();
        self.trim();
    }

    /// Where the history stands: the number of the newest step done (or of the newest one
    /// forgotten, 0 for a fresh history).
    fn state(&self) -> u64 {
        self.done_ids.last().copied().unwrap_or(self.floor)
    }

    /// A number for where the history stands (the newest step done): it changes with every
    /// new step, undo and redo, and two different places never share it.
    pub fn state_id(&self) -> u64 {
        self.state()
    }

    /// The label of the newest step done.
    pub fn last_label(&self) -> Option<&str> {
        self.done.last().map(|c| c.label())
    }

    /// Remembers that the document is saved (or unchanged) in the state the history is in now.
    /// `extra` is a value of the caller's choice for changes that are no undo steps (the
    /// snapshots): `at_saved` only says yes when it is the same again.
    pub fn mark_saved(&mut self, extra: u64) {
        self.saved = Some((self.state(), extra));
    }

    /// Whether undo and redo have brought the history back to the state `mark_saved` remembered.
    pub fn at_saved(&self, extra: u64) -> bool {
        self.saved == Some((self.state(), extra))
    }

    /// Records a command whose effect has ALREADY been applied (e.g. a brush stroke that was
    /// painted live while the mouse moved).
    pub fn record(&mut self, cmd: Box<dyn Command>) {
        self.push(cmd);
    }

    pub fn undo(&mut self, doc: &mut Document) -> Result<bool, DocError> {
        let Some(mut cmd) = self.done.pop() else {
            return Ok(false);
        };
        match cmd.revert(doc) {
            Ok(()) => {
                self.undone.push(cmd);
                if let Some(id) = self.done_ids.pop() {
                    self.undone_ids.push(id);
                }
                Ok(true)
            }
            Err(e) => {
                self.done.push(cmd);
                Err(e)
            }
        }
    }

    pub fn redo(&mut self, doc: &mut Document) -> Result<bool, DocError> {
        let Some(mut cmd) = self.undone.pop() else {
            return Ok(false);
        };
        match cmd.apply(doc) {
            Ok(()) => {
                self.done.push(cmd);
                if let Some(id) = self.undone_ids.pop() {
                    self.done_ids.push(id);
                }
                Ok(true)
            }
            Err(e) => {
                self.undone.push(cmd);
                Err(e)
            }
        }
    }

    /// How many steps can be undone.
    pub fn len(&self) -> usize {
        self.done.len()
    }

    pub fn is_empty(&self) -> bool {
        self.done.is_empty()
    }

    /// Takes the newest `n` steps out of the history (they stay applied to the document), oldest
    /// first. Used to fold what an operation did into a transaction.
    pub fn take_last(&mut self, n: usize) -> Vec<Box<dyn Command>> {
        let at = self.done.len().saturating_sub(n);
        if at < self.done.len() {
            // The document keeps changes that no step stands for now: the saved state can no
            // longer be told by the steps.
            self.saved = None;
        }
        self.done_ids.truncate(at);
        self.done.split_off(at)
    }

    /// Names of executed commands, oldest first (for the History panel).
    pub fn labels(&self) -> impl Iterator<Item = &str> {
        self.done.iter().map(|c| c.label())
    }
}

pub struct AddLayer {
    parent: Option<LayerId>,
    name: String,
    kind: LayerKind,
    id: Option<LayerId>,
    stash: Option<Removed>,
}

impl AddLayer {
    pub fn new(parent: Option<LayerId>, name: impl Into<String>, kind: LayerKind) -> Self {
        Self {
            parent,
            name: name.into(),
            kind,
            id: None,
            stash: None,
        }
    }

    /// The id the layer got once the command has run.
    pub fn id(&self) -> Option<LayerId> {
        self.id
    }
}

impl Command for AddLayer {
    fn label(&self) -> &str {
        "New layer"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        match self.stash.take() {
            Some(removed) => doc.restore(removed),
            None => {
                self.id = Some(doc.add_layer(self.parent, self.name.clone(), self.kind)?);
                Ok(())
            }
        }
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let id = self.id.expect("revert without apply");
        self.stash = Some(doc.remove_layer(id)?);
        Ok(())
    }
}

pub struct RemoveLayer {
    id: LayerId,
    stash: Option<Removed>,
}

impl RemoveLayer {
    pub fn new(id: LayerId) -> Self {
        Self { id, stash: None }
    }
}

impl Command for RemoveLayer {
    fn label(&self) -> &str {
        "Delete layer"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        self.stash = Some(doc.remove_layer(self.id)?);
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        match self.stash.take() {
            Some(removed) => doc.restore(removed),
            None => Ok(()),
        }
    }
}

/// Sets one scalar/flag property on a layer and remembers the old value.
macro_rules! property_command {
    ($(#[$m:meta])* $name:ident, $ty:ty, $field:ident, $label:expr) => {
        $(#[$m])*
        pub struct $name {
            id: LayerId,
            new: $ty,
            old: Option<$ty>,
        }

        impl $name {
            pub fn new(id: LayerId, value: $ty) -> Self {
                Self { id, new: value, old: None }
            }
        }

        impl Command for $name {
            fn label(&self) -> &str {
                $label
            }

            fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
                let l = doc.layer_mut(self.id).ok_or(DocError::NoSuchLayer(self.id))?;
                self.old = Some(std::mem::replace(&mut l.$field, self.new));
                Ok(())
            }

            fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
                let l = doc.layer_mut(self.id).ok_or(DocError::NoSuchLayer(self.id))?;
                l.$field = self.old.expect("revert without apply");
                Ok(())
            }
        }
    };
}

property_command!(SetVisible, bool, visible, "Show/hide layer");
property_command!(SetLocked, bool, locked, "Lock/unlock layer");
property_command!(SetMaskEnabled, bool, mask_enabled, "Enable/disable mask");
property_command!(SetClipped, bool, clipped, "Clipping mask");
property_command!(SetFillOpacity, f32, fill_opacity, "Change fill opacity");
property_command!(
    SetBlendIf,
    Option<crate::blendif::BlendIf>,
    blend_if,
    "Change blend ranges"
);
property_command!(SetTag, u8, tag, "Colour tag");
property_command!(
    SetGroupMode,
    crate::livegroup::GroupMode,
    group_mode,
    "Change group mode"
);
property_command!(SetOpacity, f32, opacity, "Change opacity");
property_command!(SetTransform, Transform, transform, "Transform layer");
property_command!(SetBlendMode, BlendMode, blend, "Change blend mode");

pub struct RenameLayer {
    id: LayerId,
    new: String,
    /// The name and `name_from_text` before.
    old: Option<(String, bool)>,
}

impl RenameLayer {
    pub fn new(id: LayerId, name: impl Into<String>) -> Self {
        Self {
            id,
            new: name.into(),
            old: None,
        }
    }
}

impl Command for RenameLayer {
    fn label(&self) -> &str {
        "Rename layer"
    }

    /// A name given by hand: a text layer stops taking its name from its words.
    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let l = doc
            .layer_mut(self.id)
            .ok_or(DocError::NoSuchLayer(self.id))?;
        let name = std::mem::replace(&mut l.name, self.new.clone());
        let auto = std::mem::replace(&mut l.name_from_text, false);
        self.old = Some((name, auto));
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let l = doc
            .layer_mut(self.id)
            .ok_or(DocError::NoSuchLayer(self.id))?;
        let (name, auto) = self.old.take().expect("revert without apply");
        l.name = name;
        l.name_from_text = auto;
        Ok(())
    }
}

/// Moves a layer to another position or parent.
pub struct MoveLayer {
    id: LayerId,
    parent: Option<LayerId>,
    index: usize,
    from: Option<(Option<LayerId>, usize)>,
}

impl MoveLayer {
    pub fn new(id: LayerId, parent: Option<LayerId>, index: usize) -> Self {
        Self {
            id,
            parent,
            index,
            from: None,
        }
    }
}

impl Command for MoveLayer {
    fn label(&self) -> &str {
        "Move layer"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        self.from = Some(doc.move_layer(self.id, self.parent, self.index)?);
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let (parent, index) = self.from.expect("revert without apply");
        doc.move_layer(self.id, parent, index)?;
        Ok(())
    }
}

pub struct DuplicateLayer {
    source: LayerId,
    copy: Option<LayerId>,
    stash: Option<Removed>,
}

impl DuplicateLayer {
    pub fn new(source: LayerId) -> Self {
        Self {
            source,
            copy: None,
            stash: None,
        }
    }

    /// The id of the copy once the command has run.
    pub fn copy(&self) -> Option<LayerId> {
        self.copy
    }
}

impl Command for DuplicateLayer {
    fn label(&self) -> &str {
        "Duplicate layer"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        match self.stash.take() {
            Some(removed) => doc.restore(removed),
            None => {
                self.copy = Some(doc.duplicate_layer(self.source)?);
                Ok(())
            }
        }
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let copy = self.copy.expect("revert without apply");
        self.stash = Some(doc.remove_layer(copy)?);
        Ok(())
    }
}

/// Adds a new pixel layer holding an image: centred on the canvas, and scaled down to fit if it
/// is larger than the canvas (nothing is cut off).
pub struct PlaceImage {
    name: String,
    parent: Option<LayerId>,
    size: (u32, u32),
    data: Vec<u8>,
    /// The same picture with 16 bits per channel (then `data` is empty).
    data16: Option<Vec<u16>>,
    /// Or as linear floating-point values (then `data` is empty).
    data32: Option<Vec<f32>>,
    /// Keep the real pixel size: no scaling down to the canvas (the layer may reach beyond it).
    keep_size: bool,
    id: Option<LayerId>,
    stash: Option<Removed>,
}

impl PlaceImage {
    /// Places the picture at its real size (centred, never scaled down), even when it is
    /// larger than the canvas.
    pub fn real_size(mut self) -> Self {
        self.keep_size = true;
        self
    }

    /// `data` is linear RGBA floats (straight alpha), `size.0 * size.1 * 4` values, values above 1
    /// allowed. In an 8-bit or 16-bit document they are encoded and clipped.
    pub fn new32(
        name: impl Into<String>,
        parent: Option<LayerId>,
        size: (u32, u32),
        data: Vec<f32>,
    ) -> Self {
        Self {
            data32: Some(data),
            ..Self::new(name, parent, size, Vec::new())
        }
    }

    /// `data` is RGBA16, straight alpha, sRGB colour, `size.0 * size.1 * 4` values. In an 8-bit
    /// document the values are rounded to 8 bits.
    pub fn new16(
        name: impl Into<String>,
        parent: Option<LayerId>,
        size: (u32, u32),
        data: Vec<u16>,
    ) -> Self {
        Self {
            data16: Some(data),
            ..Self::new(name, parent, size, Vec::new())
        }
    }

    /// `data` is RGBA8, straight alpha, sRGB colour, `size.0 * size.1 * 4` bytes.
    pub fn new(
        name: impl Into<String>,
        parent: Option<LayerId>,
        size: (u32, u32),
        data: Vec<u8>,
    ) -> Self {
        Self {
            name: name.into(),
            parent,
            size,
            data,
            data16: None,
            data32: None,
            keep_size: false,
            id: None,
            stash: None,
        }
    }

    pub fn id(&self) -> Option<LayerId> {
        self.id
    }
}

impl Command for PlaceImage {
    fn label(&self) -> &str {
        "Place image"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        if let Some(removed) = self.stash.take() {
            return doc.restore(removed);
        }
        let (w, h) = self.size;
        let n = (w as usize) * (h as usize) * 4;
        let have = match (&self.data32, &self.data16) {
            (Some(d), _) => d.len(),
            (None, Some(d)) => d.len(),
            _ => self.data.len(),
        };
        if w == 0 || h == 0 || have < n {
            return Err(DocError::Invalid("the picture has no usable size".into()));
        }
        let id = doc.add_layer(self.parent, self.name.clone(), LayerKind::Pixel)?;
        self.id = Some(id);
        // The layer keeps the whole picture (its storage is as big as the picture, not as big as
        // the canvas), so nothing is cut off. A picture larger than the canvas is scaled down to
        // fit, any picture is centred; both through the layer's transform, so it can be moved
        // and scaled again without losing anything.
        let mut img = match doc.depth() {
            crate::Depth::U8 => crate::TiledImage::new(w, h),
            crate::Depth::U16 => crate::TiledImage::new_deep(w, h),
            crate::Depth::F32 => crate::TiledImage::new_float(w, h),
        };
        match (&self.data32, &self.data16) {
            (Some(d32), _) => img.blit_rgba32f(0, 0, w, h, d32),
            (None, Some(d16)) => img.blit_rgba16(0, 0, w, h, d16),
            _ => img.blit_rgba8(0, 0, w, h, &self.data),
        }
        if let Some(slot) = doc.pixels_mut(id) {
            *slot = img;
        }
        let (cw, ch) = doc.canvas_size();
        let scale = if self.keep_size {
            1.0
        } else {
            (cw as f32 / w as f32).min(ch as f32 / h as f32).min(1.0)
        };
        let tx = ((cw as f32 - w as f32 * scale) / 2.0).round();
        let ty = ((ch as f32 - h as f32 * scale) / 2.0).round();
        let placement = if scale < 1.0 {
            Transform::scale_about(scale, scale, (0.0, 0.0)).then(Transform::translate(tx, ty))
        } else {
            Transform::translate(tx, ty)
        };
        if let Some(l) = doc.layer_mut(id) {
            l.transform = placement;
        }
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let id = self.id.expect("revert without apply");
        self.stash = Some(doc.remove_layer(id)?);
        Ok(())
    }
}

/// Adds a text layer: a pixel layer holding the rendered text, plus the text record that keeps
/// it editable. The pixels are made by the caller (`nvp-text`), as the core cannot render.
pub struct AddTextLayer {
    name: String,
    parent: Option<LayerId>,
    data: crate::text::TextData,
    frame: crate::frame::FrameData,
    pixels: Option<crate::TiledImage>,
    transform: Transform,
    /// The layer's name follows its words (see `Layer::name_from_text`).
    name_from_text: bool,
    id: Option<LayerId>,
    stash: Option<Removed>,
}

impl AddTextLayer {
    pub fn new(
        name: impl Into<String>,
        parent: Option<LayerId>,
        data: crate::text::TextData,
        pixels: crate::TiledImage,
    ) -> Self {
        Self {
            name: name.into(),
            parent,
            data,
            frame: crate::frame::FrameData::default(),
            pixels: Some(pixels),
            transform: Transform::IDENTITY,
            name_from_text: false,
            id: None,
            stash: None,
        }
    }

    /// Names the layer after its words (`text::text_layer_name`) instead of the given name, and
    /// keeps it that way while the text changes, until the layer is renamed by hand.
    pub fn named_from_text(mut self) -> Self {
        self.name = crate::text::text_layer_name(&self.data.text);
        self.name_from_text = true;
        self
    }

    /// The frame the text sits in (an auto-size one without this).
    pub fn frame(mut self, frame: crate::frame::FrameData) -> Self {
        self.frame = frame;
        self
    }

    /// Where the layer's picture sits (the text's position on the canvas).
    pub fn at(mut self, transform: Transform) -> Self {
        self.transform = transform;
        self
    }

    pub fn id(&self) -> Option<LayerId> {
        self.id
    }
}

impl Command for AddTextLayer {
    fn label(&self) -> &str {
        "Add text"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        if let Some(removed) = self.stash.take() {
            return doc.restore(removed);
        }
        let pixels = self
            .pixels
            .take()
            .ok_or_else(|| DocError::Invalid("text layer already added".into()))?;
        let id = doc.add_layer(self.parent, self.name.clone(), LayerKind::Pixel)?;
        self.id = Some(id);
        doc.replace_pixels(id, pixels)?;
        doc.put_text_part(id, Some((self.frame.clone(), self.data.clone())))?;
        if let Some(l) = doc.layer_mut(id) {
            l.transform = self.transform;
            l.name_from_text = self.name_from_text;
        }
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let id = self.id.expect("revert without apply");
        self.stash = Some(doc.remove_layer(id)?);
        Ok(())
    }
}

/// Changes a text layer: new text settings with the pixels rendered from them (and a new
/// position when the picture grew or shrank around the text), or (rasterise) drops the text
/// record and keeps the pixels, which turns the layer into a plain pixel layer.
pub struct SetText {
    label: &'static str,
    layer: LayerId,
    new: Option<TextChange>,
    old: Option<TextChange>,
}

/// One side of a `SetText`: what the layer holds before or after.
#[derive(Default)]
struct TextChange {
    data: Option<crate::text::TextData>,
    frame: Option<crate::frame::FrameData>,
    pixels: Option<crate::TiledImage>,
    transform: Option<Transform>,
    /// The layer's name (only for layers whose name follows their words).
    name: Option<String>,
}

impl SetText {
    pub fn edit(
        layer: LayerId,
        data: crate::text::TextData,
        pixels: crate::TiledImage,
        transform: Transform,
    ) -> Self {
        Self {
            label: "Edit text",
            layer,
            new: Some(TextChange {
                data: Some(data),
                frame: None,
                pixels: Some(pixels),
                transform: Some(transform),
                name: None,
            }),
            old: None,
        }
    }

    /// Like `edit`, and the layer's frame changes too (its size, insets, alignment).
    pub fn edit_framed(
        layer: LayerId,
        data: crate::text::TextData,
        frame: crate::frame::FrameData,
        pixels: crate::TiledImage,
        transform: Transform,
    ) -> Self {
        let mut s = Self::edit(layer, data, pixels, transform);
        if let Some(c) = &mut s.new {
            c.frame = Some(frame);
        }
        s
    }

    /// Names the undo step.
    pub fn labelled(mut self, label: &'static str) -> Self {
        self.label = label;
        self
    }

    pub fn rasterise(layer: LayerId) -> Self {
        Self {
            label: "Rasterise text",
            layer,
            new: Some(TextChange::default()),
            old: None,
        }
    }

    /// Puts `change` in the layer and returns what was there.
    fn swap(
        doc: &mut Document,
        layer: LayerId,
        change: TextChange,
    ) -> Result<TextChange, DocError> {
        if doc.layer(layer).is_none() {
            return Err(DocError::NoSuchLayer(layer));
        }
        let pixels = match change.pixels {
            Some(p) => Some(doc.replace_pixels(layer, p)?),
            None => None,
        };
        let transform = match (change.transform, doc.layer_mut(layer)) {
            (Some(t), Some(l)) => Some(std::mem::replace(&mut l.transform, t)),
            _ => None,
        };
        // A layer named after its words takes the new words' name (and gets the old one back on
        // undo, which hands it over as `change.name`).
        let new_name = change.name.or_else(|| {
            let d = change.data.as_ref()?;
            doc.layer(layer)?
                .name_from_text
                .then(|| crate::text::text_layer_name(&d.text))
        });
        let name = match (new_name, doc.layer_mut(layer)) {
            (Some(n), Some(l)) => Some(std::mem::replace(&mut l.name, n)),
            _ => None,
        };
        let before = doc.text_part(layer);
        match (change.data, change.frame) {
            (None, _) => {
                doc.put_text_part(layer, None)?;
            }
            (Some(d), Some(f)) => {
                if doc.frame(layer).is_some() {
                    doc.set_frame(layer, f)?;
                    doc.replace_text(layer, Some(d))?;
                } else {
                    doc.put_text_part(layer, Some((f, d)))?;
                }
            }
            (Some(d), None) => {
                doc.replace_text(layer, Some(d))?;
            }
        }
        let (frame, data) = match before {
            Some((f, d)) => (Some(f), Some(d)),
            None => (None, None),
        };
        Ok(TextChange {
            data,
            frame,
            pixels,
            transform,
            name,
        })
    }
}

impl Command for SetText {
    fn label(&self) -> &str {
        self.label
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let change = self
            .new
            .take()
            .ok_or_else(|| DocError::Invalid("already applied".into()))?;
        self.old = Some(Self::swap(doc, self.layer, change)?);
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let change = self.old.take().expect("revert without apply");
        self.new = Some(Self::swap(doc, self.layer, change)?);
        Ok(())
    }
}

/// Adds a vector layer: a pixel layer holding the rendered shape, plus the shape record that
/// keeps it editable. The pixels are made by the caller (`nvp-vector`).
pub struct AddVectorLayer {
    name: String,
    parent: Option<LayerId>,
    data: crate::vector::VectorData,
    pixels: Option<crate::TiledImage>,
    transform: Transform,
    id: Option<LayerId>,
    stash: Option<Removed>,
}

impl AddVectorLayer {
    pub fn new(
        name: impl Into<String>,
        parent: Option<LayerId>,
        data: crate::vector::VectorData,
        pixels: crate::TiledImage,
        transform: Transform,
    ) -> Self {
        Self {
            name: name.into(),
            parent,
            data,
            pixels: Some(pixels),
            transform,
            id: None,
            stash: None,
        }
    }

    pub fn id(&self) -> Option<LayerId> {
        self.id
    }
}

impl Command for AddVectorLayer {
    fn label(&self) -> &str {
        "Add shape"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        if let Some(removed) = self.stash.take() {
            return doc.restore(removed);
        }
        let pixels = self
            .pixels
            .take()
            .ok_or_else(|| DocError::Invalid("shape layer already added".into()))?;
        let id = doc.add_layer(self.parent, self.name.clone(), LayerKind::Pixel)?;
        self.id = Some(id);
        doc.replace_pixels(id, pixels)?;
        doc.replace_vector(id, Some(self.data.clone()))?;
        if let Some(l) = doc.layer_mut(id) {
            l.transform = self.transform;
        }
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let id = self.id.expect("revert without apply");
        self.stash = Some(doc.remove_layer(id)?);
        Ok(())
    }
}

/// Changes a vector layer: the new shape with the pixels rendered from it and the layer's
/// position, or (rasterise) drops the shape record and keeps the pixels.
pub struct SetVector {
    label: &'static str,
    layer: LayerId,
    new: Option<VectorChange>,
    old: Option<VectorChange>,
}

#[derive(Default)]
struct VectorChange {
    data: Option<crate::vector::VectorData>,
    pixels: Option<crate::TiledImage>,
    transform: Option<Transform>,
}

impl SetVector {
    pub fn edit(
        layer: LayerId,
        label: &'static str,
        data: crate::vector::VectorData,
        pixels: crate::TiledImage,
        transform: Transform,
    ) -> Self {
        Self {
            label,
            layer,
            new: Some(VectorChange {
                data: Some(data),
                pixels: Some(pixels),
                transform: Some(transform),
            }),
            old: None,
        }
    }

    pub fn rasterise(layer: LayerId) -> Self {
        Self {
            label: "Rasterise shape",
            layer,
            new: Some(VectorChange::default()),
            old: None,
        }
    }

    fn swap(
        doc: &mut Document,
        layer: LayerId,
        change: VectorChange,
    ) -> Result<VectorChange, DocError> {
        if doc.layer(layer).is_none() {
            return Err(DocError::NoSuchLayer(layer));
        }
        let pixels = match change.pixels {
            Some(p) => Some(doc.replace_pixels(layer, p)?),
            None => None,
        };
        let transform = match (change.transform, doc.layer_mut(layer)) {
            (Some(t), Some(l)) => Some(std::mem::replace(&mut l.transform, t)),
            _ => None,
        };
        let data = doc.replace_vector(layer, change.data)?;
        Ok(VectorChange {
            data,
            pixels,
            transform,
        })
    }
}

impl Command for SetVector {
    fn label(&self) -> &str {
        self.label
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let change = self
            .new
            .take()
            .ok_or_else(|| DocError::Invalid("already applied".into()))?;
        self.old = Some(Self::swap(doc, self.layer, change)?);
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let change = self.old.take().expect("revert without apply");
        self.new = Some(Self::swap(doc, self.layer, change)?);
        Ok(())
    }
}

/// Turns a text layer into a shape layer in one step: the letters become paths (`data`), the
/// layer gets the pixels rendered from them, and the text record is dropped (and put back on undo).
pub struct TextToShape {
    layer: LayerId,
    new: Option<VectorChange>,
    old: Option<VectorChange>,
    text: Option<crate::document::TextPart>,
}

impl TextToShape {
    pub fn new(
        layer: LayerId,
        data: crate::vector::VectorData,
        pixels: crate::TiledImage,
        transform: Transform,
    ) -> Self {
        Self {
            layer,
            new: Some(VectorChange {
                data: Some(data),
                pixels: Some(pixels),
                transform: Some(transform),
            }),
            old: None,
            text: None,
        }
    }
}

impl Command for TextToShape {
    fn label(&self) -> &str {
        "Convert text to shape"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let change = self
            .new
            .take()
            .ok_or_else(|| DocError::Invalid("already applied".into()))?;
        let text = doc
            .put_text_part(self.layer, None)?
            .ok_or_else(|| DocError::Invalid("the layer is not text".into()))?;
        match SetVector::swap(doc, self.layer, change) {
            Ok(old) => {
                self.old = Some(old);
                self.text = Some(text);
                Ok(())
            }
            Err(e) => {
                doc.put_text_part(self.layer, Some(text))?;
                Err(e)
            }
        }
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let change = self.old.take().expect("revert without apply");
        self.new = Some(SetVector::swap(doc, self.layer, change)?);
        doc.put_text_part(self.layer, self.text.take())?;
        Ok(())
    }
}

/// Puts layers (all in the same place of the tree, bottom first) into a new group that takes the
/// place of the topmost of them. One undo step; redo brings back the same group id.
pub struct GroupLayers {
    ids: Vec<LayerId>,
    name: String,
    group: Option<LayerId>,
    stash: Option<Removed>,
    /// Where each layer was, lowest first: (layer, parent, index).
    before: Vec<(LayerId, Option<LayerId>, usize)>,
}

impl GroupLayers {
    pub fn new(ids: Vec<LayerId>, name: impl Into<String>) -> Self {
        Self {
            ids,
            name: name.into(),
            group: None,
            stash: None,
            before: Vec::new(),
        }
    }

    /// The group, once the command has run.
    pub fn group(&self) -> Option<LayerId> {
        self.group
    }
}

fn siblings_of(doc: &Document, parent: Option<LayerId>) -> Vec<LayerId> {
    match parent.and_then(|p| doc.layer(p)) {
        Some(p) => p.children.clone(),
        None => doc.roots().to_vec(),
    }
}

impl Command for GroupLayers {
    fn label(&self) -> &str {
        "Group layers"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let first = *self
            .ids
            .first()
            .ok_or_else(|| DocError::Invalid("nothing to group".into()))?;
        let parent = doc.layer(first).ok_or(DocError::NoSuchLayer(first))?.parent;
        let siblings = siblings_of(doc, parent);
        let mut before = Vec::new();
        for &id in &self.ids {
            let l = doc.layer(id).ok_or(DocError::NoSuchLayer(id))?;
            let index = siblings.iter().position(|&c| c == id);
            match (l.parent == parent, index) {
                (true, Some(i)) => before.push((id, parent, i)),
                _ => {
                    return Err(DocError::Invalid(
                        "the layers are not in the same place of the layer tree".into(),
                    ));
                }
            }
        }
        before.sort_by_key(|b| b.2);
        let top_index = before.last().map_or(0, |b| b.2);
        let gid = match self.stash.take() {
            Some(removed) => {
                let id = removed.layers.first().map(|l| l.id);
                doc.restore(removed)?;
                id.ok_or_else(|| DocError::Invalid("lost the group".into()))?
            }
            None => doc.add_layer(parent, self.name.clone(), LayerKind::Group)?,
        };
        for &(id, ..) in &before {
            doc.move_layer(id, Some(gid), usize::MAX)?;
        }
        // The topmost layer's slot, now that the others below it have left.
        doc.move_layer(gid, parent, top_index + 1 - before.len())?;
        self.group = Some(gid);
        self.before = before;
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let gid = self
            .group
            .ok_or_else(|| DocError::Invalid("not applied".into()))?;
        let parent = self.before.first().and_then(|b| b.1);
        // Out of the way, so the old indices are right again.
        doc.move_layer(gid, parent, usize::MAX)?;
        for &(id, p, index) in &self.before {
            doc.move_layer(id, p, index)?;
        }
        self.stash = Some(doc.remove_layer(gid)?);
        Ok(())
    }
}

/// Dissolves a plain group: its layers take its place, keeping how they look (the group's own
/// transform is folded into theirs). Refused for a group with opacity, blend mode or mask of its
/// own, which would change the picture.
pub struct UngroupLayer {
    group: LayerId,
    moved: Vec<(LayerId, Transform)>,
    stash: Option<Removed>,
}

impl UngroupLayer {
    pub fn new(group: LayerId) -> Self {
        Self {
            group,
            moved: Vec::new(),
            stash: None,
        }
    }

    /// Whether `group` can be dissolved without changing how the picture looks.
    pub fn is_plain(doc: &Document, group: LayerId) -> bool {
        doc.layer(group).is_some_and(|l| {
            l.kind == LayerKind::Group
                && (l.opacity - 1.0).abs() < 1e-6
                && l.blend == crate::BlendMode::Normal
                && !l.group_mode.is_live()
        }) && doc.mask(group).is_none()
    }
}

impl Command for UngroupLayer {
    fn label(&self) -> &str {
        "Ungroup layers"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        if !Self::is_plain(doc, self.group) {
            return Err(DocError::Invalid(
                "the group has its own opacity, blend mode, group mode or mask".into(),
            ));
        }
        let g = doc
            .layer(self.group)
            .ok_or(DocError::NoSuchLayer(self.group))?;
        let (parent, gt, children) = (g.parent, g.transform, g.children.clone());
        let index = siblings_of(doc, parent)
            .iter()
            .position(|&c| c == self.group)
            .unwrap_or(0);
        self.moved.clear();
        for (i, &c) in children.iter().enumerate() {
            let old = doc.layer(c).ok_or(DocError::NoSuchLayer(c))?.transform;
            if let Some(l) = doc.layer_mut(c) {
                l.transform = old.then(gt);
            }
            doc.move_layer(c, parent, index + i)?;
            self.moved.push((c, old));
        }
        self.stash = Some(doc.remove_layer(self.group)?);
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let removed = self
            .stash
            .take()
            .ok_or_else(|| DocError::Invalid("not applied".into()))?;
        doc.restore(removed)?;
        for (i, &(c, old)) in self.moved.iter().enumerate() {
            doc.move_layer(c, Some(self.group), i)?;
            if let Some(l) = doc.layer_mut(c) {
                l.transform = old;
            }
        }
        Ok(())
    }
}

/// Merges shape layers into one: `keep` gets the combined shape (and its pixels and position),
/// the layers in `remove` are deleted. One undo step.
pub struct CombineShapes {
    set: SetVector,
    removes: Vec<RemoveLayer>,
    /// How many of `removes` have been applied (so a failure half-way can be undone).
    done: usize,
}

impl CombineShapes {
    pub fn new(
        keep: LayerId,
        remove: impl IntoIterator<Item = LayerId>,
        data: crate::vector::VectorData,
        pixels: crate::TiledImage,
        transform: Transform,
    ) -> Self {
        Self {
            set: SetVector::edit(keep, "Combine shapes", data, pixels, transform),
            removes: remove.into_iter().map(RemoveLayer::new).collect(),
            done: 0,
        }
    }
}

impl Command for CombineShapes {
    fn label(&self) -> &str {
        "Combine shapes"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        self.set.apply(doc)?;
        self.done = 0;
        for i in 0..self.removes.len() {
            if let Err(e) = self.removes[i].apply(doc) {
                for r in self.removes[..i].iter_mut().rev() {
                    r.revert(doc)?;
                }
                self.set.revert(doc)?;
                return Err(e);
            }
            self.done = i + 1;
        }
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        for r in self.removes[..self.done].iter_mut().rev() {
            r.revert(doc)?;
        }
        self.done = 0;
        self.set.revert(doc)
    }
}

/// Several commands as one undo step. If one fails, the ones before it are undone again.
pub struct Batch {
    label: String,
    commands: Vec<Box<dyn Command>>,
    done: usize,
}

impl Batch {
    pub fn new(label: impl Into<String>, commands: Vec<Box<dyn Command>>) -> Self {
        Self {
            label: label.into(),
            commands,
            done: 0,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    /// A batch of commands that have ALREADY been applied in order (for `History::record`).
    pub fn applied(label: impl Into<String>, commands: Vec<Box<dyn Command>>) -> Self {
        let done = commands.len();
        Self {
            label: label.into(),
            commands,
            done,
        }
    }
}

impl Command for Batch {
    fn label(&self) -> &str {
        &self.label
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        self.done = 0;
        for i in 0..self.commands.len() {
            if let Err(e) = self.commands[i].apply(doc) {
                for c in self.commands[..i].iter_mut().rev() {
                    c.revert(doc)?;
                }
                return Err(e);
            }
            self.done = i + 1;
        }
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        for c in self.commands[..self.done].iter_mut().rev() {
            c.revert(doc)?;
        }
        self.done = 0;
        Ok(())
    }
}

/// Makes the canvas bigger (to the right and down) without touching what is on it: the layers
/// that are exactly canvas-sized (the ones you can paint on everywhere) and the selection grow
/// with it. Undo shrinks everything back.
pub struct GrowCanvas {
    size: (u32, u32),
    done: Option<GrownCanvas>,
}

struct GrownCanvas {
    old: (u32, u32),
    images: Vec<LayerId>,
    masks: Vec<LayerId>,
    selection: bool,
    channels: Vec<crate::channels::Channel>,
}

impl GrowCanvas {
    pub fn new(size: (u32, u32)) -> Self {
        Self { size, done: None }
    }
}

impl Command for GrowCanvas {
    fn label(&self) -> &str {
        "Grow canvas"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let old = doc.canvas_size();
        let (w, h) = self.size;
        if w < old.0 || h < old.1 || w > MAX_CANVAS_SIDE || h > MAX_CANVAS_SIDE {
            return Err(DocError::Invalid(
                "the canvas can only grow, up to the limit".into(),
            ));
        }
        let ids = doc.walk();
        let mut images = Vec::new();
        let mut masks = Vec::new();
        for &id in &ids {
            if let Some(img) = doc.pixels_mut(id)
                && (img.width(), img.height()) == old
            {
                img.resize(w, h);
                images.push(id);
            }
            if let Some(m) = doc.mask_mut(id)
                && (m.width(), m.height()) == old
            {
                m.resize(w, h);
                masks.push(id);
            }
        }
        let selection = match doc.selection().cloned() {
            Some(mut s) if (s.width(), s.height()) == old => {
                s.resize(w, h);
                doc.set_selection(Some(s));
                true
            }
            _ => false,
        };
        doc.pages[0].width_px = w;
        doc.pages[0].height_px = h;
        // The channels get the room too (they keep their place at the top left).
        let channels = doc.reframe_channels(0, 0);
        self.done = Some(GrownCanvas {
            old,
            images,
            masks,
            selection,
            channels,
        });
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let g = self.done.take().expect("revert without apply");
        let (w, h) = g.old;
        for id in g.images {
            if let Some(img) = doc.pixels_mut(id) {
                img.resize(w, h);
            }
        }
        for id in g.masks {
            if let Some(m) = doc.mask_mut(id) {
                m.resize(w, h);
            }
        }
        if g.selection
            && let Some(mut s) = doc.selection().cloned()
        {
            s.resize(w, h);
            doc.set_selection(Some(s));
        }
        doc.pages[0].width_px = w;
        doc.pages[0].height_px = h;
        doc.set_channels(g.channels);
        Ok(())
    }
}

/// Replaces the list of artboards (adding, renaming, resizing, moving, deleting).
pub struct SetArtboards {
    label: &'static str,
    new: Option<Vec<crate::artboards::Artboard>>,
    old: Option<Vec<crate::artboards::Artboard>>,
}

impl SetArtboards {
    pub fn new(label: &'static str, list: Vec<crate::artboards::Artboard>) -> Self {
        Self {
            label,
            new: Some(list),
            old: None,
        }
    }
}

impl Command for SetArtboards {
    fn label(&self) -> &str {
        self.label
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let new = self
            .new
            .take()
            .ok_or_else(|| DocError::Invalid("already applied".into()))?;
        self.old = Some(doc.set_artboards(new));
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let old = self.old.take().expect("revert without apply");
        self.new = Some(doc.set_artboards(old));
        Ok(())
    }
}

/// Replaces the ruler guides (adding, moving, deleting one or clearing all is one list swap).
pub struct SetGuides {
    label: &'static str,
    new: Option<Vec<crate::guides::Guide>>,
    old: Option<Vec<crate::guides::Guide>>,
}

impl SetGuides {
    pub fn new(label: &'static str, guides: Vec<crate::guides::Guide>) -> Self {
        Self {
            label,
            new: Some(guides),
            old: None,
        }
    }
}

impl Command for SetGuides {
    fn label(&self) -> &str {
        self.label
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let new = self
            .new
            .take()
            .ok_or_else(|| DocError::Invalid("already applied".into()))?;
        self.old = Some(doc.set_guides(new));
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let old = self.old.take().expect("revert without apply");
        self.new = Some(doc.set_guides(old));
        Ok(())
    }
}

/// Replaces the selection (`None` = no selection).
pub struct SetSelection {
    label: &'static str,
    new: Option<TiledMask>,
    old: Option<Option<TiledMask>>,
}

impl SetSelection {
    pub fn new(label: &'static str, selection: Option<TiledMask>) -> Self {
        Self {
            label,
            new: selection,
            old: None,
        }
    }
}

impl Command for SetSelection {
    fn label(&self) -> &str {
        self.label
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        self.old = Some(doc.selection().cloned());
        doc.set_selection(self.new.clone());
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        doc.set_selection(self.old.take().expect("revert without apply"));
        Ok(())
    }
}

/// Adds, replaces or removes (`None`) a layer's mask.
pub struct SetMask {
    label: &'static str,
    layer: LayerId,
    new: Option<LayerMask>,
    old: Option<Option<LayerMask>>,
}

impl SetMask {
    pub fn new(label: &'static str, layer: LayerId, mask: Option<LayerMask>) -> Self {
        Self {
            label,
            layer,
            new: mask,
            old: None,
        }
    }
}

impl Command for SetMask {
    fn label(&self) -> &str {
        self.label
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        self.old = Some(doc.set_mask(self.layer, self.new.clone())?);
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        doc.set_mask(self.layer, self.old.take().expect("revert without apply"))?;
        Ok(())
    }
}

/// Adds an adjustment layer.
pub struct AddAdjustmentLayer {
    parent: Option<LayerId>,
    name: String,
    adjustment: Adjustment,
    id: Option<LayerId>,
    stash: Option<Removed>,
}

impl AddAdjustmentLayer {
    pub fn new(parent: Option<LayerId>, name: impl Into<String>, adjustment: Adjustment) -> Self {
        Self {
            parent,
            name: name.into(),
            adjustment,
            id: None,
            stash: None,
        }
    }
}

impl Command for AddAdjustmentLayer {
    fn label(&self) -> &str {
        "New adjustment layer"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        match self.stash.take() {
            Some(removed) => doc.restore(removed),
            None => {
                self.id = Some(doc.add_adjustment_layer(
                    self.parent,
                    self.name.clone(),
                    self.adjustment.clone(),
                )?);
                Ok(())
            }
        }
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let id = self.id.expect("revert without apply");
        self.stash = Some(doc.remove_layer(id)?);
        Ok(())
    }
}

/// Changes the settings of an adjustment layer.
pub struct SetAdjustment {
    layer: LayerId,
    new: Adjustment,
    old: Option<Adjustment>,
}

impl SetAdjustment {
    pub fn new(layer: LayerId, adjustment: Adjustment) -> Self {
        Self {
            layer,
            new: adjustment,
            old: None,
        }
    }
}

impl Command for SetAdjustment {
    fn label(&self) -> &str {
        "Change adjustment"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        self.old = Some(doc.set_adjustment(self.layer, self.new.clone())?);
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        doc.set_adjustment(self.layer, self.old.take().expect("revert without apply"))?;
        Ok(())
    }
}

/// Adds a live filter layer.
pub struct AddFilterLayer {
    parent: Option<LayerId>,
    name: String,
    filter: Filter,
    id: Option<LayerId>,
    stash: Option<Removed>,
}

impl AddFilterLayer {
    pub fn new(parent: Option<LayerId>, name: impl Into<String>, filter: Filter) -> Self {
        Self {
            parent,
            name: name.into(),
            filter,
            id: None,
            stash: None,
        }
    }
}

impl Command for AddFilterLayer {
    fn label(&self) -> &str {
        "New live filter"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        match self.stash.take() {
            Some(removed) => doc.restore(removed),
            None => {
                self.id =
                    Some(doc.add_filter_layer(self.parent, self.name.clone(), self.filter)?);
                Ok(())
            }
        }
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let id = self.id.expect("revert without apply");
        self.stash = Some(doc.remove_layer(id)?);
        Ok(())
    }
}

/// Changes the settings of a live filter layer.
pub struct SetFilter {
    layer: LayerId,
    new: Filter,
    old: Option<Filter>,
}

impl SetFilter {
    pub fn new(layer: LayerId, filter: Filter) -> Self {
        Self {
            layer,
            new: filter,
            old: None,
        }
    }
}

impl Command for SetFilter {
    fn label(&self) -> &str {
        "Change filter"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        self.old = Some(doc.set_filter(self.layer, self.new)?);
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        doc.set_filter(self.layer, self.old.take().expect("revert without apply"))?;
        Ok(())
    }
}

/// Replaces a pixel layer's pixels (and mask) with versions that already contain its transform,
/// and resets the transform. The picture on screen stays the same. The resampled data is made by
/// the caller (`nvp_raster::bake_transform`), so the core stays free of resampling code.
pub struct BakeTransform {
    layer: LayerId,
    pixels: Option<crate::TiledImage>,
    mask: Option<LayerMask>,
    saved: Option<(Transform, crate::TiledImage, Option<LayerMask>)>,
}

impl BakeTransform {
    pub fn new(layer: LayerId, pixels: crate::TiledImage, mask: Option<LayerMask>) -> Self {
        Self {
            layer,
            pixels: Some(pixels),
            mask,
            saved: None,
        }
    }
}

impl Command for BakeTransform {
    fn label(&self) -> &str {
        "Apply transform"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let layer = doc
            .layer(self.layer)
            .ok_or(DocError::NoSuchLayer(self.layer))?;
        if layer.kind != LayerKind::Pixel {
            return Err(DocError::Invalid(
                "only a pixel layer's transform can be applied".into(),
            ));
        }
        let old_transform = layer.transform;
        let new_pixels = self
            .pixels
            .take()
            .ok_or_else(|| DocError::Invalid("transform already applied".into()))?;
        let img = doc
            .pixels_mut(self.layer)
            .ok_or(DocError::NoSuchLayer(self.layer))?;
        let old_pixels = std::mem::replace(img, new_pixels);
        let old_mask = match (self.mask.take(), doc.mask_mut(self.layer)) {
            (Some(new), Some(slot)) => Some(std::mem::replace(slot, new)),
            _ => None,
        };
        if let Some(l) = doc.layer_mut(self.layer) {
            l.transform = Transform::IDENTITY;
        }
        self.saved = Some((old_transform, old_pixels, old_mask));
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let (transform, pixels, mask) = self.saved.take().expect("revert without apply");
        if let Some(img) = doc.pixels_mut(self.layer) {
            self.pixels = Some(std::mem::replace(img, pixels));
        }
        if let (Some(old), Some(slot)) = (mask, doc.mask_mut(self.layer)) {
            self.mask = Some(std::mem::replace(slot, old));
        }
        if let Some(l) = doc.layer_mut(self.layer) {
            l.transform = transform;
        }
        Ok(())
    }
}

/// What a canvas crop does to one layer: its new transform, and (for layers whose pixels or
/// mask are re-cut to the new canvas) the new data. Made by the caller, see `CropCanvas`.
pub struct LayerCrop {
    pub id: LayerId,
    pub transform: Option<Transform>,
    pub pixels: Option<crate::TiledImage>,
    pub mask: Option<LayerMask>,
}

struct SavedLayer {
    id: LayerId,
    transform: Transform,
    /// The text of a text layer whose pixels were re-cut (it becomes plain pixels).
    text: Option<crate::document::TextPart>,
    vector: Option<crate::vector::VectorData>,
    pixels: Option<crate::TiledImage>,
    mask: Option<LayerMask>,
}

/// Changes the canvas to a new size and moves the picture on it: the layers listed in `layers`
/// get new transforms / pixels / masks (the caller works out which, see `Ui::crop_canvas`). The
/// selection is cleared. Everything is restored on undo.
pub struct CropCanvas {
    size: (u32, u32),
    layers: Vec<LayerCrop>,
    /// How far the picture moves on the canvas (the crop box's top-left corner). Guides and
    /// artboards move with it.
    origin: (i32, i32),
    saved: Option<(Page, Option<TiledMask>, Vec<SavedLayer>)>,
    saved_aids: Option<(Vec<crate::guides::Guide>, Vec<crate::artboards::Artboard>)>,
    saved_channels: Option<Vec<crate::channels::Channel>>,
}

impl CropCanvas {
    pub fn new(size: (u32, u32), layers: Vec<LayerCrop>) -> Self {
        Self {
            size,
            layers,
            origin: (0, 0),
            saved: None,
            saved_aids: None,
            saved_channels: None,
        }
    }

    /// The crop box starts at (`x0`, `y0`) of the old canvas: guides and artboards are moved
    /// by the same amount so they stay on the same part of the picture.
    pub fn with_origin(mut self, x0: i32, y0: i32) -> Self {
        self.origin = (x0, y0);
        self
    }
}

/// Largest canvas side a crop may produce.
pub const MAX_CANVAS_SIDE: u32 = 30_000;

impl Command for CropCanvas {
    fn label(&self) -> &str {
        "Crop canvas"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        if self.size.0 == 0
            || self.size.1 == 0
            || self.size.0 > MAX_CANVAS_SIDE
            || self.size.1 > MAX_CANVAS_SIDE
        {
            return Err(DocError::Invalid("canvas size out of range".into()));
        }
        for c in &self.layers {
            let l = doc.layer(c.id).ok_or(DocError::NoSuchLayer(c.id))?;
            if (c.pixels.is_some() && l.kind != LayerKind::Pixel)
                || (c.mask.is_some() && doc.mask(c.id).is_none())
            {
                return Err(DocError::Invalid("crop does not fit the layer".into()));
            }
        }
        let old_page = doc.pages[0].clone();
        let old_selection = doc.selection().cloned();
        let mut saved = Vec::new();
        for c in std::mem::take(&mut self.layers) {
            let transform = doc.layer(c.id).map_or(Transform::IDENTITY, |l| l.transform);
            let recut = c.pixels.is_some();
            let pixels = match (c.pixels, doc.pixels_mut(c.id)) {
                (Some(new), Some(slot)) => Some(std::mem::replace(slot, new)),
                _ => None,
            };
            let mask = match (c.mask, doc.mask_mut(c.id)) {
                (Some(new), Some(slot)) => Some(std::mem::replace(slot, new)),
                _ => None,
            };
            if let (Some(t), Some(l)) = (c.transform, doc.layer_mut(c.id)) {
                l.transform = t;
            }
            // Re-cut pixels no longer match what the text would render: it turns into pixels.
            let (text, vector) = if recut {
                (
                    doc.put_text_part(c.id, None).ok().flatten(),
                    doc.replace_vector(c.id, None).ok().flatten(),
                )
            } else {
                (None, None)
            };
            saved.push(SavedLayer {
                id: c.id,
                transform,
                text,
                vector,
                pixels,
                mask,
            });
        }
        doc.pages[0].width_px = self.size.0;
        doc.pages[0].height_px = self.size.1;
        doc.set_selection(None);
        let (dx, dy) = self.origin;
        // The channels are cut or extended with the canvas and move with the picture.
        self.saved_channels = (!doc.channels().is_empty()).then(|| doc.reframe_channels(dx, dy));
        if (dx, dy) != (0, 0) {
            let guides = doc
                .guides()
                .iter()
                .map(|g| crate::guides::Guide {
                    horizontal: g.horizontal,
                    pos: g.pos - if g.horizontal { dy } else { dx } as f32,
                })
                .collect();
            let boards = doc
                .artboards()
                .iter()
                .map(|a| crate::artboards::Artboard {
                    x: a.x.saturating_sub(dx),
                    y: a.y.saturating_sub(dy),
                    ..a.clone()
                })
                .collect();
            self.saved_aids = Some((doc.set_guides(guides), doc.set_artboards(boards)));
        }
        self.saved = Some((old_page, old_selection, saved));
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let (page, selection, saved) = self.saved.take().expect("revert without apply");
        if let Some((guides, boards)) = self.saved_aids.take() {
            doc.set_guides(guides);
            doc.set_artboards(boards);
        }
        doc.pages[0] = page;
        doc.set_selection(selection);
        if let Some(ch) = self.saved_channels.take() {
            doc.set_channels(ch);
        }
        for s in saved {
            // What the layer holds now is what a redo puts back.
            let new_transform = doc.layer(s.id).map(|l| l.transform);
            let new_pixels = match (s.pixels, doc.pixels_mut(s.id)) {
                (Some(old), Some(slot)) => Some(std::mem::replace(slot, old)),
                _ => None,
            };
            let new_mask = match (s.mask, doc.mask_mut(s.id)) {
                (Some(old), Some(slot)) => Some(std::mem::replace(slot, old)),
                _ => None,
            };
            if let Some(l) = doc.layer_mut(s.id) {
                l.transform = s.transform;
            }
            if s.text.is_some() {
                let _ = doc.put_text_part(s.id, s.text);
            }
            if s.vector.is_some() {
                let _ = doc.replace_vector(s.id, s.vector);
            }
            self.layers.push(LayerCrop {
                id: s.id,
                transform: new_transform,
                pixels: new_pixels,
                mask: new_mask,
            });
        }
        Ok(())
    }
}

/// Bakes a pixel layer's mask into its pixels (alpha is multiplied by the mask) and removes
/// the mask. The picture on screen stays the same; the mask can no longer be changed.
pub struct ApplyMask {
    layer: LayerId,
    saved: Option<AppliedMask>,
}

struct AppliedMask {
    mask: LayerMask,
    tiles: Vec<(TileKey, Tile)>,
}

impl ApplyMask {
    pub fn new(layer: LayerId) -> Self {
        Self { layer, saved: None }
    }
}

impl Command for ApplyMask {
    fn label(&self) -> &str {
        "Apply mask"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let kind = doc
            .layer(self.layer)
            .ok_or(DocError::NoSuchLayer(self.layer))?
            .kind;
        if kind != LayerKind::Pixel {
            return Err(DocError::Invalid(
                "only a pixel layer's mask can be applied".into(),
            ));
        }
        let mask = doc
            .mask(self.layer)
            .cloned()
            .ok_or_else(|| DocError::Invalid("the layer has no mask".into()))?;
        // The mask only counts if it is switched on.
        let enabled = doc.layer(self.layer).is_some_and(|l| l.mask_enabled);
        let img = doc
            .pixels_mut(self.layer)
            .ok_or(DocError::NoSuchLayer(self.layer))?;
        let keys: Vec<TileKey> = img.tiles().map(|(k, _)| k).collect();
        let mut originals = Vec::new();
        for key in keys {
            let mask_tile = mask.tile(key);
            if !enabled || (mask_tile.is_none() && mask.default_value() == 255) {
                continue; // unchanged
            }
            let Some(old) = img.tile(key).cloned() else {
                continue;
            };
            let tile = img.tile_mut(key);
            let data = tile.data_mut();
            for i in 0..(TILE_SIZE * TILE_SIZE) as usize {
                let m = u32::from(mask_tile.map_or(mask.default_value(), |t| t[i]));
                let a = u32::from(data[i * 4 + 3]);
                data[i * 4 + 3] = ((a * m + 127) / 255) as u8;
            }
            originals.push((key, old));
        }
        doc.set_mask(self.layer, None)?;
        self.saved = Some(AppliedMask {
            mask,
            tiles: originals,
        });
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let saved = self.saved.take().expect("revert without apply");
        let img = doc
            .pixels_mut(self.layer)
            .ok_or(DocError::NoSuchLayer(self.layer))?;
        for (key, tile) in saved.tiles {
            img.set_tile(key, Some(tile));
        }
        doc.set_mask(self.layer, Some(saved.mask))?;
        Ok(())
    }
}

/// One finished brush stroke on a layer mask: the mask tiles before and after.
pub struct MaskStroke {
    layer: LayerId,
    before: Vec<(TileKey, Option<Box<[u8]>>)>,
    after: Vec<(TileKey, Option<Box<[u8]>>)>,
}

impl MaskStroke {
    pub fn new(
        layer: LayerId,
        before: Vec<(TileKey, Option<Box<[u8]>>)>,
        after: Vec<(TileKey, Option<Box<[u8]>>)>,
    ) -> Self {
        Self {
            layer,
            before,
            after,
        }
    }

    fn write(
        &self,
        doc: &mut Document,
        tiles: &[(TileKey, Option<Box<[u8]>>)],
    ) -> Result<(), DocError> {
        let mask = doc
            .mask_mut(self.layer)
            .ok_or(DocError::NoSuchLayer(self.layer))?;
        for (key, data) in tiles {
            mask.set_tile_data(*key, data.clone());
        }
        Ok(())
    }

    /// Puts the tiles from before the stroke back into a mask that lives outside a document
    /// (quick mask mode keeps its own steps this way).
    pub fn revert_on(&self, mask: &mut LayerMask) {
        for (key, data) in &self.before {
            mask.set_tile_data(*key, data.clone());
        }
    }

    /// Writes the tiles from after the stroke into a mask outside a document.
    pub fn replay_on(&self, mask: &mut LayerMask) {
        for (key, data) in &self.after {
            mask.set_tile_data(*key, data.clone());
        }
    }

    /// The canvas rectangle (x0, y0, x1, y1, end exclusive) of the tiles the stroke touched.
    pub fn bounds(&self) -> Option<(u32, u32, u32, u32)> {
        let mut out: Option<(u32, u32, u32, u32)> = None;
        for (key, _) in &self.before {
            let (x0, y0) = (key.0 * TILE_SIZE, key.1 * TILE_SIZE);
            let (x1, y1) = (x0 + TILE_SIZE, y0 + TILE_SIZE);
            out = Some(match out {
                Some(b) => (b.0.min(x0), b.1.min(y0), b.2.max(x1), b.3.max(y1)),
                None => (x0, y0, x1, y1),
            });
        }
        out
    }
}

impl Command for MaskStroke {
    fn label(&self) -> &str {
        "Mask stroke"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        self.write(doc, &self.after)
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        self.write(doc, &self.before)
    }
}

/// One finished brush stroke: the tiles before and after, for undo and redo.
pub struct PaintStroke {
    label: &'static str,
    layer: LayerId,
    before: Vec<(TileKey, Option<Tile>)>,
    after: Vec<(TileKey, Option<Tile>)>,
}

impl PaintStroke {
    pub fn new(
        layer: LayerId,
        before: Vec<(TileKey, Option<Tile>)>,
        after: Vec<(TileKey, Option<Tile>)>,
    ) -> Self {
        Self {
            label: "Brush stroke",
            layer,
            before,
            after,
        }
    }

    /// Names the history entry (default "Brush stroke").
    pub fn labelled(mut self, label: &'static str) -> Self {
        self.label = label;
        self
    }

    fn write(&self, doc: &mut Document, tiles: &[(TileKey, Option<Tile>)]) -> Result<(), DocError> {
        let img = doc
            .pixels_mut(self.layer)
            .ok_or(DocError::NoSuchLayer(self.layer))?;
        for (key, tile) in tiles {
            img.set_tile(*key, tile.clone());
        }
        Ok(())
    }
}

impl Command for PaintStroke {
    fn label(&self) -> &str {
        self.label
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        self.write(doc, &self.after)
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        self.write(doc, &self.before)
    }
}

/// Pastes layers (a `Clip`) into the document: they become new layers on top of `parent`.
pub struct PasteLayers {
    clip: crate::document::Clip,
    parent: Option<LayerId>,
    /// How far the pasted layers are moved from where they were copied.
    offset: (f32, f32),
    ids: Vec<LayerId>,
    stash: Vec<Removed>,
}

impl PasteLayers {
    pub fn new(clip: crate::document::Clip, parent: Option<LayerId>) -> Self {
        Self {
            clip,
            parent,
            offset: (0.0, 0.0),
            ids: Vec::new(),
            stash: Vec::new(),
        }
    }

    /// Moves the pasted layers by this much (so a copy pasted into the same document does not
    /// hide exactly behind the original).
    pub fn offset(mut self, dx: f32, dy: f32) -> Self {
        self.offset = (dx, dy);
        self
    }

    /// The layers made (after `apply`).
    pub fn ids(&self) -> &[LayerId] {
        &self.ids
    }
}

impl Command for PasteLayers {
    fn label(&self) -> &str {
        "Paste layers"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        if !self.stash.is_empty() {
            // Redo: the same layers come back (last removed first).
            while let Some(removed) = self.stash.pop() {
                doc.restore(removed)?;
            }
            return Ok(());
        }
        if self.clip.is_empty() {
            return Err(DocError::Invalid("nothing to paste".into()));
        }
        if let Some(p) = self.parent {
            doc.check_container_pub(Some(p))?;
        }
        self.ids = doc.paste_clip(&self.clip, self.parent);
        if self.offset != (0.0, 0.0) {
            for &id in &self.ids {
                if let Some(l) = doc.layer_mut(id) {
                    l.transform = l
                        .transform
                        .then(Transform::translate(self.offset.0, self.offset.1));
                }
            }
        }
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        self.stash.clear();
        for &id in self.ids.iter().rev() {
            self.stash.push(doc.remove_layer(id)?);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pixels::StrokeRecorder;

    #[test]
    fn add_undo_redo_keeps_same_id() {
        let mut doc = Document::new(10, 10, 72.0);
        let mut h = History::new();
        let cmd = AddLayer::new(None, "background", LayerKind::Pixel);
        h.execute(Box::new(cmd), &mut doc).unwrap();
        let id = doc.roots()[0];

        assert!(h.undo(&mut doc).unwrap());
        assert!(doc.layer(id).is_none() && doc.roots().is_empty());

        assert!(h.redo(&mut doc).unwrap());
        assert_eq!(doc.layer(id).map(|l| l.name.as_str()), Some("background"));
        assert_eq!(doc.roots(), &[id]);
    }

    #[test]
    fn property_commands_roundtrip_and_new_command_clears_redo() {
        let mut doc = Document::new(10, 10, 72.0);
        let id = doc.add_layer(None, "l", LayerKind::Pixel).unwrap();
        let mut h = History::new();
        h.execute(Box::new(SetOpacity::new(id, 0.25)), &mut doc)
            .unwrap();
        h.execute(
            Box::new(SetBlendMode::new(id, BlendMode::Multiply)),
            &mut doc,
        )
        .unwrap();
        assert_eq!(doc.layer(id).unwrap().opacity, 0.25);
        assert_eq!(doc.layer(id).unwrap().blend, BlendMode::Multiply);
        h.undo(&mut doc).unwrap();
        h.undo(&mut doc).unwrap();
        assert_eq!(doc.layer(id).unwrap().opacity, 1.0);
        assert_eq!(doc.layer(id).unwrap().blend, BlendMode::Normal);

        h.execute(Box::new(SetOpacity::new(id, 0.5)), &mut doc)
            .unwrap();
        assert!(
            !h.redo(&mut doc).unwrap(),
            "a new command must clear the redo stack"
        );
        assert_eq!(h.labels().count(), 1);
    }

    #[test]
    fn remove_group_undo_restores_children() {
        let mut doc = Document::new(10, 10, 72.0);
        let g = doc.add_layer(None, "g", LayerKind::Group).unwrap();
        let a = doc.add_layer(Some(g), "a", LayerKind::Pixel).unwrap();
        let mut h = History::new();
        h.execute(Box::new(RemoveLayer::new(g)), &mut doc).unwrap();
        assert!(doc.walk().is_empty());
        h.undo(&mut doc).unwrap();
        assert_eq!(doc.walk(), vec![g, a]);
        h.redo(&mut doc).unwrap();
        assert!(doc.walk().is_empty());
    }

    #[test]
    fn rename_move_lock_duplicate_undo_redo() {
        let mut doc = Document::new(10, 10, 72.0);
        let a = doc.add_layer(None, "a", LayerKind::Pixel).unwrap();
        let b = doc.add_layer(None, "b", LayerKind::Pixel).unwrap();
        let mut h = History::new();

        h.execute(Box::new(RenameLayer::new(a, "renamed")), &mut doc)
            .unwrap();
        h.execute(Box::new(MoveLayer::new(a, None, 1)), &mut doc)
            .unwrap();
        h.execute(Box::new(SetLocked::new(b, true)), &mut doc)
            .unwrap();
        let dup = DuplicateLayer::new(a);
        h.execute(Box::new(dup), &mut doc).unwrap();
        assert_eq!(doc.roots().len(), 3);
        assert_eq!(doc.layer(a).unwrap().name, "renamed");
        assert_eq!(doc.roots()[..2], [b, a]);

        for _ in 0..4 {
            h.undo(&mut doc).unwrap();
        }
        assert_eq!(doc.roots(), &[a, b]);
        assert_eq!(doc.layer(a).unwrap().name, "a");
        assert!(!doc.layer(b).unwrap().locked);

        for _ in 0..4 {
            h.redo(&mut doc).unwrap();
        }
        assert_eq!(doc.roots().len(), 3);
        assert_eq!(doc.layer(a).unwrap().name, "renamed");
        assert!(doc.layer(b).unwrap().locked);
    }

    #[test]
    fn place_image_undo_redo() {
        let mut doc = Document::new(8, 8, 72.0);
        let mut h = History::new();
        let data = vec![200u8; 2 * 2 * 4];
        let cmd = PlaceImage::new("photo", None, (2, 2), data);
        h.execute(Box::new(cmd), &mut doc).unwrap();
        let id = doc.roots()[0];
        assert_eq!(doc.pixels(id).unwrap().pixel(1, 1), [200; 4]);
        h.undo(&mut doc).unwrap();
        assert!(doc.roots().is_empty());
        h.redo(&mut doc).unwrap();
        assert_eq!(doc.pixels(id).unwrap().pixel(0, 0), [200; 4]);
        assert_eq!(doc.layer(id).unwrap().name, "photo");
    }

    #[test]
    fn selection_undo_redo() {
        let mut doc = Document::new(100, 100, 72.0);
        let mut h = History::new();
        let first = TiledMask::rect(100, 100, 0, 0, 10, 10);
        let second = TiledMask::rect(100, 100, 50, 50, 60, 60);
        h.execute(Box::new(SetSelection::new("Select", Some(first))), &mut doc)
            .unwrap();
        h.execute(
            Box::new(SetSelection::new("Select", Some(second))),
            &mut doc,
        )
        .unwrap();
        assert_eq!(doc.selection().unwrap().get(55, 55), 255);
        h.undo(&mut doc).unwrap();
        assert_eq!(doc.selection().unwrap().get(5, 5), 255);
        h.undo(&mut doc).unwrap();
        assert!(doc.selection().is_none());
        h.redo(&mut doc).unwrap();
        h.redo(&mut doc).unwrap();
        assert_eq!(doc.selection().unwrap().bounds(), Some((50, 50, 60, 60)));
    }

    #[test]
    fn masks_add_remove_enable_and_stroke_with_undo() {
        use crate::mask::MaskRecorder;
        let mut doc = Document::new(600, 300, 72.0);
        let layer = doc.add_layer(None, "p", LayerKind::Pixel).unwrap();
        let vector = doc.add_layer(None, "v", LayerKind::Vector).unwrap();
        let mut h = History::new();

        // Only pixel layers and groups can have masks.
        let bad = SetMask::new("Add mask", vector, Some(LayerMask::reveal_all(600, 300)));
        assert!(h.execute(Box::new(bad), &mut doc).is_err());

        let add = SetMask::new("Add mask", layer, Some(LayerMask::reveal_all(600, 300)));
        h.execute(Box::new(add), &mut doc).unwrap();
        assert_eq!(doc.mask(layer).unwrap().value(5, 5), 255);

        // Paint a stroke across a tile border: hide two pixels.
        let mut rec = MaskRecorder::new(layer);
        {
            let m = doc.mask_mut(layer).unwrap();
            for (x, y) in [(10u32, 10u32), (300, 10)] {
                rec.touch(m, (x / 256, y / 256));
                m.tile_for_edit((x / 256, y / 256))[((y % 256) * 256 + x % 256) as usize] = 0;
            }
        }
        let stroke = rec.finish(doc.mask(layer).unwrap()).unwrap();
        h.record(Box::new(stroke));
        assert_eq!(doc.mask(layer).unwrap().value(10, 10), 0);

        h.execute(Box::new(SetMaskEnabled::new(layer, false)), &mut doc)
            .unwrap();
        assert!(!doc.layer(layer).unwrap().mask_enabled);

        h.undo(&mut doc).unwrap(); // enabled again
        h.undo(&mut doc).unwrap(); // stroke undone
        let m = doc.mask(layer).unwrap();
        assert_eq!((m.value(10, 10), m.value(300, 10)), (255, 255));
        assert!(
            m.tile((0, 0)).is_none(),
            "tiles the stroke created are gone again"
        );
        h.redo(&mut doc).unwrap();
        assert_eq!(doc.mask(layer).unwrap().value(300, 10), 0);

        h.undo(&mut doc).unwrap();
        h.undo(&mut doc).unwrap(); // mask removed
        assert!(doc.mask(layer).is_none());
        h.redo(&mut doc).unwrap();
        assert!(doc.mask(layer).is_some());
    }

    #[test]
    fn applying_a_mask_bakes_it_into_the_pixels_and_undoes_cleanly() {
        let mut doc = Document::new(600, 300, 72.0);
        let layer = doc.add_layer(None, "p", LayerKind::Pixel).unwrap();
        doc.pixels_mut(layer)
            .unwrap()
            .fill_rect(0, 0, 600, 300, [10, 20, 30, 200]);
        let mut m = LayerMask::reveal_all(600, 300);
        m.tile_for_edit((0, 0))[5] = 0; // pixel (5, 0) hidden
        m.tile_for_edit((0, 0))[6] = 128; // pixel (6, 0) half visible
        doc.set_mask(layer, Some(m)).unwrap();

        let mut h = History::new();
        h.execute(Box::new(ApplyMask::new(layer)), &mut doc)
            .unwrap();
        assert!(doc.mask(layer).is_none());
        let img = doc.pixels(layer).unwrap();
        assert_eq!(img.pixel(5, 0)[3], 0);
        assert_eq!(img.pixel(6, 0)[3], 100, "200 * 128 / 255");
        assert_eq!(
            img.pixel(7, 0),
            [10, 20, 30, 200],
            "unmasked pixels keep their alpha"
        );
        assert_eq!(&img.pixel(5, 0)[..3], &[10, 20, 30], "colour is untouched");
        assert_eq!(
            img.pixel(400, 100),
            [10, 20, 30, 200],
            "tiles without a mask tile are untouched"
        );

        h.undo(&mut doc).unwrap();
        assert_eq!(doc.pixels(layer).unwrap().pixel(5, 0)[3], 200);
        assert_eq!(doc.mask(layer).unwrap().value(5, 0), 0);
        h.redo(&mut doc).unwrap();
        assert_eq!(doc.pixels(layer).unwrap().pixel(6, 0)[3], 100);

        // A hide-all mask clears the layer; groups and unmasked layers refuse.
        h.undo(&mut doc).unwrap();
        doc.set_mask(layer, Some(LayerMask::hide_all(600, 300)))
            .unwrap();
        h.execute(Box::new(ApplyMask::new(layer)), &mut doc)
            .unwrap();
        assert_eq!(doc.pixels(layer).unwrap().pixel(300, 100)[3], 0);
        let g = doc.add_layer(None, "g", LayerKind::Group).unwrap();
        doc.set_mask(g, Some(LayerMask::reveal_all(600, 300)))
            .unwrap();
        assert!(h.execute(Box::new(ApplyMask::new(g)), &mut doc).is_err());
        assert!(
            h.execute(Box::new(ApplyMask::new(layer)), &mut doc)
                .is_err(),
            "no mask left"
        );
    }

    #[test]
    fn adjustment_layers_add_change_remove_duplicate_with_undo() {
        use crate::mask::LayerMask;
        let mut doc = Document::new(100, 100, 72.0);
        let mut h = History::new();
        let add = AddAdjustmentLayer::new(
            None,
            "Exposure",
            Adjustment::Exposure {
                stops: 1.0,
                offset: 0.0,
                gamma: 1.0,
            },
        );
        h.execute(Box::new(add), &mut doc).unwrap();
        let id = doc.roots()[0];
        assert_eq!(doc.layer(id).unwrap().kind, LayerKind::Adjustment);
        assert!(
            matches!(doc.adjustment(id), Some(Adjustment::Exposure { stops, .. }) if *stops == 1.0)
        );

        let brighter = Adjustment::Exposure {
            stops: 2.5,
            offset: 0.0,
            gamma: 1.0,
        };
        h.execute(Box::new(SetAdjustment::new(id, brighter.clone())), &mut doc)
            .unwrap();
        assert_eq!(doc.adjustment(id), Some(&brighter));
        h.undo(&mut doc).unwrap();
        assert!(
            matches!(doc.adjustment(id), Some(Adjustment::Exposure { stops, .. }) if *stops == 1.0)
        );

        // Masks work on adjustment layers, and everything follows duplicate / remove / undo.
        doc.set_mask(id, Some(LayerMask::hide_all(100, 100)))
            .unwrap();
        let copy = doc.duplicate_layer(id).unwrap();
        assert!(doc.adjustment(copy).is_some() && doc.mask(copy).is_some());
        h.execute(Box::new(RemoveLayer::new(id)), &mut doc).unwrap();
        assert!(doc.adjustment(id).is_none() && doc.mask(id).is_none());
        h.undo(&mut doc).unwrap();
        assert!(doc.adjustment(id).is_some() && doc.mask(id).is_some());

        // Undo of the whole sequence removes the layer again; wrong targets are errors.
        let px = doc.add_layer(None, "p", LayerKind::Pixel).unwrap();
        assert!(doc.set_adjustment(px, Adjustment::Invert).is_err());
        assert!(
            h.execute(
                Box::new(SetAdjustment::new(LayerId(77), Adjustment::Invert)),
                &mut doc
            )
            .is_err()
        );
    }

    #[test]
    fn filter_layers_add_change_remove_duplicate_with_undo() {
        use crate::mask::LayerMask;
        let mut doc = Document::new(100, 100, 72.0);
        let mut h = History::new();
        h.execute(
            Box::new(AddFilterLayer::new(
                None,
                "Blur",
                Filter::GaussianBlur { radius: 4.0 },
            )),
            &mut doc,
        )
        .unwrap();
        let id = doc.roots()[0];
        assert_eq!(doc.layer(id).unwrap().kind, LayerKind::LiveFilter);
        assert_eq!(doc.filter(id), Some(&Filter::GaussianBlur { radius: 4.0 }));

        h.execute(
            Box::new(SetFilter::new(id, Filter::Pixelate { size: 9 })),
            &mut doc,
        )
        .unwrap();
        assert_eq!(doc.filter(id), Some(&Filter::Pixelate { size: 9 }));
        h.undo(&mut doc).unwrap();
        assert_eq!(doc.filter(id), Some(&Filter::GaussianBlur { radius: 4.0 }));

        doc.set_mask(id, Some(LayerMask::reveal_all(100, 100)))
            .unwrap();
        let copy = doc.duplicate_layer(id).unwrap();
        assert!(doc.filter(copy).is_some() && doc.mask(copy).is_some());
        h.execute(Box::new(RemoveLayer::new(id)), &mut doc).unwrap();
        assert!(doc.filter(id).is_none());
        h.undo(&mut doc).unwrap();
        assert!(doc.filter(id).is_some() && doc.mask(id).is_some());

        let px = doc.add_layer(None, "p", LayerKind::Pixel).unwrap();
        assert!(doc.set_filter(px, Filter::Pixelate { size: 2 }).is_err());
        let adj = doc
            .add_adjustment_layer(None, "a", Adjustment::Invert)
            .unwrap();
        assert!(doc.set_filter(adj, Filter::Pixelate { size: 2 }).is_err());
        assert!(
            doc.set_adjustment(id, Adjustment::Invert).is_err(),
            "a filter layer is not an adjustment"
        );
    }

    #[test]
    fn transforms_undo_redo_and_survive_duplicate_remove_restore() {
        let mut doc = Document::new(100, 100, 72.0);
        let a = doc.add_layer(None, "a", LayerKind::Pixel).unwrap();
        let mut h = History::new();
        let moved = Transform::translate(12.0, -3.0);
        h.execute(Box::new(SetTransform::new(a, moved)), &mut doc)
            .unwrap();
        assert_eq!(doc.layer(a).unwrap().transform, moved);
        let rotated = Transform::rotate_about(30.0, (50.0, 50.0));
        h.execute(Box::new(SetTransform::new(a, rotated)), &mut doc)
            .unwrap();
        h.undo(&mut doc).unwrap();
        assert_eq!(doc.layer(a).unwrap().transform, moved);

        let copy = doc.duplicate_layer(a).unwrap();
        assert_eq!(doc.layer(copy).unwrap().transform, moved);
        h.execute(Box::new(RemoveLayer::new(a)), &mut doc).unwrap();
        h.undo(&mut doc).unwrap();
        assert_eq!(doc.layer(a).unwrap().transform, moved);
        assert!(
            h.execute(Box::new(SetTransform::new(LayerId(55), moved)), &mut doc)
                .is_err()
        );
    }

    #[test]
    fn masks_follow_their_layer_through_remove_restore_and_duplicate() {
        let mut doc = Document::new(100, 100, 72.0);
        let g = doc.add_layer(None, "g", LayerKind::Group).unwrap();
        let p = doc.add_layer(Some(g), "p", LayerKind::Pixel).unwrap();
        let mut hidden = LayerMask::hide_all(100, 100);
        hidden.tile_for_edit((0, 0))[0] = 200;
        doc.set_mask(p, Some(hidden)).unwrap();
        doc.set_mask(g, Some(LayerMask::reveal_all(100, 100)))
            .unwrap();

        let copy = doc.duplicate_layer(g).unwrap();
        let copy_child = doc.layer(copy).unwrap().children[0];
        assert_eq!(doc.mask(copy_child).unwrap().value(0, 0), 200);
        assert!(doc.mask(copy).is_some());

        let mut h = History::new();
        h.execute(Box::new(RemoveLayer::new(g)), &mut doc).unwrap();
        assert!(doc.mask(g).is_none() && doc.mask(p).is_none());
        h.undo(&mut doc).unwrap();
        assert_eq!(doc.mask(p).unwrap().value(0, 0), 200);
        assert!(doc.mask(g).is_some());
    }

    #[test]
    fn failed_command_leaves_history_untouched() {
        let mut doc = Document::new(10, 10, 72.0);
        let mut h = History::new();
        let bad = SetOpacity::new(LayerId(7), 0.5);
        assert!(h.execute(Box::new(bad), &mut doc).is_err());
        assert_eq!(h.labels().count(), 0);
    }

    #[test]
    fn paint_stroke_undo_redo() {
        let mut doc = Document::new(600, 300, 72.0);
        let id = doc.add_layer(None, "p", LayerKind::Pixel).unwrap();
        doc.pixels_mut(id).unwrap().set_pixel(1, 1, [9, 9, 9, 255]);

        // Paint across two tiles, one of which already exists.
        let mut rec = StrokeRecorder::new(id);
        {
            let img = doc.pixels_mut(id).unwrap();
            rec.touch(img, (0, 0));
            img.set_pixel(2, 2, [1, 2, 3, 255]);
            rec.touch(img, (2, 0));
            img.set_pixel(550, 5, [4, 5, 6, 255]);
        }
        let stroke = rec.finish(doc.pixels(id).unwrap()).unwrap();
        let mut h = History::new();
        h.record(Box::new(stroke));

        h.undo(&mut doc).unwrap();
        let img = doc.pixels(id).unwrap();
        assert_eq!(img.pixel(2, 2), [0; 4]);
        assert_eq!(
            img.pixel(1, 1),
            [9, 9, 9, 255],
            "earlier content survives undo"
        );
        assert!(
            img.tile((2, 0)).is_none(),
            "tile created by the stroke is removed"
        );

        h.redo(&mut doc).unwrap();
        let img = doc.pixels(id).unwrap();
        assert_eq!(img.pixel(2, 2), [1, 2, 3, 255]);
        assert_eq!(img.pixel(550, 5), [4, 5, 6, 255]);
    }

    #[test]
    fn grouping_takes_the_top_slot_undoes_exactly_and_redo_keeps_the_group_id() {
        let mut doc = Document::new(50, 50, 72.0);
        let mut h = History::new();
        let ids: Vec<LayerId> = (0..5)
            .map(|i| {
                doc.add_layer(None, format!("l{i}"), LayerKind::Pixel)
                    .unwrap()
            })
            .collect();
        let before = doc.roots().to_vec();
        // Layers 1 and 3 (not next to each other); 2 stays between them.
        let mut cmd = GroupLayers::new(vec![ids[1], ids[3]], "Group");
        // Run it by hand to read the id afterwards.
        cmd.apply(&mut doc).unwrap();
        let g = cmd.group().unwrap();
        assert_eq!(
            doc.roots(),
            &[ids[0], ids[2], g, ids[4]],
            "group sits where layer 3 was"
        );
        assert_eq!(doc.layer(g).unwrap().children, vec![ids[1], ids[3]]);
        assert_eq!(doc.layer(ids[1]).unwrap().parent, Some(g));
        cmd.revert(&mut doc).unwrap();
        assert_eq!(doc.roots(), &before[..], "exactly as before");
        assert!(doc.layer(g).is_none());
        assert_eq!(doc.layer(ids[3]).unwrap().parent, None);

        // Through the history: redo gives the same group id back.
        h.execute(
            Box::new(GroupLayers::new(vec![ids[1], ids[3]], "Group")),
            &mut doc,
        )
        .unwrap();
        let g2 = doc.layer(ids[1]).unwrap().parent.unwrap();
        h.undo(&mut doc).unwrap();
        h.redo(&mut doc).unwrap();
        assert_eq!(doc.layer(ids[1]).unwrap().parent, Some(g2));
        // Layers from different places cannot be grouped, and nothing changes.
        let inner = doc.add_layer(Some(g2), "inner", LayerKind::Pixel).unwrap();
        let roots = doc.roots().to_vec();
        let mut bad = GroupLayers::new(vec![ids[0], inner], "x");
        assert!(bad.apply(&mut doc).is_err());
        assert_eq!(doc.roots(), &roots[..]);
    }

    #[test]
    fn ungrouping_keeps_the_picture_and_is_refused_for_groups_that_do_something() {
        let mut doc = Document::new(50, 50, 72.0);
        let mut h = History::new();
        let a = doc.add_layer(None, "a", LayerKind::Pixel).unwrap();
        let g = doc.add_layer(None, "g", LayerKind::Group).unwrap();
        let c1 = doc.add_layer(Some(g), "c1", LayerKind::Pixel).unwrap();
        let c2 = doc.add_layer(Some(g), "c2", LayerKind::Pixel).unwrap();
        let top = doc.add_layer(None, "top", LayerKind::Pixel).unwrap();
        doc.layer_mut(g).unwrap().transform = Transform::translate(10.0, 5.0);
        doc.layer_mut(c1).unwrap().transform = Transform::translate(1.0, 2.0);
        let seen = |doc: &Document, id| doc.effective_transform(id).apply((0.0, 0.0));
        let (p1, p2) = (seen(&doc, c1), seen(&doc, c2));

        h.execute(Box::new(UngroupLayer::new(g)), &mut doc).unwrap();
        assert_eq!(
            doc.roots(),
            &[a, c1, c2, top],
            "the layers take the group's place"
        );
        assert!(doc.layer(g).is_none());
        assert_eq!(
            (seen(&doc, c1), seen(&doc, c2)),
            (p1, p2),
            "nothing moved on the canvas"
        );
        h.undo(&mut doc).unwrap();
        assert_eq!(doc.roots(), &[a, g, top]);
        assert_eq!(doc.layer(g).unwrap().children, vec![c1, c2]);
        assert_eq!(
            doc.layer(c1).unwrap().transform,
            Transform::translate(1.0, 2.0)
        );
        assert_eq!((seen(&doc, c1), seen(&doc, c2)), (p1, p2));

        // A group with its own opacity (or blend mode, or mask) is not plain.
        doc.layer_mut(g).unwrap().opacity = 0.5;
        assert!(!UngroupLayer::is_plain(&doc, g));
        assert!(h.execute(Box::new(UngroupLayer::new(g)), &mut doc).is_err());
        assert!(
            !UngroupLayer::is_plain(&doc, a),
            "a pixel layer is not a group"
        );
    }

    #[test]
    fn guides_are_set_undone_and_redone_and_change_the_revision() {
        use crate::guides::Guide;
        let mut doc = Document::new(100, 100, 72.0);
        let mut h = History::new();
        assert!(doc.guides().is_empty());
        let before = doc.revision();
        h.execute(
            Box::new(SetGuides::new("Add guide", vec![Guide::vertical(30.0)])),
            &mut doc,
        )
        .unwrap();
        assert_eq!(doc.guides(), &[Guide::vertical(30.0)]);
        assert!(doc.revision() > before, "so the document counts as changed");
        h.execute(
            Box::new(SetGuides::new(
                "Add guide",
                vec![
                    Guide::vertical(30.0),
                    Guide::horizontal(12.5),
                    Guide::vertical(f32::NAN),
                ],
            )),
            &mut doc,
        )
        .unwrap();
        assert_eq!(doc.guides().len(), 2, "the unusable guide was dropped");
        h.undo(&mut doc).unwrap();
        assert_eq!(doc.guides(), &[Guide::vertical(30.0)]);
        h.undo(&mut doc).unwrap();
        assert!(doc.guides().is_empty());
        h.redo(&mut doc).unwrap();
        h.redo(&mut doc).unwrap();
        assert_eq!(doc.guides().len(), 2);
    }

    #[test]
    fn artboards_are_set_undone_and_redone_and_sanitised() {
        use crate::artboards::Artboard;
        let mut doc = Document::new(1000, 800, 72.0);
        let mut h = History::new();
        h.execute(
            Box::new(SetArtboards::new(
                "Add artboard",
                vec![
                    Artboard::new("A", 0, 0, 500, 400),
                    Artboard::new("bad", 0, 0, 0, 5),
                    Artboard::new("B", 600, 0, 300, 300),
                ],
            )),
            &mut doc,
        )
        .unwrap();
        assert_eq!(doc.artboards().len(), 2, "the unusable one was dropped");
        h.undo(&mut doc).unwrap();
        assert!(doc.artboards().is_empty());
        h.redo(&mut doc).unwrap();
        assert_eq!(doc.artboards()[1].name, "B");
    }

    #[test]
    fn cropping_moves_guides_and_artboards_with_the_picture_and_undo_puts_them_back() {
        use crate::artboards::Artboard;
        use crate::guides::Guide;
        let mut doc = Document::new(1000, 800, 72.0);
        doc.set_guides(vec![Guide::vertical(300.0), Guide::horizontal(250.0)]);
        doc.set_artboards(vec![Artboard::new("A", 200, 100, 400, 300)]);
        let mut h = History::new();
        // Crop to the box starting at (150, 50), 700 x 500.
        h.execute(
            Box::new(CropCanvas::new((700, 500), Vec::new()).with_origin(150, 50)),
            &mut doc,
        )
        .unwrap();
        assert_eq!(doc.canvas_size(), (700, 500));
        assert_eq!(
            doc.guides(),
            &[Guide::vertical(150.0), Guide::horizontal(200.0)]
        );
        assert_eq!((doc.artboards()[0].x, doc.artboards()[0].y), (50, 50));
        h.undo(&mut doc).unwrap();
        assert_eq!(doc.canvas_size(), (1000, 800));
        assert_eq!(
            doc.guides(),
            &[Guide::vertical(300.0), Guide::horizontal(250.0)]
        );
        assert_eq!((doc.artboards()[0].x, doc.artboards()[0].y), (200, 100));
        h.redo(&mut doc).unwrap();
        assert_eq!(doc.guides()[0], Guide::vertical(150.0));
        // Growing the canvas to the right and down moves nothing.
        h.undo(&mut doc).unwrap();
        h.execute(Box::new(CropCanvas::new((1500, 900), Vec::new())), &mut doc)
            .unwrap();
        assert_eq!(doc.guides()[0], Guide::vertical(300.0));
        assert_eq!(doc.artboards()[0].x, 200);
    }

    #[test]
    fn growing_the_canvas_makes_room_to_paint_and_undo_shrinks_it_back() {
        let mut doc = Document::new(100, 80, 72.0);
        let a = doc.add_layer(None, "full", LayerKind::Pixel).unwrap();
        let small = doc.add_layer(None, "placed", LayerKind::Pixel).unwrap();
        doc.replace_pixels(small, crate::TiledImage::new(30, 20))
            .unwrap();
        doc.pixels_mut(a).unwrap().set_pixel(50, 40, [1, 2, 3, 255]);
        doc.pixels_mut(a)
            .unwrap()
            .set_pixel(150, 40, [9, 9, 9, 255]);
        assert_eq!(
            doc.pixels(a).unwrap().pixel(150, 40),
            [0; 4],
            "outside the canvas: ignored"
        );
        let mut h = History::new();
        h.execute(Box::new(GrowCanvas::new((300, 200))), &mut doc)
            .unwrap();
        assert_eq!(doc.canvas_size(), (300, 200));
        let img = doc.pixels(a).unwrap();
        assert_eq!((img.width(), img.height()), (300, 200));
        assert_eq!(img.pixel(50, 40), [1, 2, 3, 255], "what was there stays");
        doc.pixels_mut(a)
            .unwrap()
            .set_pixel(250, 150, [5, 6, 7, 255]);
        assert_eq!(
            doc.pixels(a).unwrap().pixel(250, 150),
            [5, 6, 7, 255],
            "room to paint"
        );
        let p = doc.pixels(small).unwrap();
        assert_eq!(
            (p.width(), p.height()),
            (30, 20),
            "a layer with its own size is left alone"
        );
        // Undo shrinks back and drops what was painted in the new part.
        doc.pixels_mut(a).unwrap().set_pixel(250, 150, [0; 4]);
        h.undo(&mut doc).unwrap();
        assert_eq!(doc.canvas_size(), (100, 80));
        let img = doc.pixels(a).unwrap();
        assert_eq!((img.width(), img.height()), (100, 80));
        assert_eq!(img.pixel(50, 40), [1, 2, 3, 255]);
        h.redo(&mut doc).unwrap();
        assert_eq!(doc.pixels(a).unwrap().width(), 300);
        // It cannot shrink or exceed the limit.
        let mut shrink = GrowCanvas::new((50, 50));
        assert!(shrink.apply(&mut doc).is_err());
        let mut huge = GrowCanvas::new((MAX_CANVAS_SIDE + 1, 100));
        assert!(huge.apply(&mut doc).is_err());
    }
}
