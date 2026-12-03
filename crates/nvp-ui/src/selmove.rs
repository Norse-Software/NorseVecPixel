//! Moving and transforming the selection OUTLINE (never the pixels): dragging inside a
//! selection with a selection tool, arrow-key nudging, and Edit > Transform Selection
//! (scale, rotate, move, numeric entry; Enter applies, Esc cancels).
//!
//! The logic is in plain `Ui` methods (`move_selection`, `begin_selection_transform`,
//! `transform_selection_to`, ...) so menus, keys and the agent API share it. The pointer code
//! only edits a small draft (`SelMove` / `SelXf`); the mask itself changes once, on release or
//! Apply, as one `SetSelection` undo step. The preview is the old outline moved geometrically.

use crate::theme::FieldExt as _;
use egui::{Color32, Key, Modifiers, PointerButton, Response};
use nvp_core::{Rect, SelectOp, SetSelection, TiledMask, Transform};

use crate::app::Ui;
use crate::canvas::Xf;
use crate::persona::Tool;
use crate::theme::Named;

/// A selection being dragged by the pointer.
pub struct SelMove {
    orig: TiledMask,
    segs: Vec<[f32; 4]>,
    bounds: (u32, u32, u32, u32),
    start: (f32, f32),
    pub dx: i32,
    pub dy: i32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum XfDrag {
    /// Moving the box: the pointer and box position at the start.
    Move { start: (f32, f32), x: f32, y: f32 },
    /// A handle: (-1|0|1, -1|0|1) says which edges move.
    Scale { handle: (i8, i8), start: Params },
    /// Turning about the middle: the pointer's angle at the start.
    Rotate { angle: f32, rot: f32 },
}

pub use crate::xfbox::Params;
use crate::xfbox::{HANDLES, scale_by_handle};

/// Transform Selection mode.
pub struct SelXf {
    orig: TiledMask,
    segs: Vec<[f32; 4]>,
    /// The old selection's pixel box: x, y, width, height.
    bounds: (f32, f32, f32, f32),
    pub p: Params,
    drag: Option<XfDrag>,
}

impl SelXf {
    fn matrix(&self) -> Option<Transform> {
        nvp_raster::selection_matrix(
            self.bounds,
            self.p.x,
            self.p.y,
            self.p.w,
            self.p.h,
            self.p.rot,
        )
    }
}

const GRAB_PX: f32 = 9.0;

// ------------------------------------------------------------------------------ Ui methods

impl Ui {
    /// Moves the selection outline by whole pixels (what leaves the canvas is cut off). One
    /// undo step. Errors when there is no selection or nothing would be left.
    pub fn move_selection(&mut self, dx: i32, dy: i32) -> Result<(), String> {
        self.end_quick_mask();
        let Some(sel) = self.doc.selection() else {
            return Err("There is no selection to move".into());
        };
        let (w, h) = self.doc.canvas_size();
        let moved = sel.shifted(-dx, -dy, w, h);
        if moved.is_empty() {
            return Err("That would move the whole selection off the canvas".into());
        }
        self.exec(SetSelection::new("Move selection", Some(moved)));
        Ok(())
    }

    /// Starts Transform Selection: the box of the present selection with handles.
    pub fn begin_selection_transform(&mut self) -> Result<(), String> {
        self.settle();
        let Some(sel) = self.doc.selection() else {
            return Err("There is no selection to transform".into());
        };
        let Some((x0, y0, x1, y1)) = sel.bounds() else {
            return Err("There is no selection to transform".into());
        };
        let (bx, by, bw, bh) = (x0 as f32, y0 as f32, (x1 - x0) as f32, (y1 - y0) as f32);
        self.sel_move = None;
        self.sel_xf = Some(SelXf {
            orig: sel.clone(),
            segs: nvp_raster::outline(sel),
            bounds: (bx, by, bw, bh),
            p: Params {
                x: bx,
                y: by,
                w: bw,
                h: bh,
                rot: 0.0,
            },
            drag: None,
        });
        Ok(())
    }

    /// Leaves Transform Selection without changing anything.
    pub fn cancel_selection_transform(&mut self) {
        self.sel_xf = None;
    }

