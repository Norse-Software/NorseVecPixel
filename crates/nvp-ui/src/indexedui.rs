//! Indexed colour and pixel art in the interface: the document palette, quantising a layer
//! or the document onto it, the Palette panel, pixel-perfect strokes and the whole-pixel zoom.
//!
//! The logic is plain `Ui` methods (the Palette panel, the menu and the registry commands all
//! call them); the maths is in `nvp_core::palette` and `nvp_raster::quantise`.

use crate::theme::FieldExt as _;
use std::path::Path;

use nvp_core::{Batch, Command, LayerId, LayerKind, Palette, SetPalette, StrokeRecorder};
use nvp_raster::Dither;

use crate::app::{FileAction, Ui};
use crate::theme::Named;

/// Which dither the panel offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DitherKind {
    None,
    FloydSteinberg,
    Bayer,
}

impl DitherKind {
    pub const ALL: [DitherKind; 3] = [
        DitherKind::None,
        DitherKind::FloydSteinberg,
        DitherKind::Bayer,
    ];

    pub fn label(self) -> &'static str {
        match self {
            DitherKind::None => "None (nearest colour)",
            DitherKind::FloydSteinberg => "Floyd-Steinberg",
            DitherKind::Bayer => "Ordered (Bayer)",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            DitherKind::None => "none",
            DitherKind::FloydSteinberg => "floyd_steinberg",
            DitherKind::Bayer => "bayer",
        }
    }

    pub fn from_id(id: &str) -> Option<DitherKind> {
        DitherKind::ALL.into_iter().find(|k| k.id() == id)
    }
}

/// The settings of "Quantise to palette".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuantiseSettings {
    pub kind: DitherKind,
    /// 0..=100.
    pub strength: u8,
    /// 2, 4 or 8.
    pub bayer: u8,
    /// How many colours to cut when the document has no palette yet.
    pub colours: usize,
}

impl Default for QuantiseSettings {
    fn default() -> Self {
        Self {
            kind: DitherKind::None,
            strength: 100,
            bayer: 4,
            colours: 16,
        }
    }
}

impl QuantiseSettings {
    pub fn dither(&self) -> Dither {
        match self.kind {
            DitherKind::None => Dither::None,
            DitherKind::FloydSteinberg => Dither::FloydSteinberg {
                strength: self.strength.min(100),
            },
            DitherKind::Bayer => Dither::Bayer {
                size: self.bayer,
                strength: self.strength.min(100),
            },
        }
    }
}

/// What the Palette panel remembers.
#[derive(Clone, Debug, Default)]
pub struct IndexedUi {
    /// The selected swatch.
    pub sel: Option<usize>,
    pub settings: QuantiseSettings,
    /// Index into `Palette::BUILTIN` for the loader.
    pub builtin: usize,
}

/// `#rrggbb` or `#rrggbbaa`.
pub fn hex(c: [u8; 4]) -> String {
    if c[3] == 255 {
        format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
    } else {
        format!("#{:02x}{:02x}{:02x}{:02x}", c[0], c[1], c[2], c[3])
    }
}

/// The nearest zoom (screen pixels per document pixel) at which every document pixel is the same
/// whole number of screen pixels: the nearest whole number from 1 up, or 1/n below 1.
pub fn whole_pixel_zoom(device_scale: f32) -> f32 {
    if !(device_scale.is_finite() && device_scale > 0.0) {
        return 1.0;
    }
    if device_scale >= 1.0 {
        device_scale.round().max(1.0)
    } else {
        1.0 / (1.0 / device_scale).round().max(1.0)
    }
}

/// Whether the zoom already shows every pixel evenly (a whole number, or 1/n).
pub fn is_whole_pixel_zoom(device_scale: f32) -> bool {
    (whole_pixel_zoom(device_scale) - device_scale).abs() < 1e-3 * device_scale.max(1.0)
}

