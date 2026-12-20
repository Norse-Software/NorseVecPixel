//! Camera RAW files: opening them, the Develop window and developing into a document.
//!
//! A DNG opens the Develop window (live preview developed on the processor at reduced size,
//! sliders for every stage of `nvp_raw::Settings`, Reset, Before/After). "Develop" runs the full
//! develop on a worker thread and makes a new 16-bit or 32-bit document with one layer,
//! "Developed"; the file and the settings are remembered in the document (and its `.nvp`), so
//! Document > Re-develop RAW... can develop it again with changed settings (as a new layer on
//! top). Other camera formats (CR2, NEF, ARW ...) open their embedded JPEG preview, with a note
//! that their sensor data is not decoded yet.

use std::path::{Path, PathBuf};

use nvp_core::{Document, LayerKind};
use nvp_raw::{Demosaic, HighlightMode, Settings, ToneMode, WhiteBalance, WorkingSpace};

use crate::app::Ui;
use crate::theme::Named;

/// Longest side of the live preview.
pub const PREVIEW_SIDE: usize = 900;

/// The depth of the document a develop makes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutDepth {
    Sixteen,
    Float,
}

impl OutDepth {
    pub fn label(self) -> &'static str {
        match self {
            OutDepth::Sixteen => "16 bits per channel",
            OutDepth::Float => "32-bit floating point",
        }
    }
}

/// The open Develop window.
pub struct DevelopDialog {
    pub path: PathBuf,
    pub info: nvp_raw::RawInfo,
    dev: nvp_raw::Developer,
    pub settings: Settings,
    /// What Reset and Before go back to: the starting settings for this file.
    defaults: Settings,
    pub depth: OutDepth,
    /// Show the picture with the default settings instead of the current ones.
    pub before: bool,
    /// Develop as a new layer of the current document instead of a new document.
    pub into_current: bool,
    as_shot: (f64, f64),
    shown: Option<(Settings, bool, egui::TextureHandle, [usize; 2])>,
    job: Option<std::thread::JoinHandle<nvp_raw::Developed>>,
    /// The settings of the running job.
    job_settings: Option<Settings>,
}

impl DevelopDialog {
    pub fn new(path: PathBuf, raw: nvp_raw::RawImage, settings: Settings) -> DevelopDialog {
        let info = raw.info.clone();
        let dev = nvp_raw::Developer::new(raw);
        let as_shot = dev.as_shot_temp_tint();
        let defaults = Settings::for_raw(dev.raw());
        DevelopDialog {
            defaults,
            path,
            info,
            dev,
            settings: settings.sanitized(),
            depth: OutDepth::Sixteen,
            before: false,
            into_current: false,
            as_shot,
            shown: None,
            job: None,
            job_settings: None,
        }
    }

    /// The preview with the current (or, with Before, the default) settings.
    pub fn preview(&mut self) -> nvp_raw::Developed {
        let s = if self.before {
            self.defaults.clone()
        } else {
            self.settings.clone()
        };
        self.dev.preview(&s, PREVIEW_SIDE)
    }

    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    /// Starts the full develop on a worker thread.
    pub fn start(&mut self) {
        if self.job.is_some() {
            return;
        }
        let raw = self.dev.shared_raw();
        let s = self.settings.clone();
        self.job_settings = Some(s.clone());
        self.job = Some(std::thread::spawn(move || {
            nvp_raw::Developer::shared(raw).develop(&s)
        }));
    }
}

/// Converts a develop to an 8-bit RGBA picture for the screen (sRGB encoded).
fn to_screen(d: &nvp_raw::Developed) -> egui::ColorImage {
    let mut px = Vec::with_capacity(d.width * d.height * 4);
    for p in d.rgba.as_chunks::<4>().0.iter() {
        for &v in &p[..3] {
            px.push((nvp_raw::colour::srgb_encode(v.clamp(0.0, 1.0)) * 255.0 + 0.5) as u8);
        }
        px.push(255);
    }
    egui::ColorImage::from_rgba_unmultiplied([d.width.max(1), d.height.max(1)], &px)
}

