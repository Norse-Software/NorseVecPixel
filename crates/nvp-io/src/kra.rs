//! KRA (`.kra`) import.
//!
//! A `.kra` file is a zip archive with `mimetype` (`application/x-krita`), `maindoc.xml` (the
//! image size and resolution, the colour model and the layer tree), `mergedimage.png` (the
//! whole picture as the editor saw it), `preview.png`, and one data file per layer under
//! `<image name>/layers/`. The layer data is a small text header (`VERSION 2`, `TILEWIDTH 64`,
//! `TILEHEIGHT 64`, `PIXELSIZE n`, `DATA count`) followed by `count` tiles, each introduced by a
//! line `x,y,LZF,size` and then `size` bytes: a flag byte (1 = the rest is LZF-compressed,
//! 0 = raw) and the pixels of the tile stored PLANAR (all of channel 0, then channel 1 ...),
//! 8-bit channels as bytes and 16-bit channels as little-endian words, in the order blue,
//! green, red, alpha. The tile position is relative to the layer's own `x`/`y` offset. Next to
//! each layer is `<name>.defaultpixel` (what the tiles that are not stored hold) and `<name>.icc`.
//!
//! This reader was written from inspecting real files and from the format's public description;
//! no code of the editor (GPL) was consulted. It reads RGBA 8-bit and 16-bit paint layers,
//! groups (nested), opacity, visibility, lock, blend modes and transparency masks. Vector,
//! filter, clone and file layers and the other colour models are left out with a note; a file
//! whose whole colour model is not RGBA 8/16 opens as its merged picture, as before.

use std::collections::HashMap;
use std::path::Path;

use nvp_color::icc::SourceProfile;
use nvp_core::{BlendMode, Depth, Document, LayerId, LayerKind, LayerMask};
use roxmltree::{Node, ParsingOptions};

use crate::lzf;
use crate::openraster::{Archive, MAX_ENTRY, MAX_LAYERS, MAX_PIXELS, MAX_SIDE, OraImport};
use crate::openraster::{attr, clean_name, int_attr};
use crate::psd::Notes;
use crate::tilebuf::{LayerBuf, Tile, put_mask};
use crate::{IoError, Rgba8Image};

fn corrupt(why: impl Into<String>) -> IoError {
    IoError::Corrupt(why.into())
}

const MAX_FILE: u64 = 1 << 30;
/// Largest tile edge accepted in a layer data header.
const MAX_TILE_SIDE: usize = 512;
/// Deepest nesting of groups.
const MAX_DEPTH: usize = 32;
/// Most pixels (before clipping to the canvas, tiles that are read) over all layers together.
const TILE_PIXEL_BUDGET: u64 = 1_500_000_000;

/// Opens a KRA file: as layers when the layer data can be read, else as one flat layer.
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
    let is_kra = zip.has("mimetype")
        && zip
            .read("mimetype", 256)?
            .trim_ascii()
            .starts_with(b"application/x-krita");
    if !is_kra {
        return Err(corrupt("this archive is not a KRA file"));
    }
    let xml = if zip.has("maindoc.xml") {
        zip.read("maindoc.xml", 16 << 20).ok()
    } else {
        None
    };
    let why = match &xml {
        Some(x) => match layered(&mut zip, x) {
            Ok(imp) => return Ok(imp),
            Err(why) => why,
        },
        None => "the file has no readable layer list".to_string(),
    };
    let mut imp = flat(&mut zip, name, xml.as_deref())?;
    imp.warnings.insert(0, why);
    Ok(imp)
}

// ---------------------------------------------------------------------------------------------
// The flat fallback
// ---------------------------------------------------------------------------------------------

/// The resolution and layer count of a `maindoc.xml`, for the flat fallback.
fn facts(xml: &[u8]) -> (Option<f64>, usize) {
    let Ok(text) = std::str::from_utf8(xml) else {
        return (None, 0);
    };
    let Some(tree) = parse_xml(text) else {
        return (None, 0);
    };
    let mut dpi = None;
    let mut layers = 0;
    for n in tree.descendants().filter(Node::is_element) {
        match n.tag_name().name() {
            "IMAGE" => {
                dpi = attr(n, "x-res")
                    .and_then(|v| v.trim().parse::<f64>().ok())
                    .filter(|v| v.is_finite() && (1.0..=10_000.0).contains(v));
            }
            "layer" => layers += 1,
            _ => {}
        }
    }
    (dpi, layers)
}

