//! Free Transform (Ctrl+T): one frame for the selected layers (one, several, groups) or the
//! selection outline, with move, scale, rotate and skew handles, a pivot point that can be
//! dragged or set from a 3x3 reference grid, numbers in the options bar and the Transform
//! panel, Enter to commit (ONE undo step) and Esc to put everything back. Transform Again
//! (Ctrl+Shift+T) repeats the last committed transform on what is selected now.
//!
//! The session keeps the box (`rect` in its own space, mapped to the canvas by `base`) and the
//! change made so far as one canvas-space affine map `now` (the box shows at `base.then(now)`).
//! While it runs the layers' transforms are set directly so the GPU shows the result (no new
//! pixels are made); committing puts the start transforms back and records the change through
//! `transform_command` (shapes bake it into their paths and stay sharp) or, for the selection,
//! through `transform_mask`. The Move tool uses the same session without Ctrl+T for the handles
//! of a multi-layer selection (`implicit`: it ends with the drag).
//!
//! Gestures (geometry in `xfbox.rs`): drag inside = move; handle = scale (corners keep the
//! ratio, Shift free); Alt = scale or skew about the pivot (inside a session Alt never skips
//! snapping); Ctrl + side handle = skew; outside the box = rotate about the pivot (Shift = 15
//! degree steps); drag the pivot to place it (a pivot still in the middle needs Ctrl).

use crate::theme::FieldExt as _;
use egui::{Key, Modifiers, PointerButton, Response};
use nvp_core::{LayerId, LayerKind, Rect, Resampler, TiledMask, Transform, WarpPreset, WarpSpec};

use crate::app::Ui;
use crate::canvas::Xf;
use crate::persona::Tool;
use crate::theme::Named;
use crate::xfbox::{self, Handle, Mods, Parts, Pt};
pub use crate::xfdeform::{XfMesh, XfMode};

/// What a Free Transform changes.
#[derive(Clone, Debug, PartialEq)]
pub enum XfTarget {
    /// These layers (a selected group carries its children).
    Layers(Vec<LayerId>),
    /// The selection outline (not the pixels).
    Selection,
}

/// A layer's state at the start: its own transform and the transform of the groups around it.
#[derive(Clone, Copy, Debug)]
struct Start {
    id: LayerId,
    own: Transform,
    parents: Transform,
}

/// A pointer drag inside the session.
pub(crate) struct Drag {
    handle: Handle,
    /// The box -> canvas map at the start of the drag.
    m0: Transform,
    grab: Pt,
    /// For a move: the canvas box of the frame at the start and what it can snap to.
    snap: Option<(Rect, crate::snap::Targets)>,
    /// The free corners and the grid at the start of the drag (non-affine modes).
    c0: [Pt; 4],
    mesh0: Option<XfMesh>,
}

/// A Free Transform in progress (`Ui::free_xf`).
pub struct FreeXf {
    pub target: XfTarget,
    /// The box in its own space.
    pub rect: Rect,
    /// Box space -> canvas at the start.
    pub base: Transform,
    /// The change so far, in canvas space.
    pub now: Transform,
    /// The pivot in box space.
    pub pivot: Pt,
    /// Resampling used when "Resample pixels" bakes plain pixel layers on commit.
    pub interp: Resampler,
    /// Bake plain pixel layers into new pixels on commit (otherwise the transform is stored).
    pub resample: bool,
    /// Width and height change together in the number fields.
    pub keep_ratio: bool,
    /// Started by a Move tool handle: ends (commits) when the drag ends.
    pub implicit: bool,
    /// Free (affine) or one of the non-affine modes (`xfdeform.rs`).
    pub mode: XfMode,
    /// Distort / Perspective: where the box's corners go (canvas: top-left, top-right,
    /// bottom-right, bottom-left). Also the frame a warp preset is laid over.
    pub corners: [Pt; 4],
    /// Warp: the grid of points on the canvas.
    pub mesh: Option<XfMesh>,
    /// Warp: the preset and its numbers (`Custom` = a grid dragged by hand).
    pub warp: WarpSpec,
    /// Points per side of a new custom grid.
    pub mesh_size: (u32, u32),
    starts: Vec<Start>,
    sel: Option<(TiledMask, Vec<[f32; 4]>)>,
    pub(crate) drag: Option<Drag>,
    pub(crate) deform: Vec<crate::xfdeform::Deform>,
}

impl FreeXf {
    /// Box space -> canvas, as the box shows now.
    pub fn matrix(&self) -> Transform {
        self.base.then(self.now)
    }

    /// The numbers of the frame as it shows now.
    pub fn parts(&self) -> Parts {
        xfbox::parts(self.matrix(), self.rect, self.pivot)
    }

    /// Whether a pointer drag is going on.
    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }
}

/// The last committed Free Transform, for Transform Again: the linear part, how far the pivot
/// moved, where the pivot was in the box (as fractions) and whether it was the selection.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LastXf {
    pub linear: [f32; 4],
    pub shift: Pt,
    pub pivot_frac: Pt,
    pub selection: bool,
}

impl LastXf {
    fn of(fx: &FreeXf) -> Option<LastXf> {
        if fx.now.is_identity() {
            return None;
        }
        let p0 = fx.base.apply(fx.pivot);
        let p1 = fx.now.apply(p0);
        let (w, h) = (fx.rect.width(), fx.rect.height());
        let frac = |v: f32, lo: f32, span: f32| {
            if span.abs() < 1e-6 {
                0.5
            } else {
                (v - lo) / span
            }
        };
        Some(LastXf {
            linear: [fx.now.a, fx.now.b, fx.now.c, fx.now.d],
            shift: (p1.0 - p0.0, p1.1 - p0.1),
            pivot_frac: (
                frac(fx.pivot.0, fx.rect.x0, w),
                frac(fx.pivot.1, fx.rect.y0, h),
            ),
            selection: fx.target == XfTarget::Selection,
        })
    }

    /// The same change about the canvas point `pivot`.
    pub fn about(&self, pivot: Pt) -> Transform {
        let [a, b, c, d] = self.linear;
        Transform::translate(-pivot.0, -pivot.1)
            .then(Transform {
                a,
                b,
                c,
                d,
                tx: 0.0,
                ty: 0.0,
            })
            .then(Transform::translate(
                pivot.0 + self.shift.0,
                pivot.1 + self.shift.1,
            ))
    }
}

/// A whole Free Transform given by numbers (the agent command): scale, slant, turn about the
/// pivot, then move; then, in another `mode`, the corners, the warp preset or the grid.
#[derive(Clone, Debug, PartialEq)]
pub struct FreeSpec {
    pub dx: f32,
    pub dy: f32,
    pub sx: f32,
    pub sy: f32,
    /// Degrees clockwise.
    pub rot: f32,
    /// Degrees: horizontal and vertical slant.
    pub skew_x: f32,
    pub skew_y: f32,
    /// The pivot on the canvas; `None` = the reference point `anchor` of the box.
    pub pivot: Option<Pt>,
    pub anchor: (i8, i8),
    pub interp: Option<Resampler>,
    pub resample: bool,
    /// Free (the numbers above only) or a non-affine mode applied after them.
    pub mode: XfMode,
    /// Distort / Perspective: the new corners on the canvas (`None` = the frame as it is).
    pub corners: Option<[Pt; 4]>,
    /// Warp: a preset with its numbers.
    pub warp: Option<WarpSpec>,
    /// Warp: a whole grid (canvas pixels), instead of a preset.
    pub mesh: Option<XfMesh>,
}

impl Default for FreeSpec {
    fn default() -> Self {
        Self {
            dx: 0.0,
            dy: 0.0,
            sx: 1.0,
            sy: 1.0,
            rot: 0.0,
            skew_x: 0.0,
            skew_y: 0.0,
            pivot: None,
            anchor: (0, 0),
            interp: None,
            resample: false,
            mode: XfMode::Free,
            corners: None,
            warp: None,
            mesh: None,
        }
    }
}

impl FreeSpec {
    /// The canvas map about canvas point `p`.
    pub fn about(&self, p: Pt) -> Option<Transform> {
        if self.skew_x.abs() >= 89.0 || self.skew_y.abs() >= 89.0 {
            return None;
        }
        let shear = Transform {
            a: 1.0,
            b: self.skew_y.to_radians().tan(),
            c: self.skew_x.to_radians().tan(),
            d: 1.0,
            tx: 0.0,
            ty: 0.0,
        };
        let t = Transform::translate(-p.0, -p.1)
            .then(Transform::scale_about(self.sx, self.sy, (0.0, 0.0)))
            .then(shear)
            .then(Transform::rotate_about(self.rot, (0.0, 0.0)))
            .then(Transform::translate(p.0 + self.dx, p.1 + self.dy));
        t.inverse().map(|_| t)
    }
}

fn parents_of(doc: &nvp_core::Document, id: LayerId) -> Transform {
    doc.layer(id)
        .and_then(|l| l.parent)
        .map_or(Transform::IDENTITY, |p| doc.effective_transform(p))
}

/// A layer's own transform after the canvas change `now`.
fn own_after(s: &Start, now: Transform) -> Transform {
    match s.parents.inverse() {
        Some(up) => s.own.then(s.parents).then(now).then(up),
        None => s.own,
    }
}

fn selection_tool(tool: Tool) -> bool {
    matches!(tool, Tool::Marquee | Tool::Lasso | Tool::MagicWand)
}

// ------------------------------------------------------------------------------ Ui methods

impl Ui {
    /// What Ctrl+T transforms: the selection outline when a selection tool is active and there
    /// is a selection, else the selected layers.
    pub fn free_transform_target(&mut self) -> XfTarget {
        if selection_tool(self.tool) && self.doc.selection().is_some() {
            XfTarget::Selection
        } else {
            XfTarget::Layers(self.movable_selection())
        }
    }

    /// The layers of `ids` a transform may change: existing, not adjustment/filter layers, not
    /// locked, and not inside another listed layer.
    fn transformable(&self, ids: &[LayerId]) -> Vec<LayerId> {
        ids.iter()
            .copied()
            .filter(|&id| {
                let Some(l) = self.doc.layer(id) else {
                    return false;
                };
                if l.locked || matches!(l.kind, LayerKind::Adjustment | LayerKind::LiveFilter) {
                    return false;
                }
                let mut up = l.parent;
                while let Some(p) = up {
                    if ids.contains(&p) {
                        return false;
                    }
                    up = self.doc.layer(p).and_then(|l| l.parent);
                }
                true
            })
            .collect()
    }

    /// The box of a layer list: one layer's own content box and transform, or the canvas box
    /// around several.
    fn layers_box(&mut self, ids: &[LayerId]) -> Option<(Rect, Transform)> {
        if let [id] = ids {
            if let Some(r) = self.content_rect_cached(*id) {
                return Some((r, self.doc.effective_transform(*id)));
            }
            return None;
        }
        let rev = self.doc.revision();
        if let Some((r, list, b)) = &self.xf_box_cache
            && *r == rev
            && list == ids
        {
            return b.map(|b| (b, Transform::IDENTITY));
        }
        let b = ids
            .iter()
            .filter_map(|&id| self.canvas_bounds(id))
            .reduce(Rect::union);
        self.xf_box_cache = Some((rev, ids.to_vec(), b));
        b.map(|b| (b, Transform::IDENTITY))
    }

