//! Vector shapes in the interface: the Shape, Pen and Node tools, the fill and stroke settings,
//! and the plumbing that keeps a shape layer's picture in step with its paths.
//!
//! A shape layer is a pixel layer whose pixels are the rendered shape (`nvp-vector`), plus the
//! shape record (`VectorData`). The paths are in "shape space"; `VectorData::origin` says which
//! shape point is the top-left pixel of the picture, and the layer's transform places that
//! picture on the canvas. Editing re-renders; moving and scaling are baked into the paths so a
//! shape stays sharp.

use crate::theme::FieldExt as _;
use egui::{Color32, Pos2, Stroke};
use nvp_core::{
    AddVectorLayer, FillRule, GradientStop, LayerId, LayerKind, LineCap, LineJoin, Node, Paint,
    PathBrush, RemoveLayer, SetVector, Spread, StampShape, StrokeStyle, SubPath, TiledImage,
    Transform, VectorData,
};
use nvp_vector as sv;

use crate::app::Ui;
use crate::canvas::Xf;
use crate::theme::Named;

/// How far beyond the canvas a shape is drawn (shapes bigger than the canvas stay cheap).
pub(crate) const CLIP_MARGIN: i32 = 256;
/// A copy of `doc` drawn `k` times larger: the canvas grows by `k` and every shape bakes the
/// enlargement (and its groups' transforms) into its paths, so it is drawn again sharp. Only for
/// documents of shapes and plain groups (no masks, layer effects, symbols, text or pictures);
/// `None` for anything else.
pub(crate) fn scale_vector_document(
    doc: &nvp_core::Document,
    k: f32,
) -> Option<nvp_core::Document> {
    use nvp_core::Command as _;
    if !k.is_finite() || k <= 0.0 || !doc.symbols().is_empty() {
        return None;
    }
    let ids = doc.walk();
    let fits = ids.iter().all(|&id| {
        let Some(l) = doc.layer(id) else {
            return false;
        };
        let plain = doc.mask(id).is_none() && doc.effects(id).is_none();
        plain
            && match l.kind {
                LayerKind::Group => true,
                LayerKind::Pixel => doc.vector(id).is_some(),
                _ => false,
            }
    });
    if !fits || !ids.iter().any(|&id| doc.vector(id).is_some()) {
        return None;
    }
    let (w, h) = doc.canvas_size();
    let size = (
        ((w as f32 * k).ceil() as u32).max(w),
        ((h as f32 * k).ceil() as u32).max(h),
    );
    let enlarge = Transform::scale_about(k, k, (0.0, 0.0));
    let m = CLIP_MARGIN;
    let clip = Some((-m, -m, size.0 as i32 + m, size.1 as i32 + m));
    // Worked out before any transform changes: each shape on the enlarged canvas.
    let mut drawn = Vec::new();
    for &id in &ids {
        if let Some(v) = doc.vector(id) {
            let to_canvas = Transform::translate(-(v.origin.0 as f32), -(v.origin.1 as f32))
                .then(doc.effective_transform(id))
                .then(enlarge);
            let (data, img) = Ui::render_shape(&v.transformed(to_canvas), clip).ok()?;
            drawn.push((id, data, img));
        }
    }
    let mut out = doc.clone();
    nvp_core::GrowCanvas::new(size).apply(&mut out).ok()?;
    for &id in &ids {
        if let Some(l) = out.layer_mut(id) {
            l.transform = Transform::IDENTITY;
        }
    }
    for (id, data, img) in drawn {
        let t = Transform::translate(data.origin.0 as f32, data.origin.1 as f32);
        out.replace_pixels(id, img).ok()?;
        out.replace_vector(id, Some(data)).ok()?;
        out.layer_mut(id)?.transform = t;
    }
    Some(out)
}

/// Screen distance within which a click grabs a node or handle, in points.
const GRAB: f32 = 8.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ShapeKind {
    #[default]
    Rectangle,
    RoundedRectangle,
    Ellipse,
    Polygon,
    Star,
    Line,
}

impl ShapeKind {
    pub const ALL: [ShapeKind; 6] = [
        ShapeKind::Rectangle,
        ShapeKind::RoundedRectangle,
        ShapeKind::Ellipse,
        ShapeKind::Polygon,
        ShapeKind::Star,
        ShapeKind::Line,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ShapeKind::Rectangle => "Rectangle",
            ShapeKind::RoundedRectangle => "Rounded rectangle",
            ShapeKind::Ellipse => "Ellipse",
            ShapeKind::Polygon => "Polygon",
            ShapeKind::Star => "Star",
            ShapeKind::Line => "Line",
        }
    }
}

/// Settings for the next shape drawn (and the look shown in the options bar).
#[derive(Clone, Debug, PartialEq)]
pub struct VectorStyle {
    pub fill_on: bool,
    pub fill: [u8; 4],
    pub stroke_on: bool,
    pub stroke: [u8; 4],
    pub width: f32,
    pub cap: LineCap,
    pub join: LineJoin,
    /// A path brush for the stroke (`None` = an even line).
    pub brush: Option<PathBrush>,
    /// Alignment, arrowheads and width profile of the stroke.
    pub opts: nvp_core::StrokeOpts,
}

impl Default for VectorStyle {
    fn default() -> Self {
        Self {
            fill_on: true,
            fill: [0x3A, 0x86, 0xFF, 255],
            stroke_on: false,
            stroke: [0, 0, 0, 255],
            width: 6.0,
            cap: LineCap::Round,
            join: LineJoin::Round,
            brush: None,
            opts: nvp_core::StrokeOpts::default(),
        }
    }
}

impl VectorStyle {
    /// A shape with these paths and this look. Open paths get no fill; a stroke is always added
    /// to a shape that would otherwise be invisible (a line).
    pub fn shape(&self, paths: Vec<SubPath>) -> VectorData {
        let all_open = paths.iter().all(|p| !p.closed);
        let fill = (self.fill_on && !all_open).then_some(Paint::Solid(self.fill));
        let stroke_on = self.stroke_on || fill.is_none();
        VectorData {
            paths,
            fill,
            stroke: stroke_on.then(|| StrokeStyle {
                cap: self.cap,
                join: self.join,
                brush: self.brush.clone(),
                opts: self.opts.clone(),
                ..StrokeStyle::solid(
                    if self.stroke_on {
                        self.stroke
                    } else {
                        self.fill
                    },
                    self.width,
                )
            }),
            fill_rule: FillRule::NonZero,
            origin: (0, 0),
            extras: Vec::new(),
            global_fill: None,
            global_stroke: None,
            overprint: false,
            repeater: None,
        }
    }

    /// The look of an existing shape (gradients show as their first colour).
    pub fn of(data: &VectorData) -> Self {
        let first = |p: &Paint| match p {
            Paint::Solid(c) => *c,
            Paint::Linear { stops, .. } | Paint::Radial { stops, .. } => {
                stops.first().map_or([0, 0, 0, 255], |s| s.color)
            }
            Paint::Pattern(pp) => pattern_colour(pp),
        };
        let d = Self::default();
        Self {
            fill_on: data.fill.is_some(),
            fill: data.fill.as_ref().map_or(d.fill, first),
            stroke_on: data.stroke.is_some(),
            stroke: data.stroke.as_ref().map_or(d.stroke, |s| first(&s.paint)),
            width: data.stroke.as_ref().map_or(d.width, |s| s.width),
            cap: data.stroke.as_ref().map_or(d.cap, |s| s.cap),
            join: data.stroke.as_ref().map_or(d.join, |s| s.join),
            brush: data.stroke.as_ref().and_then(|s| s.brush.clone()),
            opts: data
                .stroke
                .as_ref()
                .map_or_else(nvp_core::StrokeOpts::default, |s| s.opts.clone()),
        }
    }

    /// `data` with only the attributes that differ between `old` and `new` changed.
    pub fn apply_changes(data: &VectorData, old: &VectorStyle, new: &VectorStyle) -> VectorData {
        let mut target = Self::of(data);
        if new.fill_on != old.fill_on {
            target.fill_on = new.fill_on;
        }
        if new.fill != old.fill {
            target.fill = new.fill;
        }
        if new.stroke_on != old.stroke_on {
            target.stroke_on = new.stroke_on;
        }
        if new.stroke != old.stroke {
            target.stroke = new.stroke;
        }
        if (new.width - old.width).abs() > f32::EPSILON {
            target.width = new.width;
        }
        if new.cap != old.cap {
            target.cap = new.cap;
        }
        if new.join != old.join {
            target.join = new.join;
        }
        if new.brush != old.brush {
            target.brush = new.brush.clone();
        }
        // Each of the extra options on its own, so a shape keeps the ones that were not touched.
        if new.opts.align != old.opts.align {
            target.opts.align = new.opts.align;
        }
        if new.opts.arrow_start != old.opts.arrow_start {
            target.opts.arrow_start = new.opts.arrow_start;
        }
        if new.opts.arrow_end != old.opts.arrow_end {
            target.opts.arrow_end = new.opts.arrow_end;
        }
        if new.opts.profile != old.opts.profile {
            target.opts.profile = new.opts.profile.clone();
        }
        if (new.opts.dash_offset - old.opts.dash_offset).abs() > f32::EPSILON {
            target.opts.dash_offset = new.opts.dash_offset;
        }
        target.apply_to(data)
    }

    /// `data` with this look (paths, fill rule and gradients the style does not touch are kept).
    pub fn apply_to(&self, data: &VectorData) -> VectorData {
        let mut out = data.clone();
        let keeps_gradient = matches!(
            out.fill,
            Some(Paint::Linear { .. } | Paint::Radial { .. } | Paint::Pattern(_))
        );
        out.fill = if !self.fill_on {
            None
        } else if keeps_gradient && Self::of(data).fill == self.fill {
            out.fill
        } else {
            Some(Paint::Solid(self.fill))
        };
        out.stroke = self.stroke_on.then(|| {
            let old = data.stroke.clone();
            let paint = match &old {
                Some(s)
                    if matches!(
                        s.paint,
                        Paint::Linear { .. } | Paint::Radial { .. } | Paint::Pattern(_)
                    ) && Self::of(data).stroke == self.stroke =>
                {
                    s.paint.clone()
                }
                _ => Paint::Solid(self.stroke),
            };
            StrokeStyle {
                paint,
                width: self.width,
                cap: self.cap,
                join: self.join,
                brush: self.brush.clone(),
                opts: self.opts.clone(),
                ..old.unwrap_or_else(|| StrokeStyle::solid(self.stroke, self.width))
            }
        });
        out
    }
}

/// Which part of a node is grabbed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Node,
    HandleIn,
    HandleOut,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NodeSel {
    pub path: usize,
    pub node: usize,
    pub part: Part,
}

/// Settings of the Node tool's Simplify and Offset buttons.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NodeOpts {
    /// Simplify: the most a path may move, in shape pixels.
    pub tolerance: f32,
    /// Offset: how far out (negative = in).
    pub distance: f32,
    /// Offset corners: sharp (true) or round.
    pub miter: bool,
}

impl Default for NodeOpts {
    fn default() -> Self {
        Self {
            tolerance: 1.0,
            distance: 10.0,
            miter: false,
        }
    }
}

/// A shape being changed: the layer as it was, so the change can be one undo step.
pub struct VectorEdit {
    pub(crate) layer: LayerId,
    pub(crate) data: VectorData,
    pixels: TiledImage,
    transform: Transform,
}

/// The Pen tool's path under construction (shape space = canvas space for a new shape).
#[derive(Default)]
pub struct PenState {
    pub nodes: Vec<Node>,
    /// A handle is being pulled out of the last node.
    pulling: bool,
}

impl Ui {
    /// The shape-space window to draw (the canvas plus a margin), for layer `id`; `None` when the
    /// layer is moved in a way that does not keep the picture axis-aligned.
    fn vector_clip(&self, id: LayerId, origin: (i32, i32)) -> Option<(i32, i32, i32, i32)> {
        let (cw, ch) = self.doc.canvas_size();
        let (dx, dy) = self.doc.effective_transform(id).integer_translation()?;
        let m = CLIP_MARGIN;
        Some((
            -m - dx + origin.0,
            -m - dy + origin.1,
            cw as i32 + m - dx + origin.0,
            ch as i32 + m - dy + origin.1,
        ))
    }

    pub(crate) fn render_shape(
        data: &VectorData,
        clip: Option<(i32, i32, i32, i32)>,
    ) -> Result<(VectorData, TiledImage), String> {
        let r = sv::render(data, clip).map_err(|e| e.to_string())?;
        let mut img = TiledImage::new(r.width, r.height);
        img.blit_rgba8(0, 0, r.width, r.height, &r.rgba);
        let mut out = data.clone();
        out.origin = r.origin;
        Ok((out, img))
    }

    /// Draws `data` for existing layer `id`: the shape with its new origin, the picture, and the
    /// layer transform that keeps the shape where it is on the canvas.
    pub(crate) fn prepare_shape(
        &self,
        id: LayerId,
        data: &VectorData,
    ) -> Result<(VectorData, TiledImage, Transform), String> {
        let old = self.doc.vector(id).ok_or("not a shape layer")?.origin;
        let t = self.doc.layer(id).ok_or("no such layer")?.transform;
        let (new_data, img) = Self::render_shape(data, self.vector_clip(id, old))?;
        let (dx, dy) = (
            (new_data.origin.0 - old.0) as f32,
            (new_data.origin.1 - old.1) as f32,
        );
        Ok((new_data, img, Transform::translate(dx, dy).then(t)))
    }

    /// For the agent API: a new shape layer, applied but not recorded. Returns the command (to
    /// be recorded) and the new layer.
    pub(crate) fn api_new_shape(
        &mut self,
        name: &str,
        parent: Option<LayerId>,
        data: VectorData,
    ) -> Result<(AddVectorLayer, LayerId), String> {
        use nvp_core::Command as _;
        let (cw, ch) = self.doc.canvas_size();
        let m = CLIP_MARGIN;
        let clip = Some((-m, -m, cw as i32 + m, ch as i32 + m));
        let (data, img) = Self::render_shape(&data, clip)?;
        let t = Transform::translate(data.origin.0 as f32, data.origin.1 as f32);
        let mut cmd = AddVectorLayer::new(name, parent, data, img, t);
        cmd.apply(&mut self.doc).map_err(|e| e.to_string())?;
        let id = cmd.id().ok_or("the layer was not made")?;
        Ok((cmd, id))
    }

    /// Adds `paths` as a new shape layer with the current default look.
    pub fn add_shape(&mut self, name: &str, paths: Vec<SubPath>) {
        let data = self.vector_style.shape(paths);
        self.add_shape_data(name, data);
    }

    pub fn add_shape_data(&mut self, name: &str, data: VectorData) {
        let (cw, ch) = self.doc.canvas_size();
        let m = CLIP_MARGIN;
        let clip = Some((-m, -m, cw as i32 + m, ch as i32 + m));
        let (data, img) = match Self::render_shape(&data, clip) {
            Ok(r) => r,
            Err(e) => {
                self.message = Some(format!("Cannot make the shape: {e}"));
                return;
            }
        };
        let parent = self
            .selected
            .and_then(|id| self.doc.layer(id))
            .filter(|l| l.kind.is_container())
            .map(|l| l.id);
        let t = Transform::translate(data.origin.0 as f32, data.origin.1 as f32);
        let before = self.doc.walk();
        self.exec(AddVectorLayer::new(name, parent, data, img, t));
        self.selected = self.doc.walk().into_iter().find(|i| !before.contains(i));
        self.edit_mask = false;
    }

    /// Makes `id` plain pixels (one undo step).
    pub fn rasterise_vector(&mut self, id: LayerId) -> bool {
        if self.doc.vector(id).is_none() {
            return false;
        }
        self.cancel_vector_edit();
        self.exec(SetVector::rasterise(id));
        true
    }

    /// Records a new transform for layer `id`. A shape bakes it into its paths (so it stays
    /// sharp); other layers just store the transform.
    pub fn exec_transform(&mut self, id: LayerId, now: Transform) {
        if let Some(cmd) = self.transform_command(id, now) {
            self.exec_box(cmd);
        }
    }

    /// The command that gives layer `id` the transform `now` (see `exec_transform`).
    pub fn transform_command(
        &mut self,
        id: LayerId,
        now: Transform,
    ) -> Option<Box<dyn nvp_core::Command>> {
        let plain_parents = self
            .doc
            .layer(id)
            .and_then(|l| l.parent)
            .is_none_or(|p| self.doc.effective_transform(p).is_identity());
        // Animated layers keep their motion in transform channels: never baked into paths or
        // handed down to children (a baked move could not be keyed).
        if self.anim_keeps_transform(id) {
            return Some(Box::new(nvp_core::SetTransform::new(id, now)));
        }
        if self.doc.vector(id).is_some() && plain_parents {
            self.bake_shape_command(id, now)
        } else if plain_parents && self.group_pushes_down(id) {
            let mut commands = Vec::new();
            self.push_group_transform(id, now, &mut commands);
            Some(Box::new(nvp_core::Batch::new("Transform group", commands)))
        } else if plain_parents && let Some(cmd) = self.sharper_smart_command(id, now) {
            Some(cmd)
        } else {
            Some(Box::new(nvp_core::SetTransform::new(id, now)))
        }
    }

    /// The command that bakes `now` (the layer's new transform, which maps straight to the
    /// canvas because no parent is transformed afterwards) into the paths of shape `id`.
    fn bake_shape_command(
        &mut self,
        id: LayerId,
        now: Transform,
    ) -> Option<Box<dyn nvp_core::Command>> {
        let v = self.doc.vector(id).cloned()?;
        // Shape point -> picture pixel -> canvas.
        let to_canvas = Transform::translate(-(v.origin.0 as f32), -(v.origin.1 as f32)).then(now);
        let moved = v.transformed(to_canvas);
        let (cw, ch) = self.bake_canvas.unwrap_or_else(|| self.doc.canvas_size());
        let m = CLIP_MARGIN;
        let clip = Some((-m, -m, cw as i32 + m, ch as i32 + m));
        match Self::render_shape(&moved, clip) {
            Ok((data, img)) => {
                let t = Transform::translate(data.origin.0 as f32, data.origin.1 as f32);
                Some(Box::new(SetVector::edit(
                    id,
                    "Transform shape",
                    data,
                    img,
                    t,
                )))
            }
            Err(e) => {
                self.message = Some(format!("Cannot transform the shape: {e}"));
                None
            }
        }
    }

    /// Whether a new transform of group `id` is handed down to its children instead of being
    /// kept on the group. A group's transform only reaches the canvas through its children's
    /// effective transforms, so handing it down changes nothing on the page, but it lets every
    /// shape inside bake the change into its paths and stay sharp (a scaled group would
    /// otherwise enlarge its shapes' pixels). Not for a group with a mask (the mask follows the
    /// group's transform), a symbol instance (its children are replaced by the master's at the
    /// next update) or a symbol master (its children are copied into the instances).
    fn group_pushes_down(&self, id: LayerId) -> bool {
        self.doc
            .layer(id)
            .is_some_and(|l| l.kind == LayerKind::Group)
            && self.doc.mask(id).is_none()
            && self.doc.instance_symbol(id).is_none()
            && !self.doc.symbols().iter().any(|s| s.master == id)
            && !self.anim_subtree_has_transform(id)
    }

    /// Gives group `id` the transform `now` by handing it down (see `group_pushes_down`): the
    /// group's own transform becomes the identity and every child gets `child.then(now)`;
    /// shapes bake it into their paths, groups hand it further down, other layers keep it as
    /// their transform. The group's ancestors must not be transformed.
    fn push_group_transform(
        &mut self,
        id: LayerId,
        now: Transform,
        out: &mut Vec<Box<dyn nvp_core::Command>>,
    ) {
        let Some(group) = self.doc.layer(id).cloned() else {
            return;
        };
        if !group.transform.is_identity() {
            out.push(Box::new(nvp_core::SetTransform::new(
                id,
                Transform::IDENTITY,
            )));
        }
        for child in group.children {
            let Some(layer) = self.doc.layer(child) else {
                continue;
            };
            if matches!(
                layer.kind,
                LayerKind::Adjustment | LayerKind::LiveFilter | LayerKind::Fill
            ) {
                // Never transformed: they act on what is below them, on the canvas.
                continue;
            }
            let next = layer.transform.then(now);
            if self.group_pushes_down(child) {
                self.push_group_transform(child, next, out);
            } else if self.doc.vector(child).is_some() && self.doc.mask(child).is_none() {
                match self.bake_shape_command(child, next) {
                    Some(cmd) => out.push(cmd),
                    None => out.push(Box::new(nvp_core::SetTransform::new(child, next))),
                }
            } else if let Some(cmd) = self.sharper_smart_command(child, next) {
                out.push(cmd);
            } else {
                out.push(Box::new(nvp_core::SetTransform::new(child, next)));
            }
        }
    }

