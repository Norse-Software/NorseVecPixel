//! The Perspective and Mesh Warp tools: drag the corners (or the points of a grid) of the
//! selected pixel layer. The warp is stored on the layer and the pixels stay as they were, so
//! it can be changed again until it is applied (see `nvp_core::warp`).

use crate::theme::FieldExt as _;
use egui::{Color32, Pos2, Response, Stroke};
#[cfg(test)]
use nvp_core::LayerKind;
use nvp_core::warp::mesh_eval;
use nvp_core::{BakeWarp, LayerId, MAX_MESH, MIN_MESH, SetWarp, Warp, WarpKind};

use crate::app::Ui;
use crate::canvas::Xf;
use crate::freexf::{XfMode, XfTarget};
use crate::persona::Tool;
use crate::theme::Named;

/// A control point being dragged: the warp as it was when the drag began.
#[derive(Clone, Debug)]
pub struct WarpDrag {
    layer: LayerId,
    handle: usize,
    before: Warp,
}

fn is_mesh(w: &Warp) -> bool {
    matches!(w.kind, WarpKind::Mesh { .. })
}

impl Ui {
    /// The selected layer if a warp can work on it; says why not otherwise.
    #[cfg(test)]
    pub(crate) fn warp_layer(&mut self, quiet: bool) -> Option<LayerId> {
        let id = self.selected?;
        let layer = self.doc.layer(id)?;
        let reason = if !matches!(layer.kind, LayerKind::Pixel | LayerKind::Embedded) {
            Some("Select a pixel layer or a smart object to warp")
        } else if layer.locked {
            Some("The layer is locked")
        } else {
            None
        };
        if let Some(r) = reason {
            if !quiet {
                self.message = Some(r.into());
            }
            return None;
        }
        Some(id)
    }

    /// Starts a warp over the visible part of the layer.
    pub(crate) fn start_warp(&mut self, id: LayerId, mesh: bool) {
        // Text, shapes and the like become pixels first; a smart object keeps its contents.
        if self.doc.smart(id).is_none() {
            self.ensure_not_text(id);
        }
        // A smart object is warped through its picture, at the resolution it was embedded at.
        let Some(img) = self.doc.picture(id) else {
            return;
        };
        let Some((x0, y0, x1, y1)) = img.content_bounds() else {
            self.message = Some("The layer is empty, there is nothing to warp".into());
            return;
        };
        let src = [x0 as i32, y0 as i32, (x1 - x0) as i32, (y1 - y0) as i32];
        let warp = if mesh {
            Warp::mesh(src, self.mesh_size.0, self.mesh_size.1)
        } else {
            Warp::perspective(src)
        };
        self.exec(SetWarp::new(id, Some(warp)));
    }

    /// Makes the warp of a layer permanent (undoable).
    pub fn apply_warp(&mut self, id: LayerId) -> bool {
        let Some(warp) = self.doc.warp(id).cloned() else {
            return false;
        };
        nvp_raster::set_warp_preview(false);
        let Some(img) = self.doc.pixels(id) else {
            self.message = Some(
                "A smart object keeps its warp as a setting: use Layer > Smart Object > \
                 Rasterise to make it pixels first"
                    .into(),
            );
            return false;
        };
        // An enabled mask bends with the picture and is folded into the baked pixels.
        let mask = self
            .doc
            .mask(id)
            .filter(|_| self.doc.layer(id).is_some_and(|l| l.mask_enabled));
        let Some(shown) = nvp_raster::render_warp_masked(img, &warp, mask) else {
            self.message = Some("The warp is too large to apply".into());
            return false;
        };
        let mut bake = BakeWarp::new(id, shown.image, shown.offset);
        if mask.is_some() {
            bake = bake.with_mask_folded();
        }
        self.exec(bake);
        true
    }

    /// Takes the warp off the layer (undoable).
    pub fn reset_warp(&mut self, id: LayerId) {
        if self.doc.warp(id).is_some() {
            self.exec(SetWarp::new(id, None));
        }
    }

