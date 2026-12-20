//! The New Document dialog: a gallery of standard sizes (print, photo, screen, web) and the
//! settings of the document to create. Sizes are common standards (ISO paper, US paper, video
//! and screen resolutions); the names are generic.

use crate::theme::FieldExt as _;
use crate::theme::Named;
use std::path::PathBuf;

use nvp_core::Unit;

/// Largest canvas a new document may have, in pixels (the GPU holds several full-size textures).
pub const MAX_PIXELS: u64 = 64_000_000;
const MAX_USER_PRESETS: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Preset {
    pub name: &'static str,
    pub width: f64,
    pub height: f64,
    pub unit: Unit,
    pub dpi: f64,
}

const fn p(name: &'static str, width: f64, height: f64, unit: Unit, dpi: f64) -> Preset {
    Preset {
        name,
        width,
        height,
        unit,
        dpi,
    }
}

pub struct Category {
    pub name: &'static str,
    pub presets: &'static [Preset],
}

/// The category whose tiles make a meme from a layout (`memeui::LAYOUTS`) instead of an empty
/// page.
pub const MEME_CATEGORY: &str = "Meme";

pub const CATEGORIES: &[Category] = &[
    Category {
        name: "Web and social",
        presets: &[
            p("Video thumbnail", 1280.0, 720.0, Unit::Px, 72.0),
            p("Square post", 1080.0, 1080.0, Unit::Px, 72.0),
            p("Portrait post", 1080.0, 1350.0, Unit::Px, 72.0),
            p("Landscape post", 1080.0, 566.0, Unit::Px, 72.0),
            p("Vertical video / story", 1080.0, 1920.0, Unit::Px, 72.0),
            p("Wide banner", 1500.0, 500.0, Unit::Px, 72.0),
            p("Link preview", 1200.0, 630.0, Unit::Px, 72.0),
            p("Web header", 1920.0, 600.0, Unit::Px, 72.0),
            p("Profile picture", 400.0, 400.0, Unit::Px, 72.0),
            p("Favicon", 512.0, 512.0, Unit::Px, 72.0),
            p("App icon", 1024.0, 1024.0, Unit::Px, 72.0),
        ],
    },
    Category {
        name: MEME_CATEGORY,
        presets: &[
            p("Top and bottom", 1200.0, 1200.0, Unit::Px, 72.0),
            p("Caption bar above", 1200.0, 1500.0, Unit::Px, 72.0),
            p("Two rows: picture and text", 1200.0, 1200.0, Unit::Px, 72.0),
            p("Four panels", 1200.0, 1200.0, Unit::Px, 72.0),
            p("Side by side", 1600.0, 900.0, Unit::Px, 72.0),
        ],
    },
    Category {
        name: "Screen",
        presets: &[
            p("HD 720p", 1280.0, 720.0, Unit::Px, 72.0),
            p("Full HD 1080p", 1920.0, 1080.0, Unit::Px, 72.0),
            p("QHD 1440p", 2560.0, 1440.0, Unit::Px, 72.0),
            p("UHD 4K", 3840.0, 2160.0, Unit::Px, 72.0),
            p("DCI 4K", 4096.0, 2160.0, Unit::Px, 72.0),
            p("5K", 5120.0, 2880.0, Unit::Px, 72.0),
            p("8K", 7680.0, 4320.0, Unit::Px, 72.0),
            p("Ultrawide 21:9", 3440.0, 1440.0, Unit::Px, 72.0),
            p("Laptop 16:10", 1440.0, 900.0, Unit::Px, 72.0),
            p("Classic 4:3", 1024.0, 768.0, Unit::Px, 72.0),
        ],
    },
    Category {
        name: "Devices",
        presets: &[
            p("Phone small", 360.0, 780.0, Unit::Px, 72.0),
            p("Phone", 390.0, 844.0, Unit::Px, 72.0),
            p("Phone large", 430.0, 932.0, Unit::Px, 72.0),
            p("Foldable", 884.0, 1104.0, Unit::Px, 72.0),
            p("Tablet 10 inch", 820.0, 1180.0, Unit::Px, 72.0),
            p("Tablet 13 inch", 1032.0, 1376.0, Unit::Px, 72.0),
            p("Watch", 396.0, 484.0, Unit::Px, 72.0),
        ],
    },
    Category {
        name: "Photo",
        presets: &[
            p("4R", 4.0, 6.0, Unit::In, 300.0),
            p("5R", 5.0, 7.0, Unit::In, 300.0),
            p("6R", 6.0, 8.0, Unit::In, 300.0),
            p("8R", 8.0, 10.0, Unit::In, 300.0),
            p("S8R", 8.0, 12.0, Unit::In, 300.0),
            p("10R", 10.0, 12.0, Unit::In, 300.0),
            p("Frame 11 x 14", 11.0, 14.0, Unit::In, 300.0),
            p("Frame 12 x 18", 12.0, 18.0, Unit::In, 300.0),
            p("Square print", 10.0, 10.0, Unit::Cm, 300.0),
            p("Passport photo", 35.0, 45.0, Unit::Mm, 300.0),
        ],
    },
    Category {
        name: "Print",
        presets: &[
            p("A3", 297.0, 420.0, Unit::Mm, 300.0),
            p("A4", 210.0, 297.0, Unit::Mm, 300.0),
            p("A5", 148.0, 210.0, Unit::Mm, 300.0),
            p("A6", 105.0, 148.0, Unit::Mm, 300.0),
            p("B5", 176.0, 250.0, Unit::Mm, 300.0),
            p("Letter", 8.5, 11.0, Unit::In, 300.0),
            p("Legal", 8.5, 14.0, Unit::In, 300.0),
            p("Tabloid", 11.0, 17.0, Unit::In, 300.0),
            p("Half Letter", 5.5, 8.5, Unit::In, 300.0),
            p("Trade Paperback", 6.0, 9.0, Unit::In, 300.0),
            p("Magazine", 9.0, 12.0, Unit::In, 300.0),
            p("Business Card", 85.0, 55.0, Unit::Mm, 300.0),
            p("Postcard", 148.0, 100.0, Unit::Mm, 300.0),
            p("Poster 50 x 70 cm", 500.0, 700.0, Unit::Mm, 150.0),
        ],
    },
];

/// Units offered in the dialog.
pub const UNITS: [(Unit, &str); 5] = [
    (Unit::Px, "Pixels"),
    (Unit::Mm, "Millimeters"),
    (Unit::Cm, "Centimeters"),
    (Unit::In, "Inches"),
    (Unit::Pt, "Points"),
];

pub const DPIS: [f64; 7] = [72.0, 96.0, 144.0, 150.0, 220.0, 300.0, 600.0];

fn unit_code(u: Unit) -> &'static str {
    match u {
        Unit::Px => "px",
        Unit::Mm => "mm",
        Unit::Cm => "cm",
        Unit::In => "in",
        Unit::Pt => "pt",
        Unit::Pc => "pc",
    }
}

fn unit_from_code(code: &str) -> Option<Unit> {
    UNITS
        .iter()
        .map(|(u, _)| *u)
        .find(|u| unit_code(*u) == code)
}

pub fn unit_suffix(u: Unit) -> &'static str {
    unit_code(u)
}

/// A size the user saved.
#[derive(Clone, Debug, PartialEq)]
pub struct UserPreset {
    pub name: String,
    pub width: f64,
    pub height: f64,
    pub unit: Unit,
    pub dpi: f64,
}

/// The user's own presets, kept in `presets.txt` in the config folder, one per line:
/// `name|width|height|unit|dpi`.
pub struct UserPresets {
    items: Vec<UserPreset>,
    file: Option<PathBuf>,
}

impl UserPresets {
    pub fn default_file() -> Option<PathBuf> {
        let recent = crate::recent::Recent::default_file()?;
        Some(recent.with_file_name("presets.txt"))
    }

    pub fn load(file: Option<PathBuf>) -> Self {
        let items = file
            .as_deref()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .map(|text| {
                text.lines()
                    .filter_map(parse_line)
                    .take(MAX_USER_PRESETS)
                    .collect()
            })
            .unwrap_or_default();
        Self { items, file }
    }

    pub fn items(&self) -> &[UserPreset] {
        &self.items
    }

