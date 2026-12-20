//! The look of the program: design tokens for the three colour packs ("Frost", the standard,
//! "Navy" and "Rose") in their dark and light modes plus one high-contrast look, the egui style made from
//! them, and the few widgets we paint ourselves. Frost (with the brand green as the one accent) is
//! cool
//! obsidian surfaces that get lighter as they come forward (well < chrome = panel < raised <
//! hover), raised controls with a one-pixel pearl edge, fields as wells, 28 pt controls, radii
//! 8 / 10 / 14 / 18, and the selection drawn as the raised fill plus a 3 pt accent mark. The
//! accent is for "on", focus, the chosen tab's underline, selection marks and the one primary
//! button of a dialog; high contrast uses a yellow focus ring. Navy keeps the same roles and
//! geometry with navy-black (dark) or cream (light) surfaces, a neutral grey canvas ground and a
//! gradient primary button. Rose has the same structure as Navy with plum (dark) or blush (light)
//! surfaces and a rose accent in place of the green. The pack (`Look`) and the brightness (`Mode`) are separate choices;
//! high contrast ignores the pack.

use egui::{Color32, Context, CornerRadius, FontFamily, FontId, Stroke, TextStyle};

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// The colours of one look. Every colour the chrome uses comes from here.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tokens {
    /// Menu bar, persona and options rows, tool column, status bar, dock tab strips.
    pub chrome: Color32,
    /// Dock bodies, windows, popups.
    pub panel: Color32,
    /// Buttons at rest, slider rails, cards.
    pub raised: Color32,
    /// Text and number fields: a well, darker than the panel (a step deeper in the light look).
    pub input: Color32,
    pub hover: Color32,
    /// Selected tab, tool, row and persona: the raised fill (an accent mark beside it says which
    /// one is chosen, see `menus::selected_mark`).
    pub selection: Color32,
    /// The only lines: panel edges and separators.
    pub hairline: Color32,
    /// The one-pixel edge of raised controls (buttons, drop-downs, cards).
    pub pearl: Color32,
    pub text: Color32,
    /// Labels and secondary text.
    pub text_dim: Color32,
    pub text_disabled: Color32,
    /// Switch "on", selection marks, the chosen tab's underline, the primary button, logo.
    pub accent: Color32,
    /// The knob or text on an `accent` fill.
    pub on_accent: Color32,
    /// The keyboard focus ring: the accent, yellow in high contrast.
    pub focus: Color32,
    pub danger: Color32,
    pub warning: Color32,
    /// The inset field behind a plot or a preview (histogram, curve editor, brush strokes).
    pub well: Color32,
    /// Grid lines and the diagonal inside a `well`.
    pub well_grid: Color32,
    /// The 1 pt edge of a text or number field at rest: subtle on purpose (a label sits beside
    /// every field), so fields read as fields without every one looking boxed.
    pub field_edge: Color32,
    /// The edge of a field under the pointer.
    pub field_edge_hover: Color32,
    /// Placeholders in empty fields and quiet hints.
    pub text_faint: Color32,
    /// The workspace round the page: a neutral grey (R=G=B) in every pack and mode.
    pub canvas: Color32,
    /// The top of the workspace ground and the open document tab above it (= `canvas` where the
    /// ground is flat).
    pub canvas_top: Color32,
    /// The other end of the primary button's gradient (= `accent` where the button is flat).
    pub accent_2: Color32,
    /// The edge of a floating card over the canvas (stronger than `pearl` where the canvas is
    /// nearly as dark as the card).
    pub card_edge: Color32,
    /// The shadow of a floating card (black with an alpha; clear in high contrast).
    pub card_shadow: Color32,
    /// The second hue the accent runs into (the "Aurora" gradient of the file dialog's folders
    /// and of the ring round its chosen tile): turquoise in Frost, blue in Navy, violet in Rose;
    /// the accent itself in high contrast, where everything is drawn flat.
    pub aurora: Color32,
}

impl Tokens {
    /// The Frost tokens of `look` (the standard pack; tests compare against it).
    #[cfg(test)]
    pub fn of(look: Mode) -> Tokens {
        Tokens::pack(Look::Frost, look)
    }

    /// The tokens of a colour pack in a mode. High contrast is one look whatever the pack.
    pub fn pack(pack: Look, mode: Mode) -> Tokens {
        match (pack, mode) {
            (Look::Navy, Mode::Dark) => Tokens {
                chrome: rgb(0x0D1424),
                panel: rgb(0x0D1424),
                raised: rgb(0x16203A),
                input: rgb(0x060A13),
                hover: rgb(0x1C2846),
                selection: rgb(0x16203A),
                hairline: rgb(0x1F2A44),
                pearl: rgb(0x2B3858),
                text: rgb(0xEEF1F7),
                text_dim: rgb(0x9CA8C0),
                text_disabled: rgb(0x5A6788),
                accent: rgb(0x4CC26B),
                on_accent: rgb(0x06110A),
                focus: rgb(0x7EE095),
                danger: rgb(0xFF7A85),
                warning: rgb(0xFFD166),
                well: rgb(0x060A13),
                well_grid: rgb(0x1F2A44),
                field_edge: rgb(0x2E3B5C),
                field_edge_hover: rgb(0x46557C),
                text_faint: rgb(0x8794AE),
                canvas: rgb(0x0B0B0B),
                canvas_top: rgb(0x0B0B0B),
                accent_2: rgb(0x7EE095),
                // The pearl (0x2B3858) left a card at the top of the ground (canvas_top, nearly
                // the card's own navy) at 1.4:1; this edge holds 1.9:1 there.
                card_edge: rgb(0x3D4D75),
                card_shadow: Color32::from_black_alpha(90),
                aurora: rgb(0x4F7BE6),
            },
            (Look::Navy, Mode::Light) => Tokens {
                chrome: rgb(0xF6F3EC),
                panel: rgb(0xF6F3EC),
                raised: rgb(0xFFFFFF),
                input: rgb(0xECE7DB),
                hover: rgb(0xEFEADF),
                selection: rgb(0xFFFFFF),
                hairline: rgb(0xDCD4C2),
                pearl: rgb(0xD0C7B3),
                text: rgb(0x14213D),
                text_dim: rgb(0x4A5672),
                text_disabled: rgb(0x9A917F),
                accent: rgb(0x1E6B3A),
                on_accent: rgb(0xFFFFFF),
                focus: rgb(0x1E6B3A),
                danger: rgb(0xB3261E),
                warning: rgb(0x8A5A00),
                well: rgb(0xECE7DB),
                well_grid: rgb(0xD6CDB9),
                field_edge: rgb(0xC7BCA6),
                field_edge_hover: rgb(0xA39780),
                text_faint: rgb(0x57627E),
                canvas: rgb(0xCDCDCD),
                canvas_top: rgb(0xCDCDCD),
                accent_2: rgb(0x277F47),
                // The pearl (0xD0C7B3) is the canvas's own sand (1.04:1): cards had no edge over
                // the lower half of the ground.
                card_edge: rgb(0xA89B80),
                card_shadow: Color32::from_black_alpha(51),
                aurora: rgb(0x2B4C9E),
            },
            (Look::Rose, Mode::Dark) => Tokens {
                chrome: rgb(0x1B1219),
                panel: rgb(0x1B1219),
                // The raised fill is also the selection: at 0x2A1C27 (1.13:1 on the panel) a
                // chosen layer row hardly showed, so it is a warmer step up (1.24:1).
                raised: rgb(0x36222F),
                input: rgb(0x0F080D),
                hover: rgb(0x402B3B),
                selection: rgb(0x36222F),
                hairline: rgb(0x34242F),
                pearl: rgb(0x4A3444),
                text: rgb(0xF8EEF4),
                text_dim: rgb(0xC3A8B9),
                text_disabled: rgb(0x7C6475),
                // Rose instead of the brand green: switches, marks, the chosen tab's underline
                // and the primary button. Danger is a true red (hue 4), away from the pink.
                accent: rgb(0xF07CB4),
                on_accent: rgb(0x1B1219),
                focus: rgb(0xFFA8CF),
                danger: rgb(0xFF6B5E),
                warning: rgb(0xFFD166),
                well: rgb(0x0F080D),
                well_grid: rgb(0x34242F),
                field_edge: rgb(0x4E3647),
                field_edge_hover: rgb(0x664A5D),
                text_faint: rgb(0xB096A8),
                canvas: rgb(0x090909),
                canvas_top: rgb(0x090909),
                accent_2: rgb(0xFFA8CF),
                // The pearl (0x3F2C3A) left a card at the top of the plum ground at 1.4:1; this
                // edge holds 2:1 there.
                card_edge: rgb(0x634558),
                card_shadow: Color32::from_black_alpha(110),
                aurora: rgb(0xA57CF0),
            },
            (Look::Rose, Mode::Light) => Tokens {
                chrome: rgb(0xFBF1F6),
                panel: rgb(0xFBF1F6),
                raised: rgb(0xFFFFFF),
                input: rgb(0xF5E6ED),
                hover: rgb(0xF8EAF1),
                selection: rgb(0xFFFFFF),
                hairline: rgb(0xE9D1DC),
                pearl: rgb(0xDCC0CE),
                // Deep plum text on blush; the accent is a raspberry dark enough to carry white.
                text: rgb(0x2B1221),
                text_dim: rgb(0x634659),
                text_disabled: rgb(0xA08B97),
                // The deeper end of the button's gradient (bottom); `accent_2` is the lighter top.
                accent: rgb(0x9C2560),
                on_accent: rgb(0xFFFFFF),
                focus: rgb(0xB8306F),
                danger: rgb(0xB42318),
                warning: rgb(0x8A5A00),
                well: rgb(0xF5E6ED),
                well_grid: rgb(0xE0CAD3),
                field_edge: rgb(0xD4B7C3),
                field_edge_hover: rgb(0xB1909F),
                text_faint: rgb(0x72566A),
                canvas: rgb(0xCFCFCF),
                canvas_top: rgb(0xCFCFCF),
                accent_2: rgb(0xB8306F),
                // The pearl (0xDCC0CE) is the ground's own blush (1.0:1): cards need a deeper
                // edge.
                card_edge: rgb(0xAE8C9A),
                card_shadow: Color32::from_black_alpha(51),
                aurora: rgb(0x6B3FB0),
            },
            (_, mode) => Tokens::frost(mode),
        }
    }

