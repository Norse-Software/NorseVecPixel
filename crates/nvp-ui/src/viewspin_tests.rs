//! Turning the view by hand (R or Shift+Space held while dragging), the angle in the status
//! bar, drawing in a turned view, and the snapping button of the options bar with its shortcut
//! and Alt with the Node tool. Every test drives whole egui frames through `app::shortcuts` and
//! `canvas::show` (as the program does each frame), so the keys, the drag and what the tools
//! see are the ones a person gets.

use nvp_core::{LayerId, LayerKind};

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

fn pixel_layer(ui: &mut Ui) -> LayerId {
    ui.add_layer(LayerKind::Pixel);
    ui.history = nvp_core::History::new();
    ui.selected.expect("the new layer is selected")
}

/// The middle of the canvas widget (the pivot of the turn and the page centre at pan 0).
const MIDDLE: egui::Pos2 = egui::pos2(500.0, 450.0);

struct Driver {
    ctx: egui::Context,
    time: f64,
    mods: egui::Modifiers,
}

impl Driver {
    fn new() -> Self {
        Self {
            ctx: egui::Context::default(),
            time: 1.0,
            mods: egui::Modifiers::NONE,
        }
    }

    /// One frame of the program: the shortcuts, then the canvas.
    fn frame(&mut self, ui: &mut Ui, events: Vec<egui::Event>) {
        self.time += 0.03;
        let mut events = events;
        events.insert(0, egui::Event::ModifiersChanged(self.mods));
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

    fn key(&self, key: egui::Key, pressed: bool) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers: self.mods,
        }
    }

    fn button(&self, p: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos: p,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: self.mods,
        }
    }

    /// Press at `from`, move through `path`, release at its end.
    fn drag(&mut self, ui: &mut Ui, from: egui::Pos2, path: &[egui::Pos2]) {
        self.frame(ui, vec![egui::Event::PointerMoved(from)]);
        self.frame(ui, vec![]);
        let press = self.button(from, true);
        self.frame(ui, vec![press]);
        for &p in path {
            self.frame(ui, vec![egui::Event::PointerMoved(p)]);
        }
        let end = *path.last().unwrap_or(&from);
        let release = self.button(end, false);
        self.frame(ui, vec![release]);
        self.frame(ui, vec![]);
    }

    /// Holds `key` (a key press with a repeat in between), drags round the middle from `a0` to
    /// `a1` degrees, lets go of the mouse, then of the key.
    fn spin_with(&mut self, ui: &mut Ui, key: egui::Key, a0: f32, a1: f32) {
        let down = self.key(key, true);
        self.frame(ui, vec![down]);
        let repeat = egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: true,
            modifiers: self.mods,
        };
        self.frame(ui, vec![repeat]);
        let path = arc(MIDDLE, 200.0, a0, a1, 12);
        self.drag(ui, at_angle(MIDDLE, 200.0, a0), &path);
        let up = self.key(key, false);
        self.frame(ui, vec![up]);
        self.frame(ui, vec![]);
    }
}

fn at_angle(c: egui::Pos2, r: f32, deg: f32) -> egui::Pos2 {
    let a = deg.to_radians();
    c + egui::vec2(a.cos(), a.sin()) * r
}

/// Screen points on a circle about `c` from `a0` to `a1` degrees (clockwise on screen).
fn arc(c: egui::Pos2, r: f32, a0: f32, a1: f32, steps: usize) -> Vec<egui::Pos2> {
    (1..=steps)
        .map(|i| at_angle(c, r, a0 + (a1 - a0) * i as f32 / steps as f32))
        .collect()
}

/// The view's rotation as -180 < a <= 180 degrees.
fn degrees(ui: &Ui) -> f32 {
    let d = ui.view.rotation_degrees().rem_euclid(360.0);
    if d > 180.0 { d - 360.0 } else { d }
}

