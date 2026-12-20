//! Exporting: slices (named rectangles), export presets, and the Export panel. What is saved
//! with the document lives in `nvp_core::export`; this module plans the files, runs the Slice
//! tool and draws the panel. The pictures themselves are made in `app.rs` (they need the GPU).

use crate::theme::FieldExt as _;
use std::path::{Path, PathBuf};

use egui::{Color32, Pos2, Rect, Response, Stroke, Vec2};
use nvp_core::export::{MAX_SCALE, MIN_SCALE};
use nvp_core::{ExportPreset, ExportSetup, LayerId, OutFormat, SetExportSetup};

use crate::app::Ui;
use crate::canvas::Xf;
use crate::theme::Named;

/// Which sources an export covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    All,
    Slices,
    Pages,
    Whole,
    Layers,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Slice(u32),
    Page(usize),
    Whole,
    Layer(LayerId),
}

/// One file to write.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub source: Source,
    pub name: String,
    /// The area of the canvas (x, y, width, height).
    pub rect: (i32, i32, u32, u32),
    pub preset: ExportPreset,
    pub file: PathBuf,
}

/// What `plan` found out besides the files.
#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    pub items: Vec<Item>,
    /// Things that could not be exported, said in plain words.
    pub skipped: Vec<String>,
}

/// A page as the planner needs it.
pub struct PageInfo {
    pub name: String,
    pub rect: (i32, i32, u32, u32),
}

/// A layer as the planner needs it: its name and the canvas area it covers.
pub struct LayerInfo {
    pub id: LayerId,
    pub name: String,
    pub rect: Option<(i32, i32, u32, u32)>,
}

/// Works out the files an export writes: one per source and preset, named by the template, never
/// two with the same name.
pub fn plan(
    setup: &ExportSetup,
    doc_name: &str,
    folder: &Path,
    canvas: (u32, u32),
    pages: &[PageInfo],
    layers: &[LayerInfo],
    scope: Scope,
) -> Plan {
    let mut out = Plan::default();
    let mut used = std::collections::HashSet::new();
    let want = |s: Scope| scope == Scope::All || scope == s;
    let mut add = |out: &mut Plan,
                   source: Source,
                   name: &str,
                   rect: (i32, i32, u32, u32),
                   ids: &[u32],
                   raster_only: bool| {
        for id in ids {
            let Some(p) = setup.preset(*id) else { continue };
            if raster_only && !p.format.is_raster() {
                out.skipped.push(format!(
                    "{name}: {} is only written for the whole picture",
                    p.format.label()
                ));
                continue;
            }
            let stem = setup.file_stem(doc_name, name, p);
            let mut file = folder.join(format!("{stem}.{}", p.format.extension()));
            let mut n = 2;
            while !used.insert(file.clone()) {
                file = folder.join(format!("{stem}-{n}.{}", p.format.extension()));
                n += 1;
            }
            out.items.push(Item {
                source,
                name: name.to_string(),
                rect,
                preset: p.clone(),
                file,
            });
        }
    };
    if want(Scope::Slices) {
        for s in &setup.slices {
            add(
                &mut out,
                Source::Slice(s.id),
                &s.name,
                (s.x, s.y, s.width, s.height),
                &s.presets,
                true,
            );
        }
    }
    if want(Scope::Pages) {
        for (i, p) in pages.iter().enumerate() {
            add(
                &mut out,
                Source::Page(i),
                &p.name,
                p.rect,
                &setup.pages,
                true,
            );
        }
    }
    if want(Scope::Whole) {
        add(
            &mut out,
            Source::Whole,
            doc_name,
            (0, 0, canvas.0, canvas.1),
            &setup.whole,
            false,
        );
    }
    if want(Scope::Layers) {
        for l in layers {
            match l.rect {
                Some(r) => add(
                    &mut out,
                    Source::Layer(l.id),
                    &l.name,
                    r,
                    &setup.layers,
                    true,
                ),
                None => out.skipped.push(format!("{}: nothing to show", l.name)),
            }
        }
    }
    out
}