/// A developed picture as a document with one layer, "Developed".
pub fn developed_document(d: &nvp_raw::Developed, depth: OutDepth) -> Result<Document, String> {
    let (w, h) = (d.width as u32, d.height as u32);
    if w == 0 || h == 0 {
        return Err("the develop produced an empty picture".into());
    }
    let mut doc = Document::new(w, h, 300.0);
    // The depth first: new layers follow the document.
    doc.set_depth(match depth {
        OutDepth::Float => nvp_core::Depth::F32,
        OutDepth::Sixteen => nvp_core::Depth::U16,
    });
    // A developed photo is a picture like any other opened one: a 16-bit result blends on
    // sRGB values like other programs (`Ui::blend_like_other_programs`); a 32-bit float result
    // always blends in linear light.
    if depth == OutDepth::Sixteen {
        let mut colour = doc.colour().clone();
        colour.blend = nvp_core::BlendSpace::Srgb;
        doc.set_colour(colour);
    }
    let id = doc
        .add_layer(None, "Developed", LayerKind::Pixel)
        .map_err(|e| e.to_string())?;
    let p = doc.pixels_mut(id).ok_or("the new layer has no pixels")?;
    match depth {
        OutDepth::Float => p.blit_rgba32f(0, 0, w, h, &d.rgba),
        OutDepth::Sixteen => p.blit_rgba16(0, 0, w, h, &encode16(&d.rgba)),
    }
    Ok(doc)
}

/// Linear light to 16-bit sRGB-encoded values (what 16-bit documents store).
fn encode16(rgba: &[f32]) -> Vec<u16> {
    rgba.as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| {
            let e =
                |v: f32| (nvp_raw::colour::srgb_encode(v.clamp(0.0, 1.0)) * 65535.0 + 0.5) as u16;
            [
                e(p[0]),
                e(p[1]),
                e(p[2]),
                (p[3].clamp(0.0, 1.0) * 65535.0 + 0.5) as u16,
            ]
        })
        .collect()
}

/// True when the path has a camera RAW extension.
pub fn is_raw_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(nvp_raw::is_raw_extension)
}

/// Settings from what a document remembers.
pub fn settings_of(source: &nvp_core::DevelopSource) -> Settings {
    Settings::from_pairs(&source.settings)
}

/// A summary line of the camera and exposure.
pub fn describe(info: &nvp_raw::RawInfo) -> String {
    let mut parts = Vec::new();
    match (&info.make, &info.model) {
        (Some(m), Some(n)) if n.starts_with(m.as_str()) => parts.push(n.clone()),
        (Some(m), Some(n)) => parts.push(format!("{m} {n}")),
        (None, Some(n)) | (Some(n), None) => parts.push(n.clone()),
        _ => {}
    }
    if let Some(iso) = info.iso {
        parts.push(format!("ISO {iso}"));
    }
    if let Some(t) = info.exposure_time {
        parts.push(if t < 1.0 {
            format!("1/{:.0} s", 1.0 / t)
        } else {
            format!("{t:.1} s")
        });
    }
    if let Some(f) = info.f_number {
        parts.push(format!("f/{f:.1}"));
    }
    if let Some(f) = info.focal_length {
        parts.push(format!("{f:.0} mm"));
    }
    parts.push(format!("{} x {} px", info.width, info.height));
    parts.join(" · ")
}

/// What reading a RAW file gives: its facts, and either the decoded sensor data (DNG) or the
/// embedded preview (other formats).
struct RawRead {
    info: nvp_raw::RawInfo,
    raw: Option<nvp_raw::RawImage>,
    preview: Option<nvp_raw::Preview>,
}

/// Reads a RAW file as one guarded call (a panic in the decoder is an error message).
fn read_raw(path: &Path) -> Result<RawRead, String> {
    crate::guardio::read("import.raw", path, || -> Result<RawRead, String> {
        let data = nvp_raw::read_file(path).map_err(|e| e.to_string())?;
        let info = nvp_raw::read_info(&data).map_err(|e| e.to_string())?;
        if info.decodable {
            let raw = nvp_raw::decode(&data).map_err(|e| e.to_string())?;
            return Ok(RawRead {
                info,
                raw: Some(raw),
                preview: None,
            });
        }
        let preview = nvp_raw::extract_preview(&data);
        Ok(RawRead {
            info,
            raw: None,
            preview,
        })
    })
}

