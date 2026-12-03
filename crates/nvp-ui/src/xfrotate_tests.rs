//! Turning layers on the canvas with the mouse: the rotation knob above the top side and the
//! turn zone just outside a corner, in the Move tool and in Free Transform. Each test drives
//! whole egui frames through `canvas::show`, so hit-testing, the drag, snapping, the turn
//! cursor and the undo step are the ones a person gets.

use nvp_core::{LayerId, Rect};

use crate::app::Ui;
use crate::persona::Tool;
use crate::xfbox;

/// An empty 600 x 400 document at `zoom`, page in the middle of a 1000 x 900 window.
fn fresh(zoom: f32) -> Ui {
    let mut ui = Ui::new();
    ui.doc = nvp_core::Document::new(600, 400, 72.0);
    ui.history = nvp_core::History::new();
    ui.saved_revision = ui.doc.revision();
    ui.view.zoom = zoom;
    ui.view.pan = egui::Vec2::ZERO;
    ui.view.pending = None;
    ui.tool = Tool::Move;
    ui
}

/// A rectangle shape layer from (x0, y0) to (x1, y1); it becomes the selection.
fn rect_layer(ui: &mut Ui, x0: f32, y0: f32, x1: f32, y1: f32) -> LayerId {
    ui.add_shape("box", vec![nvp_vector::rectangle(x0, y0, x1, y1)]);
    ui.selected.expect("the new shape is selected")
}

struct Driver {
    ctx: egui::Context,
    time: f64,
    zoom: f32,
    mods: egui::Modifiers,
}

impl Driver {
    fn new(zoom: f32) -> Self {
        Self {
            ctx: egui::Context::default(),
            time: 1.0,
            zoom,
            mods: egui::Modifiers::NONE,
        }
    }

    /// Canvas point -> screen point (the page centre (300, 200) sits at (500, 450)).
    fn screen(&self, p: (f32, f32)) -> egui::Pos2 {
        egui::pos2(
            (p.0 - 300.0) * self.zoom + 500.0,
            (p.1 - 200.0) * self.zoom + 450.0,
        )
    }

    /// One frame; returns the cursor the frame asked for.
    fn frame(&mut self, ui: &mut Ui, events: Vec<egui::Event>) -> egui::CursorIcon {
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
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(u, |u| crate::canvas::show(u, ui));
        });
        out.textures_delta.clear();
        out.platform_output.cursor_icon
    }

    fn button(&self, p: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos: p,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: self.mods,
        }
    }

    /// Moves the pointer to `at`; returns the cursor of the frame after (egui knows what lies
    /// under the pointer from the frame before).
    fn hover(&mut self, ui: &mut Ui, at: egui::Pos2) -> egui::CursorIcon {
        self.frame(ui, vec![egui::Event::PointerMoved(at)]);
        self.frame(ui, vec![])
    }

    /// Press at `from`, move through `path`, release at the end of it.
    fn drag(&mut self, ui: &mut Ui, from: egui::Pos2, path: &[egui::Pos2]) {
        self.hover(ui, from);
        let press = self.button(from, true);
        self.frame(ui, vec![press]);
        for &p in path {
            self.hover(ui, p);
        }
        let end = *path.last().unwrap_or(&from);
        let release = self.button(end, false);
        self.frame(ui, vec![release]);
        self.frame(ui, vec![]);
    }
}

/// Screen points on a circle about `centre` from angle `a0` to `a1` (degrees, clockwise on
/// screen), `steps` of them after the start.
fn arc(centre: egui::Pos2, radius: f32, a0: f32, a1: f32, steps: usize) -> Vec<egui::Pos2> {
    (1..=steps)
        .map(|i| {
            let a = (a0 + (a1 - a0) * i as f32 / steps as f32).to_radians();
            centre + egui::vec2(a.cos(), a.sin()) * radius
        })
        .collect()
}

fn bounds(ui: &Ui, id: LayerId) -> Rect {
    ui.canvas_bounds(id).expect("bounds")
}

fn near(a: f32, b: f32, tol: f32) -> bool {
    (a - b).abs() <= tol
}

/// The screen corners of the Move tool's frame of the selected layer.
fn frame_corners(ui: &mut Ui, d: &Driver) -> [egui::Pos2; 4] {
    let f = crate::mover::frame(ui).expect("frame");
    f.corners.map(|c| d.screen(c))
}

