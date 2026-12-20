//! More selection tools: refine edge, border, colour range, select by tone,
//! selection from a layer / its mask / a shape, a vector shape from the selection, and quick
//! mask mode. The logic is in plain `Ui` methods (the window, the menu and the agent commands
//! all call them); the pixel work is in `nvp_raster::selecttools`.

use egui::{Color32, TextureOptions};
use nvp_core::{
    FillRule, LayerId, LayerMask, MaskRecorder, Node, Paint, SelectOp, SetSelection, SubPath,
    TiledMask, Transform, VectorData,
};
use nvp_raster::{
    Brush, HueBand, RangeTarget, RefineParams, StrokePath, Tone, alpha_mask, border, colour_range,
    refine_selection, simplify_loop, trace_outline,
};
use nvp_vector as sv;

use crate::app::Ui;
use crate::canvas::Xf;
use crate::theme::Named;

/// Longest side of the quick mask overlay picture; bigger canvases are shown reduced.
const OVERLAY_SIDE: u32 = 4096;

/// The overlay is cut into textures of this many pixels per side, so only the parts a brush
/// stroke touched are made again and no texture is larger than any graphics card allows.
const OVERLAY_TILE: u32 = 1024;

// ------------------------------------------------------------------------- Ui methods

impl Ui {
    fn need_selection(&mut self) -> Result<TiledMask, String> {
        self.end_quick_mask();
        self.doc
            .selection()
            .cloned()
            .ok_or_else(|| "There is no selection to change".to_string())
    }

    /// Smooths, feathers, steepens and shifts the edge of the selection (one undo step).
    pub fn refine_edge(&mut self, p: &RefineParams) -> Result<(), String> {
        let mask = self.need_selection()?;
        if p.is_identity() {
            return Err("Every refine setting is zero: nothing to do".into());
        }
        let out = refine_selection(&mask, p);
        let result = (!out.is_empty()).then_some(out);
        self.exec(SetSelection::new("Refine edge", result));
        Ok(())
    }

    /// Replaces the selection by a ring of `width` pixels along its edge.
    pub fn border_selection(&mut self, width: u32) -> Result<(), String> {
        let mask = self.need_selection()?;
        let ring = border(&mask, width);
        if ring.is_empty() {
            return Err("The border would be empty".into());
        }
        self.exec(SetSelection::new("Border selection", Some(ring)));
        Ok(())
    }

    /// The canvas as linear premultiplied pixels: the whole picture, or one layer alone.
    pub fn picture_pixels(&self, layer: Option<LayerId>) -> Vec<[f32; 4]> {
        match layer {
            Some(id) => nvp_raster::composite_layers(&self.doc, &[id]),
            None => nvp_raster::composite_document(&self.doc),
        }
    }

    /// The colour (sRGB bytes) of the picture or a layer at a canvas pixel.
    pub fn colour_at(&self, x: u32, y: u32, layer: Option<LayerId>) -> Option<[u8; 3]> {
        let (w, h) = self.doc.canvas_size();
        if x >= w || y >= h {
            return None;
        }
        let px = self.picture_pixels(layer);
        let p = *px.get((y * w + x) as usize)?;
        if p[3] <= 0.0 {
            return None;
        }
        let c = |v: f32| (nvp_color::linear_to_srgb(v / p[3]) * 255.0).round() as u8;
        Some([c(p[0]), c(p[1]), c(p[2])])
    }

    /// Selects by colour range or tone over the picture (`layer` None) or one layer.
    pub fn select_range(
        &mut self,
        target: RangeTarget,
        fuzziness: u32,
        layer: Option<LayerId>,
        op: SelectOp,
    ) -> Result<(), String> {
        let (w, h) = self.doc.canvas_size();
        let px = self.picture_pixels(layer);
        let mask = colour_range(&px, w, h, target, fuzziness);
        if mask.is_empty() {
            return Err("Nothing in the picture matches".into());
        }
        let label = if matches!(target, RangeTarget::Tone(_)) {
            "Select by tone"
        } else {
            "Colour range"
        };
        self.commit_selection(mask, op, label);
        Ok(())
    }

    /// The opacity of a layer as it looks on the page becomes the selection.
    pub fn selection_from_layer(&mut self, id: LayerId, op: SelectOp) -> Result<(), String> {
        if self.doc.layer(id).is_none() {
            return Err("That layer is gone".into());
        }
        let (w, h) = self.doc.canvas_size();
        let px = self.picture_pixels(Some(id));
        let mask = alpha_mask(&px, w, h);
        if mask.is_empty() {
            return Err("The layer has no visible pixels".into());
        }
        self.commit_selection(mask, op, "Selection from layer");
        Ok(())
    }

    /// A layer mask (white = selected) becomes the selection.
    pub fn selection_from_layer_mask(&mut self, id: LayerId, op: SelectOp) -> Result<(), String> {
        let (w, h) = self.doc.canvas_size();
        let Some(lm) = self.doc.mask(id) else {
            return Err("That layer has no mask".into());
        };
        let eff = self.doc.effective_transform(id);
        // The mask lives on the layer's own grid; a moved layer would need resampling.
        if !eff.is_identity() {
            return Err("The layer is moved or scaled: apply its transform first".into());
        }
        let mask = nvp_raster::mask_from_fn(w, h, |i| lm.value((i as u32) % w, (i as u32) / w));
        if mask.is_empty() {
            return Err("The mask hides everything".into());
        }
        self.commit_selection(mask, op, "Selection from layer mask");
        Ok(())
    }

    /// The filled area of a shape layer (its outline, whatever its fill and stroke look like).
    pub fn shape_mask(&self, id: LayerId) -> Result<TiledMask, String> {
        let data = self
            .doc
            .vector(id)
            .ok_or_else(|| "That layer is not a shape".to_string())?;
        let (w, h) = self.doc.canvas_size();
        // Shape space -> canvas: the picture starts at the shape's origin, the layer
        // transform places the picture.
        let to_canvas = Transform::translate(-(data.origin.0 as f32), -(data.origin.1 as f32))
            .then(self.doc.effective_transform(id));
        let mut d = data.transformed(to_canvas);
        d.fill = Some(Paint::Solid([255, 255, 255, 255]));
        d.stroke = None;
        d.origin = (0, 0);
        for p in &mut d.paths {
            p.closed = true;
        }
        let r = sv::render(&d, Some((0, 0, w as i32, h as i32))).map_err(|e| e.to_string())?;
        let mut mask = TiledMask::new(w, h);
        for y in 0..r.height {
            for x in 0..r.width {
                let a = r.rgba[((y * r.width + x) * 4 + 3) as usize];
                let (cx, cy) = (r.origin.0 + x as i32, r.origin.1 + y as i32);
                if a > 0 && cx >= 0 && cy >= 0 && (cx as u32) < w && (cy as u32) < h {
                    mask.set(cx as u32, cy as u32, a);
                }
            }
        }
        Ok(mask)
    }

