//! Bugs found by driving the running program (QA-H sweep 6), each pinned by a test that failed on
//! the code before the fix: the timeline's expression mark covered the value, the Effects side
//! panel widened (and moved the canvas) when an Inspector value got longer, Tab on the empty
//! workspace hid the panels instead of reaching the welcome tiles, the New Document dialog
//! opened on the Meme category showed the default size, long tile names ran into each other,
//! tool windows moved when their contents grew, and the Meme window grew past a low screen.

use egui_dock::DockState;

use crate::app::Ui;
use crate::layout;
use crate::panels::Tab;
use crate::persona::Persona;
use nvp_core::anim::Prop;

/// One frame of the whole program at `size` (shortcuts, chrome, tabs and canvas, the Meme and
/// expression windows); returns the AccessKit update.
fn frame(
    ctx: &egui::Context,
    app: &mut Ui,
    dock: &mut DockState<Tab>,
    size: (f32, f32),
    events: Vec<egui::Event>,
) -> Option<egui::accesskit::TreeUpdate> {
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size.0, size.1));
    let raw = egui::RawInput {
        screen_rect: Some(screen),
        events,
        ..Default::default()
    };
    let mut out = ctx.run_ui(raw, |ui| {
        crate::theme::apply_look(ui.ctx(), app.settings.look, crate::theme::Mode::Dark);
        crate::app::shortcuts(ui.ctx(), app);
        crate::app::chrome_regions(ui, app, dock);
        egui::CentralPanel::default().show(ui, |ui| {
            crate::tabs::bar(ui, app);
            crate::canvas::show(ui, app);
        });
        crate::memeui::window(ui.ctx(), app);
        crate::animui::exprui::window(ui.ctx(), app);
        crate::editmenu::end_frame(ui.ctx());
    });
    out.textures_delta.clear();
    out.platform_output.accesskit_update
}

fn bounds(update: &egui::accesskit::TreeUpdate, label: &str) -> egui::Rect {
    update
        .nodes
        .iter()
        .find(|(_, n)| n.label() == Some(label))
        .and_then(|(_, n)| n.bounds())
        .map(|b| {
            egui::Rect::from_min_max(
                egui::pos2(b.x0 as f32, b.y0 as f32),
                egui::pos2(b.x1 as f32, b.y1 as f32),
            )
        })
        .unwrap_or_else(|| panic!("no control named {label}"))
}

