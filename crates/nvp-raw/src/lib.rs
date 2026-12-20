//! Camera RAW files: reading and developing.
//!
//! * `read_info` reads the metadata of any TIFF-based RAW file (DNG, CR2, NEF, ARW, ORF, RW2,
//!   PEF ...) without decoding pixels.
//! * `extract_preview` finds the largest embedded JPEG preview of such a file.
//! * `decode` decodes the sensor data of a **DNG** file (uncompressed or lossless-JPEG compressed
//!   colour filter array data with a 2x2 pattern, or linear RGB). Other formats are refused with
//!   `RawError::Unsupported`; the program then opens their preview instead.
//! * `develop` turns a decoded file into a linear-light, linear-sRGB RGBA picture (f32), through
//!   the stages of `Settings`: white balance, demosaic, highlight handling, camera colour,
//!   exposure, vignetting, straighten/crop, noise reduction, tone curve, shadows/highlights,
//!   vibrance/saturation and sharpening.
//!
//! Everything is written from public specifications and papers (see docs/PROVENANCE.md); nothing
//! comes from GPL/LGPL raw decoders. The crate has no dependencies.

pub mod colour;
pub mod demosaic;
mod develop;
mod dng;
pub mod filters;
pub mod geometry;
pub mod ljpeg;
mod par;
mod preview;
pub mod tiff;

pub use develop::{
    Demosaic, Developed, Developer, HighlightMode, NUMBERS, Settings, SharedRaw, ToneMode,
    WhiteBalance, WorkingSpace, develop,
};
pub use dng::{Cfa, ColourInfo, GainMap, RawImage, decode, read_info};
pub use par::set_threads;
pub use preview::{Preview, extract_preview};

use std::fmt;

/// The largest picture that is decoded (pixels of the sensor area).
pub const MAX_PIXELS: u64 = 100_000_000;
/// The largest file that is read into memory.
pub const MAX_FILE_BYTES: u64 = 1 << 30;

/// File name extensions of camera RAW formats the program recognises.
pub const RAW_EXTENSIONS: &[&str] = &[
    "dng", "cr2", "nef", "nrw", "arw", "srf", "sr2", "orf", "rw2", "pef", "raw", "rwl", "3fr",
    "iiq", "erf", "mef", "mos", "kdc", "dcr", "srw",
];

/// True when `ext` (without the dot, any case) is a camera RAW extension.
pub fn is_raw_extension(ext: &str) -> bool {
    let e = ext.to_ascii_lowercase();
    RAW_EXTENSIONS.contains(&e.as_str())
}

/// Why a RAW file could not be read.
#[derive(Debug, Clone, PartialEq)]
pub enum RawError {
    /// Not a TIFF-structured file at all.
    NotTiff,
    /// The file is damaged or inconsistent.
    Damaged(String),
    /// The file is valid but uses something this reader does not decode.
    Unsupported(String),
    /// Larger than the limits.
    TooBig(String),
    /// Reading the file failed.
    Io(String),
}

impl fmt::Display for RawError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RawError::NotTiff => write!(f, "not a TIFF-based camera RAW file"),
            RawError::Damaged(w) => write!(f, "the RAW file is damaged: {w}"),
            RawError::Unsupported(w) => write!(f, "not supported yet: {w}"),
            RawError::TooBig(w) => write!(f, "too big: {w}"),
            RawError::Io(w) => write!(f, "could not read the file: {w}"),
        }
    }
}

impl std::error::Error for RawError {}

/// Reads a whole file, refusing files above `MAX_FILE_BYTES`.
pub fn read_file(path: &std::path::Path) -> Result<Vec<u8>, RawError> {
    let meta = std::fs::metadata(path).map_err(|e| RawError::Io(e.to_string()))?;
    if meta.len() > MAX_FILE_BYTES {
        return Err(RawError::TooBig(format!(
            "the file is {} MB; at most {} MB are read",
            meta.len() >> 20,
            MAX_FILE_BYTES >> 20
        )));
    }
    std::fs::read(path).map_err(|e| RawError::Io(e.to_string()))
}

/// The camera format a file appears to be, judged by its content (not its name).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Dng,
    Canon,
    Nikon,
    Sony,
    Olympus,
    Panasonic,
    Pentax,
    Fujifilm,
    /// Another TIFF-based file.
    OtherTiff,
}

impl Format {
    pub fn label(self) -> &'static str {
        match self {
            Format::Dng => "DNG",
            Format::Canon => "Canon RAW (CR2)",
            Format::Nikon => "Nikon RAW (NEF)",
            Format::Sony => "Sony RAW (ARW)",
            Format::Olympus => "Olympus RAW (ORF)",
            Format::Panasonic => "Panasonic RAW (RW2)",
            Format::Pentax => "Pentax RAW (PEF)",
            Format::Fujifilm => "Fujifilm RAW",
            Format::OtherTiff => "TIFF-based RAW",
        }
    }
}

/// Metadata of a RAW file, read without decoding pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct RawInfo {
    pub format: Format,
    pub make: Option<String>,
    pub model: Option<String>,
    pub software: Option<String>,
    pub date_time: Option<String>,
    pub iso: Option<u32>,
    /// Seconds.
    pub exposure_time: Option<f64>,
    pub f_number: Option<f64>,
    /// Millimetres.
    pub focal_length: Option<f64>,
    pub lens: Option<String>,
    /// EXIF/TIFF orientation 1..8 (1 = as stored).
    pub orientation: u8,
    /// Size of the stored sensor image (0 when unknown).
    pub raw_width: u32,
    pub raw_height: u32,
    pub bits_per_sample: u32,
    pub compression: u32,
    /// "RGGB" and so on for a 2x2 colour filter, "linear RGB", or a description of what it is.
    pub layout: String,
    /// Size of the developed picture before user crops (default crop, oriented).
    pub width: u32,
    pub height: u32,
    pub dng_version: Option<String>,
    pub as_shot_neutral: Option<[f64; 3]>,
    pub baseline_exposure: f64,
    /// Whether `decode` can decode the sensor data; when not, `why_not` says why.
    pub decodable: bool,
    pub why_not: Option<String>,
    /// Whether an embedded JPEG preview was found.
    pub has_preview: bool,
}