impl Ui {
    /// Replaces the document palette as one undo step.
    pub fn set_document_palette(&mut self, label: &str, palette: Palette) {
        self.exec(SetPalette::new(label, palette));
        if self
            .indexed
            .sel
            .is_some_and(|i| i >= self.doc.palette().len())
        {
            self.indexed.sel = None;
        }
    }

    /// The 8-bit pixels a palette is cut from: one layer's own pixels, or the whole picture.
    fn palette_source(&self, layer: Option<LayerId>) -> Result<Vec<[u8; 4]>, String> {
        match layer {
            Some(id) => self
                .doc
                .pixels(id)
                .map(nvp_raster::quantise::image_pixels)
                .ok_or_else(|| "that layer has no pixels".to_string()),
            None => Ok(nvp_raster::composite_document(&self.doc)
                .iter()
                .map(|p| nvp_color::linear_to_rgba8(*p))
                .collect()),
        }
    }

    /// Cuts a palette of `n` colours from a layer or the whole picture (median cut) without
    /// changing the document.
    pub fn extract_palette(&self, layer: Option<LayerId>, n: usize) -> Result<Palette, String> {
        let px = self.palette_source(layer)?;
        let p = nvp_raster::median_cut(&px, n, "Extracted");
        if p.is_empty() {
            return Err("the picture has no visible colours".into());
        }
        Ok(p)
    }

    /// Cuts a palette and makes it the document palette (one undo step).
    pub fn extract_document_palette(
        &mut self,
        layer: Option<LayerId>,
        n: usize,
    ) -> Result<usize, String> {
        let p = self.extract_palette(layer, n)?;
        let count = p.len();
        self.set_document_palette("Palette from picture", p);
        Ok(count)
    }

    /// Plain pixel layers a document-wide quantise changes: visible, unlocked, not text, shapes,
    /// tables or picture frames.
    fn quantisable_layers(&self) -> Vec<LayerId> {
        self.doc
            .walk()
            .into_iter()
            .filter(|&id| {
                self.doc
                    .layer(id)
                    .is_some_and(|l| l.kind == LayerKind::Pixel && l.visible && !l.locked)
                    && self.doc.text(id).is_none()
                    && self.doc.vector(id).is_none()
                    && self.doc.table(id).is_none()
                    && self.doc.imageframe(id).is_none()
            })
            .collect()
    }

    /// Maps the pixels of one layer (`Some`), or of every plain pixel layer (`None`), onto the
    /// document palette for good. When the document has no palette one is cut first (from the
    /// same pixels) and kept. A single layer honours the selection. One undo step. Returns how
    /// many pixels changed and the palette size.
    pub fn quantise(
        &mut self,
        layer: Option<LayerId>,
        s: &QuantiseSettings,
    ) -> Result<(usize, usize), String> {
        let targets = match layer {
            Some(id) => {
                let ok = self
                    .doc
                    .layer(id)
                    .is_some_and(|l| l.kind == LayerKind::Pixel && l.visible && !l.locked);
                if !ok {
                    return Err("Select a visible, unlocked pixel layer first".into());
                }
                self.ensure_not_text(id);
                if self.doc.selection().is_some() && !self.ensure_canvas_aligned(id) {
                    return Err("could not put the layer on the canvas grid".into());
                }
                vec![id]
            }
            None => self.quantisable_layers(),
        };
        if targets.is_empty() {
            return Err("There is no pixel layer to change".into());
        }
        let mut cmds: Vec<Box<dyn Command>> = Vec::new();
        if self.doc.palette().is_empty() {
            let p = self.extract_palette(layer, s.colours.clamp(2, 256))?;
            let mut c = SetPalette::new("Palette from picture", p);
            c.apply(&mut self.doc).map_err(|e| e.to_string())?;
            cmds.push(Box::new(c));
        }
        let palette = self.doc.palette().clone();
        let mut changed = 0;
        for id in targets {
            let region = if layer.is_some() && self.doc.effective_transform(id).is_identity() {
                self.doc.selection().cloned()
            } else {
                None
            };
            let mut rec = StrokeRecorder::new(id);
            if let Some(img) = self.doc.pixels_mut(id) {
                changed += nvp_raster::quantise_image(
                    img,
                    &mut rec,
                    &palette,
                    s.dither(),
                    region.as_ref(),
                );
            }
            if let Some(cmd) = self.doc.pixels(id).and_then(|img| rec.finish(img)) {
                cmds.push(Box::new(cmd.labelled("Quantise")));
            }
        }
        if cmds.is_empty() {
            return Err("The picture already uses only the palette colours".into());
        }
        self.history
            .record(Box::new(Batch::applied("Quantise to palette", cmds)));
        Ok((changed, palette.len()))
    }

