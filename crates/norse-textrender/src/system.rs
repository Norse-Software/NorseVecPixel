//! The font system: which font for which text (roles, per-part and per-widget overrides, fallback chains per script,
//! the installed fonts), shaping, measuring, eliding, wrapping, and drawing through the glyph cache and the blend
//! tables. Glyphs are rasterised once per (face, glyph, size, position, subpixel order); drawing a string is a
//! lookup plus a coverage blit.
//!
//! * Which font: [`FontConfig`] (roles, overrides per part and widget, a forced DPI) and the current scope (the
//!   part, set with [`FontSystem::set_part`], and [`FontScope`] for a widget or an explicit role). Measuring and
//!   drawing use the same scope, so layouts fit what is drawn.
//! * Which face for a character: the style's family (closest weight and slant, synthetic bold and italic when the
//!   family has none), the family reserve (`family_fallback`), the chain of the character's script, then any
//!   installed face that has it.
//! * The installed fonts come from a [`Catalog`]. Without a config (`FontConfig::default()`) and with a built-in
//!   chain ([`FontSystem::set_builtin_chain`]), nothing is enumerated.
//! * Text is shaped: kerning, ligatures, Arabic and Indic forms, right-to-left runs, emoji sequences and flags.
//!   Shaped lines are cached, so measuring and drawing the same text again costs a hash lookup, and both always see
//!   the same glyphs.
//! * Sizes (`px`) are layout sizes: line heights, as in the program this came from (`em = px · LAYOUT_EM`).
//! * The screen's subpixel order is the caller's to say ([`FontSystem::set_screen_subpixel`]); nothing here reads
//!   EDID or guesses.

// Source: the original engine's `src/text.rs`. Changes: the glyph atlases are `atlas::GlyphCache`, the blit is
// `blend::blit`; the built-in chain of font files is the caller's (`set_builtin_chain`, empty by default); the
// original's switch back to the older blend is `set_classic`; no `assert!`/`unwrap` (a system without any usable
// font draws nothing and says so through `has_font`); hostile buffers and clips are errors.

use crate::atlas::{Glyph, GlyphKind, PlacedGlyph};
use crate::atlas::{GlyphCache, EMPTY, SUBPIXEL_BINS};
use crate::blend::Target;
use crate::blob::Blob;
use crate::catalog::{Catalog, FaceInfo};
use crate::config::{self, FontConfig, FontScope, Role, Script, Slant, Style};
use crate::error::{Error, Result};
use crate::face::Face;
use crate::render::{Hinting, RenderOpts, Subpixel};
use crate::shape::{self, break_opportunities, cluster_boundaries, ShapedGlyph, SKIP};
use crate::{gamma, prefetch};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Layout sizes (the `px` the API takes) are line heights: ascent + descent of Noto Sans (1069 + 293 per 1000 em).
/// The em size is `px * LAYOUT_EM`. Sizes typed into a [`FontSpec`](crate::FontSpec) are em sizes;
/// [`FontConfig::style`] converts them.
pub const LAYOUT_EM: f32 = 1000.0 / 1362.0;

