//! Animated pictures: GIF, APNG (animated PNG) and animated WebP.
//!
//! READING: every frame becomes one pixel layer of a new document, bottom (first frame) to top
//! (last frame), named `Frame N (D ms)` where D is how long the frame is shown. The frames are
//! the decoders' whole, already composited pictures (disposal and blending of the formats are
//! done by the `image` crate), so every layer holds the full canvas as it looks at that moment.
//! The number of frames and the pixels of all frames together are capped before anything big is
//! made, so a small file cannot ask for gigabytes.
//!
//! WRITING: the visible top-level layers, bottom to top, are the frames (each drawn alone with
//! its own opacity, mask and styles); a layer whose name holds `(D ms)` keeps that delay, the
//! others get the delay chosen for the export. GIF (256 colours per frame, one-bit transparency)
//! and APNG (full colour, alpha) are written here; the timeline export also writes animated
//! WebP (lossless, `animstream::WebpStream`).

use std::path::Path;

use nvp_core::{Document, LayerId, LayerKind};

use crate::IoError;

/// Most frames read from one file.
pub const MAX_FRAMES: usize = 1000;
/// Most pixels of all frames together (each costs 4 bytes in the layer and more in the file
/// that carries the document between processes).
pub const MAX_TOTAL_PIXELS: u64 = 200_000_000;
/// Longest side of an animation.
pub const MAX_SIDE: u32 = 16_384;
/// Largest animation file read.
pub const MAX_FILE: u64 = 512 << 20;
/// Delay used for frames that have none of their own and for a frame delay of 0 on export.
pub const DEFAULT_DELAY_MS: u32 = 100;
/// Longest delay one frame may have (a minute).
pub const MAX_DELAY_MS: u32 = 60_000;

/// An animation read as a document, and what was changed on the way.
pub struct AnimImport {
    pub doc: Document,
    pub warnings: Vec<String>,
}

/// The kind of animated file, found from its first bytes (never from the extension).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnimKind {
    Gif,
    Apng,
    WebP,
}

impl AnimKind {
    fn label(self) -> &'static str {
        match self {
            AnimKind::Gif => "GIF",
            AnimKind::Apng => "animated PNG",
            AnimKind::WebP => "animated WebP",
        }
    }
}

/// The kind of ANIMATED file `bytes` start with: any GIF (a still GIF is an animation of one
/// frame), a PNG with an `acTL` chunk before its first `IDAT`, or a WebP whose `VP8X` header
/// has the animation flag. `None` for everything else, including still PNG and WebP files.
pub fn sniff(bytes: &[u8]) -> Option<AnimKind> {
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some(AnimKind::Gif);
    }
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let mut at = 8usize;
        while at + 8 <= bytes.len() {
            let len = u32::from_be_bytes(bytes[at..at + 4].try_into().ok()?) as usize;
            let kind = &bytes[at + 4..at + 8];
            if kind == b"acTL" {
                return Some(AnimKind::Apng);
            }
            if kind == b"IDAT" || kind == b"IEND" {
                return None;
            }
            at = at.checked_add(12)?.checked_add(len)?;
        }
        return None;
    }
    if bytes.len() >= 21
        && &bytes[0..4] == b"RIFF"
        && &bytes[8..12] == b"WEBP"
        && &bytes[12..16] == b"VP8X"
        && bytes[20] & 0x02 != 0
    {
        return Some(AnimKind::WebP);
    }
    None
}

/// The kind of animated file at `path` (see [`sniff`]); `None` for a still picture or a file
/// that cannot be read.
pub fn sniff_file(path: &Path) -> Option<AnimKind> {
    use std::io::Read;
    // The `acTL` chunk comes before `IDAT`; text chunks before it may be long, so look far.
    let mut head = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(1 << 20)
        .read_to_end(&mut head)
        .ok()?;
    sniff(&head)
}

