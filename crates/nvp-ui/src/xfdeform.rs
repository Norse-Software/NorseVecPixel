//! The non-affine modes of Free Transform (`freexf.rs`): Distort, Perspective and Warp.
//!
//! The session's box (`FreeXf::rect`, box space) is sent to the canvas by a point function:
//! a projective map onto four free corners (Distort, Perspective; the corners must make a
//! convex quadrilateral) or a smooth Catmull-Rom surface through a grid of points (Warp; a
//! preset fills the grid from its formula, `nvp_core::WarpSpec`). What changes per target:
//!
//! * pixel layers and smart objects get a non-destructive `Warp` in their own pixel grid
//!   (perspective corners or a mesh), shown live at preview quality while a point is dragged;
//! * shapes have every path bent through the function (`nvp_vector::distort_data`, refitted;
//!   only the nodes and handles are moved while dragging) and stay sharp;
//! * text layers become shapes (one undo step with the rest);
//! * the selection outline is bent with `nvp_raster::warp_mask`;
//! * a group is bent child by child: every pixel layer, smart object, shape and text inside
//!   it gets the map in its own grid (the group's own transform stays); a group with a mask,
//!   a blend range or a live group mode is refused;
//! * a mask of a pixel layer is warped with the picture (`nvp_raster::render_warp_masked`);
//! * picture frames, tables and fill layers are refused with a reason.
//!
//! A single pixel layer that already has a warp is edited: the session takes that warp's
//! rectangle and points, so the Perspective and Mesh Warp tools keep working on old warps.

use nvp_core::warp::mesh_eval;
use nvp_core::{
    LayerId, LayerKind, Rect, SetWarp, TiledImage, Transform, VectorData, Warp, WarpKind,
    WarpPreset, WarpSpec,
};

use crate::app::Ui;
use crate::freexf::{FreeXf, XfTarget};
use crate::xfbox::{self, Pt};

/// Which kind of change the Free Transform frame makes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum XfMode {
    /// Move, scale, turn and skew (affine).
    #[default]
    Free,
    /// Every corner moves on its own.
    Distort,
    /// Corners move in pairs (a symmetric trapezoid).
    Perspective,
    /// A smooth grid of points, from a preset or dragged by hand.
    Warp,
}

impl XfMode {
    pub const ALL: [XfMode; 4] = [
        XfMode::Free,
        XfMode::Distort,
        XfMode::Perspective,
        XfMode::Warp,
    ];

    pub fn label(self) -> &'static str {
        match self {
            XfMode::Free => "Free",
            XfMode::Distort => "Distort",
            XfMode::Perspective => "Perspective",
            XfMode::Warp => "Warp",
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            XfMode::Free => "free",
            XfMode::Distort => "distort",
            XfMode::Perspective => "perspective",
            XfMode::Warp => "warp",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.code() == code)
    }

    /// The four corners are free (Distort or Perspective).
    pub fn is_quad(self) -> bool {
        matches!(self, XfMode::Distort | XfMode::Perspective)
    }
}

/// The grid of Warp mode, in canvas pixels, row-major.
#[derive(Clone, Debug, PartialEq)]
pub struct XfMesh {
    pub cols: u32,
    pub rows: u32,
    pub points: Vec<Pt>,
}

impl XfMesh {
    /// The four outer corners: top-left, top-right, bottom-right, bottom-left.
    pub fn outer(&self) -> [Pt; 4] {
        let (c, r) = (self.cols as usize, self.rows as usize);
        [
            self.points[0],
            self.points[c - 1],
            self.points[c * r - 1],
            self.points[c * (r - 1)],
        ]
    }

    fn as_arrays(&self) -> Vec<[f32; 2]> {
        self.points.iter().map(|p| [p.0, p.1]).collect()
    }

    /// The point of the smooth surface at grid position (`u`, `v`).
    pub fn eval(&self, u: f32, v: f32) -> Pt {
        let p = mesh_eval(&self.as_arrays(), self.cols, self.rows, u, v);
        (p[0], p[1])
    }
}

