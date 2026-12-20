//! The Knife and Scissors tools, Blend between two shapes and Repeat (linear, radial, grid, along
//! a path). The geometry is in `nvp-vector` (`knife.rs`, `blend.rs`, `repeat.rs`); this file turns
//! shape layers into geometry and the results back into shape layers with
//! `Ui::replace_shapes`, as ONE undo step each.
//!
//! All of it is destructive on purpose: the originals are replaced by the
//! pieces, steps or copies; there are no live compound shapes yet.

use crate::theme::FieldExt as _;
use egui::{Color32, Stroke};
use nvp_core::vector::VectorData;
use nvp_core::{Batch, LayerId, Transform};
use nvp_vector as sv;

use crate::app::Ui;
use crate::canvas::Xf;
use crate::persona::Tool;
use crate::theme::Named;

type P = (f32, f32);

/// How close (screen points) the pointer must be to an outline for the Scissors to pick it.
const GRAB: f32 = 8.0;

/// What a repeat does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepeatMode {
    Linear,
    Radial,
    Grid,
    AlongPath,
}

impl RepeatMode {
    pub const ALL: [RepeatMode; 4] = [Self::Linear, Self::Radial, Self::Grid, Self::AlongPath];

    pub fn id(self) -> &'static str {
        match self {
            Self::Linear => "linear",
            Self::Radial => "radial",
            Self::Grid => "grid",
            Self::AlongPath => "path",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.id() == id)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Linear => "Linear",
            Self::Radial => "Radial",
            Self::Grid => "Grid",
            Self::AlongPath => "Along Path",
        }
    }
}

/// The numbers of a repeat (the dialog's fields and the API's parameters).
#[derive(Clone, Debug, PartialEq)]
pub struct RepeatParams {
    pub mode: RepeatMode,
    /// Copies in all (linear, radial, along a path).
    pub count: usize,
    pub dx: f32,
    pub dy: f32,
    /// Degrees each copy is turned more (linear), or added to the direction (along a path).
    pub angle: f32,
    /// Size factor from one copy to the next (linear).
    pub scale: f32,
    /// The middle of a radial repeat; `None` puts it one shape-size below the shape.
    pub centre: Option<P>,
    pub sweep: f32,
    /// Turn the copies with the circle (radial).
    pub turn: bool,
    pub cols: usize,
    pub rows: usize,
    /// Turn the copies to follow the path (along a path).
    pub follow: bool,
}

impl Default for RepeatParams {
    fn default() -> Self {
        Self {
            mode: RepeatMode::Linear,
            count: 5,
            dx: 40.0,
            dy: 0.0,
            angle: 0.0,
            scale: 1.0,
            centre: None,
            sweep: 360.0,
            turn: true,
            cols: 3,
            rows: 3,
            follow: true,
        }
    }
}

/// The settings window of Blend and Repeat.
#[derive(Clone, Debug)]
pub struct Dialog {
    /// `None` = Blend.
    pub repeat: Option<RepeatParams>,
    pub steps: usize,
    pub points: usize,
}

impl Dialog {
    pub fn blend() -> Self {
        Self {
            repeat: None,
            steps: 5,
            points: 64,
        }
    }

    pub fn repeat(mode: RepeatMode) -> Self {
        Self {
            repeat: Some(RepeatParams {
                mode,
                ..RepeatParams::default()
            }),
            steps: 5,
            points: 64,
        }
    }
}

/// What the tools and the window remember between frames.
#[derive(Default)]
pub struct State {
    /// The Knife line being dragged, in canvas pixels.
    pub knife: Option<(P, P)>,
    /// Where the Scissors would cut, in canvas pixels.
    pub scissors: Option<P>,
    pub dialog: Option<Dialog>,
}

/// A point of an outline the Scissors can cut at.
#[derive(Clone, Debug, PartialEq)]
pub struct ScissorHit {
    pub layer: LayerId,
    pub path: usize,
    pub segment: usize,
    pub t: f32,
    /// The point, in canvas pixels.
    pub at: P,
}

impl Ui {
    /// Maps a shape's parent space to the canvas (identity at the top level).
    fn parent_to_canvas(&self, id: LayerId) -> Transform {
        self.doc
            .layer(id)
            .and_then(|l| l.parent)
            .map_or(Transform::IDENTITY, |p| self.doc.effective_transform(p))
    }

