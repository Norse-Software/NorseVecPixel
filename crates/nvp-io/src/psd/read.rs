//! Reading a PSD file: header and sections, layer records, channel data, and building a
//! `Document` from them. Written from the public file format specification.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;

use nvp_color::icc::{ProfileKind, SourceProfile, describe_profile};
use nvp_core::blendif::OPEN_RANGE;
use nvp_core::pixels::TILE_SIZE;
use nvp_core::{BlendIf, BlendMode, Depth, Document, LayerId, LayerKind, LayerMask};

use super::adj::{self, Adj};
use super::{Cursor, MAX_CHANNEL_BYTES, MAX_LAYERS, MAX_PIXELS, MAX_SIDE, Notes, PsdImport, fx};
use crate::IoError;

fn corrupt(why: impl Into<String>) -> IoError {
    IoError::Corrupt(why.into())
}

/// Most bytes of decoded layer pictures in one import (all layers together).
const MAX_TOTAL_BYTES: u64 = 3 << 30;

/// The largest PSD file read (the format itself stops at 2 GB; larger files are PSB, which is
/// not read). Checked before the file is read into memory.
const MAX_FILE_BYTES: u64 = 2 << 30;

/// Bytes of a `w` x `h` plane of `bps` bytes per sample and `planes` channels, saturating
/// instead of wrapping round for absurd sizes (rectangles from the file can be 2^32 wide).
fn plane_bytes(w: usize, h: usize, bps: usize, planes: usize) -> u64 {
    (w as u64)
        .saturating_mul(h as u64)
        .saturating_mul(bps as u64)
        .saturating_mul(planes as u64)
}

// ---------------------------------------------------------------------------------------------
// Blend modes
// ---------------------------------------------------------------------------------------------

/// Maps a PSD blend mode key. The second field is a note when the mapping is only an
/// approximation; the third says the mode is "pass through" (groups).
fn map_blend(key: &[u8; 4]) -> (BlendMode, Option<&'static str>, bool) {
    let exact = |m| (m, None, false);
    match key {
        b"pass" => (BlendMode::Normal, None, true),
        b"norm" => exact(BlendMode::Normal),
        b"diss" => (
            BlendMode::Normal,
            Some("Dissolve blend mode imported as Normal"),
            false,
        ),
        b"dark" => exact(BlendMode::Darken),
        b"mul " => exact(BlendMode::Multiply),
        b"idiv" => exact(BlendMode::ColorBurn),
        b"lbrn" => exact(BlendMode::LinearBurn),
        b"dkCl" => (
            BlendMode::Darken,
            Some("Darker Color blend mode imported as Darken"),
            false,
        ),
        b"lite" => exact(BlendMode::Lighten),
        b"scrn" => exact(BlendMode::Screen),
        b"div " => exact(BlendMode::ColorDodge),
        b"lddg" => exact(BlendMode::LinearDodge),
        b"lgCl" => (
            BlendMode::Lighten,
            Some("Lighter Color blend mode imported as Lighten"),
            false,
        ),
        b"over" => exact(BlendMode::Overlay),
        b"sLit" => exact(BlendMode::SoftLight),
        b"hLit" => exact(BlendMode::HardLight),
        b"vLit" => exact(BlendMode::VividLight),
        b"lLit" => exact(BlendMode::LinearLight),
        b"pLit" => exact(BlendMode::PinLight),
        b"hMix" => exact(BlendMode::HardMix),
        b"diff" => exact(BlendMode::Difference),
        b"smud" => exact(BlendMode::Exclusion),
        b"fsub" => exact(BlendMode::Subtract),
        b"fdiv" => exact(BlendMode::Divide),
        b"hue " => exact(BlendMode::Hue),
        b"sat " => exact(BlendMode::Saturation),
        b"colr" => exact(BlendMode::Color),
        b"lum " => exact(BlendMode::Luminosity),
        _ => (
            BlendMode::Normal,
            Some("An unknown blend mode was imported as Normal"),
            false,
        ),
    }
}

// ---------------------------------------------------------------------------------------------
// Header and sections
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Bitmap,
    Gray,
    Indexed,
    Rgb,
    Cmyk,
    Duotone,
}

impl Mode {
    /// Colour channels in a layer or in the merged image.
    fn colour_channels(self) -> usize {
        match self {
            Mode::Rgb => 3,
            Mode::Cmyk => 4,
            _ => 1,
        }
    }
}

struct Header {
    channels: usize,
    height: u32,
    width: u32,
    depth: u16,
    mode: Mode,
}

fn parse_header(bytes: &[u8]) -> Result<Header, IoError> {
    let mut c = Cursor::new(bytes);
    if c.take(4) != Some(b"8BPS") {
        return Err(corrupt("not a PSD file"));
    }
    let version = c.u16().ok_or_else(|| corrupt("not a PSD file"))?;
    if version == 2 {
        return Err(corrupt(
            "large PSD files (.psb) cannot be opened; save the picture as .psd",
        ));
    }
    if version != 1 {
        return Err(corrupt("not a PSD file"));
    }
    let bad = || corrupt("the PSD file header is damaged");
    c.take(6).ok_or_else(bad)?;
    let channels = c.u16().ok_or_else(bad)? as usize;
    let height = c.u32().ok_or_else(bad)?;
    let width = c.u32().ok_or_else(bad)?;
    let depth = c.u16().ok_or_else(bad)?;
    let mode = c.u16().ok_or_else(bad)?;
    if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
        return Err(corrupt(format!(
            "image size {width}x{height} is not supported (limit {MAX_SIDE} px per side)"
        )));
    }
    if u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(corrupt(format!(
            "image size {width}x{height} is not supported (limit {} megapixels)",
            MAX_PIXELS / 1_000_000
        )));
    }
    if channels == 0 || channels > 56 {
        return Err(corrupt("the PSD file header is damaged"));
    }
    let mode = match mode {
        0 => Mode::Bitmap,
        1 => Mode::Gray,
        2 => Mode::Indexed,
        3 => Mode::Rgb,
        4 => Mode::Cmyk,
        8 => Mode::Duotone,
        7 => return Err(corrupt("multichannel PSD files cannot be opened yet")),
        9 => return Err(corrupt("Lab colour PSD files cannot be opened yet")),
        _ => return Err(corrupt("this PSD colour mode is not supported")),
    };
    let ok = match mode {
        Mode::Bitmap => depth == 1,
        Mode::Indexed => depth == 8,
        _ => matches!(depth, 8 | 16 | 32),
    };
    if !ok {
        return Err(corrupt(format!(
            "{depth} bits per channel is not supported in this colour mode"
        )));
    }
    Ok(Header {
        channels,
        height,
        width,
        depth,
        mode,
    })
}

