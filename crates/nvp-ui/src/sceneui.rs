//! Scene-referred colour of 32-bit float documents (`nvp_core::scene`): the working space, the
//! view transform the screen and display-referred exports use, and the space floating-point
//! files are read in. The settings live in the Colour Mode window (a section shown for 32-bit
//! documents), the View menu and the status bar.

use nvp_core::{SetWorkingSpace, ViewSettings, ViewTransform, WorkingSpace};

use crate::app::Ui;
use crate::theme::Named;

impl Ui {
    /// Sets the working space of the open float document: `convert` carries every float pixel
    /// layer into the new space (the colours stay), otherwise the numbers are kept and read as
    /// the new space. One undo step.
    pub fn set_working_space(
        &mut self,
        space: WorkingSpace,
        convert: bool,
    ) -> Result<String, String> {
        if !self.has_document {
            return Err("no document is open".into());
        }
        if !self.doc.is_float() {
            return Err(
                "the working space is for 32-bit float documents (Document > Bits per Channel)"
                    .into(),
            );
        }
        if self.doc.colour().scene.working == space {
            return Ok(format!("The working space is already {}", space.label()));
        }
        self.exec(SetWorkingSpace::new(space, convert));
        Ok(if convert {
            format!("Converted the picture to {}", space.label())
        } else {
            format!("The picture's values are read as {}", space.label())
        })
    }

    /// Sets the view transform of the open document (no undo step, nothing composited again:
    /// see `Document::set_view_settings`). Remembered in the file.
    pub fn set_view_settings(&mut self, view: ViewSettings) {
        if self.has_document {
            self.doc.set_view_settings(view);
        }
    }

    /// The space a floating-point file opened or placed now is read in: the one an agent asked
    /// for this file (`float_input_once`), else the preference.
    pub fn take_float_input(&mut self) -> WorkingSpace {
        self.float_input_once
            .take()
            .unwrap_or(self.settings.float_input)
    }

    /// The status bar word of a float document's view: "Filmic, ACEScg (AP1 linear)".
    pub fn scene_status(&self) -> Option<String> {
        let s = self.doc.scene().filter(|_| self.has_document)?;
        Some(format!(
            "{}, {}",
            s.view.transform.short(),
            s.working.label()
        ))
    }
}

/// The scene section of the Colour Mode window: simple first (view transform and exposure),
/// the rest behind "More".
pub fn section(ui: &mut egui::Ui, app: &mut Ui) {
    ui.separator();
    ui.strong("Scene colour (32-bit)");
    if !app.doc.is_float() {
        ui.weak(
            "Working spaces and view transforms are for 32-bit float documents \
             (Document > Bits per Channel > 32).",
        );
        return;
    }
    let scene = app.doc.colour().scene;
    let mut view = scene.view;
    ui.horizontal(|ui| {
        ui.label("View");
        let combo = egui::ComboBox::from_id_salt("scene_view_transform")
            .selected_text(view.transform.label())
            .show_ui(ui, |ui| {
                for t in ViewTransform::ALL {
                    ui.selectable_value(&mut view.transform, t, t.label());
                }
            });
        combo.response.named("View transform");
    });
    ui.add(
        crate::slider::Slider::new(&mut view.exposure, -10.0..=10.0)
            .text("Exposure")
            .suffix(" EV")
            .max_decimals(2),
    )
    .named("View exposure");
    ui.weak(match view.transform {
        ViewTransform::Standard => "The sRGB curve: values above white clip.",
        ViewTransform::Filmic => {
            "A soft curve over 16.5 stops: highlights roll off instead of clipping."
        }
        ViewTransform::Rec709 => "The video monitor curve (gamma 2.4), Rec. 709 colours.",
        ViewTransform::Pq => {
            "HDR10 preview: clipped at 1000 nits, the whole range scaled into this screen \
             (white at about a fifth). Export to 16-bit PNG writes the PQ signal."
        }
    });
    egui::CollapsingHeader::new("More scene settings")
        .id_salt("scene_more")
        .show(ui, |ui| {
            ui.add(
                crate::slider::Slider::new(&mut view.gamma, 0.2..=5.0)
                    .text("Gamma")
                    .max_decimals(2),
            )
            .named("View gamma");
            let mut working = scene.working;
            ui.horizontal(|ui| {
                ui.label("Working space");
                let combo = egui::ComboBox::from_id_salt("scene_working_space")
                    .selected_text(working.label())
                    .show_ui(ui, |ui| {
                        for w in WorkingSpace::ALL {
                            ui.selectable_value(&mut working, w, w.label());
                        }
                    });
                combo.response.named("Working space");
            });
            let mut convert = app.scene_convert;
            ui.checkbox(&mut convert, "Convert the pixels (keep the colours)")
                .named("Convert the pixels to the new working space");
            app.scene_convert = convert;
            if working != scene.working {
                match app.set_working_space(working, convert) {
                    Ok(m) => app.message = Some(m),
                    Err(e) => app.message = Some(e),
                }
            }
            ui.horizontal(|ui| {
                ui.label("Float files are read as");
                let mut input = app.settings.float_input;
                let combo = egui::ComboBox::from_id_salt("scene_float_input")
                    .selected_text(input.label())
                    .show_ui(ui, |ui| {
                        for w in WorkingSpace::ALL {
                            ui.selectable_value(&mut input, w, w.label());
                        }
                    });
                combo.response.named("Float files are read as");
                if input != app.settings.float_input {
                    app.settings.float_input = input;
                    app.settings.save(app.settings_file.as_deref());
                }
            });
            ui.weak(
                "EXR, HDR and 32-bit TIFF files hold linear values without saying which \
                 primaries; an opened file takes this as its working space, a placed one is \
                 converted into the document's.",
            );
        });
    if view != scene.view {
        app.set_view_settings(view);
    }
}

