//! Picture frames in the program: the Picture Frame tool (drag out a frame, resize it with its
//! handles, drag inside it to move the picture), the options bar (fitting, zoom, shape, choose a
//! picture), and filling a frame with a picture. Every change is drawn again from the frame
//! record and the full picture, so nothing is ever lost by resizing or zooming.

use crate::theme::FieldExt as _;
use std::sync::Arc;

use egui::Color32;
use nvp_core::{
    AddImageFrame, FrameShape, ImageFrameData, LayerId, PictureFit, Rect, SetImageFrame,
    TiledImage, Transform,
};

use crate::app::{FileAction, Ui};
use crate::canvas::Xf;
use crate::theme::Named;

/// What the frame was like before a drag or a slider move began, so the whole change can be one
/// undo step.
pub struct ImageEdit {
    layer: LayerId,
    data: ImageFrameData,
    pixels: TiledImage,
    transform: Transform,
}

/// A drag with the Picture Frame tool.
pub enum ImageDrag {
    /// Resizing from handle `0..8` (clockwise from the top left).
    Handle {
        index: usize,
        /// Canvas -> the frame layer's own pixels, as the frame was when the drag began.
        inv: Transform,
        before: ImageFrameData,
        transform: Transform,
    },
    /// Moving the picture inside the frame.
    Pan {
        start: (f32, f32),
        inv: Transform,
        before: ImageFrameData,
    },
}

/// The eight handles of a `w` x `h` frame, in the frame layer's own pixels.
fn handles(w: f32, h: f32) -> [(f32, f32); 8] {
    let (mx, my) = (w / 2.0, h / 2.0);
    [
        (0.0, 0.0),
        (mx, 0.0),
        (w, 0.0),
        (w, my),
        (w, h),
        (mx, h),
        (0.0, h),
        (0.0, my),
    ]
}

impl Ui {
    /// The picture frame that is selected, if one is.
    pub fn selected_image_frame(&self) -> Option<LayerId> {
        self.selected
            .filter(|&id| self.doc.imageframe(id).is_some())
    }

    /// The topmost picture frame at canvas point `p`.
    fn image_frame_at(&self, p: (f32, f32)) -> Option<LayerId> {
        self.doc.walk().into_iter().rev().find(|&id| {
            let (Some(f), Some(l)) = (self.doc.imageframe(id), self.doc.layer(id)) else {
                return false;
            };
            l.visible && {
                let b = Rect {
                    x0: 0.0,
                    y0: 0.0,
                    x1: f.width,
                    y1: f.height,
                }
                .transformed_bounds(self.doc.effective_transform(id));
                p.0 >= b.x0 && p.0 <= b.x1 && p.1 >= b.y0 && p.1 <= b.y1
            }
        })
    }

    /// Makes an empty picture frame with its corner at `corner`, `size` big, and selects it.
    pub fn add_image_frame(&mut self, corner: (f32, f32), size: (f32, f32)) {
        let parent = self
            .selected
            .and_then(|id| self.doc.layer(id))
            .filter(|l| l.kind.is_container())
            .map(|l| l.id);
        let data = ImageFrameData::empty(size.0, size.1);
        let pixels = nvp_raster::render_image_frame(&data);
        let before = self.doc.walk();
        self.exec(AddImageFrame::new(
            "Picture frame",
            parent,
            data,
            pixels,
            Transform::translate(corner.0.round(), corner.1.round()),
        ));
        if let Some(new) = self.doc.walk().into_iter().find(|i| !before.contains(i)) {
            self.selected = Some(new);
        }
    }

    /// Starts a change of a picture frame that happens over many steps (a drag, a slider): the
    /// frame is shown changed as it goes and `commit_image_edit` makes it one undo step.
    pub fn begin_image_edit(&mut self, id: LayerId) {
        if self.image_edit.as_ref().is_some_and(|e| e.layer == id) {
            return;
        }
        self.commit_image_edit();
        let (Some(data), Some(pixels), Some(layer)) = (
            self.doc.imageframe(id).cloned(),
            self.doc.pixels(id).cloned(),
            self.doc.layer(id),
        ) else {
            return;
        };
        self.image_edit = Some(ImageEdit {
            layer: id,
            data,
            pixels,
            transform: layer.transform,
        });
    }

