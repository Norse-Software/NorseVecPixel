//! The Move tool: drag a layer, scale it by its handles, rotate it by the knob above the top
//! side or by dragging just outside a corner (a curved turn cursor shows there, and the angle
//! follows the pointer while turning).
//!
//! Transforms are non-destructive (`Layer::transform`); a whole drag is one undo step. While
//! dragging, the layer's transform is edited directly so the canvas follows the mouse, and the
//! change is recorded as one `SetTransform` when the mouse is released.

use egui::{Pos2, Response, Stroke};
use nvp_core::{Document, LayerId, LayerKind, Rect, Transform};

use crate::app::Ui;
use crate::canvas::Xf;

pub use crate::xfbox::Handle;
use crate::xfbox::{self, Mods};

/// A drag in progress. Everything is measured from the state at the start of the drag, so
/// the result never depends on how many frames the drag took.
#[derive(Clone, Copy, Debug)]
pub struct MoveDrag {
    pub(crate) layer: LayerId,
    handle: Handle,
    /// The layer's own transform when the drag began.
    start: Transform,
    /// Layer grid -> canvas at the start.
    eff: Transform,
    /// Canvas -> layer grid at the start.
    inverse: Transform,
    /// Transform of the groups around the layer (identity at root level).
    parents: Transform,
    pub(crate) content: Rect,
    grab: (f32, f32),
    /// The pointer has moved far enough from where it was pressed for this to be a drag; until
    /// then a press and release (a click that selects a layer) changes nothing.
    armed: bool,
}

/// How far (screen points) the pointer must move after the press before the layer follows it.
const DRAG_SLOP: f32 = 4.0;

/// Whether the pointer is far enough from the press to count as dragging.
fn past_slop(press: Pos2, now: Pos2) -> bool {
    (now - press).length() >= DRAG_SLOP
}

/// Where the transform handles of the selected layer are: its content box in canvas pixels.
pub struct Frame {
    pub content: Rect,
    pub eff: Transform,
    /// Corners in canvas pixels: top-left, top-right, bottom-right, bottom-left.
    pub corners: [(f32, f32); 4],
}

pub fn frame(app: &mut Ui) -> Option<Frame> {
    let id = app.selected?;
    frame_for(app, id)
}

fn frame_for(app: &mut Ui, id: LayerId) -> Option<Frame> {
    let layer = app.doc.layer(id)?;
    if matches!(layer.kind, LayerKind::Adjustment | LayerKind::LiveFilter) {
        return None;
    }
    let content = app.content_rect_cached(id)?;
    let eff = app.doc.effective_transform(id);
    Some(Frame {
        content,
        eff,
        corners: content.corners().map(|c| eff.apply(c)),
    })
}

/// Is the canvas point inside the frame of any selected layer?
fn in_selection(app: &mut Ui, p: (f32, f32)) -> bool {
    app.selection()
        .into_iter()
        .any(|id| frame_for(app, id).is_some_and(|f| inside(&f, p)))
}

/// Is the canvas point inside the frame of a selected vector object (or a selected group)?
fn in_vector_selection(app: &mut Ui, p: (f32, f32)) -> bool {
    app.selection().into_iter().any(|id| {
        let kind_ok = app.is_vector_object(id)
            || app.is_placed_picture(id)
            || app
                .doc
                .layer(id)
                .is_some_and(|l| l.kind == LayerKind::Pixel && !l.locked)
            || app
                .doc
                .layer(id)
                .is_some_and(|l| l.kind == LayerKind::Group);
        kind_ok && frame_for(app, id).is_some_and(|f| inside(&f, p))
    })
}

/// Whether layer `id` is drawn above every selected layer.
fn above_selection(app: &mut Ui, id: LayerId) -> bool {
    let order = app.doc.walk();
    let at = |x: LayerId| order.iter().position(|&o| o == x);
    let top = app.selection().into_iter().filter_map(at).max();
    match (at(id), top) {
        (Some(h), Some(t)) => h > t,
        _ => true,
    }
}

/// Whether layer `id` is selected or lies inside a selected group.
pub(crate) fn covered_by_selection(app: &mut Ui, id: LayerId) -> bool {
    fn within(doc: &nvp_core::Document, root: LayerId, id: LayerId) -> bool {
        root == id
            || doc
                .layer(root)
                .is_some_and(|l| l.children.iter().any(|&c| within(doc, c, id)))
    }
    app.selection().into_iter().any(|s| within(&app.doc, s, id))
}

fn inside(f: &Frame, p: (f32, f32)) -> bool {
    xfbox::inside(f.content, f.eff, p)
}

/// Which handle a press at screen position `pos` grabs, if any (with `ctrl` a side handle
/// skews).
fn hit_handle(f: &Frame, xf: Xf, pos: Pos2, ctrl: bool) -> Option<Handle> {
    xfbox::hit(f.content, f.eff, pos, &xf, ctrl)
}

