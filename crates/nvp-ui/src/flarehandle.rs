//! On-canvas handle of a Lens Flare filter layer (Move tool): a round handle on the light, with
//! a thin line along the flare's axis (from the light through the middle of the picture, where
//! the ghosts lie). Dragging the handle moves the light live; letting go records one undo step.

use egui::{Color32, Stroke};
use nvp_core::{Filter, LayerId, LayerKind, LensFlare, SetFilter};

use crate::app::Ui;
use crate::canvas::Xf;
use crate::persona::Tool;

/// How close (screen points) the pointer must be to grab the handle.
const GRAB: f32 = 12.0;

fn canvas_size(app: &Ui) -> (f32, f32) {
    let (w, h) = app.doc.canvas_size();
    (w as f32, h as f32)
}

impl Ui {
    /// The selected layer and its flare, when it is a Lens Flare filter layer.
    pub fn flare_target(&self) -> Option<(LayerId, LensFlare)> {
        let id = self.selected?;
        if self.doc.layer(id)?.kind != LayerKind::LiveFilter {
            return None;
        }
        match self.doc.filter(id)? {
            Filter::LensFlare(f) => Some((id, *f)),
            _ => None,
        }
    }

    /// Moves the light of flare layer `id` to canvas point `p` for the live preview; the first
    /// move remembers the old settings so `finish_flare_drag` can record one undo step.
    pub fn drag_flare_light(&mut self, id: LayerId, p: (f32, f32)) {
        let size = canvas_size(self);
        let Some(Filter::LensFlare(f)) = self.doc.filter(id).copied() else {
            return;
        };
        let moved = f.with_light_at(p, size);
        if moved == f {
            return;
        }
        if self.filter_edit.as_ref().is_none_or(|(e, _)| *e != id) {
            self.filter_edit = Some((id, Filter::LensFlare(f)));
        }
        let _ = self.doc.set_filter(id, Filter::LensFlare(moved));
    }

    /// Ends a drag of the light: the old settings go back and the change is recorded as one
    /// undo step.
    pub fn finish_flare_drag(&mut self) {
        self.flare_drag = None;
        let Some((id, before)) = self.filter_edit.take() else {
            return;
        };
        let Some(now) = self.doc.filter(id).copied() else {
            return;
        };
        if now != before {
            let _ = self.doc.set_filter(id, before);
            self.exec(SetFilter::new(id, now));
        }
    }
}

/// Handles the pointer for a selected Lens Flare layer with the Move tool. Returns true while the
/// light is being dragged (the Move tool must then leave the pointer alone).
pub fn input(response: &egui::Response, ui: &egui::Ui, app: &mut Ui, xf: Xf) -> bool {
    use egui::PointerButton::Primary;
    if app.tool != Tool::Move {
        if app.flare_drag.is_some() {
            app.finish_flare_drag();
        }
        return false;
    }
    if let Some(id) = app.flare_drag {
        if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
            app.drag_flare_light(id, xf.to_doc(pos));
        }
        if !ui.input(|i| i.pointer.primary_down()) {
            app.finish_flare_drag();
        }
        return true;
    }
    let Some((id, flare)) = app.flare_target() else {
        return false;
    };
    if !response.drag_started_by(Primary) {
        return false;
    }
    let Some(press) = ui.input(|i| i.pointer.press_origin()) else {
        return false;
    };
    let light = flare.light_point(canvas_size(app));
    if xf.to_screen_pos(light).distance(press) <= GRAB {
        app.flare_drag = Some(id);
        return true;
    }
    false
}

/// Draws the handle of the selected Lens Flare layer (Move tool).
pub fn draw(painter: &egui::Painter, app: &Ui, xf: Xf) {
    if app.tool != Tool::Move {
        return;
    }
    let Some((_, flare)) = app.flare_target() else {
        return;
    };
    let size = canvas_size(app);
    let light = flare.light_point(size);
    let centre = (size.0 / 2.0, size.1 / 2.0);
    let opposite = (2.0 * centre.0 - light.0, 2.0 * centre.1 - light.1);
    let [l, c, o] = [light, centre, opposite].map(|p| xf.to_screen_pos(p));
    // The axis the ghosts lie on, light to the far side.
    let axis = Color32::from_rgba_unmultiplied(255, 255, 255, 110);
    painter.line_segment([l, o], Stroke::new(1.0, Color32::from_black_alpha(90)));
    painter.line_segment([l, o], Stroke::new(1.0, axis));
    painter.circle_stroke(c, 3.0, Stroke::new(1.0, axis));
    // The light: a ring with short sun rays.
    let gold = Color32::from_rgb(0xF2, 0xB8, 0x2C);
    painter.circle_filled(l, 7.0, Color32::from_black_alpha(120));
    painter.circle_stroke(l, 7.0, Stroke::new(2.0, gold));
    painter.circle_filled(l, 2.5, Color32::WHITE);
    for k in 0..8 {
        let a = k as f32 * std::f32::consts::FRAC_PI_4;
        let d = egui::vec2(a.cos(), a.sin());
        painter.line_segment([l + d * 9.0, l + d * 13.0], Stroke::new(1.5, gold));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flare_doc() -> (Ui, LayerId) {
        let mut app = Ui::demo();
        let id = app
            .doc
            .add_filter_layer(None, "Lens Flare", Filter::LensFlare(LensFlare::preset(0)))
            .unwrap();
        app.select_only(id);
        (app, id)
    }

    #[test]
    fn dragging_the_light_is_live_and_one_undo_step() {
        let (mut app, id) = flare_doc();
        assert!(app.flare_target().is_some());
        let steps = app.history.len();
        let (w, h) = canvas_size(&app);
        app.drag_flare_light(id, (0.25 * w, 0.2 * h));
        app.drag_flare_light(id, (0.75 * w, 0.8 * h));
        let Some(Filter::LensFlare(f)) = app.doc.filter(id).copied() else {
            panic!()
        };
        assert!(
            (f.x - 0.75).abs() < 1e-6 && (f.y - 0.8).abs() < 1e-6,
            "live while dragging"
        );
        assert_eq!(app.history.len(), steps, "no step while dragging");
        app.finish_flare_drag();
        assert_eq!(app.history.len(), steps + 1, "one step on release");
        app.undo();
        let Some(Filter::LensFlare(f)) = app.doc.filter(id).copied() else {
            panic!()
        };
        assert_eq!((f.x, f.y), (0.3, 0.3), "undo puts the light back");
        app.redo();
        let Some(Filter::LensFlare(f)) = app.doc.filter(id).copied() else {
            panic!()
        };
        assert!((f.x - 0.75).abs() < 1e-6 && (f.y - 0.8).abs() < 1e-6);
        // A release without a move records nothing.
        app.finish_flare_drag();
        assert_eq!(app.history.len(), steps + 1);
    }

    #[test]
    fn only_a_selected_flare_layer_has_a_handle() {
        let (mut app, id) = flare_doc();
        let blur = app
            .doc
            .add_filter_layer(None, "Blur", Filter::GaussianBlur { radius: 2.0 })
            .unwrap();
        app.select_only(blur);
        assert!(app.flare_target().is_none());
        app.select_only(id);
        assert_eq!(app.flare_target().map(|(l, _)| l), Some(id));
    }
}