    /// Changes the number of points of the mesh of the selected layer.
    fn resize_mesh(&mut self, id: LayerId, cols: u32, rows: u32) {
        if let Some(w) = self.doc.warp(id)
            && is_mesh(w)
        {
            let new = w.resized_mesh(cols, rows);
            self.exec(SetWarp::new(id, Some(new)));
        }
    }

    /// Ends a drag in progress as one undo step.
    pub fn finish_warp_drag(&mut self) {
        let Some(drag) = self.warp_drag.take() else {
            return;
        };
        nvp_raster::set_warp_preview(false);
        let after = self.doc.warp(drag.layer).cloned();
        if let Some(after) = after
            && after != drag.before
        {
            // Put the old state back and run the change as a command, so undo works.
            let _ = self.doc.set_warp(drag.layer, Some(drag.before));
            self.exec(SetWarp::new(drag.layer, Some(after)));
        }
    }
}

/// Mouse handling of both tools: a press starts Free Transform on the selected layers in
/// Perspective mode (Perspective tool) or Warp mode with a custom grid (Mesh Warp tool); the
/// session then takes the pointer (`freexf::input`). A layer that already has a warp of the
/// same kind is edited.
pub fn input(response: &Response, ui: &egui::Ui, app: &mut Ui, _xf: Xf) {
    if app.free_xf.is_some() || app.warp_drag.is_some() {
        return;
    }
    if !(response.hovered() && ui.input(|i| i.pointer.primary_pressed())) {
        return;
    }
    let mode = if app.tool == Tool::MeshWarp {
        XfMode::Warp
    } else {
        XfMode::Perspective
    };
    let ids = app.movable_selection();
    if ids.is_empty() {
        app.message = Some("Select a layer to warp".into());
        return;
    }
    if let Err(e) = app.begin_free_transform_mode(Some(XfTarget::Layers(ids)), mode) {
        app.message = Some(e);
    }
}

/// Draws the outline and the control points of the selected layer's warp (while no Free
/// Transform runs; the session draws its own frame).
pub fn draw(painter: &egui::Painter, app: &Ui, xf: Xf) {
    if app.free_xf.is_some() {
        return;
    }
    let Some(id) = app.selected else { return };
    let Some(w) = app.doc.warp(id) else { return };
    let mesh = app.tool == Tool::MeshWarp;
    if is_mesh(w) != mesh {
        return;
    }
    let eff = app.doc.effective_transform(id);
    let to_screen = |p: [f32; 2]| xf.to_screen_pos(eff.apply((p[0], p[1])));
    let line = |pts: Vec<Pos2>| {
        painter.add(egui::Shape::line(
            pts.clone(),
            Stroke::new(3.0, Color32::from_black_alpha(160)),
        ));
        painter.add(egui::Shape::line(pts, Stroke::new(1.2, Color32::WHITE)));
    };
    match &w.kind {
        // Puppet meshes are drawn by the Pin tool.
        WarpKind::Triangles { .. } => {}
        WarpKind::Perspective { corners } => {
            let mut pts: Vec<Pos2> = corners.iter().map(|c| to_screen(*c)).collect();
            pts.push(pts[0]);
            line(pts);
        }
        WarpKind::Mesh { cols, rows, points } => {
            const STEPS: u32 = 10;
            for j in 0..*rows {
                let pts = (0..=(cols - 1) * STEPS)
                    .map(|k| {
                        to_screen(mesh_eval(
                            points,
                            *cols,
                            *rows,
                            k as f32 / STEPS as f32,
                            j as f32,
                        ))
                    })
                    .collect();
                line(pts);
            }
            for i in 0..*cols {
                let pts = (0..=(rows - 1) * STEPS)
                    .map(|k| {
                        to_screen(mesh_eval(
                            points,
                            *cols,
                            *rows,
                            i as f32,
                            k as f32 / STEPS as f32,
                        ))
                    })
                    .collect();
                line(pts);
            }
        }
    }
    let grabbed = app.warp_drag.as_ref().map(|d| d.handle);
    for (i, h) in w.handles().iter().enumerate() {
        let c = to_screen(*h);
        let fill = if grabbed == Some(i) {
            crate::theme::selection()
        } else {
            Color32::WHITE
        };
        painter.circle(c, 5.0, fill, Stroke::new(1.5, Color32::BLACK));
    }
}