/// A shape point on the canvas (the layer transform after the picture origin).
fn to_canvas(ui: &Ui, id: LayerId, p: (f32, f32)) -> (f32, f32) {
    let o = ui.doc.vector(id).expect("shape").origin;
    ui.doc
        .effective_transform(id)
        .apply((p.0 - o.0 as f32, p.1 - o.1 as f32))
}

fn layer_is_empty(ui: &Ui, id: LayerId) -> bool {
    let img = ui.doc.pixels(id).expect("pixels");
    (0..img.height()).all(|y| (0..img.width()).all(|x| img.pixel(x, y)[3] == 0))
}

#[test]
fn holding_r_and_dragging_turns_the_view_and_the_brush_paints_nothing() {
    let mut ui = fresh();
    let id = pixel_layer(&mut ui);
    ui.tool = Tool::Brush;
    let mut d = Driver::new();
    d.spin_with(&mut ui, egui::Key::R, -20.0, 22.0);
    assert!(
        (degrees(&ui) - 42.0).abs() < 0.5,
        "the view follows the pointer round: {}",
        degrees(&ui)
    );
    assert!(
        layer_is_empty(&ui, id),
        "nothing was painted during the turn"
    );
    assert_eq!(ui.history.labels().count(), 0, "no undo step");
    assert_eq!(
        ui.tool,
        Tool::Brush,
        "the active tool stays (a turn is no tool pick)"
    );
    assert!(ui.view_spin.is_none(), "the gesture ends with the key");
    // The next drag paints again.
    d.drag(&mut ui, MIDDLE, &[MIDDLE + egui::vec2(30.0, 0.0)]);
    assert!(
        !layer_is_empty(&ui, id),
        "the brush paints once the key is let go"
    );
}

#[test]
fn the_turn_is_about_the_middle_of_the_canvas() {
    let mut ui = fresh();
    pixel_layer(&mut ui);
    ui.tool = Tool::Brush;
    ui.view.pan = egui::vec2(100.0, 0.0);
    let mut d = Driver::new();
    d.spin_with(&mut ui, egui::Key::R, 0.0, 90.0);
    assert!((degrees(&ui) - 90.0).abs() < 0.5);
    // The page centre went round the middle with the view: (100, 0) -> (0, 100).
    assert!(
        (ui.view.pan - egui::vec2(0.0, 100.0)).length() < 1.0,
        "pan {:?}",
        ui.view.pan
    );
}

#[test]
fn a_short_press_of_r_still_picks_quick_selection_when_it_is_let_go() {
    let mut ui = fresh();
    pixel_layer(&mut ui);
    ui.tool = Tool::Brush;
    let mut d = Driver::new();
    let down = d.key(egui::Key::R, true);
    d.frame(&mut ui, vec![down]);
    assert_eq!(
        ui.tool,
        Tool::Brush,
        "the tool waits for the key to be let go"
    );
    let up = d.key(egui::Key::R, false);
    d.frame(&mut ui, vec![up]);
    assert_eq!(ui.tool, Tool::QuickSelect, "a short press picks the tool");
    assert!(degrees(&ui).abs() < 1e-3, "and does not turn the view");
}

#[test]
fn shift_turns_in_fifteen_degree_steps() {
    let mut ui = fresh();
    pixel_layer(&mut ui);
    ui.tool = Tool::Brush;
    let mut d = Driver::new();
    d.mods = egui::Modifiers::SHIFT;
    d.spin_with(&mut ui, egui::Key::R, 0.0, 40.0);
    assert!(
        (degrees(&ui) - 45.0).abs() < 1e-3,
        "40 degrees snaps to 45: {}",
        degrees(&ui)
    );
}

