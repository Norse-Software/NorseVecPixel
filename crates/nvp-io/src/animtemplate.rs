//! Animation templates: an ordinary `.nvp` document with a `template.json` entry inside the
//! archive (format in docs/TEMPLATES.md). Programs and older versions that do not know the entry
//! open the file as a plain document.

use crate::{IoError, nvp};
use nvp_core::template::{
    Category, ParamDefault, ParamKind, ParamTarget, TEMPLATE_FORMAT, TEMPLATE_VERSION, TargetWhat,
    TemplateManifest, TemplateParam,
};
use nvp_core::{Document, LayerId};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// Name of the manifest entry inside the archive.
pub const ENTRY: &str = "template.json";
/// Largest manifest read.
pub const MAX_MANIFEST_BYTES: u64 = 64 * 1024;
/// Largest template file read.
pub const MAX_TEMPLATE_BYTES: u64 = 256 << 20;
/// Most templates listed from one folder.
pub const MAX_TEMPLATES: usize = 200;
/// File name extension of template files.
pub const EXTENSION: &str = "nvp";

fn corrupt(why: impl Into<String>) -> IoError {
    IoError::Corrupt(why.into())
}

#[derive(Serialize, Deserialize)]
struct TargetRec {
    layer: u32,
    what: String,
}

#[derive(Serialize, Deserialize)]
struct ParamRec {
    id: String,
    #[serde(default)]
    label: String,
    kind: String,
    #[serde(default)]
    targets: Vec<TargetRec>,
    #[serde(default)]
    default: Value,
    #[serde(default)]
    min: Option<f64>,
    #[serde(default)]
    max: Option<f64>,
}

#[derive(Serialize, Deserialize)]
struct ManifestRec {
    format: String,
    version: u32,
    id: String,
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    category: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    size: (u32, u32),
    #[serde(default)]
    poster: f64,
    #[serde(default)]
    params: Vec<ParamRec>,
}

