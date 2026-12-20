//! JPEG XL files: read with `jxl-oxide` (pure Rust), written lossless with `zune-jpegxl` (pure
//! Rust, modular mode only, so the files are larger than a lossy encoder would make them).
//!
//! A picture with more than 8 bits per sample opens with 16 bits per channel, others with 8. The
//! colours are converted to sRGB through the profile the decoder renders in (the one the file
//! names or embeds; an sRGB file is not touched). Only the first frame of an animated JPEG XL is
//! read; CMYK files are refused. Memory used while decoding is capped by an allocation tracker.

use std::path::Path;

use crate::{IoError, Rgba8Image, Rgba16Image};

/// Largest JPEG XL file read.
const MAX_FILE: u64 = 512 << 20;
/// Most memory the decoder may hold at once.
const MAX_DECODE_BYTES: usize = 3 << 30;

/// True when `bytes` start like a JPEG XL file (bare codestream or ISOBMFF container).
pub fn is_jxl(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0xFF, 0x0A])
        || bytes.starts_with(&[
            0, 0, 0, 0x0C, b'J', b'X', b'L', b' ', 0x0D, 0x0A, 0x87, 0x0A,
        ])
}

/// True when the file at `path` is a JPEG XL file (by its content).
pub fn is_jxl_file(path: &Path) -> bool {
    use std::io::Read;
    let mut head = [0u8; 12];
    let Ok(mut f) = std::fs::File::open(path) else {
        return false;
    };
    let n = f.read(&mut head).unwrap_or(0);
    is_jxl(&head[..n])
}

fn corrupt(why: impl Into<String>) -> IoError {
    IoError::Corrupt(why.into())
}

fn jxl_err(e: impl std::fmt::Display) -> IoError {
    corrupt(format!("cannot read the JPEG XL file: {e}"))
}

/// A decoded JPEG XL picture before it becomes 8 or 16 bits.
struct Decoded {
    width: u32,
    height: u32,
    /// RGBA, 16 bits per channel, in the profile `icc`.
    data: Vec<u16>,
    icc: Vec<u8>,
}

/// Opens the file and parses its header (frames are not rendered yet).
fn open(path: &Path) -> Result<jxl_oxide::JxlImage, IoError> {
    if std::fs::metadata(path)?.len() > MAX_FILE {
        return Err(corrupt("the JPEG XL file is too large"));
    }
    let bytes = std::fs::read(path)?;
    open_bytes(&bytes)
}

fn open_bytes(bytes: &[u8]) -> Result<jxl_oxide::JxlImage, IoError> {
    if !is_jxl(bytes) {
        return Err(corrupt("this is not a JPEG XL file"));
    }
    let image = jxl_oxide::JxlImage::builder()
        .alloc_tracker(jxl_oxide::AllocTracker::with_limit(MAX_DECODE_BYTES))
        .read(std::io::Cursor::new(bytes))
        .map_err(jxl_err)?;
    let (w, h) = (image.width(), image.height());
    if w == 0 || h == 0 {
        return Err(corrupt("the JPEG XL picture has no pixels"));
    }
    crate::check_size((w, h))?;
    Ok(image)
}

/// Whether the picture holds more than 8 bits per sample.
fn is_deep(image: &jxl_oxide::JxlImage) -> bool {
    image.image_header().metadata.bit_depth.bits_per_sample() > 8
}

fn decode(image: &jxl_oxide::JxlImage) -> Result<Decoded, IoError> {
    use jxl_oxide::PixelFormat;
    let format = image.pixel_format();
    if matches!(format, PixelFormat::Cmyk | PixelFormat::Cmyka) {
        return Err(corrupt(
            "CMYK JPEG XL files are not supported; convert the file to RGB first",
        ));
    }
    if image.num_loaded_keyframes() == 0 {
        return Err(corrupt("the JPEG XL file has no picture"));
    }
    let render = image.render_frame(0).map_err(jxl_err)?;
    let mut stream = render.stream();
    let (w, h, ch) = (stream.width(), stream.height(), stream.channels() as usize);
    crate::check_size((w, h))?;
    if !(1..=4).contains(&ch) {
        return Err(corrupt(
            "the JPEG XL picture has an unexpected number of channels",
        ));
    }
    let n = (w as usize) * (h as usize);
    let mut samples = vec![0u16; n * ch];
    stream.write_to_buffer(&mut samples);
    let mut data = Vec::with_capacity(n * 4);
    for px in samples.chunks_exact(ch) {
        let rgba = match ch {
            1 => [px[0], px[0], px[0], u16::MAX],
            2 => [px[0], px[0], px[0], px[1]],
            3 => [px[0], px[1], px[2], u16::MAX],
            _ => [px[0], px[1], px[2], px[3]],
        };
        data.extend_from_slice(&rgba);
    }
    Ok(Decoded {
        width: w,
        height: h,
        data,
        icc: image.rendered_icc(),
    })
}

