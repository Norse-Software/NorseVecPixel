//! Smart objects: a layer (`LayerKind::Embedded`) that holds an embedded picture or a whole
//! embedded Norse Vecpixel document (its own layer tree) instead of pixels of its own.
//!
//! The layer shows the contents at their NATIVE resolution through its own transform (and warp,
//! mask, effects ...), so scaling a smart object down and up again loses nothing: the contents
//! are never resampled for good. The picture shown is worked out once, when the contents are set
//! (`SmartObject::picture`; for an embedded document it is the document composited by the caller,
//! `nvp_raster::smart_object`, since the core cannot render), and shared by `Arc` between undo
//! steps, duplicates, snapshots and the render copy, so copying a smart object is cheap.
//!
//! Rendering: `Document::for_render` turns every smart object into a pixel layer whose pixels are
//! that picture (tiles shared, so the GPU sees the same tile versions and uploads nothing new);
//! the renderers need no code of their own for it.
//!
//! Nesting: an embedded document may hold smart objects too, at most `MAX_SMART_DEPTH` levels in
//! all. Snapshots and the preview of an embedded document are dropped when it is embedded.

use std::sync::Arc;

use crate::document::{DocError, Document, Removed};
use crate::history::Command;
use crate::layer::{Layer, LayerId, LayerKind};
use crate::mask::LayerMask;
use crate::pixels::TiledImage;
use crate::transform::Transform;

/// How deep smart objects may be nested (a smart object holding a document that holds a smart
/// object ... counts each level).
pub const MAX_SMART_DEPTH: u32 = 4;

/// Longest side of the contents of a smart object, in pixels.
pub const MAX_SMART_SIDE: u32 = 100_000;

/// What a smart object holds.
#[derive(Clone, Debug)]
pub enum SmartSource {
    /// A picture, at its own size.
    Picture(Arc<TiledImage>),
    /// A whole document with its own layers.
    Document(Arc<Document>),
}

/// The contents of a smart object layer.
#[derive(Clone, Debug)]
pub struct SmartObject {
    source: SmartSource,
    /// What the contents look like at their own size (the document composited, or the picture
    /// itself). The layer shows this through its transform.
    picture: Arc<TiledImage>,
    /// Levels of smart objects, this one included.
    depth: u32,
    /// Where the contents came from (a file name, or the layers they were made of).
    pub name: String,
}

impl SmartObject {
    /// A smart object holding a picture.
    pub fn from_picture(name: impl Into<String>, picture: TiledImage) -> Result<Self, DocError> {
        Self::check_size(picture.width(), picture.height())?;
        let picture = Arc::new(picture);
        Ok(Self {
            source: SmartSource::Picture(picture.clone()),
            picture,
            depth: 1,
            name: name.into(),
        })
    }

    /// A smart object holding a document; `picture` is that document composited at its own
    /// canvas size (made by `nvp_raster::smart_object`). The document's snapshots, preview and
    /// selection are dropped. Refused when the nesting would be deeper than `MAX_SMART_DEPTH`.
    pub fn from_document(
        name: impl Into<String>,
        mut doc: Document,
        picture: TiledImage,
    ) -> Result<Self, DocError> {
        let (w, h) = doc.canvas_size();
        Self::check_size(w, h)?;
        if (picture.width(), picture.height()) != (w, h) {
            return Err(DocError::Invalid(
                "the picture of an embedded document must be as large as its canvas".into(),
            ));
        }
        let depth = 1 + doc.smart_depth();
        if depth > MAX_SMART_DEPTH {
            return Err(DocError::Invalid(format!(
                "smart objects can be nested at most {MAX_SMART_DEPTH} levels deep"
            )));
        }
        doc.snapshots.clear();
        doc.preview = None;
        if doc.selection().is_some() {
            doc.set_selection(None);
        }
        Ok(Self {
            source: SmartSource::Document(Arc::new(doc)),
            picture: Arc::new(picture),
            depth,
            name: name.into(),
        })
    }

    fn check_size(w: u32, h: u32) -> Result<(), DocError> {
        if w == 0 || h == 0 || w > MAX_SMART_SIDE || h > MAX_SMART_SIDE {
            return Err(DocError::Invalid(
                "the contents of a smart object have an impossible size".into(),
            ));
        }
        Ok(())
    }

    pub fn source(&self) -> &SmartSource {
        &self.source
    }

    /// The embedded document, when the smart object holds one.
    pub fn document(&self) -> Option<&Arc<Document>> {
        match &self.source {
            SmartSource::Document(d) => Some(d),
            SmartSource::Picture(_) => None,
        }
    }

