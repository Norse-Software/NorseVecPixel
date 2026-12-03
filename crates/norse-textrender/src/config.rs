//! What the user chose for text: font roles like KDE Plasma's (general, fixed width, small, toolbar, menu, window
//! title), overrides per part of the program and per widget, the rasteriser options ([`RenderOpts`]), a forced DPI,
//! and fallback chains per script. Plain data; [`crate::FontSystem::set_config`] applies it.

// Source: the original engine's `src/text/config.rs` (the font half). Left in the original: its part names and layer
// namespaces; here the caller lists its parts and their roles in `FontConfig::part_roles`. The default chains name
// only freely licensed families (the original's also list the proprietary system fonts of other platforms).

use crate::render::RenderOpts;
use std::collections::BTreeMap;
use std::sync::Arc;

/// The six font roles of KDE Plasma's font settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Role {
    General,
    Fixed,
    Small,
    Toolbar,
    Menu,
    WindowTitle,
}

impl Role {
    pub const ALL: [Role; 6] = [Role::General, Role::Fixed, Role::Small, Role::Toolbar, Role::Menu, Role::WindowTitle];

    pub fn key(self) -> &'static str {
        match self {
            Role::General => "general",
            Role::Fixed => "fixed",
            Role::Small => "small",
            Role::Toolbar => "toolbar",
            Role::Menu => "menu",
            Role::WindowTitle => "window_title",
        }
    }

    pub fn parse(s: &str) -> Option<Role> {
        Role::ALL.into_iter().find(|r| r.key() == s.trim())
    }

    pub(crate) fn idx(self) -> usize {
        self as usize
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Slant {
    #[default]
    Normal,
    Italic,
    Oblique,
}

impl Slant {
    /// `normal`, `italic`, `oblique`; anything else (`auto`, empty) is `None` (inherit).
    pub fn parse(s: &str) -> Option<Slant> {
        match s.trim() {
            "normal" | "roman" | "upright" => Some(Slant::Normal),
            "italic" => Some(Slant::Italic),
            "oblique" => Some(Slant::Oblique),
            _ => None,
        }
    }
}

/// Standard ligatures and contextual alternates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Ligatures {
    /// In proportional text, not in fixed-width text (code, terminals, meters).
    #[default]
    On,
    /// Nowhere.
    Off,
    /// Also in fixed-width text (coding fonts like Fira Code, JetBrains Mono, Cascadia Code).
    All,
}

impl Ligatures {
    pub fn parse(s: &str) -> Option<Ligatures> {
        match s.trim() {
            "on" | "auto" | "true" => Some(Ligatures::On),
            "off" | "none" | "false" => Some(Ligatures::Off),
            "all" | "code" => Some(Ligatures::All),
            _ => None,
        }
    }
    /// Whether text of `role` gets ligatures.
    pub fn for_role(self, role: Role) -> bool {
        match self {
            Ligatures::Off => false,
            Ligatures::All => true,
            Ligatures::On => role != Role::Fixed,
        }
    }
}

/// The CJK variant: which country's glyph forms Han characters get.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CjkLocale {
    Japanese,
    SimplifiedChinese,
    TraditionalChinese,
    HongKong,
    Korean,
}

