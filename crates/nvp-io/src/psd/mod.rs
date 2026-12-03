//! PSD (.psd) import and export, written from the public PSD file format
//! specification only (see docs/PROVENANCE.md). No third-party PSD library is used.
//!
//! Import (`read.rs`): 1, 8, 16 and 32 bits per channel; bitmap, greyscale, indexed, RGB, CMYK
//! and duotone colour modes (converted to RGB through the embedded ICC profile when there is
//! one); layers with masks, clipping, groups (with the properties of the group's own record),
//! fill opacity, blend ranges, colour tags, effects, and the adjustment layers that have a
//! counterpart here; RLE, ZIP and ZIP-with-prediction channel data; the merged image when there
//! are no layers. Text layers and smart objects arrive as pictures, with a note.
//!
//! Export (`write.rs`): 8-bit and 16-bit RGB with layers, groups, masks, clipping and a merged
//! image. What a PSD cannot express is drawn as it looks and reported.
//!
//! The file is untrusted input: every read is bounds-checked and sizes are capped
//! (`MAX_SIDE`, `MAX_PIXELS`, `MAX_LAYERS`, `MAX_CHANNEL_BYTES`).

mod adj;
mod desc;
mod fx;
mod read;
#[cfg(test)]
mod testkit;
#[cfg(test)]
mod tests;
mod write;
#[cfg(test)]
mod write_tests;

use nvp_core::Document;

pub use read::{import, import_bytes};
pub use write::{encode, export};

/// Largest width or height of a PSD file.
pub const MAX_SIDE: u32 = 30_000;
/// Most pixels in the canvas.
pub const MAX_PIXELS: u64 = 100_000_000;
/// Most layer records (groups count twice).
pub const MAX_LAYERS: usize = 1000;
/// Most bytes of one decoded channel.
pub(crate) const MAX_CHANNEL_BYTES: usize = 64 << 20;

pub struct PsdImport {
    pub doc: Document,
    /// Things in the file that could not be carried over faithfully.
    pub warnings: Vec<String>,
}

/// A bounds-checked reader over a byte slice (big endian, as the format is).
pub(crate) struct Cursor<'a> {
    pub bytes: &'a [u8],
    pub pos: usize,
}

impl<'a> Cursor<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }
    pub fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.pos.checked_add(n)?;
        let out = self.bytes.get(self.pos..end)?;
        self.pos = end;
        Some(out)
    }
    pub fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }
    pub fn u16(&mut self) -> Option<u16> {
        self.take(2).map(|b| u16::from_be_bytes([b[0], b[1]]))
    }
    pub fn u32(&mut self) -> Option<u32> {
        self.take(4)
            .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }
    pub fn i32(&mut self) -> Option<i32> {
        self.u32().map(|v| v as i32)
    }
    pub fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.pos)
    }
}

/// The messages for the person, without repeats and in the order they first came.
#[derive(Default)]
pub(crate) struct Notes {
    list: Vec<String>,
}

impl Notes {
    pub fn add(&mut self, note: impl Into<String>) {
        let note = note.into();
        if !self.list.contains(&note) {
            self.list.push(note);
        }
    }
    pub fn into_vec(self) -> Vec<String> {
        self.list
    }
}