    fn frost(look: Mode) -> Tokens {
        match look {
            Mode::Dark => Tokens {
                chrome: rgb(0x12151C),
                panel: rgb(0x12151C),
                raised: rgb(0x1D222D),
                input: rgb(0x0A0C11),
                hover: rgb(0x252B38),
                selection: rgb(0x1D222D),
                hairline: rgb(0x252A35),
                pearl: rgb(0x2E3442),
                text: rgb(0xEBF0FA),
                text_dim: rgb(0x94A3B8),
                text_disabled: rgb(0x5E6B80),
                accent: rgb(0x4CC26B),
                on_accent: rgb(0x0A0C11),
                focus: rgb(0x4CC26B),
                danger: rgb(0xFF7882),
                warning: rgb(0xF59E0B),
                well: rgb(0x0A0C11),
                well_grid: rgb(0x252A35),
                field_edge: rgb(0x343B49),
                field_edge_hover: rgb(0x4A5367),
                text_faint: rgb(0x8492A8),
                canvas: rgb(0x0C0C0C),
                canvas_top: rgb(0x0C0C0C),
                accent_2: rgb(0x4CC26B),
                // The canvas is almost the panel's colour: the pearl edge and the popup shadow
                // left a card hard to tell from the canvas.
                card_edge: rgb(0x434B5E),
                card_shadow: Color32::from_black_alpha(160),
                aurora: rgb(0x3FB6C8),
            },
            Mode::Light => Tokens {
                chrome: rgb(0xF1F5F9),
                panel: rgb(0xF1F5F9),
                raised: rgb(0xFFFFFF),
                input: rgb(0xE4EAF1),
                hover: rgb(0xE6ECF3),
                selection: rgb(0xFFFFFF),
                hairline: rgb(0xD5DDE7),
                pearl: rgb(0xC9D3DF),
                text: rgb(0x0F172A),
                text_dim: rgb(0x475569),
                text_disabled: rgb(0x9AA7B8),
                accent: rgb(0x1E6B3A),
                on_accent: rgb(0xFFFFFF),
                focus: rgb(0x1E6B3A),
                danger: rgb(0xC02634),
                warning: rgb(0x8A5A00),
                well: rgb(0xE4EAF1),
                well_grid: rgb(0xCBD5E1),
                field_edge: rgb(0xB6C1CF),
                field_edge_hover: rgb(0x8E9BAE),
                text_faint: rgb(0x56657A),
                canvas: rgb(0xD2D2D2),
                canvas_top: rgb(0xD2D2D2),
                accent_2: rgb(0x1E6B3A),
                card_edge: rgb(0xC9D3DF),
                card_shadow: Color32::from_black_alpha(26),
                aurora: rgb(0x1E7F95),
            },
            Mode::HighContrast => Tokens {
                chrome: Color32::BLACK,
                panel: Color32::BLACK,
                raised: rgb(0x1C1C1C),
                input: Color32::BLACK,
                hover: rgb(0x202020),
                selection: rgb(0x4A4A4A),
                hairline: Color32::WHITE,
                pearl: Color32::WHITE,
                text: Color32::WHITE,
                text_dim: Color32::WHITE,
                text_disabled: rgb(0x9A9A9A),
                accent: rgb(0x7EE095),
                on_accent: Color32::BLACK,
                focus: rgb(0xFFD60A),
                danger: rgb(0xFF9A8A),
                warning: rgb(0xFFE040),
                well: Color32::BLACK,
                well_grid: rgb(0x5A5A5A),
                field_edge: Color32::WHITE,
                field_edge_hover: Color32::WHITE,
                text_faint: rgb(0xBDBDBD),
                canvas: Color32::BLACK,
                canvas_top: Color32::BLACK,
                accent_2: rgb(0x7EE095),
                card_edge: Color32::WHITE,
                card_shadow: Color32::TRANSPARENT,
                aurora: rgb(0x7EE095),
            },
        }
    }
}

/// The tokens of the look in use.
pub fn tokens() -> Tokens {
    Tokens::pack(look(), mode())
}

/// Background of everything that is selected (tab, list row, tool button, tile): the raised
/// fill; an accent mark beside it says which one is chosen.
pub fn selection() -> Color32 {
    tokens().selection
}

/// Radius of controls (buttons, fields, check boxes).
pub const RADIUS: u8 = 8;
/// Radius of tabs and tool tiles.
pub const RADIUS_TAB: u8 = 8;
/// Radius of cards (the preview of the Export window, preset tiles).
pub const RADIUS_CARD: u8 = 10;
/// Radius of menus, popups and tooltips.
pub const RADIUS_POPUP: u8 = 14;
/// Radius of windows.
pub const RADIUS_WINDOW: u8 = 18;

/// The spacing scale: gaps between controls, groups and sections come from these steps.
pub const SPACE_XS: f32 = 2.0;
pub const SPACE_SM: f32 = 4.0;
pub const SPACE_MD: f32 = 8.0;
pub const SPACE_LG: f32 = 12.0;
pub const SPACE_XL: f32 = 16.0;
pub const SPACE_2XL: f32 = 24.0;
pub const SPACE_3XL: f32 = 32.0;

/// The height of a small control (inside the status bar).
pub const CONTROL_SM: f32 = 22.0;
/// The height of an ordinary control (button, field, combo, slider row). Every target is at
/// least this big (WCAG 2.5.8 asks for 24 x 24).
pub const CONTROL: f32 = 28.0;
/// The height of a large control (dialog footer buttons).
pub const CONTROL_LG: f32 = 32.0;
/// The height of a list row (layers, categories).
pub const ROW: f32 = 36.0;
/// The fixed heights of the bars round the canvas. They do not change with the tool, so the
/// canvas never jumps.
pub const MENU_BAR_HEIGHT: f32 = 30.0;
pub const PERSONA_BAR_HEIGHT: f32 = 36.0;
pub const OPTIONS_BAR_HEIGHT: f32 = 39.0;
pub const STATUS_BAR_HEIGHT: f32 = 26.0;
/// The tab strip of a dock group.
pub const DOCK_STRIP_HEIGHT: f32 = 36.0;
/// The height of the controls inside the status bar.
pub const STATUS_CONTROL: f32 = CONTROL_SM;

/// How strongly a disabled control is drawn (45 %).
pub const DISABLED_ALPHA: f32 = 0.45;

/// The type scale. Headings and titles are in the medium weight, as are labels that name what
/// is chosen (the open tab, the chosen persona, the tool chip) and captions.
pub const TEXT_HEADING: f32 = 18.0;
pub const TEXT_TITLE: f32 = 15.0;
pub const TEXT_LABEL: f32 = 13.0;
pub const TEXT_BODY: f32 = 13.0;
pub const TEXT_SMALL: f32 = 11.5;
pub const TEXT_CAPTION: f32 = 11.0;

// The scales grow step by step, and every target is at least 24 pt (checked when building).
const _: () = assert!(
    SPACE_XS < SPACE_SM
        && SPACE_SM < SPACE_MD
        && SPACE_MD < SPACE_LG
        && SPACE_LG < SPACE_XL
        && SPACE_XL < SPACE_2XL
        && SPACE_2XL < SPACE_3XL
);
const _: () = assert!(CONTROL_SM < CONTROL && CONTROL < CONTROL_LG && CONTROL >= 24.0);
const _: () = assert!(
    TEXT_HEADING > TEXT_TITLE
        && TEXT_TITLE > TEXT_BODY
        && TEXT_BODY > TEXT_SMALL
        && TEXT_SMALL > TEXT_CAPTION
);

/// Relative luminance (0 = black, 1 = white) of an sRGB colour, as the WCAG defines it.
fn luminance(c: Color32) -> f32 {
    let lin = |v: u8| {
        let v = f32::from(v) / 255.0;
        if v <= 0.040_45 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b())
}

/// Contrast ratio between two colours, 1 (none) to 21 (black on white).
pub fn contrast(a: Color32, b: Color32) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// Text colour for something painted on `background`: white on dark, black on light.
pub fn text_on(background: Color32) -> Color32 {
    if contrast(background, Color32::WHITE) >= contrast(background, Color32::BLACK) {
        Color32::WHITE
    } else {
        Color32::BLACK
    }
}

/// How the interface looks, as the person chose it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThemeChoice {
    /// Follow the desktop's light or dark setting (dark when it does not say).
    System,
    /// The standard look.
    #[default]
    Dark,
    Light,
    /// Black and white with strong lines, for people who need the contrast.
    HighContrast,
}

impl ThemeChoice {
    pub const ALL: [ThemeChoice; 4] = [
        ThemeChoice::System,
        ThemeChoice::Dark,
        ThemeChoice::Light,
        ThemeChoice::HighContrast,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ThemeChoice::System => "System",
            ThemeChoice::Dark => "Dark",
            ThemeChoice::Light => "Light",
            ThemeChoice::HighContrast => "High contrast",
        }
    }

    /// The look to draw now: `system` is what the desktop reports.
    pub fn resolve(self, system: Option<egui::Theme>) -> Mode {
        match self {
            ThemeChoice::Dark => Mode::Dark,
            ThemeChoice::Light => Mode::Light,
            ThemeChoice::HighContrast => Mode::HighContrast,
            ThemeChoice::System => match system {
                Some(egui::Theme::Light) => Mode::Light,
                _ => Mode::Dark,
            },
        }
    }
}

/// A look the interface can have.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Dark,
    Light,
    HighContrast,
}

/// One byte of the current look. The program has one value for every thread; test builds keep
/// one per thread, because tests run side by side and each applies its own look.
#[cfg(not(test))]
struct LookCell(std::sync::atomic::AtomicU8);

#[cfg(not(test))]
impl LookCell {
    const fn new(_slot: usize) -> LookCell {
        LookCell(std::sync::atomic::AtomicU8::new(0))
    }
    fn get(&self) -> u8 {
        self.0.load(std::sync::atomic::Ordering::Relaxed)
    }
    fn set(&self, v: u8) {
        self.0.store(v, std::sync::atomic::Ordering::Relaxed);
    }
}

/// The test version: the number of this value's place in the thread's own copy.
#[cfg(test)]
struct LookCell(usize);

#[cfg(test)]
impl LookCell {
    const fn new(slot: usize) -> LookCell {
        LookCell(slot)
    }
    fn get(&self) -> u8 {
        THREAD_LOOK.with(|v| v[self.0].get())
    }
    fn set(&self, value: u8) {
        THREAD_LOOK.with(|v| v[self.0].set(value));
    }
}

#[cfg(test)]
thread_local! {
    static THREAD_LOOK: [std::cell::Cell<u8>; 2] = Default::default();
}

static MODE: LookCell = LookCell::new(0);

/// The look in use (set by `apply`), for the places that paint with their own colours.
pub fn mode() -> Mode {
    match MODE.get() {
        1 => Mode::Light,
        2 => Mode::HighContrast,
        _ => Mode::Dark,
    }
}