/// Reads a JPEG XL file with more than 8 bits per sample at 16 bits per channel. `Ok(None)` when
/// it has 8 bits or fewer (use [`read`]).
pub fn read16(path: &Path) -> Result<Option<Rgba16Image>, IoError> {
    let image = open(path)?;
    if !is_deep(&image) {
        return Ok(None);
    }
    let d = decode(&image)?;
    let mut data = d.data;
    let mut source_profile = None;
    if let Ok(profile) = nvp_color::icc::SourceProfile::parse(&d.icc)
        && let Ok(true) = profile.convert_to_srgb16(&mut data)
    {
        source_profile = Some(profile.name().to_string());
    }
    Ok(Some(Rgba16Image {
        width: d.width,
        height: d.height,
        data,
        source_profile,
    }))
}

/// Reads a JPEG XL file at 8 bits per channel (the first frame of an animation).
pub fn read(path: &Path) -> Result<Rgba8Image, IoError> {
    let image = open(path)?;
    read_image(&image)
}

/// [`read`] of bytes in memory.
pub fn read_bytes(bytes: &[u8]) -> Result<Rgba8Image, IoError> {
    let image = open_bytes(bytes)?;
    read_image(&image)
}

fn read_image(image: &jxl_oxide::JxlImage) -> Result<Rgba8Image, IoError> {
    let d = decode(image)?;
    let mut data: Vec<u8> = d
        .data
        .iter()
        .map(|&v| ((u32::from(v) * 255 + 32_767) / 65_535) as u8)
        .collect();
    let mut source_profile = None;
    if let Ok(profile) = nvp_color::icc::SourceProfile::parse(&d.icc)
        && let Ok(true) = profile.convert_to_srgb(&mut data)
    {
        source_profile = Some(profile.name().to_string());
    }
    Ok(Rgba8Image {
        width: d.width,
        height: d.height,
        data,
        source_profile,
    })
}

/// Encodes RGBA pixels (sRGB, straight alpha) as a lossless JPEG XL file: 8 bits per channel,
/// or 16 when `rgba16` is given.
pub fn encode(
    width: u32,
    height: u32,
    rgba8: Option<&[u8]>,
    rgba16: Option<&[u16]>,
) -> Result<Vec<u8>, IoError> {
    use zune_core::bit_depth::BitDepth;
    use zune_core::colorspace::ColorSpace;
    use zune_core::options::EncoderOptions;
    let n = (width as usize) * (height as usize) * 4;
    let (bytes, depth): (Vec<u8>, BitDepth) = match (rgba16, rgba8) {
        (Some(d), _) if d.len() == n => (
            d.iter().flat_map(|s| s.to_ne_bytes()).collect(),
            BitDepth::Sixteen,
        ),
        (None, Some(d)) if d.len() == n => (d.to_vec(), BitDepth::Eight),
        _ => return Err(IoError::BadSize),
    };
    if width == 0 || height == 0 {
        return Err(IoError::BadSize);
    }
    let options = EncoderOptions::new(width as usize, height as usize, ColorSpace::RGBA, depth);
    let mut out = Vec::new();
    zune_jpegxl::JxlSimpleEncoder::new(&bytes, options)
        .encode(&mut out)
        .map_err(|e| corrupt(format!("cannot write the JPEG XL file: {e:?}")))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(w: u32, h: u32) -> Vec<u8> {
        let mut d = Vec::new();
        for y in 0..h {
            for x in 0..w {
                d.extend_from_slice(&[(x * 37) as u8, (y * 53) as u8, ((x + y) * 11) as u8, 200]);
            }
        }
        d
    }

    #[test]
    fn eight_bit_pictures_survive_a_round_trip_exactly() {
        let (w, h) = (23, 17);
        let px = picture(w, h);
        let bytes = encode(w, h, Some(&px), None).unwrap();
        assert!(is_jxl(&bytes));
        let back = read_bytes(&bytes).unwrap();
        assert_eq!((back.width, back.height), (w, h));
        assert_eq!(back.data, px);
    }

    #[test]
    fn sixteen_bit_pictures_open_deep_and_keep_their_fine_steps() {
        let (w, h) = (9, 5);
        let px: Vec<u16> = (0..w * h * 4).map(|i| (i * 1031 % 65_536) as u16).collect();
        let bytes = encode(w, h, None, Some(&px)).unwrap();
        let dir = std::env::temp_dir().join(format!("nvp-jxl16-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("deep.jxl");
        std::fs::write(&path, &bytes).unwrap();
        let back = read16(&path).unwrap().expect("a 16-bit picture");
        assert_eq!(back.data, px);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn damaged_and_foreign_files_give_errors_not_panics() {
        let px = picture(16, 16);
        let good = encode(16, 16, Some(&px), None).unwrap();
        assert!(read_bytes(b"not a picture").is_err());
        assert!(read_bytes(&[0xFF, 0x0A]).is_err());
        let mut seed = 0x1234_5678u32;
        for i in 0..200 {
            let mut bad = good.clone();
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let at = 2 + (seed as usize) % (bad.len() - 2);
            bad[at] ^= 1 << (i % 8);
            let _ = read_bytes(&bad);
            let _ = read_bytes(&good[..(seed as usize) % good.len()]);
        }
        assert!(encode(4, 4, Some(&[0; 3]), None).is_err());
    }
}
