//! OpenRaster (`.ora`) import and export, written from the public OpenRaster specification
//! (https://www.openraster.org, "Layer Stack" and "Container" sections; see docs/PROVENANCE.md).
//! No OpenRaster library and no code of any other program is used.
//!
//! A file is a zip archive: `mimetype` first and stored, `stack.xml` (the layer tree), `data/*.png`
//! (one PNG per layer), `mergedimage.png` and `Thumbnails/thumbnail.png`.
//!
//! Import reads layers, nested stacks (groups), names, visibility, opacity, x/y offsets and the
//! `composite-op` (mapped to our blend modes; unknown ones become Normal with a note). Export
//! writes the same; what the format cannot express (text, shapes, masks, effects, adjustment
//! layers ...) is drawn as it looks into ordinary pixel layers, and the notes say so.
//!
//! The file is untrusted input. Archive entries are looked up by exact name only (nothing is ever
//! extracted to disk, so a `src` like `../../etc/passwd` can at most fail to match), every entry
//! is size-checked before and while it is decompressed (zip bombs), and the canvas, the number
//! of layers and the decoded pixels are capped.

use std::io::{Cursor, Read, Write};
use std::path::Path;

use nvp_core::{BlendMode, Depth, Document, LayerId, LayerKind};
use roxmltree::{Node, ParsingOptions};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::psd::Notes;
use crate::{IoError, Rgba8Image};

/// Largest width or height of the canvas.
pub const MAX_SIDE: u32 = 30_000;
/// Most pixels in the canvas.
pub const MAX_PIXELS: u64 = 100_000_000;
/// Most layers and stacks.
pub const MAX_LAYERS: usize = 1000;
/// Deepest nesting of stacks.
const MAX_DEPTH: usize = 32;
/// Largest `stack.xml`, uncompressed.
const MAX_XML: u64 = 8 << 20;
/// Largest single entry, compressed or not.
pub(crate) const MAX_ENTRY: u64 = 512 << 20;
/// Most bytes read out of the archive in total (after decompression).
const MAX_TOTAL: u64 = 2 << 30;
/// Most pixels decoded over all layers together.
pub(crate) const PIXEL_BUDGET: u64 = 1_500_000_000;
/// Most entries in the archive.
const MAX_ENTRIES: usize = 20_000;

/// The result of opening an `.ora` (or `.kra`) file.
pub struct OraImport {
    pub doc: Document,
    /// Things in the file that could not be carried over faithfully.
    pub warnings: Vec<String>,
}

fn corrupt(why: impl Into<String>) -> IoError {
    IoError::Corrupt(why.into())
}

// ---------------------------------------------------------------------------------------------
// Reading the archive safely
// ---------------------------------------------------------------------------------------------

/// A zip archive in memory with limits on what can be read out of it.
pub(crate) struct Archive<'a> {
    zip: ZipArchive<Cursor<&'a [u8]>>,
    left: u64,
}

impl<'a> Archive<'a> {
    pub(crate) fn open(bytes: &'a [u8]) -> Result<Self, IoError> {
        let zip = ZipArchive::new(Cursor::new(bytes))
            .map_err(|_| corrupt("this is not a valid zip archive"))?;
        if zip.len() > MAX_ENTRIES {
            return Err(corrupt("the archive has too many entries"));
        }
        Ok(Self {
            zip,
            left: MAX_TOTAL,
        })
    }

    /// The names of all entries.
    pub(crate) fn names(&self) -> Vec<(usize, String)> {
        (0..self.zip.len())
            .filter_map(|i| self.zip.name_for_index(i).map(|n| (i, n.to_string())))
            .collect()
    }

    pub(crate) fn has(&self, name: &str) -> bool {
        self.zip.index_for_name(name).is_some()
    }

    /// The bytes of the entry called exactly `name`, at most `cap` of them. Stored and deflated
    /// entries are understood; the declared size is checked first and the inflater is given a
    /// hard limit, so a small file cannot expand into memory.
    pub(crate) fn read(&mut self, name: &str, cap: u64) -> Result<Vec<u8>, IoError> {
        let idx = self
            .zip
            .index_for_name(name)
            .ok_or_else(|| corrupt(format!("the file has no \"{name}\" entry")))?;
        self.read_at(idx, name, cap)
    }