/// The profile of a preset by its label.
pub fn profile_of(label: &str) -> nvp_color::icc::Profile {
    nvp_color::icc::Profile::ALL
        .into_iter()
        .find(|p| p.label() == label)
        .unwrap_or(nvp_color::icc::Profile::Srgb)
}

// ------------------------------------------------------------------------- the Slice tool

/// A slice being drawn or changed: the rectangle as it is now (canvas pixels, end exclusive).
#[derive(Clone, Debug)]
pub struct SliceDrag {
    /// `None` while a new slice is drawn.
    id: Option<u32>,
    /// Which edges move: -1 left/top, 1 right/bottom, 0 none; (0, 0) moves the whole slice.
    hx: i8,
    hy: i8,
    start: (i32, i32, i32, i32),
    grab: (f32, f32),
    draft: (i32, i32, i32, i32),
}

fn norm(r: (i32, i32, i32, i32)) -> (i32, i32, i32, i32) {
    let (x0, x1) = (r.0.min(r.2), r.0.max(r.2));
    let (y0, y1) = (r.1.min(r.3), r.1.max(r.3));
    (x0, y0, x1.max(x0 + 1), y1.max(y0 + 1))
}

fn slice_rect(s: &nvp_core::Slice) -> (i32, i32, i32, i32) {
    (s.x, s.y, s.x + s.width as i32, s.y + s.height as i32)
}

/// A slice as drawn: its id (none while being made), its rectangle and its label.
type DrawnSlice = (Option<u32>, (i32, i32, i32, i32), String);

const HANDLE: f32 = 7.0;

/// Which handle of the rectangle (screen points) a position is on: (hx, hy), or (0, 0) inside.
fn grab_part(r: (i32, i32, i32, i32), pos: Pos2, xf: Xf) -> Option<(i8, i8)> {
    let tl = xf.to_screen(r.0 as f32, r.1 as f32);
    let br = xf.to_screen(r.2 as f32, r.3 as f32);
    let rect = Rect::from_two_pos(tl, br);
    let near = |a: f32, b: f32| (a - b).abs() <= HANDLE;
    let hx = if near(pos.x, rect.min.x) {
        -1
    } else if near(pos.x, rect.max.x) {
        1
    } else {
        0
    };
    let hy = if near(pos.y, rect.min.y) {
        -1
    } else if near(pos.y, rect.max.y) {
        1
    } else {
        0
    };
    let in_x = pos.x >= rect.min.x - HANDLE && pos.x <= rect.max.x + HANDLE;
    let in_y = pos.y >= rect.min.y - HANDLE && pos.y <= rect.max.y + HANDLE;
    if !(in_x && in_y) {
        return None;
    }
    Some((hx, hy))
}

impl Ui {
    /// Asks for the pictures of `scope` (Export Everything, the buttons of the Export panel).
    /// With a folder in the export setup they are written at once; without one the folder
    /// window opens first and the export runs once a folder is chosen (the folder is kept in
    /// the setup). Closing the folder window does nothing.
    pub fn request_export(&mut self, scope: Scope) {
        self.export_settle(false);
        if !self.has_document {
            self.message = Some("Create or open a document first".into());
            return;
        }
        if self.export_edit().folder.trim().is_empty() {
            self.folder_target = Some(crate::app::FolderTarget::ExportThen(scope));
            self.ask_for_path(crate::app::FileAction::PickFolder);
            return;
        }
        self.export_request = Some(scope);
    }

    /// The setup being edited: the draft while one is in progress, else the document's.
    pub fn export_edit(&self) -> ExportSetup {
        match &self.export_draft {
            Some((epoch, s)) if *epoch == self.epoch => s.clone(),
            _ => self.doc.export_setup().clone(),
        }
    }

    /// Puts an edited setup in place: kept as a draft while the pointer or the keyboard is busy
    /// with it, then made one undo step.
    pub fn export_set(&mut self, setup: ExportSetup, busy: bool) {
        if &setup == self.doc.export_setup() {
            self.export_draft = None;
            return;
        }
        if busy {
            self.export_draft = Some((self.epoch, setup));
        } else {
            self.export_draft = None;
            self.exec(SetExportSetup::new(setup));
        }
    }