    /// Adds a preset, or replaces the one with the same name.
    pub fn add(&mut self, preset: UserPreset) {
        if let Some(old) = self.items.iter_mut().find(|i| i.name == preset.name) {
            *old = preset;
        } else if self.items.len() < MAX_USER_PRESETS {
            self.items.push(preset);
        }
        self.save();
    }

    pub fn remove(&mut self, name: &str) {
        self.items.retain(|i| i.name != name);
        self.save();
    }

    fn save(&self) {
        let Some(file) = &self.file else { return };
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let text: String = self
            .items
            .iter()
            .map(|i| {
                format!(
                    "{}|{}|{}|{}|{}\n",
                    i.name,
                    i.width,
                    i.height,
                    unit_code(i.unit),
                    i.dpi
                )
            })
            .collect();
        let tmp = file.with_extension("txt.tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, file);
        }
    }
}

fn parse_line(line: &str) -> Option<UserPreset> {
    let mut it = line.split('|');
    let name = it.next()?.trim().to_string();
    let width: f64 = it.next()?.trim().parse().ok()?;
    let height: f64 = it.next()?.trim().parse().ok()?;
    let unit = unit_from_code(it.next()?.trim())?;
    let dpi: f64 = it.next()?.trim().parse().ok()?;
    let sane = |v: f64| v.is_finite() && v > 0.0 && v < 1.0e6;
    (!name.is_empty()
        && name.len() <= 60
        && sane(width)
        && sane(height)
        && (1.0..=2400.0).contains(&dpi))
    .then_some(UserPreset {
        name,
        width,
        height,
        unit,
        dpi,
    })
}

/// What the dialog is editing: the settings of the document to be created.
#[derive(Clone, Debug, PartialEq)]
pub struct NewDocSettings {
    pub width: f64,
    pub height: f64,
    pub unit: Unit,
    pub dpi: f64,
    pub transparent: bool,
    /// Keep the width/height ratio when one of them is edited.
    pub lock_aspect: bool,
    /// Bits per channel.
    pub depth: nvp_core::Depth,
}

impl Default for NewDocSettings {
    fn default() -> Self {
        // Programs are used for screens more than paper: start from a square post.
        let start = CATEGORIES[0].presets[1];
        Self {
            width: start.width,
            height: start.height,
            unit: start.unit,
            dpi: start.dpi,
            transparent: false,
            lock_aspect: false,
            depth: nvp_core::Depth::U16,
        }
    }
}

impl NewDocSettings {
    pub fn apply_preset(&mut self, width: f64, height: f64, unit: Unit, dpi: f64) {
        self.width = width;
        self.height = height;
        self.unit = unit;
        self.dpi = dpi;
    }

    pub fn is_portrait(&self) -> bool {
        self.height >= self.width
    }

    /// Makes the page portrait or landscape by swapping the sides if needed.
    pub fn set_portrait(&mut self, portrait: bool) {
        if self.is_portrait() != portrait {
            std::mem::swap(&mut self.width, &mut self.height);
        }
    }

    /// Changes the unit and keeps the physical size.
    pub fn set_unit(&mut self, unit: Unit) {
        let (w, h) = (self.width_px(), self.height_px());
        self.unit = unit;
        self.width = unit.from_px(w, self.dpi);
        self.height = unit.from_px(h, self.dpi);
        if unit == Unit::Px {
            self.width = self.width.round();
            self.height = self.height.round();
        }
    }

    /// Changes the resolution. Pixel sizes keep the pixel count (the physical size changes);
    /// every other unit keeps the physical size (the pixel count changes).
    pub fn set_dpi(&mut self, dpi: f64) {
        self.dpi = dpi.clamp(1.0, 2400.0);
    }

    pub fn set_width(&mut self, width: f64) {
        if self.lock_aspect && self.width > 0.0 {
            self.height *= width / self.width;
        }
        self.width = width;
    }

    pub fn set_height(&mut self, height: f64) {
        if self.lock_aspect && self.height > 0.0 {
            self.width *= height / self.height;
        }
        self.height = height;
    }

    fn width_px(&self) -> f64 {
        self.unit.to_px(self.width, self.dpi)
    }

    fn height_px(&self) -> f64 {
        self.unit.to_px(self.height, self.dpi)
    }

    /// The canvas size in pixels, or why it cannot be made.
    pub fn size_px(&self) -> Result<(u32, u32), String> {
        let (w, h) = (self.width_px().round(), self.height_px().round());
        if !(w.is_finite() && h.is_finite()) || w < 1.0 || h < 1.0 {
            return Err("The page must be at least 1 x 1 pixel".into());
        }
        if w > f64::from(nvp_core::history::MAX_CANVAS_SIDE)
            || h > f64::from(nvp_core::history::MAX_CANVAS_SIDE)
        {
            return Err(format!(
                "A side can be at most {} pixels",
                nvp_core::history::MAX_CANVAS_SIDE
            ));
        }
        if (w * h) as u64 > MAX_PIXELS {
            return Err(format!(
                "That is {:.0} megapixels; the limit is {}",
                w * h / 1.0e6,
                MAX_PIXELS / 1_000_000
            ));
        }
        Ok((w as u32, h as u32))
    }

    /// Builds the document: one layer, white unless the background is to be transparent.
    pub fn create(&self) -> Result<nvp_core::Document, String> {
        let (w, h) = self.size_px()?;
        let mut doc = nvp_core::Document::new(w, h, self.dpi);
        let id = doc
            .add_layer(None, "Background", nvp_core::LayerKind::Pixel)
            .map_err(|e| e.to_string())?;
        if !self.transparent
            && let Some(img) = doc.pixels_mut(id)
        {
            img.fill_rect(0, 0, w, h, [255, 255, 255, 255]);
        }
        if self.depth != nvp_core::Depth::U8 {
            doc.set_depth(self.depth);
        }
        // New 8-bit and 16-bit documents blend like other programs (sRGB values); 32-bit float
        // documents always blend in linear light. Document > Colour Mode changes it.
        if self.depth != nvp_core::Depth::F32 {
            doc.set_colour(nvp_core::ColorSetup {
                blend: nvp_core::BlendSpace::Srgb,
                ..doc.colour().clone()
            });
        }
        Ok(doc)
    }

    /// "210 x 297 mm" style text for a size.
    pub fn describe(width: f64, height: f64, unit: Unit) -> String {
        let n = |v: f64| {
            if (v - v.round()).abs() < 0.005 {
                format!("{}", v.round())
            } else {
                format!("{v:.1}")
            }
        };
        format!("{} x {} {}", n(width), n(height), unit_code(unit))
    }
}

/// The dialog's own state besides the settings.
pub struct NewDocDialog {
    pub settings: NewDocSettings,
    /// The tile that was clicked last (category name, preset name), shown highlighted.
    pub picked: Option<(String, String)>,
    pub search: String,
    /// The category highlighted in the list on the left: the one at the top of the gallery, or
    /// the one just clicked.
    pub category: String,
    /// A category the gallery should scroll to (set by clicking it in the list).
    pub scroll_to: Option<String>,
    /// The clicked category stays highlighted until the user scrolls the gallery by hand (the
    /// last categories cannot always reach the top).
    pub pinned: bool,
    /// The dialog is the first thing the program shows. Cancelling leaves the empty workspace
    /// (no page); a size is asked for, never forced.
    pub startup: bool,
    pub save_name: String,
    pub error: Option<String>,
}

impl Default for NewDocDialog {
    fn default() -> Self {
        Self {
            settings: NewDocSettings::default(),
            picked: Some(("Web and social".into(), "Square post".into())),
            search: String::new(),
            category: "Web and social".into(),
            save_name: String::new(),
            error: None,
            scroll_to: None,
            pinned: false,
            startup: false,
        }
    }
}

const MY_PRESETS: &str = "My presets";

/// A gallery tile: name, width, height, unit, dpi.
type Tile = (String, f64, f64, Unit, f64);