fn parse_xml(text: &str) -> Option<roxmltree::Document<'_>> {
    // A KRA file carries a DOCTYPE line that points at an external DTD; roxmltree never loads
    // it, and entity expansion is bounded by the library, so the line is allowed here.
    let opts = ParsingOptions {
        allow_dtd: true,
        nodes_limit: 200_000,
        ..ParsingOptions::default()
    };
    // roxmltree reads nested elements by recursion (see `xmldepth`).
    if crate::xmldepth::too_deep(text, crate::xmldepth::MAX_XML_DEPTH) {
        return None;
    }
    roxmltree::Document::parse_with_options(text, opts).ok()
}

fn flat(zip: &mut Archive, name: &str, xml: Option<&[u8]>) -> Result<OraImport, IoError> {
    let (dpi, layers) = xml.map_or((None, 0), facts);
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
    let mut doc = Document::new(img.width, img.height, dpi.unwrap_or(72.0));
    let name = if name.is_empty() { "KRA picture" } else { name };
    let id = doc
        .add_layer(None, name.to_string(), LayerKind::Pixel)
        .map_err(|e| corrupt(e.to_string()))?;
    if let Some(px) = doc.pixels_mut(id) {
        px.blit_rgba8(0, 0, img.width, img.height, &img.data);
    }
    let mut notes = Notes::default();
    let layers = if layers > 0 {
        format!("its {layers} layers")
    } else {
        "its layers".to_string()
    };
    notes.add(format!(
        "{layers} were merged and the file was opened as one flat picture{}",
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

// ---------------------------------------------------------------------------------------------
// Layers
// ---------------------------------------------------------------------------------------------

/// Colour models of the pixel data that can be read.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Model {
    Rgba8,
    Rgba16,
}

impl Model {
    fn of(name: &str) -> Option<Self> {
        match name.trim() {
            "RGBA" | "RGBA8" => Some(Self::Rgba8),
            "RGBA16" => Some(Self::Rgba16),
            _ => None,
        }
    }

    fn pixel_size(self) -> usize {
        match self {
            Self::Rgba8 => 4,
            Self::Rgba16 => 8,
        }
    }
}

/// The blend mode names of the format (the part of the list that has a counterpart here).
fn mode_for(op: &str) -> Option<BlendMode> {
    Some(match op.trim() {
        "normal" | "" => BlendMode::Normal,
        "multiply" => BlendMode::Multiply,
        "screen" => BlendMode::Screen,
        "overlay" => BlendMode::Overlay,
        "darken" => BlendMode::Darken,
        "lighten" => BlendMode::Lighten,
        "dodge" => BlendMode::ColorDodge,
        "burn" => BlendMode::ColorBurn,
        "linear_burn" => BlendMode::LinearBurn,
        "add" | "linear_dodge" => BlendMode::LinearDodge,
        "hard_light" => BlendMode::HardLight,
        "soft_light" | "soft_light_svg" => BlendMode::SoftLight,
        "vivid_light" => BlendMode::VividLight,
        "linear_light" => BlendMode::LinearLight,
        "pin_light" => BlendMode::PinLight,
        "hard_mix" => BlendMode::HardMix,
        "difference" => BlendMode::Difference,
        "exclusion" => BlendMode::Exclusion,
        "subtract" => BlendMode::Subtract,
        "divide" => BlendMode::Divide,
        "hue" | "hue_hsv" => BlendMode::Hue,
        "saturation" | "saturation_hsv" => BlendMode::Saturation,
        "color" | "color_hsv" => BlendMode::Color,
        "luminize" | "luminosity" => BlendMode::Luminosity,
        "erase" => BlendMode::Erase,
        _ => return None,
    })
}

struct Reader<'a, 'z> {
    zip: &'a mut Archive<'z>,
    doc: Document,
    notes: Notes,
    /// Archive entry names by the path below the image folder (`layers/layer2`).
    files: HashMap<String, (usize, String)>,
    image_model: Model,
    deep: bool,
    seen: usize,
    budget: u64,
    profiles: HashMap<(usize, u64), Option<SourceProfile>>,
    image_icc: Option<Vec<u8>>,
    skipped: HashMap<&'static str, usize>,
    unknown_ops: Vec<String>,
    cut: bool,
    passthrough: bool,
    bad_tiles: usize,
    profile_failed: bool,
    /// Paint layers whose data was read.
    read_ok: usize,
}

fn fnv(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// Reads the layer tree. `Err(reason)` means the layers cannot be used and the caller falls
/// back to the merged picture.
fn layered(zip: &mut Archive, xml: &[u8]) -> Result<OraImport, String> {
    let text = std::str::from_utf8(xml).map_err(|_| "maindoc.xml is not valid text".to_string())?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let tree = parse_xml(text).ok_or_else(|| "maindoc.xml is damaged".to_string())?;
    let root = tree.root_element();
    let img = root
        .children()
        .find(|c| c.is_element() && c.tag_name().name() == "IMAGE")
        .ok_or_else(|| "maindoc.xml does not describe an image".to_string())?;
    let dim = |n: &str| {
        attr(img, n)
            .and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v >= 1.0 && *v <= f64::from(u32::MAX))
            .map(|v| v.round() as u32)
    };
    let (Some(w), Some(h)) = (dim("width"), dim("height")) else {
        return Err("the image has no valid size".into());
    };
    if w > MAX_SIDE || h > MAX_SIDE || u64::from(w) * u64::from(h) > MAX_PIXELS {
        return Err(format!(
            "the picture ({w} x {h}) is too large to read layer by layer"
        ));
    }
    let model_name = attr(img, "colorspacename").unwrap_or("RGBA");
    let Some(image_model) = Model::of(model_name) else {
        return Err(format!(
            "the colour model \"{}\" is not read (only RGB with 8 or 16 bits per channel is)",
            model_name
                .chars()
                .filter(|c| c.is_ascii_graphic())
                .take(20)
                .collect::<String>()
        ));
    };
    let dpi = attr(img, "x-res")
        .and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite() && (1.0..=10_000.0).contains(v))
        .unwrap_or(72.0);
    let mut doc = Document::new(w, h, dpi);
    let deep = image_model == Model::Rgba16;
    let mut notes = Notes::default();
    if deep {
        doc.set_depth(Depth::U16);
        notes.add("The file has 16 bits per channel; the document keeps that depth");
    }
    let mut files = HashMap::new();
    for (i, n) in zip.names() {
        if let Some((_, rest)) = n.split_once('/') {
            files.insert(rest.to_string(), (i, n));
        }
    }
    let image_icc = files
        .get("annotations/icc")
        .and_then(|(i, n)| zip.read_at(*i, n, 16 << 20).ok());
    let mut r = Reader {
        zip,
        doc,
        notes,
        files,
        image_model,
        deep,
        seen: 0,
        budget: TILE_PIXEL_BUDGET,
        profiles: HashMap::new(),
        image_icc,
        skipped: HashMap::new(),
        unknown_ops: Vec::new(),
        cut: false,
        passthrough: false,
        bad_tiles: 0,
        profile_failed: false,
        read_ok: 0,
    };
    let top = img
        .children()
        .find(|c| c.is_element() && c.tag_name().name() == "layers");
    let Some(top) = top else {
        return Err("the file lists no layers".into());
    };
    r.layers(top, None, 0).map_err(|e| e.to_string())?;
    if r.seen == 0 {
        return Err("the file lists no layers".into());
    }
    if r.read_ok == 0 {
        return Err("none of the layers could be read".into());
    }
    r.finish();
    Ok(OraImport {
        doc: r.doc,
        warnings: r.notes.into_vec(),
    })
}

impl Reader<'_, '_> {
    fn finish(&mut self) {
        let mut skipped: Vec<_> = self.skipped.iter().collect();
        skipped.sort();
        for (what, n) in skipped {
            self.notes.add(format!(
                "{n} {what} {} not read and left out",
                if *n == 1 { "was" } else { "were" }
            ));
        }
        if self.passthrough {
            self.notes.add("Pass-through groups were imported as normal (isolated) groups; blending inside them may look different");
        }
        if !self.unknown_ops.is_empty() {
            self.notes.add(format!(
                "Blend mode(s) with no counterpart here were imported as Normal: {}",
                self.unknown_ops.join(", ")
            ));
        }
        if self.cut {
            self.notes
                .add("Parts of layers outside the canvas were cut off");
        }
        if self.bad_tiles > 0 {
            self.notes.add(format!(
                "{} damaged tile(s) were left empty",
                self.bad_tiles
            ));
        }
        if self.profile_failed {
            self.notes.add(
                "A layer's colour profile could not be applied; its colours were used as they are",
            );
        }
    }

    fn skip(&mut self, what: &'static str) {
        *self.skipped.entry(what).or_insert(0) += 1;
    }

    /// Adds the layers listed under `list` (topmost first) to `parent`, bottom first.
    fn layers(&mut self, list: Node, parent: Option<LayerId>, depth: usize) -> Result<(), IoError> {
        if depth > MAX_DEPTH {
            return Err(corrupt("the groups are nested too deeply"));
        }
        let kids: Vec<Node> = list
            .children()
            .filter(|c| c.is_element() && c.tag_name().name() == "layer")
            .collect();
        for n in kids.into_iter().rev() {
            self.seen += 1;
            if self.seen > MAX_LAYERS {
                return Err(corrupt(format!(
                    "the file has more than {MAX_LAYERS} layers and groups"
                )));
            }
            self.layer(n, parent, depth)?;
        }
        Ok(())
    }

    fn common(&mut self, id: LayerId, n: Node) {
        let op = attr(n, "compositeop").unwrap_or("normal");
        let blend = mode_for(op).unwrap_or_else(|| {
            let shown: String = op
                .chars()
                .filter(|c| c.is_ascii_graphic())
                .take(40)
                .collect();
            if !self.unknown_ops.contains(&shown) {
                self.unknown_ops.push(shown);
            }
            BlendMode::Normal
        });
        let opacity = attr(n, "opacity")
            .and_then(|v| v.trim().parse::<f32>().ok())
            .filter(|v| v.is_finite())
            .map_or(1.0, |v| (v / 255.0).clamp(0.0, 1.0));
        let hidden = attr(n, "visible").is_some_and(|v| v.trim() == "0");
        let locked = attr(n, "locked").is_some_and(|v| v.trim() == "1");
        if let Some(l) = self.doc.layer_mut(id) {
            l.blend = blend;
            l.opacity = opacity;
            l.visible = !hidden;
            l.locked = locked;
        }
    }

    fn layer(&mut self, n: Node, parent: Option<LayerId>, depth: usize) -> Result<(), IoError> {
        let kind = attr(n, "nodetype").unwrap_or("paintlayer");
        let name = clean_name(attr(n, "name"), "Layer");
        match kind {
            "grouplayer" => {
                let Ok(id) = self.doc.add_layer(parent, name.clone(), LayerKind::Group) else {
                    self.skip("group(s) that could not be created");
                    return Ok(());
                };
                self.common(id, n);
                if attr(n, "passthrough").is_some_and(|v| v.trim() == "1") {
                    self.passthrough = true;
                }
                if let Some(list) = n
                    .children()
                    .find(|c| c.is_element() && c.tag_name().name() == "layers")
                {
                    self.layers(list, Some(id), depth + 1)?;
                }
                self.masks(id, n);
            }
            "paintlayer" => {
                let Ok(id) = self.doc.add_layer(parent, name.clone(), LayerKind::Pixel) else {
                    self.skip("layer(s) that could not be created");
                    return Ok(());
                };
                self.common(id, n);
                self.paint(id, n, &name);
                self.masks(id, n);
            }
            "shapelayer" => self.skip("vector layer(s)"),
            "adjustmentlayer" | "filterlayer" => self.skip("filter or adjustment layer(s)"),
            "clonelayer" => self.skip("clone layer(s)"),
            "filelayer" => self.skip("file layer(s)"),
            "generatorlayer" => self.skip("fill generator layer(s)"),
            _ => self.skip("layer(s) of an unknown kind"),
        }
        Ok(())
    }

    /// The decoded entry `layers/<file>` (+ `suffix`), if the archive has it.
    fn entry(&mut self, file: &str, suffix: &str, cap: u64) -> Option<Vec<u8>> {
        let key = format!("layers/{file}{suffix}");
        let (i, real) = self.files.get(&key)?.clone();
        self.zip.read_at(i, &real, cap).ok()
    }

    fn paint(&mut self, id: LayerId, n: Node, name: &str) {
        let Some(file) = attr(n, "filename").map(str::to_string) else {
            self.notes.add(format!(
                "Layer \"{name}\" has no data file and was left empty"
            ));
            return;
        };
        let model = match attr(n, "colorspacename") {
            None => self.image_model,
            Some(cs) => match Model::of(cs) {
                Some(m) => m,
                None => {
                    self.skip("layer(s) in a colour model other than RGB 8/16 bit");
                    return;
                }
            },
        };
        let Some(data) = self.entry(&file, "", MAX_ENTRY) else {
            self.notes.add(format!(
                "The data of layer \"{name}\" is missing or damaged; the layer was left empty"
            ));
            return;
        };
        let (ox, oy) = (int_attr(n, "x"), int_attr(n, "y"));
        let canvas = self.doc.canvas_size();
        let (cw, ch) = (i64::from(canvas.0), i64::from(canvas.1));
        let default = self
            .entry(&file, ".defaultpixel", 64)
            .and_then(|d| default_pixel(&d, model));
        // The tiles tell how far the layer reaches; the buffer covers the canvas part of it
        // (all of it when the layer has a visible default pixel).
        let rect = if default.is_some() {
            Some((0, 0, cw, ch))
        } else {
            extent(&data, model.pixel_size())
                .map(|(x0, y0, x1, y1)| (x0 + ox, y0 + oy, x1 + ox, y1 + oy))
        };
        let Some(rect) = rect else {
            return;
        };
        let Some(mut buf) = LayerBuf::new(canvas, rect, self.deep) else {
            return;
        };
        if let Some(px) = &default {
            buf.fill(px);
        }
        let mut budget = self.budget;
        let result = decode_tiles(&data, model, &mut budget, |x, y, tw, th, tile| {
            let (left, top) = (ox.saturating_add(x), oy.saturating_add(y));
            if buf.wants(left, top, tw as i64, th as i64) {
                buf.put(left, top, tw, th, &tile);
            }
        });
        self.budget = budget;
        if buf.cut {
            self.cut = true;
        }
        match result {
            Ok(bad) => {
                self.bad_tiles += bad;
                self.read_ok += 1;
            }
            Err(why) => {
                self.notes.add(format!(
                    "The data of layer \"{name}\" could not be read ({why}); the layer was left empty"
                ));
                return;
            }
        }
        self.apply_profile(&file, &mut buf);
        buf.finish(&mut self.doc, id);
    }

    fn apply_profile(&mut self, file: &str, buf: &mut LayerBuf) {
        let Some(icc) = self
            .entry(file, ".icc", 16 << 20)
            .or_else(|| self.image_icc.clone())
        else {
            return;
        };
        let key = (icc.len(), fnv(&icc));
        let profile = self
            .profiles
            .entry(key)
            .or_insert_with(|| SourceProfile::parse(&icc).ok());
        let Some(p) = profile.as_ref() else {
            return;
        };
        let failed = std::cell::Cell::new(false);
        buf.convert(
            |d| match p.convert_to_srgb(d) {
                Ok(c) => c,
                Err(_) => {
                    failed.set(true);
                    false
                }
            },
            |d| match p.convert_to_srgb16(d) {
                Ok(c) => c,
                Err(_) => {
                    failed.set(true);
                    false
                }
            },
        );
        if failed.get() {
            self.profile_failed = true;
        }
    }

    /// The first transparency mask of `n` becomes the layer's mask.
    fn masks(&mut self, id: LayerId, n: Node) {
        let Some(list) = n
            .children()
            .find(|c| c.is_element() && c.tag_name().name() == "masks")
        else {
            return;
        };
        let mut used = false;
        for m in list
            .children()
            .filter(|c| c.is_element() && c.tag_name().name() == "mask")
        {
            if attr(m, "nodetype") != Some("transparencymask") {
                self.skip("mask(s) other than transparency masks");
                continue;
            }
            if used {
                self.skip("extra mask(s) on a layer that already has one");
                continue;
            }
            let Some(file) = attr(m, "filename").map(str::to_string) else {
                continue;
            };
            let Some(data) = self.entry(&file, "", MAX_ENTRY) else {
                self.skip("mask(s) whose data is missing");
                continue;
            };
            let default = self
                .entry(&file, ".defaultpixel", 16)
                .and_then(|d| d.first().copied())
                .unwrap_or(255);
            let (cw, chh) = self.doc.canvas_size();
            let mut mask = if default >= 128 {
                LayerMask::reveal_all(cw, chh)
            } else {
                LayerMask::hide_all(cw, chh)
            };
            let (ox, oy) = (int_attr(m, "x"), int_attr(m, "y"));
            let mut budget = self.budget;
            let r = decode_mask_tiles(&data, &mut budget, |x, y, tw, th, vals| {
                put_mask(
                    &mut mask,
                    (cw, chh),
                    ox.saturating_add(x),
                    oy.saturating_add(y),
                    tw,
                    th,
                    &vals,
                );
            });
            self.budget = budget;
            if r.is_err() {
                self.skip("mask(s) that could not be decoded");
                continue;
            }
            used = true;
            let on = !attr(m, "visible").is_some_and(|v| v.trim() == "0");
            if self.doc.set_mask(id, Some(mask)).is_ok()
                && let Some(l) = self.doc.layer_mut(id)
            {
                l.mask_enabled = on;
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Tile data
// ---------------------------------------------------------------------------------------------

struct Header {
    tw: usize,
    th: usize,
    ps: usize,
    count: usize,
    body: usize,
}

fn read_line(data: &[u8], at: usize) -> Option<(&str, usize)> {
    let rest = data.get(at..)?;
    let end = rest.iter().take(128).position(|b| *b == b'\n')?;
    let line = std::str::from_utf8(&rest[..end]).ok()?;
    Some((line.trim_end_matches('\r'), at + end + 1))
}

fn header(data: &[u8]) -> Result<Header, String> {
    let (mut tw, mut th, mut ps, mut count) = (None, None, None, None);
    let mut at = 0usize;
    for _ in 0..16 {
        let (line, next) = read_line(data, at).ok_or("the data header is damaged")?;
        at = next;
        let (key, value) = line.split_once(' ').unwrap_or((line, ""));
        let num = value.trim().parse::<usize>().ok();
        match key {
            "VERSION" => {
                if num != Some(2) {
                    return Err("the data format version is not known".into());
                }
            }
            "TILEWIDTH" => tw = num,
            "TILEHEIGHT" => th = num,
            "PIXELSIZE" => ps = num,
            "DATA" => {
                count = num;
                break;
            }
            _ => {}
        }
    }
    let (Some(tw), Some(th), Some(ps), Some(count)) = (tw, th, ps, count) else {
        return Err("the data header is incomplete".into());
    };
    if tw == 0 || th == 0 || tw > MAX_TILE_SIDE || th > MAX_TILE_SIDE || ps == 0 || ps > 16 {
        return Err("the tile size is out of range".into());
    }
    Ok(Header {
        tw,
        th,
        ps,
        count,
        body: at,
    })
}

/// Visits every tile entry of the data: `f(x, y, compression, block)`. Returns the header.
fn scan<'d>(
    data: &'d [u8],
    want_ps: usize,
    mut f: impl FnMut(i64, i64, &'d str, &'d [u8]) -> Result<(), String>,
) -> Result<Header, String> {
    let h = header(data)?;
    if h.ps != want_ps {
        return Err(format!(
            "the pixel size {} does not match the colour model",
            h.ps
        ));
    }
    let mut at = h.body;
    for _ in 0..h.count {
        let (line, next) = read_line(data, at).ok_or("a tile header is damaged")?;
        at = next;
        let mut p = line.split(',');
        let (Some(x), Some(y), Some(comp), Some(size)) = (p.next(), p.next(), p.next(), p.next())
        else {
            return Err("a tile header is damaged".into());
        };
        let (Ok(x), Ok(y), Ok(size)) = (
            x.trim().parse::<i64>(),
            y.trim().parse::<i64>(),
            size.trim().parse::<usize>(),
        ) else {
            return Err("a tile header is damaged".into());
        };
        if x.unsigned_abs() > 1 << 31 || y.unsigned_abs() > 1 << 31 {
            return Err("a tile lies at an absurd place".into());
        }
        let end = at.checked_add(size).ok_or("a tile is too long")?;
        let blk = data.get(at..end).ok_or("the data ends inside a tile")?;
        at = end;
        f(x, y, comp, blk)?;
    }
    Ok(h)
}

/// The rectangle (layer coordinates) the stored tiles cover; `None` for a layer without tiles
/// or with damaged headers.
fn extent(data: &[u8], want_ps: usize) -> Option<(i64, i64, i64, i64)> {
    let mut r: Option<(i64, i64, i64, i64)> = None;
    let h = scan(data, want_ps, |x, y, _, _| {
        r = Some(match r {
            None => (x, y, x, y),
            Some((a, b, c, d)) => (a.min(x), b.min(y), c.max(x), d.max(y)),
        });
        Ok(())
    })
    .ok()?;
    r.map(|(a, b, c, d)| (a, b, c + h.tw as i64, d + h.th as i64))
}

/// Walks the tiles. `tile(x, y, w, h, raw)` gets the tile position (layer coordinates) and the
/// uncompressed planar bytes. A tile whose bytes are damaged is counted, not fatal.
fn walk(
    data: &[u8],
    want_ps: usize,
    budget: &mut u64,
    mut tile: impl FnMut(i64, i64, usize, usize, &[u8]),
) -> Result<usize, String> {
    let mut bad = 0usize;
    // The header is read once before the walk to size the buffers.
    let h = header(data)?;
    let expect = h.tw * h.th * h.ps;
    let px = (h.tw * h.th) as u64;
    scan(data, want_ps, |x, y, comp, blk| {
        if *budget < px {
            return Err("the layer data holds too many pixels".into());
        }
        *budget -= px;
        let raw = if comp.trim() == "NONE" && blk.len() == expect {
            Some(blk.to_vec())
        } else {
            match blk.split_first() {
                Some((1, rest)) => lzf::decompress(rest, expect),
                Some((0, rest)) if rest.len() == expect => Some(rest.to_vec()),
                _ => None,
            }
        };
        match raw {
            Some(raw) => tile(x, y, h.tw, h.th, &raw),
            None => bad += 1,
        }
        Ok(())
    })?;
    Ok(bad)
}

/// Decodes the colour tiles of a paint layer; `put(x, y, w, h, tile)` gets each in layer
/// coordinates. Returns the number of damaged tiles.
fn decode_tiles(
    data: &[u8],
    model: Model,
    budget: &mut u64,
    mut put: impl FnMut(i64, i64, usize, usize, Tile),
) -> Result<usize, String> {
    walk(data, model.pixel_size(), budget, |x, y, tw, th, raw| {
        put(x, y, tw, th, planar(raw, tw * th, model));
    })
}

fn decode_mask_tiles(
    data: &[u8],
    budget: &mut u64,
    mut put: impl FnMut(i64, i64, usize, usize, Vec<u8>),
) -> Result<usize, String> {
    walk(data, 1, budget, |x, y, tw, th, raw| {
        put(x, y, tw, th, raw.to_vec());
    })
}

/// Planar blue/green/red/alpha planes to interleaved RGBA.
fn planar(raw: &[u8], n: usize, model: Model) -> Tile {
    match model {
        Model::Rgba8 => {
            let mut out = Vec::with_capacity(n * 4);
            for k in 0..n {
                out.extend_from_slice(&[raw[2 * n + k], raw[n + k], raw[k], raw[3 * n + k]]);
            }
            Tile::U8(out)
        }
        Model::Rgba16 => {
            let word = |plane: usize, k: usize| {
                let o = (plane * n + k) * 2;
                u16::from_le_bytes([raw[o], raw[o + 1]])
            };
            let mut out = Vec::with_capacity(n * 4);
            for k in 0..n {
                out.extend_from_slice(&[word(2, k), word(1, k), word(0, k), word(3, k)]);
            }
            Tile::U16(out)
        }
    }
}

/// The pixel a layer shows where it stores no tile (stored blue, green, red, alpha), when it is
/// not fully transparent.
fn default_pixel(d: &[u8], model: Model) -> Option<Tile> {
    match model {
        Model::Rgba8 if d.len() >= 4 && d[3] != 0 => Some(Tile::U8(vec![d[2], d[1], d[0], d[3]])),
        Model::Rgba16 if d.len() >= 8 => {
            let w = |i: usize| u16::from_le_bytes([d[2 * i], d[2 * i + 1]]);
            (w(3) != 0).then(|| Tile::U16(vec![w(2), w(1), w(0), w(3)]))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests;