/// A resolved style: the faces to try, in order, and the size factor.
pub(crate) struct StyleEntry {
    pub(crate) chain: Vec<u16>,
    pub(crate) weight: u16,
    pub(crate) slant: Slant,
    pub(crate) factor: f32,
    /// Standard ligatures and contextual alternates on (the config and the role).
    pub(crate) ligatures: bool,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct StyleKey {
    part: Option<Arc<str>>,
    scope: FontScope,
    bold: bool,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct FaceKey {
    /// The catalog's name for it (one file can be listed under several names).
    family: String,
    path: PathBuf,
    index: u32,
    instance: u16,
    weight: Option<u16>,
    synth_bold: bool,
    synth_italic: bool,
}

/// One place where a font is in use (for font lists and previews).
#[derive(Clone, Debug, PartialEq)]
pub struct InUse {
    /// `role.general`, `part.toolbar`, `widget.clock`.
    pub place: String,
    pub wanted: String,
    pub used: String,
    pub weight: u16,
    pub slant: Slant,
    pub factor: f32,
}

pub struct FontSystem {
    cfg: FontConfig,
    catalog: Option<Arc<Catalog>>,
    load_catalog: fn() -> Catalog,
    /// Font files tried, in order, without a config (regular, bold), and files added after them.
    builtin_sans: Vec<(PathBuf, PathBuf)>,
    builtin_extra: Vec<PathBuf>,
    blobs: HashMap<PathBuf, Option<Arc<Blob>>>,
    pub(crate) faces: Vec<Face>,
    face_index: HashMap<FaceKey, Option<u16>>,
    pub(crate) styles: Vec<StyleEntry>,
    style_index: HashMap<StyleKey, u16>,
    script_faces: HashMap<(Script, u16, Slant), Vec<u16>>,
    scan_hit: HashMap<Script, u16>,
    scan_none: HashSet<Script>,
    pub(crate) part: Option<Arc<str>>,
    pub(crate) scope: FontScope,
    pub(crate) cur: [Option<u16>; 2],
    char_face: HashMap<(char, u16), Option<(u16, u32)>>,
    /// The glyph atlases (sizes in layout px: `em_scale` is [`LAYOUT_EM`]).
    pub(crate) cache: GlyphCache,
    /// (ascent, descent) per (face, quarter px): read once, not per text item.
    lines: HashMap<(u16, u16), (f32, f32)>,
    generation: u64,
    /// Faces whose characters were checked by the last-resort scan (tests look at this).
    pub scanned_faces: u64,
    /// Shaped lines (text, style, size).
    pub(crate) shaped_lines: shape::LineCache,
    /// Scratch for `blit` (the placed glyphs of one run).
    placed: Vec<PlacedGlyph>,
    /// The blend tables of the text colours in use.
    luts: gamma::LutCache,
    /// The subpixel order the caller says the screen being drawn on has (what `Subpixel::Auto` uses); and whether
    /// LCD text is allowed in what is being drawn (not inside a layer with opacity, scale or blur, not at a
    /// fractional scale).
    screen_sub: Subpixel,
    lcd_ok: bool,
    /// Draw as the engine did before the hinting and blend work (see [`FontSystem::set_classic`]).
    classic: bool,
    /// The options in force: `cfg.render`, or the classic ones.
    pub(crate) render: RenderOpts,
    /// Where `elide` cut a text: (text, style, size, max width) -> byte offset.
    elides: shape::IdMap<(Box<str>, u16, u32, u32, usize)>,
    pub(crate) shape: shape::ShapeState,
    /// The CJK variant (config, else the environment's locale).
    pub(crate) cjk: Option<config::CjkLocale>,
    /// `cfg == FontConfig::default()` (compared once per config, not per text).
    cfg_default: bool,
    /// No usable font was found for a style (nothing is drawn).
    no_font: bool,
    /// ASCII and Latin-1 rasterised ahead in idle time (prefetch.rs).
    pub(crate) prefetch: prefetch::Prefetch,
}

/// The built-in sans chain of the program this came from: Noto Sans, Inter, DejaVu Sans, Liberation Sans (regular
/// and bold files at Arch Linux's paths), then DejaVu Sans and Noto's symbol fonts. For callers that want the same
/// fonts without enumerating the installed ones ([`FontSystem::set_builtin_chain`]).
pub const SHELL_SANS: [(&str, &str); 4] = [
    ("/usr/share/fonts/noto/NotoSans-Regular.ttf", "/usr/share/fonts/noto/NotoSans-Bold.ttf"),
    ("/usr/share/fonts/inter/Inter-Regular.otf", "/usr/share/fonts/inter/Inter-Bold.otf"),
    ("/usr/share/fonts/TTF/DejaVuSans.ttf", "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf"),
    ("/usr/share/fonts/liberation/LiberationSans-Regular.ttf", "/usr/share/fonts/liberation/LiberationSans-Bold.ttf"),
];
pub const SHELL_EXTRA: [&str; 3] = [
    "/usr/share/fonts/TTF/DejaVuSans.ttf",
    "/usr/share/fonts/noto/NotoSansSymbols-Regular.ttf",
    "/usr/share/fonts/noto/NotoSansSymbols2-Regular.ttf",
];

fn is_generic(f: &str) -> Option<&'static str> {
    match f.trim().to_ascii_lowercase().as_str() {
        "" | "sans" | "sans-serif" | "system-ui" | "ui-sans-serif" => Some("sans-serif"),
        "serif" => Some("serif"),
        "mono" | "monospace" | "ui-monospace" => Some("monospace"),
        "emoji" => Some("emoji"),
        _ => None,
    }
}

fn generic_builtin(g: &str) -> &'static [&'static str] {
    match g {
        "serif" => &["Noto Serif", "DejaVu Serif", "Liberation Serif"],
        "monospace" => &["Noto Sans Mono", "DejaVu Sans Mono", "Liberation Mono", "Hack", "Adwaita Mono"],
        "emoji" => &["Noto Color Emoji", "Twemoji"],
        _ => &["Noto Sans", "Inter", "DejaVu Sans", "Liberation Sans"],
    }
}

/// Family names that suggest a script, for ordering the last-resort scan.
fn script_hint(s: Script) -> &'static [&'static str] {
    match s {
        Script::Cjk => &["cjk", "han", "gothic", "mincho", "hei", "song", "ming", "kai", "wenquanyi", "droid sans fallback"],
        Script::Hangul => &["kr", "korean", "nanum"],
        Script::Emoji => &["emoji"],
        Script::Arabic => &["arab", "naskh", "kufi"],
        Script::Hebrew => &["hebrew"],
        Script::Devanagari => &["devanagari", "hindi", "lohit"],
        Script::Thai => &["thai"],
        Script::Symbols => &["symbol", "math", "dejavu"],
        Script::Greek | Script::Cyrillic | Script::Latin | Script::Other => &["noto sans", "dejavu"],
    }
}

/// The faces to try for a character of `script`: emoji from the emoji chain first; complex scripts (Arabic, Hebrew,
/// Indic, Thai, CJK) from the chosen family, then their own chain, then the reserve families; everything else from
/// the style's families, then the script's chain.
pub(crate) fn fallback_order(script: Script, chain: &[u16], scripted: &[u16]) -> Vec<u16> {
    let (first, rest) = (chain.get(..1).unwrap_or(&[]), chain.get(1..).unwrap_or(&[]));
    match script {
        Script::Emoji => scripted.iter().chain(chain.iter()).copied().collect(),
        Script::Arabic | Script::Hebrew | Script::Devanagari | Script::Thai | Script::Cjk | Script::Hangul => {
            first.iter().chain(scripted.iter()).chain(rest.iter()).copied().collect()
        }
        _ => chain.iter().chain(scripted.iter()).copied().collect(),
    }
}

impl FontSystem {
    /// A font system that reads the installed fonts ([`Catalog::system_prefetched`]) when it needs them.
    pub fn new() -> Self {
        Self::with_loader(Catalog::system_prefetched)
    }

    /// A font system that reads the installed fonts with `load` (when a config needs them).
    pub fn with_loader(load: fn() -> Catalog) -> Self {
        FontSystem {
            cfg: FontConfig::default(),
            catalog: None,
            load_catalog: load,
            builtin_sans: Vec::new(),
            builtin_extra: Vec::new(),
            blobs: HashMap::new(),
            faces: Vec::new(),
            face_index: HashMap::new(),
            styles: Vec::new(),
            style_index: HashMap::new(),
            script_faces: HashMap::new(),
            scan_hit: HashMap::new(),
            scan_none: HashSet::new(),
            part: None,
            scope: FontScope::default(),
            cur: [None, None],
            char_face: HashMap::new(),
            cache: GlyphCache::with_em_scale(LAYOUT_EM),
            lines: HashMap::new(),
            generation: 0,
            scanned_faces: 0,
            shaped_lines: shape::LineCache::new(),
            placed: Vec::new(),
            luts: gamma::LutCache::new(),
            screen_sub: Subpixel::None,
            lcd_ok: true,
            classic: false,
            render: FontConfig::default().render,
            elides: shape::IdMap::default(),
            shape: shape::ShapeState::new(),
            cjk: config::CjkLocale::from_env(),
            cfg_default: true,
            no_font: false,
            prefetch: prefetch::Prefetch::default(),
        }
    }

