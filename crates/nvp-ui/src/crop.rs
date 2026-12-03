//! The Crop tool and the canvas-crop planning behind it.
//!
//! A crop moves the picture on a new canvas size. Layers that sit at whole-pixel positions are
//! re-cut to the new canvas (so painting, selections and masks keep working as usual); layers
//! that are scaled or rotated just get their transform shifted.

use egui::{Color32, Pos2, Response, Stroke};
use nvp_core::{
    CropCanvas, Document, LayerCrop, LayerId, LayerKind, Transform, history::MAX_CANVAS_SIDE,
};

use crate::app::Ui;
use crate::canvas::Xf;

/// A crop rectangle in canvas pixels. It may reach outside the canvas, which grows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CropBox {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl CropBox {
    pub fn width(self) -> i32 {
        self.x1 - self.x0
    }

    pub fn height(self) -> i32 {
        self.y1 - self.y0
    }

    fn normalized(self) -> Self {
        Self {
            x0: self.x0.min(self.x1 - 1),
            y0: self.y0.min(self.y1 - 1),
            ..self
        }
    }
}

/// A drag in progress: which part of the box was grabbed (`hx`, `hy` as in the Move tool, both
/// 0 = the whole box), the box when the drag began, and where it began.
#[derive(Clone, Copy, Debug)]
pub struct CropDrag {
    hx: i8,
    hy: i8,
    start: CropBox,
    grab: (f32, f32),
    /// A new rectangle is being drawn from `grab`.
    fresh: bool,
}

/// Works out what a crop to `(x0, y0)` and size `(w, h)` does to each layer. Pure: the caller
/// records it as one `CropCanvas`.
pub fn plan_crop(doc: &Document, x0: i32, y0: i32, w: u32, h: u32) -> Vec<LayerCrop> {
    let shift = Transform::translate(-(x0 as f32), -(y0 as f32));
    let mut out = Vec::new();
    visit(doc, doc.roots(), true, shift, (w, h), &mut out);
    out
}

fn visit(
    doc: &Document,
    ids: &[LayerId],
    parents_identity: bool,
    shift: Transform,
    (w, h): (u32, u32),
    out: &mut Vec<LayerCrop>,
) {
    for &id in ids {
        let Some(layer) = doc.layer(id) else { continue };
        let moved = layer.transform.then(shift);
        let mask_baked = |t: Transform| {
            doc.mask(id)
                .map(|m| nvp_raster::bake_mask_transform(m, t, w, h))
        };
        match layer.kind {
            // These act on the canvas itself, so their masks always move with the canvas.
            LayerKind::Adjustment | LayerKind::LiveFilter => {
                if let Some(mask) = mask_baked(shift) {
                    out.push(LayerCrop {
                        id,
                        transform: None,
                        pixels: None,
                        mask: Some(mask),
                    });
                }
            }
            LayerKind::Group => {
                if parents_identity && layer.transform.is_identity() {
                    if let Some(mask) = mask_baked(shift) {
                        out.push(LayerCrop {
                            id,
                            transform: None,
                            pixels: None,
                            mask: Some(mask),
                        });
                    }
                    visit(doc, &layer.children, true, shift, (w, h), out);
                } else {
                    if parents_identity {
                        out.push(LayerCrop {
                            id,
                            transform: Some(moved),
                            pixels: None,
                            mask: None,
                        });
                    }
                    visit(doc, &layer.children, false, shift, (w, h), out);
                }
            }
            LayerKind::Pixel => {
                if !parents_identity {
                    continue; // a transformed group above carries it
                }
                // Text and shapes keep their picture so they stay editable: only shifted.
                let editable = doc.text(id).is_some()
                    || doc.vector(id).is_some()
                    || doc.imageframe(id).is_some()
                    || doc.table(id).is_some()
                    || layer.warp.is_some();
                match (moved.integer_translation(), doc.pixels(id)) {
                    (Some(_), Some(img)) if !editable => out.push(LayerCrop {
                        id,
                        transform: Some(Transform::IDENTITY),
                        pixels: Some(nvp_raster::bake_transform_in(
                            img,
                            moved,
                            w,
                            h,
                            doc.blend_space(),
                        )),
                        mask: mask_baked(moved),
                    }),
                    _ => out.push(LayerCrop {
                        id,
                        transform: Some(moved),
                        pixels: None,
                        mask: None,
                    }),
                }
            }
            // A smart object keeps its contents: only its place moves.
            LayerKind::Embedded if parents_identity => out.push(LayerCrop {
                id,
                transform: Some(moved),
                pixels: None,
                mask: None,
            }),
            _ => {}
        }
    }
}