/// The options bar of both tools (while no Free Transform runs).
pub fn options(ui: &mut egui::Ui, app: &mut Ui) {
    let mesh = app.tool == Tool::MeshWarp;
    let stored = app
        .selected
        .and_then(|id| app.doc.warp(id).cloned().map(|w| (id, w)));
    let Some((id, w)) = stored else {
        if mesh {
            let (mut c, mut r) = app.mesh_size;
            ui.label("Columns");
            ui.add_field(egui::DragValue::new(&mut c).range(MIN_MESH..=MAX_MESH))
                .named("Columns");
            ui.label("Rows");
            ui.add_field(egui::DragValue::new(&mut r).range(MIN_MESH..=MAX_MESH))
                .named("Rows");
            app.mesh_size = (c, r);
        }
        crate::menus::tool_hint(
            ui,
            if mesh {
                "Click the canvas to put a grid over the selected layers (or pick a warp preset), \
             drag its points, Enter commits"
            } else {
                "Click the canvas, then drag the corners: the other corner of that side follows \
             (Ctrl: one corner), Enter commits"
            },
        );
        return;
    };
    if is_mesh(&w) != mesh {
        crate::menus::tool_hint(ui, "The layer has another kind of warp");
        if ui.button("Reset").clicked() {
            app.reset_warp(id);
        }
        return;
    }
    if let WarpKind::Mesh { cols, rows, .. } = w.kind {
        let (mut c, mut r) = (cols, rows);
        ui.label("Columns");
        ui.add_field(egui::DragValue::new(&mut c).range(MIN_MESH..=MAX_MESH))
            .named("Columns");
        ui.label("Rows");
        ui.add_field(egui::DragValue::new(&mut r).range(MIN_MESH..=MAX_MESH))
            .named("Rows");
        if (c, r) != (cols, rows) {
            app.mesh_size = (c, r);
            app.resize_mesh(id, c, r);
        }
    }
    if ui.button("Apply").clicked() {
        app.apply_warp(id);
    }
    if ui.button("Reset").clicked() {
        app.reset_warp(id);
    }
    crate::menus::tool_hint(
        ui,
        "Click the canvas to edit the points · Apply makes it permanent · Reset removes it",
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_warp_is_started_applied_reset_and_undone() {
        let mut app = Ui::demo();
        let id = app.doc.roots()[0];
        let layer = app.doc.layer(id).unwrap().kind;
        assert_eq!(layer, LayerKind::Pixel);
        app.selected = Some(id);
        app.tool = Tool::MeshWarp;
        app.start_warp(id, true);
        assert!(app.doc.warp(id).is_some_and(is_mesh));
        let mut w = app.doc.warp(id).cloned().unwrap();
        w.set_handle(5, [200.0, 200.0]);
        app.exec(SetWarp::new(id, Some(w)));
        assert!(app.apply_warp(id));
        assert!(app.doc.warp(id).is_none());
        app.undo();
        assert!(app.doc.warp(id).is_some());
        app.reset_warp(id);
        assert!(app.doc.warp(id).is_none());
        app.undo();
        assert!(app.doc.warp(id).is_some());
    }

    #[test]
    fn warping_refuses_empty_layers_but_not_masked_ones() {
        let mut app = Ui::demo();
        let id = app.doc.roots()[0];
        app.selected = Some(id);
        let empty = app.doc.add_layer(None, "empty", LayerKind::Pixel).unwrap();
        app.selected = Some(empty);
        app.start_warp(empty, false);
        assert!(app.doc.warp(empty).is_none());
        assert!(app.message.is_some());
        let masked = app.doc.roots()[0];
        app.doc
            .set_mask(masked, Some(nvp_core::LayerMask::reveal_all(10, 10)))
            .unwrap();
        app.selected = Some(masked);
        assert!(
            app.warp_layer(true).is_some(),
            "a mask bends with the layer now"
        );
    }
}