    /// Uses `cat` as the installed fonts (tests, previews).
    pub fn with_catalog(cat: Catalog) -> Self {
        let mut s = Self::new();
        s.catalog = Some(Arc::new(cat));
        s
    }

    /// Font files used without a config, so nothing is enumerated: the first `sans` pair (regular, bold) whose
    /// regular file loads, then every `extra` file that loads. Empty (the default): the installed fonts are read.
    /// [`SHELL_SANS`] and [`SHELL_EXTRA`] are one such chain. Drops what was resolved.
    pub fn set_builtin_chain(&mut self, sans: &[(&str, &str)], extra: &[&str]) {
        self.builtin_sans = sans.iter().map(|(r, b)| (PathBuf::from(r), PathBuf::from(b))).collect();
        self.builtin_extra = extra.iter().map(PathBuf::from).collect();
        self.reset_resolved();
        self.generation += 1;
    }

    /// Draw as the engine did before native hinting and the blend tables: without a config the old options
    /// (grey, unhinted, whole-pixel pens), with one its hinting and subpixel choices with `Native` as `Slight`, no
    /// gamma or contrast, FreeType's default LCD filter, and LCD text also over transparent pixels. For comparing
    /// pictures; off by default.
    pub fn set_classic(&mut self, on: bool) {
        if self.classic != on {
            self.classic = on;
            self.render = effective_render(&self.cfg.render, self.cfg_default, on);
            self.reset_resolved();
            for f in &mut self.faces {
                f.clear_hints();
            }
            self.generation += 1;
        }
    }

    // ------------------------------------------------------------------ config and scope

    pub fn config(&self) -> &FontConfig {
        &self.cfg
    }

    /// Bumped once per change that alters how text looks (redraw once when it moves). A GPU mirror of the atlases
    /// uploads them anew when it moves.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Whether every style resolved so far found a usable font (`false`: some text draws as nothing).
    pub fn has_font(&self) -> bool {
        !self.no_font
    }

    /// Applies a font config. Returns whether anything changed; an equal config is a no-op (no cache is dropped,
    /// nothing redraws).
    pub fn set_config(&mut self, cfg: FontConfig) -> bool {
        if cfg == self.cfg {
            return false;
        }
        let raster_changed = cfg.render != self.cfg.render;
        self.cfg = cfg;
        self.cfg_default = self.cfg == FontConfig::default();
        self.render = effective_render(&self.cfg.render, self.cfg_default, self.classic);
        self.cjk = self.cfg.cjk_locale.or_else(config::CjkLocale::from_env);
        self.generation += 1;
        self.reset_resolved();
        if raster_changed {
            for f in &mut self.faces {
                f.clear_hints();
            }
        }
        true
    }

    /// Drops everything resolved from the config: styles, chains, character lookups, shaped lines and glyphs.
    fn reset_resolved(&mut self) {
        self.shaped_lines.clear();
        self.elides.clear();
        // Styles, chains and character lookups depend on the families; the glyph bitmaps on the sizes and the
        // rasteriser options. Start the atlases over (they refill on the next frame).
        self.styles.clear();
        self.style_index.clear();
        self.script_faces.clear();
        self.scan_hit.clear();
        self.scan_none.clear();
        self.char_face.clear();
        self.cur = [None, None];
        self.cache.clear();
        self.lines.clear();
        self.luts.clear();
        self.prefetch.reset();
        self.no_font = false;
    }

    /// The subpixel order of the screen the next text is drawn on (what `Subpixel::Auto` uses; `None` = greyscale).
    /// Cheap to call every frame: glyphs of each order are kept apart, nothing is dropped.
    pub fn set_screen_subpixel(&mut self, s: Subpixel) {
        self.screen_sub = if s == Subpixel::Auto { Subpixel::None } else { s };
    }
    pub fn screen_subpixel(&self) -> Subpixel {
        self.screen_sub
    }
    /// Whether LCD text may be drawn now (say no inside a faded, scaled or blurred layer and at a fractional
    /// scale); greyscale otherwise, with the same gamma and contrast.
    pub fn set_lcd_allowed(&mut self, ok: bool) {
        self.lcd_ok = ok;
    }

    /// The subpixel order text is rasterised with now (`None` = greyscale).
    pub fn effective_subpixel(&self) -> Subpixel {
        let r = &self.render;
        if !r.antialias || !self.lcd_ok {
            return Subpixel::None;
        }
        match r.subpixel {
            Subpixel::Auto => self.screen_sub,
            s => s,
        }
    }

    /// The options text is drawn with now (the config's, or the classic ones).
    pub fn render_opts(&self) -> RenderOpts {
        self.render
    }

    /// The blend parameters in force (`None`: a straight blend), for a GPU painter's shader
    /// ([`crate::gamma::shader_params`]); the CPU blit uses the same through its tables.
    pub fn blend_params(&self) -> Option<crate::gamma::Params> {
        self.render.blend
    }

    /// (hits, builds) of the blend tables since the start.
    pub fn lut_stats(&self) -> (u64, u64) {
        (self.luts.hits, self.luts.builds)
    }

