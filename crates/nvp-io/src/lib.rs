//! File formats. Own format (.nvp), PSD import, and the open raster formats PNG, JPEG,
//! WebP and TIFF; SVG and PDF follow. Closed proprietary formats are not read.

use std::fmt;
use std::path::Path;

pub mod animation;
pub mod animstream;
pub mod audio;
pub mod brushes;
pub mod crunch;
pub mod cube;
mod datajson;
pub mod datasource;
pub mod indexed;
pub mod jxl;
pub use indexed::{IndexedExport, read_palette, write_indexed_png, write_palette};
pub mod animtemplate;
pub mod dxf_import;
pub mod kra;
pub mod lottie;
mod lzf;
pub mod macrofile;
pub mod memetemplate;
pub mod nvp;
pub mod openraster;
pub mod package;
pub mod pdf_import;
pub mod ps_import;
pub mod psd;
pub mod svg;
mod svg_prescan;
mod svg_raster;
pub mod svg_shapes;
mod tiff_meta;
mod tilebuf;
pub mod xcf;
mod xmldepth;

/// An 8-bit image: RGBA, straight alpha, sRGB-encoded colour. Same layout as a pixel layer.
pub struct Rgba8Image {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
    /// Set when the file carried another colour profile (such as Display P3) and the pixels
    /// were converted to sRGB: the profile's name.
    pub source_profile: Option<String>,
}

/// A 16-bit image: RGBA, straight alpha, sRGB-encoded colour, 16 bits per channel.
pub struct Rgba16Image {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u16>,
    /// See `Rgba8Image::source_profile`.
    pub source_profile: Option<String>,
}

/// A floating-point image: RGBA, straight alpha, LINEAR light, values may be above 1 (HDR).
pub struct Rgba32Image {
    pub width: u32,
    pub height: u32,
    pub data: Vec<f32>,
}

impl Rgba8Image {
    /// The image reduced (keeping its proportions) until neither side is longer than `max`
    /// pixels, or `self` when it fits. Colour is averaged on premultiplied values, so clear
    /// edges do not get dark rims. Returns whether it was reduced.
    pub fn fit_within(self, max: u32) -> (Self, bool) {
        let max = max.max(1);
        if self.width <= max && self.height <= max {
            return (self, false);
        }
        let k = f64::from(max) / f64::from(self.width.max(self.height));
        let nw = ((f64::from(self.width) * k).round() as u32).clamp(1, max);
        let nh = ((f64::from(self.height) * k).round() as u32).clamp(1, max);
        let mut premul = self.data;
        for p in premul.as_chunks_mut::<4>().0.iter_mut().map(|c| &mut c[..]) {
            let a = u32::from(p[3]);
            for c in &mut p[..3] {
                *c = ((u32::from(*c) * a + 127) / 255) as u8;
            }
        }
        let Some(buffer) = image::RgbaImage::from_raw(self.width, self.height, premul) else {
            return (
                Self {
                    width: 1,
                    height: 1,
                    data: vec![0; 4],
                    source_profile: self.source_profile,
                },
                true,
            );
        };
        let small = image::imageops::resize(&buffer, nw, nh, image::imageops::FilterType::Triangle);
        let mut data = small.into_raw();
        for p in data.as_chunks_mut::<4>().0.iter_mut().map(|c| &mut c[..]) {
            let a = u32::from(p[3]);
            if a > 0 && a < 255 {
                for c in &mut p[..3] {
                    *c = ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8;
                }
            }
        }
        (
            Self {
                width: nw,
                height: nh,
                data,
                source_profile: self.source_profile,
            },
            true,
        )
    }
}

#[derive(Debug)]
pub enum IoError {
    Image(image::ImageError),
    Io(std::io::Error),
    /// Pixel buffer does not match the stated size.
    BadSize,
    /// A file is damaged or not what it claims to be.
    Corrupt(String),
    /// A file was written by a newer version of the program.
    Color(nvp_color::icc::ColorError),
    TooNew {
        file: u32,
        supported: u32,
    },
    Zip(zip::result::ZipError),
}

impl fmt::Display for IoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IoError::Image(e) => write!(f, "{e}"),
            IoError::Io(e) => write!(f, "{e}"),
            IoError::BadSize => write!(f, "pixel buffer does not match the image size"),
            IoError::Corrupt(why) => write!(f, "{why}"),
            IoError::TooNew { file, supported } => write!(
                f,
                "this file uses format version {file}, but this program only understands up to {supported}; please update"
            ),
            IoError::Zip(e) => write!(f, "{e}"),
            IoError::Color(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for IoError {}

impl From<image::ImageError> for IoError {
    fn from(e: image::ImageError) -> Self {
        IoError::Image(e)
    }
}

impl From<nvp_color::icc::ColorError> for IoError {
    fn from(e: nvp_color::icc::ColorError) -> Self {
        IoError::Color(e)
    }
}

impl From<zip::result::ZipError> for IoError {
    fn from(e: zip::result::ZipError) -> Self {
        IoError::Zip(e)
    }
}

impl From<std::io::Error> for IoError {
    fn from(e: std::io::Error) -> Self {
        IoError::Io(e)
    }
}

/// A small preview of a picture file, for file dialogs.
pub struct Thumbnail {
    pub width: u32,
    pub height: u32,
    /// RGBA8, straight alpha, `width * height * 4` bytes.
    pub rgba: Vec<u8>,
    /// Size of the picture itself.
    pub original: (u32, u32),
}

/// Most pixels a picture may have for a preview to be made (decoding needs memory in
/// proportion), and the biggest file we will even open for one.
const THUMB_MAX_PIXELS: u64 = 100_000_000;
const THUMB_MAX_FILE: u64 = 512 << 20;

/// Makes a preview of a PNG, JPEG, WebP, TIFF or SVG file that fits in `max_side` x
/// `max_side`. Meant for a background thread: big files take a moment. Files that are too big
/// or not pictures give an error, never a crash.
pub fn thumbnail(path: &Path, max_side: u32) -> Result<Thumbnail, IoError> {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let max_side = max_side.clamp(8, 1024);
    if ext == "nvp" {
        let t = nvp::read_preview(path)
            .ok_or_else(|| IoError::Corrupt("the file has no preview".into()))?;
        return Ok(Thumbnail {
            width: t.width,
            height: t.height,
            rgba: t.rgba,
            original: (t.width, t.height),
        });
    }
    if ext == "svg" || ext == "svgz" {
        let (w, h) = svg::natural_size(path)?;
        let img = svg::rasterize(path, Some((max_side, max_side)))?;
        return Ok(Thumbnail {
            width: img.width,
            height: img.height,
            rgba: img.data,
            original: (w.round() as u32, h.round() as u32),
        });
    }
    if matches!(ext.as_str(), "pdf" | "ai" | "eps" | "ps" | "epsf" | "dxf") {
        // The first page, read like the import and drawn small.
        if std::fs::metadata(path)?.len() > THUMB_MAX_FILE {
            return Err(IoError::Corrupt(
                "the file is too large for a preview".into(),
            ));
        }
        return pdf_import::thumbnail(path, max_side);
    }
    if ext == "ora" || ext == "kra" || ext == "xcf" {
        // The merged picture inside the archive (an XCF file has none: its layers are drawn, so
        // only a moderate file is read for a preview).
        if ext == "xcf" && std::fs::metadata(path)?.len() > (64 << 20) {
            return Err(IoError::Corrupt(
                "the file is too large for a preview".into(),
            ));
        }
        if std::fs::metadata(path)?.len() > THUMB_MAX_FILE {
            return Err(IoError::Corrupt(
                "the file is too large for a preview".into(),
            ));
        }
        let full = if ext == "ora" {
            openraster::read_flat(path, false)?
        } else if ext == "xcf" {
            // No merged copy in the file: the layers are drawn.
            xcf::read_flat(path)?
        } else {
            kra::read_flat(path, false)?
        };
        let original = (full.width, full.height);
        let (small, _) = full.fit_within(max_side);
        return Ok(Thumbnail {
            width: small.width,
            height: small.height,
            rgba: small.data,
            original,
        });
    }
    if ext == "jxl" {
        if std::fs::metadata(path)?.len() > THUMB_MAX_FILE {
            return Err(IoError::Corrupt(
                "the file is too large for a preview".into(),
            ));
        }
        let full = jxl::read(path)?;
        let original = (full.width, full.height);
        let (small, _) = full.fit_within(max_side);
        return Ok(Thumbnail {
            width: small.width,
            height: small.height,
            rgba: small.data,
            original,
        });
    }
    if !matches!(
        ext.as_str(),
        "png" | "jpg" | "jpeg" | "webp" | "tif" | "tiff" | "gif"
    ) {
        return Err(IoError::Corrupt("not a picture file".into()));
    }
    if std::fs::metadata(path)?.len() > THUMB_MAX_FILE {
        return Err(IoError::Corrupt(
            "the file is too large for a preview".into(),
        ));
    }
    let (w, h) = image::ImageReader::open(path)?
        .with_guessed_format()?
        .into_dimensions()?;
    if u64::from(w) * u64::from(h) > THUMB_MAX_PIXELS {
        return Err(IoError::Corrupt(
            "the picture is too large for a preview".into(),
        ));
    }
    let full = image::ImageReader::open(path)?
        .with_guessed_format()?
        .decode()?;
    // `thumbnail` would also enlarge small pictures; they are shown as they are.
    let small = if w <= max_side && h <= max_side {
        full.into_rgba8()
    } else {
        full.thumbnail(max_side, max_side).into_rgba8()
    };
    Ok(Thumbnail {
        width: small.width(),
        height: small.height(),
        rgba: small.into_raw(),
        original: (w, h),
    })
}

/// Reads a PNG, JPEG, WebP or TIFF file (format chosen from the content, not the extension).
/// Decodes a picture held in memory (PNG, JPEG, WebP or TIFF), for example one an AI service
/// returned. Pictures over `max_pixels` are refused before they are decoded.
pub fn decode_image_bytes(bytes: &[u8], max_pixels: u64) -> Result<Rgba8Image, IoError> {
    use image::ImageDecoder;
    if jxl::is_jxl(bytes) {
        let img = jxl::read_bytes(bytes)?;
        if u64::from(img.width) * u64::from(img.height) > max_pixels {
            return Err(IoError::Corrupt("the picture is too big".into()));
        }
        return Ok(img);
    }
    refuse_avif(bytes)?;
    let decoder = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()?
        .into_decoder()?;
    let (w, h) = decoder.dimensions();
    if u64::from(w) * u64::from(h) > max_pixels {
        return Err(IoError::Corrupt("the picture is too big".into()));
    }
    let img = image::DynamicImage::from_decoder(decoder)?.into_rgba8();
    Ok(Rgba8Image {
        width: img.width(),
        height: img.height(),
        data: img.into_raw(),
        source_profile: None,
    })
}

/// The picture as the bytes of a PNG file (colour as it is, straight alpha).
pub fn encode_png(img: &Rgba8Image) -> Result<Vec<u8>, IoError> {
    use image::ImageEncoder;
    if img.data.len() != (img.width as usize) * (img.height as usize) * 4 {
        return Err(IoError::BadSize);
    }
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out).write_image(
        &img.data,
        img.width,
        img.height,
        image::ExtendedColorType::Rgba8,
    )?;
    Ok(out)
}

