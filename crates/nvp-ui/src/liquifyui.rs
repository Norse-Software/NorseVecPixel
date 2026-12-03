//! Liquify and Spot Heal tools.
//!
//! LIQUIFY keeps the layer's ORIGINAL pixels and a displacement field (`nvp_raster::liquify`).
//! After every brush segment the dirty rectangle of the layer is recomputed from original +
//! field and written into the layer, so the result is live on screen. Everything the session
//! changed is recorded by one `StrokeRecorder`, and becomes ONE undo step when the session is
//! committed (Apply, Enter, another tool or layer, a tab switch, any other command, undo).
//! Reset (or Esc) puts the original pixels back and records nothing.
//!
//! Before a session starts on the canvas the layer is made ready the way the painting tools do
//! it: text, shapes, tables, picture frames and smart objects are turned into pixels, a warp is
//! applied, and when a pixel selection limits the change on a moved, scaled or turned layer its
//! transform is applied so the selection lines up. Those steps are folded into the session's
//! undo step. Without a selection the pointer is simply mapped into the layer's own pixels.
//!
//! SPOT HEAL is an ordinary stroke: every dab finds its own source (`nvp_raster::spot_heal_dab`).

use egui::{PointerButton, Response};
use nvp_core::{Batch, LayerId, LayerKind, StrokeRecorder, TiledImage};
use nvp_raster::{DisplacementMap, LiquifyMode, StrokePath};

use crate::app::{ActiveStroke, Ui};
use crate::canvas::{Xf, dab_for, stroke_points};
use crate::persona::Tool;
use crate::theme::Named;

/// Vertices of the displacement field are this many layer pixels apart.
pub const FIELD_CELL: u32 = 4;

/// A liquify session on one layer.
pub struct LiquifySession {
    pub layer: LayerId,
    /// The layer's pixels before the session; every result is computed from these.
    original: TiledImage,
    map: DisplacementMap,
    rec: StrokeRecorder,
    /// Where the pointer was at the last dab of the stroke in progress.
    last: Option<(f32, f32)>,
    /// How many history steps were made to get the layer ready (rasterise, apply a warp or a
    /// transform); they become part of the session's one undo step.
    prep: usize,
}

impl LiquifySession {
    fn new(layer: LayerId, original: TiledImage) -> Self {
        let map = DisplacementMap::new(original.width(), original.height(), FIELD_CELL);
        Self {
            layer,
            original,
            map,
            rec: StrokeRecorder::new(layer),
            last: None,
            prep: 0,
        }
    }
}

impl Ui {
    /// True while a liquify session has changes that are not yet an undo step.
    pub fn liquify_pending(&self) -> bool {
        self.liquify.is_some()
    }

    /// One brush movement to `to` (layer pixels): updates the field and the layer.
    pub fn liquify_move(&mut self, layer: LayerId, to: (f32, f32), radius: f32, amount: f32) {
        if self.liquify.as_ref().is_some_and(|s| s.layer != layer) {
            self.liquify_commit();
        }
        if self.liquify.is_none() {
            let Some(original) = self.doc.pixels(layer).cloned() else {
                return;
            };
            self.liquify = Some(LiquifySession::new(layer, original));
        }
        let mode = self.liquify_mode;
        let Some(s) = self.liquify.as_mut() else {
            return;
        };
        let from = s.last.unwrap_or(to);
        s.map.stroke_segment(mode, from, to, radius, amount);
        s.last = Some(to);
        if matches!(mode, LiquifyMode::Freeze | LiquifyMode::Thaw) {
            return;
        }
        let pad = radius + s.map.cell() * 2.0;
        let x0 = (from.0.min(to.0) - pad).floor().max(0.0) as u32;
        let y0 = (from.1.min(to.1) - pad).floor().max(0.0) as u32;
        let x1 = (from.0.max(to.0) + pad).ceil().max(0.0) as u32;
        let y1 = (from.1.max(to.1) + pad).ceil().max(0.0) as u32;
        if let Some((img, sel)) = self.doc.pixels_and_selection(layer) {
            let LiquifySession {
                original, map, rec, ..
            } = s;
            nvp_raster::liquify::apply_rect(original, img, map, sel, (x0, y0, x1, y1), |im, k| {
                rec.touch(im, k);
            });
        }
    }

    /// Ends the pointer stroke of the session (the next movement starts a new one).
    pub fn liquify_lift(&mut self) {
        if let Some(s) = self.liquify.as_mut() {
            s.last = None;
        }
    }