/// The colour pack of the interface, chosen apart from the brightness (`Mode`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Look {
    /// Cool obsidian (dark) or cool grey-white (light) surfaces: the standard.
    #[default]
    Frost,
    /// Navy-black (dark) or cream (light) surfaces with navy text, a navy canvas ground and a
    /// gradient primary button.
    Navy,
    /// Deep plum (dark) or blush (light) surfaces with warm text, a rose accent, a plum canvas
    /// ground and a rose gradient primary button.
    Rose,
}

impl Look {
    pub const ALL: [Look; 3] = [Look::Frost, Look::Navy, Look::Rose];

    /// The name shown in Preferences.
    pub fn label(self) -> &'static str {
        match self {
            Look::Frost => "Frost",
            Look::Navy => "Navy",
            Look::Rose => "Rose",
        }
    }

    /// The word in `settings.txt` and the agent API.
    pub fn key(self) -> &'static str {
        match self {
            Look::Frost => "frost",
            Look::Navy => "navy",
            Look::Rose => "rose",
        }
    }

    pub fn parse(word: &str) -> Option<Look> {
        Look::ALL.into_iter().find(|l| l.key() == word)
    }

    /// One line for the tooltip in Preferences.
    pub fn description(self) -> &'static str {
        match self {
            Look::Frost => "Cool grey surfaces (the standard look)",
            Look::Navy => "Deep navy surfaces in the dark mode, warm cream in the light mode",
            Look::Rose => {
                "Deep plum surfaces with rose accents in the dark mode, blush in the light mode"
            }
        }
    }
}

static PACK: LookCell = LookCell::new(1);

/// The colour pack in use (set by `apply_look`).
pub fn look() -> Look {
    match PACK.get() {
        1 => Look::Navy,
        2 => Look::Rose,
        _ => Look::Frost,
    }
}

/// A grey that was picked for the dark look (`n`: 0 black, 255 white), as it should be in the
/// look in use: turned around in the light look, pushed to the extremes in high contrast.
pub fn gray(n: u8) -> Color32 {
    match mode() {
        Mode::Dark => Color32::from_gray(n),
        Mode::Light => Color32::from_gray(255 - n),
        Mode::HighContrast => Color32::from_gray(if n >= 90 { 255 } else { 0 }),
    }
}

/// `c` made right for the look in use when it is a neutral grey (icon tints); other colours stay.
pub fn adapt(c: Color32) -> Color32 {
    if c.r() == c.g() && c.g() == c.b() {
        let g = gray(c.r());
        Color32::from_rgba_unmultiplied(g.r(), g.g(), g.b(), c.a())
    } else {
        c
    }
}

/// Paints the workspace ground in `rect`: flat `canvas` (all packs now; a gradient from
/// `canvas_top` to `canvas` is drawn only if a pack ever makes them differ).
pub fn paint_canvas_ground(painter: &egui::Painter, rect: egui::Rect) {
    let t = tokens();
    if t.canvas_top == t.canvas {
        painter.rect_filled(rect, 0.0, t.canvas);
        return;
    }
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.left_top(), t.canvas_top);
    mesh.colored_vertex(rect.right_top(), t.canvas_top);
    mesh.colored_vertex(rect.left_bottom(), t.canvas);
    mesh.colored_vertex(rect.right_bottom(), t.canvas);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 3, 2);
    painter.add(egui::Shape::mesh(mesh));
}

/// The frame of a card: a preview, a preset tile, a recent document.
pub fn card_frame() -> egui::Frame {
    let t = tokens();
    egui::Frame::new()
        .fill(t.raised)
        .stroke(Stroke::new(
            if mode() == Mode::HighContrast {
                2.0
            } else {
                1.0
            },
            t.pearl,
        ))
        .corner_radius(CornerRadius::same(RADIUS_CARD))
        .inner_margin(egui::Margin::same(10))
}

/// The plate behind pictures that are drawn in light ink (brush stroke and tip previews): the
/// well of the look, except in the light look, where it stays dark so the ink keeps its colour.
pub fn preview_plate() -> Color32 {
    match (look(), mode()) {
        // Navy's light text is the brand navy: a dark plate of the pack's own hue.
        (Look::Navy, Mode::Light) => tokens().text,
        // Rose likewise: the deep plum of its light text.
        (Look::Rose, Mode::Light) => tokens().text,
        (_, Mode::Light) => rgb(0x2A2C31),
        _ => tokens().well,
    }
}

/// The red, green and blue lines of a channel curve on the look's `well`: the light inks of the
/// dark looks were 1.5:1 (green) on the pale wells of the light looks, so those get deep inks.
pub fn channel_inks() -> [Color32; 3] {
    match mode() {
        Mode::Light => [rgb(0xC0252B), rgb(0x1E7A2E), rgb(0x2453C8)],
        _ => [rgb(0xFF6060), rgb(0x60E060), rgb(0x7090FF)],
    }
}

/// The strips of the rulers, their corner square and their numbers.
pub fn ruler_colours() -> (Color32, Color32, Color32) {
    let t = tokens();
    match mode() {
        Mode::HighContrast => (Color32::BLACK, Color32::BLACK, Color32::WHITE),
        _ => (t.chrome, t.chrome, t.text_dim),
    }
}

/// Makes `look` the look of the program in the Frost pack (see `apply_look`); the tests of
/// other modules use it to start from the standard look.
#[cfg(test)]
pub fn apply(ctx: &Context, look: Mode) -> bool {
    apply_look(ctx, Look::Frost, look)
}

/// Makes the colour pack `pack` in the mode `look` the look of the program. Returns false when
/// the interface font was only just handed to egui (it is in from the next pass): headings use
/// the plain weight until then and the caller should apply again next frame.
pub fn apply_look(ctx: &Context, pack: Look, look: Mode) -> bool {
    PACK.set(match pack {
        Look::Frost => 0,
        Look::Navy => 1,
        Look::Rose => 2,
    });
    MODE.set(match look {
        Mode::Dark => 0,
        Mode::Light => 1,
        Mode::HighContrast => 2,
    });
    crate::uifont::install(ctx);
    // One fixed egui theme; the look is made here.
    ctx.set_theme(egui::ThemePreference::Dark);
    let t = Tokens::pack(pack, look);
    let mut v = if look == Mode::Light {
        egui::Visuals::light()
    } else {
        egui::Visuals::dark()
    };
    let hc = look == Mode::HighContrast;
    let line = if hc { 2.0 } else { 1.0 };
    v.panel_fill = t.chrome;
    v.window_fill = t.panel;
    // Text fields are a little lighter than the panel, so a selection (darker) shows in them.
    v.extreme_bg_color = t.input;
    v.text_edit_bg_color = Some(t.input);
    v.faint_bg_color = t.hover;
    v.code_bg_color = t.raised;
    let selection = t.selection;
    v.selection.bg_fill = selection;
    v.selection.stroke = Stroke::new(1.0, text_on(selection));
    v.hyperlink_color = t.text;
    // Placeholders ("Find layers") and weak labels.
    v.weak_text_color = Some(t.text_faint);
    v.warn_fg_color = t.warning;
    v.error_fg_color = t.danger;
    v.window_stroke = Stroke::new(line, t.hairline);
    v.window_corner_radius = CornerRadius::same(RADIUS_WINDOW);
    v.menu_corner_radius = CornerRadius::same(RADIUS_POPUP);
    let shadow = |y: i8, blur: u8, alpha: u8| egui::epaint::Shadow {
        offset: [0, y],
        blur,
        spread: 0,
        color: Color32::from_black_alpha(alpha),
    };
    // Navy's surfaces are darker in the dark mode and warmer in the light one, so its shadows
    // are a little stronger to keep windows apart from what is behind them.
    let (wa, pa) = match (pack, look) {
        (_, Mode::HighContrast) => (0, 0),
        (Look::Frost, Mode::Dark) => (90, 70),
        (Look::Frost, Mode::Light) => (30, 26),
        (Look::Navy, Mode::Dark) => (128, 90),
        (Look::Navy, Mode::Light) => (56, 51),
        // Rose: plum surfaces like Navy's, blush a little lighter than cream.
        (Look::Rose, Mode::Dark) => (128, 90),
        (Look::Rose, Mode::Light) => (52, 46),
    };
    v.window_shadow = shadow(8, 24, wa);
    v.popup_shadow = shadow(4, 12, pa);
    v.slider_trailing_fill = false;
    // Every disabled control fades the same way.
    v.disabled_alpha = DISABLED_ALPHA;
    v.handle_shape = egui::style::HandleShape::Circle;
    v.striped = false;
    v.indent_has_left_vline = false;

    let r = CornerRadius::same(RADIUS);
    for w in [
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
        &mut v.widgets.noninteractive,
    ] {
        w.corner_radius = r;
        w.expansion = 0.0;
    }
    // Labels and the lines between things.
    v.widgets.noninteractive.bg_fill = t.panel;
    v.widgets.noninteractive.weak_bg_fill = t.panel;
    v.widgets.noninteractive.bg_stroke = Stroke::new(line, t.hairline);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, t.text_dim);
    // Controls at rest: the raised fill with a one-pixel pearl edge.
    v.widgets.inactive.bg_fill = t.raised;
    v.widgets.inactive.weak_bg_fill = t.raised;
    v.widgets.inactive.bg_stroke = if hc {
        Stroke::new(2.0, Color32::WHITE)
    } else {
        Stroke::new(1.0, t.pearl)
    };
    v.widgets.inactive.fg_stroke = Stroke::new(1.0, t.text);
    v.widgets.hovered.bg_fill = t.hover;
    v.widgets.hovered.weak_bg_fill = t.hover;
    v.widgets.hovered.bg_stroke = if hc {
        Stroke::new(2.5, t.focus)
    } else {
        Stroke::new(1.0, t.field_edge)
    };
    v.widgets.hovered.fg_stroke = Stroke::new(1.0, t.text);
    // Pressed, and keyboard focus (egui draws a focused widget with this look): pushed down
    // into a well (Frost: the field colour with its pearl edge), so a mouse press never flashes
    // the accent. The keyboard gets one ring painted at the end of the frame (`focusring`).
    let pressed = if hc { selection } else { t.input };
    v.widgets.active.bg_fill = pressed;
    v.widgets.active.weak_bg_fill = pressed;
    v.widgets.active.bg_stroke = if hc {
        Stroke::new(2.0, Color32::WHITE)
    } else {
        Stroke::new(1.0, t.pearl)
    };
    v.widgets.active.fg_stroke = Stroke::new(1.5, text_on(pressed));
    v.widgets.open.bg_fill = t.hover;
    v.widgets.open.weak_bg_fill = t.hover;
    v.widgets.open.bg_stroke = Stroke::new(line, t.hairline);
    v.widgets.open.fg_stroke = Stroke::new(1.0, t.text);
    if hc {
        // Every control gets an outline and text is pure white.
        v.widgets.inactive.fg_stroke = Stroke::new(1.5, Color32::WHITE);
        v.widgets.hovered.fg_stroke = Stroke::new(2.0, Color32::WHITE);
        v.widgets.noninteractive.fg_stroke = Stroke::new(1.5, Color32::WHITE);
        v.override_text_color = Some(Color32::WHITE);
    }
    // Interface glyphs: Norse TextRender's blend table for this look's text colour, or egui's own.
    v.text_options = crate::uitext::text_options(crate::uitext::current(), &v);
    ctx.set_visuals(v);

    let bound = crate::uifont::is_bound(ctx);
    ctx.global_style_mut(|s| {
        let medium = if bound {
            FontFamily::Name(crate::uifont::MEDIUM.into())
        } else {
            FontFamily::Proportional
        };
        s.text_styles = [
            (TextStyle::Small, FontId::proportional(TEXT_SMALL)),
            (TextStyle::Body, FontId::proportional(TEXT_BODY)),
            (TextStyle::Button, FontId::proportional(TEXT_BODY)),
            (TextStyle::Heading, FontId::new(TEXT_HEADING, medium)),
            (TextStyle::Monospace, FontId::monospace(12.0)),
        ]
        .into();
        let sp = &mut s.spacing;
        sp.item_spacing = egui::vec2(SPACE_MD, 6.0);
        sp.button_padding = egui::vec2(10.0, 4.0);
        sp.interact_size.y = CONTROL;
        sp.menu_margin = egui::Margin::same(8);
        sp.window_margin = egui::Margin::same(12);
        sp.indent = 14.0;
        sp.slider_rail_height = 4.0;
        sp.scroll = egui::style::ScrollStyle::floating();
        // egui paints a window's resize mark moved in from the corner by the window radius,
        // while the corner's grab square is centred on the corner point itself: with the
        // 18 pt radius the mark lay outside it. The grab square now reaches over the mark.
        s.interaction.resize_grab_radius_corner =
            resize_mark_reach(RADIUS_WINDOW, s.visuals.resize_corner_size);
    });
    bound
}

