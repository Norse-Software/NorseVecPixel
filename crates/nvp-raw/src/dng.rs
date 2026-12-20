//! Metadata of TIFF-based RAW files and the DNG sensor-data decoder.
//!
//! Written from the TIFF 6.0 specification, TIFF/EP (ISO 12234-2) for the CFA tags and the
//! Adobe DNG specification 1.4-1.7 (chapter 4 for the tags, chapter 5 "Mapping Raw Values to
//! Linear Reference Values" for linearisation, black and white levels).

use crate::tiff::{Ifd, Tiff};
use crate::{Format, MAX_PIXELS, RawError, RawInfo, ljpeg};

// TIFF / TIFF-EP / DNG tag numbers.
const NEW_SUBFILE_TYPE: u16 = 254;
const IMAGE_WIDTH: u16 = 256;
const IMAGE_LENGTH: u16 = 257;
const BITS_PER_SAMPLE: u16 = 258;
const COMPRESSION: u16 = 259;
const PHOTOMETRIC: u16 = 262;
const MAKE: u16 = 271;
const MODEL: u16 = 272;
const STRIP_OFFSETS: u16 = 273;
const ORIENTATION: u16 = 274;
const SAMPLES_PER_PIXEL: u16 = 277;
const ROWS_PER_STRIP: u16 = 278;
const STRIP_BYTE_COUNTS: u16 = 279;
const PLANAR_CONFIG: u16 = 284;
const SOFTWARE: u16 = 305;
const DATE_TIME: u16 = 306;
const PREDICTOR: u16 = 317;
const TILE_WIDTH: u16 = 322;
const TILE_LENGTH: u16 = 323;
const TILE_OFFSETS: u16 = 324;
const TILE_BYTE_COUNTS: u16 = 325;
const SAMPLE_FORMAT: u16 = 339;
const CFA_REPEAT_DIM: u16 = 33421;
const CFA_PATTERN: u16 = 33422;
const EXPOSURE_TIME: u16 = 33434;
const F_NUMBER: u16 = 33437;
const ISO: u16 = 34855;
const DATE_ORIGINAL: u16 = 36867;
const FOCAL_LENGTH: u16 = 37386;
const LENS_MODEL: u16 = 42036;
const DNG_VERSION: u16 = 50706;
const UNIQUE_MODEL: u16 = 50708;
const CFA_PLANE_COLOR: u16 = 50710;
const CFA_LAYOUT: u16 = 50711;
const LINEARIZATION: u16 = 50712;
const BLACK_REPEAT_DIM: u16 = 50713;
const BLACK_LEVEL: u16 = 50714;
const BLACK_DELTA_H: u16 = 50715;
const BLACK_DELTA_V: u16 = 50716;
const WHITE_LEVEL: u16 = 50717;
const DEFAULT_SCALE: u16 = 50718;
const CROP_ORIGIN: u16 = 50719;
const CROP_SIZE: u16 = 50720;
const COLOR_MATRIX_1: u16 = 50721;
const COLOR_MATRIX_2: u16 = 50722;
const CAMERA_CAL_1: u16 = 50723;
const CAMERA_CAL_2: u16 = 50724;
const ANALOG_BALANCE: u16 = 50727;
const AS_SHOT_NEUTRAL: u16 = 50728;
const AS_SHOT_WHITE_XY: u16 = 50729;
const BASELINE_EXPOSURE: u16 = 50730;
/// ProfileGainTableMap (DNG 1.6): a local tone map written by phone cameras.
const PROFILE_GAIN_TABLE_MAP: u16 = 52525;
const ILLUMINANT_1: u16 = 50778;
const ILLUMINANT_2: u16 = 50779;
const ACTIVE_AREA: u16 = 50829;
const FORWARD_MATRIX_1: u16 = 50964;
const FORWARD_MATRIX_2: u16 = 50965;

const PHOTOMETRIC_CFA: u32 = 32803;
const PHOTOMETRIC_LINEAR_RAW: u32 = 34892;

/// A colour filter array pattern of at most 2 x 2 cells. Colours: 0 red, 1 green, 2 blue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cfa {
    pub width: usize,
    pub height: usize,
    /// Row-major colours of the cells (only `width * height` are used).
    pub pattern: [u8; 4],
}

impl Cfa {
    /// The colour of pixel (x, y).
    #[inline]
    pub fn colour(&self, x: usize, y: usize) -> usize {
        usize::from(self.pattern[(y % self.height) * self.width + x % self.width])
    }

    /// The same pattern seen from an origin moved by (dx, dy) pixels.
    pub fn shifted(&self, dx: usize, dy: usize) -> Cfa {
        let mut p = [0u8; 4];
        for y in 0..self.height {
            for x in 0..self.width {
                p[y * self.width + x] = self.colour(x + dx, y + dy) as u8;
            }
        }
        Cfa {
            pattern: p,
            ..*self
        }
    }

    /// True for a Bayer pattern: 2 x 2 with the two greens on a diagonal.
    pub fn is_bayer(&self) -> bool {
        if self.width != 2 || self.height != 2 {
            return false;
        }
        let p = self.pattern;
        let mut sorted = p;
        sorted.sort_unstable();
        sorted == [0, 1, 1, 2] && ((p[0] == 1 && p[3] == 1) || (p[1] == 1 && p[2] == 1))
    }

    /// "RGGB" and so on.
    pub fn name(&self) -> String {
        (0..self.width * self.height)
            .map(|i| ['R', 'G', 'B'][usize::from(self.pattern[i]).min(2)])
            .collect()
    }
}