    /// Makes a draft permanent once nothing is being dragged or typed any more.
    pub fn export_settle(&mut self, busy: bool) {
        if busy {
            return;
        }
        if let Some((epoch, s)) = self.export_draft.take()
            && epoch == self.epoch
            && &s != self.doc.export_setup()
        {
            self.exec(SetExportSetup::new(s));
        }
    }

    pub fn delete_slice(&mut self, id: u32) {
        let mut s = self.export_edit();
        s.slices.retain(|x| x.id != id);
        if self.selected_slice == Some(id) {
            self.selected_slice = None;
        }
        self.export_set(s, false);
    }
}

/// Mouse handling of the Slice tool: drag on empty canvas to make a slice, click one to select
/// it, drag it to move it, drag a handle of the selected one to resize it.
pub fn slice_input(response: &Response, ui: &egui::Ui, app: &mut Ui, xf: Xf) {
    use egui::PointerButton::Primary;
    let Some(pos) = ui.input(|i| i.pointer.interact_pos()) else {
        return;
    };
    let p = xf.to_doc(pos);
    let pixel = |v: f32| v.round() as i32;
    if response.drag_started_by(Primary) {
        let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or(pos);
        let o = xf.to_doc(origin);
        let setup = app.export_edit();
        // The selected slice's handles first, then any slice under the pointer.
        let mut found = None;
        let order: Vec<&nvp_core::Slice> = setup
            .slices
            .iter()
            .filter(|s| Some(s.id) == app.selected_slice)
            .chain(
                setup
                    .slices
                    .iter()
                    .filter(|s| Some(s.id) != app.selected_slice),
            )
            .collect();
        for s in order {
            let r = slice_rect(s);
            if let Some((hx, hy)) = grab_part(r, origin, xf) {
                let selected = Some(s.id) == app.selected_slice;
                // Edges only count on the selected slice; others are grabbed by their inside.
                let inside = o.0 >= r.0 as f32
                    && o.0 <= r.2 as f32
                    && o.1 >= r.1 as f32
                    && o.1 <= r.3 as f32;
                if selected || inside {
                    found = Some((s.id, if selected { (hx, hy) } else { (0, 0) }, r));
                    break;
                }
            }
        }
        app.slice_drag = Some(match found {
            Some((id, (hx, hy), r)) => {
                app.selected_slice = Some(id);
                SliceDrag {
                    id: Some(id),
                    hx,
                    hy,
                    start: r,
                    grab: o,
                    draft: r,
                }
            }
            None => {
                let (x, y) = (pixel(o.0), pixel(o.1));
                SliceDrag {
                    id: None,
                    hx: 1,
                    hy: 1,
                    start: (x, y, x, y),
                    grab: o,
                    draft: (x, y, x + 1, y + 1),
                }
            }
        });
    }
    if response.clicked_by(Primary) && app.slice_drag.is_none() {
        let setup = app.export_edit();
        app.selected_slice = setup
            .slices
            .iter()
            .rev()
            .find(|s| {
                let r = slice_rect(s);
                p.0 >= r.0 as f32 && p.0 <= r.2 as f32 && p.1 >= r.1 as f32 && p.1 <= r.3 as f32
            })
            .map(|s| s.id);
    }
    let Some(drag) = app.slice_drag.clone() else {
        return;
    };
    if ui.input(|i| i.pointer.primary_down()) {
        let (dx, dy) = (p.0 - drag.grab.0, p.1 - drag.grab.1);
        let s = drag.start;
        let mut r = s;
        if drag.id.is_none() {
            r = (s.0, s.1, pixel(p.0), pixel(p.1));
        } else if (drag.hx, drag.hy) == (0, 0) {
            let (mx, my) = (pixel(dx), pixel(dy));
            r = (s.0 + mx, s.1 + my, s.2 + mx, s.3 + my);
        } else {
            if drag.hx < 0 {
                r.0 = pixel(s.0 as f32 + dx);
            } else if drag.hx > 0 {
                r.2 = pixel(s.2 as f32 + dx);
            }
            if drag.hy < 0 {
                r.1 = pixel(s.1 as f32 + dy);
            } else if drag.hy > 0 {
                r.3 = pixel(s.3 as f32 + dy);
            }
        }
        app.slice_drag = Some(SliceDrag {
            draft: norm(r),
            ..drag
        });
        return;
    }
    // Let go: make it permanent.
    app.slice_drag = None;
    let (x0, y0, x1, y1) = drag.draft;
    let mut setup = app.export_edit();
    match drag.id {
        None => {
            if (x1 - x0) < 2 || (y1 - y0) < 2 {
                return; // a click, not a slice
            }
            let n = setup.slices.len() + 1;
            if let Some(id) = setup.add_slice(
                &format!("Slice {n}"),
                x0,
                y0,
                (x1 - x0) as u32,
                (y1 - y0) as u32,
            ) {
                app.selected_slice = Some(id);
                app.export_set(setup, false);
                app.panel_request = Some(crate::layout::PanelRequest::Show(
                    crate::panels::Tab::Export,
                ));
            } else {
                app.message = Some("That is the most slices a document can have".into());
            }
        }
        Some(id) => {
            if let Some(s) = setup.slices.iter_mut().find(|s| s.id == id) {
                s.x = x0;
                s.y = y0;
                s.width = (x1 - x0) as u32;
                s.height = (y1 - y0) as u32;
            }
            app.export_set(setup, false);
        }
    }
}

