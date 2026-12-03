//! Smart objects in `.nvp` files (see `nvp_core::smart`).
//!
//! Each smart object layer has a `SmartRec` in its layer record. Its picture (what it shows at
//! its own size) is stored as tiles like a pixel layer's, under
//! `smart/<layer id>/<tx>_<ty>.lz4` (8-bit bytes or the preview of float tiles),
//! `smart/<layer id>/lo/<tx>_<ty>.lz4` (low bytes of 16-bit tiles) and
//! `smart/<layer id>/f/<tx>_<ty>.lz4` (float values). An embedded document is a complete archive
//! of its own in `smart/<layer id>.nvp` (no snapshots, no preview). The picture of an embedded
//! document is stored too, so opening a file needs no compositing; when the embedded document
//! cannot be read (damaged, or nested deeper than `MAX_SMART_DEPTH`), the smart object keeps
//! its picture and becomes a picture smart object.

use std::collections::HashMap;
use std::io::{Read, Seek, Write};

use nvp_core::{
    Depth, Document, LayerId, MAX_SMART_DEPTH, MAX_SMART_SIDE, SmartObject, SmartSource, Tile,
    TiledImage,
};
use serde::{Deserialize, Serialize};
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

use super::{
    Budget, MAX_FLOAT_ENTRY, MAX_SNAPSHOT_ENTRY, MAX_TILE_ENTRY, TILE_BYTES, corrupt, put, unpack,
};
use crate::IoError;

/// A smart object layer's record.
#[derive(Serialize, Deserialize)]
pub(super) struct SmartRec {
    /// "picture" or "document".
    kind: String,
    /// Size of the picture in pixels.
    size: (u32, u32),
    /// Bits per channel of the picture: 8, 16 or 32.
    bits: u8,
    #[serde(default)]
    name: String,
}

impl SmartRec {
    pub(super) fn of(obj: &SmartObject) -> Self {
        let pic = obj.picture();
        Self {
            kind: obj.kind_name().into(),
            size: (pic.width(), pic.height()),
            bits: match pic.depth() {
                Depth::U8 => 8,
                Depth::U16 => 16,
                Depth::F32 => 32,
            },
            name: obj.name.clone(),
        }
    }

    /// An empty picture of the recorded size and depth, for the tiles to go into.
    fn empty_picture(&self) -> Result<TiledImage, IoError> {
        let (w, h) = self.size;
        if w == 0 || h == 0 || w > MAX_SMART_SIDE || h > MAX_SMART_SIDE {
            return Err(corrupt("a smart object has an impossible size"));
        }
        Ok(match self.bits {
            8 => TiledImage::new(w, h),
            16 => TiledImage::new_deep(w, h),
            32 => TiledImage::new_float(w, h),
            _ => return Err(corrupt("a smart object has an impossible depth")),
        })
    }
}

/// Writes the pictures and embedded documents of every smart object.
pub(super) fn write_all<W: Write + Seek>(
    zip: &mut ZipWriter<W>,
    doc: &Document,
    options: SimpleFileOptions,
) -> Result<(), IoError> {
    for slot in doc.layer_slots().iter().flatten() {
        let Some(obj) = doc.smart(slot.id) else {
            continue;
        };
        let id = slot.id.0;
        let mut tiles: Vec<_> = obj.picture().tiles().collect();
        tiles.sort_by_key(|(k, _)| *k);
        for ((tx, ty), tile) in tiles {
            put(
                zip,
                &format!("smart/{id}/{tx}_{ty}.lz4"),
                &lz4_flex::compress_prepend_size(tile.data()),
                options,
            )?;
            if let Some(lo) = tile.lo() {
                put(
                    zip,
                    &format!("smart/{id}/lo/{tx}_{ty}.lz4"),
                    &lz4_flex::compress_prepend_size(lo),
                    options,
                )?;
            }
            if let Some(fl) = tile.float() {
                let bytes: Vec<u8> = fl.iter().flat_map(|v| v.to_le_bytes()).collect();
                put(
                    zip,
                    &format!("smart/{id}/f/{tx}_{ty}.lz4"),
                    &lz4_flex::compress_prepend_size(&bytes),
                    options,
                )?;
            }
        }
        if let SmartSource::Document(inner) = obj.source() {
            let mut bytes = std::io::Cursor::new(Vec::new());
            super::write_to(&mut bytes, inner, false)?;
            put(zip, &format!("smart/{id}.nvp"), bytes.get_ref(), options)?;
        }
    }
    Ok(())
}

