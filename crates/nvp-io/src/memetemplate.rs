//! Meme templates: an ordinary `.nvp` document with a `meme.json` entry inside the archive
//! (format in docs/MEMES.md). Programs and older versions that do not know the entry open the
//! file as a plain document.

use crate::{IoError, nvp};
use nvp_core::meme::{BoxRole, MEME_FORMAT, MEME_VERSION, MemeBox, MemeManifest, MemeSlot};
use nvp_core::{Document, LayerId};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Name of the manifest entry inside the archive.
pub const ENTRY: &str = "meme.json";
/// Largest manifest read.
pub const MAX_MANIFEST_BYTES: u64 = 64 * 1024;
/// Largest template file read.
pub const MAX_TEMPLATE_BYTES: u64 = 64 << 20;
/// Most templates listed from one folder.
pub const MAX_TEMPLATES: usize = 200;
/// File name extension of template files.
pub const EXTENSION: &str = "nvp";

fn corrupt(why: impl Into<String>) -> IoError {
    IoError::Corrupt(why.into())
}

#[derive(Serialize, Deserialize)]
struct BoxRec {
    id: String,
    layer: u32,
    #[serde(default)]
    role: String,
    #[serde(default)]
    order: u32,
    #[serde(default)]
    placeholder: String,
}

#[derive(Serialize, Deserialize)]
struct SlotRec {
    id: String,
    layer: u32,
}

#[derive(Serialize, Deserialize)]
struct ManifestRec {
    format: String,
    version: u32,
    id: String,
    name: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    size: (u32, u32),
    #[serde(default)]
    style: String,
    #[serde(default)]
    boxes: Vec<BoxRec>,
    #[serde(default)]
    slots: Vec<SlotRec>,
}

/// Reads a manifest. Unknown fields are ignored (newer minor additions); a newer version or
/// another format is refused; everything is cleaned (`MemeManifest::sanitize`).
pub fn parse_manifest(bytes: &[u8]) -> Result<MemeManifest, IoError> {
    if bytes.len() as u64 > MAX_MANIFEST_BYTES {
        return Err(corrupt("the meme manifest is unreasonably large"));
    }
    let rec: ManifestRec = serde_json::from_slice(bytes)
        .map_err(|e| corrupt(format!("the meme manifest is damaged: {e}")))?;
    if rec.format != MEME_FORMAT {
        return Err(corrupt("this is not a meme template manifest"));
    }
    if rec.version > MEME_VERSION {
        return Err(IoError::TooNew {
            file: rec.version,
            supported: MEME_VERSION,
        });
    }
    if rec.boxes.len() > 4 * nvp_core::meme::MAX_MEME_BOXES
        || rec.slots.len() > 4 * nvp_core::meme::MAX_MEME_SLOTS
        || rec.tags.len() > 4 * nvp_core::meme::MAX_MEME_TAGS
    {
        return Err(corrupt("the meme manifest lists far too many entries"));
    }
    let mut m = MemeManifest {
        id: rec.id,
        name: rec.name,
        tags: rec.tags,
        size: rec.size,
        style: rec.style,
        boxes: rec
            .boxes
            .into_iter()
            .map(|b| MemeBox {
                id: b.id,
                layer: LayerId(b.layer),
                role: BoxRole::from_id(&b.role).unwrap_or_default(),
                order: b.order,
                placeholder: b.placeholder,
            })
            .collect(),
        slots: rec
            .slots
            .into_iter()
            .map(|s| MemeSlot {
                id: s.id,
                layer: LayerId(s.layer),
            })
            .collect(),
    };
    if !m.sanitize() {
        return Err(corrupt(
            "the meme template has no caption box and no picture slot",
        ));
    }
    Ok(m)
}

/// The manifest as JSON (pretty, so a person can read it in the archive).
pub fn manifest_json(m: &MemeManifest) -> String {
    let rec = ManifestRec {
        format: MEME_FORMAT.into(),
        version: MEME_VERSION,
        id: m.id.clone(),
        name: m.name.clone(),
        tags: m.tags.clone(),
        size: m.size,
        style: m.style.clone(),
        boxes: m
            .boxes
            .iter()
            .map(|b| BoxRec {
                id: b.id.clone(),
                layer: b.layer.0,
                role: b.role.id().into(),
                order: b.order,
                placeholder: b.placeholder.clone(),
            })
            .collect(),
        slots: m
            .slots
            .iter()
            .map(|s| SlotRec {
                id: s.id.clone(),
                layer: s.layer.0,
            })
            .collect(),
    };
    serde_json::to_string_pretty(&rec).unwrap_or_default()
}