/// The topmost visible, unlocked pixel layer with a visible pixel under canvas point `p`.
///
/// With `scope` set only that group and what it holds can be picked (isolation mode).
pub fn pick_layer_in(doc: &Document, p: (f32, f32), scope: Option<LayerId>) -> Option<LayerId> {
    fn search(doc: &Document, ids: &[LayerId], p: (f32, f32)) -> Option<LayerId> {
        for &id in ids.iter().rev() {
            let layer = doc.layer(id)?;
            if !layer.visible {
                continue;
            }
            match layer.kind {
                LayerKind::Group => {
                    if let Some(hit) = search(doc, &layer.children, p) {
                        return Some(hit);
                    }
                }
                LayerKind::Pixel | LayerKind::Embedded => {
                    let (Some(img), Some(inv)) =
                        (doc.picture(id), doc.effective_transform(id).inverse())
                    else {
                        continue;
                    };
                    let (x, y) = inv.apply(p);
                    if x >= 0.0 && y >= 0.0 && img.pixel(x as u32, y as u32)[3] > 0 {
                        return Some(id);
                    }
                }
                _ => {}
            }
        }
        None
    }
    match scope {
        Some(g) => doc
            .layer(g)
            .and_then(|l| search(doc, &l.children.clone(), p)),
        None => search(doc, doc.roots(), p),
    }
}

/// What a press with the Move tool picks under the pointer (`Ui::move_focus`, used in the
/// Vector persona; the other personas always pick any layer).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoveFocus {
    /// Paths, text, tables and picture frames only: a pixel layer underneath (a sketch, a
    /// background) is never grabbed by a click between thin lines or a drag over the page.
    Vector,
    /// Any layer, as in the other personas.
    All,
}

impl MoveFocus {
    pub const ALL: [MoveFocus; 2] = [MoveFocus::Vector, MoveFocus::All];

    pub fn label(self) -> &'static str {
        match self {
            MoveFocus::Vector => "Vector",
            MoveFocus::All => "All",
        }
    }
}

/// How far (screen points) a click may land from a path's line and still pick it in the
/// Vector focus, so thin lines without a fill are easy to hit.
pub const VECTOR_REACH: f32 = 7.0;

impl Ui {
    /// The layers a drag is moving, scaling or turning right now (the Move tool past its slop,
    /// or a Free Transform frame being dragged), for the compositor to keep what lies below and
    /// above them between frames. `None` when nothing is being dragged.
    pub fn gesture_layers(&self) -> Option<Vec<LayerId>> {
        if let Some(d) = &self.move_drag
            && d.armed
        {
            let mut ids = vec![d.layer];
            ids.extend(self.move_group.iter().map(|(id, _)| *id));
            return Some(ids);
        }
        if let Some(f) = &self.free_xf
            && f.drag.is_some()
            && let crate::freexf::XfTarget::Layers(ids) = &f.target
            && !ids.is_empty()
        {
            return Some(ids.clone());
        }
        // Playback is a gesture too: only the animated layers change from frame to frame.
        if let Some(ids) = self.anim_playing_layers() {
            return Some(ids);
        }
        None
    }

    /// Whether the Move tool picks only vector objects now (the Vector persona with
    /// `MoveFocus::Vector`).
    pub fn move_vector_focus(&self) -> bool {
        self.persona == crate::persona::Persona::Vector && self.move_focus == MoveFocus::Vector
    }

    /// Whether layer `id` is a vector object for the Move tool's Vector focus: a path (shape),
    /// text, a table or a picture frame.
    pub fn is_vector_object(&self, id: LayerId) -> bool {
        self.doc.vector(id).is_some()
            || self.doc.text(id).is_some()
            || self.doc.table(id).is_some()
            || self.doc.imageframe(id).is_some()
    }

    /// What a Move tool press at canvas point `p` picks: in the Vector focus the topmost vector
    /// object under it (a path within `reach` canvas pixels of its line, or inside its fill;
    /// text, tables and picture frames by their pixels), never a plain pixel layer; otherwise
    /// the topmost layer with a visible pixel there (`pick_layer_in`).
    pub fn move_pick(&self, p: (f32, f32), reach: f32) -> Option<LayerId> {
        if !self.move_vector_focus() {
            return pick_layer_in(&self.doc, p, self.isolated());
        }
        self.doc.walk().into_iter().rev().find(|&id| {
            let picture = self.is_placed_picture(id);
            if !self.pickable(id) || !self.shown(id) || !(picture || self.is_vector_object(id)) {
                return false;
            }
            if self.doc.vector(id).is_some() {
                // `reach` is in canvas pixels; the line is measured in the shape's own units.
                let det = self.doc.effective_transform(id).determinant().abs();
                let scale = det.sqrt().max(1e-6);
                return self.shape_hit(id, p, reach / scale);
            }
            let (Some(img), Some(inv)) = (
                self.doc.picture(id),
                self.doc.effective_transform(id).inverse(),
            ) else {
                return false;
            };
            let (x, y) = inv.apply(p);
            x >= 0.0 && y >= 0.0 && img.pixel(x as u32, y as u32)[3] > 0
        })
    }

