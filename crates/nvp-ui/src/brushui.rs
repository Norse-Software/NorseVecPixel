//! The Brushes panel (browse, search, pick), the brush editing dialog (change a brush, Save to
//! overwrite your own brush, Save As to make a new one) and import / export of brush files.

use crate::theme::FieldExt as _;
use std::collections::HashMap;

use egui::{Color32, RichText, Sense, TextureHandle, TextureOptions, Vec2};
use nvp_io::brushes::{BrushPreset, BrushSettings};

use crate::app::{FileAction, Ui};
use crate::brushlib::{self, BrushLibrary, BrushRef, MY_BRUSHES};
use crate::theme::Named;

/// Which brushes the Export button writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ExportScope {
    #[default]
    ThisBrush,
    AllMine,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum DialogTab {
    #[default]
    General,
    Dynamics,
    /// The dab shape (tip picture).
    Texture,
    Stabiliser,
    /// Symmetry is a canvas setting, not part of the brush; shown here for convenience.
    Symmetry,
    WetEdges,
    Paper,
    Dual,
    Mixer,
}

impl DialogTab {
    pub const ALL: [(DialogTab, &'static str); 9] = [
        (DialogTab::General, "General"),
        (DialogTab::Dynamics, "Dynamics"),
        (DialogTab::Texture, "Shape"),
        (DialogTab::Stabiliser, "Stabiliser"),
        (DialogTab::Symmetry, "Symmetry"),
        (DialogTab::WetEdges, "Wet edges"),
        (DialogTab::Paper, "Texture"),
        (DialogTab::Dual, "Dual brush"),
        (DialogTab::Mixer, "Mixer"),
    ];
}

/// Built-in brush textures (own procedural pictures).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuiltinTexture {
    Paper,
    Canvas,
}

pub struct BrushDialog {
    pub tab: DialogTab,
    /// The name the brush will be saved under.
    pub name: String,
    /// Set while the "Save As" name is being asked for.
    pub save_as: Option<String>,
    pub error: Option<String>,
    preview: Option<(String, TextureHandle)>,
}

impl BrushDialog {
    pub fn new(name: String) -> Self {
        Self {
            tab: DialogTab::General,
            name,
            save_as: None,
            error: None,
            preview: None,
        }
    }
}

/// Textures of brush strokes, by a key made from the brush's settings.
#[derive(Default)]
pub struct Previews(HashMap<String, TextureHandle>);

const PREVIEW_W: u32 = 150;
const PREVIEW_H: u32 = 34;
const MAX_PREVIEWS: usize = 300;

/// Cheap fingerprint of a picture.
fn fingerprint(seed: u64, data: &[u8]) -> u64 {
    data.iter().fold(seed, |h, b| {
        h.wrapping_mul(1_099_511_628_211)
            .wrapping_add(u64::from(*b))
    })
}

fn key_of(preset: &BrushPreset) -> String {
    let settings: &BrushSettings = &preset.settings;
    let tip = preset
        .tip
        .as_ref()
        .map_or(0, |t| fingerprint(u64::from(t.side), &t.data));
    let dual = preset
        .dual_tip
        .as_ref()
        .map_or(0, |t| fingerprint(u64::from(t.side), &t.data));
    let tex = preset.texture.as_ref().map_or(0, |t| {
        fingerprint(u64::from(t.width) << 16 | u64::from(t.height), &t.data)
    });
    format!("{settings:?}/{tip}/{dual}/{tex}")
}

fn texture_for(
    ctx: &egui::Context,
    cache: &mut HashMap<String, TextureHandle>,
    preset: &BrushPreset,
    (w, h): (u32, u32),
) -> TextureHandle {
    let key = format!("{w}x{h}/{}", key_of(preset));
    if let Some(t) = cache.get(&key) {
        return t.clone();
    }
    if cache.len() >= MAX_PREVIEWS {
        cache.clear();
    }
    let rgba = brushlib::preview_stroke(preset, w, h);
    let image = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
    let tex = ctx.load_texture("brush-preview", image, TextureOptions::LINEAR);
    cache.insert(key, tex.clone());
    tex
}

impl Ui {
    /// Makes brush `r` the one painted with: its settings, and its tip, replace the live ones
    /// (the colour stays).
    pub fn select_brush(&mut self, r: BrushRef) {
        // The pick is for the chosen tool's own brush.
        self.sync_tool_brush();
        let Some(preset) = self.brush_lib.get(&r).cloned() else {
            return;
        };
        self.apply_preset(&preset);
        self.brush_origin = Some(r);
    }

    fn apply_preset(&mut self, preset: &BrushPreset) {
        let erase = self.brush.erase;
        self.brush = brushlib::to_brush(&preset.settings, self.brush.color);
        self.brush.erase = erase;
        self.brush_style = brushlib::style_of(preset);
        self.mixer_carry = None;
    }

