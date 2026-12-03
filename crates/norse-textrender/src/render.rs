//! The rasteriser and blend options: hinting, subpixel order, LCD filter, stem darkening, the blend parameters and
//! the presets. Plain data.
//!
//! Source: the original engine's `src/text/config.rs` (the rasteriser half; the font roles live in
//! [`crate::config`] with the `shaping` feature).

/// Hinting strength, as in fontconfig (`hintnone`, `hintslight`, `hintmedium`, `hintfull`), and `native`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Hinting {
    None,
    #[default]
    Slight,
    Medium,
    Full,
    /// The font's own instructions, vertical only (advances unchanged); the autohinter for fonts without
    /// instructions.
    // FreeType v40 / natural symmetric mode.
    Native,
}

impl Hinting {
    pub fn parse(s: &str) -> Option<Hinting> {
        match s.trim() {
            "none" | "off" => Some(Hinting::None),
            "slight" => Some(Hinting::Slight),
            "medium" => Some(Hinting::Medium),
            "full" => Some(Hinting::Full),
            "native" => Some(Hinting::Native),
            _ => None,
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            Hinting::None => "none",
            Hinting::Slight => "slight",
            Hinting::Medium => "medium",
            Hinting::Full => "full",
            Hinting::Native => "native",
        }
    }
}

/// Subpixel order of the screen (fontconfig `rgba`). `Auto`: the order the caller says the screen has
/// (`FontSystem::set_screen_subpixel`); greyscale until it says so. The crate never guesses the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Subpixel {
    #[default]
    None,
    Rgb,
    Bgr,
    Vrgb,
    Vbgr,
    Auto,
}

impl Subpixel {
    pub fn parse(s: &str) -> Option<Subpixel> {
        match s.trim() {
            "none" | "off" | "grayscale" | "greyscale" | "gray" | "grey" => Some(Subpixel::None),
            "rgb" => Some(Subpixel::Rgb),
            "bgr" => Some(Subpixel::Bgr),
            "vrgb" => Some(Subpixel::Vrgb),
            "vbgr" => Some(Subpixel::Vbgr),
            "auto" => Some(Subpixel::Auto),
            _ => None,
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            Subpixel::None => "none",
            Subpixel::Rgb => "rgb",
            Subpixel::Bgr => "bgr",
            Subpixel::Vrgb => "vrgb",
            Subpixel::Vbgr => "vbgr",
            Subpixel::Auto => "auto",
        }
    }
    /// LCD text (an order, not greyscale or auto).
    pub fn is_lcd(self) -> bool {
        !matches!(self, Subpixel::None | Subpixel::Auto)
    }
    pub fn vertical(self) -> bool {
        matches!(self, Subpixel::Vrgb | Subpixel::Vbgr)
    }
    pub fn swapped(self) -> bool {
        matches!(self, Subpixel::Bgr | Subpixel::Vbgr)
    }
}

/// The LCD filter, weights out of 256.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum LcdFilter {
    /// `[0, 85, 86, 85, 0]`: FreeType's light filter.
    #[default]
    Light,
    /// `[8, 77, 86, 77, 8]`: FreeType's default filter (`FT_LCD_FILTER_DEFAULT`).
    Default,
}

impl LcdFilter {
    pub fn parse(s: &str) -> Option<LcdFilter> {
        match s.trim() {
            "light" => Some(LcdFilter::Light),
            "default" | "standard" => Some(LcdFilter::Default),
            _ => None,
        }
    }
    pub fn weights(self) -> [u32; 5] {
        match self {
            LcdFilter::Light => [0, 85, 86, 85, 0],
            LcdFilter::Default => [8, 77, 86, 77, 8],
        }
    }
}

/// Stem darkening: the outline grows a little before it is rasterised, most at small sizes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum StemDarkening {
    #[default]
    Off,
    /// x 0.0121 · ppem, y 0.0151 · ppem, at most 0.3 px per side, none over 72 ppem.
    // The CoreGraphics curve as measured by Pathfinder.
    On,
}

impl StemDarkening {
    pub fn parse(s: &str) -> Option<StemDarkening> {
        match s.trim() {
            "off" | "none" => Some(StemDarkening::Off),
            "on" => Some(StemDarkening::On),
            _ => None,
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            StemDarkening::Off => "off",
            StemDarkening::On => "on",
        }
    }
    /// Growth per side in px (x, y) at em size `ppem`.
    pub fn amount(self, ppem: f32) -> (f32, f32) {
        match self {
            StemDarkening::Off => (0.0, 0.0),
            StemDarkening::On if ppem > 72.0 => (0.0, 0.0),
            StemDarkening::On => ((0.0121 * ppem).min(0.3), (0.0151 * ppem).min(0.3)),
        }
    }
}

