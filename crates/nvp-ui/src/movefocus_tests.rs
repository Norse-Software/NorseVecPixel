//! The Move tool's Vector focus and the two-step Esc, through whole egui frames (the program's
//! shortcuts first, then the canvas over the whole window), with a simulated mouse:
//!
//! - In the Vector persona the Move tool picks paths, text and frames only: a pixel layer
//!   underneath (a sketch) is never grabbed; a drag where no path is hit draws a selection band
//!   that picks paths only; Shift + drag always draws a band; thin lines without a fill are
//!   picked a few points away from their line. "All" brings the old behaviour back, and the
//!   Pixel persona keeps it.
//! - Esc in any other tool gives the Move tool back; the next Esc deselects everything. Ctrl+D
//!   deselects the layers and the pixel selection together.

use nvp_core::{LayerId, LayerKind, Transform};

use crate::app::Ui;
use crate::mover::MoveFocus;
use crate::persona::{Persona, Tool};

/// A 600 x 400 document at 100 % (page centre (300, 200) at screen (500, 450)): a pixel layer
/// "sketch" painted all over, a filled rectangle (300..450, 150..300) and a 1 px line without a
/// fill from (50, 350) to (250, 350) on top. Vector persona, Move tool, nothing selected.
struct Scene {
    ui: Ui,
    sketch: LayerId,
    rect: LayerId,
    line: LayerId,
}

fn scene() -> Scene {
    let mut ui = Ui::new();
    ui.doc = nvp_core::Document::new(600, 400, 72.0);
    let sketch = ui
        .doc
        .add_layer(None, "sketch", LayerKind::Pixel)
        .expect("layer");
    ui.doc
        .pixels_mut(sketch)
        .expect("pixels")
        .fill_rect(0, 0, 600, 400, [240, 230, 200, 255]);
    ui.view.zoom = 1.0;
    ui.view.pan = egui::Vec2::ZERO;
    ui.view.pending = None;
    ui.vector_style.fill = [58, 134, 255, 255];
    ui.add_shape(
        "Rectangle",
        vec![nvp_vector::rectangle(300.0, 150.0, 450.0, 300.0)],
    );
    let rect = ui.selected.expect("rectangle");
    ui.vector_style.fill_on = false;
    ui.vector_style.stroke_on = true;
    ui.vector_style.width = 1.0;
    ui.add_shape("Line", vec![nvp_vector::line(50.0, 350.0, 250.0, 350.0)]);
    let line = ui.selected.expect("line");
    ui.history = nvp_core::History::new();
    ui.persona = Persona::Vector;
    ui.tool = Tool::Move;
    ui.deselect_layers();
    remember(&ui);
    Scene {
        ui,
        sketch,
        rect,
        line,
    }
}

fn screen(p: (f32, f32)) -> egui::Pos2 {
    egui::pos2(p.0 - 300.0 + 500.0, p.1 - 200.0 + 450.0)
}

struct Rig {
    ctx: egui::Context,
    time: f64,
    mods: egui::Modifiers,
}

impl Rig {
    fn new(ui: &mut Ui) -> Self {
        let mut rig = Rig {
            ctx: egui::Context::default(),
            time: 1.0,
            mods: egui::Modifiers::NONE,
        };
        for _ in 0..3 {
            rig.frame(ui, vec![], egui::Modifiers::NONE);
        }
        rig
    }

    fn frame(&mut self, ui: &mut Ui, mut events: Vec<egui::Event>, modifiers: egui::Modifiers) {
        self.time += 0.05;
        // The keys held come with the events (egui keeps them until they change).
        if modifiers != self.mods {
            events.insert(0, egui::Event::ModifiersChanged(modifiers));
            self.mods = modifiers;
        }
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
            crate::app::shortcuts(u.ctx(), ui);
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(u, |u| crate::canvas::show(u, ui));
        });
        out.textures_delta.clear();
    }

    fn button(p: egui::Pos2, pressed: bool, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::PointerButton {
            pos: p,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        }
    }

    fn click(&mut self, ui: &mut Ui, p: egui::Pos2, m: egui::Modifiers) {
        self.frame(ui, vec![egui::Event::PointerMoved(p)], m);
        self.frame(ui, vec![Self::button(p, true, m)], m);
        self.frame(ui, vec![Self::button(p, false, m)], m);
        self.frame(ui, vec![], m);
    }

    /// Presses at `from`, moves to `to` in steps (one frame each) and lets go there.
    fn drag(&mut self, ui: &mut Ui, from: egui::Pos2, to: egui::Pos2, m: egui::Modifiers) {
        self.frame(ui, vec![egui::Event::PointerMoved(from)], m);
        self.frame(ui, vec![Self::button(from, true, m)], m);
        for i in 1..=6 {
            let p = from + (to - from) * (i as f32 / 6.0);
            self.frame(ui, vec![egui::Event::PointerMoved(p)], m);
        }
        self.frame(ui, vec![Self::button(to, false, m)], m);
        self.frame(ui, vec![], m);
    }

    fn key(&mut self, ui: &mut Ui, key: egui::Key, m: egui::Modifiers) {
        self.frame(
            ui,
            vec![egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed: true,
                repeat: false,
                modifiers: m,
            }],
            m,
        );
        self.frame(ui, vec![], egui::Modifiers::NONE);
    }
}