/// The colour description of a DNG (chapter 6 of the DNG specification). Matrices are row-major
/// 3 x 3; `None` = absent.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ColourInfo {
    pub color_matrix: [Option<[f64; 9]>; 2],
    pub forward_matrix: [Option<[f64; 9]>; 2],
    pub camera_calibration: [Option<[f64; 9]>; 2],
    /// EXIF light source codes of the two calibrations (0 = unknown).
    pub illuminant: [u32; 2],
    pub analog_balance: [f64; 3],
    pub as_shot_neutral: Option<[f64; 3]>,
    pub as_shot_white_xy: Option<[f64; 2]>,
    pub baseline_exposure: f64,
    /// ProfileGainTableMap: the local tone map of phone cameras (Apple ProRAW).
    pub gain_map: Option<std::sync::Arc<GainMap>>,
}

/// A DNG 1.6 ProfileGainTableMap: per map point a table of gains by pixel weight. The map
/// covers the picture in fractions of its height and width.
#[derive(Clone, Debug, PartialEq)]
pub struct GainMap {
    pub points_v: usize,
    pub points_h: usize,
    pub spacing: [f64; 2],
    pub origin: [f64; 2],
    /// Table entries per map point.
    pub table: usize,
    /// Weights of R, G, B, the smallest and the largest channel.
    pub weights: [f32; 5],
    /// `points_v * points_h * table` gains, row-major.
    pub gains: Vec<f32>,
}

impl GainMap {
    /// Reads the tag's bytes (always big-endian); `None` when they do not fit together.
    pub fn parse(b: &[u8]) -> Option<GainMap> {
        let u32_at = |at: usize| Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?));
        let f32_at = |at: usize| Some(f32::from_bits(u32_at(at)?));
        let f64_at = |at: usize| Some(f64::from_be_bytes(b.get(at..at + 8)?.try_into().ok()?));
        let (v, h, n) = (
            u32_at(0)? as usize,
            u32_at(4)? as usize,
            u32_at(40)? as usize,
        );
        if v == 0 || h == 0 || n < 2 || v > 256 || h > 256 || n > 4096 {
            return None;
        }
        let count = v.checked_mul(h)?.checked_mul(n)?;
        if b.len() < 64 + count * 4 {
            return None;
        }
        let mut weights = [0f32; 5];
        for (i, w) in weights.iter_mut().enumerate() {
            *w = f32_at(44 + 4 * i)?;
        }
        let spacing = [f64_at(8)?, f64_at(16)?];
        let origin = [f64_at(24)?, f64_at(32)?];
        let gains: Vec<f32> = (0..count)
            .map(|i| f32_at(64 + 4 * i))
            .collect::<Option<_>>()?;
        let ok = weights.iter().all(|w| w.is_finite())
            && spacing.iter().chain(&origin).all(|x| x.is_finite())
            && gains.iter().all(|g| g.is_finite() && *g >= 0.0 && *g < 1e4);
        ok.then_some(GainMap {
            points_v: v,
            points_h: h,
            spacing,
            origin,
            table: n,
            weights,
            gains,
        })
    }

    /// The gain at normalised position (`fx`, `fy`) for a pixel of linear camera values.
    pub fn gain(&self, fx: f64, fy: f64, rgb: [f32; 3]) -> f32 {
        let w = self.weights;
        let (mn, mx) = (
            rgb[0].min(rgb[1]).min(rgb[2]),
            rgb[0].max(rgb[1]).max(rgb[2]),
        );
        let weight =
            (w[0] * rgb[0] + w[1] * rgb[1] + w[2] * rgb[2] + w[3] * mn + w[4] * mx).clamp(0.0, 1.0);
        let at = f64::from(weight) * (self.table - 1) as f64;
        let i0 = (at.floor() as usize).min(self.table - 2);
        let t = (at - i0 as f64) as f32;
        let cell = |r: usize, c: usize| {
            let base = (r * self.points_h + c) * self.table + i0;
            self.gains[base] * (1.0 - t) + self.gains[base + 1] * t
        };
        let pos = |f: f64, o: f64, sp: f64, n: usize| {
            let p = if sp > 0.0 { (f - o) / sp } else { 0.0 };
            let p = p.clamp(0.0, (n - 1) as f64);
            let i = (p.floor() as usize).min(n.saturating_sub(2));
            (i, (p - i as f64) as f32)
        };
        let (r, tr) = pos(fy, self.origin[0], self.spacing[0], self.points_v);
        let (c, tc) = pos(fx, self.origin[1], self.spacing[1], self.points_h);
        let (r1, c1) = (
            (r + 1).min(self.points_v - 1),
            (c + 1).min(self.points_h - 1),
        );
        let top = cell(r, c) * (1.0 - tc) + cell(r, c1) * tc;
        let bot = cell(r1, c) * (1.0 - tc) + cell(r1, c1) * tc;
        top * (1.0 - tr) + bot * tr
    }
}

/// Decoded sensor data, normalised: 0 = black level, 1 = white level (the clip point).
#[derive(Clone, Debug)]
pub struct RawImage {
    /// Size of the active area.
    pub width: usize,
    pub height: usize,
    /// 1 for colour filter array data, 3 for linear RGB (camera colour space).
    pub channels: usize,
    pub data: Vec<f32>,
    /// The pattern, relative to the active area's top-left pixel; `None` for linear data.
    pub cfa: Option<Cfa>,
    pub colour: ColourInfo,
    /// Default crop inside the active area: x, y, width, height.
    pub crop: [usize; 4],
    /// EXIF/TIFF orientation 1..8.
    pub orientation: u8,
    pub info: RawInfo,
}