#[test]
fn shift_space_turns_the_view_smoothly_too() {
    let mut ui = fresh();
    let id = pixel_layer(&mut ui);
    ui.tool = Tool::Pencil;
    let mut d = Driver::new();
    d.mods = egui::Modifiers::SHIFT;
    d.spin_with(&mut ui, egui::Key::Space, 10.0, 47.0);
    assert!(
        (degrees(&ui) - 37.0).abs() < 0.5,
        "no snapping with Shift+Space: {}",
        degrees(&ui)
    );
    assert!(layer_is_empty(&ui, id));
    assert_eq!(ui.history.labels().count(), 0, "the Pencil made no shape");
    assert_eq!(ui.tool, Tool::Pencil);
}

#[test]
fn a_pen_trail_during_the_turn_never_becomes_dabs() {
    let mut ui = fresh();
    let id = pixel_layer(&mut ui);
    ui.tool = Tool::Brush;
    let mut d = Driver::new();
    let down = d.key(egui::Key::R, true);
    d.frame(&mut ui, vec![down]);
    // A pen near and down, with a trail of points, while the key is held.
    let start = at_angle(MIDDLE, 200.0, 0.0);
    d.frame(&mut ui, vec![egui::Event::PointerMoved(start)]);
    let press = d.button(start, true);
    d.frame(&mut ui, vec![press]);
    for p in arc(MIDDLE, 200.0, 0.0, 30.0, 6) {
        ui.stylus.near = true;
        ui.stylus.down = true;
        ui.stylus.trail = vec![crate::tablet::PenPoint {
            pos: p,
            pressure: 1.0,
            down: true,
            tilt: (0.0, 0.0),
        }];
        d.frame(&mut ui, vec![egui::Event::PointerMoved(p)]);
    }
    ui.stylus.down = false;
    ui.stylus.trail.clear();
    let release = d.button(at_angle(MIDDLE, 200.0, 30.0), false);
    d.frame(&mut ui, vec![release]);
    let up = d.key(egui::Key::R, false);
    d.frame(&mut ui, vec![up]);
    d.frame(&mut ui, vec![]);
    ui.stylus.near = false;
    assert!((degrees(&ui) - 30.0).abs() < 0.5, "{}", degrees(&ui));
    assert!(layer_is_empty(&ui, id), "no dab from the pen trail");
}

#[test]
fn the_brush_paints_under_the_pointer_in_a_turned_view() {
    for turn in [30.0f32, 90.0, 217.0] {
        let mut ui = fresh();
        let id = pixel_layer(&mut ui);
        ui.tool = Tool::Brush;
        ui.view.rotation = turn.to_radians();
        let mut d = Driver::new();
        let from = egui::pos2(420.0, 380.0);
        let to = egui::pos2(470.0, 420.0);
        let path: Vec<egui::Pos2> = (1..=10).map(|i| from.lerp(to, i as f32 / 10.0)).collect();
        d.drag(&mut ui, from, &path);
        let xf = crate::canvas::Xf {
            center: MIDDLE,
            zoom: 1.0,
            rotation: ui.view.rotation,
            doc_size: (600.0, 400.0),
        };
        for t in [0.3, 0.6, 1.0] {
            let (x, y) = xf.to_doc(from.lerp(to, t));
            let px = ui.doc.pixels(id).unwrap().pixel(x as u32, y as u32);
            assert!(
                px[3] > 200,
                "turn {turn}: painted under the pointer at {x},{y}"
            );
        }
        // And not where the unturned view would have put it.
        let (x, y) = (to.x - 200.0, to.y - 250.0);
        let px = ui.doc.pixels(id).unwrap().pixel(x as u32, y as u32);
        assert_eq!(px[3], 0, "turn {turn}: nothing at the unturned place");
    }
}