/// A length-prefixed section at `pos`: the slice and the position after it. A length that runs
/// past the end of the file is cut to what is there.
fn section(bytes: &[u8], pos: usize) -> Option<(&[u8], usize)> {
    let mut c = Cursor { bytes, pos };
    let len = c.u32()? as usize;
    let start = c.pos;
    let end = start.checked_add(len)?.min(bytes.len());
    Some((bytes.get(start..end)?, end))
}

struct Resources {
    icc: Option<Vec<u8>>,
    dpi: Option<f64>,
    transparent_index: Option<u8>,
}

fn parse_resources(section: &[u8]) -> Resources {
    let mut out = Resources {
        icc: None,
        dpi: None,
        transparent_index: None,
    };
    let mut r = Cursor::new(section);
    while r.remaining() >= 12 {
        let Some(sig) = r.take(4) else { break };
        if sig != b"8BIM" {
            break;
        }
        let (Some(id), Some(name_len)) = (r.u16(), r.u8()) else {
            break;
        };
        if r.take(name_len as usize).is_none() {
            break;
        }
        // The name (length byte included) is padded to an even size.
        if r.take((1 + name_len as usize) % 2).is_none() {
            break;
        }
        let Some(size) = r.u32() else { break };
        let Some(data) = r.take(size as usize) else {
            break;
        };
        r.take(size as usize % 2);
        match id {
            1039 => out.icc = Some(data.to_vec()),
            1005 if data.len() >= 6 => {
                let fixed = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
                let unit = u16::from_be_bytes([data[4], data[5]]);
                let per_unit = f64::from(fixed) / 65536.0;
                let dpi = if unit == 2 { per_unit * 2.54 } else { per_unit };
                if dpi.is_finite() && (1.0..=10_000.0).contains(&dpi) {
                    out.dpi = Some(dpi);
                }
            }
            1047 if data.len() >= 2 => {
                let v = u16::from_be_bytes([data[0], data[1]]);
                out.transparent_index = u8::try_from(v).ok();
            }
            _ => {}
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Layer records
// ---------------------------------------------------------------------------------------------

struct Block<'a> {
    key: [u8; 4],
    data: &'a [u8],
}

type Rect = (i32, i32, i32, i32);

struct MaskInfo {
    rect: Rect,
    default: u8,
    flags: u8,
    /// The "real" user mask when the layer has both a vector and a pixel mask.
    real_rect: Option<Rect>,
    user_density: u8,
}

struct LayerRec<'a> {
    rect: Rect,
    channels: Vec<(i16, usize)>,
    data_at: usize,
    blend: [u8; 4],
    opacity: u8,
    clipped: bool,
    flags: u8,
    mask: Option<MaskInfo>,
    ranges: Option<BlendIf>,
    name: String,
    blocks: Vec<Block<'a>>,
}

impl<'a> LayerRec<'a> {
    fn block(&self, key: &[u8; 4]) -> Option<&'a [u8]> {
        self.blocks.iter().find(|b| &b.key == key).map(|b| b.data)
    }
    /// Section divider: (type, blend key of the group when stored there).
    fn divider(&self) -> Option<(u32, Option<[u8; 4]>)> {
        let d = self.block(b"lsct").or_else(|| self.block(b"lsdk"))?;
        let kind = u32::from_be_bytes(d.get(..4)?.try_into().ok()?);
        let key = (d.len() >= 12 && &d[4..8] == b"8BIM")
            .then(|| d[8..12].try_into().ok())
            .flatten();
        Some((kind, key))
    }
}

fn parse_rect(c: &mut Cursor) -> Option<Rect> {
    Some((c.i32()?, c.i32()?, c.i32()?, c.i32()?))
}

fn parse_mask(data: &[u8]) -> Option<MaskInfo> {
    if data.is_empty() {
        return None;
    }
    let mut c = Cursor::new(data);
    let rect = parse_rect(&mut c)?;
    let default = c.u8()?;
    let flags = c.u8()?;
    let mut user_density = 255;
    if flags & 0x10 != 0 {
        let params = c.u8()?;
        if params & 1 != 0 {
            user_density = c.u8()?;
        }
        if params & 2 != 0 {
            c.take(8)?; // user mask feather
        }
        if params & 4 != 0 {
            c.u8()?; // vector mask density
        }
        if params & 8 != 0 {
            c.take(8)?; // vector mask feather
        }
    }
    let mut real_rect = None;
    if data.len() > 20 {
        // Padding aside, the "real" mask follows: flags, background, rectangle.
        let mut r = Cursor {
            bytes: data,
            pos: c.pos,
        };
        if let (Some(_), Some(_), Some(rr)) = (r.u8(), r.u8(), parse_rect(&mut r)) {
            real_rect = Some(rr);
        }
    }
    Some(MaskInfo {
        rect,
        default,
        flags,
        real_rect,
        user_density,
    })
}

fn parse_ranges(data: &[u8]) -> Option<BlendIf> {
    let d = data.get(..8)?;
    let f = |s: &[u8]| [0, 1, 2, 3].map(|i| f32::from(s[i]));
    let b = BlendIf {
        this: f(&d[..4]),
        under: f(&d[4..8]),
    }
    .cleaned();
    (b.this != OPEN_RANGE || b.under != OPEN_RANGE).then_some(b)
}

/// Tagged blocks of a layer record's extra data (and of the layer section's trailer). Padding
/// differs between writers (even or multiple of four), so the next signature is looked for.
fn parse_blocks<'a>(c: &mut Cursor<'a>) -> Vec<Block<'a>> {
    let mut out = Vec::new();
    while c.remaining() >= 12 {
        let sig = &c.bytes[c.pos..c.pos + 4];
        if sig != b"8BIM" && sig != b"8B64" {
            break;
        }
        c.pos += 4;
        let (Some(key), Some(len)) = (c.take(4), c.u32()) else {
            break;
        };
        let Some(data) = c.take(len as usize) else {
            break;
        };
        out.push(Block {
            key: [key[0], key[1], key[2], key[3]],
            data,
        });
        // Skip padding up to the next signature.
        let mut skipped = false;
        for pad in 0..4 {
            let at = c.pos + pad;
            if let Some(s) = c.bytes.get(at..at + 4)
                && (s == b"8BIM" || s == b"8B64")
            {
                c.pos = at;
                skipped = true;
                break;
            }
        }
        if !skipped {
            break;
        }
    }
    out
}

struct LayerInfo<'a> {
    recs: Vec<LayerRec<'a>>,
    /// The merged image's first extra channel is its transparency.
    merged_alpha: bool,
}

