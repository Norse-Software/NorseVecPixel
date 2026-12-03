//! Font file bytes: read into memory, borrowed from a `'static` slice, shared with the caller, or (with the `mmap`
//! feature) mapped from disk so that big collections cost no heap.

use crate::error::Result;
use std::path::Path;
use std::sync::Arc;

/// The bytes of one font file.
pub enum Blob {
    /// Read from disk or handed over.
    Owned(Vec<u8>),
    /// Built into the program.
    Static(&'static [u8]),
    /// Shared with the caller (another library's copy of the same file).
    Shared(Arc<dyn AsRef<[u8]> + Send + Sync>),
    /// Mapped from disk.
    #[cfg(feature = "mmap")]
    Map(memmap2::Mmap),
}

/// Font files larger than this are not read (2 GiB: no real font is close; a fifo or a device file could be endless).
pub const MAX_FILE_BYTES: u64 = 2 << 30;

impl Blob {
    /// The file at `path`: mapped with the `mmap` feature (read when mapping fails), read otherwise.
    pub fn open(path: &Path) -> Result<Blob> {
        let f = std::fs::File::open(path)?;
        let meta = f.metadata()?;
        if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
            return Err(crate::Error::Io(std::io::Error::new(std::io::ErrorKind::InvalidInput, "not a regular font file of a sane size")));
        }
        #[cfg(feature = "mmap")]
        if let Some(m) = map(&f) {
            return Ok(Blob::Map(m));
        }
        use std::io::Read;
        let mut v = Vec::with_capacity(usize::try_from(meta.len()).unwrap_or(0));
        f.take(MAX_FILE_BYTES).read_to_end(&mut v)?;
        Ok(Blob::Owned(v))
    }

    pub fn bytes(&self) -> &[u8] {
        match self {
            Blob::Owned(v) => v,
            Blob::Static(s) => s,
            Blob::Shared(a) => (**a).as_ref(),
            #[cfg(feature = "mmap")]
            Blob::Map(m) => m,
        }
    }
}

/// The one `unsafe` block of the crate (only with the `mmap` feature).
#[cfg(feature = "mmap")]
#[allow(unsafe_code)]
fn map(f: &std::fs::File) -> Option<memmap2::Mmap> {
    // SAFETY: font files are not changed in place by package managers (they replace them), and a changed file only
    // gives wrong glyphs, never memory unsafety beyond what reading gives.
    unsafe { memmap2::Mmap::map(f) }.ok()
}

impl std::fmt::Debug for Blob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Blob({} bytes)", self.bytes().len())
    }
}