    /// Like `read` for the entry at position `idx` (for names the zip reader cannot look up
    /// again, such as ones that are not valid UTF-8).
    pub(crate) fn read_at(&mut self, idx: usize, name: &str, cap: u64) -> Result<Vec<u8>, IoError> {
        let cap = cap.min(MAX_ENTRY).min(self.left);
        let mut entry = self
            .zip
            .by_index_raw(idx)
            .map_err(|_| corrupt(format!("\"{name}\" cannot be read")))?;
        if entry.encrypted() {
            return Err(corrupt(format!("\"{name}\" is encrypted")));
        }
        let size = entry.size();
        let packed = entry.compressed_size();
        if size > cap || packed > cap {
            return Err(corrupt(format!("\"{name}\" is too large")));
        }
        let method = entry.compression();
        let mut raw = Vec::with_capacity(packed.min(1 << 24) as usize);
        (&mut entry)
            .take(packed + 1)
            .read_to_end(&mut raw)
            .map_err(|_| corrupt(format!("\"{name}\" cannot be read")))?;
        if raw.len() as u64 != packed {
            return Err(corrupt(format!("\"{name}\" is damaged")));
        }
        let out = if method == CompressionMethod::Stored {
            if raw.len() as u64 != size {
                return Err(corrupt(format!("\"{name}\" is damaged")));
            }
            raw
        } else if method == CompressionMethod::DEFLATE {
            let limit = (size as usize).min(cap as usize);
            let out = miniz_oxide::inflate::decompress_to_vec_with_limit(&raw, limit)
                .map_err(|_| corrupt(format!("\"{name}\" is damaged")))?;
            if out.len() as u64 != size {
                return Err(corrupt(format!("\"{name}\" is damaged")));
            }
            out
        } else {
            return Err(corrupt(format!(
                "\"{name}\" uses a compression method that is not supported"
            )));
        };
        self.left = self.left.saturating_sub(out.len() as u64);
        Ok(out)
    }
}

/// An entry name from `stack.xml` made safe: relative, forward slashes, no `..`. The result is
/// only ever compared with the archive's own names.
fn clean_src(src: &str) -> Option<String> {
    let s = src.trim().replace('\\', "/");
    let s = s.strip_prefix("./").unwrap_or(&s);
    if s.is_empty() || s.starts_with('/') || s.len() > 1000 || s.contains('\0') {
        return None;
    }
    if s.split('/').any(|part| part == ".." || part.is_empty()) {
        return None;
    }
    Some(s.to_string())
}

// ---------------------------------------------------------------------------------------------
// Blend modes
// ---------------------------------------------------------------------------------------------

/// The blend mode for an OpenRaster `composite-op`, or `None` when we have no counterpart.
fn mode_for(op: &str) -> Option<BlendMode> {
    Some(match op.trim() {
        "svg:src-over" | "" => BlendMode::Normal,
        "svg:multiply" => BlendMode::Multiply,
        "svg:screen" => BlendMode::Screen,
        "svg:overlay" => BlendMode::Overlay,
        "svg:darken" => BlendMode::Darken,
        "svg:lighten" => BlendMode::Lighten,
        "svg:color-dodge" => BlendMode::ColorDodge,
        "svg:color-burn" => BlendMode::ColorBurn,
        "svg:hard-light" => BlendMode::HardLight,
        "svg:soft-light" => BlendMode::SoftLight,
        "svg:difference" => BlendMode::Difference,
        "svg:exclusion" => BlendMode::Exclusion,
        "svg:color" => BlendMode::Color,
        "svg:luminosity" => BlendMode::Luminosity,
        "svg:hue" => BlendMode::Hue,
        "svg:saturation" => BlendMode::Saturation,
        "svg:plus" => BlendMode::LinearDodge,
        "svg:dst-out" => BlendMode::Erase,
        _ => return None,
    })
}

/// The `composite-op` for a blend mode and whether it is an exact counterpart. Modes the format
/// has no word for are written as `svg:src-over`.
fn op_for(mode: BlendMode) -> (&'static str, bool) {
    match mode {
        BlendMode::Normal => ("svg:src-over", true),
        BlendMode::Multiply => ("svg:multiply", true),
        BlendMode::Screen => ("svg:screen", true),
        BlendMode::Overlay => ("svg:overlay", true),
        BlendMode::Darken => ("svg:darken", true),
        BlendMode::Lighten => ("svg:lighten", true),
        BlendMode::ColorDodge => ("svg:color-dodge", true),
        BlendMode::ColorBurn => ("svg:color-burn", true),
        BlendMode::HardLight => ("svg:hard-light", true),
        BlendMode::SoftLight => ("svg:soft-light", true),
        BlendMode::Difference => ("svg:difference", true),
        BlendMode::Exclusion => ("svg:exclusion", true),
        BlendMode::Color => ("svg:color", true),
        BlendMode::Luminosity => ("svg:luminosity", true),
        BlendMode::Hue => ("svg:hue", true),
        BlendMode::Saturation => ("svg:saturation", true),
        BlendMode::LinearDodge => ("svg:plus", true),
        BlendMode::Erase => ("svg:dst-out", true),
        _ => ("svg:src-over", false),
    }
}