    /// Whether layer `id` is a placed picture rather than a painted layer: a plain pixel layer
    /// whose pixels are not the size of the canvas, or that was moved, scaled or turned. The
    /// Vector focus lets such a layer be picked and dragged (a pasted or dropped PNG), while a
    /// sketch painted over the whole canvas is still never grabbed.
    pub fn is_placed_picture(&self, id: LayerId) -> bool {
        let Some(layer) = self.doc.layer(id) else {
            return false;
        };
        if layer.kind != LayerKind::Pixel || self.is_vector_object(id) || layer.locked {
            return false;
        }
        let Some(img) = self.doc.pixels(id) else {
            return false;
        };
        let (w, h) = self.doc.canvas_size();
        if img.width() != w || img.height() != h || !layer.transform.is_identity() {
            return true;
        }
        // A picture placed at the size of the page looks like a sketch painted over the whole
        // page: it counts as a picture (picked by a click) only when it was placed in this
        // session. A layer selected on purpose is dragged by `in_vector_selection` anyway.
        self.placed_pictures.contains(&id)
    }

    /// Whether layer `id` and every group around it are visible.
    fn shown(&self, id: LayerId) -> bool {
        let mut up = Some(id);
        while let Some(c) = up {
            match self.doc.layer(c) {
                Some(l) if l.visible => up = l.parent,
                _ => return false,
            }
        }
        true
    }
}

/// Canvas point `p` in layer `id`'s own pixels, and whether the layer is transformed at all
/// (a selection is on the canvas grid, so it cannot limit painting on a transformed layer).
/// `None` when the layer has collapsed to nothing.
pub fn to_layer_space(doc: &Document, id: LayerId, p: (f32, f32)) -> Option<((f32, f32), bool)> {
    let eff = doc.effective_transform(id);
    if eff.is_identity() {
        return Some((p, false));
    }
    Some((eff.inverse()?.apply(p), true))
}

fn parents_of(doc: &Document, id: LayerId) -> Transform {
    doc.layer(id)
        .and_then(|l| l.parent)
        .map_or(Transform::IDENTITY, |p| doc.effective_transform(p))
}

fn begin(
    app: &mut Ui,
    layer: LayerId,
    f: &Frame,
    handle: Handle,
    canvas_pt: (f32, f32),
) -> Option<MoveDrag> {
    let start = app.doc.layer(layer)?.transform;
    let inverse = f.eff.inverse()?;
    Some(MoveDrag {
        layer,
        handle,
        start,
        eff: f.eff,
        inverse,
        parents: parents_of(&app.doc, layer),
        content: f.content,
        grab: canvas_pt,
        armed: false,
    })
}

/// The layer transform after dragging to canvas point `p`. Shift keeps a corner free (scale)
/// or snaps the angle to 15 degrees (turn; Shift+Ctrl: 45 degrees).
fn dragged(d: &MoveDrag, p: (f32, f32), mods: Mods) -> Transform {
    // A change made in canvas terms, handed down to the layer's own transform.
    let in_canvas = |delta: Transform| match d.parents.inverse() {
        Some(up) => d.eff.then(delta).then(up),
        None => d.start,
    };
    match d.handle {
        Handle::Move => {
            let (dx, dy) = ((p.0 - d.grab.0).round(), (p.1 - d.grab.1).round());
            in_canvas(Transform::translate(dx, dy))
        }
        Handle::Rotate => {
            let pivot = d.eff.apply(d.content.center());
            let turn = xfbox::turn_degrees(pivot, d.grab, p);
            let degrees = xfbox::snap_turn(d.eff.rotation_degrees(), turn, mods);
            in_canvas(Transform::rotate_about(degrees, pivot))
        }
        Handle::Scale { hx, hy } => {
            let r = d.content;
            let (g, q) = (d.inverse.apply(d.grab), d.inverse.apply(p));
            let mods = Mods {
                shift: mods.shift,
                ..Mods::default()
            };
            // Corners keep the proportions; hold Shift to stretch freely.
            xfbox::scale_local(r, hx, hy, g, q, mods, r.center()).then(d.start)
        }
        Handle::Skew { hx, hy } => {
            let (g, q) = (d.inverse.apply(d.grab), d.inverse.apply(p));
            xfbox::skew_local(d.content, hx, hy, g, q, None).then(d.start)
        }
        Handle::Pivot
        | Handle::Distort { .. }
        | Handle::Perspective { .. }
        | Handle::MeshPoint(_) => d.start,
    }
}

/// Remembers what a drag that moves layers can snap to, and the box around what is moving.
fn start_snapping(app: &mut Ui, lead: LayerId, group: &[LayerId], handle: Handle) {
    app.move_snap = None;
    app.move_box = None;
    if !matches!(handle, Handle::Move | Handle::Scale { .. }) || !app.settings.aids.snap.on {
        return;
    }
    if matches!(handle, Handle::Scale { .. }) {
        // Scaling snaps the handle being dragged to lines (the canvas edges and middle, guides,
        // other layers); no box and no equal spacing.
        app.move_snap = Some(app.build_snap_targets(&[lead]));
        return;
    }
    let moving: Vec<LayerId> = std::iter::once(lead).chain(group.iter().copied()).collect();
    app.move_box = moving
        .iter()
        .filter_map(|&id| app.canvas_bounds(id))
        .reduce(|a, b| a.union(b));
    let mut targets = app.build_snap_targets(&moving);
    // The neighbours for equal spacing, worked out once for the whole drag.
    targets.spacing = app.move_box.and_then(|b| app.build_spacing(&moving, b));
    app.move_snap = Some(targets);
}