/// Parses the layer count, the layer records and fixes where the channel data is.
fn parse_layer_info(bytes: &[u8], start: usize, end: usize) -> Result<LayerInfo<'_>, IoError> {
    let bad = || corrupt("the layer information is damaged");
    let mut c = Cursor {
        bytes: bytes.get(..end).ok_or_else(bad)?,
        pos: start,
    };
    let count = i16::from_be_bytes(c.u16().ok_or_else(bad)?.to_be_bytes());
    let merged_alpha = count < 0;
    let count = usize::from(count.unsigned_abs());
    if count > MAX_LAYERS {
        return Err(corrupt(format!(
            "the file has {count} layer records (limit {MAX_LAYERS})"
        )));
    }
    let mut recs = Vec::new();
    for _ in 0..count {
        let rect = parse_rect(&mut c).ok_or_else(bad)?;
        let n = c.u16().ok_or_else(bad)? as usize;
        if n > 64 {
            return Err(bad());
        }
        let mut channels = Vec::new();
        for _ in 0..n {
            let id = i16::from_be_bytes(c.u16().ok_or_else(bad)?.to_be_bytes());
            channels.push((id, c.u32().ok_or_else(bad)? as usize));
        }
        if c.take(4).ok_or_else(bad)? != b"8BIM" {
            return Err(bad());
        }
        let blend: [u8; 4] = c.take(4).ok_or_else(bad)?.try_into().map_err(|_| bad())?;
        let opacity = c.u8().ok_or_else(bad)?;
        let clipped = c.u8().ok_or_else(bad)? != 0;
        let flags = c.u8().ok_or_else(bad)?;
        c.u8().ok_or_else(bad)?;
        let extra_len = c.u32().ok_or_else(bad)? as usize;
        let extra = c.take(extra_len).ok_or_else(bad)?;

        let mut e = Cursor::new(extra);
        let mask_len = e.u32().ok_or_else(bad)? as usize;
        let mask = parse_mask(e.take(mask_len).ok_or_else(bad)?);
        let ranges_len = e.u32().ok_or_else(bad)? as usize;
        let ranges = parse_ranges(e.take(ranges_len).ok_or_else(bad)?);
        let name_len = e.u8().ok_or_else(bad)? as usize;
        let name = String::from_utf8_lossy(e.take(name_len).ok_or_else(bad)?).into_owned();
        // The name is padded so that its length byte plus text is a multiple of four.
        e.take((4 - (1 + name_len) % 4) % 4);
        let blocks = parse_blocks(&mut e);
        recs.push(LayerRec {
            rect,
            channels,
            data_at: 0,
            blend,
            opacity,
            clipped,
            flags,
            mask,
            ranges,
            name,
            blocks,
        });
    }
    // The channel data of all layers follows the records, in the same order.
    let mut at = c.pos;
    for r in &mut recs {
        r.data_at = at;
        for (_, len) in &r.channels {
            at = at.checked_add(*len).ok_or_else(bad)?;
        }
    }
    Ok(LayerInfo { recs, merged_alpha })
}

/// Everything the layer section holds that we use.
struct LayerSection<'a> {
    info: Option<LayerInfo<'a>>,
    /// The error from reading the records, when they were damaged.
    problem: Option<IoError>,
}