/// Decodes an embedded JPEG preview (guarded too).
fn decode_preview(path: &Path, jpeg: &[u8]) -> Result<nvp_io::Rgba8Image, String> {
    crate::guardio::read_raw_preview(path, jpeg)
}

impl Ui {
    /// Opens a camera RAW file: a DNG goes to the Develop window, another format opens its
    /// embedded preview as an 8-bit document.
    pub fn open_raw(&mut self, path: &Path) -> Result<String, String> {
        let RawRead { info, raw, preview } = read_raw(path)?;
        if let Some(raw) = raw {
            let start = Settings::for_raw(&raw);
            self.develop = Some(Box::new(DevelopDialog::new(path.to_path_buf(), raw, start)));
            // The file was asked for, so the start-up "New Document" choice is answered.
            if self.new_dialog.as_ref().is_some_and(|d| d.startup) {
                self.new_dialog = None;
            }
            self.recent.push(path);
            return Ok(format!(
                "{}: set it up in the Develop window",
                path.display()
            ));
        }
        let why = info
            .why_not
            .clone()
            .unwrap_or_else(|| "it cannot be decoded".into());
        let preview = preview.ok_or_else(|| {
            format!("{why}, and the file has no embedded preview that could be opened instead")
        })?;
        let img = decode_preview(path, &preview.jpeg)
            .map_err(|e| format!("{why}; its embedded preview could not be read either: {e}"))?;
        let img = orient_rgba8(img, preview.orientation);
        let (w, h) = (img.width, img.height);
        self.open_image(img);
        // An 8-bit picture, like any other opened one: it blends on sRGB values.
        self.blend_like_other_programs();
        self.saved_revision = 0;
        self.import_notes.push(format!(
            "{why}. The camera's embedded JPEG preview ({w} x {h} pixels, 8 bits) was opened \
             instead: it already has the camera's colours and contrast and cannot be developed."
        ));
        self.recent.push(path);
        Ok(format!("Opened the embedded preview of {}", path.display()))
    }

    /// Place a RAW file into the open document: a DNG goes through the Develop window and
    /// becomes a new layer; another format places its embedded preview.
    pub fn place_raw(&mut self, path: &Path) -> Result<String, String> {
        let RawRead { info, raw, preview } = read_raw(path)?;
        if let Some(raw) = raw {
            let start = Settings::for_raw(&raw);
            let mut dlg = DevelopDialog::new(path.to_path_buf(), raw, start);
            dlg.into_current = self.has_document;
            self.develop = Some(Box::new(dlg));
            return Ok(format!(
                "{}: set it up in the Develop window",
                path.display()
            ));
        }
        let preview = preview.ok_or_else(|| {
            info.why_not
                .clone()
                .unwrap_or_else(|| "the file cannot be read".into())
        })?;
        let img = decode_preview(path, &preview.jpeg)?;
        let img = orient_rgba8(img, preview.orientation);
        let name = path
            .file_stem()
            .map_or_else(|| "Preview".into(), |s| s.to_string_lossy().into_owned());
        self.place_image(name, img);
        Ok(format!(
            "Placed the embedded preview of {} (its sensor data is not decoded yet)",
            path.display()
        ))
    }

    /// Document > Re-develop RAW...: the Develop window for the file this document came from,
    /// with the settings used last time; the result becomes a new layer of this document.
    pub fn redevelop(&mut self) {
        let Some(source) = self.doc.develop_source().cloned() else {
            self.message = Some("This document was not developed from a RAW file".into());
            return;
        };
        let path = PathBuf::from(&source.path);
        let raw = crate::guardio::read("import.raw", &path, || {
            nvp_raw::read_file(&path).and_then(|d| nvp_raw::decode(&d))
        });
        match raw {
            Ok(raw) => {
                let mut dlg = DevelopDialog::new(path, raw, settings_of(&source));
                dlg.into_current = true;
                dlg.depth = if self.doc.is_float() {
                    OutDepth::Float
                } else {
                    OutDepth::Sixteen
                };
                self.develop = Some(Box::new(dlg));
            }
            Err(e) => self.message = Some(format!("{}: {e}", path.display())),
        }
    }