impl RawImage {
    /// A small synthetic colour-filter picture (RGGB, a colour gradient with a grey patch), for
    /// tests and demonstrations of the develop window without a camera file.
    pub fn test_pattern(width: usize, height: usize) -> RawImage {
        let (width, height) = (width.max(2), height.max(2));
        let cfa = Cfa {
            width: 2,
            height: 2,
            pattern: [0, 1, 1, 2],
        };
        let mut data = vec![0f32; width * height];
        for y in 0..height {
            for x in 0..width {
                let (fx, fy) = (x as f32 / width as f32, y as f32 / height as f32);
                let grey = (0.35..0.65).contains(&fx) && (0.35..0.65).contains(&fy);
                let rgb = if grey {
                    [0.18, 0.18, 0.18]
                } else {
                    [0.05 + 0.6 * fx, 0.1 + 0.4 * fy, 0.6 - 0.5 * fx]
                };
                data[y * width + x] = rgb[cfa.colour(x, y)];
            }
        }
        let info = RawInfo {
            format: Format::Dng,
            make: Some("Test".into()),
            model: Some("Pattern".into()),
            software: None,
            date_time: None,
            iso: None,
            exposure_time: None,
            f_number: None,
            focal_length: None,
            lens: None,
            orientation: 1,
            raw_width: width as u32,
            raw_height: height as u32,
            bits_per_sample: 16,
            compression: 1,
            layout: cfa.name(),
            width: width as u32,
            height: height as u32,
            dng_version: Some("1.4.0.0".into()),
            as_shot_neutral: Some([1.0; 3]),
            baseline_exposure: 0.0,
            decodable: true,
            why_not: None,
            has_preview: false,
        };
        RawImage {
            width,
            height,
            channels: 1,
            data,
            cfa: Some(cfa),
            // No calibration (camera = sRGB), white balanced for a neutral grey.
            colour: ColourInfo {
                analog_balance: [1.0; 3],
                as_shot_neutral: Some([1.0; 3]),
                ..Default::default()
            },
            crop: [0, 0, width, height],
            orientation: 1,
            info,
        }
    }
}

fn damaged(why: impl Into<String>) -> RawError {
    RawError::Damaged(why.into())
}

/// Reads the metadata of a TIFF-based RAW file (DNG or a camera format).
pub fn read_info(data: &[u8]) -> Result<RawInfo, RawError> {
    let t = Tiff::parse(data)?;
    let mut info = base_info(&t);
    let preview = crate::preview::find_preview(&t);
    info.has_preview = preview.is_some();
    if info.format == Format::Dng {
        match dng_layout(&t) {
            Ok(l) => {
                info.raw_width = l.width as u32;
                info.raw_height = l.height as u32;
                info.bits_per_sample = l.bits;
                info.compression = l.compression;
                info.layout = l.describe();
                match check_decodable(&t, &l) {
                    Ok((cw, ch)) => {
                        info.decodable = true;
                        let (w, h) = if info.orientation >= 5 {
                            (ch, cw)
                        } else {
                            (cw, ch)
                        };
                        info.width = w as u32;
                        info.height = h as u32;
                    }
                    Err(e) => info.why_not = Some(e.to_string()),
                }
            }
            Err(e) => info.why_not = Some(e.to_string()),
        }
    } else {
        info.why_not = Some(format!(
            "{} sensor data is not decoded yet (only DNG is)",
            info.format.label()
        ));
        if let Some(ifd) = t
            .ifds
            .iter()
            .find(|i| !i.exif && t.uint(i, PHOTOMETRIC) == Some(PHOTOMETRIC_CFA))
        {
            info.raw_width = t.uint(ifd, IMAGE_WIDTH).unwrap_or(0);
            info.raw_height = t.uint(ifd, IMAGE_LENGTH).unwrap_or(0);
            info.bits_per_sample = t.uint(ifd, BITS_PER_SAMPLE).unwrap_or(0);
            info.compression = t.uint(ifd, COMPRESSION).unwrap_or(0);
            info.layout = "colour filter array".into();
        }
    }
    if !info.decodable
        && let Some(p) = preview
    {
        let (w, h) = if info.orientation >= 5 {
            (p.height, p.width)
        } else {
            (p.width, p.height)
        };
        info.width = w;
        info.height = h;
    }
    Ok(info)
}