impl CjkLocale {
    /// `ja`, `zh-CN`/`zh-Hans`/`zh-SG`, `zh-TW`/`zh-Hant`, `zh-HK`/`zh-MO`, `ko`; also `ja_JP.UTF-8`-style
    /// locale names. Anything else is `None`.
    pub fn parse(s: &str) -> Option<CjkLocale> {
        let s = s.trim().split('.').next().unwrap_or("").replace('_', "-").to_ascii_lowercase();
        let lang = s.split('-').next().unwrap_or("");
        match lang {
            "ja" | "jp" => Some(CjkLocale::Japanese),
            "ko" | "kr" => Some(CjkLocale::Korean),
            "zh" => Some(if s.contains("hk") || s.contains("mo") {
                CjkLocale::HongKong
            } else if s.contains("tw") || s.contains("hant") {
                CjkLocale::TraditionalChinese
            } else {
                CjkLocale::SimplifiedChinese
            }),
            _ => None,
        }
    }
    /// The locale from the environment (`LC_ALL`, `LC_CTYPE`, `LANG`), if it is a CJK one.
    pub fn from_env() -> Option<CjkLocale> {
        ["LC_ALL", "LC_CTYPE", "LANG"].iter().filter_map(|k| std::env::var(k).ok()).find(|v| !v.is_empty()).and_then(|v| CjkLocale::parse(&v))
    }
    /// The BCP 47 tag the shaper gets (it selects the `locl` forms).
    pub fn bcp47(self) -> &'static str {
        match self {
            CjkLocale::Japanese => "ja",
            CjkLocale::SimplifiedChinese => "zh-Hans",
            CjkLocale::TraditionalChinese => "zh-Hant",
            CjkLocale::HongKong => "zh-HK",
            CjkLocale::Korean => "ko",
        }
    }
    /// Words in family names that mark fonts made for this locale (`Noto Sans CJK SC`, `Source Han Sans TC`).
    pub fn family_marks(self) -> &'static [&'static str] {
        match self {
            CjkLocale::Japanese => &[" jp", "japanese", "gothic", "mincho", "yu ", "ms ", "meiryo", "ipa", "takao", "hiragino"],
            CjkLocale::SimplifiedChinese => &[" sc", " cn", "simplified", "yahei", "simsun", "simhei", "wenquanyi", "gb", "dengxian", "pingfang sc"],
            CjkLocale::TraditionalChinese => &[" tc", " tw", "traditional", "jhenghei", "mingliu", "pmingliu", "big5", "pingfang tc"],
            CjkLocale::HongKong => &[" hk", " hc", "hkscs", " tc", "jhenghei", "mingliu"],
            CjkLocale::Korean => &[" kr", " k", "korean", "malgun", "nanum", "gulim", "batang"],
        }
    }
}

/// Writing systems with their own fallback chain.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Script {
    Latin,
    Greek,
    Cyrillic,
    Arabic,
    Hebrew,
    Devanagari,
    Thai,
    Cjk,
    Hangul,
    Emoji,
    Symbols,
    Other,
}

impl Script {
    pub const ALL: [Script; 12] = [
        Script::Latin,
        Script::Greek,
        Script::Cyrillic,
        Script::Arabic,
        Script::Hebrew,
        Script::Devanagari,
        Script::Thai,
        Script::Cjk,
        Script::Hangul,
        Script::Emoji,
        Script::Symbols,
        Script::Other,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Script::Latin => "latin",
            Script::Greek => "greek",
            Script::Cyrillic => "cyrillic",
            Script::Arabic => "arabic",
            Script::Hebrew => "hebrew",
            Script::Devanagari => "devanagari",
            Script::Thai => "thai",
            Script::Cjk => "cjk",
            Script::Hangul => "hangul",
            Script::Emoji => "emoji",
            Script::Symbols => "symbols",
            Script::Other => "other",
        }
    }

    pub fn parse(s: &str) -> Option<Script> {
        Script::ALL.into_iter().find(|x| x.key() == s.trim())
    }

    /// The script of `c` (by Unicode block; good enough to pick a fallback font).
    pub fn of(c: char) -> Script {
        let u = c as u32;
        match u {
            0x0000..=0x024F | 0x1E00..=0x1EFF | 0x2C60..=0x2C7F | 0xA720..=0xA7FF | 0xAB30..=0xAB6F | 0x2000..=0x206F | 0x20A0..=0x20CF => {
                Script::Latin
            }
            0x0370..=0x03FF | 0x1F00..=0x1FFF => Script::Greek,
            0x0400..=0x052F | 0x1C80..=0x1C8F | 0x2DE0..=0x2DFF | 0xA640..=0xA69F => Script::Cyrillic,
            0x0590..=0x05FF | 0xFB1D..=0xFB4F => Script::Hebrew,
            0x0600..=0x06FF | 0x0750..=0x077F | 0x08A0..=0x08FF | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF => Script::Arabic,
            0x0900..=0x097F | 0xA8E0..=0xA8FF => Script::Devanagari,
            0x0E00..=0x0E7F => Script::Thai,
            0x1100..=0x11FF | 0x3130..=0x318F | 0xA960..=0xA97F | 0xAC00..=0xD7FF => Script::Hangul,
            0x2E80..=0x2FDF
            | 0x3000..=0x312F
            | 0x31A0..=0x31FF
            | 0x3200..=0x33FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0xFE30..=0xFE4F
            | 0xFF00..=0xFFEF
            | 0x20000..=0x3134F => Script::Cjk,
            0x1F000..=0x1F0FF | 0x1F1E6..=0x1F1FF | 0x1F300..=0x1FAFF => Script::Emoji,
            0x2190..=0x23FF | 0x2460..=0x27BF | 0x2900..=0x2BFF | 0x1F100..=0x1F1E5 | 0x1D400..=0x1D7FF | 0xE000..=0xF8FF => Script::Symbols,
            _ => Script::Other,
        }
    }
}