/// The pointer position, moved so that the edge or middle of the box being dragged lands on a
/// nearby snap line. The lines used are remembered so they are drawn.
fn snap_move(app: &mut Ui, d: &MoveDrag, at: (f32, f32), zoom: f32) -> (f32, f32) {
    let (Some(b0), Some(targets)) = (app.move_box, &app.move_snap) else {
        return at;
    };
    let (dx, dy) = (at.0 - d.grab.0, at.1 - d.grab.1);
    let moved = Rect {
        x0: b0.x0 + dx,
        y0: b0.y0 + dy,
        x1: b0.x1 + dx,
        y1: b0.y1 + dy,
    };
    let ((ox, oy), hits) =
        targets.snap_box_spaced(moved, crate::snap::TOLERANCE_PX / zoom.max(1e-3));
    app.snap_hits.xs.extend(hits.xs);
    app.snap_hits.ys.extend(hits.ys);
    app.snap_hits.gaps.extend(hits.gaps);
    (at.0 + ox, at.1 + oy)
}

/// The pointer position, moved so that the handle being dragged lands on a nearby snap line
/// (`xfbox::snap_scale_at`); the lines used are remembered so they are drawn.
fn snap_scale(
    app: &mut Ui,
    d: &MoveDrag,
    handle: (i8, i8),
    at: (f32, f32),
    zoom: f32,
    free: bool,
) -> (f32, f32) {
    let Some(targets) = &app.move_snap else {
        return at;
    };
    let tol = crate::snap::TOLERANCE_PX / zoom.max(1e-3);
    let (out, hx, hy) =
        xfbox::snap_scale_at(targets, d.eff, d.content, handle, d.grab, at, tol, free);
    if let Some(l) = hx {
        app.snap_hits.xs.push(l);
    }
    if let Some(l) = hy {
        app.snap_hits.ys.push(l);
    }
    out
}

/// Mouse handling for the Move tool.
pub fn input(response: &Response, ui: &egui::Ui, app: &mut Ui, xf: Xf) {
    handle_pointer(response, ui, app, xf);
    rotate_hint(response, ui, app, xf);
}

/// The turn cursor while the pointer rests where a press would turn the frame, and the angle
/// while a turn runs (`xfbox::RotateHint`). The system cursor is hidden meanwhile.
fn rotate_hint(response: &Response, ui: &egui::Ui, app: &mut Ui, xf: Xf) {
    let Some(pos) = ui.input(|i| i.pointer.hover_pos()) else {
        return;
    };
    let screen = |c: [(f32, f32); 4]| c.map(|p| xf.to_screen(p.0, p.1));
    let hint = if let Some(d) = app.move_drag {
        (d.handle == Handle::Rotate).then(|| {
            let eff = app.doc.effective_transform(d.layer);
            let c = screen(d.content.corners().map(|q| eff.apply(q)));
            xfbox::RotateHint::new(pos, c, d.armed.then(|| eff.rotation_degrees()))
        })
    } else if !response.hovered() || app.rubber.is_some() || app.free_xf.is_some() {
        None
    } else {
        let ctrl = ui.input(|i| i.modifiers.command);
        let frame = if app.has_multi_selection() {
            crate::freexf::selection_frame(app)
        } else {
            frame(app).map(|f| (f.content, f.eff))
        };
        frame
            .filter(|&(rect, m)| xfbox::hit(rect, m, pos, &xf, ctrl) == Some(Handle::Rotate))
            .map(|(rect, m)| xfbox::RotateHint::new(pos, screen(xfbox::corners(rect, m)), None))
    };
    if hint.is_some() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::None);
        app.rotate_hint = hint;
    }
}