/// The delay in a frame layer's name: the number in the last `(D ms)`, if there is one.
pub fn delay_in_name(name: &str) -> Option<u32> {
    let end = name.rfind(" ms)")?;
    let start = name[..end].rfind('(')? + 1;
    let n: u32 = name[start..end].trim().parse().ok()?;
    Some(n.min(MAX_DELAY_MS))
}

/// The layer name of frame `n` (1-based) shown for `delay_ms`.
pub fn frame_name(n: usize, delay_ms: u32) -> String {
    format!("Frame {n} ({delay_ms} ms)")
}

fn corrupt(why: impl Into<String>) -> IoError {
    IoError::Corrupt(why.into())
}

/// Reads an animated GIF, APNG or animated WebP as a document of one layer per frame.
pub fn import(path: &Path) -> Result<AnimImport, IoError> {
    if std::fs::metadata(path)?.len() > MAX_FILE {
        return Err(corrupt("the animation file is too large"));
    }
    let bytes = std::fs::read(path)?;
    import_bytes(&bytes)
}

/// [`import`] from bytes in memory.
pub fn import_bytes(bytes: &[u8]) -> Result<AnimImport, IoError> {
    use image::{AnimationDecoder, ImageDecoder};
    let kind = sniff(bytes).ok_or_else(|| corrupt("this is not an animated picture"))?;
    let cursor = || std::io::Cursor::new(bytes);
    let (dims, frames): ((u32, u32), image::Frames) = match kind {
        AnimKind::Gif => {
            let d = image::codecs::gif::GifDecoder::new(cursor())?;
            (d.dimensions(), d.into_frames())
        }
        AnimKind::Apng => {
            let d = image::codecs::png::PngDecoder::new(cursor())?;
            let dims = d.dimensions();
            (dims, d.apng()?.into_frames())
        }
        AnimKind::WebP => {
            let d = image::codecs::webp::WebPDecoder::new(cursor())?;
            (d.dimensions(), d.into_frames())
        }
    };
    let (w, h) = dims;
    if w == 0 || h == 0 {
        return Err(corrupt("the animation has no pixels"));
    }
    if w > MAX_SIDE || h > MAX_SIDE {
        return Err(corrupt(format!(
            "the animation is too large ({w} x {h} pixels; at most {MAX_SIDE} on a side)"
        )));
    }
    let per_frame = u64::from(w) * u64::from(h);
    let mut doc = Document::new(w, h, 72.0);
    let mut warnings = Vec::new();
    let mut count = 0usize;
    let mut cut = false;
    crate::check_size((w, h))?;
    let mut frames = frames;
    loop {
        // The limits are checked BEFORE the next frame is decoded (decoding makes the whole
        // canvas-sized frame); the frame after the last one read is only decoded to say so.
        let full = count >= MAX_FRAMES || per_frame * (count as u64 + 1) > MAX_TOTAL_PIXELS;
        if full {
            if frames.next().is_some() {
                cut = true;
                warnings.push(if count >= MAX_FRAMES {
                    format!(
                        "The {} has more than {MAX_FRAMES} frames: only the first {MAX_FRAMES} were read",
                        kind.label()
                    )
                } else {
                    format!(
                        "The frames of the {} together are too large: only the first {count} were read",
                        kind.label()
                    )
                });
            }
            break;
        }
        let Some(frame) = frames.next() else {
            break;
        };
        let frame = match frame {
            Ok(f) => f,
            // A damaged frame after good ones ends the animation there; a damaged first frame
            // means the file cannot be read at all.
            Err(e) if count > 0 => {
                warnings.push(format!(
                    "Frame {} of the {} is damaged ({e}): the frames after it were left out",
                    count + 1,
                    kind.label()
                ));
                break;
            }
            Err(e) => return Err(e.into()),
        };
        let (num, den) = frame.delay().numer_denom_ms();
        let delay = if den == 0 {
            0
        } else {
            (u64::from(num) / u64::from(den)).min(u64::from(MAX_DELAY_MS)) as u32
        };
        let left = frame.left();
        let top = frame.top();
        let buf = frame.into_buffer();
        count += 1;
        let id = doc
            .add_layer(None, frame_name(count, delay), LayerKind::Pixel)
            .map_err(|e| corrupt(e.to_string()))?;
        // Frames are canvas-sized; a decoder that gives a smaller one with an offset is placed
        // and cut to the canvas.
        let (fw, fh) = (buf.width(), buf.height());
        if left >= w || top >= h {
            continue;
        }
        let bw = fw.min(w - left);
        let bh = fh.min(h - top);
        let raw = buf.into_raw();
        let data: Vec<u8> = if bw == fw {
            raw[..(bw as usize) * (bh as usize) * 4].to_vec()
        } else {
            let mut d = Vec::with_capacity((bw as usize) * (bh as usize) * 4);
            for y in 0..bh as usize {
                let row = y * fw as usize * 4;
                d.extend_from_slice(&raw[row..row + bw as usize * 4]);
            }
            d
        };
        if let Some(px) = doc.pixels_mut(id) {
            px.blit_rgba8(left, top, bw, bh, &data);
        }
    }
    if count == 0 {
        return Err(corrupt("the animation has no frames"));
    }
    if count == 1 {
        // A still GIF: one ordinary layer, no frame delay to keep.
        if let Some(&id) = doc.roots().first()
            && let Some(l) = doc.layer_mut(id)
        {
            l.name = "Background".into();
        }
    } else if !cut {
        warnings.push(format!(
            "The {} was opened as {count} layers, one per frame (bottom = first frame); the delay of each frame is in its layer name",
            kind.label()
        ));
    }
    Ok(AnimImport { doc, warnings })
}