fn base_info(t: &Tiff) -> RawInfo {
    let ifd0 = &t.ifds[0];
    let make = t.find_text(MAKE);
    let is_dng = t.ifds.iter().any(|i| i.get(DNG_VERSION).is_some());
    let format = if is_dng {
        Format::Dng
    } else if t.magic == 0x55 {
        Format::Panasonic
    } else if matches!(t.magic, 0x4F52 | 0x5352) {
        Format::Olympus
    } else {
        let m = make.clone().unwrap_or_default().to_ascii_lowercase();
        if m.starts_with("canon") {
            Format::Canon
        } else if m.starts_with("nikon") {
            Format::Nikon
        } else if m.starts_with("sony") {
            Format::Sony
        } else if m.starts_with("olympus") || m.starts_with("om digital") {
            Format::Olympus
        } else if m.starts_with("panasonic") || m.starts_with("leica") {
            Format::Panasonic
        } else if m.starts_with("pentax") || m.starts_with("ricoh") {
            Format::Pentax
        } else if m.starts_with("fujifilm") {
            Format::Fujifilm
        } else {
            Format::OtherTiff
        }
    };
    let dng_version = t
        .ifds
        .iter()
        .find_map(|i| t.uints(i, DNG_VERSION))
        .map(|v| {
            v.iter()
                .take(4)
                .map(|n| n.to_string())
                .collect::<Vec<_>>()
                .join(".")
        });
    let orientation = t
        .uint(ifd0, ORIENTATION)
        .filter(|o| (1..=8).contains(o))
        .unwrap_or(1) as u8;
    let model = t.find_text(MODEL).or_else(|| t.find_text(UNIQUE_MODEL));
    let neutral = t
        .find_nums(AS_SHOT_NEUTRAL)
        .filter(|v| v.len() == 3 && v.iter().all(|&x| x > 0.0))
        .map(|v| [v[0], v[1], v[2]]);
    RawInfo {
        format,
        make,
        model,
        software: t.find_text(SOFTWARE),
        date_time: t
            .find_text(DATE_ORIGINAL)
            .or_else(|| t.find_text(DATE_TIME)),
        iso: t.find_uint(ISO).filter(|&v| v > 0),
        exposure_time: t
            .find_nums(EXPOSURE_TIME)
            .and_then(|v| v.first().copied())
            .filter(|&v| v > 0.0),
        f_number: t
            .find_nums(F_NUMBER)
            .and_then(|v| v.first().copied())
            .filter(|&v| v > 0.0),
        focal_length: t
            .find_nums(FOCAL_LENGTH)
            .and_then(|v| v.first().copied())
            .filter(|&v| v > 0.0),
        lens: t.find_text(LENS_MODEL),
        orientation,
        raw_width: 0,
        raw_height: 0,
        bits_per_sample: 0,
        compression: 0,
        layout: String::new(),
        width: 0,
        height: 0,
        dng_version,
        as_shot_neutral: neutral,
        baseline_exposure: t
            .find_nums(BASELINE_EXPOSURE)
            .and_then(|v| v.first().copied())
            .filter(|v| v.abs() <= 10.0)
            .unwrap_or(0.0),
        decodable: false,
        why_not: None,
        has_preview: false,
    }
}

/// Where and how the main image of a DNG is stored.
struct Layout<'i> {
    ifd: &'i Ifd,
    width: usize,
    height: usize,
    spp: usize,
    bits: u32,
    compression: u32,
    photometric: u32,
}

impl Layout<'_> {
    fn describe(&self) -> String {
        match self.photometric {
            PHOTOMETRIC_CFA => "colour filter array".into(),
            PHOTOMETRIC_LINEAR_RAW => format!("linear raw, {} samples per pixel", self.spp),
            p => format!("photometric interpretation {p}"),
        }
    }
}

/// Finds the full-resolution raw image of a DNG: the largest directory with NewSubFileType 0
/// whose photometric interpretation is CFA or LinearRaw.
fn dng_layout<'t>(t: &'t Tiff) -> Result<Layout<'t>, RawError> {
    let mut best: Option<Layout> = None;
    for ifd in t.ifds.iter().filter(|i| !i.exif) {
        if t.uint(ifd, NEW_SUBFILE_TYPE).unwrap_or(0) != 0 {
            continue;
        }
        let Some(photometric) = t.uint(ifd, PHOTOMETRIC) else {
            continue;
        };
        if photometric != PHOTOMETRIC_CFA && photometric != PHOTOMETRIC_LINEAR_RAW {
            continue;
        }
        let width = t.uint(ifd, IMAGE_WIDTH).unwrap_or(0) as usize;
        let height = t.uint(ifd, IMAGE_LENGTH).unwrap_or(0) as usize;
        if width == 0 || height == 0 {
            continue;
        }
        let l = Layout {
            ifd,
            width,
            height,
            spp: t.uint(ifd, SAMPLES_PER_PIXEL).unwrap_or(1) as usize,
            bits: t.uint(ifd, BITS_PER_SAMPLE).unwrap_or(1),
            compression: t.uint(ifd, COMPRESSION).unwrap_or(1),
            photometric,
        };
        if best
            .as_ref()
            .is_none_or(|b| b.width * b.height < width * height)
        {
            best = Some(l);
        }
    }
    best.ok_or_else(|| damaged("the DNG has no raw image directory"))
}