/// How far into a window egui's resize mark reaches from the corner point, for a window with
/// corner `radius` and a mark `size` pt big (the offset is egui's own formula in
/// `paint_resize_corner`), plus one point of slack.
pub fn resize_mark_reach(radius: u8, size: f32) -> f32 {
    let r = radius as f32;
    let offset = ((2.0_f32.sqrt() * (1.0 + r) - r) * std::f32::consts::FRAC_1_SQRT_2).max(2.0);
    offset + size + 1.0
}

/// The style of the panel dock: flat tabs on the `chrome` strip, the active tab in the panel
/// colour so it merges with its body, no boxes around the bodies.
pub fn dock_style(style: &egui::Style) -> egui_dock::Style {
    let t = tokens();
    let mut d = egui_dock::Style::from_egui(style);
    let hc = mode() == Mode::HighContrast;
    d.main_surface_border_stroke = Stroke::NONE;
    d.tab_bar.bg_fill = t.chrome;
    d.tab_bar.height = DOCK_STRIP_HEIGHT;
    d.tab_bar.hline_color = if hc { t.hairline } else { t.chrome };
    d.tab_bar.corner_radius = CornerRadius::ZERO;
    // A strip that is too narrow for its tabs cuts the last title; egui_dock's 7 pt scroll band
    // under it only added noise (the default groups hold no more tabs than fit).
    d.tab_bar.show_scroll_bar_on_overflow = false;
    // Room at the right end for the group grip (layout::group_grips), so it never covers a tab.
    d.tab_bar.inner_margin = egui::Margin {
        left: 4,
        right: 32,
        top: 0,
        bottom: 0,
    };
    let tab = |bg: Color32, text: Color32, outline: Color32| egui_dock::TabInteractionStyle {
        outline_color: outline,
        corner_radius: CornerRadius {
            nw: RADIUS_TAB,
            ne: RADIUS_TAB,
            sw: 0,
            se: 0,
        },
        bg_fill: bg,
        text_color: text,
    };
    // Frost: tabs are text on the strip; the chosen one is brighter and gets an accent line under
    // its title (egui_dock has no underline style, `layout::tab_underlines` paints it).
    let edge = if hc { t.hairline } else { Color32::TRANSPARENT };
    d.tab.active = tab(t.panel, t.text, edge);
    d.tab.focused = tab(t.panel, t.text, edge);
    d.tab.inactive = tab(t.chrome, t.text_dim, Color32::TRANSPARENT);
    d.tab.hovered = tab(t.chrome, t.text, Color32::TRANSPARENT);
    d.tab.active_with_kb_focus = tab(t.panel, t.text, t.accent);
    d.tab.focused_with_kb_focus = tab(t.panel, t.text, t.accent);
    d.tab.inactive_with_kb_focus = tab(t.chrome, t.text, t.accent);
    d.tab.hline_below_active_tab_name = false;
    d.tab.spacing = 4.0;
    d.tab.tab_body.bg_fill = t.panel;
    d.tab.tab_body.stroke = if hc {
        Stroke::new(2.0, t.hairline)
    } else {
        Stroke::NONE
    };
    d.tab.tab_body.corner_radius = CornerRadius::ZERO;
    d.tab.tab_body.inner_margin = egui::Margin::same(12);
    d.separator.width = 1.0;
    // egui_dock keeps every separator this far from the ends of its split, every frame (the
    // default, 175 pt, pushed a 300 pt stack of two groups to an even split and undid the
    // fitting of `layout::fit_groups`). A group is never squeezed below its strip and a row.
    d.separator.extra = 56.0;
    // egui_dock's own grab zone is only the line: its zone is the same on both sides, and below
    // the line it covered the top of the tab strip of the group there, so a press on a title
    // dragged the separator and the tab at once. `layout::separator_grab_zones` widens the zone
    // above the line only (into the empty margin under the upper group's body). A faint line at
    // rest shows where to grab.
    d.separator.extra_interact_width = 0.0;
    d.separator.color_idle = t.hairline;
    d.separator.color_hovered = t.text_dim;
    d.separator.color_dragged = t.accent;
    d.buttons.close_tab_color = t.text_dim;
    d.buttons.close_tab_active_color = t.text;
    d.buttons.collapse_tabs_color = t.text_dim;
    d.buttons.collapse_tabs_active_color = t.text;
    d.overlay.selection_color = t.accent.gamma_multiply(0.25);
    d
}

