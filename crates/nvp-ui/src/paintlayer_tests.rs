//! The Brush and the Fill tool with a layer selected that cannot take paint (a shape, text,
//! group, adjustment, or nothing): the paint goes on a new pixel layer above it, as one undo
//! step, driven by whole egui frames through `canvas::show`.

use nvp_core::{LayerId, LayerKind};

use crate::app::Ui;
use crate::persona::Tool;

fn fresh() -> Ui {
    let mut ui = Ui::new();
    ui.doc = nvp_core::Document::new(600, 400, 72.0);
    ui.history = nvp_core::History::new();
    ui.view.zoom = 1.0;
    ui.view.pan = egui::Vec2::ZERO;
    ui.view.pending = None;
    ui.brush.radius = 6.0;
    ui.brush.hardness = 1.0;
    ui.brush.opacity = 1.0;
    ui.brush.flow = 1.0;
    ui.brush.color = [0, 0, 255];
    ui
}

struct Driver {
    ctx: egui::Context,
    time: f64,
}

impl Driver {
    fn new() -> Self {
        Self {
            ctx: egui::Context::default(),
            time: 1.0,
        }
    }

    /// Canvas point -> screen point at 100 % (page centre (300, 200) sits at (500, 450)).
    fn screen(p: (f32, f32)) -> egui::Pos2 {
        egui::pos2(p.0 - 300.0 + 500.0, p.1 - 200.0 + 450.0)
    }

    fn frame(&mut self, ui: &mut Ui, events: Vec<egui::Event>) {
        self.time += 0.03;
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000.0, 900.0),
            )),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let mut out = self.ctx.run_ui(raw, |u| {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(u, |u| crate::canvas::show(u, ui));
        });
        out.textures_delta.clear();
    }

    fn button(p: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos: p,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn drag(&mut self, ui: &mut Ui, from: (f32, f32), to: (f32, f32), steps: usize) {
        let a = Self::screen(from);
        self.frame(ui, vec![egui::Event::PointerMoved(a)]);
        self.frame(ui, vec![]);
        self.frame(ui, vec![Self::button(a, true)]);
        for i in 1..=steps {
            let t = i as f32 / steps as f32;
            let p = Self::screen((from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t));
            self.frame(ui, vec![egui::Event::PointerMoved(p)]);
        }
        let b = Self::screen(to);
        self.frame(ui, vec![Self::button(b, false)]);
        self.frame(ui, vec![]);
    }

    fn click(&mut self, ui: &mut Ui, at: (f32, f32)) {
        let p = Self::screen(at);
        self.frame(ui, vec![egui::Event::PointerMoved(p)]);
        self.frame(ui, vec![]);
        self.frame(ui, vec![Self::button(p, true)]);
        self.frame(ui, vec![Self::button(p, false)]);
        self.frame(ui, vec![]);
    }
}

fn blue(px: [u8; 4]) -> bool {
    px[3] > 200 && px[2] > 200 && px[0] < 60 && px[1] < 60
}

/// A filled box as a shape layer (selected; the standard fill, a mid blue).
fn shape(ui: &mut Ui) -> LayerId {
    ui.add_shape(
        "box",
        vec![nvp_vector::rectangle(300.0, 100.0, 450.0, 250.0)],
    );
    let id = ui.selected.expect("the shape is selected");
    ui.history = nvp_core::History::new();
    id
}

#[test]
fn painting_with_a_shape_selected_makes_a_new_layer_above_it_in_one_undo_step() {
    let mut ui = fresh();
    let id = shape(&mut ui);
    let shape_vector = ui.doc.vector(id).cloned();
    let layers_before = ui.doc.walk().len();
    ui.tool = Tool::Brush;
    let mut d = Driver::new();
    d.drag(&mut ui, (100.0, 300.0), (400.0, 300.0), 20);
    // The shape stays a shape.
    assert_eq!(ui.doc.vector(id).cloned(), shape_vector, "never rasterised");
    // A new pixel layer, right above it and selected, holds the stroke.
    let new = ui.selected.expect("a layer is selected");
    assert_ne!(new, id);
    assert!(ui.is_plain_pixel_layer(new));
    assert_eq!(ui.doc.walk().len(), layers_before + 1);
    let roots = ui.doc.roots().to_vec();
    let at = |l| roots.iter().position(|&r| r == l).expect("root");
    assert_eq!(at(new), at(id) + 1, "right above the shape");
    let img = ui.doc.pixels(new).expect("pixels");
    assert!(blue(img.pixel(200, 300)), "{:?}", img.pixel(200, 300));
    assert!(
        ui.message
            .as_deref()
            .is_some_and(|m| m.contains("new pixel layer"))
    );
    assert_eq!(ui.history.len(), 1, "layer and stroke are one step");
    // A second stroke goes on the same new layer.
    d.drag(&mut ui, (100.0, 350.0), (400.0, 350.0), 10);
    assert_eq!(ui.selected, Some(new));
    assert_eq!(ui.doc.walk().len(), layers_before + 1);
    assert_eq!(ui.history.len(), 2);
    ui.undo();
    assert_eq!(
        ui.selected,
        Some(new),
        "the second stroke's undo keeps the new layer"
    );
    ui.undo();
    assert!(ui.doc.layer(new).is_none(), "undo takes the layer away too");
    assert_eq!(ui.doc.walk().len(), layers_before);
    assert_eq!(ui.selected, Some(id), "the shape is selected again");
    assert_eq!(ui.selection(), vec![id]);
    ui.redo();
    assert!(blue(ui.doc.pixels(new).expect("pixels").pixel(200, 300)));
    assert_eq!(ui.selected, Some(new), "redo selects the new layer");
    ui.undo();
    assert_eq!(ui.selected, Some(id));
}