#[test]
fn the_pen_tool_puts_points_under_the_pointer_in_a_turned_view() {
    let mut ui = fresh();
    ui.tool = Tool::Pen;
    ui.settings.aids.snap.on = false;
    ui.view.rotation = 50f32.to_radians();
    let mut d = Driver::new();
    let clicks = [
        egui::pos2(400.0, 400.0),
        egui::pos2(560.0, 380.0),
        egui::pos2(520.0, 520.0),
    ];
    for p in clicks {
        d.frame(&mut ui, vec![egui::Event::PointerMoved(p)]);
        d.frame(&mut ui, vec![]);
        let press = d.button(p, true);
        d.frame(&mut ui, vec![press]);
        let release = d.button(p, false);
        d.frame(&mut ui, vec![release]);
    }
    let enter = d.key(egui::Key::Enter, true);
    d.frame(&mut ui, vec![enter]);
    d.frame(&mut ui, vec![]);
    let id = ui.selected.expect("the pen made a shape");
    let xf = crate::canvas::Xf {
        center: MIDDLE,
        zoom: 1.0,
        rotation: ui.view.rotation,
        doc_size: (600.0, 400.0),
    };
    let data = ui.doc.vector(id).expect("a shape").clone();
    let nodes: Vec<(f32, f32)> = data.paths[0]
        .nodes
        .iter()
        .map(|n| to_canvas(&ui, id, (n.x, n.y)))
        .collect();
    assert_eq!(nodes.len(), 3);
    for (n, p) in nodes.iter().zip(clicks) {
        let want = xf.to_doc(p);
        assert!(
            (n.0 - want.0).abs() < 0.6 && (n.1 - want.1).abs() < 0.6,
            "node {n:?} under the click {want:?}"
        );
    }
}

/// One frame of the status bar alone, AccessKit on; returns its AccessKit update.
fn status_frame(
    ctx: &egui::Context,
    ui: &mut Ui,
    events: Vec<egui::Event>,
) -> Option<egui::accesskit::TreeUpdate> {
    ctx.enable_accesskit();
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1400.0, 40.0),
        )),
        events,
        ..Default::default()
    };
    let mut out = ctx.run_ui(raw, |u| {
        egui::CentralPanel::default().show(u, |u| crate::menus::status_bar(u, ui));
    });
    out.textures_delta.clear();
    out.platform_output.accesskit_update
}

fn rect_of(update: &egui::accesskit::TreeUpdate, name: &str) -> Option<egui::Rect> {
    update.nodes.iter().find_map(|(_, node)| {
        (node.label() == Some(name)).then(|| {
            let b = node.bounds().expect("bounds");
            egui::Rect::from_min_max(
                egui::pos2(b.x0 as f32, b.y0 as f32),
                egui::pos2(b.x1 as f32, b.y1 as f32),
            )
        })
    })
}