impl Ui {
    /// Crops (or grows) the canvas to `b`, as one undo step.
    pub fn crop_canvas(&mut self, b: CropBox) {
        let (w, h) = (b.width(), b.height());
        if w < 1 || h < 1 || w as u32 > MAX_CANVAS_SIDE || h as u32 > MAX_CANVAS_SIDE {
            self.message = Some("That crop size is not possible".into());
            return;
        }
        let (cw, ch) = self.doc.canvas_size();
        if (b.x0, b.y0, w, h) == (0, 0, cw as i32, ch as i32) {
            self.message = Some("The crop is the whole canvas already".into());
            return;
        }
        let layers = plan_crop(&self.doc, b.x0, b.y0, w as u32, h as u32);
        self.exec(CropCanvas::new((w as u32, h as u32), layers).with_origin(b.x0, b.y0));
        self.crop = None;
        self.view.pending = Some(crate::canvas::ViewCmd::FitToWindow);
        self.message = Some(format!("Canvas is now {w} x {h} px"));
    }

    /// Crops to the bounding box of the selection.
    pub fn crop_to_selection(&mut self) {
        let Some((x0, y0, x1, y1)) = self.doc.selection().and_then(|s| s.bounds()) else {
            self.message = Some("There is no selection to crop to".into());
            return;
        };
        self.crop_canvas(CropBox {
            x0: x0 as i32,
            y0: y0 as i32,
            x1: x1 as i32,
            y1: y1 as i32,
        });
    }

    fn full_canvas_box(&self) -> CropBox {
        let (w, h) = self.doc.canvas_size();
        CropBox {
            x0: 0,
            y0: 0,
            x1: w as i32,
            y1: h as i32,
        }
    }
}

fn handle_points(b: CropBox) -> [(i8, i8, (f32, f32)); 8] {
    let (x0, y0, x1, y1) = (b.x0 as f32, b.y0 as f32, b.x1 as f32, b.y1 as f32);
    let (mx, my) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    [
        (-1, -1, (x0, y0)),
        (0, -1, (mx, y0)),
        (1, -1, (x1, y0)),
        (1, 0, (x1, my)),
        (1, 1, (x1, y1)),
        (0, 1, (mx, y1)),
        (-1, 1, (x0, y1)),
        (-1, 0, (x0, my)),
    ]
}

fn resized(d: &CropDrag, p: (f32, f32)) -> CropBox {
    let (dx, dy) = (
        (p.0 - d.grab.0).round() as i32,
        (p.1 - d.grab.1).round() as i32,
    );
    let mut b = d.start;
    if d.fresh {
        let (ax, ay) = (d.grab.0.round() as i32, d.grab.1.round() as i32);
        let (bx, by) = (p.0.round() as i32, p.1.round() as i32);
        return CropBox {
            x0: ax.min(bx),
            y0: ay.min(by),
            x1: ax.max(bx).max(ax.min(bx) + 1),
            y1: ay.max(by).max(ay.min(by) + 1),
        };
    }
    if d.hx == 0 && d.hy == 0 {
        b.x0 += dx;
        b.x1 += dx;
        b.y0 += dy;
        b.y1 += dy;
        return b;
    }
    match d.hx {
        -1 => b.x0 = (d.start.x0 + dx).min(d.start.x1 - 1),
        1 => b.x1 = (d.start.x1 + dx).max(d.start.x0 + 1),
        _ => {}
    }
    match d.hy {
        -1 => b.y0 = (d.start.y0 + dy).min(d.start.y1 - 1),
        1 => b.y1 = (d.start.y1 + dy).max(d.start.y0 + 1),
        _ => {}
    }
    b.normalized()
}