    /// What the contents look like at their own size.
    pub fn picture(&self) -> &Arc<TiledImage> {
        &self.picture
    }

    /// Levels of smart objects, this one included (1 = no smart objects inside).
    pub fn depth(&self) -> u32 {
        self.depth
    }

    /// Size of the contents in pixels.
    pub fn native_size(&self) -> (u32, u32) {
        (self.picture.width(), self.picture.height())
    }

    /// "picture" or "document".
    pub fn kind_name(&self) -> &'static str {
        match self.source {
            SmartSource::Picture(_) => "picture",
            SmartSource::Document(_) => "document",
        }
    }

    /// Whether both hold the very same contents (not a copy).
    pub fn same_contents(&self, other: &SmartObject) -> bool {
        Arc::ptr_eq(&self.picture, &other.picture)
    }
}

impl Document {
    /// The contents of a smart object layer.
    pub fn smart(&self, id: LayerId) -> Option<&SmartObject> {
        self.smart.get(&id)
    }

    /// The picture a layer holds: a pixel layer's pixels, or the picture of a smart object.
    pub fn picture(&self, id: LayerId) -> Option<&TiledImage> {
        self.pixels(id)
            .or_else(|| self.smart.get(&id).map(|s| &**s.picture()))
    }

    /// Levels of smart objects inside this document (0 = none).
    pub fn smart_depth(&self) -> u32 {
        self.smart
            .values()
            .map(SmartObject::depth)
            .max()
            .unwrap_or(0)
    }

    /// Replaces the contents of a smart object layer; returns the old ones.
    pub fn set_smart(&mut self, id: LayerId, obj: SmartObject) -> Result<SmartObject, DocError> {
        let kind = self.layer(id).ok_or(DocError::NoSuchLayer(id))?.kind;
        if kind != LayerKind::Embedded {
            return Err(DocError::Invalid("not a smart object".into()));
        }
        Self::check_depth(&obj)?;
        let old = self
            .smart
            .get(&id)
            .cloned()
            .ok_or_else(|| DocError::Invalid("the smart object has no contents".into()))?;
        self.revision += 1;
        self.smart.insert(id, obj);
        Ok(old)
    }

    fn check_depth(obj: &SmartObject) -> Result<(), DocError> {
        if obj.depth() > MAX_SMART_DEPTH {
            return Err(DocError::Invalid(format!(
                "smart objects can be nested at most {MAX_SMART_DEPTH} levels deep"
            )));
        }
        Ok(())
    }

    /// Adds a smart object layer on top of `parent` (or at root level).
    pub fn add_smart_layer(
        &mut self,
        parent: Option<LayerId>,
        name: impl Into<String>,
        obj: SmartObject,
    ) -> Result<LayerId, DocError> {
        Self::check_depth(&obj)?;
        let id = self.add_layer(parent, name, LayerKind::Embedded)?;
        self.smart.insert(id, obj);
        Ok(id)
    }

    /// Installs smart objects read from a file: only for smart object layers; a smart object
    /// layer without contents gets an empty picture. Not an edit.
    pub fn load_smart(&mut self, objects: std::collections::HashMap<LayerId, SmartObject>) {
        self.smart = objects
            .into_iter()
            .filter(|(id, o)| {
                o.depth() <= MAX_SMART_DEPTH
                    && self
                        .layer(*id)
                        .is_some_and(|l| l.kind == LayerKind::Embedded)
            })
            .collect();
        let missing: Vec<LayerId> = self
            .layers
            .iter()
            .flatten()
            .filter(|l| l.kind == LayerKind::Embedded && !self.smart.contains_key(&l.id))
            .map(|l| l.id)
            .collect();
        for id in missing {
            if let Ok(empty) = SmartObject::from_picture("Empty", TiledImage::new(1, 1)) {
                self.smart.insert(id, empty);
            }
        }
    }

    /// Every smart object of the document and its picture, for the render copy.
    pub(crate) fn expand_smart_for_render(&mut self) {
        let ids: Vec<LayerId> = self.smart.keys().copied().collect();
        for id in ids {
            let Some(pic) = self.smart.get(&id).map(|s| (**s.picture()).clone()) else {
                continue;
            };
            if let Some(Some(l)) = self.layers.get_mut(id.0 as usize) {
                l.kind = LayerKind::Pixel;
                self.pixels.insert(id, pic);
            }
        }
    }

    /// Whether any layer is a smart object.
    pub fn has_smart(&self) -> bool {
        !self.smart.is_empty()
    }