    /// Starts Free Transform on `target` (`None` = what Ctrl+T picks). A session already
    /// running is committed first.
    pub fn begin_free_transform(&mut self, target: Option<XfTarget>) -> Result<(), String> {
        if !self.has_document {
            return Err("Create or open a document first".into());
        }
        self.settle();
        let target = target.unwrap_or_else(|| self.free_transform_target());
        let interp = self.settings.resampling;
        let session = match target {
            XfTarget::Selection => {
                self.end_quick_mask();
                let sel = self
                    .doc
                    .selection()
                    .cloned()
                    .ok_or("There is no selection to transform")?;
                let (x0, y0, x1, y1) = sel.bounds().ok_or("There is no selection to transform")?;
                let rect = Rect {
                    x0: x0 as f32,
                    y0: y0 as f32,
                    x1: x1 as f32,
                    y1: y1 as f32,
                };
                let segs = nvp_raster::outline(&sel);
                FreeXf {
                    target: XfTarget::Selection,
                    rect,
                    base: Transform::IDENTITY,
                    now: Transform::IDENTITY,
                    pivot: rect.center(),
                    interp,
                    resample: false,
                    keep_ratio: false,
                    implicit: false,
                    mode: XfMode::Free,
                    corners: xfbox::corners(rect, Transform::IDENTITY),
                    mesh: None,
                    warp: WarpSpec::default(),
                    mesh_size: self.mesh_size,
                    starts: Vec::new(),
                    sel: Some((sel, segs)),
                    drag: None,
                    deform: Vec::new(),
                }
            }
            XfTarget::Layers(ids) => {
                if ids
                    .iter()
                    .any(|&id| self.doc.layer(id).is_some_and(|l| l.locked))
                {
                    return Err("The layer is locked".into());
                }
                let ids = self.transformable(&ids);
                if ids.is_empty() {
                    return Err("Select a layer to transform".into());
                }
                let (rect, base) = self
                    .layers_box(&ids)
                    .ok_or("The layer has no content to transform")?;
                if rect.width() <= 0.0 || rect.height() <= 0.0 || base.inverse().is_none() {
                    return Err("The layer has no content to transform".into());
                }
                let starts = ids
                    .iter()
                    .filter_map(|&id| {
                        Some(Start {
                            id,
                            own: self.doc.layer(id)?.transform,
                            parents: parents_of(&self.doc, id),
                        })
                    })
                    .collect();
                FreeXf {
                    target: XfTarget::Layers(ids),
                    rect,
                    base,
                    now: Transform::IDENTITY,
                    pivot: rect.center(),
                    interp,
                    resample: false,
                    keep_ratio: false,
                    implicit: false,
                    mode: XfMode::Free,
                    corners: xfbox::corners(rect, base),
                    mesh: None,
                    warp: WarpSpec::default(),
                    mesh_size: self.mesh_size,
                    starts,
                    sel: None,
                    drag: None,
                    deform: Vec::new(),
                }
            }
        };
        self.sel_xf = None;
        self.free_xf_was_clean = !self.is_dirty();
        self.free_xf = Some(session);
        Ok(())
    }

    /// Sets the change of the running session (canvas space) and shows it.
    pub fn set_free_transform(&mut self, now: Transform) {
        let Some(fx) = self.free_xf.as_mut() else {
            return;
        };
        if now.inverse().is_none() || !now.params().iter().all(|v| v.is_finite()) {
            return;
        }
        fx.now = now;
        self.show_free_transform();
    }

    /// Sets the frame of the running session by its numbers.
    pub fn set_free_parts(&mut self, p: Parts) {
        let Some(fx) = self.free_xf.as_ref() else {
            return;
        };
        let (Some(m), Some(inv)) = (xfbox::from_parts(p, fx.rect, fx.pivot), fx.base.inverse())
        else {
            return;
        };
        self.set_free_transform(inv.then(m));
    }

    /// Puts the pivot at a point of the 3x3 reference grid.
    pub fn set_free_anchor(&mut self, ix: i8, iy: i8) {
        if let Some(fx) = self.free_xf.as_mut() {
            fx.pivot = xfbox::anchor_point(fx.rect, ix, iy);
        }
    }

    /// Writes the live layer transforms for the session's `now` (or, in a non-affine mode,
    /// the warps and bent shapes).
    pub(crate) fn show_free_transform(&mut self) {
        let Some(fx) = self.free_xf.as_ref() else {
            return;
        };
        let affine = fx.mode == XfMode::Free;
        let changes: Vec<(LayerId, Transform)> = fx
            .starts
            .iter()
            .map(|s| (s.id, if affine { own_after(s, fx.now) } else { s.own }))
            .collect();
        for (id, t) in changes {
            if let Some(l) = self.doc.layer_mut(id)
                && l.transform != t
            {
                l.transform = t;
            }
        }
        if !affine {
            self.show_deform();
        }
    }

    /// Puts the start transforms back (the live preview is undone).
    fn restore_free_starts(&mut self, fx: &FreeXf) {
        for s in &fx.starts {
            if let Some(l) = self.doc.layer_mut(s.id)
                && l.transform != s.own
            {
                l.transform = s.own;
            }
        }
    }

    /// Leaves Free Transform and puts everything back.
    pub fn cancel_free_transform(&mut self) {
        self.restore_deform();
        if let Some(fx) = self.free_xf.take() {
            self.restore_free_starts(&fx);
        }
        // The live preview bumped the revision; nothing changed, so the mark must go.
        if self.free_xf_was_clean {
            self.saved_revision = self.doc.revision();
        }
    }

    /// Ends Free Transform and records the change as ONE undo step.
    pub fn commit_free_transform(&mut self) -> Result<(), String> {
        self.restore_deform();
        let Some(fx) = self.free_xf.take() else {
            return Err("Free Transform is not active".into());
        };
        self.restore_free_starts(&fx);
        if fx.mode != XfMode::Free {
            return self.commit_deform(&fx);
        }
        if fx.now.is_identity() {
            return Ok(());
        }
        match &fx.target {
            XfTarget::Selection => {
                let Some((orig, _)) = &fx.sel else {
                    return Err("There is no selection to transform".into());
                };
                self.transform_selection_with(fx.now, orig)?;
            }
            XfTarget::Layers(_) => {
                let mut commands = Vec::new();
                for s in &fx.starts {
                    let new = own_after(s, fx.now);
                    if new == s.own {
                        continue;
                    }
                    if fx.resample
                        && let Some(cmd) = self.bake_command(s.id, new, fx.interp)
                    {
                        commands.push(cmd);
                        continue;
                    }
                    if let Some(cmd) = self.transform_command(s.id, new) {
                        commands.push(cmd);
                    }
                }
                self.exec_batch("Free transform", commands);
            }
        }
        if let Some(last) = LastXf::of(&fx) {
            self.last_xf = Some(last);
        }
        Ok(())
    }

    /// Records a non-affine session (layers back as they were): one batch, or the bent
    /// selection.
    fn commit_deform(&mut self, fx: &FreeXf) -> Result<(), String> {
        match &fx.target {
            XfTarget::Selection => {
                let Some((orig, _)) = &fx.sel else {
                    return Err("There is no selection to transform".into());
                };
                self.deform_selection(fx, orig)
            }
            XfTarget::Layers(_) => {
                let commands = self.deform_commands(fx)?;
                let label = match fx.mode {
                    XfMode::Warp => "Warp",
                    XfMode::Perspective => "Perspective",
                    _ => "Distort",
                };
                self.exec_batch(label, commands);
                Ok(())
            }
        }
    }

    /// The command that bakes transform `t` into the pixels of a plain pixel layer (no text,
    /// shape, frame, table, warp, smart object, and no transformed group around it), resampled
    /// with `interp`. `None` for every other layer (those keep the transform).
    fn bake_command(
        &self,
        id: LayerId,
        t: Transform,
        interp: Resampler,
    ) -> Option<Box<dyn nvp_core::Command>> {
        let layer = self.doc.layer(id)?;
        let plain = layer.kind == LayerKind::Pixel
            && self.doc.text(id).is_none()
            && self.doc.vector(id).is_none()
            && self.doc.imageframe(id).is_none()
            && self.doc.table(id).is_none()
            && self.doc.warp(id).is_none()
            && layer
                .parent
                .is_none_or(|p| self.doc.effective_transform(p).is_identity());
        if !plain {
            return None;
        }
        let img = self.doc.pixels(id)?;
        let (w, h) = self.doc.canvas_size();
        let pixels =
            nvp_raster::bake_transform_with_in(img, t, w, h, interp, self.doc.blend_space());
        let mask = self
            .doc
            .mask(id)
            .map(|m| nvp_raster::bake_mask_transform(m, t, w, h));
        Some(Box::new(nvp_core::BakeTransform::new(id, pixels, mask)))
    }

    /// Ctrl+T: starts Free Transform, or commits the one that runs.
    pub fn toggle_free_transform(&mut self) {
        let result = if self.free_xf.as_ref().is_some_and(|f| !f.implicit) {
            self.commit_free_transform()
        } else {
            self.begin_free_transform(None)
        };
        if let Err(e) = result {
            self.message = Some(e);
        }
    }

    /// Transforms `target` by numbers in one go (one undo step).
    pub fn free_transform_by(
        &mut self,
        target: Option<XfTarget>,
        spec: FreeSpec,
    ) -> Result<(), String> {
        self.free_transform_open(target, spec)?;
        self.commit_free_transform()
    }

    /// Starts Free Transform on `target` and sets it to the numbers of `spec`, but leaves the
    /// session open (frame or warp grid on the canvas, live preview) for a person to finish
    /// with Enter or cancel with Esc. Nothing is recorded until then.
    pub fn free_transform_open(
        &mut self,
        target: Option<XfTarget>,
        spec: FreeSpec,
    ) -> Result<(), String> {
        self.begin_free_transform(target)?;
        let Some(fx) = self.free_xf.as_mut() else {
            return Err("Free Transform could not start".into());
        };
        if let Some(i) = spec.interp {
            fx.interp = i;
        }
        fx.resample = spec.resample;
        let pivot = match spec.pivot {
            Some(p) => {
                let Some(inv) = fx.base.inverse() else {
                    self.cancel_free_transform();
                    return Err("The layer has collapsed to nothing".into());
                };
                fx.pivot = inv.apply(p);
                p
            }
            None => {
                fx.pivot = xfbox::anchor_point(fx.rect, spec.anchor.0, spec.anchor.1);
                fx.base.apply(fx.pivot)
            }
        };
        let Some(t) = spec.about(pivot) else {
            self.cancel_free_transform();
            return Err("Those numbers do not make a usable transform".into());
        };
        self.set_free_transform(t);
        if spec.mode != XfMode::Free {
            let mut step = self.set_free_mode(spec.mode);
            if step.is_ok()
                && let Some(c) = spec.corners
            {
                step = self.set_free_corners(c);
            }
            if step.is_ok()
                && let Some(w) = spec.warp
            {
                step = self.set_free_warp(w);
            }
            if step.is_ok()
                && let Some(m) = spec.mesh
            {
                step = self.set_free_mesh(m);
            }
            if let Err(e) = step {
                self.cancel_free_transform();
                return Err(e);
            }
        }
        Ok(())
    }