/// One gallery tile: a small picture of the page in the right proportions, with the name and
/// the size written under it.
fn tile(
    ui: &mut egui::Ui,
    name: &str,
    width: f64,
    height: f64,
    unit: Unit,
    selected: bool,
) -> egui::Response {
    use egui::{Align2, Color32, FontId, Sense, Stroke, Vec2};
    let (rect, response) = ui.allocate_exact_size(Vec2::new(128.0, 132.0), Sense::click());
    let painter = ui.painter();
    let t = crate::theme::tokens();
    let (name_colour, size_colour) = (t.text, t.text_dim);
    let radius = f32::from(crate::theme::RADIUS_CARD);
    // The chosen tile is a raised card with a pearl edge; a tile under the pointer is lit.
    if selected {
        painter.rect_filled(rect, radius, t.raised);
        let edge = if crate::theme::mode() == crate::theme::Mode::HighContrast {
            Stroke::new(2.0, t.accent)
        } else {
            Stroke::new(1.0, t.pearl)
        };
        painter.rect_stroke(rect, radius, edge, egui::StrokeKind::Inside);
    } else if response.hovered() {
        painter.rect_filled(rect, radius, t.hover);
    }
    // The page picture fits a 78 x 78 box; very long pages are not made thinner than 10 px.
    let box_side = 78.0_f32;
    let ratio = (width / height.max(1e-9)) as f32;
    let (pw, ph) = if ratio >= 1.0 {
        (box_side, (box_side / ratio).max(10.0))
    } else {
        ((box_side * ratio).max(10.0), box_side)
    };
    let page = egui::Rect::from_center_size(
        egui::pos2(rect.center().x, rect.top() + 12.0 + box_side / 2.0),
        Vec2::new(pw, ph),
    );
    painter.rect_filled(
        page.translate(Vec2::new(2.0, 3.0)),
        1.0,
        Color32::from_black_alpha(90),
    );
    painter.rect_filled(page, 1.0, Color32::from_gray(245));
    painter.rect_stroke(
        page,
        1.0,
        Stroke::new(1.0, crate::theme::tokens().field_edge_hover),
        egui::StrokeKind::Inside,
    );
    // A name longer than the tile is cut with an ellipsis (it used to run into the next
    // tile's name); the whole name shows on hover.
    let galley = tile_name(ui, name, rect.width() - 8.0, name_colour);
    let elided = galley.elided;
    painter.galley(
        egui::pos2(
            rect.center().x - galley.size().x / 2.0,
            rect.bottom() - 28.0 - galley.size().y / 2.0,
        ),
        galley,
        name_colour,
    );
    painter.text(
        egui::pos2(rect.center().x, rect.bottom() - 11.0),
        Align2::CENTER_CENTER,
        NewDocSettings::describe(width, height, unit),
        FontId::proportional(10.5),
        size_colour,
    );
    if elided {
        response.on_hover_text(name)
    } else {
        response
    }
}

#[cfg(test)]
pub(crate) fn tile_name_for_test(
    ui: &egui::Ui,
    name: &str,
    width: f32,
    colour: egui::Color32,
) -> std::sync::Arc<egui::Galley> {
    tile_name(ui, name, width, colour)
}

/// A tile's name laid out on one line of at most `width` points, cut with an ellipsis.
fn tile_name(
    ui: &egui::Ui,
    name: &str,
    width: f32,
    colour: egui::Color32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(
        name.to_string(),
        egui::FontId::proportional(13.0),
        colour,
    );
    job.wrap = egui::text::TextWrapping {
        max_width: width,
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('\u{2026}'),
    };
    ui.fonts_mut(|f| f.layout_job(job))
}

/// A category on the left of the dialog: a full-width 30 pt row, the chosen one in the neutral
/// selection.
fn category_row(ui: &mut egui::Ui, name: &str, selected: bool) -> egui::Response {
    let t = crate::theme::tokens();
    let (rect, r) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), crate::theme::ROW),
        egui::Sense::click(),
    );
    let fill = if selected {
        t.selection
    } else if r.hovered() {
        t.hover
    } else {
        egui::Color32::TRANSPARENT
    };
    // The mark sits inside the row (the column has no room left of it).
    let row = rect.shrink2(egui::vec2(crate::menus::SELECTED_MARK + 3.0, 0.0));
    let row = egui::Rect::from_min_max(row.min, rect.max);
    ui.painter().rect_filled(row, crate::theme::RADIUS, fill);
    if selected {
        crate::menus::selected_mark(ui.painter(), row);
    }
    let colour = if selected || r.hovered() {
        t.text
    } else {
        t.text_dim
    };
    ui.painter().text(
        egui::pos2(row.left() + 10.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        name,
        egui::FontId::proportional(crate::theme::TEXT_BODY),
        colour,
    );
    r.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, selected, name)
    });
    r
}

/// The link between the width and the height: two chain links, closed when the sides keep
/// their proportions.
fn link_toggle(ui: &mut egui::Ui, on: &mut bool) -> egui::Response {
    let t = crate::theme::tokens();
    let (rect, mut r) = ui.allocate_exact_size(egui::vec2(24.0, 24.0), egui::Sense::click());
    if r.clicked() {
        *on = !*on;
        r.mark_changed();
    }
    let fill = if *on {
        t.selection
    } else if r.hovered() {
        t.hover
    } else {
        egui::Color32::TRANSPARENT
    };
    let painter = ui.painter();
    painter.rect_filled(rect, crate::theme::RADIUS, fill);
    let colour = if *on { t.text } else { t.text_dim };
    let apart = if *on { 0.0 } else { 2.5 };
    for side in [-1.0f32, 1.0] {
        let link = egui::Rect::from_center_size(
            rect.center() + egui::vec2(side * (3.0 + apart), 0.0),
            egui::vec2(9.0, 6.0),
        );
        painter.rect_stroke(
            link,
            3.0,
            egui::Stroke::new(1.5, colour),
            egui::StrokeKind::Inside,
        );
    }
    let state = *on;
    r.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::Checkbox,
            true,
            state,
            "Link width and height",
        )
    });
    r
}

/// The size of the dialog for a window of `window` points: up to 1080 x 580, never wider or
/// taller than the window leaves room for, and never so small that it cannot be used.
pub fn dialog_size(window: egui::Vec2) -> (f32, f32) {
    // The height never passes the window (the footer with Create Document would be out of
    // reach); in a very low window the recent documents make room instead (`COMPACT_BELOW`).
    let height = (window.y - 60.0)
        .clamp(520.0, 760.0)
        .min((window.y - 32.0).max(MIN_HEIGHT));
    // At least 60 pt of the window shows on each side (a dialog from edge to edge in a
    // 1024 pt window read as the window itself).
    ((window.x - 120.0).clamp(660.0, 1080.0), height)
}

/// The width of the settings column (orientation, units, page size ...).
const SETTINGS_WIDTH: f32 = 310.0;

/// The lowest the dialog gets.
const MIN_HEIGHT: f32 = 300.0;
/// Below this dialog height the row of recent documents is left out and the logo is smaller.
const COMPACT_BELOW: f32 = 600.0;
/// Room kept for the footer row (save preset, Cancel, Create Document) and its separator.
const FOOTER: f32 = 2.0 * crate::theme::SPACE_LG + 1.0 + crate::dialogshell::FOOTER_HEIGHT + 4.0;

/// Makes the document the dialog describes. Returns whether it was made (and the dialog is done).
/// Makes the document the dialog describes. It opens in a new tab, so unsaved work in the open
/// document is never touched.
pub fn finish_create(app: &mut crate::app::Ui, dialog: &mut NewDocDialog) -> bool {
    // A tile of the Meme category makes a meme of that layout.
    if let Some((cat, name)) = &dialog.picked
        && cat == MEME_CATEGORY
    {
        app.new_confirmed = false;
        return match app.meme_new(name) {
            Ok(_) => true,
            Err(e) => {
                dialog.error = Some(e);
                false
            }
        };
    }
    match dialog.settings.create() {
        Ok(doc) => {
            let (w, h) = doc.canvas_size();
            app.new_confirmed = false;
            app.create_document(doc);
            app.message = Some(format!("New document, {w} x {h} px"));
            true
        }
        Err(e) => {
            dialog.error = Some(e);
            false
        }
    }
}

/// Draws the dialog while `app.new_dialog` is set, and carries out Create / Save preset / Cancel.
/// The width of the page width and height fields (room for "210.00 mm" and "10800 px").
const SIZE_FIELD: f32 = 84.0;