/// Reads a PNG or TIFF with 16 bits per channel at full precision (an embedded profile is applied
/// like in `read_image`). `Ok(None)` when the file is not 16-bit (use `read_image`).
pub fn read_image16(path: &Path) -> Result<Option<Rgba16Image>, IoError> {
    use image::ImageDecoder;
    if jxl::is_jxl_file(path) {
        return jxl::read16(path);
    }
    let mut decoder = image::ImageReader::open(path)?
        .with_guessed_format()?
        .into_decoder()?;
    let deep = matches!(
        decoder.color_type(),
        image::ColorType::L16
            | image::ColorType::La16
            | image::ColorType::Rgb16
            | image::ColorType::Rgba16
    );
    if !deep {
        return Ok(None);
    }
    check_size(decoder.dimensions())?;
    let mut icc = decoder.icc_profile().ok().flatten();
    let img = image::DynamicImage::from_decoder(decoder)?.into_rgba16();
    if icc.is_none() {
        icc = tiff_meta::icc_profile_file(path);
    }
    let (width, height) = (img.width(), img.height());
    let mut data = img.into_raw();
    let mut source_profile = None;
    if let Some(icc) = icc
        && let Ok(profile) = nvp_color::icc::SourceProfile::parse(&icc)
        && let Ok(true) = profile.convert_to_srgb16(&mut data)
    {
        source_profile = Some(profile.name().to_string());
    }
    Ok(Some(Rgba16Image {
        width,
        height,
        data,
        source_profile,
    }))
}

/// Reads a picture with floating-point samples at full precision: a Radiance `.hdr` file or a
/// TIFF with 32-bit float channels (values are taken as linear light). `Ok(None)` when the file
/// is something else (use `read_image16` or `read_image`).
pub fn read_image_f32(path: &Path) -> Result<Option<Rgba32Image>, IoError> {
    let mut head = [0u8; 16];
    let n = {
        use std::io::Read;
        std::fs::File::open(path)?.read(&mut head)?
    };
    let head = &head[..n];
    if matches!(head.get(..4), Some(b"II*\0" | b"MM\0*")) {
        return read_tiff_f32(path);
    }
    let exr = head.starts_with(&[0x76, 0x2f, 0x31, 0x01]);
    if !exr && !head.starts_with(b"#?RADIANCE") && !head.starts_with(b"#?RGBE") {
        return Ok(None);
    }
    use image::ImageDecoder;
    let decoder = image::ImageReader::open(path)?
        .with_guessed_format()?
        .into_decoder()?;
    let (w, h) = decoder.dimensions();
    if u64::from(w) * u64::from(h) > MAX_PIXELS {
        return Err(IoError::Corrupt("the picture is too big".into()));
    }
    let img = image::DynamicImage::from_decoder(decoder)?.into_rgba32f();
    let (width, height) = (img.width(), img.height());
    let mut data = img.into_raw();
    for px in data.as_chunks_mut::<4>().0 {
        // Not-a-number or infinity would poison every sum that touches it.
        for v in px.iter_mut() {
            if !v.is_finite() {
                *v = 0.0;
            }
        }
        if exr {
            // OpenEXR files hold premultiplied colour.
            px[3] = px[3].clamp(0.0, 1.0);
            let a = px[3];
            if a > 0.0 {
                for v in &mut px[..3] {
                    *v /= a;
                }
            }
        }
    }
    Ok(Some(Rgba32Image {
        width,
        height,
        data,
    }))
}

/// A TIFF whose samples are 32-bit floats (grey, RGB or RGBA), read with the `tiff` crate.
fn read_tiff_f32(path: &Path) -> Result<Option<Rgba32Image>, IoError> {
    use tiff::decoder::{Decoder, DecodingResult};
    let file = std::io::BufReader::new(std::fs::File::open(path)?);
    let corrupt = |e: tiff::TiffError| IoError::Corrupt(format!("the TIFF cannot be read: {e}"));
    let mut dec = Decoder::new(file).map_err(corrupt)?;
    let (width, height) = dec.dimensions().map_err(corrupt)?;
    let color = dec.colortype().map_err(corrupt)?;
    let (channels, bits) = match color {
        tiff::ColorType::Gray(b) => (1usize, b),
        tiff::ColorType::GrayA(b) => (2, b),
        tiff::ColorType::RGB(b) => (3, b),
        tiff::ColorType::RGBA(b) => (4, b),
        _ => return Ok(None),
    };
    if bits != 32 {
        return Ok(None);
    }
    if u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(IoError::Corrupt("the picture is too big".into()));
    }
    let DecodingResult::F32(samples) = dec.read_image().map_err(corrupt)? else {
        return Ok(None); // 32-bit integers, not floats
    };
    let count = width as usize * height as usize;
    if samples.len() < count * channels {
        return Err(IoError::Corrupt("the TIFF has too little data".into()));
    }
    let clean = |v: f32| if v.is_finite() { v } else { 0.0 };
    let mut data = Vec::with_capacity(count * 4);
    for px in samples.chunks_exact(channels).take(count) {
        data.extend(match channels {
            1 => [clean(px[0]), clean(px[0]), clean(px[0]), 1.0],
            2 => [
                clean(px[0]),
                clean(px[0]),
                clean(px[0]),
                clean(px[1]).clamp(0.0, 1.0),
            ],
            3 => [clean(px[0]), clean(px[1]), clean(px[2]), 1.0],
            _ => [
                clean(px[0]),
                clean(px[1]),
                clean(px[2]),
                clean(px[3]).clamp(0.0, 1.0),
            ],
        });
    }
    Ok(Some(Rgba32Image {
        width,
        height,
        data,
    }))
}

