//! What can go wrong. Every error leaves the installed app as it was: a download goes to `<file>.new`, which is removed on any failure.

use std::fmt;

/// The kind of an [`Error`], stable for the GUI (one text per kind in the app's language files) and for JSON (`code`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ErrorKind {
    /// No connection, DNS, TLS or timeout.
    Network,
    /// The server answered with an HTTP error status.
    Http,
    /// The server refused because it gets too many requests from this address (GitHub answers 403 or 429 for its rate limit).
    RateLimited,
    /// The repository has no (published) release.
    NoRelease,
    /// The answer could not be read (not JSON, a field missing, too large).
    BadResponse,
    /// The release has no file for this app and machine, or no `SHA256SUMS` / `SHA256SUMS.sig`.
    NoAsset,
    /// This build trusts no release key, so it installs nothing.
    NoTrustedKeys,
    /// `SHA256SUMS.sig` has no valid signature by a trusted key.
    BadSignature,
    /// `SHA256SUMS` has no line for the file, or the download does not match it.
    Checksum,
    /// The release is not newer than the running version (and a downgrade was not asked for).
    NotNewer,
    /// The app does not run from an AppImage file.
    NotAppImage,
    /// The AppImage file or its folder cannot be written.
    NotWritable,
    /// Reading or writing a local file failed.
    Io,
    /// The person (or the caller) cancelled.
    Cancelled,
    /// Another check or install runs in this process.
    Busy,
}

impl ErrorKind {
    /// Short, stable id (`network`, `bad_signature` ...).
    pub fn code(self) -> &'static str {
        match self {
            ErrorKind::Network => "network",
            ErrorKind::Http => "http",
            ErrorKind::RateLimited => "rate_limited",
            ErrorKind::NoRelease => "no_release",
            ErrorKind::BadResponse => "bad_response",
            ErrorKind::NoAsset => "no_asset",
            ErrorKind::NoTrustedKeys => "no_trusted_keys",
            ErrorKind::BadSignature => "bad_signature",
            ErrorKind::Checksum => "checksum",
            ErrorKind::NotNewer => "not_newer",
            ErrorKind::NotAppImage => "not_appimage",
            ErrorKind::NotWritable => "not_writable",
            ErrorKind::Io => "io",
            ErrorKind::Cancelled => "cancelled",
            ErrorKind::Busy => "busy",
        }
    }

    /// Every kind (tests: each has a text in the app's language files).
    pub const ALL: [ErrorKind; 15] = [
        ErrorKind::Network,
        ErrorKind::Http,
        ErrorKind::RateLimited,
        ErrorKind::NoRelease,
        ErrorKind::BadResponse,
        ErrorKind::NoAsset,
        ErrorKind::NoTrustedKeys,
        ErrorKind::BadSignature,
        ErrorKind::Checksum,
        ErrorKind::NotNewer,
        ErrorKind::NotAppImage,
        ErrorKind::NotWritable,
        ErrorKind::Io,
        ErrorKind::Cancelled,
        ErrorKind::Busy,
    ];
}

/// An error with its kind and an English detail for logs, the CLI and agents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub kind: ErrorKind,
    pub detail: String,
}

impl Error {
    pub fn new(kind: ErrorKind, detail: impl Into<String>) -> Error {
        Error {
            kind,
            detail: detail.into(),
        }
    }

    pub(crate) fn io(what: &str, e: &std::io::Error) -> Error {
        Error::new(ErrorKind::Io, format!("{what}: {e}"))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.detail, self.kind.code())
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;