    /// Shape layers a cut applies to: the selected shapes, or, with none selected, every
    /// visible shape. Locked layers are never touched.
    fn cut_targets(&mut self) -> Vec<LayerId> {
        let selected = self.selection();
        let free = |id: &LayerId| {
            self.doc.vector(*id).is_some()
                && self.doc.layer(*id).is_some_and(|l| !l.locked && l.visible)
        };
        let chosen: Vec<LayerId> = selected
            .into_iter()
            .filter(|id| self.doc.vector(*id).is_some())
            .collect();
        if chosen.is_empty() {
            self.doc.walk().into_iter().filter(free).collect()
        } else {
            chosen.into_iter().filter(free).collect()
        }
    }

    /// Folds the undo steps made since `before` into one.
    pub(crate) fn fold_steps(&mut self, before: usize, label: &str) {
        let made = self.history.len().saturating_sub(before);
        if made > 1 {
            let cmds = self.history.take_last(made);
            self.history.record(Box::new(Batch::applied(label, cmds)));
        }
    }

    /// Knife: cuts the shapes along the straight line `a`-`b` (canvas pixels). Returns how many
    /// shapes were cut. One undo step.
    pub fn knife_cut(&mut self, a: P, b: P) -> Result<usize, String> {
        let before = self.history.len();
        let mut cut = 0;
        let mut why: Option<String> = None;
        for id in self.cut_targets() {
            let Some(frame) = self.shape_in_parent(id) else {
                continue;
            };
            let Some(inv) = self.parent_to_canvas(id).inverse() else {
                continue;
            };
            match sv::cut_shape(&frame, inv.apply(a), inv.apply(b)) {
                Ok(pieces) => {
                    let pieces = pieces.into_iter().map(|p| (p, 0)).collect();
                    match self.replace_shapes("Knife", &[id], pieces, None, None) {
                        Ok(_) => cut += 1,
                        Err(e) => why = Some(e),
                    }
                }
                Err(sv::CutError::NoCrossing) => {}
                Err(e) => why = Some(e.to_string()),
            }
        }
        self.fold_steps(before, "Knife");
        if cut == 0 {
            Err(why.unwrap_or_else(|| "the line did not go across any shape".into()))
        } else {
            Ok(cut)
        }
    }

    /// The outline point nearest to canvas point `p` within `tol` canvas pixels, on a visible
    /// unlocked shape (`only` limits it to one layer).
    pub fn scissor_hit(&self, p: P, tol: f32, only: Option<LayerId>) -> Option<ScissorHit> {
        let mut best: Option<(f32, ScissorHit)> = None;
        for id in self.doc.walk().into_iter().rev() {
            if only.is_some_and(|o| o != id) {
                continue;
            }
            let ok = self.doc.layer(id).is_some_and(|l| l.visible && !l.locked);
            if !ok {
                continue;
            }
            let Some(frame) = self.shape_in_parent(id) else {
                continue;
            };
            let to_canvas = self.parent_to_canvas(id);
            let Some(inv) = to_canvas.inverse() else {
                continue;
            };
            let Some((d, path, segment, t)) = sv::distance_to_outline(&frame, inv.apply(p)) else {
                continue;
            };
            if d > tol || best.as_ref().is_some_and(|b| d >= b.0) {
                continue;
            }
            let Some(at) = sv::point_on(&frame.paths[path], segment, t) else {
                continue;
            };
            best = Some((
                d,
                ScissorHit {
                    layer: id,
                    path,
                    segment,
                    t,
                    at: to_canvas.apply(at),
                },
            ));
        }
        best.map(|b| b.1)
    }

    /// Scissors: splits the path at the hit. One undo step.
    pub fn scissors_cut(&mut self, hit: &ScissorHit) -> Result<Vec<LayerId>, String> {
        let frame = self
            .shape_in_parent(hit.layer)
            .ok_or_else(|| "that is not a shape layer".to_string())?;
        if self.doc.layer(hit.layer).is_some_and(|l| l.locked) {
            return Err("the shape layer is locked".into());
        }
        let pieces =
            sv::scissor_shape(&frame, hit.path, hit.segment, hit.t).map_err(|e| e.to_string())?;
        self.replace_shapes(
            "Scissors",
            &[hit.layer],
            pieces.into_iter().map(|p| (p, 0)).collect(),
            None,
            None,
        )
    }