/// Drops boxes whose layer is not a text layer with a fixed frame and slots whose layer is not
/// a picture frame, with a note for each. Returns false when nothing is left.
pub fn check_against(doc: &Document, m: &mut MemeManifest, notes: &mut Vec<String>) -> bool {
    m.boxes.retain(|b| {
        let ok = doc.text(b.layer).is_some() && doc.frame(b.layer).is_some_and(|f| !f.auto_size);
        if !ok {
            notes.push(format!(
                "Caption box '{}' does not point at a text frame and was left out",
                b.id
            ));
        }
        ok
    });
    m.slots.retain(|s| {
        let ok = doc.imageframe(s.layer).is_some();
        if !ok {
            notes.push(format!(
                "Picture slot '{}' does not point at a picture frame and was left out",
                s.id
            ));
        }
        ok
    });
    !(m.boxes.is_empty() && m.slots.is_empty())
}

/// A template read from a file.
pub struct Template {
    pub doc: Document,
    pub manifest: MemeManifest,
    /// What was left out of the manifest and why.
    pub notes: Vec<String>,
}

/// Reads a template held in memory.
pub fn load_template_bytes(bytes: &[u8]) -> Result<Template, IoError> {
    if bytes.len() as u64 > MAX_TEMPLATE_BYTES {
        return Err(corrupt("the meme template file is too large"));
    }
    let raw = nvp::read_extra(std::io::Cursor::new(bytes), ENTRY, MAX_MANIFEST_BYTES)
        .ok_or_else(|| corrupt("the file is not a meme template (it has no meme.json)"))?;
    let mut manifest = parse_manifest(&raw)?;
    let mut doc = nvp::load_bytes(bytes)?;
    let mut notes = Vec::new();
    if !check_against(&doc, &mut manifest, &mut notes) {
        return Err(corrupt(
            "none of the template's caption boxes or picture slots is in the document",
        ));
    }
    doc.set_meme(Some(manifest.clone()));
    Ok(Template {
        doc,
        manifest,
        notes,
    })
}

/// Reads a template file (at most `MAX_TEMPLATE_BYTES`; links are not followed).
pub fn load_template(path: &Path) -> Result<Template, IoError> {
    let meta = std::fs::symlink_metadata(path)?;
    if !meta.is_file() {
        return Err(corrupt("a meme template must be a plain file"));
    }
    if meta.len() > MAX_TEMPLATE_BYTES {
        return Err(corrupt("the meme template file is too large"));
    }
    load_template_bytes(&std::fs::read(path)?)
}

/// The bytes of a template file: `doc` with `m` as its manifest. (Any document whose
/// `Document::meme` is set is saved with its manifest by `nvp::save`.)
pub fn template_bytes(doc: &Document, m: &MemeManifest) -> Result<Vec<u8>, IoError> {
    let mut d = doc.clone();
    d.set_meme(Some(m.clone()));
    nvp::to_bytes_with(&d, &[])
}

/// Writes a template file atomically.
pub fn save_template(path: &Path, doc: &Document, m: &MemeManifest) -> Result<(), IoError> {
    let mut d = doc.clone();
    d.set_meme(Some(m.clone()));
    nvp::save(path, &d)
}