    /// The brush as it is now, as a preset named `name`.
    pub fn live_preset(&self, name: &str, category: &str) -> BrushPreset {
        let mut preset = brushlib::preset_of(&self.brush, &self.brush_style);
        preset.name = name.into();
        preset.category = category.into();
        preset
    }

    /// Uses a picture as the second (dual) tip of the live brush, turning the dual brush on.
    pub fn load_dual_tip(&mut self, path: &std::path::Path) -> Result<String, String> {
        let img = nvp_io::read_image(path).map_err(|e| e.to_string())?;
        let tip = nvp_io::brushes::tip_from_picture(img.width, img.height, &img.data)
            .ok_or("That picture cannot be used as a brush shape")?;
        let tip = nvp_raster::Tip::new(tip.side, tip.data).ok_or("That picture is too large")?;
        let dual = self.brush_style.dual.get_or_insert_with(Default::default);
        dual.tip = Some(std::sync::Arc::new(tip));
        Ok("Second brush shape loaded".into())
    }

    /// Uses a picture (reduced to at most 1024 px) as the texture of the live brush.
    pub fn load_brush_texture(&mut self, path: &std::path::Path) -> Result<String, String> {
        let img = nvp_io::read_image(path).map_err(|e| e.to_string())?;
        let name = path
            .file_stem()
            .map_or("Texture".to_string(), |s| s.to_string_lossy().into_owned());
        let (w, h, data) = fit_rgba(
            img.width,
            img.height,
            img.data,
            nvp_raster::MAX_TEXTURE_SIDE,
        );
        let pattern = nvp_raster::TexturePattern::from_rgba(name, w, h, &data)
            .ok_or("That picture cannot be used as a texture")?;
        self.set_brush_texture(pattern);
        Ok("Brush texture loaded".into())
    }

    /// Uses one of the pattern library's pictures as the texture of the live brush.
    pub fn brush_texture_from_pattern(&mut self, index: usize) -> Result<String, String> {
        self.patterns.ensure_loaded();
        let item = self
            .patterns
            .items
            .get(index)
            .ok_or("There is no such pattern")?;
        let img = &item.image;
        let pattern = nvp_raster::TexturePattern::from_rgba(
            img.name.clone(),
            img.width,
            img.height,
            &img.rgba,
        )
        .ok_or("That pattern cannot be used as a texture")?;
        let message = format!("Brush texture: {}", img.name);
        self.set_brush_texture(pattern);
        Ok(message)
    }

    /// One of the built-in textures as the texture of the live brush.
    pub fn brush_texture_builtin(&mut self, which: BuiltinTexture) {
        let t = match which {
            BuiltinTexture::Paper => brushlib::paper_texture(),
            BuiltinTexture::Canvas => brushlib::canvas_texture(),
        };
        if let Some(p) = nvp_raster::TexturePattern::new(t.name, t.width, t.height, t.data) {
            self.set_brush_texture(p);
        }
    }

    /// Replaces the texture picture, keeping the other texture settings.
    fn set_brush_texture(&mut self, pattern: nvp_raster::TexturePattern) {
        let pattern = std::sync::Arc::new(pattern);
        match &mut self.brush_style.texture {
            Some(t) => t.pattern = pattern,
            None => self.brush_style.texture = Some(nvp_raster::BrushTexture::new(pattern)),
        }
    }

    /// Whether the live brush differs from the brush it was picked from.
    pub fn brush_modified(&self) -> bool {
        let Some(origin) = self
            .brush_origin
            .as_ref()
            .and_then(|r| self.brush_lib.get(r))
        else {
            return false;
        };
        let live = brushlib::preset_of(&self.brush, &self.brush_style);
        live.settings != origin.settings
            || live.tip != origin.tip
            || live.dual_tip != origin.dual_tip
            || live.texture != origin.texture
    }

    pub fn open_brush_dialog(&mut self) {
        self.sync_tool_brush();
        let name = self
            .brush_origin
            .as_ref()
            .and_then(|r| self.brush_lib.get(r))
            .map_or_else(|| "My brush".to_string(), |p| p.name.clone());
        self.brush_dialog = Some(BrushDialog::new(name));
    }

    /// Save: writes the live brush over the user brush it came from.
    pub fn save_brush(&mut self, name: &str) -> Result<String, String> {
        let Some(BrushRef::User(id)) = self.brush_origin.clone() else {
            return Err("Built-in brushes cannot be changed: use Save As".into());
        };
        let category = self
            .brush_lib
            .get(&BrushRef::User(id.clone()))
            .map_or(MY_BRUSHES.to_string(), |p| p.category.clone());
        let mut preset = self.live_preset(name, &category);
        if let Some(old) = self.brush_lib.get(&BrushRef::User(id.clone())) {
            preset.author = old.author.clone();
            preset.licence = old.licence.clone();
        }
        self.brush_lib.overwrite(&id, preset)?;
        Ok(format!("Saved \"{name}\""))
    }