/// The rows of View > View Transform: the transforms of a float document.
pub fn view_menu(ui: &mut egui::Ui, app: &mut Ui) {
    let mut view = app.doc.colour().scene.view;
    for t in ViewTransform::ALL {
        if ui
            .add(egui::Button::selectable(view.transform == t, t.label()))
            .clicked()
        {
            view.transform = t;
            app.set_view_settings(view);
            ui.close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn float_ui() -> Ui {
        let mut ui = Ui::new();
        let mut doc = nvp_core::Document::new(8, 8, 72.0);
        doc.set_depth(nvp_core::Depth::F32);
        let id = doc
            .add_layer(None, "p", nvp_core::LayerKind::Pixel)
            .unwrap();
        doc.pixels_mut(id)
            .unwrap()
            .set_pixel_f32(2, 2, [0.5, 0.25, 0.125, 1.0]);
        ui.replace_document(doc, None);
        ui
    }

    #[test]
    fn view_changes_are_no_undo_step_and_the_working_space_is_one() {
        let mut ui = float_ui();
        let rev = ui.doc.revision();
        let steps = ui.history.len();
        ui.set_view_settings(ViewSettings {
            transform: ViewTransform::Filmic,
            exposure: 1.0,
            gamma: 1.0,
        });
        assert_eq!(ui.doc.revision(), rev, "nothing to composite again");
        assert_eq!(ui.history.len(), steps);
        assert!(ui.doc.scene_view().is_some());
        assert_eq!(ui.scene_status().as_deref(), Some("Filmic, sRGB linear"));
        ui.set_working_space(WorkingSpace::AcesCg, true).unwrap();
        assert_eq!(ui.history.len(), steps + 1);
        ui.undo();
        assert_eq!(ui.doc.colour().scene.working, WorkingSpace::SrgbLinear);
        assert_eq!(
            ui.doc.colour().scene.view.transform,
            ViewTransform::Filmic,
            "undo keeps the view"
        );
        // 8-bit documents have no scene settings.
        let mut plain = Ui::new();
        plain.replace_document(nvp_core::Document::new(4, 4, 72.0), None);
        assert!(
            plain
                .set_working_space(WorkingSpace::AcesCg, false)
                .is_err()
        );
        assert!(plain.scene_status().is_none());
    }

    #[test]
    fn float_files_open_in_the_chosen_space_and_place_converted() {
        let dir = std::env::temp_dir().join(format!("nvp-scene-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exr = dir.join("a.exr");
        nvp_io::write_exr(&exr, 2, 2, &[[0.5, 0.25, 0.125, 1.0]; 4]).unwrap();
        let mut ui = Ui::new();
        ui.float_input_once = Some(WorkingSpace::AcesCg);
        ui.open_any(&exr).unwrap();
        assert_eq!(ui.doc.colour().scene.working, WorkingSpace::AcesCg);
        assert!(ui.float_input_once.is_none(), "used once");
        // Placed as sRGB linear (the preference) into the AP1 document: converted.
        ui.place_file(&exr).unwrap();
        let id = ui.selected.unwrap();
        let p = ui.doc.pixels(id).unwrap().pixel_f32(0, 0);
        let want = nvp_core::scene::apply(
            &nvp_core::scene::convert_matrix(WorkingSpace::SrgbLinear, WorkingSpace::AcesCg),
            [0.5, 0.25, 0.125],
        );
        for c in 0..3 {
            assert!((p[c] - want[c]).abs() < 1e-5, "{p:?} vs {want:?}");
        }
        std::fs::remove_dir_all(&dir).ok();
    }
}