    /// Puts a finished develop into the program: a new document, or a new layer on top of the
    /// current one (re-develop, one undo step).
    pub fn take_developed(
        &mut self,
        d: &nvp_raw::Developed,
        depth: OutDepth,
        path: &Path,
        settings: &Settings,
        into_current: bool,
    ) -> Result<String, String> {
        let source = nvp_core::DevelopSource {
            path: path.to_string_lossy().into_owned(),
            settings: settings.to_pairs(),
        };
        let name = path
            .file_name()
            .map_or_else(|| "RAW".into(), |n| n.to_string_lossy().into_owned());
        if into_current && self.has_document {
            let layer = format!("Developed ({name})");
            let (w, h) = (d.width as u32, d.height as u32);
            if self.doc.is_float() || depth == OutDepth::Float {
                // The develop hands out linear sRGB.
                self.place_image32_from(
                    layer,
                    nvp_io::Rgba32Image {
                        width: w,
                        height: h,
                        data: d.rgba.clone(),
                    },
                    nvp_core::WorkingSpace::SrgbLinear,
                );
            } else {
                self.place_image16(
                    layer,
                    nvp_io::Rgba16Image {
                        width: w,
                        height: h,
                        data: encode16(&d.rgba),
                        source_profile: None,
                    },
                );
            }
            self.doc.set_develop_source(Some(source));
            return Ok(format!("Developed {name} again as a new layer"));
        }
        let mut doc = developed_document(d, depth)?;
        doc.set_develop_source(Some(source));
        self.replace_document(doc, None);
        // Not saved yet: it has no .nvp file.
        self.saved_revision = 0;
        Ok(format!(
            "Developed {name} ({} x {}, {})",
            d.width,
            d.height,
            depth.label()
        ))
    }

    /// Picks up a finished develop job.
    fn poll_develop(&mut self) {
        let finished = self
            .develop
            .as_ref()
            .and_then(|d| d.job.as_ref())
            .is_some_and(|j| j.is_finished());
        if !finished {
            return;
        }
        let Some(mut dlg) = self.develop.take() else {
            return;
        };
        let Some(job) = dlg.job.take() else { return };
        let settings = dlg
            .job_settings
            .take()
            .unwrap_or_else(|| dlg.settings.clone());
        match job.join() {
            Ok(d) => {
                let r = self.take_developed(&d, dlg.depth, &dlg.path, &settings, dlg.into_current);
                self.message = Some(r.unwrap_or_else(|e| e));
            }
            Err(_) => {
                self.message =
                    Some("Developing failed (an internal error); nothing was changed".into());
                self.develop = Some(dlg);
            }
        }
    }
}

/// Applies an EXIF orientation to an 8-bit picture.
fn orient_rgba8(img: nvp_io::Rgba8Image, orientation: u8) -> nvp_io::Rgba8Image {
    if orientation <= 1 {
        return img;
    }
    let f = nvp_raw::geometry::Image::new(
        img.width as usize,
        img.height as usize,
        4,
        img.data.iter().map(|&b| f32::from(b)).collect(),
    );
    let o = nvp_raw::geometry::orient(&f, orientation);
    nvp_io::Rgba8Image {
        width: o.width as u32,
        height: o.height as u32,
        data: o.data.iter().map(|&v| v as u8).collect(),
        source_profile: img.source_profile,
    }
}

fn slider(
    ui: &mut egui::Ui,
    v: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    label: &str,
) -> bool {
    ui.add(crate::slider::Slider::new(v, range).text(label))
        .named(label)
        .changed()
}

