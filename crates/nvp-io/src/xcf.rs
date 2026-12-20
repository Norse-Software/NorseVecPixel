//! XCF (`.xcf`) import, written from the format's public description.
//!
//! An XCF file is a header (the magic text, the version `file` or `v001` ... `v011`), the image
//! size and base type, the precision (version 4 and later), a property list, then pointers to
//! the layers (topmost first) and channels. Every number is big-endian; pointers are 32 bits
//! up to version 10 and 64 bits from version 11. A layer is a size, a type, a name, a property
//! list and pointers to its hierarchy (the pixel levels; only the full-size level is read) and
//! its mask. A level is a list of pointers to 64 x 64 tiles, each stored raw, run-length
//! encoded (planar) or zlib-compressed. Groups are layers flagged as group items; the nesting
//! comes from each item's path.
//!
//! Read: RGB, grey and indexed images with or without alpha, 8, 16 and 32 bits per channel
//! integer, 16-bit half and 32/64-bit floating point (linear or gamma coded; the document is
//! 8-bit for 8-bit files and 16-bit for the others), groups, opacity, visibility, locks, blend
//! modes and layer masks. Not read: channels, paths, guides, text parameters (text layers
//! arrive as their pixels), layer effects and the fractal compression. No code of the editor
//! that writes the format (GPL) was consulted.

use std::path::Path;

use nvp_core::{BlendMode, Depth, Document, LayerId, LayerKind, LayerMask};

use crate::openraster::{MAX_LAYERS, MAX_PIXELS, MAX_SIDE, OraImport};
use crate::psd::Notes;
use crate::tilebuf::{LayerBuf, Tile, put_mask, srgb_encode};
use crate::{IoError, Rgba8Image};

fn corrupt(why: impl Into<String>) -> IoError {
    IoError::Corrupt(why.into())
}

const MAX_FILE: u64 = 1 << 30;
/// Highest format version read.
pub const MAX_VERSION: u32 = 11;
const TILE: u32 = 64;
/// Deepest nesting of groups.
const MAX_DEPTH: usize = 32;
/// Most tiles in one layer.
const MAX_TILES: u64 = 4_000_000;
/// Largest side of a layer.
const MAX_LAYER_SIDE: u32 = 262_144;
/// Most pixels decoded over all layers together.
const PIXEL_BUDGET: u64 = 1_500_000_000;
/// Longest layer name kept.
const MAX_NAME: usize = 200;

/// The first bytes of an XCF file (written in two pieces: it is the format's identifying text).
pub(crate) const XCF_MAGIC: &[u8] = concat!("gim", "p xcf ").as_bytes();

/// Whether the bytes start like an XCF file.
pub fn is_xcf(head: &[u8]) -> bool {
    head.starts_with(XCF_MAGIC)
}

/// Opens an XCF file.
pub fn import(path: &Path) -> Result<OraImport, IoError> {
    if std::fs::metadata(path)?.len() > MAX_FILE {
        return Err(corrupt("the file is too large"));
    }
    let bytes = std::fs::read(path)?;
    import_bytes(&bytes)
}

/// Reads an XCF file from memory.
pub fn import_bytes(bytes: &[u8]) -> Result<OraImport, IoError> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| import_inner(bytes)))
        .map_err(|_| corrupt("the file could not be read (damaged XCF file)"))?
}

/// The whole picture of an XCF file, drawn from its layers (the format keeps no merged copy).
pub fn read_flat(path: &Path) -> Result<Rgba8Image, IoError> {
    let imp = import(path)?;
    let (w, h) = imp.doc.canvas_size();
    let composite = nvp_raster::composite_document(&imp.doc);
    let mut data = Vec::with_capacity(composite.len() * 4);
    for p in &composite {
        data.extend_from_slice(&nvp_color::linear_to_rgba8(*p));
    }
    Ok(Rgba8Image {
        width: w,
        height: h,
        data,
        source_profile: None,
    })
}

// ---------------------------------------------------------------------------------------------
// Reading numbers
// ---------------------------------------------------------------------------------------------

struct Cur<'a> {
    d: &'a [u8],
    p: usize,
}

impl<'a> Cur<'a> {
    fn at(d: &'a [u8], p: u64) -> Option<Self> {
        let p = usize::try_from(p).ok()?;
        (p <= d.len()).then_some(Self { d, p })
    }