#[test]
fn painting_with_nothing_a_group_or_an_adjustment_selected_also_makes_a_layer() {
    for setup in ["nothing", "group", "adjustment", "picture frame"] {
        let mut ui = fresh();
        match setup {
            "group" => ui.add_layer(LayerKind::Group),
            "adjustment" => ui.add_adjustment("invert"),
            "picture frame" => ui.add_image_frame((50.0, 50.0), (200.0, 100.0)),
            _ => ui.selected = None,
        }
        let anchor = ui.selected;
        assert!(setup == "nothing" || anchor.is_some(), "{setup} made");
        ui.history = nvp_core::History::new();
        ui.tool = Tool::Brush;
        let mut d = Driver::new();
        d.drag(&mut ui, (100.0, 300.0), (400.0, 300.0), 20);
        let new = ui.selected.expect("selected");
        assert_ne!(Some(new), anchor, "{setup}");
        assert!(ui.is_plain_pixel_layer(new), "{setup}");
        assert!(
            blue(ui.doc.pixels(new).expect("pixels").pixel(250, 300)),
            "{setup}"
        );
        if let Some(a) = anchor {
            assert!(
                ui.doc.layer(a).is_some(),
                "{setup}: the selected layer stays"
            );
            assert!(
                !ui.is_plain_pixel_layer(a),
                "{setup}: not turned into pixels"
            );
            assert_eq!(
                ui.doc.layer(new).and_then(|l| l.parent),
                ui.doc.layer(a).and_then(|l| l.parent),
                "{setup}: next to it, not inside it"
            );
        }
        assert_eq!(ui.history.len(), 1, "{setup}");
        ui.undo();
        assert_eq!(ui.selected, anchor, "{setup}: selected again after undo");
        ui.redo();
        assert_eq!(ui.selected, Some(new), "{setup}: the new layer after redo");
    }
}

#[test]
fn a_stroke_that_paints_nothing_gives_the_new_layer_back() {
    let mut ui = fresh();
    let id = shape(&mut ui);
    // A selection far from the stroke: nothing is painted.
    let mut sel = nvp_core::TiledMask::new(600, 400);
    sel.fill_rect(0, 0, 10, 10, 255);
    ui.history = nvp_core::History::new();
    ui.doc.set_selection(Some(sel));
    let layers_before = ui.doc.walk().len();
    ui.tool = Tool::Brush;
    let mut d = Driver::new();
    d.drag(&mut ui, (300.0, 300.0), (400.0, 300.0), 10);
    assert_eq!(
        ui.doc.walk().len(),
        layers_before,
        "no empty layer left behind"
    );
    assert_eq!(ui.selected, Some(id), "the shape is selected again");
    assert_eq!(ui.history.len(), 0);
}

#[test]
fn a_plain_pixel_layer_is_painted_on_and_a_locked_one_is_not_replaced() {
    let mut ui = fresh();
    ui.add_layer(LayerKind::Pixel);
    let id = ui.selected.expect("layer");
    ui.history = nvp_core::History::new();
    ui.tool = Tool::Brush;
    let mut d = Driver::new();
    d.drag(&mut ui, (100.0, 300.0), (400.0, 300.0), 10);
    assert_eq!(ui.selected, Some(id));
    assert!(blue(ui.doc.pixels(id).expect("pixels").pixel(200, 300)));
    let n = ui.doc.walk().len();
    ui.doc.layer_mut(id).expect("layer").locked = true;
    d.drag(&mut ui, (100.0, 50.0), (400.0, 50.0), 10);
    assert_eq!(
        ui.doc.walk().len(),
        n,
        "no new layer over a locked pixel layer"
    );
    assert!(ui.message.as_deref().is_some_and(|m| m.contains("locked")));
}