/// The Develop window.
pub fn window(ctx: &egui::Context, app: &mut Ui) {
    app.poll_develop();
    let Some(dlg) = app.develop.as_mut() else {
        return;
    };
    let mut open = true;
    let mut develop_now = false;
    let title = format!(
        "Develop - {}",
        dlg.path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
    );
    crate::dialogshell::floating(ctx, &title, "develop_window")
        .default_size([1000.0, 640.0])
        .show(ctx, |ui| {
            if crate::dialogshell::title_row(ui, &title, None, true) {
                open = false;
            }
            ui.label(describe(&dlg.info));
            if dlg.dev.colour_assumed() {
                ui.weak("The file has no colour calibration: its colours are taken as sRGB.");
            }
            ui.horizontal_top(|ui| {
                // Preview.
                let key = (dlg.settings.clone(), dlg.before);
                if dlg
                    .shown
                    .as_ref()
                    .is_none_or(|(s, b, _, _)| (s.clone(), *b) != key)
                {
                    let d = dlg.preview();
                    let img = to_screen(&d);
                    let tex =
                        ui.ctx()
                            .load_texture("develop_preview", img, egui::TextureOptions::LINEAR);
                    dlg.shown = Some((key.0, key.1, tex, [d.width, d.height]));
                }
                let avail = egui::vec2(600.0, 520.0);
                if let Some((_, _, tex, size)) = &dlg.shown {
                    let (w, h) = (size[0].max(1) as f32, size[1].max(1) as f32);
                    let k = (avail.x / w).min(avail.y / h);
                    ui.add(egui::Image::new((tex.id(), egui::vec2(w * k, h * k))))
                        .named(if dlg.before {
                            "Preview before"
                        } else {
                            "Preview"
                        });
                }
                ui.vertical(|ui| {
                    egui::ScrollArea::vertical()
                        .max_height(520.0)
                        .show(ui, |ui| {
                            controls(ui, dlg);
                        });
                });
            });
            let busy = dlg.busy();
            let label = if dlg.into_current {
                "Develop as a new layer"
            } else {
                "Develop"
            };
            crate::dialogshell::footer(
                ui,
                |ui| {
                    if ui
                        .add(crate::dialogshell::secondary_button("Reset"))
                        .named("Reset")
                        .clicked()
                    {
                        dlg.settings = dlg.defaults.clone();
                    }
                    ui.toggle_value(&mut dlg.before, "Before").named("Before");
                    egui::ComboBox::from_label("Document")
                        .selected_text(dlg.depth.label())
                        .show_ui(ui, |ui| {
                            for d in [OutDepth::Sixteen, OutDepth::Float] {
                                ui.selectable_value(&mut dlg.depth, d, d.label());
                            }
                        })
                        .named("Document");
                    if busy {
                        ui.spinner();
                        ui.label("Developing...");
                        ui.ctx()
                            .request_repaint_after(std::time::Duration::from_millis(100));
                    }
                },
                |ui| {
                    if !busy
                        && ui
                            .add(crate::dialogshell::primary_button(label))
                            .named(label)
                            .clicked()
                    {
                        develop_now = true;
                    }
                },
            );
        });
    if develop_now && let Some(d) = app.develop.as_mut() {
        d.start();
    }
    if !open && !app.develop.as_ref().is_some_and(|d| d.busy()) {
        app.develop = None;
    }
}