/// The scroll bars of the dock's group bodies and the tool column: thin and floating like
/// everywhere else, but the handle stays faintly visible at rest, so a body with more content
/// than room says so instead of looking cut off.
pub fn dock_scroll_style() -> egui::style::ScrollStyle {
    let mut s = egui::style::ScrollStyle::floating();
    s.dormant_handle_opacity = 0.55;
    s.dormant_background_opacity = 0.0;
    s.floating_allocated_width = 0.0;
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The look is one global; tests that change it must not run at the same time.
    static LOOK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    pub(super) fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
        LOOK.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The dock's separators are easy to grab (at least 6 pt) and show a faint line at rest.
    #[test]
    fn dock_separators_have_a_wide_grab_zone_and_show_at_rest() {
        let _look = one_at_a_time();
        apply(&Context::default(), Mode::Dark);
        let d = dock_style(&egui::Style::default());
        let above = crate::layout::grab_above(&d);
        assert!(d.separator.width + d.separator.extra_interact_width + above >= 6.0);
        assert_ne!(d.separator.color_idle, tokens().chrome, "visible at rest");
    }

    #[test]
    fn text_is_white_on_dark_and_black_on_light() {
        let _look = one_at_a_time();
        assert_eq!(text_on(Color32::BLACK), Color32::WHITE);
        assert_eq!(text_on(Color32::WHITE), Color32::BLACK);
        apply(&Context::default(), Mode::Dark);
        assert_eq!(text_on(selection()), Color32::WHITE);
        assert_eq!(text_on(Color32::from_rgb(0x1E, 0x20, 0x24)), Color32::WHITE);
        assert_eq!(text_on(Color32::from_rgb(0xF0, 0xC0, 0x40)), Color32::BLACK);
        assert_eq!(text_on(Color32::from_rgb(0xD0, 0xD0, 0xD0)), Color32::BLACK);
    }

    /// Every look that can be drawn: each pack in each mode (high contrast is one look, so it
    /// is listed once).
    const LOOKS: [(Look, Mode); 7] = [
        (Look::Frost, Mode::Dark),
        (Look::Frost, Mode::Light),
        (Look::Navy, Mode::Dark),
        (Look::Navy, Mode::Light),
        (Look::Rose, Mode::Dark),
        (Look::Rose, Mode::Light),
        (Look::Frost, Mode::HighContrast),
    ];

    /// Selected text in a field (the whole layer name when its rename field opens) shows: the
    /// highlight laid over the field's fill differs from it, and the text stays readable on
    /// it, in every look.
    #[test]
    fn selected_text_in_a_field_shows_in_every_look() {
        let over = |top: Color32, under: Color32| {
            let a = f32::from(top.a()) / 255.0;
            let mix = |t: u8, u: u8| (f32::from(t) + f32::from(u) * (1.0 - a)).round() as u8;
            Color32::from_rgb(
                mix(top.r(), under.r()),
                mix(top.g(), under.g()),
                mix(top.b(), under.b()),
            )
        };
        for (pack, mode) in LOOKS {
            let t = Tokens::pack(pack, mode);
            let shown = over(field_selection_of(&t, mode), t.input);
            let seen = contrast(shown, t.input);
            assert!(
                seen >= 1.25,
                "{pack:?} {mode:?}: highlight on the field {seen}"
            );
            let read = contrast(t.text, shown);
            assert!(
                read >= 4.5,
                "{pack:?} {mode:?}: text on the highlight {read}"
            );
        }
    }

    /// The area round the page is a neutral grey in every pack and mode, so it does not bias
    /// colour judgement.
    #[test]
    fn the_canvas_ground_is_neutral_grey_in_every_look() {
        for look in Look::ALL {
            for mode in [Mode::Dark, Mode::Light, Mode::HighContrast] {
                let t = Tokens::pack(look, mode);
                for c in [t.canvas, t.canvas_top] {
                    assert!(
                        c.r().abs_diff(c.g()) <= 1 && c.g().abs_diff(c.b()) <= 1,
                        "{look:?} {mode:?}: ground {c:?} is tinted"
                    );
                }
            }
        }
    }

    /// In the light looks a white page stands out from the workspace ground: every channel of
    /// both ends of the ground is at least 25 levels below white.
    #[test]
    fn a_white_page_stands_out_from_the_light_grounds() {
        for look in Look::ALL {
            let t = Tokens::pack(look, Mode::Light);
            for c in [t.canvas, t.canvas_top] {
                let low = c.r().max(c.g()).max(c.b());
                assert!(255 - low >= 25, "{look:?}: ground {c:?} too close to white");
            }
        }
    }

    /// The ring round the fill/stroke markers of the Colour panel stands out from the panel in
    /// every look, so a black swatch never melts into a navy background.
    #[test]
    fn fill_and_stroke_markers_keep_a_ring_against_the_panel() {
        let _look = one_at_a_time();
        for (pack, mode) in LOOKS {
            let t = Tokens::pack(pack, mode);
            let c = contrast(crate::colorui::marker_edge(&t), t.panel);
            assert!(c >= 3.0, "{pack:?} {mode:?} marker ring on the panel: {c}");
        }
    }

    /// The Navy and Rose packs in both modes (and every other look where the rule holds):
    /// floating cards keep a visible edge over both ends of the canvas gradient, the primary
    /// button's three states differ from each other and keep their words readable, and text,
    /// marks and focus stay readable on the hover fill and on fields, where the general test
    /// does not look.
    #[test]
    fn navy_and_rose_cards_states_and_marks_hold_their_contrast() {
        let _look = one_at_a_time();
        for (pack, mode) in LOOKS {
            let t = Tokens::pack(pack, mode);
            if mode != Mode::HighContrast {
                let floor = if pack == Look::Frost { 1.0 } else { 1.6 };
                for (name, ground) in [("canvas", t.canvas), ("canvas top", t.canvas_top)] {
                    assert!(
                        contrast(t.card_edge, ground) >= floor,
                        "{pack:?} {mode:?} card edge on {name}: {}",
                        contrast(t.card_edge, ground)
                    );
                }
            }
            if t.accent_2 != t.accent {
                let rest = primary_gradient(&t, PrimaryState::Rest);
                let hover = primary_gradient(&t, PrimaryState::Hovered);
                let pressed = primary_gradient(&t, PrimaryState::Pressed);
                assert!(
                    contrast(hover.1, rest.1) >= 1.2,
                    "{pack:?} {mode:?} hover shows: {}",
                    contrast(hover.1, rest.1)
                );
                assert!(
                    contrast(pressed.0, rest.0) >= 1.2,
                    "{pack:?} {mode:?} press shows"
                );
                for c in [rest.0, rest.1, hover.0, hover.1, pressed.0, pressed.1] {
                    assert!(
                        contrast(t.on_accent, c) >= 4.5,
                        "{pack:?} {mode:?} button words on {c:?}"
                    );
                }
            }
            for (name, bg) in [("hover", t.hover), ("input", t.input), ("raised", t.raised)] {
                assert!(
                    contrast(t.text_dim, bg) >= 4.5,
                    "{pack:?} {mode:?} dim on {name}"
                );
                assert!(
                    contrast(t.danger, bg) >= 4.5,
                    "{pack:?} {mode:?} danger on {name}"
                );
                assert!(
                    contrast(t.warning, bg) >= 4.5,
                    "{pack:?} {mode:?} warning on {name}"
                );
                assert!(
                    contrast(t.accent, bg) >= 3.0,
                    "{pack:?} {mode:?} accent on {name}"
                );
                assert!(
                    contrast(t.focus, bg) >= 3.0,
                    "{pack:?} {mode:?} focus on {name}"
                );
            }
            assert!(
                contrast(t.text_disabled, t.raised) >= 2.0,
                "{pack:?} {mode:?} disabled on a button"
            );
            // A focus ring on a card over the canvas.
            for ground in [t.canvas, t.canvas_top] {
                assert!(
                    contrast(t.focus, ground) >= 3.0,
                    "{pack:?} {mode:?} focus on the canvas"
                );
            }
        }
        // The lines of a channel curve show on the well of every look (graphics: 3:1).
        for (pack, mode) in LOOKS {
            apply_look(&Context::default(), pack, mode);
            let well = tokens().well;
            for ink in channel_inks() {
                assert!(
                    contrast(ink, well) >= 3.0,
                    "{pack:?} {mode:?} curve ink {ink:?} on the well: {}",
                    contrast(ink, well)
                );
            }
        }
        apply(&Context::default(), Mode::Dark);
    }

    /// A gradient primary button is lit from above in every pack and mode (the lighter end on
    /// top, so it never reads as pressed at rest), a little lighter under the pointer, and
    /// clearly darker when pressed; its words stay readable in every state.
    #[test]
    fn gradient_buttons_are_lit_from_above_and_step_down_when_pressed() {
        let mean = |(a, b): (Color32, Color32)| (luminance(a) + luminance(b)) / 2.0;
        let mut seen = 0;
        for (pack, mode) in LOOKS {
            let t = Tokens::pack(pack, mode);
            if t.accent_2 == t.accent {
                continue;
            }
            seen += 1;
            let rest = primary_gradient(&t, PrimaryState::Rest);
            let hover = primary_gradient(&t, PrimaryState::Hovered);
            let pressed = primary_gradient(&t, PrimaryState::Pressed);
            assert!(
                luminance(rest.0) > luminance(rest.1),
                "{pack:?} {mode:?}: the top {:?} must be lighter than the bottom {:?}",
                rest.0,
                rest.1
            );
            assert!(mean(hover) > mean(rest), "{pack:?} {mode:?}: hover lighter");
            assert!(
                mean(pressed) < mean(rest),
                "{pack:?} {mode:?}: pressed darker"
            );
            assert!(
                luminance(pressed.0) < luminance(rest.1),
                "{pack:?} {mode:?}: pressed below the darkest rest colour"
            );
            assert!(
                contrast(pressed.0, hover.0) >= 1.4,
                "{pack:?} {mode:?}: pressed vs hover {}",
                contrast(pressed.0, hover.0)
            );
            for c in [pressed.0, pressed.1] {
                assert!(
                    contrast(t.on_accent, c) >= 4.5,
                    "{pack:?} {mode:?} pressed words"
                );
            }
        }
        assert_eq!(seen, 4, "Navy and Rose in both modes have gradient buttons");
    }

    /// A chosen row in Rose dark stands out from the panel at least as well as in Frost and
    /// Navy (it was 1.13:1).
    #[test]
    fn the_rose_dark_selection_comes_forward_from_the_panel() {
        let t = Tokens::pack(Look::Rose, Mode::Dark);
        assert!(
            contrast(t.selection, t.panel) >= 1.2,
            "{}",
            contrast(t.selection, t.panel)
        );
        assert!(
            luminance(t.pearl) > luminance(t.raised),
            "the pearl edge shows on a button"
        );
    }

    /// The colourfulness of a colour: its largest channel minus its smallest.
    fn chroma(c: Color32) -> u8 {
        c.r().max(c.g()).max(c.b()) - c.r().min(c.g()).min(c.b())
    }

    /// Which channel is the largest (0 red, 1 green, 2 blue).
    fn dominant(c: Color32) -> usize {
        let v = [c.r(), c.g(), c.b()];
        (0..3).max_by_key(|&i| v[i]).unwrap_or(0)
    }

    #[test]
    fn every_look_has_readable_text_and_the_choice_resolves() {
        let _look = one_at_a_time();
        for (pack, look) in LOOKS {
            let ctx = Context::default();
            apply_look(&ctx, pack, look);
            assert_eq!(super::look(), pack);
            assert_eq!(mode(), look);
            assert_eq!(tokens(), Tokens::pack(pack, look));
            let v = ctx.global_style().visuals.clone();
            let text = v
                .override_text_color
                .unwrap_or(v.widgets.noninteractive.fg_stroke.color);
            let need = if look == Mode::HighContrast { 7.0 } else { 4.5 };
            assert!(
                contrast(text, v.panel_fill) > need,
                "{pack:?} {look:?} text on panel"
            );
            assert!(
                contrast(text, v.widgets.inactive.bg_fill) > 4.5,
                "{pack:?} {look:?} text on buttons"
            );
            assert!(
                contrast(v.selection.bg_fill, v.selection.stroke.color) > 7.0,
                "{pack:?} {look:?} selection"
            );
            // The design tokens.
            let t = Tokens::pack(pack, look);
            let strong = if look == Mode::HighContrast {
                15.0
            } else {
                7.0
            };
            for (name, bg) in [
                ("chrome", t.chrome),
                ("panel", t.panel),
                ("raised", t.raised),
                ("input", t.input),
                ("hover", t.hover),
                ("well", t.well),
            ] {
                assert!(
                    contrast(t.text, bg) >= strong,
                    "{pack:?} {look:?} text on {name}"
                );
                assert!(
                    contrast(t.text_dim, bg) >= 4.5,
                    "{pack:?} {look:?} dim on {name}"
                );
                assert!(
                    contrast(t.danger, bg) >= 4.5,
                    "{pack:?} {look:?} danger on {name}"
                );
                assert!(
                    contrast(t.warning, bg) >= 4.5,
                    "{pack:?} {look:?} warning on {name}"
                );
            }
            assert!(
                contrast(t.text, t.selection) >= 7.0,
                "{pack:?} {look:?} selection text"
            );
            // Placeholders stay readable; field edges are visible, quieter than text, and the
            // edge under the pointer is a step brighter.
            for (name, bg) in [("chrome", t.chrome), ("panel", t.panel), ("input", t.input)] {
                assert!(
                    contrast(t.text_faint, bg) >= 4.5,
                    "{pack:?} {look:?} faint on {name}"
                );
            }
            assert!(contrast(t.text_faint, t.input) < contrast(t.text, t.input));
            for bg in [t.chrome, t.panel] {
                assert!(
                    contrast(t.field_edge, bg) > 1.3,
                    "{pack:?} {look:?} field edge"
                );
                assert!(
                    contrast(t.field_edge_hover, bg) >= contrast(t.field_edge, bg),
                    "{pack:?} {look:?} field edge hover"
                );
            }
            assert!(
                contrast(t.on_accent, t.accent) >= 4.5,
                "{pack:?} {look:?} on accent"
            );
            // An "on" switch must stand out from where it sits (WCAG 1.4.11, 3:1).
            for bg in [t.chrome, t.panel] {
                assert!(contrast(t.accent, bg) >= 3.0, "{pack:?} {look:?} accent");
            }
            // Disabled text is quieter than text but still there.
            assert!(contrast(t.text_disabled, t.chrome) < contrast(t.text, t.chrome));
            assert!(
                contrast(t.text_disabled, t.chrome) >= 2.0,
                "{pack:?} {look:?} disabled"
            );
            // Hairlines are visible lines, quieter than text.
            assert!(
                contrast(t.hairline, t.panel) > 1.1,
                "{pack:?} {look:?} hairline"
            );
            assert!(
                contrast(t.well_grid, t.well) > 1.1,
                "{pack:?} {look:?} well grid"
            );
            assert!(
                contrast(t.well_grid, t.well) < 4.0,
                "{pack:?} {look:?} well grid calm"
            );
            // The selection is the raised fill (never coloured): it comes forward from the
            // panel, and the accent mark beside it says which one is chosen. In Frost it is a
            // cool grey; in Navy and Rose it may carry the hue of the ground itself, but never
            // more of it than the panel plus a little, and never another hue (green, orange ...).
            let s = t.selection;
            match pack {
                Look::Frost => assert!(
                    s.r().abs_diff(s.b()) < 24 && s.g().abs_diff(s.b()) < 24,
                    "{pack:?} {look:?} selection neutral"
                ),
                Look::Navy | Look::Rose => {
                    assert!(
                        chroma(s) <= chroma(t.panel).saturating_add(16),
                        "{pack:?} {look:?} selection no more coloured than the panel"
                    );
                    if chroma(s) > 8 {
                        assert_eq!(dominant(s), dominant(t.panel), "{pack:?} {look:?} hue");
                    }
                }
            }
            // The ends of the primary button's gradient both carry its words, and the text on
            // the empty workspace stays strong on both ends of the canvas ground.
            assert!(
                contrast(t.on_accent, t.accent_2) >= 4.5,
                "{pack:?} {look:?} on accent at the gradient end"
            );
            for (name, bg) in [("canvas", t.canvas), ("canvas top", t.canvas_top)] {
                assert!(
                    contrast(t.text, bg) >= 7.0,
                    "{pack:?} {look:?} text on {name}"
                );
                assert!(
                    contrast(t.text_dim, bg) >= 4.5,
                    "{pack:?} {look:?} dim on {name}"
                );
            }
            assert_eq!(t.canvas_top, t.canvas, "{pack:?} {look:?}: flat ground");
            if pack == Look::Frost {
                assert_eq!(t.accent_2, t.accent, "Frost's primary button is flat");
            }
            if look != Mode::HighContrast {
                assert_eq!(s, t.raised, "{pack:?} {look:?} selection = raised");
                // Surfaces get lighter as they come forward (lighter = closer in the dark look,
                // whiter in the light one).
                let order = [t.input, t.panel, t.raised];
                if look == Mode::Dark {
                    assert!(order.windows(2).all(|w| luminance(w[0]) < luminance(w[1])));
                    assert!(
                        luminance(t.hover) > luminance(t.raised),
                        "{pack:?} {look:?} hover"
                    );
                } else {
                    assert!(luminance(t.input) < luminance(t.panel));
                    assert!(luminance(t.panel) < luminance(t.raised));
                }
                // The pearl edge shows a raised control against the panel.
                assert!(contrast(t.pearl, t.panel) > 1.2, "{pack:?} {look:?} pearl");
                // A floating card's edge shows it against the canvas at least as well as the
                // pearl edge does, and clearly in Frost dark (its canvas is nearly the panel).
                for ground in [t.canvas, t.canvas_top] {
                    assert!(
                        contrast(t.card_edge, ground) >= contrast(t.pearl, ground) - 0.01,
                        "{pack:?} {look:?} card edge"
                    );
                }
                if (pack, look) == (Look::Frost, Mode::Dark) {
                    assert!(
                        contrast(t.card_edge, t.canvas) >= 2.0,
                        "Frost dark card edge"
                    );
                    assert!(t.card_shadow.a() >= 140, "Frost dark card shadow");
                }
                // The brightness order is the same as Frost's in the same mode.
                assert_eq!(
                    luminance(t.text) > luminance(t.panel),
                    look == Mode::Dark,
                    "{pack:?} {look:?} text brighter than the panel only in the dark mode"
                );
                assert!(
                    contrast(t.accent, t.raised) >= 3.0,
                    "{pack:?} {look:?} mark on selection"
                );
            }
            // The keyboard focus ring stands out (3:1) from everything it may sit on; high
            // contrast uses yellow.
            for bg in [t.chrome, t.panel, t.raised, t.input] {
                assert!(contrast(t.focus, bg) >= 3.0, "{pack:?} {look:?} focus");
            }
            if look == Mode::HighContrast {
                assert!(t.focus.r() > 200 && t.focus.g() > 180 && t.focus.b() < 80);
            }
            // The egui style is made from the tokens.
            assert_eq!(v.panel_fill, t.chrome);
            assert_eq!(v.window_fill, t.panel);
            // A press is a well with the pearl edge, never the accent: the accent ring is
            // for the keyboard (focusring.rs).
            assert_ne!(
                v.widgets.active.bg_stroke.color, t.accent,
                "{pack:?} {look:?} pressed"
            );
            assert_ne!(
                v.widgets.active.bg_fill, t.accent,
                "{pack:?} {look:?} pressed"
            );
            assert_eq!(v.disabled_alpha, DISABLED_ALPHA);
            let body = ctx.global_style().text_styles[&TextStyle::Body].size;
            assert_eq!(body, TEXT_BODY);
        }
        // High contrast is one look, whatever the pack.
        for pack in Look::ALL {
            assert_eq!(
                Tokens::pack(pack, Mode::HighContrast),
                Tokens::pack(Look::Frost, Mode::HighContrast),
                "{pack:?} high contrast"
            );
        }
        // `apply` is the Frost pack (tests elsewhere use it), and the Frost tokens are `of`.
        apply(&Context::default(), Mode::Dark);
        assert_eq!(super::look(), Look::Frost);
        for m in [Mode::Dark, Mode::Light, Mode::HighContrast] {
            assert_eq!(Tokens::of(m), Tokens::pack(Look::Frost, m));
        }
        // The two packs really differ where they are meant to.
        for m in [Mode::Dark, Mode::Light] {
            let (f, n) = (Tokens::pack(Look::Frost, m), Tokens::pack(Look::Navy, m));
            assert_ne!(f.panel, n.panel);
            assert_eq!(n.canvas_top, n.canvas, "Navy's ground is flat and neutral");
            assert_ne!(n.accent_2, n.accent, "Navy's primary button is a gradient");
            assert_eq!(f.accent, n.accent, "the brand green stays the accent");
            // Rose: its own surfaces and accent, a gradient ground and button.
            let r = Tokens::pack(Look::Rose, m);
            assert_ne!(r.panel, f.panel);
            assert_ne!(r.panel, n.panel);
            assert_ne!(r.accent, f.accent, "Rose has its own accent");
            assert_eq!(r.canvas_top, r.canvas, "Rose's ground is flat and neutral");
            assert_ne!(r.accent_2, r.accent, "Rose's primary button is a gradient");
            // The accent is a rose: red is its largest channel and blue beats green.
            assert!(
                r.accent.r() > r.accent.b() && r.accent.b() > r.accent.g(),
                "Rose accent {:?}",
                r.accent
            );
        }
        for l in Look::ALL {
            assert_eq!(Look::parse(l.key()), Some(l));
        }
        assert_eq!(Look::default(), Look::Frost);
        apply(&Context::default(), Mode::HighContrast);
        assert_eq!(gray(100), Color32::WHITE);
        apply(&Context::default(), Mode::Light);
        assert_eq!(gray(225), Color32::from_gray(30));
        assert_eq!(
            adapt(Color32::from_rgb(10, 200, 30)),
            Color32::from_rgb(10, 200, 30)
        );
        apply(&Context::default(), Mode::Dark);
        assert_eq!(gray(225), Color32::from_gray(225));
        assert_eq!(
            ThemeChoice::System.resolve(Some(egui::Theme::Light)),
            Mode::Light
        );
        assert_eq!(ThemeChoice::System.resolve(None), Mode::Dark);
        assert_eq!(
            ThemeChoice::Dark.resolve(Some(egui::Theme::Light)),
            Mode::Dark
        );
        assert_eq!(ThemeChoice::HighContrast.resolve(None), Mode::HighContrast);
    }

    #[test]
    fn highlighted_things_are_easy_to_read() {
        let _look = one_at_a_time();
        // 4.5:1 is the usual minimum for text; the selection must be well above it.
        apply(&Context::default(), Mode::Dark);
        assert!(contrast(selection(), Color32::WHITE) > 7.0);
        assert!((contrast(Color32::BLACK, Color32::WHITE) - 21.0).abs() < 0.01);
        assert!((contrast(Color32::WHITE, Color32::WHITE) - 1.0).abs() < 1e-4);
        let ctx = Context::default();
        apply(&ctx, Mode::Dark);
        let v = ctx.global_style().visuals.clone();
        assert!(contrast(v.selection.bg_fill, v.selection.stroke.color) > 7.0);
        assert!(contrast(v.widgets.active.bg_fill, v.widgets.active.fg_stroke.color) > 4.5);
        // The chrome stays neutral (a cool grey): the selection is the raised fill.
        let c = v.selection.bg_fill;
        assert!(
            c.r().abs_diff(c.b()) < 24 && c.g().abs_diff(c.b()) < 24,
            "{c:?}"
        );
        assert_eq!(c, v.widgets.inactive.bg_fill);
    }
}