    /// Ctrl+Shift+T: repeats the last committed Free Transform on what is selected now (the
    /// selection outline if the last one was the selection, else the selected layers), about
    /// the same place of the new box. One undo step.
    pub fn transform_again(&mut self) -> Result<(), String> {
        let last = self
            .last_xf
            .ok_or("Nothing to repeat: commit a Free Transform first")?;
        self.settle();
        let target = if last.selection {
            XfTarget::Selection
        } else {
            XfTarget::Layers(self.movable_selection())
        };
        self.begin_free_transform(Some(target))?;
        let Some(fx) = self.free_xf.as_mut() else {
            return Err("Free Transform could not start".into());
        };
        fx.pivot = (
            fx.rect.x0 + last.pivot_frac.0 * fx.rect.width(),
            fx.rect.y0 + last.pivot_frac.1 * fx.rect.height(),
        );
        let p = fx.base.apply(fx.pivot);
        self.set_free_transform(last.about(p));
        self.commit_free_transform()
    }

    /// Puts the frame back where it started (in the mode it is in).
    pub fn reset_free_transform(&mut self) {
        let Some(fx) = self.free_xf.as_mut() else {
            return;
        };
        fx.now = Transform::IDENTITY;
        fx.corners = xfbox::corners(fx.rect, fx.base);
        if fx.mode == XfMode::Warp {
            fx.warp = WarpSpec::default();
            let (c, r) = fx.mesh_size;
            fx.mesh = fx.flat_mesh(c, r);
        }
        self.show_free_transform();
    }

    /// Moves the session's frame by whole canvas pixels (arrow keys).
    pub fn nudge_free_transform(&mut self, dx: f32, dy: f32) {
        if let Some(fx) = self.free_xf.as_mut()
            && fx.mode != XfMode::Free
        {
            fx.corners = fx.corners.map(|p| (p.0 + dx, p.1 + dy));
            if let Some(m) = fx.mesh.as_mut() {
                m.points.iter_mut().for_each(|p| *p = (p.0 + dx, p.1 + dy));
            }
            self.show_free_transform();
            return;
        }
        if let Some(fx) = self.free_xf.as_ref() {
            let now = fx.now.then(Transform::translate(dx, dy));
            self.set_free_transform(now);
        }
    }
}

// ------------------------------------------------------------------- Move tool helpers

/// The box around the Move tool's selected layers (several): canvas bounds, identity map.
pub fn selection_frame(app: &mut Ui) -> Option<(Rect, Transform)> {
    let ids = app.movable_selection();
    if ids.len() < 2 {
        return None;
    }
    app.layers_box(&ids)
}

/// Starts an implicit Free Transform on the selected layers with a drag of `handle` from
/// canvas point `grab` (the Move tool's handles of a multi-layer box).
pub fn start_implicit_drag(app: &mut Ui, handle: Handle, grab: Pt) {
    let ids = app.movable_selection();
    if let Err(e) = app.begin_free_transform(Some(XfTarget::Layers(ids))) {
        app.message = Some(e);
        return;
    }
    if let Some(fx) = app.free_xf.as_mut() {
        fx.implicit = true;
        fx.drag = Some(Drag {
            handle,
            m0: fx.matrix(),
            grab,
            snap: None,
            c0: fx.corners,
            mesh0: None,
        });
    }
}

// ------------------------------------------------------------------------- pointer input

/// Which part of the frame a press at screen position `pos` grabs (`None` = nothing).
fn grab_at(fx: &FreeXf, xf: Xf, pos: egui::Pos2, mods: Mods) -> Option<Handle> {
    let dist = |p: Pt| xf.to_screen(p.0, p.1).distance(pos);
    let p = xf.to_doc(pos);
    match fx.mode {
        XfMode::Free => {
            let m = fx.matrix();
            // A pivot still in the middle of the frame takes a press only with Ctrl held:
            // a plain drag that starts in the middle moves the frame, as it does everywhere
            // else inside it. A pivot that was placed elsewhere is grabbed by a plain press.
            let centred = {
                let c = fx.rect.center();
                (fx.pivot.0 - c.0).abs() < 1e-6 && (fx.pivot.1 - c.1).abs() < 1e-6
            };
            if dist(m.apply(fx.pivot)) <= 8.0 && (!centred || mods.ctrl) {
                return Some(Handle::Pivot);
            }
            Some(match xfbox::hit_mods(fx.rect, m, pos, &xf, mods) {
                Some(h) => h,
                None if xfbox::inside(fx.rect, m, p) => Handle::Move,
                // Anywhere outside the box turns it.
                None => Handle::Rotate,
            })
        }
        XfMode::Distort | XfMode::Perspective => {
            xfbox::quad_hit(fx.corners, p, dist, fx.mode == XfMode::Perspective, mods)
        }
        XfMode::Warp => {
            let mesh = fx.mesh.as_ref()?;
            let near = mesh
                .points
                .iter()
                .enumerate()
                .map(|(i, q)| (i, dist(*q)))
                .filter(|(_, d)| *d <= xfbox::HANDLE_RADIUS + 3.0)
                .min_by(|a, b| a.1.total_cmp(&b.1));
            match near {
                Some((i, _)) => Some(Handle::MeshPoint(i)),
                None => xfbox::inside_quad(mesh.outer(), p).then_some(Handle::Move),
            }
        }
    }
}

/// Pointer input while Free Transform runs. Returns true while it is active (the tools get no
/// pointer input then).
pub fn input(response: &Response, ui: &egui::Ui, app: &mut Ui, xf: Xf) -> bool {
    if app.free_xf.is_none() {
        return false;
    }
    let active = handle_pointer(response, ui, app, xf);
    rotate_hint(response, ui, app, xf);
    active
}

/// The turn cursor while the pointer rests where a press would turn the free frame (outside it,
/// or on the knob), and the angle while a turn runs (`xfbox::RotateHint`). The system cursor is
/// hidden meanwhile.
fn rotate_hint(response: &Response, ui: &egui::Ui, app: &mut Ui, xf: Xf) {
    let Some(fx) = app.free_xf.as_ref() else {
        return;
    };
    let Some(pos) = ui.input(|i| i.pointer.hover_pos()) else {
        return;
    };
    if fx.mode != XfMode::Free {
        return;
    }
    let turning = match &fx.drag {
        Some(d) => d.handle == Handle::Rotate,
        None => {
            let modifiers = ui.input(|i| i.modifiers);
            let mods = Mods {
                shift: modifiers.shift,
                alt: modifiers.alt,
                ctrl: modifiers.command,
            };
            response.hovered() && grab_at(fx, xf, pos, mods) == Some(Handle::Rotate)
        }
    };
    if !turning {
        return;
    }
    let c = xfbox::corners(fx.rect, fx.matrix()).map(|p| xf.to_screen(p.0, p.1));
    let angle = fx.drag.is_some().then(|| fx.parts().rot);
    ui.ctx().set_cursor_icon(egui::CursorIcon::None);
    app.rotate_hint = Some(xfbox::RotateHint::new(pos, c, angle));
}

fn handle_pointer(response: &Response, ui: &egui::Ui, app: &mut Ui, xf: Xf) -> bool {
    let modifiers = ui.input(|i| i.modifiers);
    let mods = Mods {
        shift: modifiers.shift,
        alt: modifiers.alt,
        ctrl: modifiers.command,
    };
    let down = ui.input(|i| i.pointer.primary_down());
    let pointer = ui.input(|i| i.pointer.interact_pos());

    // A double-click inside the frame commits.
    if response.double_clicked_by(PointerButton::Primary)
        && let Some(fx) = app.free_xf.as_ref()
        && fx.drag.is_none()
        && let Some(pos) = pointer
        && inside_frame(fx, xf.to_doc(pos))
    {
        if let Err(e) = app.commit_free_transform() {
            app.message = Some(e);
        }
        return true;
    }

    if response.drag_started_by(PointerButton::Primary)
        && app.free_xf.as_ref().is_some_and(|f| f.drag.is_none())
        && let Some(origin) = ui.input(|i| i.pointer.press_origin())
    {
        let grabbed = app
            .free_xf
            .as_ref()
            .and_then(|fx| grab_at(fx, xf, origin, mods));
        // Ctrl + a corner of the free frame distorts, Ctrl+Alt+Shift + a corner is
        // perspective: the session switches mode first.
        let switch = match (app.free_xf.as_ref().map(|f| f.mode), grabbed) {
            (Some(XfMode::Free), Some(Handle::Distort { .. })) => Some(XfMode::Distort),
            (Some(XfMode::Free), Some(Handle::Perspective { .. })) => Some(XfMode::Perspective),
            _ => None,
        };
        let mut grabbed = grabbed;
        if let Some(mode) = switch
            && let Err(e) = app.set_free_mode(mode)
        {
            app.message = Some(e);
            grabbed = None;
        }
        if let (Some(handle), Some(fx)) = (grabbed, app.free_xf.as_ref()) {
            let m0 = fx.matrix();
            let ids = match &fx.target {
                XfTarget::Layers(ids) => ids.clone(),
                XfTarget::Selection => Vec::new(),
            };
            let frame_box = fx.rect.transformed_bounds(m0);
            let (c0, mesh0, free) = (fx.corners, fx.mesh.clone(), fx.mode == XfMode::Free);
            let snap = (free
                && matches!(handle, Handle::Move | Handle::Scale { .. })
                && app.settings.aids.snap.on)
                .then(|| (frame_box, app.build_snap_targets(&ids)));
            if let Some(fx) = app.free_xf.as_mut() {
                fx.drag = Some(Drag {
                    handle,
                    m0,
                    grab: xf.to_doc(origin),
                    snap,
                    c0,
                    mesh0,
                });
            }
        }
    }

    let Some(pos) = pointer else {
        return true;
    };
    let mut at = xf.to_doc(pos);
    let mut new_now = None;
    let mut new_corners = None;
    let mut new_mesh = None;
    let mut hits = None;
    if let Some(fx) = app.free_xf.as_mut()
        && let Some(d) = &fx.drag
    {
        if d.handle == Handle::Pivot {
            if let Some(inv) = fx.matrix().inverse() {
                fx.pivot = inv.apply(at);
            }
        } else if fx.mode.is_quad() {
            new_corners = Some(xfbox::quad_drag(d.handle, d.c0, d.grab, at));
        } else if fx.mode == XfMode::Warp {
            if let Some(mut m) = d.mesh0.clone() {
                let (dx, dy) = (at.0 - d.grab.0, at.1 - d.grab.1);
                match d.handle {
                    Handle::MeshPoint(i) => {
                        if let Some(p) = m.points.get_mut(i) {
                            *p = (p.0 + dx, p.1 + dy);
                        }
                        new_mesh = Some((m, None));
                    }
                    Handle::Move => {
                        let (dx, dy) = (dx.round(), dy.round());
                        m.points.iter_mut().for_each(|p| *p = (p.0 + dx, p.1 + dy));
                        new_mesh = Some((m, Some(d.c0.map(|p| (p.0 + dx, p.1 + dy)))));
                    }
                    _ => {}
                }
            }
        } else {
            if let (Some((_, targets)), Handle::Scale { hx, hy }) = (&d.snap, d.handle)
                && !mods.alt
            {
                // A handle snaps to lines (canvas edges and middle, guides, other layers) when
                // the frame is not turned or skewed.
                let tol = crate::snap::TOLERANCE_PX / xf.zoom.max(1e-3);
                let (p, hx_line, hy_line) = xfbox::snap_scale_at(
                    targets,
                    d.m0,
                    fx.rect,
                    (hx, hy),
                    d.grab,
                    at,
                    tol,
                    mods.shift,
                );
                at = p;
                let mut h = crate::snap::Hits::default();
                h.xs.extend(hx_line);
                h.ys.extend(hy_line);
                hits = Some(h);
            } else if let Some((b0, targets)) = &d.snap {
                let (dx, dy) = (at.0 - d.grab.0, at.1 - d.grab.1);
                let moved = Rect {
                    x0: b0.x0 + dx,
                    y0: b0.y0 + dy,
                    x1: b0.x1 + dx,
                    y1: b0.y1 + dy,
                };
                let ((ox, oy), h) =
                    targets.snap_box(moved, crate::snap::TOLERANCE_PX / xf.zoom.max(1e-3));
                at = (at.0 + ox, at.1 + oy);
                hits = Some(h);
            }
            if let (Some(m), Some(inv)) = (
                xfbox::drag(d.handle, fx.rect, d.m0, fx.pivot, d.grab, at, mods),
                fx.base.inverse(),
            ) {
                new_now = Some(inv.then(m));
            }
        }
    }
    if let Some(h) = hits {
        app.snap_hits.xs.extend(h.xs);
        app.snap_hits.ys.extend(h.ys);
    }
    if let Some(now) = new_now {
        app.set_free_transform(now);
    }
    if let Some(c) = new_corners
        && app.free_xf.as_ref().is_some_and(|f| f.corners != c)
    {
        // A corner pulled over another side would fold the picture: that position is skipped.
        let _ = app.set_free_corners(c);
    }
    if let Some((m, corners)) = new_mesh
        && let Some(fx) = app.free_xf.as_mut()
        && fx.mesh.as_ref() != Some(&m)
    {
        if let Some(c) = corners {
            fx.corners = c;
        } else {
            fx.warp.preset = WarpPreset::Custom;
        }
        fx.mesh = Some(m);
        app.show_free_transform();
    }
    if !down
        && let Some(fx) = app.free_xf.as_mut()
        && fx.drag.take().is_some()
    {
        if fx.implicit {
            if let Err(e) = app.commit_free_transform() {
                app.message = Some(e);
            }
        } else if fx.mode != XfMode::Free {
            // Drawn again at full quality now that the drag is over.
            app.show_free_transform();
        }
    }
    true
}