fn parse_layer_section<'a>(
    bytes: &'a [u8],
    section: &'a [u8],
    section_start: usize,
) -> LayerSection<'a> {
    let mut out = LayerSection {
        info: None,
        problem: None,
    };
    // Layer info: length, then the data. 16-bit and 32-bit files may keep their layers in an
    // "Lr16" / "Lr32" block of the trailer instead (and then this length is zero).
    let mut c = Cursor::new(section);
    let Some(li_len) = c.u32() else { return out };
    let li_start = section_start + c.pos;
    let li_end = li_start
        .saturating_add(li_len as usize)
        .min(section_start + section.len());
    c.pos = c.pos.saturating_add(li_len as usize).min(section.len());
    if li_len > 0 {
        match parse_layer_info(bytes, li_start, li_end) {
            Ok(info) => out.info = Some(info),
            Err(e) => out.problem = Some(e),
        }
    }
    if out.info.as_ref().is_some_and(|i| !i.recs.is_empty()) {
        return out;
    }
    // Global layer mask info.
    if let Some(n) = c.u32() {
        c.take(n as usize);
    }
    let blocks = parse_blocks(&mut c);
    for b in blocks {
        if &b.key == b"Lr16" || &b.key == b"Lr32" || &b.key == b"Layr" {
            // The data of the block lies inside `bytes`: find its offset.
            let start = b.data.as_ptr() as usize - bytes.as_ptr() as usize;
            match parse_layer_info(bytes, start, start + b.data.len()) {
                Ok(info) => {
                    out.info = Some(info);
                    out.problem = None;
                }
                Err(e) => out.problem = Some(e),
            }
            break;
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Channel data
// ---------------------------------------------------------------------------------------------

/// Reverses PackBits for one row: exactly `want` bytes, or `None` if the data is short, runs
/// over, or does not fit.
fn unpack_row(src: &[u8], want: usize) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(want);
    let mut i = 0;
    while out.len() < want {
        let n = i8::from_be_bytes([*src.get(i)?]);
        i += 1;
        match n {
            0..=127 => {
                let len = n as usize + 1;
                if out.len() + len > want {
                    return None;
                }
                out.extend_from_slice(src.get(i..i.checked_add(len)?)?);
                i += len;
            }
            -127..=-1 => {
                let len = 1 - n as isize;
                if out.len() + len as usize > want {
                    return None;
                }
                out.extend(std::iter::repeat_n(*src.get(i)?, len as usize));
                i += 1;
            }
            -128 => {}
        }
    }
    Some(out)
}

/// Undoes the prediction ("delta") step of ZIP-with-prediction data, row by row.
fn undo_prediction(data: &mut [u8], row_bytes: usize, bps: usize, width: usize) -> Option<()> {
    if row_bytes == 0 {
        return Some(());
    }
    for row in data.chunks_exact_mut(row_bytes) {
        match bps {
            1 => {
                for i in 1..row.len() {
                    row[i] = row[i].wrapping_add(row[i - 1]);
                }
            }
            2 => {
                let mut prev = 0u16;
                for p in row.as_chunks_mut::<2>().0.iter_mut() {
                    let v = u16::from_be_bytes([p[0], p[1]]).wrapping_add(prev);
                    prev = v;
                    p.copy_from_slice(&v.to_be_bytes());
                }
            }
            4 => {
                for i in 1..row.len() {
                    row[i] = row[i].wrapping_add(row[i - 1]);
                }
                // The four bytes of every sample are stored as four planes (high bytes first).
                let copy = row.to_vec();
                for x in 0..width {
                    for k in 0..4 {
                        row[x * 4 + k] = *copy.get(k * width + x)?;
                    }
                }
            }
            _ => return None,
        }
    }
    Some(())
}

/// Decodes `channels` planes of `w` x `h` samples of `bps` bytes (for a bitmap file `bitmap`:
/// one bit per pixel, expanded to a byte of 0 or 255, 0 = black). `data` follows the
/// compression marker; for RLE it starts with the row byte counts of all planes.
fn decode_planes(
    compression: u16,
    data: &[u8],
    w: usize,
    h: usize,
    channels: usize,
    bps: usize,
    bitmap: bool,
) -> Option<Vec<Vec<u8>>> {
    let row = if bitmap {
        w.div_ceil(8)
    } else {
        w.checked_mul(bps)?
    };
    let plane = row.checked_mul(h)?;
    if plane > MAX_CHANNEL_BYTES || plane.checked_mul(channels)? > MAX_CHANNEL_BYTES * 4 {
        return None;
    }
    let mut planes: Vec<Vec<u8>> = match compression {
        0 => (0..channels)
            .map(|c| data.get(c * plane..(c + 1) * plane).map(<[u8]>::to_vec))
            .collect::<Option<_>>()?,
        1 => {
            let counts_len = channels.checked_mul(h)?.checked_mul(2)?;
            let counts = data.get(..counts_len)?;
            let mut at = counts_len;
            let mut planes = Vec::with_capacity(channels);
            for c in 0..channels {
                let mut p = Vec::with_capacity(plane);
                for y in 0..h {
                    let k = (c * h + y) * 2;
                    let len = u16::from_be_bytes([counts[k], counts[k + 1]]) as usize;
                    p.extend(unpack_row(data.get(at..at.checked_add(len)?)?, row)?);
                    at += len;
                }
                planes.push(p);
            }
            planes
        }
        2 | 3 => {
            let want = plane.checked_mul(channels)?;
            let mut raw =
                miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(data, want).ok()?;
            if raw.len() < want {
                return None;
            }
            raw.truncate(want);
            let mut planes: Vec<Vec<u8>> = raw.chunks(plane.max(1)).map(<[u8]>::to_vec).collect();
            planes.truncate(channels);
            if compression == 3 {
                for p in &mut planes {
                    undo_prediction(p, row, bps, w)?;
                }
            }
            planes
        }
        _ => return None,
    };
    if bitmap {
        for p in &mut planes {
            let mut out = Vec::with_capacity(w * h);
            for y in 0..h {
                for x in 0..w {
                    let bit = p[y * row + x / 8] >> (7 - x % 8) & 1;
                    out.push(if bit == 1 { 0 } else { 255 });
                }
            }
            *p = out;
        }
    }
    Some(planes)
}

/// Decodes one layer channel (`chunk` starts with the compression marker).
fn decode_channel(chunk: &[u8], w: usize, h: usize, bps: usize) -> Option<Vec<u8>> {
    let compression = u16::from_be_bytes([*chunk.first()?, *chunk.get(1)?]);
    decode_planes(compression, chunk.get(2..)?, w, h, 1, bps, false)?.pop()
}

// ---------------------------------------------------------------------------------------------
// Colour
// ---------------------------------------------------------------------------------------------

struct Colour {
    mode: Mode,
    /// Bytes per sample in the file (1, 2 or 4); a bitmap file counts as 1 (expanded).
    bps: usize,
    depth: Depth,
    rgb_profile: Option<SourceProfile>,
    /// A grey or CMYK profile for converting such files.
    device_icc: Option<Vec<u8>>,
    palette: Vec<[u8; 3]>,
    transparent_index: Option<u8>,
}

/// Decoded colour planes of a rectangle, and its optional transparency.
struct Planes {
    colour: Vec<Vec<u8>>,
    alpha: Option<Vec<u8>>,
}

enum Px {
    U8(Vec<u8>),
    U16(Vec<u16>),
    F32(Vec<f32>),
}

fn sample(plane: &[u8], bps: usize, i: usize) -> f32 {
    match bps {
        1 => f32::from(plane[i]) / 255.0,
        2 => f32::from(u16::from_be_bytes([plane[2 * i], plane[2 * i + 1]])) / 65535.0,
        _ => {
            let v = f32::from_bits(u32::from_be_bytes([
                plane[4 * i],
                plane[4 * i + 1],
                plane[4 * i + 2],
                plane[4 * i + 3],
            ]));
            if v.is_finite() { v } else { 0.0 }
        }
    }
}

impl Colour {
    /// The pixels of the rectangle `x0..x1` x `y0..y1` of planes that are `pw` wide.
    fn pixels(
        &self,
        planes: &Planes,
        pw: usize,
        region: (usize, usize, usize, usize),
    ) -> Option<Px> {
        let (x0, y0, x1, y1) = region;
        let (w, h) = (x1 - x0, y1 - y0);
        let n = w.checked_mul(h)?;
        let mut out = match self.depth {
            Depth::U8 => Px::U8(vec![0; n * 4]),
            Depth::U16 => Px::U16(vec![0; n * 4]),
            Depth::F32 => Px::F32(vec![0.0; n * 4]),
        };
        let bps = self.bps;
        let mut rgb: Vec<[f32; 3]> = vec![[0.0; 3]; w];
        let mut alpha = vec![1.0f32; w];
        for y in y0..y1 {
            let base = y * pw + x0;
            if let Some(a) = &planes.alpha {
                for (x, v) in alpha.iter_mut().enumerate() {
                    *v = sample(a, bps, base + x).clamp(0.0, 1.0);
                }
            }
            match self.mode {
                Mode::Rgb => {
                    for (x, px) in rgb.iter_mut().enumerate() {
                        for (k, v) in px.iter_mut().enumerate() {
                            *v = sample(&planes.colour[k], bps, base + x);
                        }
                    }
                }
                Mode::Gray | Mode::Duotone | Mode::Bitmap => {
                    let g: Vec<f32> = (0..w)
                        .map(|x| sample(&planes.colour[0], bps, base + x))
                        .collect();
                    match &self.device_icc {
                        Some(icc) if bps != 4 => {
                            let conv = nvp_color::view::device_to_srgb(icc, &g, w).ok()?;
                            for (x, px) in rgb.iter_mut().enumerate() {
                                *px = [conv[x * 3], conv[x * 3 + 1], conv[x * 3 + 2]];
                            }
                        }
                        _ => {
                            for (px, v) in rgb.iter_mut().zip(&g) {
                                *px = [*v; 3];
                            }
                        }
                    }
                }
                Mode::Indexed => {
                    for x in 0..w {
                        let i = planes.colour[0][base + x];
                        let c = self.palette.get(usize::from(i)).copied().unwrap_or([0; 3]);
                        rgb[x] = c.map(|v| f32::from(v) / 255.0);
                        if self.transparent_index == Some(i) {
                            alpha[x] = 0.0;
                        }
                    }
                }
                Mode::Cmyk => {
                    // PSD stores CMYK inverted: 255 means no ink.
                    let stored: Vec<[f32; 4]> = (0..w)
                        .map(|x| [0, 1, 2, 3].map(|k| sample(&planes.colour[k], bps, base + x)))
                        .collect();
                    match &self.device_icc {
                        Some(icc) => {
                            let inks: Vec<f32> =
                                stored.iter().flat_map(|s| s.map(|v| 1.0 - v)).collect();
                            let conv = nvp_color::view::device_to_srgb(icc, &inks, w).ok()?;
                            for (x, px) in rgb.iter_mut().enumerate() {
                                *px = [conv[x * 3], conv[x * 3 + 1], conv[x * 3 + 2]];
                            }
                        }
                        None => {
                            for (px, s) in rgb.iter_mut().zip(&stored) {
                                *px = [s[0] * s[3], s[1] * s[3], s[2] * s[3]];
                            }
                        }
                    }
                }
            }
            let row = (y - y0) * w;
            match &mut out {
                Px::U8(v) => {
                    for x in 0..w {
                        let o = (row + x) * 4;
                        for k in 0..3 {
                            v[o + k] = (rgb[x][k].clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                        }
                        v[o + 3] = (alpha[x] * 255.0 + 0.5) as u8;
                    }
                }
                Px::U16(v) => {
                    for x in 0..w {
                        let o = (row + x) * 4;
                        for k in 0..3 {
                            v[o + k] = (rgb[x][k].clamp(0.0, 1.0) * 65535.0 + 0.5) as u16;
                        }
                        v[o + 3] = (alpha[x] * 65535.0 + 0.5) as u16;
                    }
                }
                Px::F32(v) => {
                    for x in 0..w {
                        let o = (row + x) * 4;
                        v[o..o + 3].copy_from_slice(&rgb[x]);
                        v[o + 3] = alpha[x];
                    }
                }
            }
        }
        // Colours in the file are in its own profile; bring them to sRGB.
        if let Some(p) = &self.rgb_profile {
            match &mut out {
                Px::U8(v) => {
                    let _ = p.convert_to_srgb(v);
                }
                Px::U16(v) => {
                    let _ = p.convert_to_srgb16(v);
                }
                Px::F32(_) => {}
            }
        }
        Some(out)
    }
}

// ---------------------------------------------------------------------------------------------
// Building the document
// ---------------------------------------------------------------------------------------------

/// A layer or group of the tree before the document is built.
struct Node {
    rec: usize,
    kids: Vec<Node>,
    group: bool,
}

/// Turns the flat record list (bottom first; a group is an end marker, its members, then the
/// folder record) into a tree.
fn build_tree(recs: &[LayerRec], notes: &mut Notes) -> Vec<Node> {
    let mut stack: Vec<Vec<Node>> = vec![Vec::new()];
    for (i, r) in recs.iter().enumerate() {
        match r.divider().map(|d| d.0) {
            Some(3) => stack.push(Vec::new()),
            Some(1 | 2) => {
                let kids = if stack.len() > 1 {
                    stack.pop().unwrap_or_default()
                } else {
                    notes.add("A group folder without its end marker was imported empty");
                    Vec::new()
                };
                if let Some(top) = stack.last_mut() {
                    top.push(Node {
                        rec: i,
                        kids,
                        group: true,
                    });
                }
            }
            _ => {
                if let Some(top) = stack.last_mut() {
                    top.push(Node {
                        rec: i,
                        kids: Vec::new(),
                        group: false,
                    });
                }
            }
        }
    }
    // Groups that were never closed: their layers go to the level below.
    while stack.len() > 1 {
        notes.add("A group without its folder record was dissolved");
        let kids = stack.pop().unwrap_or_default();
        if let Some(top) = stack.last_mut() {
            top.extend(kids);
        }
    }
    stack.pop().unwrap_or_default()
}

struct Builder<'a> {
    bytes: &'a [u8],
    recs: &'a [LayerRec<'a>],
    doc: Document,
    colour: Colour,
    notes: Notes,
    left: u64,
    text_layers: usize,
    smart_layers: usize,
    fill_layers: usize,
    vector_masks_skipped: usize,
    pass_through: bool,
    unreadable: Vec<String>,
}