const NONE: egui::Modifiers = egui::Modifiers::NONE;

/// Whether the layer moved since the scene was made: its transform or (for a shape, whose
/// moves are baked into the path) its outline changed.
fn moved(ui: &Ui, id: LayerId) -> bool {
    let shape = ui.doc.vector(id).map(|v| format!("{:?}", v.paths));
    let now = (ui.doc.layer(id).map(|l| l.transform), shape);
    START.with(|s| s.borrow().get(&id).is_some_and(|was| *was != now))
}

type Look = (Option<Transform>, Option<String>);

thread_local! {
    static START: std::cell::RefCell<std::collections::HashMap<LayerId, Look>> =
        Default::default();
}

/// Remembers where every layer is now (for `moved`).
fn remember(ui: &Ui) {
    START.with(|s| {
        let mut s = s.borrow_mut();
        s.clear();
        for id in ui.doc.walk() {
            let shape = ui.doc.vector(id).map(|v| format!("{:?}", v.paths));
            s.insert(id, (ui.doc.layer(id).map(|l| l.transform), shape));
        }
    });
}

/// A click four points beside the 1 px line (no fill) picks the line in the Vector persona;
/// the sketch under it is never picked. In the Pixel persona the same click picks the sketch,
/// as before.
#[test]
fn a_thin_line_is_picked_beside_it_and_the_sketch_under_it_never() {
    let mut s = scene();
    let mut rig = Rig::new(&mut s.ui);
    rig.click(&mut s.ui, screen((150.0, 354.0)), NONE);
    assert_eq!(s.ui.selected, Some(s.line), "the line, four points away");

    // Far from every path, on the sketch: nothing is picked (a click deselects).
    rig.click(&mut s.ui, screen((100.0, 80.0)), NONE);
    assert!(s.ui.selection().is_empty(), "the sketch is not picked");

    // The Pixel persona keeps picking by pixels: the sketch.
    s.ui.persona = Persona::Pixel;
    rig.click(&mut s.ui, screen((150.0, 354.0)), NONE);
    assert_eq!(s.ui.selected, Some(s.sketch));

    // "All" in the Vector persona picks the sketch too.
    s.ui.persona = Persona::Vector;
    s.ui.move_focus = MoveFocus::All;
    s.ui.deselect_layers();
    rig.click(&mut s.ui, screen((100.0, 80.0)), NONE);
    assert_eq!(s.ui.selected, Some(s.sketch));
}

/// A drag that starts on the sketch (no path under it) draws a band in the Vector persona: it
/// selects the paths it touches and never the sketch, and nothing moves. In the Pixel persona
/// the same drag moves the sketch, as before.
#[test]
fn a_drag_beside_the_paths_draws_a_band_and_never_moves_the_sketch() {
    let mut s = scene();
    let mut rig = Rig::new(&mut s.ui);
    rig.drag(
        &mut s.ui,
        screen((20.0, 120.0)),
        screen((500.0, 380.0)),
        NONE,
    );
    assert!(!moved(&s.ui, s.sketch), "the sketch did not move");
    let sel = s.ui.selection();
    assert!(
        sel.len() == 2 && sel.contains(&s.rect) && sel.contains(&s.line),
        "the band picked both paths and not the sketch: {sel:?}"
    );
    assert!(!moved(&s.ui, s.rect) && !moved(&s.ui, s.line));

    s.ui.persona = Persona::Pixel;
    s.ui.deselect_layers();
    rig.drag(
        &mut s.ui,
        screen((20.0, 120.0)),
        screen((60.0, 140.0)),
        NONE,
    );
    assert!(
        moved(&s.ui, s.sketch),
        "the Pixel persona still drags the sketch"
    );
}

