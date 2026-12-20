//! The freehand Lasso through whole egui frames and the real canvas input: a press-drag-release
//! closes the polygon, the modifiers add, subtract and intersect, fast drags and zoomed or
//! turned views select what was drawn, and a selection is one undo step.

use crate::app::Ui;
use crate::persona::{Persona, Tool};

const NONE: egui::Modifiers = egui::Modifiers::NONE;

fn shift() -> egui::Modifiers {
    egui::Modifiers {
        shift: true,
        ..Default::default()
    }
}

fn alt() -> egui::Modifiers {
    egui::Modifiers {
        alt: true,
        ..Default::default()
    }
}

fn shift_alt() -> egui::Modifiers {
    egui::Modifiers {
        shift: true,
        alt: true,
        ..Default::default()
    }
}

/// A 600 x 400 document, Lasso tool, view at the given zoom and turn; the page centre (300, 200)
/// sits at screen (500, 450) in a 1000 x 900 window.
struct Rig {
    ui: Ui,
    ctx: egui::Context,
    time: f64,
    mods: egui::Modifiers,
}

impl Rig {
    fn new(zoom: f32, rotation: f32) -> Self {
        let mut ui = Ui::new();
        ui.doc = nvp_core::Document::new(600, 400, 72.0);
        ui.history = nvp_core::History::new();
        ui.persona = Persona::Pixel;
        ui.tool = Tool::Lasso;
        ui.view.zoom = zoom;
        ui.view.pan = egui::Vec2::ZERO;
        ui.view.rotation = rotation;
        ui.view.pending = None;
        let mut rig = Rig {
            ui,
            ctx: egui::Context::default(),
            time: 1.0,
            mods: NONE,
        };
        for _ in 0..3 {
            rig.frame(vec![], NONE);
        }
        rig
    }

    fn frame(&mut self, mut events: Vec<egui::Event>, modifiers: egui::Modifiers) {
        self.time += 0.05;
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
        let ui = &mut self.ui;
        let mut out = self.ctx.run_ui(raw, |u| {
            crate::app::shortcuts(u.ctx(), ui);
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(u, |u| crate::canvas::show(u, ui));
        });
        out.textures_delta.clear();
    }

    /// The screen point of canvas point `p` in the current view.
    fn at(&self, p: (f32, f32)) -> egui::Pos2 {
        let (dx, dy) = (
            (p.0 - 300.0) * self.ui.view.zoom,
            (p.1 - 200.0) * self.ui.view.zoom,
        );
        let (s, c) = self.ui.view.rotation.sin_cos();
        egui::pos2(500.0 + dx * c - dy * s, 450.0 + dx * s + dy * c)
    }

    fn button(p: egui::Pos2, pressed: bool, m: egui::Modifiers) -> egui::Event {
        egui::Event::PointerButton {
            pos: p,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: m,
        }
    }

    /// Presses at the first point, walks through the others (one frame each) and lets go at
    /// the last one.
    fn lasso(&mut self, path: &[(f32, f32)], m: egui::Modifiers) {
        let pts: Vec<egui::Pos2> = path.iter().map(|&p| self.at(p)).collect();
        self.frame(vec![egui::Event::PointerMoved(pts[0])], m);
        self.frame(vec![Self::button(pts[0], true, m)], m);
        for &p in &pts[1..] {
            self.frame(vec![egui::Event::PointerMoved(p)], m);
        }
        let last = *pts.last().expect("a point");
        self.frame(vec![Self::button(last, false, m)], m);
        self.frame(vec![], m);
    }

    fn weight(&self, x: u32, y: u32) -> u8 {
        self.ui.doc.selection().map_or(0, |s| s.get(x, y))
    }
}

fn square(x0: f32, y0: f32, x1: f32, y1: f32) -> Vec<(f32, f32)> {
    vec![(x0, y0), (x1, y0), (x1, y1), (x0, y1)]
}

#[test]
fn a_freehand_drag_selects_the_polygon_and_is_one_undo_step() {
    let mut r = Rig::new(1.0, 0.0);
    let steps = r.ui.history.len();
    r.lasso(&square(100.0, 100.0, 200.0, 200.0), NONE);
    assert_eq!(r.weight(150, 150), 255, "inside");
    assert_eq!(r.weight(50, 50), 0, "outside");
    assert_eq!(r.weight(250, 150), 0, "outside");
    assert!(r.ui.lasso_points.is_empty(), "the loop was taken");
    assert_eq!(r.ui.history.len(), steps + 1, "one undo step");
    r.ui.undo();
    assert!(r.ui.doc.selection().is_none(), "one undo removes it");
    assert_eq!(r.ui.history.len(), steps);
}

#[test]
fn a_fast_drag_with_few_events_still_selects_the_whole_polygon() {
    let mut r = Rig::new(1.0, 0.0);
    // Three corners only, the way a very fast flick arrives.
    r.lasso(&[(100.0, 100.0), (300.0, 100.0), (100.0, 300.0)], NONE);
    assert_eq!(r.weight(150, 150), 255);
    assert_eq!(r.weight(200, 120), 255);
    assert_eq!(r.weight(280, 280), 0, "beyond the hypotenuse");
}