// ---------------------------------------------------------------------------------------------
// Import
// ---------------------------------------------------------------------------------------------

/// Opens an OpenRaster file.
pub fn import(path: &Path) -> Result<OraImport, IoError> {
    let len = std::fs::metadata(path)?.len();
    if len > MAX_TOTAL {
        return Err(corrupt("the file is too large"));
    }
    let bytes = std::fs::read(path)?;
    let name = path.file_stem().map_or_else(
        || "Background".to_string(),
        |s| s.to_string_lossy().into_owned(),
    );
    import_bytes(&bytes, &name)
}

/// Reads an OpenRaster file from memory. `name` names the layer made from the merged image of a
/// file without layers.
pub fn import_bytes(bytes: &[u8], name: &str) -> Result<OraImport, IoError> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| import_inner(bytes, name)))
        .map_err(|_| corrupt("the file could not be read (damaged OpenRaster file)"))?
}

/// The flattened picture of an `.ora` file (its thumbnail when `small`, else `mergedimage.png`),
/// for previews and for placing the file as one picture.
pub fn read_flat(path: &Path, small: bool) -> Result<Rgba8Image, IoError> {
    if std::fs::metadata(path)?.len() > MAX_TOTAL {
        return Err(corrupt("the file is too large"));
    }
    let bytes = std::fs::read(path)?;
    let mut zip = Archive::open(&bytes)?;
    let names: &[&str] = if small {
        &["Thumbnails/thumbnail.png", "mergedimage.png"]
    } else {
        &["mergedimage.png", "Thumbnails/thumbnail.png"]
    };
    for n in names {
        if zip.has(n) {
            let png = zip.read(n, MAX_ENTRY)?;
            return crate::decode_image_bytes(&png, MAX_PIXELS);
        }
    }
    Err(corrupt("the file holds no merged picture"))
}

struct Reader<'a, 'b> {
    zip: &'b mut Archive<'a>,
    doc: Document,
    notes: Notes,
    budget: u64,
    seen: usize,
    cut: bool,
    isolated_missing: bool,
    unknown_ops: Vec<String>,
    missing: usize,
}

pub(crate) fn attr<'a>(n: Node<'a, '_>, name: &str) -> Option<&'a str> {
    n.attribute(name)
}

pub(crate) fn int_attr(n: Node, name: &str) -> i64 {
    attr(n, name)
        .and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite())
        .map_or(0, |v| v.round().clamp(-1e9, 1e9) as i64)
}

pub(crate) fn clean_name(raw: Option<&str>, fallback: &str) -> String {
    let s: String = raw
        .unwrap_or("")
        .chars()
        .filter(|c| !c.is_control())
        .take(200)
        .collect();
    if s.trim().is_empty() {
        fallback.to_string()
    } else {
        s
    }
}

impl Reader<'_, '_> {
    fn count(&mut self, node: Node) -> Result<(), IoError> {
        for d in node.descendants() {
            if d.is_element() && matches!(d.tag_name().name(), "layer" | "stack") {
                self.seen += 1;
                if self.seen > MAX_LAYERS {
                    return Err(corrupt(format!(
                        "the file has more than {MAX_LAYERS} layers and stacks"
                    )));
                }
            }
        }
        Ok(())
    }

    /// Visibility, opacity, blend mode and lock state, shared by layers and stacks.
    fn common(&mut self, id: LayerId, n: Node) {
        let op = attr(n, "composite-op").unwrap_or("svg:src-over");
        let blend = mode_for(op).unwrap_or_else(|| {
            let shown: String = op.chars().filter(|c| !c.is_control()).take(40).collect();
            if !self.unknown_ops.contains(&shown) {
                self.unknown_ops.push(shown);
            }
            BlendMode::Normal
        });
        let opacity = attr(n, "opacity")
            .and_then(|v| v.trim().parse::<f32>().ok())
            .filter(|v| v.is_finite())
            .map_or(1.0, |v| v.clamp(0.0, 1.0));
        let hidden = attr(n, "visibility").is_some_and(|v| v.trim().eq_ignore_ascii_case("hidden"));
        let locked = attr(n, "edit-locked").is_some_and(|v| v.trim().eq_ignore_ascii_case("true"));
        if let Some(l) = self.doc.layer_mut(id) {
            l.blend = blend;
            l.opacity = opacity;
            l.visible = !hidden;
            l.locked = locked;
        }
    }