/// What a target layer looked like when the deform began, and how to change it.
// A session holds a handful of these, so the size difference does not matter.
#[allow(clippy::large_enum_variant)]
pub(crate) enum Deform {
    /// A pixel layer or smart object: gets a warp over `src` (its own pixel grid).
    Pixels {
        id: LayerId,
        src: [i32; 4],
        warp0: Option<Warp>,
        /// Layer grid -> canvas.
        to_canvas: Transform,
    },
    /// A shape, or a text layer that becomes one.
    Shape {
        id: LayerId,
        /// The shape (for text: the letters' outlines) before the deform.
        data: VectorData,
        /// The layer's pixels, vector record and own transform as they were (restored on
        /// cancel; `vector0` is `None` for text).
        pixels: TiledImage,
        vector0: Option<VectorData>,
        own0: Transform,
        /// The layer transform that goes with `data` (for text: the converted shape's).
        base_t: Transform,
        /// Shape space -> canvas.
        to_canvas: Transform,
        /// For text: the conversion (shape, picture, transform) recorded first on commit.
        text: Option<(VectorData, TiledImage, Transform)>,
    },
}

enum Kind {
    Affine(Transform),
    Proj([f64; 9]),
    Mesh(XfMesh),
}

/// Start canvas -> new canvas for a running deform.
pub(crate) struct CanvasMap {
    inv_base: Transform,
    rect: Rect,
    kind: Kind,
}

impl CanvasMap {
    /// Box space -> canvas.
    pub fn of_box(&self, b: (f64, f64)) -> (f64, f64) {
        match &self.kind {
            Kind::Affine(m) => {
                let p = m.apply((b.0 as f32, b.1 as f32));
                (f64::from(p.0), f64::from(p.1))
            }
            Kind::Proj(h) => xfbox::apply_h(h, b),
            Kind::Mesh(mesh) => {
                let (w, h) = (
                    f64::from(self.rect.width()).max(1e-6),
                    f64::from(self.rect.height()).max(1e-6),
                );
                let u = (b.0 - f64::from(self.rect.x0)) / w * f64::from(mesh.cols - 1);
                let v = (b.1 - f64::from(self.rect.y0)) / h * f64::from(mesh.rows - 1);
                let p = mesh.eval(u as f32, v as f32);
                (f64::from(p.0), f64::from(p.1))
            }
        }
    }

    /// A canvas point (as it was at the start) -> where it goes.
    pub fn apply(&self, c: (f64, f64)) -> (f64, f64) {
        let b = self.inv_base.apply((c.0 as f32, c.1 as f32));
        self.of_box((f64::from(b.0), f64::from(b.1)))
    }

    /// Straight lines stay straight (a projective or affine map).
    pub fn keeps_lines(&self) -> bool {
        !matches!(self.kind, Kind::Mesh(_))
    }
}

impl FreeXf {
    /// The running deform's point function, `None` when the box has collapsed.
    pub(crate) fn canvas_map(&self) -> Option<CanvasMap> {
        let inv_base = self.base.inverse()?;
        let kind = match self.mode {
            XfMode::Free => Kind::Affine(self.matrix()),
            XfMode::Distort | XfMode::Perspective => {
                Kind::Proj(xfbox::homography(self.rect, self.corners)?)
            }
            XfMode::Warp => Kind::Mesh(self.mesh.clone()?),
        };
        Some(CanvasMap {
            inv_base,
            rect: self.rect,
            kind,
        })
    }

    /// The grid of `spec` (4 x 4) laid over the session's four corners.
    pub(crate) fn preset_mesh(&self, spec: WarpSpec) -> Option<XfMesh> {
        let h = xfbox::homography(self.rect, self.corners)?;
        let (w, ht) = (f64::from(self.rect.width()), f64::from(self.rect.height()));
        let points = spec
            .mesh()
            .into_iter()
            .map(|[u, v]| {
                let b = (
                    f64::from(self.rect.x0) + f64::from(u) * w,
                    f64::from(self.rect.y0) + f64::from(v) * ht,
                );
                let p = xfbox::apply_h(&h, b);
                (p.0 as f32, p.1 as f32)
            })
            .collect::<Vec<_>>();
        points
            .iter()
            .all(|p| p.0.is_finite() && p.1.is_finite())
            .then_some(XfMesh {
                cols: nvp_core::PRESET_GRID,
                rows: nvp_core::PRESET_GRID,
                points,
            })
    }