fn parse_colour(s: &str) -> Option<[u8; 4]> {
    let h = s.trim().strip_prefix('#')?;
    if !h.is_ascii() {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(h.get(i..i + 2)?, 16).ok();
    match h.len() {
        6 => Some([byte(0)?, byte(2)?, byte(4)?, 255]),
        8 => Some([byte(0)?, byte(2)?, byte(4)?, byte(6)?]),
        _ => None,
    }
}

/// `#rrggbb` (or `#rrggbbaa` when not opaque).
pub fn colour_hex(c: [u8; 4]) -> String {
    if c[3] == 255 {
        format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
    } else {
        format!("#{:02x}{:02x}{:02x}{:02x}", c[0], c[1], c[2], c[3])
    }
}

/// Reads a colour written as `#rrggbb` or `#rrggbbaa`.
pub fn parse_hex(s: &str) -> Option<[u8; 4]> {
    parse_colour(s)
}

fn default_of(kind: ParamKind, v: &Value) -> ParamDefault {
    match (kind, v) {
        (ParamKind::Text, Value::String(s)) => ParamDefault::Text(s.clone()),
        (ParamKind::Colour, Value::String(s)) => {
            parse_colour(s).map_or(ParamDefault::None, ParamDefault::Colour)
        }
        (ParamKind::Number | ParamKind::Duration, Value::Number(n)) => {
            n.as_f64().map_or(ParamDefault::None, ParamDefault::Number)
        }
        (ParamKind::Toggle, Value::Bool(b)) => ParamDefault::Bool(*b),
        _ => ParamDefault::None,
    }
}

fn default_json(d: &ParamDefault) -> Value {
    match d {
        ParamDefault::None => Value::Null,
        ParamDefault::Text(s) => json!(s),
        ParamDefault::Colour(c) => json!(colour_hex(*c)),
        ParamDefault::Number(x) => json!(x),
        ParamDefault::Bool(b) => json!(b),
    }
}

/// Reads a manifest. Unknown fields are ignored (newer minor additions); a newer version or
/// another format is refused; everything is cleaned (`TemplateManifest::sanitize`); unknown
/// kinds and targets are left out.
pub fn parse_manifest(bytes: &[u8]) -> Result<TemplateManifest, IoError> {
    if bytes.len() as u64 > MAX_MANIFEST_BYTES {
        return Err(corrupt("the template manifest is unreasonably large"));
    }
    let rec: ManifestRec = serde_json::from_slice(bytes)
        .map_err(|e| corrupt(format!("the template manifest is damaged: {e}")))?;
    if rec.format != TEMPLATE_FORMAT {
        return Err(corrupt("this is not an animation template manifest"));
    }
    if rec.version > TEMPLATE_VERSION {
        return Err(IoError::TooNew {
            file: rec.version,
            supported: TEMPLATE_VERSION,
        });
    }
    if rec.params.len() > 4 * nvp_core::template::MAX_PARAMS {
        return Err(corrupt("the template manifest has far too many settings"));
    }
    let mut params = Vec::new();
    for p in rec.params {
        let Some(kind) = ParamKind::from_id(&p.kind) else {
            continue;
        };
        let targets = p
            .targets
            .iter()
            .take(4 * nvp_core::template::MAX_TARGETS)
            .filter_map(|t| {
                Some(ParamTarget {
                    layer: LayerId(t.layer),
                    what: TargetWhat::parse(&t.what)?,
                })
            })
            .collect();
        let mut param = TemplateParam::new(&p.id, &p.label, kind, targets);
        if let Some(m) = p.min {
            param.min = m;
        }
        if let Some(m) = p.max {
            param.max = m;
        }
        param.default = default_of(kind, &p.default);
        params.push(param);
    }
    let mut m = TemplateManifest {
        id: rec.id,
        name: rec.name,
        description: rec.description,
        category: Category::from_id(&rec.category).unwrap_or(Category::Other),
        tags: rec.tags.into_iter().take(64).collect(),
        size: rec.size,
        poster: rec.poster,
        params,
    };
    if !m.sanitize() {
        return Err(corrupt("the template has no usable id or name"));
    }
    Ok(m)
}

/// The manifest as JSON text (what `template.json` holds).
pub fn manifest_json(m: &TemplateManifest) -> String {
    let v = manifest_value(m);
    serde_json::to_string_pretty(&v).unwrap_or_default()
}

/// The manifest as a JSON value (the agent API answers with it).
pub fn manifest_value(m: &TemplateManifest) -> Value {
    let params: Vec<Value> = m
        .params
        .iter()
        .map(|p| {
            let mut v = json!({
                "id": p.id,
                "label": p.label,
                "kind": p.kind.id(),
                "targets": p.targets.iter().map(|t| json!({"layer": t.layer.0, "what": t.what.id()})).collect::<Vec<_>>(),
                "default": default_json(&p.default),
            });
            if matches!(p.kind, ParamKind::Number | ParamKind::Duration) {
                v["min"] = json!(p.min);
                v["max"] = json!(p.max);
            }
            v
        })
        .collect();
    json!({
        "format": TEMPLATE_FORMAT,
        "version": TEMPLATE_VERSION,
        "id": m.id,
        "name": m.name,
        "description": m.description,
        "category": m.category.id(),
        "tags": m.tags,
        "size": [m.size.0, m.size.1],
        "poster": m.poster,
        "params": params,
    })
}

/// A template read from a file.
pub struct Template {
    pub doc: Document,
    pub manifest: TemplateManifest,
    /// What was left out of the manifest and why.
    pub notes: Vec<String>,
}

/// Reads a template held in memory.
pub fn load_template_bytes(bytes: &[u8]) -> Result<Template, IoError> {
    if bytes.len() as u64 > MAX_TEMPLATE_BYTES {
        return Err(corrupt("the template file is too large"));
    }
    let raw = nvp::read_extra(std::io::Cursor::new(bytes), ENTRY, MAX_MANIFEST_BYTES).ok_or_else(
        || corrupt("the file is not an animation template (it has no template.json)"),
    )?;
    let mut manifest = parse_manifest(&raw)?;
    let mut doc = nvp::load_bytes(bytes)?;
    let mut notes = Vec::new();
    manifest.check_against(&doc, &mut notes);
    doc.set_template(Some(manifest.clone()));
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
        return Err(corrupt("a template must be a plain file"));
    }
    if meta.len() > MAX_TEMPLATE_BYTES {
        return Err(corrupt("the template file is too large"));
    }
    load_template_bytes(&std::fs::read(path)?)
}

/// The bytes of a template file: `doc` with `m` as its manifest.
pub fn template_bytes(doc: &Document, m: &TemplateManifest) -> Result<Vec<u8>, IoError> {
    let mut d = doc.clone();
    d.set_template(Some(m.clone()));
    nvp::to_bytes_with(&d, &[])
}

/// Writes a template file atomically.
pub fn save_template(path: &Path, doc: &Document, m: &TemplateManifest) -> Result<(), IoError> {
    let mut d = doc.clone();
    d.set_template(Some(m.clone()));
    nvp::save(path, &d)
}