    /// The part of the program text is drawn for (a toolbar, a menu; `None` = no part). Resets the scope.
    pub fn set_part(&mut self, part: Option<&str>) {
        if self.part.as_deref() != part {
            self.part = part.map(Arc::from);
            self.cur = [None, None];
        }
        if self.scope != FontScope::default() {
            self.scope = FontScope::default();
            self.cur = [None, None];
        }
    }
    pub fn part(&self) -> Option<&str> {
        self.part.as_deref()
    }
    pub fn set_scope(&mut self, scope: &FontScope) {
        if &self.scope != scope {
            self.scope = scope.clone();
            self.cur = [None, None];
        }
    }
    pub fn scope(&self) -> &FontScope {
        &self.scope
    }

    /// The installed fonts (read the first time).
    pub fn catalog(&mut self) -> Arc<Catalog> {
        match &self.catalog {
            Some(c) => c.clone(),
            None => {
                let c = Arc::new((self.load_catalog)());
                self.catalog = Some(c.clone());
                c
            }
        }
    }

    pub(crate) fn legacy(&self) -> bool {
        self.catalog.is_none() && self.cfg_default
    }

    /// The style text gets in the current scope.
    pub fn style(&self, bold: bool) -> Style {
        self.cfg.style(self.part.as_deref(), &self.scope, bold)
    }

    /// `px` after the scope's size factor (role/part/widget size, scale, forced DPI).
    pub fn effective_px(&mut self, px: f32, bold: bool) -> f32 {
        let s = self.cur_style(bold);
        px * self.factor(s)
    }

    pub(crate) fn factor(&self, s: u16) -> f32 {
        self.styles.get(s as usize).map_or(1.0, |e| e.factor)
    }

    /// The first face of style `s` (`None`: no usable font).
    pub(crate) fn primary(&self, s: u16) -> Option<u16> {
        self.styles.get(s as usize).and_then(|e| e.chain.first().copied())
    }

    // ------------------------------------------------------------------ faces

    fn blob(&mut self, path: &Path) -> Option<Arc<Blob>> {
        if let Some(b) = self.blobs.get(path) {
            return b.clone();
        }
        let b = Blob::open(path).ok().map(Arc::new);
        self.blobs.insert(path.to_path_buf(), b.clone());
        b
    }

    fn face(&mut self, key: FaceKey, family: &str) -> Option<u16> {
        if let Some(f) = self.face_index.get(&key) {
            return *f;
        }
        let id = self.blob(&key.path).and_then(|b| Face::load(b, key.index, key.instance, key.weight, family).ok()).and_then(|mut f| {
            if self.faces.len() >= u16::MAX as usize - 1 {
                return None;
            }
            f.synth_bold = key.synth_bold;
            f.synth_italic = key.synth_italic;
            self.faces.push(f);
            Some((self.faces.len() - 1) as u16)
        });
        self.face_index.insert(key, id);
        id
    }

    fn face_of_path(&mut self, path: &Path) -> Option<u16> {
        self.face(
            FaceKey { family: String::new(), path: path.to_path_buf(), index: 0, instance: 0, weight: None, synth_bold: false, synth_italic: false },
            "",
        )
    }

    /// The face of `family` for `weight`/`slant` from the catalog, with synthetic bold/italic when the family lacks
    /// them.
    fn family_face(&mut self, family: &str, weight: u16, slant: Slant) -> Option<u16> {
        let cat = self.catalog();
        let fi = cat.best(family, weight, slant)?.clone();
        let synth_italic = slant != Slant::Normal && fi.slant == Slant::Normal;
        let synth_bold = !fi.variable && weight >= 600 && (fi.weight.1 as i32) < weight as i32 - 150;
        let key = FaceKey {
            family: fi.family.clone(),
            path: fi.path.clone(),
            index: fi.index,
            instance: fi.instance,
            weight: fi.variable.then_some(weight),
            synth_bold,
            synth_italic,
        };
        self.face(key, &fi.family)
    }

    /// Family names to try for `family`: itself (or what fontconfig picks for a generic name), then the reserve
    /// list, then the system's sans.
    fn family_names(&mut self, family: &str) -> Vec<String> {
        let cat = self.catalog();
        let generic = |g: &str| -> Vec<String> {
            let mut v: Vec<String> = cat.generics.get(g).cloned().unwrap_or_default();
            v.extend(generic_builtin(g).iter().map(|s| s.to_string()));
            v
        };
        let mut v: Vec<String> = match is_generic(family) {
            Some(g) => generic(g),
            None => vec![family.trim().to_string()],
        };
        v.extend(self.cfg.family_fallback.iter().cloned());
        v.extend(generic("sans-serif"));
        let mut seen = HashSet::new();
        v.retain(|n| !n.is_empty() && seen.insert(n.to_lowercase()));
        v
    }

    pub(crate) fn cur_style(&mut self, bold: bool) -> u16 {
        if let Some(s) = self.cur[bold as usize] {
            return s;
        }
        let key = StyleKey { part: self.part.clone(), scope: self.scope.clone(), bold };
        let id = match self.style_index.get(&key) {
            Some(i) => *i,
            None => {
                let e = self.build_style(bold);
                if e.chain.is_empty() {
                    self.no_font = true;
                }
                self.styles.push(e);
                let id = (self.styles.len() - 1).min(u16::MAX as usize) as u16;
                self.style_index.insert(key, id);
                id
            }
        };
        self.cur[bold as usize] = Some(id);
        id
    }