    /// Save As: the live brush becomes a new brush of the user's and is selected. The brush it
    /// was made from stays as it was.
    pub fn save_brush_as(&mut self, name: &str) -> Result<String, String> {
        let preset = self.live_preset(name, MY_BRUSHES);
        let id = self.brush_lib.add(preset)?;
        self.brush_origin = Some(BrushRef::User(id));
        Ok(format!("Saved a new brush \"{name}\""))
    }

    pub fn delete_user_brush(&mut self, id: &str) {
        self.brush_lib.delete(id);
        if self.brush_origin == Some(BrushRef::User(id.to_string())) {
            self.brush_origin = None;
        }
    }

    pub fn import_brushes(&mut self, path: &std::path::Path) -> Result<String, String> {
        let ids = self.brush_lib.import(path)?;
        if let Some(first) = ids.first() {
            self.select_brush(BrushRef::User(first.clone()));
        }
        self.brush_category = None;
        Ok(format!("Imported {} brush(es)", ids.len()))
    }

    pub fn export_brushes(&mut self, path: &std::path::Path) -> Result<String, String> {
        let brushes: Vec<BrushPreset> = match self.brush_export_scope {
            ExportScope::ThisBrush => {
                let name = self
                    .brush_origin
                    .as_ref()
                    .and_then(|r| self.brush_lib.get(r))
                    .map_or("My brush".to_string(), |p| p.name.clone());
                vec![self.live_preset(&name, MY_BRUSHES)]
            }
            ExportScope::AllMine => self
                .brush_lib
                .user()
                .iter()
                .map(|u| u.preset.clone())
                .collect(),
        };
        if brushes.is_empty() {
            return Err("You have no brushes of your own to export yet".into());
        }
        nvp_io::brushes::write_brushes(path, &brushes).map_err(|e| e.to_string())?;
        Ok(format!("Exported {} brush(es)", brushes.len()))
    }

    /// Uses a picture as the dab shape of the live brush.
    pub fn load_brush_tip(&mut self, path: &std::path::Path) -> Result<String, String> {
        let img = nvp_io::read_image(path).map_err(|e| e.to_string())?;
        let tip = nvp_io::brushes::tip_from_picture(img.width, img.height, &img.data)
            .ok_or("That picture cannot be used as a brush shape")?;
        let tip = nvp_raster::Tip::new(tip.side, tip.data).ok_or("That picture is too large")?;
        self.brush_style.tip = Some(std::sync::Arc::new(tip));
        Ok("Brush shape loaded".into())
    }
}

/// An RGBA picture reduced (by box averaging) so neither side exceeds `max`.
fn fit_rgba(w: u32, h: u32, data: Vec<u8>, max: u32) -> (u32, u32, Vec<u8>) {
    if w <= max && h <= max {
        return (w, h, data);
    }
    let f = w.max(h).div_ceil(max);
    let (nw, nh) = (w.div_ceil(f), h.div_ceil(f));
    let mut out = vec![0u8; (nw * nh * 4) as usize];
    for y in 0..nh {
        for x in 0..nw {
            let mut sum = [0u32; 4];
            let mut n = 0;
            for sy in (y * f)..((y + 1) * f).min(h) {
                for sx in (x * f)..((x + 1) * f).min(w) {
                    let i = ((sy * w + sx) * 4) as usize;
                    for c in 0..4 {
                        sum[c] += u32::from(data[i + c]);
                    }
                    n += 1;
                }
            }
            let o = ((y * nw + x) * 4) as usize;
            for c in 0..4 {
                out[o + c] = (sum[c] / n.max(1)) as u8;
            }
        }
    }
    (nw, nh, out)
}

// ---------- the panel ----------