    /// Shows the frame with `data` (and, with `transform`, moved), drawn again, without making an
    /// undo step.
    pub fn live_image_frame(
        &mut self,
        id: LayerId,
        mut data: ImageFrameData,
        transform: Option<Transform>,
    ) {
        data.sanitize();
        let pixels = nvp_raster::render_image_frame(&data);
        let _ = self.doc.replace_imageframe(id, Some(data));
        let _ = self.doc.replace_pixels(id, pixels);
        if let (Some(t), Some(l)) = (transform, self.doc.layer_mut(id)) {
            l.transform = t;
        }
    }

    /// Ends a change begun with `begin_image_edit`: one undo step, or nothing if nothing changed.
    pub fn commit_image_edit(&mut self) {
        let Some(edit) = self.image_edit.take() else {
            return;
        };
        let id = edit.layer;
        let (Some(now), Some(pixels), Some(layer)) = (
            self.doc.imageframe(id).cloned(),
            self.doc.pixels(id).cloned(),
            self.doc.layer(id),
        ) else {
            return;
        };
        let transform = layer.transform;
        if now == edit.data && transform == edit.transform {
            return;
        }
        // Back to how it was, then the change as a command.
        let _ = self.doc.replace_imageframe(id, Some(edit.data));
        let _ = self.doc.replace_pixels(id, edit.pixels);
        if let Some(l) = self.doc.layer_mut(id) {
            l.transform = edit.transform;
        }
        self.exec(SetImageFrame::edit(
            id,
            "Edit picture frame",
            now,
            pixels,
            transform,
        ));
    }

    /// Changes a picture frame with `f`, as one undo step.
    pub fn set_image_frame(&mut self, id: LayerId, f: impl FnOnce(&mut ImageFrameData)) {
        self.commit_image_edit();
        let Some(mut data) = self.doc.imageframe(id).cloned() else {
            return;
        };
        let was = data.clone();
        f(&mut data);
        data.sanitize();
        if data == was {
            return;
        }
        let Some(t) = self.doc.layer(id).map(|l| l.transform) else {
            return;
        };
        let pixels = nvp_raster::render_image_frame(&data);
        self.exec(SetImageFrame::edit(
            id,
            "Edit picture frame",
            data,
            pixels,
            t,
        ));
    }

    /// Puts a picture into frame `id` (one undo step).
    pub fn fill_image_frame(&mut self, id: LayerId, img: nvp_io::Rgba8Image) {
        let mut tiled = TiledImage::new(img.width, img.height);
        tiled.blit_rgba8(0, 0, img.width, img.height, &img.data);
        let picture = Arc::new(tiled);
        self.set_image_frame(id, |d| {
            d.picture = Some(picture);
            d.zoom = 1.0;
            d.offset = (0.0, 0.0);
        });
    }

    /// Turns a picture frame into plain pixels, so it can be painted on (one undo step).
    pub fn rasterise_image_frame(&mut self, id: LayerId) -> bool {
        if self.doc.imageframe(id).is_none() {
            return false;
        }
        self.commit_image_edit();
        self.exec(SetImageFrame::rasterise(id));
        true
    }
}