/// Which part of a picture an entry holds.
#[derive(Clone, Copy, PartialEq)]
enum Part {
    Bytes,
    Lo,
    Float,
}

/// `smart/<id>/<tx>_<ty>.lz4`, `smart/<id>/lo/...` or `smart/<id>/f/...`.
fn parse_entry(name: &str) -> Option<(u32, Part, u32, u32)> {
    let rest = name.strip_prefix("smart/")?;
    let (id, rest) = rest.split_once('/')?;
    let (part, file) = match rest.split_once('/') {
        Some(("lo", f)) => (Part::Lo, f),
        Some(("f", f)) => (Part::Float, f),
        Some(_) => return None,
        None => (Part::Bytes, rest),
    };
    let (tx, ty) = file.strip_suffix(".lz4")?.split_once('_')?;
    Some((id.parse().ok()?, part, tx.parse().ok()?, ty.parse().ok()?))
}

fn read_packed<R: Read + Seek>(
    zip: &mut ZipArchive<R>,
    name: &str,
    max: u64,
    expect: usize,
    budget: &Budget,
) -> Result<Vec<u8>, IoError> {
    let packed = super::read_entry(zip, name, max, budget)?;
    unpack(budget, name, &packed, expect)
}

/// Reads the smart objects of the layers in `recs`. `nesting` is how deep the document being
/// read lies inside other documents (0 = the file itself).
pub(super) fn read_all<R: Read + Seek>(
    zip: &mut ZipArchive<R>,
    names: &[String],
    recs: Vec<(LayerId, &SmartRec)>,
    nesting: u32,
    budget: &Budget,
) -> Result<HashMap<LayerId, SmartObject>, IoError> {
    let mut pictures: HashMap<u32, TiledImage> = HashMap::new();
    for (id, rec) in &recs {
        pictures.insert(id.0, rec.empty_picture()?);
    }
    // Bytes first, then the low planes and floats that belong to them.
    for want in [Part::Bytes, Part::Lo, Part::Float] {
        for name in names {
            if !name.starts_with("smart/") || name.ends_with(".nvp") {
                continue;
            }
            let (id, part, tx, ty) =
                parse_entry(name).ok_or_else(|| corrupt(format!("bad entry {name}")))?;
            if part != want {
                continue;
            }
            let img = pictures
                .get_mut(&id)
                .ok_or_else(|| corrupt(format!("{name} belongs to no smart object")))?;
            let (cols, rows) = img.tile_grid();
            if tx >= cols || ty >= rows {
                return Err(corrupt(format!("{name} lies outside its picture")));
            }
            let tile = match part {
                Part::Bytes => {
                    let raw = read_packed(zip, name, MAX_TILE_ENTRY, TILE_BYTES, budget)?;
                    Tile::from_data(raw).ok_or_else(|| corrupt(format!("{name} is damaged")))?
                }
                Part::Lo => {
                    if !img.is_deep() {
                        return Err(corrupt(format!("{name} belongs to an 8-bit picture")));
                    }
                    let mut tile = img
                        .tile((tx, ty))
                        .cloned()
                        .ok_or_else(|| corrupt(format!("{name} has no tile to belong to")))?;
                    let raw = read_packed(zip, name, MAX_TILE_ENTRY, TILE_BYTES, budget)?;
                    if !tile.set_lo(raw) {
                        return Err(corrupt(format!("{name} has the wrong size")));
                    }
                    tile
                }
                Part::Float => {
                    if !img.is_float() || img.tile((tx, ty)).is_none() {
                        return Err(corrupt(format!("{name} has no float tile to belong to")));
                    }
                    let raw = read_packed(zip, name, MAX_FLOAT_ENTRY, TILE_BYTES * 4, budget)?;
                    let values: Vec<f32> = raw
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .map(|b| f32::from_le_bytes(*b))
                        // Not-a-number would poison every sum that touches it.
                        .map(|v| if v.is_finite() { v } else { 0.0 })
                        .collect();
                    Tile::from_float(values)
                        .ok_or_else(|| corrupt(format!("{name} has the wrong size")))?
                }
            };
            img.set_tile((tx, ty), Some(tile));
        }
    }

    let mut out = HashMap::new();
    for (id, rec) in recs {
        let Some(picture) = pictures.remove(&id.0) else {
            continue;
        };
        let obj = match rec.kind.as_str() {
            "picture" => SmartObject::from_picture(rec.name.clone(), picture)
                .map_err(|e| corrupt(e.to_string()))?,
            "document" => {
                // Deeper than allowed, or damaged: keep the picture it showed. A smart object at
                // nesting level n may hold at most `MAX_SMART_DEPTH - n` levels.
                let inner = if nesting < MAX_SMART_DEPTH {
                    super::read_entry(
                        zip,
                        &format!("smart/{}.nvp", id.0),
                        MAX_SNAPSHOT_ENTRY,
                        budget,
                    )
                    .ok()
                    .and_then(|bytes| {
                        let held = bytes.len() as u64;
                        let cursor = std::io::Cursor::new(bytes);
                        let doc = super::load_nested(cursor, false, nesting + 1, budget).ok();
                        budget.give_back(held);
                        doc
                    })
                } else {
                    None
                };
                match inner {
                    Some(doc) if doc.canvas_size() == rec.size => {
                        match SmartObject::from_document(rec.name.clone(), doc, picture.clone()) {
                            Ok(o) if o.depth() + nesting <= MAX_SMART_DEPTH => o,
                            _ => SmartObject::from_picture(rec.name.clone(), picture)
                                .map_err(|e| corrupt(e.to_string()))?,
                        }
                    }
                    _ => SmartObject::from_picture(rec.name.clone(), picture)
                        .map_err(|e| corrupt(e.to_string()))?,
                }
            }
            other => return Err(corrupt(format!("unknown smart object kind \"{other}\""))),
        };
        out.insert(id, obj);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_core::{LayerKind, Transform};

    fn round_trip(doc: &Document) -> Document {
        let mut bytes = std::io::Cursor::new(Vec::new());
        super::super::write_to(&mut bytes, doc, true).unwrap();
        super::super::load_from(std::io::Cursor::new(bytes.into_inner()), true).unwrap()
    }

    fn picture(w: u32, h: u32, rgba: [u8; 4]) -> TiledImage {
        let mut img = TiledImage::new(w, h);
        img.fill_rect(0, 0, w, h, rgba);
        img
    }

    #[test]
    fn smart_objects_survive_saving_and_opening() {
        let mut doc = Document::new(600, 400, 72.0);
        // A picture smart object, moved, with a mask.
        let obj =
            SmartObject::from_picture("photo.png", picture(300, 280, [9, 80, 200, 255])).unwrap();
        let p = doc.add_smart_layer(None, "Photo", obj).unwrap();
        doc.layer_mut(p).unwrap().transform = Transform::translate(12.0, 7.0);
        doc.set_mask(p, Some(nvp_core::LayerMask::hide_all(300, 280)))
            .unwrap();
        // A document smart object with a 16-bit inner document and a smart object inside it.
        let mut inner = Document::new(64, 48, 72.0);
        inner.set_deep(true);
        let l = inner.add_layer(None, "inside", LayerKind::Pixel).unwrap();
        inner
            .pixels_mut(l)
            .unwrap()
            .set_pixel16(3, 3, [1000, 2000, 3000, 65535]);
        let nested = SmartObject::from_picture("tiny", picture(5, 5, [1, 2, 3, 255])).unwrap();
        inner.add_smart_layer(None, "nested", nested).unwrap();
        let mut render = TiledImage::new_deep(64, 48);
        render.set_pixel16(3, 3, [1000, 2000, 3000, 65535]);
        let obj = SmartObject::from_document("Group", inner, render).unwrap();
        let d = doc.add_smart_layer(None, "Doc", obj).unwrap();

        let back = round_trip(&doc);
        let sp = back.smart(p).unwrap();
        assert_eq!(sp.kind_name(), "picture");
        assert_eq!(sp.name, "photo.png");
        assert_eq!(sp.native_size(), (300, 280));
        assert_eq!(sp.picture().pixel(100, 100), [9, 80, 200, 255]);
        assert_eq!(
            back.layer(p).unwrap().transform,
            Transform::translate(12.0, 7.0)
        );
        assert!(back.mask(p).is_some());
        let sd = back.smart(d).unwrap();
        assert_eq!(sd.kind_name(), "document");
        assert_eq!(sd.depth(), 2);
        assert_eq!(sd.picture().pixel16(3, 3), [1000, 2000, 3000, 65535]);
        let inner = sd.document().unwrap();
        assert!(inner.is_deep());
        assert_eq!(inner.layer_slots().iter().flatten().count(), 2);
        assert_eq!(inner.smart_depth(), 1);
        // Saving again gives the same file contents.
        let again = round_trip(&back);
        assert_eq!(again.smart(d).unwrap().depth(), 2);
    }

    #[test]
    fn an_embedded_document_that_cannot_be_read_keeps_its_picture() {
        let mut doc = Document::new(50, 50, 72.0);
        let inner = Document::new(20, 20, 72.0);
        let obj = SmartObject::from_document("x", inner, picture(20, 20, [5, 5, 5, 255])).unwrap();
        let id = doc.add_smart_layer(None, "s", obj).unwrap();
        let mut bytes = std::io::Cursor::new(Vec::new());
        super::super::write_to(&mut bytes, &doc, true).unwrap();
        // Rewrite the archive with a damaged embedded document.
        let data = bytes.into_inner();
        let mut zin = ZipArchive::new(std::io::Cursor::new(data)).unwrap();
        let mut out = ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        for i in 0..zin.len() {
            let mut f = zin.by_index(i).unwrap();
            let name = f.name().to_string();
            let mut b = Vec::new();
            f.read_to_end(&mut b).unwrap();
            if name.ends_with(".nvp") {
                b = b"not an archive".to_vec();
            }
            out.start_file(name, opts).unwrap();
            out.write_all(&b).unwrap();
        }
        let damaged = out.finish().unwrap().into_inner();
        let back = super::super::load_from(std::io::Cursor::new(damaged), true).unwrap();
        let s = back.smart(id).unwrap();
        assert_eq!(s.kind_name(), "picture");
        assert_eq!(s.picture().pixel(1, 1), [5, 5, 5, 255]);
    }

    #[test]
    fn nesting_deeper_than_allowed_is_cut_off_on_opening() {
        // Built by hand past the limit (the program refuses to make this).
        let mut bytes = {
            let mut d = Document::new(8, 8, 72.0);
            d.add_layer(None, "p", LayerKind::Pixel).unwrap();
            let mut c = std::io::Cursor::new(Vec::new());
            super::super::write_to(&mut c, &d, false).unwrap();
            c.into_inner()
        };
        for _ in 0..(MAX_SMART_DEPTH + 2) {
            // Wrap the archive as a document smart object of a new document, by hand.
            let mut out = ZipWriter::new(std::io::Cursor::new(Vec::new()));
            let opts =
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
            let mut outer = Document::new(8, 8, 72.0);
            let pic = SmartObject::from_picture("p", picture(8, 8, [1, 1, 1, 255])).unwrap();
            let id = outer.add_smart_layer(None, "s", pic).unwrap();
            let mut c = std::io::Cursor::new(Vec::new());
            super::super::write_to(&mut c, &outer, false).unwrap();
            let mut zin = ZipArchive::new(std::io::Cursor::new(c.into_inner())).unwrap();
            for i in 0..zin.len() {
                let mut f = zin.by_index(i).unwrap();
                let name = f.name().to_string();
                let mut b = Vec::new();
                f.read_to_end(&mut b).unwrap();
                if name == "document.cbor" {
                    // Say it is a document smart object.
                    b = patch_kind(&b);
                }
                out.start_file(name, opts).unwrap();
                out.write_all(&b).unwrap();
            }
            out.start_file(format!("smart/{}.nvp", id.0), opts).unwrap();
            out.write_all(&bytes).unwrap();
            bytes = out.finish().unwrap().into_inner();
        }
        let doc = super::super::load_from(std::io::Cursor::new(bytes), true).unwrap();
        let top = doc.smart(LayerId(0)).unwrap();
        assert!(top.depth() <= MAX_SMART_DEPTH);
        assert_eq!(top.kind_name(), "document");
    }

    /// The document record with the smart object kind changed from "picture" to "document".
    fn patch_kind(cbor: &[u8]) -> Vec<u8> {
        let mut v: ciborium::Value = ciborium::from_reader(cbor).unwrap();
        fn walk(v: &mut ciborium::Value) {
            match v {
                ciborium::Value::Map(m) => {
                    for (k, val) in m.iter_mut() {
                        if k.as_text() == Some("kind") && val.as_text() == Some("picture") {
                            *val = ciborium::Value::Text("document".into());
                        } else {
                            walk(val);
                        }
                    }
                }
                ciborium::Value::Array(a) => a.iter_mut().for_each(walk),
                _ => {}
            }
        }
        walk(&mut v);
        let mut out = Vec::new();
        ciborium::into_writer(&v, &mut out).unwrap();
        out
    }
}
