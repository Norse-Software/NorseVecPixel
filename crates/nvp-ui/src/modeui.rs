//! Colour mode, print profile, soft proof and the monitor profile: the window under Document >
//! Colour Mode, the View menu toggles, and the table the view is drawn through.

use std::path::Path;

use nvp_color::icc::ProfileKind;
use nvp_color::view::{Lut3D, ViewSetup, build_view_lut};
use nvp_core::{BlendSpace, ColorMode, ColorSetup, IccData, Intent, SetColour};

use crate::app::{FileAction, Ui};
use crate::theme::Named;

/// Which profile a chosen ICC file is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileFor {
    /// The monitor (an RGB profile; kept in the settings).
    Monitor,
    /// The CMYK profile of the document.
    Cmyk,
    /// A device to simulate on the screen.
    Proof,
    /// The CMYK output profile of the next PDF export (`Ui::pdf_options`).
    PdfOutput,
}

/// Grid points per side of the view table.
const TABLE_SIDE: u32 = 33;

impl Ui {
    /// Starts choosing an ICC file for `target`.
    pub fn choose_profile_for(&mut self, target: ProfileFor) {
        self.profile_for = Some(target);
        self.ask_for_path(FileAction::ColourProfile);
    }

    /// An ICC file was chosen (see `choose_profile_for`).
    pub fn colour_profile_chosen(&mut self, path: &Path) -> Result<String, String> {
        let target = self.profile_for.take().ok_or("no profile was asked for")?;
        let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
        if meta.len() > nvp_core::colour::MAX_PROFILE_BYTES as u64 {
            return Err("the profile file is too large".into());
        }
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        let (name, kind) = nvp_color::icc::describe_profile(&bytes).map_err(|e| e.to_string())?;
        let data = IccData::new(&name, bytes).ok_or("the profile file is empty")?;
        match (target, kind) {
            (ProfileFor::Monitor, ProfileKind::Rgb) => {
                self.settings.monitor_profile = Some(path.to_path_buf());
                self.settings.use_monitor_profile = true;
                self.settings.save(self.settings_file.as_deref());
                self.monitor_icc = Some(data);
                Ok(format!(
                    "Showing colours through the monitor profile \"{name}\""
                ))
            }
            (ProfileFor::Monitor, _) => Err("a monitor profile must be an RGB profile".into()),
            (ProfileFor::Cmyk, ProfileKind::Cmyk) => {
                let mut setup = self.doc.colour().clone();
                setup.cmyk = Some(data);
                setup.mode = ColorMode::Cmyk;
                self.set_colour_setup(setup);
                Ok(format!("CMYK document with the profile \"{name}\""))
            }
            (ProfileFor::Cmyk, _) => Err("that is not a CMYK profile".into()),
            (ProfileFor::PdfOutput, ProfileKind::Cmyk) => {
                self.pdf_options.output_profile = Some(data);
                Ok(format!("PDF output profile \"{name}\""))
            }
            (ProfileFor::PdfOutput, _) => Err("a PDF output profile must be a CMYK profile".into()),
            (ProfileFor::Proof, ProfileKind::Other) => {
                Err("that profile cannot be simulated (use an RGB, CMYK or grey profile)".into())
            }
            (ProfileFor::Proof, _) => {
                let mut setup = self.doc.colour().clone();
                setup.proof = Some(data);
                setup.proof_on = true;
                self.set_colour_setup(setup);
                Ok(format!("Proofing with \"{name}\""))
            }
        }
    }

    /// Makes `setup` the document's colour setup (one undo step); nothing happens when it is the
    /// same as now.
    pub fn set_colour_setup(&mut self, setup: ColorSetup) {
        if setup != *self.doc.colour() {
            if setup.mode == ColorMode::Lab && self.doc.colour().mode != ColorMode::Lab {
                // A Lab document reads colours as Lab.
                self.color_model = crate::colorui::ColorModel::Lab;
                self.color_mode = crate::colorui::ColorMode::Sliders;
            }
            if setup.mode != ColorMode::Lab
                && self.doc.colour().mode == ColorMode::Lab
                && matches!(
                    self.color_model,
                    crate::colorui::ColorModel::Lab | crate::colorui::ColorModel::Lch
                )
            {
                // Leaving Lab: the panel goes back to its ordinary sliders.
                self.color_model = crate::colorui::ColorModel::Hsl;
            }
            self.exec(SetColour::new(setup));
        }
    }