fn rect_size(r: Rect) -> Option<(usize, usize)> {
    let w = i64::from(r.3) - i64::from(r.1);
    let h = i64::from(r.2) - i64::from(r.0);
    if w < 0 || h < 0 {
        return None;
    }
    Some((usize::try_from(w).ok()?, usize::try_from(h).ok()?))
}

impl<'a> Builder<'a> {
    fn name_of(rec: &LayerRec) -> String {
        if let Some(d) = rec.block(b"luni") {
            let mut c = Cursor::new(d);
            if let Some(n) = c.u32()
                && let Some(raw) = c.take((n as usize).saturating_mul(2).min(d.len()))
            {
                let units: Vec<u16> = raw
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|p| u16::from_be_bytes(*p))
                    .collect();
                let s = String::from_utf16_lossy(&units);
                let s = s.trim_end_matches('\0').to_string();
                if !s.is_empty() {
                    return s;
                }
            }
        }
        rec.name.clone()
    }

    fn build(&mut self, nodes: &[Node], parent: Option<LayerId>) {
        for node in nodes {
            self.add_node(node, parent);
        }
    }

    fn add_node(&mut self, node: &Node, parent: Option<LayerId>) {
        let recs = self.recs;
        let rec = &recs[node.rec];
        let name = Self::name_of(rec);
        if node.group {
            match self.doc.add_layer(parent, name, LayerKind::Group) {
                Ok(id) => {
                    self.apply_common(id, rec, true);
                    self.build(&node.kids, Some(id));
                }
                Err(e) => {
                    self.notes.add(format!("A group could not be created: {e}"));
                    self.build(&node.kids, parent);
                }
            }
            return;
        }
        for (key, what) in [
            (b"TySh", 0),
            (b"tySh", 0),
            (b"SoLd", 1),
            (b"PlLd", 1),
            (b"plLd", 1),
            (b"SoLE", 1),
        ] {
            if rec.block(key).is_some() {
                if what == 0 {
                    self.text_layers += 1;
                } else {
                    self.smart_layers += 1;
                }
            }
        }
        if [b"SoCo", b"GdFl", b"PtFl"]
            .iter()
            .any(|k| rec.block(k).is_some())
        {
            self.fill_layers += 1;
        }
        // Adjustment layers.
        if let Some(b) = rec.blocks.iter().find(|b| adj::is_adjustment_key(&b.key)) {
            match adj::read(&b.key, b.data) {
                Some(Adj::Mapped(a, note)) => {
                    if let Some(n) = note {
                        self.notes.add(n);
                    }
                    match self.doc.add_adjustment_layer(parent, name.clone(), a) {
                        Ok(id) => self.apply_common(id, rec, false),
                        Err(e) => self.notes.add(format!("Layer \"{name}\" was skipped: {e}")),
                    }
                }
                Some(Adj::Unsupported(kind)) => {
                    self.notes.add(format!(
                        "{kind} adjustment layers cannot be imported; \"{name}\" was left out"
                    ));
                }
                None => {}
            }
            return;
        }
        match self.doc.add_layer(parent, name.clone(), LayerKind::Pixel) {
            Ok(id) => {
                self.fill_pixels(id, rec, &name);
                self.apply_common(id, rec, false);
            }
            Err(e) => self.notes.add(format!("Layer \"{name}\" was skipped: {e}")),
        }
    }

    /// Opacity, visibility, blend mode, clipping, fill opacity, blend ranges, tag, effects, mask.
    fn apply_common(&mut self, id: LayerId, rec: &LayerRec, group: bool) {
        let (key, lsct_key) = (rec.blend, rec.divider().and_then(|d| d.1));
        let key = if group { lsct_key.unwrap_or(key) } else { key };
        let (blend, note, pass) = map_blend(&key);
        if let Some(n) = note {
            self.notes.add(n);
        }
        if pass && group {
            self.pass_through = true;
        }
        let fill = rec.block(b"iOpa").and_then(|d| d.first().copied());
        let tag = rec
            .block(b"lclr")
            .and_then(|d| d.get(..2))
            .map(|d| u16::from_be_bytes([d[0], d[1]]))
            .filter(|t| (1..=7).contains(t));
        if let Some(l) = self.doc.layer_mut(id) {
            l.visible = rec.flags & 0x02 == 0;
            l.opacity = f32::from(rec.opacity) / 255.0;
            l.blend = blend;
            l.clipped = rec.clipped;
            if let Some(f) = fill {
                l.fill_opacity = f32::from(f) / 255.0;
            }
            l.blend_if = rec.ranges;
            if let Some(t) = tag {
                l.tag = t as u8;
            }
        }
        let mut fx_notes = Vec::new();
        let fx = fx::read(rec.block(b"lrFX"), rec.block(b"lfx2"), &mut fx_notes);
        for n in fx_notes {
            self.notes.add(n);
        }
        if let Some(fx) = fx
            && self.doc.set_effects(id, Some(fx)).is_err()
        {
            self.notes
                .add("Effects on an adjustment layer were left out");
        }
        self.apply_mask(id, rec);
    }

    fn canvas(&self) -> (u32, u32) {
        self.doc.canvas_size()
    }

    fn fill_pixels(&mut self, id: LayerId, rec: &LayerRec, name: &str) {
        let n_colour = self.colour.mode.colour_channels();
        let has_colour = (0..n_colour as i16).all(|c| rec.channels.iter().any(|(i, _)| *i == c));
        let Some((w, h)) = rect_size(rec.rect) else {
            self.unreadable.push(name.to_string());
            return;
        };
        if w == 0 || h == 0 || !has_colour {
            return; // an empty layer
        }
        let (cw, ch) = self.canvas();
        let (cw, ch) = (i64::from(cw), i64::from(ch));
        let (top, left) = (i64::from(rec.rect.0), i64::from(rec.rect.1));
        // The part of the layer that lies on the canvas.
        let x0 = (-left).max(0);
        let y0 = (-top).max(0);
        let x1 = (w as i64).min(cw - left);
        let y1 = (h as i64).min(ch - top);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let bytes_needed = plane_bytes(w, h, self.colour.bps, n_colour + 1);
        if bytes_needed > self.left {
            self.notes
                .add("Some layers were left empty: the file holds too much picture data");
            self.unreadable.push(name.to_string());
            return;
        }
        self.left -= bytes_needed;
        let mut colour = Vec::new();
        let mut alpha = None;
        let mut at = rec.data_at;
        let mut planes: Vec<(i16, Option<Vec<u8>>)> = Vec::new();
        for &(cid, len) in &rec.channels {
            // A channel id seen before is ignored: only one plane per channel is used (and
            // paid for in `bytes_needed`), so copies must not be decoded again and again.
            let wanted = ((0..n_colour as i16).contains(&cid) || cid == -1)
                && !planes.iter().any(|(id, _)| *id == cid);
            let chunk = self.bytes.get(at..at.saturating_add(len));
            at = at.saturating_add(len);
            if !wanted {
                continue;
            }
            planes.push((
                cid,
                chunk.and_then(|c| decode_channel(c, w, h, self.colour.bps)),
            ));
        }
        for c in 0..n_colour as i16 {
            match planes
                .iter_mut()
                .find(|(i, _)| *i == c)
                .and_then(|(_, p)| p.take())
            {
                Some(p) => colour.push(p),
                None => {
                    self.unreadable.push(name.to_string());
                    return;
                }
            }
        }
        if let Some((_, p)) = planes.iter_mut().find(|(i, _)| *i == -1) {
            alpha = p.take();
            if alpha.is_none() {
                self.unreadable.push(name.to_string());
                return;
            }
        }
        let planes = Planes { colour, alpha };
        let region = (x0 as usize, y0 as usize, x1 as usize, y1 as usize);
        let Some(px) = self.colour.pixels(&planes, w, region) else {
            self.unreadable.push(name.to_string());
            return;
        };
        let (dx, dy) = ((left + x0) as u32, (top + y0) as u32);
        let (rw, rh) = ((x1 - x0) as u32, (y1 - y0) as u32);
        if let Some(img) = self.doc.pixels_mut(id) {
            match &px {
                Px::U8(v) => img.blit_rgba8(dx, dy, rw, rh, v),
                Px::U16(v) => img.blit_rgba16(dx, dy, rw, rh, v),
                Px::F32(v) => img.blit_rgba32f(dx, dy, rw, rh, v),
            }
        }
    }

    /// The layer's mask from channel -2 (and -3), with its default value, density and flags.
    fn apply_mask(&mut self, id: LayerId, rec: &LayerRec) {
        let has_vector = rec.block(b"vmsk").is_some() || rec.block(b"vsms").is_some();
        let user = rec.channels.iter().any(|(c, _)| *c == -2);
        let real = rec.channels.iter().any(|(c, _)| *c == -3);
        let Some(info) = rec.mask.as_ref() else {
            if has_vector {
                self.vector_masks_skipped += 1;
            }
            return;
        };
        if !user && !real {
            if has_vector {
                self.vector_masks_skipped += 1;
                return;
            }
            // A mask without picture data: only its background colour counts.
            if info.default >= 128 {
                return;
            }
        }
        let (cw, ch) = self.canvas();
        let inverted = info.flags & 0x04 != 0;
        let mut default = info.default;
        if inverted {
            default = 255 - default;
        }
        let mut mask = if default >= 128 {
            LayerMask::reveal_all(cw, ch)
        } else {
            LayerMask::hide_all(cw, ch)
        };
        let mut first = true;
        for (cid, rect) in [
            (-2i16, info.rect),
            (-3i16, info.real_rect.unwrap_or(info.rect)),
        ] {
            let Some(chunk) = self.channel_chunk(rec, cid) else {
                continue;
            };
            let Some((w, h)) = rect_size(rect) else {
                continue;
            };
            if w == 0 || h == 0 {
                continue;
            }
            let mask_bytes = plane_bytes(w, h, self.colour.bps, 1);
            if mask_bytes > self.left {
                self.notes.add("A layer mask was left out: it is too large");
                continue;
            }
            // Masks count against the same budget as the layer pictures.
            self.left -= mask_bytes;
            let Some(plane) = decode_channel(chunk, w, h, self.colour.bps) else {
                self.notes
                    .add("A layer mask could not be decoded and was left out");
                continue;
            };
            let density = u32::from(info.user_density);
            paint_mask(
                &mut mask,
                rect,
                &plane,
                self.colour.bps,
                (cw, ch),
                |v| {
                    let v = if inverted { 255 - v } else { v };
                    (255 - (255 - u32::from(v)) * density / 255) as u8
                },
                first,
            );
            first = false;
        }
        if first && (user || real) {
            return; // nothing could be read
        }
        if self.doc.set_mask(id, Some(mask)).is_ok()
            && let Some(l) = self.doc.layer_mut(id)
        {
            l.mask_enabled = info.flags & 0x02 == 0;
        }
    }

    fn channel_chunk(&self, rec: &LayerRec, id: i16) -> Option<&'a [u8]> {
        let mut at = rec.data_at;
        for &(cid, len) in &rec.channels {
            if cid == id {
                return self.bytes.get(at..at.checked_add(len)?);
            }
            at = at.checked_add(len)?;
        }
        None
    }
}

