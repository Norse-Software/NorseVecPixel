//! The Patch tool.
//!
//! The selection is the patch. With no selection (or a press outside it) the tool draws a lasso
//! like the Lasso tool. A press inside the selection starts a drag; the outline follows the
//! pointer, and on release the repair is made by `nvp_raster::patch_selection`:
//!
//! * Source: the selection marks the flaw; the pixels where it was dragged to are copied into it.
//! * Destination: the selection marks clean pixels; they are copied to where it was dragged to.
//!
//! The pixel work is a pure function in `nvp-raster`; this file only turns the drag into an offset.
//! A repair is ONE undo step (a `StrokeRecorder` result).

use egui::{Color32, PointerButton, Response};
use nvp_core::{LayerId, StrokeRecorder};
use nvp_raster::PatchParams;

use crate::app::Ui;
use crate::canvas::Xf;
use crate::persona::Tool;
use crate::theme::Named;

/// Which side of the drag the selection stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PatchMode {
    /// The selection is the flaw, dragged onto clean pixels.
    #[default]
    Source,
    /// The selection holds clean pixels, dragged onto the flaw.
    Destination,
}

impl PatchMode {
    pub fn label(self) -> &'static str {
        match self {
            PatchMode::Source => "Source",
            PatchMode::Destination => "Destination",
        }
    }
}

/// A selection being dragged to a new place (canvas pixels).
#[derive(Clone, Copy, Debug)]
pub struct PatchDrag {
    pub start: (f32, f32),
    pub delta: (f32, f32),
}

/// The tool's settings and the gesture in progress.
#[derive(Clone, Debug)]
pub struct PatchState {
    pub mode: PatchMode,
    /// Match colour and tone to the surroundings (off = copy as it is).
    pub heal: bool,
    pub strength: f32,
    /// The outline being drawn when there was no selection to drag.
    pub lasso: Vec<(f32, f32)>,
    pub drag: Option<PatchDrag>,
}

impl Default for PatchState {
    fn default() -> Self {
        Self {
            mode: PatchMode::Source,
            heal: true,
            strength: 1.0,
            lasso: Vec::new(),
            drag: None,
        }
    }
}

impl PatchState {
    /// Drops a half-made gesture.
    pub fn cancel(&mut self) {
        self.lasso.clear();
        self.drag = None;
    }
}

impl Ui {
    /// Patches the selected area of `layer`: the selection is dragged by `delta` canvas pixels
    /// (see `PatchMode`). One undo step. Returns whether anything changed; says why when not.
    pub fn apply_patch(&mut self, layer: LayerId, delta: (i32, i32)) -> bool {
        if delta == (0, 0) {
            self.message = Some("Drag the selection to another place first".into());
            return false;
        }
        if self.doc.selection().is_none() {
            self.message = Some("Make a selection around the flaw first".into());
            return false;
        }
        self.settle();
        self.ensure_not_text(layer);
        if !self.ensure_canvas_aligned(layer) {
            return false;
        }
        let (shift, offset) = match self.patch.mode {
            PatchMode::Source => ((0, 0), delta),
            PatchMode::Destination => (delta, (-delta.0, -delta.1)),
        };
        let params = PatchParams {
            offset,
            heal: self.patch.heal,
            strength: self.patch.strength,
        };
        let mut rec = StrokeRecorder::new(layer);
        let changed = match self.doc.pixels_and_selection(layer) {
            Some((img, Some(sel))) => {
                nvp_raster::patch_selection(img, &mut rec, sel, shift, &params)
            }
            _ => false,
        };
        let command = self.doc.pixels(layer).and_then(|img| rec.finish(img));
        match command {
            Some(cmd) if changed => {
                self.history.record(Box::new(cmd.labelled("Patch")));
                true
            }
            _ => {
                self.message = Some(
                    "The patch changed nothing (the source is outside the picture or empty)".into(),
                );
                false
            }
        }
    }
}

/// The Patch tool on the canvas.
/// Screen points around a press that still count as "on the selection".
const PRESS_SLOP: f32 = 4.0;

/// True when the press point, or a pixel within `slop` canvas pixels of it, is selected.
fn press_inside(mask: &nvp_core::TiledMask, d: (f32, f32), slop: f32) -> bool {
    let r = slop.ceil() as i64;
    let (cx, cy) = (d.0.floor() as i64, d.1.floor() as i64);
    (-r..=r).any(|dy| {
        (-r..=r).any(|dx| {
            let (x, y) = (cx + dx, cy + dy);
            x >= 0 && y >= 0 && mask.get(x as u32, y as u32) > 0
        })
    })
}