/// Gives a button that has only a picture a name for screen readers (and returns it).
pub fn named(response: egui::Response, name: &str) -> egui::Response {
    let enabled = response.enabled();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, name));
    response
}

/// Gives a control that sits next to a text label (a slider, number field, drop-down, text box,
/// check box) that label as its name for screen readers, keeping its role and value.
pub fn label_as(response: egui::Response, name: &str) -> egui::Response {
    response.ctx.accesskit_node_builder(response.id, |node| {
        node.set_label(name);
    });
    response
}

/// `response.named("Width")`: the same as `label_as`, as a method so it can end a chain.
pub trait Named: Sized {
    fn named(self, name: &str) -> Self;
}

impl Named for egui::Response {
    fn named(self, name: &str) -> Self {
        label_as(self, name)
    }
}

impl<R> Named for egui::InnerResponse<R> {
    fn named(self, name: &str) -> Self {
        label_as(self.response.clone(), name);
        self
    }
}

/// A section heading inside a dialog or panel: a hairline above, then the title in the dim
/// 11 px Medium weight. Replaces boxes around groups of controls.
pub fn section_head(ui: &mut egui::Ui, title: &str) {
    let t = tokens();
    ui.add_space(6.0);
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 0.0, t.hairline);
    ui.add_space(4.0);
    let medium = if crate::uifont::is_bound(ui.ctx()) {
        FontFamily::Name(crate::uifont::MEDIUM.into())
    } else {
        FontFamily::Proportional
    };
    ui.label(
        egui::RichText::new(title)
            .font(FontId::new(TEXT_SMALL, medium))
            .color(t.text_dim),
    );
    ui.add_space(2.0);
}