    /// A flat `cols` x `rows` grid over the session's four corners.
    pub(crate) fn flat_mesh(&self, cols: u32, rows: u32) -> Option<XfMesh> {
        let (cols, rows) = (
            cols.clamp(nvp_core::MIN_MESH, nvp_core::MAX_MESH),
            rows.clamp(nvp_core::MIN_MESH, nvp_core::MAX_MESH),
        );
        let h = xfbox::homography(self.rect, self.corners)?;
        let mut points = Vec::new();
        for j in 0..rows {
            for i in 0..cols {
                let b = (
                    f64::from(self.rect.x0)
                        + f64::from(self.rect.width()) * f64::from(i) / f64::from(cols - 1),
                    f64::from(self.rect.y0)
                        + f64::from(self.rect.height()) * f64::from(j) / f64::from(rows - 1),
                );
                let p = xfbox::apply_h(&h, b);
                points.push((p.0 as f32, p.1 as f32));
            }
        }
        Some(XfMesh { cols, rows, points })
    }
}

/// The warp of a pixel layer for the map `m`.
fn pixel_warp(
    src: [i32; 4],
    to_canvas: Transform,
    quad: bool,
    mesh: Option<(u32, u32)>,
    m: &CanvasMap,
) -> Option<Warp> {
    let back = to_canvas.inverse()?;
    let [x, y, w, h] = src.map(|v| v as f32);
    let through = |p: Pt| -> [f32; 2] {
        let c = to_canvas.apply(p);
        let n = m.apply((f64::from(c.0), f64::from(c.1)));
        let q = back.apply((n.0 as f32, n.1 as f32));
        [q.0, q.1]
    };
    let warp = if quad {
        Warp {
            src,
            kind: WarpKind::Perspective {
                corners: [(x, y), (x + w, y), (x + w, y + h), (x, y + h)].map(through),
            },
        }
    } else {
        let (cols, rows) = mesh?;
        let mut points = Vec::new();
        for j in 0..rows {
            for i in 0..cols {
                points.push(through((
                    x + w * i as f32 / (cols - 1) as f32,
                    y + h * j as f32 / (rows - 1) as f32,
                )));
            }
        }
        Warp {
            src,
            kind: WarpKind::Mesh { cols, rows, points },
        }
    };
    let ok = warp
        .handles()
        .iter()
        .all(|p| p[0].is_finite() && p[1].is_finite());
    let mut w = warp;
    (ok && w.sanitize()).then_some(w)
}

/// `data` (shape space, placed by `to_canvas`) bent by `m`.
fn shape_bent(
    data: &VectorData,
    to_canvas: Transform,
    m: &CanvasMap,
    refit: bool,
) -> Option<VectorData> {
    let back = to_canvas.inverse()?;
    let f = |p: (f64, f64)| -> (f64, f64) {
        let c = to_canvas.apply((p.0 as f32, p.1 as f32));
        let n = m.apply((f64::from(c.0), f64::from(c.1)));
        let q = back.apply((n.0 as f32, n.1 as f32));
        (f64::from(q.0), f64::from(q.1))
    };
    let opts = nvp_vector::DistortOpts {
        straight_lines: m.keeps_lines(),
        refit,
        ..nvp_vector::DistortOpts::default()
    };
    let mut out = nvp_vector::distort_data(data, &f, opts);
    out.sanitize();
    Some(out)
}

/// What one deformed layer shows: pixels via a warp, or a re-drawn shape.
// Short-lived, a few per frame.
#[allow(clippy::large_enum_variant)]
enum Shown {
    Warp(LayerId, Warp),
    Shape {
        id: LayerId,
        data: VectorData,
        img: TiledImage,
        own: Transform,
        is_shape: bool,
    },
}

