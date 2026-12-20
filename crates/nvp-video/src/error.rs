//! Errors of the video export.

use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum VideoError {
    #[error("i/o error on {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("invalid option: {0}")]
    Invalid(String),
    #[error("frame {frame}: {message}")]
    Frame { frame: u64, message: String },
    #[error("frame {frame} has size {got_w}x{got_h}, expected {want_w}x{want_h}")]
    SizeMismatch {
        frame: u64,
        got_w: u32,
        got_h: u32,
        want_w: u32,
        want_h: u32,
    },
    #[error("encoder error: {0}")]
    Encoder(String),
    #[error("{0}")]
    Unavailable(String),
    #[error("{0}")]
    Picture(#[from] nvp_io::IoError),
    #[error("export cancelled")]
    Cancelled,
}

pub type VideoResult<T> = Result<T, VideoError>;

pub(crate) fn io_err(path: &std::path::Path) -> impl FnOnce(std::io::Error) -> VideoError + '_ {
    move |source| VideoError::Io {
        path: path.to_path_buf(),
        source,
    }
}
