//! KRA (`.kra`) import, as a flat picture only.
//!
//! A `.kra` file is a zip archive with `mimetype` (`application/x-krita`), `maindoc.xml` (the
//! layer tree and the image size and resolution), `mergedimage.png` (the whole picture as
//! the editor saw it) and `preview.png`. The layers themselves are stored in its own tiled,
//! compressed binary format, which this program does NOT read: its layout is not part of a
//! public specification that could be followed here, and no code of the editor that writes it (GPL) was consulted.
//! So the file opens as one layer holding `mergedimage.png`, with a note saying how many
//! layers the file has and that they were merged.

use std::path::Path;

use nvp_core::{Document, LayerKind};
use roxmltree::ParsingOptions;

use crate::openraster::{Archive, MAX_PIXELS, MAX_SIDE, OraImport};
use crate::psd::Notes;
use crate::{IoError, Rgba8Image};

fn corrupt(why: impl Into<String>) -> IoError {
    IoError::Corrupt(why.into())
}

const MAX_FILE: u64 = 1 << 30;

/// What `maindoc.xml` says: the picture's resolution and how many layers it has.
#[derive(Default)]
struct Facts {
    dpi: Option<f64>,
    layers: usize,
}

fn facts(xml: &[u8]) -> Facts {
    let mut out = Facts::default();
    let Ok(text) = std::str::from_utf8(xml) else {
        return out;
    };
    // A KRA file carries a DOCTYPE line that points at an external DTD; roxmltree never loads
    // it, and entity expansion is bounded by the library, so the line is allowed here.
    let opts = ParsingOptions {
        allow_dtd: true,
        nodes_limit: 200_000,
        ..ParsingOptions::default()
    };
    // roxmltree reads nested elements by recursion (see `xmldepth`); the facts are optional.
    if crate::xmldepth::too_deep(text, crate::xmldepth::MAX_XML_DEPTH) {
        return out;
    }
    let Ok(tree) = roxmltree::Document::parse_with_options(text, opts) else {
        return out;
    };
    for n in tree.descendants().filter(roxmltree::Node::is_element) {
        match n.tag_name().name() {
            "IMAGE" => {
                out.dpi = n
                    .attribute("x-res")
                    .and_then(|v| v.trim().parse::<f64>().ok())
                    .filter(|v| v.is_finite() && (1.0..=10_000.0).contains(v));
            }
            "layer" => out.layers += 1,
            _ => {}
        }
    }
    out
}

/// Opens a KRA file as one flat layer.
pub fn import(path: &Path) -> Result<OraImport, IoError> {
    if std::fs::metadata(path)?.len() > MAX_FILE {
        return Err(corrupt("the file is too large"));
    }
    let bytes = std::fs::read(path)?;
    let name = path.file_stem().map_or_else(
        || "KRA picture".to_string(),
        |s| s.to_string_lossy().into_owned(),
    );
    import_bytes(&bytes, &name)
}

/// Reads a KRA file from memory.
pub fn import_bytes(bytes: &[u8], name: &str) -> Result<OraImport, IoError> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| import_inner(bytes, name)))
        .map_err(|_| corrupt("the file could not be read (damaged KRA file)"))?
}

/// The merged picture (`mergedimage.png`, else `preview.png`) of a `.kra` file.
pub fn read_flat(path: &Path, small: bool) -> Result<Rgba8Image, IoError> {
    if std::fs::metadata(path)?.len() > MAX_FILE {
        return Err(corrupt("the file is too large"));
    }
    let bytes = std::fs::read(path)?;
    let mut zip = Archive::open(&bytes)?;
    let order: &[&str] = if small {
        &["preview.png", "mergedimage.png"]
    } else {
        &["mergedimage.png", "preview.png"]
    };
    for n in order {
        if zip.has(n) {
            let png = zip.read(n, 512 << 20)?;
            return crate::decode_image_bytes(&png, MAX_PIXELS);
        }
    }
    Err(corrupt("the file holds no merged picture"))
}

fn import_inner(bytes: &[u8], name: &str) -> Result<OraImport, IoError> {
    let mut zip = Archive::open(bytes)?;
    let is_krita = zip.has("mimetype")
        && zip
            .read("mimetype", 256)?
            .trim_ascii()
            .starts_with(b"application/x-krita");
    if !is_krita {
        return Err(corrupt("this archive is not a KRA file"));
    }
    let facts = if zip.has("maindoc.xml") {
        zip.read("maindoc.xml", 16 << 20)
            .map(|x| facts(&x))
            .unwrap_or_default()
    } else {
        Facts::default()
    };
    let png_name = if zip.has("mergedimage.png") {
        "mergedimage.png"
    } else if zip.has("preview.png") {
        "preview.png"
    } else {
        return Err(corrupt(
            "the KRA file has no merged picture, and its layers cannot be read",
        ));
    };
    let png = zip.read(png_name, 512 << 20)?;
    let img = crate::decode_image_bytes(&png, MAX_PIXELS)?;
    if img.width > MAX_SIDE || img.height > MAX_SIDE {
        return Err(corrupt("the picture is too large"));
    }
    let mut doc = Document::new(img.width, img.height, facts.dpi.unwrap_or(72.0));
    let name = if name.is_empty() { "KRA picture" } else { name };
    let id = doc
        .add_layer(None, name.to_string(), LayerKind::Pixel)
        .map_err(|e| corrupt(e.to_string()))?;
    if let Some(px) = doc.pixels_mut(id) {
        px.blit_rgba8(0, 0, img.width, img.height, &img.data);
    }
    let mut notes = Notes::default();
    let layers = if facts.layers > 0 {
        format!("its {} layers", facts.layers)
    } else {
        "its layers".to_string()
    };
    notes.add(format!(
        "KRA files keep layers in a format this program does not read: {layers} were merged and the file was opened as one flat picture{}",
        if png_name == "preview.png" {
            " (only the small preview was available, so the picture is reduced)"
        } else {
            ""
        }
    ));
    Ok(OraImport {
        doc,
        warnings: notes.into_vec(),
    })
}