fn key(k: egui::Key) -> egui::Event {
    egui::Event::Key {
        key: k,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

/// An Effects document with one rectangle layer, selected.
fn effects_doc() -> (Ui, nvp_core::LayerId) {
    let mut app = Ui::new();
    app.create_document(nvp_core::Document::new(640, 360, 72.0));
    app.persona = Persona::Effects;
    app.settings.theme = crate::theme::ThemeChoice::Dark;
    app.add_shape(
        "Box",
        vec![nvp_vector::rectangle(40.0, 140.0, 120.0, 220.0)],
    );
    let id = app.selected.expect("selected");
    (app, id)
}

/// The value text of a timeline row ends where the lane starts; the expression mark must lie
/// wholly left of it for every kind of value (it used to sit at a fixed place, over "340.0").
#[test]
fn the_expression_mark_never_covers_the_value_text() {
    let ctx = egui::Context::default();
    ctx.run_ui(egui::RawInput::default(), |_| {})
        .textures_delta
        .clear();
    let values = [
        (Prop::Position, [340.0, 180.0, 0.0, 0.0]),
        (Prop::Position, [12345.6, -9876.5, 0.0, 0.0]),
        (Prop::Scale, [1.0, 1.0, 0.0, 0.0]),
        (Prop::Rotation, [-359.9, 0.0, 0.0, 0.0]),
        (Prop::ShapeFill, [1.0, 0.5, 0.25, 1.0]),
    ];
    for lane in [180.0f32, 264.0, 400.0] {
        for (p, v) in values {
            let text = crate::animui::timeline::value_text(p, &v);
            let w = ctx.fonts_mut(|f| {
                f.layout_no_wrap(
                    text.clone(),
                    egui::FontId::monospace(crate::theme::TEXT_CAPTION),
                    egui::Color32::WHITE,
                )
                .size()
                .x
            });
            let value_left = lane - 8.0 - w;
            let mark_right = crate::animui::timeline::expr_mark_x(lane, w) + 7.0;
            assert!(
                mark_right < value_left,
                "{text:?}: mark ends at {mark_right}, value starts at {value_left}"
            );
        }
    }
}

/// A longer Inspector value (a puppet pin at 209.13, a big position) no longer widens the
/// Effects side panel, so the canvas does not move under the pointer; and the key buttons of
/// every row stand in one column.
#[test]
fn the_effects_side_keeps_its_width_and_its_columns_whatever_the_values() {
    let size = (1600.0, 1000.0);
    let place = |big: bool| {
        let (mut app, id) = effects_doc();
        if big {
            app.anim_set_value(id, Prop::Position, [12345.67, -9876.54, 0.0, 0.0]);
        }
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        // The program's own interface font (egui's default font is wider).
        crate::uifont::install(&ctx);
        let mut dock = layout::default_dock();
        let mut update = None;
        for _ in 0..4 {
            update = frame(&ctx, &mut app, &mut dock, size, vec![]).or(update);
        }
        let u = update.expect("accesskit");
        // The expression controls of the widest rows are in view, not scrolled off the side.
        for p in ["Position", "Fill Colour", "Anchor Point"] {
            let whip = bounds(&u, &format!("Pick-whip of {p}"));
            assert!(
                whip.right() <= size.0 - 4.0,
                "the pick-whip of {p} ends at {} (window {}, stopwatch at {:?}, key at {:?})",
                whip.right(),
                size.0,
                bounds(&u, "Stopwatch of Position"),
                bounds(&u, "Key Position at the playhead")
            );
        }
        (
            bounds(&u, "Stopwatch of Position").left(),
            bounds(&u, "Key Position at the playhead").left(),
            bounds(&u, "Key Rotation at the playhead").left(),
            bounds(&u, "Key Fill Colour at the playhead").left(),
        )
    };
    let small = place(false);
    let big = place(true);
    assert!(
        (small.0 - big.0).abs() < 0.5,
        "the side panel moved: stopwatch at {} then {}",
        small.0,
        big.0
    );
    for (name, x) in [("Rotation", small.2), ("Fill Colour", small.3)] {
        assert!(
            (x - small.1).abs() < 0.5,
            "the key button of {name} is at {x}, Position's at {}",
            small.1
        );
    }
}

/// The transport row of the timeline never draws its end commands over the length field: in a
/// 1280 pt window the rarer ones go into a "More..." menu (Simple and Pro, docked and floating).
#[test]
fn the_transport_row_never_overlaps_itself_in_a_small_window() {
    for layout in [
        crate::floating::UiLayout::Docked,
        crate::floating::UiLayout::Floating,
    ] {
        for pro in [false, true] {
            for size in [(1280.0, 720.0), (1920.0, 1200.0)] {
                let (mut app, _) = effects_doc();
                app.settings.layout = layout;
                app.anim.pro = pro;
                let ctx = egui::Context::default();
                ctx.enable_accesskit();
                let mut dock = layout::default_dock();
                let mut update = None;
                for _ in 0..5 {
                    update = frame(&ctx, &mut app, &mut dock, size, vec![]).or(update);
                }
                let u = update.expect("tree");
                let length = bounds(&u, "Duration in seconds");
                let layout_button = bounds(&u, "Simple or Pro layout");
                let render = bounds(&u, "Open the render queue");
                for (name, r) in [("Simple/Pro", layout_button), ("Render", render)] {
                    assert!(
                        r.left() >= length.right(),
                        "{layout:?} pro {pro} {size:?}: {name} at {:?} overlaps the length field {:?}",
                        r,
                        length
                    );
                }
            }
        }
    }
}

/// Tab on the empty workspace reaches the New document tile (it used to hide the panels), and
/// Enter on it opens the New Document dialog.
#[test]
fn tab_on_the_empty_workspace_reaches_the_tiles_and_enter_uses_them() {
    let mut app = Ui::new();
    app.start_empty();
    app.new_dialog = None;
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut dock = layout::default_dock();
    let size = (1600.0, 1000.0);
    for _ in 0..3 {
        frame(&ctx, &mut app, &mut dock, size, vec![]);
    }
    let u = frame(&ctx, &mut app, &mut dock, size, vec![key(egui::Key::Tab)]).expect("tree");
    frame(&ctx, &mut app, &mut dock, size, vec![]);
    assert!(app.show_ui, "Tab hid the panels");
    let focused = ctx
        .memory(|m| m.focused())
        .expect("something has the keyboard");
    let tile = bounds(&u, "New document: Pick a size");
    let r = ctx.read_response(focused).expect("focused widget");
    assert!(
        (r.rect.center() - tile.center()).length() < 1.0,
        "focus went to {:?}, not the New document tile {:?}",
        r.rect,
        tile
    );
    frame(&ctx, &mut app, &mut dock, size, vec![key(egui::Key::Enter)]);
    assert!(
        app.new_dialog.is_some(),
        "Enter on the tile opens New Document"
    );
}

/// The Meme tile opens New Document with the picked layout's size beside the gallery (it showed
/// the dialog's 1080 x 1080 default next to "Top and bottom", which makes 1200 x 1200).
#[test]
fn the_meme_dialog_shows_the_size_of_the_layout_it_picked() {
    let mut app = Ui::new();
    app.start_empty();
    app.open_new_meme_dialog();
    let d = app.new_dialog.as_ref().expect("dialog");
    assert_eq!((d.settings.width, d.settings.height), (1200.0, 1200.0));
}

/// Tool windows keep their place once shown: a window whose contents grow (the Meme window's
/// More section, an animation chosen) grows downwards instead of moving its buttons.
#[test]
fn a_tool_window_keeps_its_top_left_when_its_contents_grow() {
    let ctx = egui::Context::default();
    let id = egui::Id::new("grow_test");
    let rows = std::cell::Cell::new(3usize);
    // (An alias so the window scan of api/uicoverage.rs does not count this test window.)
    use egui::Window as TestWindow;
    let run = || {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000.0, 900.0),
            )),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |e| {
            let ctx = e.ctx().clone();
            crate::dialogshell::tool(&ctx, id, TestWindow::new("Grow")).show(&ctx, |ui| {
                crate::dialogshell::title_row(ui, "Grow", None, true);
                for i in 0..rows.get() {
                    ui.label(format!("Row {i}"));
                }
            });
        });
        out.textures_delta.clear();
    };
    for _ in 0..5 {
        run();
    }
    let before = ctx.memory(|m| m.area_rect(id)).expect("shown");
    rows.set(20);
    for _ in 0..3 {
        run();
    }
    let after = ctx.memory(|m| m.area_rect(id)).expect("shown");
    assert!(after.height() > before.height() + 100.0, "it grew");
    assert!(
        (after.min - before.min).length() < 0.5,
        "moved from {:?} to {:?}",
        before.min,
        after.min
    );
}