    /// For a smart object whose contents are an embedded document of shapes: when the new
    /// transform `now` (mapping straight to the canvas) would show the contents enlarged, the
    /// contents are drawn again at that size and the layer is scaled down by the same amount,
    /// so the smart object looks the same, only sharp. `None` for anything else.
    fn sharper_smart_command(
        &self,
        id: LayerId,
        now: Transform,
    ) -> Option<Box<dyn nvp_core::Command>> {
        let obj = self.doc.smart(id)?;
        let nvp_core::SmartSource::Document(inner) = obj.source() else {
            return None;
        };
        let (sx, sy) = now.scale();
        let (w, h) = inner.canvas_size();
        let side = nvp_core::MAX_SMART_SIDE as f32;
        let r = sx
            .abs()
            .max(sy.abs())
            .min(side / w.max(1) as f32)
            .min(side / h.max(1) as f32);
        if !r.is_finite() || r <= 1.01 {
            return None;
        }
        let scaled = scale_vector_document(inner, r)?;
        let name = obj.name.clone();
        let made = nvp_raster::smart_object(name, scaled).ok()?;
        let t = Transform::scale_about(1.0 / r, 1.0 / r, (0.0, 0.0)).then(now);
        Some(Box::new(nvp_core::Batch::new(
            "Transform smart object",
            vec![
                Box::new(nvp_core::SetSmart::new(id, made)),
                Box::new(nvp_core::SetTransform::new(id, t)),
            ],
        )))
    }

    // ----- live editing -----

    fn begin_vector_edit(&mut self, id: LayerId) {
        self.begin_vector_edits(&[id]);
    }

    /// Starts a live edit of several shapes at once (one undo step when it ends).
    pub(crate) fn begin_vector_edits(&mut self, ids: &[LayerId]) {
        let same = self.vector_edit.len() == ids.len()
            && ids
                .iter()
                .all(|&id| self.vector_edit.iter().any(|e| e.layer == id));
        if same {
            return;
        }
        self.commit_vector_edit("Edit shape");
        for &id in ids {
            let (Some(data), Some(pixels), Some(layer)) = (
                self.doc.vector(id).cloned(),
                self.doc.pixels(id).cloned(),
                self.doc.layer(id),
            ) else {
                continue;
            };
            self.vector_edit.push(VectorEdit {
                layer: id,
                data,
                pixels,
                transform: layer.transform,
            });
        }
    }

    /// Shows `data` in layer `id` without recording anything.
    pub(crate) fn live_vector(&mut self, id: LayerId, data: &VectorData) {
        let mut data = data.clone();
        data.sanitize();
        match self.prepare_shape(id, &data) {
            Ok((data, img, t)) => {
                let _ = self.doc.replace_pixels(id, img);
                let _ = self.doc.replace_vector(id, Some(data));
                if let Some(l) = self.doc.layer_mut(id) {
                    l.transform = t;
                }
            }
            Err(e) => self.message = Some(format!("Cannot draw the shape: {e}")),
        }
    }

    /// Ends a live edit: the layers go back to how they were and the change is recorded as one
    /// undo step (nothing is recorded for a layer that did not change).
    pub fn commit_vector_edit(&mut self, label: &'static str) {
        let mut commands: Vec<Box<dyn nvp_core::Command>> = Vec::new();
        for edit in std::mem::take(&mut self.vector_edit) {
            let id = edit.layer;
            let (Some(data), Some(img), Some(t)) = (
                self.doc.vector(id).cloned(),
                self.doc.pixels(id).cloned(),
                self.doc.layer(id).map(|l| l.transform),
            ) else {
                continue;
            };
            let _ = self.doc.replace_pixels(id, edit.pixels);
            let _ = self.doc.replace_vector(id, Some(edit.data.clone()));
            if let Some(l) = self.doc.layer_mut(id) {
                l.transform = edit.transform;
            }
            if data != edit.data {
                commands.push(Box::new(SetVector::edit(id, label, data, img, t)));
            }
        }
        self.exec_batch(label, commands);
    }

    /// Ends a live edit and puts everything back.
    pub fn cancel_vector_edit(&mut self) {
        for edit in std::mem::take(&mut self.vector_edit) {
            let id = edit.layer;
            let _ = self.doc.replace_pixels(id, edit.pixels);
            let _ = self.doc.replace_vector(id, Some(edit.data));
            if let Some(l) = self.doc.layer_mut(id) {
                l.transform = edit.transform;
            }
        }
    }

    /// The selected shape layers (the active one included), bottom first.
    pub fn selected_shapes(&mut self) -> Vec<LayerId> {
        self.selection()
            .into_iter()
            .filter(|&id| self.doc.vector(id).is_some())
            .collect()
    }

    /// Changes every shape in `ids` with `f` and records it as one undo step.
    /// Changes every shape in `ids` with `f` and records it as one undo step.
    pub(crate) fn edit_shapes(
        &mut self,
        ids: &[LayerId],
        label: &'static str,
        f: impl Fn(&VectorData) -> VectorData,
    ) {
        self.edit_shapes_live(ids, f);
        self.commit_vector_edit(label);
    }

    /// Like `edit_shapes`, but the change is only applied live: the caller ends the edit with
    /// `commit_vector_edit` (one undo step for however many live changes came before).
    pub(crate) fn edit_shapes_live(
        &mut self,
        ids: &[LayerId],
        f: impl Fn(&VectorData) -> VectorData,
    ) {
        self.begin_vector_edits(ids);
        for &id in ids {
            if let Some(cur) = self.doc.vector(id).cloned() {
                let new = f(&cur);
                if new != cur {
                    self.live_vector(id, &new);
                }
            }
        }
    }

    /// Live look change for all selected shapes: only what differs between `old` and `new` is
    /// changed, so each shape keeps the rest of its own look. `commit_vector_edit` records it.
    pub fn restyle_selected(&mut self, old: &VectorStyle, new: &VectorStyle) {
        let ids = self.selected_shapes();
        self.begin_vector_edits(&ids);
        for id in ids {
            if let Some(cur) = self.doc.vector(id).cloned() {
                let next = VectorStyle::apply_changes(&cur, old, new);
                if next != cur {
                    self.live_vector(id, &next);
                }
            }
        }
    }

    // ----- picking -----

    /// Canvas point -> shape point of layer `id`.
    fn to_shape(&self, id: LayerId, p: (f32, f32)) -> Option<(f32, f32)> {
        let v = self.doc.vector(id)?;
        let inv = self.doc.effective_transform(id).inverse()?;
        let (x, y) = inv.apply(p);
        Some((x + v.origin.0 as f32, y + v.origin.1 as f32))
    }

    /// Shape point -> canvas point.
    fn shape_to_canvas(&self, id: LayerId, p: (f32, f32)) -> Option<(f32, f32)> {
        let v = self.doc.vector(id)?;
        Some(
            self.doc
                .effective_transform(id)
                .apply((p.0 - v.origin.0 as f32, p.1 - v.origin.1 as f32)),
        )
    }

    /// The topmost visible shape layer with fill or outline under canvas point `p`.
    pub fn shape_at(&self, p: (f32, f32), reach: f32) -> Option<LayerId> {
        self.doc.walk().into_iter().rev().find(|&id| {
            let Some(l) = self.doc.layer(id) else {
                return false;
            };
            l.visible && self.pickable(id) && self.shape_hit(id, p, reach)
        })
    }

    /// Whether canvas point `p` lies on shape layer `id`: inside its fill, or within `reach`
    /// (in the shape's own units) of its line, or half the line's width when that is more.
    pub fn shape_hit(&self, id: LayerId, p: (f32, f32), reach: f32) -> bool {
        let Some(v) = self.doc.vector(id) else {
            return false;
        };
        let Some(sp) = self.to_shape(id, p) else {
            return false;
        };
        let width = v.stroke.as_ref().map_or(0.0, |s| s.width / 2.0);
        (v.fill.is_some() && sv::contains(v, sp))
            || sv::distance_to_outline(v, sp).is_some_and(|(d, ..)| d <= reach.max(width))
    }
}

// ============================================================ Shape tool

fn constrain_square(a: (f32, f32), b: (f32, f32)) -> (f32, f32) {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let side = dx.abs().max(dy.abs());
    (a.0 + side.copysign(dx), a.1 + side.copysign(dy))
}

/// The path for dragging from `a` to `b`. Shift keeps it square, round or at 45 degrees; Alt
/// draws from the centre.
pub fn shape_paths(
    kind: ShapeKind,
    a: (f32, f32),
    b: (f32, f32),
    shift: bool,
    alt: bool,
    app: &Ui,
) -> Option<SubPath> {
    let b = if shift && !matches!(kind, ShapeKind::Polygon | ShapeKind::Star | ShapeKind::Line) {
        constrain_square(a, b)
    } else {
        b
    };
    let (x0, y0, x1, y1) = if alt {
        (2.0 * a.0 - b.0, 2.0 * a.1 - b.1, b.0, b.1)
    } else {
        (a.0, a.1, b.0, b.1)
    };
    let (w, h) = ((x1 - x0).abs(), (y1 - y0).abs());
    match kind {
        ShapeKind::Rectangle => (w >= 1.0 && h >= 1.0).then(|| sv::rectangle(x0, y0, x1, y1)),
        ShapeKind::RoundedRectangle => {
            (w >= 1.0 && h >= 1.0).then(|| sv::rounded_rectangle(x0, y0, x1, y1, app.shape_corner))
        }
        ShapeKind::Ellipse => (w >= 1.0 && h >= 1.0)
            .then(|| sv::ellipse((x0 + x1) / 2.0, (y0 + y1) / 2.0, w / 2.0, h / 2.0)),
        ShapeKind::Polygon | ShapeKind::Star => {
            let r = (b.0 - a.0).hypot(b.1 - a.1);
            if r < 1.0 {
                return None;
            }
            let mut angle = (b.1 - a.1).atan2(b.0 - a.0).to_degrees() + 90.0;
            if shift {
                angle = (angle / 15.0).round() * 15.0;
            }
            Some(if kind == ShapeKind::Polygon {
                sv::polygon(a.0, a.1, r, app.shape_sides, angle)
            } else {
                sv::star(a.0, a.1, r, r * app.star_ratio, app.shape_sides, angle)
            })
        }
        ShapeKind::Line => {
            let mut e = b;
            if shift {
                let (dx, dy) = (b.0 - a.0, b.1 - a.1);
                let len = dx.hypot(dy);
                let snapped = ((dy.atan2(dx).to_degrees()) / 45.0).round() * 45.0;
                e = (
                    a.0 + len * snapped.to_radians().cos(),
                    a.1 + len * snapped.to_radians().sin(),
                );
            }
            ((e.0 - a.0).hypot(e.1 - a.1) >= 1.0).then(|| sv::line(a.0, a.1, e.0, e.1))
        }
    }
}

/// A canvas point pulled onto the snap lines (unless Alt is held).
fn snapped(app: &mut Ui, ui: &egui::Ui, xf: Xf, p: (f32, f32), exclude: &[LayerId]) -> (f32, f32) {
    let alt = ui.input(|i| i.modifiers.alt);
    app.snap_point(p, exclude, xf.zoom, alt)
}

/// Dragging out a shape.
pub fn shape_input(response: &egui::Response, ui: &egui::Ui, app: &mut Ui, xf: Xf) {
    use egui::PointerButton::Primary;
    if response.drag_started_by(Primary)
        && let Some(pos) = ui.input(|i| i.pointer.press_origin())
    {
        let p = snapped(app, ui, xf, xf.to_doc(pos), &[]);
        app.shape_drag = Some((p, p));
    }
    if let Some((a, _)) = app.shape_drag {
        if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
            let b = snapped(app, ui, xf, xf.to_doc(pos), &[]);
            app.shape_drag = Some((a, b));
        }
        if !ui.input(|i| i.pointer.primary_down()) {
            let (a, b) = app.shape_drag.take().unwrap_or((a, a));
            let (shift, alt) = ui.input(|i| (i.modifiers.shift, i.modifiers.alt));
            if let Some(path) = shape_paths(app.shape_kind, a, b, shift, alt, app) {
                let name = app.shape_kind.label();
                app.add_shape(name, vec![path]);
            }
        }
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            app.shape_drag = None;
        }
    }
}

// ============================================================ Pen tool

fn pen_data(app: &Ui, nodes: &[Node], closed: bool) -> VectorData {
    // `VectorStyle::shape` gives open paths no fill. The Pen shows the bar's Fill, so an open
    // path with three or more points takes it too (the fill closes it implicitly): build the
    // look as for a closed path, then leave the path open.
    let fill_open = !closed && app.vector_style.fill_on && nodes.len() >= 3;
    let mut data = app.vector_style.shape(vec![SubPath {
        nodes: nodes.to_vec(),
        closed: closed || fill_open,
    }]);
    if fill_open {
        data.paths[0].closed = false;
    }
    data
}

/// Finishes the path being drawn (when it has at least two points) and makes it a shape.
pub fn finish_pen(app: &mut Ui, closed: bool) {
    let Some(pen) = app.pen.take() else { return };
    if pen.nodes.len() >= 2 {
        let data = pen_data(app, &pen.nodes, closed && pen.nodes.len() >= 3);
        app.add_shape_data("Path", data);
    }
}

/// Click for a corner point, click and drag for a smooth one; click the first point to close;
/// Enter or double-click to finish; Esc to cancel; Backspace removes the last point.
pub fn pen_input(response: &egui::Response, ui: &egui::Ui, app: &mut Ui, xf: Xf) {
    use egui::PointerButton::Primary;
    // Snapped before the pen is borrowed; hovering shows which lines a click would land on.
    let to_snapped =
        |app: &mut Ui, pos: Option<Pos2>| pos.map(|p| snapped(app, ui, xf, xf.to_doc(p), &[]));
    let at_press = to_snapped(app, ui.input(|i| i.pointer.press_origin()));
    let at_pointer = to_snapped(app, ui.input(|i| i.pointer.interact_pos()));
    let pen = app.pen.get_or_insert_with(PenState::default);
    let first_hit = |nodes: &[Node], pos: Pos2| {
        nodes.len() >= 3
            && nodes
                .first()
                .is_some_and(|n| xf.to_screen(n.x, n.y).distance(pos) <= GRAB)
    };

    if response.drag_started_by(Primary)
        && let Some(pos) = ui.input(|i| i.pointer.press_origin())
    {
        if first_hit(&pen.nodes, pos) {
            finish_pen(app, true);
            return;
        }
        let (x, y) = at_press.unwrap_or_else(|| xf.to_doc(pos));
        pen.nodes.push(Node::corner(x, y));
        pen.pulling = true;
    } else if response.clicked_by(Primary)
        && let Some(pos) = ui.input(|i| i.pointer.interact_pos())
    {
        if first_hit(&pen.nodes, pos) {
            finish_pen(app, true);
            return;
        }
        let (x, y) = at_pointer.unwrap_or_else(|| xf.to_doc(pos));
        pen.nodes.push(Node::corner(x, y));
    }
    if response.double_clicked_by(Primary) {
        // The second click of the double-click added a point on top of the first.
        pen.nodes.pop();
        finish_pen(app, false);
        return;
    }
    if pen.pulling {
        if let (Some(pos), Some(last)) =
            (ui.input(|i| i.pointer.interact_pos()), pen.nodes.last_mut())
        {
            let (px, py) = xf.to_doc(pos);
            if (px - last.x).hypot(py - last.y) > 3.0 / xf.zoom {
                *last = Node::smooth(last.x, last.y, px - last.x, py - last.y);
            }
        }
        if !ui.input(|i| i.pointer.primary_down()) {
            pen.pulling = false;
        }
    }
    let (enter, escape, back) = ui.input(|i| {
        (
            i.key_pressed(egui::Key::Enter),
            i.key_pressed(egui::Key::Escape),
            i.key_pressed(egui::Key::Backspace),
        )
    });
    if enter {
        finish_pen(app, false);
    } else if escape {
        app.pen = None;
    } else if back {
        pen.nodes.pop();
    }
}

// ============================================================ Node tool: selection and operations

impl Ui {
    /// The selected nodes of the selected shape (the rubber band and Shift-click make several;
    /// otherwise the active node). Not checked against the shape: bad entries are ignored by
    /// the operations.
    pub fn selected_nodes(&self) -> Vec<sv::NodeRef> {
        if self.node_multi_for.is_some() && self.node_multi_for != self.selected {
            return Vec::new(); // the selection belongs to another shape
        }
        let mut v = self.node_multi.clone();
        if v.is_empty()
            && let Some(s) = self.node_sel
            && s.part == Part::Node
        {
            v.push((s.path, s.node));
        }
        v
    }

    pub fn is_node_selected(&self, path: usize, node: usize) -> bool {
        self.selected_nodes().contains(&(path, node))
    }

    /// Makes `nodes` the selection (the last one is the active node).
    pub fn set_node_selection(&mut self, id: LayerId, nodes: Vec<sv::NodeRef>) {
        self.node_sel = nodes.last().map(|&(path, node)| NodeSel {
            path,
            node,
            part: Part::Node,
        });
        self.node_multi_for = Some(id);
        self.node_multi = nodes;
    }

    pub fn clear_node_selection(&mut self) {
        self.node_sel = None;
        self.node_multi.clear();
        self.node_multi_for = None;
    }

    fn node_shape(&mut self) -> Option<(LayerId, VectorData)> {
        let id = self.selected.filter(|&id| self.doc.vector(id).is_some())?;
        if self.doc.layer(id).is_some_and(|l| l.locked) {
            self.message = Some("The shape layer is locked".into());
            return None;
        }
        Some((id, self.doc.vector(id)?.clone()))
    }

    /// Puts `data` into the shape as one undo step (the layer goes when no path is left).
    fn finish_node_edit(&mut self, id: LayerId, data: VectorData, label: &'static str) {
        if data.paths.is_empty() {
            self.exec(RemoveLayer::new(id));
            self.selected = None;
            self.clear_node_selection();
            return;
        }
        self.begin_vector_edit(id);
        self.live_vector(id, &data);
        self.commit_vector_edit(label);
    }

    /// Runs a node operation on the selected shape and its selected nodes: one undo step.
    /// The node selection is kept for operations that do not renumber nodes.
    pub fn node_op(&mut self, op: sv::PathOp, label: &'static str) {
        let Some((id, mut data)) = self.node_shape() else {
            return;
        };
        let sel = self.selected_nodes();
        match sv::apply_op(&mut data.paths, &op, &sel) {
            Ok(_) => {
                let keep = matches!(
                    op,
                    sv::PathOp::Kind(_)
                        | sv::PathOp::SmoothHandles
                        | sv::PathOp::Reverse
                        | sv::PathOp::EdgeStroke { .. }
                );
                self.finish_node_edit(id, data, label);
                if !keep {
                    self.clear_node_selection();
                }
            }
            Err(why) => self.message = Some(format!("{label}: {why}")),
        }
    }

    /// The stroke state of the segments between the selected neighbouring nodes: `None` when
    /// no such segment is selected, else whether every one of them is hidden.
    pub fn selected_edges_hidden(&self) -> Option<bool> {
        let id = self.selected?;
        let v = self.doc.vector(id)?;
        let segs = sv::selected_segments(&v.paths, &self.selected_nodes());
        (!segs.is_empty()).then(|| segs.iter().all(|&(p, s)| v.paths[p].edge_hidden(s)))
    }