pub fn patch_input(response: &Response, ui: &egui::Ui, app: &mut Ui, xf: Xf) {
    if app.tool != Tool::Patch {
        if !app.patch.lasso.is_empty() || app.patch.drag.is_some() {
            app.patch.cancel();
        }
        return;
    }
    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        app.patch.cancel();
    }
    if app.editable_mask_layer().is_some() {
        return;
    }
    let pos = ui.input(|i| i.pointer.interact_pos());
    // egui reports a drag only after the pointer has moved a few points, so the position at that
    // moment can already lie outside the selection; the press point is what counts.
    let press = ui.input(|i| i.pointer.press_origin()).or(pos);
    if response.drag_started_by(PointerButton::Primary)
        && let Some(p) = press
    {
        let d = xf.to_doc(p);
        let inside = app
            .doc
            .selection()
            .is_some_and(|m| press_inside(m, d, PRESS_SLOP / xf.zoom.max(1e-3)));
        if inside {
            app.patch.drag = Some(PatchDrag {
                start: d,
                delta: (0.0, 0.0),
            });
        } else {
            app.patch.lasso = vec![d];
        }
    }
    if response.dragged_by(PointerButton::Primary)
        && let Some(p) = pos
    {
        let d = xf.to_doc(p);
        if let Some(drag) = app.patch.drag.as_mut() {
            drag.delta = (d.0 - drag.start.0, d.1 - drag.start.1);
        } else if !app.patch.lasso.is_empty() {
            let far = app.patch.lasso.last().is_none_or(|l| {
                ((d.0 - l.0).powi(2) + (d.1 - l.1).powi(2)).sqrt() * xf.zoom >= 2.0
            });
            if far {
                app.patch.lasso.push(d);
            }
        }
    }
    if response.drag_stopped() {
        if let Some(drag) = app.patch.drag.take() {
            let delta = (drag.delta.0.round() as i32, drag.delta.1.round() as i32);
            if (drag.delta.0.abs() * xf.zoom >= 2.0 || drag.delta.1.abs() * xf.zoom >= 2.0)
                && let Some(layer) = app.editable_pixel_layer()
            {
                app.apply_patch(layer, delta);
            } else if app.editable_pixel_layer().is_none() {
                app.message = Some("Select a visible, unlocked pixel layer first".into());
            }
        } else {
            let points = std::mem::take(&mut app.patch.lasso);
            if points.len() >= 3 {
                let (w, h) = app.doc.canvas_size();
                let shape = nvp_raster::lasso(w, h, &points);
                let op = ui.input(|i| crate::canvas::select_op(i.modifiers));
                app.commit_selection(shape, op, "Patch selection");
            }
        }
    }
    if response.clicked_by(PointerButton::Primary) {
        app.deselect();
    }
}

/// The outline being drawn and the selection outline following the pointer while dragging.
pub fn draw(painter: &egui::Painter, app: &Ui, xf: Xf) {
    let white = egui::Stroke::new(1.0, Color32::WHITE);
    let dark = egui::Stroke::new(1.0, Color32::BLACK);
    if app.patch.lasso.len() >= 2 {
        let line: Vec<_> = app
            .patch
            .lasso
            .iter()
            .map(|p| xf.to_screen(p.0, p.1))
            .collect();
        painter.add(egui::Shape::line(line.clone(), white));
        painter.extend(egui::Shape::dashed_line(&line, dark, 4.0, 4.0));
    }
    if let Some(drag) = app.patch.drag {
        let tint = egui::Stroke::new(1.5, Color32::from_rgb(0xFF, 0xD0, 0x40));
        let many = app.outline_cache.1.len() > 20_000;
        for s in app.outline_cache.1.iter().step_by(if many { 4 } else { 1 }) {
            let a = xf.to_screen(s[0] + drag.delta.0, s[1] + drag.delta.1);
            let b = xf.to_screen(s[2] + drag.delta.0, s[3] + drag.delta.1);
            painter.line_segment([a, b], tint);
        }
    }
}