    pub fn selection_from_shape(&mut self, id: LayerId, op: SelectOp) -> Result<(), String> {
        let mask = self.shape_mask(id)?;
        if mask.is_empty() {
            return Err("The shape covers no pixel of the canvas".into());
        }
        self.commit_selection(mask, op, "Selection from shape");
        Ok(())
    }

    /// The outline of the selection as shape data (even-odd, the default look). `smooth` fits
    /// curves through the traced line; otherwise the shape is a polygon. `tolerance` is the
    /// largest distance, in pixels, the shape may stray from the selection's edge.
    pub fn shape_data_from_selection(
        &mut self,
        smooth: bool,
        tolerance: f32,
    ) -> Result<VectorData, String> {
        let mask = self.need_selection()?;
        let loops = trace_outline(&mask, 128);
        if loops.is_empty() {
            return Err("The selection has no edge to trace".into());
        }
        let mut tol = tolerance.clamp(0.1, 50.0);
        for _ in 0..7 {
            let paths: Vec<SubPath> = loops
                .iter()
                .filter_map(|l| loop_to_path(l, tol, smooth))
                .collect();
            let nodes: usize = paths.iter().map(|p| p.nodes.len()).sum();
            if !paths.is_empty() && paths.len() <= 1000 && nodes <= 15_000 {
                let mut data = self.vector_style.shape(paths);
                data.fill_rule = FillRule::EvenOdd;
                if data.fill.is_none() {
                    data.fill = Some(Paint::Solid([0x3A, 0x86, 0xFF, 255]));
                }
                return Ok(data);
            }
            tol *= 2.0;
        }
        Err("The selection is too intricate to become one shape".into())
    }

    pub fn shape_from_selection(&mut self, smooth: bool, tolerance: f32) -> Result<(), String> {
        let data = self.shape_data_from_selection(smooth, tolerance)?;
        self.add_shape_data("Shape from selection", data);
        Ok(())
    }

    // ----------------------------------------------------------------------- quick mask

    pub fn in_quick_mask(&self) -> bool {
        self.quick_mask.is_some()
    }

    /// Starts quick mask mode: the selection becomes a red overlay painted with the Brush
    /// (adds) and the Eraser (removes).
    pub fn begin_quick_mask(&mut self) -> Result<(), String> {
        if !self.has_document {
            return Err("Open or create a document first".into());
        }
        if self.quick_mask.is_some() {
            return Ok(());
        }
        let (w, h) = self.doc.canvas_size();
        let mask = match self.doc.selection() {
            Some(sel) => LayerMask::from_selection(sel),
            None => LayerMask::hide_all(w, h),
        };
        self.quick_mask = Some(QuickMask {
            mask,
            stroke: None,
            done: Vec::new(),
            undone: Vec::new(),
            overlay: Overlay::default(),
        });
        if matches!(
            self.tool,
            crate::persona::Tool::Move | crate::persona::Tool::Hand
        ) {
            self.tool = crate::persona::Tool::Brush;
        }
        Ok(())
    }

    /// Ends quick mask mode: what was painted becomes the selection (one undo step).
    pub fn end_quick_mask(&mut self) {
        self.quick_mask_stroke_end();
        let Some(q) = self.quick_mask.take() else {
            return;
        };
        let (w, h) = self.doc.canvas_size();
        if q.done.is_empty() || q.mask.width() != w || q.mask.height() != h {
            return;
        }
        let mut sel = TiledMask::new(w, h);
        // The quick mask starts from "nothing selected", so its tiles are the selection.
        for (key, data) in q.mask.tiles() {
            sel.set_tile_data(key, Some(data.to_vec().into_boxed_slice()));
        }
        let result = (!sel.is_empty()).then_some(sel);
        self.exec(SetSelection::new("Quick mask", result));
    }

    pub fn toggle_quick_mask(&mut self) {
        if self.quick_mask.is_some() {
            self.end_quick_mask();
        } else if let Err(e) = self.begin_quick_mask() {
            self.message = Some(e);
        }
    }

    /// The symmetry copies (canvas maps) a quick mask stroke of the current tool gets.
    pub fn quick_mask_symmetry(&self) -> Vec<Transform> {
        let s = self.symmetry_now();
        if crate::symmetryui::applies_to(self.tool) && s.active() {
            s.copies()
        } else {
            Vec::new()
        }
    }

    /// Starts a quick mask stroke drawn on screen: `scale` is screen points per canvas pixel
    /// (closed loops are judged in screen points) and `copies` the symmetry copies. A stroke
    /// that starts with a dab directly (agents) gets scale 1 and no copies.
    pub fn quick_mask_begin_stroke(&mut self, scale: f32, copies: Vec<Transform>) {
        // No stabiliser and no mixer: the overlay is redrawn around each pointer position, and
        // a lagging brush would paint outside it.
        let style = nvp_raster::BrushStyle {
            stabiliser: nvp_raster::Stabiliser::default(),
            mixer: None,
            ..self.brush_style.clone()
        };
        let Some(q) = self.quick_mask.as_mut() else {
            return;
        };
        if q.stroke.is_none() {
            q.stroke = Some(QuickStroke::new(style, scale, copies));
        }
    }

    /// Whether a quick mask stroke is being painted (the button is still down).
    pub fn quick_mask_stroking(&self) -> bool {
        self.quick_mask.as_ref().is_some_and(|q| q.stroke.is_some())
    }

    /// Paints one dab of the quick mask: `value` 255 selects, 0 deselects.
    pub fn quick_mask_dab(&mut self, brush: &Brush, value: u8, x: f32, y: f32) {
        if !self.quick_mask_stroking() {
            self.quick_mask_begin_stroke(1.0, Vec::new());
        }
        let scatter = self.brush_style.scatter;
        let Some(q) = self.quick_mask.as_mut() else {
            return;
        };
        let Some(s) = q.stroke.as_mut() else {
            return;
        };
        if s.trail.is_empty() {
            s.value = value;
            s.opacity = brush.opacity;
        }
        s.radius = s.radius.max(brush.radius);
        crate::quickloop::push_point(&mut s.trail, (x, y), s.scale);
        s.path
            .add_mask_point(&mut q.mask, &mut s.rec, brush, None, value, x, y);
        // The part of the picture that has to be drawn again (scatter can throw a dab far),
        // at the dab and at each of its symmetry copies.
        let reach = brush.radius * (1.0 + 4.0 * scatter) + 3.0;
        for (cx, cy) in std::iter::once((x, y)).chain(s.copies.iter().map(|m| m.apply((x, y)))) {
            q.overlay
                .mark([cx - reach, cy - reach, cx + reach, cy + reach]);
        }
    }