    /// Makes the open document blend on sRGB values (not an undo step: for a document that was
    /// just made from a picture or another program's file). A 32-bit float document and one
    /// that already does are left as they are; an unchanged document stays unchanged.
    pub fn blend_like_other_programs(&mut self) {
        if !self.has_document || self.doc.is_float() || self.doc.colour().blend.is_encoded() {
            return;
        }
        let clean = self.saved_revision == self.doc.revision();
        let setup = ColorSetup {
            blend: BlendSpace::Srgb,
            ..self.doc.colour().clone()
        };
        self.doc.set_colour(setup);
        if clean {
            self.saved_revision = self.doc.revision();
        }
    }

    /// Reads the monitor profile named in the settings, when it is switched on.
    pub fn load_monitor_profile(&mut self) {
        self.monitor_icc = None;
        if !self.settings.use_monitor_profile {
            return;
        }
        let Some(path) = self.settings.monitor_profile.clone() else {
            return;
        };
        let loaded = std::fs::metadata(&path)
            .ok()
            .filter(|m| m.len() <= nvp_core::colour::MAX_PROFILE_BYTES as u64)
            .and_then(|_| std::fs::read(&path).ok())
            .and_then(|bytes| {
                let (name, kind) = nvp_color::icc::describe_profile(&bytes).ok()?;
                (kind == ProfileKind::Rgb).then(|| IccData::new(&name, bytes))?
            });
        if loaded.is_none() {
            self.message = Some(format!(
                "The monitor profile {} could not be used",
                path.display()
            ));
        }
        self.monitor_icc = loaded;
    }

    /// What the view must be drawn through, with a key that changes when the table does.
    pub fn view_setup_key(&self) -> ViewKey {
        let c = self.doc.colour();
        let sim = c.simulated();
        ViewKey {
            gray: self.has_document && c.mode == ColorMode::Gray,
            channel: self.channel_view.filter(|_| self.has_document),
            simulate: sim.filter(|_| self.has_document).map(|s| {
                (
                    std::sync::Arc::as_ptr(&s.bytes) as usize,
                    s.bytes.len(),
                    c.intent.code(),
                )
            }),
            monitor: self
                .monitor_icc
                .as_ref()
                .map(|m| (std::sync::Arc::as_ptr(&m.bytes) as usize, m.bytes.len())),
            gamut: self.has_document && c.gamut_warning && sim.is_some(),
        }
    }

    /// The table for the current setup: `Ok(None)` when the view needs none.
    pub fn build_view_table(&self) -> Result<Option<Lut3D>, String> {
        let c = self.doc.colour();
        let sim = c.simulated().filter(|_| self.has_document);
        let setup = ViewSetup {
            gray: self.has_document && c.mode == ColorMode::Gray,
            channel: self.channel_view.filter(|_| self.has_document),
            simulate: sim.map(|s| (s.bytes.as_slice(), c.intent)),
            monitor: self.monitor_icc.as_ref().map(|m| m.bytes.as_slice()),
            gamut_warning: c.gamut_warning,
        };
        build_view_lut(&setup, TABLE_SIDE).map_err(|e| e.to_string())
    }
}

/// What identifies a view table (profiles by where their bytes are, so no big comparisons).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewKey {
    pub gray: bool,
    pub channel: Option<u8>,
    pub simulate: Option<(usize, usize, u8)>,
    pub monitor: Option<(usize, usize)>,
    pub gamut: bool,
}

/// View > Proof Colours: switches the simulation of the proof device on or off (choosing a
/// profile first when there is none).
pub fn toggle_proof(app: &mut Ui) {
    let mut setup = app.doc.colour().clone();
    if setup.proof.is_none() {
        app.colour_open = true;
        app.message = Some("Choose a proof profile first".into());
        return;
    }
    setup.proof_on = !setup.proof_on;
    app.set_colour_setup(setup);
}

pub fn toggle_gamut(app: &mut Ui) {
    let mut setup = app.doc.colour().clone();
    setup.gamut_warning = !setup.gamut_warning;
    app.set_colour_setup(setup);
}

