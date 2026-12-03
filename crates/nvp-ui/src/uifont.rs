//! The interface font: Noto Sans. Bundled (`assets/fonts`, SIL OFL 1.1, see
//! `assets/fonts/OFL.txt`) so the program looks the same on every machine.
//!
//! Only egui's fonts change here; the text engine of documents (`nvp-text`, parley) is not
//! affected. egui's own fonts stay BEHIND Noto Sans as fallbacks: they hold the arrows, check
//! marks, emoji and icon glyphs Noto Sans lacks, so menus never show empty boxes.
//!
//! Families after [`install`]: `Proportional` = Noto Sans Regular, then egui's fonts; the named
//! family [`MEDIUM`] = Noto Sans Medium first (headings, window titles, the selected persona).

use std::sync::Arc;

use egui::{Context, FontData, FontDefinitions, FontFamily, FontId};

/// The named family with the medium weight first.
pub const MEDIUM: &str = "ui-medium";

const REGULAR_TTF: &[u8] = include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf");
const MEDIUM_TTF: &[u8] = include_bytes!("../../../assets/fonts/NotoSans-Medium.ttf");

/// egui's font definitions with Noto Sans in front.
pub fn definitions() -> FontDefinitions {
    let mut defs = FontDefinitions::default();
    defs.font_data.insert(
        "noto-sans".into(),
        Arc::new(FontData::from_static(REGULAR_TTF)),
    );
    defs.font_data.insert(
        "noto-sans-medium".into(),
        Arc::new(FontData::from_static(MEDIUM_TTF)),
    );
    let base = defs
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    let mut regular = vec!["noto-sans".to_string()];
    regular.extend(base.iter().cloned());
    let mut medium = vec!["noto-sans-medium".to_string(), "noto-sans".to_string()];
    medium.extend(base);
    defs.families.insert(FontFamily::Proportional, regular);
    defs.families
        .insert(FontFamily::Name(MEDIUM.into()), medium);
    defs
}

fn installed_id() -> egui::Id {
    egui::Id::new("norsevecpixel-ui-fonts-installed")
}

/// Puts the interface font on `ctx` once; calling it again does nothing.
pub fn install(ctx: &Context) {
    if ctx.data(|d| d.get_temp::<u64>(installed_id())).is_some() {
        return;
    }
    // egui takes the new fonts at the start of the next pass.
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| d.insert_temp(installed_id(), pass));
    ctx.set_fonts(definitions());
}

/// Whether the named families exist yet (egui panics on a family it does not know, and its font
/// list cannot be asked before the first pass).
pub fn is_bound(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp::<u64>(installed_id()))
        .is_some_and(|pass| ctx.cumulative_pass_nr() > pass)
}

/// The medium weight at `size` (the plain family until the fonts are in).
pub fn medium(ctx: &Context, size: f32) -> FontId {
    if is_bound(ctx) {
        FontId::new(size, FontFamily::Name(MEDIUM.into()))
    } else {
        FontId::proportional(size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noto_sans_comes_first_and_eguis_fonts_stay_as_fallbacks() {
        let defs = definitions();
        let prop = &defs.families[&FontFamily::Proportional];
        assert_eq!(prop[0], "noto-sans");
        // egui's own fonts (symbols, emoji, icons) are still in the chain behind it.
        let base = FontDefinitions::default();
        for f in &base.families[&FontFamily::Proportional] {
            assert!(prop.contains(f), "{f} dropped");
        }
        let med = &defs.families[&FontFamily::Name(MEDIUM.into())];
        assert_eq!(med[0], "noto-sans-medium");
        assert!(defs.families[&FontFamily::Monospace].contains(&"Hack".to_string()));
    }

    #[test]
    fn the_bundled_fonts_are_noto_sans_under_the_ofl() {
        // The family name as the font's name table stores it (UTF-16, big endian).
        let utf16 = |s: &str| -> Vec<u8> { s.encode_utf16().flat_map(u16::to_be_bytes).collect() };
        let name = utf16("Noto Sans");
        for bytes in [REGULAR_TTF, MEDIUM_TTF] {
            assert_eq!(&bytes[..4], &[0, 1, 0, 0], "a TrueType font");
            assert!(bytes.windows(name.len()).any(|w| w == name.as_slice()));
        }
        let licence = include_str!("../../../assets/fonts/OFL.txt");
        assert!(licence.contains("SIL OPEN FONT LICENSE Version 1.1"));
        assert!(licence.contains("The Noto Project Authors"));
    }

    /// Which of `chars` the context's proportional font can draw.
    fn drawable(ctx: &Context, chars: &str) -> Vec<char> {
        ctx.run_ui(egui::RawInput::default(), |_| {})
            .textures_delta
            .clear();
        let font = FontId::proportional(13.0);
        ctx.fonts_mut(|f| chars.chars().filter(|c| f.has_glyph(&font, *c)).collect())
    }

    #[test]
    fn menus_never_lose_a_glyph_after_the_switch() {
        // Everything egui's own fonts could draw can still be drawn: the chain only grew.
        let chars = "File Edit æøåÆØÅ€°×… · ←→↑↓●○■□▸▶◀✓✔✕⚙ −≤≥ ⏵⏸ 🔒";
        let before = drawable(&Context::default(), chars);
        let ctx = Context::default();
        install(&ctx);
        let after = drawable(&ctx, chars);
        for c in &before {
            assert!(after.contains(c), "{c} cannot be drawn any more");
        }
        assert!(after.len() >= before.len());
        for c in "æøåÆØÅ".chars() {
            assert!(after.contains(&c), "{c}");
        }
    }
}