#[test]
fn the_eraser_on_a_shape_says_why_and_changes_nothing() {
    let mut ui = fresh();
    let id = shape(&mut ui);
    let n = ui.doc.walk().len();
    ui.tool = Tool::Eraser;
    let mut d = Driver::new();
    d.drag(&mut ui, (300.0, 150.0), (400.0, 150.0), 10);
    assert!(ui.doc.vector(id).is_some());
    assert_eq!(ui.doc.walk().len(), n);
    assert_eq!(ui.history.len(), 0);
    assert!(
        ui.message
            .as_deref()
            .is_some_and(|m| m.contains("pixel layers"))
    );
}

#[test]
fn the_fill_tool_on_a_shape_fills_what_is_seen_on_a_new_layer() {
    let mut ui = fresh();
    // A white background so the area outside the box is one colour.
    ui.add_layer(LayerKind::Pixel);
    let bg = ui.selected.expect("bg");
    ui.doc
        .pixels_mut(bg)
        .expect("pixels")
        .fill_rect(0, 0, 600, 400, [255, 255, 255, 255]);
    let id = shape(&mut ui);
    let n = ui.doc.walk().len();
    ui.tool = Tool::Fill;
    let mut d = Driver::new();
    // Inside the box: the fill covers the box only (the picture's own boundaries).
    d.click(&mut ui, (375.0, 175.0));
    let new = ui.selected.expect("selected");
    assert_ne!(new, id);
    assert!(ui.doc.vector(id).is_some(), "the shape stays a shape");
    assert_eq!(ui.doc.walk().len(), n + 1);
    let img = ui.doc.pixels(new).expect("pixels");
    assert!(blue(img.pixel(375, 175)), "{:?}", img.pixel(375, 175));
    assert_eq!(img.pixel(100, 300)[3], 0, "outside the box stays empty");
    assert_eq!(ui.history.len(), 1, "layer and fill are one step");
    assert!(
        ui.message
            .as_deref()
            .is_some_and(|m| m.contains("new pixel layer"))
    );
    ui.undo();
    assert!(ui.doc.layer(new).is_none());
    assert_eq!(ui.doc.walk().len(), n);
    assert_eq!(ui.selected, Some(id), "the shape is selected again");
    ui.redo();
    assert_eq!(ui.selected, Some(new), "redo selects the filled layer");
}

#[test]
fn the_fill_tool_on_a_pixel_layer_fills_that_layer() {
    let mut ui = fresh();
    ui.add_layer(LayerKind::Pixel);
    let id = ui.selected.expect("layer");
    ui.history = nvp_core::History::new();
    let n = ui.doc.walk().len();
    ui.flood_fill_at(10, 10);
    assert_eq!(ui.doc.walk().len(), n);
    assert!(blue(ui.doc.pixels(id).expect("pixels").pixel(300, 200)));
    assert_eq!(ui.history.len(), 1);
}

#[test]
fn a_fast_marquee_drag_starts_where_the_button_went_down() {
    let mut ui = fresh();
    ui.tool = Tool::Marquee;
    let mut d = Driver::new();
    // Three big steps: the first move is far past the drag threshold.
    d.drag(&mut ui, (100.0, 100.0), (300.0, 250.0), 3);
    let sel = ui.doc.selection().expect("a selection");
    assert!(sel.get(102, 102) > 200, "the press corner is selected");
    assert!(sel.get(150, 150) > 200);
    assert!(sel.get(299, 249) > 200);
    assert_eq!(sel.get(90, 90), 0, "nothing outside the dragged box");
}

#[test]
fn undo_of_an_adjustment_selects_the_layer_it_was_added_to() {
    let mut ui = fresh();
    ui.add_layer(LayerKind::Pixel);
    let base = ui.selected.expect("a layer is selected");
    ui.add_adjustment("invert");
    let new = ui.selected.expect("the adjustment is selected");
    assert_ne!(new, base);
    ui.undo();
    assert!(ui.doc.layer(new).is_none(), "the adjustment is gone");
    assert_eq!(
        ui.selected,
        Some(base),
        "undo goes back to the layer that was selected"
    );
    ui.redo();
    assert_eq!(ui.selected, Some(new), "redo selects the adjustment again");
}