/// Mouse and keyboard handling for the Crop tool.
pub fn input(response: &Response, ui: &egui::Ui, app: &mut Ui, xf: Xf) {
    if app.crop.is_none() {
        app.crop = Some(app.full_canvas_box());
    }
    let Some(b) = app.crop else { return };

    if response.drag_started_by(egui::PointerButton::Primary)
        && let Some(pos) = ui.input(|i| i.pointer.press_origin())
    {
        let grab = xf.to_doc(pos);
        let near = |p: (f32, f32)| xf.to_screen(p.0, p.1).distance(pos) <= 10.0;
        let handle = handle_points(b).into_iter().find(|(_, _, p)| near(*p));
        let inside = grab.0 >= b.x0 as f32
            && grab.0 <= b.x1 as f32
            && grab.1 >= b.y0 as f32
            && grab.1 <= b.y1 as f32;
        let whole = b == app.full_canvas_box();
        app.crop_drag = Some(match handle {
            Some((hx, hy, _)) => CropDrag {
                hx,
                hy,
                start: b,
                grab,
                fresh: false,
            },
            None if inside && !whole => CropDrag {
                hx: 0,
                hy: 0,
                start: b,
                grab,
                fresh: false,
            },
            None => CropDrag {
                hx: 0,
                hy: 0,
                start: b,
                grab,
                fresh: true,
            },
        });
    }
    if let Some(d) = app.crop_drag {
        if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
            let mut nb = resized(&d, xf.to_doc(pos));
            if d.fresh {
                // Drawing a new box stays on the canvas; typed numbers and handles may leave it.
                let (w, h) = app.doc.canvas_size();
                nb.x0 = nb.x0.clamp(0, w as i32 - 1);
                nb.y0 = nb.y0.clamp(0, h as i32 - 1);
                nb.x1 = nb.x1.clamp(nb.x0 + 1, w as i32);
                nb.y1 = nb.y1.clamp(nb.y0 + 1, h as i32);
            }
            app.crop = Some(nb);
        }
        if !ui.input(|i| i.pointer.primary_down()) {
            app.crop_drag = None;
        }
    }
    let (enter, escape) = ui.input(|i| {
        (
            i.key_pressed(egui::Key::Enter),
            i.key_pressed(egui::Key::Escape),
        )
    });
    if enter {
        app.crop_canvas(b);
    } else if escape {
        app.crop = None;
    }
}