/// Whether canvas point `p` is inside the session's frame.
fn inside_frame(fx: &FreeXf, p: Pt) -> bool {
    match fx.mode {
        XfMode::Free => xfbox::inside(fx.rect, fx.matrix(), p),
        XfMode::Distort | XfMode::Perspective => xfbox::inside_quad(fx.corners, p),
        XfMode::Warp => fx
            .mesh
            .as_ref()
            .is_some_and(|m| xfbox::inside_quad(m.outer(), p)),
    }
}

// --------------------------------------------------------------------------------- keys

/// Enter commits, Esc cancels and the arrow keys nudge (Shift = 10 px) while Free Transform
/// runs. Returns true when it did something. Call only when no text field has the keyboard.
pub fn keys(ctx: &egui::Context, app: &mut Ui) -> bool {
    if app.free_xf.as_ref().is_none_or(|f| f.implicit) {
        return false;
    }
    if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter)) {
        if let Err(e) = app.commit_free_transform() {
            app.message = Some(e);
        }
        return true;
    }
    if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
        app.cancel_free_transform();
        return true;
    }
    let step = |key: Key| -> f32 {
        if ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, key)) {
            10.0
        } else if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, key)) {
            1.0
        } else {
            0.0
        }
    };
    let dx = step(Key::ArrowRight) - step(Key::ArrowLeft);
    let dy = step(Key::ArrowDown) - step(Key::ArrowUp);
    if dx != 0.0 || dy != 0.0 {
        app.nudge_free_transform(dx, dy);
        return true;
    }
    false
}

// -------------------------------------------------------------------------------- drawing

/// The frame, its handles and the pivot of the running session.
pub fn draw(painter: &egui::Painter, app: &Ui, xf: Xf) {
    let Some(fx) = &app.free_xf else {
        return;
    };
    match fx.mode {
        XfMode::Free => {}
        XfMode::Distort | XfMode::Perspective => {
            let c = fx.corners.map(|p| xf.to_screen(p.0, p.1));
            xfbox::draw_frame(painter, c, true, 1.5);
            return;
        }
        XfMode::Warp => {
            if let Some(mesh) = &fx.mesh {
                draw_mesh(painter, mesh, xf);
            }
            return;
        }
    }
    let m = fx.matrix();
    let c = xfbox::corners(fx.rect, m).map(|p| xf.to_screen(p.0, p.1));
    xfbox::draw_frame(painter, c, true, 1.5);
    xfbox::draw_knob(painter, c);
    if !fx.implicit {
        let p = m.apply(fx.pivot);
        xfbox::draw_pivot(painter, xf.to_screen(p.0, p.1));
    }
}

/// The lines of a warp grid along the smooth surface, and its points.
fn draw_mesh(painter: &egui::Painter, mesh: &XfMesh, xf: Xf) {
    const STEPS: u32 = 10;
    let line = |pts: Vec<egui::Pos2>| {
        painter.add(egui::Shape::line(
            pts.clone(),
            egui::Stroke::new(3.0, egui::Color32::from_black_alpha(140)),
        ));
        painter.add(egui::Shape::line(
            pts,
            egui::Stroke::new(1.2, xfbox::ACCENT),
        ));
    };
    let screen = |p: Pt| xf.to_screen(p.0, p.1);
    for j in 0..mesh.rows {
        line(
            (0..=(mesh.cols - 1) * STEPS)
                .map(|k| screen(mesh.eval(k as f32 / STEPS as f32, j as f32)))
                .collect(),
        );
    }
    for i in 0..mesh.cols {
        line(
            (0..=(mesh.rows - 1) * STEPS)
                .map(|k| screen(mesh.eval(i as f32, k as f32 / STEPS as f32)))
                .collect(),
        );
    }
    for p in &mesh.points {
        painter.circle(
            screen(*p),
            4.5,
            egui::Color32::WHITE,
            egui::Stroke::new(1.2, xfbox::ACCENT),
        );
    }
}

/// The selection outline as the session would leave it. Returns true when it drew it (then
/// the normal outline is not drawn).
pub fn draw_selection(painter: &egui::Painter, app: &Ui, xf: Xf) -> bool {
    let Some(fx) = &app.free_xf else {
        return false;
    };
    let Some((_, segs)) = &fx.sel else {
        return false;
    };
    let white = egui::Stroke::new(1.0, egui::Color32::WHITE);
    let dark = egui::Stroke::new(1.0, egui::Color32::BLACK);
    let dashed = segs.len() <= 20_000;
    let map = (fx.mode != XfMode::Free).then(|| fx.canvas_map()).flatten();
    let through = |p: Pt| match &map {
        Some(m) => {
            let q = m.apply((f64::from(p.0), f64::from(p.1)));
            (q.0 as f32, q.1 as f32)
        }
        None => fx.now.apply(p),
    };
    for s in segs {
        let (a, b) = (through((s[0], s[1])), through((s[2], s[3])));
        let (a, b) = (xf.to_screen(a.0, a.1), xf.to_screen(b.0, b.1));
        painter.line_segment([a, b], white);
        if dashed {
            painter.extend(egui::Shape::dashed_line(&[a, b], dark, 4.0, 4.0));
        }
    }
    true
}

// --------------------------------------------------------------------- options bar, panel

const ANCHOR_NAMES: [[&str; 3]; 3] = [
    ["top left", "top", "top right"],
    ["left", "centre", "right"],
    ["bottom left", "bottom", "bottom right"],
];

/// The 3x3 reference-point grid: a click puts the pivot there.
fn reference_grid(ui: &mut egui::Ui, app: &mut Ui, salt: &str) {
    let Some(fx) = app.free_xf.as_ref() else {
        return;
    };
    let current = xfbox::anchor_of(fx.rect, fx.pivot);
    let mut picked = None;
    // Nine small painted cells in a square no taller than one row of controls, so the options
    // bar does not grow by the grid (it used to add two rows of height in Free mode).
    const CELL: f32 = 6.0;
    const GAP: f32 = 1.0;
    let side = 3.0 * CELL + 2.0 * GAP;
    let (outer, _) = ui.allocate_exact_size(egui::vec2(side, side), egui::Sense::hover());
    let t = crate::theme::tokens();
    for iy in -1i8..=1 {
        for ix in -1i8..=1 {
            let on = current == Some((ix, iy));
            let name = format!(
                "Reference point {}",
                ANCHOR_NAMES[(iy + 1) as usize][(ix + 1) as usize]
            );
            let min = outer.min
                + egui::vec2(
                    f32::from(ix + 1) * (CELL + GAP),
                    f32::from(iy + 1) * (CELL + GAP),
                );
            let cell = egui::Rect::from_min_size(min, egui::vec2(CELL, CELL));
            let id = ui.id().with(("free_xf_ref", salt, ix, iy));
            let r = ui.interact(cell, id, egui::Sense::click());
            let fill = if on {
                t.accent
            } else if r.hovered() {
                t.hover
            } else {
                t.raised
            };
            ui.painter().rect_filled(cell, 1.0, fill);
            ui.painter().rect_stroke(
                cell,
                1.0,
                egui::Stroke::new(1.0, t.hairline),
                egui::StrokeKind::Inside,
            );
            let r = crate::theme::named(r.on_hover_text(&name), &name);
            if r.clicked() {
                picked = Some((ix, iy));
            }
        }
    }
    if let Some((ix, iy)) = picked {
        app.set_free_anchor(ix, iy);
    }
}

/// The number fields of the session side by side (options bar; the Transform panel has
/// `number_pairs`).
fn number_fields(ui: &mut egui::Ui, app: &mut Ui) {
    let Some(fx) = app.free_xf.as_ref() else {
        return;
    };
    let before = fx.parts();
    let mut p = before;
    let mut keep = fx.keep_ratio;
    let (cw, ch) = app.doc.canvas_size();
    let lim = cw.max(ch) as f32 * 8.0;
    let mut changed = [false; 6];
    let mut field = |ui: &mut egui::Ui,
                     label: &str,
                     v: &mut f32,
                     range: std::ops::RangeInclusive<f32>,
                     suffix: &str,
                     i: usize| {
        ui.label(label);
        let r = ui
            .add_field(
                egui::DragValue::new(v)
                    .range(range)
                    .speed(0.5)
                    .max_decimals(2)
                    .suffix(suffix),
            )
            .named(label);
        changed[i] = r.changed();
    };
    field(ui, "X", &mut p.x, -lim..=lim, " px", 0);
    field(ui, "Y", &mut p.y, -lim..=lim, " px", 1);
    field(ui, "Width", &mut p.w, -lim..=lim, " px", 2);
    field(ui, "Height", &mut p.h, -lim..=lim, " px", 3);
    field(ui, "Rotation", &mut p.rot, -360.0..=360.0, " deg", 4);
    field(ui, "Skew", &mut p.skew, -85.0..=85.0, " deg", 5);
    let r = ui
        .checkbox(&mut keep, "Keep ratio")
        .on_hover_text("Width and height change together");
    if r.changed()
        && let Some(fx) = app.free_xf.as_mut()
    {
        fx.keep_ratio = keep;
    }
    if keep && before.w.abs() > 1e-6 && before.h.abs() > 1e-6 {
        if changed[2] {
            p.h = before.h * p.w / before.w;
        } else if changed[3] {
            p.w = before.w * p.h / before.h;
        }
    }
    if changed.iter().any(|&c| c) && p.w.abs() >= 0.5 && p.h.abs() >= 0.5 {
        app.set_free_parts(p);
    }
}

