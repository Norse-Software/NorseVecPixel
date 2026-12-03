//! Smart objects (see `nvp_core::smart`): the picture of an embedded document, and smart objects
//! made from layers of a document.

use nvp_core::{DocError, Document, LayerId, LayerKind, SmartObject, TiledImage, Transform};

use crate::composite::{composite_document, store_linear};

/// An embedded document composited at its own canvas size, at its own bits per channel: what a
/// smart object holding it shows.
pub fn smart_picture(doc: &Document) -> TiledImage {
    let (w, h) = doc.canvas_size();
    store_linear(&composite_document(doc), w, h, doc.depth())
}

/// A smart object holding `doc` (its picture is worked out here).
pub fn smart_object(name: impl Into<String>, doc: Document) -> Result<SmartObject, DocError> {
    let picture = smart_picture(&doc);
    SmartObject::from_document(name, doc, picture)
}

/// A new document of `doc`'s canvas size, depth and text styles holding copies of the layers
/// `ids` (with everything inside them), in the order they have in `doc`.
pub fn document_of_layers(doc: &Document, ids: &[LayerId]) -> Document {
    let (w, h) = doc.canvas_size();
    let mut inner = Document::new(w, h, doc.dpi);
    inner.set_depth(doc.depth());
    inner.load_styles(doc.styles().clone());
    let order = doc.walk();
    let mut ids: Vec<LayerId> = ids.to_vec();
    ids.sort_by_key(|id| order.iter().position(|o| o == id).unwrap_or(usize::MAX));
    ids.dedup();
    inner.paste_clip(&doc.clip_layers(&ids), None);
    inner
}

/// A smart object made of copies of the layers `ids` of `doc` (an embedded document of the same
/// canvas size, so the layers keep their places).
pub fn smart_from_layers(
    doc: &Document,
    ids: &[LayerId],
    name: impl Into<String>,
) -> Result<SmartObject, DocError> {
    if ids.is_empty() {
        return Err(DocError::Invalid(
            "no layers to make a smart object of".into(),
        ));
    }
    smart_object(name, document_of_layers(doc, ids))
}

/// Room kept around the content when a layer has styles (glows and shadows reach past it).
const STYLE_MARGIN: f32 = 96.0;

/// The smallest canvas rectangle `(x, y, width, height)` that holds everything `ids` show, when
/// making a smart object of them may use a canvas of just that size. `None` (keep the whole
/// canvas) when the layers include adjustments, filters or fill layers (they act on the whole
/// canvas), when nothing shows, or when the rectangle is not smaller than the canvas.
pub fn content_rect(doc: &Document, ids: &[LayerId]) -> Option<(i32, i32, u32, u32)> {
    let mut all: Vec<LayerId> = Vec::new();
    let mut stack: Vec<LayerId> = ids.to_vec();
    while let Some(id) = stack.pop() {
        let l = doc.layer(id)?;
        if matches!(
            l.kind,
            LayerKind::Adjustment | LayerKind::LiveFilter | LayerKind::Fill
        ) {
            return None;
        }
        all.push(id);
        stack.extend(l.children.iter().copied());
    }
    let styled = all
        .iter()
        .any(|&id| doc.effects(id).is_some_and(|e| !e.is_identity()));
    let margin = if styled { STYLE_MARGIN } else { 0.0 };
    let b = ids
        .iter()
        .filter_map(|&id| doc.canvas_bounds(id))
        .reduce(nvp_core::Rect::union)?;
    let x0 = (b.x0 - margin).floor() as i32;
    let y0 = (b.y0 - margin).floor() as i32;
    let x1 = (b.x1 + margin).ceil() as i32;
    let y1 = (b.y1 + margin).ceil() as i32;
    let (w, h) = ((x1 - x0).max(1) as u32, (y1 - y0).max(1) as u32);
    let (cw, ch) = doc.canvas_size();
    if w > 16_384 || h > 16_384 || u64::from(w) * u64::from(h) >= u64::from(cw) * u64::from(ch) {
        return None;
    }
    Some((x0, y0, w, h))
}