#[test]
fn the_loop_starts_where_the_button_went_down() {
    let mut r = Rig::new(1.0, 0.0);
    // A thin triangle whose first corner is the press point: the first drag step is long, so
    // egui reports the drag far from the press.
    r.lasso(&[(100.0, 100.0), (260.0, 104.0), (100.0, 108.0)], NONE);
    assert_eq!(r.weight(101, 104), 255, "the area at the press point is in");
    assert_eq!(r.weight(150, 104), 255);
}

#[test]
fn the_last_pointer_position_is_part_of_the_loop() {
    let mut r = Rig::new(1.0, 0.0);
    let pts = square(100.0, 100.0, 200.0, 200.0);
    let m = NONE;
    let screen: Vec<egui::Pos2> = pts.iter().map(|&p| r.at(p)).collect();
    r.frame(vec![egui::Event::PointerMoved(screen[0])], m);
    r.frame(vec![Rig::button(screen[0], true, m)], m);
    for &p in &screen[1..3] {
        r.frame(vec![egui::Event::PointerMoved(p)], m);
    }
    // The pointer jumps to the last corner and the button comes up in the same frame.
    r.frame(
        vec![
            egui::Event::PointerMoved(screen[3]),
            Rig::button(screen[3], false, m),
        ],
        m,
    );
    r.frame(vec![], m);
    assert_eq!(
        r.weight(110, 190),
        255,
        "the corner reached in the release frame is inside the loop"
    );
}

#[test]
fn shift_adds_alt_subtracts_and_both_intersect() {
    let mut r = Rig::new(1.0, 0.0);
    r.lasso(&square(50.0, 50.0, 150.0, 150.0), NONE);
    r.lasso(&square(250.0, 50.0, 350.0, 150.0), shift());
    assert_eq!(r.weight(100, 100), 255, "the first part is kept");
    assert_eq!(r.weight(300, 100), 255, "the second part is added");

    r.lasso(&square(80.0, 80.0, 120.0, 120.0), alt());
    assert_eq!(r.weight(100, 100), 0, "the middle is taken out");
    assert_eq!(r.weight(60, 60), 255, "the rest stays");

    r.lasso(&square(0.0, 0.0, 300.0, 70.0), shift_alt());
    assert_eq!(r.weight(60, 60), 255, "inside both");
    assert_eq!(r.weight(300, 100), 0, "outside the new loop");
    assert_eq!(r.weight(60, 140), 0, "outside the new loop");
}

#[test]
fn the_modifier_held_at_the_press_decides_even_when_let_go_before_the_release() {
    let mut r = Rig::new(1.0, 0.0);
    r.lasso(&square(50.0, 50.0, 150.0, 150.0), NONE);
    // Shift is held when the drag starts and let go before the button comes up.
    let pts: Vec<egui::Pos2> = square(250.0, 50.0, 350.0, 150.0)
        .into_iter()
        .map(|p| r.at(p))
        .collect();
    r.frame(vec![egui::Event::PointerMoved(pts[0])], shift());
    r.frame(vec![Rig::button(pts[0], true, shift())], shift());
    for &p in &pts[1..] {
        r.frame(vec![egui::Event::PointerMoved(p)], shift());
    }
    r.frame(vec![egui::Event::PointerMoved(pts[3])], NONE);
    r.frame(vec![Rig::button(pts[3], false, NONE)], NONE);
    r.frame(vec![], NONE);
    assert_eq!(r.weight(100, 100), 255, "the first part was not replaced");
    assert_eq!(r.weight(300, 100), 255, "the second was added");
}

#[test]
fn a_zoomed_and_turned_view_selects_what_was_drawn() {
    for (zoom, turn) in [(2.0, 0.0), (0.5, 0.0), (1.0, 0.6), (2.5, -1.2)] {
        let mut r = Rig::new(zoom, turn);
        r.lasso(&square(100.0, 100.0, 200.0, 180.0), NONE);
        assert_eq!(
            r.weight(150, 140),
            255,
            "inside at zoom {zoom}, turn {turn}"
        );
        assert_eq!(
            r.weight(90, 140),
            0,
            "left of it at zoom {zoom}, turn {turn}"
        );
        assert_eq!(
            r.weight(210, 140),
            0,
            "right of it at zoom {zoom}, turn {turn}"
        );
        assert_eq!(r.weight(150, 90), 0, "above it at zoom {zoom}, turn {turn}");
        assert_eq!(
            r.weight(150, 190),
            0,
            "below it at zoom {zoom}, turn {turn}"
        );
    }
}

#[test]
fn a_click_without_a_drag_deselects_and_a_tiny_loop_changes_nothing() {
    let mut r = Rig::new(1.0, 0.0);
    r.lasso(&square(100.0, 100.0, 200.0, 200.0), NONE);
    assert_eq!(r.weight(150, 150), 255);
    let p = r.at((400.0, 300.0));
    r.frame(vec![egui::Event::PointerMoved(p)], NONE);
    r.frame(vec![Rig::button(p, true, NONE)], NONE);
    r.frame(vec![Rig::button(p, false, NONE)], NONE);
    r.frame(vec![], NONE);
    assert_eq!(r.weight(150, 150), 0, "a plain click deselects");
}