/// Mouse handling for the Picture Frame tool.
pub fn input(response: &egui::Response, ui: &egui::Ui, app: &mut Ui, xf: Xf) {
    let Some(pos) = ui.input(|i| i.pointer.interact_pos()) else {
        return;
    };
    let p = xf.to_doc(pos);
    let primary = egui::PointerButton::Primary;
    let pressed = response.hovered() && ui.input(|i| i.pointer.primary_pressed());
    let down = ui.input(|i| i.pointer.primary_down());

    // A drag in progress.
    if let Some(drag) = &app.image_drag {
        let Some(id) = app.selected_image_frame() else {
            app.image_drag = None;
            return;
        };
        if !down {
            app.image_drag = None;
            app.commit_image_edit();
            return;
        }
        match drag {
            ImageDrag::Pan { start, inv, before } => {
                let (a, b) = (inv.apply(*start), inv.apply(p));
                let mut d = before.clone();
                d.offset = (before.offset.0 + b.0 - a.0, before.offset.1 + b.1 - a.1);
                app.live_image_frame(id, d, None);
            }
            ImageDrag::Handle {
                index,
                inv,
                before,
                transform,
            } => {
                let (lx, ly) = inv.apply(p);
                let (mut x0, mut y0, mut x1, mut y1) = (0.0, 0.0, before.width, before.height);
                let (left, right) = (matches!(index, 0 | 6 | 7), matches!(index, 2..=4));
                let (top, bottom) = (matches!(index, 0..=2), matches!(index, 4..=6));
                let min = nvp_core::MIN_IMAGE_FRAME;
                if left {
                    x0 = lx.min(x1 - min);
                }
                if right {
                    x1 = lx.max(x0 + min);
                }
                if top {
                    y0 = ly.min(y1 - min);
                }
                if bottom {
                    y1 = ly.max(y0 + min);
                }
                let mut d = before.clone();
                d.width = (x1 - x0).round();
                d.height = (y1 - y0).round();
                let t = Transform::translate(x0.round(), y0.round()).then(*transform);
                app.live_image_frame(id, d, Some(t));
            }
        }
        ui.ctx().request_repaint();
        return;
    }
    // A new frame being dragged out.
    if let Some((a, _)) = app.image_new {
        app.image_new = Some((a, p));
        if ui.input(|i| i.pointer.primary_released()) {
            app.image_new = None;
            let (w, h) = ((p.0 - a.0).abs(), (p.1 - a.1).abs());
            if w >= nvp_core::MIN_IMAGE_FRAME && h >= nvp_core::MIN_IMAGE_FRAME {
                app.add_image_frame((a.0.min(p.0), a.1.min(p.1)), (w, h));
            }
        }
        return;
    }
    let selected = app.selected_image_frame();
    if pressed && let Some(id) = selected {
        let eff = app.doc.effective_transform(id);
        let Some(inv) = eff.inverse() else { return };
        let Some(before) = app.doc.imageframe(id).cloned() else {
            return;
        };
        let near = handles(before.width, before.height).iter().position(|&c| {
            let (x, y) = eff.apply(c);
            xf.to_screen(x, y).distance(pos) <= 8.0
        });
        let layer_transform = app.doc.layer(id).map(|l| l.transform);
        if let (Some(index), Some(transform)) = (near, layer_transform) {
            app.begin_image_edit(id);
            app.image_drag = Some(ImageDrag::Handle {
                index,
                inv,
                before,
                transform,
            });
            return;
        }
        // Inside the selected frame: drag moves the picture.
        let (lx, ly) = inv.apply(p);
        if lx >= 0.0 && ly >= 0.0 && lx <= before.width && ly <= before.height {
            if before.picture.is_some() {
                app.begin_image_edit(id);
                app.image_drag = Some(ImageDrag::Pan {
                    start: p,
                    inv,
                    before,
                });
            }
            return;
        }
    }
    if response.double_clicked_by(primary)
        && let Some(id) = selected
        && app.image_frame_at(p) == Some(id)
    {
        app.ask_for_path(FileAction::Place);
        return;
    }
    // Elsewhere: a click on another frame selects it, a drag makes a new frame.
    if response.clicked_by(primary) {
        if let Some(id) = app.image_frame_at(p) {
            app.selected = Some(id);
        }
    } else if response.drag_started_by(primary) && app.image_frame_at(p).is_none() {
        let start = ui
            .input(|i| i.pointer.press_origin())
            .map_or(p, |o| xf.to_doc(o));
        app.image_new = Some((start, p));
    }
}

/// The handles of the selected picture frame, a cross on an empty one and the preview of a new
/// frame being dragged out.
pub fn draw(painter: &egui::Painter, app: &Ui, xf: Xf) {
    let blue = Color32::from_rgb(0x4C, 0x9A, 0xFF);
    if let Some((a, b)) = app.image_new {
        let pts = [(a.0, a.1), (b.0, a.1), (b.0, b.1), (a.0, b.1)].map(|(x, y)| xf.to_screen(x, y));
        painter.add(egui::Shape::closed_line(
            pts.to_vec(),
            egui::Stroke::new(1.0, blue),
        ));
    }
    let Some(id) = app.selected_image_frame() else {
        return;
    };
    let Some(f) = app.doc.imageframe(id) else {
        return;
    };
    let eff = app.doc.effective_transform(id);
    let at = |c: (f32, f32)| {
        let (x, y) = eff.apply(c);
        xf.to_screen(x, y)
    };
    let corners = [
        (0.0, 0.0),
        (f.width, 0.0),
        (f.width, f.height),
        (0.0, f.height),
    ]
    .map(at);
    painter.add(egui::Shape::closed_line(
        corners.to_vec(),
        egui::Stroke::new(1.0, blue),
    ));
    if f.picture.is_none() {
        let grey = egui::Stroke::new(1.0, Color32::from_gray(150));
        painter.line_segment([corners[0], corners[2]], grey);
        painter.line_segment([corners[1], corners[3]], grey);
    }
    for c in handles(f.width, f.height) {
        let r = egui::Rect::from_center_size(at(c), egui::vec2(8.0, 8.0));
        painter.rect_filled(r, 1.0, Color32::WHITE);
        painter.rect_stroke(
            r,
            1.0,
            egui::Stroke::new(1.0, blue),
            egui::StrokeKind::Inside,
        );
    }
}