    /// Carries out the Transform Selection in progress as one undo step.
    pub fn apply_selection_transform(&mut self) -> Result<(), String> {
        let Some(x) = self.sel_xf.take() else {
            return Err("Transform Selection is not active".into());
        };
        let t = x.matrix().ok_or("That transform is not usable")?;
        self.transform_selection_with(t, &x.orig)
    }

    pub(crate) fn transform_selection_with(
        &mut self,
        t: Transform,
        from: &TiledMask,
    ) -> Result<(), String> {
        let moved = nvp_raster::transform_mask(from, t).ok_or("That transform is not usable")?;
        if moved.is_empty() {
            return Err("That would leave nothing selected".into());
        }
        self.exec(SetSelection::new("Transform selection", Some(moved)));
        Ok(())
    }

    /// Transforms the selection in one go (no handles): the selection's box is scaled to
    /// `w` x `h`, put at (`x`, `y`) and turned by `rot` degrees about its middle.
    pub fn transform_selection_to(&mut self, p: Params) -> Result<(), String> {
        self.end_quick_mask();
        self.sel_xf = None;
        let sel = self
            .doc
            .selection()
            .cloned()
            .ok_or("There is no selection to transform")?;
        let (x0, y0, x1, y1) = sel.bounds().ok_or("There is no selection to transform")?;
        let b = (x0 as f32, y0 as f32, (x1 - x0) as f32, (y1 - y0) as f32);
        let t = nvp_raster::selection_matrix(b, p.x, p.y, p.w, p.h, p.rot)
            .ok_or("Those numbers are not usable")?;
        self.transform_selection_with(t, &sel)
    }

    /// The same, from an affine matrix `[a, b, c, d, tx, ty]` (source pixel -> new pixel).
    pub fn transform_selection_matrix(&mut self, m: &[f32]) -> Result<(), String> {
        self.end_quick_mask();
        self.sel_xf = None;
        let t = Transform::from_params(m).ok_or("The matrix needs six finite numbers")?;
        let sel = self
            .doc
            .selection()
            .cloned()
            .ok_or("There is no selection to transform")?;
        self.transform_selection_with(t, &sel)
    }