#[test]
fn dragging_the_knob_turns_a_layer_about_its_middle_in_one_undo_step() {
    for zoom in [1.0, 2.5] {
        let mut ui = fresh(zoom);
        let id = rect_layer(&mut ui, 100.0, 100.0, 200.0, 160.0);
        let steps = ui.history.labels().count();
        let mut d = Driver::new(zoom);
        let c = frame_corners(&mut ui, &d);
        let (_, knob) = xfbox::knob(c);
        let middle = d.screen((150.0, 130.0));
        let radius = knob.distance(middle);
        // From straight up (-90 degrees) to the right (0): a quarter turn clockwise.
        let path = arc(middle, radius, -90.0, 0.0, 6);
        d.hover(&mut ui, knob);
        let press = d.button(knob, true);
        d.frame(&mut ui, vec![press]);
        for &p in &path {
            d.hover(&mut ui, p);
        }
        let hint = ui.rotate_hint.expect("the angle shows while turning");
        let angle = hint.angle.expect("an angle");
        assert!(near(angle, 90.0, 0.5), "zoom {zoom}: {angle}");
        let release = d.button(*path.last().expect("path"), false);
        d.frame(&mut ui, vec![release]);
        d.frame(&mut ui, vec![]);

        assert_eq!(
            ui.history.labels().count(),
            steps + 1,
            "zoom {zoom}: one undo step for the whole turn"
        );
        let b = bounds(&ui, id);
        assert!(
            near(b.width(), 60.0, 1.5) && near(b.height(), 100.0, 1.5),
            "zoom {zoom}: turned a quarter: {b:?}"
        );
        assert!(near(b.center().0, 150.0, 1.0) && near(b.center().1, 130.0, 1.0));
        ui.undo();
        let b = bounds(&ui, id);
        assert!(near(b.width(), 100.0, 1.0) && near(b.height(), 60.0, 1.0));
    }
}

#[test]
fn the_top_middle_square_still_scales_and_does_not_turn() {
    let mut ui = fresh(1.0);
    let id = rect_layer(&mut ui, 100.0, 100.0, 200.0, 160.0);
    let mut d = Driver::new(1.0);
    let top = d.screen((150.0, 100.0));
    assert_ne!(d.hover(&mut ui, top), egui::CursorIcon::None);
    assert!(ui.rotate_hint.is_none(), "no turn cursor on the square");
    d.drag(
        &mut ui,
        top,
        &[top - egui::vec2(0.0, 10.0), top - egui::vec2(0.0, 40.0)],
    );
    let b = bounds(&ui, id);
    assert!(near(b.width(), 100.0, 1.0), "{b:?}");
    assert!(
        near(b.height(), 100.0, 1.5) && near(b.y0, 60.0, 1.5),
        "{b:?}"
    );
}

#[test]
fn the_turn_cursor_shows_on_the_knob_and_just_outside_a_corner() {
    let mut ui = fresh(1.0);
    rect_layer(&mut ui, 100.0, 100.0, 200.0, 160.0);
    let mut d = Driver::new(1.0);
    let c = frame_corners(&mut ui, &d);
    let (_, knob) = xfbox::knob(c);
    assert_eq!(d.hover(&mut ui, knob), egui::CursorIcon::None);
    let hint = ui.rotate_hint.expect("turn cursor on the knob");
    assert_eq!(hint.angle, None, "no angle before a turn");
    // A few points outside the bottom-right corner, past its handle.
    let corner = c[2] + egui::vec2(12.0, 12.0);
    assert_eq!(d.hover(&mut ui, corner), egui::CursorIcon::None);
    let hint = ui.rotate_hint.expect("turn cursor outside a corner");
    assert!(
        hint.out.x > 0.0 && hint.out.y > 0.0,
        "bulges away: {hint:?}"
    );
    // On the corner square itself, inside the box and far away: the normal cursor.
    for at in [c[2], d.screen((150.0, 130.0)), d.screen((400.0, 350.0))] {
        assert_ne!(d.hover(&mut ui, at), egui::CursorIcon::None);
        assert!(ui.rotate_hint.is_none(), "{at:?}");
    }
}

#[test]
fn a_press_just_outside_a_corner_turns_too() {
    let mut ui = fresh(1.0);
    let id = rect_layer(&mut ui, 100.0, 100.0, 200.0, 160.0);
    let steps = ui.history.labels().count();
    let mut d = Driver::new(1.0);
    let c = frame_corners(&mut ui, &d);
    let middle = d.screen((150.0, 130.0));
    let start = c[2] + (c[2] - middle).normalized() * 14.0;
    let v = start - middle;
    let a0 = v.y.atan2(v.x).to_degrees();
    d.drag(&mut ui, start, &arc(middle, v.length(), a0, a0 + 90.0, 6));
    assert_eq!(ui.history.labels().count(), steps + 1);
    let b = bounds(&ui, id);
    assert!(
        near(b.width(), 60.0, 1.5) && near(b.height(), 100.0, 1.5),
        "{b:?}"
    );
}