/// A change made with an options bar field is one undo step once the field is let go (a drag of
/// the pointer on the canvas has its own end).
fn end_widget_edit(app: &mut Ui, active: bool) {
    if app.image_widget_edit && !active {
        app.image_widget_edit = false;
        app.commit_image_edit();
    }
}

/// The options bar of the Picture Frame tool.
pub fn options(ui: &mut egui::Ui, app: &mut Ui) {
    let Some(id) = app.selected_image_frame() else {
        crate::menus::tool_hint(
            ui,
            "Drag on the page to make a frame; click a frame to select it",
        );
        return;
    };
    let Some(f) = app.doc.imageframe(id).cloned() else {
        return;
    };
    if ui.button("Choose picture...").clicked() {
        app.ask_for_path(FileAction::Place);
    }
    ui.separator();
    for (fit, label) in [
        (PictureFit::Fill, "Fill"),
        (PictureFit::Fit, "Fit"),
        (PictureFit::Stretch, "Stretch"),
        (PictureFit::Original, "Original"),
    ] {
        if ui.selectable_label(f.fit == fit, label).clicked() && f.fit != fit {
            app.set_image_frame(id, |d| {
                d.fit = fit;
                d.zoom = 1.0;
                d.offset = (0.0, 0.0);
            });
        }
    }
    ui.separator();
    ui.label("Zoom");
    let mut zoom = f.zoom * 100.0;
    let r = ui
        .add_field(
            egui::DragValue::new(&mut zoom)
                .range(nvp_core::MIN_ZOOM * 100.0..=nvp_core::MAX_ZOOM * 100.0)
                .suffix(" %"),
        )
        .named("Zoom");
    if r.changed() {
        app.begin_image_edit(id);
        app.image_widget_edit = true;
        let mut d = f.clone();
        d.zoom = zoom / 100.0;
        app.live_image_frame(id, d, None);
    }
    end_widget_edit(app, r.dragged() || r.has_focus());
    if ui.button("Reset picture").clicked() {
        app.set_image_frame(id, |d| {
            d.zoom = 1.0;
            d.offset = (0.0, 0.0);
        });
    }
    ui.separator();
    let kind = match f.shape {
        FrameShape::Rectangle => 0,
        FrameShape::Ellipse => 1,
        FrameShape::Rounded(_) => 2,
    };
    for (k, label) in [(0, "Rectangle"), (1, "Ellipse"), (2, "Rounded")] {
        if ui.selectable_label(kind == k, label).clicked() && kind != k {
            app.set_image_frame(id, |d| {
                d.shape = match k {
                    0 => FrameShape::Rectangle,
                    1 => FrameShape::Ellipse,
                    _ => FrameShape::Rounded((d.width.min(d.height) / 8.0).round()),
                };
            });
        }
    }
    if let FrameShape::Rounded(radius) = f.shape {
        let mut r = radius;
        let resp = ui.add_field(
            egui::DragValue::new(&mut r)
                .range(0.0..=5000.0)
                .suffix(" px"),
        );
        if resp.changed() {
            app.begin_image_edit(id);
            app.image_widget_edit = true;
            let mut d = f.clone();
            d.shape = FrameShape::Rounded(r);
            app.live_image_frame(id, d, None);
        }
        end_widget_edit(app, resp.dragged() || resp.has_focus());
    }
    ui.separator();
    crate::menus::tool_hint(
        ui,
        "Drag the picture to move it · handles resize the frame · double-click chooses a picture",
    );
}