/// A drag that starts on a path moves it; Shift + drag starting on the same path draws a band
/// instead (adding what it touches) and moves nothing.
#[test]
fn a_drag_on_a_path_moves_it_and_shift_drag_draws_a_band() {
    let mut s = scene();
    let mut rig = Rig::new(&mut s.ui);
    rig.drag(
        &mut s.ui,
        screen((380.0, 220.0)),
        screen((400.0, 240.0)),
        NONE,
    );
    assert!(
        moved(&s.ui, s.rect),
        "a plain drag on the rectangle moves it"
    );
    s.ui.undo();
    assert!(!moved(&s.ui, s.rect));

    // Nothing selected; the band from inside the rectangle down over the line picks both (a
    // Shift-click toggle would have picked the rectangle alone).
    s.ui.deselect_layers();
    rig.drag(
        &mut s.ui,
        screen((380.0, 220.0)),
        screen((200.0, 360.0)),
        egui::Modifiers::SHIFT,
    );
    assert!(!moved(&s.ui, s.rect), "Shift + drag moved nothing");
    assert!(
        s.ui.is_selected(s.rect) && s.ui.is_selected(s.line),
        "the band picked the rectangle and the line: {:?}",
        s.ui.selection()
    );
    assert!(!s.ui.is_selected(s.sketch));
}

/// Esc in another tool gives the Move tool back and keeps the selection; the next Esc
/// deselects the layers and the pixel selection. A pick with the Eyedropper tool too.
#[test]
fn esc_goes_back_to_move_first_and_deselects_everything_next() {
    let mut s = scene();
    let mut rig = Rig::new(&mut s.ui);
    s.ui.select_only(s.rect);
    s.ui.select_all();
    for tool in [Tool::Pen, Tool::Eyedropper, Tool::Shape, Tool::Node] {
        s.ui.tool = tool;
        rig.key(&mut s.ui, egui::Key::Escape, NONE);
        assert_eq!(
            s.ui.tool,
            Tool::Move,
            "Esc in {tool:?} gives the Move tool back"
        );
        assert_eq!(
            s.ui.selected,
            Some(s.rect),
            "the first Esc keeps the selection"
        );
        assert!(s.ui.doc.selection().is_some());
    }
    rig.key(&mut s.ui, egui::Key::Escape, NONE);
    assert!(
        s.ui.selection().is_empty(),
        "the next Esc deselects the layers"
    );
    assert!(s.ui.doc.selection().is_none(), "and the pixel selection");
}

/// Ctrl+D (and Edit > Deselect) deselects the layers and the pixel selection together in the
/// Vector persona; in the Pixel persona it drops the pixel selection and keeps the layer to
/// paint on, and the next Ctrl+D deselects the layer.
#[test]
fn ctrl_d_deselects_layers_and_pixels_together() {
    let mut s = scene();
    let mut rig = Rig::new(&mut s.ui);
    s.ui.select_only(s.rect);
    s.ui.select_all();
    rig.key(&mut s.ui, egui::Key::D, egui::Modifiers::COMMAND);
    assert!(s.ui.doc.selection().is_none());
    assert!(s.ui.selection().is_empty());

    s.ui.persona = Persona::Pixel;
    s.ui.select_only(s.sketch);
    s.ui.select_all();
    rig.key(&mut s.ui, egui::Key::D, egui::Modifiers::COMMAND);
    assert!(s.ui.doc.selection().is_none());
    assert_eq!(s.ui.selected, Some(s.sketch), "the layer to paint on stays");
    rig.key(&mut s.ui, egui::Key::D, egui::Modifiers::COMMAND);
    assert!(s.ui.selected.is_none());
}

/// Places a 200 x 100 picture at (20, 40) of the scene's page, with nothing selected.
fn with_picture(s: &mut Scene) -> LayerId {
    s.ui.place_image(
        "logo".into(),
        nvp_io::Rgba8Image {
            width: 200,
            height: 100,
            data: vec![200; 200 * 100 * 4],
            source_profile: None,
        },
    );
    let pic = s.ui.selected.expect("placed picture");
    s.ui.doc.layer_mut(pic).expect("layer").transform = Transform::translate(20.0, 40.0);
    s.ui.deselect_layers();
    remember(&s.ui);
    pic
}

/// A placed picture (tester report): in the Vector focus a click on it selects it, a drag on the
/// selected picture moves it (no band), and a drag on the page beside it still draws a band.
#[test]
fn a_placed_picture_can_be_picked_and_moved_in_the_vector_focus() {
    let mut s = scene();
    let pic = with_picture(&mut s);
    let mut rig = Rig::new(&mut s.ui);
    rig.click(&mut s.ui, screen((120.0, 90.0)), NONE);
    assert_eq!(
        s.ui.selected,
        Some(pic),
        "a click on the picture selects it"
    );
    assert!(s.ui.rubber.is_none());

    rig.drag(
        &mut s.ui,
        screen((120.0, 90.0)),
        screen((160.0, 110.0)),
        NONE,
    );
    assert!(moved(&s.ui, pic), "the drag moved the picture");
    assert!(s.ui.rubber.is_none(), "no band was drawn");

    // Selected by other means (the Layers panel), a drag inside it moves it too.
    remember(&s.ui);
    s.ui.deselect_layers();
    s.ui.select_only(pic);
    rig.drag(
        &mut s.ui,
        screen((170.0, 100.0)),
        screen((150.0, 90.0)),
        NONE,
    );
    assert!(moved(&s.ui, pic));

    // The painted sketch is still never grabbed.
    assert!(!moved(&s.ui, s.sketch));
}

