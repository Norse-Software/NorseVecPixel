//! Snapshots: named copies of the whole document that can be brought back later. They are kept
//! with the document (and saved in the `.nvp`). Pixel tiles are shared between a snapshot and the
//! live document until one of them changes, so a snapshot costs little memory; in the file every
//! snapshot is a complete copy.

use crate::document::{DocError, Document};
use crate::history::Command;

/// Most snapshots a document keeps.
pub const MAX_SNAPSHOTS: usize = 30;
const NAME_LIMIT: usize = 80;

/// A small picture of a snapshot: RGBA8 on a light grey page, at most `MAX_THUMB` per side.
#[derive(Clone, Debug, PartialEq)]
pub struct Thumb {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Longest side of a snapshot picture.
pub const MAX_THUMB: u32 = 256;

impl Document {
    /// The small picture saved with the file, if there is one.
    pub fn preview(&self) -> Option<&Thumb> {
        self.preview.as_ref()
    }

    /// Sets the picture that is saved with the file. It is not a change of the document.
    pub fn set_preview(&mut self, thumb: Thumb) {
        self.preview = Some(thumb);
    }
}

impl Thumb {
    /// `None` unless the size is sane and `rgba` has exactly `width * height * 4` bytes.
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Option<Self> {
        let fits = (1..=MAX_THUMB).contains(&width) && (1..=MAX_THUMB).contains(&height);
        (fits && rgba.len() == (width * height * 4) as usize).then_some(Self {
            width,
            height,
            rgba,
        })
    }
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub id: u32,
    pub name: String,
    /// When it was taken, seconds since 1970 (0 = unknown).
    pub taken: u64,
    /// The document as it was (without snapshots of its own).
    pub doc: std::sync::Arc<Document>,
    /// A small picture of it (made by the program after the snapshot is taken).
    pub thumb: Option<Thumb>,
}

fn clean_name(name: &str) -> String {
    let n: String = name
        .chars()
        .filter(|c| !c.is_control())
        .take(NAME_LIMIT)
        .collect();
    n.trim().to_string()
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl Document {
    pub fn snapshots(&self) -> &[Snapshot] {
        &self.snapshots
    }

    /// Takes a snapshot of the document as it is now. `None` when there are too many already.
    pub fn add_snapshot(&mut self, name: &str) -> Option<u32> {
        if self.snapshots.len() >= MAX_SNAPSHOTS {
            return None;
        }
        let mut copy = self.clone();
        copy.snapshots = Vec::new();
        let id = self
            .snapshots
            .iter()
            .map(|s| s.id)
            .max()
            .map_or(1, |m| m + 1);
        let name = clean_name(name);
        self.snapshots.push(Snapshot {
            id,
            name: if name.is_empty() {
                format!("Snapshot {id}")
            } else {
                name
            },
            taken: now(),
            thumb: None,
            doc: std::sync::Arc::new(copy),
        });
        // The snapshot list is saved with the document.
        self.revision += 1;
        Some(id)
    }

    /// Sets the picture of a snapshot. It is derived data, so the document is not changed.
    pub fn set_snapshot_thumb(&mut self, id: u32, thumb: Thumb) {
        if let Some(s) = self.snapshots.iter_mut().find(|s| s.id == id) {
            s.thumb = Some(thumb);
        }
    }

    pub fn remove_snapshot(&mut self, id: u32) -> bool {
        let before = self.snapshots.len();
        self.snapshots.retain(|s| s.id != id);
        let removed = self.snapshots.len() != before;
        if removed {
            self.revision += 1;
        }
        removed
    }

    pub fn rename_snapshot(&mut self, id: u32, name: &str) {
        let name = clean_name(name);
        if name.is_empty() {
            return;
        }
        if let Some(s) = self.snapshots.iter_mut().find(|s| s.id == id)
            && s.name != name
        {
            s.name = name;
            self.revision += 1;
        }
    }

    /// Sets the snapshots read from a file (nonsense is dropped, ids made unique).
    pub fn load_snapshots(&mut self, list: Vec<Snapshot>) {
        let mut out: Vec<Snapshot> = Vec::new();
        for mut s in list.into_iter().take(MAX_SNAPSHOTS) {
            if out.iter().any(|o| o.id == s.id) {
                continue;
            }
            s.name = clean_name(&s.name);
            if s.name.is_empty() {
                s.name = format!("Snapshot {}", s.id);
            }
            if !s.doc.snapshots.is_empty() {
                std::sync::Arc::make_mut(&mut s.doc).snapshots = Vec::new();
            }
            out.push(s);
        }
        self.snapshots = out;
    }
}

/// Brings a snapshot back: the document becomes what it was then (the list of snapshots stays).
/// One undo step: undoing it gives back exactly what the document was before.
pub struct RestoreSnapshot {
    id: u32,
    old: Option<Box<Document>>,
}

impl RestoreSnapshot {
    pub fn new(id: u32) -> Self {
        Self { id, old: None }
    }
}

impl Command for RestoreSnapshot {
    fn label(&self) -> &str {
        "Restore snapshot"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let snap = doc
            .snapshots
            .iter()
            .find(|s| s.id == self.id)
            .ok_or_else(|| DocError::Invalid("no such snapshot".into()))?;
        let mut new = (*snap.doc).clone();
        new.snapshots = doc.snapshots.clone();
        // Caches are keyed by the revision, so it must keep growing.
        new.revision = doc.revision + 1;
        self.old = Some(Box::new(std::mem::replace(doc, new)));
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let mut old = self
            .old
            .take()
            .ok_or_else(|| DocError::Invalid("not applied".into()))?;
        old.snapshots = std::mem::take(&mut doc.snapshots);
        old.revision = doc.revision + 1;
        *doc = *old;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LayerKind;
    use crate::history::History;

    #[test]
    fn a_snapshot_brings_back_the_document_and_undo_goes_back_again() {
        let mut doc = Document::new(100, 100, 72.0);
        let a = doc.add_layer(None, "A", LayerKind::Pixel).unwrap();
        doc.pixels_mut(a)
            .unwrap()
            .fill_rect(0, 0, 10, 10, [255, 0, 0, 255]);
        let id = doc.add_snapshot("Before").unwrap();
        assert_eq!(doc.snapshots()[0].name, "Before");
        // Change the live document: new layer, other pixels.
        let b = doc.add_layer(None, "B", LayerKind::Pixel).unwrap();
        doc.pixels_mut(a)
            .unwrap()
            .fill_rect(0, 0, 10, 10, [0, 0, 255, 255]);
        let r0 = doc.revision();
        let mut h = History::new();
        h.execute(Box::new(RestoreSnapshot::new(id)), &mut doc)
            .unwrap();
        assert!(doc.revision() > r0);
        assert!(doc.layer(b).is_none(), "the new layer is gone");
        assert_eq!(doc.pixels(a).unwrap().pixel(1, 1), [255, 0, 0, 255]);
        assert_eq!(doc.snapshots().len(), 1, "the list stays");
        assert!(doc.snapshots()[0].doc.snapshots().is_empty());
        let r1 = doc.revision();
        assert!(h.undo(&mut doc).unwrap());
        assert!(doc.revision() > r1);
        assert!(doc.layer(b).is_some());
        assert_eq!(doc.pixels(a).unwrap().pixel(1, 1), [0, 0, 255, 255]);
        assert!(h.redo(&mut doc).unwrap());
        assert!(doc.layer(b).is_none());
    }

    #[test]
    fn snapshots_share_pixels_and_are_limited_and_renamed() {
        let mut doc = Document::new(512, 512, 72.0);
        let a = doc.add_layer(None, "A", LayerKind::Pixel).unwrap();
        doc.pixels_mut(a)
            .unwrap()
            .fill_rect(0, 0, 512, 512, [9, 9, 9, 255]);
        let v = doc
            .pixels(a)
            .unwrap()
            .tiles()
            .find(|(k, _)| *k == (0, 0))
            .unwrap()
            .1
            .version();
        let id = doc.add_snapshot("  ").unwrap();
        assert_eq!(doc.snapshots()[0].name, "Snapshot 1");
        let snap_v = doc.snapshots()[0]
            .doc
            .pixels(a)
            .unwrap()
            .tiles()
            .find(|(k, _)| *k == (0, 0))
            .unwrap()
            .1
            .version();
        assert_eq!(v, snap_v, "same tile data, shared");
        // Painting the live document does not touch the snapshot.
        doc.pixels_mut(a)
            .unwrap()
            .fill_rect(0, 0, 4, 4, [1, 2, 3, 255]);
        assert_eq!(
            doc.snapshots()[0].doc.pixels(a).unwrap().pixel(1, 1),
            [9, 9, 9, 255]
        );
        doc.rename_snapshot(id, "Final look");
        assert_eq!(doc.snapshots()[0].name, "Final look");
        for _ in 1..MAX_SNAPSHOTS {
            assert!(doc.add_snapshot("x").is_some());
        }
        assert!(doc.add_snapshot("one too many").is_none());
        assert!(doc.remove_snapshot(id));
        assert!(!doc.remove_snapshot(id));
        assert!(doc.add_snapshot("fits again").is_some());
    }
}