    /// Adds the children of `stack` under `parent`. Offsets accumulate down the stacks.
    fn stack(
        &mut self,
        stack: Node,
        parent: Option<LayerId>,
        origin: (i64, i64),
        depth: usize,
    ) -> Result<(), IoError> {
        if depth > MAX_DEPTH {
            return Err(corrupt("the layer stacks are nested too deeply"));
        }
        // The file lists the topmost layer first; layers are added bottom first.
        let kids: Vec<Node> = stack.children().filter(Node::is_element).collect();
        for n in kids.into_iter().rev() {
            match n.tag_name().name() {
                "stack" => {
                    let name = clean_name(attr(n, "name"), "Group");
                    match self.doc.add_layer(parent, name, LayerKind::Group) {
                        Ok(id) => {
                            self.common(id, n);
                            if !attr(n, "isolation")
                                .is_some_and(|v| v.trim().eq_ignore_ascii_case("isolate"))
                            {
                                self.isolated_missing = true;
                            }
                            let o = (
                                origin.0.saturating_add(int_attr(n, "x")),
                                origin.1.saturating_add(int_attr(n, "y")),
                            );
                            self.stack(n, Some(id), o, depth + 1)?;
                        }
                        Err(e) => self.notes.add(format!("A group could not be created: {e}")),
                    }
                }
                "layer" => self.layer(n, parent, origin),
                other => {
                    let shown: String =
                        other.chars().filter(|c| !c.is_control()).take(40).collect();
                    self.notes.add(format!(
                        "An element \"{shown}\" in the layer stack was skipped"
                    ));
                }
            }
        }
        Ok(())
    }

    fn layer(&mut self, n: Node, parent: Option<LayerId>, origin: (i64, i64)) {
        let name = clean_name(attr(n, "name"), "Layer");
        let id = match self.doc.add_layer(parent, name.clone(), LayerKind::Pixel) {
            Ok(id) => id,
            Err(e) => {
                self.notes.add(format!("Layer \"{name}\" was skipped: {e}"));
                return;
            }
        };
        self.common(id, n);
        let Some(entry) = attr(n, "src").and_then(clean_src) else {
            self.notes.add(format!(
                "Layer \"{name}\" has no usable picture and was left empty"
            ));
            return;
        };
        let png = match self.zip.read(&entry, MAX_ENTRY) {
            Ok(b) => b,
            Err(_) => {
                self.missing += 1;
                self.notes
                    .add(format!("The picture of layer \"{name}\" is missing or damaged; the layer was left empty"));
                return;
            }
        };
        let cap = self.budget.min(MAX_PIXELS);
        let img = match crate::decode_image_bytes(&png, cap) {
            Ok(i) => i,
            Err(_) => {
                self.notes.add(format!(
                    "The picture of layer \"{name}\" could not be read (damaged or too large); the layer was left empty"
                ));
                return;
            }
        };
        self.budget = self
            .budget
            .saturating_sub(u64::from(img.width) * u64::from(img.height));
        let x = origin.0.saturating_add(int_attr(n, "x"));
        let y = origin.1.saturating_add(int_attr(n, "y"));
        self.place(id, &img, x, y);
    }

    /// Puts the part of `img` that lies on the canvas into the layer.
    fn place(&mut self, id: LayerId, img: &Rgba8Image, x: i64, y: i64) {
        let (cw, ch) = self.doc.canvas_size();
        let (cw, ch) = (i64::from(cw), i64::from(ch));
        let (w, h) = (i64::from(img.width), i64::from(img.height));
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = (x + w).min(cw);
        let y1 = (y + h).min(ch);
        if x1 <= x0 || y1 <= y0 {
            if w > 0 && h > 0 {
                self.cut = true;
            }
            return;
        }
        if x0 != x || y0 != y || x1 != x + w || y1 != y + h {
            self.cut = true;
        }
        let (bw, bh) = ((x1 - x0) as usize, (y1 - y0) as usize);
        let mut part = Vec::with_capacity(bw * bh * 4);
        for row in y0..y1 {
            let start = (((row - y) * w + (x0 - x)) * 4) as usize;
            part.extend_from_slice(&img.data[start..start + bw * 4]);
        }
        if let Some(px) = self.doc.pixels_mut(id) {
            px.blit_rgba8(x0 as u32, y0 as u32, bw as u32, bh as u32, &part);
        }
    }
}

