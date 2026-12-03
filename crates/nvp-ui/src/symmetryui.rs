//! Symmetry painting in the program: the settings in the options bar, the guide lines drawn
//! over the canvas while it is on, and the centre handle that can be dragged (it snaps to the
//! middle of the canvas). The copies themselves are made by `nvp_raster::symmetry` inside the
//! stroke, so every copy belongs to the same undo step.

use crate::theme::FieldExt as _;
use egui::{Color32, PointerButton, Response, Stroke};
use nvp_core::LayerId;
use nvp_raster::{SymMode, Symmetry};

use crate::app::Ui;
use crate::canvas::Xf;
use crate::persona::Tool;
use crate::theme::Named;

/// Screen points within which the centre handle is grabbed and snaps to the canvas middle.
const GRAB: f32 = 10.0;
const SNAP: f32 = 8.0;

impl Ui {
    /// The symmetry with its centre worked out (the canvas middle until it was moved).
    pub fn symmetry_now(&self) -> Symmetry {
        let mut s = self.symmetry;
        if !self.symmetry_centre_set {
            let (w, h) = self.doc.canvas_size();
            s.centre = (w as f32 / 2.0, h as f32 / 2.0);
        }
        s.sanitized()
    }

    /// The symmetry copies of a dab for painting on `layer` (in its own pixels); empty when
    /// symmetry is off.
    pub fn symmetry_copies_for(&self, layer: LayerId) -> Vec<nvp_core::Transform> {
        let s = self.symmetry_now();
        if !s.active() {
            return Vec::new();
        }
        nvp_raster::symmetry::copies_in_layer(&s.copies(), self.doc.effective_transform(layer))
    }

    /// Puts the symmetry centre at a canvas point (`None` = back to the canvas middle).
    pub fn set_symmetry_centre(&mut self, at: Option<(f32, f32)>) {
        match at {
            Some(p) => {
                self.symmetry.centre = p;
                self.symmetry_centre_set = true;
            }
            None => self.symmetry_centre_set = false,
        }
    }
}

/// Whether the tool paints with symmetry.
pub fn applies_to(tool: Tool) -> bool {
    matches!(
        tool,
        Tool::Brush | Tool::Eraser | Tool::CloneStamp | Tool::Heal
    )
}

/// Dragging the centre handle. Returns true while the handle has the pointer (then the tools
/// get nothing).
pub fn input(response: &Response, ui: &egui::Ui, app: &mut Ui, xf: Xf) -> bool {
    if !applies_to(app.tool) || !app.symmetry.active() {
        app.symmetry_drag = false;
        return false;
    }
    let centre = app.symmetry_now().centre;
    let handle = xf.to_screen(centre.0, centre.1);
    let pressed = ui.input(|i| i.pointer.primary_pressed());
    let pos = ui.input(|i| i.pointer.interact_pos());
    if pressed
        && response.hovered()
        && app.stroke.is_none()
        && app.mask_stroke.is_none()
        && pos.is_some_and(|p| p.distance(handle) <= GRAB)
    {
        app.symmetry_drag = true;
    }
    if !app.symmetry_drag {
        return false;
    }
    if response.dragged_by(PointerButton::Primary)
        && let Some(p) = pos
    {
        let (w, h) = app.doc.canvas_size();
        let middle = (w as f32 / 2.0, h as f32 / 2.0);
        let at = xf.to_doc(p);
        if p.distance(xf.to_screen(middle.0, middle.1)) <= SNAP {
            app.set_symmetry_centre(None);
        } else {
            app.set_symmetry_centre(Some(at));
        }
    }
    if !ui.input(|i| i.pointer.primary_down()) {
        app.symmetry_drag = false;
    }
    true
}

/// The guide lines and the centre handle.
pub fn draw(painter: &egui::Painter, app: &Ui, xf: Xf) {
    if !applies_to(app.tool) || !app.symmetry.active() {
        return;
    }
    let s = app.symmetry_now();
    let (w, h) = app.doc.canvas_size();
    let reach = (w.max(h) as f32) * 1.5;
    let colour = Color32::from_rgb(0x40, 0xC8, 0xF0);
    let line = Stroke::new(1.0, colour);
    for [a, b] in s.axis_lines(reach) {
        let (pa, pb) = (xf.to_screen(a.0, a.1), xf.to_screen(b.0, b.1));
        painter.extend(egui::Shape::dashed_line(&[pa, pb], line, 6.0, 4.0));
    }
    let c = xf.to_screen(s.centre.0, s.centre.1);
    let fill = if app.symmetry_drag {
        colour
    } else {
        Color32::from_black_alpha(160)
    };
    painter.circle(c, 6.0, fill, Stroke::new(1.5, colour));
    painter.circle_filled(c, 1.5, Color32::WHITE);
}

/// The symmetry controls of the options bar.
pub fn options(ui: &mut egui::Ui, app: &mut Ui) {
    ui.label("Symmetry");
    controls(ui, app);
}

/// The symmetry controls without their label (for a place that has its own label column, the
/// Brush dialog).
pub fn controls(ui: &mut egui::Ui, app: &mut Ui) {
    egui::ComboBox::from_id_salt("symmetry_mode")
        .selected_text(app.symmetry.mode.label())
        .width(90.0)
        .show_ui(ui, |ui| {
            for m in SymMode::ALL {
                ui.selectable_value(&mut app.symmetry.mode, m, m.label());
            }
        })
        .response
        .named("Symmetry")
        .on_hover_text("Repeat every dab mirrored or turned around a centre you can drag");
    if app.symmetry.mode == SymMode::Radial {
        ui.add_field(
            egui::DragValue::new(&mut app.symmetry.axes)
                .range(nvp_raster::symmetry::MIN_AXES..=nvp_raster::symmetry::MAX_AXES)
                .suffix(" axes"),
        )
        .named("Symmetry axes");
        ui.checkbox(&mut app.symmetry.mirror, "Mirror")
            .on_hover_text("Mirror every turned copy too (a kaleidoscope)");
    }
    if app.symmetry.active() {
        ui.add_field(
            egui::DragValue::new(&mut app.symmetry.angle)
                .range(-180.0..=180.0)
                .suffix(" deg"),
        )
        .named("Symmetry angle")
        .on_hover_text("Turn of the symmetry axes");
        if ui
            .add_enabled(app.symmetry_centre_set, egui::Button::new("Centre"))
            .on_hover_text("Put the symmetry centre back in the middle of the canvas")
            .clicked()
        {
            app.set_symmetry_centre(None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_centre_starts_in_the_middle_and_copies_follow_the_layer() {
        let mut ui = Ui::demo();
        let (w, h) = ui.doc.canvas_size();
        ui.symmetry.mode = SymMode::Vertical;
        assert_eq!(ui.symmetry_now().centre, (w as f32 / 2.0, h as f32 / 2.0));
        ui.set_symmetry_centre(Some((10.0, 20.0)));
        assert_eq!(ui.symmetry_now().centre, (10.0, 20.0));
        let layer = ui.doc.walk()[0];
        assert_eq!(ui.symmetry_copies_for(layer).len(), 1);
        ui.set_symmetry_centre(None);
        assert_eq!(ui.symmetry_now().centre.0, w as f32 / 2.0);
        ui.symmetry.mode = SymMode::Off;
        assert!(ui.symmetry_copies_for(layer).is_empty());
        assert!(applies_to(Tool::Brush) && applies_to(Tool::CloneStamp));
        assert!(!applies_to(Tool::Move));
    }
}