    /// Starts a session on the selected layer from the canvas, getting the layer ready first
    /// (see the module comment). Returns the layer, or a message that says what to do.
    pub fn liquify_start(&mut self) -> Result<LayerId, String> {
        if self.editable_mask_layer().is_some() {
            return Err(
                "Liquify moves the layer's pixels, not its mask: switch the Layers \
                        panel from editing the mask to editing the layer"
                    .into(),
            );
        }
        let Some(id) = self.selected else {
            return Err("Select the pixel layer to liquify in the Layers panel first".into());
        };
        let Some(layer) = self.doc.layer(id) else {
            return Err("Select the pixel layer to liquify in the Layers panel first".into());
        };
        if layer.locked {
            return Err("The layer is locked: unlock it in the Layers panel first".into());
        }
        if !layer.visible {
            return Err("The layer is hidden: show it in the Layers panel first".into());
        }
        let smart = self.doc.smart(id).is_some();
        if layer.kind != LayerKind::Pixel && !smart {
            return Err(
                "Liquify works on pixel, text and shape layers: groups, adjustment, \
                        filter and fill layers have no pixels to push"
                    .into(),
            );
        }
        let before = self.history.len();
        self.ensure_not_text(id);
        if self.doc.layer(id).is_some_and(|l| l.warp.is_some()) {
            return Err("The layer's warp could not be applied: apply or reset it first".into());
        }
        if self.doc.selection().is_some()
            && !self.doc.effective_transform(id).is_identity()
            && !self.ensure_canvas_aligned(id)
        {
            return Err(self.message.clone().unwrap_or_else(|| {
                "The layer's transform could not be applied: apply it first".into()
            }));
        }
        let Some(original) = self.doc.pixels(id).cloned() else {
            return Err("The layer has no pixels to liquify".into());
        };
        let mut session = LiquifySession::new(id, original);
        session.prep = self.history.len().saturating_sub(before);
        self.liquify = Some(session);
        Ok(id)
    }

    /// Keeps the result as one undo step (together with the steps that got the layer ready).
    pub fn liquify_commit(&mut self) {
        let Some(s) = self.liquify.take() else {
            return;
        };
        let Some(cmd) = self.doc.pixels(s.layer).and_then(|img| s.rec.finish(img)) else {
            return;
        };
        let cmd: Box<dyn nvp_core::Command> = Box::new(cmd.labelled("Liquify"));
        if s.prep > 0 && self.history.len() >= s.prep {
            let mut cmds = self.history.take_last(s.prep);
            cmds.push(cmd);
            self.history
                .record(Box::new(Batch::applied("Liquify", cmds)));
        } else {
            self.history.record(cmd);
        }
    }

    /// Throws the session away: the layer gets its original pixels back.
    pub fn liquify_reset(&mut self) {
        let Some(s) = self.liquify.take() else {
            return;
        };
        if let Some(img) = self.doc.pixels_mut(s.layer) {
            *img = s.original;
        }
    }

    /// Ends a session that no longer fits what is selected or which tool is active.
    pub fn liquify_housekeeping(&mut self) {
        let stale = self
            .liquify
            .as_ref()
            .is_some_and(|s| self.tool != Tool::Liquify || self.selected != Some(s.layer));
        if stale {
            self.liquify_commit();
        }
    }
}

/// The Liquify tool on the canvas.
pub fn liquify_input(response: &Response, ui: &egui::Ui, app: &mut Ui, xf: Xf) {
    app.liquify_housekeeping();
    if app.tool != Tool::Liquify {
        return;
    }
    if app.liquify.is_some() {
        if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            app.liquify_commit();
            return;
        }
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            app.liquify_reset();
            return;
        }
    }
    let pen_down = app.stylus.near && app.stylus.down && response.is_pointer_button_down_on();
    let primary = pen_down
        || response.dragged_by(PointerButton::Primary)
        || response.clicked_by(PointerButton::Primary);
    if !primary {
        app.liquify_lift();
        return;
    }
    // Twirl, pucker, bloat and reconstruct act while the pointer holds still: keep frames
    // coming while the button is down (egui draws nothing new when nothing moves).
    ui.ctx().request_repaint();
    let layer = match app.liquify.as_ref().map(|s| s.layer) {
        Some(id) if app.selected == Some(id) => id,
        _ => {
            app.liquify_commit();
            match app.liquify_start() {
                Ok(id) => id,
                Err(why) => {
                    app.message = Some(why);
                    return;
                }
            }
        }
    };
    // The brush size is in canvas pixels; the field works in the layer's own pixels.
    let (sx, sy) = app.doc.effective_transform(layer).scale();
    let layer_scale = ((sx.abs() + sy.abs()) / 2.0).max(1e-3);
    let brush = app.brush;
    let settings = app.settings.clone();
    let density = app.liquify_density;
    for p in stroke_points(app, ui) {
        let Some((pt, _moved)) = crate::mover::to_layer_space(&app.doc, layer, xf.to_doc(p.pos))
        else {
            continue;
        };
        let dab = dab_for(&settings, &brush, &p);
        app.liquify_move(layer, pt, dab.radius / layer_scale, density * dab.flow);
    }
}