/// Characters that take no room and draw nothing (joiners, variation selectors, controls).
pub fn zero_width(c: char) -> bool {
    matches!(c as u32, 0x00..=0x1F | 0x7F..=0x9F | 0x200B..=0x200F | 0x2060..=0x2064 | 0xFE00..=0xFE0F | 0xE0100..=0xE01EF | 0xFEFF)
}

/// Family, size, weight and style. Empty / zero / `None` fields inherit.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct FontSpec {
    pub family: String,
    /// Size of normal text in logical px; 0 = inherit.
    pub size: f32,
    /// 100..=900; 0 = inherit.
    pub weight: u16,
    pub slant: Option<Slant>,
}

impl FontSpec {
    pub fn family(f: &str) -> FontSpec {
        FontSpec { family: f.to_string(), ..Default::default() }
    }
    /// Fields set in `o` replace ours.
    pub fn overlay(&mut self, o: &FontSpec) {
        if !o.family.trim().is_empty() {
            self.family = o.family.trim().to_string();
        }
        if o.size > 0.0 {
            self.size = o.size;
        }
        if o.weight > 0 {
            self.weight = o.weight;
        }
        if o.slant.is_some() {
            self.slant = o.slant;
        }
    }
}

/// Font override of a part of the program (a toolbar, a menu) or of one widget.
#[derive(Clone, Debug, PartialEq)]
pub struct Override {
    /// The role this part's text uses; `None` = the part's default role.
    pub role: Option<Role>,
    pub spec: FontSpec,
    /// Multiplies all text sizes in the part.
    pub scale: f32,
}

impl Default for Override {
    fn default() -> Self {
        Override { role: None, spec: FontSpec::default(), scale: 1.0 }
    }
}

impl Override {
    pub fn is_empty(&self) -> bool {
        self.role.is_none() && self.spec == FontSpec::default() && (self.scale - 1.0).abs() < 1e-6
    }
}

/// Which font text uses, inside a part of the program: the widget it belongs to and an explicit role. The part
/// itself is set with [`crate::FontSystem::set_part`].
#[derive(Clone, Debug, PartialEq, Eq, Hash, Default)]
pub struct FontScope {
    pub widget: Option<Arc<str>>,
    pub role: Option<Role>,
}

impl FontScope {
    pub fn widget(name: &str) -> FontScope {
        FontScope { widget: Some(name.into()), role: None }
    }
    pub fn role(role: Role) -> FontScope {
        FontScope { widget: None, role: Some(role) }
    }
}

/// Everything about fonts. `Default` asks for the system's sans-serif with the reserve chain and
/// [`RenderOpts::BALANCED`].
#[derive(Clone, Debug, PartialEq)]
pub struct FontConfig {
    /// Indexed by `Role::idx`. Empty fields inherit from `General`; `Fixed` inherits nothing of the family.
    pub roles: [FontSpec; 6],
    /// The size the modules mean by normal text (`font.size_body`): a role or part size of `base_px`
    /// draws text at the size the module asked for, a bigger one scales it up.
    pub base_px: f32,
    /// Weight of bold text (`font.weight_strong`).
    pub strong_weight: u16,
    pub parts: BTreeMap<String, Override>,
    /// The role each part of the program uses when `parts` does not say (a toolbar's text is `Toolbar`); parts not
    /// listed use `General`.
    pub part_roles: BTreeMap<String, Role>,
    pub widgets: BTreeMap<String, Override>,
    /// Families tried when the chosen family is not installed, in order.
    pub family_fallback: Vec<String>,
    /// Families tried first for characters of a script the chosen font does not have.
    pub script_fallback: BTreeMap<Script, Vec<String>>,
    pub render: RenderOpts,
    /// Forced font DPI (KDE "Force font DPI"); 0 = off. Text is scaled by `dpi / 96`.
    pub dpi: f32,
    /// Ligatures and contextual alternates (`font.ligatures`).
    pub ligatures: Ligatures,
    /// The CJK variant (`font.cjk_locale`); `None` = from the environment's locale.
    pub cjk_locale: Option<CjkLocale>,
}