/// A picture placed at the size of the page (identity transform) is still a picture: a click on
/// it picks it (nothing vector lies above it), a drag moves it. A sketch painted over the whole
/// page is not picked by a click, and moves only when it was selected on purpose.
#[test]
fn a_full_page_placed_picture_is_picked_and_a_full_page_sketch_is_not() {
    let mut s = scene();
    s.ui.place_image(
        "backdrop".into(),
        nvp_io::Rgba8Image {
            width: 600,
            height: 400,
            data: vec![180; 600 * 400 * 4],
            source_profile: None,
        },
    );
    let pic = s.ui.selected.expect("placed picture");
    assert!(s.ui.doc.layer(pic).unwrap().transform.is_identity());
    s.ui.deselect_layers();
    remember(&s.ui);
    let mut rig = Rig::new(&mut s.ui);
    rig.click(&mut s.ui, screen((100.0, 80.0)), NONE);
    assert_eq!(
        s.ui.selected,
        Some(pic),
        "a click on the placed picture picks it"
    );
    rig.drag(
        &mut s.ui,
        screen((100.0, 80.0)),
        screen((140.0, 100.0)),
        NONE,
    );
    assert!(moved(&s.ui, pic), "a plain drag moves the selected picture");
    assert!(s.ui.rubber.is_none());
    assert!(!moved(&s.ui, s.sketch));

    // Without the picture, the full-page sketch is not picked by a click ...
    let mut s = scene();
    let mut rig = Rig::new(&mut s.ui);
    rig.click(&mut s.ui, screen((100.0, 80.0)), NONE);
    assert!(s.ui.selection().is_empty(), "the sketch is not picked");
    // ... but selected on purpose (Layers panel), a drag inside it moves it.
    s.ui.select_only(s.sketch);
    rig.drag(
        &mut s.ui,
        screen((100.0, 80.0)),
        screen((140.0, 100.0)),
        NONE,
    );
    assert!(moved(&s.ui, s.sketch), "a selected sketch is dragged");
}

/// Scaling a picture by a handle snaps the handle to the canvas edges and middle lines (4.26):
/// a side handle dragged near the page's middle line lands on it, and a corner near the right
/// edge puts the picture's right edge exactly on the page edge.
#[test]
fn scaling_a_picture_by_a_handle_snaps_to_the_page() {
    let mut s = scene();
    let pic = with_picture(&mut s);
    s.ui.select_only(pic);
    let mut rig = Rig::new(&mut s.ui);
    // The right side handle (220, 90) dragged to x = 297: the middle line is at 300.
    rig.drag(
        &mut s.ui,
        screen((220.0, 90.0)),
        screen((297.0, 90.0)),
        NONE,
    );
    let b = s.ui.doc.canvas_bounds(pic).expect("bounds");
    assert!(
        (b.x1 - 300.0).abs() < 0.01,
        "the right edge snapped to the middle line: {}",
        b.x1
    );

    // A corner (now at (300, 140)) dragged to (598, ..): the page edge is at 600.
    rig.drag(
        &mut s.ui,
        screen((300.0, 140.0)),
        screen((598.0, 100.0)),
        NONE,
    );
    let b = s.ui.doc.canvas_bounds(pic).expect("bounds");
    assert!(
        (b.x1 - 600.0).abs() < 0.01,
        "the corner went to the page edge: {}",
        b.x1
    );
}

/// Alt skips the snapping of a handle, as for a move.
#[test]
fn alt_skips_snapping_when_scaling() {
    let mut s = scene();
    let pic = with_picture(&mut s);
    s.ui.select_only(pic);
    let mut rig = Rig::new(&mut s.ui);
    let alt = egui::Modifiers {
        alt: true,
        ..Default::default()
    };
    rig.drag(&mut s.ui, screen((220.0, 90.0)), screen((297.0, 90.0)), alt);
    let b = s.ui.doc.canvas_bounds(pic).expect("bounds");
    assert!((b.x1 - 300.0).abs() > 0.5, "not snapped: {}", b.x1);
}