fn controls(ui: &mut egui::Ui, dlg: &mut DevelopDialog) {
    let s = &mut dlg.settings;
    ui.strong("White balance");
    let mut as_shot = s.white_balance == WhiteBalance::AsShot;
    if ui
        .checkbox(&mut as_shot, "As shot")
        .named("As shot")
        .changed()
    {
        s.white_balance = if as_shot {
            WhiteBalance::AsShot
        } else {
            WhiteBalance::Temperature {
                temp: dlg.as_shot.0,
                tint: dlg.as_shot.1,
            }
        };
    }
    let (mut temp, mut tint) = match s.white_balance {
        WhiteBalance::AsShot => dlg.as_shot,
        WhiteBalance::Temperature { temp, tint } => (temp, tint),
    };
    let t = ui
        .add(
            crate::slider::Slider::new(&mut temp, 2000.0..=12000.0)
                .logarithmic(true)
                .text("Temperature")
                .suffix(" K"),
        )
        .named("Temperature");
    let n = ui
        .add(crate::slider::Slider::new(&mut tint, -100.0..=100.0).text("Tint"))
        .named("Tint");
    if t.changed() || n.changed() {
        s.white_balance = WhiteBalance::Temperature { temp, tint };
    }
    ui.separator();
    ui.strong("Light");
    slider(ui, &mut s.exposure, -5.0..=5.0, "Exposure");
    let mut filmic = s.tone == ToneMode::Filmic;
    if ui
        .checkbox(&mut filmic, "Tone curve (filmic)")
        .named("Tone curve (filmic)")
        .changed()
    {
        s.tone = if filmic {
            ToneMode::Filmic
        } else {
            ToneMode::Linear
        };
    }
    if s.tone == ToneMode::Linear {
        ui.weak("Without a tone curve the values stay scene-linear (best with 32-bit documents).");
    }
    slider(ui, &mut s.contrast, -1.0..=1.0, "Contrast");
    if s.tone == ToneMode::Filmic {
        slider(ui, &mut s.white_ev, 1.0..=8.0, "White point (EV)");
    }
    slider(ui, &mut s.highlights, -1.0..=1.0, "Highlights");
    slider(ui, &mut s.shadows, -1.0..=1.0, "Shadows");
    egui::ComboBox::from_label("Clipped highlights")
        .selected_text(match s.highlight_mode {
            HighlightMode::Reconstruct => "Reconstruct",
            HighlightMode::Clip => "Clip",
        })
        .show_ui(ui, |ui| {
            ui.selectable_value(
                &mut s.highlight_mode,
                HighlightMode::Reconstruct,
                "Reconstruct",
            );
            ui.selectable_value(&mut s.highlight_mode, HighlightMode::Clip, "Clip");
        })
        .named("Clipped highlights");
    ui.separator();
    ui.strong("Colour");
    slider(ui, &mut s.vibrance, -1.0..=1.0, "Vibrance");
    slider(ui, &mut s.saturation, -1.0..=1.0, "Saturation");
    egui::ComboBox::from_label("Working space")
        .selected_text(match s.working {
            WorkingSpace::Rec2020 => "Rec. 2020 (wide)",
            WorkingSpace::Srgb => "sRGB",
        })
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut s.working, WorkingSpace::Rec2020, "Rec. 2020 (wide)");
            ui.selectable_value(&mut s.working, WorkingSpace::Srgb, "sRGB");
        })
        .named("Working space");
    ui.separator();
    ui.strong("Detail");
    slider(
        ui,
        &mut s.noise_luma,
        0.0..=1.0,
        "Noise reduction (luminance)",
    );
    slider(
        ui,
        &mut s.noise_chroma,
        0.0..=1.0,
        "Noise reduction (colour)",
    );
    slider(ui, &mut s.sharpen_amount, 0.0..=3.0, "Sharpen amount");
    slider(ui, &mut s.sharpen_radius, 0.3..=3.0, "Sharpen radius");
    slider(ui, &mut s.sharpen_masking, 0.0..=1.0, "Sharpen masking");
    egui::ComboBox::from_label("Demosaic")
        .selected_text(match s.demosaic {
            Demosaic::Malvar => "Gradient-corrected (Malvar)",
            Demosaic::Bilinear => "Bilinear",
        })
        .show_ui(ui, |ui| {
            ui.selectable_value(
                &mut s.demosaic,
                Demosaic::Malvar,
                "Gradient-corrected (Malvar)",
            );
            ui.selectable_value(&mut s.demosaic, Demosaic::Bilinear, "Bilinear");
        })
        .named("Demosaic");
    ui.weak("The preview is made at half size or less; demosaic and fine detail show only in the result.");
    ui.separator();
    ui.strong("Lens and geometry");
    slider(
        ui,
        &mut s.vignette,
        -2.0..=2.0,
        "Vignetting correction (EV)",
    );
    slider(ui, &mut s.straighten, -45.0..=45.0, "Straighten (degrees)");
    ui.horizontal(|ui| {
        if ui.button("Turn left").named("Turn left").clicked() {
            s.turns = (s.turns + 3) % 4;
        }
        if ui.button("Turn right").named("Turn right").clicked() {
            s.turns = (s.turns + 1) % 4;
        }
    });
    let names = ["Crop left", "Crop top", "Crop right", "Crop bottom"];
    for (k, name) in names.iter().enumerate() {
        let mut v = s.crop[k] * 100.0;
        let range = if k < 2 { 0.0..=49.0 } else { 51.0..=100.0 };
        if ui
            .add(
                crate::slider::Slider::new(&mut v, range)
                    .text(*name)
                    .suffix(" %"),
            )
            .named(name)
            .changed()
        {
            s.crop[k] = v / 100.0;
        }
    }
    *s = s.clone().sanitized();
}