/// Checks everything `decode` needs before any pixel is read. Returns the default crop size.
fn check_decodable(t: &Tiff, l: &Layout) -> Result<(usize, usize), RawError> {
    if (l.width as u64) * (l.height as u64) > MAX_PIXELS {
        return Err(RawError::TooBig(format!(
            "{} x {} pixels; at most {} megapixels are decoded",
            l.width,
            l.height,
            MAX_PIXELS / 1_000_000
        )));
    }
    if l.width > 65535 || l.height > 65535 {
        return Err(RawError::TooBig("a side longer than 65535 pixels".into()));
    }
    match l.photometric {
        PHOTOMETRIC_CFA if l.spp != 1 => {
            return Err(RawError::Unsupported(
                "CFA data with more than one sample per pixel".into(),
            ));
        }
        PHOTOMETRIC_LINEAR_RAW if l.spp != 3 => {
            return Err(RawError::Unsupported(format!(
                "linear raw data with {} samples per pixel (only 3 are decoded)",
                l.spp
            )));
        }
        _ => {}
    }
    if !(1..=16).contains(&l.bits) {
        return Err(RawError::Unsupported(format!("{} bits per sample", l.bits)));
    }
    if t.uint(l.ifd, SAMPLE_FORMAT).unwrap_or(1) == 3 {
        return Err(RawError::Unsupported("floating-point DNG data".into()));
    }
    if l.spp > 1 && t.uint(l.ifd, PLANAR_CONFIG).unwrap_or(1) != 1 {
        return Err(RawError::Unsupported(
            "planar (non-interleaved) samples".into(),
        ));
    }
    match l.compression {
        1 | 7 => {}
        8 | 32946 => {
            return Err(RawError::Unsupported(
                "deflate-compressed (floating-point) DNG data".into(),
            ));
        }
        34892 => return Err(RawError::Unsupported("lossy-compressed DNG data".into())),
        52546 => return Err(RawError::Unsupported("JPEG XL-compressed DNG data".into())),
        c => return Err(RawError::Unsupported(format!("compression {c}"))),
    }
    if t.uint(l.ifd, PREDICTOR).unwrap_or(1) != 1 {
        return Err(RawError::Unsupported("a TIFF predictor on raw data".into()));
    }
    if l.photometric == PHOTOMETRIC_CFA {
        cfa_of(t, l)?;
    }
    colour_planes(t)?;
    if let Some(s) = t
        .nums(l.ifd, DEFAULT_SCALE)
        .or_else(|| t.find_nums(DEFAULT_SCALE))
        && s.len() == 2
        && (s[0] - s[1]).abs() > 1e-6
    {
        return Err(RawError::Unsupported(
            "non-square pixels (DefaultScale)".into(),
        ));
    }
    let area = active_area(t, l)?;
    let crop = default_crop(t, l, &area);
    Ok((crop[2], crop[3]))
}

fn colour_planes(t: &Tiff) -> Result<(), RawError> {
    if let Some(cm) = t.find_nums(COLOR_MATRIX_1)
        && cm.len() != 9
    {
        return Err(RawError::Unsupported(format!(
            "a camera with {} colour planes (only 3 are decoded)",
            cm.len() / 3
        )));
    }
    Ok(())
}

fn cfa_of(t: &Tiff, l: &Layout) -> Result<Cfa, RawError> {
    let dim = t
        .uints(l.ifd, CFA_REPEAT_DIM)
        .filter(|d| d.len() == 2)
        .ok_or_else(|| damaged("CFA data without CFARepeatPatternDim"))?;
    let (rows, cols) = (dim[0] as usize, dim[1] as usize);
    if rows == 6 && cols == 6 {
        return Err(RawError::Unsupported(
            "X-Trans (6 x 6) colour filters".into(),
        ));
    }
    if rows != 2 || cols != 2 {
        return Err(RawError::Unsupported(format!(
            "a {rows} x {cols} colour filter pattern"
        )));
    }
    let pat = t
        .uints(l.ifd, CFA_PATTERN)
        .filter(|p| p.len() == 4)
        .ok_or_else(|| damaged("CFA data without a valid CFAPattern"))?;
    let planes = t
        .uints(l.ifd, CFA_PLANE_COLOR)
        .unwrap_or_else(|| vec![0, 1, 2]);
    let mut sorted = planes.clone();
    sorted.sort_unstable();
    if sorted != [0, 1, 2] {
        return Err(RawError::Unsupported(
            "colour filters other than red, green and blue".into(),
        ));
    }
    if t.uint(l.ifd, CFA_LAYOUT).unwrap_or(1) != 1 {
        return Err(RawError::Unsupported("a non-rectangular CFA layout".into()));
    }
    let mut pattern = [0u8; 4];
    for (i, &p) in pat.iter().enumerate() {
        // The pattern holds indices into CFAPlaneColor, which names the colour of each plane.
        let colour = planes
            .get(p as usize)
            .copied()
            .ok_or_else(|| damaged("CFAPattern names a missing plane"))?;
        pattern[i] = colour as u8;
    }
    let cfa = Cfa {
        width: 2,
        height: 2,
        pattern,
    };
    let mut seen = [false; 3];
    for &c in &pattern {
        seen[usize::from(c)] = true;
    }
    if !seen.iter().all(|&s| s) {
        return Err(RawError::Unsupported(format!(
            "the colour filter pattern {}",
            cfa.name()
        )));
    }
    Ok(cfa)
}

/// ActiveArea as (top, left, bottom, right), checked.
fn active_area(t: &Tiff, l: &Layout) -> Result<[usize; 4], RawError> {
    let a = match t.uints(l.ifd, ACTIVE_AREA) {
        Some(v) if v.len() == 4 => [v[0] as usize, v[1] as usize, v[2] as usize, v[3] as usize],
        Some(_) => return Err(damaged("ActiveArea does not have four numbers")),
        None => [0, 0, l.height, l.width],
    };
    if a[0] >= a[2] || a[1] >= a[3] || a[2] > l.height || a[3] > l.width {
        return Err(damaged("ActiveArea lies outside the image"));
    }
    Ok(a)
}