    /// Hides the stroke on the segments between the selected neighbouring nodes, or shows it
    /// again when all of them are hidden: one undo step, the node selection stays.
    pub fn toggle_selected_edges(&mut self) {
        let Some(hidden) = self.selected_edges_hidden() else {
            self.message = Some("Select two neighbouring nodes of a path first".into());
            return;
        };
        if hidden {
            self.node_op(
                sv::PathOp::EdgeStroke { hidden: false },
                "Show stroke on segment",
            );
        } else {
            self.node_op(
                sv::PathOp::EdgeStroke { hidden: true },
                "Hide stroke on segment",
            );
        }
    }

    /// Hides or shows the stroke of segment `seg` of path `path` of the shape layer `id` (the
    /// fill and the nodes stay as they are): one undo step.
    pub fn set_segment_stroke(
        &mut self,
        id: LayerId,
        path: usize,
        seg: usize,
        hidden: bool,
    ) -> Result<(), String> {
        let mut data = self
            .doc
            .vector(id)
            .cloned()
            .ok_or_else(|| format!("layer {} is not a shape layer", id.0))?;
        if self.doc.layer(id).is_some_and(|l| l.locked) {
            return Err("the shape layer is locked".into());
        }
        let p = data
            .paths
            .get_mut(path)
            .ok_or_else(|| format!("the shape has no path {path}"))?;
        let count = p.segment_count();
        if !p.set_edge_hidden(seg, hidden) {
            return Err(format!(
                "path {path} has no segment {seg} (it has {count}, counted from 0)"
            ));
        }
        self.finish_node_edit(
            id,
            data,
            if hidden {
                "Hide stroke on segment"
            } else {
                "Show stroke on segment"
            },
        );
        Ok(())
    }

    pub fn node_simplify(&mut self) {
        let tolerance = self.node_opts.tolerance;
        self.node_op(sv::PathOp::Simplify { tolerance }, "Simplify path");
    }

    pub fn node_offset(&mut self) {
        let o = self.node_opts;
        let join = if o.miter {
            sv::OffsetJoin::Miter(4.0)
        } else {
            sv::OffsetJoin::Round
        };
        self.node_op(
            sv::PathOp::Offset {
                distance: o.distance,
                join,
            },
            "Offset path",
        );
    }

    /// Turns the outline of the selected shape into a filled shape.
    pub fn expand_stroke_selected(&mut self) {
        let Some((id, mut data)) = self.node_shape() else {
            return;
        };
        let Some(stroke) = data.stroke.clone() else {
            self.message = Some("The shape has no outline to expand".into());
            return;
        };
        let outlines = sv::expand_stroke(&data.paths, &stroke);
        if outlines.is_empty() {
            self.message = Some("The outline cannot be expanded".into());
            return;
        }
        data.paths = outlines;
        data.fill = Some(stroke.paint);
        data.stroke = None;
        data.fill_rule = FillRule::NonZero;
        self.finish_node_edit(id, data, "Expand stroke");
        self.clear_node_selection();
    }

    pub fn node_align(&mut self, how: sv::Align) {
        let Some((id, mut data)) = self.node_shape() else {
            return;
        };
        let sel = self.selected_nodes();
        if sv::align_nodes(&mut data.paths, &sel, how) {
            self.finish_node_edit(id, data, "Align nodes");
        } else {
            self.message = Some("Select two or more nodes to align".into());
        }
    }

    pub fn node_distribute(&mut self, horizontal: bool) {
        let Some((id, mut data)) = self.node_shape() else {
            return;
        };
        let sel = self.selected_nodes();
        if sv::distribute_nodes(&mut data.paths, &sel, horizontal) {
            self.finish_node_edit(id, data, "Distribute nodes");
        } else {
            self.message = Some("Select three or more nodes to space out".into());
        }
    }

    /// Moves the selected nodes by `(dx, dy)` canvas pixels (arrow keys): one undo step.
    pub fn nudge_nodes(&mut self, dx: f32, dy: f32) {
        let Some((id, mut data)) = self.node_shape() else {
            return;
        };
        let (Some(a), Some(b)) = (self.to_shape(id, (0.0, 0.0)), self.to_shape(id, (dx, dy)))
        else {
            return;
        };
        let sel = self.selected_nodes();
        sv::move_nodes(&mut data.paths, &sel, b.0 - a.0, b.1 - a.1);
        self.finish_node_edit(id, data, "Move nodes");
    }
}

// ============================================================ Node tool

fn collinear(node: &Node) -> bool {
    match (node.h_in, node.h_out) {
        (Some(a), Some(b)) => {
            let (ax, ay) = (a.0 - node.x, a.1 - node.y);
            let (bx, by) = (b.0 - node.x, b.1 - node.y);
            let cross = ax * by - ay * bx;
            let dot = ax * bx + ay * by;
            cross.abs() <= 1e-3 * (ax.hypot(ay) * bx.hypot(by)).max(1e-6) && dot < 0.0
        }
        _ => false,
    }
}

/// Moves one part of a node. A node takes its handles along; pulling a handle of a smooth node
/// turns the opposite handle with it (keeping its length) unless `independent`.
fn move_part(data: &mut VectorData, sel: NodeSel, to: (f32, f32), independent: bool) {
    let Some(node) = data
        .paths
        .get_mut(sel.path)
        .and_then(|p| p.nodes.get_mut(sel.node))
    else {
        return;
    };
    match sel.part {
        Part::Node => {
            let (dx, dy) = (to.0 - node.x, to.1 - node.y);
            node.x = to.0;
            node.y = to.1;
            node.h_in = node.h_in.map(|h| (h.0 + dx, h.1 + dy));
            node.h_out = node.h_out.map(|h| (h.0 + dx, h.1 + dy));
        }
        Part::HandleIn | Part::HandleOut => {
            let smooth = !independent && collinear(node);
            let (mine, other) = if sel.part == Part::HandleOut {
                (&mut node.h_out, node.h_in)
            } else {
                (&mut node.h_in, node.h_out)
            };
            *mine = Some(to);
            if smooth && let Some(o) = other {
                let len = (o.0 - node.x).hypot(o.1 - node.y);
                let (dx, dy) = (node.x - to.0, node.y - to.1);
                let d = dx.hypot(dy);
                if d > 1e-4 {
                    let mirrored = (node.x + dx / d * len, node.y + dy / d * len);
                    if sel.part == Part::HandleOut {
                        node.h_in = Some(mirrored);
                    } else {
                        node.h_out = Some(mirrored);
                    }
                }
            }
        }
    }
}

/// Splits segment `seg` of subpath `path` at parameter `t`, adding a node there that keeps the
/// curve exactly the same.
pub fn insert_node(data: &mut VectorData, path: usize, seg: usize, t: f32) -> Option<usize> {
    let p = data.paths.get_mut(path)?;
    let count = p.nodes.len();
    let (ai, bi) = (seg, (seg + 1) % count);
    if seg >= count || (!p.closed && seg + 1 >= count) {
        return None;
    }
    let (a, b) = (p.nodes[ai], p.nodes[bi]);
    let pa = (a.x, a.y);
    let pb = (b.x, b.y);
    let lerp = |p: (f32, f32), q: (f32, f32)| (p.0 + (q.0 - p.0) * t, p.1 + (q.1 - p.1) * t);
    let new = if a.h_out.is_none() && b.h_in.is_none() {
        let m = lerp(pa, pb);
        Node::corner(m.0, m.1)
    } else {
        // De Casteljau: the same curve in two halves.
        let c1 = a.h_out.unwrap_or(pa);
        let c2 = b.h_in.unwrap_or(pb);
        let (q0, q1, q2) = (lerp(pa, c1), lerp(c1, c2), lerp(c2, pb));
        let (r0, r1) = (lerp(q0, q1), lerp(q1, q2));
        let m = lerp(r0, r1);
        p.nodes[ai].h_out = Some(q0);
        p.nodes[bi].h_in = Some(q2);
        Node {
            x: m.0,
            y: m.1,
            h_in: Some(r0),
            h_out: Some(r1),
            hide_edge: false,
        }
    };
    // Both halves keep the stroke visibility of the segment that was split.
    let new = Node {
        hide_edge: a.hide_edge,
        ..new
    };
    let at = seg + 1;
    p.nodes.insert(at, new);
    Some(at)
}

/// Turns a node into a sharp corner (no handles).
pub fn make_corner(data: &mut VectorData, sel: NodeSel) {
    if let Some(n) = data
        .paths
        .get_mut(sel.path)
        .and_then(|p| p.nodes.get_mut(sel.node))
    {
        n.h_in = None;
        n.h_out = None;
    }
}

/// Gives a node smooth handles pointing along the line between its neighbours.
pub fn make_smooth(data: &mut VectorData, sel: NodeSel) {
    let Some(p) = data.paths.get_mut(sel.path) else {
        return;
    };
    let count = p.nodes.len();
    if count < 2 || sel.node >= count {
        return;
    }
    let prev = if sel.node > 0 {
        Some(p.nodes[sel.node - 1])
    } else {
        p.closed.then(|| p.nodes[count - 1])
    };
    let next = if sel.node + 1 < count {
        Some(p.nodes[sel.node + 1])
    } else {
        p.closed.then(|| p.nodes[0])
    };
    let n = &mut p.nodes[sel.node];
    let (a, b) = (
        prev.map_or((n.x, n.y), |q| (q.x, q.y)),
        next.map_or((n.x, n.y), |q| (q.x, q.y)),
    );
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let d = dx.hypot(dy);
    if d < 1e-4 {
        return;
    }
    let reach = [prev, next]
        .iter()
        .flatten()
        .map(|q| (q.x - n.x).hypot(q.y - n.y))
        .fold(f32::MAX, f32::min)
        / 3.0;
    let chord = (dx / d, dy / d);
    // A node that already has handles keeps their lengths and only gets one shared direction
    // (the average of the two tangents), so a pronounced curve is straightened, not flattened.
    let unit = |v: (f32, f32)| {
        let l = v.0.hypot(v.1);
        (l > 1e-4).then(|| (v.0 / l, v.1 / l))
    };
    let out_v = n.h_out.map(|h| (h.0 - n.x, h.1 - n.y));
    let in_v = n.h_in.map(|h| (n.x - h.0, n.y - h.1));
    let tangent = match (out_v.and_then(unit), in_v.and_then(unit)) {
        (Some(a), Some(b)) => unit((a.0 + b.0, a.1 + b.1)).unwrap_or(a),
        (Some(a), None) | (None, Some(a)) => a,
        (None, None) => chord,
    };
    let len_out = out_v.map_or(reach, |v| v.0.hypot(v.1));
    let len_in = in_v.map_or(reach, |v| v.0.hypot(v.1));
    n.h_in = Some((n.x - tangent.0 * len_in, n.y - tangent.1 * len_in));
    n.h_out = Some((n.x + tangent.0 * len_out, n.y + tangent.1 * len_out));
    // An endpoint of an open path has no segment on the gap side: no handle there.
    if prev.is_none() {
        n.h_in = None;
    }
    if next.is_none() {
        n.h_out = None;
    }
}

/// The handles of node `index` that shape a segment and so can be shown and dragged: on an
/// open path the first node's incoming and the last node's outgoing handle face the gap and
/// change nothing.
fn live_handles(path: &nvp_core::vector::SubPath, index: usize) -> [(Part, Option<(f32, f32)>); 2] {
    let n = &path.nodes[index];
    let open = !path.closed;
    [
        (
            Part::HandleIn,
            if open && index == 0 { None } else { n.h_in },
        ),
        (
            Part::HandleOut,
            if open && index + 1 == path.nodes.len() {
                None
            } else {
                n.h_out
            },
        ),
    ]
}

/// Which node or handle of shape `id` is within reach of screen point `pos`. Handles of the
/// selected node come first.
fn grab_part(app: &Ui, id: LayerId, pos: Pos2, xf: Xf) -> Option<NodeSel> {
    let v = app.doc.vector(id)?;
    let screen = |p: (f32, f32)| {
        let c = app.shape_to_canvas(id, p)?;
        Some(xf.to_screen(c.0, c.1))
    };
    let near = |p: (f32, f32)| screen(p).is_some_and(|s| s.distance(pos) <= GRAB);
    for (path, node) in app.selected_nodes() {
        if let Some(p) = v.paths.get(path)
            && node < p.nodes.len()
        {
            for (part, h) in live_handles(p, node) {
                if h.is_some_and(near) {
                    return Some(NodeSel { path, node, part });
                }
            }
        }
    }
    for (pi, path) in v.paths.iter().enumerate() {
        for (ni, n) in path.nodes.iter().enumerate() {
            if near((n.x, n.y)) {
                return Some(NodeSel {
                    path: pi,
                    node: ni,
                    part: Part::Node,
                });
            }
        }
    }
    None
}

/// Selecting and dragging nodes and handles of the selected shape; double-click on the outline
/// adds a node; click another shape to switch to it.
pub fn node_input(response: &egui::Response, ui: &egui::Ui, app: &mut Ui, xf: Xf) {
    use egui::PointerButton::Primary;
    let alt = ui.input(|i| i.modifiers.alt);
    let shift = ui.input(|i| i.modifiers.shift);
    let layer = app.selected.filter(|&id| app.doc.vector(id).is_some());
    edge_menu(response, app, xf, layer);

    if response.drag_started_by(Primary)
        && let (Some(id), Some(pos)) = (layer, ui.input(|i| i.pointer.press_origin()))
        && let Some(sel) = grab_part(app, id, pos, xf)
    {
        // Dragging a node that is part of the selection moves them all; one that is not
        // becomes the selection (Shift adds it).
        if sel.part == Part::Node {
            let mut nodes = app.selected_nodes();
            let here = (sel.path, sel.node);
            if !nodes.contains(&here) {
                if !shift {
                    nodes.clear();
                }
                nodes.push(here);
            }
            app.set_node_selection(id, nodes);
            if let Some(s) = &mut app.node_sel {
                (s.path, s.node) = here;
            }
        } else {
            app.node_sel = Some(sel);
        }
        app.node_dragging = true;
        app.begin_vector_edit(id);
    } else if response.drag_started_by(Primary)
        && let (Some(id), Some(pos)) = (layer, ui.input(|i| i.pointer.press_origin()))
        && let Some(handle) = grab_gradient(app, id, pos, xf)
    {
        app.grad_drag = Some(handle);
        app.begin_vector_edit(id);
    } else if response.drag_started_by(Primary)
        && layer.is_some()
        && let Some(pos) = ui.input(|i| i.pointer.press_origin())
    {
        app.node_band = Some((pos, pos));
    }
    if let Some((start, _)) = app.node_band {
        if let Some(now) = ui.input(|i| i.pointer.interact_pos()) {
            app.node_band = Some((start, now));
        }
        if !ui.input(|i| i.pointer.primary_down()) {
            let band = egui::Rect::from_two_pos(start, app.node_band.map_or(start, |b| b.1));
            app.node_band = None;
            if let Some(id) = layer {
                let mut picked = if shift {
                    app.selected_nodes()
                } else {
                    Vec::new()
                };
                if let Some(v) = app.doc.vector(id) {
                    for (pi, path) in v.paths.iter().enumerate() {
                        for (ni, n) in path.nodes.iter().enumerate() {
                            let inside = app
                                .shape_to_canvas(id, (n.x, n.y))
                                .is_some_and(|c| band.contains(xf.to_screen(c.0, c.1)));
                            if inside && !picked.contains(&(pi, ni)) {
                                picked.push((pi, ni));
                            }
                        }
                    }
                }
                app.set_node_selection(id, picked);
            }
        }
        return;
    }
    if let Some((target, handle)) = app.grad_drag {
        if let (Some(id), Some(pos)) = (layer, ui.input(|i| i.pointer.interact_pos()))
            && let Some(at) = app.to_shape(id, xf.to_doc(pos))
            && let Some(mut data) = app.doc.vector(id).cloned()
        {
            move_gradient_of(&mut data, target, handle, at);
            app.live_vector(id, &data);
        }
        if !ui.input(|i| i.pointer.primary_down()) {
            app.grad_drag = None;
            app.commit_vector_edit("Edit gradient");
        }
        return;
    }
    if app.node_dragging {
        // Points snap to the lines; handles are left free.
        let pointer = ui.input(|i| i.pointer.interact_pos()).map(|pos| {
            let at = xf.to_doc(pos);
            match (app.node_sel, layer) {
                (Some(sel), Some(id)) if sel.part == Part::Node => snapped(app, ui, xf, at, &[id]),
                _ => at,
            }
        });
        if let (Some(id), Some(sel), Some(at)) = (layer, app.node_sel, pointer)
            && let Some(target) = app.to_shape(id, at)
            && let Some(mut data) = app.doc.vector(id).cloned()
        {
            if sel.part == Part::Node {
                // Every selected node moves by what the grabbed one moved.
                let start = app
                    .vector_edit
                    .iter()
                    .find(|e| e.layer == id)
                    .and_then(|e| e.data.paths.get(sel.path))
                    .and_then(|p| p.nodes.get(sel.node))
                    .map(|n| (n.x, n.y));
                let base = app
                    .vector_edit
                    .iter()
                    .find(|e| e.layer == id)
                    .map(|e| e.data.clone());
                if let (Some(start), Some(base)) = (start, base) {
                    data = base;
                    let nodes = app.selected_nodes();
                    sv::move_nodes(
                        &mut data.paths,
                        &nodes,
                        target.0 - start.0,
                        target.1 - start.1,
                    );
                }
            } else {
                move_part(&mut data, sel, target, alt);
            }
            app.live_vector(id, &data);
        }
        if !ui.input(|i| i.pointer.primary_down()) {
            app.node_dragging = false;
            app.commit_vector_edit("Edit shape");
        }
        return;
    }
    if response.double_clicked_by(Primary)
        && let (Some(id), Some(pos)) = (layer, ui.input(|i| i.pointer.interact_pos()))
        && let Some(sp) = app.to_shape(id, xf.to_doc(pos))
        && let Some(mut data) = app.doc.vector(id).cloned()
        && let Some((d, path, seg, t)) = sv::distance_to_outline(&data, sp)
        && d * xf.zoom <= GRAB
        && let Some(at) = insert_node(&mut data, path, seg, t)
    {
        app.begin_vector_edit(id);
        app.live_vector(id, &data);
        app.commit_vector_edit("Add node");
        app.node_sel = Some(NodeSel {
            path,
            node: at,
            part: Part::Node,
        });
        return;
    }
    if response.clicked_by(Primary)
        && let Some(pos) = ui.input(|i| i.pointer.interact_pos())
    {
        if let Some(id) = layer
            && let Some(sel) = grab_part(app, id, pos, xf)
        {
            if sel.part == Part::Node {
                let here = (sel.path, sel.node);
                let mut nodes = if shift {
                    app.selected_nodes()
                } else {
                    Vec::new()
                };
                if let Some(at) = nodes.iter().position(|&n| n == here) {
                    nodes.remove(at); // Shift-click on a selected node lets go of it
                } else {
                    nodes.push(here);
                }
                app.set_node_selection(id, nodes);
            } else {
                app.node_sel = Some(sel);
            }
        } else if let Some(hit) = app.shape_at(xf.to_doc(pos), GRAB / xf.zoom) {
            if !shift || Some(hit) != layer {
                app.selected = Some(hit);
                app.clear_node_selection();
            }
        } else if !shift {
            app.clear_node_selection();
        }
    }
}

/// The id of the Node tool's segment menu (a right click on an outline segment).
pub(crate) const EDGE_MENU: &str = "node_edge_menu";

/// The segment `(path, segment)` of shape `id` under the screen point `pos`, within reach.
pub(crate) fn segment_at(app: &Ui, id: LayerId, pos: Pos2, xf: Xf) -> Option<(usize, usize)> {
    let sp = app.to_shape(id, xf.to_doc(pos))?;
    let data = app.doc.vector(id)?;
    let (d, path, seg, _) = sv::distance_to_outline(data, sp)?;
    (d * xf.zoom <= GRAB).then_some((path, seg))
}

