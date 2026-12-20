//! Painting on a moved, scaled or rasterised layer, driven by whole egui frames through
//! `canvas::show`: a brush stroke anywhere on the canvas must land, also to the left of and
//! above the layer's own pixel rectangle, and the stroke stays one undo step.

use nvp_core::{LayerId, LayerKind, Transform};

use crate::app::Ui;
use crate::persona::Tool;

/// An empty 600 x 400 document at 100 %, page in the middle of a 1000 x 900 window.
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

/// A pixel layer with a red square, scaled to half and moved so its pixel rectangle covers
/// canvas 250..550 x 150..350 only (selected).
fn scaled_layer(ui: &mut Ui) -> LayerId {
    ui.add_layer(LayerKind::Pixel);
    let id = ui.selected.expect("the new layer is selected");
    ui.doc
        .pixels_mut(id)
        .expect("pixels")
        .fill_rect(100, 100, 100, 100, [255, 0, 0, 255]);
    let t = Transform::scale_about(0.5, 0.5, (0.0, 0.0)).then(Transform::translate(250.0, 150.0));
    ui.doc.layer_mut(id).expect("layer").transform = t;
    ui.history = nvp_core::History::new();
    id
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
    fn screen(&self, p: (f32, f32)) -> egui::Pos2 {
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

    /// A mouse drag in canvas pixels with `steps` pointer moves on the way.
    fn drag(&mut self, ui: &mut Ui, from: (f32, f32), to: (f32, f32), steps: usize) {
        let a = self.screen(from);
        self.frame(ui, vec![egui::Event::PointerMoved(a)]);
        self.frame(ui, vec![]);
        self.frame(ui, vec![Self::button(a, true)]);
        for i in 1..=steps {
            let t = i as f32 / steps as f32;
            let p = self.screen((from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t));
            self.frame(ui, vec![egui::Event::PointerMoved(p)]);
        }
        let b = self.screen(to);
        self.frame(ui, vec![Self::button(b, false)]);
        self.frame(ui, vec![]);
    }
}

/// What the layer shows at canvas point `p` (its pixel there, transparent outside its storage).
fn shown_at(ui: &Ui, id: LayerId, p: (f32, f32)) -> [u8; 4] {
    let Some(inv) = ui.doc.effective_transform(id).inverse() else {
        return [0; 4];
    };
    let (x, y) = inv.apply(p);
    let img = ui.doc.pixels(id).expect("pixels");
    if x < 0.0 || y < 0.0 || x >= img.width() as f32 || y >= img.height() as f32 {
        return [0; 4];
    }
    img.pixel(x as u32, y as u32)
}

fn painted(px: [u8; 4]) -> bool {
    px[3] > 200 && px[2] > 200 && px[0] < 60
}

#[test]
fn a_scaled_and_moved_layer_takes_paint_left_right_above_and_below_its_old_box() {
    let mut ui = fresh();
    let id = scaled_layer(&mut ui);
    ui.tool = Tool::Brush;
    let red_at = (250.0 + 75.0, 150.0 + 75.0);
    assert_eq!(shown_at(&ui, id, red_at), [255, 0, 0, 255]);
    let mut d = Driver::new();
    // From the left of the layer's left edge (canvas x 250) into it.
    d.drag(&mut ui, (60.0, 250.0), (300.0, 250.0), 20);
    for x in [70.0, 150.0, 240.0, 280.0] {
        assert!(
            painted(shown_at(&ui, id, (x, 250.0))),
            "left stroke missing at x {x}: {:?}",
            shown_at(&ui, id, (x, 250.0))
        );
    }
    assert_eq!(ui.history.len(), 1, "one undo step for the stroke");
    // Nothing on the page moved.
    assert_eq!(shown_at(&ui, id, red_at), [255, 0, 0, 255]);
    // To the right of it, above it and below it.
    d.drag(&mut ui, (500.0, 100.0), (590.0, 100.0), 10);
    d.drag(&mut ui, (400.0, 20.0), (400.0, 390.0), 20);
    for p in [
        (580.0, 100.0),
        (400.0, 50.0),
        (400.0, 120.0),
        (400.0, 380.0),
    ] {
        assert!(painted(shown_at(&ui, id, p)), "stroke missing at {p:?}");
    }
    assert_eq!(ui.history.len(), 3, "one undo step per stroke");
    // Undo takes the strokes (and the room made for them) away again.
    ui.undo();
    ui.undo();
    ui.undo();
    assert!(!painted(shown_at(&ui, id, (150.0, 250.0))));
    assert_eq!(shown_at(&ui, id, red_at), [255, 0, 0, 255]);
    assert_eq!(ui.doc.pixels(id).expect("pixels").width(), 600);
    // And redo brings them back where they were painted.
    ui.redo();
    assert!(painted(shown_at(&ui, id, (150.0, 250.0))));
    assert_eq!(shown_at(&ui, id, red_at), [255, 0, 0, 255]);
}

#[test]
fn the_eraser_works_left_of_a_moved_layer_too() {
    let mut ui = fresh();
    ui.add_layer(LayerKind::Pixel);
    let id = ui.selected.expect("layer");
    ui.doc
        .pixels_mut(id)
        .expect("pixels")
        .fill_rect(0, 0, 600, 400, [0, 0, 255, 255]);
    ui.doc.layer_mut(id).expect("layer").transform = Transform::translate(-200.0, 0.0);
    // The layer covers canvas -200..400: a stroke right of 400 needs room.
    ui.history = nvp_core::History::new();
    ui.tool = Tool::Brush;
    let mut d = Driver::new();
    d.drag(&mut ui, (450.0, 200.0), (580.0, 200.0), 10);
    assert!(painted(shown_at(&ui, id, (500.0, 200.0))));
    ui.tool = Tool::Eraser;
    d.drag(&mut ui, (100.0, 300.0), (550.0, 300.0), 20);
    assert_eq!(shown_at(&ui, id, (500.0, 300.0))[3], 0);
    assert_eq!(shown_at(&ui, id, (150.0, 300.0))[3], 0);
    assert!(painted(shown_at(&ui, id, (150.0, 100.0))));
}

#[test]
fn a_rasterised_shape_takes_paint_beyond_its_left_edge() {
    let mut ui = fresh();
    ui.add_shape(
        "box",
        vec![nvp_vector::rectangle(300.0, 100.0, 450.0, 250.0)],
    );
    let id = ui.selected.expect("the new shape is selected");
    // Painting never rasterises a shape by itself (it paints on a new layer): rasterise it
    // first, as Layer > Rasterise does.
    assert!(ui.rasterise_vector(id));
    assert!(ui.doc.vector(id).is_none(), "the shape was rasterised");
    ui.history = nvp_core::History::new();
    ui.tool = Tool::Brush;
    let mut d = Driver::new();
    // A stroke from outside, left of the box, into it: the stroke must not be cut at the
    // box's left edge (the pixels only cover the box).
    d.drag(&mut ui, (100.0, 180.0), (380.0, 180.0), 20);
    assert_eq!(
        ui.selected,
        Some(id),
        "painted on the rasterised shape itself"
    );
    for x in [110.0, 200.0, 290.0, 350.0] {
        assert!(
            painted(shown_at(&ui, id, (x, 180.0))),
            "stroke missing at x {x}: {:?}",
            shown_at(&ui, id, (x, 180.0))
        );
    }
    // Above the box and below it too.
    d.drag(&mut ui, (380.0, 20.0), (380.0, 380.0), 20);
    assert!(painted(shown_at(&ui, id, (380.0, 40.0))));
    assert!(painted(shown_at(&ui, id, (380.0, 360.0))));
}

#[test]
fn an_agent_stroke_past_the_end_of_a_small_layer_grows_it_in_one_step() {
    let mut ui = fresh();
    crate::api::test_link(&mut ui);
    ui.add_layer(LayerKind::Pixel);
    let id = ui.selected.expect("layer");
    ui.doc
        .replace_pixels(id, nvp_core::TiledImage::new(200, 100))
        .expect("pixels");
    ui.history = nvp_core::History::new();
    ui.api_dispatch(
        "paint_stroke",
        serde_json::json!({"layer": id.0, "points": [100, 50, 500, 300], "size": 10, "color": "#0000ff"}),
    )
    .expect("paint_stroke");
    assert!(painted(shown_at(&ui, id, (500.0, 300.0))));
    assert_eq!(ui.doc.pixels(id).expect("pixels").width(), 600);
    assert_eq!(ui.history.len(), 1, "room and stroke are one step");
    ui.undo();
    assert_eq!(ui.doc.pixels(id).expect("pixels").width(), 200);
}
