//! Program settings kept between runs, in `settings.txt` in the config folder, one
//! `key=value` per line. A missing or damaged file means the defaults.

use std::path::PathBuf;

/// The interface scales offered: 100 % to 200 % in steps of 25 %.
pub const SCALES: [f32; 5] = [1.0, 1.25, 1.5, 1.75, 2.0];

/// What the tools snap to.
#[derive(Clone, Debug, PartialEq)]
pub struct SnapSettings {
    /// The master switch.
    pub on: bool,
    pub to_guides: bool,
    pub to_grid: bool,
    /// Edges and centres of the other layers.
    pub to_layers: bool,
    /// Edges and centre of the page.
    pub to_canvas: bool,
    /// Round positions of nodes and shape corners to whole pixels.
    pub pixels: bool,
    /// Equal gaps to neighbouring layers while the Move tool drags.
    pub to_spacing: bool,
}

impl Default for SnapSettings {
    fn default() -> Self {
        Self {
            on: true,
            to_guides: true,
            to_grid: true,
            to_layers: true,
            to_canvas: true,
            pixels: false,
            to_spacing: true,
        }
    }
}

/// Rulers, guides, grid and snapping.
#[derive(Clone, Debug, PartialEq)]
pub struct ViewAids {
    /// Whether the rulers show, for each persona in the order of `Persona::ALL`.
    pub rulers: [bool; crate::persona::Persona::COUNT],
    pub guides: bool,
    pub guides_locked: bool,
    pub grid: bool,
    /// The baseline grids of text frames.
    pub baseline_grid: bool,
    /// The one-pixel grid on pixel layers.
    pub pixel_grid: PixelGrid,
    /// Distance between the strong grid lines, in canvas pixels.
    pub grid_size: u32,
    /// Each grid square is split into this many (per side); tools snap to the fine lines.
    pub grid_subdiv: u32,
    pub snap: SnapSettings,
}

/// When the grid between single pixels is drawn (only over the selected pixel layer).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PixelGrid {
    /// Once each pixel is at least `PIXEL_GRID_AT` screen pixels wide.
    #[default]
    Auto,
    /// At every zoom where the lines are at least 3 screen pixels apart.
    Always,
    Never,
}

/// Magnification (screen pixels per canvas pixel) from which the automatic pixel grid shows.
pub const PIXEL_GRID_AT: f32 = 8.0;

impl PixelGrid {
    pub fn id(self) -> &'static str {
        match self {
            PixelGrid::Auto => "auto",
            PixelGrid::Always => "on",
            PixelGrid::Never => "off",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim() {
            "auto" => Some(PixelGrid::Auto),
            "on" => Some(PixelGrid::Always),
            "off" => Some(PixelGrid::Never),
            _ => None,
        }
    }

    /// Whether the grid shows at `scale` screen pixels per canvas pixel.
    pub fn shows_at(self, scale: f32) -> bool {
        match self {
            PixelGrid::Auto => scale >= PIXEL_GRID_AT,
            PixelGrid::Always => scale >= 3.0,
            PixelGrid::Never => false,
        }
    }
}

pub const GRID_SIZE_RANGE: std::ops::RangeInclusive<u32> = 2..=2000;
pub const GRID_SUBDIV_RANGE: std::ops::RangeInclusive<u32> = 1..=20;

impl Default for ViewAids {
    fn default() -> Self {
        Self {
            // Vector and layout work is measured; pixel work usually is not.
            rulers: [true, false, true, false],
            guides: true,
            guides_locked: false,
            grid: false,
            baseline_grid: false,
            pixel_grid: PixelGrid::Auto,
            grid_size: 64,
            grid_subdiv: 4,
            snap: SnapSettings::default(),
        }
    }
}

/// Which graphics adapter to prefer when none is named.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PowerPref {
    /// The fastest one (a discrete GPU).
    #[default]
    High,
    /// The one that uses least power (an integrated GPU).
    Low,
}

pub const UNDO_STEPS_RANGE: std::ops::RangeInclusive<u32> = 10..=5000;
pub const RECENT_RANGE: std::ops::RangeInclusive<u32> = 1..=30;
pub const TOOLTIP_DELAY_RANGE: std::ops::RangeInclusive<u32> = 0..=2000;
pub const THUMB_THREADS_RANGE: std::ops::RangeInclusive<u32> = 1..=8;
/// Most extra folders of each kind.
/// Largest texture memory limit that can be set, in MB.
pub const TEXTURE_LIMIT_MAX_MB: u32 = 65_536;
pub const MAX_EXTRA_DIRS: usize = 8;
/// How many files the Autosave switch is remembered for.
pub const MAX_AUTOSAVE_PATHS: usize = 50;