pub fn panel(ui: &mut egui::Ui, app: &mut Ui) {
    app.sync_tool_brush();
    crate::theme::label_as(
        ui.add_field(
            egui::TextEdit::singleline(&mut app.brush_filter)
                .hint_text("Search")
                .desired_width(f32::INFINITY),
        ),
        "Search brushes",
    );
    let mut cats = vec!["All".to_string()];
    cats.extend(app.brush_lib.categories());
    let current = app.brush_category.clone().unwrap_or_else(|| "All".into());
    let combo = egui::ComboBox::from_id_salt("brush_category")
        .selected_text(current.clone())
        .width(ui.available_width() - 8.0)
        .show_ui(ui, |ui| {
            for c in cats {
                if ui.selectable_label(c == current, &c).clicked() {
                    app.brush_category = (c != "All").then_some(c);
                }
            }
        });
    crate::theme::label_as(combo.response, "Brush category");

    let needle = app.brush_filter.trim().to_lowercase();
    let shown: Vec<(BrushRef, BrushPreset)> = app
        .brush_lib
        .all()
        .into_iter()
        .filter(|(_, p)| {
            let cat = if p.category.is_empty() {
                brushlib::IMPORTED
            } else {
                &p.category
            };
            app.brush_category.as_deref().is_none_or(|c| c == cat)
                && (needle.is_empty() || p.name.to_lowercase().contains(&needle))
        })
        .map(|(r, p)| (r, p.clone()))
        .collect();

    let list_height = (ui.available_height() - 34.0).max(60.0);
    let mut pick: Option<BrushRef> = None;
    let mut edit = false;
    let mut delete: Option<String> = None;
    let mut export: Option<ExportScope> = None;
    let ctx = ui.ctx().clone();
    egui::ScrollArea::vertical()
        .max_height(list_height)
        .auto_shrink([false, false])
        .show_rows(ui, 62.0, shown.len(), |ui, rows| {
            for (r, p) in &shown[rows] {
                let (rect, resp) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 60.0), Sense::click());
                let selected = app.brush_origin.as_ref() == Some(r);
                let bg = if selected {
                    ui.visuals().selection.bg_fill
                } else if resp.hovered() {
                    ui.visuals().widgets.hovered.bg_fill
                } else {
                    Color32::TRANSPARENT
                };
                ui.painter().rect_filled(rect, 3.0, bg);
                let tex = texture_for(&ctx, &mut app.brush_previews.0, p, (PREVIEW_W, PREVIEW_H));
                let img_rect = egui::Rect::from_min_size(
                    rect.min + Vec2::new(4.0, 2.0),
                    Vec2::new(PREVIEW_W as f32, PREVIEW_H as f32),
                );
                ui.painter()
                    .rect_filled(img_rect, 3.0, crate::theme::preview_plate());
                ui.painter().image(
                    tex.id(),
                    img_rect,
                    egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
                ui.painter().text(
                    egui::pos2(rect.left() + 6.0, rect.bottom() - 3.0),
                    egui::Align2::LEFT_BOTTOM,
                    format!("{:.0}", p.settings.size),
                    egui::FontId::proportional(10.0),
                    if selected {
                        crate::theme::tokens().text_dim
                    } else {
                        crate::theme::tokens().text_faint
                    },
                );
                ui.painter().text(
                    egui::pos2(rect.left() + 38.0, rect.bottom() - 3.0),
                    egui::Align2::LEFT_BOTTOM,
                    &p.name,
                    egui::FontId::proportional(12.0),
                    crate::theme::tokens().text,
                );
                if resp.clicked() {
                    pick = Some(r.clone());
                }
                if resp.double_clicked() {
                    pick = Some(r.clone());
                    edit = true;
                }
                resp.context_menu(|ui| {
                    if ui.button("Edit...").clicked() {
                        pick = Some(r.clone());
                        edit = true;
                        ui.close();
                    }
                    if let BrushRef::User(id) = r {
                        if ui.button("Export...").clicked() {
                            pick = Some(r.clone());
                            export = Some(ExportScope::ThisBrush);
                            ui.close();
                        }
                        if ui.button("Delete").clicked() {
                            delete = Some(id.clone());
                            ui.close();
                        }
                    }
                });
            }
            if shown.is_empty() {
                ui.weak("No brushes match");
            }
        });

    ui.horizontal(|ui| {
        use crate::icons::Icon;
        let button = |ui: &mut egui::Ui, icon: Icon, tip: &str| {
            let b = egui::Button::image(icon.image(16.0, crate::theme::tokens().text))
                .min_size(Vec2::new(28.0, 26.0));
            let r = ui.add(b);
            crate::panels::tip_left(ui, &r, tip);
            r
        };
        if button(ui, Icon::Pencil, "Edit the selected brush").clicked() {
            edit = true;
        }
        if button(ui, Icon::FolderOpen, "Import brushes from a file").clicked() {
            app.ask_for_path(FileAction::ImportBrushes);
        }
        let export_button =
            egui::Button::image(Icon::Save.image(16.0, crate::theme::tokens().text))
                .min_size(Vec2::new(28.0, 26.0));
        let (r, _) = egui::containers::menu::MenuButton::from_button(export_button).ui(ui, |ui| {
            if ui.button("This brush").clicked() {
                export = Some(ExportScope::ThisBrush);
                ui.close();
            }
            if ui
                .add_enabled(
                    !app.brush_lib.user().is_empty(),
                    egui::Button::new("All my brushes"),
                )
                .clicked()
            {
                export = Some(ExportScope::AllMine);
                ui.close();
            }
        });
        crate::panels::tip_left(ui, &r, "Export brushes to a file");
    });

    if let Some(r) = pick {
        app.select_brush(r);
    }
    if let Some(id) = delete {
        app.delete_user_brush(&id);
    }
    if edit {
        app.open_brush_dialog();
    }
    if let Some(scope) = export {
        app.brush_export_scope = scope;
        app.ask_for_path(FileAction::ExportBrushes);
    }
}

// ---------- the editing dialog ----------