impl Ui {
    /// The layers a deform really changes: the targets, with every group replaced by the
    /// pixel layers, smart objects, shapes and text inside it (each gets the map's warp in its
    /// own grid, so a group bends child by child). A group with a mask, a blend range or a
    /// live group mode, or anything inside that cannot be bent, refuses the whole deform.
    fn deform_leaves(&self, ids: &[LayerId]) -> Result<Vec<LayerId>, String> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        let mut stack: Vec<LayerId> = ids.iter().rev().copied().collect();
        while let Some(id) = stack.pop() {
            let layer = self.doc.layer(id).ok_or("A layer has gone")?;
            match layer.kind {
                LayerKind::Group => {
                    let name = &layer.name;
                    if self.doc.mask(id).is_some() {
                        return Err(format!(
                            "\"{name}\" is a group with a layer mask: apply or delete the mask \
                             first, a group is bent child by child and its mask would not follow"
                        ));
                    }
                    if layer.group_mode.is_live() {
                        return Err(format!(
                            "\"{name}\" is a live group (stack mode): set its mode back to \
                             Normal before bending it"
                        ));
                    }
                    if layer.blend_if.is_some_and(|b| !b.is_open()) {
                        return Err(format!(
                            "\"{name}\" has blend ranges, which would not bend with it: reset \
                             them first"
                        ));
                    }
                    for &c in layer.children.iter().rev() {
                        let k = self.doc.layer(c).map(|l| l.kind);
                        // Adjustments and filters inside act on the result; they stay as they are
                        // (fill layers are refused further down).
                        if matches!(k, Some(LayerKind::Adjustment | LayerKind::LiveFilter)) {
                            continue;
                        }
                        stack.push(c);
                    }
                }
                _ => {
                    if !out.contains(&id) {
                        out.push(id);
                    }
                }
            }
        }
        if out.is_empty() {
            return Err("There is nothing to bend: the group has no layers of its own".into());
        }
        Ok(out)
    }

    /// Gets the session's targets ready for a non-affine mode: every layer must be a pixel
    /// layer, smart object, shape or text (no groups, frames, tables, fills, masks), and a
    /// layer with a warp must be the only one. Returns the deforms and, for a single warped
    /// layer, the warp to edit.
    pub(crate) fn prepare_deform(&self, ids: &[LayerId]) -> Result<Prepared, String> {
        let mut out = Vec::new();
        let mut editing = None;
        let leaves = self.deform_leaves(ids)?;
        let nested = leaves != ids;
        for &id in &leaves {
            let layer = self.doc.layer(id).ok_or("A layer has gone")?;
            let parents = layer
                .parent
                .map_or(Transform::IDENTITY, |p| self.doc.effective_transform(p));
            let name = &layer.name;
            match layer.kind {
                LayerKind::Pixel | LayerKind::Embedded => {}
                _ => {
                    return Err(format!(
                        "\"{name}\" cannot be distorted: only pixel layers, smart objects, \
                         shapes, text and the selection can"
                    ));
                }
            }
            if (self.doc.vector(id).is_some() || self.doc.text(id).is_some())
                && self.doc.mask(id).is_some()
                && layer.mask_enabled
            {
                return Err(format!(
                    "\"{name}\" is a shape or text with a layer mask, which would not bend with \
                     it: apply or delete the mask first (Layer > Layer Mask)"
                ));
            }
            if let Some(v) = self.doc.vector(id) {
                let to_canvas = Transform::translate(-(v.origin.0 as f32), -(v.origin.1 as f32))
                    .then(layer.transform)
                    .then(parents);
                out.push(Deform::Shape {
                    id,
                    data: v.clone(),
                    pixels: self
                        .doc
                        .pixels(id)
                        .cloned()
                        .ok_or("A shape has no picture")?,
                    vector0: Some(v.clone()),
                    own0: layer.transform,
                    base_t: layer.transform,
                    to_canvas,
                    text: None,
                });
                continue;
            }
            if self.doc.text(id).is_some() {
                let (data, img, t, _) = self.text_shape_parts(id)?;
                let to_canvas =
                    Transform::translate(-(data.origin.0 as f32), -(data.origin.1 as f32))
                        .then(t)
                        .then(parents);
                out.push(Deform::Shape {
                    id,
                    data: data.clone(),
                    pixels: self
                        .doc
                        .pixels(id)
                        .cloned()
                        .ok_or("The text has no picture")?,
                    vector0: None,
                    own0: layer.transform,
                    base_t: t,
                    to_canvas,
                    text: Some((data, img, t)),
                });
                continue;
            }
            if self.doc.imageframe(id).is_some() || self.doc.table(id).is_some() {
                return Err(format!(
                    "\"{name}\" is a picture frame or a table: rasterise it first (Layer menu) \
                     to distort it"
                ));
            }
            let warp0 = self.doc.warp(id).cloned();
            let to_canvas = self.doc.effective_transform(id);
            let src = match &warp0 {
                Some(w) => {
                    if nested || leaves.len() > 1 {
                        return Err(format!(
                            "\"{name}\" already has a warp: Apply or Reset it first, or \
                             transform it on its own"
                        ));
                    }
                    editing = Some((id, w.clone()));
                    w.src
                }
                None => {
                    let img = self.doc.picture(id).ok_or("The layer has no pixels")?;
                    let (x0, y0, x1, y1) = img
                        .content_bounds()
                        .ok_or("The layer is empty, there is nothing to distort")?;
                    [x0 as i32, y0 as i32, (x1 - x0) as i32, (y1 - y0) as i32]
                }
            };
            out.push(Deform::Pixels {
                id,
                src,
                warp0,
                to_canvas,
            });
        }
        Ok((out, editing))
    }

    /// Switches the running Free Transform to `mode`. Entering a non-affine mode checks the
    /// targets (see `prepare_deform`) and keeps the frame where it is.
    pub fn set_free_mode(&mut self, mode: XfMode) -> Result<(), String> {
        let Some(fx) = self.free_xf.as_ref() else {
            return Err("Free Transform is not active".into());
        };
        if fx.mode == mode {
            return Ok(());
        }
        if fx.implicit {
            return Err("Start Free Transform (Ctrl+T) to distort".into());
        }
        let from = fx.mode;
        if mode == XfMode::Free {
            self.restore_deform();
            if let Some(fx) = self.free_xf.as_mut() {
                fx.mode = XfMode::Free;
                fx.mesh = None;
                fx.deform.clear();
            }
            self.show_free_transform();
            return Ok(());
        }
        if from == XfMode::Free {
            let ids = match &fx.target {
                XfTarget::Layers(ids) => ids.clone(),
                XfTarget::Selection => Vec::new(),
            };
            let (deform, editing) = self.prepare_deform(&ids)?;
            let Some(fx) = self.free_xf.as_mut() else {
                return Err("Free Transform is not active".into());
            };
            if let Some((id, w)) = editing {
                if !fx.now.is_identity() {
                    return Err(
                        "This layer has a warp: commit or reset the free transform first, then \
                         distort it"
                            .into(),
                    );
                }
                if w.is_triangles() {
                    return Err(
                        "This layer has puppet pins: apply or remove them first, then distort it"
                            .into(),
                    );
                }
                let kind_ok = match &w.kind {
                    WarpKind::Perspective { .. } => mode.is_quad() || mode == XfMode::Warp,
                    WarpKind::Mesh { .. } => mode == XfMode::Warp,
                    WarpKind::Triangles { .. } => false,
                };
                if !kind_ok {
                    return Err(
                        "This layer has a mesh warp: use Warp mode, or Reset the warp first".into(),
                    );
                }
                // Edit the layer's own warp: its rectangle in the layer's pixels is the box.
                let [x, y, sw, sh] = w.src.map(|v| v as f32);
                fx.rect = Rect {
                    x0: x,
                    y0: y,
                    x1: x + sw,
                    y1: y + sh,
                };
                fx.pivot = fx.rect.center();
                let _ = id;
                match &w.kind {
                    WarpKind::Perspective { corners } => {
                        fx.corners = corners.map(|p| fx.base.apply((p[0], p[1])));
                        fx.mesh = None;
                    }
                    WarpKind::Mesh { cols, rows, points } => {
                        fx.corners = xfbox::corners(fx.rect, fx.base);
                        fx.mesh = Some(XfMesh {
                            cols: *cols,
                            rows: *rows,
                            points: points.iter().map(|p| fx.base.apply((p[0], p[1]))).collect(),
                        });
                        fx.warp.preset = WarpPreset::Custom;
                    }
                    WarpKind::Triangles { .. } => {}
                }
            } else {
                fx.corners = xfbox::corners(fx.rect, fx.matrix());
            }
            fx.deform = deform;
        }
        let Some(fx) = self.free_xf.as_mut() else {
            return Err("Free Transform is not active".into());
        };
        if !xfbox::convex(fx.corners) {
            return Err("The frame is not a usable four-sided shape".into());
        }
        fx.mode = mode;
        if mode == XfMode::Warp {
            if fx.mesh.is_none() {
                fx.mesh = if fx.warp.preset == WarpPreset::Custom {
                    let (c, r) = fx.mesh_size;
                    fx.flat_mesh(c, r)
                } else {
                    fx.preset_mesh(fx.warp)
                };
            }
        } else {
            fx.mesh = None;
        }
        self.show_free_transform();
        Ok(())
    }

    /// Starts Free Transform on `target` straight in `mode` (the Perspective and Mesh Warp
    /// tools, Layer > Transform > Distort/Perspective/Warp). A failure leaves nothing running.
    pub fn begin_free_transform_mode(
        &mut self,
        target: Option<XfTarget>,
        mode: XfMode,
    ) -> Result<(), String> {
        self.begin_free_transform(target)?;
        if let Err(e) = self.set_free_mode(mode) {
            self.cancel_free_transform();
            return Err(e);
        }
        Ok(())
    }

    /// Layer > Transform > Distort / Perspective / Warp: Free Transform in that mode on what
    /// Ctrl+T would pick (a running session just changes mode).
    pub fn start_free_mode(&mut self, mode: XfMode) {
        let result = if self.free_xf.as_ref().is_some_and(|f| !f.implicit) {
            self.set_free_mode(mode)
        } else {
            self.begin_free_transform_mode(None, mode)
        };
        if let Err(e) = result {
            self.message = Some(e);
        }
    }

    /// Sets the four corners (canvas pixels: top-left, top-right, bottom-right, bottom-left)
    /// in Distort or Perspective mode. A quadrilateral that is not convex is refused.
    pub fn set_free_corners(&mut self, c: [Pt; 4]) -> Result<(), String> {
        let Some(fx) = self.free_xf.as_mut() else {
            return Err("Free Transform is not active".into());
        };
        if !fx.mode.is_quad() {
            return Err("Corners need Distort or Perspective mode".into());
        }
        if !xfbox::convex(c) {
            return Err("The four corners must make a convex shape".into());
        }
        fx.corners = c;
        self.show_free_transform();
        Ok(())
    }

    /// Chooses a warp preset (and its numbers) in Warp mode; the grid is made from it again.
    pub fn set_free_warp(&mut self, spec: WarpSpec) -> Result<(), String> {
        let Some(fx) = self.free_xf.as_mut() else {
            return Err("Free Transform is not active".into());
        };
        if fx.mode != XfMode::Warp {
            return Err("Warp presets need Warp mode".into());
        }
        let spec = spec.cleaned();
        fx.warp = spec;
        if spec.preset != WarpPreset::Custom {
            fx.mesh = Some(
                fx.preset_mesh(spec)
                    .ok_or("The frame is not a usable four-sided shape")?,
            );
        }
        self.show_free_transform();
        Ok(())
    }

    /// Sets the whole grid in Warp mode (canvas pixels, row-major); the preset becomes Custom.
    pub fn set_free_mesh(&mut self, mesh: XfMesh) -> Result<(), String> {
        let Some(fx) = self.free_xf.as_mut() else {
            return Err("Free Transform is not active".into());
        };
        if fx.mode != XfMode::Warp {
            return Err("A grid needs Warp mode".into());
        }
        if !(nvp_core::MIN_MESH..=nvp_core::MAX_MESH).contains(&mesh.cols)
            || !(nvp_core::MIN_MESH..=nvp_core::MAX_MESH).contains(&mesh.rows)
            || mesh.points.len() != (mesh.cols * mesh.rows) as usize
            || mesh
                .points
                .iter()
                .any(|p| !p.0.is_finite() || !p.1.is_finite())
        {
            return Err(format!(
                "A grid has {0}..={1} columns and rows and one point per crossing",
                nvp_core::MIN_MESH,
                nvp_core::MAX_MESH
            ));
        }
        fx.warp.preset = WarpPreset::Custom;
        fx.mesh_size = (mesh.cols, mesh.rows);
        fx.mesh = Some(mesh);
        self.show_free_transform();
        Ok(())
    }

    /// A custom grid with another number of points, put on the present surface.
    pub fn resize_free_mesh(&mut self, cols: u32, rows: u32) {
        let Some(fx) = self.free_xf.as_mut() else {
            return;
        };
        let Some(m) = fx.mesh.as_ref() else {
            return;
        };
        let tmp = Warp {
            src: [0, 0, 1, 1],
            kind: WarpKind::Mesh {
                cols: m.cols,
                rows: m.rows,
                points: m.as_arrays(),
            },
        }
        .resized_mesh(cols, rows);
        if let WarpKind::Mesh { cols, rows, points } = tmp.kind {
            fx.mesh_size = (cols, rows);
            fx.warp.preset = WarpPreset::Custom;
            fx.mesh = Some(XfMesh {
                cols,
                rows,
                points: points.into_iter().map(|p| (p[0], p[1])).collect(),
            });
        }
        self.show_free_transform();
    }

    /// Shows the non-affine change on the layers (warps set, shapes drawn again). Called by
    /// `show_free_transform` when the mode is not Free.
    pub(crate) fn show_deform(&mut self) {
        let Some(fx) = self.free_xf.as_ref() else {
            return;
        };
        let Some(map) = fx.canvas_map() else {
            return;
        };
        let refit = fx.drag.is_none();
        let quad = fx.mode.is_quad();
        let mesh = fx.mesh.as_ref().map(|m| (m.cols, m.rows));
        let (cw, ch) = self.doc.canvas_size();
        let mut shown = Vec::new();
        for d in &fx.deform {
            match d {
                Deform::Pixels {
                    id, src, to_canvas, ..
                } => {
                    if let Some(w) = pixel_warp(*src, *to_canvas, quad, mesh, &map) {
                        shown.push(Shown::Warp(*id, w));
                    }
                }
                Deform::Shape {
                    id,
                    data,
                    base_t,
                    to_canvas,
                    vector0,
                    ..
                } => {
                    let Some(bent) = shape_bent(data, *to_canvas, &map, refit) else {
                        continue;
                    };
                    let m = crate::vectorui::CLIP_MARGIN;
                    let clip = to_canvas
                        .integer_translation()
                        .map(|(dx, dy)| (-m - dx, -m - dy, cw as i32 + m - dx, ch as i32 + m - dy));
                    if let Ok((nd, img)) = Self::render_shape(&bent, clip) {
                        let own = Transform::translate(
                            (nd.origin.0 - data.origin.0) as f32,
                            (nd.origin.1 - data.origin.1) as f32,
                        )
                        .then(*base_t);
                        shown.push(Shown::Shape {
                            id: *id,
                            data: nd,
                            img,
                            own,
                            is_shape: vector0.is_some(),
                        });
                    }
                }
            }
        }
        let dragging = fx.drag.is_some();
        nvp_raster::set_warp_preview(dragging);
        for s in shown {
            match s {
                Shown::Warp(id, w) => {
                    let _ = self.doc.set_warp(id, Some(w));
                }
                Shown::Shape {
                    id,
                    data,
                    img,
                    own,
                    is_shape,
                } => {
                    let _ = self.doc.replace_pixels(id, img);
                    if is_shape {
                        let _ = self.doc.replace_vector(id, Some(data));
                    }
                    if let Some(l) = self.doc.layer_mut(id) {
                        l.transform = own;
                    }
                }
            }
        }
    }

    /// Puts every deformed layer back as it was (warps, pixels, shapes, transforms).
    pub(crate) fn restore_deform(&mut self) {
        let Some(fx) = self.free_xf.as_ref() else {
            return;
        };
        let undo: Vec<Undo> = fx
            .deform
            .iter()
            .map(|d| match d {
                Deform::Pixels { id, warp0, .. } => (*id, warp0.clone(), None),
                Deform::Shape {
                    id,
                    pixels,
                    vector0,
                    own0,
                    ..
                } => (*id, None, Some((pixels.clone(), vector0.clone(), *own0))),
            })
            .collect();
        restore_list(self, undo);
    }

    /// The commands that make a non-affine session's change for good (one batch), from the
    /// deforms of `fx` (the layers must already be back as they were).
    pub(crate) fn deform_commands(
        &mut self,
        fx: &FreeXf,
    ) -> Result<Vec<Box<dyn nvp_core::Command>>, String> {
        let map = fx
            .canvas_map()
            .ok_or("The frame has collapsed to nothing")?;
        nvp_raster::set_warp_preview(false);
        let quad = fx.mode.is_quad();
        let mesh = fx.mesh.as_ref().map(|m| (m.cols, m.rows));
        let (cw, ch) = self.doc.canvas_size();
        let mut commands: Vec<Box<dyn nvp_core::Command>> = Vec::new();
        let mut converted = false;
        for d in &fx.deform {
            match d {
                Deform::Pixels {
                    id,
                    src,
                    to_canvas,
                    warp0,
                } => {
                    let w = pixel_warp(*src, *to_canvas, quad, mesh, &map)
                        .filter(|w| w.is_valid())
                        .ok_or("The warp is not usable (the corners must make a convex shape)")?;
                    if warp0.as_ref() != Some(&w) && !(warp0.is_none() && w.is_identity()) {
                        commands.push(Box::new(SetWarp::new(*id, Some(w))));
                    }
                }
                Deform::Shape {
                    id,
                    data,
                    base_t,
                    to_canvas,
                    text,
                    ..
                } => {
                    let bent = shape_bent(data, *to_canvas, &map, true)
                        .ok_or("A shape has collapsed to nothing")?;
                    let m = crate::vectorui::CLIP_MARGIN;
                    let clip = to_canvas
                        .integer_translation()
                        .map(|(dx, dy)| (-m - dx, -m - dy, cw as i32 + m - dx, ch as i32 + m - dy));
                    let (nd, img) = Self::render_shape(&bent, clip)
                        .map_err(|e| format!("Cannot draw the distorted shape: {e}"))?;
                    let own = Transform::translate(
                        (nd.origin.0 - data.origin.0) as f32,
                        (nd.origin.1 - data.origin.1) as f32,
                    )
                    .then(*base_t);
                    if let Some((td, timg, tt)) = text {
                        commands.push(Box::new(nvp_core::TextToShape::new(
                            *id,
                            td.clone(),
                            timg.clone(),
                            *tt,
                        )));
                        converted = true;
                    }
                    let label = match fx.mode {
                        XfMode::Warp => "Warp shape",
                        XfMode::Perspective => "Perspective shape",
                        _ => "Distort shape",
                    };
                    commands.push(Box::new(nvp_core::SetVector::edit(
                        *id, label, nd, img, own,
                    )));
                }
            }
        }
        if converted {
            self.message = Some(
                "The text was converted to a shape so it could be distorted (one undo step)".into(),
            );
        }
        Ok(commands)
    }

    /// The selection outline bent by the session (one undo step).
    pub(crate) fn deform_selection(
        &mut self,
        fx: &FreeXf,
        orig: &nvp_core::TiledMask,
    ) -> Result<(), String> {
        let r = fx.rect;
        let src = [
            r.x0.floor() as i32,
            r.y0.floor() as i32,
            (r.x1.ceil() - r.x0.floor()) as i32,
            (r.y1.ceil() - r.y0.floor()) as i32,
        ];
        let map = fx
            .canvas_map()
            .ok_or("The frame has collapsed to nothing")?;
        let warp = pixel_warp(
            src,
            Transform::IDENTITY,
            fx.mode.is_quad(),
            fx.mesh.as_ref().map(|m| (m.cols, m.rows)),
            &map,
        )
        .filter(|w| w.is_valid())
        .ok_or("The warp is not usable (the corners must make a convex shape)")?;
        nvp_raster::set_warp_preview(false);
        let bent =
            nvp_raster::warp_mask(orig, &warp).ok_or("The selection is too large to warp")?;
        if bent.is_empty() {
            return Err("That would leave nothing selected".into());
        }
        self.exec(nvp_core::SetSelection::new("Warp selection", Some(bent)));
        Ok(())
    }
}

/// The deforms of a session and, for a single warped layer, the warp it edits.
pub(crate) type Prepared = (Vec<Deform>, Option<(LayerId, Warp)>);

type Undo = (
    LayerId,
    Option<Warp>,
    Option<(TiledImage, Option<VectorData>, Transform)>,
);

fn restore_list(ui: &mut Ui, undo: Vec<Undo>) {
    nvp_raster::set_warp_preview(false);
    for (id, warp0, shape) in undo {
        match shape {
            None => {
                if ui.doc.warp(id) != warp0.as_ref() {
                    let _ = ui.doc.set_warp(id, warp0);
                }
            }
            Some((pixels, vector0, own)) => {
                let _ = ui.doc.replace_pixels(id, pixels);
                if let Some(v) = vector0 {
                    let _ = ui.doc.replace_vector(id, Some(v));
                }
                if let Some(l) = ui.doc.layer_mut(id) {
                    l.transform = own;
                }
            }
        }
    }
}
