//! Norse Vecpixel change: glyph coverage from Norse TextRender (`crates/norse-textrender`) instead of vello_cpu.
//!
//! Chosen per context through [`crate::FontColorTransferFunction::TextRender`] in the [`crate::text::TextOptions`]
//! of the style, so changing it starts the font atlas over (egui already does that when the text options change)
//! and two contexts never share the choice. egui's layout, shaping, positions (whole physical pixels vertically,
//! four quarter-pixel bins horizontally) and atlas stay as they are; only the bitmap of each outline glyph changes:
//! the font's own hinting (vertical only, so advances and spacing do not change) and the coverage mapped through
//! the blend table for the main text colour.
//!
//! Colour space: egui-wgpu draws into a non-sRGB framebuffer (`Rgba8Unorm`/`Bgra8Unorm`) and its shader multiplies
//! the vertex colour (sRGB-encoded) by the atlas alpha, so the blend happens on sRGB-encoded values, which is what
//! the tables are made for. The atlas is shared by every text colour, so the table is the one for the theme's main
//! text colour; other colours get the same correction.

use norse_textrender::{Hinting, Preset, RenderOpts, Subpixel};

/// The look of the glyphs (Norse TextRender's presets, greyscale only).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub enum TextRenderPreset {
    /// The font's own hinting, gamma 2.0 and contrast 1.0.
    #[default]
    Balanced,

    /// As `Balanced`, lighter and sharper (gamma 1.8, contrast tapering off sooner for light text).
    Crisp,

    /// No hinting, a near-linear blend, stem darkening at small sizes.
    Soft,

    /// Slight hinting and a straight blend: what Linux toolkits usually draw.
    Linux,

    /// As `Balanced` with full hinting: stems also fitted to whole pixels horizontally (the glyph
    /// shapes change a little; best with glyphs placed on whole pixels, see
    /// [`crate::text::TextOptions::subpixel_binning`]).
    Sharp,
}

impl TextRenderPreset {
    pub const ALL: [Self; 5] = [
        Self::Balanced,
        Self::Crisp,
        Self::Soft,
        Self::Linux,
        Self::Sharp,
    ];

    /// The rasteriser options (greyscale: the atlas is shared by every background).
    pub fn opts(self) -> RenderOpts {
        let base = match self {
            Self::Balanced => RenderOpts::preset(Preset::Balanced),
            Self::Crisp => RenderOpts::preset(Preset::Crisp),
            Self::Soft => RenderOpts::preset(Preset::Soft),
            Self::Linux => RenderOpts::preset(Preset::Linux),
            Self::Sharp => RenderOpts {
                hinting: Hinting::Full,
                ..RenderOpts::preset(Preset::Balanced)
            },
        };
        RenderOpts {
            subpixel: Subpixel::None,
            ..base
        }
    }
}

/// Glyphs drawn by Norse TextRender with `preset`, corrected for text of colour `text` (straight sRGB).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct TextRender {
    pub preset: TextRenderPreset,
    pub text: [u8; 3],
}

impl TextRender {
    /// The blend table: raw coverage to the alpha written into the atlas.
    pub fn lut(self) -> [u8; 256] {
        let [r, g, b] = self.text;
        norse_textrender::gamma::gray_lut([r, g, b, 255], self.preset.opts().blend.as_ref())
    }

    /// Light text (a dark theme). Things in the atlas that are not glyphs (the pre-drawn discs) keep egui's own
    /// treatment for that theme.
    pub fn light_text(self) -> bool {
        let [r, g, b] = self.text.map(|v| v as f32 / 255.0);
        0.30 * r + 0.59 * g + 0.11 * b > 0.5
    }
}

/// One face as Norse TextRender sees it, made on first use (`None` inside: it cannot read the face, so egui's own
/// rasteriser draws it), plus the last table made.
#[derive(Default)]
pub(crate) struct NorseFace {
    face: Option<Option<norse_textrender::Face>>,
    lut: Option<(TextRender, [u8; 256])>,
}

/// What [`NorseFace::coverage`] gives.
pub(crate) enum Coverage {
    /// Nothing to draw (a space).
    Empty,

    /// Corrected coverage (A8, `w * h`), its top-left relative to the whole-pixel pen on the baseline (y down).
    Mask {
        alpha: Vec<u8>,
        w: usize,
        h: usize,
        xoff: i32,
        yoff: i32,
    },
}

impl NorseFace {
    /// The table for `tr`, kept while it does not change.
    pub fn lut(&mut self, tr: TextRender) -> [u8; 256] {
        match self.lut {
            Some((k, lut)) if k == tr => lut,
            _ => {
                let lut = tr.lut();
                self.lut = Some((tr, lut));
                lut
            }
        }
    }

    /// The corrected coverage of `glyph` at em size `px` (physical pixels) with the pen's fraction `dx`, at the
    /// variation `coords`. `None`: Norse TextRender cannot draw it as a mask (unreadable face, a colour glyph, a
    /// size it refuses); egui's rasteriser should.
    pub fn coverage(
        &mut self,
        blob: &super::fonts::Blob,
        index: u32,
        name: &str,
        tr: TextRender,
        glyph: u32,
        px: f32,
        dx: f32,
        coords: &[skrifa::instance::NormalizedCoord],
    ) -> Option<Coverage> {
        if self.face.is_none() {
            let shared = norse_textrender::Blob::Shared(std::sync::Arc::clone(blob));
            self.face = Some(
                norse_textrender::Face::load(std::sync::Arc::new(shared), index, 0, None, name)
                    .ok(),
            );
        }
        let lut = self.lut(tr);
        let face = self.face.as_mut()?.as_mut()?;
        // Both skrifa versions store the coordinate as the same 2.14 fixed-point bits.
        let coords: Vec<norse_textrender::NormalizedCoord> = coords
            .iter()
            .map(|c| norse_textrender::NormalizedCoord::from_bits(c.to_bits()))
            .collect();
        face.set_coords(&coords);
        let gid = norse_textrender::GlyphId::new(glyph);
        match norse_textrender::coverage(face, gid, px, &tr.preset.opts(), dx, Some(&lut)) {
            Ok(None) => Some(Coverage::Empty),
            Ok(Some(r)) => match r.bitmap {
                norse_textrender::Bitmap::Mask(alpha) if alpha.len() == r.w * r.h => {
                    Some(Coverage::Mask {
                        alpha,
                        w: r.w,
                        h: r.h,
                        xoff: r.xoff,
                        yoff: r.yoff,
                    })
                }
                _ => None,
            },
            Err(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_follow_the_preset_and_the_text_colour() {
        let dark = TextRender {
            preset: TextRenderPreset::Balanced,
            text: [30, 30, 30],
        };
        let light = TextRender {
            text: [230, 230, 230],
            ..dark
        };
        assert!(!dark.light_text() && light.light_text());
        for tr in [dark, light] {
            let t = tr.lut();
            assert_eq!((t[0], t[255]), (0, 255));
            assert!(t.windows(2).all(|w| w[0] <= w[1]), "a table never falls");
        }
        // Dark text on a light ground is made heavier by the contrast curve.
        assert!(dark.lut()[128] > 128);
        // The Linux preset blends straight.
        let straight = TextRender {
            preset: TextRenderPreset::Linux,
            ..dark
        }
        .lut();
        assert!(straight.iter().enumerate().all(|(i, v)| *v as usize == i));
    }
}