    /// The pointer went up: the stroke ends (a closed loop also fills what it encloses when
    /// that is switched on) and becomes one step of quick mask mode's own undo list.
    pub fn quick_mask_stroke_end(&mut self) {
        let fill_loops = self.quick_loop_fill;
        let Some(q) = self.quick_mask.as_mut() else {
            return;
        };
        let Some(mut s) = q.stroke.take() else {
            return;
        };
        let mut filled = false;
        if fill_loops && crate::quickloop::judge(&s.trail, s.scale, s.radius).closes {
            for poly in crate::quickloop::with_copies(&s.trail, &s.copies) {
                if let Some(r) = crate::quickloop::fill_polygon(
                    &mut q.mask,
                    &mut s.rec,
                    &poly,
                    s.value,
                    s.opacity,
                ) {
                    q.overlay.mark(r);
                    filled = true;
                }
            }
        }
        if let Some(step) = s.rec.finish(&q.mask) {
            q.done.push(step);
            q.undone.clear();
        }
        if filled {
            self.message = Some(if s.value == 0 {
                "Closed loop: its inside was cleared too (Undo takes the stroke back)".into()
            } else {
                "Closed loop: its inside was filled too (Undo takes the stroke back)".into()
            });
        }
    }

    /// Undo in quick mask mode: the last stroke, with what its loop filled. With no stroke
    /// left the mode ends, recording nothing. Returns true when quick mask mode took the Undo.
    pub(crate) fn undo_in_quick_mask(&mut self) -> bool {
        let Some(q) = self.quick_mask.as_mut() else {
            return false;
        };
        if q.stroke.is_some() {
            return true;
        }
        match q.done.pop() {
            Some(step) => {
                step.revert_on(&mut q.mask);
                if let Some(b) = step.bounds() {
                    q.overlay
                        .mark([b.0 as f32, b.1 as f32, b.2 as f32, b.3 as f32]);
                }
                q.undone.push(step);
            }
            None => {
                self.quick_mask = None;
                self.message = Some("Quick mask mode ended: nothing was painted".into());
            }
        }
        true
    }

    /// Redo in quick mask mode: a stroke taken back by Undo. Returns true when quick mask
    /// mode took the Redo (its strokes are newer than anything the history could redo).
    pub(crate) fn redo_in_quick_mask(&mut self) -> bool {
        let Some(q) = self.quick_mask.as_mut() else {
            return false;
        };
        if q.stroke.is_some() {
            return true;
        }
        match q.undone.pop() {
            Some(step) => {
                step.replay_on(&mut q.mask);
                if let Some(b) = step.bounds() {
                    q.overlay
                        .mark([b.0 as f32, b.1 as f32, b.2 as f32, b.3 as f32]);
                }
                q.done.push(step);
                true
            }
            None => !q.done.is_empty(),
        }
    }

    /// The quick mask's value at a canvas pixel (None outside quick mask mode).
    pub fn quick_mask_value(&self, x: u32, y: u32) -> Option<u8> {
        self.quick_mask.as_ref().map(|q| q.mask.value(x, y))
    }
}

/// The state of quick mask mode.
pub struct QuickMask {
    mask: LayerMask,
    /// The stroke being painted.
    stroke: Option<QuickStroke>,
    /// The strokes of this mode, oldest first: Undo takes them back one by one, and the whole
    /// mode is one step of the document's history when it ends.
    done: Vec<nvp_core::MaskStroke>,
    undone: Vec<nvp_core::MaskStroke>,
    overlay: Overlay,
}

/// One quick mask stroke while the button is down.
struct QuickStroke {
    path: StrokePath,
    /// The tiles before the stroke (and its loop fill), for the mode's own undo list.
    rec: MaskRecorder,
    /// The pointer positions (canvas pixels), for the closed-loop test.
    trail: Vec<(f32, f32)>,
    /// Screen points per canvas pixel when the stroke started.
    scale: f32,
    /// The largest brush radius of the stroke (canvas pixels).
    radius: f32,
    /// What the stroke paints towards (255 selects, 0 deselects) and how strongly.
    value: u8,
    opacity: f32,
    /// Symmetry copies (canvas maps) of every dab and of the loop fill.
    copies: Vec<Transform>,
}

impl QuickStroke {
    fn new(style: nvp_raster::BrushStyle, scale: f32, copies: Vec<Transform>) -> Self {
        let mut path = StrokePath::with_style(style);
        path.set_copies(copies.clone());
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        Self {
            path,
            rec: MaskRecorder::new(LayerId(0)),
            trail: Vec::new(),
            scale,
            radius: 0.0,
            value: 255,
            opacity: 1.0,
            copies,
        }
    }
}

/// The quick mask part of the Brush and Eraser options bar (shown only in quick mask mode,
/// right after the brush, followed by a separator).
pub fn quick_mask_options(ui: &mut egui::Ui, app: &mut Ui) {
    if app.quick_mask.is_none() {
        return;
    }
    ui.checkbox(&mut app.quick_loop_fill, "Fill closed loops")
        .on_hover_text(
            "A stroke that ends back where it started also fills its inside (the Eraser \
             clears it). A ring at the start shows where to end; one Undo takes the stroke \
             and the fill back.",
        );
    ui.separator();
}

/// The loop a quick mask stroke would close, drawn while it is painted: a ring at its start
/// shows where to end, and once ending there would fill it, the outline and the closing
/// line are shown. Nothing is drawn while loop filling is off.
fn draw_quick_loop(painter: &egui::Painter, app: &Ui, xf: Xf) {
    if !app.quick_loop_fill {
        return;
    }
    let Some(s) = app.quick_mask.as_ref().and_then(|q| q.stroke.as_ref()) else {
        return;
    };
    let Some(&start) = s.trail.first() else {
        return;
    };
    let j = crate::quickloop::judge(&s.trail, s.scale, s.radius);
    if j.length < crate::quickloop::MIN_LENGTH / 2.0 {
        return;
    }
    let colour = if s.value == 0 {
        Color32::from_rgb(120, 200, 255)
    } else {
        Color32::from_rgb(255, 90, 90)
    };
    let centre = xf.to_screen(start.0, start.1);
    let ring = (j.gap_canvas * xf.zoom).max(4.0);
    let dark = egui::Stroke::new(3.0, Color32::from_black_alpha(160));
    painter.circle_stroke(centre, ring, dark);
    if !j.closes {
        painter.circle_stroke(centre, ring, egui::Stroke::new(1.5, colour));
        return;
    }
    painter.circle(
        centre,
        ring,
        colour.gamma_multiply(0.35),
        egui::Stroke::new(1.5, colour),
    );
    for poly in crate::quickloop::with_copies(&s.trail, &s.copies) {
        let mut pts: Vec<egui::Pos2> = poly.iter().map(|p| xf.to_screen(p.0, p.1)).collect();
        if let Some(&first) = pts.first() {
            pts.push(first);
        }
        painter.add(egui::Shape::line(pts.clone(), dark));
        painter.add(egui::Shape::dashed_line(
            &pts,
            egui::Stroke::new(1.5, colour),
            6.0,
            4.0,
        ));
    }
}