/// The autosave intervals offered, in minutes (0 = off).
pub const AUTOSAVE_MINUTES: [u32; 6] = [0, 1, 2, 5, 10, 30];

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub aids: ViewAids,
    /// Interface scale, one of `SCALES`.
    pub ui_scale: f32,
    /// Use our own file dialog instead of the system's (the standard).
    pub builtin_file_dialog: bool,
    /// The person picked one of the two dialogs (View > File Dialogs or Preferences). Only a
    /// picked choice is written as `file_dialog_choice=`; without one the built-in dialog is used.
    /// Older settings files always wrote `file_dialog=system`, chosen or not, so that line alone
    /// does not count as a choice.
    pub file_dialog_chosen: bool,
    /// Where the Open / Place dialogs start the first time, and where Save / Export do.
    pub open_dir: Option<PathBuf>,
    pub save_dir: Option<PathBuf>,
    /// The folder of the last file chosen in a file dialog, so the next start opens there
    /// again (only absolute paths are kept).
    pub last_dir: Option<PathBuf>,
    /// How many steps Undo can go back (per document).
    pub undo_steps: u32,
    /// How many files "Open Recent" remembers.
    pub recent_count: u32,
    /// How long the pointer rests on something before its tooltip shows.
    pub tooltip_delay_ms: u32,
    /// The filter used when a transform is applied for good (and the start value of Resize).
    pub resampling: nvp_core::Resampler,
    /// A pen's pressure changes the brush size / how much paint a dab lays down.
    pub pen_size: bool,
    pub pen_flow: bool,
    /// A leaning pen turns and flattens the dab.
    pub pen_tilt: bool,
    /// How the pen's pressure becomes brush size, and how it becomes paint (`pencurve`).
    /// Older settings had one power (`pen_curve=`), read as the same curve for both.
    pub pen_size_curve: crate::pencurve::PressureCurve,
    pub pen_flow_curve: crate::pencurve::PressureCurve,
    /// What the tablet pad's buttons, rings, strips and dials do (`padmap`; all off at first).
    pub pad: crate::padmap::PadMap,
    /// Two or more fingers move, pinch and turn the view; two- and three-finger taps undo and
    /// redo (`touchgest`).
    pub touch_gestures: bool,
    /// How strongly the pen's wobble is smoothed while it draws, 0 (off) ..= 1 (`pensmooth`).
    pub pen_smoothing: f32,
    /// The hint that the pen may be mapped across several screens was dismissed.
    pub pen_map_hint_hidden: bool,
    /// The Pencil's curve smoothing, 0..=100 (how far the curve may stray from the hand, in
    /// screen points: see `vectorui::pencil_tolerance`).
    pub pencil_smooth: f32,
    /// The tool column stands on the right and the panels on the left.
    pub tools_right: bool,
    pub panels_left: bool,
    /// The groups of panels get the height their open panel needs (Layers takes the rest).
    /// Off once the person drags a separator between two groups; Window > Reset Panels turns
    /// it on again.
    pub dock_fit: bool,
    /// The tools each persona shows and in which order (`Persona::ALL` order); `None` = the
    /// standard set.
    pub toolbars: [Option<Vec<crate::persona::Tool>>; crate::persona::Persona::COUNT],
    /// The command palette's recent commands (their paths), newest first.
    pub recent_commands: Vec<String>,
    /// The welcome tour has been seen or skipped.
    pub tour_done: bool,
    /// "Do not show this again": the welcome tour is not started at startup (it stays in the
    /// Help menu).
    pub welcome_hidden: bool,
    /// The chosen swatch palette (its file name stem, `swatches.rs`); empty = the first.
    pub swatch_palette: String,
    /// "Remind me to check for updates when this version is over 60 days old" (on by default; the
    /// reminder only ASKS, it never checks by itself). Off = "Never check automatically".
    pub update_reminder: bool,
    /// The day (days since 1970, UTC) the update question was last shown, and the day of the last
    /// check allowed from it (`nvp_update::remind`).
    pub update_asked_day: Option<i64>,
    pub update_checked_day: Option<i64>,
    /// "Link brush size across tools": every brush tool uses the same size (off = each tool
    /// keeps its own size, like the rest of its brush).
    pub link_brush_size: bool,
    /// Copy shape, text and table layers to other programs as SVG (`clipboard_vector=`, on by
    /// default); off = always as a picture. See `sysclip.rs`.
    pub clipboard_vector: bool,
    /// The graphics adapter to use (its name as listed), empty = choose by `power`. Read at
    /// startup.
    pub adapter: String,
    pub power: PowerPref,
    /// Background threads that decode picture previews. Read at startup.
    pub thumb_threads: u32,
    /// Threads for the CPU pixel work (export, flatten, filters on layers): 0 = automatic
    /// (all cores but two, at least one: `nvp_raster::default_threads`).
    pub cpu_threads: u32,
    /// How much GPU memory the textures of layers may hold, in MB (0 = no limit).
    pub texture_limit_mb: u32,
    /// The look of the interface (its brightness: system, dark, light or high contrast).
    pub theme: crate::theme::ThemeChoice,
    /// The colour pack of the interface (`look=`): Frost (the standard), Navy or Rose.
    pub look: crate::theme::Look,
    /// How the window is laid out (`layout=`): docked bars and panels (the standard) or cards
    /// floating over the canvas.
    pub layout: crate::floating::UiLayout,
    /// Width of the floating layout's card of panels (`panels_card_width=`, points); the card
    /// is narrowed in a window too small for it (`floating::plan`).
    pub panels_card_width: f32,
    /// What draws the interface text (`ui_text_render=`).
    pub ui_text: crate::uitext::UiText,
    /// The interface language: "" = the system's, else a code like `nb` (`language=`).
    pub language: String,
    /// Text direction of the interface (`ui_direction=auto|ltr|rtl`).
    pub ui_direction: nvp_i18n::Direction,
    /// The linear space floating-point files (EXR, HDR, float TIFF) are taken to be in when
    /// opened or placed (`float_input=srgb_linear|acescg|rec2020_linear`).
    pub float_input: nvp_core::WorkingSpace,
    /// A recovery copy of unsaved work is written this often (0 = never).
    pub autosave_minutes: u32,
    /// The files whose Autosave switch (menu bar) is on, newest first, at most
    /// `MAX_AUTOSAVE_PATHS` (`autosave_path=` lines).
    pub autosave_paths: Vec<PathBuf>,
    /// More places to look for brushes and fonts. Read at startup.
    pub brush_dirs: Vec<PathBuf>,
    pub font_dirs: Vec<PathBuf>,
    /// Agents (MCP clients) may control the program (off until the person switches it on).
    pub agents_enabled: bool,
    /// Which groups of commands agents may use, as bits (`api::Group::bit`).
    pub agents_groups: u32,
    /// Folders agents may read from and write to; empty = the Pictures folder.
    pub agents_dirs: Vec<PathBuf>,
    /// The AI service in use (`nvp_ai::ProviderInfo::id`) and, per service, its address and model
    /// when they differ from the defaults. Keys are never kept here (see `nvp-ai`).
    pub ai_provider: String,
    pub ai_endpoints: std::collections::BTreeMap<String, String>,
    pub ai_models: std::collections::BTreeMap<String, String>,
    /// The model that looks at pictures, per service (`ai_vision_model_<id>`).
    pub ai_vision_models: std::collections::BTreeMap<String, String>,
    /// Where the plugins are (one folder per plugin); `None` = `~/.config/norsevecpixel/plugins`.
    pub plugin_dir: Option<PathBuf>,
    /// The monitor's ICC profile and whether it is used (the screen is taken as sRGB otherwise).
    pub monitor_profile: Option<PathBuf>,
    pub use_monitor_profile: bool,
    /// The servers each plugin may contact (plugin id -> host names the user allowed).
    pub plugin_hosts: std::collections::BTreeMap<String, Vec<String>>,
    /// The command groups each plugin may use (plugin id -> group keys the user allowed, out of
    /// the plugin's declared `permissions`), `plugin_perms_<id>`.
    pub plugin_perms: std::collections::BTreeMap<String, Vec<String>>,
    /// A workflow file per service (ComfyUI), `ai_workflow_<id>`.
    pub ai_workflows: std::collections::BTreeMap<String, PathBuf>,
    /// Side of the square pictures asked from an AI service.
    pub ai_size: u32,
}

/// The sizes offered for AI pictures.
pub const AI_SIZES: [u32; 3] = [512, 1024, 1536];