/// Draws the slices (and the one being dragged) over the canvas.
pub fn draw(painter: &egui::Painter, app: &Ui, xf: Xf, show: bool) {
    if !show {
        return;
    }
    let setup = app.export_edit();
    let accent = Color32::from_rgb(0xF0, 0x9A, 0x30);
    let mut rects: Vec<DrawnSlice> = setup
        .slices
        .iter()
        .map(|s| (Some(s.id), slice_rect(s), s.name.clone()))
        .collect();
    if let Some(d) = &app.slice_drag {
        match d.id {
            Some(id) => {
                for r in &mut rects {
                    if r.0 == Some(id) {
                        r.1 = d.draft;
                    }
                }
            }
            None => rects.push((None, d.draft, "New slice".into())),
        }
    }
    for (id, r, name) in rects {
        let rect = Rect::from_two_pos(
            xf.to_screen(r.0 as f32, r.1 as f32),
            xf.to_screen(r.2 as f32, r.3 as f32),
        );
        let selected = id.is_some() && id == app.selected_slice;
        painter.rect_filled(
            rect,
            0.0,
            accent.gamma_multiply(if selected { 0.18 } else { 0.08 }),
        );
        painter.rect_stroke(
            rect,
            0.0,
            Stroke::new(if selected { 2.0 } else { 1.2 }, accent),
            egui::StrokeKind::Inside,
        );
        let label = format!("{name}  {}x{}", r.2 - r.0, r.3 - r.1);
        // Dark letters on a light plate, readable on any picture.
        let font = egui::FontId::proportional(12.0);
        let galley = painter.layout_no_wrap(label, font, Color32::BLACK);
        let plate = Rect::from_min_size(
            rect.min + Vec2::new(2.0, 2.0),
            galley.size() + Vec2::new(6.0, 2.0),
        );
        painter.rect_filled(plate, 2.0, Color32::from_white_alpha(210));
        painter.galley(plate.min + Vec2::new(3.0, 1.0), galley, Color32::BLACK);
        if selected {
            for (x, y) in [
                (rect.min.x, rect.min.y),
                (rect.center().x, rect.min.y),
                (rect.max.x, rect.min.y),
                (rect.min.x, rect.center().y),
                (rect.max.x, rect.center().y),
                (rect.min.x, rect.max.y),
                (rect.center().x, rect.max.y),
                (rect.max.x, rect.max.y),
            ] {
                painter.rect_filled(
                    Rect::from_center_size(Pos2::new(x, y), Vec2::splat(7.0)),
                    1.0,
                    Color32::WHITE,
                );
            }
        }
    }
}

// ------------------------------------------------------------------------------ the panel

fn preset_toggles(ui: &mut egui::Ui, setup: &ExportSetup, ids: &mut Vec<u32>) {
    ui.horizontal_wrapped(|ui| {
        for p in &setup.presets {
            let mut on = ids.contains(&p.id);
            if ui.toggle_value(&mut on, &p.name).changed() {
                if on {
                    ids.push(p.id);
                } else {
                    ids.retain(|i| *i != p.id);
                }
            }
        }
    });
}