fn handle_pointer(response: &Response, ui: &egui::Ui, app: &mut Ui, xf: Xf) {
    let pressed = response.drag_started_by(egui::PointerButton::Primary)
        || response.clicked_by(egui::PointerButton::Primary);
    let press_pos = ui.input(|i| i.pointer.press_origin().or(i.pointer.interact_pos()));
    let mods = ui.input(|i| i.modifiers);

    // A rubber band being dragged out on empty canvas selects what it touches.
    if let Some((a, _)) = app.rubber {
        if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
            app.rubber = Some((a, xf.to_doc(pos)));
        }
        if !ui.input(|i| i.pointer.primary_down())
            && let Some((a, b)) = app.rubber.take()
            && (b.0 - a.0).hypot(b.1 - a.1) * xf.zoom > 4.0
        {
            let r = Rect {
                x0: a.0.min(b.0),
                y0: a.1.min(b.1),
                x1: a.0.max(b.0),
                y1: a.1.max(b.1),
            };
            // In the Vector focus the band picks paths, text and frames only, never a pixel
            // layer underneath.
            let vector_only = app.move_vector_focus();
            app.select_in_rect_where(r, mods.shift || mods.command, vector_only);
        } else if app.rubber.is_none()
            && !ui.input(|i| i.pointer.primary_down())
            && !(mods.shift || mods.command)
        {
            // A plain click on empty canvas (no layer under the pointer, outside the selection's
            // box): nothing is selected any more.
            app.deselect_all();
        }
        return;
    }

    if pressed
        && app.move_drag.is_none()
        && let Some(pos) = press_pos
    {
        let canvas_pt = xf.to_doc(pos);
        let hit = app.move_pick(canvas_pt, VECTOR_REACH / xf.zoom.max(1e-3));
        let vector_focus = app.move_vector_focus();
        // Double-click on something inside a group: isolate that group (Esc leaves again).
        if response.double_clicked()
            && let Some(h) = hit
            && let Some(parent) = app.doc.layer(h).and_then(|l| l.parent)
            && app.isolated() != Some(parent)
        {
            app.enter_isolation(parent);
            return;
        }
        let multi = app.has_multi_selection();
        // Several layers: one box around them all; its handles scale, skew and turn them
        // together (an implicit Free Transform that ends with the drag).
        if multi
            && response.drag_started_by(egui::PointerButton::Primary)
            && let Some((rect, m)) = crate::freexf::selection_frame(app)
            && let Some(handle) = xfbox::hit(rect, m, pos, &xf, mods.command)
        {
            crate::freexf::start_implicit_drag(app, handle, canvas_pt);
            return;
        }
        let mut chosen = if multi {
            None
        } else {
            frame(app).and_then(|f| hit_handle(&f, xf, pos, mods.command))
        };
        // Shift or Ctrl + click adds a layer to the selection or takes it out again; on a
        // handle or the knob the press drags it instead (Ctrl on a side skews, Shift on a
        // corner stretches freely, Shift/Shift+Ctrl snap a turn).
        // In the Vector focus Shift + drag always draws a selection band (adding to the
        // selection), also when it starts on a path; Shift + click still adds or removes one.
        if vector_focus
            && mods.shift
            && chosen.is_none()
            && response.drag_started_by(egui::PointerButton::Primary)
        {
            app.rubber = Some((canvas_pt, canvas_pt));
            return;
        }
        if (mods.shift || mods.command)
            && chosen.is_none()
            && let Some(h) = hit
        {
            app.toggle_selected(h);
            return;
        }
        // In the Vector focus only the frames of selected vector objects count: a selected
        // pixel layer under the paths is not dragged by a press beside them.
        let in_frames = if vector_focus {
            in_vector_selection(app, canvas_pt)
        } else {
            in_selection(app, canvas_pt)
        };
        if chosen.is_none() && app.auto_select {
            match hit {
                // The pixel under the pointer belongs to something else than the selection:
                // pick it, even when it lies inside the selected layer's box (text on a
                // rectangle, a small shape inside a big one).
                // Inside the selection's box, only something drawn ABOVE it is picked: a
                // layer beneath shows through the gaps between letters, and a click there
                // must not steal the text.
                Some(h)
                    if !covered_by_selection(app, h) && (!in_frames || above_selection(app, h)) =>
                {
                    app.select_only(h)
                }
                Some(_) => {}
                // Inside the box of the selection but on a transparent spot: the selection
                // moves, as before.
                None if in_frames => {}
                // Empty canvas: start a rubber band instead.
                None => {
                    app.rubber = Some((canvas_pt, canvas_pt));
                    return;
                }
            }
        }
        if chosen.is_none() {
            chosen = Some(Handle::Move);
        }
        if let Some(handle) = chosen {
            let group = if handle == Handle::Move {
                app.movable_selection()
            } else {
                Vec::new()
            };
            // The layer that leads the drag: the active one, unless a selected group around it
            // already carries it.
            let lead = match app.selected {
                Some(s) if group.is_empty() || group.contains(&s) => Some(s),
                _ => group.first().copied(),
            };
            let lead_frame = lead.and_then(|id| frame_for(app, id));
            if let (Some(lead), Some(f)) = (lead, lead_frame) {
                let locked = app.doc.layer(lead).is_some_and(|l| l.locked);
                if locked {
                    app.message = Some("The layer is locked".into());
                } else if handle == Handle::Move
                    && !in_selection(app, canvas_pt)
                    && !app.auto_select
                {
                    // A press away from the layer does nothing.
                } else {
                    app.move_drag = begin(app, lead, &f, handle, canvas_pt);
                    start_snapping(app, lead, &group, handle);
                    app.move_group = group
                        .into_iter()
                        .filter(|&id| id != lead)
                        .filter_map(|id| Some((id, app.doc.layer(id)?.transform)))
                        .collect();
                }
            }
        }
    }

    if let Some(mut d) = app.move_drag {
        let Some(pos) = ui.input(|i| i.pointer.interact_pos()) else {
            return;
        };
        if !d.armed {
            if !past_slop(xf.to_screen(d.grab.0, d.grab.1), pos) {
                // Still a click: nothing moves.
                if !ui.input(|i| i.pointer.primary_down()) {
                    finish(app);
                }
                return;
            }
            d.armed = true;
            app.move_drag = Some(d);
        }
        let mods = ui.input(|i| Mods {
            shift: i.modifiers.shift,
            alt: i.modifiers.alt,
            ctrl: i.modifiers.command,
        });
        let mut at = xf.to_doc(pos);
        if d.handle == Handle::Move && !ui.input(|i| i.modifiers.alt) {
            at = snap_move(app, &d, at, xf.zoom);
        } else if let Handle::Scale { hx, hy } = d.handle
            && !ui.input(|i| i.modifiers.alt)
        {
            at = snap_scale(app, &d, (hx, hy), at, xf.zoom, mods.shift);
        }
        let new = dragged(&d, at, mods);
        if let Some(l) = app.doc.layer_mut(d.layer) {
            l.transform = new;
        }
        if d.handle == Handle::Move && !app.move_group.is_empty() {
            // The same movement on the canvas for every other selected layer.
            let canvas_delta =
                crate::selection::linear(d.parents, (new.tx - d.start.tx, new.ty - d.start.ty));
            for (id, start) in app.move_group.clone() {
                let Some(inv) = parents_of(&app.doc, id).inverse() else {
                    continue;
                };
                let local = crate::selection::linear(inv, canvas_delta);
                if let Some(l) = app.doc.layer_mut(id) {
                    l.transform = start.then(Transform::translate(local.0, local.1));
                }
            }
        }
        if !ui.input(|i| i.pointer.primary_down()) {
            finish(app);
        }
    }
}