    /// The box of the selection: x, y, width, height.
    pub fn selection_box(&self) -> Option<Params> {
        let (x0, y0, x1, y1) = self.doc.selection()?.bounds()?;
        Some(Params {
            x: x0 as f32,
            y: y0 as f32,
            w: (x1 - x0) as f32,
            h: (y1 - y0) as f32,
            rot: 0.0,
        })
    }
}

// ------------------------------------------------------------------------- pointer input

fn selection_tool(tool: Tool) -> bool {
    matches!(tool, Tool::Marquee | Tool::Lasso | Tool::MagicWand)
}

/// Dragging inside the selection with a selection tool moves it. Returns true while a move is
/// going on, so the tool's own drag handling must be skipped.
pub fn move_input(response: &Response, ui: &egui::Ui, app: &mut Ui, xf: Xf) -> bool {
    if !selection_tool(app.tool) || app.sel_xf.is_some() || app.quick_mask.is_some() {
        app.sel_move = None;
        return false;
    }
    let modifiers = ui.input(|i| i.modifiers);
    if app.sel_move.is_none()
        && response.drag_started_by(PointerButton::Primary)
        && !modifiers.shift
        && !modifiers.alt
        && let Some(origin) = ui.input(|i| i.pointer.press_origin())
        && let Some(sel) = app.doc.selection()
    {
        let d = xf.to_doc(origin);
        let inside = d.0 >= 0.0 && d.1 >= 0.0 && sel.get(d.0 as u32, d.1 as u32) > 0;
        if inside && let Some(bounds) = sel.bounds() {
            app.sel_move = Some(SelMove {
                orig: sel.clone(),
                segs: nvp_raster::outline(sel),
                bounds,
                start: d,
                dx: 0,
                dy: 0,
            });
        }
    }
    let Some(m) = app.sel_move.as_mut() else {
        return false;
    };
    let (w, h) = app.doc.canvas_size();
    if let Some(p) = ui.input(|i| i.pointer.interact_pos()) {
        let d = xf.to_doc(p);
        let mut dx = (d.0 - m.start.0).round();
        let mut dy = (d.1 - m.start.1).round();
        if !modifiers.alt && app.settings.aids.snap.on {
            let (x0, y0, x1, y1) = m.bounds;
            let b = Rect {
                x0: x0 as f32 + dx,
                y0: y0 as f32 + dy,
                x1: x1 as f32 + dx,
                y1: y1 as f32 + dy,
            };
            let targets = app.snap_targets(&[]);
            let ((ox, oy), hits) =
                targets.snap_box(b, crate::snap::TOLERANCE_PX / xf.zoom.max(1e-3));
            dx += ox.round();
            dy += oy.round();
            app.snap_hits.xs.extend(hits.xs);
            app.snap_hits.ys.extend(hits.ys);
        }
        let lim = w.max(h) as f32;
        if let Some(m) = app.sel_move.as_mut() {
            m.dx = dx.clamp(-lim, lim) as i32;
            m.dy = dy.clamp(-lim, lim) as i32;
        }
    }
    if response.drag_stopped()
        && let Some(m) = app.sel_move.take()
    {
        if m.dx != 0 || m.dy != 0 {
            let moved = m.orig.shifted(-m.dx, -m.dy, w, h);
            if moved.is_empty() {
                app.message = Some("That would move the whole selection off the canvas".into());
            } else {
                app.exec(SetSelection::new("Move selection", Some(moved)));
            }
        }
        return true;
    }
    true
}

/// Pointer input of Transform Selection mode. Returns true while the mode is active (the
/// tools get no pointer input then).
pub fn transform_input(response: &Response, ui: &egui::Ui, app: &mut Ui, xf: Xf) -> bool {
    let Some(sx) = app.sel_xf.as_mut() else {
        return false;
    };
    let modifiers = ui.input(|i| i.modifiers);
    let pointer = ui.input(|i| i.pointer.interact_pos());
    let local = |p: Params, d: (f32, f32)| -> (f32, f32) {
        // Doc point -> the unrotated frame of the box with parameters `p` (about its middle).
        let c = (p.x + p.w / 2.0, p.y + p.h / 2.0);
        Transform::rotate_about(-p.rot, c).apply(d)
    };
    if response.drag_started_by(PointerButton::Primary)
        && let Some(origin) = ui.input(|i| i.pointer.press_origin())
    {
        let p = sx.p;
        let d = xf.to_doc(origin);
        let tol = GRAB_PX / xf.zoom.max(1e-3);
        let l = local(p, d);
        let handle = HANDLES.iter().copied().find(|&(hx, hy)| {
            let hp = (
                p.x + p.w / 2.0 + f32::from(hx) * p.w / 2.0,
                p.y + p.h / 2.0 + f32::from(hy) * p.h / 2.0,
            );
            (l.0 - hp.0).abs() <= tol && (l.1 - hp.1).abs() <= tol
        });
        let inside = l.0 >= p.x && l.0 <= p.x + p.w && l.1 >= p.y && l.1 <= p.y + p.h;
        sx.drag = if let Some(handle) = handle {
            Some(XfDrag::Scale { handle, start: p })
        } else if inside {
            Some(XfDrag::Move {
                start: d,
                x: p.x,
                y: p.y,
            })
        } else {
            let c = (p.x + p.w / 2.0, p.y + p.h / 2.0);
            Some(XfDrag::Rotate {
                angle: (d.1 - c.1).atan2(d.0 - c.0),
                rot: p.rot,
            })
        };
    }
    if response.dragged_by(PointerButton::Primary)
        && let (Some(drag), Some(pt)) = (sx.drag, pointer)
    {
        let d = xf.to_doc(pt);
        match drag {
            XfDrag::Move { start, x, y } => {
                sx.p.x = x + d.0 - start.0;
                sx.p.y = y + d.1 - start.1;
                if !modifiers.alt && app.settings.aids.snap.on {
                    let p = sx.p;
                    let b = Rect {
                        x0: p.x,
                        y0: p.y,
                        x1: p.x + p.w,
                        y1: p.y + p.h,
                    };
                    let targets = app.snap_targets(&[]);
                    let ((ox, oy), hits) =
                        targets.snap_box(b, crate::snap::TOLERANCE_PX / xf.zoom.max(1e-3));
                    app.snap_hits.xs.extend(hits.xs);
                    app.snap_hits.ys.extend(hits.ys);
                    if let Some(sx) = app.sel_xf.as_mut() {
                        sx.p.x += ox;
                        sx.p.y += oy;
                    }
                }
            }
            XfDrag::Scale { handle, start } => {
                sx.p = scale_by_handle(start, handle, local(start, d), modifiers.shift);
            }
            XfDrag::Rotate { angle, rot } => {
                let p = sx.p;
                let c = (p.x + p.w / 2.0, p.y + p.h / 2.0);
                let a = (d.1 - c.1).atan2(d.0 - c.0);
                let mut r = rot + (a - angle).to_degrees();
                if modifiers.shift {
                    r = (r / 15.0).round() * 15.0;
                }
                sx.p.rot = r.rem_euclid(360.0);
            }
        }
    }
    if response.drag_stopped()
        && let Some(sx) = app.sel_xf.as_mut()
    {
        sx.drag = None;
    }
    true
}

// --------------------------------------------------------------------------------- keys

/// Arrow keys nudge the selection (Shift = 10 px) while a selection tool is active; Enter and
/// Esc finish or cancel Transform Selection. Call only when no text field has the keyboard.
pub fn keys(ctx: &egui::Context, app: &mut Ui) {
    if app.sel_xf.is_some() {
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter)) {
            if let Err(e) = app.apply_selection_transform() {
                app.message = Some(e);
            }
        } else if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            app.cancel_selection_transform();
        }
        return;
    }
    if !selection_tool(app.tool)
        || !app.has_document
        || app.doc.selection().is_none()
        || app.sel_move.is_some()
        || app.quick_mask.is_some()
    {
        return;
    }
    let step = |key: Key| -> i32 {
        if ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, key)) {
            10
        } else if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, key)) {
            1
        } else {
            0
        }
    };
    let dx = step(Key::ArrowRight) - step(Key::ArrowLeft);
    let dy = step(Key::ArrowDown) - step(Key::ArrowUp);
    if (dx != 0 || dy != 0)
        && let Err(e) = app.move_selection(dx, dy)
    {
        app.message = Some(e);
    }
}