/// A right click on a segment of the selected shape opens a small menu to hide or show the
/// stroke of that segment; a right click elsewhere closes it.
fn edge_menu(response: &egui::Response, app: &mut Ui, xf: Xf, layer: Option<LayerId>) {
    let key = egui::Id::new(EDGE_MENU);
    let ctx = response.ctx.clone();
    let mut set = None;
    if response.secondary_clicked() {
        let hit = layer.and_then(|id| {
            let pos = response.interact_pointer_pos()?;
            segment_at(app, id, pos, xf).map(|(p, s)| (id, p, s))
        });
        if let Some(t) = hit {
            ctx.data_mut(|d| d.insert_temp(key, t));
        }
        set = Some(egui::SetOpenCommand::Bool(hit.is_some()));
    } else if response.clicked() {
        set = Some(egui::SetOpenCommand::Bool(false));
    }
    let target = ctx.data(|d| d.get_temp::<(LayerId, usize, usize)>(key));
    egui::Popup::menu(response)
        .id(key)
        .open_memory(set)
        .at_pointer_fixed()
        .show(|ui| {
            let Some((id, path, seg)) = target else {
                return;
            };
            let hidden = app
                .doc
                .vector(id)
                .and_then(|v| v.paths.get(path))
                .is_some_and(|p| p.edge_hidden(seg));
            let label = if hidden {
                "Show stroke on segment"
            } else {
                "Hide stroke on segment"
            };
            if ui.button(label).clicked() {
                if let Err(e) = app.set_segment_stroke(id, path, seg, !hidden) {
                    app.message = Some(format!("{label}: {e}"));
                }
                ui.close();
            }
        });
}

/// Each segment of `v` whose stroke is hidden, as a two-node open path (for the dashed guide).
pub(crate) fn hidden_segments(v: &VectorData) -> Vec<SubPath> {
    let mut out = Vec::new();
    for p in &v.paths {
        let n = p.nodes.len();
        for s in (0..p.segment_count()).filter(|&s| p.edge_hidden(s)) {
            let (mut a, mut b) = (p.nodes[s], p.nodes[(s + 1) % n]);
            a.hide_edge = false;
            b.hide_edge = false;
            out.push(SubPath {
                nodes: vec![a, b],
                closed: false,
            });
        }
    }
    out
}

/// Deletes the selected nodes of the selected shape, keeping its shape as well as it can (the
/// shape layer goes when no path is left).
pub fn delete_selected_node(app: &mut Ui) {
    app.node_op(sv::PathOp::DeleteNodes, "Delete nodes");
}

/// Changes the selected node's kind (corner / smooth), or closes or opens its path.
pub fn edit_selected_node(app: &mut Ui, what: NodeEdit) {
    let Some(id) = app.selected else {
        return;
    };
    let nodes = app.selected_nodes();
    let Some(mut data) = app.doc.vector(id).cloned() else {
        return;
    };
    if nodes.is_empty() {
        return;
    }
    let mut toggled = None;
    for &(path, node) in &nodes {
        let sel = NodeSel {
            path,
            node,
            part: Part::Node,
        };
        match what {
            NodeEdit::Corner => make_corner(&mut data, sel),
            NodeEdit::Smooth => make_smooth(&mut data, sel),
            NodeEdit::ToggleClosed => {
                if let Some(p) = data.paths.get_mut(path)
                    && (p.closed || p.nodes.len() >= 3)
                {
                    p.closed = !p.closed;
                    toggled = Some(p.closed);
                }
            }
        }
    }
    app.begin_vector_edit(id);
    app.live_vector(id, &data);
    app.commit_vector_edit("Edit node");
    if let Some(closed) = toggled {
        app.message = Some(if closed { "Path closed" } else { "Path opened" }.into());
    }
}

/// Label of the Open/Close button: the action it will do on the active node's path.
fn toggle_closed_label(app: &Ui) -> &'static str {
    let closed = app
        .selected
        .zip(app.selected_nodes().first().copied())
        .and_then(|(id, (path, _))| app.doc.vector(id)?.paths.get(path).map(|p| p.closed));
    if closed == Some(true) {
        "Open path"
    } else {
        "Close path"
    }
}

/// The Node tool's part of the options bar.
pub fn node_options(ui: &mut egui::Ui, app: &mut Ui) {
    let shape = app.selected.is_some_and(|id| app.doc.vector(id).is_some());
    let count = app.selected_nodes().len();
    let one = shape && count >= 1;
    for (label, what) in [
        ("Corner", NodeEdit::Corner),
        ("Smooth", NodeEdit::Smooth),
        (toggle_closed_label(app), NodeEdit::ToggleClosed),
    ] {
        let enabled = one && (count == 1 || what != NodeEdit::ToggleClosed);
        let hint = match what {
            NodeEdit::Corner => "Sharp corner: remove the handles of the selected nodes",
            NodeEdit::Smooth => "Smooth: curved handles through the selected nodes",
            NodeEdit::ToggleClosed => "Close or open the path of the selected node",
        };
        if ui
            .add_enabled(enabled, egui::Button::new(label))
            .on_hover_text(hint)
            .clicked()
        {
            edit_selected_node(app, what);
        }
    }
    if ui
        .add_enabled(one, egui::Button::new("Delete node"))
        .on_hover_text("Delete the selected nodes and keep the curve (Delete key)")
        .clicked()
    {
        delete_selected_node(app);
    }
    ui.separator();
    if ui
        .add_enabled(count == 2, egui::Button::new("Join"))
        .on_hover_text("Join two selected end nodes (the same path: close it)")
        .clicked()
    {
        app.node_op(sv::PathOp::Join { average: false }, "Join nodes");
    }
    if ui
        .add_enabled(count == 2, egui::Button::new("Join at middle"))
        .on_hover_text("Join two selected end nodes into one node between them")
        .clicked()
    {
        app.node_op(sv::PathOp::Join { average: true }, "Join nodes");
    }
    if ui
        .add_enabled(one, egui::Button::new("Break"))
        .on_hover_text("Break the path at the selected nodes")
        .clicked()
    {
        app.node_op(sv::PathOp::Break, "Break path");
    }
    if ui
        .add_enabled(shape, egui::Button::new("Reverse"))
        .on_hover_text("Turn the path round (the first node becomes the last)")
        .clicked()
    {
        app.node_op(sv::PathOp::Reverse, "Reverse path");
    }
    let edges = app.selected_edges_hidden();
    let edge_label = if edges == Some(true) {
        "Show stroke on segment"
    } else {
        "Hide stroke on segment"
    };
    if ui
        .add_enabled(edges.is_some(), egui::Button::new(edge_label))
        .on_hover_text(
            "Hide or show the outline of the segment between two selected neighbouring nodes; \
             the shape keeps its fill and nodes (also: right-click the segment)",
        )
        .on_disabled_hover_text("Select two neighbouring nodes of a path")
        .clicked()
    {
        app.toggle_selected_edges();
    }
    ui.separator();
    if ui
        .add_enabled(shape, egui::Button::new("Simplify"))
        .on_hover_text("Fewer nodes within the tolerance (the paths of the selected nodes, or all)")
        .clicked()
    {
        app.node_simplify();
    }
    ui.add_field(
        egui::DragValue::new(&mut app.node_opts.tolerance)
            .range(0.05..=200.0)
            .speed(0.05)
            .suffix(" px"),
    )
    .named("Simplify tolerance");
    ui.separator();
    if ui
        .add_enabled(shape, egui::Button::new("Offset"))
        .on_hover_text("An outline this far out (negative: in)")
        .clicked()
    {
        app.node_offset();
    }
    ui.add_field(
        egui::DragValue::new(&mut app.node_opts.distance)
            .range(-5000.0..=5000.0)
            .suffix(" px"),
    )
    .named("Offset distance");
    ui.checkbox(&mut app.node_opts.miter, "Sharp")
        .on_hover_text("Offset with sharp corners instead of round ones");
    if ui
        .add_enabled(shape, egui::Button::new("Expand stroke"))
        .on_hover_text("Turn the outline into a filled shape")
        .clicked()
    {
        app.expand_stroke_selected();
    }
    ui.separator();
    ui.add_enabled_ui(count >= 2, |ui| {
        ui.menu_button("Align nodes", |ui| {
            for (label, how) in [
                ("Left", sv::Align::Left),
                ("Centre", sv::Align::Centre),
                ("Right", sv::Align::Right),
                ("Top", sv::Align::Top),
                ("Middle", sv::Align::Middle),
                ("Bottom", sv::Align::Bottom),
            ] {
                if ui.button(label).clicked() {
                    app.node_align(how);
                    ui.close();
                }
            }
            ui.separator();
            ui.add_enabled_ui(count >= 3, |ui| {
                if ui.button("Space evenly across").clicked() {
                    app.node_distribute(true);
                    ui.close();
                }
                if ui.button("Space evenly down").clicked() {
                    app.node_distribute(false);
                    ui.close();
                }
            });
        });
    });
    crate::menus::tool_hint(
        ui,
        "Shift-click or drag a box to select several nodes; arrow keys nudge",
    );
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeEdit {
    Corner,
    Smooth,
    ToggleClosed,
}

// ============================================================ overlay

fn polyline(painter: &egui::Painter, pts: &[(f32, f32)], closed: bool, xf: Xf, stroke: Stroke) {
    let screen: Vec<Pos2> = pts.iter().map(|p| xf.to_screen(p.0, p.1)).collect();
    if screen.len() < 2 {
        return;
    }
    painter.add(if closed {
        egui::Shape::closed_line(screen, stroke)
    } else {
        egui::Shape::line(screen, stroke)
    });
}

/// Previews and handles drawn over the canvas for the vector tools.
pub fn draw_overlay(painter: &egui::Painter, ui: &egui::Ui, app: &Ui, xf: Xf) {
    use crate::persona::Tool;
    let accent = Color32::from_rgb(0x4C, 0x9A, 0xFF);
    let preview = Stroke::new(1.5, accent);

    // The shape being dragged out.
    if let Some((a, b)) = app.shape_drag {
        let (shift, alt) = ui.input(|i| (i.modifiers.shift, i.modifiers.alt));
        if let Some(path) = shape_paths(app.shape_kind, a, b, shift, alt, app) {
            let data = VectorData {
                paths: vec![path],
                ..VectorData::default()
            };
            for (closed, pts) in sv::flatten(&data) {
                polyline(painter, &pts, closed, xf, preview);
            }
        }
    }

    // The path being drawn with the pen, with a rubber band to the pointer.
    if let Some(pen) = &app.pen {
        let mut nodes = pen.nodes.clone();
        if let (false, Some(pos), Some(last)) = (
            pen.pulling,
            ui.input(|i| i.pointer.hover_pos()),
            pen.nodes.last().copied(),
        ) {
            let (x, y) = xf.to_doc(pos);
            nodes.push(Node {
                x,
                y,
                h_in: None,
                h_out: None,
                hide_edge: false,
            });
            let _ = last;
        }
        let data = VectorData {
            paths: vec![SubPath {
                nodes: nodes.clone(),
                closed: false,
            }],
            ..VectorData::default()
        };
        for (closed, pts) in sv::flatten(&data) {
            polyline(painter, &pts, closed, xf, preview);
        }
        for n in &pen.nodes {
            let c = xf.to_screen(n.x, n.y);
            for h in [n.h_in, n.h_out].into_iter().flatten() {
                let hs = xf.to_screen(h.0, h.1);
                painter.line_segment([c, hs], Stroke::new(1.0, accent));
                painter.circle_filled(hs, 3.0, accent);
            }
            painter.rect_filled(
                egui::Rect::from_center_size(c, egui::vec2(7.0, 7.0)),
                1.0,
                Color32::WHITE,
            );
        }
        if pen.nodes.len() >= 3
            && let (Some(first), Some(hover)) =
                (pen.nodes.first(), ui.input(|i| i.pointer.hover_pos()))
        {
            let c = xf.to_screen(first.x, first.y);
            if c.distance(hover) <= GRAB {
                painter.circle_stroke(
                    c,
                    8.0,
                    Stroke::new(2.0, Color32::from_rgb(0x60, 0xE0, 0x80)),
                );
            }
        }
    }

    // The freehand line being drawn with the pencil.
    if let Some(points) = &app.pencil {
        polyline(painter, points, false, xf, preview);
    }

    // The gradient handles of the selected shape (Node tool).
    if matches!(app.tool, Tool::Node)
        && let Some(id) = app.selected
        && let Some(v) = app.doc.vector(id)
    {
        // Fill handles are round with a magenta ring; outline handles are square with an
        // orange ring, so the two can be told apart (and both are grabbable).
        for (target, ring) in [
            (GradTarget::Fill, Color32::from_rgb(0xC0, 0x40, 0xC0)),
            (GradTarget::Stroke, Color32::from_rgb(0xF0, 0x90, 0x20)),
        ] {
            let handles: Vec<Pos2> = gradient_handles_of(v, target)
                .into_iter()
                .filter_map(|(_, p)| {
                    let c = app.shape_to_canvas(id, p)?;
                    Some(xf.to_screen(c.0, c.1))
                })
                .collect();
            if let [a, b] = handles[..] {
                painter.line_segment([a, b], Stroke::new(1.0, Color32::WHITE));
                painter.line_segment([a, b], Stroke::new(1.0, Color32::BLACK));
            }
            for c in handles {
                if target == GradTarget::Fill {
                    painter.circle_filled(c, 6.0, Color32::WHITE);
                    painter.circle_stroke(c, 6.0, Stroke::new(2.0, ring));
                } else {
                    let r = egui::Rect::from_center_size(c, egui::vec2(11.0, 11.0));
                    painter.rect_filled(r, 1.0, Color32::WHITE);
                    painter.rect_stroke(r, 1.0, Stroke::new(2.0, ring), egui::StrokeKind::Middle);
                }
            }
        }
    }

    // The nodes and handles of the selected shape.
    if matches!(app.tool, Tool::Node | Tool::Corner)
        && let Some(id) = app.selected
        && let Some(v) = app.doc.vector(id)
    {
        let screen = |p: (f32, f32)| app.shape_to_canvas(id, p).map(|c| xf.to_screen(c.0, c.1));
        // Segments whose stroke is hidden are a faint dashed guide (only here, never in the
        // picture or an export); the rest of the outline is the usual solid line.
        let shown = VectorData {
            paths: nvp_core::edge_runs(&v.paths),
            ..VectorData::default()
        };
        for (closed, pts) in sv::flatten(&shown) {
            let mapped: Vec<(f32, f32)> = pts
                .iter()
                .filter_map(|&p| app.shape_to_canvas(id, p))
                .collect();
            polyline(painter, &mapped, closed, xf, Stroke::new(1.0, accent));
        }
        let guide = VectorData {
            paths: hidden_segments(v),
            ..VectorData::default()
        };
        for (_, pts) in sv::flatten(&guide) {
            let pts: Vec<Pos2> = pts
                .iter()
                .filter_map(|&p| app.shape_to_canvas(id, p))
                .map(|c| xf.to_screen(c.0, c.1))
                .collect();
            painter.extend(egui::Shape::dashed_line(
                &pts,
                Stroke::new(1.0, accent.gamma_multiply(0.55)),
                5.0,
                4.0,
            ));
        }
        let chosen = app.selected_nodes();
        for (pi, path) in v.paths.iter().enumerate() {
            for (ni, n) in path.nodes.iter().enumerate() {
                let selected = chosen.contains(&(pi, ni));
                let Some(c) = screen((n.x, n.y)) else {
                    continue;
                };
                if selected {
                    for h in live_handles(path, ni).into_iter().filter_map(|(_, h)| h) {
                        if let Some(hs) = screen(h) {
                            painter.line_segment([c, hs], Stroke::new(1.0, accent));
                            painter.circle_filled(hs, 4.0, Color32::WHITE);
                            painter.circle_stroke(hs, 4.0, Stroke::new(1.0, accent));
                        }
                    }
                }
                let r = egui::Rect::from_center_size(c, egui::vec2(8.0, 8.0));
                painter.rect_filled(r, 1.0, if selected { accent } else { Color32::WHITE });
                painter.rect_stroke(r, 1.0, Stroke::new(1.0, accent), egui::StrokeKind::Middle);
            }
        }
        if let Some((a, b)) = app.node_band {
            let band = egui::Rect::from_two_pos(a, b);
            painter.rect_filled(band, 0.0, accent.gamma_multiply(0.15));
            painter.rect_stroke(
                band,
                0.0,
                Stroke::new(1.0, accent),
                egui::StrokeKind::Middle,
            );
        }
    }
}

// ============================================================ settings controls

/// The shared colour button with the full picker (hex field, opacity) for a shape colour.
fn colour_button(ui: &mut egui::Ui, name: &str, c: &mut [u8; 4]) -> bool {
    crate::colorui::colour_popup(ui, name, c, true).changed
}

/// Fill and stroke controls. Returns whether anything changed.
pub fn style_controls(ui: &mut egui::Ui, style: &mut VectorStyle) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        changed |= ui.checkbox(&mut style.fill_on, "Fill").changed();
        if style.fill_on {
            changed |= colour_button(ui, "Fill colour", &mut style.fill);
        }
        ui.separator();
        changed |= ui.checkbox(&mut style.stroke_on, "Stroke").changed();
        if style.stroke_on {
            changed |= colour_button(ui, "Stroke colour", &mut style.stroke);
            changed |= ui
                .add_field(
                    egui::DragValue::new(&mut style.width)
                        .range(0.0..=500.0)
                        .speed(0.2)
                        .suffix(" px"),
                )
                .named("Stroke width")
                .changed();
            changed |= brush_combo(ui, "stroke_brush", &mut style.brush);
        }
    });
    changed
}

/// The kinds of brush offered: a plain line, a tapered one, and one stamp stroke per shape.
fn brush_choices() -> Vec<(String, Option<PathBrush>)> {
    let mut v = vec![
        ("Plain line".to_string(), None),
        ("Tapered".to_string(), Some(PathBrush::tapered())),
    ];
    for shape in StampShape::ALL {
        v.push((shape.label().to_string(), Some(PathBrush::stamp(shape))));
    }
    v
}

fn brush_label(b: &Option<PathBrush>) -> &'static str {
    match b {
        None => "Plain line",
        Some(PathBrush::Tapered { .. }) => "Tapered",
        Some(PathBrush::Stamp { shape, .. }) => shape.label(),
    }
}

/// The brush chooser. Changing between stamp shapes keeps the spacing and scatter settings.
pub(crate) fn brush_combo(ui: &mut egui::Ui, salt: &str, brush: &mut Option<PathBrush>) -> bool {
    let mut changed = false;
    egui::ComboBox::from_id_salt(salt)
        .selected_text(brush_label(brush))
        .width(92.0)
        .show_ui(ui, |ui| {
            for (name, preset) in brush_choices() {
                let current = brush_label(brush) == name;
                if ui.selectable_label(current, &name).clicked() && !current {
                    *brush = match (brush.clone(), preset) {
                        (
                            Some(PathBrush::Stamp {
                                spacing,
                                follow,
                                size_jitter,
                                offset_jitter,
                                seed,
                                ..
                            }),
                            Some(PathBrush::Stamp { shape, .. }),
                        ) => Some(PathBrush::Stamp {
                            shape,
                            spacing,
                            follow,
                            size_jitter,
                            offset_jitter,
                            seed,
                        }),
                        (_, preset) => preset,
                    };
                    changed = true;
                }
            }
        })
        .response
        .on_hover_text("How the line is drawn: an even line, one that tapers, or a shape repeated along the path")
        .named("Stroke brush");
    changed
}