    /// Blend between two shapes: `steps` shapes in between, grouped with the two ends. The
    /// lower shape in the stack is the start. One undo step.
    pub fn blend_shapes(
        &mut self,
        ids: &[LayerId],
        steps: usize,
        points: usize,
    ) -> Result<Vec<LayerId>, String> {
        let ids = self.shape_stack(ids)?;
        if ids.len() != 2 {
            return Err("select exactly two shapes".into());
        }
        let (a, b) = (
            self.shape_in_parent(ids[0])
                .ok_or("a shape could not be read")?,
            self.shape_in_parent(ids[1])
                .ok_or("a shape could not be read")?,
        );
        let middle = sv::blend_shapes(&a, &b, steps, points).map_err(|e| e.to_string())?;
        let mut pieces: Vec<(VectorData, usize)> = vec![(a, 0)];
        pieces.extend(middle.into_iter().map(|m| (m, 0)));
        pieces.push((b, 1));
        self.replace_shapes("Blend", &ids, pieces, Some("Blend"), None)
    }

    /// Repeat: copies of the shape `id` as a group (the shape itself is the first copy where
    /// that applies). `path_layer` is the outline to follow for `AlongPath`; it stays as it
    /// is. One undo step.
    pub fn repeat_shape(
        &mut self,
        id: LayerId,
        params: &RepeatParams,
        path_layer: Option<LayerId>,
    ) -> Result<Vec<LayerId>, String> {
        let frame = self
            .shape_in_parent(id)
            .ok_or_else(|| "that is not a shape layer".to_string())?;
        if self.doc.layer(id).is_some_and(|l| l.locked) {
            return Err("the shape layer is locked".into());
        }
        let bb = sv::bounds(&frame).ok_or("the shape has no outline")?;
        let centre = ((bb.x0 + bb.x1) / 2.0, (bb.y0 + bb.y1) / 2.0);
        let kind = match params.mode {
            RepeatMode::Linear => sv::Repeat::Linear {
                count: params.count,
                dx: params.dx,
                dy: params.dy,
                angle: params.angle,
                scale: params.scale,
            },
            RepeatMode::Radial => sv::Repeat::Radial {
                count: params.count,
                centre: params
                    .centre
                    .unwrap_or((centre.0, centre.1 + (bb.x1 - bb.x0).max(bb.y1 - bb.y0))),
                sweep: params.sweep,
                turn: params.turn,
            },
            RepeatMode::Grid => sv::Repeat::Grid {
                cols: params.cols,
                rows: params.rows,
                dx: params.dx,
                dy: params.dy,
            },
            RepeatMode::AlongPath => {
                let pl = path_layer.ok_or("select a second shape to use as the path")?;
                if pl == id {
                    return Err("the path must be another shape".into());
                }
                self.shape_stack(&[id, pl])?;
                let pf = self
                    .shape_in_parent(pl)
                    .ok_or("the path could not be read")?;
                let length = |pts: &[P], closed: bool| -> f32 {
                    let n = pts.len();
                    (0..if closed { n } else { n.saturating_sub(1) })
                        .map(|i| {
                            let (p, q) = (pts[i], pts[(i + 1) % n]);
                            (q.0 - p.0).hypot(q.1 - p.1)
                        })
                        .sum()
                };
                let (closed, path) = sv::flatten(&pf)
                    .into_iter()
                    .max_by(|x, y| length(&x.1, x.0).total_cmp(&length(&y.1, y.0)))
                    .ok_or("the path has no outline")?;
                sv::Repeat::AlongPath {
                    count: params.count,
                    path,
                    closed,
                    follow: params.follow,
                    angle: params.angle,
                }
            }
        };
        let moves = sv::repeat_transforms(centre, &kind).map_err(|e| e.to_string())?;
        let pieces: Vec<(VectorData, usize)> = moves
            .into_iter()
            .map(|t| (frame.transformed(t), 0))
            .collect();
        self.replace_shapes("Repeat", &[id], pieces, Some("Repeat"), None)
    }