/// A setting text: no control characters, at most `max` characters.
fn clean_text(v: &str, max: usize) -> String {
    v.chars().filter(|c| !c.is_control()).take(max).collect()
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            aids: ViewAids::default(),
            ui_scale: 1.0,
            builtin_file_dialog: true,
            file_dialog_chosen: false,
            open_dir: None,
            save_dir: None,
            last_dir: None,
            undo_steps: 500,
            recent_count: 10,
            tooltip_delay_ms: 500,
            resampling: nvp_core::Resampler::Auto,
            pen_size: true,
            pen_flow: true,
            pen_tilt: true,
            pen_size_curve: Default::default(),
            pen_flow_curve: Default::default(),
            pad: Default::default(),
            touch_gestures: true,
            pen_smoothing: crate::pensmooth::DEFAULT_STRENGTH,
            pen_map_hint_hidden: false,
            pencil_smooth: 30.0,
            tools_right: false,
            panels_left: false,
            dock_fit: true,
            toolbars: Default::default(),
            recent_commands: Vec::new(),
            tour_done: false,
            welcome_hidden: false,
            swatch_palette: String::new(),
            update_reminder: true,
            update_asked_day: None,
            update_checked_day: None,
            link_brush_size: false,
            clipboard_vector: true,
            adapter: String::new(),
            power: PowerPref::High,
            thumb_threads: 2,
            cpu_threads: 0,
            autosave_minutes: 5,
            autosave_paths: Vec::new(),
            ai_provider: "openai".into(),
            ai_endpoints: Default::default(),
            ai_models: Default::default(),
            ai_vision_models: Default::default(),
            ai_workflows: Default::default(),
            plugin_dir: None,
            monitor_profile: None,
            use_monitor_profile: false,
            plugin_hosts: Default::default(),
            plugin_perms: Default::default(),
            ai_size: 1024,
            theme: crate::theme::ThemeChoice::Dark,
            look: crate::theme::Look::Frost,
            layout: crate::floating::UiLayout::Docked,
            panels_card_width: crate::floating::DOCK_CARD_WIDTH,
            ui_text: crate::uitext::UiText::default(),
            language: String::new(),
            ui_direction: nvp_i18n::Direction::Auto,
            float_input: nvp_core::WorkingSpace::SrgbLinear,
            texture_limit_mb: 0,
            brush_dirs: Vec::new(),
            font_dirs: Vec::new(),
            agents_enabled: false,
            agents_groups: crate::api::DEFAULT_GROUPS,
            agents_dirs: Vec::new(),
        }
    }
}

/// A folder setting: an absolute path, else nothing.
fn clean_dir(v: &str) -> Option<PathBuf> {
    let p = PathBuf::from(v.trim());
    (p.is_absolute() && !v.contains('\0')).then_some(p)
}

/// The offered scale closest to `value` (1.0 for anything that is not a number).
pub fn snap_scale(value: f32) -> f32 {
    if !value.is_finite() {
        return 1.0;
    }
    SCALES
        .iter()
        .copied()
        .min_by(|a, b| (a - value).abs().total_cmp(&(b - value).abs()))
        .unwrap_or(1.0)
}

impl Settings {
    /// Whether the tool column stands on the right: the person's choice, turned over when the
    /// interface runs right to left.
    pub fn tools_on_right(&self) -> bool {
        self.tools_right ^ nvp_i18n::is_rtl()
    }

    /// Whether the panels stand on the left: the person's choice, turned over when the
    /// interface runs right to left.
    pub fn panels_on_left(&self) -> bool {
        self.panels_left ^ nvp_i18n::is_rtl()
    }

    pub fn default_file() -> Option<PathBuf> {
        let recent = crate::recent::Recent::default_file()?;
        Some(recent.with_file_name("settings.txt"))
    }