// -------------------------------------------------------------------------------- drawing

/// Draws the preview of a selection move or transform instead of the normal outline.
/// Returns true when it did.
pub fn draw(painter: &egui::Painter, app: &Ui, xf: Xf) -> bool {
    let white = egui::Stroke::new(1.0, Color32::WHITE);
    let dark = egui::Stroke::new(1.0, Color32::BLACK);
    let many = |n: usize| n > 20_000;
    let line = |a: egui::Pos2, b: egui::Pos2, dashed: bool| {
        painter.line_segment([a, b], white);
        if dashed {
            painter.extend(egui::Shape::dashed_line(&[a, b], dark, 4.0, 4.0));
        }
    };
    if let Some(m) = &app.sel_move {
        let (dx, dy) = (m.dx as f32, m.dy as f32);
        let dashed = !many(m.segs.len());
        for s in &m.segs {
            line(
                xf.to_screen(s[0] + dx, s[1] + dy),
                xf.to_screen(s[2] + dx, s[3] + dy),
                dashed,
            );
        }
        return true;
    }
    if let Some(sx) = &app.sel_xf {
        let t = sx.matrix().unwrap_or(Transform::IDENTITY);
        let dashed = !many(sx.segs.len());
        for s in &sx.segs {
            let (a, b) = (t.apply((s[0], s[1])), t.apply((s[2], s[3])));
            line(xf.to_screen(a.0, a.1), xf.to_screen(b.0, b.1), dashed);
        }
        // The box and its handles.
        let p = sx.p;
        let c = (p.x + p.w / 2.0, p.y + p.h / 2.0);
        let r = Transform::rotate_about(p.rot, c);
        let pt = |fx: f32, fy: f32| {
            let q = r.apply((c.0 + fx * p.w / 2.0, c.1 + fy * p.h / 2.0));
            xf.to_screen(q.0, q.1)
        };
        let corners = [pt(-1.0, -1.0), pt(1.0, -1.0), pt(1.0, 1.0), pt(-1.0, 1.0)];
        painter.add(egui::Shape::closed_line(
            corners.to_vec(),
            egui::Stroke::new(1.0, Color32::from_rgb(0x40, 0xA0, 0xFF)),
        ));
        for (hx, hy) in HANDLES {
            let at = pt(f32::from(hx), f32::from(hy));
            let rect = egui::Rect::from_center_size(at, egui::vec2(8.0, 8.0));
            painter.rect_filled(rect, 0.0, Color32::WHITE);
            painter.rect_stroke(
                rect,
                0.0,
                egui::Stroke::new(1.0, Color32::BLACK),
                egui::StrokeKind::Middle,
            );
        }
        return true;
    }
    false
}