/// An animated meme with More open fits a 1280 x 720 window: the body scrolls and the window
/// stays on the screen (it grew past the bottom, where its last controls could not be reached).
#[test]
fn the_meme_window_fits_a_low_screen_with_everything_open() {
    let mut app = Ui::new();
    app.create_document(nvp_core::Document::new(800, 600, 72.0));
    app.meme_new("top-and-bottom").expect("meme");
    app.meme_animate(
        crate::animui::memeanim::CaptionAnim::PopIn,
        3.0,
        true,
        &[],
        &[],
    )
    .expect("animated");
    app.meme.open = true;
    app.meme.more_open = true;
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut dock = layout::default_dock();
    let size = (1280.0, 720.0);
    for _ in 0..6 {
        frame(&ctx, &mut app, &mut dock, size, vec![]);
    }
    let win = ctx
        .memory(|m| m.area_rect(egui::Id::new("meme-window")))
        .expect("shown");
    assert!(
        win.top() >= 0.0 && win.bottom() <= size.1 + 0.5,
        "the Meme window {win:?} does not fit 720 points"
    );
}

/// Long names of the New Document tiles are cut to the tile with an ellipsis.
#[test]
fn long_size_names_are_cut_to_their_tile() {
    let ctx = egui::Context::default();
    let mut ok = false;
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        egui::CentralPanel::default().show(ui, |ui| {
            let g = crate::newdoc::tile_name_for_test(
                ui,
                "Two rows: picture and text",
                120.0,
                egui::Color32::WHITE,
            );
            ok = g.elided && g.size().x <= 120.5;
            let short =
                crate::newdoc::tile_name_for_test(ui, "Favicon", 120.0, egui::Color32::WHITE);
            ok &= !short.elided;
        });
    });
    out.textures_delta.clear();
    assert!(ok);
}