pub const DEFAULT_FAMILY_FALLBACK: &[&str] = &["Inter", "Noto Sans", "DejaVu Sans", "Liberation Sans"];

/// Built-in fallback chains per script (the schema's defaults).
pub fn default_script_fallback(s: Script) -> &'static [&'static str] {
    match s {
        Script::Cjk => &["Noto Sans CJK JP", "Noto Sans CJK SC", "Source Han Sans", "WenQuanYi Micro Hei", "Droid Sans Fallback"],
        Script::Hangul => &["Noto Sans CJK KR", "Source Han Sans K", "NanumGothic"],
        Script::Emoji => &["Noto Color Emoji", "Twemoji", "JoyPixels", "Symbola"],
        Script::Symbols => &["Noto Sans Symbols", "Noto Sans Symbols 2", "DejaVu Sans", "Symbola"],
        Script::Arabic => &["Noto Sans Arabic", "Noto Naskh Arabic", "DejaVu Sans"],
        Script::Hebrew => &["Noto Sans Hebrew", "DejaVu Sans"],
        Script::Devanagari => &["Noto Sans Devanagari", "Lohit Devanagari"],
        Script::Thai => &["Noto Sans Thai", "Noto Sans Thai Looped"],
        Script::Greek | Script::Cyrillic => &["Noto Sans", "DejaVu Sans"],
        Script::Latin | Script::Other => &[],
    }
}

impl Default for FontConfig {
    fn default() -> Self {
        FontConfig {
            roles: Default::default(),
            base_px: 13.0,
            strong_weight: 700,
            parts: BTreeMap::new(),
            part_roles: BTreeMap::new(),
            widgets: BTreeMap::new(),
            family_fallback: DEFAULT_FAMILY_FALLBACK.iter().map(|s| s.to_string()).collect(),
            script_fallback: Script::ALL.into_iter().map(|s| (s, default_script_fallback(s).iter().map(|x| x.to_string()).collect())).collect(),
            render: RenderOpts::default(),
            dpi: 0.0,
            ligatures: Ligatures::On,
            cjk_locale: None,
        }
    }
}

/// A fully resolved style: what text in one place is drawn with.
#[derive(Clone, Debug, PartialEq)]
pub struct Style {
    pub role: Role,
    pub family: String,
    pub weight: u16,
    pub slant: Slant,
    /// Text sizes in this place are multiplied by this (role/part/widget size, scale, DPI).
    pub factor: f32,
}