pub fn dialog(ctx: &egui::Context, app: &mut Ui) {
    let Some(mut d) = app.brush_dialog.take() else {
        return;
    };
    let mut close = false;
    let mut reset = false;
    let mut save = false;
    let mut ask_save_as = false;
    let mut do_save_as: Option<String> = None;
    let mut cancel_save_as = false;
    let is_user = matches!(app.brush_origin, Some(BrushRef::User(_)));
    let modified = app.brush_modified();

    // The stroke preview follows the live brush.
    let live = brushlib::preset_of(&app.brush, &app.brush_style);
    let pkey = key_of(&live);
    if d.preview.as_ref().is_none_or(|(k, _)| *k != pkey) {
        let rgba = brushlib::preview_stroke(&live, 520, 90);
        let image = egui::ColorImage::from_rgba_unmultiplied([520, 90], &rgba);
        d.preview = Some((
            pkey,
            ctx.load_texture("brush-dialog-preview", image, TextureOptions::LINEAR),
        ));
    }

    let editing = format!(
        "Editing \"{}\"{}",
        d.name,
        if modified { " (changed)" } else { "" }
    );
    crate::dialogshell::window(ctx, "Brush", "brush_dialog")
        .fixed_size([600.0, 500.0])
        .show(ctx, |ui| {
            if crate::dialogshell::title_row(ui, "Brush", Some(&editing), true) {
                close = true;
            }
            if let Some((_, tex)) = &d.preview {
                let (rect, _) = ui.allocate_exact_size(Vec2::new(540.0, 90.0), Sense::hover());
                ui.painter().rect_filled(rect, 3.0, crate::theme::preview_plate());
                ui.painter().image(
                    tex.id(),
                    egui::Rect::from_center_size(rect.center(), Vec2::new(520.0, 90.0)),
                    egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
            // Two fixed rows: a wrapped row put the last tab of the first row on the edge, where
            // hovering it moved it to the next row and away from the pointer (it could not be
            // clicked).
            for row in DialogTab::ALL.chunks(5) {
                ui.horizontal(|ui| {
                    for &(tab, name) in row {
                        ui.selectable_value(&mut d.tab, tab, name);
                    }
                });
            }
            ui.separator();
            ui.set_min_height(250.0);
            let page_top = ui.cursor().min.y;
            let has_tip = app.brush_style.tip.is_some();
            egui::Grid::new("brush_dialog_grid")
                .num_columns(2)
                .spacing([12.0, 8.0])
                .show(ui, |ui| match d.tab {
                    DialogTab::General => {
                        ui.label("Name");
                        ui.add_field(egui::TextEdit::singleline(&mut d.name).desired_width(300.0)).named("Name");
                        ui.end_row();

                        ui.label("Size");
                        let mut size = app.brush.radius * 2.0;
                        if ui
                            .add(crate::slider::Slider::new(&mut size, 1.0..=400.0).suffix(" px").logarithmic(true)).named("Size")
                            .changed()
                        {
                            app.brush.radius = (size / 2.0).max(0.5);
                        }
                        ui.end_row();

                        ui.label("Hardness");
                        let mut hardness = app.brush.hardness * 100.0;
                        if ui
                            .add_enabled(
                                !has_tip,
                                crate::slider::Slider::new(&mut hardness, 0.0..=100.0).suffix(" %"),
                            ).named("Hardness")
                            .on_disabled_hover_text("A brush with its own shape has no hardness")
                            .changed()
                        {
                            app.brush.hardness = hardness / 100.0;
                        }
                        ui.end_row();

                        ui.label("Opacity");
                        let mut v = app.brush.opacity * 100.0;
                        if ui.add(crate::slider::Slider::new(&mut v, 1.0..=100.0).suffix(" %")).named("Opacity").changed() {
                            app.brush.opacity = v / 100.0;
                        }
                        ui.end_row();

                        ui.label("Flow");
                        let mut v = app.brush.flow * 100.0;
                        if ui.add(crate::slider::Slider::new(&mut v, 1.0..=100.0).suffix(" %")).named("Flow").changed() {
                            app.brush.flow = v / 100.0;
                        }
                        ui.end_row();

                        ui.label("Spacing");
                        let mut v = app.brush_style.spacing * 100.0;
                        if ui
                            .add(crate::slider::Slider::new(&mut v, 1.0..=300.0).suffix(" %").logarithmic(true)).named("Spacing")
                            .changed()
                        {
                            app.brush_style.spacing = v / 100.0;
                        }
                        ui.end_row();

                        ui.label("Roundness");
                        let mut v = app.brush.roundness * 100.0;
                        if ui.add(crate::slider::Slider::new(&mut v, 5.0..=100.0).suffix(" %")).named("Roundness").changed() {
                            app.brush.roundness = v / 100.0;
                        }
                        ui.end_row();

                        ui.label("Rotation");
                        let mut v = app.brush.angle;
                        if ui.add(crate::slider::Slider::new(&mut v, -180.0..=180.0).suffix(" deg")).named("Rotation").changed() {
                            app.brush.angle = v;
                        }
                        ui.end_row();
                    }
                    DialogTab::Dynamics => {
                        ui.label("Size variation");
                        let mut v = app.brush_style.size_jitter * 100.0;
                        if ui.add(crate::slider::Slider::new(&mut v, 0.0..=100.0).suffix(" %")).named("Size variation").changed() {
                            app.brush_style.size_jitter = v / 100.0;
                        }
                        ui.end_row();

                        ui.label("Flow variation");
                        let mut v = app.brush_style.flow_jitter * 100.0;
                        if ui.add(crate::slider::Slider::new(&mut v, 0.0..=100.0).suffix(" %")).named("Flow variation").changed() {
                            app.brush_style.flow_jitter = v / 100.0;
                        }
                        ui.end_row();

                        ui.label("Scatter");
                        let mut v = app.brush_style.scatter * 100.0;
                        if ui.add(crate::slider::Slider::new(&mut v, 0.0..=200.0).suffix(" %")).named("Scatter").changed() {
                            app.brush_style.scatter = v / 100.0;
                        }
                        ui.end_row();
                    }
                    DialogTab::Texture => {
                        ui.label("Dab shape");
                        ui.label(if has_tip { "A picture" } else { "Round" });
                        ui.end_row();
                    }
                    DialogTab::Stabiliser => stabiliser_rows(ui, app),
                    DialogTab::Symmetry => {
                        ui.label("Symmetry");
                        // The grid's label column already says "Symmetry".
                        ui.horizontal(|ui| crate::symmetryui::controls(ui, app));
                        ui.end_row();
                    }
                    DialogTab::WetEdges => wet_rows(ui, app),
                    DialogTab::Paper => texture_rows(ui, app),
                    DialogTab::Dual => dual_rows(ui, app),
                    DialogTab::Mixer => mixer_rows(ui, app),
                });
            match d.tab {
                DialogTab::Symmetry => {
                    ui.weak("Symmetry belongs to the canvas, not to the brush: it is not saved with brushes. Drag the round handle on the canvas to move the centre (it snaps to the middle).");
                }
                DialogTab::Stabiliser => {
                    ui.weak("Rope: the brush follows on a string and ignores small wobbles. Smooth: the brush eases towards the pointer. On release the brush catches up.");
                }
                DialogTab::WetEdges => {
                    ui.weak("Wet edges thin the middle of a stroke and darken its rim, like watercolour. The stroke's opacity becomes a ceiling.");
                }
                DialogTab::Paper => texture_buttons(ui, app),
                DialogTab::Dual => dual_buttons(ui, app),
                DialogTab::Mixer => {
                    ui.weak("The brush picks up the colour already on the layer and mixes it into its own paint, in linear light.");
                }
                _ => {}
            }
            if d.tab == DialogTab::Texture {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.button("Round").clicked() {
                        app.brush_style.tip = None;
                    }
                    if ui.button("From picture...").clicked() {
                        app.ask_for_path(FileAction::BrushTip);
                    }
                });
                ui.weak("A picture with transparency uses its alpha as the shape; otherwise dark parts paint.");
                if let Some(t) = &app.brush_style.tip {
                    let side = t.side();
                    let rgba: Vec<u8> = t.data().iter().flat_map(|v| [255, 255, 255, *v]).collect();
                    let image = egui::ColorImage::from_rgba_unmultiplied([side as usize, side as usize], &rgba);
                    let tex = ctx.load_texture("brush-tip", image, TextureOptions::NEAREST);
                    ui.add_space(4.0);
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(96.0), Sense::hover());
                    ui.painter().rect_filled(rect, 2.0, crate::theme::preview_plate());
                    ui.painter().image(
                        tex.id(),
                        rect,
                        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                }
            }
            if let Some(e) = &d.error {
                ui.colored_label(crate::theme::tokens().danger, e);
            }
            if !is_user {
                ui.label(RichText::new("This is a built-in brush: Save As makes your own copy.").weak());
            }
            if let Some(name) = d.save_as.as_mut() {
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label("New brush name");
                    let r = ui.add_field(egui::TextEdit::singleline(name).desired_width(220.0)).named("New brush name");
                    r.request_focus();
                    let go = ui.button("Save").clicked()
                        || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                    if go {
                        do_save_as = Some(name.clone());
                    }
                    if ui.button("Cancel").clicked() {
                        cancel_save_as = true;
                    }
                });
            } else {
                // The page area keeps the height of the tallest page seen so far, so the
                // window (centred) does not jump and move the tabs away from the pointer.
                let key = egui::Id::new("brush_dialog_page_height");
                let used = ui.cursor().min.y - page_top;
                let tallest = ui.data(|d| d.get_temp::<f32>(key)).unwrap_or(0.0).max(used);
                ui.data_mut(|d| d.insert_temp(key, tallest));
                if tallest > used {
                    ui.add_space(tallest - used);
                }
                crate::dialogshell::footer(
                    ui,
                    |ui| {
                        reset = ui
                            .add(crate::dialogshell::secondary_button("Reset"))
                            .clicked();
                    },
                    |ui| {
                        if ui
                            .add(crate::dialogshell::secondary_button("Close"))
                            .clicked()
                        {
                            close = true;
                        }
                        if ui
                            .add(crate::dialogshell::secondary_button("Save As..."))
                            .on_hover_text("Keep the changes as a new brush")
                            .clicked()
                        {
                            ask_save_as = true;
                        }
                        if ui
                            .add_enabled(is_user, crate::dialogshell::secondary_button("Save"))
                            .on_hover_text("Write the changes into this brush")
                            .on_disabled_hover_text(
                                "Built-in brushes cannot be changed: use Save As",
                            )
                            .clicked()
                        {
                            save = true;
                        }
                    },
                );
            }
        });

    if cancel_save_as {
        d.save_as = None;
    }
    if reset && let Some(r) = app.brush_origin.clone() {
        app.select_brush(r);
    }
    if save {
        match app.save_brush(&d.name) {
            Ok(m) => {
                app.message = Some(m);
                d.error = None;
            }
            Err(e) => d.error = Some(e),
        }
    }
    if ask_save_as {
        d.save_as = Some(format!("{} copy", d.name));
    }
    if let Some(name) = do_save_as {
        match app.save_brush_as(name.trim()) {
            Ok(m) => {
                app.message = Some(m);
                d.name = name.trim().to_string();
                d.save_as = None;
                d.error = None;
            }
            Err(e) => d.error = Some(e),
        }
    }
    if crate::dialogshell::escape_pressed(ctx) {
        close = true;
    }
    if !close {
        app.brush_dialog = Some(d);
    }
}