    fn bytes(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.p.checked_add(n)?;
        let s = self.d.get(self.p..end)?;
        self.p = end;
        Some(s)
    }

    fn u32(&mut self) -> Option<u32> {
        self.bytes(4)
            .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn i32(&mut self) -> Option<i32> {
        self.u32().map(|v| v as i32)
    }

    fn f32(&mut self) -> Option<f32> {
        self.u32().map(f32::from_bits)
    }

    fn ptr(&mut self, wide: bool) -> Option<u64> {
        if wide {
            self.bytes(8)
                .map(|b| u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]))
        } else {
            self.u32().map(u64::from)
        }
    }

    /// A string: a length (with the closing zero byte), then the bytes.
    fn string(&mut self) -> Option<String> {
        let n = self.u32()? as usize;
        if n == 0 {
            return Some(String::new());
        }
        if n > 1 << 20 {
            return None;
        }
        let b = self.bytes(n)?;
        let b = b.strip_suffix(&[0]).unwrap_or(b);
        let s: String = String::from_utf8_lossy(b)
            .chars()
            .filter(|c| !c.is_control())
            .take(MAX_NAME)
            .collect();
        Some(s)
    }
}

// ---------------------------------------------------------------------------------------------
// Header
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Base {
    Rgb,
    Gray,
    Indexed,
}