#[cfg(test)]
fn dialog() -> DevelopDialog {
    DevelopDialog::new(
        PathBuf::from("/tmp/test.dng"),
        nvp_raw::RawImage::test_pattern(64, 48),
        Settings::default(),
    )
}

/// Opens the window on a synthetic picture (for tests).
#[cfg(test)]
pub fn open_for_test(app: &mut Ui) {
    app.develop = Some(Box::new(dialog()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn developing_makes_a_sixteen_bit_and_a_float_document_with_the_source() {
        let mut ui = Ui::new();
        let mut dlg = dialog();
        let d = dlg.dev.develop(&dlg.settings);
        assert_eq!((d.width, d.height), (64, 48));
        let msg = ui
            .take_developed(&d, OutDepth::Sixteen, &dlg.path, &dlg.settings, false)
            .expect("developed");
        assert!(msg.contains("64 x 48"), "{msg}");
        assert!(ui.doc.is_deep());
        assert_eq!(ui.doc.blend_space(), nvp_core::BlendSpace::Srgb);
        assert_eq!(ui.doc.canvas_size(), (64, 48));
        let id = ui.doc.roots()[0];
        assert_eq!(
            ui.doc.layer(id).map(|l| l.name.clone()),
            Some("Developed".into())
        );
        // The grey patch in the middle stays grey (no colour cast, no matrix in the pattern).
        let px = ui.doc.pixels(id).expect("pixels").pixel16(32, 24);
        assert!(
            (i32::from(px[0]) - i32::from(px[1])).abs() < 900
                && (i32::from(px[2]) - i32::from(px[1])).abs() < 900,
            "{px:?}"
        );
        let src = ui.doc.develop_source().expect("source").clone();
        assert_eq!(src.path, "/tmp/test.dng");
        assert_eq!(settings_of(&src), dlg.settings);
        assert!(ui.is_dirty());

        dlg.settings.exposure = 1.0;
        let d = dlg.dev.develop(&dlg.settings);
        ui.take_developed(&d, OutDepth::Float, &dlg.path, &dlg.settings, false)
            .expect("float");
        assert!(ui.doc.is_float());
        assert_eq!(ui.doc.colour().blend, nvp_core::BlendSpace::Linear);

        // Re-developing into the current document adds a layer as one undo step.
        let before = ui.doc.walk().len();
        ui.take_developed(&d, OutDepth::Float, &dlg.path, &dlg.settings, true)
            .expect("again");
        assert_eq!(ui.doc.walk().len(), before + 1);
        ui.undo();
        assert_eq!(ui.doc.walk().len(), before);
    }

    #[test]
    fn the_preview_follows_the_settings_and_before_shows_the_defaults() {
        let mut dlg = dialog();
        let a = dlg.preview();
        dlg.settings.exposure = 2.0;
        let b = dlg.preview();
        assert_ne!(a, b);
        dlg.before = true;
        assert_eq!(dlg.preview(), a);
    }

    #[test]
    fn the_worker_thread_develops_and_the_window_takes_the_result() {
        let mut ui = Ui::new();
        open_for_test(&mut ui);
        if let Some(d) = ui.develop.as_mut() {
            d.start();
        }
        for _ in 0..500 {
            ui.poll_develop();
            if ui.develop.is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(ui.develop.is_none(), "the job did not finish");
        assert_eq!(ui.doc.canvas_size(), (64, 48));
        assert!(ui.doc.develop_source().is_some());
    }

    #[test]
    fn camera_formats_open_their_preview_and_dngs_open_the_window() {
        // A tiny real JPEG inside a TIFF container that says Canon.
        let dir = std::env::temp_dir().join(format!("nvp-rawui-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let jpg = dir.join("preview.jpg");
        nvp_io::write_image_linear(&jpg, 8, 6, &[[0.5, 0.2, 0.1, 1.0]; 48]).expect("jpeg");
        let jpeg = std::fs::read(&jpg).expect("read");
        let file = tiny_tiff_with_preview(&jpeg, "Canon", 6);
        let cr2 = dir.join("photo.cr2");
        std::fs::write(&cr2, &file).expect("write");
        let mut ui = Ui::new();
        let msg = ui.open_any(&cr2).expect("opened");
        assert!(msg.contains("preview"), "{msg}");
        // Orientation 6 turns the 8 x 6 preview upright: 6 x 8.
        assert_eq!(ui.doc.canvas_size(), (6, 8));
        assert!(
            ui.import_notes
                .iter()
                .any(|n| n.contains("not decoded yet")),
            "{:?}",
            ui.import_notes
        );
        // A file with neither decodable data nor a preview is refused with the reason.
        let bare = dir.join("bare.nef");
        std::fs::write(&bare, tiny_tiff_with_preview(&[], "NIKON", 1)).expect("write");
        let e = Ui::new().open_any(&bare).unwrap_err();
        assert!(e.contains("no embedded preview"), "{e}");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Opens real files when present (never part of the repository): NVP_RAW_SAMPLES=path:path.
    #[test]
    #[ignore]
    fn real_files_open() {
        let Ok(list) = std::env::var("NVP_RAW_SAMPLES") else {
            return;
        };
        for path in list.split(':').filter(|p| !p.is_empty()) {
            let mut ui = Ui::new();
            let r = ui.open_any(Path::new(path));
            println!(
                "{path}: {r:?}, canvas {:?}, notes {:?}",
                ui.doc.canvas_size(),
                ui.import_notes
            );
            assert!(r.is_ok());
        }
    }

    /// A little-endian TIFF with Make, Orientation and (when given) a JPEG through tags 513/514.
    fn tiny_tiff_with_preview(jpeg: &[u8], make: &str, orientation: u16) -> Vec<u8> {
        let mut f = b"II*\0\x08\0\0\0".to_vec();
        let mut make_b = make.as_bytes().to_vec();
        make_b.push(0);
        let n: u16 = if jpeg.is_empty() { 4 } else { 6 };
        let ifd_len = 2 + 12 * n as usize + 4;
        let make_at = 8 + ifd_len;
        let jpeg_at = make_at + make_b.len() + (make_b.len() % 2);
        f.extend_from_slice(&n.to_le_bytes());
        let mut entry = |tag: u16, typ: u16, count: u32, value: u32| {
            f.extend_from_slice(&tag.to_le_bytes());
            f.extend_from_slice(&typ.to_le_bytes());
            f.extend_from_slice(&count.to_le_bytes());
            f.extend_from_slice(&value.to_le_bytes());
        };
        entry(256, 4, 1, 8);
        entry(257, 4, 1, 6);
        entry(271, 2, make_b.len() as u32, make_at as u32);
        entry(274, 3, 1, u32::from(orientation));
        if !jpeg.is_empty() {
            entry(513, 4, 1, jpeg_at as u32);
            entry(514, 4, 1, jpeg.len() as u32);
        }
        f.extend_from_slice(&0u32.to_le_bytes());
        f.extend_from_slice(&make_b);
        if make_b.len() % 2 == 1 {
            f.push(0);
        }
        f.extend_from_slice(jpeg);
        f
    }
}