/// The most pixels a floating-point picture may have (16 bytes each in memory).
const MAX_PIXELS: u64 = 100_000_000;

/// Refuses a picture larger than `MAX_PIXELS` from its header, before anything is decoded.
/// AVIF pictures are written but not read: the only mature AV1 decoders are C libraries (dav1d,
/// libaom) or need foreign-function calls, which this program does not build in. A clear message
/// instead of the decoder library's "format not supported".
fn refuse_avif(head: &[u8]) -> Result<(), IoError> {
    if head.len() >= 12 && &head[4..8] == b"ftyp" && matches!(&head[8..12], b"avif" | b"avis") {
        return Err(IoError::Corrupt(
            "AVIF pictures cannot be opened (this program only writes them); convert the file to PNG or WebP first".into(),
        ));
    }
    Ok(())
}

fn check_size((w, h): (u32, u32)) -> Result<(), IoError> {
    if u64::from(w) * u64::from(h) > MAX_PIXELS {
        return Err(IoError::Corrupt("the picture is too big".into()));
    }
    Ok(())
}

/// Writes linear RGBA float pixels (straight alpha) as a 32-bit floating-point TIFF.
pub fn write_tiff_f32(
    path: &Path,
    width: u32,
    height: u32,
    pixels: &[[f32; 4]],
) -> Result<(), IoError> {
    use tiff::encoder::{TiffEncoder, colortype::RGBA32Float};
    if pixels.len() != (width as usize) * (height as usize) {
        return Err(IoError::BadSize);
    }
    let file = std::io::BufWriter::new(std::fs::File::create(path)?);
    let corrupt = |e: tiff::TiffError| IoError::Corrupt(format!("the TIFF cannot be written: {e}"));
    let mut enc = TiffEncoder::new(file).map_err(corrupt)?;
    let flat: Vec<f32> = pixels.iter().flatten().copied().collect();
    enc.write_image::<RGBA32Float>(width, height, &flat)
        .map_err(corrupt)?;
    Ok(())
}

/// The picture over white (formats without transparency), mixed in the document's blend space:
/// linear light, or sRGB-encoded values for an sRGB-blended document (the result is linear
/// light either way).
fn over_white(pixels: &[[f32; 4]], blend: nvp_core::BlendSpace) -> Vec<[f32; 4]> {
    use nvp_color::{linear_to_srgb, srgb_to_linear};
    let encoded = blend.is_encoded();
    pixels
        .iter()
        .map(|p| {
            let a = p[3].clamp(0.0, 1.0);
            let over = |c: f32| {
                if encoded {
                    srgb_to_linear(linear_to_srgb(c) * a + (1.0 - a))
                } else {
                    c * a + (1.0 - a)
                }
            };
            [over(p[0]), over(p[1]), over(p[2]), 1.0]
        })
        .collect()
}

/// The luminance of a linear pixel, sRGB-encoded, 0..=1.
fn grey_of(p: &[f32; 4]) -> f32 {
    nvp_color::linear_to_srgb(0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2])
}

/// A greyscale picture: PNG (with alpha), TIFF or JPEG (flattened on white), 8 or 16 bits.
fn write_gray(
    path: &Path,
    format: ExportFormat,
    width: u32,
    height: u32,
    pixels: &[[f32; 4]],
    options: &ExportOptions,
) -> Result<(), IoError> {
    use image::{ExtendedColorType, ImageEncoder};
    let file = std::fs::File::create(path)?;
    let mut writer = std::io::BufWriter::new(file);
    let deep = options.sixteen_bit;
    let to16 = |v: f32| (v.clamp(0.0, 1.0) * 65535.0).round() as u16;
    let to8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    match format {
        ExportFormat::Png => {
            let enc = image::codecs::png::PngEncoder::new(&mut writer);
            if deep {
                let bytes: Vec<u8> = pixels
                    .iter()
                    .flat_map(|p| [to16(grey_of(p)), to16(p[3])])
                    .flat_map(u16::to_ne_bytes)
                    .collect();
                enc.write_image(&bytes, width, height, ExtendedColorType::La16)?;
            } else {
                let bytes: Vec<u8> = pixels
                    .iter()
                    .flat_map(|p| [to8(grey_of(p)), to8(p[3])])
                    .collect();
                enc.write_image(&bytes, width, height, ExtendedColorType::La8)?;
            }
        }
        ExportFormat::Tiff | ExportFormat::Jpeg => {
            let flat = over_white(pixels, options.blend);
            if format == ExportFormat::Jpeg {
                let bytes: Vec<u8> = flat.iter().map(|p| to8(grey_of(p))).collect();
                image::codecs::jpeg::JpegEncoder::new_with_quality(
                    &mut writer,
                    options.jpeg_quality.clamp(1, 100),
                )
                .write_image(&bytes, width, height, ExtendedColorType::L8)?;
            } else if deep {
                let bytes: Vec<u8> = flat
                    .iter()
                    .map(|p| to16(grey_of(p)))
                    .flat_map(u16::to_ne_bytes)
                    .collect();
                image::codecs::tiff::TiffEncoder::new(&mut writer).write_image(
                    &bytes,
                    width,
                    height,
                    ExtendedColorType::L16,
                )?;
            } else {
                let bytes: Vec<u8> = flat.iter().map(|p| to8(grey_of(p))).collect();
                image::codecs::tiff::TiffEncoder::new(&mut writer).write_image(
                    &bytes,
                    width,
                    height,
                    ExtendedColorType::L8,
                )?;
            }
        }
        _ => {
            return Err(IoError::Corrupt(
                "a greyscale picture can be saved as PNG, TIFF or JPEG".into(),
            ));
        }
    }
    std::io::Write::flush(&mut writer)?;
    Ok(())
}

/// A CMYK picture as a TIFF with the print profile embedded (transparent parts become white).
#[allow(clippy::too_many_arguments)]
fn write_cmyk_tiff(
    path: &Path,
    format: ExportFormat,
    width: u32,
    height: u32,
    pixels: &[[f32; 4]],
    icc: &[u8],
    intent: nvp_core::Intent,
    options: &ExportOptions,
) -> Result<(), IoError> {
    use tiff::encoder::{
        TiffEncoder,
        colortype::{CMYK8, CMYK16},
    };
    if format != ExportFormat::Tiff {
        return Err(IoError::Corrupt(
            "a CMYK picture can be saved as a TIFF file (.tif)".into(),
        ));
    }
    let inks = nvp_color::view::encode_cmyk(&over_white(pixels, options.blend), icc, intent)?;
    let corrupt = |e: tiff::TiffError| IoError::Corrupt(format!("the TIFF cannot be written: {e}"));
    let file = std::io::BufWriter::new(std::fs::File::create(path)?);
    let mut enc = TiffEncoder::new(file).map_err(corrupt)?;
    if options.sixteen_bit {
        let data: Vec<u16> = inks.iter().map(|v| (v * 65535.0).round() as u16).collect();
        let mut img = enc.new_image::<CMYK16>(width, height).map_err(corrupt)?;
        img.encoder()
            .write_tag(tiff::tags::Tag::IccProfile, icc)
            .map_err(corrupt)?;
        img.write_data(&data).map_err(corrupt)?;
    } else {
        let data: Vec<u8> = inks.iter().map(|v| (v * 255.0).round() as u8).collect();
        let mut img = enc.new_image::<CMYK8>(width, height).map_err(corrupt)?;
        img.encoder()
            .write_tag(tiff::tags::Tag::IccProfile, icc)
            .map_err(corrupt)?;
        img.write_data(&data).map_err(corrupt)?;
    }
    Ok(())
}

/// Writes linear RGBA float pixels as an OpenEXR file (32-bit float channels; the colour is
/// stored multiplied by the alpha, as the format expects).
pub fn write_exr(path: &Path, width: u32, height: u32, pixels: &[[f32; 4]]) -> Result<(), IoError> {
    use image::ImageEncoder;
    if pixels.len() != (width as usize) * (height as usize) {
        return Err(IoError::BadSize);
    }
    let bytes: Vec<u8> = pixels
        .iter()
        .flat_map(|p| {
            let a = p[3].clamp(0.0, 1.0);
            [p[0] * a, p[1] * a, p[2] * a, a]
        })
        .flat_map(f32::to_ne_bytes)
        .collect();
    let file = std::io::BufWriter::new(std::fs::File::create(path)?);
    image::codecs::openexr::OpenExrEncoder::new(file).write_image(
        &bytes,
        width,
        height,
        image::ExtendedColorType::Rgba32F,
    )?;
    Ok(())
}