/// The settings of the chosen brush (sliders and switches). Returns whether anything changed.
pub(crate) fn brush_params(ui: &mut egui::Ui, brush: &mut Option<PathBrush>) -> bool {
    let mut changed = false;
    match brush {
        None => {}
        Some(PathBrush::Tapered { start, end }) => {
            ui.horizontal(|ui| {
                ui.label("Taper start");
                changed |= ui
                    .add(crate::slider::Slider::new(start, 0.0..=0.5))
                    .named("Taper start")
                    .changed();
            });
            ui.horizontal(|ui| {
                ui.label("Taper end");
                changed |= ui
                    .add(crate::slider::Slider::new(end, 0.0..=0.5))
                    .named("Taper end")
                    .changed();
            });
        }
        Some(PathBrush::Stamp {
            spacing,
            follow,
            size_jitter,
            offset_jitter,
            seed,
            ..
        }) => {
            ui.horizontal(|ui| {
                ui.label("Spacing");
                changed |= ui
                    .add(crate::slider::Slider::new(spacing, 0.2..=6.0).logarithmic(true))
                    .named("Spacing")
                    .on_hover_text("Distance between the shapes, in line widths")
                    .changed();
            });
            changed |= ui.checkbox(follow, "Turn along the path").changed();
            ui.horizontal(|ui| {
                ui.label("Size variation");
                changed |= ui
                    .add(crate::slider::Slider::new(size_jitter, 0.0..=1.0))
                    .named("Size variation")
                    .changed();
            });
            ui.horizontal(|ui| {
                ui.label("Scatter");
                changed |= ui
                    .add(crate::slider::Slider::new(offset_jitter, 0.0..=1.0))
                    .named("Scatter")
                    .changed();
                if ui
                    .small_button("Shuffle")
                    .on_hover_text("A different random scatter")
                    .clicked()
                {
                    *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    changed = true;
                }
            });
        }
    }
    changed
}

/// Applies a dash pattern edit to every selected shape: a click is one undo step, a drag is
/// live and ends with the pointer (the owner of the look commits it).
pub(crate) fn apply_dash_edit(
    app: &mut Ui,
    shapes: &[LayerId],
    edit: &crate::strokeui::DashEdit,
    label: &'static str,
) {
    let dash = edit.dash.clone();
    let dotted = edit.dotted;
    let f = move |cur: &VectorData| {
        let mut d = cur.clone();
        if let Some(s) = &mut d.stroke {
            s.dash = dash.clone();
            if dotted {
                s.cap = nvp_core::LineCap::Round;
            }
        }
        d
    };
    if edit.discrete {
        app.edit_shapes(shapes, label, f);
    } else {
        app.edit_shapes_live(shapes, f);
    }
}

/// The Shape panel: the look of the selected shape (or of the next one drawn).
pub fn panel(ui: &mut egui::Ui, app: &mut Ui) {
    let Some(id) = app.selected.filter(|&id| app.doc.vector(id).is_some()) else {
        ui.weak("Next shape");
        let mut style = app.vector_style.clone();
        if style_controls(ui, &mut style) {
            app.vector_style = style;
        }
        ui.add_space(6.0);
        ui.weak("Select a shape layer to change its look.");
        return;
    };
    let Some(data) = app.doc.vector(id).cloned() else {
        return;
    };
    let shapes = app.selected_shapes();
    if shapes.len() > 1 {
        ui.colored_label(
            crate::theme::selection().gamma_multiply(2.0),
            format!(
                "{} shapes selected: changes apply to all of them",
                shapes.len()
            ),
        );
    }
    let mut style = VectorStyle::of(&data);
    let original = style.clone();
    let mut changed = style_controls(ui, &mut style);
    let mut finished = false;
    if style.stroke_on {
        ui.horizontal(|ui| {
            ui.label("Ends");
            for (cap, name) in [
                (LineCap::Butt, "Flat"),
                (LineCap::Round, "Round"),
                (LineCap::Square, "Square"),
            ] {
                if ui.selectable_label(style.cap == cap, name).clicked() {
                    style.cap = cap;
                    changed = true;
                    finished = true;
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label("Corners");
            for (join, name) in [
                (LineJoin::Miter, "Sharp"),
                (LineJoin::Round, "Round"),
                (LineJoin::Bevel, "Cut"),
            ] {
                if ui.selectable_label(style.join == join, name).clicked() {
                    style.join = join;
                    changed = true;
                    finished = true;
                }
            }
        });
        changed |= brush_params(ui, &mut style.brush);
        let extra = crate::strokeui::controls(ui, &mut style.opts, &style.brush);
        changed |= extra.changed;
        finished |= extra.changed && extra.discrete;
        if style.brush.is_none() {
            let (dash, width) = data
                .stroke
                .as_ref()
                .map_or((Vec::new(), 1.0), |s| (s.dash.clone(), s.width));
            if let Some(edit) = crate::strokeui::dash_editor(ui, &dash, width) {
                apply_dash_edit(app, &shapes, &edit, "Edit shape");
                return;
            }
            if !dash.is_empty() {
                let e = crate::strokeui::dash_offset_row(ui, &mut style.opts);
                changed |= e.changed;
            }
        }
    }
    // Text along this line: next to the line options, for any selected shape.
    if ui
        .horizontal(|ui| {
            ui.label("Text");
            crate::textpathui::line_option(ui)
        })
        .inner
    {
        app.text_on_selected_path();
        return;
    }
    let mut preset_message = None;
    let panel = fill_panel(
        ui,
        &data,
        &mut app.gradient_presets,
        &mut preset_message,
        &mut app.patterns,
    );
    if preset_message.is_some() {
        app.message = preset_message;
    }
    if let Some((new, discrete)) = panel {
        match (fill_kind(&new.fill), fill_kind(&data.fill)) {
            // Another fill type: every selected shape gets it.
            (Some(kind), old) if old != Some(kind) => {
                app.edit_shapes(&shapes, "Edit fill", |cur| with_fill_kind(cur, kind));
            }
            // A new spread goes to every selected shape that has a gradient.
            _ if fill_spread(&new.fill) != fill_spread(&data.fill) => {
                let to = fill_spread(&new.fill).unwrap_or_default();
                app.edit_shapes(&shapes, "Edit fill", |cur| {
                    let mut d = cur.clone();
                    set_fill_spread(&mut d.fill, to);
                    d
                });
            }
            // Colour stops belong to this shape's gradient only.
            _ => {
                app.begin_vector_edit(id);
                app.live_vector(id, &new);
                if discrete {
                    app.commit_vector_edit("Edit fill");
                }
            }
        }
        return;
    }
    let mut rule = data.fill_rule;
    ui.horizontal(|ui| {
        ui.label("Overlaps");
        if ui
            .selectable_label(rule == FillRule::NonZero, "Fill")
            .clicked()
        {
            rule = FillRule::NonZero;
        }
        if ui
            .selectable_label(rule == FillRule::EvenOdd, "Holes")
            .clicked()
        {
            rule = FillRule::EvenOdd;
        }
    });
    if rule != data.fill_rule {
        app.edit_shapes(&shapes, "Edit shape", |cur| VectorData {
            fill_rule: rule,
            ..cur.clone()
        });
        return;
    }
    let mut overprint = data.overprint;
    if ui
        .checkbox(&mut overprint, "Overprint (PDF)")
        .on_hover_text(
            "Print this shape's inks over what is below instead of knocking them out; only a CMYK or spot-colour PDF shows it",
        )
        .changed()
    {
        app.edit_shapes(&shapes, "Overprint", |cur| VectorData {
            overprint,
            ..cur.clone()
        });
        return;
    }
    if changed {
        app.restyle_selected(&original, &style);
    }
    // One undo step for a whole colour-picker or drag session: record once nothing is active.
    let active =
        ui.ctx().input(|i| i.pointer.any_down()) || ui.ctx().memory(|m| m.focused().is_some());
    if finished || (!app.vector_edit.is_empty() && !active && !changed) {
        app.commit_vector_edit("Edit shape");
    }
    ui.separator();
    ui.label("Combine shapes (all selected, or with the one below)");
    let can = app.shapes_to_combine().len() >= 2;
    ui.horizontal_wrapped(|ui| {
        for op in CombineOp::ALL {
            if ui
                .add_enabled(can, egui::Button::new(op.label()))
                .on_hover_text(op.hint())
                .clicked()
            {
                app.combine_shapes(op);
            }
        }
    });
    if !can {
        ui.weak("Select several shapes, or put this one directly above another shape");
    }
    if let Some(shape) = app.doc.vector(id) {
        ui.add_space(4.0);
        ui.weak(format!(
            "{} path(s), {} node(s)",
            shape.paths.len(),
            shape.node_count()
        ));
    }
}

// ============================================================ gradients

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GradHandle {
    From,
    To,
    Center,
    Radius,
}

/// Which paint of a shape a gradient handle belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GradTarget {
    Fill,
    Stroke,
}

fn paint_handles(paint: Option<&Paint>) -> Vec<(GradHandle, (f32, f32))> {
    match paint {
        Some(Paint::Linear { from, to, .. }) => {
            vec![(GradHandle::From, *from), (GradHandle::To, *to)]
        }
        Some(Paint::Radial { center, radius, .. }) => vec![
            (GradHandle::Center, *center),
            (GradHandle::Radius, (center.0 + radius, center.1)),
        ],
        _ => Vec::new(),
    }
}

/// The paint a handle target edits: the fill, or the outline's paint (none without an outline).
fn target_paint(data: &VectorData, target: GradTarget) -> Option<&Paint> {
    match target {
        GradTarget::Fill => data.fill.as_ref(),
        GradTarget::Stroke => data.stroke.as_ref().map(|s| &s.paint),
    }
}

fn target_paint_mut(data: &mut VectorData, target: GradTarget) -> Option<&mut Paint> {
    match target {
        GradTarget::Fill => data.fill.as_mut(),
        GradTarget::Stroke => data.stroke.as_mut().map(|s| &mut s.paint),
    }
}

fn gradient_handles_of(data: &VectorData, target: GradTarget) -> Vec<(GradHandle, (f32, f32))> {
    paint_handles(target_paint(data, target))
}

#[cfg(test)]
fn gradient_handles(data: &VectorData) -> Vec<(GradHandle, (f32, f32))> {
    gradient_handles_of(data, GradTarget::Fill)
}

fn move_gradient_of(data: &mut VectorData, target: GradTarget, handle: GradHandle, to: (f32, f32)) {
    match (target_paint_mut(data, target), handle) {
        (Some(Paint::Linear { from, .. }), GradHandle::From) => *from = to,
        (Some(Paint::Linear { to: end, .. }), GradHandle::To) => *end = to,
        // Moving a handle of an imported, stretched gradient turns it into a plain circle.
        (Some(Paint::Radial { center, warp, .. }), GradHandle::Center) => {
            *center = to;
            *warp = None;
        }
        (
            Some(Paint::Radial {
                center,
                radius,
                warp,
                ..
            }),
            GradHandle::Radius,
        ) => {
            *radius = (to.0 - center.0).hypot(to.1 - center.1).max(0.5);
            *warp = None;
        }
        _ => {}
    }
}

#[cfg(test)]
fn move_gradient(data: &mut VectorData, handle: GradHandle, to: (f32, f32)) {
    move_gradient_of(data, GradTarget::Fill, handle, to);
}

/// The nearest gradient handle (fill or outline) within grabbing distance of `pos`.
fn grab_gradient(app: &Ui, id: LayerId, pos: Pos2, xf: Xf) -> Option<(GradTarget, GradHandle)> {
    let v = app.doc.vector(id)?;
    let mut best: Option<(f32, GradTarget, GradHandle)> = None;
    for target in [GradTarget::Stroke, GradTarget::Fill] {
        for (h, p) in gradient_handles_of(v, target) {
            let Some(c) = app.shape_to_canvas(id, p) else {
                continue;
            };
            let d = xf.to_screen(c.0, c.1).distance(pos);
            if d <= GRAB && best.is_none_or(|(bd, ..)| d < bd) {
                best = Some((d, target, h));
            }
        }
    }
    best.map(|(_, t, h)| (t, h))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FillKind {
    Solid,
    Linear,
    Radial,
    Pattern,
}

/// A solid stand-in for a pattern (the middle of a built-in one's colours, grey for a picture).
pub(crate) fn pattern_colour(pp: &nvp_core::PatternPaint) -> [u8; 4] {
    match &pp.source {
        nvp_core::fill::PatternSource::Builtin { a, b, .. } => {
            let m = |i: usize| (((a[i] + b[i]) / 2.0).clamp(0.0, 1.0) * 255.0).round() as u8;
            [m(0), m(1), m(2), 255]
        }
        nvp_core::fill::PatternSource::Image(_) => [128, 128, 128, 255],
    }
}

fn fill_kind(p: &Option<Paint>) -> Option<FillKind> {
    Some(match p.as_ref()? {
        Paint::Solid(_) => FillKind::Solid,
        Paint::Linear { .. } => FillKind::Linear,
        Paint::Radial { .. } => FillKind::Radial,
        Paint::Pattern(_) => FillKind::Pattern,
    })
}

fn paint_stops(p: &Paint) -> Option<&Vec<GradientStop>> {
    match p {
        Paint::Solid(_) | Paint::Pattern(_) => None,
        Paint::Linear { stops, .. } | Paint::Radial { stops, .. } => Some(stops),
    }
}

fn first_colour(p: &Paint) -> [u8; 4] {
    match p {
        Paint::Solid(c) => *c,
        Paint::Pattern(pp) => pattern_colour(pp),
        _ => paint_stops(p)
            .and_then(|s| s.first())
            .map_or([0, 0, 0, 255], |s| s.color),
    }
}

/// The fill of `data` changed to `kind`, keeping the colours (a gradient from the colour to
/// transparent when going from solid). Gradients are placed over the shape's bounding box.
pub(crate) fn with_fill_kind(data: &VectorData, kind: FillKind) -> VectorData {
    let mut out = data.clone();
    let Some(current) = data.fill.as_ref() else {
        return out;
    };
    let b = sv::bounds(data).unwrap_or(nvp_core::Rect {
        x0: 0.0,
        y0: 0.0,
        x1: 100.0,
        y1: 100.0,
    });
    out.fill = Some(paint_of_kind(current, kind, b));
    out
}

/// `current` changed to `kind` (fill or outline), keeping its colours and spread; gradients are
/// placed over `b`.
pub(crate) fn paint_of_kind(current: &Paint, kind: FillKind, b: nvp_core::Rect) -> Paint {
    let colour = first_colour(current);
    let stops = paint_stops(current).cloned().unwrap_or_else(|| {
        vec![
            GradientStop {
                pos: 0.0,
                color: colour,
            },
            GradientStop {
                pos: 1.0,
                color: [colour[0], colour[1], colour[2], 0],
            },
        ]
    });
    let (cx, cy) = ((b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0);
    // A gradient keeps its spread when it changes between linear and radial.
    let current_spread = match current {
        Paint::Linear { spread, .. } | Paint::Radial { spread, .. } => *spread,
        _ => nvp_core::Spread::Pad,
    };
    match kind {
        FillKind::Solid => Paint::Solid(colour),
        FillKind::Pattern => match current {
            Paint::Pattern(_) => current.clone(),
            _ => Paint::Pattern(nvp_core::PatternPaint::builtin(
                1,
                [
                    f32::from(colour[0]) / 255.0,
                    f32::from(colour[1]) / 255.0,
                    f32::from(colour[2]) / 255.0,
                ],
                [1.0; 3],
                16.0,
            )),
        },
        FillKind::Linear => Paint::Linear {
            from: (b.x0, cy),
            to: (b.x1, cy),
            stops,
            spread: current_spread,
        },
        FillKind::Radial => Paint::Radial {
            center: (cx, cy),
            radius: (b.x1 - b.x0).max(b.y1 - b.y0).max(2.0) / 2.0,
            stops,
            spread: current_spread,
            warp: None,
        },
    }
}

/// Fill type and colour stops of the selected shape. Returns the changed shape and whether the
/// change is a single step (type switch, add or remove) rather than a drag.
/// The spread of a gradient fill (`None` for other paints).
pub(crate) fn fill_spread(paint: &Option<Paint>) -> Option<Spread> {
    match paint {
        Some(Paint::Linear { spread, .. } | Paint::Radial { spread, .. }) => Some(*spread),
        _ => None,
    }
}

/// Sets the spread of a gradient fill; other paints are left alone.
pub(crate) fn set_fill_spread(paint: &mut Option<Paint>, to: Spread) {
    if let Some(Paint::Linear { spread, .. } | Paint::Radial { spread, .. }) = paint {
        *spread = to;
    }
}

/// The Spread row of a gradient: returns the spread the person picked.
pub(crate) fn spread_row(ui: &mut egui::Ui, now: Spread) -> Option<Spread> {
    let mut picked = None;
    {
        ui.horizontal(|ui| {
            ui.label("Spread");
            for (sp, name, tip) in [
                (Spread::Pad, "Pad", "The end colours go on beyond the ends"),
                (
                    Spread::Reflect,
                    "Reflect",
                    "The gradient runs back and forth",
                ),
                (Spread::Repeat, "Repeat", "The gradient starts over"),
            ] {
                if ui
                    .selectable_label(now == sp, name)
                    .on_hover_text(tip)
                    .clicked()
                    && now != sp
                {
                    picked = Some(sp);
                }
            }
        });
    }
    picked
}

/// The colour stop editor of a gradient (preset chooser, one row per stop, add and remove).
/// Returns the new stops and whether the change is a single step rather than a drag.
pub(crate) fn stop_editor(
    ui: &mut egui::Ui,
    stops: &[GradientStop],
    presets: &mut crate::gradientui::GradientLib,
    preset_message: &mut Option<String>,
) -> Option<(Vec<GradientStop>, bool)> {
    let mut edited = stops.to_vec();
    let mut changed = false;
    let mut discrete = false;
    let mut remove = None;
    // The preset library: stops are shared with fill layers (colour as 0..1 sRGB).
    let as_core: Vec<nvp_core::fill::Stop> = stops
        .iter()
        .map(|s| nvp_core::fill::Stop {
            pos: s.pos,
            color: [
                f32::from(s.color[0]) / 255.0,
                f32::from(s.color[1]) / 255.0,
                f32::from(s.color[2]) / 255.0,
            ],
            alpha: f32::from(s.color[3]) / 255.0,
        })
        .collect();
    if let Some(picked) = crate::gradientui::chooser(ui, presets, &as_core, preset_message) {
        let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        edited = picked
            .iter()
            .map(|s| GradientStop {
                pos: s.pos,
                color: [
                    byte(s.color[0]),
                    byte(s.color[1]),
                    byte(s.color[2]),
                    byte(s.alpha),
                ],
            })
            .collect();
        changed = true;
        discrete = true;
    }
    for (i, st) in edited.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            changed |= colour_button(ui, "Colour", &mut st.color);
            changed |= ui
                .add_field(
                    egui::DragValue::new(&mut st.pos)
                        .range(0.0..=1.0)
                        .speed(0.005)
                        .fixed_decimals(2),
                )
                .named(&format!("Colour stop {} position", i + 1))
                .changed();
            if ui
                .add_enabled(stops.len() > 2, egui::Button::new("x"))
                .on_hover_text("Remove this colour stop")
                .clicked()
            {
                remove = Some(i);
            }
        });
    }
    if let Some(i) = remove {
        edited.remove(i);
        changed = true;
        discrete = true;
    }
    if edited.len() < 16 && ui.button("Add colour stop").clicked() {
        let mut sorted = edited.clone();
        sorted.sort_by(|a, b| a.pos.total_cmp(&b.pos));
        // Halfway through the biggest gap, with the mix of its two neighbours.
        let (i, _) = sorted
            .windows(2)
            .enumerate()
            .map(|(i, w)| (i, w[1].pos - w[0].pos))
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap_or((0, 0.0));
        if let [a, b] = sorted[i..=(i + 1).min(sorted.len() - 1)] {
            let mix = |x: u8, y: u8| ((u16::from(x) + u16::from(y)) / 2) as u8;
            edited.push(GradientStop {
                pos: (a.pos + b.pos) / 2.0,
                color: [
                    mix(a.color[0], b.color[0]),
                    mix(a.color[1], b.color[1]),
                    mix(a.color[2], b.color[2]),
                    mix(a.color[3], b.color[3]),
                ],
            });
            changed = true;
            discrete = true;
        }
    }
    changed.then_some((edited, discrete))
}