    fn build_style(&mut self, bold: bool) -> StyleEntry {
        if self.legacy() {
            let mut chain = Vec::new();
            for (reg, b) in self.builtin_sans.clone() {
                if let Some(r) = self.face_of_path(&reg) {
                    let pick = if bold { self.face_of_path(&b).unwrap_or(r) } else { r };
                    chain.push(pick);
                    if pick != r {
                        chain.push(r);
                    }
                    break;
                }
            }
            for p in self.builtin_extra.clone() {
                if let Some(f) = self.face_of_path(&p) {
                    if !chain.contains(&f) {
                        chain.push(f);
                    }
                }
            }
            if !chain.is_empty() {
                return StyleEntry {
                    chain,
                    weight: if bold { 700 } else { 400 },
                    slant: Slant::Normal,
                    factor: 1.0,
                    ligatures: self.cfg.ligatures.for_role(Role::General),
                };
            }
            // No built-in chain, or none of its files: whatever is installed.
            self.catalog = Some(Arc::new((self.load_catalog)()));
        }
        let st = self.style(bold);
        let mut chain = Vec::new();
        for name in self.family_names(&st.family) {
            if let Some(f) = self.family_face(&name, st.weight, st.slant) {
                if !chain.contains(&f) {
                    chain.push(f);
                }
            }
        }
        if chain.is_empty() {
            // No family resolves (empty catalog): any readable face.
            let cat = self.catalog();
            for fi in cat.faces.iter().take(64) {
                let key = FaceKey {
                    family: fi.family.clone(),
                    path: fi.path.clone(),
                    index: fi.index,
                    instance: fi.instance,
                    weight: None,
                    synth_bold: false,
                    synth_italic: false,
                };
                if let Some(f) = self.face(key, &fi.family) {
                    chain.push(f);
                    break;
                }
            }
            if chain.is_empty() {
                for (reg, _) in self.builtin_sans.clone() {
                    if let Some(f) = self.face_of_path(&reg) {
                        chain.push(f);
                        break;
                    }
                }
            }
        }
        StyleEntry { chain, weight: st.weight, slant: st.slant, factor: st.factor, ligatures: self.cfg.ligatures.for_role(st.role) }
    }

    pub(crate) fn script_chain(&mut self, script: Script, weight: u16, slant: Slant) -> Vec<u16> {
        if let Some(v) = self.script_faces.get(&(script, weight, slant)) {
            return v.clone();
        }
        let mut v = Vec::new();
        if !self.legacy() {
            let mut names = self.cfg.script_fallback.get(&script).cloned().unwrap_or_default();
            if script == Script::Cjk {
                // The locale's fonts first (Noto Sans CJK SC before JP for zh-CN); the shaper's `locl` forms do the
                // rest in pan-CJK fonts.
                if let Some(loc) = self.cjk {
                    let marks = loc.family_marks();
                    names.sort_by_key(|n| {
                        let n = format!(" {} ", n.to_lowercase());
                        !marks.iter().any(|m| n.contains(m))
                    });
                }
            }
            for n in names {
                if let Some(f) = self.family_face(&n, weight, slant) {
                    if !v.contains(&f) {
                        v.push(f);
                    }
                }
            }
        }
        self.script_faces.insert((script, weight, slant), v.clone());
        v
    }

    /// Last resort: any installed face that has `c` (faces named for the script first). Read-only; a hit is kept
    /// for the next character of the same script.
    fn scan(&mut self, c: char, script: Script) -> Option<(u16, u32)> {
        if self.legacy() || self.scan_none.contains(&script) {
            return None;
        }
        if let Some(&f) = self.scan_hit.get(&script) {
            if let Some(g) = self.faces.get(f as usize).and_then(|x| x.glyph_id(c)) {
                return Some((f, g.to_u32()));
            }
        }
        let cat = self.catalog();
        let hints = script_hint(script);
        let mut order: Vec<&FaceInfo> = cat.faces.iter().filter(|f| f.slant == Slant::Normal && f.width == 100 && f.instance == 0).collect();
        order.sort_by_key(|f| {
            let n = f.family.to_lowercase();
            let hinted = hints.iter().any(|h| n.contains(h));
            (!hinted, !(f.covers_weight(400)), n.len())
        });
        let mut seen = HashSet::new();
        for fi in order.into_iter().take(600) {
            if !seen.insert((fi.path.clone(), fi.index)) {
                continue;
            }
            self.scanned_faces += 1;
            let has = match self.face_index.get(&FaceKey {
                family: fi.family.clone(),
                path: fi.path.clone(),
                index: fi.index,
                instance: 0,
                weight: None,
                synth_bold: false,
                synth_italic: false,
            }) {
                Some(Some(id)) => self.faces.get(*id as usize).is_some_and(|f| f.glyph_id(c).is_some()),
                Some(None) => false,
                // Not loaded: look at the charmap without keeping the file.
                None => match Blob::open(&fi.path) {
                    Ok(b) => skrifa::FontRef::from_index(b.bytes(), fi.index)
                        .ok()
                        .is_some_and(|f| skrifa::MetadataProvider::charmap(&f).map(c).is_some_and(|g| g.to_u32() != 0)),
                    Err(_) => false,
                },
            };
            if has {
                let key = FaceKey {
                    family: fi.family.clone(),
                    path: fi.path.clone(),
                    index: fi.index,
                    instance: 0,
                    weight: None,
                    synth_bold: false,
                    synth_italic: false,
                };
                if let Some(id) = self.face(key, &fi.family) {
                    if let Some(g) = self.faces.get(id as usize).and_then(|x| x.glyph_id(c)) {
                        self.scan_hit.insert(script, id);
                        return Some((id, g.to_u32()));
                    }
                }
            }
        }
        // Whole scripts that are missing stay missing; symbols and odd characters are checked one by one.
        if matches!(script, Script::Cjk | Script::Hangul | Script::Arabic | Script::Hebrew | Script::Devanagari | Script::Thai | Script::Emoji) {
            self.scan_none.insert(script);
        }
        None
    }

    /// (face, glyph id) for `c` in style `s`; `None` for characters that take no room.
    pub(crate) fn lookup(&mut self, c: char, s: u16) -> Option<(u16, u32)> {
        self.lookup_in(c, s, true).flatten()
    }

