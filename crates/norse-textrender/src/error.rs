//! The crate's error type. Nothing in the crate panics on bad input: fonts, sizes, buffers and strings that make no
//! sense come back as an [`Error`] (or draw nothing, where a draw call has no result to return).

use std::fmt;

/// What went wrong.
#[derive(Debug)]
pub enum Error {
    /// A font file could not be read.
    Io(std::io::Error),
    /// The bytes are not a font skrifa can read, or the face index is not in the file.
    BadFont { index: u32 },
    /// A size or position that is not a finite number in range (sizes: `0 < px <= MAX_PX`).
    BadSize(f32),
    /// A pixel buffer smaller than its stride and height say, or a stride shorter than a row.
    BadBuffer { len: usize, stride: usize, width: usize, height: usize },
    /// No usable font: the built-in chain and the catalog have none.
    NoFont,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "could not read the font file: {e}"),
            Error::BadFont { index } => write!(f, "not a readable font (face {index})"),
            Error::BadSize(px) => write!(f, "font size or position {px} is out of range"),
            Error::BadBuffer { len, stride, width, height } => {
                write!(f, "pixel buffer of {len} bytes does not hold {height} rows of {width} px at stride {stride}")
            }
            Error::NoFont => write!(f, "no usable font installed"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

pub type Result<T> = std::result::Result<T, Error>;