/// The Spot Heal tool on the canvas: a click or a short stroke over a blemish.
pub fn spot_heal_input(response: &Response, ui: &egui::Ui, app: &mut Ui, xf: Xf) {
    if app.tool != Tool::SpotHeal {
        return;
    }
    if app.editable_mask_layer().is_some() {
        return;
    }
    let pen_down = app.stylus.near && app.stylus.down && response.is_pointer_button_down_on();
    let primary = pen_down
        || response.dragged_by(PointerButton::Primary)
        || response.clicked_by(PointerButton::Primary);
    if !primary {
        return;
    }
    let Some(layer) = app.editable_pixel_layer() else {
        app.message = Some("Select a visible, unlocked pixel layer first".into());
        return;
    };
    if app.stroke.is_none() {
        app.ensure_not_text(layer);
        if app.doc.selection().is_some() {
            app.ensure_canvas_aligned(layer);
        }
    }
    if app.stroke.as_ref().is_some_and(|s| s.rec.layer() != layer) {
        crate::canvas::finish_stroke(app);
    }
    let brush = app.brush;
    let settings = app.settings.clone();
    let points = stroke_points(app, ui);
    let stroke = app.stroke.get_or_insert_with(|| ActiveStroke {
        rec: StrokeRecorder::new(layer),
        path: StrokePath::new(),
    });
    for p in points {
        let Some((pt, moved)) = crate::mover::to_layer_space(&app.doc, layer, xf.to_doc(p.pos))
        else {
            continue;
        };
        let dab = dab_for(&settings, &brush, &p);
        if let Some((img, sel)) = app.doc.pixels_and_selection(layer) {
            let sel = if moved { None } else { sel };
            let ActiveStroke { rec, path } = stroke;
            path.walk(&dab, pt.0, pt.1, |x, y| {
                nvp_raster::spot_heal_dab(img, rec, &dab, sel, x, y);
            });
        }
    }
}

/// The Liquify tool's hint in the status bar: the strokes of a session become one undo step.
pub(crate) const LIQUIFY_HINT: &str = "Drag over the pixels · Enter or Apply keeps all strokes as \
     one undo step; Esc discards them · pen pressure scales size and density";

/// Options bar of the Liquify tool.
pub fn liquify_options(ui: &mut egui::Ui, app: &mut Ui) {
    ui.separator();
    // One drop-down for the eight modes keeps the whole bar (Size, Density, Apply) in view in
    // a 1280 pt window, also in the floating layout.
    ui.label("Mode");
    egui::ComboBox::from_id_salt("liquify_mode")
        .selected_text(app.liquify_mode.label())
        .show_ui(ui, |ui| {
            for mode in LiquifyMode::ALL {
                ui.selectable_value(&mut app.liquify_mode, mode, mode.label());
            }
        })
        .named("Mode");
    ui.separator();
    ui.label("Size");
    ui.add(crate::slider::Slider::new(
        &mut app.brush.radius,
        2.0..=400.0,
    ))
    .named("Size");
    ui.label("Density");
    ui.add(crate::slider::Slider::new(&mut app.liquify_density, 0.02..=1.0).percent())
        .named("Density");
    ui.separator();
    let pending = app.liquify_pending();
    let apply = ui.add_enabled(pending, egui::Button::new("Apply"));
    crate::theme::named(apply.clone(), "Apply liquify");
    if apply.clicked() {
        app.liquify_commit();
    }
    let reset = ui.add_enabled(pending, egui::Button::new("Reset"));
    crate::theme::named(reset.clone(), "Reset liquify");
    if reset.clicked() {
        app.liquify_reset();
    }
    crate::menus::tool_hint(ui, LIQUIFY_HINT);
}