fn format_name(f: OutFormat) -> &'static str {
    f.label()
}

/// Edits one preset; `true` when its delete button was pressed.
fn preset_editor(ui: &mut egui::Ui, p: &mut ExportPreset) -> bool {
    let mut delete = false;
    let gap = ui.spacing().item_spacing.x;
    // Rows of a known width (a wrapped row of combo boxes grew past the dock): name, format and
    // scale; quality and colour profile; background and suffix.
    ui.horizontal(|ui| {
        if ui
            .small_button("x")
            .named("Delete preset")
            .on_hover_text("Delete this preset")
            .clicked()
        {
            delete = true;
        }
        let scale_w = if p.format.is_raster() {
            56.0 + gap
        } else {
            0.0
        };
        let name_w = (ui.available_width() - PRESET_FORMAT - scale_w - 2.0 * gap - 8.0).max(50.0);
        ui.add_field(egui::TextEdit::singleline(&mut p.name).desired_width(name_w))
            .named("Preset name");
        egui::ComboBox::from_id_salt(("fmt", p.id))
            .selected_text(format_name(p.format))
            .width(PRESET_FORMAT)
            .show_ui(ui, |ui| {
                for f in OutFormat::ALL {
                    ui.selectable_value(&mut p.format, f, f.label());
                }
            })
            .named("File format");
        if p.format.is_raster() {
            ui.add_sized(
                egui::vec2(56.0, crate::theme::CONTROL),
                |ui: &mut egui::Ui| {
                    ui.add_field(
                        egui::DragValue::new(&mut p.scale)
                            .range(MIN_SCALE..=MAX_SCALE)
                            .speed(0.01)
                            .suffix(" x"),
                    )
                },
            )
            .named("Scale");
        }
    });
    if p.format.is_raster() {
        ui.horizontal(|ui| {
            if p.format == OutFormat::Jpeg {
                let mut q = u32::from(p.jpeg_quality);
                ui.add_field(
                    egui::DragValue::new(&mut q)
                        .range(1..=100)
                        .prefix("quality "),
                )
                .named("JPEG quality");
                p.jpeg_quality = q as u8;
            }
            egui::ComboBox::from_id_salt(("prof", p.id))
                .selected_text(p.profile.clone())
                .width((ui.available_width() - 8.0).clamp(80.0, 140.0))
                .show_ui(ui, |ui| {
                    for pr in nvp_color::icc::Profile::ALL {
                        ui.selectable_value(&mut p.profile, pr.label().to_string(), pr.label());
                    }
                })
                .named("Colour profile");
        });
    }
    ui.horizontal(|ui| {
        if p.format.is_raster() {
            let mut bg = p.background.is_some();
            if ui.checkbox(&mut bg, "Background").changed() {
                p.background = bg.then_some([255, 255, 255]);
            }
            if let Some(c) = &mut p.background {
                ui.color_edit_button_srgb(c);
            }
        }
        ui.label("Suffix");
        ui.add_field(egui::TextEdit::singleline(&mut p.suffix).desired_width(50.0))
            .named("File name suffix");
    });
    delete
}

/// Width of a preset's format drop-down.
const PRESET_FORMAT: f32 = 70.0;

