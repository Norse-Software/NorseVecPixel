//! Picture frames. A picture frame is a pixel layer whose pixels are a picture cut to the frame:
//! the picture itself (full size) and how it is fitted (`ImageFrameData`) are kept next to the
//! layer, so the frame can be resized, the picture moved or zoomed inside it, and the shape
//! changed without losing anything. Like text and shapes, the layer's own pixels are derived
//! data that the editing code draws again and hands to the commands.

use std::sync::Arc;

use crate::document::{DocError, Document, Removed};
use crate::history::Command;
use crate::layer::{LayerId, LayerKind};
use crate::pixels::TiledImage;
use crate::transform::Transform;

/// Smallest and largest side of a picture frame, in pixels.
pub const MIN_IMAGE_FRAME: f32 = 4.0;
pub const MAX_IMAGE_FRAME: f32 = 20_000.0;
/// Most pixels a frame may have (width times height).
pub const MAX_IMAGE_AREA: f64 = 40_000_000.0;
/// Zoom of the picture inside the frame (on top of the fit).
pub const MIN_ZOOM: f32 = 0.05;
pub const MAX_ZOOM: f32 = 50.0;

/// How the picture is first fitted into the frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PictureFit {
    /// Covers the whole frame, keeping its proportions (the picture is cut at the edges).
    #[default]
    Fill,
    /// Fits wholly inside the frame, keeping its proportions.
    Fit,
    /// Stretched to the frame's size.
    Stretch,
    /// At its own size, centred.
    Original,
}

/// The outline the picture is cut to.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum FrameShape {
    #[default]
    Rectangle,
    Ellipse,
    /// A rectangle with rounded corners of this radius (pixels).
    Rounded(f32),
}

/// How a picture frame looks.
#[derive(Clone, Debug)]
pub struct ImageFrameData {
    pub width: f32,
    pub height: f32,
    pub fit: PictureFit,
    /// Extra zoom of the picture on top of `fit` (1 = as fitted).
    pub zoom: f32,
    /// How far the picture is moved from the centre of the frame, in frame pixels.
    pub offset: (f32, f32),
    pub shape: FrameShape,
    /// The picture (RGBA8, straight alpha, sRGB); `None`: an empty frame.
    pub picture: Option<Arc<TiledImage>>,
}

impl PartialEq for ImageFrameData {
    fn eq(&self, o: &Self) -> bool {
        self.width == o.width
            && self.height == o.height
            && self.fit == o.fit
            && self.zoom == o.zoom
            && self.offset == o.offset
            && self.shape == o.shape
            && match (&self.picture, &o.picture) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            }
    }
}

impl ImageFrameData {
    /// An empty frame of this size.
    pub fn empty(width: f32, height: f32) -> Self {
        let mut d = Self {
            width,
            height,
            fit: PictureFit::Fill,
            zoom: 1.0,
            offset: (0.0, 0.0),
            shape: FrameShape::Rectangle,
            picture: None,
        };
        d.sanitize();
        d
    }

    /// Brings every number into range, so a file or a field can never make a frame the renderer
    /// cannot handle.
    pub fn sanitize(&mut self) {
        let tame = |v: f32, lo: f32, hi: f32, fallback: f32| {
            if v.is_finite() {
                v.clamp(lo, hi)
            } else {
                fallback
            }
        };
        self.width = tame(self.width, MIN_IMAGE_FRAME, MAX_IMAGE_FRAME, 200.0).round();
        self.height = tame(self.height, MIN_IMAGE_FRAME, MAX_IMAGE_FRAME, 200.0).round();
        self.zoom = tame(self.zoom, MIN_ZOOM, MAX_ZOOM, 1.0);
        let reach = MAX_IMAGE_FRAME * 4.0;
        self.offset = (
            tame(self.offset.0, -reach, reach, 0.0),
            tame(self.offset.1, -reach, reach, 0.0),
        );
        // The drawn picture is a frame-sized image: keep it to a size that fits in memory.
        let area = f64::from(self.width) * f64::from(self.height);
        if area > MAX_IMAGE_AREA {
            self.height = (MAX_IMAGE_AREA / f64::from(self.width)).floor() as f32;
        }
        if let FrameShape::Rounded(r) = &mut self.shape {
            *r = tame(*r, 0.0, MAX_IMAGE_FRAME, 0.0);
        }
    }

    /// Where the picture's pixels land in the frame: picture pixel -> frame pixel.
    pub fn picture_transform(&self) -> Option<Transform> {
        let pic = self.picture.as_ref()?;
        let (pw, ph) = (pic.width() as f32, pic.height() as f32);
        if pw < 1.0 || ph < 1.0 {
            return None;
        }
        let (sx, sy) = match self.fit {
            PictureFit::Fill => {
                let s = (self.width / pw).max(self.height / ph);
                (s, s)
            }
            PictureFit::Fit => {
                let s = (self.width / pw).min(self.height / ph);
                (s, s)
            }
            PictureFit::Stretch => (self.width / pw, self.height / ph),
            PictureFit::Original => (1.0, 1.0),
        };
        let (sx, sy) = (sx * self.zoom, sy * self.zoom);
        Some(Transform {
            a: sx,
            b: 0.0,
            c: 0.0,
            d: sy,
            tx: (self.width - pw * sx) / 2.0 + self.offset.0,
            ty: (self.height - ph * sy) / 2.0 + self.offset.1,
        })
    }
}

/// Adds a new picture frame layer.
pub struct AddImageFrame {
    name: String,
    parent: Option<LayerId>,
    data: ImageFrameData,
    pixels: Option<TiledImage>,
    transform: Transform,
    id: Option<LayerId>,
    stash: Option<Removed>,
}