/// Width of a field's edge: 1 pt, 2 pt in high contrast.
fn field_line() -> f32 {
    if mode() == Mode::HighContrast {
        2.0
    } else {
        1.0
    }
}

/// The highlight of selected text inside a field: a tint of the accent, because the raised
/// selection fill is too close to a well to be seen.
pub fn field_selection() -> Color32 {
    field_selection_of(&tokens(), mode())
}

/// `field_selection` for a given look.
fn field_selection_of(t: &Tokens, mode: Mode) -> Color32 {
    match mode {
        Mode::HighContrast => rgb(0x4A4A4A),
        _ => t.accent.gamma_multiply(0.38),
    }
}

/// Width of the accent edge of a field that takes the typing (or is being dragged).
pub const FIELD_FOCUS_EDGE: f32 = 1.5;

/// Runs `add` with the look of fields: the `input` fill and a `field_edge` border at rest, a
/// brighter edge on hover, the accent edge while dragged. Use `field` for one widget; this is
/// for fields drawn with `.show(ui)` (then call `field_focus_edge` with the response).
pub fn with_field_look<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let t = tokens();
    let line = field_line();
    ui.scope(|ui| {
        let w = &mut ui.visuals_mut().widgets;
        for (v, edge) in [
            (&mut w.inactive, Stroke::new(line, t.field_edge)),
            (&mut w.hovered, Stroke::new(line, t.field_edge_hover)),
            (&mut w.active, Stroke::new(FIELD_FOCUS_EDGE, t.accent)),
        ] {
            v.bg_fill = t.input;
            v.weak_bg_fill = t.input;
            v.bg_stroke = edge;
        }
        w.active.fg_stroke = w.inactive.fg_stroke;
        ui.visuals_mut().selection.bg_fill = field_selection();
        add(ui)
    })
    .inner
}

/// The accent edge over a field that has the keyboard (egui draws a focused text field with the
/// selection's text colour as its edge; this paints the accent over it).
pub fn field_focus_edge(ui: &egui::Ui, response: &egui::Response) {
    if response.has_focus() && response.enabled() {
        ui.painter().rect_stroke(
            response.rect,
            CornerRadius::same(RADIUS),
            Stroke::new(FIELD_FOCUS_EDGE, tokens().accent),
            egui::StrokeKind::Inside,
        );
    }
}

/// Adds a text or number field (`TextEdit`, `DragValue`) with the field look: a field reads as
/// a field (not as a button), and while you type in it, it has an accent edge.
pub fn field(ui: &mut egui::Ui, widget: impl egui::Widget) -> egui::Response {
    let r = with_field_look(ui, |ui| ui.add(widget));
    field_focus_edge(ui, &r);
    r
}

/// `field` that can be greyed out (like `ui.add_enabled`).
pub fn field_enabled(
    ui: &mut egui::Ui,
    enabled: bool,
    widget: impl egui::Widget,
) -> egui::Response {
    let r = with_field_look(ui, |ui| ui.add_enabled(enabled, widget));
    field_focus_edge(ui, &r);
    r
}

/// `ui.add_field(..)` and `ui.add_field_enabled(..)`: the ordinary
/// `add` calls for text and number fields, with the field look.
pub trait FieldExt {
    /// `ui.add` for a field.
    fn add_field(&mut self, widget: impl egui::Widget) -> egui::Response;
    /// `ui.add_enabled` for a field.
    fn add_field_enabled(&mut self, enabled: bool, widget: impl egui::Widget) -> egui::Response;
}

impl FieldExt for egui::Ui {
    fn add_field(&mut self, widget: impl egui::Widget) -> egui::Response {
        field(self, widget)
    }
    fn add_field_enabled(&mut self, enabled: bool, widget: impl egui::Widget) -> egui::Response {
        field_enabled(self, enabled, widget)
    }
}

/// A small dim caption beside a control ("for new text").
pub fn caption(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.label(
        egui::RichText::new(text)
            .size(TEXT_SMALL)
            .color(tokens().text_dim),
    )
}

/// One field made of several controls (a number and a drop-down chevron): the field look round
/// all of them, and the controls inside drawn without their own frames.
pub fn combo_field<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let t = tokens();
    let id = ui.next_auto_id().with("combo_field");
    let focused: bool = ui.data(|d| d.get_temp(id).unwrap_or(false));
    let edge = if focused {
        Stroke::new(FIELD_FOCUS_EDGE, t.accent)
    } else {
        Stroke::new(field_line(), t.field_edge)
    };
    let shown = egui::Frame::new()
        .fill(t.input)
        .stroke(edge)
        .corner_radius(CornerRadius::same(RADIUS))
        .inner_margin(egui::Margin::symmetric(2, 0))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            // The controls inside fill the frame: one control high together with its edge.
            ui.spacing_mut().interact_size.y = CONTROL - 2.0;
            ui.spacing_mut().button_padding.y = 1.0;
            let w = &mut ui.visuals_mut().widgets;
            for v in [&mut w.inactive, &mut w.active, &mut w.open] {
                v.bg_fill = Color32::TRANSPARENT;
                v.weak_bg_fill = Color32::TRANSPARENT;
                v.bg_stroke = Stroke::NONE;
            }
            w.hovered.bg_stroke = Stroke::NONE;
            ui.horizontal(add).inner
        });
    // The edge turns to the accent while a control inside it takes the typing.
    let inside = ui.ctx().memory(|m| m.focused()).is_some_and(|f| {
        ui.ctx()
            .read_response(f)
            .is_some_and(|r| shown.response.rect.contains_rect(r.rect))
    });
    ui.data_mut(|d| d.insert_temp(id, inside));
    shown.inner
}

/// The button that completes a dialog (Create, Export): the brand green with its own text
/// colour (in Navy and Rose a vertical gradient from `accent_2` to `accent` with a faint light line along
/// the top). One per window at most; every other button stays quiet.
pub fn primary_button(text: &str) -> PrimaryButton {
    PrimaryButton {
        text: text.to_string(),
        min_size: egui::vec2(88.0, CONTROL),
        radius: None,
    }
}

/// What `primary_button` gives: an ordinary egui button (so screen readers and tests see a
/// button with its label) whose fill is painted here.
#[must_use = "add it with `ui.add`"]
pub struct PrimaryButton {
    text: String,
    min_size: egui::Vec2,
    radius: Option<CornerRadius>,
}

impl PrimaryButton {
    pub fn min_size(mut self, size: egui::Vec2) -> Self {
        self.min_size = size;
        self
    }

    pub fn corner_radius(mut self, radius: impl Into<CornerRadius>) -> Self {
        self.radius = Some(radius.into());
        self
    }
}

impl egui::Widget for PrimaryButton {
    fn ui(self, ui: &mut egui::Ui) -> egui::Response {
        let t = tokens();
        let gradient = t.accent_2 != t.accent;
        let mut button = egui::Button::new(egui::RichText::new(self.text).color(t.on_accent))
            .fill(if gradient {
                Color32::TRANSPARENT
            } else {
                t.accent
            })
            .min_size(self.min_size);
        if let Some(r) = self.radius {
            button = button.corner_radius(r);
        }
        if !gradient {
            return ui.add(button);
        }
        // A place for the gradient under the button's own frame and words.
        let slot = ui.painter().add(egui::Shape::Noop);
        let response = ui.add(button);
        if ui.is_rect_visible(response.rect) {
            let radius = self
                .radius
                .unwrap_or(ui.visuals().widgets.inactive.corner_radius);
            let state = if response.is_pointer_button_down_on() {
                PrimaryState::Pressed
            } else if response.hovered() {
                PrimaryState::Hovered
            } else {
                PrimaryState::Rest
            };
            let (top, bottom) = primary_gradient(&t, state);
            let rect = response.rect;
            let mesh = gradient_mesh(ui.ctx().pixels_per_point(), rect, radius, top, bottom);
            ui.painter().set(slot, egui::Shape::mesh(mesh));
            let inset = f32::from(radius.nw.max(radius.ne)).max(2.0);
            ui.painter().line_segment(
                [
                    egui::pos2(rect.left() + inset, rect.top() + 0.5),
                    egui::pos2(rect.right() - inset, rect.top() + 0.5),
                ],
                Stroke::new(1.0, Color32::from_white_alpha(56)),
            );
        }
        response
    }
}

/// The state a gradient primary button is drawn in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum PrimaryState {
    Rest,
    Hovered,
    Pressed,
}

/// The top and bottom of a gradient primary button in `state`. Every pack has the lighter end
/// in `accent_2`, so at rest the button is lit from above (`accent_2` to `accent`); under the
/// pointer the bottom lifts most of the way to `accent_2` (with 0.35 the change was 1.1:1 and
/// hard to see in Navy light), so the button gets a little lighter; pressed it is flat and
/// darker than `accent` (`PRESS_DARKEN` towards black), so a press reads as pushed in.
pub(crate) fn primary_gradient(t: &Tokens, state: PrimaryState) -> (Color32, Color32) {
    match state {
        PrimaryState::Rest => (t.accent_2, t.accent),
        PrimaryState::Hovered => (t.accent_2, mix(t.accent, t.accent_2, 0.75)),
        PrimaryState::Pressed => {
            let down = mix(t.accent, Color32::BLACK, PRESS_DARKEN);
            (down, down)
        }
    }
}

/// How far a pressed gradient button moves from `accent` towards black.
const PRESS_DARKEN: f32 = 0.15;

/// `a` moved towards `b` by `k` (0..1), per channel.
pub(crate) fn mix(a: Color32, b: Color32, k: f32) -> Color32 {
    let l = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * k).round() as u8;
    Color32::from_rgba_premultiplied(
        l(a.r(), b.r()),
        l(a.g(), b.g()),
        l(a.b(), b.b()),
        l(a.a(), b.a()),
    )
}