pub fn show(ctx: &egui::Context, app: &mut crate::app::Ui) {
    use egui::RichText;

    let Some(mut dialog) = app.new_dialog.take() else {
        return;
    };
    let (mut create, mut cancel) = (false, false);
    let mut to_delete: Option<String> = None;
    let mut save_preset = false;
    // Enter creates the document, but only when no field or button holds the keyboard: Enter in
    // a number field confirms that field, and on a focused button it presses that button.
    let enter_creates = ctx.memory(|m| m.focused().is_none())
        && !egui::Popup::is_any_open(ctx)
        && ctx.input(|i| i.key_pressed(egui::Key::Enter));

    // A modal dialog: the program behind it is dimmed and cannot be used until it is dealt with.
    // It is as big as it likes to be on a big window and shrinks to fit a small one.
    let (width, height) = dialog_size(ctx.content_rect().size());
    let compact = height < COMPACT_BELOW;
    // The dialog's outer size is `width` x `height`; the shell's margins come off it.
    let inset = 2.0 * (crate::dialogshell::MARGIN - 12.0);
    let (width, height) = (width - inset, height - inset);
    let gallery = width - (SETTINGS_WIDTH + 160.0);
    let hairline = |ui: &mut egui::Ui| {
        let (r, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
        ui.painter()
            .rect_filled(r, 0.0, crate::theme::tokens().hairline);
    };
    let column_rule = |ui: &mut egui::Ui, h: f32| {
        let (r, _) = ui.allocate_exact_size(egui::vec2(1.0, h), egui::Sense::hover());
        ui.painter()
            .rect_filled(r, 0.0, crate::theme::tokens().hairline);
    };
    crate::dialogshell::modal(ctx, "new_document_modal").show(ctx, |ui| {
        ui.set_width(width);
        // Without a limit the separators would stretch over the whole height of the window.
        ui.set_max_height(height);
        let subtitle = dialog
            .startup
            .then_some(nvp_i18n::tr("newdoc-subtitle-start"));
        cancel |= crate::dialogshell::title_row_with(ui, nvp_i18n::tr("newdoc-title"), subtitle, true, |ui| {
            // The icon and the wordmark stand at the right edge.
            crate::recentui::logo(ui, if compact { 32.0 } else { 44.0 });
            ui.add_space(6.0);
            ui.add(crate::icons::wordmark(if compact { 18.0 } else { 22.0 }));
        });
        // The row of recent documents takes its own band at the top (left out in a low window,
        // where the sizes and settings need the room more).
        if !compact {
            crate::recentui::recent_row(ui, app);
            ui.add_space(crate::theme::SPACE_MD);
        }
        hairline(ui);
        ui.add_space(crate::theme::SPACE_MD);
        // What is left between here and the footer is the body; the settings column scrolls when
        // it does not fit, so nothing runs under the footer.
        let body = (ui.available_height() - FOOTER).max(120.0);
        {
            ui.horizontal_top(|ui| {
                // Far left: the categories.
                ui.vertical(|ui| {
                    ui.set_width(120.0);
                    ui.set_height(body);
                    // Clicking a name scrolls the gallery to that part; the whole gallery is one
                    // scrolling page.
                    let mut names: Vec<String> = Vec::new();
                    if !app.user_presets.items().is_empty() {
                        names.push(MY_PRESETS.to_string());
                    }
                    names.extend(CATEGORIES.iter().map(|c| c.name.to_string()));
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for name in names {
                        let selected = dialog.category == name;
                        if category_row(ui, &name, selected).clicked() {
                            dialog.scroll_to = Some(name.clone());
                            dialog.category = name;
                            dialog.pinned = true;
                        }
                    }
                });
                column_rule(ui, body);
                // Middle: the gallery of sizes, each with a small picture of the page.
                ui.vertical(|ui| {
                    ui.set_width(gallery);
                    ui.set_height(body);
                    let searched = ui
                        .add_field(
                            egui::TextEdit::singleline(&mut dialog.search)
                                .hint_text(nvp_i18n::tr("newdoc-search"))
                                .desired_width(gallery)
                                .vertical_align(egui::Align::Center)
                                .min_size(egui::vec2(0.0, crate::theme::CONTROL)),
                        )
                        .named(nvp_i18n::tr("newdoc-search-name"))
                        .changed();
                    ui.add_space(4.0);
                    let needle = dialog.search.trim().to_lowercase();
                    let scrolled_by_hand = ui.input(|i| i.smooth_scroll_delta.y != 0.0)
                        && ui.rect_contains_pointer(ui.max_rect());
                    // A new search starts the list from the top, and the category list follows
                    // what the gallery shows again (a category clicked before no longer holds).
                    if scrolled_by_hand || searched {
                        dialog.pinned = false;
                    }
                    let jump = dialog.scroll_to.take();
                    let mut at_top: Option<String> = None;
                    let mut gallery_area = egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .max_height(body - 40.0);
                    if searched {
                        gallery_area = gallery_area.vertical_scroll_offset(0.0);
                    }
                    gallery_area
                        .show(ui, |ui| {
                            let top = ui.clip_rect().top();
                            let mine: Vec<UserPreset> = app.user_presets.items().to_vec();
                            let mut groups: Vec<(&str, Vec<Tile>)> = Vec::new();
                            if !mine.is_empty() {
                                groups.push((
                                    MY_PRESETS,
                                    mine.iter()
                                        .map(|m| (m.name.clone(), m.width, m.height, m.unit, m.dpi))
                                        .collect(),
                                ));
                            }
                            for c in CATEGORIES {
                                groups.push((
                                    c.name,
                                    c.presets
                                        .iter()
                                        .map(|p| (p.name.to_string(), p.width, p.height, p.unit, p.dpi))
                                        .collect(),
                                ));
                            }
                            for (cat, items) in groups {
                                let shown: Vec<_> = items
                                    .into_iter()
                                    .filter(|i| needle.is_empty() || i.0.to_lowercase().contains(&needle))
                                    .collect();
                                if shown.is_empty() {
                                    continue;
                                }
                                let header = ui.label(RichText::new(cat).font(crate::uifont::medium(ui.ctx(), crate::theme::TEXT_TITLE)));
                                if jump.as_deref() == Some(cat) {
                                    header.scroll_to_me(Some(egui::Align::TOP));
                                }
                                if header.rect.top() <= top + 24.0 {
                                    at_top = Some(cat.to_string());
                                }
                                ui.horizontal_wrapped(|ui| {
                                    for (name, w, h, unit, dpi) in shown {
                                        let selected = dialog
                                            .picked
                                            .as_ref()
                                            .is_some_and(|(c, n)| c == cat && *n == name);
                                        let r = tile(ui, &name, w, h, unit, selected);
                                        if r.clicked() {
                                            dialog.settings.apply_preset(w, h, unit, dpi);
                                            dialog.picked = Some((cat.to_string(), name.clone()));
                                            dialog.error = None;
                                        }
                                        if r.double_clicked() {
                                            create = true;
                                        }
                                        if cat == MY_PRESETS {
                                            r.context_menu(|ui| {
                                                if ui.button("Delete preset").clicked() {
                                                    to_delete = Some(name.clone());
                                                    ui.close();
                                                }
                                            });
                                        }
                                    }
                                });
                                ui.add_space(10.0);
                            }
                            // Room below the last group, so any group can be scrolled to the top.
                            ui.add_space(360.0);
                        });
                    if !dialog.pinned
                        && let Some(c) = at_top
                    {
                        dialog.category = c;
                    }
                });
                column_rule(ui, body);
                // Right: the settings of the new document.
                ui.vertical(|ui| {
                    ui.set_width(SETTINGS_WIDTH);
                    egui::ScrollArea::vertical()
                        .id_salt("new_doc_settings")
                        .auto_shrink([false, true])
                        .max_height(body)
                        .show(ui, |ui| {
                    let title = dialog
                        .picked
                        .as_ref()
                        .map_or(nvp_i18n::tr("newdoc-custom-size").to_string(), |(_, n)| n.clone());
                    ui.label(RichText::new(title).font(crate::uifont::medium(ui.ctx(), crate::theme::TEXT_TITLE)));
                    ui.add_space(6.0);
                    let s = &mut dialog.settings;
                    ui.spacing_mut().interact_size.y = crate::theme::CONTROL + 2.0;
                    egui::Grid::new("new_doc_grid")
                        .num_columns(2)
                        .spacing([10.0, 8.0])
                        .show(ui, |ui| {
                            ui.label(nvp_i18n::tr("newdoc-orientation"));
                            crate::menus::segmented_track(ui, |ui| {
                                let portrait = s.is_portrait();
                                for (name, on, want) in
                                    [
                                        (nvp_i18n::tr("newdoc-portrait"), portrait, true),
                                        (nvp_i18n::tr("newdoc-landscape"), !portrait, false),
                                    ]
                                {
                                    let t = crate::theme::tokens();
                                    let text = RichText::new(name)
                                        .color(if on { t.text } else { t.text_dim });
                                    if ui.add(crate::menus::segment(text, on, 76.0)).clicked() {
                                        s.set_portrait(want);
                                    }
                                }
                            });
                            ui.end_row();

                            ui.label(nvp_i18n::tr("newdoc-units"));
                            let current = UNITS
                                .iter()
                                .find(|(u, _)| *u == s.unit)
                                .map_or("", |(_, n)| *n);
                            egui::ComboBox::from_id_salt("new_doc_units")
                                .selected_text(current)
                                .show_ui(ui, |ui| {
                                    for (u, name) in UNITS {
                                        if ui.selectable_label(s.unit == u, name).clicked() {
                                            s.set_unit(u);
                                        }
                                    }
                                })
                                .named(nvp_i18n::tr("newdoc-units"));
                            ui.end_row();

                            ui.label(nvp_i18n::tr("newdoc-resolution"));
                            crate::theme::combo_field(ui, |ui| {
                                // One width for "72 dpi" and "1200 dpi".
                                ui.spacing_mut().interact_size.x = SIZE_FIELD;
                                let mut dpi = s.dpi;
                                if ui
                                    .add(egui::DragValue::new(&mut dpi).range(1.0..=2400.0).suffix(" dpi"))
                                    .named(nvp_i18n::tr("newdoc-resolution"))
                                    .changed()
                                {
                                    s.set_dpi(dpi);
                                }
                                egui::ComboBox::from_id_salt("new_doc_dpi")
                                    .selected_text("")
                                    .width(18.0)
                                    .show_ui(ui, |ui| {
                                        for d in DPIS {
                                            if ui.selectable_label(s.dpi == d, format!("{d} dpi")).clicked() {
                                                s.set_dpi(d);
                                            }
                                        }
                                    })
                                    .named("Resolution presets");
                            });
                            ui.end_row();

                            let decimals = if s.unit == Unit::Px { 0 } else { 2 };
                            let suffix = format!(" {}", unit_suffix(s.unit));
                            ui.label(nvp_i18n::tr("newdoc-page-size"));
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                // Fields of one width whatever they hold ("1080 px" or
                                // "210.00 mm"), so the dialog does not change its width when
                                // another size is picked.
                                ui.spacing_mut().interact_size.x = SIZE_FIELD;
                                let mut w = s.width;
                                if ui
                                    .add_field(
                                        egui::DragValue::new(&mut w)
                                            .range(0.0..=1.0e6)
                                            .speed(if s.unit == Unit::Px { 1.0 } else { 0.1 })
                                            .max_decimals(decimals)
                                            .suffix(suffix.clone()),
                                    )
                                    .named("Page width")
                                    .on_hover_text(nvp_i18n::tr("newdoc-width"))
                                    .changed()
                                {
                                    s.set_width(w);
                                }
                                link_toggle(ui, &mut s.lock_aspect)
                                    .on_hover_text(nvp_i18n::tr("newdoc-keep-proportions"));
                                let mut h = s.height;
                                if ui
                                    .add_field(
                                        egui::DragValue::new(&mut h)
                                            .range(0.0..=1.0e6)
                                            .speed(if s.unit == Unit::Px { 1.0 } else { 0.1 })
                                            .max_decimals(decimals)
                                            .suffix(suffix),
                                    )
                                    .named("Page height")
                                    .on_hover_text(nvp_i18n::tr("newdoc-height"))
                                    .changed()
                                {
                                    s.set_height(h);
                                }
                            });
                            ui.end_row();

                            ui.label(nvp_i18n::tr("newdoc-colour-format"));
                            egui::ComboBox::from_id_salt("new_doc_depth")
                                .selected_text(match s.depth {
                                    nvp_core::Depth::U8 => "RGB / 8 bit",
                                    nvp_core::Depth::U16 => "RGB / 16 bit",
                                    nvp_core::Depth::F32 => "RGB / 32 bit float (HDR)",
                                })
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(&mut s.depth, nvp_core::Depth::U8, "RGB / 8 bit");
                                    ui.selectable_value(&mut s.depth, nvp_core::Depth::U16, "RGB / 16 bit")
                                        .on_hover_text("Finer colour steps for smooth gradients and heavy editing; uses twice the memory");
                                    ui.selectable_value(&mut s.depth, nvp_core::Depth::F32, "RGB / 32 bit float (HDR)")
                                        .on_hover_text("Linear light with values above white, for photos with a big range and for lighting effects; uses four times the memory");
                                })
                                .named(nvp_i18n::tr("newdoc-colour-format"));
                            ui.end_row();

                            ui.label(nvp_i18n::tr("newdoc-colour-profile"));
                            ui.label(RichText::new("sRGB").color(crate::theme::tokens().text_dim))
                                .on_hover_text(
                                    "New documents are sRGB; Document > Colour Mode sets a print \
                                     or proof profile",
                                );
                            ui.end_row();

                            // A short label: the longest one sets the width of the label column,
                            // and the page size row (two fields and the link) must fit beside it.
                            ui.label(nvp_i18n::tr("newdoc-transparent"));
                            crate::theme::toggle_switch(ui, &mut s.transparent).named(nvp_i18n::tr("newdoc-transparent-name"));
                            ui.end_row();
                        });
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(nvp_i18n::tr("newdoc-pages-note"))
                        .color(crate::theme::tokens().text_faint),
                    );
                    ui.add_space(8.0);
                    match s.size_px() {
                        Ok((w, h)) => {
                            ui.label(nvp_i18n::tr!(
                                "newdoc-size-line",
                                width = w,
                                height = h,
                                megapixels = nvp_i18n::number(f64::from(w) * f64::from(h) / 1.0e6, 1)
                            ));
                        }
                        Err(e) => {
                            ui.colored_label(crate::theme::tokens().danger, e);
                        }
                    }
                    if let Some(e) = &dialog.error {
                        ui.colored_label(crate::theme::tokens().danger, e);
                    }
                        });
                });
            });
            crate::dialogshell::footer(
                ui,
                |ui| {
                    ui.label(
                        RichText::new(nvp_i18n::tr("newdoc-save-size-as"))
                            .color(crate::theme::tokens().text_dim),
                    );
                    ui.add_field(
                        egui::TextEdit::singleline(&mut dialog.save_name)
                            .hint_text(nvp_i18n::tr("newdoc-preset-name"))
                            .desired_width(180.0)
                            .vertical_align(egui::Align::Center)
                            .min_size(egui::vec2(0.0, crate::dialogshell::FOOTER_HEIGHT)),
                    )
                    .named(nvp_i18n::tr("newdoc-save-size-as"));
                    if ui
                        .add(crate::dialogshell::secondary_button(nvp_i18n::tr("newdoc-save-preset")))
                        .clicked()
                    {
                        save_preset = true;
                    }
                },
                |ui| {
                    if ui
                        .add(crate::dialogshell::primary_button(nvp_i18n::tr("newdoc-create")))
                        .clicked()
                    {
                        create = true;
                    }
                    if ui
                        .add(crate::dialogshell::secondary_button(nvp_i18n::tr("newdoc-cancel")))
                        .clicked()
                    {
                        cancel = true;
                    }
                },
            );
        }
    });

    if crate::dialogshell::escape_pressed(ctx) {
        cancel = true;
    }
    if enter_creates && !cancel {
        create = true;
    }
    if let Some(name) = to_delete {
        app.user_presets.remove(&name);
        if dialog
            .picked
            .as_ref()
            .is_some_and(|(c, n)| c == MY_PRESETS && *n == name)
        {
            dialog.picked = None;
        }
    }
    if save_preset {
        let name = dialog.save_name.trim().to_string();
        if name.is_empty() || name.len() > 60 || name.contains(['|', '\n']) {
            dialog.error = Some("Give the preset a short name (no | characters)".into());
        } else if dialog.settings.size_px().is_err() {
            dialog.error = Some("Fix the size first".into());
        } else {
            let s = &dialog.settings;
            app.user_presets.add(UserPreset {
                name: name.clone(),
                width: s.width,
                height: s.height,
                unit: s.unit,
                dpi: s.dpi,
            });
            dialog.picked = Some((MY_PRESETS.into(), name));
            dialog.save_name.clear();
            dialog.error = None;
        }
    }
    if create && finish_create(app, &mut dialog) {
        return;
    }
    if cancel {
        app.new_confirmed = false;
    } else {
        app.new_dialog = Some(dialog);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_core::LayerKind;

    #[test]
    fn new_documents_blend_on_srgb_values_except_float_ones() {
        use nvp_core::{BlendSpace, Depth};
        for (depth, want) in [
            (Depth::U8, BlendSpace::Srgb),
            (Depth::U16, BlendSpace::Srgb),
            (Depth::F32, BlendSpace::Linear),
        ] {
            let s = NewDocSettings {
                depth,
                ..NewDocSettings::default()
            };
            let doc = s.create().unwrap();
            assert_eq!(doc.blend_space(), want, "{depth:?}");
        }
    }

    #[test]
    fn every_preset_is_a_usable_size_and_names_are_unique() {
        for cat in CATEGORIES {
            let mut names = std::collections::HashSet::new();
            for pr in cat.presets {
                assert!(names.insert(pr.name), "{} twice in {}", pr.name, cat.name);
                let mut s = NewDocSettings::default();
                s.apply_preset(pr.width, pr.height, pr.unit, pr.dpi);
                assert!(s.size_px().is_ok(), "{} / {}", cat.name, pr.name);
            }
        }
    }

    #[test]
    fn standard_sizes_come_out_right() {
        // The dialog starts from a square post, not from paper.
        let mut s = NewDocSettings::default();
        assert_eq!(s.size_px(), Ok((1080, 1080)));
        s.apply_preset(210.0, 297.0, Unit::Mm, 300.0); // A4 @ 300 dpi
        assert_eq!(s.size_px(), Ok((2480, 3508)));
        s.apply_preset(1920.0, 1080.0, Unit::Px, 72.0);
        assert_eq!(s.size_px(), Ok((1920, 1080)));
        s.apply_preset(8.5, 11.0, Unit::In, 300.0);
        assert_eq!(s.size_px(), Ok((2550, 3300)));
    }

    #[test]
    fn orientation_units_dpi_and_aspect_lock() {
        let mut s = NewDocSettings::default();
        s.apply_preset(210.0, 297.0, Unit::Mm, 300.0); // A4
        assert!(s.is_portrait());
        s.set_portrait(false);
        assert_eq!((s.width, s.height), (297.0, 210.0));
        s.set_portrait(false); // already landscape: unchanged
        assert_eq!((s.width, s.height), (297.0, 210.0));

        // Switching unit keeps the physical size.
        let before = s.size_px().unwrap();
        s.set_unit(Unit::In);
        assert!((s.width - 11.693).abs() < 0.01, "{}", s.width);
        assert_eq!(s.size_px().unwrap(), before);
        s.set_unit(Unit::Px);
        assert_eq!((s.width, s.height), (3508.0, 2480.0));

        // With the lock, the other side follows.
        s.lock_aspect = true;
        s.set_width(1754.0);
        assert_eq!(s.height, 1240.0);
        s.set_height(620.0);
        assert_eq!(s.width, 877.0);
        s.lock_aspect = false;
        s.set_width(100.0);
        assert_eq!(s.height, 620.0);

        s.set_dpi(1.0e9);
        assert_eq!(s.dpi, 2400.0);
        s.set_dpi(-5.0);
        assert_eq!(s.dpi, 1.0);
    }

    #[test]
    fn impossible_sizes_are_explained() {
        let mut s = NewDocSettings::default();
        s.apply_preset(0.0, 100.0, Unit::Px, 72.0);
        assert!(s.size_px().is_err());
        s.apply_preset(f64::NAN, 100.0, Unit::Px, 72.0);
        assert!(s.size_px().is_err());
        s.apply_preset(100_000.0, 10.0, Unit::Px, 72.0);
        assert!(s.size_px().unwrap_err().contains("at most"));
        s.apply_preset(20_000.0, 20_000.0, Unit::Px, 72.0);
        assert!(s.size_px().unwrap_err().contains("megapixels"));
        assert!(s.create().is_err());
    }

    #[test]
    fn a_created_document_has_a_white_or_transparent_background() {
        let mut s = NewDocSettings::default();
        s.apply_preset(64.0, 48.0, Unit::Px, 72.0);
        let white = s.create().unwrap();
        assert_eq!(white.canvas_size(), (64, 48));
        let id = white.roots()[0];
        assert_eq!(
            white.pixels(id).unwrap().pixel(63, 47),
            [255, 255, 255, 255]
        );
        s.transparent = true;
        let clear = s.create().unwrap();
        let id = clear.roots()[0];
        assert_eq!(clear.pixels(id).unwrap().pixel(10, 10)[3], 0);
    }

    #[test]
    fn user_presets_persist_replace_and_ignore_bad_lines() {
        let dir = std::env::temp_dir().join(format!("nvp-presets-{}", std::process::id()));
        let file = dir.join("presets.txt");
        let mut presets = UserPresets::load(Some(file.clone()));
        assert!(presets.items().is_empty());
        let mk = |name: &str, w: f64| UserPreset {
            name: name.into(),
            width: w,
            height: 600.0,
            unit: Unit::Px,
            dpi: 72.0,
        };
        presets.add(mk("Thumbs", 1280.0));
        presets.add(mk("Other", 500.0));
        presets.add(mk("Thumbs", 1000.0)); // same name: replaced
        assert_eq!(presets.items().len(), 2);

        let back = UserPresets::load(Some(file.clone()));
        assert_eq!(back.items(), presets.items());
        assert_eq!(back.items()[0].width, 1000.0);

        std::fs::write(
            &file,
            "good|10|20|mm|300\nno unit|1|2|furlong|72\nnan|NaN|2|px|72\nneg|-1|2|px|72\n|1|2|px|72\nshort|1\nbig|9e99|2|px|72\ndpi|1|2|px|0\n",
        )
        .unwrap();
        let loaded = UserPresets::load(Some(file.clone()));
        assert_eq!(loaded.items().len(), 1);
        assert_eq!(loaded.items()[0].name, "good");

        let mut loaded = loaded;
        loaded.remove("good");
        assert!(UserPresets::load(Some(file)).items().is_empty());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn screens_and_social_media_come_first_and_paper_comes_last() {
        let names: Vec<&str> = CATEGORIES.iter().map(|c| c.name).collect();
        assert_eq!(names[0], "Web and social");
        assert_eq!(names[1], MEME_CATEGORY);
        assert_eq!(names[2], "Screen");
        assert_eq!(*names.last().expect("categories"), "Print");
        assert!(
            names.iter().position(|n| *n == "Print") > names.iter().position(|n| *n == "Photo"),
            "{names:?}"
        );
        // The dialog opens on a square post, selected in the first category.
        let d = NewDocDialog::default();
        assert_eq!(
            d.picked,
            Some(("Web and social".into(), "Square post".into()))
        );
        assert_eq!(d.category, "Web and social");
        assert_eq!(d.settings.size_px(), Ok((1080, 1080)));
        assert!(!d.startup && d.scroll_to.is_none() && !d.pinned);
        // A4 is still there, under Print.
        assert!(
            CATEGORIES
                .iter()
                .any(|c| c.name == "Print" && c.presets.iter().any(|p| p.name == "A4"))
        );
    }

    fn text_of(out: &egui::FullOutput) -> String {
        fn walk(shape: &egui::Shape, out: &mut String) {
            match shape {
                egui::Shape::Text(t) => {
                    out.push_str(t.galley.text());
                    out.push('\n');
                }
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        let mut s = String::new();
        out.shapes.iter().for_each(|c| walk(&c.shape, &mut s));
        s
    }

    fn draw_dialog(app: &mut crate::app::Ui) -> String {
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1400.0, 900.0),
            )),
            ..Default::default()
        };
        let mut text = String::new();
        for _ in 0..2 {
            let mut out = ctx.run_ui(raw.clone(), |ui| {
                let ctx = ui.ctx().clone();
                show(&ctx, app);
            });
            out.textures_delta.clear();
            text = text_of(&out);
        }
        text
    }

    #[test]
    fn the_start_up_dialog_can_be_cancelled_like_the_ordinary_one() {
        let mut app = crate::app::Ui::new();
        app.new_dialog = Some(NewDocDialog {
            startup: true,
            ..Default::default()
        });
        let text = draw_dialog(&mut app);
        assert!(text.contains("choose a size to begin"), "{text}");
        assert!(text.contains("Recent documents"), "{text}");
        assert!(text.contains("Create Document"));
        assert!(text.contains("Cancel"), "a size is asked for, not forced");
        assert!(app.new_dialog.is_some(), "drawing it does not close it");
        // Every category is on the one page (the first ones at least), in order.
        let web = text.find("Web and social").expect("first category");
        let screen = text.find("Screen").expect("second category");
        assert!(web < screen);

        let mut app = crate::app::Ui::new();
        app.new_dialog = Some(NewDocDialog::default());
        let text = draw_dialog(&mut app);
        assert!(text.contains("Cancel"));
        assert!(!text.contains("choose a size to begin"));
    }

    #[test]
    fn cancelling_at_start_up_leaves_no_page_and_new_makes_one() {
        let mut app = crate::app::Ui::new();
        app.start_empty();
        assert!(!app.has_document);
        assert!(!app.is_dirty());
        assert_eq!(app.title(), "Norse Vecpixel");
        // Nothing can be changed or saved without a document.
        let before = app.doc.revision();
        app.exec(nvp_core::SetSelection::new(
            "Select all",
            Some(nvp_core::TiledMask::all(4, 4)),
        ));
        assert_eq!(app.doc.revision(), before);
        assert!(app.message.is_some());
        // New makes the page the user chose, not a default one.
        let mut dialog = NewDocDialog::default();
        assert!(finish_create(&mut app, &mut dialog));
        assert!(app.has_document);
        assert_eq!(app.doc.canvas_size(), (1080, 1080));
        // Close goes back to the empty workspace.
        app.perform(crate::app::Request::Close);
        assert!(!app.has_document);
    }

    #[test]
    fn creating_a_document_keeps_unsaved_work_in_its_own_tab() {
        let mut app = crate::app::Ui::new();
        app.saved_revision = app.doc.revision();
        let id = app.doc.walk()[0];
        app.doc
            .pixels_mut(id)
            .expect("pixels")
            .set_pixel(1, 1, [9, 9, 9, 255]);
        assert!(app.is_dirty());
        let before = app.doc.canvas_size();

        assert!(finish_create(&mut app, &mut NewDocDialog::default()));
        assert_eq!(app.confirm, None, "nothing is asked");
        assert_eq!(app.docs.len(), 2);
        assert_eq!(app.active, 1);
        assert_eq!(app.doc.canvas_size(), (1080, 1080));
        assert!(!app.is_dirty());

        // The first document is intact in its tab, unsaved changes and all.
        app.switch_to(0);
        assert_eq!(app.doc.canvas_size(), before);
        assert!(app.is_dirty());
        let id = app.doc.walk()[0];
        assert_eq!(
            app.doc.pixels(id).expect("pixels").pixel(1, 1),
            [9, 9, 9, 255]
        );
        assert_eq!(app.tab_info(1).0, "Untitled");

        // Each tab has its own undo history.
        app.add_layer(LayerKind::Pixel);
        assert_eq!(app.history.labels().count(), 1);
        app.switch_to(1);
        assert_eq!(app.history.labels().count(), 0);
        app.switch_to(0);
        assert_eq!(app.history.labels().count(), 1);

        // The start-up dialog fills the empty workspace instead of adding a tab.
        let mut first = crate::app::Ui::new();
        first.start_empty();
        let mut startup = NewDocDialog {
            startup: true,
            ..Default::default()
        };
        assert!(finish_create(&mut first, &mut startup));
        assert_eq!(first.docs.len(), 1);
        // A bad size is reported in the dialog instead.
        let mut bad = NewDocDialog::default();
        bad.settings.width = 0.0;
        let mut app = crate::app::Ui::new();
        assert!(!finish_create(&mut app, &mut bad));
        assert!(bad.error.is_some());
    }

    #[test]
    fn opening_a_file_while_the_start_up_dialog_waits_answers_it() {
        let mut app = crate::app::Ui::new();
        app.new_dialog = Some(NewDocDialog {
            startup: true,
            ..Default::default()
        });
        app.new_confirmed = true;
        app.create_document(nvp_core::Document::new(40, 30, 72.0));
        assert!(app.new_dialog.is_none());
        assert!(!app.new_confirmed);
        // Same when a document arrives some other way (a file is opened).
        app.new_dialog = Some(NewDocDialog::default());
        app.create_document(nvp_core::Document::new(20, 20, 72.0));
        assert!(app.new_dialog.is_none());
    }

    #[test]
    fn the_dialog_shrinks_to_fit_a_small_window() {
        assert_eq!(dialog_size(egui::vec2(2500.0, 1400.0)), (1080.0, 760.0));
        assert_eq!(dialog_size(egui::vec2(900.0, 700.0)), (780.0, 640.0));
        assert_eq!(dialog_size(egui::vec2(1024.0, 700.0)), (904.0, 640.0));
        // Never taller than the window (the footer must stay in reach) ...
        assert_eq!(dialog_size(egui::vec2(840.0, 420.0)), (720.0, 388.0));
        assert_eq!(dialog_size(egui::vec2(1280.0, 640.0)), (1080.0, 580.0));
        // ... down to a floor for absurdly small windows.
        assert_eq!(dialog_size(egui::vec2(100.0, 100.0)), (660.0, MIN_HEIGHT));
        // The gallery keeps room for at least one tile column even at the smallest size.
        let (w, _) = dialog_size(egui::vec2(0.0, 0.0));
        assert!(w - (SETTINGS_WIDTH + 160.0) >= 128.0 + 30.0);
    }

    /// Every visible piece of text of the dialog drawn in a window of `size`: the text and the
    /// part of it that is not clipped away.
    fn visible_texts(app: &mut crate::app::Ui, size: egui::Vec2) -> Vec<(String, egui::Rect)> {
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            ..Default::default()
        };
        let mut found = Vec::new();
        for _ in 0..3 {
            let mut out = ctx.run_ui(raw.clone(), |ui| {
                let ctx = ui.ctx().clone();
                show(&ctx, app);
            });
            out.textures_delta.clear();
            found.clear();
            fn walk(shape: &egui::Shape, clip: egui::Rect, out: &mut Vec<(String, egui::Rect)>) {
                match shape {
                    egui::Shape::Text(t) => {
                        let r = t.galley.rect.translate(t.pos.to_vec2()).intersect(clip);
                        if r.is_positive() && !t.galley.text().trim().is_empty() {
                            out.push((t.galley.text().to_string(), r));
                        }
                    }
                    egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, clip, out)),
                    _ => {}
                }
            }
            for c in &out.shapes {
                walk(&c.shape, c.clip_rect, &mut found);
            }
        }
        found
    }

    /// Enter makes the document when nothing holds the keyboard, and does nothing while a field
    /// is being edited (there Enter confirms the field).
    #[test]
    fn enter_creates_the_document_unless_a_field_holds_the_keyboard() {
        let enter = |focus: bool| {
            let mut app = crate::app::Ui::new();
            app.new_dialog = Some(NewDocDialog::default());
            let before = app.docs.len();
            let ctx = egui::Context::default();
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1400.0, 900.0),
                )),
                ..Default::default()
            };
            for _ in 0..2 {
                let mut out = ctx.run_ui(raw.clone(), |ui| {
                    let ctx = ui.ctx().clone();
                    show(&ctx, &mut app);
                });
                out.textures_delta.clear();
            }
            if focus {
                ctx.memory_mut(|m| m.request_focus(egui::Id::new("some_field")));
            }
            let mut raw = raw;
            raw.events.push(egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            });
            let mut out = ctx.run_ui(raw, |ui| {
                let ctx = ui.ctx().clone();
                show(&ctx, &mut app);
            });
            out.textures_delta.clear();
            (
                app.new_dialog.is_none(),
                app.docs.len() != before || app.has_document,
            )
        };
        let (closed, made) = enter(false);
        assert!(closed && made, "Enter with no field focused creates");
        let (closed, _) = enter(true);
        assert!(
            !closed,
            "Enter while a field has the keyboard leaves the dialog open"
        );
    }

    /// In a 1024 x 700 window the dialog leaves some of the window showing on each side, and the
    /// page size row (width, link, height) stays inside the settings column and the dialog.
    #[test]
    fn the_page_size_fields_fit_the_dialog_in_a_small_window() {
        for size in [egui::vec2(1024.0, 700.0), egui::vec2(800.0, 600.0)] {
            let mut app = crate::app::Ui::new();
            app.new_dialog = Some(NewDocDialog::default());
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                ..Default::default()
            };
            let mut nodes: Vec<(String, egui::Rect)> = Vec::new();
            for _ in 0..4 {
                let mut out = ctx.run_ui(raw.clone(), |ui| {
                    let ctx = ui.ctx().clone();
                    crate::theme::apply(&ctx, crate::theme::Mode::Dark);
                    show(&ctx, &mut app);
                });
                out.textures_delta.clear();
                if let Some(u) = &out.platform_output.accesskit_update {
                    nodes = u
                        .nodes
                        .iter()
                        .filter_map(|(_, n)| {
                            let b = n.bounds()?;
                            Some((
                                n.label()?.to_string(),
                                egui::Rect::from_min_max(
                                    egui::pos2(b.x0 as f32, b.y0 as f32),
                                    egui::pos2(b.x1 as f32, b.y1 as f32),
                                ),
                            ))
                        })
                        .collect();
                }
            }
            let dialog = ctx
                .memory(|m| m.area_rect(egui::Id::new("new_document_modal")))
                .expect("shown");
            if size.x >= 1000.0 {
                assert!(
                    dialog.left() >= 40.0 && dialog.right() <= size.x - 40.0,
                    "{size:?}: the dialog fills the window: {dialog:?}"
                );
            }
            let inner = dialog.shrink(crate::dialogshell::MARGIN - 12.0);
            let find = |want: &str| {
                nodes
                    .iter()
                    .find(|(n, _)| n == want)
                    .map(|(_, r)| *r)
                    .unwrap_or_else(|| panic!("no {want}"))
            };
            let (w, h) = (find("Page width"), find("Page height"));
            assert!(w.right() < h.left(), "{size:?}: {w:?} {h:?}");
            for (name, r) in [
                ("Page width", w),
                ("Page height", h),
                ("Units", find("Units")),
            ] {
                assert!(
                    r.right() <= inner.right() + 0.5,
                    "{size:?}: {name} {r:?} passes the dialog's margin {inner:?}"
                );
            }
        }
    }

    /// The dialog has a close cross in its title row, and a click on it closes the dialog.
    #[test]
    fn the_close_cross_closes_the_dialog() {
        let mut app = crate::app::Ui::new();
        app.new_dialog = Some(NewDocDialog::default());
        let mut rig = crate::colourfield_tests::Rig::new();
        fn draw(app: &mut crate::app::Ui) -> impl FnMut(&mut egui::Ui) + '_ {
            move |u: &mut egui::Ui| {
                let ctx = u.ctx().clone();
                show(&ctx, app);
            }
        }
        for _ in 0..3 {
            rig.frame(vec![], &mut draw(&mut app));
        }
        let cross = rig.find("Close");
        rig.click(cross.center(), &mut draw(&mut app));
        assert!(app.new_dialog.is_none(), "the cross closed the dialog");
    }

    #[test]
    fn the_footer_never_covers_the_settings_in_a_low_window() {
        for height in [480.0f32, 560.0, 640.0, 720.0, 900.0] {
            let mut app = crate::app::Ui::new();
            app.new_dialog = Some(NewDocDialog::default());
            let texts = visible_texts(&mut app, egui::vec2(1280.0, height));
            let find = |want: &str| {
                texts
                    .iter()
                    .find(|(t, _)| t.contains(want))
                    .map(|(_, r)| *r)
                    .unwrap_or_else(|| panic!("{height}: no '{want}' in {texts:?}"))
            };
            let create = find("Create Document");
            let save = find("Save this size as");
            assert!(
                create.bottom() <= height + 0.5 && save.bottom() <= height + 0.5,
                "{height}: the footer is below the window"
            );
            let footer_top = create.top().min(save.top());
            for (t, r) in &texts {
                if t.contains("Create Document")
                    || t.contains("Save this size as")
                    || t.contains("Save to My Presets")
                    || t.contains("Cancel")
                    || t.contains("Preset name")
                {
                    continue;
                }
                assert!(
                    !r.intersects(create) && !r.intersects(save),
                    "{height}: '{t}' ({r:?}) lies under the footer"
                );
                // Text above the footer row may not reach into it (overlap within a row of
                // the footer itself is not possible: those are skipped above).
                if r.center().y < footer_top {
                    assert!(
                        r.bottom() <= footer_top + 0.5,
                        "{height}: '{t}' ({r:?}) runs into the footer at {footer_top}"
                    );
                }
            }
        }
    }

    /// The outer rectangle of the dialog after a few frames in a 1400 x 900 window.
    fn dialog_rect(app: &mut crate::app::Ui) -> egui::Rect {
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1400.0, 900.0),
            )),
            ..Default::default()
        };
        for _ in 0..3 {
            let mut out = ctx.run_ui(raw.clone(), |ui| {
                let ctx = ui.ctx().clone();
                crate::theme::apply(&ctx, crate::theme::Mode::Dark);
                show(&ctx, app);
            });
            out.textures_delta.clear();
        }
        ctx.memory(|m| m.area_rect(egui::Id::new("new_document_modal")))
            .expect("shown")
    }

    /// After a search is cleared, the category list follows the gallery again: it marks the
    /// first category, not the one a click or the search left behind.
    #[test]
    fn clearing_the_search_lets_the_category_list_follow_the_gallery() {
        let mut app = crate::app::Ui::new();
        app.new_dialog = Some(NewDocDialog {
            category: "Print".into(),
            pinned: true,
            ..Default::default()
        });
        let ctx = egui::Context::default();
        let frame = |events: Vec<egui::Event>, app: &mut crate::app::Ui| {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1400.0, 900.0),
                )),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| {
                let ctx = ui.ctx().clone();
                show(&ctx, app);
            });
            out.textures_delta.clear();
            out
        };
        let mut hint = None;
        for _ in 0..3 {
            let out = frame(vec![], &mut app);
            fn walk(shape: &egui::Shape, out: &mut Option<egui::Rect>) {
                match shape {
                    egui::Shape::Text(t) if t.galley.text() == "Search sizes" => {
                        *out = Some(t.galley.rect.translate(t.pos.to_vec2()));
                    }
                    egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                    _ => {}
                }
            }
            out.shapes.iter().for_each(|c| walk(&c.shape, &mut hint));
        }
        let at = hint.expect("the search box").center();
        let press = |down: bool| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed: down,
            modifiers: egui::Modifiers::NONE,
        };
        frame(vec![egui::Event::PointerMoved(at)], &mut app);
        frame(vec![press(true)], &mut app);
        frame(vec![press(false)], &mut app);
        frame(vec![egui::Event::Text("a4".into())], &mut app);
        frame(vec![], &mut app);
        assert_eq!(app.new_dialog.as_ref().expect("open").search, "a4");
        let key = |k: egui::Key, down: bool| egui::Event::Key {
            key: k,
            physical_key: None,
            pressed: down,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        for _ in 0..2 {
            frame(vec![key(egui::Key::Backspace, true)], &mut app);
            frame(vec![key(egui::Key::Backspace, false)], &mut app);
        }
        frame(vec![], &mut app);
        frame(vec![], &mut app);
        let d = app.new_dialog.as_ref().expect("open");
        assert!(d.search.is_empty(), "{:?}", d.search);
        assert_eq!(d.category, CATEGORIES[0].name);
    }

    /// Picking another size never makes the dialog wider or narrower.
    #[test]
    fn the_dialog_keeps_its_width_whatever_size_is_picked() {
        let mut app = crate::app::Ui::new();
        app.new_dialog = Some(NewDocDialog::default());
        let first = dialog_rect(&mut app);
        let mut bad = Vec::new();
        for c in CATEGORIES {
            for p in c.presets {
                let mut d = NewDocDialog::default();
                d.settings.apply_preset(p.width, p.height, p.unit, p.dpi);
                d.picked = Some((c.name.to_string(), p.name.to_string()));
                app.new_dialog = Some(d);
                let r = dialog_rect(&mut app);
                if (r.width() - first.width()).abs() >= 0.5 {
                    bad.push(format!("{} / {}: {}", c.name, p.name, r.width()));
                }
            }
        }
        assert!(bad.is_empty(), "first {}: {bad:?}", first.width());
    }
}