    /// Menu form of Blend: the two selected shapes.
    pub fn blend_selected(&mut self, steps: usize, points: usize) {
        let ids = self.selection();
        if let Err(e) = self.blend_shapes(&ids, steps, points) {
            self.message = Some(format!("Blend: {e}"));
        }
    }

    /// Menu form of Repeat: the active shape is repeated; with Along Path the other selected
    /// shape is the path.
    pub fn repeat_selected(&mut self, params: &RepeatParams) {
        let Some(id) = self.selected.filter(|&i| self.doc.vector(i).is_some()) else {
            self.message = Some("Repeat: select a shape first".into());
            return;
        };
        let path = self
            .selection()
            .into_iter()
            .find(|&i| i != id && self.doc.vector(i).is_some());
        if let Err(e) = self.repeat_shape(id, params, path) {
            self.message = Some(format!("Repeat: {e}"));
        }
    }

    pub fn open_blend_dialog(&mut self) {
        self.pathops2.dialog = Some(Dialog::blend());
    }

    pub fn open_repeat_dialog(&mut self, mode: RepeatMode) {
        self.pathops2.dialog = Some(Dialog::repeat(mode));
    }
}

// ----------------------------------------------------------------------------------- tools

/// Mouse handling of the Knife: drag a line across the shapes.
pub fn knife_input(response: &egui::Response, ui: &egui::Ui, app: &mut Ui, xf: Xf) {
    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        app.pathops2.knife = None;
    }
    let pos = ui.input(|i| i.pointer.interact_pos());
    if response.drag_started_by(egui::PointerButton::Primary)
        && let Some(p) = pos
    {
        let p = xf.to_doc(p);
        app.pathops2.knife = Some((p, p));
    }
    if let (Some((a, _)), true, Some(p)) = (
        app.pathops2.knife,
        response.dragged_by(egui::PointerButton::Primary),
        pos,
    ) {
        let mut b = xf.to_doc(p);
        if ui.input(|i| i.modifiers.shift) {
            // Snap the direction to 15 degree steps.
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            let len = dx.hypot(dy);
            let step = 15f32.to_radians();
            let ang = (dy.atan2(dx) / step).round() * step;
            b = (a.0 + len * ang.cos(), a.1 + len * ang.sin());
        }
        app.pathops2.knife = Some((a, b));
        ui.ctx().request_repaint();
    }
    if response.drag_stopped()
        && let Some((a, b)) = app.pathops2.knife.take()
    {
        let min = 3.0 / xf.zoom.max(1e-3);
        if (b.0 - a.0).hypot(b.1 - a.1) >= min {
            match app.knife_cut(a, b) {
                Ok(n) => app.message = Some(format!("Knife: cut {n} shape(s)")),
                Err(e) => app.message = Some(format!("Knife: {e}")),
            }
        }
    }
}

/// Mouse handling of the Scissors: hover shows where the cut would be, a click cuts.
pub fn scissors_input(response: &egui::Response, ui: &egui::Ui, app: &mut Ui, xf: Xf) {
    let pos = ui.input(|i| i.pointer.interact_pos());
    let tol = GRAB / xf.zoom.max(1e-3);
    let hit = match pos {
        Some(p) if response.hovered() => app.scissor_hit(xf.to_doc(p), tol, None),
        _ => None,
    };
    app.pathops2.scissors = hit.as_ref().map(|h| h.at);
    if response.clicked_by(egui::PointerButton::Primary) {
        match hit {
            Some(h) => {
                if let Err(e) = app.scissors_cut(&h) {
                    app.message = Some(format!("Scissors: {e}"));
                }
            }
            None => {
                app.message = Some("Scissors: click on the outline of a shape or path".into());
            }
        }
    }
}

/// The Knife line and the Scissors' cut point.
pub fn draw(painter: &egui::Painter, app: &Ui, xf: Xf) {
    let colour = Color32::from_rgb(0xE0, 0x4A, 0x4A);
    if app.tool == Tool::Knife
        && let Some((a, b)) = app.pathops2.knife
    {
        painter.line_segment(
            [xf.to_screen_pos(a), xf.to_screen_pos(b)],
            Stroke::new(1.5, colour),
        );
        painter.circle_filled(xf.to_screen_pos(a), 3.0, colour);
        painter.circle_filled(xf.to_screen_pos(b), 3.0, colour);
    }
    if app.tool == Tool::Scissors
        && let Some(at) = app.pathops2.scissors
    {
        let c = xf.to_screen_pos(at);
        painter.circle_stroke(c, 6.0, Stroke::new(2.0, colour));
        painter.circle_filled(c, 2.5, colour);
    }
}