    /// [`Self::lookup`]; with `scan` false, a character none of the style's faces has is left undecided (`None`,
    /// nothing cached): the last-resort scan remembers the face it found per script, so only real text runs it.
    pub(crate) fn lookup_in(&mut self, c: char, s: u16, scan: bool) -> Option<Option<(u16, u32)>> {
        if let Some(r) = self.char_face.get(&(c, s)) {
            return Some(*r);
        }
        let Some(e) = self.styles.get(s as usize) else { return Some(None) };
        let r = if config::zero_width(c) {
            None
        } else {
            let script = Script::of(c);
            let (weight, slant) = (e.weight, e.slant);
            let chain = e.chain.clone();
            let Some(&primary) = chain.first() else { return Some(None) };
            let scripted = self.script_chain(script, weight, slant);
            let order = fallback_order(script, &chain, &scripted);
            let mut hit = None;
            for f in order {
                if let Some(g) = self.faces.get(f as usize).and_then(|x| x.glyph_id(c)) {
                    hit = Some((f, g.to_u32()));
                    break;
                }
            }
            if hit.is_none() && !scan {
                return None;
            }
            // Missing everywhere: the primary face's .notdef box.
            Some(hit.or_else(|| self.scan(c, script)).unwrap_or((primary, 0)))
        };
        self.char_face.insert((c, s), r);
        Some(r)
    }

    /// The family a character is drawn with in the current scope (`None`: it takes no room).
    pub fn family_for(&mut self, c: char, bold: bool) -> Option<String> {
        let s = self.cur_style(bold);
        let (f, g) = self.lookup(c, s)?;
        let fam = &self.faces.get(f as usize)?.family;
        Some(if g == 0 { format!("{fam} (missing)") } else { fam.clone() })
    }

    /// Whether `c` comes out in colour (bitmap or COLR) in the current scope.
    pub fn is_color(&mut self, c: char) -> bool {
        let s = self.cur_style(false);
        self.lookup(c, s).is_some_and(|(f, _)| self.faces.get(f as usize).is_some_and(|x| x.is_color()))
    }

    /// Where fonts are in use: every role, and every part and widget with an override.
    pub fn in_use(&mut self) -> Vec<InUse> {
        let (part0, scope0) = (self.part.clone(), self.scope.clone());
        let mut places: Vec<(String, Option<String>, FontScope)> =
            Role::ALL.iter().map(|r| (format!("role.{}", r.key()), None, FontScope::role(*r))).collect();
        places.extend(self.cfg.parts.keys().map(|p| (format!("part.{p}"), Some(p.clone()), FontScope::default())));
        places.extend(self.cfg.widgets.keys().map(|w| (format!("widget.{w}"), None, FontScope::widget(w))));
        let mut out = Vec::new();
        for (place, part, scope) in places {
            self.part = part.as_deref().map(Arc::from);
            self.scope = scope;
            self.cur = [None, None];
            let st = self.style(false);
            let s = self.cur_style(false);
            let used = self.primary(s).and_then(|f| self.faces.get(f as usize)).map(|f| f.family.clone()).unwrap_or_default();
            out.push(InUse {
                place,
                wanted: if st.family.is_empty() { "sans-serif".into() } else { st.family },
                used,
                weight: st.weight,
                slant: st.slant,
                factor: st.factor,
            });
        }
        self.part = part0;
        self.scope = scope0;
        self.cur = [None, None];
        out
    }

    // ------------------------------------------------------------------ glyphs

    pub fn glyph(&mut self, c: char, px: f32, bold: bool) -> Glyph {
        let s = self.cur_style(bold);
        let px = px * self.factor(s);
        self.glyph_at(c, px, s, 0)
    }

    pub(crate) fn positioned(&self) -> bool {
        let r = &self.render;
        // Also without a config (the built-in chain).
        r.antialias && matches!(r.hinting, Hinting::None | Hinting::Slight | Hinting::Native) && !(self.classic && self.legacy())
    }

    fn glyph_at(&mut self, c: char, px: f32, s: u16, sub: u8) -> Glyph {
        let Some((face, gid)) = self.lookup(c, s) else { return EMPTY };
        self.glyph_gid(face, gid, px, sub)
    }

    /// The bitmap of glyph `gid` of `face` at effective size `px` and quarter-pixel position `sub`.
    pub(crate) fn glyph_gid(&mut self, face: u16, gid: u32, px: f32, sub: u8) -> Glyph {
        let subpixel = self.effective_subpixel();
        self.glyph_gid_as(face, gid, px, sub, subpixel)
    }

    /// [`Self::glyph_gid`] in subpixel order `subpixel` (the prefetch makes both orders a screen may draw).
    pub(crate) fn glyph_gid_as(&mut self, face: u16, gid: u32, px: f32, sub: u8, subpixel: Subpixel) -> Glyph {
        if gid == SKIP {
            return EMPTY;
        }
        let opts = RenderOpts { subpixel, ..self.render };
        match self.faces.get_mut(face as usize) {
            Some(f) => self.cache.glyph(f, face, gid, px, sub, &opts),
            None => EMPTY,
        }
    }

    /// Glyphs rasterised since the start (not cache hits).
    pub fn rasterised(&self) -> u64 {
        self.cache.rasterised
    }

    /// Width of `s` at `px` device pixels (shaped; the same glyphs [`Self::blit`] draws).
    pub fn measure(&mut self, s: &str, px: f32, bold: bool) -> f32 {
        let st = self.cur_style(bold);
        let px = px * self.factor(st);
        let slot = self.shaped(s, px, st);
        self.shaped_lines.lines.get(slot as usize).map_or(0.0, |l| l.width)
    }

    /// (ascent, descent) in device px, descent positive.
    pub fn line(&mut self, px: f32) -> (f32, f32) {
        let st = self.cur_style(false);
        let Some(face) = self.primary(st) else { return (0.0, 0.0) };
        let px = px * self.factor(st);
        let key = (face, (px * 4.0).round().clamp(0.0, 65535.0) as u16);
        if let Some(l) = self.lines.get(&key) {
            return *l;
        }
        let l = self.faces.get(face as usize).map_or((0.0, 0.0), |f| f.line_em(px * LAYOUT_EM));
        self.lines.insert(key, l);
        l
    }