/// The manifests of the template files in `dir` (sorted by name, at most `MAX_TEMPLATES`, only
/// plain `.nvp` files with a readable manifest; the documents are not read).
pub fn list_templates(dir: &Path) -> Vec<(PathBuf, MemeManifest)> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = read
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some(EXTENSION))
        .collect();
    paths.sort();
    let mut out = Vec::new();
    for p in paths {
        if out.len() >= MAX_TEMPLATES {
            break;
        }
        let Ok(meta) = std::fs::symlink_metadata(&p) else {
            continue;
        };
        if !meta.is_file() || meta.len() > MAX_TEMPLATE_BYTES {
            continue;
        }
        let Ok(f) = std::fs::File::open(&p) else {
            continue;
        };
        let Some(raw) = nvp::read_extra(f, ENTRY, MAX_MANIFEST_BYTES) else {
            continue;
        };
        if let Ok(m) = parse_manifest(&raw) {
            out.push((p, m));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_core::{AddTextLayer, Command, FrameData, ImageFrameData, TextData};

    /// A document with a picture frame and two caption frames, and its manifest.
    pub(crate) fn sample() -> (Document, MemeManifest) {
        let mut doc = Document::new(600, 600, 72.0);
        let mut pic = nvp_core::AddImageFrame::new(
            "Picture",
            None,
            ImageFrameData::empty(600.0, 600.0),
            nvp_core::TiledImage::new(1, 1),
            nvp_core::Transform::IDENTITY,
        );
        pic.apply(&mut doc).unwrap();
        let p = pic.id().unwrap();
        let mut ids = Vec::new();
        for name in ["Top text", "Bottom text"] {
            let mut frame = FrameData::fixed(560.0, 120.0);
            frame.fit = Some(nvp_core::CaptionStyle::ALL[0].fit());
            let mut c = AddTextLayer::new(
                name,
                None,
                TextData {
                    text: String::new(),
                    ..Default::default()
                },
                nvp_core::TiledImage::new(1, 1),
            )
            .frame(frame);
            c.apply(&mut doc).unwrap();
            ids.push(c.id().unwrap());
        }
        let m = MemeManifest {
            id: "top-and-bottom".into(),
            name: "Top and bottom".into(),
            tags: vec!["classic".into()],
            size: (600, 600),
            style: "classic".into(),
            boxes: vec![
                MemeBox {
                    id: "top".into(),
                    layer: ids[0],
                    role: BoxRole::Caption,
                    order: 0,
                    placeholder: "TOP TEXT".into(),
                },
                MemeBox {
                    id: "bottom".into(),
                    layer: ids[1],
                    role: BoxRole::Caption,
                    order: 1,
                    placeholder: "BOTTOM TEXT".into(),
                },
            ],
            slots: vec![MemeSlot {
                id: "picture".into(),
                layer: p,
            }],
        };
        (doc, m)
    }

    #[test]
    fn a_template_survives_a_round_trip_and_older_readers_see_a_document() {
        let (doc, m) = sample();
        let bytes = template_bytes(&doc, &m).unwrap();
        let t = load_template_bytes(&bytes).unwrap();
        assert_eq!(t.manifest, m);
        assert!(t.notes.is_empty());
        // The fit travels in the frame.
        let fit = t.doc.frame(m.boxes[0].layer).unwrap().fit.unwrap();
        assert_eq!(fit.outline_ratio, Some(0.08));
        // A plain reader opens it as a document (and keeps the manifest).
        let plain_read = nvp::load_bytes(&bytes).unwrap();
        assert_eq!(plain_read.meme(), Some(&m));
        // A plain document is not a template.
        let plain = nvp::to_bytes_with(&doc, &[]).unwrap();
        assert!(load_template_bytes(&plain).is_err());
    }

    #[test]
    fn hostile_manifests_are_refused_or_cleaned() {
        let ok = manifest_json(&sample().1);
        assert!(parse_manifest(ok.as_bytes()).is_ok());
        let cases: Vec<String> = vec![
            String::new(),
            "{".into(),
            "[]".into(),
            "null".into(),
            ok.replace(MEME_FORMAT, "other"),
            ok.replace("\"version\": 1", "\"version\": 99"),
            ok.replace("\"version\": 1", "\"version\": -1"),
            ok.replace("\"layer\": ", "\"layer\": -"),
            "{\"format\":\"norsevecpixel-meme\",\"version\":1,\"id\":\"x\",\"name\":\"y\"}".into(),
            format!(
                "{{\"format\":\"norsevecpixel-meme\",\"version\":1,\"id\":\"x\",\"name\":\"y\",\"boxes\":[{}]}}",
                vec!["{\"id\":\"a\",\"layer\":1}"; 1000].join(",")
            ),
            "x".repeat(MAX_MANIFEST_BYTES as usize + 1),
            "[".repeat(10_000),
        ];
        for c in &cases {
            assert!(
                parse_manifest(c.as_bytes()).is_err(),
                "accepted: {}",
                &c[..c.len().min(80)]
            );
        }
        // Odd but usable values are cleaned.
        let odd = ok
            .replace("\"top\"", "\"../../etc\u{202e}\"")
            .replace("TOP TEXT", "a\\u0000b");
        let m = parse_manifest(odd.as_bytes()).unwrap();
        assert_eq!(m.boxes[0].id, "etc");
        assert_eq!(m.boxes[0].placeholder, "ab");
    }

    #[test]
    fn boxes_pointing_at_the_wrong_layers_are_left_out() {
        let (doc, mut m) = sample();
        m.boxes[1].layer = m.slots[0].layer; // a picture frame is no caption box
        m.slots.push(MemeSlot {
            id: "ghost".into(),
            layer: LayerId(999),
        });
        let mut notes = Vec::new();
        let mut checked = m.clone();
        assert!(check_against(&doc, &mut checked, &mut notes));
        assert_eq!(checked.boxes.len(), 1);
        assert_eq!(checked.slots.len(), 1);
        assert_eq!(notes.len(), 2);
    }

    #[test]
    fn damaged_template_files_never_panic() {
        let (doc, m) = sample();
        let bytes = template_bytes(&doc, &m).unwrap();
        let mut seed = 0x1234_5678_u64;
        for i in 0..200 {
            let mut b = bytes.clone();
            for _ in 0..4 {
                seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                let at = (seed >> 33) as usize % b.len();
                b[at] ^= 1 << (seed % 8);
            }
            let _ = load_template_bytes(&b);
            let _ = load_template_bytes(&bytes[..bytes.len() * i / 200]);
        }
    }

    #[test]
    fn a_folder_lists_only_template_files() {
        let dir = std::env::temp_dir().join(format!("nvp-meme-list-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (doc, m) = sample();
        save_template(&dir.join("b.nvp"), &doc, &m).unwrap();
        nvp::save(&dir.join("plain.nvp"), &doc).unwrap();
        std::fs::write(dir.join("junk.nvp"), b"not a zip").unwrap();
        std::fs::write(dir.join("note.txt"), b"x").unwrap();
        let list = list_templates(&dir);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].1.id, "top-and-bottom");
        let t = load_template(&list[0].0).unwrap();
        assert_eq!(t.manifest.boxes.len(), 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