fn fill_panel(
    ui: &mut egui::Ui,
    data: &VectorData,
    presets: &mut crate::gradientui::GradientLib,
    preset_message: &mut Option<String>,
    patterns: &mut crate::fillui::PatternLib,
) -> Option<(VectorData, bool)> {
    let kind = fill_kind(&data.fill)?;
    let mut result = None;
    ui.horizontal(|ui| {
        ui.label("Fill type");
        for (k, name) in [
            (FillKind::Solid, "Solid"),
            (FillKind::Linear, "Linear"),
            (FillKind::Radial, "Radial"),
            (FillKind::Pattern, "Pattern"),
        ] {
            if ui.selectable_label(kind == k, name).clicked() && kind != k {
                result = Some((with_fill_kind(data, k), true));
            }
        }
    });
    if let Some(Paint::Pattern(pp)) = &data.fill {
        let edited = pattern_panel(ui, pp, patterns);
        return edited
            .map(|(pp, discrete)| {
                let mut out = data.clone();
                out.fill = Some(Paint::Pattern(pp));
                (out, discrete)
            })
            .or(result);
    }
    let Some(stops) = data.fill.as_ref().and_then(paint_stops) else {
        return result;
    };
    if let Some(now) = fill_spread(&data.fill)
        && let Some(sp) = spread_row(ui, now)
    {
        let mut out = data.clone();
        set_fill_spread(&mut out.fill, sp);
        result = Some((out, true));
    }
    if let Some((edited, discrete)) = stop_editor(ui, stops, presets, preset_message) {
        let mut out = data.clone();
        if let Some(Paint::Linear { stops, .. } | Paint::Radial { stops, .. }) = &mut out.fill {
            *stops = edited;
        }
        result = Some((out, discrete));
    }
    ui.weak("Drag the round handles on the canvas with the Node tool to place the gradient");
    result
}

/// The controls of a pattern paint: a built-in pattern with two colours or a picture from the
/// library, its size, angle and place. Returns the changed paint and whether the change is a
/// single step (a choice) rather than a drag.
pub(crate) fn pattern_panel(
    ui: &mut egui::Ui,
    pp: &nvp_core::PatternPaint,
    lib: &mut crate::fillui::PatternLib,
) -> Option<(nvp_core::PatternPaint, bool)> {
    use crate::theme::Named as _;
    use nvp_core::fill::PatternSource;
    lib.ensure_loaded();
    let mut e = pp.clone();
    let (mut changed, mut discrete) = (false, false);
    if let PatternSource::Builtin { kind, a, b } = &mut e.source {
        ui.horizontal(|ui| {
            for (v, name) in [(0, "Stripes"), (1, "Checks"), (2, "Dots"), (3, "Grid")] {
                let r = ui.selectable_value(kind, v, name);
                changed |= r.changed();
                discrete |= r.changed();
            }
        });
        for (name, c) in [("First colour", a), ("Second colour", b)] {
            ui.horizontal(|ui| {
                ui.label(name);
                let p = crate::colorui::colour_row_srgb(ui, name, c);
                changed |= p.changed;
                discrete |= p.finished;
            });
        }
    }
    let (label, range) = match e.source {
        PatternSource::Builtin { .. } => ("Repeat length", 2.0..=1000.0),
        PatternSource::Image(_) => ("Enlarge", 0.05..=16.0),
    };
    for (label, v, range) in [
        (label, &mut e.scale, range),
        ("Angle", &mut e.angle, -180.0..=180.0),
        ("Opacity", &mut e.alpha, 0.0..=1.0),
    ] {
        let r = ui
            .add(crate::slider::Slider::new(v, range).text(label))
            .named(label);
        changed |= r.changed();
        discrete |= r.drag_stopped();
    }
    for (label, v) in [("Move X", &mut e.offset.0), ("Move Y", &mut e.offset.1)] {
        let r = ui
            .add(crate::slider::Slider::new(v, -2000.0..=2000.0).text(label))
            .named(label);
        changed |= r.changed();
        discrete |= r.drag_stopped();
    }
    ui.strong("Pattern library");
    let mut chosen = None;
    egui::ScrollArea::vertical().max_height(120.0).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            for i in 0..lib.items.len() {
                let Some(tex) = lib.texture(ui.ctx(), i) else {
                    continue;
                };
                let item = &lib.items[i];
                let mine = matches!(&e.source, PatternSource::Image(img) if img.rgba == item.image.rgba && img.width == item.image.width);
                let r = ui
                    .add(
                        egui::Button::image(egui::Image::new((tex, egui::vec2(32.0, 32.0))))
                            .selected(mine),
                    )
                    .on_hover_text(item.image.name.clone())
                    .named(&format!("Pattern {}", item.image.name));
                if r.clicked() {
                    chosen = Some(item.image.clone());
                }
            }
        });
    });
    if let Some(img) = chosen {
        e.source = PatternSource::Image(img);
        e.scale = 1.0;
        changed = true;
        discrete = true;
    }
    (changed && e != *pp).then(|| {
        e.sanitize();
        (e, discrete)
    })
}

// ============================================================ pencil and corner tools

/// How far a Pencil curve may stray from the hand, in canvas pixels: `smooth` (0..=100) gives
/// 0.5 to 12.5 screen points, the same on screen at every zoom.
pub fn pencil_tolerance(smooth: f32, zoom: f32) -> f32 {
    let smooth = if smooth.is_finite() {
        smooth.clamp(0.0, 100.0)
    } else {
        30.0
    };
    (0.5 + smooth * 0.12) / zoom.max(0.01)
}

/// The filled outline of a Pencil line drawn with varying pen pressure: the centre line is
/// smoothed first (with the same tolerance as a plain Pencil line, so the hand's wobble does
/// not reach the sides), the pressure is evened out, then both sides are fitted. `size` is the
/// width at full pressure, `curve` the pen's pressure curve.
pub fn pencil_pressure_outline(
    points: &[(f32, f32)],
    pressure: &[f32],
    tolerance: f32,
    size: f32,
    curve: &crate::pencurve::PressureCurve,
) -> Vec<nvp_core::Node> {
    let n = points.len().min(pressure.len());
    if n < 2 {
        return Vec::new();
    }
    let (points, pressure) = (&points[..n], &pressure[..n]);
    // Where along the drawn line each pressure was given.
    let mut along = vec![0.0f32; n];
    for i in 1..n {
        let (a, b) = (points[i - 1], points[i]);
        along[i] = along[i - 1] + (b.0 - a.0).hypot(b.1 - a.1);
    }
    let total = along[n - 1].max(1e-6);
    let smooth: Vec<f32> = (0..n)
        .map(|i| {
            let (a, b) = (i.saturating_sub(3), (i + 3).min(n - 1));
            pressure[a..=b].iter().sum::<f32>() / (b - a + 1) as f32
        })
        .collect();
    let pressure_at = |f: f32| -> f32 {
        let d = f * total;
        let i = along.partition_point(|&a| a < d).clamp(1, n - 1);
        let (a0, a1) = (along[i - 1], along[i]);
        let t = if a1 > a0 { (d - a0) / (a1 - a0) } else { 0.0 };
        smooth[i - 1] + (smooth[i] - smooth[i - 1]) * t.clamp(0.0, 1.0)
    };
    let line = sv::smooth_polyline(points, tolerance, (tolerance * 0.5).max(0.05));
    let (centre, half): (Vec<_>, Vec<_>) = line
        .iter()
        .map(|&(p, f)| {
            (
                p,
                size / 2.0 * crate::pencurve::size_share(curve, pressure_at(f)),
            )
        })
        .unzip();
    let outline = sv::variable_width_outline(&centre, &half);
    let mut nodes = sv::fit_curve(&outline, tolerance * 0.5);
    if nodes.len() >= 4
        && let Some(last) = nodes.pop()
        && let Some(first) = nodes.first_mut()
    {
        first.h_in = last.h_in;
    }
    nodes
}

/// Freehand drawing: the points you drag through become a smoothed curve. Shift+click after a
/// Pencil line draws a straight line from its end (`shiftline`).
pub fn pencil_input(response: &egui::Response, ui: &egui::Ui, app: &mut Ui, xf: Xf) {
    use crate::shiftline::LineKind;
    use egui::PointerButton::Primary;
    let first_pass = ui.ctx().current_pass_index() == 0;
    let pen_down = app.stylus.near && app.stylus.down && response.is_pointer_button_down_on();
    let mods = ui.input(|i| i.modifiers);
    if first_pass
        && (response.drag_started_by(Primary)
            || (pen_down && app.pencil.is_none())
            || (response.clicked_by(Primary) && app.pencil.is_none() && mods.shift))
        && let Some(pos) = ui.input(|i| i.pointer.press_origin().or(i.pointer.interact_pos()))
    {
        let press = xf.to_doc(pos);
        let pressure = if app.stylus.near {
            app.stylus.pressure
        } else {
            1.0
        };
        match crate::shiftline::start(app, LineKind::Pencil, None, mods) {
            Some(from) => {
                app.pencil = Some(vec![from, crate::shiftline::target(from, press, mods)]);
                app.pencil_pressure = vec![pressure, pressure];
                app.pencil_line = true;
            }
            None => {
                app.pencil = Some(vec![press]);
                app.pencil_pressure = vec![pressure];
                app.pencil_line = false;
            }
        }
    }
    let Some(points) = app.pencil.as_mut() else {
        return;
    };
    // A pen reports many positions per frame; use all of them (smoothed, see `pensmooth`),
    // each with its pressure. Only in the frame's first pass: a second pass would replay them.
    let mut here: Vec<(egui::Pos2, f32)> = if app.stylus.near && first_pass {
        app.stylus
            .trail
            .iter()
            .filter(|p| p.down)
            .map(|p| (p.pos, p.pressure))
            .collect()
    } else {
        Vec::new()
    };
    if here.is_empty()
        && first_pass
        && !app.stylus.near
        && let Some(pos) = ui.input(|i| i.pointer.interact_pos())
    {
        here.push((pos, 1.0));
    }
    if app.pencil_line && points.len() == 2 && !ui.input(|i| i.pointer.is_decidedly_dragging()) {
        // A Shift+click that is not (yet) a drag: the straight line only.
        here.clear();
    }
    for (pos, pressure) in here {
        let p = xf.to_doc(pos);
        if points
            .last()
            .is_none_or(|q| (q.0 - p.0).hypot(q.1 - p.1) * xf.zoom > 1.5)
        {
            points.push(p);
            app.pencil_pressure.push(pressure);
        }
    }
    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        app.pencil = None;
        app.pencil_line = false;
        return;
    }
    if ui.input(|i| i.pointer.primary_down()) || (app.stylus.near && app.stylus.down) {
        return;
    }
    let points = app.pencil.take().unwrap_or_default();
    let pressure = std::mem::take(&mut app.pencil_pressure);
    let line = std::mem::take(&mut app.pencil_line);
    if points.len() < 2 {
        return;
    }
    if let Some(&end) = points.last() {
        crate::shiftline::note(app, LineKind::Pencil, None, end);
    }
    let tolerance = pencil_tolerance(app.settings.pencil_smooth, xf.zoom);
    if line {
        // A straight piece from the last end, then whatever was drawn after the click.
        let mut nodes = vec![nvp_core::Node::corner(points[0].0, points[0].1)];
        let rest = sv::fit_curve(&sv::smooth_points(&points[1..], 2.0 * tolerance), tolerance);
        if rest.len() < 2 {
            nodes.push(nvp_core::Node::corner(points[1].0, points[1].1));
        } else {
            nodes.extend(rest);
        }
        app.add_shape(
            "Pencil",
            vec![SubPath {
                nodes,
                closed: false,
            }],
        );
        return;
    }
    // Pen pressure that actually varied makes a filled line that is thick where it was pressed.
    // A path brush (stamps, taper) lives on the outline, which a filled outline does not have, so
    // a brush keeps the plain line.
    let varied = pressure.len() == points.len()
        && app.vector_style.brush.is_none()
        && app.settings.pen_size
        && pressure.iter().any(|p| (*p - 1.0).abs() > 0.02);
    if varied {
        let size = app.vector_style.width;
        let curve = app.settings.pen_size_curve.clone();
        let nodes = pencil_pressure_outline(&points, &pressure, tolerance, size, &curve);
        if nodes.len() >= 3 {
            // Filled with the line's colour, no outline.
            let mut style = app.vector_style.clone();
            style.fill = if style.stroke_on {
                style.stroke
            } else {
                style.fill
            };
            style.fill_on = true;
            style.stroke_on = false;
            let data = style.shape(vec![SubPath {
                nodes,
                closed: true,
            }]);
            app.add_shape_data("Pencil", data);
        }
        return;
    }
    let mut nodes = sv::fit_curve(&sv::smooth_points(&points, 2.0 * tolerance), tolerance);
    let closed = nodes.len() >= 4
        && nodes
            .first()
            .zip(nodes.last())
            .is_some_and(|(a, b)| (a.x - b.x).hypot(a.y - b.y) * xf.zoom < 8.0);
    if closed && let Some(last) = nodes.pop() {
        // The last node sat on the first one: its incoming handle moves to the first node.
        if let Some(first) = nodes.first_mut() {
            first.h_in = last.h_in;
        }
    }
    if nodes.len() >= 2 {
        app.add_shape("Pencil", vec![SubPath { nodes, closed }]);
    }
}

/// Click a corner to round it.
pub fn corner_input(response: &egui::Response, ui: &egui::Ui, app: &mut Ui, xf: Xf) {
    use egui::PointerButton::Primary;
    if !response.clicked_by(Primary) {
        return;
    }
    let Some(pos) = ui.input(|i| i.pointer.interact_pos()) else {
        return;
    };
    let layer = app.selected.filter(|&id| app.doc.vector(id).is_some());
    if let Some(id) = layer
        && let Some(sel) = grab_part(app, id, pos, xf)
        && sel.part == Part::Node
        && let Some(mut data) = app.doc.vector(id).cloned()
    {
        let radius = app.corner_radius;
        let done = data
            .paths
            .get_mut(sel.path)
            .is_some_and(|p| sv::round_corner(p, sel.node, radius));
        if done {
            app.begin_vector_edit(id);
            app.live_vector(id, &data);
            app.commit_vector_edit("Round corner");
            app.node_sel = None;
        } else {
            app.message = Some(
                "That point cannot be rounded (it is curved, or the end of an open path)".into(),
            );
        }
    } else if let Some(hit) = app.shape_at(xf.to_doc(pos), GRAB / xf.zoom) {
        app.selected = Some(hit);
        app.node_sel = None;
    }
}

/// Rounds every straight corner of the selected shape.
pub fn round_all_corners(app: &mut Ui) {
    let Some(id) = app.selected.filter(|&id| app.doc.vector(id).is_some()) else {
        return;
    };
    let Some(mut data) = app.doc.vector(id).cloned() else {
        return;
    };
    let radius = app.corner_radius;
    let rounded: usize = data
        .paths
        .iter_mut()
        .map(|p| sv::round_all_corners(p, radius))
        .sum();
    if rounded == 0 {
        app.message = Some("There are no straight corners to round".into());
        return;
    }
    app.begin_vector_edit(id);
    app.live_vector(id, &data);
    app.commit_vector_edit("Round corners");
    app.node_sel = None;
}

// ============================================================ combining shapes

/// What to do with the selected shape and the shape layer directly below it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CombineOp {
    Bool(sv::BoolOp),
    /// Keep both outlines in one shape; where they overlap there is a hole.
    Compound,
}

impl CombineOp {
    pub const ALL: [CombineOp; 5] = [
        CombineOp::Bool(sv::BoolOp::Union),
        CombineOp::Bool(sv::BoolOp::Subtract),
        CombineOp::Bool(sv::BoolOp::Intersect),
        CombineOp::Bool(sv::BoolOp::Exclude),
        CombineOp::Compound,
    ];

    pub fn label(self) -> &'static str {
        match self {
            CombineOp::Bool(sv::BoolOp::Union) => "Add",
            CombineOp::Bool(sv::BoolOp::Subtract) => "Subtract",
            CombineOp::Bool(sv::BoolOp::Intersect) => "Intersect",
            CombineOp::Bool(sv::BoolOp::Exclude) => "Exclude",
            CombineOp::Compound => "Compound path",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            CombineOp::Bool(sv::BoolOp::Union) => "Everything covered by either shape",
            CombineOp::Bool(sv::BoolOp::Subtract) => {
                "The shape below, with the selected shape cut out of it"
            }
            CombineOp::Bool(sv::BoolOp::Intersect) => "Only what both shapes cover",
            CombineOp::Bool(sv::BoolOp::Exclude) => "Everything except where they overlap",
            CombineOp::Compound => {
                "One shape with both outlines; the overlap becomes a hole, nothing is calculated"
            }
        }
    }
}

impl Ui {
    /// The shape layer right below `id` in the same group (or at the top level), if there is one.
    pub fn shape_below(&self, id: LayerId) -> Option<LayerId> {
        let layer = self.doc.layer(id)?;
        let siblings = match layer.parent {
            Some(p) => &self.doc.layer(p)?.children,
            None => self.doc.roots(),
        };
        let at = siblings.iter().position(|&x| x == id)?;
        let below = *siblings.get(at.checked_sub(1)?)?;
        self.doc.vector(below).is_some().then_some(below)
    }

    /// The shapes `combine_shapes` would work on, bottom first: all selected shapes when there
    /// are several, otherwise the selected shape and the shape right below it.
    pub fn shapes_to_combine(&mut self) -> Vec<LayerId> {
        let selection = self.selection();
        let shapes: Vec<LayerId> = selection
            .iter()
            .copied()
            .filter(|&id| self.doc.vector(id).is_some())
            .collect();
        if selection.len() >= 2 {
            return if shapes.len() == selection.len() {
                shapes
            } else {
                Vec::new()
            };
        }
        match self.selected.filter(|&id| self.doc.vector(id).is_some()) {
            Some(top) => self
                .shape_below(top)
                .map_or(Vec::new(), |low| vec![low, top]),
            None => Vec::new(),
        }
    }