/// A rounded rectangle filled from `top` to `bottom`, with egui's own smooth edge: the
/// rectangle is tessellated in white and every vertex then takes the colour of its height (the
/// edge vertices keep their fade).
fn gradient_mesh(
    pixels_per_point: f32,
    rect: egui::Rect,
    radius: CornerRadius,
    top: Color32,
    bottom: Color32,
) -> egui::Mesh {
    let mut tessellator = egui::epaint::Tessellator::new(
        pixels_per_point,
        egui::epaint::TessellationOptions::default(),
        [1, 1],
        Vec::new(),
    );
    let mut mesh = egui::Mesh::default();
    tessellator.tessellate_shape(
        egui::Shape::Rect(egui::epaint::RectShape::filled(
            rect,
            radius,
            Color32::WHITE,
        )),
        &mut mesh,
    );
    let h = rect.height().max(1.0);
    for v in &mut mesh.vertices {
        let k = ((v.pos.y - rect.top()) / h).clamp(0.0, 1.0);
        v.color = mix(top, bottom, k).linear_multiply(f32::from(v.color.a()) / 255.0);
    }
    mesh
}

/// A switch like the ones on phones: a pill with a round knob that slides, in the brand green
/// when on (the one place the accent fills something). Returns the response; `on` is changed by
/// a click. Greyed and unclickable when the `ui` is disabled.
pub fn toggle_switch(ui: &mut egui::Ui, on: &mut bool) -> egui::Response {
    let size = egui::vec2(32.0, 18.0);
    let enabled = ui.is_enabled();
    let (rect, mut response) = ui.allocate_exact_size(size, egui::Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response
        .widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, enabled, *on, ""));
    let k = ui.ctx().animate_bool_responsive(response.id, *on);
    let tk = tokens();
    let mix = |a: Color32, b: Color32| {
        let l = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * k).round() as u8;
        Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
    };
    let radius = rect.height() / 2.0;
    let painter = ui.painter();
    let (track, knob) = if enabled {
        (mix(tk.input, tk.accent), mix(tk.text_dim, tk.on_accent))
    } else {
        (tk.raised, tk.text_disabled)
    };
    painter.rect_filled(rect, radius, track);
    if !*on || !enabled {
        let edge = if response.hovered() && enabled {
            tk.text_dim
        } else {
            tk.hairline
        };
        painter.rect_stroke(
            rect,
            radius,
            Stroke::new(1.0, edge),
            egui::StrokeKind::Inside,
        );
    }
    // The keyboard's focus ring follows the pill (focusring.rs paints it).
    crate::focusring::set_shape(ui.ctx(), response.id, rect, radius);
    let knob_r = radius - 4.0;
    let knob_x = egui::lerp((rect.left() + radius)..=(rect.right() - radius), k);
    let centre = egui::pos2(knob_x, rect.center().y);
    // On the green the knob is white (dark look) or the token colour; off it is the dim grey.
    let knob = if enabled && *on && mode() != Mode::Light {
        mix(tk.text_dim, Color32::WHITE)
    } else {
        knob
    };
    painter.circle_filled(
        centre,
        knob_r + if response.hovered() { 0.5 } else { 0.0 },
        knob,
    );
    response
}

#[cfg(test)]
mod toggle_tests {
    use super::*;

    /// Runs the switch through the frames of a click and returns its value afterwards.
    fn click(start: bool, click_on_it: bool) -> bool {
        let ctx = Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 300.0));
        let mut on = start;
        let mut rect = egui::Rect::NOTHING;
        let frame = |events: Vec<egui::Event>, on: &mut bool, rect: &mut egui::Rect| {
            let raw = egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| {
                *rect = toggle_switch(ui, on).rect;
            });
            out.textures_delta.clear();
        };
        frame(vec![], &mut on, &mut rect);
        let at = if click_on_it {
            rect.center()
        } else {
            rect.center() + egui::vec2(300.0, 150.0)
        };
        frame(vec![egui::Event::PointerMoved(at)], &mut on, &mut rect);
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(vec![button(true)], &mut on, &mut rect);
        frame(vec![button(false)], &mut on, &mut rect);
        on
    }

    #[test]
    fn the_switch_flips_when_clicked_and_only_then() {
        assert!(click(false, true), "off -> on");
        assert!(!click(true, true), "on -> off");
        assert!(!click(false, false), "a click elsewhere changes nothing");
        assert!(click(true, false));
    }
}

#[cfg(test)]
mod field_tests {
    use super::*;

    /// The rectangle strokes drawn in one frame: (colour, width).
    fn strokes(shapes: &[egui::epaint::ClippedShape]) -> Vec<(Color32, f32)> {
        fn walk(s: &egui::Shape, out: &mut Vec<(Color32, f32)>) {
            match s {
                egui::Shape::Rect(r) if r.stroke.width > 0.0 => {
                    out.push((r.stroke.color, r.stroke.width));
                }
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        for c in shapes {
            walk(&c.shape, &mut out);
        }
        out
    }

    /// A field has the subtle field edge at rest and the accent edge while it takes the typing.
    #[test]
    fn a_field_reads_as_a_field_and_shows_the_typing_with_an_accent_edge() {
        let _look = super::tests::one_at_a_time();
        let ctx = Context::default();
        let t = tokens();
        let id = egui::Id::new("a field");
        let mut text = String::from("Layer");
        let mut run = |focus: bool| {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                let r = field(ui, egui::TextEdit::singleline(&mut text).id(id));
                if focus {
                    r.request_focus();
                }
            });
            out.textures_delta.clear();
            strokes(&out.shapes)
        };
        let rest = run(false);
        assert!(rest.iter().any(|&(c, _)| c == t.field_edge), "{rest:?}");
        assert!(!rest.iter().any(|&(c, _)| c == t.accent));
        run(true);
        let typing = run(true);
        assert!(
            typing
                .iter()
                .any(|&(c, w)| c == t.accent && (w - FIELD_FOCUS_EDGE).abs() < 0.01),
            "{typing:?}"
        );
    }
}

#[cfg(test)]
mod primary_tests {
    use super::*;

    /// Every shape painted in one frame, flattened.
    fn shapes(out: &egui::FullOutput) -> Vec<egui::Shape> {
        fn walk(s: &egui::Shape, out: &mut Vec<egui::Shape>) {
            match s {
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                s => out.push(s.clone()),
            }
        }
        let mut all = Vec::new();
        for c in &out.shapes {
            walk(&c.shape, &mut all);
        }
        all
    }

    /// Draws one frame with a primary button "Export" in `pack` and returns what was painted
    /// (with the AccessKit tree) and the button's rectangle.
    fn draw(pack: Look) -> (egui::FullOutput, egui::Rect) {
        let ctx = Context::default();
        ctx.enable_accesskit();
        apply_look(&ctx, pack, Mode::Dark);
        let mut rect = egui::Rect::NOTHING;
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            rect = ui.add(primary_button("Export")).rect;
        });
        out.textures_delta.clear();
        (out, rect)
    }

    fn has_named_button(out: &egui::FullOutput, name: &str) -> bool {
        out.platform_output
            .accesskit_update
            .as_ref()
            .is_some_and(|u| {
                u.nodes.iter().any(|(_, n)| {
                    n.role() == egui::accesskit::Role::Button && n.label() == Some(name)
                })
            })
    }

    fn first_mesh(all: &[egui::Shape]) -> Option<egui::Mesh> {
        all.iter().find_map(|s| match s {
            egui::Shape::Mesh(m) => Some((**m).clone()),
            _ => None,
        })
    }

    #[test]
    fn the_primary_button_is_flat_green_in_frost_and_a_gradient_in_navy_and_rose() {
        let _look = super::tests::one_at_a_time();
        // Frost: egui's button with the accent fill, no mesh.
        let (out, rect) = draw(Look::Frost);
        let t = Tokens::pack(Look::Frost, Mode::Dark);
        let all = shapes(&out);
        assert!(
            has_named_button(&out, "Export"),
            "Frost: a button named Export"
        );
        assert!(
            all.iter()
                .any(|s| matches!(s, egui::Shape::Rect(r) if r.fill == t.accent)),
            "Frost: filled with the accent"
        );
        assert!(first_mesh(&all).is_none());
        assert!(rect.width() >= 88.0 && rect.height() >= CONTROL);

        // Navy and Rose: the same button over a mesh from accent_2 (top) to accent (bottom).
        for pack in [Look::Navy, Look::Rose] {
            gradient_button_is_drawn(pack);
        }
        apply(&Context::default(), Mode::Dark);
    }

    fn gradient_button_is_drawn(pack: Look) {
        let (out, rect) = draw(pack);
        let t = Tokens::pack(pack, Mode::Dark);
        assert!(
            has_named_button(&out, "Export"),
            "{pack:?}: still a button named Export"
        );
        let all = shapes(&out);
        let mesh = first_mesh(&all).expect("a gradient mesh");
        // The mesh lies under the button's words (painted before them).
        let at = all
            .iter()
            .position(|s| matches!(s, egui::Shape::Mesh(_)))
            .unwrap_or(usize::MAX);
        assert!(
            all.iter()
                .skip(at + 1)
                .any(|s| matches!(s, egui::Shape::Text(_))),
            "the words come after the gradient"
        );
        let opaque: Vec<_> = mesh
            .vertices
            .iter()
            .filter(|v| v.color.a() == 255)
            .collect();
        let near = |a: Color32, b: Color32| {
            a.r().abs_diff(b.r()) <= 3 && a.g().abs_diff(b.g()) <= 3 && a.b().abs_diff(b.b()) <= 3
        };
        let top = opaque
            .iter()
            .min_by(|a, b| a.pos.y.total_cmp(&b.pos.y))
            .map(|v| v.color)
            .unwrap_or_default();
        let bottom = opaque
            .iter()
            .max_by(|a, b| a.pos.y.total_cmp(&b.pos.y))
            .map(|v| v.color)
            .unwrap_or_default();
        assert!(near(top, t.accent_2), "top {top:?}");
        assert!(near(bottom, t.accent), "bottom {bottom:?}");
        // It covers the button and no more (plus egui's edge fade of about a pixel).
        let b = mesh.calc_bounds();
        assert!(
            b.expand(0.01).contains_rect(rect.shrink(1.0)) && rect.expand(1.0).contains_rect(b),
            "{pack:?}: {b:?} vs {rect:?}"
        );
    }

    #[test]
    fn every_pack_paints_a_flat_canvas_ground() {
        let _look = super::tests::one_at_a_time();
        let rect = egui::Rect::from_min_size(egui::pos2(0.0, 30.0), egui::vec2(300.0, 200.0));
        for pack in Look::ALL {
            let ctx = Context::default();
            apply_look(&ctx, pack, Mode::Dark);
            let t = tokens();
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                paint_canvas_ground(ui.painter(), rect);
            });
            out.textures_delta.clear();
            let all = shapes(&out);
            assert!(
                all.iter().any(
                    |s| matches!(s, egui::Shape::Rect(r) if r.fill == t.canvas && r.rect == rect)
                ),
                "{pack:?}"
            );
        }
        apply(&Context::default(), Mode::Dark);
    }
}