/// Options bar of the Spot Heal tool.
pub fn spot_heal_options(ui: &mut egui::Ui, app: &mut Ui) {
    ui.separator();
    ui.label("Size");
    ui.add(crate::slider::Slider::new(
        &mut app.brush.radius,
        2.0..=300.0,
    ))
    .named("Size");
    ui.label("Hardness");
    ui.add(crate::slider::Slider::new(&mut app.brush.hardness, 0.0..=1.0).percent())
        .named("Hardness");
    ui.label("Opacity");
    ui.add(crate::slider::Slider::new(&mut app.brush.opacity, 0.01..=1.0).percent())
        .named("Opacity");
    crate::menus::tool_hint(
        ui,
        "Click on a blemish · make the brush a little larger than the flaw",
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The status bar says that a Liquify session is one undo step and Esc discards it.
    #[test]
    fn the_liquify_hint_says_the_session_is_one_undo_step() {
        let ctx = egui::Context::default();
        let mut app = Ui::new();
        app.tool = Tool::Liquify;
        let mut hint = None;
        for _ in 0..2 {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                crate::menus::options_bar(ui, &mut app);
                hint = crate::menus::take_tool_hint(ui.ctx());
            });
            out.textures_delta.clear();
        }
        let hint = hint.expect("a hint");
        assert!(hint.contains("one undo step"), "{hint}");
        assert!(hint.contains("Esc discards"), "{hint}");
    }

    fn ui_with_dot() -> (Ui, LayerId) {
        let mut ui = Ui::demo();
        let id = ui.selected.unwrap();
        ui.exec(nvp_core::SetSelection::new("Deselect", None));
        ui.doc
            .pixels_mut(id)
            .unwrap()
            .fill_rect(250, 250, 120, 120, [255, 0, 0, 255]);
        (ui, id)
    }

    #[test]
    fn a_session_is_one_undo_step_and_reset_restores_the_pixels() {
        let (mut ui, id) = ui_with_dot();
        let before = ui.doc.pixels(id).unwrap().clone();
        let steps = ui.history.len();
        ui.liquify_mode = LiquifyMode::Push;
        ui.liquify_move(id, (300.0, 300.0), 80.0, 1.0);
        for i in 1..10 {
            ui.liquify_move(id, (300.0 + 12.0 * i as f32, 300.0), 80.0, 1.0);
        }
        ui.liquify_lift();
        ui.liquify_move(id, (500.0, 500.0), 80.0, 1.0);
        ui.liquify_move(id, (560.0, 520.0), 80.0, 1.0);
        assert!(ui.liquify_pending());
        assert_eq!(
            ui.history.len(),
            steps,
            "nothing recorded before the commit"
        );
        ui.liquify_commit();
        assert_eq!(ui.history.len(), steps + 1);
        let after = ui.doc.pixels(id).unwrap().clone();
        assert!(
            !same(&after, &before),
            "the stroke must have changed pixels"
        );
        ui.undo();
        let undone = ui.doc.pixels(id).unwrap();
        assert!(same(undone, &before));
        ui.redo();
        assert!(same(ui.doc.pixels(id).unwrap(), &after));
        // Reset: the original comes back and nothing is recorded.
        ui.undo();
        ui.liquify_move(id, (300.0, 300.0), 80.0, 1.0);
        ui.liquify_move(id, (360.0, 300.0), 80.0, 1.0);
        ui.liquify_reset();
        assert!(!ui.liquify_pending());
        assert!(same(ui.doc.pixels(id).unwrap(), &before));
    }

    #[test]
    fn another_command_commits_the_session_first() {
        let (mut ui, id) = ui_with_dot();
        ui.liquify_move(id, (300.0, 300.0), 80.0, 1.0);
        ui.liquify_move(id, (360.0, 300.0), 80.0, 1.0);
        let before = ui.doc.pixels(id).unwrap().clone();
        let steps = ui.history.len();
        ui.undo();
        assert!(!ui.liquify_pending());
        // The session became a step, and the undo then took that very step back.
        assert_eq!(ui.history.len(), steps);
        assert!(!same(ui.doc.pixels(id).unwrap(), &before));
    }

    fn same(a: &TiledImage, b: &TiledImage) -> bool {
        a.width() == b.width()
            && a.height() == b.height()
            && (0..a.height()).all(|y| (0..a.width()).all(|x| a.pixel(x, y) == b.pixel(x, y)))
    }
}