/// DefaultCropOrigin/Size relative to the active area, clamped into it: x, y, w, h.
fn default_crop(t: &Tiff, l: &Layout, area: &[usize; 4]) -> [usize; 4] {
    let (aw, ah) = (area[3] - area[1], area[2] - area[0]);
    let get = |tag| {
        t.nums(l.ifd, tag)
            .or_else(|| t.find_nums(tag))
            .filter(|v| v.len() == 2)
    };
    let origin = get(CROP_ORIGIN).unwrap_or_else(|| vec![0.0, 0.0]);
    let size = get(CROP_SIZE).unwrap_or_else(|| vec![aw as f64, ah as f64]);
    let x = (origin[0].max(0.0).round() as usize).min(aw - 1);
    let y = (origin[1].max(0.0).round() as usize).min(ah - 1);
    let w = (size[0].max(1.0).round() as usize).min(aw - x);
    let h = (size[1].max(1.0).round() as usize).min(ah - y);
    [x, y, w.max(1), h.max(1)]
}

fn matrix(t: &Tiff, tag: u16) -> Option<[f64; 9]> {
    let v = t.find_nums(tag)?;
    if v.len() != 9 || v.iter().all(|&x| x == 0.0) {
        return None;
    }
    let mut m = [0.0; 9];
    m.copy_from_slice(&v);
    Some(m)
}

fn colour_info(t: &Tiff) -> ColourInfo {
    let ab = t
        .find_nums(ANALOG_BALANCE)
        .filter(|v| v.len() == 3 && v.iter().all(|&x| x > 0.0))
        .map_or([1.0; 3], |v| [v[0], v[1], v[2]]);
    ColourInfo {
        color_matrix: [matrix(t, COLOR_MATRIX_1), matrix(t, COLOR_MATRIX_2)],
        forward_matrix: [matrix(t, FORWARD_MATRIX_1), matrix(t, FORWARD_MATRIX_2)],
        camera_calibration: [matrix(t, CAMERA_CAL_1), matrix(t, CAMERA_CAL_2)],
        illuminant: [
            t.find_uint(ILLUMINANT_1).unwrap_or(0),
            t.find_uint(ILLUMINANT_2).unwrap_or(0),
        ],
        analog_balance: ab,
        as_shot_neutral: t
            .find_nums(AS_SHOT_NEUTRAL)
            .filter(|v| v.len() == 3 && v.iter().all(|&x| x > 0.0 && x.is_finite()))
            .map(|v| [v[0], v[1], v[2]]),
        as_shot_white_xy: t
            .find_nums(AS_SHOT_WHITE_XY)
            .filter(|v| v.len() == 2 && v[0] > 0.0 && v[1] > 0.0 && v[0] + v[1] < 1.0)
            .map(|v| [v[0], v[1]]),
        baseline_exposure: t
            .find_nums(BASELINE_EXPOSURE)
            .and_then(|v| v.first().copied())
            .filter(|v| v.abs() <= 10.0)
            .unwrap_or(0.0),
        gain_map: t
            .ifds
            .iter()
            .find_map(|i| i.get(PROFILE_GAIN_TABLE_MAP))
            .and_then(|e| GainMap::parse(t.bytes(e)))
            .map(std::sync::Arc::new),
    }
}

/// Decodes the sensor data of a DNG file.
pub fn decode(data: &[u8]) -> Result<RawImage, RawError> {
    let t = Tiff::parse(data)?;
    let mut info = base_info(&t);
    if info.format != Format::Dng {
        return Err(RawError::Unsupported(format!(
            "{} sensor data (only DNG is decoded; the embedded preview can be opened)",
            info.format.label()
        )));
    }
    let l = dng_layout(&t)?;
    let (cw, ch) = check_decodable(&t, &l)?;
    let area = active_area(&t, &l)?;
    let crop = default_crop(&t, &l, &area);
    let stored = read_samples(&t, &l)?;
    let values = linearise(&t, &l, stored);
    let (data_f, aw, ah) = normalise(&t, &l, &values, &area)?;
    let cfa = if l.photometric == PHOTOMETRIC_CFA {
        // The CFA pattern is given for the image origin (TIFF/EP); move it to the active area.
        Some(cfa_of(&t, &l)?.shifted(area[1], area[0]))
    } else {
        None
    };
    info.has_preview = crate::preview::find_preview(&t).is_some();
    info.raw_width = l.width as u32;
    info.raw_height = l.height as u32;
    info.bits_per_sample = l.bits;
    info.compression = l.compression;
    info.layout = cfa.map_or_else(|| l.describe(), |c| c.name());
    info.decodable = true;
    let (w, h) = if info.orientation >= 5 {
        (ch, cw)
    } else {
        (cw, ch)
    };
    info.width = w as u32;
    info.height = h as u32;
    Ok(RawImage {
        width: aw,
        height: ah,
        channels: l.spp,
        data: data_f,
        cfa,
        colour: colour_info(&t),
        crop,
        orientation: info.orientation,
        info,
    })
}

