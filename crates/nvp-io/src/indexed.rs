//! Indexed colour files: 8-bit palette PNG export with a `tRNS` chunk, and palette files
//! (a text list of hex colours, or a PNG strip with one colour per pixel).

use std::path::Path;

use nvp_core::Palette;
use nvp_raster::{Dither, median_cut, quantise_pixels};

use crate::IoError;

/// Largest palette text file read.
pub const MAX_PALETTE_FILE: u64 = 256 * 1024;

/// What an indexed PNG export does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexedExport {
    /// The palette to map onto; `None` = cut one from the picture with `colours` entries.
    pub palette: Option<Palette>,
    /// How many colours to cut when there is no palette (2..=256).
    pub colours: usize,
    pub dither: Dither,
}

impl Default for IndexedExport {
    fn default() -> Self {
        Self {
            palette: None,
            colours: 256,
            dither: Dither::None,
        }
    }
}

/// An indexed PNG: `indices` (one per pixel, row by row) into `palette`. The bit depth is the
/// smallest of 1, 2, 4 and 8 that holds the palette; entries with alpha below 255 go into a
/// `tRNS` chunk (cut after the last entry that needs it).
pub fn encode_indexed_png(
    width: u32,
    height: u32,
    indices: &[u8],
    palette: &Palette,
) -> Result<Vec<u8>, IoError> {
    if indices.len() != (width as usize) * (height as usize) {
        return Err(IoError::BadSize);
    }
    if palette.is_empty() {
        return Err(IoError::Corrupt("the palette has no colours".into()));
    }
    let n = palette.len();
    let (depth, bits) = match n {
        0..=2 => (png::BitDepth::One, 1usize),
        3..=4 => (png::BitDepth::Two, 2),
        5..=16 => (png::BitDepth::Four, 4),
        _ => (png::BitDepth::Eight, 8),
    };
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, width, height);
        enc.set_color(png::ColorType::Indexed);
        enc.set_depth(depth);
        let plte: Vec<u8> = palette
            .colours()
            .iter()
            .flat_map(|c| [c[0], c[1], c[2]])
            .collect();
        enc.set_palette(plte);
        if palette.has_alpha() {
            let last = palette
                .colours()
                .iter()
                .rposition(|c| c[3] != 255)
                .map_or(0, |i| i + 1);
            enc.set_trns(
                palette.colours()[..last]
                    .iter()
                    .map(|c| c[3])
                    .collect::<Vec<u8>>(),
            );
        }
        let mut w = enc
            .write_header()
            .map_err(|e| IoError::Corrupt(format!("PNG: {e}")))?;
        // Pack the rows: the first pixel in the high bits.
        let row_bytes = (width as usize * bits).div_ceil(8);
        let mut data = vec![0u8; row_bytes * height as usize];
        for y in 0..height as usize {
            for x in 0..width as usize {
                let v = indices[y * width as usize + x];
                let bit = x * bits;
                data[y * row_bytes + bit / 8] |= v << (8 - bits - (bit % 8));
            }
        }
        w.write_image_data(&data)
            .map_err(|e| IoError::Corrupt(format!("PNG: {e}")))?;
        w.finish()
            .map_err(|e| IoError::Corrupt(format!("PNG: {e}")))?;
    }
    Ok(out)
}

/// Maps linear-light pixels onto a palette (the given one, or one cut from the picture) and
/// returns the 8-bit pixels' indices with the palette that was used.
pub fn quantise_linear(
    width: u32,
    height: u32,
    pixels: &[[f32; 4]],
    opts: &IndexedExport,
) -> Result<(Vec<u8>, Palette), IoError> {
    if pixels.len() != (width as usize) * (height as usize) {
        return Err(IoError::BadSize);
    }
    let px8: Vec<[u8; 4]> = pixels
        .iter()
        .map(|p| nvp_color::linear_to_rgba8(*p))
        .collect();
    let palette = match &opts.palette {
        Some(p) if !p.is_empty() => p.clone(),
        _ => median_cut(&px8, opts.colours, "Exported"),
    };
    let idx = quantise_pixels(&px8, width as usize, height as usize, &palette, opts.dither);
    Ok((idx, palette))
}