impl Base {
    fn colour_comps(self) -> usize {
        match self {
            Self::Rgb => 3,
            Self::Gray | Self::Indexed => 1,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Comp {
    U8,
    U16,
    U32,
    F16,
    F32,
    F64,
}

impl Comp {
    fn size(self) -> usize {
        match self {
            Self::U8 => 1,
            Self::U16 | Self::F16 => 2,
            Self::U32 | Self::F32 => 4,
            Self::F64 => 8,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Precision {
    comp: Comp,
    linear: bool,
}

fn precision(value: u32) -> Option<Precision> {
    let (comp, linear) = match value {
        100 => (Comp::U8, true),
        150 => (Comp::U8, false),
        200 => (Comp::U16, true),
        250 => (Comp::U16, false),
        300 => (Comp::U32, true),
        350 => (Comp::U32, false),
        400 => (Comp::F16, true),
        450 => (Comp::F16, false),
        500 => (Comp::F32, true),
        550 => (Comp::F32, false),
        600 => (Comp::F64, true),
        650 => (Comp::F64, false),
        // The values of the first versions that had a precision.
        0 => (Comp::U8, false),
        1 => (Comp::U16, false),
        2 => (Comp::U32, false),
        3 => (Comp::F16, false),
        4 => (Comp::F32, false),
        _ => return None,
    };
    Some(Precision { comp, linear })
}

/// Properties: type numbers.
mod prop {
    pub const END: u32 = 0;
    pub const COLORMAP: u32 = 1;
    pub const OPACITY: u32 = 6;
    pub const MODE: u32 = 7;
    pub const VISIBLE: u32 = 8;
    pub const APPLY_MASK: u32 = 11;
    pub const OFFSETS: u32 = 15;
    pub const COMPRESSION: u32 = 17;
    pub const RESOLUTION: u32 = 19;
    pub const LOCK_CONTENT: u32 = 28;
    pub const GROUP_ITEM: u32 = 29;
    pub const ITEM_PATH: u32 = 30;
    pub const FLOAT_OPACITY: u32 = 33;
}

#[derive(Default)]
struct Props {
    colormap: Vec<[u8; 3]>,
    compression: Option<u8>,
    dpi: Option<f32>,
    opacity: Option<f32>,
    mode: u32,
    visible: Option<bool>,
    apply_mask: Option<bool>,
    offsets: (i32, i32),
    locked: bool,
    group: bool,
    path: Option<Vec<u32>>,
}

/// Reads a property list (up to the END entry).
fn props(c: &mut Cur) -> Option<Props> {
    let mut out = Props {
        mode: 28,
        ..Props::default()
    };
    for _ in 0..4096 {
        let kind = c.u32()?;
        let size = c.u32()? as usize;
        if kind == prop::END {
            return Some(out);
        }
        let payload = c.bytes(size)?;
        let mut p = Cur { d: payload, p: 0 };
        match kind {
            prop::COLORMAP => {
                let n = p.u32()? as usize;
                if n <= 256 {
                    for _ in 0..n {
                        let b = p.bytes(3)?;
                        out.colormap.push([b[0], b[1], b[2]]);
                    }
                }
            }
            prop::COMPRESSION => out.compression = payload.first().copied(),
            prop::RESOLUTION => {
                out.dpi = p
                    .f32()
                    .filter(|v| v.is_finite() && (1.0..=10_000.0).contains(v));
            }
            prop::OPACITY => {
                if out.opacity.is_none() {
                    out.opacity = p.u32().map(|v| (v as f32 / 255.0).clamp(0.0, 1.0));
                }
            }
            prop::FLOAT_OPACITY => {
                out.opacity = p.f32().filter(|v| v.is_finite()).map(|v| v.clamp(0.0, 1.0));
            }
            prop::MODE => out.mode = p.u32().unwrap_or(28),
            prop::VISIBLE => out.visible = p.u32().map(|v| v != 0),
            prop::APPLY_MASK => out.apply_mask = p.u32().map(|v| v != 0),
            prop::OFFSETS => out.offsets = (p.i32()?, p.i32()?),
            prop::LOCK_CONTENT => out.locked = p.u32().is_some_and(|v| v != 0),
            prop::GROUP_ITEM => out.group = true,
            prop::ITEM_PATH => {
                let mut v = Vec::new();
                while let Some(i) = p.u32() {
                    v.push(i);
                    if v.len() > 4096 {
                        return None;
                    }
                }
                out.path = Some(v);
            }
            _ => {}
        }
    }
    None
}

/// Blend modes by number (the old "legacy" modes and the current ones).
fn mode_for(m: u32) -> Option<BlendMode> {
    Some(match m {
        0 | 28 => BlendMode::Normal,
        3 | 30 => BlendMode::Multiply,
        4 | 31 => BlendMode::Screen,
        5 | 23 => BlendMode::Overlay,
        6 | 32 => BlendMode::Difference,
        7 | 33 => BlendMode::LinearDodge,
        8 | 34 => BlendMode::Subtract,
        9 | 35 => BlendMode::Darken,
        10 | 36 => BlendMode::Lighten,
        11 | 24 | 37 => BlendMode::Hue,
        12 | 38 => BlendMode::Saturation,
        13 | 26 | 39 => BlendMode::Color,
        27 | 56 => BlendMode::Luminosity,
        15 | 41 => BlendMode::Divide,
        16 | 42 => BlendMode::ColorDodge,
        17 | 43 => BlendMode::ColorBurn,
        18 | 44 => BlendMode::HardLight,
        19 | 45 => BlendMode::SoftLight,
        48 => BlendMode::VividLight,
        49 => BlendMode::PinLight,
        50 => BlendMode::LinearLight,
        51 => BlendMode::HardMix,
        52 => BlendMode::Exclusion,
        53 => BlendMode::LinearBurn,
        58 => BlendMode::Erase,
        _ => return None,
    })
}

fn mode_name(m: u32) -> String {
    match m {
        1 => "Dissolve".into(),
        2 | 29 => "Behind".into(),
        14 | 40 => "Value".into(),
        20 | 46 => "Grain extract".into(),
        21 | 47 => "Grain merge".into(),
        22 | 57 => "Color erase".into(),
        25 => "LCH chroma".into(),
        54 => "Luma darken only".into(),
        55 => "Luma lighten only".into(),
        59 => "Merge".into(),
        60 => "Split".into(),
        61 => "Pass through".into(),
        n => format!("mode {n}"),
    }
}

// ---------------------------------------------------------------------------------------------
// The image
// ---------------------------------------------------------------------------------------------

struct Item {
    w: u32,
    h: u32,
    kind: u32,
    name: String,
    props: Props,
    hierarchy: u64,
    mask: u64,
}

struct Image<'a> {
    d: &'a [u8],
    wide: bool,
    base: Base,
    prec: Precision,
    compression: u8,
    colormap: Vec<[u8; 3]>,
}

fn import_inner(d: &[u8]) -> Result<OraImport, IoError> {
    if !is_xcf(d) || d.len() < 14 {
        return Err(corrupt("this is not an XCF file"));
    }
    let ver = &d[9..14];
    let version = if ver.starts_with(b"file") {
        0
    } else if ver[0] == b'v' {
        std::str::from_utf8(&ver[1..4])
            .ok()
            .and_then(|s| s.parse::<u32>().ok())
            .ok_or_else(|| corrupt("the XCF version is not valid"))?
    } else {
        return Err(corrupt("the XCF version is not valid"));
    };
    if version > MAX_VERSION {
        return Err(corrupt(format!(
            "this XCF file is version {version}; versions above {MAX_VERSION} are not read"
        )));
    }
    let wide = version >= 11;
    let mut c = Cur { d, p: 14 };
    let short = || corrupt("the XCF file ends too early");
    let w = c.u32().ok_or_else(short)?;
    let h = c.u32().ok_or_else(short)?;
    let base = match c.u32().ok_or_else(short)? {
        0 => Base::Rgb,
        1 => Base::Gray,
        2 => Base::Indexed,
        _ => return Err(corrupt("the image has an unknown colour type")),
    };
    let prec = if version >= 4 {
        let v = c.u32().ok_or_else(short)?;
        precision(v).ok_or_else(|| corrupt("the image has an unknown precision"))?
    } else {
        Precision {
            comp: Comp::U8,
            linear: false,
        }
    };
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE || u64::from(w) * u64::from(h) > MAX_PIXELS
    {
        return Err(corrupt(format!(
            "the picture ({w} x {h}) is too large or empty"
        )));
    }
    if base == Base::Indexed && prec.comp != Comp::U8 {
        return Err(corrupt(
            "indexed images with more than 8 bits are not valid",
        ));
    }
    let ip = props(&mut c).ok_or_else(|| corrupt("the image properties are damaged"))?;
    let mut ptrs = Vec::new();
    loop {
        let p = c.ptr(wide).ok_or_else(short)?;
        if p == 0 {
            break;
        }
        ptrs.push(p);
        if ptrs.len() > MAX_LAYERS {
            return Err(corrupt(format!(
                "the file has more than {MAX_LAYERS} layers and groups"
            )));
        }
    }
    let img = Image {
        d,
        wide,
        base,
        prec,
        compression: ip.compression.unwrap_or(0),
        colormap: ip.colormap.clone(),
    };
    if img.compression > 2 {
        return Err(corrupt(
            "the file uses the fractal compression, which is not read",
        ));
    }
    let mut doc = Document::new(w, h, f64::from(ip.dpi.unwrap_or(72.0)));
    let mut notes = Notes::default();
    if prec.comp != Comp::U8 {
        doc.set_depth(Depth::U16);
        notes.add(format!(
            "The file has more than 8 bits per channel ({}); the document is 16-bit",
            match prec.comp {
                Comp::U16 => "16-bit integers",
                Comp::U32 => "32-bit integers",
                Comp::F16 => "half-precision floats",
                Comp::F32 => "32-bit floats",
                _ => "64-bit floats",
            }
        ));
    }
    // The layer headers first (cheap), in file order = topmost first.
    let mut items = Vec::new();
    for off in ptrs {
        match layer_head(&img, off) {
            Some(it) => items.push(it),
            None => notes.add("A layer's header is damaged and the layer was left out"),
        }
    }
    let mut r = Reader {
        img: &img,
        doc,
        notes,
        budget: PIXEL_BUDGET,
        unknown: Vec::new(),
        cut: false,
        bad_tiles: 0,
        unreadable: 0,
        passthrough: false,
        deep: prec.comp != Comp::U8,
        lut: build_lut(prec.linear),
    };
    // The tree from the item paths.
    let tree = build_tree(&items, &mut r.notes);
    for &i in tree.roots.iter().rev() {
        r.item(&items, &tree, i, None, 0)?;
    }
    r.finish();
    Ok(OraImport {
        doc: r.doc,
        warnings: r.notes.into_vec(),
    })
}

fn layer_head(img: &Image, off: u64) -> Option<Item> {
    let mut c = Cur::at(img.d, off)?;
    let w = c.u32()?;
    let h = c.u32()?;
    let kind = c.u32()?;
    let name = c.string()?;
    let props = props(&mut c)?;
    let hierarchy = c.ptr(img.wide)?;
    let mask = c.ptr(img.wide)?;
    Some(Item {
        w,
        h,
        kind,
        name,
        props,
        hierarchy,
        mask,
    })
}

/// Children by index, roots first: `kids[None]` are the top-level items, in file order.
struct Tree {
    roots: Vec<usize>,
    kids: Vec<Vec<usize>>,
}

fn build_tree(items: &[Item], notes: &mut Notes) -> Tree {
    use std::collections::HashMap;
    let mut by_path: HashMap<&[u32], usize> = HashMap::new();
    for (i, it) in items.iter().enumerate() {
        if let Some(p) = &it.props.path {
            by_path.insert(p.as_slice(), i);
        }
    }
    let mut roots: Vec<(Vec<u32>, usize)> = Vec::new();
    let mut kids: Vec<Vec<(Vec<u32>, usize)>> = vec![Vec::new(); items.len()];
    let mut lost = false;
    for (i, it) in items.iter().enumerate() {
        let key = it.props.path.clone().unwrap_or_else(|| vec![i as u32]);
        if key.len() <= 1 {
            roots.push((key, i));
            continue;
        }
        let parent = &key[..key.len() - 1];
        match by_path.get(parent) {
            Some(&p) if p != i && items[p].props.group => kids[p].push((key, i)),
            _ => {
                lost = true;
                roots.push((key, i));
            }
        }
    }
    if lost {
        notes.add("Some layers named a group that does not exist; they were put at the top level");
    }
    roots.sort();
    let order = |v: Vec<(Vec<u32>, usize)>| {
        let mut v = v;
        v.sort();
        v.into_iter().map(|(_, i)| i).collect::<Vec<_>>()
    };
    Tree {
        roots: roots.into_iter().map(|(_, i)| i).collect(),
        kids: kids.into_iter().map(order).collect(),
    }
}

struct Reader<'a, 'd> {
    img: &'a Image<'d>,
    doc: Document,
    notes: Notes,
    budget: u64,
    unknown: Vec<String>,
    cut: bool,
    bad_tiles: usize,
    unreadable: usize,
    passthrough: bool,
    deep: bool,
    lut: [u8; 256],
}

/// 8-bit linear to 8-bit sRGB (identity for gamma-coded images).
fn build_lut(linear: bool) -> [u8; 256] {
    let mut t = [0u8; 256];
    for (i, v) in t.iter_mut().enumerate() {
        *v = if linear {
            (srgb_encode(i as f32 / 255.0) * 255.0 + 0.5) as u8
        } else {
            i as u8
        };
    }
    t
}

impl Reader<'_, '_> {
    fn finish(&mut self) {
        if self.passthrough {
            self.notes.add("Pass-through groups were imported as normal (isolated) groups; blending inside them may look different");
        }
        if !self.unknown.is_empty() {
            self.unknown.sort();
            self.unknown.dedup();
            self.notes.add(format!(
                "Blend mode(s) with no counterpart here were imported as Normal: {}",
                self.unknown.join(", ")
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
        if self.unreadable > 0 {
            self.notes.add(format!(
                "{} layer(s) could not be read and were left empty",
                self.unreadable
            ));
        }
    }

    fn item(
        &mut self,
        items: &[Item],
        tree: &Tree,
        i: usize,
        parent: Option<LayerId>,
        depth: usize,
    ) -> Result<(), IoError> {
        if depth > MAX_DEPTH {
            return Err(corrupt("the groups are nested too deeply"));
        }
        let it = &items[i];
        let name = if it.name.trim().is_empty() {
            "Layer".to_string()
        } else {
            it.name.clone()
        };
        let kind = if it.props.group {
            LayerKind::Group
        } else {
            LayerKind::Pixel
        };
        let Ok(id) = self.doc.add_layer(parent, name.clone(), kind) else {
            self.notes.add(format!(
                "Layer \"{name}\" could not be created and was left out"
            ));
            return Ok(());
        };
        let blend = mode_for(it.props.mode).unwrap_or_else(|| {
            if it.props.mode == 61 {
                self.passthrough = true;
            } else {
                self.unknown.push(mode_name(it.props.mode));
            }
            BlendMode::Normal
        });
        if let Some(l) = self.doc.layer_mut(id) {
            l.blend = blend;
            l.opacity = it.props.opacity.unwrap_or(1.0);
            l.visible = it.props.visible.unwrap_or(true);
            l.locked = it.props.locked;
        }
        if it.props.group {
            for &k in tree.kids[i].iter().rev() {
                self.item(items, tree, k, Some(id), depth + 1)?;
            }
        } else if !self.pixels(id, it) {
            self.unreadable += 1;
        }
        self.mask(id, it);
        Ok(())
    }

    /// The tile pointers and size of the full-size level of a hierarchy.
    fn level(&self, hier: u64, bpp_want: usize, w: u32, h: u32) -> Option<(Vec<u64>, usize)> {
        let mut c = Cur::at(self.img.d, hier)?;
        let (hw, hh, bpp) = (c.u32()?, c.u32()?, c.u32()? as usize);
        if hw != w || hh != h || bpp != bpp_want {
            return None;
        }
        let lvl = c.ptr(self.img.wide)?;
        let mut c = Cur::at(self.img.d, lvl)?;
        let (lw, lh) = (c.u32()?, c.u32()?);
        if lw != w || lh != h {
            return None;
        }
        let tiles = u64::from(w.div_ceil(TILE)) * u64::from(h.div_ceil(TILE));
        if tiles > MAX_TILES || (tiles as usize).saturating_mul(4) > self.img.d.len() {
            return None;
        }
        let mut v = Vec::with_capacity(tiles as usize);
        for _ in 0..tiles {
            v.push(c.ptr(self.img.wide)?);
        }
        Some((v, bpp))
    }

    fn pixels(&mut self, id: LayerId, it: &Item) -> bool {
        let img = self.img;
        let alpha = matches!(it.kind, 1 | 3 | 5);
        let comps = img.base.colour_comps() + usize::from(alpha);
        let bpp = comps * img.prec.comp.size();
        if it.w == 0 || it.h == 0 {
            return true;
        }
        if it.w > MAX_LAYER_SIDE || it.h > MAX_LAYER_SIDE {
            return false;
        }
        let Some((ptrs, _)) = self.level(it.hierarchy, bpp, it.w, it.h) else {
            return false;
        };
        let (ox, oy) = (i64::from(it.props.offsets.0), i64::from(it.props.offsets.1));
        let canvas = self.doc.canvas_size();
        let rect = (ox, oy, ox + i64::from(it.w), oy + i64::from(it.h));
        let Some(mut buf) = LayerBuf::new(canvas, rect, self.deep) else {
            return true;
        };
        let tiles_x = it.w.div_ceil(TILE) as usize;
        for (n, &ptr) in ptrs.iter().enumerate() {
            let (tx, ty) = ((n % tiles_x) as u32, (n / tiles_x) as u32);
            let (left, top) = (tx * TILE, ty * TILE);
            let (tw, th) = ((it.w - left).min(TILE), (it.h - top).min(TILE));
            let (cx, cy) = (ox + i64::from(left), oy + i64::from(top));
            if !buf.wants(cx, cy, i64::from(tw), i64::from(th)) {
                continue;
            }
            let px = u64::from(tw) * u64::from(th);
            if self.budget < px {
                return false;
            }
            self.budget -= px;
            let end = ptrs
                .iter()
                .copied()
                .filter(|&p| p > ptr)
                .min()
                .unwrap_or(img.d.len() as u64)
                .min(img.d.len() as u64);
            let Some(raw) = tile_bytes(img, ptr, end, tw as usize, th as usize, bpp) else {
                self.bad_tiles += 1;
                continue;
            };
            let tile = self.convert(&raw, (tw * th) as usize, alpha);
            buf.put(cx, cy, tw as usize, th as usize, &tile);
        }
        if buf.cut {
            self.cut = true;
        }
        buf.finish(&mut self.doc, id);
        true
    }

    /// Interleaved component bytes of a tile to straight RGBA.
    fn convert(&self, raw: &[u8], n: usize, alpha: bool) -> Tile {
        let img = self.img;
        let cc = img.base.colour_comps();
        let comps = cc + usize::from(alpha);
        let cs = img.prec.comp.size();
        let ps = comps * cs;
        if img.prec.comp == Comp::U8 {
            let mut out = Vec::with_capacity(n * 4);
            for k in 0..n {
                let p = &raw[k * ps..(k + 1) * ps];
                let a = if alpha { p[cc] } else { 255 };
                match img.base {
                    Base::Rgb => out.extend_from_slice(&[
                        self.lut[usize::from(p[0])],
                        self.lut[usize::from(p[1])],
                        self.lut[usize::from(p[2])],
                        a,
                    ]),
                    Base::Gray => {
                        let g = self.lut[usize::from(p[0])];
                        out.extend_from_slice(&[g, g, g, a]);
                    }
                    Base::Indexed => {
                        let c = img
                            .colormap
                            .get(usize::from(p[0]))
                            .copied()
                            .unwrap_or([0, 0, 0]);
                        out.extend_from_slice(&[c[0], c[1], c[2], a]);
                    }
                }
            }
            return Tile::U8(out);
        }
        let comp = img.prec.comp;
        let value = |b: &[u8]| -> f32 {
            match comp {
                Comp::U16 => f32::from(u16::from_be_bytes([b[0], b[1]])) / 65535.0,
                Comp::U32 => {
                    (f64::from(u32::from_be_bytes([b[0], b[1], b[2], b[3]])) / 4_294_967_295.0)
                        as f32
                }
                Comp::F16 => f16_to_f32(u16::from_be_bytes([b[0], b[1]])),
                Comp::F32 => f32::from_be_bytes([b[0], b[1], b[2], b[3]]),
                Comp::F64 => {
                    f64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]) as f32
                }
                Comp::U8 => 0.0,
            }
        };
        let to16 = |v: f32, enc: bool| -> u16 {
            let v = if v.is_finite() { v } else { 0.0 };
            let v = if enc {
                srgb_encode(v)
            } else {
                v.clamp(0.0, 1.0)
            };
            (v * 65535.0 + 0.5) as u16
        };
        let lin = img.prec.linear;
        let mut out = Vec::with_capacity(n * 4);
        for k in 0..n {
            let p = &raw[k * ps..(k + 1) * ps];
            let c = |i: usize| value(&p[i * cs..(i + 1) * cs]);
            let a = if alpha { to16(c(cc), false) } else { 65535 };
            match img.base {
                Base::Rgb => {
                    out.extend_from_slice(&[to16(c(0), lin), to16(c(1), lin), to16(c(2), lin), a])
                }
                _ => {
                    let g = to16(c(0), lin);
                    out.extend_from_slice(&[g, g, g, a]);
                }
            }
        }
        Tile::U16(out)
    }

    fn mask(&mut self, id: LayerId, it: &Item) {
        if it.mask == 0 {
            return;
        }
        let img = self.img;
        let Some(mut c) = Cur::at(img.d, it.mask) else {
            return;
        };
        let (Some(w), Some(h)) = (c.u32(), c.u32()) else {
            return;
        };
        if c.string().is_none() {
            return;
        }
        let Some(mp) = props(&mut c) else {
            return;
        };
        let Some(hier) = c.ptr(img.wide) else {
            return;
        };
        if w == 0 || h == 0 || w > MAX_LAYER_SIDE || h > MAX_LAYER_SIDE {
            return;
        }
        let cs = img.prec.comp.size();
        let Some((ptrs, _)) = self.level(hier, cs, w, h) else {
            self.notes
                .add("A layer mask could not be read and was left out");
            return;
        };
        let (cw, ch) = self.doc.canvas_size();
        let mut mask = LayerMask::hide_all(cw, ch);
        let (ox, oy) = (i64::from(it.props.offsets.0), i64::from(it.props.offsets.1));
        let tiles_x = w.div_ceil(TILE) as usize;
        for (n, &ptr) in ptrs.iter().enumerate() {
            let (tx, ty) = ((n % tiles_x) as u32, (n / tiles_x) as u32);
            let (left, top) = (tx * TILE, ty * TILE);
            let (tw, th) = ((w - left).min(TILE), (h - top).min(TILE));
            let (cx, cy) = (ox + i64::from(left), oy + i64::from(top));
            if cx >= i64::from(cw)
                || cy >= i64::from(ch)
                || cx + i64::from(tw) <= 0
                || cy + i64::from(th) <= 0
            {
                continue;
            }
            let px = u64::from(tw) * u64::from(th);
            if self.budget < px {
                self.notes.add("A layer mask was left out: it is too large");
                return;
            }
            self.budget -= px;
            let end = ptrs
                .iter()
                .copied()
                .filter(|&p| p > ptr)
                .min()
                .unwrap_or(img.d.len() as u64)
                .min(img.d.len() as u64);
            let Some(raw) = tile_bytes(img, ptr, end, tw as usize, th as usize, cs) else {
                self.bad_tiles += 1;
                continue;
            };
            let vals: Vec<u8> = raw
                .chunks_exact(cs)
                .map(|b| match img.prec.comp {
                    Comp::U8 | Comp::U16 | Comp::U32 => b[0],
                    Comp::F16 => {
                        (f16_to_f32(u16::from_be_bytes([b[0], b[1]])).clamp(0.0, 1.0) * 255.0 + 0.5)
                            as u8
                    }
                    Comp::F32 => {
                        let f = f32::from_be_bytes([b[0], b[1], b[2], b[3]]);
                        (if f.is_finite() {
                            f.clamp(0.0, 1.0)
                        } else {
                            0.0
                        } * 255.0
                            + 0.5) as u8
                    }
                    Comp::F64 => {
                        let f =
                            f64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]);
                        (if f.is_finite() {
                            f.clamp(0.0, 1.0)
                        } else {
                            0.0
                        } * 255.0
                            + 0.5) as u8
                    }
                })
                .collect();
            put_mask(&mut mask, (cw, ch), cx, cy, tw as usize, th as usize, &vals);
        }
        let on = it.props.apply_mask.or(mp.apply_mask).unwrap_or(true);
        if self.doc.set_mask(id, Some(mask)).is_ok()
            && let Some(l) = self.doc.layer_mut(id)
        {
            l.mask_enabled = on;
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Tiles
// ---------------------------------------------------------------------------------------------

/// The uncompressed bytes of the tile stored at `ptr` (not past `end`): `tw * th * bpp` bytes,
/// each pixel's bytes together.
fn tile_bytes(
    img: &Image,
    ptr: u64,
    end: u64,
    tw: usize,
    th: usize,
    bpp: usize,
) -> Option<Vec<u8>> {
    let want = tw.checked_mul(th)?.checked_mul(bpp)?;
    let start = usize::try_from(ptr).ok()?;
    // A little room past the bound: the pointer list may not be in file order.
    let stop = usize::try_from(end).ok()?.max(start).min(img.d.len());
    let src = img.d.get(start..stop)?;
    match img.compression {
        0 => src.get(..want).map(<[u8]>::to_vec),
        1 => {
            let n = tw * th;
            let mut planes = vec![0u8; want];
            let mut pos = 0usize;
            for plane in 0..bpp {
                rle_plane(src, &mut pos, &mut planes[plane * n..(plane + 1) * n])?;
            }
            // Planes (one per byte of the pixel) to interleaved pixels.
            let mut out = vec![0u8; want];
            for plane in 0..bpp {
                for k in 0..n {
                    out[k * bpp + plane] = planes[plane * n + k];
                }
            }
            Some(out)
        }
        _ => {
            let out = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(src, want).ok()?;
            (out.len() == want).then_some(out)
        }
    }
}

/// Fills `out` from the run-length stream: opcodes 0..=126 repeat the next byte `op + 1` times,
/// 127 repeats it a 16-bit count of times, 128 copies a 16-bit count of literal bytes, and
/// 129..=255 copy `256 - op` literal bytes.
fn rle_plane(src: &[u8], pos: &mut usize, out: &mut [u8]) -> Option<()> {
    let mut o = 0usize;
    while o < out.len() {
        let op = *src.get(*pos)?;
        *pos += 1;
        match op {
            0..=127 => {
                let n = if op == 127 {
                    let b = src.get(*pos..*pos + 2)?;
                    *pos += 2;
                    usize::from(u16::from_be_bytes([b[0], b[1]]))
                } else {
                    usize::from(op) + 1
                };
                let v = *src.get(*pos)?;
                *pos += 1;
                let end = o.checked_add(n).filter(|e| *e <= out.len())?;
                out[o..end].fill(v);
                o = end;
            }
            _ => {
                let n = if op == 128 {
                    let b = src.get(*pos..*pos + 2)?;
                    *pos += 2;
                    usize::from(u16::from_be_bytes([b[0], b[1]]))
                } else {
                    256 - usize::from(op)
                };
                let lit = src.get(*pos..pos.checked_add(n)?)?;
                *pos += n;
                let end = o.checked_add(n).filter(|e| *e <= out.len())?;
                out[o..end].copy_from_slice(lit);
                o = end;
            }
        }
    }
    Some(())
}

/// An IEEE half-precision float.
fn f16_to_f32(h: u16) -> f32 {
    let s = if h & 0x8000 != 0 { -1.0f32 } else { 1.0 };
    let e = i32::from((h >> 10) & 0x1f);
    let m = f32::from(h & 0x3ff);
    match e {
        0 => s * m * 2f32.powi(-24),
        31 => {
            if m == 0.0 {
                s * f32::INFINITY
            } else {
                f32::NAN
            }
        }
        _ => s * (1.0 + m / 1024.0) * 2f32.powi(e - 15),
    }
}

#[cfg(test)]
mod tests;