/// The stored sample values of the whole image (width * height * spp), before linearisation.
fn read_samples(t: &Tiff, l: &Layout) -> Result<Vec<u16>, RawError> {
    let row_len = l.width * l.spp;
    let total = row_len * l.height;
    // Strips are tiles as wide as the image.
    let tiled = l.ifd.get(TILE_OFFSETS).is_some();
    let (tw, tl, offsets, counts) = if tiled {
        let tw = t.uint(l.ifd, TILE_WIDTH).unwrap_or(0) as usize;
        let tl = t.uint(l.ifd, TILE_LENGTH).unwrap_or(0) as usize;
        if tw == 0 || tl == 0 || tw > 65536 || tl > 65536 {
            return Err(damaged("bad tile size"));
        }
        (
            tw,
            tl,
            t.uints(l.ifd, TILE_OFFSETS).unwrap_or_default(),
            t.uints(l.ifd, TILE_BYTE_COUNTS).unwrap_or_default(),
        )
    } else {
        let rps = t
            .uint(l.ifd, ROWS_PER_STRIP)
            .map_or(l.height, |r| (r as usize).clamp(1, l.height));
        (
            l.width,
            rps,
            t.uints(l.ifd, STRIP_OFFSETS).unwrap_or_default(),
            t.uints(l.ifd, STRIP_BYTE_COUNTS).unwrap_or_default(),
        )
    };
    let across = l.width.div_ceil(tw);
    let down = l.height.div_ceil(tl);
    let needed = across * down;
    if offsets.len() < needed || counts.len() < needed {
        return Err(damaged("fewer strips or tiles than the image needs"));
    }
    let tile_row = tw * l.spp;
    let tile_samples = tile_row
        .checked_mul(tl)
        .filter(|&n| n <= 4 * (MAX_PIXELS as usize))
        .ok_or_else(|| damaged("tiles too large"))?;
    // Before anything big is allocated: the strips or tiles must be able to hold the image
    // (uncompressed: every bit; lossless JPEG: at least one bit per sample). Strips or tiles
    // that share bytes are refused, so every byte of the file counts once: otherwise a small
    // file could point every tile at the same compressed block and claim a huge sensor.
    let mut spans: Vec<(u64, u64)> = counts[..needed]
        .iter()
        .zip(&offsets[..needed])
        .map(|(&c, &o)| {
            let start = u64::from(o).min(t.data.len() as u64);
            let len = u64::from(c).min(t.data.len() as u64 - start);
            (start, start + len)
        })
        .filter(|(a, b)| b > a)
        .collect();
    spans.sort_unstable();
    if spans.windows(2).any(|w| w[1].0 < w[0].1) {
        return Err(damaged("strips or tiles overlap in the file"));
    }
    let available: u64 = spans.iter().map(|(a, b)| b - a).sum();
    let bits_needed = total as u64
        * if l.compression == 1 {
            u64::from(l.bits)
        } else {
            1
        };
    if available * 8 < bits_needed {
        return Err(damaged(
            "the strips or tiles are too short for the image size",
        ));
    }
    let mut out = vec![0u16; total];
    for ty in 0..down {
        for tx in 0..across {
            let i = ty * across + tx;
            let start = offsets[i] as usize;
            let len = counts[i] as usize;
            let end = start
                .checked_add(len)
                .ok_or_else(|| damaged("tile offset overflows"))?;
            let bytes = t
                .data
                .get(start..end.min(t.data.len()))
                .filter(|b| !b.is_empty())
                .ok_or_else(|| damaged("a strip or tile lies outside the file"))?;
            let x0 = tx * tw;
            let y0 = ty * tl;
            let rows = tl.min(l.height - y0);
            let cols = tw.min(l.width - x0);
            let mut put = |ry: usize, samples: &[u16]| {
                let dst = (y0 + ry) * row_len + x0 * l.spp;
                let n = (cols * l.spp).min(samples.len());
                out[dst..dst + n].copy_from_slice(&samples[..n]);
            };
            match l.compression {
                1 => {
                    let row_bytes = (tile_row * l.bits as usize).div_ceil(8);
                    for ry in 0..rows {
                        let Some(src) = bytes.get(ry * row_bytes..(ry + 1) * row_bytes) else {
                            return Err(damaged("an uncompressed strip or tile is cut short"));
                        };
                        let samples = unpack(src, tile_row, l.bits, t.order);
                        put(ry, &samples);
                    }
                }
                _ => {
                    let d = ljpeg::decode(bytes, tile_samples)?;
                    if u32::from(d.precision) < l.bits.min(16) && d.precision < 8 {
                        return Err(damaged("lossless JPEG precision below the sample size"));
                    }
                    // The decoded samples run through the tile row by row (DNG 1.4, Compression 7).
                    if d.samples.len() < tile_row * rows {
                        return Err(damaged("a lossless JPEG tile holds too few samples"));
                    }
                    for ry in 0..rows {
                        put(ry, &d.samples[ry * tile_row..(ry + 1) * tile_row]);
                    }
                }
            }
        }
    }
    Ok(out)
}

/// Unpacks `n` samples of `bits` bits. 8 and 16 bits are bytes and words in the file's byte
/// order; other sizes are packed most significant bit first (TIFF FillOrder 1), as the DNG
/// specification requires whatever the byte order.
pub fn unpack(src: &[u8], n: usize, bits: u32, order: crate::tiff::Order) -> Vec<u16> {
    let mut out = Vec::with_capacity(n);
    match bits {
        8 => out.extend(src.iter().take(n).map(|&b| u16::from(b))),
        16 => {
            for c in src.as_chunks::<2>().0.iter().take(n) {
                out.push(match order {
                    crate::tiff::Order::Little => u16::from_le_bytes([c[0], c[1]]),
                    crate::tiff::Order::Big => u16::from_be_bytes([c[0], c[1]]),
                });
            }
        }
        _ => {
            let mut acc: u32 = 0;
            let mut have = 0u32;
            let mut bytes = src.iter();
            for _ in 0..n {
                while have < bits {
                    acc = (acc << 8) | u32::from(*bytes.next().unwrap_or(&0));
                    have += 8;
                }
                have -= bits;
                out.push(((acc >> have) & ((1 << bits) - 1)) as u16);
                acc &= (1 << have) - 1;
            }
        }
    }
    out.resize(n, 0);
    out
}

