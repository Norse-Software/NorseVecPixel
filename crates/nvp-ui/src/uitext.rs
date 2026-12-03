//! How the interface text (menus, panels, buttons, labels) is drawn: by Norse TextRender
//! (`crates/norse-textrender`, through the patched egui painter in `third_party/epaint`) with one
//! of its presets, or by egui's own rasteriser. Document text (`nvp-text`) is not affected.
//!
//! The choice travels in the style's text options
//! ([`egui::epaint::FontColorTransferFunction::TextRender`]), so egui starts its font atlas over
//! when it changes and every context keeps its own choice. The blend table is made for the
//! theme's main text colour (the atlas is shared by all text colours).
//!
//! Setting: Preferences > Interface > Text rendering (`ui_text_render=` in `settings.txt`).
//! For comparisons, `NVP_TEXT_RENDER=sharp|balanced|crisp|soft|linux|egui` overrides the setting.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

use egui::epaint::FontColorTransferFunction;
use egui::epaint::text::{TextRender, TextRenderPreset};
use egui::{Color32, Context};

/// What draws the interface text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum UiText {
    /// Norse TextRender, the font's own hinting and the balanced blend.
    Balanced,
    /// Norse TextRender, lighter and sharper.
    Crisp,
    /// Norse TextRender, unhinted with stem darkening.
    Soft,
    /// Norse TextRender as usual Linux toolkits draw (slight hinting, straight blend).
    Linux,
    /// Norse TextRender, Balanced with full hinting and glyphs on whole pixels (the default:
    /// the most edge contrast at 1.5x, as much as the others at 1x).
    #[default]
    Sharp,
    /// egui's own glyph rasteriser.
    Egui,
}

impl UiText {
    pub const ALL: [UiText; 6] = [
        UiText::Sharp,
        UiText::Balanced,
        UiText::Crisp,
        UiText::Soft,
        UiText::Linux,
        UiText::Egui,
    ];

    /// The word in `settings.txt`.
    pub fn key(self) -> &'static str {
        match self {
            UiText::Balanced => "balanced",
            UiText::Crisp => "crisp",
            UiText::Soft => "soft",
            UiText::Linux => "linux",
            UiText::Sharp => "sharp",
            UiText::Egui => "egui",
        }
    }

    pub fn parse(s: &str) -> Option<UiText> {
        let t = s.trim().to_ascii_lowercase();
        UiText::ALL.into_iter().find(|u| u.key() == t)
    }

    pub fn label(self) -> &'static str {
        match self {
            UiText::Balanced => "Balanced",
            UiText::Crisp => "Crisp",
            UiText::Soft => "Soft",
            UiText::Linux => "Classic Linux",
            UiText::Sharp => "Sharp",
            UiText::Egui => "Toolkit default",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            UiText::Balanced => {
                "As Sharp, with stems where the font puts them: letter shapes a little truer, edges a little softer"
            }
            UiText::Crisp => "As Balanced, a little lighter and sharper",
            UiText::Soft => "No hinting; thin strokes are made a little heavier at small sizes",
            UiText::Linux => "Slight hinting and a plain blend, as most Linux programs draw text",
            UiText::Sharp => {
                "The font's own hinting with stems fitted to whole pixels and a blend corrected for the text colour: the sharpest"
            }
            UiText::Egui => {
                "The interface toolkit's own glyphs: its hinting, without the colour-corrected blend"
            }
        }
    }

    fn preset(self) -> Option<TextRenderPreset> {
        match self {
            UiText::Balanced => Some(TextRenderPreset::Balanced),
            UiText::Crisp => Some(TextRenderPreset::Crisp),
            UiText::Soft => Some(TextRenderPreset::Soft),
            UiText::Linux => Some(TextRenderPreset::Linux),
            UiText::Sharp => Some(TextRenderPreset::Sharp),
            UiText::Egui => None,
        }
    }

    fn code(self) -> u8 {
        UiText::ALL.iter().position(|u| *u == self).unwrap_or(0) as u8
    }
}