/// How an animation is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AnimExport {
    /// Delay for frames whose layer name has none (milliseconds).
    pub delay_ms: u32,
    /// How often the animation plays; 0 = again and again.
    pub loops: u16,
}

impl Default for AnimExport {
    fn default() -> Self {
        Self {
            delay_ms: DEFAULT_DELAY_MS,
            loops: 0,
        }
    }
}

/// One frame to write: straight-alpha sRGB RGBA8 of the canvas size, and its delay.
pub struct Frame {
    pub rgba: Vec<u8>,
    pub delay_ms: u32,
}

/// The layers that become frames: the visible top-level layers that draw something of their own
/// (adjustment and filter layers act on what is below them and are left out), bottom first.
pub fn frame_layers(doc: &Document) -> Vec<LayerId> {
    doc.roots()
        .iter()
        .copied()
        .filter(|&id| {
            doc.layer(id).is_some_and(|l| {
                l.visible && !matches!(l.kind, LayerKind::Adjustment | LayerKind::LiveFilter)
            })
        })
        .collect()
}

/// The frames of `doc` (see [`frame_layers`]), each layer drawn alone on a transparent canvas.
pub fn frames_of(doc: &Document, opts: &AnimExport) -> Result<Vec<Frame>, IoError> {
    let ids = frame_layers(doc);
    if ids.is_empty() {
        return Err(corrupt(
            "there are no visible layers to make frames of: every visible top-level layer is one frame",
        ));
    }
    if ids.len() > MAX_FRAMES {
        return Err(corrupt(format!(
            "an animation can have at most {MAX_FRAMES} frames ({} visible top-level layers)",
            ids.len()
        )));
    }
    let (w, h) = doc.canvas_size();
    if u64::from(w) * u64::from(h) * ids.len() as u64 > MAX_TOTAL_PIXELS * 2 {
        return Err(corrupt("the animation would be too large to write"));
    }
    let fallback = opts.delay_ms.clamp(1, MAX_DELAY_MS);
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        let name = doc.layer(id).map(|l| l.name.clone()).unwrap_or_default();
        let delay = delay_in_name(&name).filter(|&d| d > 0).unwrap_or(fallback);
        let px = nvp_raster::composite_layers(doc, &[id]);
        let rgba: Vec<u8> = px
            .iter()
            .flat_map(|p| nvp_color::linear_to_rgba8(*p))
            .collect();
        out.push(Frame {
            rgba,
            delay_ms: delay,
        });
    }
    Ok(out)
}