/// Interpolation, "Resample pixels" and the Commit / Cancel / Reset buttons.
fn finish_controls(ui: &mut egui::Ui, app: &mut Ui) {
    let Some(fx) = app.free_xf.as_mut() else {
        return;
    };
    let layers = matches!(fx.target, XfTarget::Layers(_));
    ui.label("Interpolation");
    interp_combo(ui, &mut fx.interp);
    if layers && fx.mode == XfMode::Free {
        resample_box(ui, &mut fx.resample);
    }
    finish_buttons(ui, app);
}

/// The interpolation drop-down.
fn interp_combo(ui: &mut egui::Ui, interp: &mut Resampler) {
    egui::ComboBox::from_id_salt("free_xf_interp")
        .selected_text(interp.label())
        .show_ui(ui, |ui| {
            for r in Resampler::ALL {
                ui.selectable_value(interp, r, r.label());
            }
        })
        .response
        .named("Interpolation")
        .on_hover_text("Interpolation");
}

/// "Resample pixels".
fn resample_box(ui: &mut egui::Ui, resample: &mut bool) {
    ui.checkbox(resample, "Resample pixels").on_hover_text(
        "Bake plain pixel layers into new pixels with this interpolation when \
         committing (otherwise the transform is kept and can be changed later)",
    );
}

/// Reset, Commit and Cancel.
fn finish_buttons(ui: &mut egui::Ui, app: &mut Ui) {
    if ui.button("Reset").clicked() {
        app.reset_free_transform();
    }
    if ui.button("Commit").on_hover_text("Enter").clicked()
        && let Err(e) = app.commit_free_transform()
    {
        app.message = Some(e);
    }
    if ui.button("Cancel").on_hover_text("Esc").clicked() {
        app.cancel_free_transform();
    }
}

/// The options bar while Free Transform runs.
pub fn options(ui: &mut egui::Ui, app: &mut Ui) {
    let what = match app.free_xf.as_ref().map(|f| &f.target) {
        Some(XfTarget::Selection) => "Free Transform: selection",
        Some(XfTarget::Layers(ids)) if ids.len() > 1 => "Free Transform: layers",
        _ => "Free Transform",
    };
    ui.label(what);
    ui.separator();
    mode_controls(ui, app, "bar");
    ui.separator();
    let mode = app.free_xf.as_ref().map_or(XfMode::Free, |f| f.mode);
    if mode == XfMode::Free {
        reference_grid(ui, app, "bar");
        number_fields(ui, app);
        ui.separator();
    }
    finish_controls(ui, app);
    // The keys are a tooltip: as text they wrapped the bar into an extra row or two.
    ui.weak("Keys").on_hover_text(match mode {
        XfMode::Free => {
            "Ctrl+side: skew · Ctrl+corner: distort · Ctrl+Alt+Shift+corner: perspective · \
             Alt: about the pivot · Shift: free / 15° · Enter · Esc"
        }
        XfMode::Distort => "Drag a corner or a side · inside moves · Enter · Esc",
        XfMode::Perspective => {
            "Drag a corner: the other corner of that side follows · Ctrl: one corner · Enter · Esc"
        }
        XfMode::Warp => "Pick a preset or drag the grid's points · inside moves · Enter · Esc",
    });
}

/// The mode switch and, in Warp mode, the preset, its numbers and the grid size.
fn mode_controls(ui: &mut egui::Ui, app: &mut Ui, salt: &str) {
    ui.label("Mode");
    mode_switch(ui, app);
    warp_controls(ui, app, salt);
}

/// The four modes as selectable labels.
fn mode_switch(ui: &mut egui::Ui, app: &mut Ui) {
    let Some(fx) = app.free_xf.as_ref() else {
        return;
    };
    let current = fx.mode;
    let mut picked = None;
    for m in XfMode::ALL {
        let name = format!("Mode {}", m.label());
        if ui
            .selectable_label(current == m, m.label())
            .on_hover_text(match m {
                XfMode::Free => "Move, scale, turn and skew",
                XfMode::Distort => "Move each corner freely",
                XfMode::Perspective => "Corners move in pairs, as seen at an angle",
                XfMode::Warp => "Bend with a smooth grid or a preset",
            })
            .named(&name)
            .clicked()
            && m != current
        {
            picked = Some(m);
        }
    }
    if let Some(m) = picked
        && let Err(e) = app.set_free_mode(m)
    {
        app.message = Some(e);
    }
}

/// In Warp mode: the preset, its numbers and the grid size.
fn warp_controls(ui: &mut egui::Ui, app: &mut Ui, salt: &str) {
    let Some(fx) = app.free_xf.as_ref() else {
        return;
    };
    if fx.mode != XfMode::Warp {
        return;
    }
    let mut spec = fx.warp;
    let before = spec;
    ui.label("Preset");
    egui::ComboBox::from_id_salt(("free_xf_preset", salt))
        .selected_text(spec.preset.label())
        .show_ui(ui, |ui| {
            for p in WarpPreset::ALL {
                ui.selectable_value(&mut spec.preset, p, p.label());
            }
        })
        .response
        .named("Warp preset");
    let custom = spec.preset == WarpPreset::Custom;
    let pct = |ui: &mut egui::Ui, label: &str, v: &mut f32| {
        ui.label(label);
        let mut p = *v * 100.0;
        if ui
            .add_field_enabled(
                !custom,
                egui::DragValue::new(&mut p)
                    .range(-100.0..=100.0)
                    .speed(1.0)
                    .max_decimals(0)
                    .suffix(" %"),
            )
            .named(label)
            .changed()
        {
            *v = p / 100.0;
        }
    };
    pct(ui, "Bend", &mut spec.bend);
    pct(ui, "Horizontal", &mut spec.h);
    pct(ui, "Vertical", &mut spec.v);
    if spec != before
        && let Err(e) = app.set_free_warp(spec)
    {
        app.message = Some(e);
    }
    if custom && let Some(m) = app.free_xf.as_ref().and_then(|f| f.mesh.as_ref()) {
        let (cols, rows) = (m.cols, m.rows);
        let (mut c, mut r) = (cols, rows);
        ui.label("Columns");
        ui.add_field(egui::DragValue::new(&mut c).range(nvp_core::MIN_MESH..=nvp_core::MAX_MESH))
            .named("Columns");
        ui.label("Rows");
        ui.add_field(egui::DragValue::new(&mut r).range(nvp_core::MIN_MESH..=nvp_core::MAX_MESH))
            .named("Rows");
        if (c, r) != (cols, rows) {
            app.mesh_size = (c, r);
            app.resize_free_mesh(c, r);
        }
    }
}

/// The Transform panel while Free Transform runs: the same numbers as the options bar, laid
/// out like the Transform panel (two numbers to a row), so the group keeps its height.
pub fn panel(ui: &mut egui::Ui, app: &mut Ui) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        ui.spacing_mut().button_padding = egui::vec2(7.0, 4.0);
        mode_switch(ui, app);
    });
    let mode = app.free_xf.as_ref().map_or(XfMode::Free, |f| f.mode);
    if mode == XfMode::Warp {
        ui.horizontal_wrapped(|ui| warp_controls(ui, app, "panel"));
    }
    if mode == XfMode::Free {
        number_pairs(ui, app);
    } else if let Some(fx) = app.free_xf.as_mut() {
        ui.horizontal(|ui| {
            ui.label("Interpolation");
            interp_combo(ui, &mut fx.interp);
        });
    }
    let Some(fx) = app.free_xf.as_mut() else {
        return;
    };
    let layers = matches!(fx.target, XfTarget::Layers(_));
    if layers && fx.mode == XfMode::Free {
        resample_box(ui, &mut fx.resample);
    }
    ui.horizontal(|ui| finish_buttons(ui, app));
}