pub fn panel(ui: &mut egui::Ui, app: &mut Ui) {
    let before = app.export_edit();
    let mut s = before.clone();
    let mut request: Option<Scope> = None;
    let mut browse = false;
    let mut remove_preset = None;
    let mut remove_slice = None;
    ui.vertical(|ui| {
        // The fields take what the row leaves, so the panel fits the dock at any width.
        ui.horizontal(|ui| {
            ui.label("Folder");
            let browse_w = 72.0;
            let w = (ui.available_width() - browse_w - 2.0 * ui.spacing().item_spacing.x - 8.0)
                .max(60.0);
            ui.add_field(egui::TextEdit::singleline(&mut s.folder).desired_width(w))
                .named("Export folder");
            if ui.button("Browse…").clicked() {
                browse = true;
            }
        });
        ui.horizontal(|ui| {
            ui.label("File names");
            let w = (ui.available_width() - 8.0).clamp(60.0, 200.0);
            ui.add_field(egui::TextEdit::singleline(&mut s.template).desired_width(w))
                .named("File name template")
                .on_hover_text(
                    "{doc} the document, {name} the slice, page or layer, {suffix} of the preset",
                );
        });
        ui.separator();
        ui.strong("Presets");
        for p in &mut s.presets {
            if preset_editor(ui, p) {
                remove_preset = Some(p.id);
            }
            ui.add_space(2.0);
        }
        if ui.button("Add preset").clicked() {
            s.add_preset(ExportPreset::new(0, "New preset", OutFormat::Png, 1.0, ""));
        }
        ui.separator();
        ui.strong(format!("Slices ({})", s.slices.len()));
        if s.slices.is_empty() {
            ui.weak("Pick the Slice tool and drag on the canvas to make one.");
        }
        let presets = s.clone();
        for sl in &mut s.slices {
            let selected = app.selected_slice == Some(sl.id);
            ui.horizontal_wrapped(|ui| {
                if ui
                    .small_button("x")
                    .named("Delete slice")
                    .on_hover_text("Delete this slice")
                    .clicked()
                {
                    remove_slice = Some(sl.id);
                }
                if ui
                    .selectable_label(selected, "")
                    .named(&format!("Select slice {}", sl.name))
                    .clicked()
                {
                    app.selected_slice = Some(sl.id);
                }
                ui.add_field(egui::TextEdit::singleline(&mut sl.name).desired_width(100.0))
                    .named("Slice name");
                for (v, name) in [(&mut sl.x, "Slice X"), (&mut sl.y, "Slice Y")] {
                    ui.add_field(egui::DragValue::new(v).speed(1)).named(name);
                }
                let (mut w, mut h) = (sl.width, sl.height);
                ui.add_field(egui::DragValue::new(&mut w).range(1..=30000).prefix("w "))
                    .named("Slice width");
                ui.add_field(egui::DragValue::new(&mut h).range(1..=30000).prefix("h "))
                    .named("Slice height");
                sl.width = w;
                sl.height = h;
            });
            preset_toggles(ui, &presets, &mut sl.presets);
        }
        if !s.slices.is_empty() && ui.button("Export slices").clicked() {
            request = Some(Scope::Slices);
        }
        ui.separator();
        let pages = app.pages().len();
        ui.strong(format!("Pages ({pages})"));
        let presets = s.clone();
        preset_toggles(ui, &presets, &mut s.pages);
        if ui.button("Export pages").clicked() {
            request = Some(Scope::Pages);
        }
        ui.separator();
        ui.strong("Whole picture");
        let presets = s.clone();
        preset_toggles(ui, &presets, &mut s.whole);
        ui.weak("SVG writes the shapes, PDF all pages in one file.");
        if ui.button("Export whole picture").clicked() {
            request = Some(Scope::Whole);
        }
        ui.separator();
        let n = app.selection().len();
        ui.strong(format!("Selected layers ({n})"));
        let presets = s.clone();
        preset_toggles(ui, &presets, &mut s.layers);
        ui.weak("Each selected layer or group becomes its own file, cut to what it shows.");
        if ui
            .add_enabled(n > 0, egui::Button::new("Export selected layers"))
            .clicked()
        {
            request = Some(Scope::Layers);
        }
        ui.separator();
        if ui.button("Export everything").clicked() {
            request = Some(Scope::All);
        }
    });
    if let Some(id) = remove_preset {
        s.remove_preset(id);
    }
    if let Some(id) = remove_slice {
        s.slices.retain(|x| x.id != id);
        if app.selected_slice == Some(id) {
            app.selected_slice = None;
        }
    }
    let busy = ui.ctx().input(|i| i.pointer.any_down()) || ui.ctx().egui_wants_keyboard_input();
    if s != before {
        app.export_set(s, busy);
    } else {
        app.export_settle(busy);
    }
    if browse {
        app.folder_target = Some(crate::app::FolderTarget::Export);
        app.ask_for_path(crate::app::FileAction::PickFolder);
    }
    if let Some(scope) = request {
        app.request_export(scope);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_everything_without_a_folder_asks_for_one_and_then_exports() {
        use crate::app::{FileAction, FolderTarget};
        let mut ui = Ui::new();
        assert!(ui.export_edit().folder.trim().is_empty());
        ui.run_action(crate::keymap::Action::ExportEverything);
        assert_eq!(
            ui.export_request, None,
            "nothing is written without a folder"
        );
        assert_eq!(ui.folder_target, Some(FolderTarget::ExportThen(Scope::All)));
        assert!(
            matches!(ui.dialog, Some((FileAction::PickFolder, _))),
            "the folder window opens"
        );
        // Closing the folder window: nothing happens.
        ui.dialog = None;
        assert_eq!(ui.export_request, None);
        // Asked again and a folder chosen: it is kept and the export runs.
        ui.run_action(crate::keymap::Action::ExportEverything);
        ui.dialog = None;
        let msg = ui.folder_picked(PathBuf::from("/data/out")).expect("taken");
        assert!(msg.contains("/data/out"), "{msg}");
        assert_eq!(ui.export_edit().folder, "/data/out");
        assert_eq!(ui.export_request, Some(Scope::All));
        // With a folder the export runs at once.
        ui.export_request = None;
        ui.request_export(Scope::Slices);
        assert_eq!(ui.export_request, Some(Scope::Slices));
        assert!(ui.dialog.is_none());
    }

    fn pages() -> Vec<PageInfo> {
        vec![
            PageInfo {
                name: "Home".into(),
                rect: (0, 0, 100, 50),
            },
            PageInfo {
                name: "Home".into(),
                rect: (200, 0, 100, 50),
            },
        ]
    }

    #[test]
    fn the_plan_has_one_file_per_source_and_preset_and_never_repeats_a_name() {
        let mut s = ExportSetup::default();
        s.add_slice("hero", 0, 0, 10, 10);
        s.slices[0].presets = vec![1, 2];
        s.pages = vec![1];
        s.whole = vec![3];
        let plan = plan(
            &s,
            "doc",
            Path::new("/out"),
            (300, 50),
            &pages(),
            &[],
            Scope::All,
        );
        let names: Vec<String> = plan
            .items
            .iter()
            .map(|i| i.file.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            names,
            [
                "hero.png",
                "hero@2x.png",
                "Home.png",
                "Home-2.png",
                "doc.jpg"
            ]
        );
        assert!(plan.skipped.is_empty());
    }

    #[test]
    fn scopes_and_unsuitable_formats_are_respected() {
        let mut s = ExportSetup::default();
        s.add_slice("a", 0, 0, 10, 10);
        let svg = s
            .add_preset(ExportPreset::new(0, "Vec", OutFormat::Svg, 1.0, ""))
            .unwrap();
        s.slices[0].presets = vec![1, svg];
        s.whole = vec![svg];
        let only = plan(&s, "d", Path::new("/o"), (10, 10), &[], &[], Scope::Slices);
        assert_eq!(only.items.len(), 1, "the slice gets only the raster preset");
        assert_eq!(only.skipped.len(), 1);
        let whole = plan(&s, "d", Path::new("/o"), (10, 10), &[], &[], Scope::Whole);
        assert_eq!(whole.items.len(), 1);
        assert_eq!(whole.items[0].preset.format, OutFormat::Svg);
    }

    #[test]
    fn layers_without_content_are_reported() {
        let s = ExportSetup::default();
        let layers = vec![
            LayerInfo {
                id: LayerId(1),
                name: "Logo".into(),
                rect: Some((5, 5, 20, 20)),
            },
            LayerInfo {
                id: LayerId(2),
                name: "Empty".into(),
                rect: None,
            },
        ];
        let p = plan(
            &s,
            "d",
            Path::new("/o"),
            (50, 50),
            &[],
            &layers,
            Scope::Layers,
        );
        assert_eq!(p.items.len(), 1);
        assert_eq!(p.skipped, vec!["Empty: nothing to show".to_string()]);
    }

    #[test]
    fn a_drag_rectangle_is_made_proper() {
        assert_eq!(norm((10, 20, 4, 8)), (4, 8, 10, 20));
        assert_eq!(norm((5, 5, 5, 5)), (5, 5, 6, 6));
    }
}