/// Writes linear pixels as a Radiance `.hdr` file (RGB with a shared exponent; no alpha: the
/// colour is multiplied by the alpha, which is what the picture looks like over black).
pub fn write_hdr(path: &Path, width: u32, height: u32, pixels: &[[f32; 4]]) -> Result<(), IoError> {
    if pixels.len() != (width as usize) * (height as usize) {
        return Err(IoError::BadSize);
    }
    let rgb: Vec<image::Rgb<f32>> = pixels
        .iter()
        .map(|p| image::Rgb([p[0] * p[3], p[1] * p[3], p[2] * p[3]]))
        .collect();
    let file = std::io::BufWriter::new(std::fs::File::create(path)?);
    image::codecs::hdr::HdrEncoder::new(file).encode(&rgb, width as usize, height as usize)?;
    Ok(())
}

pub fn read_image(path: &Path) -> Result<Rgba8Image, IoError> {
    use image::ImageDecoder;
    if jxl::is_jxl_file(path) {
        return jxl::read(path);
    }
    {
        use std::io::Read;
        let mut head = [0u8; 16];
        let n = std::fs::File::open(path)?.read(&mut head)?;
        refuse_avif(&head[..n])?;
    }
    let mut decoder = image::ImageReader::open(path)?
        .with_guessed_format()?
        .into_decoder()?;
    // An embedded colour profile is applied if there is one and it is usable; a damaged or
    // unusable profile never stops the picture from opening (it is then taken as sRGB).
    check_size(decoder.dimensions())?;
    let mut icc = decoder.icc_profile().ok().flatten();
    let img = image::DynamicImage::from_decoder(decoder)?.into_rgba8();
    if icc.is_none() {
        // The decoder misses profiles stored in some TIFF layouts: look for it ourselves.
        icc = tiff_meta::icc_profile_file(path);
    }
    let (width, height) = (img.width(), img.height());
    let mut data = img.into_raw();
    let mut source_profile = None;
    if let Some(icc) = icc
        && let Ok(profile) = nvp_color::icc::SourceProfile::parse(&icc)
        && let Ok(true) = profile.convert_to_srgb(&mut data)
    {
        source_profile = Some(profile.name().to_string());
    }
    Ok(Rgba8Image {
        width,
        height,
        data,
        source_profile,
    })
}

/// Writes linear-light, straight-alpha pixels (as produced by the compositors) as an
/// sRGB PNG.
pub fn write_png_linear(
    path: &Path,
    width: u32,
    height: u32,
    pixels: &[[f32; 4]],
) -> Result<(), IoError> {
    if pixels.len() != (width as usize) * (height as usize) {
        return Err(IoError::BadSize);
    }
    let bytes: Vec<u8> = pixels
        .iter()
        .flat_map(|p| nvp_color::linear_to_rgba8(*p))
        .collect();
    image::save_buffer_with_format(
        path,
        &bytes,
        width,
        height,
        image::ExtendedColorType::Rgba8,
        image::ImageFormat::Png,
    )?;
    Ok(())
}

/// Image formats we can write, chosen from the file extension.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportFormat {
    Png,
    /// No transparency: the image is flattened onto white.
    Jpeg,
    /// Lossless.
    WebP,
    Tiff,
    /// Radiance HDR: floating point, no alpha.
    Hdr,
    /// OpenEXR: 32-bit floating point with alpha.
    Exr,
    /// GIF: 256 colours, one-bit transparency. A still picture, or an animation from the layers
    /// (`ExportOptions::animation`).
    Gif,
    /// AVIF (AV1 still picture), lossy with the JPEG quality, alpha kept. Written only.
    Avif,
    /// JPEG XL, lossless, 8 or 16 bits per channel.
    Jxl,
}

impl ExportFormat {
    /// Picks the format from a path's extension (case-insensitive).
    pub fn from_path(path: &Path) -> Option<Self> {
        match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "png" => Some(ExportFormat::Png),
            "jpg" | "jpeg" => Some(ExportFormat::Jpeg),
            "webp" => Some(ExportFormat::WebP),
            "tif" | "tiff" => Some(ExportFormat::Tiff),
            "hdr" => Some(ExportFormat::Hdr),
            "exr" => Some(ExportFormat::Exr),
            "gif" => Some(ExportFormat::Gif),
            "avif" => Some(ExportFormat::Avif),
            "jxl" => Some(ExportFormat::Jxl),
            _ => None,
        }
    }
}

/// Encoder speed for AVIF (1 slowest .. 10 fastest). The AV1 encoder is built without its
/// assembly code (no extra build tools), so a middle speed keeps exports quick.
pub const AVIF_SPEED: u8 = 7;

/// JPEG quality used for export unless told otherwise (1..=100).
pub const JPEG_QUALITY: u8 = 92;

/// The colour kind of an exported picture.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Output {
    /// RGB, converted to the export profile.
    #[default]
    Rgb,
    /// One grey channel (luminance in linear light).
    Gray,
    /// Four ink channels through a CMYK ICC profile (TIFF only).
    Cmyk {
        icc: std::sync::Arc<Vec<u8>>,
        intent: nvp_core::Intent,
    },
}

/// Choices for exporting a picture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportOptions {
    /// RGB, grey or CMYK.
    pub output: Output,
    /// 1..=100; only used for JPEG.
    pub jpeg_quality: u8,
    /// The colour profile the picture is converted to and which is embedded in the file.
    pub profile: nvp_color::icc::Profile,
    /// A profile from an ICC file; when set it is used instead of `profile`.
    pub custom: Option<std::sync::Arc<CustomProfile>>,
    /// 16 bits per channel (PNG and TIFF only; the other formats are 8-bit).
    pub sixteen_bit: bool,
    /// 32-bit floating point, linear light, values above 1 kept (TIFF only; `.hdr` always is).
    pub float32: bool,
    /// Write an indexed-colour PNG (palette + `tRNS`), mapping the picture onto a palette.
    /// Only for `.png`; `None` = ordinary RGBA.
    pub indexed: Option<IndexedExport>,
    /// The document's blend space: how a format without transparency (JPEG, CMYK, grey TIFF)
    /// puts the picture on white. `Linear` mixes in linear light (as before), `Srgb` mixes the
    /// encoded values like the canvas of an sRGB-blended document does.
    pub blend: nvp_core::BlendSpace,
    /// Write the visible top-level layers as the frames of an animation (`.gif`, or `.png` as
    /// APNG) instead of the flattened picture. Done by `animation::export`, which needs the
    /// document; `write_image_linear_with` refuses it.
    pub animation: Option<animation::AnimExport>,
    /// The output transform of a scene-referred (float) document: display-referred formats
    /// (everything but EXR, HDR and float TIFF) are written through it (`SceneView::encode`,
    /// file values: PQ gives the HDR10 signal). `None` = the sRGB curve as before.
    pub display: Option<nvp_core::SceneView>,
}

/// An ICC profile chosen by the user, with its description.
#[derive(Debug, PartialEq, Eq)]
pub struct CustomProfile {
    pub name: String,
    pub icc: Vec<u8>,
}

/// Largest ICC file accepted.
pub const MAX_ICC_FILE: u64 = 8 << 20;

impl CustomProfile {
    /// Reads and checks an ICC file for use as an export profile.
    pub fn load(path: &Path) -> Result<Self, IoError> {
        if std::fs::metadata(path)?.len() > MAX_ICC_FILE {
            return Err(IoError::Corrupt("the profile file is too large".into()));
        }
        let icc = std::fs::read(path)?;
        let name = nvp_color::icc::check_target_profile(&icc)?;
        Ok(Self { name, icc })
    }
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            jpeg_quality: JPEG_QUALITY,
            profile: nvp_color::icc::Profile::Srgb,
            custom: None,
            sixteen_bit: false,
            float32: false,
            output: Output::Rgb,
            indexed: None,
            blend: nvp_core::BlendSpace::Linear,
            animation: None,
            display: None,
        }
    }
}

/// Writes the composited canvas (linear light, straight alpha) to `path` in the format given by
/// its extension, as sRGB with default options.
pub fn write_image_linear(
    path: &Path,
    width: u32,
    height: u32,
    pixels: &[[f32; 4]],
) -> Result<(), IoError> {
    write_image_linear_with(path, width, height, pixels, &ExportOptions::default())
}