impl FontConfig {
    /// The style of text in `part` (a surface), `scope` (widget and explicit role) and `bold`.
    ///
    /// Order, last wins: the role (explicit > widget's > part's > the part's default role), the part's
    /// own family/size/weight/style, the widget's. Bold text uses `strong_weight` (or 200 more than
    /// the chosen weight, if that is heavier).
    pub fn style(&self, part: Option<&str>, scope: &FontScope, bold: bool) -> Style {
        let part_o = part.and_then(|p| self.parts.get(p));
        let widget_o = scope.widget.as_deref().and_then(|w| self.widgets.get(w));
        let part_role = part_o.and_then(|o| o.role).unwrap_or_else(|| part.and_then(|p| self.part_roles.get(p).copied()).unwrap_or(Role::General));
        let role = scope.role.or(widget_o.and_then(|o| o.role)).unwrap_or(part_role);
        let general = &self.roles[Role::General.idx()];
        let mut spec = general.clone();
        if role == Role::Fixed {
            // Fixed width never inherits the proportional family.
            spec.family = String::new();
        }
        if role != Role::General {
            spec.overlay(&self.roles[role.idx()]);
        }
        let mut scale = 1.0;
        for (i, o) in [part_o, widget_o].into_iter().enumerate() {
            let Some(o) = o else { continue };
            let mut own = o.spec.clone();
            if i == 0 && role != part_role {
                // A widget or the code asked for another role (fixed width for a CPU meter): the
                // part's family is for the part's role, the rest (size, weight, scale) still applies.
                own.family.clear();
            }
            spec.overlay(&own);
            scale *= if o.scale > 0.0 { o.scale } else { 1.0 };
        }
        if spec.family.trim().is_empty() && role == Role::Fixed {
            spec.family = "monospace".into();
        }
        let base_weight = if spec.weight > 0 { spec.weight } else { 400 };
        let weight = if bold { self.strong_weight.max(base_weight + 200).min(1000) } else { base_weight };
        // `spec.size` is an em size (KDE); body text is drawn at `base_px * LAYOUT_EM` em.
        let size_factor = if spec.size > 0.0 && self.base_px > 0.0 { spec.size / (self.base_px * crate::system::LAYOUT_EM) } else { 1.0 };
        let dpi = if self.dpi > 0.0 { self.dpi / 96.0 } else { 1.0 };
        Style { role, family: spec.family.trim().to_string(), weight, slant: spec.slant.unwrap_or_default(), factor: size_factor * scale * dpi }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> FontConfig {
        let mut c = FontConfig::default();
        c.roles[Role::General.idx()] = FontSpec { family: "SF Pro".into(), size: 13.0, weight: 400, slant: None };
        c.roles[Role::Fixed.idx()] = FontSpec { family: "Hack".into(), ..Default::default() };
        c.roles[Role::Toolbar.idx()] = FontSpec { size: 14.0, weight: 500, ..Default::default() };
        c.roles[Role::Menu.idx()] = FontSpec { family: "Inter".into(), ..Default::default() };
        c.roles[Role::Small.idx()] = FontSpec { size: 11.0, ..Default::default() };
        c.strong_weight = 600;
        // Body text whose em size is 13 (role sizes are em sizes, `base_px` is a layout line height).
        c.base_px = 13.0 / crate::system::LAYOUT_EM;
        for (p, r) in [("bar", Role::Toolbar), ("dock", Role::Toolbar), ("menu", Role::Menu), ("tooltip", Role::Small)] {
            c.part_roles.insert(p.into(), r);
        }
        c
    }

    #[test]
    fn roles_inherit_from_general() {
        let c = cfg();
        let g = c.style(None, &FontScope::default(), false);
        assert_eq!((g.role, g.family.as_str(), g.weight, g.slant), (Role::General, "SF Pro", 400, Slant::Normal));
        assert!((g.factor - 1.0).abs() < 1e-6);
        let m = c.style(Some("menu"), &FontScope::default(), false);
        assert_eq!((m.role, m.family.as_str(), m.weight), (Role::Menu, "Inter", 400));
        let t = c.style(Some("bar"), &FontScope::default(), false);
        assert_eq!((t.role, t.family.as_str(), t.weight), (Role::Toolbar, "SF Pro", 500));
        assert!((t.factor - 14.0 / 13.0).abs() < 1e-6);
        let s = c.style(Some("tooltip"), &FontScope::default(), false);
        assert!((s.factor - 11.0 / 13.0).abs() < 1e-6, "small role size");
        // Window title has nothing of its own: it is the general font.
        let w = c.style(None, &FontScope::role(Role::WindowTitle), false);
        assert_eq!((w.family.as_str(), w.weight), ("SF Pro", 400));
    }

    #[test]
    fn fixed_role_never_takes_the_proportional_family() {
        let mut c = cfg();
        assert_eq!(c.style(None, &FontScope::role(Role::Fixed), false).family, "Hack");
        c.roles[Role::Fixed.idx()].family.clear();
        assert_eq!(c.style(None, &FontScope::role(Role::Fixed), false).family, "monospace");
    }

    #[test]
    fn part_and_widget_overrides_win_in_order() {
        let mut c = cfg();
        c.parts.insert(
            "bar".into(),
            Override { role: None, spec: FontSpec { family: "SF Pro Display".into(), weight: 600, ..Default::default() }, scale: 1.15 },
        );
        c.widgets.insert(
            "clock".into(),
            Override { role: None, spec: FontSpec { weight: 700, size: 16.0, slant: Some(Slant::Italic), ..Default::default() }, scale: 1.0 },
        );
        c.widgets.insert("cpu".into(), Override { role: Some(Role::Fixed), ..Default::default() });
        let bar = c.style(Some("bar"), &FontScope::default(), false);
        assert_eq!((bar.family.as_str(), bar.weight), ("SF Pro Display", 600));
        assert!((bar.factor - 14.0 / 13.0 * 1.15).abs() < 1e-5);
        let clock = c.style(Some("bar"), &FontScope::widget("clock"), false);
        assert_eq!((clock.family.as_str(), clock.weight, clock.slant), ("SF Pro Display", 700, Slant::Italic));
        assert!((clock.factor - 16.0 / 13.0 * 1.15).abs() < 1e-5);
        // A widget can switch role: then the part's family (meant for its own role) does not apply,
        // but its weight and scale do.
        let cpu = c.style(Some("bar"), &FontScope::widget("cpu"), false);
        assert_eq!((cpu.role, cpu.family.as_str(), cpu.weight), (Role::Fixed, "Hack", 600));
        assert!((cpu.factor - 1.15).abs() < 1e-5);
        // An explicit role from the code beats the widget's.
        assert_eq!(c.style(Some("bar"), &FontScope { widget: Some("cpu".into()), role: Some(Role::Small) }, false).role, Role::Small);
        // Unknown widgets and parts change nothing.
        assert_eq!(c.style(Some("bar"), &FontScope::widget("nope"), false), bar);
        assert_eq!(c.style(Some("nope"), &FontScope::default(), false).family, "SF Pro");
    }

    #[test]
    fn bold_weight_and_forced_dpi() {
        let mut c = cfg();
        assert_eq!(c.style(None, &FontScope::default(), true).weight, 600);
        c.roles[Role::General.idx()].weight = 500;
        assert_eq!(c.style(None, &FontScope::default(), true).weight, 700);
        c.dpi = 144.0;
        assert!((c.style(None, &FontScope::default(), false).factor - 1.5).abs() < 1e-6);
    }

    #[test]
    fn scripts_and_zero_width() {
        assert_eq!(Script::of('a'), Script::Latin);
        assert_eq!(Script::of('ø'), Script::Latin);
        assert_eq!(Script::of('Ж'), Script::Cyrillic);
        assert_eq!(Script::of('λ'), Script::Greek);
        assert_eq!(Script::of('漢'), Script::Cjk);
        assert_eq!(Script::of('か'), Script::Cjk);
        assert_eq!(Script::of('한'), Script::Hangul);
        assert_eq!(Script::of('😀'), Script::Emoji);
        assert_eq!(Script::of('🇳'), Script::Emoji);
        assert_eq!(Script::of('→'), Script::Symbols);
        assert_eq!(Script::of('ש'), Script::Hebrew);
        assert_eq!(Script::of('ع'), Script::Arabic);
        assert!(zero_width('\u{200D}') && zero_width('\u{FE0F}') && zero_width('\n'));
        assert!(!zero_width(' ') && !zero_width('a'));
    }

    #[test]
    fn ligature_modes_and_cjk_locales() {
        assert!(Ligatures::On.for_role(Role::General) && !Ligatures::On.for_role(Role::Fixed));
        assert!(Ligatures::All.for_role(Role::Fixed) && !Ligatures::Off.for_role(Role::General));
        assert_eq!(Ligatures::parse("all"), Some(Ligatures::All));
        assert_eq!(Ligatures::parse("sideways"), None);
        assert_eq!(CjkLocale::parse("ja_JP.UTF-8"), Some(CjkLocale::Japanese));
        assert_eq!(CjkLocale::parse("zh_CN.UTF-8"), Some(CjkLocale::SimplifiedChinese));
        assert_eq!(CjkLocale::parse("zh-Hant"), Some(CjkLocale::TraditionalChinese));
        assert_eq!(CjkLocale::parse("zh_HK"), Some(CjkLocale::HongKong));
        assert_eq!(CjkLocale::parse("ko-KR"), Some(CjkLocale::Korean));
        assert_eq!(CjkLocale::parse("nb_NO.UTF-8"), None);
        assert_eq!(CjkLocale::parse("auto"), None);
    }

    #[test]
    fn parts_without_a_role_are_general() {
        let c = cfg();
        assert_eq!(c.style(Some("bar"), &FontScope::default(), false).role, Role::Toolbar);
        assert_eq!(c.style(Some("settings"), &FontScope::default(), false).role, Role::General);
        assert_eq!(FontConfig::default().style(Some("bar"), &FontScope::default(), false).role, Role::General);
    }
}