/// The numbers of the session as three rows of two (X Y, W H, angle and skew), then the
/// reference point and "Keep ratio" (Transform panel).
fn number_pairs(ui: &mut egui::Ui, app: &mut Ui) {
    let Some(fx) = app.free_xf.as_ref() else {
        return;
    };
    let before = fx.parts();
    let mut p = before;
    let mut keep = fx.keep_ratio;
    let (cw, ch) = app.doc.canvas_size();
    let lim = cw.max(ch) as f32 * 8.0;
    let mut changed = [false; 6];
    let w = crate::panels::pair_width(ui);
    fn number<'a>(
        v: &'a mut f32,
        range: std::ops::RangeInclusive<f32>,
        suffix: &str,
    ) -> egui::DragValue<'a> {
        egui::DragValue::new(v)
            .range(range)
            .speed(0.5)
            .max_decimals(2)
            .suffix(suffix)
    }
    let rows: [[(&str, &str, usize); 2]; 3] = [
        [("X", "X", 0), ("Y", "Y", 1)],
        [("W", "Width", 2), ("H", "Height", 3)],
        [("R", "Rotation", 4), ("S", "Skew", 5)],
    ];
    // The numbers of a session (decimals and units) can be wider than the field: when two of
    // them do not fit the dock's width side by side, each gets its own row.
    let font = egui::TextStyle::Body.resolve(ui.style());
    let widest = [
        (p.x, " px"),
        (p.y, " px"),
        (p.w, " px"),
        (p.h, " px"),
        (p.rot, "°"),
        (p.skew, "°"),
    ]
    .into_iter()
    .map(|(v, unit)| {
        let text = format!("{v:.2}{unit}");
        ui.fonts_mut(|f| {
            f.layout_no_wrap(text, font.clone(), egui::Color32::WHITE)
                .size()
                .x
        })
    })
    .fold(0.0f32, f32::max);
    let field = w.max(widest + 2.0 * ui.spacing().button_padding.x + 4.0);
    let gap = ui.spacing().item_spacing.x;
    let stacked =
        2.0 * (crate::panels::TRANSFORM_LABEL + field) + 4.0 + 3.0 * gap > ui.available_width();
    for row in rows {
        let row: Vec<_> = if stacked {
            row.iter().map(|c| vec![*c]).collect()
        } else {
            vec![row.to_vec()]
        };
        for line in row {
            ui.horizontal(|ui| {
                for (n, (label, name, i)) in line.into_iter().enumerate() {
                    if n == 1 {
                        ui.add_space(4.0);
                    }
                    let value = match i {
                        0 => number(&mut p.x, -lim..=lim, " px"),
                        1 => number(&mut p.y, -lim..=lim, " px"),
                        2 => number(&mut p.w, -lim..=lim, " px"),
                        3 => number(&mut p.h, -lim..=lim, " px"),
                        4 => number(&mut p.rot, -360.0..=360.0, "°"),
                        _ => number(&mut p.skew, -85.0..=85.0, "°"),
                    };
                    let r =
                        crate::panels::pair_field(ui, (label, name), w, value).on_hover_text(name);
                    changed[i] = r.changed();
                }
            });
        }
    }
    // The reference point (each cell says so in its tooltip), "Keep ratio" and the
    // interpolation on one row.
    let mut anchor = false;
    ui.horizontal(|ui| {
        reference_grid(ui, app, "panel");
        ui.add_space(4.0);
        anchor = ui
            .checkbox(&mut keep, "Keep ratio")
            .on_hover_text("Width and height change together")
            .changed();
        if let Some(fx) = app.free_xf.as_mut() {
            interp_combo(ui, &mut fx.interp);
        }
    });
    if anchor && let Some(fx) = app.free_xf.as_mut() {
        fx.keep_ratio = keep;
    }
    if keep && before.w.abs() > 1e-6 && before.h.abs() > 1e-6 {
        if changed[2] {
            p.h = before.h * p.w / before.w;
        } else if changed[3] {
            p.w = before.w * p.h / before.h;
        }
    }
    if changed.iter().any(|&c| c) && p.w.abs() >= 0.5 && p.h.abs() >= 0.5 {
        app.set_free_parts(p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_core::{SetSelection, TiledMask};

    fn shape(ui: &mut Ui, x0: f32, y0: f32, x1: f32, y1: f32) -> LayerId {
        ui.add_shape("s", vec![nvp_vector::rectangle(x0, y0, x1, y1)]);
        ui.selected.expect("shape")
    }

    fn bounds(ui: &Ui, id: LayerId) -> Rect {
        ui.canvas_bounds(id).expect("bounds")
    }

    fn near(a: f32, b: f32, tol: f32) -> bool {
        (a - b).abs() <= tol
    }

    #[test]
    fn commit_is_one_undo_step_and_shapes_stay_shapes() {
        let mut ui = Ui::new();
        let a = shape(&mut ui, 10.0, 20.0, 50.0, 60.0);
        let steps = ui.history.len();
        ui.begin_free_transform(None).unwrap();
        // Scale 2x about the top-left corner, then move.
        ui.set_free_anchor(-1, -1);
        let p = ui.free_xf.as_ref().unwrap().parts();
        assert!(
            near(p.x, 10.0, 0.5) && near(p.y, 20.0, 0.5) && near(p.w, 40.0, 0.5),
            "{p:?}"
        );
        ui.set_free_parts(Parts {
            w: 80.0,
            h: 80.0,
            x: 30.0,
            ..p
        });
        // Live: the layer shows the change, nothing is recorded yet.
        assert_eq!(ui.history.len(), steps);
        assert!(near(bounds(&ui, a).x1, 110.0, 0.5));
        ui.commit_free_transform().unwrap();
        assert_eq!(ui.history.len(), steps + 1);
        assert!(ui.doc.vector(a).is_some(), "still a shape");
        let b = bounds(&ui, a);
        assert!(near(b.x0, 30.0, 1.0) && near(b.x1, 110.0, 1.0), "{b:?}");
        assert!(near(b.y0, 20.0, 1.0) && near(b.y1, 100.0, 1.0), "{b:?}");
        ui.undo();
        let b = bounds(&ui, a);
        assert!(near(b.x0, 10.0, 0.5) && near(b.x1, 50.0, 0.5), "{b:?}");
    }

    #[test]
    fn a_press_on_the_centred_pivot_moves_the_frame_unless_ctrl_is_held() {
        let mut ui = Ui::new();
        shape(&mut ui, 10.0, 20.0, 50.0, 60.0);
        ui.begin_free_transform(None).unwrap();
        let xf = Xf {
            center: egui::pos2(200.0, 200.0),
            zoom: 4.0,
            rotation: 0.0,
            doc_size: (100.0, 100.0),
        };
        let fx = ui.free_xf.as_ref().unwrap();
        let at = |fx: &FreeXf| {
            let p = fx.matrix().apply(fx.pivot);
            xf.to_screen(p.0, p.1)
        };
        let mid = at(fx);
        let plain = Mods::default();
        assert_eq!(grab_at(fx, xf, mid, plain), Some(Handle::Move));
        let ctrl = Mods {
            ctrl: true,
            ..plain
        };
        assert_eq!(grab_at(fx, xf, mid, ctrl), Some(Handle::Pivot));
        // A pivot put on a corner is taken by a plain press.
        ui.set_free_anchor(-1, -1);
        let fx = ui.free_xf.as_ref().unwrap();
        let corner = at(fx);
        assert_eq!(grab_at(fx, xf, corner, plain), Some(Handle::Pivot));
    }

    #[test]
    fn starting_and_cancelling_leaves_the_document_clean() {
        let mut ui = Ui::new();
        shape(&mut ui, 10.0, 20.0, 50.0, 60.0);
        ui.saved_revision = ui.doc.revision();
        assert!(!ui.is_dirty());
        ui.begin_free_transform(None).unwrap();
        let p = ui.free_xf.as_ref().unwrap().parts();
        ui.set_free_parts(Parts { w: 80.0, ..p });
        ui.cancel_free_transform();
        assert!(!ui.is_dirty(), "cancel must not leave the dirty mark");
        // A document that was already dirty stays dirty.
        ui.doc.set_selection(None);
        let _ = ui.doc.add_layer(None, "x", nvp_core::LayerKind::Pixel);
        assert!(ui.is_dirty());
        ui.begin_free_transform(None).unwrap();
        ui.cancel_free_transform();
        assert!(ui.is_dirty());
    }

    /// The height of the options bar's row after two frames at `width`.
    fn bar_height(ctx: &egui::Context, app: &mut Ui, width: f32) -> f32 {
        let mut h = 0.0;
        for _ in 0..3 {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 400.0),
                )),
                ..Default::default()
            };
            // The room the bar's frame leaves for its row (see app.rs, `bar_frame`), in the
            // program's own style.
            let mut out = ctx.run_ui(raw, |ui| {
                crate::theme::apply(ui.ctx(), crate::theme::Mode::Dark);
                h = ui
                    .allocate_ui(egui::vec2(width, crate::theme::CONTROL), |ui| {
                        crate::menus::options_bar(ui, app)
                    })
                    .inner
                    .y;
            });
            out.textures_delta.clear();
        }
        h
    }

    /// The bar has one fixed height; the Free Transform settings stay on one row of controls
    /// in every mode (they used to wrap and make the bar up to five rows high).
    #[test]
    fn the_free_transform_settings_fit_the_fixed_bar_in_every_mode() {
        let mut app = Ui::new();
        shape(&mut app, 10.0, 20.0, 50.0, 60.0);
        let ctx = egui::Context::default();
        for width in [700.0, 1100.0, 1400.0] {
            let plain = bar_height(&ctx, &mut app, width);
            assert!(plain <= crate::theme::CONTROL + 0.5, "plain {plain}");
            app.begin_free_transform(None).unwrap();
            for m in XfMode::ALL {
                app.set_free_mode(m).unwrap();
                let h = bar_height(&ctx, &mut app, width);
                assert!(h <= crate::theme::CONTROL + 0.5, "{m:?} at {width}: {h}");
            }
            app.commit_free_transform().unwrap();
        }
    }

    #[test]
    fn cancel_restores_every_layer() {
        let mut ui = Ui::new();
        ui.add_layer(LayerKind::Pixel);
        let id = ui.selected.unwrap();
        ui.doc
            .pixels_mut(id)
            .unwrap()
            .fill_rect(5, 5, 20, 10, [255, 0, 0, 255]);
        let before = ui.doc.layer(id).unwrap().transform;
        let steps = ui.history.len();
        ui.begin_free_transform(None).unwrap();
        ui.set_free_transform(Transform::rotate_about(30.0, (10.0, 10.0)));
        assert_ne!(ui.doc.layer(id).unwrap().transform, before, "live preview");
        ui.cancel_free_transform();
        assert_eq!(ui.doc.layer(id).unwrap().transform, before);
        assert_eq!(ui.history.len(), steps);
        assert!(ui.free_xf.is_none());
    }

    #[test]
    fn several_layers_scale_about_one_common_pivot() {
        let mut ui = Ui::new();
        let a = shape(&mut ui, 0.0, 0.0, 20.0, 20.0);
        let b = shape(&mut ui, 80.0, 0.0, 100.0, 20.0);
        ui.select_layers(&[a, b], false);
        let steps = ui.history.len();
        ui.free_transform_by(
            None,
            FreeSpec {
                sx: 2.0,
                sy: 2.0,
                anchor: (-1, -1),
                ..FreeSpec::default()
            },
        )
        .unwrap();
        assert_eq!(ui.history.len(), steps + 1, "one undo step for both");
        // About (0, 0): b moves from 80..100 to 160..200.
        let (ba, bb) = (bounds(&ui, a), bounds(&ui, b));
        assert!(near(ba.x0, 0.0, 1.0) && near(ba.x1, 40.0, 1.0), "{ba:?}");
        assert!(near(bb.x0, 160.0, 1.0) && near(bb.x1, 200.0, 1.0), "{bb:?}");
        ui.undo();
        assert!(near(bounds(&ui, b).x0, 80.0, 0.5));
    }

    #[test]
    fn a_group_is_transformed_by_handing_the_transform_to_its_children() {
        let mut ui = Ui::new();
        let a = shape(&mut ui, 0.0, 0.0, 20.0, 20.0);
        let b = shape(&mut ui, 40.0, 0.0, 60.0, 20.0);
        ui.select_layers(&[a, b], false);
        ui.group_selection();
        let g = ui.selected.unwrap();
        assert_eq!(ui.doc.layer(g).unwrap().kind, LayerKind::Group);
        ui.free_transform_by(
            Some(XfTarget::Layers(vec![g])),
            FreeSpec {
                rot: 90.0,
                ..FreeSpec::default()
            },
        )
        .unwrap();
        // The turn is handed down to the shapes (baked into their paths, so they stay sharp);
        // the group keeps no transform of its own.
        assert!(ui.doc.layer(g).unwrap().transform.is_identity());
        assert!(ui.doc.vector(b).is_some());
        let bb = bounds(&ui, b);
        assert!(near(bb.x1 - bb.x0, 20.0, 1.0));
        assert!(bb.y0 > 15.0, "turned below the middle: {bb:?}");
    }

    #[test]
    fn a_skew_survives_the_round_trip_through_the_document() {
        let mut ui = Ui::new();
        ui.add_layer(LayerKind::Pixel);
        let id = ui.selected.unwrap();
        ui.doc
            .pixels_mut(id)
            .unwrap()
            .fill_rect(10, 10, 40, 20, [0, 0, 255, 255]);
        ui.free_transform_by(
            None,
            FreeSpec {
                skew_x: 30.0,
                ..FreeSpec::default()
            },
        )
        .unwrap();
        let t = ui.doc.layer(id).unwrap().transform;
        let rect = ui.doc.content_rect(id).unwrap();
        let p = xfbox::parts(t, rect, rect.center());
        assert!((p.skew - 30.0).abs() < 1e-2, "{p:?}");
        assert!(
            (p.w - 40.0).abs() < 1e-2 && (p.h - 20.0).abs() < 1e-2,
            "{p:?}"
        );
        // The middle stays where it was.
        assert!((p.x - 30.0).abs() < 1e-3 && (p.y - 20.0).abs() < 1e-3);
    }

    #[test]
    fn resample_bakes_plain_pixel_layers_in_the_same_step() {
        let mut ui = Ui::new();
        ui.add_layer(LayerKind::Pixel);
        let id = ui.selected.unwrap();
        ui.doc
            .pixels_mut(id)
            .unwrap()
            .fill_rect(10, 10, 20, 20, [0, 200, 0, 255]);
        let steps = ui.history.len();
        ui.free_transform_by(
            None,
            FreeSpec {
                dx: 15.5,
                resample: true,
                interp: Some(Resampler::Bicubic),
                ..FreeSpec::default()
            },
        )
        .unwrap();
        assert_eq!(ui.history.len(), steps + 1);
        assert!(ui.doc.layer(id).unwrap().transform.is_identity(), "baked");
        let r = ui.doc.content_rect(id).unwrap();
        assert!(near(r.x0, 25.0, 1.0), "{r:?}");
    }

    #[test]
    fn the_selection_outline_is_a_target_too() {
        let mut ui = Ui::new();
        let (w, h) = ui.doc.canvas_size();
        ui.exec(SetSelection::new(
            "t",
            Some(TiledMask::rect(w, h, 40, 40, 100, 80)),
        ));
        ui.tool = Tool::Marquee;
        assert_eq!(ui.free_transform_target(), XfTarget::Selection);
        let steps = ui.history.len();
        ui.begin_free_transform(None).unwrap();
        ui.nudge_free_transform(10.0, 5.0);
        // Live: the mask itself has not changed yet.
        assert_eq!(
            ui.doc.selection().unwrap().bounds(),
            Some((40, 40, 100, 80))
        );
        ui.commit_free_transform().unwrap();
        assert_eq!(ui.history.len(), steps + 1);
        assert_eq!(
            ui.doc.selection().unwrap().bounds(),
            Some((50, 45, 110, 85))
        );
        // Transform Again repeats it on the selection.
        ui.transform_again().unwrap();
        assert_eq!(
            ui.doc.selection().unwrap().bounds(),
            Some((60, 50, 120, 90))
        );
        assert_eq!(ui.history.len(), steps + 2);
    }

    #[test]
    fn transform_again_repeats_about_the_same_place_of_the_new_box() {
        let mut ui = Ui::new();
        let a = shape(&mut ui, 0.0, 0.0, 40.0, 20.0);
        assert!(ui.transform_again().is_err(), "nothing to repeat yet");
        ui.free_transform_by(
            None,
            FreeSpec {
                rot: 15.0,
                dx: 10.0,
                ..FreeSpec::default()
            },
        )
        .unwrap();
        let once = ui.doc.vector(a).unwrap().clone();
        let c1 = bounds(&ui, a).center();
        ui.transform_again().unwrap();
        let c2 = bounds(&ui, a).center();
        // The middle moves another 10 px to the right; the shape turned another 15 degrees.
        assert!(
            near(c2.0 - c1.0, 10.0, 1.0) && near(c2.1, c1.1, 1.0),
            "{c1:?} {c2:?}"
        );
        assert_ne!(ui.doc.vector(a).unwrap(), &once);
    }

    #[test]
    fn locked_and_empty_selections_are_refused() {
        let mut ui = Ui::new();
        assert!(
            ui.begin_free_transform(Some(XfTarget::Layers(vec![])))
                .is_err()
        );
        assert!(ui.begin_free_transform(Some(XfTarget::Selection)).is_err());
        let a = shape(&mut ui, 0.0, 0.0, 10.0, 10.0);
        ui.doc.layer_mut(a).unwrap().locked = true;
        assert!(ui.begin_free_transform(None).is_err());
        assert!(ui.free_xf.is_none());
    }

    #[test]
    fn enter_commits_escape_cancels_and_arrows_nudge() {
        let mut ui = Ui::new();
        let a = shape(&mut ui, 10.0, 10.0, 30.0, 30.0);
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
            let mut out = ctx.run_ui(input, |u| {
                keys(u.ctx(), ui);
            });
            out.textures_delta.clear();
        };
        let steps = ui.history.len();
        ui.begin_free_transform(None).unwrap();
        press(&ctx, &mut ui, Key::ArrowRight);
        assert!(near(bounds(&ui, a).x0, 11.0, 0.5));
        press(&ctx, &mut ui, Key::Escape);
        assert!(ui.free_xf.is_none());
        assert!(near(bounds(&ui, a).x0, 10.0, 0.5));
        assert_eq!(ui.history.len(), steps);
        ui.begin_free_transform(None).unwrap();
        press(&ctx, &mut ui, Key::ArrowDown);
        press(&ctx, &mut ui, Key::Enter);
        assert!(ui.free_xf.is_none());
        assert_eq!(ui.history.len(), steps + 1);
        assert!(near(bounds(&ui, a).y0, 11.0, 0.5));
    }

    #[test]
    fn ctrl_t_and_ctrl_shift_t_are_rebindable_actions() {
        use crate::keymap::{Action, Shortcut};
        let ui = Ui::new();
        assert_eq!(
            ui.keymap.get(Action::FreeTransform),
            Some(Shortcut::ctrl(egui::Key::T))
        );
        assert_eq!(
            ui.keymap.get(Action::TransformAgain),
            Some(Shortcut::ctrl_shift(egui::Key::T))
        );
        let mut ui = Ui::new();
        shape(&mut ui, 0.0, 0.0, 10.0, 10.0);
        ui.run_action(Action::FreeTransform);
        assert!(ui.free_xf.is_some());
        ui.run_action(Action::FreeTransform);
        assert!(ui.free_xf.is_none(), "a second Ctrl+T commits");
    }

    #[test]
    fn a_drag_through_the_pointer_code_moves_scales_and_skews() {
        // What `input` does, frame by frame, without a window: the drag state and
        // `xfbox::drag`.
        let mut ui = Ui::new();
        let a = shape(&mut ui, 10.0, 10.0, 50.0, 30.0);
        ui.begin_free_transform(None).unwrap();
        let fx = ui.free_xf.as_mut().unwrap();
        let m0 = fx.matrix();
        let (rect, pivot) = (fx.rect, fx.pivot);
        // Ctrl + bottom side dragged right: skew.
        let m = xfbox::drag(
            Handle::Skew { hx: 0, hy: 1 },
            rect,
            m0,
            pivot,
            (30.0, 30.0),
            (40.0, 30.0),
            Mods {
                ctrl: true,
                ..Mods::default()
            },
        )
        .unwrap();
        let now = fx.base.inverse().unwrap().then(m);
        ui.set_free_transform(now);
        ui.commit_free_transform().unwrap();
        let v = ui.doc.vector(a).unwrap();
        assert!(!v.paths.is_empty());
        let b = bounds(&ui, a);
        // The bottom slid 10 px to the right: the box is 10 px wider.
        assert!(near(b.x1 - b.x0, 50.0, 1.5), "{b:?}");
    }

    fn pixel_layer(ui: &mut Ui, x: u32, y: u32, w: u32, h: u32) -> LayerId {
        ui.add_layer(LayerKind::Pixel);
        let id = ui.selected.unwrap();
        ui.doc
            .pixels_mut(id)
            .unwrap()
            .fill_rect(x, y, w, h, [200, 30, 30, 255]);
        id
    }

    #[test]
    fn distorting_a_shape_bends_its_paths_in_one_step_and_cancel_restores() {
        let mut ui = Ui::new();
        let a = shape(&mut ui, 10.0, 10.0, 50.0, 30.0);
        let before = ui.doc.vector(a).unwrap().clone();
        let steps = ui.history.len();
        ui.begin_free_transform_mode(None, XfMode::Distort).unwrap();
        let c = ui.free_xf.as_ref().unwrap().corners;
        assert!(near(c[2].0, 50.0, 0.5) && near(c[2].1, 30.0, 0.5), "{c:?}");
        // A folded quad is refused, a good one is shown live.
        assert!(ui.set_free_corners([c[0], c[1], (5.0, 5.0), c[3]]).is_err());
        ui.set_free_corners([c[0], c[1], (80.0, 60.0), c[3]])
            .unwrap();
        assert!(near(bounds(&ui, a).x1, 80.0, 1.5), "live preview");
        assert_eq!(ui.history.len(), steps);
        ui.cancel_free_transform();
        assert_eq!(ui.doc.vector(a).unwrap(), &before);
        assert!(near(bounds(&ui, a).x1, 50.0, 0.5));
        // Again, committed.
        ui.begin_free_transform_mode(None, XfMode::Distort).unwrap();
        ui.set_free_corners([c[0], c[1], (80.0, 60.0), c[3]])
            .unwrap();
        ui.commit_free_transform().unwrap();
        assert_eq!(ui.history.len(), steps + 1);
        assert!(ui.doc.vector(a).is_some(), "still a shape");
        let b = bounds(&ui, a);
        assert!(near(b.x1, 80.0, 1.5) && near(b.y1, 60.0, 1.5), "{b:?}");
        ui.undo();
        assert_eq!(ui.doc.vector(a).unwrap(), &before);
    }

    #[test]
    fn perspective_on_pixels_is_a_warp_that_edits_instead_of_stacking() {
        let mut ui = Ui::new();
        let id = pixel_layer(&mut ui, 20, 20, 40, 40);
        let steps = ui.history.len();
        ui.begin_free_transform_mode(None, XfMode::Perspective)
            .unwrap();
        let c0 = ui.free_xf.as_ref().unwrap().corners;
        // The bottom-right corner moves right; the bottom-left follows the other way.
        let c = xfbox::quad_drag(
            Handle::Perspective { hx: 1, hy: 1 },
            c0,
            c0[2],
            (c0[2].0 + 10.0, c0[2].1),
        );
        ui.set_free_corners(c).unwrap();
        assert!(ui.doc.warp(id).is_some(), "shown live as a warp");
        ui.commit_free_transform().unwrap();
        assert_eq!(ui.history.len(), steps + 1);
        let Some(nvp_core::WarpKind::Perspective { corners }) =
            ui.doc.warp(id).map(|w| w.kind.clone())
        else {
            panic!("a perspective warp");
        };
        assert!(near(corners[2][0], 70.0, 0.5) && near(corners[3][0], 10.0, 0.5));
        assert!(
            ui.doc.layer(id).unwrap().transform.is_identity(),
            "not an affine change"
        );
        // The Perspective tool on the same layer edits that warp (its corners are the frame).
        ui.begin_free_transform_mode(None, XfMode::Perspective)
            .unwrap();
        let c1 = ui.free_xf.as_ref().unwrap().corners;
        assert!(near(c1[2].0, 70.0, 0.5), "{c1:?}");
        ui.nudge_free_transform(5.0, 0.0);
        ui.commit_free_transform().unwrap();
        let w = ui.doc.warp(id).unwrap().clone();
        assert_eq!(w.src, [20, 20, 40, 40]);
        let nvp_core::WarpKind::Perspective { corners } = w.kind else {
            panic!()
        };
        assert!(near(corners[2][0], 75.0, 0.5), "{corners:?}");
        ui.undo();
        ui.undo();
        assert!(ui.doc.warp(id).is_none());
        // Cancel takes the live warp off again.
        ui.begin_free_transform_mode(None, XfMode::Warp).unwrap();
        ui.set_free_warp(WarpSpec {
            preset: WarpPreset::Bulge,
            ..WarpSpec::default()
        })
        .unwrap();
        assert!(ui.doc.warp(id).is_some());
        ui.cancel_free_transform();
        assert!(ui.doc.warp(id).is_none());
    }

    #[test]
    fn a_warp_preset_turns_text_into_a_bent_shape_in_one_step() {
        let mut ui = Ui::new();
        ui.doc = nvp_core::Document::new(600, 400, 72.0);
        ui.history = nvp_core::History::new();
        let mut lib = nvp_text::FontLibrary::empty();
        lib.add_font_data(include_bytes!("../../nvp-text/tests/fonts/DejaVuSans.ttf").to_vec());
        ui.set_fonts(lib);
        let data = nvp_core::TextData {
            text: "Wave".into(),
            family: "DejaVu Sans".into(),
            size: 40.0,
            ..nvp_core::TextData::default()
        };
        let r = nvp_text::render(ui.fonts.get().unwrap(), &data).unwrap();
        let mut img = nvp_core::TiledImage::new(r.width, r.height);
        img.blit_rgba8(0, 0, r.width, r.height, &r.rgba);
        let mut add = nvp_core::AddTextLayer::new("Wave", None, data, img)
            .at(Transform::translate(50.0, 50.0));
        use nvp_core::Command as _;
        add.apply(&mut ui.doc).unwrap();
        let id = add.id().unwrap();
        ui.history.record(Box::new(add));
        ui.select_only(id);
        let steps = ui.history.len();
        ui.begin_free_transform_mode(None, XfMode::Warp).unwrap();
        ui.set_free_warp(WarpSpec {
            preset: WarpPreset::Arch,
            bend: 0.6,
            h: 0.0,
            v: 0.0,
        })
        .unwrap();
        // While the session runs it is still text (only its picture is a preview).
        assert!(ui.doc.text(id).is_some());
        ui.commit_free_transform().unwrap();
        assert_eq!(ui.history.len(), steps + 1, "conversion and warp: one step");
        assert!(ui.doc.text(id).is_none() && ui.doc.vector(id).is_some());
        assert!(ui.message.as_deref().unwrap_or("").contains("converted"));
        ui.undo();
        assert!(ui.doc.text(id).is_some() && ui.doc.vector(id).is_none());
    }

    #[test]
    fn the_selection_outline_bends_too() {
        let mut ui = Ui::new();
        let (w, h) = ui.doc.canvas_size();
        ui.exec(SetSelection::new(
            "t",
            Some(TiledMask::rect(w, h, 40, 40, 100, 80)),
        ));
        ui.tool = Tool::Marquee;
        ui.begin_free_transform_mode(None, XfMode::Distort).unwrap();
        let c = ui.free_xf.as_ref().unwrap().corners;
        ui.set_free_corners([c[0], c[1], (130.0, 100.0), c[3]])
            .unwrap();
        ui.commit_free_transform().unwrap();
        let sel = ui.doc.selection().unwrap();
        let (_, _, x1, y1) = sel.bounds().unwrap();
        assert!(x1 >= 125 && y1 >= 95, "{x1} {y1}");
        assert_eq!(sel.get(42, 42), 255);
    }

    #[test]
    fn a_masked_layer_bends_with_its_mask_and_bakes_it_in() {
        let mut ui = Ui::new();
        let id = pixel_layer(&mut ui, 10, 10, 20, 20);
        let mut mask = nvp_core::LayerMask::reveal_all(100, 100);
        for y in 10..30 {
            for x in 10..20 {
                mask.tile_for_edit((x / nvp_core::TILE_SIZE, y / nvp_core::TILE_SIZE))
                    [(y * nvp_core::TILE_SIZE + x) as usize] = 0;
            }
        }
        ui.doc.set_mask(id, Some(mask)).unwrap();
        let steps = ui.history.len();
        ui.begin_free_transform_mode(None, XfMode::Distort).unwrap();
        let c = ui.free_xf.as_ref().unwrap().corners;
        ui.set_free_corners([c[0], c[1], (45.0, 40.0), c[3]])
            .unwrap();
        ui.commit_free_transform().unwrap();
        assert_eq!(ui.history.len(), steps + 1);
        assert!(ui.doc.warp(id).is_some() && ui.doc.mask(id).is_some());
        // The warped picture has the left half cut away by the (bent) mask.
        let count = |ui: &Ui| {
            let shown = nvp_raster::display_image(&ui.doc, id).unwrap();
            let img = shown.image();
            let mut n = 0;
            for y in 0..img.height() {
                for x in 0..img.width() {
                    n += u32::from(img.pixel(x, y)[3] > 128);
                }
            }
            n
        };
        let with_mask = count(&ui);
        ui.doc.layer_mut(id).unwrap().mask_enabled = false;
        let without = count(&ui);
        ui.doc.layer_mut(id).unwrap().mask_enabled = true;
        assert!(
            with_mask > 50 && with_mask < without * 3 / 4,
            "{with_mask} {without}"
        );
        // Applying the warp folds the mask into the pixels and takes it off.
        assert!(ui.apply_warp(id));
        assert!(ui.doc.mask(id).is_none());
        ui.undo();
        assert!(ui.doc.mask(id).is_some() && ui.doc.warp(id).is_some());
    }

    #[test]
    fn free_transform_always_starts_in_free_mode() {
        let mut ui = Ui::new();
        let id = pixel_layer(&mut ui, 10, 10, 20, 20);
        ui.tool = Tool::MeshWarp;
        ui.begin_free_transform_mode(None, XfMode::Warp).unwrap();
        assert_eq!(ui.free_xf.as_ref().unwrap().mode, XfMode::Warp);
        // Ctrl+T commits the running session; the next Ctrl+T starts a plain one.
        ui.run_action(crate::keymap::Action::FreeTransform);
        assert!(ui.free_xf.is_none());
        ui.select_only(id);
        ui.run_action(crate::keymap::Action::FreeTransform);
        assert_eq!(ui.free_xf.as_ref().unwrap().mode, XfMode::Free);
        assert!(ui.free_xf.as_ref().unwrap().mesh.is_none());
        ui.cancel_free_transform();
        // Also after a cancelled Distort and with another tool active.
        ui.reset_warp(id);
        ui.begin_free_transform_mode(None, XfMode::Distort).unwrap();
        ui.cancel_free_transform();
        ui.tool = Tool::Perspective;
        ui.run_action(crate::keymap::Action::FreeTransform);
        assert_eq!(ui.free_xf.as_ref().unwrap().mode, XfMode::Free);
    }

    #[test]
    fn groups_bend_child_by_child_and_undo_in_one_step() {
        let mut ui = Ui::new();
        let a = shape(&mut ui, 0.0, 0.0, 20.0, 20.0);
        let px = pixel_layer(&mut ui, 40, 0, 20, 20);
        ui.select_layers(&[a, px], false);
        ui.group_selection();
        let g = ui.selected.unwrap();
        assert_eq!(ui.doc.layer(g).unwrap().kind, LayerKind::Group);
        let before = ui.doc.vector(a).unwrap().clone();
        let steps = ui.history.len();
        ui.begin_free_transform_mode(None, XfMode::Warp).unwrap();
        ui.set_free_warp(WarpSpec {
            preset: WarpPreset::Flag,
            ..WarpSpec::default()
        })
        .unwrap();
        ui.commit_free_transform().unwrap();
        assert_eq!(ui.history.len(), steps + 1, "one undo step for the group");
        assert!(ui.doc.warp(px).is_some(), "the pixel child got a warp");
        assert!(
            ui.doc.vector(a).unwrap() != &before,
            "the shape child was bent"
        );
        assert!(ui.doc.warp(g).is_none());
        ui.undo();
        assert!(ui.doc.warp(px).is_none());
        assert_eq!(ui.doc.vector(a).unwrap(), &before);
        // Cancel puts everything back too.
        ui.begin_free_transform_mode(None, XfMode::Distort).unwrap();
        let c = ui.free_xf.as_ref().unwrap().corners;
        ui.set_free_corners([c[0], c[1], (50.0, 60.0), c[3]])
            .unwrap();
        ui.cancel_free_transform();
        assert!(ui.doc.warp(px).is_none());
        assert_eq!(ui.doc.vector(a).unwrap(), &before);
    }

    #[test]
    fn groups_with_masks_live_modes_and_nested_warps_are_refused_with_reasons() {
        let mut ui = Ui::new();
        let a = shape(&mut ui, 0.0, 0.0, 20.0, 20.0);
        let b = shape(&mut ui, 40.0, 0.0, 60.0, 20.0);
        ui.select_layers(&[a, b], false);
        ui.group_selection();
        let g = ui.selected.unwrap();
        ui.doc
            .set_mask(g, Some(nvp_core::LayerMask::reveal_all(100, 100)))
            .unwrap();
        let e = ui
            .begin_free_transform_mode(None, XfMode::Warp)
            .unwrap_err();
        assert!(e.contains("group") && e.contains("mask"), "{e}");
        assert!(ui.free_xf.is_none(), "nothing left running");
        ui.doc.set_mask(g, None).unwrap();
        ui.doc.layer_mut(g).unwrap().group_mode = nvp_core::GroupMode::Median;
        let e = ui
            .begin_free_transform_mode(None, XfMode::Warp)
            .unwrap_err();
        assert!(e.contains("live group"), "{e}");
        ui.doc.layer_mut(g).unwrap().group_mode = nvp_core::GroupMode::Normal;
        // A pixel child that already has a warp cannot be bent together with others.
        let px = pixel_layer(&mut ui, 70, 0, 20, 20);
        ui.doc
            .set_warp(px, Some(nvp_core::Warp::perspective([70, 0, 20, 20])))
            .unwrap();
        ui.select_layers(&[g, px], false);
        let e = ui
            .begin_free_transform_mode(None, XfMode::Warp)
            .unwrap_err();
        assert!(e.contains("already has a warp"), "{e}");
        // Ctrl+T still works on a group in the free mode.
        ui.select_only(g);
        ui.begin_free_transform(None).unwrap();
        ui.cancel_free_transform();
    }

    #[test]
    fn several_layers_bend_together_and_back_to_free_restores_the_preview() {
        let mut ui = Ui::new();
        let a = shape(&mut ui, 0.0, 0.0, 20.0, 20.0);
        let px = pixel_layer(&mut ui, 60, 0, 20, 20);
        ui.select_layers(&[a, px], false);
        ui.free_transform_by(
            None,
            FreeSpec {
                mode: XfMode::Warp,
                warp: Some(WarpSpec {
                    preset: WarpPreset::Flag,
                    ..WarpSpec::default()
                }),
                ..FreeSpec::default()
            },
        )
        .unwrap();
        assert!(
            ui.doc
                .warp(px)
                .is_some_and(|w| matches!(w.kind, nvp_core::WarpKind::Mesh { .. }))
        );
        assert!(ui.doc.vector(a).is_some());
        // Switching back to Free in a session puts the deform preview away.
        ui.undo();
        ui.begin_free_transform_mode(None, XfMode::Distort).unwrap();
        let c = ui.free_xf.as_ref().unwrap().corners;
        ui.set_free_corners([c[0], (c[1].0 + 30.0, c[1].1), c[2], c[3]])
            .unwrap();
        assert!(ui.doc.warp(px).is_some());
        ui.set_free_mode(XfMode::Free).unwrap();
        assert!(ui.doc.warp(px).is_none());
        ui.cancel_free_transform();
    }
}
