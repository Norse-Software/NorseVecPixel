//! The Liquify tool driven by whole egui frames through `canvas::show`: a mouse drag over a
//! pixel layer must visibly move its pixels, a moved, scaled or turned layer must work too,
//! and every stroke session ends as one undo step.

use nvp_core::{LayerId, LayerKind, Transform};

use crate::app::Ui;
use crate::persona::Tool;

/// An empty 600 x 400 document at 100 %, page in the middle of a 1000 x 900 window, with one
/// transparent pixel layer holding a red bar 20 px wide from x 290 to 310 (selected).
fn fresh() -> (Ui, LayerId) {
    let mut ui = Ui::new();
    ui.doc = nvp_core::Document::new(600, 400, 72.0);
    ui.history = nvp_core::History::new();
    ui.view.zoom = 1.0;
    ui.view.pan = egui::Vec2::ZERO;
    ui.view.pending = None;
    ui.add_layer(LayerKind::Pixel);
    let id = ui.selected.expect("the new layer is selected");
    ui.doc
        .pixels_mut(id)
        .expect("pixels")
        .fill_rect(290, 100, 20, 200, [255, 0, 0, 255]);
    ui.history = nvp_core::History::new();
    ui.saved_revision = ui.doc.revision();
    ui.tool = Tool::Liquify;
    (ui, id)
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

    /// An ordinary mouse drag in canvas pixels, `steps` pointer moves on the way.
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

/// Mean x (layer pixels) of the red pixels of row `y`, and how many there are.
fn red_row(ui: &Ui, id: LayerId, y: u32) -> (f32, f32) {
    let img = ui.doc.pixels(id).expect("pixels");
    let (mut sx, mut sum) = (0.0, 0.0);
    for x in 0..img.width() {
        let a = f32::from(img.pixel(x, y)[3]);
        sx += a * (x as f32 + 0.5);
        sum += a;
    }
    (sx / sum.max(1.0), sum / 255.0)
}

#[test]
fn a_mouse_drag_with_the_default_settings_visibly_pushes_the_pixels() {
    let (mut ui, id) = fresh();
    let (before, _) = red_row(&ui, id, 200);
    let mut d = Driver::new();
    // A normal drag of 150 px across the bar, through its middle.
    d.drag(&mut ui, (230.0, 200.0), (380.0, 200.0), 15);
    let (after, n) = red_row(&ui, id, 200);
    assert!(n > 5.0, "the bar is still there: {n}");
    assert!(
        after - before > 20.0,
        "the bar should follow the brush clearly: moved {} px",
        after - before
    );
    // Rows far from the brush stay where they were.
    let (far, _) = red_row(&ui, id, 120);
    assert!((far - before).abs() < 0.5, "row 120 moved {}", far - before);
    // The session becomes one undo step when another tool is chosen.
    assert_eq!(
        ui.history.len(),
        0,
        "nothing recorded while the session runs"
    );
    ui.tool = Tool::Brush;
    d.frame(&mut ui, vec![]);
    assert_eq!(ui.history.len(), 1, "one undo step for the session");
    ui.undo();
    let (back, _) = red_row(&ui, id, 200);
    assert!(
        (back - before).abs() < 0.01,
        "undo puts the bar back: {back}"
    );
}

#[test]
fn a_moved_scaled_and_turned_layer_is_liquified_where_it_is_shown() {
    for t in [
        Transform::translate(40.0, 0.0),
        Transform::scale_about(1.5, 1.5, (300.0, 200.0)),
        Transform::rotate_about(10.0, (300.0, 200.0)),
    ] {
        let (mut ui, id) = fresh();
        ui.exec(nvp_core::SetTransform::new(id, t));
        ui.history = nvp_core::History::new();
        let shown = t.apply((300.0, 200.0));
        let before = ui.doc.pixels(id).expect("pixels").clone();
        let mut d = Driver::new();
        d.drag(
            &mut ui,
            (shown.0 - 70.0, shown.1),
            (shown.0 + 80.0, shown.1),
            15,
        );
        assert!(
            ui.message.as_deref().is_none_or(|m| !m.contains("first")),
            "no refusal: {:?}",
            ui.message
        );
        let after = ui.doc.pixels(id).expect("pixels");
        let changed = (0..after.height())
            .flat_map(|y| (0..after.width()).map(move |x| (x, y)))
            .filter(|&(x, y)| after.pixel(x, y) != before.pixel(x, y))
            .count();
        assert!(changed > 200, "{t:?}: only {changed} pixels changed");
        ui.liquify_commit();
        assert_eq!(ui.history.len(), 1, "{t:?}: one undo step");
    }
}

#[test]
fn a_moved_layer_with_a_selection_has_its_transform_applied_in_the_same_undo_step() {
    let (mut ui, id) = fresh();
    ui.exec(nvp_core::SetTransform::new(
        id,
        Transform::translate(40.0, 0.0),
    ));
    let mut sel = nvp_core::TiledMask::new(600, 400);
    for y in 150..250 {
        for x in 200..450 {
            sel.set(x, y, 255);
        }
    }
    ui.exec(nvp_core::SetSelection::new("Select", Some(sel)));
    ui.history = nvp_core::History::new();
    let mut d = Driver::new();
    d.drag(&mut ui, (270.0, 200.0), (420.0, 200.0), 15);
    assert!(
        ui.doc.effective_transform(id).is_identity(),
        "the move is baked so the selection lines up"
    );
    ui.liquify_commit();
    assert_eq!(ui.history.len(), 1, "bake and liquify are one undo step");
    ui.undo();
    assert!(!ui.doc.effective_transform(id).is_identity());
    let (x, _) = red_row(&ui, id, 200);
    assert!(
        (x - 300.0).abs() < 0.01,
        "undo gives the original back: {x}"
    );
}

#[test]
fn a_locked_layer_says_what_to_do() {
    let (mut ui, id) = fresh();
    ui.exec(nvp_core::SetLocked::new(id, true));
    let mut d = Driver::new();
    d.drag(&mut ui, (230.0, 200.0), (380.0, 200.0), 6);
    let msg = ui.message.clone().unwrap_or_default();
    assert!(msg.contains("is locked: unlock it"), "{msg}");
    assert!(ui.liquify.is_none(), "no session on a locked layer");
}

#[test]
fn a_shape_layer_is_turned_into_pixels_and_liquified_in_one_undo_step() {
    let (mut ui, _) = fresh();
    ui.add_shape(
        "box",
        vec![nvp_vector::rectangle(260.0, 150.0, 340.0, 250.0)],
    );
    let id = ui.selected.expect("shape selected");
    ui.history = nvp_core::History::new();
    let mut d = Driver::new();
    d.drag(&mut ui, (230.0, 200.0), (380.0, 200.0), 15);
    assert!(ui.doc.vector(id).is_none(), "the shape became pixels");
    ui.liquify_commit();
    assert_eq!(
        ui.history.len(),
        1,
        "rasterise and liquify are one undo step"
    );
    ui.undo();
    assert!(ui.doc.vector(id).is_some(), "undo brings the shape back");
}

/// The whole window in one frame, in the order the program draws it: shortcuts first, then
/// the bars and panels, then the canvas. Returns the AccessKit nodes that have a name.
fn window_frame(
    ctx: &egui::Context,
    app: &mut Ui,
    dock: &mut egui_dock::DockState<crate::panels::Tab>,
    width: f32,
    time: f64,
    events: Vec<egui::Event>,
) -> Vec<(String, egui::Rect)> {
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(width, 1000.0),
        )),
        time: Some(time),
        events,
        ..Default::default()
    };
    let mut out = ctx.run_ui(raw, |ui| {
        crate::focusring::begin_frame(ui.ctx());
        crate::app::shortcuts(ui.ctx(), app);
        crate::app::chrome_regions(ui, app, dock);
        egui::CentralPanel::default().show(ui, |ui| {
            crate::tabs::bar(ui, app);
            crate::canvas::show(ui, app);
        });
        crate::editmenu::end_frame(ui.ctx());
    });
    out.textures_delta.clear();
    out.platform_output
        .accesskit_update
        .map(|u| {
            u.nodes
                .iter()
                .filter_map(|(_, n)| {
                    let b = n.bounds()?;
                    Some((
                        n.label()?.to_string(),
                        egui::Rect::from_min_max(
                            egui::pos2(b.x0 as f32, b.y0 as f32),
                            egui::pos2(b.x1 as f32, b.y1 as f32),
                        ),
                    ))
                })
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn one_click_on_the_size_and_density_numbers_lets_ctrl_a_select_the_number() {
    // A mouse click takes two frames or less; automation tools and fast hands press and let go within
    // one frame.
    let mut cases = Vec::new();
    // The whole bar fits without scrolling down to 1280 pt in both layouts and to 1024 pt in
    // the docked one (the modes are one drop-down).
    for width in [1600.0, 1280.0, 1024.0] {
        for floating in [false, true].into_iter().filter(|&f| !f || width >= 1280.0) {
            for from_canvas in [false, true] {
                for name in ["Size", "Density"] {
                    cases.push((name, from_canvas, floating, width));
                }
            }
        }
    }
    for (name, from_canvas, floating, width) in cases {
        let one_frame = from_canvas;
        let (mut app, _) = fresh();
        app.persona = crate::persona::Persona::Pixel;
        if floating {
            app.settings.layout = crate::floating::UiLayout::Floating;
        }
        let mut dock = crate::layout::default_dock();
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut t = 1.0;
        let mut frame = |app: &mut Ui, dock: &mut _, events| {
            t += 0.05;
            window_frame(&ctx, app, dock, width, t, events)
        };
        let mut nodes = Vec::new();
        for _ in 0..4 {
            nodes = frame(&mut app, &mut dock, vec![]);
        }
        // The number field sits right of the track of the slider called `name` (the options
        // bar puts 8 points between them).
        let field_at = |nodes: &[(String, egui::Rect)]| {
            let slider = nodes
                .iter()
                .filter(|(n, _)| n == name)
                .map(|(_, r)| *r)
                .max_by(|a, b| a.right().total_cmp(&b.right()))
                .unwrap_or_else(|| panic!("no {name}: {nodes:?}"));
            egui::pos2(
                slider.right() + 8.0 + crate::slider::FIELD_WIDTH / 2.0,
                slider.center().y,
            )
        };
        let at = field_at(&nodes);
        // The field is in view: not under the faded right end of the bar, nothing to scroll.
        assert!(
            at.x + crate::slider::FIELD_WIDTH / 2.0 < width - crate::menus::SCROLL_FADE,
            "{name} (floating {floating}, {width} pt): the number lies in view, at {at:?}"
        );
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        if !from_canvas {
            frame(&mut app, &mut dock, vec![egui::Event::PointerMoved(at)]);
        }
        if from_canvas {
            // The pointer comes from the canvas and moves, presses and lets go in one frame.
            frame(
                &mut app,
                &mut dock,
                vec![egui::Event::PointerMoved(egui::pos2(800.0, 500.0))],
            );
            frame(&mut app, &mut dock, vec![]);
            frame(
                &mut app,
                &mut dock,
                vec![egui::Event::PointerMoved(at), button(true), button(false)],
            );
        } else {
            frame(&mut app, &mut dock, vec![button(true)]);
            frame(&mut app, &mut dock, vec![button(false)]);
        }
        frame(&mut app, &mut dock, vec![]);
        assert!(
            ctx.text_edit_focused(),
            "{name} (one frame {one_frame}, floating {floating}, {width} pt): one click puts the caret in the number"
        );
        let ctrl_a = crate::colourfield_tests::key(egui::Key::A, egui::Modifiers::COMMAND);
        frame(&mut app, &mut dock, vec![ctrl_a]);
        frame(&mut app, &mut dock, vec![]);
        assert!(
            app.doc.selection().is_none(),
            "{name}: Ctrl+A in the number does not select the canvas"
        );
        assert!(
            ctx.text_edit_focused(),
            "{name}: the number keeps the keyboard"
        );
        // Typing replaces the selected number; Enter takes it.
        // Density is a percentage like the brush's opacity: 30 means 30 %.
        let typed = if name == "Density" { "30" } else { "0.3" };
        frame(&mut app, &mut dock, vec![egui::Event::Text(typed.into())]);
        let enter = crate::colourfield_tests::key(egui::Key::Enter, egui::Modifiers::NONE);
        frame(&mut app, &mut dock, vec![enter]);
        frame(&mut app, &mut dock, vec![]);
        if name == "Density" {
            assert!(
                (app.liquify_density - 0.3).abs() < 1e-4,
                "typed density: {}",
                app.liquify_density
            );
        } else {
            assert!(
                (app.brush.radius - 2.0).abs() < 1e-4,
                "a typed size of 0.3 is held at the slider's 2: {}",
                app.brush.radius
            );
        }
    }
}