fn import_inner(bytes: &[u8], name: &str) -> Result<OraImport, IoError> {
    let mut zip = Archive::open(bytes)?;
    if zip.has("mimetype") {
        let m = zip.read("mimetype", 256)?;
        if m.trim_ascii() != b"image/openraster" {
            return Err(corrupt("this archive is not an OpenRaster file"));
        }
    }
    let xml = zip.read("stack.xml", MAX_XML)?;
    let text = std::str::from_utf8(&xml).map_err(|_| corrupt("stack.xml is not valid text"))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    // roxmltree reads nested elements by recursion (see `xmldepth`).
    if crate::xmldepth::too_deep(text, crate::xmldepth::MAX_XML_DEPTH) {
        return Err(corrupt(format!("stack.xml: {}", crate::xmldepth::TOO_DEEP)));
    }
    let opts = ParsingOptions {
        allow_dtd: false,
        nodes_limit: 200_000,
        ..ParsingOptions::default()
    };
    let tree = roxmltree::Document::parse_with_options(text, opts)
        .map_err(|e| corrupt(format!("stack.xml is damaged: {e}")))?;
    let root = tree.root_element();
    if root.tag_name().name() != "image" {
        return Err(corrupt("stack.xml does not describe an image"));
    }
    let dim = |n: &str| {
        attr(root, n)
            .and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v >= 1.0 && *v <= f64::from(u32::MAX))
            .map(|v| v.round() as u32)
    };
    let (Some(w), Some(h)) = (dim("w"), dim("h")) else {
        return Err(corrupt("the image has no valid size"));
    };
    if w > MAX_SIDE || h > MAX_SIDE {
        return Err(corrupt(format!(
            "OpenRaster files are limited to {MAX_SIDE} pixels per side; this picture is {w} x {h}"
        )));
    }
    if u64::from(w) * u64::from(h) > MAX_PIXELS {
        return Err(corrupt(format!("this picture ({w} x {h}) is too large")));
    }
    let dpi = attr(root, "xres")
        .and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v >= 1.0 && *v <= 10_000.0)
        .unwrap_or(72.0);
    let doc = Document::new(w, h, dpi);
    let mut r = Reader {
        zip: &mut zip,
        doc,
        notes: Notes::default(),
        budget: PIXEL_BUDGET,
        seen: 0,
        cut: false,
        isolated_missing: false,
        unknown_ops: Vec::new(),
        missing: 0,
    };
    let top = root
        .children()
        .find(|c| c.is_element() && c.tag_name().name() == "stack");
    r.count(root)?;
    let mut any = false;
    if let Some(top) = top {
        any = top
            .descendants()
            .any(|d| d.is_element() && d.tag_name().name() == "layer");
        r.stack(top, None, (0, 0), 0)?;
    }
    if !any {
        // No layers: the merged picture is all there is.
        let flat = ["mergedimage.png"]
            .iter()
            .find(|n| r.zip.has(n))
            .and_then(|n| r.zip.read(n, MAX_ENTRY).ok())
            .and_then(|b| crate::decode_image_bytes(&b, MAX_PIXELS).ok());
        if let Some(img) = flat {
            let name = if name.is_empty() { "Background" } else { name };
            if let Ok(id) = r.doc.add_layer(None, name.to_string(), LayerKind::Pixel) {
                r.place(id, &img, 0, 0);
                r.notes
                    .add("The file has no layers; its merged picture was imported");
            }
        } else {
            r.notes.add("The file has no layers");
        }
    }
    if r.isolated_missing {
        r.notes.add("Groups without \"isolation\" in the file were imported as isolated groups; blending inside them may look different");
    }
    if !r.unknown_ops.is_empty() {
        r.notes.add(format!(
            "Blend mode(s) with no counterpart here were imported as Normal: {}",
            r.unknown_ops.join(", ")
        ));
    }
    if r.cut {
        r.notes
            .add("Parts of layers outside the canvas were cut off");
    }
    let Reader { doc, notes, .. } = r;
    Ok(OraImport {
        doc,
        warnings: notes.into_vec(),
    })
}

// ---------------------------------------------------------------------------------------------
// Export
// ---------------------------------------------------------------------------------------------

/// Writes `doc` as an OpenRaster file. Returns what could not be carried over faithfully.
pub fn export(path: &Path, doc: &Document) -> Result<Vec<String>, IoError> {
    let (bytes, notes) = encode(doc)?;
    // Written next to the target, flushed and renamed, so a failure never leaves half a file.
    nvp_core::atomicfile::write_bytes(path, &bytes)?;
    Ok(notes)
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars().filter(|c| !c.is_control()) {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}

struct Writer<'a> {
    doc: &'a Document,
    canvas: (u32, u32),
    files: Vec<(String, Vec<u8>)>,
    xml: String,
    notes: Notes,
    scratch: Option<Document>,
    eight_bit: bool,
    text_like: usize,
    baked_effects: usize,
    baked_other: usize,
    baked_groups: Vec<String>,
    skipped: Vec<String>,
    clipped: usize,
    ranges: usize,
    bad_modes: Vec<&'static str>,
    outside: bool,
    masked: bool,
    layers: usize,
}