#[test]
fn the_angle_in_the_status_bar_turns_the_view_back_to_zero_when_clicked() {
    assert_eq!(crate::viewspin::angle_label(42f32.to_radians()), "42°");
    assert_eq!(crate::viewspin::angle_label(318f32.to_radians()), "-42°");
    assert_eq!(crate::viewspin::angle_label(180f32.to_radians()), "180°");
    let mut ui = fresh();
    let ctx = egui::Context::default();
    let name = "Canvas rotation, click to reset";
    status_frame(&ctx, &mut ui, vec![]);
    let update = status_frame(&ctx, &mut ui, vec![]).expect("accesskit");
    assert!(
        rect_of(&update, name).is_none(),
        "no angle while the view is upright"
    );
    ui.view.rotation = 42f32.to_radians();
    status_frame(&ctx, &mut ui, vec![]);
    let update = status_frame(&ctx, &mut ui, vec![]).expect("accesskit");
    let c = rect_of(&update, name)
        .expect("the angle shows while the view is turned")
        .center();
    let b = |pressed| egui::Event::PointerButton {
        pos: c,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    status_frame(&ctx, &mut ui, vec![egui::Event::PointerMoved(c)]);
    status_frame(&ctx, &mut ui, vec![b(true)]);
    status_frame(&ctx, &mut ui, vec![b(false)]);
    assert_eq!(
        ui.view.pending,
        Some(crate::canvas::ViewCmd::ResetRotation),
        "a click asks for the view to be turned back"
    );
}

#[test]
fn reset_canvas_rotation_is_a_shortcut_of_its_own() {
    use crate::keymap::{Action, Shortcut};
    assert_eq!(Action::ResetRotation.label(), "Reset Canvas Rotation");
    let mut ui = fresh();
    ui.view.rotation = 1.0;
    let mut d = Driver::new();
    d.mods = egui::Modifiers::COMMAND;
    let up = d.key(egui::Key::ArrowUp, true);
    d.frame(&mut ui, vec![up]);
    d.frame(&mut ui, vec![]);
    assert_eq!(ui.view.rotation, 0.0);
    // Rebindable like every action.
    ui.keymap
        .set(Action::ResetRotation, Some(Shortcut::key(egui::Key::F9)));
    ui.view.rotation = 1.0;
    d.mods = egui::Modifiers::NONE;
    let f9 = d.key(egui::Key::F9, true);
    d.frame(&mut ui, vec![f9]);
    d.frame(&mut ui, vec![]);
    assert_eq!(ui.view.rotation, 0.0);
}

// ---- The snapping button ----

/// One frame of the options bar alone.
fn bar_frame(ctx: &egui::Context, ui: &mut Ui, events: Vec<egui::Event>) {
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1600.0, 60.0),
        )),
        events,
        ..Default::default()
    };
    let mut out = ctx.run_ui(raw, |u| {
        egui::CentralPanel::default().show(u, |u| {
            crate::menus::options_bar(u, ui);
        });
    });
    out.textures_delta.clear();
}

/// The AccessKit node called `name` of the options bar: its rectangle and whether it is
/// toggled on.
fn bar_node(ctx: &egui::Context, ui: &mut Ui, name: &str) -> Option<(egui::Rect, Option<bool>)> {
    ctx.enable_accesskit();
    bar_frame(ctx, ui, vec![]);
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1600.0, 60.0),
        )),
        ..Default::default()
    };
    let mut out = ctx.run_ui(raw, |u| {
        egui::CentralPanel::default().show(u, |u| {
            crate::menus::options_bar(u, ui);
        });
    });
    out.textures_delta.clear();
    let update = out.platform_output.accesskit_update?;
    update.nodes.into_iter().find_map(|(_, node)| {
        (node.label() == Some(name)).then(|| {
            let b = node.bounds().expect("bounds");
            (
                egui::Rect::from_min_max(
                    egui::pos2(b.x0 as f32, b.y0 as f32),
                    egui::pos2(b.x1 as f32, b.y1 as f32),
                ),
                node.toggled().map(|t| t == egui::accesskit::Toggled::True),
            )
        })
    })
}

fn click(ctx: &egui::Context, ui: &mut Ui, at: egui::Pos2) {
    bar_frame(ctx, ui, vec![egui::Event::PointerMoved(at)]);
    let b = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    bar_frame(ctx, ui, vec![b(true)]);
    bar_frame(ctx, ui, vec![b(false)]);
    bar_frame(ctx, ui, vec![]);
}

#[test]
fn the_magnet_button_turns_snapping_off_and_on_in_one_click_in_every_editing_persona() {
    for (persona, tool) in [
        (crate::Persona::Vector, Tool::Node),
        (crate::Persona::Pixel, Tool::Brush),
        (crate::Persona::Layout, Tool::TextFrame),
    ] {
        let mut ui = fresh();
        ui.persona = persona;
        ui.tool = tool;
        let ctx = egui::Context::default();
        let (rect, on) = bar_node(&ctx, &mut ui, "Snapping")
            .unwrap_or_else(|| panic!("{persona:?}: the magnet button is in the options bar"));
        assert_eq!(on, Some(true), "{persona:?}: lit while snapping is on");
        click(&ctx, &mut ui, rect.center());
        assert!(
            !ui.settings.aids.snap.on,
            "{persona:?}: one click turns it off"
        );
        let (_, on) = bar_node(&ctx, &mut ui, "Snapping").expect("button");
        assert_eq!(on, Some(false), "{persona:?}: not lit while off");
        click(&ctx, &mut ui, rect.center());
        assert!(ui.settings.aids.snap.on, "{persona:?}: and on again");
    }
    let mut ui = fresh();
    ui.persona = crate::Persona::Pixel;
    ui.tool = Tool::Slice;
    let ctx = egui::Context::default();
    assert!(
        bar_node(&ctx, &mut ui, "Snapping").is_some(),
        "the Slice tool lives in an editing persona and keeps the magnet"
    );
}