// ---------- engine v2 controls ----------

/// A percentage slider over a 0..=1 value; true when it changed.
fn percent(ui: &mut egui::Ui, value: &mut f32, max: f32, name: &str) -> bool {
    let mut v = *value * 100.0;
    let changed = ui
        .add(crate::slider::Slider::new(&mut v, 0.0..=max * 100.0).suffix(" %"))
        .named(name)
        .changed();
    if changed {
        *value = v / 100.0;
    }
    changed
}

/// The stabiliser method and strength (options bar and dialog).
pub fn stabiliser_controls(ui: &mut egui::Ui, app: &mut Ui) {
    let s = &mut app.brush_style.stabiliser;
    egui::ComboBox::from_id_salt("stabiliser_mode")
        .selected_text(s.mode.label())
        .width(80.0)
        .show_ui(ui, |ui| {
            for m in nvp_raster::StabMode::ALL {
                ui.selectable_value(&mut s.mode, m, m.label());
            }
        })
        .response
        .named("Stabiliser")
        .on_hover_text("Smooth the path of the brush: Rope ignores small wobbles, Smooth eases in");
    if s.mode != nvp_raster::StabMode::Off {
        if s.strength <= 0.0 {
            s.strength = 0.5;
        }
        percent(ui, &mut s.strength, 1.0, "Stabiliser strength");
    }
}