    pub fn parse(text: &str) -> Self {
        let mut s = Self::default();
        // The old single pressure power, and whether the curves were written (they win).
        let (mut old_power, mut size_curve, mut flow_curve) = (None, false, false);
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            if s.pad.read(key.trim(), value.trim()) {
                continue;
            }
            match (key.trim(), value.trim()) {
                ("pen_size_curve", v) => {
                    if let Some(c) = crate::pencurve::PressureCurve::parse(v) {
                        s.pen_size_curve = c;
                        size_curve = true;
                    }
                }
                ("pen_flow_curve", v) => {
                    if let Some(c) = crate::pencurve::PressureCurve::parse(v) {
                        s.pen_flow_curve = c;
                        flow_curve = true;
                    }
                }
                ("touch_gestures", v) => s.touch_gestures = v != "0",
                ("ui_scale", v) => {
                    if let Ok(x) = v.parse::<f32>() {
                        s.ui_scale = snap_scale(x);
                    }
                }
                // Written by older versions only when the person picked the built-in dialog.
                ("file_dialog", "builtin") => s.builtin_file_dialog = true,
                ("file_dialog_choice", v @ ("builtin" | "system")) => {
                    s.builtin_file_dialog = v == "builtin";
                    s.file_dialog_chosen = true;
                }
                ("open_dir", v) => s.open_dir = clean_dir(v),
                ("save_dir", v) => s.save_dir = clean_dir(v),
                ("last_dir", v) => s.last_dir = clean_dir(v),
                ("undo_steps", v) => {
                    if let Ok(x) = v.parse::<u32>() {
                        s.undo_steps = x.clamp(*UNDO_STEPS_RANGE.start(), *UNDO_STEPS_RANGE.end());
                    }
                }
                ("recent_count", v) => {
                    if let Ok(x) = v.parse::<u32>() {
                        s.recent_count = x.clamp(*RECENT_RANGE.start(), *RECENT_RANGE.end());
                    }
                }
                ("resampling", v) => {
                    if let Some(r) = nvp_core::Resampler::from_code(v.trim()) {
                        s.resampling = r;
                    }
                }
                ("tooltip_delay", v) => {
                    if let Ok(x) = v.parse::<u32>() {
                        s.tooltip_delay_ms =
                            x.clamp(*TOOLTIP_DELAY_RANGE.start(), *TOOLTIP_DELAY_RANGE.end());
                    }
                }
                (k, v) if k.starts_with("tools_") && k != "tools_right" => {
                    let persona = crate::persona::Persona::ALL
                        .into_iter()
                        .find(|p| format!("tools_{}", p.label().to_lowercase()) == k);
                    if let Some(p) = persona {
                        let list: Vec<crate::persona::Tool> = v
                            .split(',')
                            .filter_map(|n| crate::persona::Tool::from_id(n.trim()))
                            .fold(Vec::new(), |mut acc, t| {
                                if !acc.contains(&t) {
                                    acc.push(t);
                                }
                                acc
                            });
                        if !list.is_empty() {
                            s.toolbars[p.index()] = Some(list);
                        }
                    }
                }
                ("tools_right", v) => s.tools_right = v == "1",
                ("tour_done", v) => s.tour_done = v == "1",
                ("welcome_hidden", v) => s.welcome_hidden = v == "1",
                ("swatch_palette", v) => {
                    if v.len() <= 64
                        && v.bytes()
                            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                    {
                        s.swatch_palette = v.to_string();
                    }
                }
                ("update_reminder", v) => s.update_reminder = v != "0",
                ("update_asked_day", v) => s.update_asked_day = read_day(v),
                ("update_checked_day", v) => s.update_checked_day = read_day(v),
                ("link_brush_size", v) => s.link_brush_size = v == "1",
                ("clipboard_vector", v) => s.clipboard_vector = v != "0",
                ("recent_commands", v) => {
                    s.recent_commands = v
                        .split('|')
                        .map(str::trim)
                        .filter(|p| !p.is_empty())
                        .map(String::from)
                        .take(crate::palette::RECENT)
                        .collect();
                }
                ("panels_left", v) => s.panels_left = v == "1",
                ("dock_fit", v) => s.dock_fit = v != "0",
                ("pen_size", v) => s.pen_size = v == "1",
                ("pen_flow", v) => s.pen_flow = v == "1",
                ("pen_tilt", v) => s.pen_tilt = v == "1",
                ("pen_map_hint_hidden", v) => s.pen_map_hint_hidden = v == "1",
                ("pen_curve", v) => {
                    if let Ok(x) = v.parse::<f32>()
                        && x.is_finite()
                    {
                        old_power = Some(x.clamp(0.3, 3.0));
                    }
                }
                ("pen_smoothing", v) => {
                    if let Ok(x) = v.parse::<f32>()
                        && x.is_finite()
                    {
                        s.pen_smoothing = x.clamp(0.0, 1.0);
                    }
                }
                ("pencil_smooth", v) => {
                    if let Ok(x) = v.parse::<f32>()
                        && x.is_finite()
                    {
                        s.pencil_smooth = x.clamp(0.0, 100.0);
                    }
                }
                ("adapter", v) => {
                    s.adapter = v.chars().filter(|c| !c.is_control()).take(200).collect();
                }
                ("texture_limit", v) => {
                    if let Ok(x) = v.parse::<u32>() {
                        s.texture_limit_mb = x.min(TEXTURE_LIMIT_MAX_MB);
                    }
                }
                ("theme", v) => {
                    s.theme = match v {
                        "dark" => crate::theme::ThemeChoice::Dark,
                        "light" => crate::theme::ThemeChoice::Light,
                        "contrast" => crate::theme::ThemeChoice::HighContrast,
                        "system" => crate::theme::ThemeChoice::System,
                        _ => crate::theme::ThemeChoice::Dark,
                    }
                }
                ("look", v) => {
                    s.look = crate::theme::Look::parse(v).unwrap_or_default();
                }
                ("layout", v) => {
                    s.layout = crate::floating::UiLayout::parse(v).unwrap_or_default();
                }
                ("panels_card_width", v) => {
                    if let Ok(w) = v.parse::<f32>()
                        && w.is_finite()
                    {
                        s.panels_card_width = crate::floating::clamp_card_width(w);
                    }
                }
                ("language", v) => {
                    // A code is letters, digits and dashes (or "auto"); anything else is dropped.
                    let v = v.trim();
                    if v.len() <= 20 && v.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
                        s.language = if v.eq_ignore_ascii_case("auto") {
                            String::new()
                        } else {
                            v.to_string()
                        };
                    }
                }
                ("float_input", v) => {
                    if let Some(w) = nvp_core::WorkingSpace::from_code(v) {
                        s.float_input = w;
                    }
                }
                ("ui_direction", v) => {
                    if let Some(d) = nvp_i18n::Direction::parse(v) {
                        s.ui_direction = d;
                    }
                }
                ("ui_text_render", v) => {
                    if let Some(u) = crate::uitext::UiText::parse(v) {
                        s.ui_text = u;
                    }
                }
                ("power", "low") => s.power = PowerPref::Low,
                ("power", "high") => s.power = PowerPref::High,
                ("thumb_threads", v) => {
                    if let Ok(x) = v.parse::<u32>() {
                        s.thumb_threads =
                            x.clamp(*THUMB_THREADS_RANGE.start(), *THUMB_THREADS_RANGE.end());
                    }
                }
                ("cpu_threads", v) => {
                    if let Ok(x) = v.parse::<u32>() {
                        s.cpu_threads = x.min(64);
                    }
                }
                ("autosave", v) => {
                    if let Ok(x) = v.parse::<u32>() {
                        s.autosave_minutes = AUTOSAVE_MINUTES
                            .iter()
                            .copied()
                            .min_by_key(|m| m.abs_diff(x))
                            .unwrap_or(5);
                    }
                }
                ("autosave_path", v) => {
                    if let Some(p) = clean_dir(v)
                        && s.autosave_paths.len() < MAX_AUTOSAVE_PATHS
                        && !s.autosave_paths.contains(&p)
                    {
                        s.autosave_paths.push(p);
                    }
                }
                ("brush_dir", v) => {
                    if let Some(d) = clean_dir(v)
                        && s.brush_dirs.len() < MAX_EXTRA_DIRS
                    {
                        s.brush_dirs.push(d);
                    }
                }
                ("agents", v) => s.agents_enabled = v.trim() == "1",
                ("agents_groups", v) => {
                    if let Ok(x) = v.trim().parse::<u32>() {
                        s.agents_groups = x & crate::api::ALL_GROUPS;
                    }
                }
                ("agents_dir", v) => {
                    if let Some(d) = clean_dir(v)
                        && s.agents_dirs.len() < MAX_EXTRA_DIRS
                    {
                        s.agents_dirs.push(d);
                    }
                }
                ("font_dir", v) => {
                    if let Some(d) = clean_dir(v)
                        && s.font_dirs.len() < MAX_EXTRA_DIRS
                    {
                        s.font_dirs.push(d);
                    }
                }
                ("pixel_grid", v) => {
                    if let Some(m) = PixelGrid::parse(v) {
                        s.aids.pixel_grid = m;
                    }
                }
                ("monitor_profile", v) => {
                    if v.starts_with('/') {
                        s.monitor_profile = Some(PathBuf::from(clean_text(v, 500)));
                    }
                }
                ("monitor_on", v) => s.use_monitor_profile = v == "1",
                ("plugin_dir", v) => {
                    if !v.is_empty() {
                        s.plugin_dir = Some(PathBuf::from(clean_text(v, 500)));
                    }
                }
                (k, v) if k.starts_with("plugin_hosts_") => {
                    let id = clean_text(&k["plugin_hosts_".len()..], 60);
                    let hosts: Vec<String> = v
                        .split(',')
                        .map(|h| h.trim().to_ascii_lowercase())
                        .filter(|h| nvp_plugin::manifest::valid_host(h))
                        .take(8)
                        .collect();
                    if !id.is_empty() && !hosts.is_empty() {
                        s.plugin_hosts.insert(id, hosts);
                    }
                }
                (k, v) if k.starts_with("plugin_perms_") => {
                    let id = clean_text(&k["plugin_perms_".len()..], 60);
                    let perms: Vec<String> = v
                        .split(',')
                        .map(|h| h.trim().to_ascii_lowercase())
                        .filter(|h| nvp_plugin::manifest::PERMISSIONS.contains(&h.as_str()))
                        .take(8)
                        .collect();
                    if !id.is_empty() && !perms.is_empty() {
                        s.plugin_perms.insert(id, perms);
                    }
                }
                ("ai_provider", v) => s.ai_provider = clean_text(v, 40),
                ("ai_size", v) => {
                    if let Ok(x) = v.parse::<u32>()
                        && AI_SIZES.contains(&x)
                    {
                        s.ai_size = x;
                    }
                }
                (k, v) if k.starts_with("ai_endpoint_") => {
                    let id = clean_text(&k["ai_endpoint_".len()..], 40);
                    s.ai_endpoints.insert(id, clean_text(v, 300));
                }
                (k, v) if k.starts_with("ai_workflow_") => {
                    let id = clean_text(&k["ai_workflow_".len()..], 40);
                    if !v.is_empty() {
                        s.ai_workflows.insert(id, PathBuf::from(clean_text(v, 500)));
                    }
                }
                (k, v) if k.starts_with("ai_vision_model_") => {
                    let id = clean_text(&k["ai_vision_model_".len()..], 40);
                    s.ai_vision_models.insert(id, clean_text(v, 100));
                }
                (k, v) if k.starts_with("ai_model_") => {
                    let id = clean_text(&k["ai_model_".len()..], 40);
                    s.ai_models.insert(id, clean_text(v, 100));
                }
                ("grid_size", v) => {
                    if let Ok(x) = v.parse::<u32>() {
                        s.aids.grid_size =
                            x.clamp(*GRID_SIZE_RANGE.start(), *GRID_SIZE_RANGE.end());
                    }
                }
                ("grid_subdiv", v) => {
                    if let Ok(x) = v.parse::<u32>() {
                        s.aids.grid_subdiv =
                            x.clamp(*GRID_SUBDIV_RANGE.start(), *GRID_SUBDIV_RANGE.end());
                    }
                }
                (key, v) => {
                    let flag = match v {
                        "1" | "true" => true,
                        "0" | "false" => false,
                        _ => continue,
                    };
                    let a = &mut s.aids;
                    match key {
                        // The old single switch: every persona the same.
                        "rulers" => a.rulers = [flag; crate::persona::Persona::COUNT],
                        "rulers_vector" => a.rulers[0] = flag,
                        "rulers_pixel" => a.rulers[1] = flag,
                        "rulers_layout" => a.rulers[2] = flag,
                        "rulers_effects" => a.rulers[3] = flag,
                        "guides" => a.guides = flag,
                        "guides_locked" => a.guides_locked = flag,
                        "grid" => a.grid = flag,
                        "baseline_grid" => a.baseline_grid = flag,
                        "snap" => a.snap.on = flag,
                        "snap_guides" => a.snap.to_guides = flag,
                        "snap_grid" => a.snap.to_grid = flag,
                        "snap_layers" => a.snap.to_layers = flag,
                        "snap_canvas" => a.snap.to_canvas = flag,
                        "snap_pixels" => a.snap.pixels = flag,
                        "snap_spacing" => a.snap.to_spacing = flag,
                        _ => {}
                    }
                }
            }
        }
        // Settings from before the curves: the one power shapes both, as it did.
        if let Some(power) = old_power {
            let curve = crate::pencurve::PressureCurve::from_power(power);
            if !size_curve {
                s.pen_size_curve = curve.clone();
            }
            if !flow_curve {
                s.pen_flow_curve = curve;
            }
        }
        s
    }

    pub fn load(file: Option<&std::path::Path>) -> Self {
        file.and_then(|f| std::fs::read_to_string(f).ok())
            .map(|t| Self::parse(&t))
            .unwrap_or_default()
    }

    pub fn to_text(&self) -> String {
        let a = &self.aids;
        let b = |v: bool| u8::from(v);
        let dir = |key: &str, d: &Option<PathBuf>| {
            d.as_ref()
                .map(|d| format!("{key}={}\n", d.display()))
                .unwrap_or_default()
        };
        let mut more = String::new();
        more.push_str(&format!(
            "ai_provider={}\nai_size={}\n",
            self.ai_provider, self.ai_size
        ));
        for (id, v) in &self.ai_endpoints {
            more.push_str(&format!("ai_endpoint_{id}={v}\n"));
        }
        for (id, v) in &self.ai_models {
            more.push_str(&format!("ai_model_{id}={v}\n"));
        }
        for (id, v) in &self.ai_vision_models {
            more.push_str(&format!("ai_vision_model_{id}={v}\n"));
        }
        for (id, v) in &self.ai_workflows {
            more.push_str(&format!("ai_workflow_{id}={}\n", v.display()));
        }
        more.push_str(&dir("plugin_dir", &self.plugin_dir));
        more.push_str(&dir("monitor_profile", &self.monitor_profile));
        more.push_str(&format!(
            "monitor_on={}\n",
            u8::from(self.use_monitor_profile)
        ));
        for (id, hosts) in &self.plugin_hosts {
            if !hosts.is_empty() {
                more.push_str(&format!("plugin_hosts_{id}={}\n", hosts.join(",")));
            }
        }
        for (id, perms) in &self.plugin_perms {
            if !perms.is_empty() {
                more.push_str(&format!("plugin_perms_{id}={}\n", perms.join(",")));
            }
        }
        more.push_str(&dir("open_dir", &self.open_dir));
        more.push_str(&dir("save_dir", &self.save_dir));
        more.push_str(&dir("last_dir", &self.last_dir));
        more.push_str(&format!("tour_done={}\n", u8::from(self.tour_done)));
        more.push_str(&format!(
            "welcome_hidden={}\n",
            u8::from(self.welcome_hidden)
        ));
        if !self.swatch_palette.is_empty() {
            more.push_str(&format!("swatch_palette={}\n", self.swatch_palette));
        }
        more.push_str(&format!(
            "update_reminder={}\n",
            u8::from(self.update_reminder)
        ));
        for (key, day) in [
            ("update_asked_day", self.update_asked_day),
            ("update_checked_day", self.update_checked_day),
        ] {
            if let Some(d) = day {
                more.push_str(&format!("{key}={d}\n"));
            }
        }
        more.push_str(&format!(
            "link_brush_size={}\n",
            u8::from(self.link_brush_size)
        ));
        more.push_str(&format!(
            "clipboard_vector={}\n",
            u8::from(self.clipboard_vector)
        ));
        if !self.recent_commands.is_empty() {
            more.push_str(&format!(
                "recent_commands={}\n",
                self.recent_commands.join("|")
            ));
        }
        more.push_str(&format!(
            "tools_right={}\npanels_left={}\n",
            u8::from(self.tools_right),
            u8::from(self.panels_left)
        ));
        if !self.dock_fit {
            more.push_str("dock_fit=0\n");
        }
        for p in crate::persona::Persona::ALL {
            if let Some(list) = &self.toolbars[p.index()] {
                let names: Vec<String> = list.iter().map(|t| t.id()).collect();
                more.push_str(&format!(
                    "tools_{}={}\n",
                    p.label().to_lowercase(),
                    names.join(",")
                ));
            }
        }
        more.push_str(&format!(
            "texture_limit={}\nundo_steps={}\nrecent_count={}\ntooltip_delay={}\npen_size={}\npen_flow={}\npen_tilt={}\npen_size_curve={}\npen_flow_curve={}\npen_smoothing={}\npencil_smooth={}\nadapter={}\npower={}\nthumb_threads={}\nautosave={}\ncpu_threads={}\nresampling={}\n",
            self.texture_limit_mb,
            self.undo_steps,
            self.recent_count,
            self.tooltip_delay_ms,
            u8::from(self.pen_size),
            u8::from(self.pen_flow),
            u8::from(self.pen_tilt),
            self.pen_size_curve.to_text(),
            self.pen_flow_curve.to_text(),
            self.pen_smoothing,
            self.pencil_smooth,
            self.adapter,
            if self.power == PowerPref::Low { "low" } else { "high" },
            self.thumb_threads,
            self.autosave_minutes,
            self.cpu_threads,
            self.resampling.code(),
        ));
        if self.pen_map_hint_hidden {
            more.push_str("pen_map_hint_hidden=1\n");
        }
        more.push_str(&self.pad.to_text());
        if !self.touch_gestures {
            more.push_str("touch_gestures=0\n");
        }
        more.push_str(match self.theme {
            crate::theme::ThemeChoice::System => "theme=system\n",
            crate::theme::ThemeChoice::Dark => "theme=dark\n",
            crate::theme::ThemeChoice::Light => "theme=light\n",
            crate::theme::ThemeChoice::HighContrast => "theme=contrast\n",
        });
        more.push_str(&format!("look={}\n", self.look.key()));
        more.push_str(&format!("layout={}\n", self.layout.key()));
        more.push_str(&format!("panels_card_width={}\n", self.panels_card_width));
        more.push_str(&format!("ui_text_render={}\n", self.ui_text.key()));
        if !self.language.is_empty() {
            more.push_str(&format!("language={}\n", self.language));
        }
        more.push_str(&format!("ui_direction={}\n", self.ui_direction.key()));
        more.push_str(&format!("float_input={}\n", self.float_input.code()));
        for p in &self.autosave_paths {
            more.push_str(&format!("autosave_path={}\n", p.display()));
        }
        for d in &self.brush_dirs {
            more.push_str(&format!("brush_dir={}\n", d.display()));
        }
        for d in &self.font_dirs {
            more.push_str(&format!("font_dir={}\n", d.display()));
        }
        more.push_str(&format!(
            "baseline_grid={}\n",
            u8::from(self.aids.baseline_grid)
        ));
        if self.file_dialog_chosen {
            more.push_str(&format!(
                "file_dialog_choice={}\n",
                if self.builtin_file_dialog {
                    "builtin"
                } else {
                    "system"
                }
            ));
        }
        more.push_str(&format!(
            "agents={}\nagents_groups={}\n",
            u8::from(self.agents_enabled),
            self.agents_groups
        ));
        for d in &self.agents_dirs {
            more.push_str(&format!("agents_dir={}\n", d.display()));
        }
        format!(
            "ui_scale={}\nfile_dialog={}\nrulers_vector={}\nrulers_pixel={}\nrulers_layout={}\nrulers_effects={}\nguides={}\nguides_locked={}\ngrid={}\npixel_grid={}\n\
             grid_size={}\ngrid_subdiv={}\nsnap={}\nsnap_guides={}\nsnap_grid={}\n\
             snap_layers={}\nsnap_canvas={}\nsnap_pixels={}\nsnap_spacing={}\n{more}",
            self.ui_scale,
            if self.builtin_file_dialog {
                "builtin"
            } else {
                "system"
            },
            b(a.rulers[0]),
            b(a.rulers[1]),
            b(a.rulers[2]),
            b(a.rulers[3]),
            b(a.guides),
            b(a.guides_locked),
            b(a.grid),
            a.pixel_grid.id(),
            a.grid_size,
            a.grid_subdiv,
            b(a.snap.on),
            b(a.snap.to_guides),
            b(a.snap.to_grid),
            b(a.snap.to_layers),
            b(a.snap.to_canvas),
            b(a.snap.pixels),
            b(a.snap.to_spacing),
        )
    }

    pub fn save(&self, file: Option<&std::path::Path>) {
        let Some(file) = file else { return };
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = file.with_extension("txt.tmp");
        if std::fs::write(&tmp, self.to_text()).is_ok() {
            let _ = std::fs::rename(&tmp, file);
        }
    }
}