/// The variable that overrides the setting (for comparing pictures).
pub const ENV: &str = "NVP_TEXT_RENDER";

fn env_override() -> Option<UiText> {
    static ENV_CHOICE: OnceLock<Option<UiText>> = OnceLock::new();
    *ENV_CHOICE.get_or_init(|| std::env::var(ENV).ok().and_then(|v| UiText::parse(&v)))
}

/// The choice of the settings, as last given to [`sync`] (read by `theme::apply`).
static CHOICE: AtomicU8 = AtomicU8::new(0);

/// The renderer in force: the variable if it is set to a known word, else the setting.
pub fn effective(setting: UiText) -> UiText {
    env_override().unwrap_or(setting)
}

/// The renderer in force for the setting last given to [`sync`].
pub fn current() -> UiText {
    let set = UiText::ALL
        .get(CHOICE.load(Ordering::Relaxed) as usize)
        .copied()
        .unwrap_or_default();
    effective(set)
}

/// The text options' transfer function for `choice`, for a style whose main text colour is
/// `text` (`dark_mode`: the style is egui's dark one, whose own default applies for
/// [`UiText::Egui`]).
pub fn transfer(choice: UiText, dark_mode: bool, text: Color32) -> FontColorTransferFunction {
    match choice.preset() {
        Some(preset) => FontColorTransferFunction::TextRender(TextRender {
            preset,
            text: [text.r(), text.g(), text.b()],
        }),
        None if dark_mode => FontColorTransferFunction::DARK_MODE_DEFAULT,
        None => FontColorTransferFunction::LIGHT_MODE_DEFAULT,
    }
}

/// The text options of `visuals` with `choice` put in: the transfer function, and whether glyphs
/// may sit at quarter pixels (not for [`UiText::Sharp`], whose stems are fitted to whole pixels).
pub fn text_options(choice: UiText, visuals: &egui::Visuals) -> egui::epaint::text::TextOptions {
    egui::epaint::text::TextOptions {
        color_transfer_function: transfer(choice, visuals.dark_mode, main_text(visuals)),
        subpixel_binning: choice != UiText::Sharp,
        ..visuals.text_options
    }
}

/// The main text colour of `visuals` (what the blend table is made for).
pub fn main_text(visuals: &egui::Visuals) -> Color32 {
    visuals
        .override_text_color
        .unwrap_or(visuals.widgets.inactive.fg_stroke.color)
}