    /// Turns a smart object into a plain pixel layer holding its picture at its own size (the
    /// layer keeps its transform, so it looks the same). Returns the contents, for undo.
    pub fn rasterise_smart(&mut self, id: LayerId) -> Result<SmartObject, DocError> {
        let obj = self
            .smart
            .get(&id)
            .cloned()
            .ok_or_else(|| DocError::Invalid("not a smart object".into()))?;
        let mut pixels = (**obj.picture()).clone();
        pixels.set_depth(self.depth());
        self.revision += 1;
        self.smart.remove(&id);
        if let Some(Some(l)) = self.layers.get_mut(id.0 as usize) {
            l.kind = LayerKind::Pixel;
        }
        self.pixels.insert(id, pixels);
        Ok(obj)
    }

    /// Undoes `rasterise_smart`.
    pub fn unrasterise_smart(&mut self, id: LayerId, obj: SmartObject) -> Result<(), DocError> {
        let kind = self.layer(id).ok_or(DocError::NoSuchLayer(id))?.kind;
        if kind != LayerKind::Pixel {
            return Err(DocError::Invalid("not a pixel layer".into()));
        }
        self.revision += 1;
        self.pixels.remove(&id);
        if let Some(Some(l)) = self.layers.get_mut(id.0 as usize) {
            l.kind = LayerKind::Embedded;
        }
        self.smart.insert(id, obj);
        Ok(())
    }
}

/// Adds a smart object layer, optionally at a given place among its siblings and with the
/// properties (transform, opacity, blend mode, mask ...) of a layer it stands in for.
pub struct AddSmartLayer {
    parent: Option<LayerId>,
    index: Option<usize>,
    name: String,
    obj: SmartObject,
    like: Option<Layer>,
    mask: Option<LayerMask>,
    id: Option<LayerId>,
    stash: Option<Removed>,
}

impl AddSmartLayer {
    pub fn new(parent: Option<LayerId>, name: impl Into<String>, obj: SmartObject) -> Self {
        Self {
            parent,
            index: None,
            name: name.into(),
            obj,
            like: None,
            mask: None,
            id: None,
            stash: None,
        }
    }

    /// Puts the layer at `index` among its siblings (bottom first) instead of on top.
    pub fn at(mut self, index: usize) -> Self {
        self.index = Some(index);
        self
    }

    /// Takes over the look of `layer` (visibility, opacity, blend mode, transform, warp,
    /// effects, clipping, blend ranges, colour tag) and its mask.
    pub fn like(mut self, layer: Layer, mask: Option<LayerMask>) -> Self {
        self.like = Some(layer);
        self.mask = mask;
        self
    }

    /// Places it with this transform.
    pub fn with_transform(mut self, t: Transform) -> Self {
        let mut l = self
            .like
            .take()
            .unwrap_or_else(|| Layer::new(LayerId(0), String::new(), LayerKind::Embedded, None));
        l.transform = t;
        self.like = Some(l);
        self
    }

    /// The new layer, once the command has run.
    pub fn result(&self) -> Option<LayerId> {
        self.id
    }
}

impl Command for AddSmartLayer {
    fn label(&self) -> &str {
        "New smart object"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        if let Some(removed) = self.stash.take() {
            return doc.restore(removed);
        }
        let id = doc.add_smart_layer(self.parent, self.name.clone(), self.obj.clone())?;
        self.id = Some(id);
        if let Some(index) = self.index {
            doc.move_layer(id, self.parent, index)?;
        }
        if let Some(like) = &self.like
            && let Some(l) = doc.layer_mut(id)
        {
            l.visible = like.visible;
            l.locked = like.locked;
            l.mask_enabled = like.mask_enabled;
            l.opacity = like.opacity;
            l.blend = like.blend;
            l.transform = like.transform;
            l.warp = like.warp.clone();
            l.effects = like.effects;
            l.clipped = like.clipped;
            l.fill_opacity = like.fill_opacity;
            l.blend_if = like.blend_if;
            l.tag = like.tag;
        }
        if let Some(m) = self.mask.clone() {
            doc.set_mask(id, Some(m))?;
        }
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let id = self
            .id
            .ok_or_else(|| DocError::Invalid("not applied".into()))?;
        self.stash = Some(doc.remove_layer(id)?);
        Ok(())
    }
}

/// Replaces the contents of a smart object (Replace Contents, or the edited document coming back
/// from its tab).
pub struct SetSmart {
    layer: LayerId,
    new: Option<SmartObject>,
    old: Option<SmartObject>,
}

impl SetSmart {
    pub fn new(layer: LayerId, obj: SmartObject) -> Self {
        Self {
            layer,
            new: Some(obj),
            old: None,
        }
    }
}