#[test]
fn the_magnet_tooltip_says_the_state_and_the_shortcut() {
    let mut ui = fresh();
    let tip = crate::snapbutton::tooltip(&ui);
    assert!(tip.starts_with("Snapping: On (Ctrl+Shift+;)"), "{tip}");
    ui.settings.aids.snap.on = false;
    assert!(crate::snapbutton::tooltip(&ui).starts_with("Snapping: Off"));
}

#[test]
fn the_arrow_opens_the_kinds_of_snapping() {
    let mut ui = fresh();
    ui.persona = crate::Persona::Vector;
    ui.tool = Tool::Node;
    let ctx = egui::Context::default();
    let (arrow, _) = bar_node(&ctx, &mut ui, "What snapping snaps to").expect("the arrow");
    click(&ctx, &mut ui, arrow.center());
    let (pixels, on) = bar_node(&ctx, &mut ui, "To whole pixels").expect("the menu is open");
    assert_eq!(on, Some(false));
    click(&ctx, &mut ui, pixels.center());
    assert!(ui.settings.aids.snap.pixels, "a tick there turns it on");
}

#[test]
fn ctrl_shift_semicolon_toggles_snapping() {
    let mut ui = fresh();
    let mut d = Driver::new();
    d.mods = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
    let k = d.key(egui::Key::Semicolon, true);
    d.frame(&mut ui, vec![k]);
    assert!(!ui.settings.aids.snap.on);
    let guides = ui.settings.aids.guides;
    let k = d.key(egui::Key::Semicolon, true);
    d.frame(&mut ui, vec![k]);
    assert!(ui.settings.aids.snap.on);
    assert_eq!(
        ui.settings.aids.guides, guides,
        "Ctrl+; (guides) is not touched"
    );
}

#[test]
fn alt_skips_snapping_while_a_node_is_dragged() {
    for (alt, want_x) in [(false, 210.0), (true, 207.0)] {
        let mut ui = fresh();
        ui.persona = crate::Persona::Vector;
        ui.add_shape(
            "box",
            vec![nvp_vector::rectangle(100.0, 100.0, 200.0, 160.0)],
        );
        let id = ui.selected.expect("shape");
        ui.add_guide(false, 210.0);
        ui.tool = Tool::Node;
        let mut d = Driver::new();
        let from = egui::pos2(200.0 + 200.0, 100.0 + 250.0);
        d.mods = if alt {
            egui::Modifiers::ALT
        } else {
            egui::Modifiers::NONE
        };
        d.drag(
            &mut ui,
            from,
            &[from + egui::vec2(4.0, 20.0), from + egui::vec2(7.0, 40.0)],
        );
        let data = ui.doc.vector(id).expect("shape");
        let all: Vec<(f32, f32)> = data.paths[0]
            .nodes
            .iter()
            .map(|n| to_canvas(&ui, id, (n.x, n.y)))
            .collect();
        let moved = all
            .iter()
            .copied()
            .find(|p| (p.1 - 140.0).abs() < 0.6)
            .unwrap_or_else(|| panic!("alt {alt}: the node moved down to 140: {all:?}"));
        assert!(
            (moved.0 - want_x).abs() < 0.6,
            "alt {alt}: node at x {} (want {want_x})",
            moved.0
        );
    }
}