/// Turns linear pixels into the bytes of the export profile.
type Encoder = Box<dyn Fn(&[[f32; 4]]) -> Result<Vec<u8>, nvp_color::icc::ColorError>>;
/// The same with 16 bits per channel.
type Encoder16 = Box<dyn Fn(&[[f32; 4]]) -> Result<Vec<u16>, nvp_color::icc::ColorError>>;

/// Like `write_image_linear`, with a colour profile and JPEG quality. The profile is embedded in
/// the file, so other programs display the same colours.
pub fn write_image_linear_with(
    path: &Path,
    width: u32,
    height: u32,
    pixels: &[[f32; 4]],
    options: &ExportOptions,
) -> Result<(), IoError> {
    use image::{ExtendedColorType, ImageEncoder};
    let format = ExportFormat::from_path(path).ok_or_else(|| {
        IoError::Corrupt(
            "unknown file type: use .png, .jpg, .webp, .tif, .gif, .avif or .jxl".to_string(),
        )
    })?;
    if pixels.len() != (width as usize) * (height as usize) {
        return Err(IoError::BadSize);
    }
    // Floating-point files are written as they are: linear light, no profile conversion.
    if matches!(format, ExportFormat::Hdr | ExportFormat::Exr)
        || (format == ExportFormat::Tiff && options.float32)
    {
        return match format {
            ExportFormat::Hdr => write_hdr(path, width, height, pixels),
            ExportFormat::Exr => write_exr(path, width, height, pixels),
            _ => write_tiff_f32(path, width, height, pixels),
        };
    }
    if options.animation.is_some() {
        return Err(IoError::Corrupt(
            "an animation is written from the layers, not from one flattened picture".to_string(),
        ));
    }
    // A scene-referred picture through its output transform: the display values, given to the
    // encoders below as the linear sRGB light that encodes to exactly those values.
    let baked: Vec<[f32; 4]>;
    let pixels: &[[f32; 4]] = match options.display.filter(|v| !v.is_plain()) {
        Some(view) => {
            baked = pixels.iter().map(|p| view.bake(*p, false)).collect();
            &baked
        }
        None => pixels,
    };
    // GIF, AVIF and JPEG XL are written as plain sRGB (no profile is embedded).
    let srgb8 = || -> Vec<u8> {
        pixels
            .iter()
            .flat_map(|p| nvp_color::linear_to_rgba8(*p))
            .collect()
    };
    match format {
        ExportFormat::Gif => {
            let frame = animation::Frame {
                rgba: srgb8(),
                delay_ms: animation::DEFAULT_DELAY_MS,
            };
            let bytes =
                animation::encode_gif(width, height, &[frame], &animation::AnimExport::default())?;
            std::fs::write(path, bytes)?;
            return Ok(());
        }
        ExportFormat::Avif => {
            let mut out = Vec::new();
            image::codecs::avif::AvifEncoder::new_with_speed_quality(
                &mut out,
                AVIF_SPEED,
                options.jpeg_quality.clamp(1, 100),
            )
            .write_image(&srgb8(), width, height, ExtendedColorType::Rgba8)?;
            std::fs::write(path, out)?;
            return Ok(());
        }
        ExportFormat::Jxl => {
            let bytes = if options.sixteen_bit {
                let rgba: Vec<u16> = pixels
                    .iter()
                    .flat_map(|p| nvp_color::linear_to_rgba16(*p))
                    .collect();
                jxl::encode(width, height, None, Some(&rgba))?
            } else {
                jxl::encode(width, height, Some(&srgb8()), None)?
            };
            std::fs::write(path, bytes)?;
            return Ok(());
        }
        _ => {}
    }
    if let Some(ix) = &options.indexed {
        if format != ExportFormat::Png {
            return Err(IoError::Corrupt(
                "indexed colour is only available for PNG files".to_string(),
            ));
        }
        return write_indexed_png(path, width, height, pixels, ix).map(|_| ());
    }
    match &options.output {
        Output::Rgb => {}
        Output::Gray => return write_gray(path, format, width, height, pixels, options),
        Output::Cmyk { icc, intent } => {
            return write_cmyk_tiff(path, format, width, height, pixels, icc, *intent, options);
        }
    }
    let (icc, encode, encode16): (Vec<u8>, Encoder, Encoder16) = match &options.custom {
        Some(c) => {
            let bytes = c.icc.clone();
            let (for_encode, for_16) = (c.icc.clone(), c.icc.clone());
            (
                bytes,
                Box::new(move |px| nvp_color::icc::encode_linear_icc(px, &for_encode)),
                Box::new(move |px| nvp_color::icc::encode_linear_icc16(px, &for_16)),
            )
        }
        None => {
            let profile = options.profile;
            (
                profile.icc_bytes()?,
                Box::new(move |px| nvp_color::icc::encode_linear(px, profile)),
                Box::new(move |px| nvp_color::icc::encode_linear16(px, profile)),
            )
        }
    };
    // 16-bit samples as the bytes the encoders want (native byte order).
    let bytes16 = |v: Vec<u16>| -> Vec<u8> { v.iter().flat_map(|s| s.to_ne_bytes()).collect() };
    let embed = |e: Result<(), image::error::UnsupportedError>| {
        e.map_err(|e| IoError::Corrupt(format!("cannot embed the colour profile: {e}")))
    };
    let file = std::fs::File::create(path)?;
    let mut writer = std::io::BufWriter::new(file);
    match format {
        ExportFormat::Png => {
            let mut enc = image::codecs::png::PngEncoder::new(&mut writer);
            embed(enc.set_icc_profile(icc))?;
            if options.sixteen_bit {
                let rgba = bytes16(encode16(pixels)?);
                enc.write_image(&rgba, width, height, ExtendedColorType::Rgba16)?;
            } else {
                let rgba = encode(pixels)?;
                enc.write_image(&rgba, width, height, ExtendedColorType::Rgba8)?;
            }
        }
        ExportFormat::WebP => {
            let rgba = encode(pixels)?;
            let mut enc = image::codecs::webp::WebPEncoder::new_lossless(&mut writer);
            embed(enc.set_icc_profile(icc))?;
            enc.write_image(&rgba, width, height, ExtendedColorType::Rgba8)?;
        }
        ExportFormat::Tiff => {
            let mut enc = image::codecs::tiff::TiffEncoder::new(&mut writer);
            embed(enc.set_icc_profile(icc))?;
            if options.sixteen_bit {
                let rgba = bytes16(encode16(pixels)?);
                enc.write_image(&rgba, width, height, ExtendedColorType::Rgba16)?;
            } else {
                let rgba = encode(pixels)?;
                enc.write_image(&rgba, width, height, ExtendedColorType::Rgba8)?;
            }
        }
        ExportFormat::Hdr
        | ExportFormat::Exr
        | ExportFormat::Gif
        | ExportFormat::Avif
        | ExportFormat::Jxl => {}
        ExportFormat::Jpeg => {
            // JPEG has no alpha channel: flatten onto white in the document's blend space,
            // then convert.
            let flat = over_white(pixels, options.blend);
            let rgba = encode(&flat)?;
            let rgb: Vec<u8> = rgba
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|p| [p[0], p[1], p[2]])
                .collect();
            let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(
                &mut writer,
                options.jpeg_quality.clamp(1, 100),
            );
            embed(enc.set_icc_profile(icc))?;
            enc.write_image(&rgb, width, height, ExtendedColorType::Rgb8)?;
        }
    }
    std::io::Write::flush(&mut writer)?;
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    /// A PNG that is only a header claiming `w` x `h` grey pixels of `depth` bits.
    pub(crate) fn png_header_only(w: u32, h: u32, depth: u8) -> Vec<u8> {
        fn crc(data: &[u8]) -> u32 {
            let mut c = 0xFFFF_FFFFu32;
            for &b in data {
                c ^= u32::from(b);
                for _ in 0..8 {
                    c = if c & 1 != 0 {
                        0xEDB8_8320 ^ (c >> 1)
                    } else {
                        c >> 1
                    };
                }
            }
            !c
        }
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut chunk = |kind: &[u8], body: &[u8]| {
            out.extend_from_slice(&(body.len() as u32).to_be_bytes());
            let mut t = kind.to_vec();
            t.extend_from_slice(body);
            out.extend_from_slice(&t);
            out.extend_from_slice(&crc(&t).to_be_bytes());
        };
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&w.to_be_bytes());
        ihdr.extend_from_slice(&h.to_be_bytes());
        ihdr.extend_from_slice(&[depth, 0, 0, 0, 0]);
        chunk(b"IHDR", &ihdr);
        chunk(b"IDAT", &[0x78, 0x9C, 0x03, 0x00, 0x00, 0x00, 0x00, 0x01]);
        chunk(b"IEND", &[]);
        out
    }

    #[test]
    fn a_picture_larger_than_allowed_is_refused_from_its_header() {
        // 120 megapixels of 8-bit grey (120 MB to decode, under the image crate's own limit)
        // and of 16-bit grey: refused before decoding, with our own reason.
        let dir = std::env::temp_dir();
        for depth in [8u8, 16] {
            let path = dir.join(format!("nvp-io-huge-{depth}-{}.png", std::process::id()));
            std::fs::write(&path, png_header_only(15_000, 8_000, depth)).unwrap();
            let e = if depth == 8 {
                super::read_image(&path).map(|_| ()).unwrap_err()
            } else {
                super::read_image16(&path).map(|_| ()).unwrap_err()
            };
            assert!(e.to_string().contains("too big"), "{depth}: {e}");
            std::fs::remove_file(&path).ok();
        }
    }

    #[test]
    fn grey_and_cmyk_pictures_are_written_as_such() {
        let px: Vec<[f32; 4]> = vec![
            [1.0, 0.0, 0.0, 1.0],
            [0.0, 1.0, 0.0, 1.0],
            nvp_color::rgba8_to_linear([200, 100, 50, 255]),
            [1.0, 1.0, 1.0, 0.0],
        ];
        // Grey PNG: one grey value per pixel (the luminance), alpha kept.
        let path = temp("grey.png");
        let grey = ExportOptions {
            output: Output::Gray,
            ..Default::default()
        };
        write_image_linear_with(&path, 2, 2, &px, &grey).unwrap();
        let back = read_image(&path).unwrap();
        let want = |lin: [f32; 3]| {
            (nvp_color::linear_to_srgb(0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2]) * 255.0)
                .round() as u8
        };
        assert_eq!(back.data[0], want([1.0, 0.0, 0.0]));
        assert_eq!(&back.data[0..3], &[back.data[0]; 3], "r = g = b");
        assert_eq!(back.data[4], want([0.0, 1.0, 0.0]));
        assert_eq!(back.data[15], 0, "transparent stays transparent");
        std::fs::remove_file(&path).ok();
        // Grey TIFF and JPEG: written (over white), and WebP is refused with a reason.
        for name in ["grey.tif", "grey.jpg"] {
            let p = temp(name);
            write_image_linear_with(&p, 2, 2, &px, &grey).unwrap();
            assert!(read_image(&p).unwrap().data.len() == 16, "{name}");
            std::fs::remove_file(&p).ok();
        }
        assert!(write_image_linear_with(&temp("grey.webp"), 2, 2, &px, &grey).is_err());
        // CMYK TIFF: four samples per pixel, the profile embedded, ink values of the profile.
        let icc = include_bytes!("../../nvp-color/tests/fixtures/naive-cmyk.icc").to_vec();
        let cmyk = ExportOptions {
            output: Output::Cmyk {
                icc: std::sync::Arc::new(icc.clone()),
                intent: nvp_core::Intent::Perceptual,
            },
            ..Default::default()
        };
        let path = temp("cmyk.tif");
        write_image_linear_with(&path, 2, 2, &px, &cmyk).unwrap();
        let mut dec = tiff::decoder::Decoder::new(std::io::BufReader::new(
            std::fs::File::open(&path).unwrap(),
        ))
        .unwrap();
        assert_eq!(dec.colortype().unwrap(), tiff::ColorType::CMYK(8));
        let embedded = dec
            .get_tag_u8_vec(tiff::tags::Tag::IccProfile)
            .expect("the profile is embedded");
        assert_eq!(embedded, icc);
        let tiff::decoder::DecodingResult::U8(v) = dec.read_image().unwrap() else {
            panic!("8-bit samples")
        };
        assert_eq!(v.len(), 16);
        // The orange (200, 100, 50): C 0, M ~0.5, Y ~0.75, K ~0.22.
        let o = &v[8..12];
        assert!(
            o[0] < 12
                && o[1].abs_diff(127) < 14
                && o[2].abs_diff(191) < 14
                && o[3].abs_diff(56) < 14,
            "{o:?}"
        );
        // The transparent pixel is paper white: no ink.
        assert!(v[12..16].iter().all(|x| *x < 8), "{:?}", &v[12..16]);
        // 16 bits, and CMYK in other formats is refused with a reason.
        let deep = ExportOptions {
            sixteen_bit: true,
            ..cmyk.clone()
        };
        write_image_linear_with(&path, 2, 2, &px, &deep).unwrap();
        let mut dec = tiff::decoder::Decoder::new(std::io::BufReader::new(
            std::fs::File::open(&path).unwrap(),
        ))
        .unwrap();
        assert_eq!(dec.colortype().unwrap(), tiff::ColorType::CMYK(16));
        std::fs::remove_file(&path).ok();
        let err = write_image_linear_with(&temp("cmyk.png"), 2, 2, &px, &cmyk).unwrap_err();
        assert!(err.to_string().contains("TIFF"), "{err}");
    }

    #[test]
    fn floating_point_pictures_keep_values_above_one() {
        let src: Vec<[f32; 4]> = vec![
            [12.5, 0.25, 0.001, 1.0],
            [1.0, 1.0, 1.0, 1.0],
            [0.0, 0.0, 0.0, 1.0],
            [300.0, 40.0, 2.0, 1.0],
        ];
        // TIFF: exact, with alpha.
        let path = temp("hdr32.tif");
        let options = ExportOptions {
            float32: true,
            ..Default::default()
        };
        write_image_linear_with(&path, 2, 2, &src, &options).unwrap();
        let back = read_image_f32(&path).unwrap().expect("a float TIFF");
        assert_eq!((back.width, back.height), (2, 2));
        for (i, p) in src.iter().enumerate() {
            assert_eq!(&back.data[i * 4..i * 4 + 4], p, "pixel {i}");
        }
        std::fs::remove_file(&path).ok();
        // Radiance: shared exponent, within about one percent; alpha 1 stays.
        let path = temp("hdr32.hdr");
        write_image_linear_with(&path, 2, 2, &src, &ExportOptions::default()).unwrap();
        let back = read_image_f32(&path).unwrap().expect("a Radiance file");
        for (i, p) in src.iter().enumerate() {
            for (c, want) in p.iter().take(3).enumerate() {
                let got = back.data[i * 4 + c];
                assert!(
                    (got - want).abs() <= want.abs() * 0.02 + 0.02,
                    "{i}/{c}: {got} vs {want}"
                );
            }
        }
        std::fs::remove_file(&path).ok();
        // OpenEXR: exact, with alpha (stored premultiplied, read back straight).
        let path = temp("hdr32.exr");
        let with_alpha = vec![
            [20.0f32, 10.0, 5.0, 0.5],
            [0.25, 0.5, 1.0, 1.0],
            [0.0; 4],
            [3.0, 3.0, 3.0, 1.0],
        ];
        write_image_linear_with(&path, 2, 2, &with_alpha, &ExportOptions::default()).unwrap();
        let back = read_image_f32(&path).unwrap().expect("an OpenEXR file");
        assert_eq!((back.width, back.height), (2, 2));
        for (i, p) in with_alpha.iter().enumerate() {
            for (c, want) in p.iter().enumerate() {
                assert!(
                    (back.data[i * 4 + c] - want).abs() <= want.abs() * 1e-5 + 1e-6,
                    "{i}/{c}"
                );
            }
        }
        std::fs::remove_file(&path).ok();
        // 8- and 16-bit files are not floating point.
        let path = temp("not-float.png");
        write_png_linear(&path, 2, 2, &[[0.5; 4]; 4]).unwrap();
        assert!(read_image_f32(&path).unwrap().is_none());
        std::fs::remove_file(&path).ok();
        assert_eq!(
            ExportFormat::from_path(Path::new("a.HDR")),
            Some(ExportFormat::Hdr)
        );
    }

    #[test]
    fn sixteen_bit_pictures_keep_their_fine_steps_through_png_and_tiff() {
        // 8 sixteen-bit codes that are all the same 8-bit value.
        let codes: [u16; 4] = [0x7F00, 0x7F20, 0x7F80, 0x7FF0];
        let src: Vec<[f32; 4]> = codes
            .iter()
            .map(|&c| nvp_color::rgba16_to_linear([c, c, c, 65535]))
            .collect();
        for name in ["d16.png", "d16.tif"] {
            let path = temp(name);
            let options = ExportOptions {
                sixteen_bit: true,
                ..Default::default()
            };
            write_image_linear_with(&path, 4, 1, &src, &options).unwrap();
            let back = read_image16(&path).unwrap().expect("a 16-bit file");
            assert_eq!((back.width, back.height), (4, 1));
            for (i, &c) in codes.iter().enumerate() {
                let got = back.data[i * 4];
                assert!(got.abs_diff(c) <= 1, "{name}: {c:#x} came back as {got:#x}");
            }
            // The 8-bit reader still works on the same file.
            assert_eq!(read_image(&path).unwrap().data[0], 0x7F);
            std::fs::remove_file(&path).ok();
        }
        // An 8-bit file is not 16-bit.
        let path = temp("d8.png");
        write_png_linear(&path, 4, 1, &src).unwrap();
        assert!(read_image16(&path).unwrap().is_none());
        std::fs::remove_file(&path).ok();
    }

    use super::*;

    fn temp(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("nvp-io-test-{}-{name}", std::process::id()))
    }

    #[test]
    fn png_roundtrip_keeps_colour_and_alpha() {
        let path = temp("roundtrip.png");
        let src = [
            nvp_color::rgba8_to_linear([255, 0, 0, 255]),
            nvp_color::rgba8_to_linear([10, 200, 30, 128]),
            nvp_color::rgba8_to_linear([0, 0, 0, 0]),
            nvp_color::rgba8_to_linear([128, 128, 128, 255]),
        ];
        write_png_linear(&path, 2, 2, &src).unwrap();
        let back = read_image(&path).unwrap();
        std::fs::remove_file(&path).ok();
        assert_eq!((back.width, back.height), (2, 2));
        assert_eq!(&back.data[0..4], &[255, 0, 0, 255]);
        assert_eq!(&back.data[4..8], &[10, 200, 30, 128]);
        assert_eq!(back.data[11], 0, "transparent stays transparent");
        assert_eq!(&back.data[12..16], &[128, 128, 128, 255]);
    }

    #[test]
    fn wrong_buffer_size_is_an_error_not_a_panic() {
        let path = temp("bad.png");
        let err = write_png_linear(&path, 4, 4, &[[0.0; 4]; 3]);
        assert!(matches!(err, Err(IoError::BadSize)));
    }

    #[test]
    fn missing_or_garbage_files_are_errors() {
        assert!(read_image(&temp("does-not-exist.png")).is_err());
        let path = temp("garbage.png");
        std::fs::write(&path, b"this is not an image").unwrap();
        let r = read_image(&path);
        std::fs::remove_file(&path).ok();
        assert!(r.is_err());
    }

    #[test]
    fn export_formats_are_chosen_by_extension() {
        let f = |n: &str| ExportFormat::from_path(Path::new(n));
        assert_eq!(f("a.PNG"), Some(ExportFormat::Png));
        assert_eq!(f("a.jpeg"), Some(ExportFormat::Jpeg));
        assert_eq!(f("a.JPG"), Some(ExportFormat::Jpeg));
        assert_eq!(f("a.webp"), Some(ExportFormat::WebP));
        assert_eq!(f("dir.v2/a.tif"), Some(ExportFormat::Tiff));
        assert_eq!(f("a.bmp"), None);
        assert_eq!(f("noext"), None);
        assert!(matches!(
            write_image_linear(&temp("x.bmp"), 1, 1, &[[0.0; 4]]),
            Err(IoError::Corrupt(_))
        ));
    }

    #[test]
    fn every_export_format_round_trips() {
        let src: Vec<[f32; 4]> = [
            [255, 0, 0, 255],
            [10, 200, 30, 255],
            [0, 0, 255, 128],
            [128, 128, 128, 255],
        ]
        .iter()
        .map(|p| nvp_color::rgba8_to_linear(*p))
        .collect();
        for name in ["rt.png", "rt.webp", "rt.tif", "rt.jpg"] {
            let path = temp(name);
            write_image_linear(&path, 2, 2, &src).unwrap();
            let back = read_image(&path).unwrap();
            std::fs::remove_file(&path).ok();
            assert_eq!((back.width, back.height), (2, 2), "{name}");
            let px = |i: usize| &back.data[i * 4..i * 4 + 4];
            if name.ends_with("jpg") {
                // Lossy and without alpha: close, and the half-transparent blue is flattened
                // onto white, so it comes back as a light blue, fully opaque.
                assert!(
                    px(0)[0] > 235 && px(0)[1] < 25 && px(0)[2] < 25,
                    "{:?}",
                    px(0)
                );
                assert!(
                    px(2)[3] == 255 && px(2)[0] > 100 && px(2)[2] > 240,
                    "{:?}",
                    px(2)
                );
            } else {
                assert_eq!(px(0), &[255, 0, 0, 255], "{name}");
                assert_eq!(px(1), &[10, 200, 30, 255], "{name}");
                assert_eq!(px(2), &[0, 0, 255, 128], "{name}");
            }
        }
    }

    fn embedded_profile(path: &Path) -> Option<Vec<u8>> {
        use image::ImageDecoder;
        let mut d = image::ImageReader::open(path)
            .ok()?
            .with_guessed_format()
            .ok()?
            .into_decoder()
            .ok()?;
        d.icc_profile().ok().flatten().or_else(|| {
            // TIFF: the decoder misses what we wrote; look the way read_image does.
            std::fs::read(path)
                .ok()
                .and_then(|b| tiff_meta::icc_profile(&b))
        })
    }

    #[test]
    fn exports_embed_the_chosen_profile_and_importing_converts_back_to_srgb() {
        use nvp_color::icc::{Profile, SourceProfile};
        let colour = [200u8, 100, 50, 255];
        let src = vec![nvp_color::rgba8_to_linear(colour); 4];
        for (name, profile, tolerance) in [
            ("p3.png", Profile::DisplayP3, 2),
            ("p3.webp", Profile::DisplayP3, 2),
            ("p3.tif", Profile::DisplayP3, 2),
            ("adobe.jpg", Profile::AdobeRgb, 6), // JPEG is lossy
            ("srgb.png", Profile::Srgb, 0),
        ] {
            let path = temp(name);
            let options = ExportOptions {
                profile,
                ..Default::default()
            };
            write_image_linear_with(&path, 2, 2, &src, &options).unwrap();

            // The file carries the profile it was converted to ...
            let icc =
                embedded_profile(&path).unwrap_or_else(|| panic!("{name}: no profile embedded"));
            let embedded = SourceProfile::parse(&icc).unwrap();
            assert_eq!(embedded.is_srgb(), profile == Profile::Srgb, "{name}");

            // ... so opening it again gives back the original colour in sRGB.
            let back = read_image(&path).unwrap();
            std::fs::remove_file(&path).ok();
            assert_eq!(
                back.source_profile.is_some(),
                profile != Profile::Srgb,
                "{name}"
            );
            for c in 0..3 {
                assert!(
                    back.data[c].abs_diff(colour[c]) <= tolerance,
                    "{name} channel {c}: {:?} vs {colour:?}",
                    &back.data[..4]
                );
            }
        }
    }

    #[test]
    fn an_icc_file_can_be_the_export_profile() {
        use nvp_color::icc::Profile;
        let src: Vec<[f32; 4]> = [[200, 100, 50, 255], [10, 240, 90, 255], [0, 0, 0, 255]]
            .map(nvp_color::rgba8_to_linear)
            .to_vec();
        // A profile file on disk, here the one we can produce ourselves (Adobe RGB).
        let icc_path = temp("custom.icc");
        std::fs::write(&icc_path, Profile::AdobeRgb.icc_bytes().unwrap()).unwrap();
        let custom = CustomProfile::load(&icc_path).unwrap();
        assert!(!custom.name.is_empty());

        let via_file = temp("via-file.png");
        let via_builtin = temp("via-builtin.png");
        let opts = ExportOptions {
            custom: Some(std::sync::Arc::new(custom)),
            ..Default::default()
        };
        write_image_linear_with(&via_file, 3, 1, &src, &opts).unwrap();
        write_image_linear_with(
            &via_builtin,
            3,
            1,
            &src,
            &ExportOptions {
                profile: Profile::AdobeRgb,
                ..Default::default()
            },
        )
        .unwrap();
        let a = image::open(&via_file).unwrap().into_rgba8();
        let b = image::open(&via_builtin).unwrap().into_rgba8();
        assert_eq!(
            a.as_raw(),
            b.as_raw(),
            "same numbers as the built-in profile"
        );
        assert!(
            embedded_profile(&via_file).is_some(),
            "the profile is embedded"
        );

        // Files that are not usable profiles are refused with an error, never a crash.
        let junk = temp("junk.icc");
        std::fs::write(&junk, b"definitely not an ICC profile").unwrap();
        assert!(CustomProfile::load(&junk).is_err());
        let empty = temp("empty.icc");
        std::fs::write(&empty, b"").unwrap();
        assert!(CustomProfile::load(&empty).is_err());
        assert!(CustomProfile::load(&temp("missing.icc")).is_err());
        for p in [icc_path, via_file, via_builtin, junk, empty] {
            std::fs::remove_file(p).ok();
        }
    }

    #[test]
    fn the_exported_pixels_really_are_in_the_target_profile() {
        use nvp_color::icc::Profile;
        // Without the embedded profile being applied, a P3 export of sRGB (200,100,50) holds
        // different numbers (about 187,105,62) than an sRGB export.
        let src = vec![nvp_color::rgba8_to_linear([200, 100, 50, 255]); 1];
        let path = temp("raw-p3.png");
        write_image_linear_with(
            &path,
            1,
            1,
            &src,
            &ExportOptions {
                profile: Profile::DisplayP3,
                ..Default::default()
            },
        )
        .unwrap();
        let raw = image::open(&path).unwrap().into_rgba8(); // the file's own numbers, no colour management
        std::fs::remove_file(&path).ok();
        let p = raw.get_pixel(0, 0).0;
        assert!(
            p[0].abs_diff(187) <= 3 && p[1].abs_diff(105) <= 3 && p[2].abs_diff(62) <= 3,
            "{p:?}"
        );
    }

    #[test]
    fn pictures_without_a_usable_profile_open_unchanged() {
        // No profile at all.
        let plain = temp("plain.png");
        write_png_linear(
            &plain,
            1,
            1,
            &[nvp_color::rgba8_to_linear([10, 20, 30, 255])],
        )
        .unwrap();
        let img = read_image(&plain).unwrap();
        std::fs::remove_file(&plain).ok();
        assert_eq!(
            (&img.data[..4], img.source_profile.as_deref()),
            (&[10u8, 20, 30, 255][..], None)
        );

        // A garbage "profile" embedded in the file must not stop it from opening.
        let damaged = temp("damaged-icc.png");
        {
            use image::{ExtendedColorType, ImageEncoder};
            let file = std::fs::File::create(&damaged).unwrap();
            let mut enc = image::codecs::png::PngEncoder::new(file);
            enc.set_icc_profile(b"this is not an icc profile at all".to_vec())
                .unwrap();
            enc.write_image(&[10, 20, 30, 255], 1, 1, ExtendedColorType::Rgba8)
                .unwrap();
        }
        let img = read_image(&damaged).unwrap();
        std::fs::remove_file(&damaged).ok();
        assert_eq!(
            (&img.data[..4], img.source_profile.as_deref()),
            (&[10u8, 20, 30, 255][..], None)
        );
    }

    #[test]
    fn jpeg_puts_half_transparent_black_on_white_in_the_documents_blend_space() {
        let pixels = vec![[0.0f32, 0.0, 0.0, 0.5]; 16 * 16];
        let grey = |blend: nvp_core::BlendSpace, output: Output, name: &str| {
            let path = temp(name);
            let o = ExportOptions {
                jpeg_quality: 100,
                blend,
                output,
                ..Default::default()
            };
            write_image_linear_with(&path, 16, 16, &pixels, &o).unwrap();
            let v = image::open(&path).unwrap().into_rgb8().get_pixel(8, 8)[0];
            std::fs::remove_file(&path).ok();
            v
        };
        use nvp_core::BlendSpace::{Linear, Srgb};
        for (output, tag) in [(Output::Rgb, "rgb"), (Output::Gray, "grey")] {
            let lin = grey(Linear, output.clone(), &format!("lin-{tag}.jpg"));
            let enc = grey(Srgb, output, &format!("enc-{tag}.jpg"));
            assert!((186..=190).contains(&lin), "{tag} linear {lin}");
            assert!((126..=130).contains(&enc), "{tag} srgb {enc}");
        }
    }

    #[test]
    fn jpeg_quality_changes_the_file_size() {
        let pixels: Vec<[f32; 4]> = (0..64 * 64)
            .map(|i| {
                nvp_color::rgba8_to_linear([
                    (i * 7 % 256) as u8,
                    (i * 13 % 256) as u8,
                    (i % 256) as u8,
                    255,
                ])
            })
            .collect();
        let size = |q: u8| {
            let path = temp(&format!("q{q}.jpg"));
            let o = ExportOptions {
                jpeg_quality: q,
                ..Default::default()
            };
            write_image_linear_with(&path, 64, 64, &pixels, &o).unwrap();
            let n = std::fs::metadata(&path).unwrap().len();
            std::fs::remove_file(&path).ok();
            n
        };
        assert!(size(95) > size(30));
    }

    #[test]
    fn thumbnails_keep_the_proportions_and_refuse_non_pictures() {
        let src = vec![nvp_color::rgba8_to_linear([10, 200, 90, 255]); 400 * 100];
        let png = temp("thumb.png");
        write_image_linear(&png, 400, 100, &src).unwrap();
        let t = thumbnail(&png, 64).unwrap();
        assert_eq!((t.width, t.height), (64, 16));
        assert_eq!(t.original, (400, 100));
        assert_eq!(t.rgba.len(), 64 * 16 * 4);
        assert_eq!(&t.rgba[..4], &[10, 200, 90, 255]);
        // A small picture is not enlarged.
        let tiny = temp("thumb-tiny.png");
        write_image_linear(&tiny, 8, 8, &src[..64]).unwrap();
        let t = thumbnail(&tiny, 64).unwrap();
        assert_eq!((t.width, t.height), (8, 8));

        let svg_path = temp("thumb.svg");
        std::fs::write(
            &svg_path,
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="800" height="400"><rect width="800" height="400" fill="#f00"/></svg>"##,
        )
        .unwrap();
        let t = thumbnail(&svg_path, 100).unwrap();
        assert_eq!((t.width, t.height, t.original), (100, 50, (800, 400)));

        let junk = temp("thumb.png.txt");
        std::fs::write(&junk, b"hello").unwrap();
        assert!(thumbnail(&junk, 64).is_err());
        let fake = temp("fake.png");
        std::fs::write(&fake, b"not really a png").unwrap();
        assert!(thumbnail(&fake, 64).is_err());
        assert!(thumbnail(&temp("absent.png"), 64).is_err());
        for p in [png, tiny, svg_path, junk, fake] {
            std::fs::remove_file(p).ok();
        }
    }
}