fn stabiliser_rows(ui: &mut egui::Ui, app: &mut Ui) {
    ui.label("Stabiliser");
    ui.horizontal(|ui| stabiliser_controls(ui, app));
    ui.end_row();
}

fn wet_rows(ui: &mut egui::Ui, app: &mut Ui) {
    ui.label("Wet edges");
    percent(ui, &mut app.brush_style.wet_edges, 1.0, "Wet edges");
    ui.end_row();
}

fn texture_rows(ui: &mut egui::Ui, app: &mut Ui) {
    ui.label("Texture");
    let name = app
        .brush_style
        .texture
        .as_ref()
        .map_or("None".to_string(), |t| t.pattern.name.clone());
    ui.label(name);
    ui.end_row();
    let Some(t) = app.brush_style.texture.as_mut() else {
        return;
    };
    ui.label("Mode");
    egui::ComboBox::from_id_salt("brush_texture_mode")
        .selected_text(t.mode.label())
        .show_ui(ui, |ui| {
            for m in nvp_raster::TextureMode::ALL {
                ui.selectable_value(&mut t.mode, m, m.label());
            }
        })
        .response
        .named("Texture mode");
    ui.end_row();
    ui.label("Depth");
    percent(ui, &mut t.depth, 1.0, "Texture depth");
    ui.end_row();
    ui.label("Scale");
    ui.add(
        crate::slider::Slider::new(&mut t.scale, 0.1..=10.0)
            .logarithmic(true)
            .suffix(" x"),
    )
    .named("Texture scale");
    ui.end_row();
    ui.label("Rotation");
    ui.add(crate::slider::Slider::new(&mut t.rotation, -180.0..=180.0).suffix(" deg"))
        .named("Texture rotation");
    ui.end_row();
    ui.label("Options");
    ui.horizontal(|ui| {
        ui.checkbox(&mut t.invert, "Invert");
        ui.checkbox(&mut t.each_dab, "Texture each dab")
            .on_hover_text("On: every dab is textured, overlapping dabs fill in the grain. Off: the whole stroke is textured once.");
    });
    ui.end_row();
}