struct OverlayTile {
    /// Position in the reduced overlay, in pixels.
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    tex: Option<egui::TextureHandle>,
}

/// A coloured picture laid over the canvas, kept as a grid of textures of the (reduced)
/// overlay. Only the pieces a change touched are made again.
#[derive(Default)]
pub struct Overlay {
    tiles: Vec<OverlayTile>,
    /// (reduction, caller's key) the textures were made for.
    built_for: Option<(u32, u64)>,
    /// Canvas rectangle changed since the textures were made.
    dirty: Option<[f32; 4]>,
}

impl Overlay {
    /// Notes that the canvas rectangle `r` (x0, y0, x1, y1) changed.
    pub fn mark(&mut self, r: [f32; 4]) {
        self.dirty = Some(match self.dirty {
            Some(d) => [
                d[0].min(r[0]),
                d[1].min(r[1]),
                d[2].max(r[2]),
                d[3].max(r[3]),
            ],
            None => r,
        });
    }

    /// Forgets everything: the next `show` makes all pieces.
    pub fn clear(&mut self) {
        self.tiles.clear();
        self.built_for = None;
    }

    /// Draws the overlay of a canvas of `size`. `key` says what the picture is made from; when
    /// it changes everything is made again. `make(rect, k)` gives the piece `rect` = (x, y,
    /// width, height) of the overlay reduced `k` times.
    pub fn show(
        &mut self,
        painter: &egui::Painter,
        xf: Xf,
        size: (u32, u32),
        key: u64,
        make: &dyn Fn((u32, u32, u32, u32), u32) -> egui::ColorImage,
    ) {
        let (cw, ch) = size;
        let k = cw.max(ch).div_ceil(OVERLAY_SIDE).max(1);
        let (tw, th) = (cw.div_ceil(k), ch.div_ceil(k));
        if self.built_for != Some((k, key)) {
            self.tiles.clear();
            for ty in (0..th).step_by(OVERLAY_TILE as usize) {
                for tx in (0..tw).step_by(OVERLAY_TILE as usize) {
                    self.tiles.push(OverlayTile {
                        x: tx,
                        y: ty,
                        w: OVERLAY_TILE.min(tw - tx),
                        h: OVERLAY_TILE.min(th - ty),
                        tex: None,
                    });
                }
            }
            self.built_for = Some((k, key));
            self.dirty = Some([-1e9, -1e9, 1e9, 1e9]);
        }
        let dirty = self.dirty.take();
        let opts = if k == 1 {
            TextureOptions::NEAREST
        } else {
            TextureOptions::LINEAR
        };
        for t in &mut self.tiles {
            let touched = dirty.is_some_and(|d| {
                d[2] >= (t.x * k) as f32
                    && d[0] <= ((t.x + t.w) * k) as f32
                    && d[3] >= (t.y * k) as f32
                    && d[1] <= ((t.y + t.h) * k) as f32
            });
            if t.tex.is_some() && !touched {
                continue;
            }
            let img = make((t.x, t.y, t.w, t.h), k);
            match &mut t.tex {
                Some(h) => h.set(img, opts),
                None => t.tex = Some(painter.ctx().load_texture("overlay", img, opts)),
            }
        }
        for t in &self.tiles {
            let Some(tex) = &t.tex else { continue };
            let mut mesh = egui::Mesh::with_texture(tex.id());
            // The canvas rectangle the texture covers; the last row and column end at the edge
            // of the canvas, so only part of their texture is shown.
            let (x0, y0) = ((t.x * k) as f32, (t.y * k) as f32);
            let (full_x, full_y) = (((t.x + t.w) * k) as f32, ((t.y + t.h) * k) as f32);
            let (x1, y1) = (full_x.min(cw as f32), full_y.min(ch as f32));
            let (fx, fy) = ((x1 - x0) / (full_x - x0), (y1 - y0) / (full_y - y0));
            let corners = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)];
            let uvs = [(0.0, 0.0), (fx, 0.0), (fx, fy), (0.0, fy)];
            for (c, uv) in corners.iter().zip(uvs) {
                mesh.vertices.push(egui::epaint::Vertex {
                    pos: xf.to_screen(c.0, c.1),
                    uv: egui::pos2(uv.0, uv.1),
                    color: Color32::WHITE,
                });
            }
            mesh.indices.extend([0, 1, 2, 0, 2, 3]);
            painter.add(egui::Shape::mesh(mesh));
        }
    }
}

fn loop_to_path(points: &[(f32, f32)], tol: f32, smooth: bool) -> Option<SubPath> {
    let simple = simplify_loop(points, tol);
    if simple.len() < 3 {
        return None;
    }
    if !smooth {
        return Some(SubPath {
            nodes: simple.iter().map(|p| Node::corner(p.0, p.1)).collect(),
            closed: true,
        });
    }
    let mut ring = simple.clone();
    ring.push(simple[0]);
    let mut nodes = sv::fit_curve(&ring, tol.max(0.5));
    // The last node repeats the first: fold its incoming handle into the first node.
    if nodes.len() >= 2 {
        let last = nodes.pop()?;
        if let Some(first) = nodes.first_mut() {
            first.h_in = last.h_in;
        }
    }
    (nodes.len() >= 2).then_some(SubPath {
        nodes,
        closed: true,
    })
}

// ------------------------------------------------------------------------- the canvas

/// One piece of a coloured overlay: `rect` is (x, y, width, height) in the overlay reduced `k`
/// times, `value(x, y)` the 0..=255 strength at a canvas pixel, `colour` the colour and
/// `max_alpha` the opacity at full strength.
fn overlay_piece(
    size: (u32, u32),
    value: &dyn Fn(u32, u32) -> u8,
    rect: (u32, u32, u32, u32),
    k: u32,
    colour: [u8; 3],
    max_alpha: u8,
) -> egui::ColorImage {
    let (rx, ry, rw, rh) = rect;
    let (cw, ch) = size;
    let mut px = Vec::with_capacity((rw * rh) as usize);
    for y in 0..rh {
        for x in 0..rw {
            let v = value(
                ((rx + x) * k).min(cw.saturating_sub(1)),
                ((ry + y) * k).min(ch.saturating_sub(1)),
            );
            px.push(Color32::from_rgba_unmultiplied(
                colour[0],
                colour[1],
                colour[2],
                (u16::from(v) * u16::from(max_alpha) / 255) as u8,
            ));
        }
    }
    egui::ColorImage {
        size: [rw as usize, rh as usize],
        source_size: egui::vec2(rw as f32, rh as f32),
        pixels: px,
    }
}

