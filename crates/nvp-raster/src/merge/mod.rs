//! Merging several pictures into one: HDR from exposure brackets, focus stacking, image stacks
//! (mean, median, sigma-clipped mean ...), panoramas and the alignment they share.
//!
//! Everything here is plain CPU work on [`Img`] pictures (linear light, straight alpha) and is
//! meant to run on a worker thread: each entry point takes a [`Watch`](crate::Watch) it reports
//! progress to and that can stop it ([`MergeError::Cancelled`]). Inputs are checked first and
//! refused with a plain sentence when they are too big, too few or of different sizes.
//! Algorithms and their sources are listed in `docs/PROVENANCE.md`.

// Index loops over several parallel buffers and point-pair tuples read best as written.
#![allow(clippy::needless_range_loop, clippy::type_complexity)]

pub mod align;
pub mod focus;
pub mod geom;
pub mod hdr;
pub mod pano;
pub mod pyramid;
pub mod stats;

#[cfg(test)]
mod testpics;

use crate::Watch;

/// The most pixels one input may have.
pub const MAX_PIXELS: usize = 100_000_000;
/// The most pixels all inputs may have together (memory: 16 bytes per pixel and picture).
pub const MAX_TOTAL_PIXELS: usize = 250_000_000;
/// The most pictures one merge takes.
pub const MAX_IMAGES: usize = 32;

/// A picture: `w` x `h` pixels of linear light, straight alpha, values above 1 allowed.
#[derive(Clone, Debug, PartialEq)]
pub struct Img {
    pub w: usize,
    pub h: usize,
    pub px: Vec<[f32; 4]>,
}

impl Img {
    pub fn new(w: usize, h: usize, px: Vec<[f32; 4]>) -> Result<Self, MergeError> {
        if w == 0 || h == 0 || px.len() != w.saturating_mul(h) {
            return Err(refuse("a picture has no usable size"));
        }
        Ok(Self { w, h, px })
    }

    /// A picture of a layer's own pixels (linear light, straight alpha; 8-bit, 16-bit and float
    /// layers alike).
    pub fn from_tiled(t: &nvp_core::TiledImage) -> Result<Self, MergeError> {
        let (w, h) = (t.width() as usize, t.height() as usize);
        if w == 0 || h == 0 || w.saturating_mul(h) > MAX_PIXELS {
            return Err(refuse("the layer is empty or too big to merge"));
        }
        let px = crate::par::par_map(w, h, |x, y| t.pixel_f32(x as u32, y as u32));
        Ok(Self { w, h, px })
    }

    /// A fully transparent picture.
    pub fn empty(w: usize, h: usize) -> Self {
        Self {
            w,
            h,
            px: vec![[0.0; 4]; w * h],
        }
    }

    /// Whether pixel `i` holds something worth using.
    pub fn valid(&self, i: usize) -> bool {
        self.px[i][3] > 0.5
    }

    /// The brightness of every pixel as it looks on screen (sRGB-encoded Rec. 709 luma, 0..1,
    /// values above white clipped).
    pub fn luma_encoded(&self) -> Vec<f32> {
        crate::par::par_map(self.w, self.h, |x, y| {
            let p = self.px[y * self.w + x];
            let l = 0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2];
            nvp_color::linear_to_srgb(l.clamp(0.0, 1.0))
        })
    }
}

/// Why a merge did not happen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MergeError {
    /// The person stopped it.
    Cancelled,
    /// The pictures cannot be merged this way; the text says why.
    Refused(String),
}

impl std::fmt::Display for MergeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MergeError::Cancelled => write!(f, "stopped"),
            MergeError::Refused(s) => write!(f, "{s}"),
        }
    }
}

impl std::error::Error for MergeError {}

pub type MergeResult<T> = Result<T, MergeError>;

pub(crate) fn refuse(text: impl Into<String>) -> MergeError {
    MergeError::Refused(text.into())
}

/// Reports progress (`done` of `total` steps) and fails when the work was stopped.
pub(crate) fn tick(watch: &Watch, done: usize, total: usize) -> MergeResult<()> {
    watch.set_progress(done, total);
    if watch.is_cancelled() {
        Err(MergeError::Cancelled)
    } else {
        Ok(())
    }
}

/// Checks the number, sizes and total size of the inputs.
pub(crate) fn check_inputs(
    imgs: &[Img],
    min: usize,
    max: usize,
    same_size: bool,
    what: &str,
) -> MergeResult<()> {
    if imgs.len() < min {
        return Err(refuse(format!("{what} needs at least {min} pictures")));
    }
    if imgs.len() > max {
        return Err(refuse(format!("{what} takes at most {max} pictures")));
    }
    let mut total = 0usize;
    for (i, im) in imgs.iter().enumerate() {
        if im.w == 0 || im.h == 0 || im.px.len() != im.w.saturating_mul(im.h) {
            return Err(refuse(format!("picture {} has no usable size", i + 1)));
        }
        if im.px.len() > MAX_PIXELS {
            return Err(refuse(format!(
                "picture {} is too big ({} megapixels; the limit is {})",
                i + 1,
                im.px.len() / 1_000_000,
                MAX_PIXELS / 1_000_000
            )));
        }
        total = total.saturating_add(im.px.len());
        if same_size && (im.w != imgs[0].w || im.h != imgs[0].h) {
            return Err(refuse(format!(
                "all pictures must have the same size (picture 1 is {} x {}, picture {} is {} x {})",
                imgs[0].w,
                imgs[0].h,
                i + 1,
                im.w,
                im.h
            )));
        }
    }
    if total > MAX_TOTAL_PIXELS {
        return Err(refuse(format!(
            "the pictures are too big together ({} megapixels; the limit is {})",
            total / 1_000_000,
            MAX_TOTAL_PIXELS / 1_000_000
        )));
    }
    Ok(())
}

/// The middle value of `v` (sorts it).
pub(crate) fn median(v: &mut [f32]) -> f32 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(|a, b| a.total_cmp(b));
    let n = v.len();
    if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) * 0.5
    }
}