    /// Combines the selected shapes, or the selected shape with the one below it. The result
    /// keeps the lowest shape's look and place in the stack; the other layers are removed. One
    /// undo step. "Subtract" cuts everything above the lowest shape out of it.
    pub fn combine_shapes(&mut self, op: CombineOp) {
        let ids = self.shapes_to_combine();
        if ids.len() < 2 {
            self.message =
                Some("Select two or more shapes, or put a shape directly above another one".into());
            return;
        }
        let parent = self.doc.layer(ids[0]).map(|l| l.parent);
        if ids
            .iter()
            .any(|&id| self.doc.layer(id).map(|l| l.parent) != parent)
        {
            self.message = Some("The shapes must be in the same group to be combined".into());
            return;
        }
        self.cancel_vector_edit();
        let frame = |id: LayerId| -> Option<VectorData> {
            let v = self.doc.vector(id)?;
            let layer = self.doc.layer(id)?;
            // Shape space -> picture pixel -> the shared parent.
            let t = Transform::translate(-(v.origin.0 as f32), -(v.origin.1 as f32))
                .then(layer.transform);
            Some(v.transformed(t))
        };
        let frames: Vec<VectorData> = ids.iter().filter_map(|&id| frame(id)).collect();
        if frames.len() != ids.len() {
            return;
        }
        if frames.iter().any(|f| f.fill.is_none()) {
            self.message =
                Some("Only filled shapes can be combined (turn the fill on first)".into());
            return;
        }
        let (keep, remove) = (ids[0], ids[1..].to_vec());
        let mut data = frames[0].clone();
        match op {
            CombineOp::Bool(bool_op) => {
                for next in &frames[1..] {
                    match sv::combine(&data, next, bool_op) {
                        Ok(paths) => {
                            data.paths = paths;
                            data.fill_rule = FillRule::EvenOdd;
                        }
                        Err(e) => {
                            self.message = Some(format!("Cannot combine the shapes: {e}"));
                            return;
                        }
                    }
                }
            }
            CombineOp::Compound => {
                data.paths = frames
                    .iter()
                    .flat_map(|f| f.paths.iter().cloned())
                    .collect();
            }
        }
        data.fill_rule = FillRule::EvenOdd;
        let plain = self
            .doc
            .layer(keep)
            .and_then(|l| l.parent)
            .is_none_or(|p| self.doc.effective_transform(p).is_identity());
        let (cw, ch) = self.doc.canvas_size();
        let m = CLIP_MARGIN;
        let clip = plain.then_some((-m, -m, cw as i32 + m, ch as i32 + m));
        match Self::render_shape(&data, clip) {
            Ok((data, img)) => {
                let t = Transform::translate(data.origin.0 as f32, data.origin.1 as f32);
                self.exec(nvp_core::CombineShapes::new(keep, remove, data, img, t));
                self.select_only(keep);
                self.node_sel = None;
            }
            Err(e) => self.message = Some(format!("Cannot draw the combined shape: {e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect_data() -> VectorData {
        VectorData {
            paths: vec![sv::rectangle(10.0, 20.0, 110.0, 70.0)],
            fill: Some(Paint::Solid([200, 100, 50, 255])),
            ..VectorData::default()
        }
    }

    /// Mean and largest difference (0..255 per channel) between the CPU composite and resvg
    /// drawing the exported SVG, both over white.
    fn svg_vs_composite(doc: &nvp_core::Document, name: &str) -> (f32, f32, String) {
        let (svg, _) = nvp_io::svg_shapes::to_svg(doc);
        let file =
            std::env::temp_dir().join(format!("nvp-stroke-{}-{name}.svg", std::process::id()));
        std::fs::write(&file, &svg).unwrap();
        let img = nvp_io::svg::rasterize(&file, None).unwrap();
        std::fs::remove_file(&file).ok();
        let cpu = nvp_raster::composite_document(doc);
        let (w, h) = doc.canvas_size();
        assert_eq!((img.width, img.height), (w, h));
        let (mut sum, mut max) = (0.0f32, 0.0f32);
        for (i, px) in cpu.iter().enumerate() {
            let a = px[3];
            let q = &img.data[i * 4..i * 4 + 4];
            let qa = f32::from(q[3]) / 255.0;
            for c in 0..3 {
                let mine = nvp_color::linear_to_srgb(px[c].clamp(0.0, 1.0)) * 255.0 * a
                    + 255.0 * (1.0 - a);
                let theirs = f32::from(q[c]) * qa + 255.0 * (1.0 - qa);
                sum += (mine - theirs).abs();
                max = max.max((mine - theirs).abs());
            }
        }
        (sum / (cpu.len() * 3) as f32, max, svg)
    }

    fn stroked_line_ui() -> (Ui, LayerId) {
        let mut ui = Ui::new();
        ui.vector_style.stroke_on = true;
        ui.vector_style.fill_on = false;
        ui.vector_style.width = 12.0;
        ui.vector_style.stroke = [20, 20, 20, 255];
        ui.add_shape("Line", vec![sv::rectangle(30.0, 30.0, 230.0, 110.0)]);
        let id = ui.selected.unwrap();
        (ui, id)
    }

    /// A filled square 30..230 x 30..110 with a 12 px outline, and the segment of its top edge.
    fn filled_box_ui() -> (Ui, LayerId, usize) {
        let mut ui = Ui::new();
        ui.vector_style.stroke_on = true;
        ui.vector_style.fill_on = true;
        ui.vector_style.fill = [40, 80, 220, 255];
        ui.vector_style.width = 12.0;
        ui.vector_style.stroke = [200, 20, 20, 255];
        ui.add_shape("Box", vec![sv::rectangle(30.0, 30.0, 230.0, 110.0)]);
        let id = ui.selected.unwrap();
        let p = &ui.doc.vector(id).unwrap().paths[0];
        let n = p.nodes.len();
        let top = (0..p.segment_count())
            .find(|&s| p.nodes[s].y == 30.0 && p.nodes[(s + 1) % n].y == 30.0)
            .expect("a top edge");
        (ui, id, top)
    }

    #[test]
    fn hiding_the_stroke_on_one_segment_is_one_undo_step_and_survives_save_render_svg() {
        let (mut ui, id, top) = filled_box_ui();
        let alpha_at = |ui: &Ui, x: u32, y: u32| {
            let px = nvp_raster::composite_document(&ui.doc);
            let (w, _) = ui.doc.canvas_size();
            px[(y * w + x) as usize]
        };
        assert!(
            alpha_at(&ui, 130, 26)[3] > 0.9,
            "the outline above the top edge"
        );
        let steps = ui.history.len();
        ui.set_segment_stroke(id, 0, top, true).unwrap();
        assert_eq!(ui.history.len(), steps + 1, "one undo step");
        let v = ui.doc.vector(id).unwrap().clone();
        assert!(v.paths[0].closed && v.paths[0].edge_hidden(top));
        assert_eq!(
            alpha_at(&ui, 130, 26)[3],
            0.0,
            "no line above the hidden edge"
        );
        let inside = alpha_at(&ui, 130, 33);
        assert!(
            inside[2] > inside[0],
            "the fill reaches the hidden edge: {inside:?}"
        );
        let left = alpha_at(&ui, 30, 70);
        assert!(
            left[0] > left[2],
            "the left edge keeps its red line: {left:?}"
        );
        // .nvp round trip.
        let file = std::env::temp_dir().join(format!("nvp-hideedge-{}.nvp", std::process::id()));
        nvp_io::nvp::save(&file, &ui.doc).unwrap();
        let back = nvp_io::nvp::load(&file).unwrap();
        std::fs::remove_file(&file).ok();
        let bid = back
            .walk()
            .into_iter()
            .find(|i| back.vector(*i).is_some())
            .unwrap();
        assert_eq!(back.vector(bid).unwrap().paths, v.paths);
        // SVG: a fill path plus an open stroke path; resvg draws it like the program.
        let (mean, max, svg) = svg_vs_composite(&ui.doc, "hideedge");
        assert!(svg.contains("fill=\"none\""), "{svg}");
        assert!(mean < 1.0 && max < 120.0, "mean {mean} max {max}\n{svg}");
        // Undo shows the line again; redo hides it.
        ui.undo();
        assert!(!ui.doc.vector(id).unwrap().paths[0].edge_hidden(top));
        assert!(alpha_at(&ui, 130, 26)[3] > 0.9);
        ui.redo();
        assert!(ui.doc.vector(id).unwrap().paths[0].edge_hidden(top));
        // Mistakes are refused without a step.
        let steps = ui.history.len();
        assert!(ui.set_segment_stroke(id, 0, 99, true).is_err());
        assert!(ui.set_segment_stroke(id, 7, 0, true).is_err());
        assert_eq!(ui.history.len(), steps);
    }

    #[test]
    fn the_options_bar_toggle_works_between_two_selected_neighbouring_nodes() {
        let (mut ui, id, top) = filled_box_ui();
        let n = ui.doc.vector(id).unwrap().paths[0].nodes.len();
        ui.set_node_selection(id, vec![(0, top), (0, (top + 2) % n)]);
        assert_eq!(ui.selected_edges_hidden(), None, "no neighbours chosen");
        let steps = ui.history.len();
        ui.toggle_selected_edges();
        assert_eq!(ui.history.len(), steps, "nothing to toggle");
        assert!(ui.message.is_some());
        ui.set_node_selection(id, vec![(0, top), (0, (top + 1) % n)]);
        assert_eq!(ui.selected_edges_hidden(), Some(false));
        ui.toggle_selected_edges();
        assert_eq!(ui.history.len(), steps + 1);
        assert_eq!(
            ui.selected_edges_hidden(),
            Some(true),
            "the selection stays"
        );
        assert_eq!(hidden_segments(ui.doc.vector(id).unwrap()).len(), 1);
        ui.toggle_selected_edges();
        assert_eq!(ui.selected_edges_hidden(), Some(false));
        assert_eq!(ui.history.len(), steps + 2);
        ui.undo();
        assert_eq!(ui.selected_edges_hidden(), Some(true));
    }

    #[test]
    fn inserting_a_node_into_a_hidden_segment_keeps_both_halves_hidden() {
        let (mut ui, id, top) = filled_box_ui();
        ui.set_segment_stroke(id, 0, top, true).unwrap();
        let mut data = ui.doc.vector(id).unwrap().clone();
        let at = insert_node(&mut data, 0, top, 0.5).unwrap();
        assert!(data.paths[0].edge_hidden(top) && data.paths[0].edge_hidden(at));
        assert_eq!(hidden_segments(&data).len(), 2);
    }

    #[test]
    fn a_gradient_stroke_is_one_undo_step_and_survives_save_render_svg() {
        let (mut ui, id) = stroked_line_ui();
        let ids = [id];
        let steps = ui.history.len();
        ui.edit_shapes(&ids, "Edit stroke", |cur| {
            let mut d = cur.clone();
            let b = sv::bounds(cur).unwrap();
            if let Some(s) = &mut d.stroke {
                s.paint = paint_of_kind(&s.paint, FillKind::Linear, b);
                if let Paint::Linear { stops, .. } = &mut s.paint {
                    stops[0].color = [220, 30, 30, 255];
                    stops[1].color = [30, 30, 220, 255];
                }
            }
            d
        });
        assert_eq!(ui.history.len(), steps + 1);
        let stroke = ui.doc.vector(id).unwrap().stroke.clone().unwrap();
        assert!(matches!(stroke.paint, Paint::Linear { .. }));
        // The outline really is a gradient: red at the left side, blue at the right one.
        let px = nvp_raster::composite_document(&ui.doc);
        let (w, _) = ui.doc.canvas_size();
        let at = |x: u32, y: u32| px[(y * w + x) as usize];
        let (left, right) = (at(30, 70), at(230, 70));
        assert!(
            left[0] > left[2] && right[2] > right[0],
            "{left:?} {right:?}"
        );
        // The look diff keeps working with a gradient outline (width change keeps the paint).
        let old = VectorStyle::of(ui.doc.vector(id).unwrap());
        let mut new = old.clone();
        new.width = 9.0;
        ui.edit_shapes(&ids, "Edit stroke", |cur| {
            VectorStyle::apply_changes(cur, &old, &new)
        });
        let s2 = ui.doc.vector(id).unwrap().stroke.clone().unwrap();
        assert_eq!(s2.width, 9.0);
        assert!(matches!(s2.paint, Paint::Linear { .. }));
        // .nvp round trip.
        let file = std::env::temp_dir().join(format!("nvp-gradstroke-{}.nvp", std::process::id()));
        nvp_io::nvp::save(&file, &ui.doc).unwrap();
        let back = nvp_io::nvp::load(&file).unwrap();
        std::fs::remove_file(&file).ok();
        let bid = back
            .walk()
            .into_iter()
            .find(|i| back.vector(*i).is_some())
            .unwrap();
        assert_eq!(
            back.vector(bid).unwrap().stroke.as_ref().unwrap().paint,
            s2.paint
        );
        // SVG: a gradient on the stroke, drawn like resvg draws it.
        let (mean, max, svg) = svg_vs_composite(&ui.doc, "grad");
        assert!(
            svg.contains("<linearGradient") && svg.contains("stroke=\"url(#"),
            "{svg}"
        );
        assert!(mean < 1.5 && max < 120.0, "mean {mean} max {max}\n{svg}");
        // Undo brings the plain colour back.
        ui.undo();
        ui.undo();
        assert!(matches!(
            ui.doc.vector(id).unwrap().stroke.as_ref().unwrap().paint,
            Paint::Solid(_)
        ));
    }

    #[test]
    fn radial_and_spreading_gradient_strokes_look_like_the_reference_renderer() {
        for (kind, spread) in [
            (FillKind::Radial, Spread::Pad),
            (FillKind::Linear, Spread::Reflect),
            (FillKind::Radial, Spread::Repeat),
        ] {
            let (mut ui, id) = stroked_line_ui();
            ui.edit_shapes(&[id], "Edit stroke", |cur| {
                let mut d = cur.clone();
                let mut b = sv::bounds(cur).unwrap();
                b.x1 = b.x0 + (b.x1 - b.x0) / 3.0;
                if let Some(s) = &mut d.stroke {
                    s.paint = paint_of_kind(&s.paint, kind, b);
                    if let Paint::Linear {
                        spread: sp, stops, ..
                    }
                    | Paint::Radial {
                        spread: sp, stops, ..
                    } = &mut s.paint
                    {
                        *sp = spread;
                        stops[0].color = [240, 200, 0, 255];
                        stops[1].color = [0, 80, 200, 255];
                    }
                }
                d
            });
            let (mean, max, svg) = svg_vs_composite(&ui.doc, "gradspread");
            assert!(
                mean < 1.5 && max < 140.0,
                "{kind:?} {spread:?}: mean {mean} max {max}\n{svg}"
            );
        }
    }

    #[test]
    fn dash_lists_of_two_to_six_numbers_draw_like_the_reference_renderer() {
        for dash in [
            vec![10.0, 6.0],
            vec![12.0, 4.0, 3.0, 4.0],
            vec![14.0, 5.0, 2.0, 5.0, 6.0, 5.0],
        ] {
            let (mut ui, id) = stroked_line_ui();
            let edit = crate::strokeui::DashEdit {
                dash: dash.clone(),
                discrete: true,
                dotted: false,
            };
            let steps = ui.history.len();
            apply_dash_edit(&mut ui, &[id], &edit, "Edit stroke");
            assert_eq!(ui.history.len(), steps + 1, "one undo step");
            assert_eq!(
                ui.doc.vector(id).unwrap().stroke.as_ref().unwrap().dash,
                dash
            );
            let (mean, max, svg) = svg_vs_composite(&ui.doc, "dashes");
            assert!(svg.contains("stroke-dasharray"), "{svg}");
            assert!(
                mean < 1.0 && max < 120.0,
                "{dash:?}: mean {mean} max {max}\n{svg}"
            );
            // .nvp keeps the list.
            let file = std::env::temp_dir().join(format!(
                "nvp-dash-{}-{}.nvp",
                std::process::id(),
                dash.len()
            ));
            nvp_io::nvp::save(&file, &ui.doc).unwrap();
            let back = nvp_io::nvp::load(&file).unwrap();
            std::fs::remove_file(&file).ok();
            let bid = back
                .walk()
                .into_iter()
                .find(|i| back.vector(*i).is_some())
                .unwrap();
            assert_eq!(
                back.vector(bid).unwrap().stroke.as_ref().unwrap().dash,
                dash
            );
        }
    }

    #[test]
    fn dash_presets_fill_the_list_and_dotted_makes_round_caps() {
        assert_eq!(
            crate::strokeui::dash_preset("Solid", 4.0),
            Vec::<f32>::new()
        );
        assert_eq!(crate::strokeui::dash_preset("Dashed", 4.0), vec![8.0, 8.0]);
        assert_eq!(crate::strokeui::dash_preset("Dotted", 4.0), vec![0.01, 8.0]);
        let (mut ui, id) = stroked_line_ui();
        let edit = crate::strokeui::DashEdit {
            dash: crate::strokeui::dash_preset("Dotted", 12.0),
            discrete: true,
            dotted: true,
        };
        apply_dash_edit(&mut ui, &[id], &edit, "Edit stroke");
        let s = ui.doc.vector(id).unwrap().stroke.clone().unwrap();
        assert_eq!(s.cap, nvp_core::LineCap::Round);
        assert_eq!(s.dash.len(), 2);
        // A drag is live and joins the open edit; committing makes it one step.
        let steps = ui.history.len();
        for v in [5.0, 6.0, 7.0] {
            let live = crate::strokeui::DashEdit {
                dash: vec![v, 3.0],
                discrete: false,
                dotted: false,
            };
            apply_dash_edit(&mut ui, &[id], &live, "Edit stroke");
        }
        ui.commit_vector_edit("Edit stroke");
        assert_eq!(ui.history.len(), steps + 1);
        assert_eq!(
            ui.doc.vector(id).unwrap().stroke.as_ref().unwrap().dash,
            vec![7.0, 3.0]
        );
    }

    #[test]
    fn dash_offset_and_spread_change_all_selected_shapes_in_one_step() {
        let mut ui = Ui::new();
        ui.vector_style.stroke_on = true;
        ui.add_shape("A", vec![sv::rectangle(0.0, 0.0, 50.0, 50.0)]);
        let a = ui.selected.unwrap();
        ui.add_shape("B", vec![sv::rectangle(60.0, 0.0, 110.0, 50.0)]);
        let b = ui.selected.unwrap();
        ui.select_layers(&[a, b], false);
        let ids = ui.selected_shapes();
        ui.edit_shapes(&ids, "t", |cur| {
            let mut d = with_fill_kind(cur, FillKind::Radial);
            if let Some(s) = &mut d.stroke {
                s.dash = vec![4.0, 4.0];
            }
            d
        });
        // The look diff: only the touched option travels to each shape.
        let old = VectorStyle::of(ui.doc.vector(a).unwrap());
        let mut new = old.clone();
        new.opts.dash_offset = 7.0;
        let steps = ui.history.len();
        ui.edit_shapes(&ids, "Edit stroke", |cur| {
            VectorStyle::apply_changes(cur, &old, &new)
        });
        assert_eq!(ui.history.len(), steps + 1);
        for id in [a, b] {
            let s = ui.doc.vector(id).unwrap().stroke.clone().unwrap();
            assert_eq!(s.opts.dash_offset, 7.0);
            assert_eq!(s.dash, vec![4.0, 4.0], "the dashes stay");
        }
        let steps = ui.history.len();
        ui.edit_shapes(&ids, "Edit fill", |cur| {
            let mut d = cur.clone();
            set_fill_spread(&mut d.fill, Spread::Reflect);
            d
        });
        assert_eq!(ui.history.len(), steps + 1);
        for id in [a, b] {
            assert_eq!(
                fill_spread(&ui.doc.vector(id).unwrap().fill),
                Some(Spread::Reflect)
            );
        }
        ui.undo();
        assert_eq!(
            fill_spread(&ui.doc.vector(a).unwrap().fill),
            Some(Spread::Pad)
        );
        assert_eq!(fill_spread(&Some(Paint::Solid([0; 4]))), None);
    }

    #[test]
    fn smooth_keeps_handle_lengths_and_aligns_the_tangent() {
        let mut d = VectorData {
            paths: vec![SubPath {
                nodes: vec![
                    Node::corner(0.0, 0.0),
                    // A kinked node with long handles of different lengths.
                    Node {
                        x: 50.0,
                        y: 0.0,
                        h_in: Some((20.0, -30.0)),
                        h_out: Some((50.0 + 40.0, 40.0)),
                        hide_edge: false,
                    },
                    Node::corner(100.0, 0.0),
                ],
                closed: false,
            }],
            ..VectorData::default()
        };
        let sel = NodeSel {
            path: 0,
            node: 1,
            part: Part::Node,
        };
        make_smooth(&mut d, sel);
        let n = d.paths[0].nodes[1];
        let (hi, ho) = (n.h_in.unwrap(), n.h_out.unwrap());
        let len_in = (hi.0 - n.x).hypot(hi.1 - n.y);
        let len_out = (ho.0 - n.x).hypot(ho.1 - n.y);
        assert!((len_in - 30.0f32.hypot(30.0)).abs() < 1e-3, "{len_in}");
        assert!((len_out - 40.0f32.hypot(40.0)).abs() < 1e-3, "{len_out}");
        assert!(collinear(&n), "handles are on one line through the node");
    }

    #[test]
    fn endpoints_of_open_paths_have_no_handle_facing_the_gap() {
        let mut d = VectorData {
            paths: vec![nvp_core::vector::SubPath {
                nodes: vec![
                    Node::corner(0.0, 0.0),
                    Node::corner(50.0, 30.0),
                    Node::corner(100.0, 0.0),
                ],
                closed: false,
            }],
            ..VectorData::default()
        };
        for node in [0, 2] {
            make_smooth(
                &mut d,
                NodeSel {
                    path: 0,
                    node,
                    part: Part::Node,
                },
            );
        }
        let n = &d.paths[0].nodes;
        assert!(n[0].h_in.is_none() && n[0].h_out.is_some());
        assert!(n[2].h_out.is_none() && n[2].h_in.is_some());
        // Even a handle that is stored on the gap side is neither shown nor grabbable.
        d.paths[0].nodes[0].h_in = Some((-10.0, 0.0));
        d.paths[0].nodes[2].h_out = Some((110.0, 0.0));
        assert!(live_handles(&d.paths[0], 0)[0].1.is_none());
        assert!(live_handles(&d.paths[0], 2)[1].1.is_none());
        assert!(live_handles(&d.paths[0], 0)[1].1.is_some());
        d.paths[0].closed = true;
        assert!(live_handles(&d.paths[0], 0)[0].1.is_some());
        assert!(live_handles(&d.paths[0], 2)[1].1.is_some());
    }

    #[test]
    fn switching_the_fill_type_keeps_the_colour_and_covers_the_shape() {
        let lin = with_fill_kind(&rect_data(), FillKind::Linear);
        let Some(Paint::Linear {
            from, to, stops, ..
        }) = &lin.fill
        else {
            panic!("linear expected");
        };
        assert_eq!((*from, *to), ((10.0, 45.0), (110.0, 45.0)));
        assert_eq!(stops[0].color, [200, 100, 50, 255]);
        assert_eq!(stops[1].color[3], 0, "fades to transparent");

        // Linear -> radial keeps the stops, -> solid keeps the first colour.
        let rad = with_fill_kind(&lin, FillKind::Radial);
        let Some(Paint::Radial {
            center,
            radius,
            stops: s2,
            ..
        }) = &rad.fill
        else {
            panic!("radial expected");
        };
        assert_eq!((*center, *radius), ((60.0, 45.0), 50.0));
        assert_eq!(s2, stops);
        assert_eq!(
            with_fill_kind(&rad, FillKind::Solid).fill,
            Some(Paint::Solid([200, 100, 50, 255]))
        );
        // A shape without a fill stays without one.
        let none = VectorData {
            fill: None,
            ..rect_data()
        };
        assert_eq!(with_fill_kind(&none, FillKind::Linear).fill, None);
    }

    #[test]
    fn gradient_handles_move_the_right_numbers() {
        let mut d = with_fill_kind(&rect_data(), FillKind::Linear);
        assert_eq!(gradient_handles(&d).len(), 2);
        move_gradient(&mut d, GradHandle::To, (90.0, 30.0));
        let Some(Paint::Linear { from, to, .. }) = &d.fill else {
            panic!()
        };
        assert_eq!((*from, *to), ((10.0, 45.0), (90.0, 30.0)));
        let mut r = with_fill_kind(&rect_data(), FillKind::Radial);
        move_gradient(&mut r, GradHandle::Radius, (60.0 + 30.0, 45.0 + 40.0));
        let Some(Paint::Radial { radius, .. }) = &r.fill else {
            panic!()
        };
        assert!((radius - 50.0).abs() < 1e-3);
        move_gradient(&mut r, GradHandle::From, (0.0, 0.0)); // wrong kind: ignored
        assert!(gradient_handles(&rect_data()).is_empty());
    }

    #[test]
    fn stroke_gradient_handles_are_separate_from_the_fill_ones() {
        let mut d = with_fill_kind(&rect_data(), FillKind::Linear);
        d.stroke = Some(nvp_core::StrokeStyle::solid([0, 0, 0, 255], 4.0));
        assert!(gradient_handles_of(&d, GradTarget::Stroke).is_empty());
        let b = sv::bounds(&d).unwrap();
        if let Some(s) = &mut d.stroke {
            s.paint = paint_of_kind(&s.paint, FillKind::Radial, b);
        }
        let fill_before = d.fill.clone();
        let hs = gradient_handles_of(&d, GradTarget::Stroke);
        assert_eq!(hs.len(), 2);
        move_gradient_of(
            &mut d,
            GradTarget::Stroke,
            GradHandle::Radius,
            (200.0, 45.0),
        );
        assert_eq!(d.fill, fill_before, "the fill is untouched");
        let Some(nvp_core::StrokeStyle {
            paint: Paint::Radial { center, radius, .. },
            ..
        }) = &d.stroke
        else {
            panic!("radial outline")
        };
        assert!((radius - (200.0 - center.0)).abs() < 1e-3);
        // A handle of the wrong kind or on a shape without an outline is ignored.
        move_gradient_of(&mut d, GradTarget::Stroke, GradHandle::From, (0.0, 0.0));
        d.stroke = None;
        move_gradient_of(&mut d, GradTarget::Stroke, GradHandle::Center, (1.0, 1.0));
        assert!(gradient_handles_of(&d, GradTarget::Stroke).is_empty());
    }

    #[test]
    fn pen_paths_follow_the_options_bar() {
        let pts = |n: usize| PenState {
            nodes: (0..n)
                .map(|i| Node::corner(10.0 * i as f32, if i % 2 == 0 { 0.0 } else { 50.0 }))
                .collect(),
            ..PenState::default()
        };
        // Fill on, stroke off (the bar's default): an open path is filled, not stroked.
        let mut ui = Ui::new();
        ui.pen = Some(pts(3));
        finish_pen(&mut ui, false);
        let v = ui
            .doc
            .vector(ui.selected.expect("selected"))
            .expect("shape");
        assert!(v.fill.is_some() && v.stroke.is_none());
        assert!(!v.paths[0].closed);
        // Fill and stroke both on: both are made.
        let mut ui = Ui::new();
        ui.vector_style.stroke_on = true;
        ui.pen = Some(pts(3));
        finish_pen(&mut ui, true);
        let v = ui
            .doc
            .vector(ui.selected.expect("selected"))
            .expect("shape");
        assert!(v.fill.is_some() && v.stroke.is_some() && v.paths[0].closed);
        // Fill off, stroke on: stroke only.
        let mut ui = Ui::new();
        ui.vector_style.fill_on = false;
        ui.vector_style.stroke_on = true;
        ui.pen = Some(pts(3));
        finish_pen(&mut ui, false);
        let v = ui
            .doc
            .vector(ui.selected.expect("selected"))
            .expect("shape");
        assert!(v.fill.is_none() && v.stroke.is_some());
        // Two points cannot enclose anything: a line keeps its stroke.
        let mut ui = Ui::new();
        ui.pen = Some(pts(2));
        finish_pen(&mut ui, false);
        let v = ui
            .doc
            .vector(ui.selected.expect("selected"))
            .expect("shape");
        assert!(v.fill.is_none() && v.stroke.is_some());
    }

    #[test]
    fn rounding_through_the_ui_is_one_undo_step_and_keeps_the_shape_editable() {
        let mut ui = Ui::new();
        let steps = ui.history.labels().count();
        ui.add_shape("Box", vec![sv::rectangle(100.0, 100.0, 300.0, 250.0)]);
        let id = ui.selected.expect("selected");
        ui.corner_radius = 30.0;
        round_all_corners(&mut ui);
        assert_eq!(ui.history.labels().count(), steps + 2);
        let v = ui.doc.vector(id).expect("still a shape");
        assert_eq!(v.paths[0].nodes.len(), 8);
        // The top-left corner is no longer filled.
        assert!(!sv::contains(v, (101.0, 101.0)));
        assert!(sv::contains(v, (200.0, 175.0)));
        ui.undo();
        assert_eq!(ui.doc.vector(id).expect("shape").paths[0].nodes.len(), 4);
        // Nothing left to round: the user is told.
        ui.redo();
        round_all_corners(&mut ui);
        assert!(
            ui.message
                .as_deref()
                .unwrap_or("")
                .contains("no straight corners")
        );
    }

    #[test]
    fn open_close_button_shows_state_and_reports_the_toggle() {
        let mut ui = Ui::new();
        ui.add_shape(
            "Tri",
            vec![SubPath {
                nodes: vec![
                    Node::corner(10.0, 10.0),
                    Node::corner(60.0, 10.0),
                    Node::corner(30.0, 50.0),
                ],
                closed: false,
            }],
        );
        let id = ui.selected.expect("selected");
        ui.set_node_selection(id, vec![(0, 1)]);
        assert_eq!(toggle_closed_label(&ui), "Close path");
        ui.message = None;
        edit_selected_node(&mut ui, NodeEdit::ToggleClosed);
        assert_eq!(ui.message.as_deref(), Some("Path closed"));
        assert_eq!(toggle_closed_label(&ui), "Open path");
        edit_selected_node(&mut ui, NodeEdit::ToggleClosed);
        assert_eq!(ui.message.as_deref(), Some("Path opened"));
        assert_eq!(toggle_closed_label(&ui), "Close path");
    }

    #[test]
    fn several_nodes_can_be_selected_nudged_aligned_and_deleted_in_single_undo_steps() {
        let mut ui = Ui::new();
        ui.add_shape(
            "Zig",
            vec![SubPath {
                nodes: vec![
                    Node::corner(100.0, 100.0),
                    Node::corner(150.0, 160.0),
                    Node::corner(200.0, 110.0),
                    Node::corner(260.0, 170.0),
                    Node::corner(320.0, 100.0),
                ],
                closed: false,
            }],
        );
        let id = ui.selected.expect("selected");
        let node = |ui: &Ui, i: usize| ui.doc.vector(id).expect("shape").paths[0].nodes[i];
        // Nothing selected: nothing happens, and the user hears why.
        ui.node_align(sv::Align::Left);
        assert!(ui.message.is_some());

        ui.set_node_selection(id, vec![(0, 1), (0, 3)]);
        assert_eq!(ui.selected_nodes(), vec![(0, 1), (0, 3)]);
        assert!(ui.is_node_selected(0, 3) && !ui.is_node_selected(0, 2));
        let steps = ui.history.labels().count();
        ui.nudge_nodes(5.0, -10.0);
        assert_eq!(ui.history.labels().count(), steps + 1);
        assert_eq!((node(&ui, 1).x, node(&ui, 1).y), (155.0, 150.0));
        assert_eq!((node(&ui, 3).x, node(&ui, 3).y), (265.0, 160.0));
        assert_eq!((node(&ui, 2).x, node(&ui, 2).y), (200.0, 110.0));

        // Align the two to the left one's x: one undo step.
        ui.node_align(sv::Align::Left);
        assert_eq!(node(&ui, 3).x, 155.0);
        assert_eq!(ui.history.labels().count(), steps + 2);
        ui.undo();
        assert_eq!(node(&ui, 3).x, 265.0);

        // Three nodes spaced evenly.
        ui.set_node_selection(id, vec![(0, 0), (0, 1), (0, 4)]);
        ui.node_distribute(true);
        assert!((node(&ui, 1).x - 210.0).abs() < 1e-3, "{}", node(&ui, 1).x);

        // Deleting both selected nodes keeps the other three and clears the selection.
        ui.set_node_selection(id, vec![(0, 1), (0, 3)]);
        delete_selected_node(&mut ui);
        assert_eq!(ui.doc.vector(id).expect("shape").paths[0].nodes.len(), 3);
        assert!(ui.selected_nodes().is_empty());
        ui.undo();
        assert_eq!(ui.doc.vector(id).expect("shape").paths[0].nodes.len(), 5);

        // Break, then join the two halves again.
        ui.set_node_selection(id, vec![(0, 2)]);
        ui.node_op(sv::PathOp::Break, "Break path");
        assert_eq!(ui.doc.vector(id).expect("shape").paths.len(), 2);
        ui.set_node_selection(id, vec![(0, 2), (1, 0)]);
        ui.node_op(sv::PathOp::Join { average: true }, "Join nodes");
        assert_eq!(ui.doc.vector(id).expect("shape").paths.len(), 1);
        assert_eq!(ui.doc.vector(id).expect("shape").paths[0].nodes.len(), 5);

        // A node selection means nothing for another layer.
        ui.set_node_selection(id, vec![(0, 1)]);
        ui.select_only(nvp_core::LayerId(id.0 + 1000));
        assert!(ui.selected_nodes().is_empty());
    }

    #[test]
    fn simplify_offset_and_expand_stroke_through_the_ui() {
        let mut ui = Ui::new();
        let dense: Vec<Node> = (0..=40)
            .map(|i| {
                let a = std::f32::consts::PI * i as f32 / 40.0;
                Node::corner(200.0 + 100.0 * a.cos(), 200.0 + 100.0 * a.sin())
            })
            .collect();
        ui.add_shape(
            "Arc",
            vec![SubPath {
                nodes: dense,
                closed: false,
            }],
        );
        let id = ui.selected.expect("selected");
        let count = |ui: &Ui| ui.doc.vector(id).expect("shape").node_count();
        assert_eq!(count(&ui), 41);
        ui.node_simplify();
        assert!(count(&ui) < 10, "{}", count(&ui));
        ui.undo();
        assert_eq!(count(&ui), 41);
        // A line style appears with Expand stroke gone through.
        ui.redo();
        let before = ui.history.labels().count();
        ui.node_opts.distance = 6.0;
        ui.node_offset();
        assert_eq!(ui.history.labels().count(), before + 1);
        let v = ui.doc.vector(id).expect("shape");
        assert!(v.paths[0].closed, "an open path offsets to an outline");
        // Expanding the outline (if the new shape has one) leaves a filled shape.
        let has_stroke = ui.doc.vector(id).expect("shape").stroke.is_some();
        ui.message = None;
        ui.expand_stroke_selected();
        let v = ui.doc.vector(id).expect("shape");
        if has_stroke {
            assert!(v.stroke.is_none() && v.fill.is_some());
        } else {
            assert!(ui.message.is_some());
        }
    }

    #[test]
    fn the_node_options_bar_draws_for_every_selection_state() {
        let mut ui = Ui::new();
        ui.add_shape("Box", vec![sv::rectangle(100.0, 100.0, 300.0, 250.0)]);
        let id = ui.selected.expect("selected");
        let ctx = egui::Context::default();
        for sel in [vec![], vec![(0, 1)], vec![(0, 0), (0, 1), (0, 2)]] {
            ui.set_node_selection(id, sel);
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui2| node_options(ui2, &mut ui));
            out.textures_delta.clear();
        }
    }

    fn line_path() -> Vec<SubPath> {
        vec![SubPath {
            nodes: vec![Node::corner(50.0, 100.0), Node::corner(350.0, 100.0)],
            closed: false,
        }]
    }

    #[test]
    fn new_shapes_inherit_the_brush_of_the_style_and_it_survives_a_look_change() {
        let mut style = VectorStyle {
            width: 20.0,
            brush: Some(PathBrush::tapered()),
            ..VectorStyle::default()
        };
        let data = style.shape(line_path());
        let stroke = data
            .stroke
            .as_ref()
            .expect("an open path is drawn with its stroke");
        assert_eq!(stroke.brush, Some(PathBrush::tapered()));
        assert_eq!(VectorStyle::of(&data).brush, Some(PathBrush::tapered()));

        // Only the brush changes: the colour and width of the shape are not touched.
        let old = VectorStyle::of(&data);
        style = VectorStyle {
            brush: Some(PathBrush::stamp(StampShape::Star)),
            ..old.clone()
        };
        let next = VectorStyle::apply_changes(&data, &old, &style);
        let s = next.stroke.expect("stroke");
        assert_eq!(s.brush, Some(PathBrush::stamp(StampShape::Star)));
        assert_eq!(s.width, 20.0);
        // Back to a plain line, and a change of colour alone keeps whatever brush a shape has.
        let plain = VectorStyle {
            brush: None,
            ..old.clone()
        };
        assert!(
            VectorStyle::apply_changes(&data, &old, &plain)
                .stroke
                .expect("s")
                .brush
                .is_none()
        );
        let recolour = VectorStyle {
            stroke: [9, 9, 9, 255],
            fill: [1, 2, 3, 255],
            ..old.clone()
        };
        let kept = VectorStyle::apply_changes(&data, &old, &recolour);
        assert_eq!(kept.stroke.expect("s").brush, Some(PathBrush::tapered()));
    }

    #[test]
    fn stroke_options_change_one_at_a_time_and_each_shape_keeps_its_own_others() {
        use nvp_core::{Arrow, ArrowShape, ProfilePreset, StrokeAlign, WidthProfile};
        let mut data = VectorStyle::default().shape(line_path());
        // The shape already has a profile; the style change adds an arrowhead and an alignment.
        data.stroke.as_mut().expect("stroke").opts.profile =
            Some(WidthProfile::preset(ProfilePreset::TaperEnd));
        let old = VectorStyle::of(&data);
        let new = VectorStyle {
            opts: nvp_core::StrokeOpts {
                arrow_end: Some(Arrow::new(ArrowShape::Diamond)),
                align: StrokeAlign::Outside,
                profile: old.opts.profile.clone(),
                ..nvp_core::StrokeOpts::default()
            },
            ..old.clone()
        };
        let out = VectorStyle::apply_changes(&data, &old, &new);
        let o = out.stroke.expect("stroke").opts;
        assert_eq!(o.align, StrokeAlign::Outside);
        assert_eq!(o.arrow_end.map(|a| a.shape), Some(ArrowShape::Diamond));
        assert_eq!(
            o.profile,
            Some(WidthProfile::preset(ProfilePreset::TaperEnd)),
            "untouched options stay"
        );
        // A new shape drawn with the style gets the options too.
        let fresh = new.shape(line_path());
        assert_eq!(fresh.stroke.expect("s").opts, new.opts);
    }

    #[test]
    fn a_brush_can_be_set_on_several_selected_shapes_at_once_with_one_undo_step() {
        let mut ui = Ui::new();
        ui.doc = nvp_core::Document::new(600, 400, 72.0);
        ui.history = nvp_core::History::new();
        let make = |ui: &mut Ui, y: f32| {
            ui.selected = None;
            ui.vector_style.width = 14.0;
            ui.add_shape(
                "line",
                vec![SubPath {
                    nodes: vec![Node::corner(50.0, y), Node::corner(350.0, y)],
                    closed: false,
                }],
            );
            ui.selected.expect("line")
        };
        let a = make(&mut ui, 100.0);
        let b = make(&mut ui, 200.0);
        ui.select_layers(&[a, b], false);
        let steps = ui.history.labels().count();
        let old = VectorStyle::of(ui.doc.vector(b).expect("shape"));
        let new = VectorStyle {
            brush: Some(PathBrush::stamp(StampShape::Heart)),
            ..old.clone()
        };
        ui.restyle_selected(&old, &new);
        ui.commit_vector_edit("Edit shape");
        assert_eq!(ui.history.labels().count(), steps + 1);
        for id in [a, b] {
            let s = ui
                .doc
                .vector(id)
                .expect("shape")
                .stroke
                .clone()
                .expect("stroke");
            assert_eq!(s.brush, Some(PathBrush::stamp(StampShape::Heart)));
        }
        // The drawn picture really changed: a stamp stroke has gaps along the line.
        let dots = |ui: &Ui, id: LayerId| {
            let t = ui.doc.layer(id).expect("layer").transform;
            let img = ui.doc.pixels(id).expect("pixels");
            (0..img.width())
                .filter(|&x| {
                    let cx = x as f32 + t.tx;
                    (60.0..340.0).contains(&cx)
                        && img.pixel(x, (100.0 - t.ty) as u32 + if id == b { 100 } else { 0 })[3]
                            > 0
                })
                .count()
        };
        let covered = dots(&ui, a);
        assert!(
            covered > 0 && covered < 250,
            "stamps leave gaps: {covered} of 280 columns"
        );
        ui.undo();
        let s = ui
            .doc
            .vector(a)
            .expect("shape")
            .stroke
            .clone()
            .expect("stroke");
        assert!(s.brush.is_none());
    }

    #[test]
    fn the_brush_controls_draw_and_change_the_settings() {
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(500.0, 500.0),
            )),
            ..Default::default()
        };
        for brush in [
            None,
            Some(PathBrush::tapered()),
            Some(PathBrush::stamp(StampShape::Leaf)),
        ] {
            let mut b = brush.clone();
            let mut out = ctx.run_ui(raw.clone(), |ui| {
                let changed = brush_combo(ui, "t", &mut b) | brush_params(ui, &mut b);
                assert!(!changed, "nothing is touched without input");
            });
            out.textures_delta.clear();
            assert_eq!(b, brush);
            assert!(!out.shapes.is_empty());
        }
        let labels: Vec<String> = brush_choices().into_iter().map(|c| c.0).collect();
        assert_eq!(labels.len(), 2 + StampShape::ALL.len());
        assert_eq!(&labels[..2], &["Plain line", "Tapered"]);
    }
}