/// One piece of the red quick mask overlay. `protect` paints the areas that are NOT selected.
fn overlay_image(
    mask: &LayerMask,
    rect: (u32, u32, u32, u32),
    k: u32,
    protect: bool,
) -> egui::ColorImage {
    let value = |x: u32, y: u32| {
        let v = mask.value(x, y);
        if protect { 255 - v } else { v }
    };
    overlay_piece(
        (mask.width(), mask.height()),
        &value,
        rect,
        k,
        [255, 0, 0],
        140,
    )
}

/// The overlay of the channel the Channels panel shows (a spot channel in its own ink colour
/// and solidity, others in red).
pub fn draw_channel_overlay(painter: &egui::Painter, app: &mut Ui, xf: Xf) {
    let Some(id) = app.channels_ui.shown else {
        return;
    };
    let Some(c) = app.doc.channels().iter().find(|c| c.id == id).cloned() else {
        app.channels_ui.shown = None;
        return;
    };
    let size = app.doc.canvas_size();
    let (colour, alpha) = match c.spot {
        Some(s) => (
            s.color,
            (140 * u16::from(s.solidity.min(100)) / 100).max(10) as u8,
        ),
        None => ([255, 0, 0], 140),
    };
    // The picture changes when another channel, another mask object or another colour is used.
    let key = (std::sync::Arc::as_ptr(&c.mask) as usize as u64)
        ^ (u64::from(id) << 48)
        ^ (u64::from(colour[0]) << 32 | u64::from(colour[1]) << 24 | u64::from(colour[2]) << 16)
        ^ u64::from(alpha);
    let mask = c.mask.clone();
    let value = move |x: u32, y: u32| mask.get(x, y);
    app.channels_ui
        .overlay
        .show(painter, xf, size, key, &|rect, k| {
            overlay_piece(size, &value, rect, k, colour, alpha)
        });
}

/// The red overlay of quick mask mode and a hint line.
pub fn draw_quick_mask(painter: &egui::Painter, app: &mut Ui, xf: Xf) {
    let (cw, ch) = app.doc.canvas_size();
    let protect = app.quick_protect;
    let Some(q) = app.quick_mask.as_mut() else {
        return;
    };
    if q.mask.width() != cw || q.mask.height() != ch {
        app.quick_mask = None;
        return;
    }
    let mask = &q.mask;
    q.overlay
        .show(painter, xf, (cw, ch), u64::from(protect), &|rect, k| {
            overlay_image(mask, rect, k, protect)
        });
    draw_quick_loop(painter, app, xf);
    let r = painter.clip_rect();
    painter.text(
        r.left_top() + egui::vec2(10.0, 8.0),
        egui::Align2::LEFT_TOP,
        if protect {
            "QUICK MASK (red = protected): Brush adds to the selection, Eraser removes (Q to leave)"
        } else {
            "QUICK MASK (red = selected): Brush adds to the selection, Eraser removes (Q to leave)"
        },
        egui::FontId::proportional(12.0),
        Color32::from_rgb(255, 120, 120),
    );
}

// ------------------------------------------------------------------------- the window

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Mode {
    #[default]
    Refine,
    Border,
    ColourRange,
    Tone,
}

impl Mode {
    const ALL: [Mode; 4] = [Mode::Refine, Mode::Border, Mode::ColourRange, Mode::Tone];