/// Writes `path` as an indexed PNG of the composited canvas (linear light, straight alpha).
/// Returns how many palette colours the file holds.
pub fn write_indexed_png(
    path: &Path,
    width: u32,
    height: u32,
    pixels: &[[f32; 4]],
    opts: &IndexedExport,
) -> Result<usize, IoError> {
    let (idx, palette) = quantise_linear(width, height, pixels, opts)?;
    let bytes = encode_indexed_png(width, height, &idx, &palette)?;
    write_atomic(path, &bytes)?;
    Ok(palette.len())
}

/// Writes through a temporary file that is flushed and renamed, so a failed write leaves no
/// half file (`nvp_core::atomicfile`).
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), IoError> {
    Ok(nvp_core::atomicfile::write_bytes(path, bytes)?)
}

fn stem(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Reads a palette file: a PNG (or other picture) is a strip, one colour per pixel in reading
/// order; anything else is the text form (hex colours).
pub fn read_palette(path: &Path) -> Result<Palette, IoError> {
    if std::fs::metadata(path)?.len() > MAX_PALETTE_FILE.max(4 << 20) {
        return Err(IoError::Corrupt("the palette file is too large".into()));
    }
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if matches!(
        ext.as_str(),
        "png" | "gif" | "bmp" | "webp" | "tif" | "tiff"
    ) {
        let img = crate::read_image(path)?;
        let px: Vec<[u8; 4]> = img.data.as_chunks::<4>().0.to_vec();
        return Palette::from_pixels(&stem(path), &px).map_err(|e| IoError::Corrupt(e.to_string()));
    }
    if std::fs::metadata(path)?.len() > MAX_PALETTE_FILE {
        return Err(IoError::Corrupt("the palette file is too large".into()));
    }
    let text = std::fs::read_to_string(path)
        .map_err(|_| IoError::Corrupt("the palette file is not text".into()))?;
    let mut p = Palette::from_text(&text).map_err(|e| IoError::Corrupt(e.to_string()))?;
    if p.name.is_empty() {
        p = Palette::new(&stem(path), p.colours().iter().copied());
    }
    Ok(p)
}

/// Writes a palette: `.png` = a strip (one pixel per colour), anything else = the text form.
pub fn write_palette(path: &Path, palette: &Palette) -> Result<(), IoError> {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if palette.is_empty() {
        return Err(IoError::Corrupt("the palette has no colours".into()));
    }
    if ext == "png" {
        let (w, h, px) = palette.to_strip();
        let img = crate::Rgba8Image {
            width: w,
            height: h,
            data: px.iter().flat_map(|c| *c).collect(),
            source_profile: None,
        };
        write_atomic(path, &crate::encode_png(&img)?)
    } else {
        write_atomic(path, palette.to_text().as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("nvp-indexed-{}-{name}", std::process::id()))
    }

    /// Reads an indexed PNG back with the png crate: (palette rgb, trns, indices, depth).
    #[allow(clippy::type_complexity)]
    fn read_back(bytes: &[u8]) -> (Vec<u8>, Option<Vec<u8>>, Vec<u8>, u8, u32, u32) {
        let mut dec = png::Decoder::new(std::io::Cursor::new(bytes))
            .read_info()
            .unwrap();
        let info = dec.info();
        assert_eq!(info.color_type, png::ColorType::Indexed);
        let plte = info.palette.as_ref().unwrap().to_vec();
        let trns = info.trns.as_ref().map(|t| t.to_vec());
        let depth = info.bit_depth as u8;
        let (w, h) = (info.width, info.height);
        let mut buf = vec![0; dec.output_buffer_size().unwrap()];
        let frame = dec.next_frame(&mut buf).unwrap();
        buf.truncate(frame.buffer_size());
        // Unpack the rows.
        let bits = depth as usize;
        let row = (w as usize * bits).div_ceil(8);
        let mut idx = Vec::new();
        for y in 0..h as usize {
            for x in 0..w as usize {
                let bit = x * bits;
                let byte = buf[y * row + bit / 8];
                idx.push((byte >> (8 - bits - bit % 8)) & ((1u16 << bits) - 1) as u8);
            }
        }
        (plte, trns, idx, depth, w, h)
    }

    #[test]
    fn an_indexed_png_reads_back_with_the_same_palette_alpha_and_indices() {
        let pal = Palette::new(
            "p",
            [
                [0, 0, 0, 0],
                [255, 0, 0, 255],
                [0, 255, 0, 128],
                [0, 0, 255, 255],
            ],
        );
        let (w, h) = (7u32, 5u32);
        let idx: Vec<u8> = (0..w * h).map(|i| (i % 4) as u8).collect();
        let bytes = encode_indexed_png(w, h, &idx, &pal).unwrap();
        let (plte, trns, back, depth, rw, rh) = read_back(&bytes);
        assert_eq!((rw, rh, depth), (w, h, 2), "four colours fit two bits");
        assert_eq!(back, idx);
        assert_eq!(plte, vec![0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255]);
        assert_eq!(
            trns,
            Some(vec![0, 255, 128]),
            "cut after the last non-opaque entry"
        );
    }

    #[test]
    fn bit_depth_follows_the_palette_size_and_opaque_palettes_have_no_trns() {
        for (n, depth) in [(2usize, 1u8), (3, 2), (16, 4), (17, 8), (256, 8)] {
            let pal = Palette::new("p", (0..n).map(|i| [i as u8, 0, 0, 255]));
            let idx: Vec<u8> = (0..9 * 3).map(|i| (i % n) as u8).collect();
            let bytes = encode_indexed_png(9, 3, &idx, &pal).unwrap();
            let (_, trns, back, d, ..) = read_back(&bytes);
            assert_eq!(d, depth, "{n} colours");
            assert_eq!(back, idx);
            assert!(trns.is_none());
        }
    }

    #[test]
    fn the_image_crate_opens_it_as_the_expected_picture() {
        let pal = Palette::new("p", [[10, 20, 30, 255], [200, 100, 50, 255]]);
        let bytes = encode_indexed_png(2, 2, &[0, 1, 1, 0], &pal).unwrap();
        let img = crate::decode_image_bytes(&bytes, 1000).unwrap();
        assert_eq!(&img.data[0..4], &[10, 20, 30, 255]);
        assert_eq!(&img.data[4..8], &[200, 100, 50, 255]);
        assert_eq!(&img.data[8..12], &[200, 100, 50, 255]);
    }

    #[test]
    fn exporting_a_picture_cuts_a_palette_and_the_file_has_at_most_that_many_colours() {
        let (w, h) = (24u32, 16u32);
        let pixels: Vec<[f32; 4]> = (0..w * h)
            .map(|i| {
                let (x, y) = ((i % w) as f32 / w as f32, (i / w) as f32 / h as f32);
                [x, y, 0.5 * x, 1.0]
            })
            .collect();
        let path = temp("cut.png");
        let n = write_indexed_png(
            &path,
            w,
            h,
            &pixels,
            &IndexedExport {
                palette: None,
                colours: 8,
                dither: Dither::FloydSteinberg { strength: 100 },
            },
        )
        .unwrap();
        assert!(n <= 8);
        let bytes = std::fs::read(&path).unwrap();
        let (plte, _, idx, depth, ..) = read_back(&bytes);
        assert_eq!(plte.len() / 3, n);
        assert!(depth <= 4);
        assert!(idx.iter().all(|&i| (i as usize) < n));
        // A second run gives the same bytes.
        let again = write_indexed_png(
            &path,
            w,
            h,
            &pixels,
            &IndexedExport {
                palette: None,
                colours: 8,
                dither: Dither::FloydSteinberg { strength: 100 },
            },
        )
        .unwrap();
        assert_eq!(again, n);
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn palette_files_round_trip_as_text_and_as_a_png_strip() {
        let pal = Palette::new("Round", [[1, 2, 3, 255], [4, 5, 6, 255], [7, 8, 9, 255]]);
        let t = temp("pal.txt");
        write_palette(&t, &pal).unwrap();
        assert_eq!(read_palette(&t).unwrap(), pal);
        let p = temp("strip.png");
        write_palette(&p, &pal).unwrap();
        let back = read_palette(&p).unwrap();
        assert_eq!(back.colours(), pal.colours());
        let _ = std::fs::remove_file(&t);
        let _ = std::fs::remove_file(&p);
        // Junk is refused, not panicked on.
        let bad = temp("bad.txt");
        std::fs::write(&bad, "hello world").unwrap();
        assert!(read_palette(&bad).is_err());
        let _ = std::fs::remove_file(&bad);
    }
}