/// Applies the LinearizationTable when there is one (values past its end take the last entry).
fn linearise(t: &Tiff, l: &Layout, mut v: Vec<u16>) -> Vec<u16> {
    if let Some(table) = t
        .uints(l.ifd, LINEARIZATION)
        .filter(|x| !x.is_empty() && x.len() <= 65536)
    {
        let table: Vec<u16> = table.iter().map(|&x| x.min(65535) as u16).collect();
        let last = table.len() - 1;
        for s in &mut v {
            *s = table[usize::from(*s).min(last)];
        }
    }
    v
}

/// Cuts the active area and maps black..white to 0..1 (DNG chapter 5).
fn normalise(
    t: &Tiff,
    l: &Layout,
    v: &[u16],
    area: &[usize; 4],
) -> Result<(Vec<f32>, usize, usize), RawError> {
    let (top, left) = (area[0], area[1]);
    let (aw, ah) = (area[3] - area[1], area[2] - area[0]);
    let spp = l.spp;
    let dim = t
        .uints(l.ifd, BLACK_REPEAT_DIM)
        .filter(|d| d.len() == 2 && (1..=16).contains(&d[0]) && (1..=16).contains(&d[1]))
        .map_or((1, 1), |d| (d[0] as usize, d[1] as usize));
    let black = t.nums(l.ifd, BLACK_LEVEL).unwrap_or_default();
    let black_at = |y: usize, x: usize, s: usize| -> f64 {
        match black.len() {
            0 => 0.0,
            1 => black[0],
            n => {
                let i = ((y % dim.0) * dim.1 + x % dim.1) * spp + s;
                black.get(i).copied().unwrap_or(black[i % n])
            }
        }
    };
    let dh = t.nums(l.ifd, BLACK_DELTA_H).filter(|d| d.len() == aw);
    let dv = t.nums(l.ifd, BLACK_DELTA_V).filter(|d| d.len() == ah);
    let max_value = ((1u32 << l.bits.min(16)) - 1) as f64;
    let white: Vec<f64> = match t.nums(l.ifd, WHITE_LEVEL) {
        Some(w) if !w.is_empty() => (0..spp)
            .map(|s| w.get(s).copied().unwrap_or(w[0]))
            .collect(),
        _ => vec![max_value; spp],
    };
    // Precompute the repeating black pattern (black levels are relative to the active area).
    let mut pattern = vec![0f32; dim.0 * dim.1 * spp];
    for y in 0..dim.0 {
        for x in 0..dim.1 {
            for s in 0..spp {
                pattern[(y * dim.1 + x) * spp + s] = black_at(y, x, s) as f32;
            }
        }
    }
    let mut out = vec![0f32; aw * ah * spp];
    let row_len = aw * spp;
    let src_row = l.width * spp;
    crate::par::rows(&mut out, row_len, |y, row| {
        let src = &v[(top + y) * src_row + left * spp..];
        let bv = dv.as_ref().map_or(0.0, |d| d[y] as f32);
        for x in 0..aw {
            let bh = dh.as_ref().map_or(0.0, |d| d[x] as f32);
            for s in 0..spp {
                let b = pattern[((y % dim.0) * dim.1 + x % dim.1) * spp + s] + bh + bv;
                let range = (white[s] as f32 - b).max(1.0);
                let i = x * spp + s;
                row[i] = ((f32::from(src[i]) - b) / range).max(0.0);
            }
        }
    });
    Ok((out, aw, ah))
}

#[cfg(test)]
mod gain_map_tests {
    use super::GainMap;

    /// A 2 x 2 map of 3 entries per point, written the way the tag stores it (big-endian).
    fn bytes(gains: &[f32]) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend(2u32.to_be_bytes());
        b.extend(2u32.to_be_bytes());
        for d in [1.0f64, 1.0, 0.0, 0.0] {
            b.extend(d.to_be_bytes());
        }
        b.extend(3u32.to_be_bytes());
        for w in [0.0f32, 1.0, 0.0, 0.0, 0.0] {
            b.extend(w.to_be_bytes());
        }
        for g in gains {
            b.extend(g.to_be_bytes());
        }
        b
    }

    #[test]
    fn gains_follow_brightness_and_place() {
        let m = GainMap::parse(&bytes(&[
            4.0, 2.0, 1.0, 4.0, 2.0, 1.0, 4.0, 2.0, 1.0, 4.0, 2.0, 1.0,
        ]))
        .expect("parses");
        // Weight = the green channel: 0 -> first entry, 0.5 -> middle, 1 -> last.
        assert!((m.gain(0.5, 0.5, [0.0, 0.0, 0.0]) - 4.0).abs() < 1e-5);
        assert!((m.gain(0.5, 0.5, [0.0, 0.5, 0.0]) - 2.0).abs() < 1e-5);
        assert!((m.gain(0.5, 0.5, [0.0, 1.0, 0.0]) - 1.0).abs() < 1e-5);
        assert!((m.gain(0.5, 0.5, [0.0, 0.25, 0.0]) - 3.0).abs() < 1e-5);
    }

    #[test]
    fn damaged_maps_are_refused() {
        let good = bytes(&[1.0; 12]);
        assert!(GainMap::parse(&good).is_some());
        assert!(GainMap::parse(&good[..good.len() - 1]).is_none());
        assert!(GainMap::parse(&[]).is_none());
        let mut nan = good.clone();
        let at = good.len() - 4;
        nan[at..].copy_from_slice(&f32::NAN.to_be_bytes());
        assert!(GainMap::parse(&nan).is_none());
    }
}