// ----------------------------------------------------------------------------- options bar

/// The options bar of Transform Selection mode.
pub fn options(ui: &mut egui::Ui, app: &mut Ui) {
    ui.label("Transform Selection");
    ui.separator();
    let Some(sx) = app.sel_xf.as_mut() else {
        return;
    };
    let mut p = sx.p;
    let (cw, ch) = app.doc.canvas_size();
    let lim = cw.max(ch) as f32 * 4.0;
    for (label, value, range, suffix) in [
        ("X", &mut p.x, -lim..=lim, " px"),
        ("Y", &mut p.y, -lim..=lim, " px"),
        ("Width", &mut p.w, 1.0..=lim, " px"),
        ("Height", &mut p.h, 1.0..=lim, " px"),
        ("Rotation", &mut p.rot, 0.0..=360.0, " deg"),
    ] {
        ui.label(label);
        ui.add_field(
            egui::DragValue::new(value)
                .range(range)
                .speed(0.5)
                .max_decimals(2)
                .suffix(suffix),
        )
        .named(label);
    }
    if p != sx.p {
        sx.p = p;
    }
    if ui.button("Reset").clicked() {
        sx.p = Params {
            x: sx.bounds.0,
            y: sx.bounds.1,
            w: sx.bounds.2,
            h: sx.bounds.3,
            rot: 0.0,
        };
    }
    if ui.button("Apply").clicked()
        && let Err(e) = app.apply_selection_transform()
    {
        app.message = Some(e);
    }
    if ui.button("Cancel").clicked() {
        app.cancel_selection_transform();
    }
    ui.weak("Drag handles to scale (Shift keeps proportions) · drag outside to rotate · Enter applies · Esc cancels");
}

// --------------------------------------------------------------------------------- loading