impl Writer<'_> {
    fn indent(&mut self, depth: usize) {
        for _ in 0..depth + 1 {
            self.xml.push_str("  ");
        }
    }

    fn has_effects(&self, id: LayerId) -> bool {
        self.doc.effects(id).is_some_and(|e| !e.is_identity())
    }

    fn translation(&self, id: LayerId) -> Option<(i32, i32)> {
        self.doc.effective_transform(id).integer_translation()
    }

    /// Whether the layer can be written as it is stored: no mask, clipping, styles, warp or
    /// fractional move, and nothing the format has no word for.
    fn simple(&self, id: LayerId) -> bool {
        let Some(l) = self.doc.layer(id) else {
            return false;
        };
        self.doc.warp(id).is_none()
            && !self.has_effects(id)
            && self.translation(id).is_some()
            && self.doc.mask(id).is_none()
            && !l.clipped
            && l.fill_opacity >= 1.0
            && l.blend_if.is_none()
            && l.group_mode == nvp_core::GroupMode::Normal
    }

    fn mode(&mut self, id: LayerId) -> &'static str {
        let blend = self.doc.layer(id).map_or(BlendMode::Normal, |l| l.blend);
        let (op, exact) = op_for(blend);
        if !exact {
            self.bad_modes.push(blend.label());
        }
        op
    }

    fn attrs(&mut self, id: LayerId) -> String {
        let Some(l) = self.doc.layer(id) else {
            return String::new();
        };
        let (name, opacity, visible, locked, clipped, ranges) = (
            l.name.clone(),
            l.opacity.clamp(0.0, 1.0),
            l.visible,
            l.locked,
            l.clipped,
            l.blend_if.is_some(),
        );
        if clipped {
            self.clipped += 1;
        }
        if ranges {
            self.ranges += 1;
        }
        let op = self.mode(id);
        let mut s = format!(
            "name=\"{}\" opacity=\"{:.4}\" visibility=\"{}\" composite-op=\"{op}\"",
            escape(&name),
            opacity,
            if visible { "visible" } else { "hidden" },
        );
        if locked {
            s.push_str(" edit-locked=\"true\"");
        }
        s
    }

    fn add_file(&mut self, png: Vec<u8>) -> String {
        let name = format!("data/layer{}.png", self.files.len());
        self.files.push((name.clone(), png));
        name
    }

    fn walk(&mut self, ids: &[LayerId], depth: usize) -> Result<(), IoError> {
        // The format lists the topmost layer first.
        for &id in ids.iter().rev() {
            self.layer(id, depth)?;
        }
        Ok(())
    }

    fn layer(&mut self, id: LayerId, depth: usize) -> Result<(), IoError> {
        let Some(kind) = self.doc.layer(id).map(|l| l.kind) else {
            return Ok(());
        };
        self.layers += 1;
        if self.layers > MAX_LAYERS {
            return Err(corrupt(format!(
                "the picture has more than {MAX_LAYERS} layers and groups; that is too many to write"
            )));
        }
        match kind {
            LayerKind::Group => self.group(id, depth),
            LayerKind::Adjustment | LayerKind::LiveFilter => {
                let name = self
                    .doc
                    .layer(id)
                    .map(|l| l.name.clone())
                    .unwrap_or_default();
                self.skipped.push(name);
                Ok(())
            }
            LayerKind::Pixel => {
                if self.doc.text(id).is_some()
                    || self.doc.vector(id).is_some()
                    || self.doc.imageframe(id).is_some()
                    || self.doc.table(id).is_some()
                {
                    self.text_like += 1;
                }
                if self.eight_bit && self.simple(id) {
                    self.native_pixel(id, depth)
                } else {
                    self.baked(id, depth, false)
                }
            }
            _ => self.baked(id, depth, false),
        }
    }

    fn group(&mut self, id: LayerId, depth: usize) -> Result<(), IoError> {
        if !self.simple(id) {
            return self.baked(id, depth, true);
        }
        let children = self
            .doc
            .layer(id)
            .map(|l| l.children.clone())
            .unwrap_or_default();
        let attrs = self.attrs(id);
        self.indent(depth);
        self.xml.push_str(&format!(
            "<stack {attrs} isolation=\"isolate\" x=\"0\" y=\"0\">\n"
        ));
        self.walk(&children, depth + 1)?;
        self.indent(depth);
        self.xml.push_str("</stack>\n");
        Ok(())
    }

    fn layer_element(&mut self, id: LayerId, depth: usize, src: &str, x: i64, y: i64) {
        let attrs = self.attrs(id);
        self.indent(depth);
        self.xml.push_str(&format!(
            "<layer {attrs} src=\"{src}\" x=\"{x}\" y=\"{y}\"/>\n"
        ));
    }

    fn empty_layer(&mut self, id: LayerId, depth: usize) -> Result<(), IoError> {
        let png = crate::encode_png(&Rgba8Image {
            width: 1,
            height: 1,
            data: vec![0; 4],
            source_profile: None,
        })?;
        let src = self.add_file(png);
        self.layer_element(id, depth, &src, 0, 0);
        Ok(())
    }

    fn native_pixel(&mut self, id: LayerId, depth: usize) -> Result<(), IoError> {
        let Some(img) = self.doc.pixels(id) else {
            return Ok(());
        };
        let (tx, ty) = self.translation(id).unwrap_or((0, 0));
        let Some((x0, y0, x1, y1)) = img.content_bounds() else {
            return self.empty_layer(id, depth);
        };
        let (cw, ch) = self.canvas;
        // The layer pixels that lie on the canvas.
        let lx0 = i64::from(x0).max(-i64::from(tx));
        let ly0 = i64::from(y0).max(-i64::from(ty));
        let lx1 = i64::from(x1).min(i64::from(cw) - i64::from(tx));
        let ly1 = i64::from(y1).min(i64::from(ch) - i64::from(ty));
        if lx1 < i64::from(x1) || ly1 < i64::from(y1) || lx0 > i64::from(x0) || ly0 > i64::from(y0)
        {
            self.outside = true;
        }
        if lx1 <= lx0 || ly1 <= ly0 {
            return self.empty_layer(id, depth);
        }
        let (w, h) = ((lx1 - lx0) as u32, (ly1 - ly0) as u32);
        let mut data = Vec::with_capacity(w as usize * h as usize * 4);
        for y in 0..h {
            for x in 0..w {
                data.extend_from_slice(&img.pixel(lx0 as u32 + x, ly0 as u32 + y));
            }
        }
        let png = crate::encode_png(&Rgba8Image {
            width: w,
            height: h,
            data,
            source_profile: None,
        })?;
        let src = self.add_file(png);
        self.layer_element(id, depth, &src, lx0 + i64::from(tx), ly0 + i64::from(ty));
        Ok(())
    }

    /// Draws the layer (or group) as it looks into one picture.
    fn baked(&mut self, id: LayerId, depth: usize, group: bool) -> Result<(), IoError> {
        let name = self
            .doc
            .layer(id)
            .map(|l| l.name.clone())
            .unwrap_or_default();
        if self.has_effects(id) {
            self.baked_effects += 1;
        } else if group {
            self.baked_groups.push(name);
        } else if self.doc.mask(id).is_none() {
            self.baked_other += 1;
        }
        if self.doc.mask(id).is_some() {
            self.masked = true;
        }
        if self.scratch.is_none() {
            self.scratch = Some(self.doc.clone());
        }
        let Some(scratch) = self.scratch.as_mut() else {
            return Ok(());
        };
        // Opacity, blend mode and visibility stay on the element; the picture is the layer at
        // full strength with its mask, styles and fill opacity worked in.
        if let Some(l) = scratch.layer_mut(id) {
            l.visible = true;
            l.opacity = 1.0;
            l.blend = BlendMode::Normal;
            l.clipped = false;
        }
        let px = nvp_raster::composite_layers(scratch, &[id]);
        let (cw, ch) = self.canvas;
        let mut bounds: Option<(u32, u32, u32, u32)> = None;
        for y in 0..ch {
            for x in 0..cw {
                if px[(y * cw + x) as usize][3] > 0.0 {
                    bounds = Some(match bounds {
                        None => (x, y, x + 1, y + 1),
                        Some((a, b, c, d)) => (a.min(x), b.min(y), c.max(x + 1), d.max(y + 1)),
                    });
                }
            }
        }
        let Some((x0, y0, x1, y1)) = bounds else {
            return self.empty_layer(id, depth);
        };
        let (w, h) = (x1 - x0, y1 - y0);
        let mut data = Vec::with_capacity(w as usize * h as usize * 4);
        for y in y0..y1 {
            for x in x0..x1 {
                data.extend_from_slice(&nvp_color::linear_to_rgba8(px[(y * cw + x) as usize]));
            }
        }
        let png = crate::encode_png(&Rgba8Image {
            width: w,
            height: h,
            data,
            source_profile: None,
        })?;
        let src = self.add_file(png);
        self.layer_element(id, depth, &src, i64::from(x0), i64::from(y0));
        Ok(())
    }
}