    /// The shaped glyphs of `s` (visual order; for tests and tools).
    pub fn shape_glyphs(&mut self, s: &str, px: f32, bold: bool) -> Vec<ShapedGlyph> {
        let st = self.cur_style(bold);
        let px = px * self.factor(st);
        let slot = self.shaped(s, px, st);
        self.shaped_lines.lines.get(slot as usize).map(|l| l.glyphs.clone()).unwrap_or_default()
    }

    /// The family of each glyph of `s` (tests, tools).
    pub fn glyph_families(&mut self, s: &str, px: f32, bold: bool) -> Vec<String> {
        self.shape_glyphs(s, px, bold).iter().map(|g| self.faces.get(g.face as usize).map(|f| f.family.clone()).unwrap_or_default()).collect()
    }

    /// Whether glyph `g` comes from a face with colour glyphs.
    pub fn glyph_is_color(&self, g: &ShapedGlyph) -> bool {
        self.faces.get(g.face as usize).is_some_and(|f| f.is_color())
    }

    /// (hits, misses) of the shaped-line cache since the start.
    pub fn shape_cache_stats(&self) -> (u64, u64) {
        (self.shaped_lines.hits, self.shaped_lines.misses)
    }

    /// Shortens `s` with an ellipsis so it fits `max_w`. Cuts only between grapheme clusters (a flag, a ZWJ family
    /// or a Hindi conjunct stays whole); in right-to-left text the ellipsis ends up on the left, where the text ends.
    pub fn elide(&mut self, s: &str, px: f32, bold: bool, max_w: f32) -> String {
        self.elide_cow(s, px, bold, max_w).into_owned()
    }