impl Ui {
    /// Adds a saved selection channel back, by menu: replaces the selection.
    pub fn load_selection_channel(&mut self, id: u32) {
        self.channel_to_selection(id, SelectOp::Replace);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ui_with_square() -> Ui {
        let mut ui = Ui::demo();
        let (w, h) = ui.doc.canvas_size();
        ui.exec(SetSelection::new(
            "test",
            Some(TiledMask::rect(w, h, 40, 40, 100, 100)),
        ));
        ui
    }

    /// True when `got` differs from `want` by at most one pixel per side (soft edges).
    fn near(got: Option<(u32, u32, u32, u32)>, want: (u32, u32, u32, u32)) -> bool {
        got.is_some_and(|g| {
            g.0.abs_diff(want.0) <= 1
                && g.1.abs_diff(want.1) <= 1
                && g.2.abs_diff(want.2) <= 1
                && g.3.abs_diff(want.3) <= 1
        })
    }

    fn bounds(ui: &Ui) -> Option<(u32, u32, u32, u32)> {
        ui.doc.selection().and_then(|s| s.bounds())
    }

    #[test]
    fn moving_the_selection_is_one_undo_step_and_leaves_pixels_alone() {
        let mut ui = ui_with_square();
        let before = ui.doc.revision();
        let steps = ui.history.len();
        let pixel = ui.doc.canvas_size();
        ui.move_selection(30, -10).unwrap();
        assert_eq!(bounds(&ui), Some((70, 30, 130, 90)));
        assert_eq!(ui.history.len(), steps + 1);
        assert!(ui.doc.revision() > before);
        ui.history.undo(&mut ui.doc).unwrap();
        assert_eq!(bounds(&ui), Some((40, 40, 100, 100)));
        ui.history.redo(&mut ui.doc).unwrap();
        assert_eq!(bounds(&ui), Some((70, 30, 130, 90)));
        assert_eq!(ui.doc.canvas_size(), pixel);
        ui.deselect();
        assert!(ui.move_selection(1, 1).is_err());
        let mut ui = ui_with_square();
        assert!(ui.move_selection(100_000, 0).is_err(), "all off the canvas");
        assert_eq!(bounds(&ui), Some((40, 40, 100, 100)));
    }

    #[test]
    fn dragging_a_draft_commits_on_release_only() {
        // The pointer code keeps a draft; the document changes once when it is committed.
        let mut ui = ui_with_square();
        let steps = ui.history.len();
        let sel = ui.doc.selection().unwrap();
        ui.sel_move = Some(SelMove {
            orig: sel.clone(),
            segs: nvp_raster::outline(sel),
            bounds: (40, 40, 100, 100),
            start: (50.0, 50.0),
            dx: 12,
            dy: 5,
        });
        assert_eq!(
            bounds(&ui),
            Some((40, 40, 100, 100)),
            "live: not yet changed"
        );
        assert_eq!(ui.history.len(), steps);
        let m = ui.sel_move.take().unwrap();
        let (w, h) = ui.doc.canvas_size();
        ui.exec(SetSelection::new(
            "Move selection",
            Some(m.orig.shifted(-m.dx, -m.dy, w, h)),
        ));
        assert_eq!(bounds(&ui), Some((52, 45, 112, 105)));
        assert_eq!(ui.history.len(), steps + 1);
    }

    #[test]
    fn the_drawing_preview_uses_the_draft() {
        let mut ui = ui_with_square();
        let ctx = egui::Context::default();
        let xf = Xf {
            center: egui::pos2(100.0, 100.0),
            zoom: 1.0,
            rotation: 0.0,
            doc_size: (200.0, 200.0),
        };
        let painter = ctx.layer_painter(egui::LayerId::background());
        assert!(!draw(&painter, &ui, xf));
        ui.begin_selection_transform().unwrap();
        assert!(draw(&painter, &ui, xf));
    }

    #[test]
    fn transform_mode_applies_cancels_and_undoes() {
        let mut ui = ui_with_square();
        let steps = ui.history.len();
        ui.begin_selection_transform().unwrap();
        ui.sel_xf.as_mut().unwrap().p = Params {
            x: 10.0,
            y: 20.0,
            w: 120.0,
            h: 30.0,
            rot: 0.0,
        };
        assert_eq!(bounds(&ui), Some((40, 40, 100, 100)), "live: nothing yet");
        ui.apply_selection_transform().unwrap();
        assert!(near(bounds(&ui), (10, 20, 130, 50)), "{:?}", bounds(&ui));
        assert_eq!(ui.history.len(), steps + 1);
        ui.history.undo(&mut ui.doc).unwrap();
        assert_eq!(bounds(&ui), Some((40, 40, 100, 100)));
        // Cancel changes nothing.
        ui.begin_selection_transform().unwrap();
        ui.sel_xf.as_mut().unwrap().p.w = 5.0;
        ui.cancel_selection_transform();
        assert_eq!(ui.history.len(), steps);
        assert!(ui.sel_xf.is_none());
        assert!(ui.apply_selection_transform().is_err());
        ui.deselect();
        assert!(ui.begin_selection_transform().is_err());
    }

    #[test]
    fn a_turn_by_ninety_swaps_width_and_height() {
        let mut ui = ui_with_square(); // 60 x 60: use a non-square box
        let (w, h) = ui.doc.canvas_size();
        ui.exec(SetSelection::new(
            "t",
            Some(TiledMask::rect(w, h, 40, 40, 100, 60)),
        ));
        ui.transform_selection_to(Params {
            x: 40.0,
            y: 40.0,
            w: 60.0,
            h: 20.0,
            rot: 90.0,
        })
        .unwrap();
        // Middle (70, 50) stays; the box is now 20 wide and 60 tall.
        assert!(near(bounds(&ui), (60, 20, 80, 80)), "{:?}", bounds(&ui));
    }

    #[test]
    fn handles_scale_about_the_opposite_edge_even_when_turned() {
        let start = Params {
            x: 100.0,
            y: 100.0,
            w: 40.0,
            h: 20.0,
            rot: 0.0,
        };
        // Right edge dragged 10 px out: the left edge stays at 100.
        let p = scale_by_handle(start, (1, 0), (150.0, 110.0), false);
        assert_eq!((p.x, p.w, p.h), (100.0, 50.0, 20.0));
        // Left edge dragged past the right edge is clamped to one pixel.
        let p = scale_by_handle(start, (-1, 0), (500.0, 110.0), false);
        assert_eq!(p.w, 1.0);
        // Corner with Shift keeps the ratio.
        let p = scale_by_handle(start, (1, 1), (180.0, 130.0), true);
        assert!((p.w / p.h - 2.0).abs() < 1e-4);
        // Turned by 90 degrees the anchor corner stays in place in the picture.
        let turned = Params { rot: 90.0, ..start };
        let c0 = (120.0, 110.0);
        let r = Transform::rotate_about(90.0, c0);
        let anchor = r.apply((100.0, 100.0)); // top-left corner
        let drag_to = r.apply((150.0, 120.0)); // bottom-right moved to (150, 120)
        let local = Transform::rotate_about(-90.0, c0).apply(drag_to);
        let p = scale_by_handle(turned, (1, 1), local, false);
        let c = (p.x + p.w / 2.0, p.y + p.h / 2.0);
        let top_left = Transform::rotate_about(90.0, c).apply((p.x, p.y));
        assert!((top_left.0 - anchor.0).abs() < 1e-3 && (top_left.1 - anchor.1).abs() < 1e-3);
        assert_eq!((p.w, p.h), (50.0, 20.0));
    }

    #[test]
    fn nudge_keys_move_by_one_and_ten_only_with_a_selection_tool() {
        let mut ui = ui_with_square();
        let ctx = egui::Context::default();
        let press = |ctx: &egui::Context, ui: &mut Ui, key: Key, shift: bool| {
            let mut input = egui::RawInput::default();
            let modifiers = if shift {
                Modifiers::SHIFT
            } else {
                Modifiers::NONE
            };
            input.events.push(egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed: true,
                repeat: false,
                modifiers,
            });
            let mut out = ctx.run_ui(input, |u| keys(u.ctx(), ui));
            out.textures_delta.clear();
        };
        ui.tool = Tool::Brush;
        press(&ctx, &mut ui, Key::ArrowRight, false);
        assert_eq!(bounds(&ui), Some((40, 40, 100, 100)), "not with the brush");
        ui.tool = Tool::Marquee;
        press(&ctx, &mut ui, Key::ArrowRight, false);
        assert_eq!(bounds(&ui), Some((41, 40, 101, 100)));
        press(&ctx, &mut ui, Key::ArrowDown, true);
        assert_eq!(bounds(&ui), Some((41, 50, 101, 110)));
        ui.tool = Tool::MagicWand;
        press(&ctx, &mut ui, Key::ArrowLeft, true);
        assert_eq!(bounds(&ui), Some((31, 50, 91, 110)));
    }

    #[test]
    fn enter_and_escape_end_transform_mode() {
        let mut ui = ui_with_square();
        let ctx = egui::Context::default();
        let press = |ctx: &egui::Context, ui: &mut Ui, key: Key| {
            let mut input = egui::RawInput::default();
            input.events.push(egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            });
            let mut out = ctx.run_ui(input, |u| keys(u.ctx(), ui));
            out.textures_delta.clear();
        };
        ui.begin_selection_transform().unwrap();
        ui.sel_xf.as_mut().unwrap().p.w = 20.0;
        press(&ctx, &mut ui, Key::Escape);
        assert!(ui.sel_xf.is_none());
        assert_eq!(bounds(&ui), Some((40, 40, 100, 100)));
        ui.begin_selection_transform().unwrap();
        ui.sel_xf.as_mut().unwrap().p.w = 20.0;
        press(&ctx, &mut ui, Key::Enter);
        assert!(ui.sel_xf.is_none());
        assert!(near(bounds(&ui), (40, 40, 60, 100)), "{:?}", bounds(&ui));
    }
}