/// Builds the bytes of an OpenRaster file for `doc`, and the notes about what was changed.
pub fn encode(doc: &Document) -> Result<(Vec<u8>, Vec<String>), IoError> {
    let (w, h) = doc.canvas_size();
    if w > MAX_SIDE || h > MAX_SIDE {
        return Err(corrupt(format!(
            "OpenRaster files are limited to {MAX_SIDE} pixels per side; this picture is {w} x {h}"
        )));
    }
    if u64::from(w) * u64::from(h) > MAX_PIXELS {
        return Err(corrupt(format!(
            "this picture ({w} x {h}) is too large to write as an OpenRaster file"
        )));
    }
    let eight_bit = doc.depth() == Depth::U8;
    let mut notes = Notes::default();
    if !eight_bit {
        notes.add("OpenRaster layers are 8 bits per channel; the picture was reduced from 16/32 bits and every layer was written as a picture");
    }
    let mut c = Writer {
        doc,
        canvas: (w, h),
        files: Vec::new(),
        xml: String::new(),
        notes,
        scratch: None,
        eight_bit,
        text_like: 0,
        baked_effects: 0,
        baked_other: 0,
        baked_groups: Vec::new(),
        skipped: Vec::new(),
        clipped: 0,
        ranges: 0,
        bad_modes: Vec::new(),
        outside: false,
        masked: false,
        layers: 0,
    };
    let dpi = doc.dpi.clamp(1.0, 10_000.0);
    c.xml
        .push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    c.xml.push_str(&format!(
        "<image version=\"0.0.3\" w=\"{w}\" h=\"{h}\" xres=\"{dpi:.2}\" yres=\"{dpi:.2}\">\n"
    ));
    c.xml.push_str("  <stack>\n");
    c.walk(doc.roots(), 1)?;
    c.xml.push_str("  </stack>\n</image>\n");

    let mut notes = std::mem::take(&mut c.notes);
    if c.text_like > 0 {
        notes.add(format!(
            "{} text, shape, picture frame or table layer(s) were written as pictures",
            c.text_like
        ));
    }
    if c.baked_effects > 0 {
        notes.add(format!(
            "{} layer(s) with layer effects were written with the effects drawn into the picture",
            c.baked_effects
        ));
    }
    if c.baked_other > 0 && eight_bit {
        notes.add(format!(
            "{} layer(s) that OpenRaster cannot store as such (fills, smart objects, warped or moved layers, fill opacity) were written as pictures",
            c.baked_other
        ));
    }
    if c.masked {
        notes.add(
            "Layer masks are not stored in OpenRaster; they were applied to the layer pictures",
        );
    }
    for g in &c.baked_groups {
        notes.add(format!(
            "Group \"{g}\" was written as one picture (it has a mask, effects, a transform or a group mode OpenRaster cannot store)"
        ));
    }
    if c.clipped > 0 {
        notes.add("Clipping masks are not stored in OpenRaster; clipped layers were written without the clip");
    }
    if c.ranges > 0 {
        notes.add("Blend ranges (\"blend if\") are not stored in OpenRaster and were left out");
    }
    if !c.bad_modes.is_empty() {
        c.bad_modes.sort_unstable();
        c.bad_modes.dedup();
        notes.add(format!(
            "Blend mode(s) with no OpenRaster counterpart were written as Normal: {}",
            c.bad_modes.join(", ")
        ));
    }
    for s in &c.skipped {
        notes.add(format!(
            "Layer \"{s}\" (an adjustment or live filter) cannot be stored in OpenRaster and was left out; mergedimage.png still shows its effect"
        ));
    }
    if c.outside {
        notes.add("Pixels outside the canvas were not written");
    }

    // The merged picture and its thumbnail.
    let composite = nvp_raster::composite_document(doc);
    let mut data = Vec::with_capacity(composite.len() * 4);
    for p in &composite {
        data.extend_from_slice(&nvp_color::linear_to_rgba8(*p));
    }
    drop(composite);
    let merged = Rgba8Image {
        width: w,
        height: h,
        data,
        source_profile: None,
    };
    let merged_png = crate::encode_png(&merged)?;
    let (small, _) = merged.fit_within(256);
    let thumb_png = crate::encode_png(&small)?;

    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    let mut put = |name: &str, data: &[u8]| -> Result<(), IoError> {
        zip.start_file(name, stored)?;
        zip.write_all(data)?;
        Ok(())
    };
    // The mimetype comes first and is stored, so programs can recognise the file by its start.
    put("mimetype", b"image/openraster")?;
    put("stack.xml", c.xml.as_bytes())?;
    for (name, bytes) in &c.files {
        put(name, bytes)?;
    }
    put("Thumbnails/thumbnail.png", &thumb_png)?;
    put("mergedimage.png", &merged_png)?;
    let out = zip.finish()?.into_inner();
    Ok((out, notes.into_vec()))
}

#[cfg(test)]
mod tests;