    /// Like `elide`, but borrows `s` when it fits (no allocation); only a cut text is built anew.
    pub fn elide_cow<'a>(&mut self, s: &'a str, px: f32, bold: bool, max_w: f32) -> std::borrow::Cow<'a, str> {
        if self.measure(s, px, bold) <= max_w {
            return std::borrow::Cow::Borrowed(s);
        }
        let cut = self.elide_cut(s, px, bold, max_w);
        let mut out = String::with_capacity(cut + 3);
        out.push_str(s.get(..cut).unwrap_or(""));
        out.push_str("...");
        std::borrow::Cow::Owned(out)
    }

    /// The byte offset where `elide` cuts `s` (remembered per text, style, size and width).
    pub fn elide_cut(&mut self, s: &str, px: f32, bold: bool, max_w: f32) -> usize {
        let st = self.cur_style(bold);
        let epx = px * self.factor(st);
        let h = shape::key_hash(s, st, epx.to_bits(), max_w.to_bits());
        if let Some((t, a, b, c, cut)) = self.elides.get(&h) {
            if &**t == s && *a == st && *b == epx.to_bits() && *c == max_w.to_bits() {
                return *cut;
            }
        }
        let dw = self.measure("...", px, bold);
        let slot = self.shaped(s, epx, st);
        let pre = self.logical_prefix(slot, s.len());
        let bounds = cluster_boundaries(s);
        // The longest prefix whose own width and the dots fit, then checked by shaping it (kerning and joining at
        // the cut can differ a little from the sum).
        let mut k = bounds.iter().rposition(|&b| b < s.len() && pre.get(b).is_some_and(|w| w + dw <= max_w)).unwrap_or(0);
        let mut t = String::with_capacity(s.len() + 3);
        while k > 0 {
            t.clear();
            t.push_str(s.get(..bounds[k]).unwrap_or(""));
            t.push_str("...");
            if self.measure(&t, px, bold) <= max_w {
                break;
            }
            k -= 1;
        }
        let cut = bounds.get(k).copied().unwrap_or(0);
        if self.elides.len() > 1024 {
            self.elides.clear();
        }
        self.elides.insert(h, (s.into(), st, epx.to_bits(), max_w.to_bits(), cut));
        cut
    }

    /// Splits `s` into lines no wider than `max_w`: breaks where UAX #14 allows (and between Thai, Lao, Khmer and
    /// Myanmar words), at `\n`, and inside a word only between grapheme clusters when one word alone is too wide.
    /// Byte ranges; trailing spaces stay on their line but do not count.
    pub fn wrap(&mut self, s: &str, px: f32, bold: bool, max_w: f32) -> Vec<std::ops::Range<usize>> {
        let st = self.cur_style(bold);
        let epx = px * self.factor(st);
        let slot = self.shaped(s, epx, st);
        let pre = self.logical_prefix(slot, s.len());
        let width = |a: usize, b: usize| {
            let t = s.get(a..b).unwrap_or("").trim_end_matches([' ', '\n', '\t']);
            pre.get(a + t.len()).copied().unwrap_or(0.0) - pre.get(a).copied().unwrap_or(0.0)
        };
        let ops = break_opportunities(s);
        let mut lines = Vec::new();
        let mut start = 0usize;
        let mut fit: Option<usize> = None;
        let mut i = 0;
        while i < ops.len() {
            let b = ops[i];
            let mandatory = s.get(..b).is_some_and(|p| p.ends_with('\n'));
            if width(start, b) <= max_w {
                fit = Some(b);
                if mandatory {
                    lines.push(start..b);
                    start = b;
                    fit = None;
                }
                i += 1;
                continue;
            }
            match fit {
                Some(f) if f > start => {
                    lines.push(start..f);
                    start = f;
                    fit = None;
                }
                _ => {
                    // One word alone is too wide: cut it between clusters.
                    let bounds = cluster_boundaries(s.get(start..b).unwrap_or(""));
                    let mut cut = start;
                    for &c in bounds.get(1..).unwrap_or(&[]) {
                        if width(start, start + c) > max_w && cut > start {
                            break;
                        }
                        cut = start + c;
                    }
                    lines.push(start..cut);
                    start = cut;
                    fit = None;
                    if cut >= b {
                        i += 1;
                    }
                }
            }
        }
        if start < s.len() || lines.is_empty() {
            lines.push(start..s.len());
        }
        lines
    }

    /// Bytes held by the glyph atlases and colour bitmaps.
    pub fn atlas_bytes(&self) -> usize {
        self.cache.bytes()
    }
    pub fn glyph_count(&self) -> usize {
        self.cache.len()
    }

    /// Blends `s` into premultiplied RGBA `data` (row stride `stride` bytes), clipped to `clip` (target coordinates,
    /// clamped to the buffer). `x`, `baseline` are target coordinates; `rgba` is the straight text colour.
    pub fn blit(
        &mut self,
        data: &mut [u8],
        stride: usize,
        clip: (i32, i32, i32, i32),
        s: &str,
        x: f32,
        baseline: f32,
        px: f32,
        bold: bool,
        rgba: [u8; 4],
    ) -> Result<()> {
        if stride < 4 {
            return Err(Error::BadBuffer { len: data.len(), stride, width: 0, height: 0 });
        }
        if self.cache.is_full() {
            // Start over between draws, never in the middle of one (placed glyphs point into the atlases).
            self.cache.clear();
            self.generation += 1;
        }
        let mut placed = std::mem::take(&mut self.placed);
        placed.clear();
        self.place(s, x, baseline, px, bold, &mut placed);
        // One table per text colour (gamma, contrast and the text's alpha folded in): a load per pixel.
        let any_lcd = placed.iter().any(|g| g.kind == GlyphKind::Lcd);
        let li = self.luts.index(rgba, self.render.blend.as_ref(), any_lcd);
        let r = match self.luts.get(li) {
            Some(luts) => crate::blend::blit(&mut Target { data, stride }, clip, &placed, &self.cache, luts, rgba, !self.classic),
            None => Ok(()),
        };
        self.placed = placed;
        r
    }

    /// The glyphs of `s` placed as [`Self::blit`] draws them (same shaping, pen rounding and subpixel bins; glyphs are
    /// rasterised into the atlases as needed). Empty glyphs are left out.
    pub fn place(&mut self, s: &str, x: f32, baseline: f32, px: f32, bold: bool, out: &mut Vec<PlacedGlyph>) {
        let st = self.cur_style(bold);
        let px = px * self.factor(st);
        let positioned = self.positioned();
        let missed = self.cache.rasterised;
        let slot = self.shaped(s, px, st);
        let n = self.shaped_lines.lines.get(slot as usize).map_or(0, |l| l.glyphs.len());
        for i in 0..n {
            let Some(sg) = self.shaped_lines.lines.get(slot as usize).and_then(|l| l.glyphs.get(i)).copied() else { break };
            if sg.gid == SKIP {
                continue;
            }
            let pen = x + sg.x;
            let (ix, sub) = if positioned {
                let q = (pen * SUBPIXEL_BINS).round();
                let ix = (q / SUBPIXEL_BINS).floor();
                (ix as i32, (q - ix * SUBPIXEL_BINS) as u8)
            } else {
                (pen.round() as i32, 0)
            };
            let g = self.glyph_gid(sg.face, sg.gid, px, sub);
            if g.w == 0 || g.h == 0 {
                continue;
            }
            let gx = ix.saturating_add(g.xoff as i32);
            let gy = ((baseline + sg.y).round() as i32).saturating_add(g.yoff as i32);
            out.push(PlacedGlyph { x: gx, y: gy, w: g.w, h: g.h, ax: g.ax, ay: g.ay, kind: g.kind });
        }
        if self.cache.rasterised != missed {
            // This style and size needed new glyphs; the rest of ASCII and Latin-1 follows in idle time.
            let sub = self.effective_subpixel();
            self.prefetch_saw(st, px, sub);
        }
    }

    /// An atlas for a GPU mirror: its pixels, width, height (rows allocated) and bytes per pixel (A8: 1, LCD: 3).
    /// Raw coverage: gamma and contrast are applied when blending, never stored here, so one atlas serves every text
    /// colour on both painters.
    pub fn atlas_data(&self, lcd: bool) -> (&[u8], usize, usize, usize) {
        self.cache.atlas_data(lcd)
    }

    /// The rows (y0..y1) written into an atlas since the last call (a GPU mirror uploads them). A new font config
    /// starts the atlases over and bumps [`Self::generation`]; a mirror then uploads them anew.
    pub fn take_atlas_dirty(&mut self, lcd: bool) -> Option<(usize, usize)> {
        self.cache.take_atlas_dirty(lcd)
    }

    /// The premultiplied RGBA bitmap of colour glyph `i` (`GlyphKind::Color(i)`, `w` x `h`).
    pub fn color_bitmap(&self, i: u32) -> Option<&[u8]> {
        self.cache.color_bitmap(i)
    }

    /// Fails with [`Error::NoFont`] when the current scope's text has no usable font.
    pub fn check(&mut self) -> Result<()> {
        let s = self.cur_style(false);
        self.primary(s).map(|_| ()).ok_or(Error::NoFont)
    }
}

/// The options a `FontSystem` draws with: the config's, or in classic mode what the same config drew before native
/// hinting and the blend tables (slight hinting, greyscale, no gamma, FreeType's default filter; without a config:
/// grey, unhinted).
fn effective_render(r: &RenderOpts, default_cfg: bool, classic: bool) -> RenderOpts {
    if !classic {
        return *r;
    }
    if default_cfg {
        return RenderOpts::LEGACY;
    }
    RenderOpts {
        antialias: r.antialias,
        hinting: if r.hinting == Hinting::Native { Hinting::Slight } else { r.hinting },
        subpixel: if r.subpixel == Subpixel::Auto { Subpixel::None } else { r.subpixel },
        blend: None,
        lcd_filter: crate::render::LcdFilter::Default,
        stem: crate::render::StemDarkening::Off,
    }
}

impl Default for FontSystem {
    fn default() -> Self {
        Self::new()
    }
}