impl AddImageFrame {
    pub fn new(
        name: impl Into<String>,
        parent: Option<LayerId>,
        data: ImageFrameData,
        pixels: TiledImage,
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

impl Command for AddImageFrame {
    fn label(&self) -> &str {
        "Add picture frame"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        if let Some(removed) = self.stash.take() {
            return doc.restore(removed);
        }
        let pixels = self
            .pixels
            .take()
            .ok_or_else(|| DocError::Invalid("picture frame already added".into()))?;
        let id = doc.add_layer(self.parent, self.name.clone(), LayerKind::Pixel)?;
        self.id = Some(id);
        doc.replace_pixels(id, pixels)?;
        doc.replace_imageframe(id, Some(self.data.clone()))?;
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

/// Changes a picture frame: the new record with the pixels drawn from it and the layer's
/// position, or (rasterise) drops the record and keeps the pixels.
pub struct SetImageFrame {
    label: &'static str,
    layer: LayerId,
    new: Option<Change>,
    old: Option<Change>,
}

#[derive(Default)]
struct Change {
    data: Option<ImageFrameData>,
    pixels: Option<TiledImage>,
    transform: Option<Transform>,
}

impl SetImageFrame {
    pub fn edit(
        layer: LayerId,
        label: &'static str,
        data: ImageFrameData,
        pixels: TiledImage,
        transform: Transform,
    ) -> Self {
        Self {
            label,
            layer,
            new: Some(Change {
                data: Some(data),
                pixels: Some(pixels),
                transform: Some(transform),
            }),
            old: None,
        }
    }

    pub fn rasterise(layer: LayerId) -> Self {
        Self {
            label: "Rasterise picture frame",
            layer,
            new: Some(Change::default()),
            old: None,
        }
    }

    fn swap(doc: &mut Document, layer: LayerId, change: Change) -> Result<Change, DocError> {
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
        let data = doc.replace_imageframe(layer, change.data)?;
        Ok(Change {
            data,
            pixels,
            transform,
        })
    }
}

impl Command for SetImageFrame {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::History;

    fn picture(w: u32, h: u32) -> Arc<TiledImage> {
        let mut img = TiledImage::new(w, h);
        img.fill_rect(0, 0, w, h, [200, 30, 30, 255]);
        Arc::new(img)
    }

    #[test]
    fn the_fit_modes_place_the_picture_as_named() {
        let mut d = ImageFrameData::empty(200.0, 100.0);
        d.picture = Some(picture(100, 100));
        // Fill: scaled 2x, cut at top and bottom.
        let t = d.picture_transform().unwrap();
        assert_eq!((t.a, t.d, t.tx, t.ty), (2.0, 2.0, 0.0, -50.0));
        d.fit = PictureFit::Fit;
        let t = d.picture_transform().unwrap();
        assert_eq!((t.a, t.d, t.tx, t.ty), (1.0, 1.0, 50.0, 0.0));
        d.fit = PictureFit::Stretch;
        let t = d.picture_transform().unwrap();
        assert_eq!((t.a, t.d), (2.0, 1.0));
        d.fit = PictureFit::Original;
        d.zoom = 2.0;
        d.offset = (10.0, -5.0);
        let t = d.picture_transform().unwrap();
        assert_eq!((t.a, t.tx, t.ty), (2.0, 0.0 + 10.0, -50.0 - 5.0));
        // Hostile numbers are tamed.
        d.zoom = f32::NAN;
        d.width = 1.0e12;
        d.sanitize();
        assert_eq!((d.zoom, d.width), (1.0, MAX_IMAGE_FRAME));
        assert!(
            ImageFrameData::empty(10.0, 10.0)
                .picture_transform()
                .is_none()
        );
    }

    #[test]
    fn a_picture_frame_is_added_changed_and_removed_with_undo() {
        let mut doc = Document::new(300, 300, 72.0);
        let mut h = History::new();
        let data = ImageFrameData::empty(100.0, 80.0);
        let mut add = AddImageFrame::new(
            "Picture",
            None,
            data.clone(),
            TiledImage::new(100, 80),
            Transform::translate(10.0, 20.0),
        );
        add.apply(&mut doc).unwrap();
        let id = add.id().unwrap();
        h.record(Box::new(add));
        assert_eq!(doc.imageframe(id), Some(&data));

        let mut bigger = data.clone();
        bigger.width = 150.0;
        bigger.picture = Some(picture(40, 40));
        h.execute(
            Box::new(SetImageFrame::edit(
                id,
                "Edit picture frame",
                bigger.clone(),
                TiledImage::new(150, 80),
                Transform::translate(10.0, 20.0),
            )),
            &mut doc,
        )
        .unwrap();
        assert_eq!(doc.imageframe(id), Some(&bigger));
        h.undo(&mut doc).unwrap();
        assert_eq!(doc.imageframe(id), Some(&data));
        h.redo(&mut doc).unwrap();
        h.execute(Box::new(SetImageFrame::rasterise(id)), &mut doc)
            .unwrap();
        assert!(doc.imageframe(id).is_none());
        h.undo(&mut doc).unwrap();
        assert_eq!(doc.imageframe(id), Some(&bigger));

        // Delete and undo brings the picture back too; a copy has its own record.
        h.execute(Box::new(crate::history::RemoveLayer::new(id)), &mut doc)
            .unwrap();
        assert!(doc.imageframe(id).is_none());
        h.undo(&mut doc).unwrap();
        assert_eq!(doc.imageframe(id), Some(&bigger));
        let copy = doc.duplicate_layer(id).unwrap();
        assert_eq!(doc.imageframe(copy), Some(&bigger));
        // A layer is text, a shape or a picture frame, never two of them.
        assert!(
            doc.replace_text(id, Some(crate::TextData::default()))
                .is_err()
        );
    }
}