/// Writes a decoded mask plane into `mask`: the first plane replaces the values in its
/// rectangle, a second one multiplies them.
fn paint_mask(
    mask: &mut LayerMask,
    rect: Rect,
    plane: &[u8],
    bps: usize,
    canvas: (u32, u32),
    map: impl Fn(u8) -> u8,
    first: bool,
) {
    let Some((w, h)) = rect_size(rect) else {
        return;
    };
    let (top, left) = (i64::from(rect.0), i64::from(rect.1));
    let x0 = (-left).max(0);
    let y0 = (-top).max(0);
    let x1 = (w as i64).min(i64::from(canvas.0) - left);
    let y1 = (h as i64).min(i64::from(canvas.1) - top);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let value = |px: usize, py: usize| -> u8 {
        let i = py * w + px;
        let v = match bps {
            1 => plane[i],
            2 => {
                (u32::from(u16::from_be_bytes([plane[2 * i], plane[2 * i + 1]])) * 255 + 32767)
                    as u8
            }
            _ => {
                let f = f32::from_bits(u32::from_be_bytes([
                    plane[4 * i],
                    plane[4 * i + 1],
                    plane[4 * i + 2],
                    plane[4 * i + 3],
                ]));
                if f.is_finite() {
                    (f.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
                } else {
                    0
                }
            }
        };
        map(v)
    };
    let t = i64::from(TILE_SIZE);
    // Canvas coordinates of the part to write.
    let (cx0, cy0) = (left + x0, top + y0);
    let (cx1, cy1) = (left + x1, top + y1);
    for ty in (cy0 / t)..=((cy1 - 1) / t) {
        for tx in (cx0 / t)..=((cx1 - 1) / t) {
            let tile = mask.tile_for_edit((tx as u32, ty as u32));
            for cy in (ty * t).max(cy0)..((ty + 1) * t).min(cy1) {
                for cx in (tx * t).max(cx0)..((tx + 1) * t).min(cx1) {
                    let v = value((cx - left) as usize, (cy - top) as usize);
                    let o = ((cy % t) * t + cx % t) as usize;
                    tile[o] = if first {
                        v
                    } else {
                        (u32::from(tile[o]) * u32::from(v) / 255) as u8
                    };
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The whole import
// ---------------------------------------------------------------------------------------------

pub fn import(path: &Path) -> Result<PsdImport, IoError> {
    if std::fs::metadata(path)?.len() > MAX_FILE_BYTES {
        return Err(corrupt("the file is larger than a PSD file can be"));
    }
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(
        &mut std::io::Read::take(std::fs::File::open(path)?, MAX_FILE_BYTES + 1),
        &mut bytes,
    )?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(corrupt("the file is larger than a PSD file can be"));
    }
    let name = path.file_stem().map_or_else(
        || "Background".to_string(),
        |s| s.to_string_lossy().into_owned(),
    );
    import_bytes(&bytes, &name)
}

/// Reads a PSD file from memory. `name` names the layer made from the merged image of a
/// file without layers.
pub fn import_bytes(bytes: &[u8], name: &str) -> Result<PsdImport, IoError> {
    catch_unwind(AssertUnwindSafe(|| import_inner(bytes, name)))
        .map_err(|_| corrupt("the file could not be read (damaged PSD file)"))?
}

fn import_inner(bytes: &[u8], name: &str) -> Result<PsdImport, IoError> {
    let header = parse_header(bytes)?;
    let bad = || corrupt("the PSD file is damaged");
    let (colour_data, after_colour) = section(bytes, 26).ok_or_else(bad)?;
    let (resource_data, after_resources) = section(bytes, after_colour).ok_or_else(bad)?;
    let (layer_section, after_layers) =
        section(bytes, after_resources).unwrap_or((&[], bytes.len()));
    let layer_section_start = after_layers - layer_section.len();
    let resources = parse_resources(resource_data);

    let mut notes = Notes::default();
    let depth = match header.depth {
        16 => Depth::U16,
        32 => Depth::F32,
        _ => Depth::U8,
    };
    let bps = match header.depth {
        16 => 2,
        32 => 4,
        _ => 1,
    };
    if header.mode == Mode::Duotone {
        notes.add("Duotone colours were imported as greyscale");
    }
    // Colour profiles.
    let mut colour = Colour {
        mode: header.mode,
        bps,
        depth,
        rgb_profile: None,
        device_icc: None,
        palette: Vec::new(),
        transparent_index: resources.transparent_index,
    };
    if let Some(icc) = &resources.icc
        && let Ok((pname, kind)) = describe_profile(icc)
    {
        match (header.mode, kind) {
            (Mode::Rgb, ProfileKind::Rgb) => {
                if let Ok(p) = SourceProfile::parse(icc)
                    && !p.is_srgb()
                {
                    if depth == Depth::F32 {
                        notes.add(format!(
                            "The colour profile \"{pname}\" of a 32-bit file was not applied"
                        ));
                    } else {
                        notes.add(format!(
                            "Colours were converted from \"{}\" to sRGB",
                            p.name()
                        ));
                        colour.rgb_profile = Some(p);
                    }
                }
            }
            (Mode::Gray | Mode::Duotone | Mode::Bitmap, ProfileKind::Gray)
            | (Mode::Cmyk, ProfileKind::Cmyk) => {
                notes.add(format!("Colours were converted from \"{pname}\" to sRGB"));
                colour.device_icc = Some(icc.clone());
            }
            _ => {}
        }
    }
    match header.mode {
        Mode::Cmyk if colour.device_icc.is_none() => notes.add(
            "A CMYK file without a usable profile was converted with a simple formula; colours may differ from other programs",
        ),
        Mode::Gray if colour.device_icc.is_none() => {
            notes.add("Greyscale values were used as sRGB brightness");
        }
        Mode::Indexed => {
            if colour_data.len() >= 768 {
                colour.palette = (0..256)
                    .map(|i| [colour_data[i], colour_data[256 + i], colour_data[512 + i]])
                    .collect();
            } else {
                return Err(corrupt("the colour table of the indexed file is damaged"));
            }
        }
        _ => {}
    }

    let mut doc = Document::new(header.width, header.height, resources.dpi.unwrap_or(72.0));
    doc.set_depth(depth);
    if depth != Depth::U8 {
        notes.add(format!(
            "The file has {} bits per channel; the document keeps that depth",
            header.depth
        ));
    }

    let section_info = parse_layer_section(bytes, layer_section, layer_section_start);
    let mut merged_alpha = false;
    let recs: Vec<LayerRec> = match section_info.info {
        Some(info) => {
            merged_alpha = info.merged_alpha;
            info.recs
        }
        None => Vec::new(),
    };
    if let Some(problem) = &section_info.problem {
        notes.add(format!(
            "The layers could not be read ({problem}); the merged picture was imported instead"
        ));
    }

    let mut b = Builder {
        bytes,
        recs: &recs,
        doc,
        colour,
        notes,
        left: MAX_TOTAL_BYTES,
        text_layers: 0,
        smart_layers: 0,
        fill_layers: 0,
        vector_masks_skipped: 0,
        pass_through: false,
        unreadable: Vec::new(),
    };

    if recs.is_empty() {
        // A file without layers: use the merged image.
        let name = if name.is_empty() { "Background" } else { name };
        let id = b
            .doc
            .add_layer(None, name.to_string(), LayerKind::Pixel)
            .map_err(|e| corrupt(e.to_string()))?;
        let merged = decode_merged(bytes, after_layers, &header, &b.colour, merged_alpha)
            .ok_or_else(|| corrupt("the merged image could not be read"))?;
        if let Some(img) = b.doc.pixels_mut(id) {
            let (w, h) = (header.width, header.height);
            match &merged {
                Px::U8(v) => img.blit_rgba8(0, 0, w, h, v),
                Px::U16(v) => img.blit_rgba16(0, 0, w, h, v),
                Px::F32(v) => img.blit_rgba32f(0, 0, w, h, v),
            }
        }
        return Ok(PsdImport {
            doc: b.doc,
            warnings: b.notes.into_vec(),
        });
    }

    let tree = build_tree(&recs, &mut b.notes);
    b.build(&tree, None);

    let mut notes = std::mem::take(&mut b.notes);
    if b.pass_through {
        notes.add("Pass-through groups were imported as normal (isolated) groups; blending inside them may look different");
    }
    if b.text_layers > 0 {
        notes.add(format!(
            "{} text layer(s) were imported as pictures; the text is not editable",
            b.text_layers
        ));
    }
    if b.smart_layers > 0 {
        notes.add(format!(
            "{} smart object(s) were imported as pictures of their current look",
            b.smart_layers
        ));
    }
    if b.fill_layers > 0 {
        notes.add(format!(
            "{} fill or shape layer(s) were imported as pictures",
            b.fill_layers
        ));
    }
    if b.vector_masks_skipped > 0 {
        notes.add(format!(
            "{} vector mask(s) were not imported (only pixel masks are)",
            b.vector_masks_skipped
        ));
    }
    let mut warnings = notes.into_vec();
    for name in &b.unreadable {
        warnings.push(format!(
            "Layer \"{name}\" could not be decoded and was imported empty"
        ));
    }
    Ok(PsdImport {
        doc: b.doc,
        warnings,
    })
}

/// The merged image (the data after the layer section) as pixels of the whole canvas.
fn decode_merged(
    bytes: &[u8],
    at: usize,
    header: &Header,
    colour: &Colour,
    with_alpha: bool,
) -> Option<Px> {
    let mut c = Cursor { bytes, pos: at };
    let compression = c.u16()?;
    let data = bytes.get(c.pos..)?;
    let n_colour = colour.mode.colour_channels();
    if header.channels < n_colour {
        return None;
    }
    let (w, h) = (header.width as usize, header.height as usize);
    let bitmap = header.mode == Mode::Bitmap;
    let mut planes = decode_planes(compression, data, w, h, header.channels, colour.bps, bitmap)?;
    let alpha = if with_alpha && planes.len() > n_colour {
        Some(planes.swap_remove(n_colour))
    } else {
        None
    };
    planes.truncate(n_colour);
    let planes = Planes {
        colour: planes,
        alpha,
    };
    colour.pixels(&planes, w, (0, 0, w, h))
}