impl Command for SetSmart {
    fn label(&self) -> &str {
        "Change smart object contents"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let new = self
            .new
            .take()
            .ok_or_else(|| DocError::Invalid("already applied".into()))?;
        match doc.set_smart(self.layer, new.clone()) {
            Ok(old) => {
                self.old = Some(old);
                Ok(())
            }
            Err(e) => {
                self.new = Some(new);
                Err(e)
            }
        }
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let old = self
            .old
            .take()
            .ok_or_else(|| DocError::Invalid("not applied".into()))?;
        self.new = Some(doc.set_smart(self.layer, old)?);
        Ok(())
    }
}

/// Turns a smart object into a plain pixel layer (its picture at its own size; the layer keeps
/// its transform).
pub struct RasteriseSmart {
    layer: LayerId,
    old: Option<SmartObject>,
}

impl RasteriseSmart {
    pub fn new(layer: LayerId) -> Self {
        Self { layer, old: None }
    }
}

impl Command for RasteriseSmart {
    fn label(&self) -> &str {
        "Rasterise smart object"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        self.old = Some(doc.rasterise_smart(self.layer)?);
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let old = self
            .old
            .take()
            .ok_or_else(|| DocError::Invalid("not applied".into()))?;
        doc.unrasterise_smart(self.layer, old)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::{Batch, DuplicateLayer, History, RemoveLayer};

    fn picture(w: u32, h: u32, rgba: [u8; 4]) -> TiledImage {
        let mut img = TiledImage::new(w, h);
        img.fill_rect(0, 0, w, h, rgba);
        img
    }

    /// An embedded document with one pixel layer; its "picture" is just that layer (the core
    /// cannot composite, and one opaque layer at the origin looks exactly like itself).
    fn embedded(w: u32, h: u32) -> (Document, TiledImage) {
        let mut d = Document::new(w, h, 72.0);
        let id = d.add_layer(None, "inside", LayerKind::Pixel).unwrap();
        let pic = picture(w, h, [0, 200, 0, 255]);
        *d.pixels_mut(id).unwrap() = pic.clone();
        (d, pic)
    }

    #[test]
    fn a_smart_object_is_added_undone_and_redone() {
        let mut doc = Document::new(100, 100, 72.0);
        let base = doc.add_layer(None, "base", LayerKind::Pixel).unwrap();
        let obj = SmartObject::from_picture("p", picture(40, 20, [255, 0, 0, 255])).unwrap();
        let mut h = History::default();
        let mut add =
            AddSmartLayer::new(None, "Smart", obj).with_transform(Transform::translate(5.0, 6.0));
        add.apply(&mut doc).unwrap();
        let id = add.result().unwrap();
        h.record(Box::new(add));
        assert_eq!(doc.layer(id).unwrap().kind, LayerKind::Embedded);
        assert_eq!(doc.smart(id).unwrap().native_size(), (40, 20));
        assert!(doc.pixels(id).is_none());
        assert_eq!(doc.picture(id).unwrap().pixel(1, 1), [255, 0, 0, 255]);
        let b = doc.canvas_bounds(id).unwrap();
        assert_eq!((b.x0, b.y0, b.x1, b.y1), (5.0, 6.0, 45.0, 26.0));
        assert_eq!(doc.roots(), &[base, id]);
        h.undo(&mut doc).unwrap();
        assert!(doc.layer(id).is_none() && doc.smart(id).is_none());
        h.redo(&mut doc).unwrap();
        assert_eq!(doc.smart(id).unwrap().native_size(), (40, 20));
    }

    #[test]
    fn converting_layers_takes_their_place_and_undoes_in_one_step() {
        let mut doc = Document::new(50, 50, 72.0);
        let a = doc.add_layer(None, "a", LayerKind::Pixel).unwrap();
        let b = doc.add_layer(None, "b", LayerKind::Pixel).unwrap();
        let c = doc.add_layer(None, "c", LayerKind::Pixel).unwrap();
        let (inner, pic) = embedded(50, 50);
        let obj = SmartObject::from_document("a, b", inner, pic).unwrap();
        let mut h = History::default();
        let mut add = AddSmartLayer::new(None, "Smart", obj).at(1);
        add.apply(&mut doc).unwrap();
        let id = add.result().unwrap();
        let mut rest: Vec<Box<dyn Command>> = Vec::new();
        for x in [a, b] {
            let mut r = RemoveLayer::new(x);
            r.apply(&mut doc).unwrap();
            rest.push(Box::new(r));
        }
        let mut all: Vec<Box<dyn Command>> = vec![Box::new(add)];
        all.extend(rest);
        h.record(Box::new(Batch::applied("Convert to smart object", all)));
        assert_eq!(doc.roots(), &[id, c]);
        assert_eq!(doc.smart(id).unwrap().kind_name(), "document");
        h.undo(&mut doc).unwrap();
        assert_eq!(doc.roots(), &[a, b, c]);
        h.redo(&mut doc).unwrap();
        assert_eq!(doc.roots(), &[id, c]);
    }

    #[test]
    fn nesting_stops_at_the_depth_limit() {
        let (mut d, mut pic) = embedded(10, 10);
        let mut obj = SmartObject::from_document("1", d.clone(), pic.clone()).unwrap();
        assert_eq!(obj.depth(), 1);
        for level in 2..=MAX_SMART_DEPTH {
            d = Document::new(10, 10, 72.0);
            d.add_smart_layer(None, "inner", obj.clone()).unwrap();
            pic = picture(10, 10, [0, 0, 0, 255]);
            obj = SmartObject::from_document("n", d.clone(), pic.clone()).unwrap();
            assert_eq!(obj.depth(), level);
        }
        let mut deeper = Document::new(10, 10, 72.0);
        deeper.add_smart_layer(None, "inner", obj).unwrap();
        assert!(SmartObject::from_document("too deep", deeper, pic).is_err());
    }

    #[test]
    fn duplicates_share_the_contents() {
        let mut doc = Document::new(30, 30, 72.0);
        let obj = SmartObject::from_picture("p", picture(8, 8, [1, 2, 3, 255])).unwrap();
        let id = doc.add_smart_layer(None, "s", obj).unwrap();
        let mut dup = DuplicateLayer::new(id);
        dup.apply(&mut doc).unwrap();
        let copy = doc.walk().into_iter().find(|&l| l != id).unwrap();
        assert!(
            doc.smart(id)
                .unwrap()
                .same_contents(doc.smart(copy).unwrap())
        );
        // Copy and paste carries it too.
        let clip = doc.clip_layers(&[id]);
        let mut other = Document::new(30, 30, 72.0);
        let pasted = other.paste_clip(&clip, None);
        assert!(
            other
                .smart(pasted[0])
                .unwrap()
                .same_contents(doc.smart(id).unwrap())
        );
    }

    #[test]
    fn replacing_and_rasterising_undo() {
        let mut doc = Document::new(30, 30, 72.0);
        let obj = SmartObject::from_picture("p", picture(8, 8, [1, 2, 3, 255])).unwrap();
        let id = doc.add_smart_layer(None, "s", obj).unwrap();
        let other = SmartObject::from_picture("q", picture(4, 4, [9, 9, 9, 255])).unwrap();
        let mut set = SetSmart::new(id, other);
        set.apply(&mut doc).unwrap();
        assert_eq!(doc.smart(id).unwrap().native_size(), (4, 4));
        set.revert(&mut doc).unwrap();
        assert_eq!(doc.smart(id).unwrap().native_size(), (8, 8));
        let mut r = RasteriseSmart::new(id);
        r.apply(&mut doc).unwrap();
        assert_eq!(doc.layer(id).unwrap().kind, LayerKind::Pixel);
        assert_eq!(doc.pixels(id).unwrap().pixel(2, 2), [1, 2, 3, 255]);
        assert!(doc.smart(id).is_none());
        r.revert(&mut doc).unwrap();
        assert_eq!(doc.layer(id).unwrap().kind, LayerKind::Embedded);
        assert!(doc.pixels(id).is_none() && doc.smart(id).is_some());
    }

    #[test]
    fn the_render_copy_shows_smart_objects_as_pixel_layers_sharing_tiles() {
        let mut doc = Document::new(30, 30, 72.0);
        let obj = SmartObject::from_picture("p", picture(8, 8, [1, 2, 3, 255])).unwrap();
        let id = doc.add_smart_layer(None, "s", obj).unwrap();
        let shown = doc.for_render();
        assert_eq!(shown.layer(id).unwrap().kind, LayerKind::Pixel);
        let a = shown.pixels(id).unwrap().tile((0, 0)).unwrap().version();
        let b = doc.picture(id).unwrap().tile((0, 0)).unwrap().version();
        assert_eq!(a, b);
        assert_eq!(shown.revision(), doc.revision());
    }

    #[test]
    fn embedding_drops_snapshots() {
        let (mut d, pic) = embedded(10, 10);
        d.add_snapshot("snap");
        let obj = SmartObject::from_document("x", d, pic).unwrap();
        assert!(obj.document().unwrap().snapshots().is_empty());
    }
}