pub fn window(ctx: &egui::Context, app: &mut Ui) {
    if !app.colour_open {
        return;
    }
    let mut open = true;
    let mut setup = app.doc.colour().clone();
    let (mut pick_cmyk, mut pick_proof, mut clear_proof) = (false, false, false);
    crate::dialogshell::window(ctx, "Colour Mode", "Colour Mode")
        .default_width(420.0)
        .show(ctx, |ui| {
            if crate::dialogshell::title_row(ui, "Colour Mode", None, true) {
                open = false;
            }
            ui.weak("The pixels stay RGB. The mode decides how the picture is shown and exported.");
            ui.horizontal(|ui| {
                ui.label("Mode");
                for mode in ColorMode::ALL {
                    let on = setup.mode == mode;
                    if ui.selectable_label(on, mode.label()).clicked() && !on {
                        if mode == ColorMode::Cmyk && setup.cmyk.is_none() {
                            pick_cmyk = true;
                        } else {
                            setup.mode = mode;
                        }
                    }
                }
            });
            match setup.mode {
                ColorMode::Rgb => {
                    ui.weak("Shown and exported as RGB (sRGB).");
                }
                ColorMode::Gray => {
                    ui.weak("Shown as grey (luminance); exported as a grey picture.");
                }
                ColorMode::Cmyk => {
                    ui.weak("Shown as the print profile would print it; exported as CMYK.");
                }
                ColorMode::Lab => {
                    ui.weak(
                        "Colours are read and entered as Lab; the picture is shown as it is \
                         and exported as RGB (a Lab file is not written). The Colour panel \
                         switches to its Lab sliders.",
                    );
                }
            }
            ui.horizontal(|ui| {
                ui.label("Print profile (CMYK)");
                ui.label(setup.cmyk.as_ref().map_or("none", |p| p.name.as_str()));
                if ui.button("Choose…").clicked() {
                    pick_cmyk = true;
                }
            });
            ui.separator();
            ui.strong("Blending");
            let float = app.doc.is_float();
            ui.horizontal(|ui| {
                ui.label("Blend colours in");
                ui.add_enabled_ui(!float, |ui| {
                    for space in BlendSpace::ALL {
                        let on = setup.blend == space;
                        let r = ui
                            .selectable_label(on, space.label())
                            .named(&format!("Blend colours in {}", space.label()));
                        if r.clicked() && !on {
                            setup.blend = space;
                        }
                    }
                });
            });
            ui.weak(if float {
                "32-bit documents always blend in linear light."
            } else if setup.blend == BlendSpace::Srgb {
                "Opacity, masks, blend modes, blurs and effects mix sRGB values, like browsers, \
                 SVG and PDF viewers and most editors (50 % black over white is mid grey)."
            } else {
                "Opacity, masks, blend modes, blurs and effects mix in linear light (physically \
                 right; 50 % black over white looks lighter than in most programs)."
            });
            ui.separator();
            ui.strong("Soft proof");
            ui.horizontal(|ui| {
                ui.label("Device");
                ui.label(setup.proof.as_ref().map_or("none", |p| p.name.as_str()));
                if ui.button("Choose…").clicked() {
                    pick_proof = true;
                }
                if setup.proof.is_some() && ui.button("Remove").clicked() {
                    clear_proof = true;
                }
            });
            ui.add_enabled_ui(setup.proof.is_some(), |ui| {
                ui.checkbox(&mut setup.proof_on, "Show proof colours");
            });
            ui.horizontal(|ui| {
                ui.label("Rendering intent");
                let combo = egui::ComboBox::from_id_salt("proof_intent")
                    .selected_text(setup.intent.label())
                    .show_ui(ui, |ui| {
                        for i in Intent::ALL {
                            ui.selectable_value(&mut setup.intent, i, i.label());
                        }
                    });
                combo.named("Rendering intent");
            });
            ui.checkbox(
                &mut setup.gamut_warning,
                "Mark colours the device cannot print",
            );
            ui.separator();
            ui.strong("Monitor");
            ui.horizontal(|ui| {
                let mut on = app.settings.use_monitor_profile;
                if ui.checkbox(&mut on, "Use the monitor profile").changed() {
                    app.settings.use_monitor_profile = on;
                    app.settings.save(app.settings_file.as_deref());
                    app.load_monitor_profile();
                }
                ui.label(
                    app.settings
                        .monitor_profile
                        .as_ref()
                        .and_then(|p| p.file_name())
                        .map_or("none".to_string(), |n| n.to_string_lossy().into_owned()),
                );
                if ui.button("Choose…").clicked() {
                    app.choose_profile_for(ProfileFor::Monitor);
                }
            });
            ui.weak("Without a monitor profile the screen is taken as sRGB.");
            crate::sceneui::section(ui, app);
            // The section sets the working space itself (an undo step of its own).
            setup.scene = app.doc.colour().scene;
        });
    if clear_proof {
        setup.proof = None;
        setup.proof_on = false;
    }
    app.set_colour_setup(setup);
    if pick_cmyk {
        app.choose_profile_for(ProfileFor::Cmyk);
    }
    if pick_proof {
        app.choose_profile_for(ProfileFor::Proof);
    }
    app.colour_open = open;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opened_pictures_blend_on_srgb_values_and_nvp_files_keep_their_space() {
        let dir = std::env::temp_dir().join(format!("nvp-blend-open-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let png = dir.join("p.png");
        let img = nvp_io::Rgba8Image {
            width: 4,
            height: 4,
            data: vec![200; 64],
            source_profile: None,
        };
        std::fs::write(&png, nvp_io::encode_png(&img).unwrap()).unwrap();
        let mut ui = Ui::new();
        ui.open_any(&png).unwrap();
        assert_eq!(ui.doc.blend_space(), BlendSpace::Srgb);
        assert!(!ui.is_dirty(), "the switch is no change to save");
        // A document saved in linear light opens in linear light.
        let file = dir.join("old.nvp");
        nvp_io::nvp::save(&file, &nvp_core::Document::new(8, 8, 72.0)).unwrap();
        ui.open_any(&file).unwrap();
        assert_eq!(ui.doc.blend_space(), BlendSpace::Linear);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The window is a dialog in the middle: while it is open Ctrl+Z does not undo the document
    /// behind it, and Esc closes it.
    #[test]
    fn the_colour_mode_window_holds_the_shortcuts_and_closes_with_esc() {
        use crate::colourfield_tests::key;
        let mut ui = Ui::new();
        ui.doc = nvp_core::Document::new(32, 32, 72.0);
        ui.history = nvp_core::History::new();
        let id = ui
            .doc
            .add_layer(None, "a", nvp_core::LayerKind::Pixel)
            .unwrap();
        ui.exec(nvp_core::SetOpacity::new(id, 0.5));
        ui.colour_open = true;
        let ctx = egui::Context::default();
        let mut t = 1.0;
        let mut frame = |ui: &mut Ui, events: Vec<egui::Event>| {
            t += 0.05;
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200.0, 900.0),
                )),
                time: Some(t),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |u| {
                window(u.ctx(), ui);
                crate::app::shortcuts(u.ctx(), ui);
            });
            out.textures_delta.clear();
        };
        for _ in 0..3 {
            frame(&mut ui, vec![]);
        }
        assert!(
            crate::dialogshell::blocks_shortcuts(&ctx),
            "a dialog holds the keyboard"
        );
        frame(&mut ui, vec![key(egui::Key::Z, egui::Modifiers::COMMAND)]);
        assert!(
            (ui.doc.layer(id).unwrap().opacity - 0.5).abs() < 1e-6,
            "Ctrl+Z waits while the window is open"
        );
        frame(&mut ui, vec![key(egui::Key::Escape, egui::Modifiers::NONE)]);
        assert!(!ui.colour_open, "Esc closes the window");
    }

    #[test]
    fn the_colour_mode_window_switch_is_one_undo_step() {
        let mut ui = Ui::new();
        ui.has_document = true;
        let before = ui.history.labels().count();
        let setup = ColorSetup {
            blend: BlendSpace::Srgb,
            ..ui.doc.colour().clone()
        };
        ui.set_colour_setup(setup);
        assert_eq!(ui.doc.blend_space(), BlendSpace::Srgb);
        assert_eq!(ui.history.labels().count(), before + 1);
        ui.undo();
        assert_eq!(ui.doc.blend_space(), BlendSpace::Linear);
    }

    fn fixture() -> std::path::PathBuf {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../nvp-color/tests/fixtures/naive-cmyk.icc")
    }

    #[test]
    fn choosing_a_print_profile_makes_a_cmyk_document_with_a_proof_view_and_undo() {
        let mut ui = Ui::new();
        ui.has_document = true;
        assert!(
            ui.build_view_table().unwrap().is_none(),
            "RGB shows the picture as it is"
        );
        ui.profile_for = Some(ProfileFor::Cmyk);
        let msg = ui
            .colour_profile_chosen(&fixture())
            .expect("a CMYK profile");
        assert!(msg.contains("CMYK document"), "{msg}");
        assert_eq!(ui.doc.colour().mode, ColorMode::Cmyk);
        let table = ui
            .build_view_table()
            .unwrap()
            .expect("the print profile is simulated");
        assert_eq!(table.n, TABLE_SIDE);
        assert!(ui.view_setup_key().simulate.is_some());
        // The same profile is no monitor profile and no grey: refused with a reason.
        ui.profile_for = Some(ProfileFor::Monitor);
        let err = ui.colour_profile_chosen(&fixture()).unwrap_err();
        assert!(err.contains("RGB"), "{err}");
        assert!(ui.monitor_icc.is_none());
        // Undo goes back to RGB.
        ui.undo();
        assert_eq!(ui.doc.colour().mode, ColorMode::Rgb);
        assert!(ui.build_view_table().unwrap().is_none());
    }

    /// Writes colourful pictures with a colour setup for looking at in the running program:
    /// `NVP_SCENE_OUT=/tmp/dir cargo test -p nvp-ui writes_colour_scenes -- --ignored`.
    #[test]
    #[ignore]
    fn writes_colour_scenes() {
        let Some(dir) = std::env::var_os("NVP_SCENE_OUT") else {
            return;
        };
        let dir = std::path::PathBuf::from(dir);
        for (name, mode, proof) in [
            ("scene-rgb.nvp", ColorMode::Rgb, false),
            ("scene-grey.nvp", ColorMode::Gray, false),
            ("scene-proof.nvp", ColorMode::Rgb, true),
        ] {
            let mut ui = Ui::demo();
            let mut setup = ui.doc.colour().clone();
            setup.mode = mode;
            if proof {
                // A grey device: colours are out of its gamut and shown marked.
                let icc = moxcms_grey();
                setup.proof = IccData::new("Grey device", icc);
                setup.proof_on = true;
                setup.gamut_warning = true;
            }
            ui.doc.set_colour(setup);
            nvp_io::nvp::save(&dir.join(name), &ui.doc).unwrap();
        }
    }

    /// A grey-only device profile for the proof test scene.
    fn moxcms_grey() -> Vec<u8> {
        nvp_color::view::grey_device_profile()
    }

    #[test]
    fn grey_mode_and_proof_toggles_change_the_view_table() {
        let mut ui = Ui::new();
        ui.has_document = true;
        let mut setup = ui.doc.colour().clone();
        setup.mode = ColorMode::Gray;
        ui.set_colour_setup(setup);
        let grey = ui.build_view_table().unwrap().unwrap();
        let red = grey.sample([1.0, 0.0, 0.0]);
        assert!((red[0] - red[1]).abs() < 0.01 && (red[1] - red[2]).abs() < 0.01);
        // A proof needs a profile first; with one, the toggle switches the simulation.
        let before = ui.doc.colour().clone();
        toggle_proof(&mut ui);
        assert_eq!(*ui.doc.colour(), before, "nothing to proof with yet");
        assert!(ui.colour_open);
        ui.profile_for = Some(ProfileFor::Proof);
        ui.colour_profile_chosen(&fixture()).unwrap();
        assert!(ui.doc.colour().proof_on);
        let on = ui.view_setup_key();
        toggle_proof(&mut ui);
        let off = ui.view_setup_key();
        assert!(on.simulate.is_some() && off.simulate.is_none());
        toggle_gamut(&mut ui);
        assert!(ui.doc.colour().gamut_warning);
    }

    #[test]
    fn leaving_lab_takes_the_colour_panel_off_its_lab_sliders() {
        let mut ui = Ui::new();
        let mut setup = ui.doc.colour().clone();
        setup.mode = ColorMode::Lab;
        ui.set_colour_setup(setup.clone());
        assert_eq!(ui.color_model, crate::colorui::ColorModel::Lab);
        setup.mode = ColorMode::Rgb;
        ui.set_colour_setup(setup);
        assert_eq!(ui.color_model, crate::colorui::ColorModel::Hsl);
        // A person's own choice of Lch in another mode is left alone.
        ui.color_model = crate::colorui::ColorModel::Lch;
        let mut gray = ui.doc.colour().clone();
        gray.mode = ColorMode::Gray;
        ui.set_colour_setup(gray);
        assert_eq!(ui.color_model, crate::colorui::ColorModel::Lch);
    }
}