/// Options bar of the Patch tool.
pub fn patch_options(ui: &mut egui::Ui, app: &mut Ui) {
    ui.separator();
    ui.label("Patch is");
    for mode in [PatchMode::Source, PatchMode::Destination] {
        let r = ui.selectable_label(app.patch.mode == mode, mode.label());
        crate::theme::named(r.clone(), mode.label());
        if r.clicked() {
            app.patch.mode = mode;
        }
    }
    ui.separator();
    ui.checkbox(&mut app.patch.heal, "Heal").named("Heal");
    ui.label("Strength");
    ui.add(crate::slider::Slider::new(&mut app.patch.strength, 0.05..=1.0).percent())
        .named("Strength");
    crate::menus::tool_hint(
        ui,
        match app.patch.mode {
            PatchMode::Source => "Draw around the flaw, then drag it onto clean pixels",
            PatchMode::Destination => "Draw around clean pixels, then drag them onto the flaw",
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_core::{SetSelection, TiledImage, TiledMask};

    fn setup() -> (Ui, LayerId, TiledImage) {
        let mut ui = Ui::demo();
        let id = ui.selected.unwrap();
        let pixels = ui.doc.pixels_mut(id).unwrap();
        pixels.fill_rect(0, 0, 600, 400, [60, 120, 60, 255]);
        pixels.fill_rect(300, 200, 40, 40, [250, 20, 20, 255]);
        pixels.fill_rect(380, 0, 220, 400, [90, 160, 90, 255]);
        let (w, h) = ui.doc.canvas_size();
        ui.exec(SetSelection::new(
            "Select",
            Some(TiledMask::rect(w, h, 295, 195, 345, 245)),
        ));
        let before = ui.doc.pixels(id).unwrap().clone();
        (ui, id, before)
    }

    #[test]
    fn a_press_near_the_edge_of_the_selection_counts_as_inside() {
        let mask = TiledMask::rect(600, 400, 100, 100, 110, 200);
        assert!(press_inside(&mask, (105.5, 150.0), 0.0));
        assert!(!press_inside(&mask, (96.0, 150.0), 0.0));
        assert!(press_inside(&mask, (97.0, 150.0), 4.0));
        assert!(!press_inside(&mask, (90.0, 150.0), 4.0));
        assert!(!press_inside(&mask, (-5.0, -5.0), 2.0));
    }

    #[test]
    fn source_mode_fills_the_selection_from_where_it_was_dragged() {
        let (mut ui, id, before) = setup();
        let steps = ui.history.len();
        ui.patch.heal = false;
        assert!(ui.apply_patch(id, (105, 0)));
        assert_eq!(ui.history.len(), steps + 1, "one undo step");
        let px = ui.doc.pixels(id).unwrap();
        assert_eq!(px.pixel(320, 220), before.pixel(425, 220));
        assert_eq!(px.pixel(290, 220), before.pixel(290, 220));
        ui.undo();
        assert_eq!(
            ui.doc.pixels(id).unwrap().pixel(320, 220),
            [250, 20, 20, 255]
        );
        ui.redo();
        assert_eq!(
            ui.doc.pixels(id).unwrap().pixel(320, 220),
            before.pixel(425, 220)
        );
    }

    #[test]
    fn healing_matches_the_surroundings_of_the_flaw() {
        let (mut ui, id, _) = setup();
        ui.patch.heal = true;
        assert!(ui.apply_patch(id, (105, 0)));
        let px = ui.doc.pixels(id).unwrap().pixel(320, 220);
        // The clean area is lighter green overall; healed it takes the darker surroundings.
        for (c, want) in [60i32, 120, 60].into_iter().enumerate() {
            assert!((i32::from(px[c]) - want).abs() <= 3, "{px:?}");
        }
    }

    #[test]
    fn destination_mode_copies_the_selection_to_where_it_was_dragged() {
        let (mut ui, id, before) = setup();
        ui.patch.mode = PatchMode::Destination;
        ui.patch.heal = false;
        assert!(ui.apply_patch(id, (0, 100)));
        let px = ui.doc.pixels(id).unwrap();
        assert_eq!(px.pixel(320, 320), before.pixel(320, 220));
        assert_eq!(
            px.pixel(320, 220),
            before.pixel(320, 220),
            "selection untouched"
        );
    }

    #[test]
    fn refuses_without_selection_or_movement() {
        let (mut ui, id, _) = setup();
        assert!(!ui.apply_patch(id, (0, 0)));
        ui.exec(SetSelection::new("Deselect", None));
        assert!(!ui.apply_patch(id, (50, 0)));
        assert!(ui.message.is_some());
    }
}
