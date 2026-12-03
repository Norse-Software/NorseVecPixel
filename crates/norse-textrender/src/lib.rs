//! # Norse TextRender
//!
//! Improves text rendering on Linux: the font's own hinting through skrifa, exact-area coverage, gamma and contrast
//! blend tables per text colour, stem darkening, LCD (subpixel) text where it is safe, quarter-pixel positioning,
//! and three presets ([`Preset::Balanced`], [`Preset::Crisp`], [`Preset::Soft`]) plus the usual Linux look
//! ([`Preset::Linux`]) for comparison.
//!
//! Two levels:
//!
//! * **Rasteriser** (always built): [`Face`] (load a font, rasterise a glyph at an em size and a subpixel offset
//!   with [`RenderOpts`]), [`gamma`] (the blend formula and its 256-entry tables), [`GlyphCache`] (shelf-packed
//!   atlases, raw coverage, dirty rows for a GPU mirror, budgeted prefetch) and [`blend`] (blit placed glyphs into
//!   an RGBA buffer through the tables). A program with its own layout and text shaping (an egui app, a page
//!   renderer) uses this level.
//! * **Font system** (feature `shaping`, on by default): [`FontSystem`] picks fonts (roles, overrides, fallback
//!   chains per script, the installed fonts), shapes text (harfrust, bidi, line breaking and grapheme clusters),
//!   measures, elides, wraps and draws, and prefetches glyphs in idle time.
//!
//! The screen's subpixel order is the caller's to give ([`FontSystem::set_screen_subpixel`], or
//! [`RenderOpts::subpixel`]); the crate never reads EDID or guesses.
//!
//! Nothing here panics on bad input: fonts, sizes, buffers and strings that make no sense come back as an
//! [`Error`] or draw nothing. No `unsafe` in the default build (the `mmap` feature maps font files).

#![cfg_attr(not(feature = "mmap"), forbid(unsafe_code))]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

pub mod atlas;
pub mod blend;
pub mod blob;
#[cfg(feature = "color")]
mod color;
pub mod error;
pub mod face;
pub mod gamma;
pub mod render;

#[cfg(feature = "shaping")]
pub mod catalog;
#[cfg(feature = "shaping")]
pub mod config;
#[cfg(feature = "shaping")]
pub mod prefetch;
#[cfg(feature = "shaping")]
pub mod shape;
#[cfg(feature = "shaping")]
pub mod system;

pub use atlas::{CacheStats, Glyph, GlyphCache, GlyphKey, GlyphKind, PlacedGlyph, ATLAS_W, SUBPIXEL_BINS};
pub use blob::Blob;
pub use error::{Error, Result};
pub use face::{Bitmap, Face, Raster, MAX_PX};
pub use gamma::{LutCache, Luts, Params};
pub use render::{Hinting, LcdFilter, Preset, RenderOpts, StemDarkening, Subpixel};
/// skrifa's glyph id and normalised coordinate types, as the API takes them.
pub use skrifa::{instance::NormalizedCoord, GlyphId};

#[cfg(feature = "shaping")]
pub use catalog::{Catalog, FaceInfo, FamilyInfo};
#[cfg(feature = "shaping")]
pub use config::{CjkLocale, FontConfig, FontScope, FontSpec, Ligatures, Override, Role, Script, Slant, Style};
#[cfg(feature = "shaping")]
pub use prefetch::PrefetchStats;
#[cfg(feature = "shaping")]
pub use shape::{break_opportunities, cluster_boundaries, next_cluster, prev_cluster, ShapedGlyph, SKIP};
#[cfg(feature = "shaping")]
pub use system::{FontSystem, InUse, LAYOUT_EM, SHELL_EXTRA, SHELL_SANS};

/// A coverage mask of one glyph for a program with its own atlas: rasterises `gid` of `face` at em size `px` with
/// `opts` (greyscale: `opts.subpixel` is ignored) at subpixel offset `dx`, and maps the coverage through `lut` (a
/// [`gamma::gray_lut`] for the text colour, alpha 255), so the program's ordinary blend of its text colour with this
/// alpha gives the corrected result. `None` for glyphs without an outline (a space).
pub fn coverage(face: &mut Face, gid: GlyphId, px: f32, opts: &RenderOpts, dx: f32, lut: Option<&[u8; 256]>) -> Result<Option<Raster>> {
    let opts = RenderOpts { subpixel: Subpixel::None, ..*opts };
    let mut r = face.rasterise(gid, px, &opts, dx)?;
    if r.w == 0 || r.h == 0 {
        return Ok(None);
    }
    if let (Bitmap::Mask(m), Some(lut)) = (&mut r.bitmap, lut) {
        for v in m.iter_mut() {
            *v = lut[*v as usize];
        }
    }
    Ok(Some(r))
}