/// The options bar of the two tools.
pub fn options(ui: &mut egui::Ui, app: &Ui) {
    if app.tool == Tool::Knife {
        crate::menus::tool_hint(
            ui,
            "Drag a line across shapes to cut them (Shift keeps 15 degree steps). Cuts the \
             selected shapes, or every shape under the line when none is selected",
        );
    } else {
        crate::menus::tool_hint(
            ui,
            "Click on the outline of a shape to split the path at that point",
        );
    }
}

// ---------------------------------------------------------------------------------- dialog

fn num(ui: &mut egui::Ui, label: &str, v: &mut f32, range: std::ops::RangeInclusive<f32>) {
    ui.horizontal(|ui| {
        ui.label(label);
        ui.add_field(egui::DragValue::new(v).range(range))
            .named(label);
    });
}

fn count(ui: &mut egui::Ui, label: &str, v: &mut usize, range: std::ops::RangeInclusive<usize>) {
    ui.horizontal(|ui| {
        ui.label(label);
        ui.add_field(egui::DragValue::new(v).range(range))
            .named(label);
    });
}

/// The Blend / Repeat window (called every frame).
pub fn window(ctx: &egui::Context, app: &mut Ui) {
    let Some(mut d) = app.pathops2.dialog.clone() else {
        return;
    };
    let title = match &d.repeat {
        None => "Blend".to_string(),
        Some(r) => format!("Repeat: {}", r.mode.label()),
    };
    let mut open = true;
    let mut run = false;
    let mut cancel = false;
    let footer = |ui: &mut egui::Ui, label: &str, run: &mut bool, cancel: &mut bool| {
        crate::dialogshell::footer(
            ui,
            |_| {},
            |ui| {
                *run = ui.add(crate::dialogshell::primary_button(label)).clicked();
                *cancel = ui
                    .add(crate::dialogshell::secondary_button("Cancel"))
                    .clicked();
            },
        );
    };
    crate::dialogshell::window(ctx, &title, "pathops2_window")
        .resizable(false)
        .show(ctx, |ui| {
            if crate::dialogshell::title_row(ui, &title, None, true) {
                open = false;
            }
            match &mut d.repeat {
                None => {
                    ui.weak("Select two shapes: the lower one is the start, the upper one the end");
                    count(ui, "Steps", &mut d.steps, 1..=sv::MAX_BLEND_STEPS);
                    count(ui, "Points", &mut d.points, 8..=400);
                    ui.weak("Points: used when the two outlines have different numbers of nodes");
                    footer(ui, "Blend", &mut run, &mut cancel);
                }
                Some(r) => {
                    match r.mode {
                        RepeatMode::Linear => {
                            count(ui, "Copies", &mut r.count, 2..=sv::MAX_REPEAT_COPIES);
                            num(ui, "Step X", &mut r.dx, -100_000.0..=100_000.0);
                            num(ui, "Step Y", &mut r.dy, -100_000.0..=100_000.0);
                            num(ui, "Turn each", &mut r.angle, -360.0..=360.0);
                            num(ui, "Size factor", &mut r.scale, 0.01..=100.0);
                        }
                        RepeatMode::Radial => {
                            count(ui, "Copies", &mut r.count, 2..=sv::MAX_REPEAT_COPIES);
                            num(ui, "Sweep", &mut r.sweep, -360.0..=360.0);
                            let mut own = r.centre.is_some();
                            ui.checkbox(&mut own, "Set the centre")
                                .named("Set the centre");
                            if own {
                                let mut c = r.centre.unwrap_or((0.0, 0.0));
                                num(ui, "Centre X", &mut c.0, -100_000.0..=100_000.0);
                                num(ui, "Centre Y", &mut c.1, -100_000.0..=100_000.0);
                                r.centre = Some(c);
                            } else {
                                r.centre = None;
                                ui.weak("The centre is one shape-size below the shape");
                            }
                            ui.checkbox(&mut r.turn, "Turn the copies")
                                .named("Turn the copies");
                        }
                        RepeatMode::Grid => {
                            count(ui, "Columns", &mut r.cols, 1..=sv::MAX_REPEAT_COPIES);
                            count(ui, "Rows", &mut r.rows, 1..=sv::MAX_REPEAT_COPIES);
                            num(ui, "Spacing X", &mut r.dx, -100_000.0..=100_000.0);
                            num(ui, "Spacing Y", &mut r.dy, -100_000.0..=100_000.0);
                        }
                        RepeatMode::AlongPath => {
                            ui.weak(
                                "Select the shape to repeat (active) and a second shape to use as \
                             the path",
                            );
                            count(ui, "Copies", &mut r.count, 2..=sv::MAX_REPEAT_COPIES);
                            num(ui, "Extra turn", &mut r.angle, -360.0..=360.0);
                            ui.checkbox(&mut r.follow, "Follow the path")
                                .named("Follow the path");
                        }
                    }
                    footer(ui, "Repeat", &mut run, &mut cancel);
                }
            }
        });
    if run {
        match &d.repeat {
            None => app.blend_selected(d.steps, d.points),
            Some(r) => app.repeat_selected(r),
        }
        app.pathops2.dialog = None;
    } else if cancel || !open {
        app.pathops2.dialog = None;
    } else {
        app.pathops2.dialog = Some(d);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_core::vector::Paint;

    fn add(ui: &mut Ui, path: nvp_core::SubPath, colour: [u8; 4]) -> LayerId {
        let mut data = ui.vector_style.shape(vec![path]);
        data.fill = Some(Paint::Solid(colour));
        ui.add_shape_data("Shape", data);
        ui.selected.expect("selected")
    }

    fn doc_ui() -> Ui {
        Ui::new()
    }

    #[test]
    fn the_knife_cuts_the_selected_shapes_into_separate_layers_in_one_undo_step() {
        let mut ui = doc_ui();
        let a = add(
            &mut ui,
            sv::rectangle(100.0, 100.0, 200.0, 160.0),
            [255, 0, 0, 255],
        );
        let before = ui.doc.walk().len();
        let steps = ui.history.len();
        let n = ui.knife_cut((150.0, 50.0), (150.0, 250.0)).expect("cut");
        assert_eq!(n, 1);
        assert_eq!(ui.doc.walk().len(), before + 1);
        assert!(ui.doc.vector(a).is_none(), "the original is replaced");
        assert_eq!(ui.history.len(), steps + 1);
        ui.undo();
        assert_eq!(ui.doc.walk().len(), before);
        assert!(ui.doc.vector(a).is_some());
    }

    #[test]
    fn the_knife_without_a_selection_cuts_every_shape_under_the_line_and_skips_locked_ones() {
        let mut ui = doc_ui();
        let a = add(
            &mut ui,
            sv::rectangle(100.0, 100.0, 200.0, 160.0),
            [255, 0, 0, 255],
        );
        let b = add(
            &mut ui,
            sv::rectangle(120.0, 120.0, 220.0, 180.0),
            [0, 0, 255, 255],
        );
        let c = add(
            &mut ui,
            sv::rectangle(130.0, 130.0, 230.0, 190.0),
            [0, 255, 0, 255],
        );
        ui.doc.layer_mut(c).expect("layer").locked = true;
        ui.select_layers(&[], false);
        ui.selected = None;
        let steps = ui.history.len();
        let n = ui.knife_cut((160.0, 0.0), (160.0, 300.0)).expect("cut");
        assert_eq!(n, 2);
        assert_eq!(ui.history.len(), steps + 1, "one undo step for both");
        assert!(ui.doc.vector(a).is_none() && ui.doc.vector(b).is_none());
        assert!(ui.doc.vector(c).is_some(), "locked shape untouched");
        assert!(ui.knife_cut((500.0, 0.0), (500.0, 300.0)).is_err());
    }

    #[test]
    fn the_scissors_open_a_closed_shape_and_split_an_open_one_into_layers() {
        let mut ui = doc_ui();
        let r = add(
            &mut ui,
            sv::rectangle(100.0, 100.0, 200.0, 160.0),
            [255, 0, 0, 255],
        );
        let hit = ui.scissor_hit((150.5, 100.0), 4.0, None).expect("hit");
        assert_eq!(hit.layer, r);
        assert!((hit.at.0 - 150.5).abs() < 0.6 && (hit.at.1 - 100.0).abs() < 0.6);
        let made = ui.scissors_cut(&hit).expect("cut");
        assert_eq!(made.len(), 1);
        assert!(!ui.doc.vector(made[0]).expect("shape").paths[0].closed);
        let line = nvp_core::SubPath {
            nodes: vec![
                nvp_core::Node::corner(300.0, 300.0),
                nvp_core::Node::corner(400.0, 300.0),
            ],
            closed: false,
        };
        let l = add(&mut ui, line, [0, 0, 0, 255]);
        let hit = ui.scissor_hit((350.0, 301.0), 4.0, Some(l)).expect("hit");
        let made = ui.scissors_cut(&hit).expect("cut");
        assert_eq!(made.len(), 2);
        assert!(ui.scissor_hit((600.0, 600.0), 4.0, None).is_none());
    }

    #[test]
    fn blend_makes_a_group_of_the_ends_and_the_steps_in_one_undo_step() {
        let mut ui = doc_ui();
        let a = add(
            &mut ui,
            sv::rectangle(50.0, 50.0, 100.0, 100.0),
            [255, 0, 0, 255],
        );
        let b = add(
            &mut ui,
            sv::ellipse(300.0, 80.0, 30.0, 30.0),
            [0, 0, 255, 255],
        );
        let steps = ui.history.len();
        let ids = ui.blend_shapes(&[a, b], 4, 64).expect("blend");
        assert_eq!(ids.len(), 6, "2 ends + 4 steps");
        let group = ui.doc.layer(ids[0]).and_then(|l| l.parent).expect("group");
        assert!(
            ids.iter()
                .all(|i| ui.doc.layer(*i).and_then(|l| l.parent) == Some(group))
        );
        assert_eq!(ui.history.len(), steps + 1);
        ui.undo();
        assert!(ui.doc.vector(a).is_some() && ui.doc.vector(b).is_some());
        assert!(ui.blend_shapes(&[a], 3, 64).is_err());
    }

    #[test]
    fn repeat_makes_copies_as_a_group_in_every_mode() {
        let mut ui = doc_ui();
        let s = add(
            &mut ui,
            sv::rectangle(50.0, 50.0, 80.0, 80.0),
            [255, 0, 0, 255],
        );
        let params = |mode| RepeatParams {
            mode,
            ..RepeatParams::default()
        };
        let made = ui
            .repeat_shape(s, &params(RepeatMode::Linear), None)
            .expect("linear");
        assert_eq!(made.len(), 5);
        let group = ui.doc.layer(made[0]).and_then(|l| l.parent).expect("group");
        assert!(ui.doc.layer(group).is_some_and(|g| g.children.len() == 5));
        let s = made[0];
        let made = ui
            .repeat_shape(s, &params(RepeatMode::Radial), None)
            .expect("radial");
        assert_eq!(made.len(), 5);
        let s = made[0];
        let made = ui
            .repeat_shape(s, &params(RepeatMode::Grid), None)
            .expect("grid");
        assert_eq!(made.len(), 9);
        let s = made[0];
        let path = add(
            &mut ui,
            sv::ellipse(300.0, 300.0, 80.0, 80.0),
            [0, 0, 0, 255],
        );
        assert!(
            ui.repeat_shape(s, &params(RepeatMode::AlongPath), None)
                .is_err()
        );
        // The path must share the parent: s is in a group now, the path is not.
        assert!(
            ui.repeat_shape(s, &params(RepeatMode::AlongPath), Some(path))
                .is_err()
        );
        let t = add(
            &mut ui,
            sv::rectangle(10.0, 10.0, 30.0, 30.0),
            [0, 255, 0, 255],
        );
        let made = ui
            .repeat_shape(t, &params(RepeatMode::AlongPath), Some(path))
            .expect("along");
        assert_eq!(made.len(), 5);
        assert!(ui.doc.vector(path).is_some(), "the path stays");
    }
}