/// The dimmed surroundings, thirds grid and handles of the crop box.
pub fn draw(painter: &egui::Painter, app: &Ui, xf: Xf) {
    let Some(b) = app.crop else { return };
    let (cw, ch) = app.doc.canvas_size();
    let quad = |x0: i32, y0: i32, x1: i32, y1: i32, color: Color32| {
        if x1 > x0 && y1 > y0 {
            let pts = vec![
                xf.to_screen(x0 as f32, y0 as f32),
                xf.to_screen(x1 as f32, y0 as f32),
                xf.to_screen(x1 as f32, y1 as f32),
                xf.to_screen(x0 as f32, y1 as f32),
            ];
            painter.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
        }
    };
    // Everything that will be cut away, inside the union of canvas and box.
    let (ax0, ay0) = (b.x0.min(0), b.y0.min(0));
    let (ax1, ay1) = (b.x1.max(cw as i32), b.y1.max(ch as i32));
    let dim = Color32::from_black_alpha(130);
    quad(ax0, ay0, ax1, b.y0, dim);
    quad(ax0, b.y1, ax1, ay1, dim);
    quad(ax0, b.y0, b.x0, b.y1, dim);
    quad(b.x1, b.y0, ax1, b.y1, dim);

    let accent = Color32::from_rgb(0x4C, 0x9A, 0xFF);
    let at = |x: f32, y: f32| -> Pos2 { xf.to_screen(x, y) };
    let (x0, y0, x1, y1) = (b.x0 as f32, b.y0 as f32, b.x1 as f32, b.y1 as f32);
    painter.add(egui::Shape::closed_line(
        vec![at(x0, y0), at(x1, y0), at(x1, y1), at(x0, y1)],
        Stroke::new(1.5, accent),
    ));
    let faint = Stroke::new(1.0, Color32::from_white_alpha(70));
    for i in 1..3 {
        let t = i as f32 / 3.0;
        let (x, y) = (x0 + (x1 - x0) * t, y0 + (y1 - y0) * t);
        painter.line_segment([at(x, y0), at(x, y1)], faint);
        painter.line_segment([at(x0, y), at(x1, y)], faint);
    }
    for (_, _, p) in handle_points(b) {
        let r = egui::Rect::from_center_size(at(p.0, p.1), egui::vec2(9.0, 9.0));
        painter.rect_filled(r, 1.0, Color32::WHITE);
        painter.rect_stroke(r, 1.0, Stroke::new(1.0, accent), egui::StrokeKind::Middle);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_core::LayerMask;

    fn doc() -> (Document, LayerId, LayerId, LayerId, LayerId) {
        let mut d = Document::new(40, 30, 72.0);
        let a = d.add_layer(None, "a", LayerKind::Pixel).unwrap();
        d.pixels_mut(a)
            .unwrap()
            .fill_rect(10, 8, 5, 5, [255, 0, 0, 255]);
        let g = d.add_layer(None, "g", LayerKind::Group).unwrap();
        let inner = d.add_layer(Some(g), "i", LayerKind::Pixel).unwrap();
        d.pixels_mut(inner)
            .unwrap()
            .fill_rect(20, 10, 4, 4, [0, 255, 0, 255]);
        let adj = d
            .add_adjustment_layer(None, "adj", nvp_core::Adjustment::Invert)
            .unwrap();
        d.set_mask(adj, Some(LayerMask::hide_all(40, 30))).unwrap();
        (d, a, g, inner, adj)
    }

    #[test]
    fn plain_layers_are_recut_and_the_picture_stays_put() {
        let (mut d, a, _, inner, _) = doc();
        let before = nvp_raster::composite_document(&d);
        let layers = plan_crop(&d, 5, 4, 30, 20);
        let mut cmd = CropCanvas::new((30, 20), layers);
        nvp_core::Command::apply(&mut cmd, &mut d).unwrap();
        assert_eq!(d.canvas_size(), (30, 20));
        assert!(d.layer(a).unwrap().transform.is_identity());
        let img = d.pixels(a).unwrap();
        assert_eq!((img.width(), img.height()), (30, 20));
        assert_eq!(
            img.pixel(5, 4),
            [255, 0, 0, 255],
            "old (10, 8) is now (5, 4)"
        );
        assert_eq!(d.pixels(inner).unwrap().pixel(15, 6), [0, 255, 0, 255]);
        // Same picture as before, just a window of it.
        let after = nvp_raster::composite_document(&d);
        for y in 0..20usize {
            for x in 0..30usize {
                assert_eq!(
                    after[y * 30 + x],
                    before[(y + 4) * 40 + x + 5],
                    "({x}, {y})"
                );
            }
        }
        // Undo and redo bring everything back exactly.
        nvp_core::Command::revert(&mut cmd, &mut d).unwrap();
        assert_eq!(d.canvas_size(), (40, 30));
        assert_eq!(nvp_raster::composite_document(&d), before);
        nvp_core::Command::apply(&mut cmd, &mut d).unwrap();
        assert_eq!(nvp_raster::composite_document(&d), after);
    }

    #[test]
    fn transformed_groups_get_their_transform_shifted_and_growing_works() {
        let (mut d, _, g, _, _) = doc();
        d.layer_mut(g).unwrap().transform = Transform::rotate_about(10.0, (20.0, 15.0));
        let before = nvp_raster::composite_document(&d);
        // Grow by 6 pixels left/up: the old canvas sits at (6, 6) in the new one.
        let layers = plan_crop(&d, -6, -6, 52, 42);
        nvp_core::Command::apply(&mut CropCanvas::new((52, 42), layers), &mut d).unwrap();
        assert_eq!(d.canvas_size(), (52, 42));
        let after = nvp_raster::composite_document(&d);
        let mut worst = 0.0f32;
        for y in 0..30usize {
            for x in 0..40usize {
                let (a, b) = (after[(y + 6) * 52 + x + 6], before[y * 40 + x]);
                for c in 0..4 {
                    worst = worst.max((a[c] - b[c]).abs());
                }
            }
        }
        assert!(worst < 1e-4, "picture moved by {worst}");
    }

    #[test]
    fn masks_of_canvas_layers_move_with_the_canvas() {
        let (mut d, _, _, _, adj) = doc();
        let mut m = LayerMask::hide_all(40, 30);
        let key = (0, 0);
        m.tile_for_edit(key)[8 * 256 + 12] = 255; // reveals canvas pixel (12, 8)
        d.set_mask(adj, Some(m)).unwrap();
        let layers = plan_crop(&d, 5, 4, 30, 20);
        nvp_core::Command::apply(&mut CropCanvas::new((30, 20), layers), &mut d).unwrap();
        let m = d.mask(adj).unwrap();
        assert_eq!(m.value(7, 4), 255);
        assert_eq!(m.value(12, 8), 0);
    }

    #[test]
    fn crop_rejects_bad_sizes() {
        let (mut d, ..) = doc();
        assert!(nvp_core::Command::apply(&mut CropCanvas::new((0, 10), vec![]), &mut d).is_err());
        assert!(
            nvp_core::Command::apply(&mut CropCanvas::new((10, 100_000), vec![]), &mut d).is_err()
        );
        assert_eq!(d.canvas_size(), (40, 30));
    }

    #[test]
    fn dragging_handles_resizes_and_never_collapses() {
        let start = CropBox {
            x0: 10,
            y0: 10,
            x1: 50,
            y1: 40,
        };
        let drag = |hx, hy| CropDrag {
            hx,
            hy,
            start,
            grab: (50.0, 25.0),
            fresh: false,
        };
        let b = resized(&drag(1, 0), (70.0, 99.0));
        assert_eq!((b.x1, b.y0, b.y1), (70, 10, 40));
        let b = resized(&drag(1, 0), (-100.0, 25.0));
        assert_eq!(b.x1, 11, "cannot pass the opposite edge");
        let b = resized(&drag(0, 0), (60.0, 35.0));
        assert_eq!((b.x0, b.y0, b.x1, b.y1), (20, 20, 60, 50));
    }
}