#[test]
fn shift_snaps_the_angle_to_15_and_shift_ctrl_to_45_degrees() {
    for (mods, want) in [
        (egui::Modifiers::NONE, 37.0),
        (egui::Modifiers::SHIFT, 30.0),
        (egui::Modifiers::SHIFT | egui::Modifiers::COMMAND, 45.0),
    ] {
        let mut ui = fresh(1.0);
        rect_layer(&mut ui, 100.0, 100.0, 200.0, 160.0);
        let steps = ui.history.labels().count();
        let mut d = Driver::new(1.0);
        let (_, knob) = xfbox::knob(frame_corners(&mut ui, &d));
        let middle = d.screen((150.0, 130.0));
        // The keys are held from before the press: on the knob Shift/Ctrl do not change the
        // selection.
        d.mods = mods;
        d.hover(&mut ui, knob);
        let press = d.button(knob, true);
        d.frame(&mut ui, vec![press]);
        let path = arc(middle, knob.distance(middle), -90.0, -90.0 + 37.0, 4);
        for &p in &path {
            d.hover(&mut ui, p);
        }
        let angle = ui.rotate_hint.and_then(|h| h.angle).expect("angle");
        assert!(near(angle, want, 0.3), "{mods:?}: {angle} want {want}");
        let release = d.button(*path.last().expect("path"), false);
        d.frame(&mut ui, vec![release]);
        d.mods = egui::Modifiers::NONE;
        d.frame(&mut ui, vec![]);
        assert_eq!(ui.history.labels().count(), steps + 1, "{mods:?}");
        assert_eq!(
            ui.selection().len(),
            1,
            "{mods:?}: the selection is unchanged"
        );
    }
}

#[test]
fn the_knob_of_several_selected_layers_turns_them_together_in_one_step() {
    let mut ui = fresh(1.0);
    let a = rect_layer(&mut ui, 100.0, 100.0, 140.0, 140.0);
    let b = rect_layer(&mut ui, 160.0, 100.0, 200.0, 140.0);
    ui.select_layers(&[a, b], false);
    let steps = ui.history.labels().count();
    let mut d = Driver::new(1.0);
    // The box around both: (100, 100) - (200, 140), knob above (150, 100).
    let (rect, m) = crate::freexf::selection_frame(&mut ui).expect("box");
    let c = xfbox::corners(rect, m).map(|p| d.screen(p));
    let (_, knob) = xfbox::knob(c);
    assert_eq!(d.hover(&mut ui, knob), egui::CursorIcon::None);
    let middle = d.screen((150.0, 120.0));
    d.drag(
        &mut ui,
        knob,
        &arc(middle, knob.distance(middle), -90.0, 0.0, 6),
    );
    assert!(
        ui.free_xf.is_none(),
        "the implicit session ended with the drag"
    );
    assert_eq!(ui.history.labels().count(), steps + 1, "one undo step");
    // A quarter turn about (150, 120): a sits above b now.
    let (ba, bb) = (bounds(&ui, a), bounds(&ui, b));
    assert!(near(ba.center().0, 150.0, 1.5), "{ba:?}");
    assert!(near(bb.center().0, 150.0, 1.5), "{bb:?}");
    assert!(ba.center().1 < bb.center().1, "{ba:?} {bb:?}");
    ui.undo();
    assert!(near(bounds(&ui, a).center().0, 120.0, 1.0));
    assert!(near(bounds(&ui, b).center().0, 180.0, 1.0));
}

#[test]
fn free_transform_turns_by_its_knob_and_the_knob_follows_the_turned_frame() {
    let mut ui = fresh(1.0);
    let id = rect_layer(&mut ui, 100.0, 100.0, 200.0, 160.0);
    let steps = ui.history.labels().count();
    ui.begin_free_transform(Some(crate::freexf::XfTarget::Layers(vec![id])))
        .expect("session");
    let mut d = Driver::new(1.0);
    let corners = |ui: &Ui, d: &Driver| {
        let fx = ui.free_xf.as_ref().expect("session");
        xfbox::corners(fx.rect, fx.matrix()).map(|p| d.screen(p))
    };
    let middle = d.screen((150.0, 130.0));
    let (_, knob) = xfbox::knob(corners(&ui, &d));
    assert_eq!(d.hover(&mut ui, knob), egui::CursorIcon::None);
    d.drag(
        &mut ui,
        knob,
        &arc(middle, knob.distance(middle), -90.0, 0.0, 6),
    );
    let rot = ui.free_xf.as_ref().expect("session runs on").parts().rot;
    assert!(near(rot, 90.0, 0.5), "{rot}");
    // The knob now sits to the right of the turned frame; turning it again adds up.
    let (_, knob) = xfbox::knob(corners(&ui, &d));
    assert!(
        knob.x > middle.x + 50.0 && near(knob.y, middle.y, 1.0),
        "{knob:?}"
    );
    d.hover(&mut ui, knob);
    let press = d.button(knob, true);
    d.frame(&mut ui, vec![press]);
    let path = arc(middle, knob.distance(middle), 0.0, 45.0, 5);
    for &p in &path {
        d.hover(&mut ui, p);
    }
    let angle = ui.rotate_hint.and_then(|h| h.angle).expect("angle");
    assert!(near(angle, 135.0, 0.5), "{angle}");
    let release = d.button(*path.last().expect("path"), false);
    d.frame(&mut ui, vec![release]);
    d.frame(&mut ui, vec![]);
    assert_eq!(
        ui.history.labels().count(),
        steps,
        "nothing recorded before the commit"
    );
    ui.commit_free_transform().expect("commit");
    assert_eq!(
        ui.history.labels().count(),
        steps + 1,
        "one step for the session"
    );
}