/// Ends a drag: puts the start transforms back and records the change as one undo step.
pub fn finish(app: &mut Ui) {
    let Some(d) = app.move_drag.take() else {
        return;
    };
    let group = std::mem::take(&mut app.move_group);
    app.move_snap = None;
    app.move_box = None;
    let mut moves: Vec<(LayerId, Transform, Transform)> = Vec::new();
    for (id, start) in std::iter::once((d.layer, d.start)).chain(group) {
        if let Some(now) = app.doc.layer(id).map(|l| l.transform)
            && now != start
        {
            moves.push((id, start, now));
        }
    }
    for &(id, start, _) in &moves {
        if let Some(l) = app.doc.layer_mut(id) {
            l.transform = start;
        }
    }
    let commands = moves
        .into_iter()
        .filter_map(|(id, _, now)| app.transform_command(id, now))
        .collect();
    app.exec_batch("Move layers", commands);
}

/// Outline and handles of the selected layer, drawn over the canvas. With several layers
/// selected, each gets a thin outline and one box with handles goes around them all. While a
/// Free Transform runs, its own frame is drawn instead (`freexf::draw`).
pub fn draw_frame(painter: &egui::Painter, app: &mut Ui, xf: Xf) {
    let accent = xfbox::ACCENT;
    if let Some((a, b)) = app.rubber {
        let r = egui::Rect::from_two_pos(xf.to_screen(a.0, a.1), xf.to_screen(b.0, b.1));
        painter.rect_filled(r, 0.0, accent.gamma_multiply(0.15));
        painter.rect_stroke(r, 0.0, Stroke::new(1.0, accent), egui::StrokeKind::Middle);
    }
    // A Free Transform draws its own frame; an Arrange Along Path preview shows the objects
    // somewhere else than the document has them, so a frame would point at the old place.
    if app.free_xf.is_some() || app.arrange_shows() {
        return;
    }
    let screen = |c: [(f32, f32); 4]| c.map(|p| xf.to_screen(p.0, p.1));
    if app.has_multi_selection() {
        for id in app.selection() {
            if let Some(f) = frame_for(app, id) {
                let pts: Vec<Pos2> = f.corners.iter().map(|c| xf.to_screen(c.0, c.1)).collect();
                painter.add(egui::Shape::closed_line(
                    pts,
                    Stroke::new(1.0, accent.gamma_multiply(0.6)),
                ));
            }
        }
        if let Some((rect, m)) = crate::freexf::selection_frame(app) {
            let c = screen(xfbox::corners(rect, m));
            xfbox::draw_frame(painter, c, true, 1.5);
            xfbox::draw_knob(painter, c);
        }
        return;
    }
    let Some(f) = frame(app) else { return };
    let c = screen(f.corners);
    xfbox::draw_frame(painter, c, true, 1.5);
    xfbox::draw_knob(painter, c);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_layers_above_or_inside_the_selection_count_as_new_picks() {
        let mut app = Ui::new();
        app.add_layer(LayerKind::Pixel);
        let below = app.selected.expect("layer");
        app.add_layer(LayerKind::Pixel);
        let above = app.selected.expect("layer");
        app.select_only(below);
        assert!(above_selection(&mut app, above));
        assert!(!above_selection(&mut app, below));
        assert!(covered_by_selection(&mut app, below));
        assert!(!covered_by_selection(&mut app, above));
        app.select_only(above);
        assert!(
            !above_selection(&mut app, below),
            "a layer beneath is not picked"
        );
    }

    const NO: Mods = Mods {
        shift: false,
        alt: false,
        ctrl: false,
    };
    const SHIFT: Mods = Mods {
        shift: true,
        alt: false,
        ctrl: false,
    };

    fn drag_with(handle: Handle, grab: (f32, f32)) -> MoveDrag {
        let content = Rect {
            x0: 10.0,
            y0: 10.0,
            x1: 50.0,
            y1: 30.0,
        };
        MoveDrag {
            layer: LayerId(1),
            handle,
            start: Transform::IDENTITY,
            eff: Transform::IDENTITY,
            inverse: Transform::IDENTITY,
            parents: Transform::IDENTITY,
            content,
            grab,
            armed: true,
        }
    }

    #[test]
    fn a_click_with_a_little_jitter_is_not_a_drag() {
        let press = Pos2::new(100.0, 100.0);
        assert!(!past_slop(press, Pos2::new(101.0, 99.0)));
        assert!(!past_slop(press, press));
        assert!(past_slop(press, Pos2::new(104.0, 100.0)));
        assert!(past_slop(press, Pos2::new(100.0, 90.0)));
    }

    #[test]
    fn move_rounds_to_whole_pixels() {
        let d = drag_with(Handle::Move, (20.0, 20.0));
        let t = dragged(&d, (27.4, 18.2), NO);
        assert_eq!(t.integer_translation(), Some((7, -2)));
    }

    #[test]
    fn right_edge_scales_width_around_the_left_edge() {
        let d = drag_with(Handle::Scale { hx: 1, hy: 0 }, (50.0, 20.0));
        let t = dragged(&d, (90.0, 25.0), NO);
        // 40 wide -> 80 wide, height untouched, left edge fixed.
        assert_eq!(t.apply((10.0, 10.0)), (10.0, 10.0));
        assert_eq!(t.apply((50.0, 30.0)), (90.0, 30.0));
    }

    #[test]
    fn corners_keep_the_proportions_unless_shift_is_held() {
        let d = drag_with(Handle::Scale { hx: 1, hy: 1 }, (50.0, 30.0));
        let t = dragged(&d, (90.0, 40.0), NO);
        let (sx, sy) = t.scale();
        assert!((sx - sy).abs() < 1e-4, "{sx} {sy}");
        assert!((sx - 2.0).abs() < 1e-4);
        // With Shift the corner stretches freely.
        let free = dragged(&d, (90.0, 40.0), SHIFT);
        let (fx, fy) = free.scale();
        assert!(
            (fx - 2.0).abs() < 1e-4 && (fy - 1.5).abs() < 1e-4,
            "{fx} {fy}"
        );
        // Edge handles only ever change one side.
        let edge = drag_with(Handle::Scale { hx: 1, hy: 0 }, (50.0, 20.0));
        let (ex, ey) = dragged(&edge, (90.0, 35.0), NO).scale();
        assert!((ex - 2.0).abs() < 1e-4 && (ey - 1.0).abs() < 1e-4);
    }

    #[test]
    fn rotation_follows_the_pointer_around_the_centre() {
        // Centre is (30, 20); grab to its right, drag straight down: a quarter turn clockwise.
        let d = drag_with(Handle::Rotate, (60.0, 20.0));
        let t = dragged(&d, (30.0, 50.0), NO);
        assert!((t.rotation_degrees() - 90.0).abs() < 1e-3);
        let c = t.apply((30.0, 20.0));
        assert!((c.0 - 30.0).abs() < 1e-3 && (c.1 - 20.0).abs() < 1e-3);
        // Shift: 15 degree steps of the layer's angle; Shift+Ctrl: 45.
        let (s, c) = 37.0_f32.to_radians().sin_cos();
        let p = (30.0 + 30.0 * c, 20.0 + 30.0 * s);
        assert!((dragged(&d, p, NO).rotation_degrees() - 37.0).abs() < 1e-3);
        assert!((dragged(&d, p, SHIFT).rotation_degrees() - 30.0).abs() < 1e-3);
        let both = Mods {
            ctrl: true,
            ..SHIFT
        };
        assert!((dragged(&d, p, both).rotation_degrees() - 45.0).abs() < 1e-3);
    }

    #[test]
    fn dragging_a_child_of_a_moved_group_follows_the_pointer_on_screen() {
        let mut d = drag_with(Handle::Move, (20.0, 20.0));
        d.parents = Transform::scale_about(2.0, 2.0, (0.0, 0.0));
        d.eff = d.start.then(d.parents);
        d.inverse = d.eff.inverse().unwrap();
        let t = dragged(&d, (30.0, 20.0), NO);
        // 10 canvas pixels right = 5 pixels in the group's own coordinates.
        let on_canvas = t.then(d.parents).apply((0.0, 0.0));
        assert_eq!(on_canvas, (10.0, 0.0));
    }

    #[test]
    fn dragging_a_selection_moves_every_layer_and_is_one_undo_step() {
        let mut ui = Ui::new();
        let shape = |ui: &mut Ui, x0: f32| {
            ui.add_shape("s", vec![nvp_vector::rectangle(x0, 20.0, x0 + 40.0, 60.0)]);
            ui.selected.expect("selected")
        };
        let a = shape(&mut ui, 10.0);
        let b = shape(&mut ui, 100.0);
        ui.select_layers(&[b, a], false);
        let steps = ui.history.labels().count();

        // What `input` does while the pointer moves: the lead layer and the group follow.
        let lead = ui.selected.expect("lead");
        let start_a = ui.doc.layer(a).expect("a").transform;
        let start_b = ui.doc.layer(b).expect("b").transform;
        let mut d = drag_with(Handle::Move, (20.0, 20.0));
        d.layer = lead;
        d.start = ui.doc.layer(lead).expect("lead").transform;
        ui.move_drag = Some(d);
        let others = if lead == a {
            (b, start_b)
        } else {
            (a, start_a)
        };
        ui.move_group = vec![others];
        let shift = Transform::translate(25.0, 7.0);
        for (id, start) in std::iter::once((lead, d.start)).chain(ui.move_group.clone()) {
            ui.doc.layer_mut(id).expect("layer").transform = start.then(shift);
        }

        finish(&mut ui);
        assert_eq!(
            ui.history.labels().count(),
            steps + 1,
            "one undo step for both layers"
        );
        assert!(
            ui.doc.vector(a).is_some() && ui.doc.vector(b).is_some(),
            "still shapes"
        );
        let bounds = |ui: &Ui, id| ui.canvas_bounds(id).expect("bounds");
        assert_eq!((bounds(&ui, a).x0, bounds(&ui, a).y0), (35.0, 27.0));
        assert_eq!((bounds(&ui, b).x0, bounds(&ui, b).y0), (125.0, 27.0));
        assert!(ui.move_drag.is_none() && ui.move_group.is_empty());
        ui.undo();
        assert_eq!(bounds(&ui, a).x0, 10.0);
        assert_eq!(bounds(&ui, b).x0, 100.0);
    }

    #[test]
    fn a_dragged_layer_snaps_by_its_edges_to_other_layers_guides_and_the_page() {
        let mut ui = Ui::new();
        ui.add_shape(
            "fixed",
            vec![nvp_vector::rectangle(300.0, 100.0, 400.0, 200.0)],
        );
        ui.selected = None;
        ui.add_shape(
            "moving",
            vec![nvp_vector::rectangle(50.0, 100.0, 150.0, 200.0)],
        );
        let lead = ui.selected.expect("moving");
        ui.doc.set_guides(vec![nvp_core::Guide::vertical(500.0)]);
        start_snapping(&mut ui, lead, &[], Handle::Move);
        let b0 = ui.move_box.expect("box");
        assert_eq!((b0.x0, b0.x1), (50.0, 150.0));
        assert!(ui.move_snap.is_some());
        let mut d = drag_with(Handle::Move, (100.0, 150.0));
        d.layer = lead;

        // Dragged 147 to the right: the right edge (297) is 3 from the fixed shape's left (300).
        let at = snap_move(&mut ui, &d, (247.0, 150.0), 1.0);
        assert_eq!(at.0, 250.0, "pulled 3 pixels onto the other shape");
        assert!(ui.snap_hits.xs.contains(&300.0));
        // The same drag zoomed in 4x is outside the (now 1.5 px) tolerance.
        ui.snap_hits = Default::default();
        let at = snap_move(&mut ui, &d, (247.0, 150.0), 4.0);
        assert_eq!(at, (247.0, 150.0));
        assert!(ui.snap_hits.xs.is_empty());
        // The right edge near the guide at 500: 150 + 348 = 498.
        let at = snap_move(&mut ui, &d, (448.0, 150.0), 1.0);
        assert_eq!(at.0, 450.0);
        // Vertically the shapes' tops already agree (100): nothing to pull, and the page edge
        // is far away. The middle of the moving shape lines up with the fixed one.
        let at = snap_move(&mut ui, &d, (100.0, 152.0), 1.0);
        assert_eq!(at.1, 150.0, "centres are on one line: 150 against 100..200");
        // Without snapping nothing is prepared.
        ui.settings.aids.snap.on = false;
        start_snapping(&mut ui, lead, &[], Handle::Move);
        assert!(ui.move_snap.is_none() && ui.move_box.is_none());
        assert_eq!(snap_move(&mut ui, &d, (247.0, 150.0), 1.0), (247.0, 150.0));
        // Scaling and rotating never snap this way.
        ui.settings.aids.snap.on = true;
        start_snapping(&mut ui, lead, &[], Handle::Rotate);
        assert!(ui.move_snap.is_none());
    }

    #[test]
    fn a_dragged_layer_snaps_to_equal_gaps_between_its_neighbours_and_shows_them() {
        let mut ui = Ui::new();
        for (name, x0, x1) in [("left", 100.0, 200.0), ("right", 400.0, 500.0)] {
            ui.selected = None;
            ui.add_shape(name, vec![nvp_vector::rectangle(x0, 100.0, x1, 160.0)]);
        }
        ui.selected = None;
        ui.add_shape(
            "moving",
            vec![nvp_vector::rectangle(20.0, 300.0, 80.0, 340.0)],
        );
        let lead = ui.selected.expect("moving");
        // No guides or page lines in the way of the test.
        ui.settings.aids.snap.to_canvas = false;
        start_snapping(&mut ui, lead, &[], Handle::Move);
        assert!(
            ui.move_snap.as_ref().is_some_and(|t| t.spacing.is_some()),
            "the neighbours are found once, at the start of the drag"
        );
        let mut d = drag_with(Handle::Move, (50.0, 320.0));
        d.layer = lead;
        // Dragged so the box is at 268..328 x 110..150: equal gaps of 70 put it at 270.
        let at = snap_move(&mut ui, &d, (298.0, 130.0), 1.0);
        assert_eq!(at.0, 300.0, "pulled 2 to the right");
        assert_eq!(ui.snap_hits.gaps.len(), 2);
        assert!(ui.snap_hits.gaps.iter().all(|g| g.length() == 70.0));
        // Its own switch turns it off for the next drag.
        ui.snap_hits = Default::default();
        ui.settings.aids.snap.to_spacing = false;
        start_snapping(&mut ui, lead, &[], Handle::Move);
        let at = snap_move(&mut ui, &d, (298.0, 130.0), 1.0);
        assert_ne!(at.0, 300.0);
        assert!(ui.snap_hits.gaps.is_empty());
    }
}