#[cfg(test)]
mod fit_tests {
    use super::*;

    #[test]
    fn a_big_picture_is_reduced_to_fit_and_a_small_one_is_left_alone() {
        let img = |w: u32, h: u32, px: [u8; 4]| Rgba8Image {
            width: w,
            height: h,
            data: px.repeat((w * h) as usize),
            source_profile: None,
        };
        let (a, cut) = img(100, 50, [1, 2, 3, 255]).fit_within(200);
        assert!(!cut && (a.width, a.height) == (100, 50));
        let (b, cut) = img(1000, 400, [200, 100, 50, 255]).fit_within(250);
        assert!(
            cut && (b.width, b.height) == (250, 100),
            "{}x{}",
            b.width,
            b.height
        );
        assert_eq!(&b.data[..4], &[200, 100, 50, 255], "flat colour stays");
        // Half-clear colour keeps its colour (no dark rim from averaging straight alpha).
        let (c, _) = img(64, 64, [255, 0, 0, 128]).fit_within(16);
        let p = &c.data[..4];
        assert!(
            p[0] >= 250 && p[1] == 0 && (p[3] as i32 - 128).abs() <= 1,
            "{p:?}"
        );
        // A very thin picture keeps at least one pixel on its short side.
        let (d, _) = img(10_000, 3, [9, 9, 9, 255]).fit_within(100);
        assert_eq!((d.width, d.height), (100, 1));
    }
}