    fn label(self) -> &'static str {
        match self {
            Mode::Refine => "Refine edge",
            Mode::Border => "Border",
            Mode::ColourRange => "Colour range",
            Mode::Tone => "Tone",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Pick {
    Sample,
    Hue(HueBand),
}

pub struct State {
    pub open: bool,
    pub mode: Mode,
    refine: RefineParams,
    border_width: u32,
    pick: Pick,
    sample: [u8; 3],
    tone: Tone,
    fuzziness: u32,
    layer_only: bool,
    op: SelectOp,
}

impl Default for State {
    fn default() -> Self {
        Self {
            open: false,
            mode: Mode::Refine,
            refine: RefineParams {
                smooth: 2,
                feather: 0,
                contrast: 0.0,
                shift: 0,
            },
            border_width: 10,
            pick: Pick::Sample,
            sample: [255, 0, 0],
            tone: Tone::Shadows,
            fuzziness: 40,
            layer_only: false,
            op: SelectOp::Replace,
        }
    }
}

impl State {
    pub fn open_as(&mut self, mode: Mode) {
        self.open = true;
        self.mode = mode;
    }
}

fn op_label(op: SelectOp) -> &'static str {
    match op {
        SelectOp::Replace => "Replace",
        SelectOp::Add => "Add",
        SelectOp::Subtract => "Subtract",
        SelectOp::Intersect => "Intersect",
    }
}

pub fn window(ctx: &egui::Context, app: &mut Ui) {
    if !app.select_ui.open {
        return;
    }
    let mut st = std::mem::take(&mut app.select_ui);
    let mut open = true;
    let mut apply = false;
    crate::dialogshell::floating(ctx, "Selection Tools", "Selection Tools")
        .default_width(340.0)
        .show(ctx, |ui| {
            if crate::dialogshell::title_row(ui, "Selection Tools", None, true) {
                open = false;
            }
            ui.horizontal(|ui| {
                for m in Mode::ALL {
                    ui.selectable_value(&mut st.mode, m, m.label());
                }
            });
            ui.separator();
            match st.mode {
                Mode::Refine => {
                    let r = &mut st.refine;
                    ui.add(crate::slider::Slider::new(&mut r.smooth, 0..=40).text("Smooth"))
                        .named("Smooth");
                    ui.add(crate::slider::Slider::new(&mut r.feather, 0..=100).text("Feather"))
                        .named("Feather");
                    ui.add(crate::slider::Slider::new(&mut r.contrast, 0.0..=1.0).text("Contrast"))
                        .named("Contrast");
                    ui.add(crate::slider::Slider::new(&mut r.shift, -50..=50).text("Shift edge"))
                        .named("Shift edge");
                    ui.weak("Order: smooth, feather, contrast, shift.");
                }
                Mode::Border => {
                    ui.add(crate::slider::Slider::new(&mut st.border_width, 1..=100).text("Width"))
                        .named("Border width");
                }
                Mode::ColourRange => {
                    ui.horizontal(|ui| {
                        ui.label("Select");
                        egui::ComboBox::from_id_salt("range_pick")
                            .selected_text(match st.pick {
                                Pick::Sample => "Sampled colour".to_string(),
                                Pick::Hue(h) => h.label().to_string(),
                            })
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut st.pick, Pick::Sample, "Sampled colour");
                                for h in HueBand::ALL {
                                    ui.selectable_value(&mut st.pick, Pick::Hue(h), h.label());
                                }
                            })
                            .named("Colour range target");
                    });
                    if st.pick == Pick::Sample {
                        ui.horizontal(|ui| {
                            crate::colorui::colour_popup_rgb(ui, "Sampled colour", &mut st.sample);
                            if ui.button("Use paint colour").clicked() {
                                st.sample = app.brush.color;
                            }
                        });
                    }
                    ui.add(
                        crate::slider::Slider::new(&mut st.fuzziness, 0..=200).text("Fuzziness"),
                    )
                    .named("Fuzziness");
                    ui.checkbox(&mut st.layer_only, "Selected layer only")
                        .named("Selected layer only");
                }
                Mode::Tone => {
                    ui.horizontal(|ui| {
                        for t in Tone::ALL {
                            ui.selectable_value(&mut st.tone, t, t.label());
                        }
                    });
                    ui.add(
                        crate::slider::Slider::new(&mut st.fuzziness, 0..=200).text("Fuzziness"),
                    )
                    .named("Tone fuzziness");
                    ui.checkbox(&mut st.layer_only, "Selected layer only")
                        .named("Tone selected layer only");
                }
            }
            if matches!(st.mode, Mode::ColourRange | Mode::Tone) {
                ui.horizontal(|ui| {
                    ui.label("Combine");
                    egui::ComboBox::from_id_salt("range_op")
                        .selected_text(op_label(st.op))
                        .show_ui(ui, |ui| {
                            for o in [
                                SelectOp::Replace,
                                SelectOp::Add,
                                SelectOp::Subtract,
                                SelectOp::Intersect,
                            ] {
                                ui.selectable_value(&mut st.op, o, op_label(o));
                            }
                        })
                        .named("Combine with the selection");
                });
            }
            crate::dialogshell::footer(
                ui,
                |_| {},
                |ui| {
                    apply = ui
                        .add(crate::dialogshell::primary_button("Apply"))
                        .clicked()
                },
            );
        });
    if apply {
        let layer = if st.layer_only { app.selected } else { None };
        let result = match st.mode {
            Mode::Refine => app.refine_edge(&st.refine),
            Mode::Border => app.border_selection(st.border_width),
            Mode::ColourRange => {
                let target = match st.pick {
                    Pick::Sample => RangeTarget::Sampled(st.sample),
                    Pick::Hue(h) => RangeTarget::Hue(h),
                };
                app.select_range(target, st.fuzziness, layer, st.op)
            }
            Mode::Tone => app.select_range(RangeTarget::Tone(st.tone), st.fuzziness, layer, st.op),
        };
        if let Err(e) = result {
            app.message = Some(e);
        }
    }
    st.open = open;
    app.select_ui = st;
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

    #[test]
    fn refine_border_and_undo() {
        let mut ui = ui_with_square();
        ui.refine_edge(&RefineParams {
            shift: 5,
            ..Default::default()
        })
        .unwrap();
        assert_eq!(
            ui.doc.selection().unwrap().bounds(),
            Some((35, 35, 105, 105))
        );
        ui.history.undo(&mut ui.doc).unwrap();
        assert_eq!(
            ui.doc.selection().unwrap().bounds(),
            Some((40, 40, 100, 100))
        );
        assert!(ui.refine_edge(&RefineParams::default()).is_err());
        ui.border_selection(6).unwrap();
        let s = ui.doc.selection().unwrap();
        assert_eq!(s.get(70, 70), 0, "the middle is no longer selected");
        assert_eq!(s.get(40, 70), 255);
        ui.deselect();
        assert!(
            ui.refine_edge(&RefineParams {
                shift: 1,
                ..Default::default()
            })
            .is_err()
        );
        assert!(ui.border_selection(3).is_err());
    }

    #[test]
    fn quick_mask_paints_and_becomes_the_selection_in_one_step() {
        let mut ui = ui_with_square();
        let steps = ui.history.len();
        ui.begin_quick_mask().unwrap();
        assert!(ui.in_quick_mask());
        assert_eq!(ui.quick_mask_value(60, 60), Some(255));
        assert_eq!(ui.quick_mask_value(200, 200), Some(0));
        let brush = Brush {
            radius: 10.0,
            hardness: 1.0,
            ..Brush::default()
        };
        for x in (200..=240).step_by(4) {
            ui.quick_mask_dab(&brush, 255, x as f32, 200.0);
        }
        ui.quick_mask_stroke_end();
        // Erase a bit of the square.
        ui.quick_mask_dab(&brush, 0, 70.0, 70.0);
        ui.quick_mask_stroke_end();
        // Nothing has changed in the real selection yet.
        assert_eq!(ui.doc.selection().unwrap().get(220, 200), 0);
        ui.end_quick_mask();
        assert!(!ui.in_quick_mask());
        let s = ui.doc.selection().unwrap();
        assert_eq!(s.get(220, 200), 255);
        assert_eq!(s.get(70, 70), 0, "erased");
        assert_eq!(s.get(45, 45), 255, "the rest of the square stays");
        assert_eq!(
            ui.history.len(),
            steps + 1,
            "one undo step for the whole mode"
        );
        ui.history.undo(&mut ui.doc).unwrap();
        assert_eq!(ui.doc.selection().unwrap().get(220, 200), 0);
        assert_eq!(ui.doc.selection().unwrap().get(70, 70), 255);
    }

    #[test]
    fn undo_and_selection_commands_end_quick_mask_with_one_clean_step() {
        let brush = Brush {
            radius: 8.0,
            hardness: 1.0,
            ..Brush::default()
        };
        // Undo takes back the strokes of the mode one by one; with none left it ends the
        // mode, recording nothing and leaving the selection as it was.
        let mut ui = ui_with_square();
        ui.begin_quick_mask().unwrap();
        ui.quick_mask_dab(&brush, 255, 200.0, 200.0);
        ui.quick_mask_stroke_end();
        ui.quick_mask_dab(&brush, 255, 300.0, 300.0);
        ui.quick_mask_stroke_end();
        let steps = ui.history.len();
        ui.undo();
        assert!(ui.in_quick_mask());
        assert_eq!(
            ui.quick_mask_value(300, 300),
            Some(0),
            "second stroke undone"
        );
        assert_eq!(ui.quick_mask_value(200, 200), Some(255));
        ui.redo();
        assert_eq!(ui.quick_mask_value(300, 300), Some(255), "and redone");
        ui.undo();
        ui.undo();
        assert_eq!(ui.quick_mask_value(200, 200), Some(0));
        ui.undo();
        assert!(!ui.in_quick_mask());
        assert_eq!(ui.history.len(), steps, "nothing recorded, nothing undone");
        assert_eq!(ui.doc.selection().unwrap().get(60, 60), 255);
        // A stroke still being painted waits: Undo does nothing until it is let go.
        ui.begin_quick_mask().unwrap();
        ui.quick_mask_dab(&brush, 255, 200.0, 200.0);
        ui.undo();
        assert!(ui.in_quick_mask());
        assert_eq!(ui.quick_mask_value(200, 200), Some(255));
        // Leaving the mode makes one step; Undo then takes that back.
        ui.end_quick_mask();
        assert_eq!(ui.history.len(), steps + 1);
        assert_eq!(ui.doc.selection().unwrap().get(200, 200), 255);
        ui.undo();
        assert_eq!(ui.doc.selection().unwrap().get(200, 200), 0);
        ui.redo();
        assert_eq!(ui.doc.selection().unwrap().get(200, 200), 255);
        // Selection commands finish the mode first, then do their own step.
        for run in [
            (|u: &mut Ui| u.select_all()) as fn(&mut Ui),
            |u| u.deselect(),
            |u| u.invert_selection(),
            |u| {
                let _ = u.border_selection(3);
            },
        ] {
            let mut ui = ui_with_square();
            ui.begin_quick_mask().unwrap();
            ui.quick_mask_dab(&brush, 255, 200.0, 200.0);
            ui.quick_mask_stroke_end();
            let steps = ui.history.len();
            run(&mut ui);
            assert!(!ui.in_quick_mask());
            assert_eq!(
                ui.history.len(),
                steps + 2,
                "the mask step and the command's"
            );
        }
    }

    /// A quick mask stroke round a circle of `r` canvas pixels, `turn` of the way round.
    fn loop_stroke(ui: &mut Ui, brush: &Brush, value: u8, c: (f32, f32), r: f32, turn: f32) {
        for i in 0..=64 {
            let a = turn * std::f32::consts::TAU * i as f32 / 64.0;
            ui.quick_mask_dab(brush, value, c.0 + r * a.cos(), c.1 + r * a.sin());
        }
        ui.quick_mask_stroke_end();
    }

    #[test]
    fn a_closed_quick_mask_loop_fills_its_inside_in_the_same_step() {
        let brush = Brush {
            radius: 6.0,
            hardness: 1.0,
            ..Brush::default()
        };
        let mut ui = Ui::demo();
        ui.doc.set_selection(None);
        ui.begin_quick_mask().unwrap();
        assert!(ui.quick_loop_fill, "on by default");
        loop_stroke(&mut ui, &brush, 255, (600.0, 600.0), 150.0, 1.0);
        assert_eq!(
            ui.quick_mask_value(600, 600),
            Some(255),
            "the inside is filled"
        );
        assert_eq!(
            ui.quick_mask_value(750, 600),
            Some(255),
            "the stroke itself"
        );
        assert_eq!(ui.quick_mask_value(800, 600), Some(0), "outside stays");
        assert!(ui.message.as_deref().unwrap_or("").contains("Closed loop"));
        // One Undo takes back the stroke and its fill together.
        ui.undo();
        assert_eq!(ui.quick_mask_value(600, 600), Some(0));
        assert_eq!(ui.quick_mask_value(750, 600), Some(0));
        ui.redo();
        assert_eq!(ui.quick_mask_value(600, 600), Some(255));
        // An Eraser loop inside it clears its own inside.
        loop_stroke(&mut ui, &brush, 0, (600.0, 600.0), 80.0, 1.0);
        assert_eq!(ui.quick_mask_value(600, 600), Some(0));
        assert_eq!(
            ui.quick_mask_value(700, 600),
            Some(255),
            "outside the eraser loop"
        );
        // Half a circle, a dab and a short line do not fill.
        loop_stroke(&mut ui, &brush, 255, (1500.0, 600.0), 150.0, 0.5);
        assert_eq!(ui.quick_mask_value(1500, 600), Some(0));
        loop_stroke(&mut ui, &brush, 255, (1500.0, 1500.0), 8.0, 1.0);
        assert_eq!(
            ui.quick_mask_value(1508, 1500),
            Some(255),
            "the line itself"
        );
        assert_eq!(
            ui.quick_mask_value(1500, 1500),
            Some(0),
            "a tiny loop stays open"
        );
        // Switched off, a closed loop only paints where the brush went.
        ui.quick_loop_fill = false;
        loop_stroke(&mut ui, &brush, 255, (600.0, 1500.0), 150.0, 1.0);
        assert_eq!(ui.quick_mask_value(600, 1500), Some(0));
        assert_eq!(ui.quick_mask_value(750, 1500), Some(255));
        // The whole mode is still one step of the history.
        let steps = ui.history.len();
        ui.end_quick_mask();
        assert_eq!(ui.history.len(), steps + 1);
        let s = ui.doc.selection().unwrap();
        assert_eq!(s.get(700, 600), 255, "filled by the loop");
        assert_eq!(s.get(600, 600), 0, "cleared by the eraser loop");
    }

    #[test]
    fn the_loop_is_judged_at_the_zoom_it_was_drawn_and_follows_symmetry() {
        let brush = Brush {
            radius: 3.0,
            hardness: 1.0,
            ..Brush::default()
        };
        let mut ui = Ui::demo();
        ui.doc.set_selection(None);
        ui.begin_quick_mask().unwrap();
        // A circle of radius 20 canvas pixels: too small at 100 %, a real loop at 400 %.
        ui.quick_mask_begin_stroke(1.0, Vec::new());
        loop_stroke(&mut ui, &brush, 255, (300.0, 300.0), 20.0, 1.0);
        assert_eq!(ui.quick_mask_value(300, 300), Some(0));
        ui.quick_mask_begin_stroke(4.0, Vec::new());
        loop_stroke(&mut ui, &brush, 255, (500.0, 300.0), 20.0, 1.0);
        assert_eq!(ui.quick_mask_value(500, 300), Some(255));
        // With a mirror across x = 1240 the copy of the loop is filled too.
        let (w, _) = ui.doc.canvas_size();
        let cx = w as f32 / 2.0;
        let mirror = Transform::scale_about(-1.0, 1.0, (cx, 0.0));
        ui.quick_mask_begin_stroke(1.0, vec![mirror]);
        loop_stroke(&mut ui, &brush, 255, (400.0, 1200.0), 150.0, 1.0);
        assert_eq!(ui.quick_mask_value(400, 1200), Some(255));
        let mx = (2.0 * cx - 400.0) as u32;
        assert_eq!(ui.quick_mask_value(mx, 1200), Some(255), "mirrored inside");
        assert_eq!(
            ui.quick_mask_value(mx + 150, 1200),
            Some(255),
            "mirrored stroke"
        );
        ui.undo();
        assert_eq!(
            ui.quick_mask_value(mx, 1200),
            Some(0),
            "one undo for all copies"
        );
        ui.end_quick_mask();
    }

    #[test]
    fn the_overlay_can_show_protected_areas_instead_of_selected_ones() {
        let (w, h) = (40, 40);
        let mut sel = TiledMask::new(w, h);
        sel.combine(&TiledMask::rect(w, h, 0, 0, 20, 40), SelectOp::Replace);
        let mask = LayerMask::from_selection(&sel);
        let plain = overlay_image(&mask, (0, 0, w, h), 1, false);
        let inverse = overlay_image(&mask, (0, 0, w, h), 1, true);
        assert!(plain.pixels[5].a() > 100, "selected side is red");
        assert_eq!(plain.pixels[30].a(), 0);
        assert_eq!(inverse.pixels[5].a(), 0, "protected shows the other side");
        assert!(inverse.pixels[30].a() > 100);
        // A reduced overlay samples every k-th pixel; a tile can sit anywhere in it.
        let part = overlay_image(&mask, (10, 0, 10, 10), 2, false);
        assert_eq!(part.size, [10, 10]);
        assert_eq!(
            part.pixels[0].a(),
            0,
            "canvas x = 20 is outside the selection"
        );
    }

    /// Runs `draw` for two frames of a small egui context, with a painter over the screen.
    fn paint(ui: &mut Ui, draw: impl Fn(&egui::Painter, &mut Ui, Xf)) {
        let ctx = egui::Context::default();
        let (cw, ch) = ui.doc.canvas_size();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            ..Default::default()
        };
        for _ in 0..2 {
            let mut out = ctx.run_ui(raw.clone(), |eui| {
                let xf = Xf {
                    center: egui::pos2(400.0, 300.0),
                    zoom: 1.0,
                    rotation: 0.0,
                    doc_size: (cw as f32, ch as f32),
                };
                let painter = eui.painter().clone();
                draw(&painter, ui, xf);
            });
            out.textures_delta.clear();
        }
    }

    #[test]
    fn channels_and_quick_mask_overlays_are_drawn_in_pieces() {
        let mut ui = ui_with_square();
        let (w, h) = ui.doc.canvas_size();
        // A channel shown as a film; a spot channel keeps its ink colour.
        ui.selection_to_channel("S");
        ui.add_spot_channel("Gold", [212, 175, 55], 50);
        let ids: Vec<u32> = ui.doc.channels().iter().map(|c| c.id).collect();
        for id in ids {
            ui.show_channel(Some(id));
            paint(&mut ui, draw_channel_overlay);
            assert_eq!(ui.channels_ui.shown, Some(id));
        }
        // A channel that is deleted stops being shown.
        ui.channels_ui.shown = Some(9999);
        paint(&mut ui, draw_channel_overlay);
        assert_eq!(ui.channels_ui.shown, None);
        // Quick mask on a canvas wider than one overlay piece, both ways of showing it.
        assert!(w > 0 && h > 0);
        ui.begin_quick_mask().unwrap();
        for protect in [false, true] {
            ui.quick_protect = protect;
            paint(&mut ui, draw_quick_mask);
        }
        ui.end_quick_mask();
    }

    #[test]
    fn quick_mask_from_nothing_and_unpainted_leaves_the_selection() {
        let mut ui = Ui::demo();
        ui.begin_quick_mask().unwrap();
        assert_eq!(ui.quick_mask_value(10, 10), Some(0));
        let steps = ui.history.len();
        ui.end_quick_mask();
        assert_eq!(ui.history.len(), steps, "nothing painted, nothing recorded");
        // Toggling.
        ui.toggle_quick_mask();
        assert!(ui.in_quick_mask());
        ui.toggle_quick_mask();
        assert!(!ui.in_quick_mask());
    }

    #[test]
    fn the_selection_becomes_a_shape_and_the_shape_a_selection() {
        let mut ui = ui_with_square();
        let before = ui.doc.walk().len();
        ui.shape_from_selection(false, 0.75).unwrap();
        assert_eq!(ui.doc.walk().len(), before + 1);
        let id = ui.selected.unwrap();
        let data = ui.doc.vector(id).unwrap();
        assert_eq!(data.fill_rule, FillRule::EvenOdd);
        assert_eq!(data.paths.len(), 1);
        assert_eq!(data.paths[0].nodes.len(), 4, "a square has four corners");
        // And back: selecting the shape gives about the same area.
        ui.deselect();
        ui.selection_from_shape(id, SelectOp::Replace).unwrap();
        let s = ui.doc.selection().unwrap();
        let b = s.bounds().unwrap();
        assert!(
            (b.0 as i32 - 40).abs() <= 1 && (b.2 as i32 - 100).abs() <= 1,
            "{b:?}"
        );
        assert_eq!(s.get(70, 70), 255);
        assert_eq!(s.get(20, 20), 0);
        // Curves for a round selection.
        let (w, h) = ui.doc.canvas_size();
        ui.exec(SetSelection::new(
            "round",
            Some(TiledMask::ellipse(w, h, 50.0, 50.0, 150.0, 130.0)),
        ));
        ui.shape_from_selection(true, 1.0).unwrap();
        let round = ui.doc.vector(ui.selected.unwrap()).unwrap();
        assert!(round.paths[0].nodes.len() < 30, "curves need few nodes");
        assert!(round.paths[0].nodes.iter().any(|n| n.h_out.is_some()));
        let m = ui.shape_mask(ui.selected.unwrap()).unwrap();
        assert_eq!(m.get(100, 90), 255);
        assert_eq!(m.get(52, 52), 0);
        // Not a shape layer.
        let bg = ui.doc.walk()[0];
        assert!(ui.shape_mask(bg).is_err());
    }

    #[test]
    fn selection_from_a_layer_and_its_mask() {
        let mut ui = Ui::demo();
        let any = ui
            .doc
            .walk()
            .into_iter()
            .find(|&id| {
                ui.doc
                    .layer(id)
                    .is_some_and(|l| l.kind == nvp_core::LayerKind::Pixel)
            })
            .unwrap();
        ui.selection_from_layer(any, SelectOp::Replace).unwrap();
        assert!(ui.doc.selection().is_some());
        assert!(
            ui.selection_from_layer_mask(any, SelectOp::Replace)
                .is_err()
                || ui.doc.mask(any).is_some()
        );
    }

    #[test]
    fn colour_range_over_the_demo_picture() {
        let mut ui = Ui::demo();
        // Whatever the demo shows, white-ish and dark areas are found by tone, and a colour
        // that is not there is refused.
        let any_tone = Tone::ALL.iter().any(|&t| {
            ui.select_range(RangeTarget::Tone(t), 100, None, SelectOp::Replace)
                .is_ok()
        });
        assert!(any_tone);
        assert!(
            ui.select_range(
                RangeTarget::Sampled([1, 254, 3]),
                0,
                None,
                SelectOp::Replace
            )
            .is_err()
        );
    }
}