fn texture_buttons(ui: &mut egui::Ui, app: &mut Ui) {
    ui.add_space(4.0);
    let mut pick: Option<usize> = None;
    ui.horizontal_wrapped(|ui| {
        if ui.button("None").clicked() {
            app.brush_style.texture = None;
        }
        if ui.button("Paper").clicked() {
            app.brush_texture_builtin(BuiltinTexture::Paper);
        }
        if ui.button("Canvas").clicked() {
            app.brush_texture_builtin(BuiltinTexture::Canvas);
        }
        app.patterns.ensure_loaded();
        let names: Vec<String> = app
            .patterns
            .items
            .iter()
            .map(|i| i.image.name.clone())
            .collect();
        egui::ComboBox::from_id_salt("brush_texture_pattern")
            .selected_text("From the pattern library")
            .show_ui(ui, |ui| {
                for (i, n) in names.iter().enumerate() {
                    if ui.selectable_label(false, n).clicked() {
                        pick = Some(i);
                    }
                }
            })
            .response
            .named("Texture from the pattern library");
        if ui.button("From picture...").clicked() {
            app.ask_for_path(FileAction::BrushTexture);
        }
    });
    if let Some(i) = pick {
        match app.brush_texture_from_pattern(i) {
            Ok(m) | Err(m) => app.message = Some(m),
        }
    }
    ui.weak("Bright parts of the texture let paint through, dark parts hold it back. The texture is fixed to the layer, so strokes line up.");
}

fn dual_rows(ui: &mut egui::Ui, app: &mut Ui) {
    ui.label("Dual brush");
    let mut on = app.brush_style.dual.is_some();
    if ui.checkbox(&mut on, "On").named("Dual brush").changed() {
        app.brush_style.dual = on.then(nvp_raster::DualBrush::default);
    }
    ui.end_row();
    let Some(d) = app.brush_style.dual.as_mut() else {
        return;
    };
    ui.label("Mode");
    egui::ComboBox::from_id_salt("dual_mode")
        .selected_text(d.mode.label())
        .show_ui(ui, |ui| {
            for m in nvp_raster::DualMode::ALL {
                ui.selectable_value(&mut d.mode, m, m.label());
            }
        })
        .response
        .named("Dual mode");
    ui.end_row();
    ui.label("Size");
    percent(ui, &mut d.size, 2.0, "Dual size");
    ui.end_row();
    ui.label("Spacing");
    percent(ui, &mut d.spacing, 3.0, "Dual spacing");
    ui.end_row();
    ui.label("Scatter");
    percent(ui, &mut d.scatter, 4.0, "Dual scatter");
    ui.end_row();
    ui.label("Hardness");
    percent(ui, &mut d.hardness, 1.0, "Dual hardness");
    ui.end_row();
}

fn dual_buttons(ui: &mut egui::Ui, app: &mut Ui) {
    if app.brush_style.dual.is_none() {
        return;
    }
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label("Second shape");
        if ui.button("Round").clicked()
            && let Some(d) = app.brush_style.dual.as_mut()
        {
            d.tip = None;
        }
        if ui.button("Same as the brush").clicked() {
            let tip = app.brush_style.tip.clone();
            if let Some(d) = app.brush_style.dual.as_mut() {
                d.tip = tip;
            }
        }
        if ui.button("From picture...").clicked() {
            app.ask_for_path(FileAction::DualTip);
        }
    });
    ui.weak("A second shape is stamped along the stroke with its own size, spacing and scatter; only where both meet (multiply) does paint land.");
}

fn mixer_rows(ui: &mut egui::Ui, app: &mut Ui) {
    ui.label("Mixer brush");
    let mut on = app.brush_style.mixer.is_some();
    if ui.checkbox(&mut on, "On").named("Mixer brush").changed() {
        app.brush_style.mixer = on.then(nvp_raster::Mixer::default);
        app.mixer_carry = None;
    }
    ui.end_row();
    let Some(m) = app.brush_style.mixer.as_mut() else {
        return;
    };
    ui.label("Wet");
    percent(ui, &mut m.wet, 1.0, "Wet");
    ui.end_row();
    ui.label("Load");
    percent(ui, &mut m.load, 1.0, "Load");
    ui.end_row();
    ui.label("Mix");
    percent(ui, &mut m.mix, 1.0, "Mix");
    ui.end_row();
    ui.label("Clean");
    ui.checkbox(&mut m.clean, "Clean the brush after every stroke")
        .named("Clean");
    ui.end_row();
}

pub fn new_library(extra: &[std::path::PathBuf]) -> BrushLibrary {
    BrushLibrary::load_with(BrushLibrary::default_dir(), extra)
}