    /// Loads a palette file (text or PNG strip) as the document palette.
    pub fn load_palette_file(&mut self, path: &Path) -> Result<String, String> {
        let p = nvp_io::read_palette(path).map_err(|e| e.to_string())?;
        let msg = format!("Loaded palette \"{}\" ({} colours)", p.name, p.len());
        self.set_document_palette("Load palette", p);
        Ok(msg)
    }

    /// Writes the document palette to a file (`.png` = a strip, anything else the text form).
    pub fn save_palette_file(&self, path: &Path) -> Result<String, String> {
        nvp_io::write_palette(path, self.doc.palette()).map_err(|e| e.to_string())?;
        Ok(format!("Saved palette to {}", path.display()))
    }

    /// Zoom to the nearest whole-pixel scale about the view centre.
    pub fn zoom_whole_pixels(&mut self) -> f32 {
        let ppp = self.view.ppp.max(1e-3);
        let target = whole_pixel_zoom(self.view.zoom * ppp);
        self.view.pending = Some(crate::canvas::ViewCmd::SetZoom(target / ppp));
        target
    }
}

/// The Palette panel.
pub fn panel(ui: &mut egui::Ui, app: &mut Ui) {
    // The dock group's own scroll area scrolls the panel.
    body(ui, app);
}

fn body(ui: &mut egui::Ui, app: &mut Ui) {
    let pal = app.doc.palette().clone();
    ui.horizontal(|ui| {
        if pal.is_empty() {
            ui.label("No palette yet");
        } else {
            ui.label(format!("{} ({} colours)", pal.name, pal.len()));
        }
    });
    // Swatches.
    if !pal.is_empty() {
        let size = 18.0;
        ui.spacing_mut().item_spacing = egui::vec2(2.0, 2.0);
        ui.horizontal_wrapped(|ui| {
            for (i, c) in pal.colours().iter().enumerate() {
                let (rect, resp) =
                    ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::click());
                let painter = ui.painter();
                painter.rect_filled(rect, 2.0, egui::Color32::from_gray(200));
                // A checker behind transparent entries.
                if c[3] < 255 {
                    painter.rect_filled(
                        egui::Rect::from_min_size(rect.min, rect.size() / 2.0),
                        0.0,
                        egui::Color32::from_gray(120),
                    );
                    painter.rect_filled(
                        egui::Rect::from_min_size(rect.center(), rect.size() / 2.0),
                        0.0,
                        egui::Color32::from_gray(120),
                    );
                }
                painter.rect_filled(
                    rect,
                    2.0,
                    egui::Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3]),
                );
                let selected = app.indexed.sel == Some(i);
                painter.rect_stroke(
                    rect,
                    2.0,
                    egui::Stroke::new(
                        if selected { 2.0 } else { 1.0 },
                        if selected {
                            egui::Color32::WHITE
                        } else {
                            egui::Color32::from_black_alpha(120)
                        },
                    ),
                    egui::StrokeKind::Inside,
                );
                let resp = resp
                    .on_hover_text(format!("{} - click to paint with it", hex(*c)))
                    .named(&format!("Palette colour {} {}", i + 1, hex(*c)));
                if resp.clicked() {
                    app.indexed.sel = Some(i);
                    app.brush.color = [c[0], c[1], c[2]];
                }
            }
        });
        ui.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);
    }
    ui.separator();
    // Editing.
    let cur = app.brush.color;
    let cur4 = [cur[0], cur[1], cur[2], 255];
    ui.horizontal_wrapped(|ui| {
        if ui
            .button("Add current colour")
            .on_hover_text("Adds the paint colour at the end")
            .clicked()
        {
            let mut p = pal.clone();
            if p.push(cur4) {
                app.indexed.sel = Some(p.len() - 1);
                app.set_document_palette("Add palette colour", p);
            } else {
                app.message = Some("A palette holds at most 256 colours".into());
            }
        }
        let has_sel = app.indexed.sel.is_some_and(|i| i < pal.len());
        let sel = app.indexed.sel.filter(|&i| i < pal.len());
        let replace = ui
            .add_enabled(has_sel, egui::Button::new("Replace with current"))
            .clicked();
        let remove = ui
            .add_enabled(has_sel, egui::Button::new("Remove"))
            .clicked();
        let left = ui
            .add_enabled(has_sel, egui::Button::new("Move left"))
            .clicked();
        let right = ui
            .add_enabled(has_sel, egui::Button::new("Move right"))
            .clicked();
        if let Some(i) = sel {
            let mut p = pal.clone();
            if replace {
                p.set(i, cur4);
                app.set_document_palette("Change palette colour", p);
            } else if remove {
                p.remove(i);
                app.set_document_palette("Remove palette colour", p);
            } else if left && i > 0 {
                p.move_colour(i, i - 1);
                app.indexed.sel = Some(i - 1);
                app.set_document_palette("Move palette colour", p);
            } else if right && i + 1 < pal.len() {
                p.move_colour(i, i + 1);
                app.indexed.sel = Some(i + 1);
                app.set_document_palette("Move palette colour", p);
            }
        }
    });
    ui.separator();
    // Sources.
    ui.label("Palette from");
    ui.horizontal_wrapped(|ui| {
        let current = Palette::BUILTIN[app.indexed.builtin.min(Palette::BUILTIN.len() - 1)];
        egui::ComboBox::from_id_salt("palette_builtin")
            .selected_text(current)
            .show_ui(ui, |ui| {
                for (i, n) in Palette::BUILTIN.iter().enumerate() {
                    ui.selectable_value(&mut app.indexed.builtin, i, *n);
                }
            })
            .named("Built-in palette");
        if ui.button("Use").clicked()
            && let Some(p) = Palette::builtin(Palette::BUILTIN[app.indexed.builtin])
        {
            app.set_document_palette("Built-in palette", p);
        }
    });
    ui.horizontal_wrapped(|ui| {
        let mut n = app.indexed.settings.colours as u32;
        ui.label("Colours");
        if ui
            .add_field(egui::DragValue::new(&mut n).range(2..=256))
            .named("Colours to cut")
            .changed()
        {
            app.indexed.settings.colours = n as usize;
        }
        if ui
            .button("From the picture")
            .on_hover_text("Cuts a palette of this many colours from everything visible")
            .clicked()
        {
            let n = app.indexed.settings.colours;
            match app.extract_document_palette(None, n) {
                Ok(c) => app.message = Some(format!("Palette of {c} colours")),
                Err(e) => app.message = Some(e),
            }
        }
        if ui
            .button("From the layer")
            .on_hover_text("Cuts the palette from the selected layer's pixels")
            .clicked()
        {
            let n = app.indexed.settings.colours;
            match app.selected {
                Some(id) => match app.extract_document_palette(Some(id), n) {
                    Ok(c) => app.message = Some(format!("Palette of {c} colours")),
                    Err(e) => app.message = Some(e),
                },
                None => app.message = Some("Select a layer first".into()),
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        if ui.button("Open palette...").clicked() {
            app.ask_for_path(FileAction::LoadPalette);
        }
        if ui
            .add_enabled(!pal.is_empty(), egui::Button::new("Save palette..."))
            .clicked()
        {
            app.ask_for_path(FileAction::SavePalette);
        }
        if ui
            .add_enabled(!pal.is_empty(), egui::Button::new("Clear"))
            .clicked()
        {
            app.indexed.sel = None;
            app.set_document_palette("Clear palette", Palette::default());
        }
    });
    ui.separator();
    // Quantise.
    ui.label("Quantise to the palette");
    let s = &mut app.indexed.settings;
    egui::ComboBox::from_id_salt("palette_dither")
        .selected_text(s.kind.label())
        .show_ui(ui, |ui| {
            for k in DitherKind::ALL {
                ui.selectable_value(&mut s.kind, k, k.label());
            }
        })
        .named("Dither");
    if s.kind != DitherKind::None {
        let mut strength = u32::from(s.strength);
        ui.horizontal_wrapped(|ui| {
            ui.label("Strength");
            if ui
                .add(crate::slider::Slider::new(&mut strength, 0..=100))
                .named("Dither strength")
                .changed()
            {
                s.strength = strength as u8;
            }
        });
    }
    if s.kind == DitherKind::Bayer {
        ui.horizontal_wrapped(|ui| {
            ui.label("Matrix");
            for size in [2u8, 4, 8] {
                ui.selectable_value(&mut s.bayer, size, format!("{size}x{size}"));
            }
        });
    }
    let settings = *s;
    ui.horizontal_wrapped(|ui| {
        if ui
            .button("Quantise layer")
            .on_hover_text("Changes the selected layer for good (inside the selection, if any)")
            .clicked()
        {
            let layer = app.selected;
            let r = match layer {
                Some(id) => app.quantise(Some(id), &settings),
                None => Err("Select a pixel layer first".into()),
            };
            report(app, r);
        }
        if ui
            .button("Quantise document")
            .on_hover_text("Changes every visible, unlocked pixel layer for good")
            .clicked()
        {
            let r = app.quantise(None, &settings);
            report(app, r);
        }
    });
    ui.separator();
    // Pixel art helpers.
    ui.label("Pixel art");
    ui.checkbox(&mut app.pixel_perfect, "Pixel-perfect strokes")
        .on_hover_text(
            "The Brush and Eraser paint on whole pixels and leave out the inner corner of an L-shaped turn. Use a hard brush of size 1",
        );
    let scale = app.view.zoom * app.view.ppp;
    ui.horizontal_wrapped(|ui| {
        let uneven = !is_whole_pixel_zoom(scale);
        ui.label(if uneven {
            format!("Zoom {:.0} %: pixels are uneven", scale * 100.0)
        } else {
            format!("Zoom {:.0} %: whole pixels", scale * 100.0)
        });
        if ui
            .add_enabled(uneven, egui::Button::new("Snap zoom"))
            .on_hover_text("Zoom to the nearest whole-pixel scale")
            .clicked()
        {
            app.zoom_whole_pixels();
        }
    });
}

fn report(app: &mut Ui, r: Result<(usize, usize), String>) {
    app.message = Some(match r {
        Ok((changed, n)) => format!("Quantised to {n} colours ({changed} pixels changed)"),
        Err(e) => e,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc_with_ramp() -> Ui {
        let mut ui = Ui::demo();
        ui.doc.set_selection(None);
        let (w, h) = ui.doc.canvas_size();
        let id = ui.doc.add_layer(None, "Ramp", LayerKind::Pixel).unwrap();
        if let Some(img) = ui.doc.pixels_mut(id) {
            for y in 0..h.min(32) {
                for x in 0..w.min(32) {
                    img.set_pixel(x, y, [(x * 8) as u8, (y * 8) as u8, 100, 255]);
                }
            }
        }
        ui.select_only(id);
        ui
    }

    /// At a narrow dock width nothing is wider than the panel: rows of buttons wrap.
    #[test]
    fn the_panel_wraps_instead_of_cutting_buttons() {
        let mut app = doc_with_ramp();
        app.extract_document_palette(None, 8).unwrap();
        let ctx = egui::Context::default();
        let width = 230.0;
        let mut widest = 0.0f32;
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width, 900.0),
            )),
            ..Default::default()
        };
        for _ in 0..2 {
            let mut out = ctx.run_ui(raw.clone(), |ui| {
                ui.set_max_width(width);
                widest = ui.scope(|ui| body(ui, &mut app)).response.rect.width();
            });
            out.textures_delta.clear();
        }
        assert!(widest <= width + 1.0, "content is {widest} wide in {width}");
    }

    #[test]
    fn whole_pixel_zoom_rounds_to_even_scales() {
        assert_eq!(whole_pixel_zoom(3.4), 3.0);
        assert_eq!(whole_pixel_zoom(3.6), 4.0);
        assert_eq!(whole_pixel_zoom(1.2), 1.0);
        assert_eq!(whole_pixel_zoom(0.45), 0.5);
        assert_eq!(whole_pixel_zoom(0.26), 0.25);
        assert_eq!(whole_pixel_zoom(f32::NAN), 1.0);
        assert!(is_whole_pixel_zoom(4.0) && is_whole_pixel_zoom(0.5));
        assert!(!is_whole_pixel_zoom(3.4));
    }

    #[test]
    fn quantising_a_layer_cuts_a_palette_and_is_one_undo_step() {
        let mut ui = doc_with_ramp();
        let id = ui.selected.unwrap();
        let before = nvp_raster::quantise::image_pixels(ui.doc.pixels(id).unwrap());
        let steps = ui.history.len();
        let s = QuantiseSettings {
            colours: 8,
            ..QuantiseSettings::default()
        };
        let (changed, n) = ui.quantise(Some(id), &s).unwrap();
        assert!(changed > 0 && n <= 8, "changed {changed}, colours {n}");
        assert_eq!(ui.history.len(), steps + 1, "palette and pixels: one step");
        assert_eq!(ui.doc.palette().len(), n);
        let after = nvp_raster::quantise::image_pixels(ui.doc.pixels(id).unwrap());
        for p in after.iter().filter(|p| p[3] == 255) {
            assert!(ui.doc.palette().colours().contains(p));
        }
        ui.undo();
        assert!(ui.doc.palette().is_empty());
        assert_eq!(
            nvp_raster::quantise::image_pixels(ui.doc.pixels(id).unwrap()),
            before
        );
        ui.redo();
        assert_eq!(
            nvp_raster::quantise::image_pixels(ui.doc.pixels(id).unwrap()),
            after
        );
    }

    #[test]
    fn quantising_again_with_the_same_palette_changes_nothing() {
        let mut ui = doc_with_ramp();
        let id = ui.selected.unwrap();
        ui.set_document_palette("p", Palette::builtin("RGBI 16").unwrap());
        let s = QuantiseSettings::default();
        ui.quantise(Some(id), &s).unwrap();
        assert!(
            ui.quantise(Some(id), &s).is_err(),
            "already only palette colours"
        );
    }

    #[test]
    fn palette_edits_are_undoable_and_files_round_trip() {
        let mut ui = Ui::demo();
        ui.set_document_palette("x", Palette::builtin("Grey 4").unwrap());
        assert_eq!(ui.doc.palette().len(), 4);
        let path = std::env::temp_dir().join(format!("nvp-pal-{}.txt", std::process::id()));
        ui.save_palette_file(&path).unwrap();
        ui.set_document_palette("clear", Palette::default());
        assert!(ui.doc.palette().is_empty());
        ui.load_palette_file(&path).unwrap();
        assert_eq!(ui.doc.palette(), &Palette::builtin("Grey 4").unwrap());
        let _ = std::fs::remove_file(&path);
        ui.undo();
        assert!(ui.doc.palette().is_empty());
    }
}