/// Like `smart_from_layers`, but the embedded canvas is cut to what the layers cover (see
/// `content_rect`). Returns the smart object and where its top-left corner lies in `doc`: the
/// new layer must be placed with `Transform::translate(x, y)` for nothing to move. Without a
/// smaller rectangle the result is the same as `smart_from_layers` and the offset is (0, 0).
pub fn smart_from_layers_trimmed(
    doc: &Document,
    ids: &[LayerId],
    name: impl Into<String>,
) -> Result<(SmartObject, (i32, i32)), DocError> {
    let Some((x, y, w, h)) = content_rect(doc, ids) else {
        return smart_from_layers(doc, ids, name).map(|o| (o, (0, 0)));
    };
    let mut inner = Document::new(w, h, doc.dpi);
    inner.set_depth(doc.depth());
    inner.load_styles(doc.styles().clone());
    let order = doc.walk();
    let mut sorted: Vec<LayerId> = ids.to_vec();
    sorted.sort_by_key(|id| order.iter().position(|o| o == id).unwrap_or(usize::MAX));
    sorted.dedup();
    inner.paste_clip(&doc.clip_layers(&sorted), None);
    let shift = Transform::translate(-(x as f32), -(y as f32));
    for id in inner.roots().to_vec() {
        if let Some(l) = inner.layer_mut(id) {
            l.transform = l.transform.then(shift);
        }
    }
    smart_object(name, inner).map(|o| (o, (x, y)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_core::{LayerKind, Transform};

    /// A picture with detail at the finest scale: one-pixel checks.
    fn checks(w: u32, h: u32) -> TiledImage {
        let mut img = TiledImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let v = if (x + y) % 2 == 0 { 255 } else { 0 };
                img.set_pixel(x, y, [v, v, v, 255]);
            }
        }
        img
    }

    fn difference(a: &[[f32; 4]], b: &[[f32; 4]]) -> f32 {
        a.iter()
            .zip(b)
            .map(|(p, q)| (0..4).map(|c| (p[c] - q[c]).abs()).sum::<f32>())
            .sum::<f32>()
            / a.len() as f32
    }

    #[test]
    fn a_smart_object_scaled_down_and_up_again_keeps_its_detail() {
        let mut doc = Document::new(64, 64, 72.0);
        let pic = checks(64, 64);
        let obj = SmartObject::from_picture("checks", pic.clone()).unwrap();
        let smart = doc.add_smart_layer(None, "smart", obj).unwrap();
        let original = composite_document(&doc);

        // Scaled to a quarter, then back to full size: only the transform changed.
        let quarter = Transform::scale_about(0.25, 0.25, (0.0, 0.0));
        doc.layer_mut(smart).unwrap().transform = quarter;
        let small = composite_document(&doc);
        assert!(difference(&small, &original) > 0.1);
        doc.layer_mut(smart).unwrap().transform = Transform::IDENTITY;
        let back = composite_document(&doc);
        assert_eq!(difference(&back, &original), 0.0);

        // A plain pixel layer treated the same way loses the checks for good.
        let mut flat = Document::new(64, 64, 72.0);
        let p = flat.add_layer(None, "p", LayerKind::Pixel).unwrap();
        *flat.pixels_mut(p).unwrap() = crate::bake_transform(&pic, quarter, 64, 64);
        let up = Transform::scale_about(4.0, 4.0, (0.0, 0.0));
        let restored = crate::bake_transform(flat.pixels(p).unwrap(), up, 64, 64);
        *flat.pixels_mut(p).unwrap() = restored;
        let lossy = composite_document(&flat);
        assert!(difference(&lossy, &original) > 0.5);
    }

    #[test]
    fn a_smart_object_of_layers_looks_like_the_layers() {
        let mut doc = Document::new(40, 30, 72.0);
        let a = doc.add_layer(None, "a", LayerKind::Pixel).unwrap();
        doc.pixels_mut(a)
            .unwrap()
            .fill_rect(2, 2, 20, 10, [200, 30, 30, 255]);
        let b = doc.add_layer(None, "b", LayerKind::Pixel).unwrap();
        doc.pixels_mut(b)
            .unwrap()
            .fill_rect(10, 5, 20, 20, [30, 30, 200, 128]);
        doc.layer_mut(b).unwrap().blend = nvp_core::BlendMode::Multiply;
        let before = composite_document(&doc);
        // Given top first: the order of the document wins.
        let obj = smart_from_layers(&doc, &[b, a], "two").unwrap();
        assert_eq!(obj.native_size(), (40, 30));
        let mut other = Document::new(40, 30, 72.0);
        other.add_smart_layer(None, "s", obj).unwrap();
        let after = composite_document(&other);
        assert!(difference(&before, &after) < 1e-2);
    }

    #[test]
    fn nested_smart_objects_render() {
        let mut inner = Document::new(20, 20, 72.0);
        let p = inner.add_layer(None, "p", LayerKind::Pixel).unwrap();
        inner
            .pixels_mut(p)
            .unwrap()
            .fill_rect(0, 0, 10, 10, [255, 0, 0, 255]);
        let level1 = smart_object("1", inner).unwrap();
        let mut mid = Document::new(20, 20, 72.0);
        let s = mid.add_smart_layer(None, "s", level1).unwrap();
        mid.layer_mut(s).unwrap().transform = Transform::translate(10.0, 10.0);
        let level2 = smart_object("2", mid).unwrap();
        assert_eq!(level2.depth(), 2);
        assert_eq!(level2.picture().pixel(12, 12), [255, 0, 0, 255]);
        assert_eq!(level2.picture().pixel(2, 2)[3], 0);
    }
}