/// The manifests of the template files in `dir` (sorted by name, at most `MAX_TEMPLATES`, only
/// plain `.nvp` files with a readable manifest; the documents are not read).
pub fn list_templates(dir: &Path) -> Vec<(PathBuf, TemplateManifest)> {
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
    use nvp_core::anim::Prop;

    fn sample() -> (Document, TemplateManifest) {
        let mut doc = Document::new(320, 180, 72.0);
        let bg = doc
            .add_layer(None, "Background", nvp_core::LayerKind::Pixel)
            .unwrap();
        let m = TemplateManifest {
            id: "sample".into(),
            name: "Sample".into(),
            description: "A test".into(),
            category: Category::Titles,
            tags: vec!["test".into()],
            size: (320, 180),
            poster: 1.5,
            params: vec![
                TemplateParam::new("length", "Length", ParamKind::Duration, vec![])
                    .with_range(1.0, 20.0)
                    .with_default(ParamDefault::Number(4.0)),
                TemplateParam::new(
                    "fade",
                    "Fade",
                    ParamKind::Number,
                    vec![ParamTarget {
                        layer: bg,
                        what: TargetWhat::Prop(Prop::Opacity),
                    }],
                )
                .with_default(ParamDefault::Number(0.5)),
                TemplateParam::new(
                    "show",
                    "Show background",
                    ParamKind::Toggle,
                    vec![ParamTarget {
                        layer: bg,
                        what: TargetWhat::Visible,
                    }],
                )
                .with_default(ParamDefault::Bool(true)),
            ],
        };
        (doc, m)
    }

    #[test]
    fn a_manifest_round_trips_through_json_and_the_file() {
        let (doc, m) = sample();
        let back = parse_manifest(manifest_json(&m).as_bytes()).unwrap();
        assert_eq!(back, m);
        let bytes = template_bytes(&doc, &m).unwrap();
        let t = load_template_bytes(&bytes).unwrap();
        assert_eq!(t.manifest, m);
        assert!(t.notes.is_empty());
        assert_eq!(t.doc.template(), Some(&m));
        // A plain save keeps it too.
        let again = nvp::load_bytes(&nvp::to_bytes_with(&t.doc, &[]).unwrap()).unwrap();
        assert_eq!(again.template(), Some(&m));
    }

    #[test]
    fn hostile_manifests_are_refused_or_cleaned() {
        assert!(parse_manifest(b"not json").is_err());
        assert!(parse_manifest(br#"{"format":"x","version":1,"id":"a","name":"A"}"#).is_err());
        assert!(matches!(
            parse_manifest(
                br#"{"format":"norsevecpixel-template","version":99,"id":"a","name":"A"}"#
            ),
            Err(IoError::TooNew { .. })
        ));
        assert!(parse_manifest(&vec![b' '; 70_000]).is_err());
        let m = parse_manifest(
            br##"{"format":"norsevecpixel-template","version":1,"id":"a b","name":"A",
              "category":"nope","size":[4000000000,1],"poster":1e300,
              "params":[{"id":"x","kind":"wobble"},
                        {"id":"c","kind":"colour","default":"#zzzzzz","targets":[{"layer":1,"what":"fill"},{"layer":2,"what":"prop:nothing"}]},
                        {"id":"d","kind":"duration","min":-1,"max":1e99,"default":"long"}]}"##,
        )
        .unwrap();
        assert_eq!(m.id, "a-b");
        assert_eq!(m.category, Category::Other);
        assert_eq!(m.size.0, 100_000);
        assert_eq!(m.params.len(), 2);
        assert_eq!(m.params[0].targets.len(), 1);
        assert_eq!(m.params[0].default, ParamDefault::None);
        assert_eq!(m.params[1].min, nvp_core::template::MIN_DURATION);
        let too_many = format!(
            r#"{{"format":"norsevecpixel-template","version":1,"id":"a","name":"A","params":[{}]}}"#,
            vec![r#"{"id":"p","kind":"text"}"#; 200].join(",")
        );
        assert!(parse_manifest(too_many.as_bytes()).is_err());
    }

    #[test]
    fn a_file_without_the_entry_is_no_template_and_a_folder_lists_only_templates() {
        let (doc, m) = sample();
        let plain = nvp::to_bytes_with(&doc, &[]).unwrap();
        assert!(load_template_bytes(&plain).is_err());
        let dir = std::env::temp_dir().join(format!("nvp-animtpl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("plain.nvp"), &plain).unwrap();
        std::fs::write(dir.join("junk.nvp"), b"junk").unwrap();
        save_template(&dir.join("sample.nvp"), &doc, &m).unwrap();
        let list = list_templates(&dir);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].1.id, "sample");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