/// Writes `frames` (each `w` x `h`) as an animated GIF. GIF has 256 colours per frame and only
/// fully transparent or fully opaque pixels; delays are rounded to hundredths of a second.
pub fn write_gif(
    path: &Path,
    w: u32,
    h: u32,
    frames: &[Frame],
    opts: &AnimExport,
) -> Result<(), IoError> {
    let bytes = encode_gif(w, h, frames, opts)?;
    std::fs::write(path, bytes)?;
    Ok(())
}

/// The bytes of an animated GIF (see [`write_gif`]), through the same streaming writer the
/// timeline export uses (`animstream::GifStream`).
pub fn encode_gif(w: u32, h: u32, frames: &[Frame], opts: &AnimExport) -> Result<Vec<u8>, IoError> {
    check_frames(w, h, frames)?;
    let mut g = crate::animstream::GifStream::new(Vec::new(), w, h, opts.loops)?;
    for f in frames {
        let mut px = f.rgba.clone();
        let frame = crate::animstream::GifStream::<Vec<u8>>::prepare(w, h, &mut px, 10)?;
        g.push(frame, f64::from(f.delay_ms.clamp(1, MAX_DELAY_MS)) / 1000.0)?;
    }
    g.finish()
}

/// Writes `frames` as an APNG (animated PNG, 8 bits per channel with alpha). Programs without
/// APNG support show the first frame.
pub fn write_apng(
    path: &Path,
    w: u32,
    h: u32,
    frames: &[Frame],
    opts: &AnimExport,
) -> Result<(), IoError> {
    let bytes = encode_apng(w, h, frames, opts)?;
    std::fs::write(path, bytes)?;
    Ok(())
}

/// The bytes of an APNG (see [`write_apng`]), through `animstream::ApngStream`.
pub fn encode_apng(
    w: u32,
    h: u32,
    frames: &[Frame],
    opts: &AnimExport,
) -> Result<Vec<u8>, IoError> {
    check_frames(w, h, frames)?;
    let mut out = Vec::new();
    let mut p = crate::animstream::ApngStream::new(
        &mut out,
        w,
        h,
        frames.len() as u32,
        u32::from(opts.loops),
    )?;
    for f in frames {
        p.push(
            &f.rgba,
            f64::from(f.delay_ms.clamp(1, MAX_DELAY_MS)) / 1000.0,
        )?;
    }
    p.finish()?;
    Ok(out)
}

fn check_frames(w: u32, h: u32, frames: &[Frame]) -> Result<(), IoError> {
    if frames.is_empty() {
        return Err(corrupt("an animation needs at least one frame"));
    }
    if w == 0 || h == 0 {
        return Err(corrupt("an animation needs pixels"));
    }
    let len = (w as usize) * (h as usize) * 4;
    if frames.iter().any(|f| f.rgba.len() != len) {
        return Err(IoError::BadSize);
    }
    Ok(())
}

/// Writes the visible top-level layers of `doc` as an animation: GIF for `.gif`, APNG for
/// `.png`/`.apng`. Returns the number of frames.
pub fn export(path: &Path, doc: &Document, opts: &AnimExport) -> Result<usize, IoError> {
    let frames = frames_of(doc, opts)?;
    let (w, h) = doc.canvas_size();
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match ext.as_str() {
        "gif" => write_gif(path, w, h, &frames, opts)?,
        "png" | "apng" => write_apng(path, w, h, &frames, opts)?,
        _ => {
            return Err(corrupt(
                "animations can be written as .gif or .png (APNG) files",
            ));
        }
    }
    Ok(frames.len())
}

#[cfg(test)]
mod tests;