/// A day number from settings.txt (days since 1970); anything unreadable or absurd (beyond the
/// years 0..9999) is dropped, which only means the update question may come once more.
fn read_day(v: &str) -> Option<i64> {
    v.trim()
        .parse::<i64>()
        .ok()
        .filter(|d| (-719_528..=2_932_896).contains(d))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_update_reminder_survives_a_restart_and_bad_days_are_dropped() {
        let d = Settings::default();
        assert!(d.update_reminder, "on by default (it only asks)");
        assert_eq!((d.update_asked_day, d.update_checked_day), (None, None));
        let s = Settings {
            update_reminder: false,
            update_asked_day: Some(20_800),
            update_checked_day: Some(20_790),
            ..Settings::default()
        };
        let text = s.to_text();
        assert!(text.contains("update_reminder=0\n"), "{text}");
        assert!(text.contains("update_asked_day=20800\n"), "{text}");
        assert_eq!(Settings::parse(&text), s);
        let back = Settings::parse(&Settings::default().to_text());
        assert!(back.update_reminder && back.update_asked_day.is_none());
        let bad = Settings::parse(
            "update_reminder=1\nupdate_asked_day=soon\nupdate_checked_day=99999999999999",
        );
        assert!(bad.update_reminder);
        assert_eq!((bad.update_asked_day, bad.update_checked_day), (None, None));
        assert!(!Settings::parse("update_reminder=0").update_reminder);
    }

    #[test]
    fn the_built_in_file_dialog_is_the_standard_and_a_picked_dialog_is_kept() {
        // New settings and settings without a choice use the built-in dialog.
        assert!(Settings::default().builtin_file_dialog);
        assert!(!Settings::default().file_dialog_chosen);
        assert!(Settings::parse("").builtin_file_dialog);
        // Older files always wrote `file_dialog=system`, chosen or not: not a choice.
        let old = Settings::parse("ui_scale=1\nfile_dialog=system\n");
        assert!(old.builtin_file_dialog && !old.file_dialog_chosen);
        assert!(Settings::parse("file_dialog=builtin").builtin_file_dialog);
        // A picked system dialog survives a restart, also next to the older line.
        let picked = Settings {
            builtin_file_dialog: false,
            file_dialog_chosen: true,
            ..Settings::default()
        };
        let text = picked.to_text();
        assert!(
            text.contains("file_dialog=system\n") && text.contains("file_dialog_choice=system\n")
        );
        assert_eq!(Settings::parse(&text), picked);
        let picked_builtin = Settings {
            file_dialog_chosen: true,
            ..Settings::default()
        };
        assert_eq!(Settings::parse(&picked_builtin.to_text()), picked_builtin);
        // Without a choice nothing but the older line is written.
        assert!(!Settings::default().to_text().contains("file_dialog_choice"));
        let junk = Settings::parse("file_dialog_choice=maybe");
        assert!(junk.builtin_file_dialog && !junk.file_dialog_chosen);
    }

    #[test]
    fn scales_snap_to_the_offered_steps() {
        assert_eq!(snap_scale(1.0), 1.0);
        assert_eq!(snap_scale(1.3), 1.25);
        assert_eq!(snap_scale(1.9), 2.0);
        assert_eq!(snap_scale(0.2), 1.0);
        assert_eq!(snap_scale(50.0), 2.0);
        assert_eq!(snap_scale(f32::NAN), 1.0);
        assert_eq!(snap_scale(f32::INFINITY), 1.0);
    }

    #[test]
    fn settings_round_trip_and_bad_text_gives_defaults() {
        let mut s = Settings {
            ui_scale: 1.75,
            builtin_file_dialog: true,
            ..Settings::default()
        };
        s.aids.grid = true;
        s.aids.grid_size = 24;
        s.aids.grid_subdiv = 3;
        s.aids.guides_locked = true;
        s.aids.snap.to_layers = false;
        s.aids.snap.to_spacing = false;
        s.aids.snap.on = false;
        s.aids.rulers = [false, true, true, false];
        assert_eq!(Settings::parse(&s.to_text()), s);
        assert_eq!(Settings::parse(""), Settings::default());
        assert_eq!(
            Settings::parse("ui_scale=abc\nfile_dialog=weird\nnonsense\n=\nui_scale"),
            Settings::default()
        );
        assert_eq!(Settings::parse("ui_scale=1.5").ui_scale, 1.5);
        assert_eq!(Settings::parse("ui_scale=7").ui_scale, 2.0);
        // Rulers, grid and snapping: defaults, clamping, and bad values ignored.
        let d = Settings::default().aids;
        assert_eq!(
            d.rulers,
            [true, false, true, false],
            "on for vector and layout only"
        );
        assert!(d.guides && !d.grid && d.snap.on && d.snap.to_layers);
        let a = Settings::parse("grid_size=999999\ngrid_subdiv=0\nrulers=maybe\nsnap=0").aids;
        assert_eq!((a.grid_size, a.grid_subdiv), (2000, 1));
        assert_eq!(a.rulers, d.rulers, "an unreadable flag keeps the default");
        // The old single switch sets every persona; the new keys set one each.
        assert_eq!(Settings::parse("rulers=1").aids.rulers, [true; 4]);
        assert_eq!(Settings::parse("rulers=0").aids.rulers, [false; 4]);
        let one = Settings::parse("rulers=0\nrulers_pixel=1").aids.rulers;
        assert_eq!(one, [false, true, false, false]);
        assert!(!a.snap.on);
        assert_eq!(Settings::parse("grid_size=-5").aids.grid_size, d.grid_size);
    }

    #[test]
    fn preferences_round_trip_and_are_kept_in_range() {
        let s = Settings {
            open_dir: Some(PathBuf::from("/data/in")),
            save_dir: Some(PathBuf::from("/data/out")),
            last_dir: Some(PathBuf::from("/data/last")),
            undo_steps: 120,
            recent_count: 4,
            tooltip_delay_ms: 900,
            resampling: nvp_core::Resampler::Lanczos,
            adapter: "Some GPU = 3".into(),
            power: PowerPref::Low,
            thumb_threads: 4,
            cpu_threads: 6,
            autosave_minutes: 10,
            texture_limit_mb: 768,
            theme: crate::theme::ThemeChoice::HighContrast,
            look: crate::theme::Look::Navy,
            layout: crate::floating::UiLayout::Floating,
            ui_text: crate::uitext::UiText::Crisp,
            language: "nb".into(),
            ui_direction: nvp_i18n::Direction::Rtl,
            float_input: nvp_core::WorkingSpace::AcesCg,
            brush_dirs: vec![PathBuf::from("/b1"), PathBuf::from("/b2")],
            font_dirs: vec![PathBuf::from("/f1")],
            welcome_hidden: true,
            swatch_palette: "autumn-2".into(),
            link_brush_size: true,
            clipboard_vector: false,
            agents_enabled: true,
            agents_groups: 0b101,
            agents_dirs: vec![PathBuf::from("/agents")],
            ..Settings::default()
        };
        assert_eq!(Settings::parse(&s.to_text()), s);
        let t = Settings::parse(
            "cpu_threads=999\nundo_steps=1\nrecent_count=999\ntooltip_delay=99999\nthumb_threads=0\nautosave=4\nopen_dir=relative/path\nfont_dir=/ok\npower=weird",
        );
        assert_eq!(t.undo_steps, 10);
        assert_eq!(
            Settings::parse("ui_text_render=nonsense").ui_text,
            crate::uitext::UiText::default()
        );
        assert_eq!(
            Settings::parse("ui_text_render=egui").ui_text,
            crate::uitext::UiText::Egui
        );
        assert_eq!(t.recent_count, 30);
        assert_eq!(t.tooltip_delay_ms, 2000);
        assert_eq!(t.thumb_threads, 1);
        assert_eq!(t.cpu_threads, 64);
        assert_eq!(t.autosave_minutes, 5, "the nearest offered interval");
        assert_eq!(t.open_dir, None, "only absolute folders");
        assert_eq!(t.font_dirs, vec![PathBuf::from("/ok")]);
        assert_eq!(t.power, PowerPref::High);
    }

    #[test]
    fn pen_curves_pad_jobs_and_touch_gestures_survive_and_the_old_power_is_migrated() {
        use crate::pencurve::PressureCurve;
        let mut s = Settings {
            pen_size_curve: PressureCurve::new(&[(0.0, 0.2), (0.4, 0.3), (1.0, 1.0)]),
            pen_flow_curve: PressureCurve::from_power(2.0),
            touch_gestures: false,
            ..Settings::default()
        };
        s.pad.buttons[1] = Some(crate::keymap::Action::Redo);
        s.pad.ring = crate::padmap::TurnUse::Zoom;
        assert_eq!(Settings::parse(&s.to_text()), s);
        let d = Settings::default();
        assert!(d.touch_gestures && d.pad.is_empty());
        assert!(d.pen_size_curve.is_linear() && d.pen_flow_curve.is_linear());
        // An older file with one power: both curves get its shape.
        let old = Settings::parse("pen_size=1\npen_curve=1.7\n");
        assert_eq!(old.pen_size_curve, PressureCurve::from_power(1.7));
        assert_eq!(old.pen_flow_curve, PressureCurve::from_power(1.7));
        assert!(
            !old.to_text().contains("pen_curve="),
            "the old line is not written again"
        );
        // A curve written by this version wins over an old power left in the file.
        let both = Settings::parse("pen_size_curve=0:0 1:0.5\npen_curve=2.5\n");
        assert_eq!(both.pen_size_curve.points(), &[(0.0, 0.0), (1.0, 0.5)]);
        assert_eq!(both.pen_flow_curve, PressureCurve::from_power(2.5));
        let junk = Settings::parse("pen_size_curve=nonsense\npen_curve=NaN\n");
        assert!(junk.pen_size_curve.is_linear());
    }

    #[test]
    fn every_look_and_colour_pack_survives_a_restart() {
        for theme in crate::theme::ThemeChoice::ALL {
            for look in crate::theme::Look::ALL {
                let s = Settings {
                    theme,
                    look,
                    ..Settings::default()
                };
                let back = Settings::parse(&s.to_text());
                assert_eq!((back.theme, back.look), (theme, look));
            }
        }
        // "System" used to come back as "Dark" after a restart.
        assert_eq!(
            Settings::parse("theme=system").theme,
            crate::theme::ThemeChoice::System
        );
        // Frost is the standard; an unknown pack is Frost too.
        assert_eq!(Settings::default().look, crate::theme::Look::Frost);
        assert_eq!(
            Settings::parse("look=plaid").look,
            crate::theme::Look::Frost
        );
        assert_eq!(Settings::parse("look=navy").look, crate::theme::Look::Navy);
        assert_eq!(Settings::parse("look=rose").look, crate::theme::Look::Rose);
        // Docked is the standard layout; an unknown word is docked too.
        use crate::floating::UiLayout;
        assert_eq!(Settings::default().layout, UiLayout::Docked);
        assert_eq!(Settings::parse("layout=stacked").layout, UiLayout::Docked);
        let floating = Settings {
            layout: UiLayout::Floating,
            ..Settings::default()
        };
        assert_eq!(
            Settings::parse(&floating.to_text()).layout,
            UiLayout::Floating
        );
        // The floating panels card keeps the width it was dragged to, within its limits.
        let wide = Settings {
            panels_card_width: 400.0,
            ..Settings::default()
        };
        assert_eq!(Settings::parse(&wide.to_text()).panels_card_width, 400.0);
        assert_eq!(
            Settings::parse("panels_card_width=5").panels_card_width,
            crate::floating::DOCK_CARD_MIN
        );
        assert_eq!(
            Settings::parse("panels_card_width=nan").panels_card_width,
            crate::floating::DOCK_CARD_WIDTH
        );
    }

    #[test]
    fn settings_survive_a_restart() {
        let dir = std::env::temp_dir().join(format!("nvp-settings-{}", std::process::id()));
        let file = dir.join("settings.txt");
        assert_eq!(Settings::load(Some(&file)), Settings::default());
        let s = Settings {
            ui_scale: 1.25,
            ..Settings::default()
        };
        s.save(Some(&file));
        assert_eq!(Settings::load(Some(&file)), s);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn the_sides_of_the_tool_column_and_the_panels_are_remembered() {
        let mut s = Settings::default();
        assert!(!s.tools_right && !s.panels_left);
        s.tools_right = true;
        s.panels_left = true;
        let back = Settings::parse(&s.to_text());
        assert!(back.tools_right && back.panels_left);
        assert_eq!(
            back.toolbars,
            <[Option<Vec<crate::persona::Tool>>; crate::persona::Persona::COUNT]>::default()
        );
    }

    /// Settings written when there were AI and Export personas (and tools that were
    /// placeholders) load without trouble: those lines are skipped, the three personas keep
    /// their own.
    #[test]
    fn lines_for_the_old_ai_persona_and_placeholder_tools_are_skipped() {
        use crate::persona::{Persona, Tool};
        let s = Settings::parse(
            "rulers_vector=0\nrulers_ai=1\nrulers_export=1\ntools_ai=Move,Marquee\n\
             tools_export=Move,Slice,Hand\ntools_vector=Pen,Image,Measure,Move\n",
        );
        assert_eq!(s.aids.rulers, [false, false, true, false]);
        assert_eq!(
            s.toolbars[Persona::Vector.index()],
            Some(vec![Tool::Pen, Tool::Move])
        );
        assert_eq!(s.toolbars[Persona::Pixel.index()], None);
        assert_eq!(s.toolbars[Persona::Layout.index()], None);
        let back = s.to_text();
        assert!(!back.contains("_ai="), "{back}");
        assert!(!back.contains("_export="), "{back}");
    }
}

#[cfg(test)]
mod pixel_grid_tests {
    use super::*;

    #[test]
    fn the_pixel_grid_shows_by_zoom_and_is_saved() {
        assert!(!PixelGrid::Auto.shows_at(7.9));
        assert!(PixelGrid::Auto.shows_at(8.0));
        assert!(PixelGrid::Always.shows_at(3.0) && !PixelGrid::Always.shows_at(2.0));
        assert!(!PixelGrid::Never.shows_at(100.0));
        let mut s = Settings::default();
        s.aids.pixel_grid = PixelGrid::Always;
        assert_eq!(
            Settings::parse(&s.to_text()).aids.pixel_grid,
            PixelGrid::Always
        );
        assert_eq!(
            Settings::parse("pixel_grid=junk").aids.pixel_grid,
            PixelGrid::Auto
        );
    }

    #[test]
    fn the_baseline_grid_switch_is_saved() {
        let mut s = Settings::default();
        assert!(!s.aids.baseline_grid);
        s.aids.baseline_grid = true;
        assert!(Settings::parse(&s.to_text()).aids.baseline_grid);
        assert!(!Settings::parse("baseline_grid=0").aids.baseline_grid);
    }
}

#[cfg(test)]
mod ai_settings_tests {
    use super::*;

    #[test]
    fn the_ai_settings_are_saved_and_checked() {
        let mut s = Settings {
            ai_provider: "other".into(),
            ai_size: 512,
            ..Settings::default()
        };
        s.ai_endpoints
            .insert("openai".into(), "http://localhost:1234/v1".into());
        s.ai_models.insert("openai".into(), "my-model".into());
        let back = Settings::parse(&s.to_text());
        assert_eq!(back.ai_provider, "other");
        assert_eq!(back.ai_size, 512);
        assert_eq!(back.ai_endpoints["openai"], "http://localhost:1234/v1");
        assert_eq!(back.ai_models["openai"], "my-model");
        let s4 = Settings {
            plugin_dir: Some(PathBuf::from("/opt/plugins")),
            ..Settings::default()
        };
        assert_eq!(
            Settings::parse(&s4.to_text()).plugin_dir,
            Some(PathBuf::from("/opt/plugins"))
        );
        let mut s3 = Settings::default();
        s3.ai_workflows
            .insert("comfyui".into(), PathBuf::from("/home/me/flow.json"));
        assert_eq!(
            Settings::parse(&s3.to_text()).ai_workflows["comfyui"],
            PathBuf::from("/home/me/flow.json")
        );
        let mut s2 = Settings::default();
        s2.ai_vision_models
            .insert("anthropic".into(), "vision-x".into());
        assert_eq!(
            Settings::parse(&s2.to_text()).ai_vision_models["anthropic"],
            "vision-x"
        );
        assert_eq!(Settings::parse("ai_size=999").ai_size, 1024);
        assert_eq!(Settings::default().ai_provider, "openai");
    }
}