/// The presets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Preset {
    /// The default: native hinting, gamma 2.0, contrast 1.0 (LCD 1.0), taper 1.0, light LCD filter.
    #[default]
    Balanced,
    /// Sharper and lighter: as `Balanced` with gamma 1.8, contrast 1.0 (LCD 0.5), taper 0.75.
    Crisp,
    /// No hinting, a near-linear blend without contrast, stem darkening, greyscale.
    Soft,
    /// What Linux toolkits draw with fontconfig's usual settings: slight autohinting, a straight blend, FreeType's
    /// default LCD filter.
    Linux,
    /// The caller's own [`RenderOpts`].
    Custom,
}

impl Preset {
    pub const ALL: [Preset; 5] = [Preset::Balanced, Preset::Crisp, Preset::Soft, Preset::Linux, Preset::Custom];
    pub fn parse(s: &str) -> Option<Preset> {
        let t = s.trim();
        Preset::ALL.into_iter().find(|p| p.key() == t)
    }
    pub fn key(self) -> &'static str {
        match self {
            Preset::Balanced => "balanced",
            Preset::Crisp => "crisp",
            Preset::Soft => "soft",
            Preset::Linux => "linux",
            Preset::Custom => "custom",
        }
    }
    /// The options of the preset (`Custom`: `None`, the caller decides).
    pub fn opts(self) -> Option<RenderOpts> {
        Some(match self {
            Preset::Balanced => RenderOpts::BALANCED,
            Preset::Crisp => RenderOpts { blend: Some(crate::gamma::Params::CRISP), ..RenderOpts::BALANCED },
            Preset::Soft => RenderOpts {
                antialias: true,
                hinting: Hinting::None,
                subpixel: Subpixel::None,
                blend: Some(crate::gamma::Params::SOFT),
                lcd_filter: LcdFilter::Light,
                stem: StemDarkening::On,
            },
            Preset::Linux => RenderOpts::LINUX,
            Preset::Custom => return None,
        })
    }
}

/// The rasteriser and blend options.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RenderOpts {
    pub antialias: bool,
    pub hinting: Hinting,
    pub subpixel: Subpixel,
    /// Gamma and contrast of the blend (`None`: a straight blend of sRGB values).
    pub blend: Option<crate::gamma::Params>,
    pub lcd_filter: LcdFilter,
    pub stem: StemDarkening,
}

impl RenderOpts {
    /// The default look ([`Preset::Balanced`]).
    pub const BALANCED: RenderOpts = RenderOpts {
        antialias: true,
        hinting: Hinting::Native,
        subpixel: Subpixel::Auto,
        blend: Some(crate::gamma::Params::BALANCED),
        lcd_filter: LcdFilter::Light,
        stem: StemDarkening::Off,
    };
    /// [`Preset::Linux`]: slight autohinting, greyscale, straight blend.
    pub const LINUX: RenderOpts = RenderOpts {
        antialias: true,
        hinting: Hinting::Slight,
        subpixel: Subpixel::None,
        blend: None,
        lcd_filter: LcdFilter::Default,
        stem: StemDarkening::Off,
    };
    /// Grey, unhinted, straight blend (plain exact-area coverage).
    pub const LEGACY: RenderOpts = RenderOpts {
        antialias: true,
        hinting: Hinting::None,
        subpixel: Subpixel::None,
        blend: None,
        lcd_filter: LcdFilter::Default,
        stem: StemDarkening::Off,
    };
    /// Plain options with a straight blend and FreeType's default filter.
    pub const fn basic(antialias: bool, hinting: Hinting, subpixel: Subpixel) -> RenderOpts {
        RenderOpts { antialias, hinting, subpixel, blend: None, lcd_filter: LcdFilter::Default, stem: StemDarkening::Off }
    }
    /// The options of a preset (`Custom` gives [`RenderOpts::BALANCED`]).
    pub fn preset(p: Preset) -> RenderOpts {
        p.opts().unwrap_or(RenderOpts::BALANCED)
    }
}

impl Default for RenderOpts {
    fn default() -> Self {
        RenderOpts::BALANCED
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_parse_by_key_only() {
        for p in Preset::ALL {
            assert_eq!(Preset::parse(p.key()), Some(p));
        }
        assert_eq!(Preset::parse(" crisp "), Some(Preset::Crisp));
        assert_eq!(Preset::parse("nope"), None);
        assert_eq!(RenderOpts::preset(Preset::Custom), RenderOpts::BALANCED);
    }

    #[test]
    fn stem_amounts() {
        assert_eq!(StemDarkening::On.amount(100.0), (0.0, 0.0));
        assert_eq!(StemDarkening::Off.amount(12.0), (0.0, 0.0));
        let (x, y) = StemDarkening::On.amount(10.0);
        assert!((x - 0.121).abs() < 1e-6 && (y - 0.151).abs() < 1e-6);
        assert_eq!(StemDarkening::On.amount(40.0), (0.3, 0.3));
    }
}