/// Puts `setting` (or the variable's choice) into every style of `ctx` when it is not there
/// yet. Cheap when nothing changed; egui draws the glyphs again at the next pass otherwise.
pub fn sync(ctx: &Context, setting: UiText) {
    CHOICE.store(setting.code(), Ordering::Relaxed);
    let choice = effective(setting);
    let differs = |s: &egui::Style| s.visuals.text_options != text_options(choice, &s.visuals);
    if differs(&ctx.global_style()) {
        ctx.all_styles_mut(|s| {
            if differs(s) {
                s.visuals.text_options = text_options(choice, &s.visuals);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_read_back_from_their_words() {
        for u in UiText::ALL {
            assert_eq!(UiText::parse(u.key()), Some(u));
            assert!(!u.label().is_empty() && !u.description().is_empty());
        }
        assert_eq!(UiText::parse(" Crisp "), Some(UiText::Crisp));
        assert_eq!(UiText::parse("custom"), None);
        assert_eq!(UiText::parse(""), None);
        assert_eq!(UiText::default(), UiText::Sharp);
    }

    #[test]
    fn the_transfer_function_carries_the_preset_and_the_text_colour() {
        let grey = Color32::from_rgb(200, 201, 202);
        assert_eq!(
            transfer(UiText::Crisp, true, grey),
            FontColorTransferFunction::TextRender(TextRender {
                preset: TextRenderPreset::Crisp,
                text: [200, 201, 202],
            })
        );
        assert_eq!(
            transfer(UiText::Egui, true, grey),
            FontColorTransferFunction::DARK_MODE_DEFAULT
        );
        assert_eq!(
            transfer(UiText::Egui, false, grey),
            FontColorTransferFunction::LIGHT_MODE_DEFAULT
        );
    }

    #[test]
    fn sync_puts_the_choice_into_the_style_once() {
        let ctx = Context::default();
        sync(&ctx, UiText::Soft);
        let v = ctx.global_style().visuals.clone();
        assert_eq!(v.text_options, text_options(effective(UiText::Soft), &v));
        // Asked again with the same choice, the style is left as it is.
        let style = ctx.global_style();
        sync(&ctx, UiText::Soft);
        assert!(std::sync::Arc::ptr_eq(&style, &ctx.global_style()));
    }

    /// The interface text `text` at `size` points drawn the way egui's painter draws it (glyph
    /// quads on whole physical pixels, atlas alpha), as one coverage picture of `ppp` pixels per
    /// point: (alpha 0..1 per pixel, width, height).
    pub(crate) fn draw_label(
        choice: UiText,
        dark: bool,
        colour: Color32,
        text: &str,
        size: f32,
        ppp: f32,
    ) -> (Vec<f32>, usize, usize) {
        use egui::epaint::text::{Fonts, TextOptions};
        let options = TextOptions {
            max_texture_side: 4096,
            color_transfer_function: transfer(choice, dark, colour),
            subpixel_binning: choice != UiText::Sharp,
            ..TextOptions::default()
        };
        let mut fonts = Fonts::new(options, crate::uifont::definitions());
        let galley = fonts.with_pixels_per_point(ppp).layout_no_wrap(
            text.to_string(),
            egui::FontId::proportional(size),
            colour,
        );
        let atlas = fonts.image();
        let w = (galley.rect.width() * ppp).ceil() as usize + 8;
        let h = (galley.rect.height() * ppp).ceil() as usize + 8;
        let mut out = vec![0f32; w * h];
        for row in &galley.rows {
            for [lt, _, _, rb] in row.row.visuals.mesh.vertices.as_chunks::<4>().0 {
                let (lt, rb) = (*lt, *rb);
                let x0 = ((row.pos.x + lt.pos.x) * ppp).round() as i64 + 4;
                let y0 = ((row.pos.y + lt.pos.y) * ppp).round() as i64 + 4;
                let (u0, v0) = (lt.uv.x.round() as i64, lt.uv.y.round() as i64);
                let gw = (rb.uv.x - lt.uv.x).round() as i64;
                let gh = (rb.uv.y - lt.uv.y).round() as i64;
                for y in 0..gh {
                    for x in 0..gw {
                        let (cx, cy) = (x0 + x, y0 + y);
                        if cx < 0 || cy < 0 || cx >= w as i64 || cy >= h as i64 {
                            continue;
                        }
                        let a = atlas[((u0 + x) as usize, (v0 + y) as usize)].a() as f32 / 255.0;
                        let o = &mut out[cy as usize * w + cx as usize];
                        *o += a * (1.0 - *o);
                    }
                }
            }
        }
        (out, w, h)
    }

    /// Edge sharpness of a coverage picture: the squared steps between neighbouring pixels per
    /// unit of ink (a blurred edge spreads the same step over more pixels, which lowers it), and
    /// the share of inked pixels that are only partly covered.
    pub(crate) fn sharpness(a: &[f32], w: usize, h: usize) -> (f32, f32) {
        let (mut steps, mut ink, mut partial, mut inked) = (0f64, 0f64, 0usize, 0usize);
        for y in 0..h {
            for x in 0..w {
                let v = a[y * w + x];
                ink += v as f64;
                if v > 0.08 {
                    inked += 1;
                    if v < 0.92 {
                        partial += 1;
                    }
                }
                if x + 1 < w {
                    steps += ((a[y * w + x + 1] - v) as f64).powi(2);
                }
                if y + 1 < h {
                    steps += ((a[(y + 1) * w + x] - v) as f64).powi(2);
                }
            }
        }
        (
            (steps / ink.max(1e-9)) as f32,
            partial as f32 / inked.max(1) as f32,
        )
    }

    const SAMPLE: &str = "File Edit Layer Filter Help  Opacity 100 %  Blend mode Normal";

    #[test]
    fn textrender_draws_interface_labels_no_blurrier_than_egui() {
        let looks = [
            (true, Color32::from_rgb(0xe6, 0xe6, 0xe6)),
            (false, Color32::from_rgb(0x1f, 0x1f, 0x1f)),
        ];
        for ppp in [1.0, 1.5] {
            for (dark, colour) in looks {
                let measure = |c| {
                    let (a, w, h) = draw_label(c, dark, colour, SAMPLE, 13.0, ppp);
                    assert!(a.iter().any(|v| *v > 0.5), "{c:?} drew nothing");
                    sharpness(&a, w, h)
                };
                let (egui_steps, egui_partial) = measure(UiText::Egui);
                // The straight-blend preset changes only the rasteriser (the toolkit's own blend
                // for dark text is straight too): it must not be blurrier at all. The presets
                // with blend tables also reshape the partial pixels on purpose (lighter for light
                // text than the toolkit's heavy curve), which this measure counts as a little
                // softer; they may be at most 10 % below.
                for (c, floor) in [
                    (UiText::Linux, 1.0),
                    (UiText::Balanced, 0.9),
                    (UiText::Crisp, 0.9),
                    (UiText::Sharp, 0.9),
                ] {
                    let (steps, partial) = measure(c);
                    eprintln!(
                        "ppp {ppp} dark {dark} {c:?}: steps {steps:.4} (egui {egui_steps:.4}), partial {partial:.3} (egui {egui_partial:.3})"
                    );
                    assert!(
                        steps >= egui_steps * floor,
                        "{c:?} at {ppp}x (dark {dark}) is blurrier: {steps} < {floor} x {egui_steps}"
                    );
                }
                // Soft is unhinted on purpose; it must still draw.
                let (soft, _) = measure(UiText::Soft);
                assert!(soft > 0.0);
            }
        }
    }

    /// Writes the sample drawn by every renderer as PPM pictures (text colour over the panel
    /// colour, blended on sRGB values as the painter does) into `$NVP_TR_DUMP`, for looking at.
    #[test]
    #[ignore]
    fn dump_label_pictures() {
        let Ok(dir) = std::env::var("NVP_TR_DUMP") else {
            return;
        };
        let looks = [
            ("dark", true, [0xe6u8, 0xe6, 0xe6], [0x26u8, 0x28, 0x2c]),
            ("light", false, [0x1f, 0x1f, 0x1f], [0xf4, 0xf4, 0xf2]),
        ];
        for ppp in [1.0f32, 1.5] {
            for (name, dark, fg, bg) in looks {
                let colour = Color32::from_rgb(fg[0], fg[1], fg[2]);
                for c in UiText::ALL {
                    let (a, w, h) = draw_label(c, dark, colour, SAMPLE, 13.0, ppp);
                    let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
                    for v in &a {
                        for ch in 0..3 {
                            let x = bg[ch] as f32 * (1.0 - v) + fg[ch] as f32 * v;
                            ppm.push(x.round() as u8);
                        }
                    }
                    let path = format!("{dir}/{name}-{}-{}.ppm", (ppp * 10.0) as u32, c.key());
                    std::fs::write(&path, ppm).unwrap();
                    let (steps, partial) = sharpness(&a, w, h);
                    eprintln!("{path}: steps {steps:.4}, partial {partial:.3}");
                }
            }
        }
    }
}
