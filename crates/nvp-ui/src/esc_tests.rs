//! Esc gives the Move tool back from every tool of every persona, driven through whole frames
//! of the program (shortcuts first, the chrome with its options bar, the canvas in the middle):
//! straight after picking the tool, and after the tool was used on the canvas (a click and a
//! drag: a Pen path left open, a text being typed, a crop box ...). One Esc may first end what
//! the tool was doing; the second Esc must reach the Move tool. With the Move tool, Esc
//! deselects.

use egui_dock::DockState;

use crate::app::Ui;
use crate::layout;
use crate::panels::Tab;
use crate::persona::{Persona, Tool};

const SIZE: (f32, f32) = (1600.0, 1000.0);

fn frame(ctx: &egui::Context, app: &mut Ui, dock: &mut DockState<Tab>, events: Vec<egui::Event>) {
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(SIZE.0, SIZE.1));
    let raw = egui::RawInput {
        screen_rect: Some(screen),
        events,
        ..Default::default()
    };
    let mut out = ctx.run_ui(raw, |ui| {
        crate::app::shortcuts(ui.ctx(), app);
        crate::app::apply_panel_request(ui.ctx(), app, dock);
        crate::app::chrome_regions(ui, app, dock);
        egui::CentralPanel::default().show(ui, |ui| {
            crate::tabs::bar(ui, app);
            crate::canvas::show(ui, app);
        });
        crate::editmenu::end_frame(ui.ctx());
    });
    out.textures_delta.clear();
}

fn esc() -> egui::Event {
    egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

fn button(pos: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

/// The middle of the canvas: where the tools are used.
fn canvas_middle(ctx: &egui::Context) -> egui::Pos2 {
    ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::new("test_canvas_rect")))
        .map_or(egui::pos2(700.0, 500.0), |r| r.center())
}

/// A click and then a drag of 80 points with the tool, a few frames apart.
fn use_tool(ctx: &egui::Context, app: &mut Ui, dock: &mut DockState<Tab>) {
    let p = canvas_middle(ctx);
    frame(ctx, app, dock, vec![egui::Event::PointerMoved(p)]);
    frame(ctx, app, dock, vec![button(p, true)]);
    frame(ctx, app, dock, vec![button(p, false)]);
    frame(ctx, app, dock, vec![]);
    let q = p + egui::vec2(-60.0, -40.0);
    frame(ctx, app, dock, vec![egui::Event::PointerMoved(q)]);
    frame(ctx, app, dock, vec![button(q, true)]);
    for i in 1..=8 {
        let r = q + egui::vec2(10.0 * i as f32, 6.0 * i as f32);
        frame(ctx, app, dock, vec![egui::Event::PointerMoved(r)]);
    }
    let end = q + egui::vec2(80.0, 48.0);
    frame(ctx, app, dock, vec![button(end, false)]);
    frame(ctx, app, dock, vec![]);
}

/// Presses Esc up to twice; returns how many presses it took to reach the Move tool.
fn escape_to_move(ctx: &egui::Context, app: &mut Ui, dock: &mut DockState<Tab>) -> Option<u32> {
    for n in 1..=2 {
        frame(ctx, app, dock, vec![esc()]);
        frame(ctx, app, dock, vec![]);
        if app.tool == Tool::Move {
            return Some(n);
        }
    }
    None
}

fn fresh(persona: Persona) -> (egui::Context, Ui, DockState<Tab>) {
    let ctx = egui::Context::default();
    let mut app = Ui::demo();
    app.persona = persona;
    app.tool = Tool::Move;
    let mut dock = layout::default_dock();
    for _ in 0..3 {
        frame(&ctx, &mut app, &mut dock, vec![]);
    }
    (ctx, app, dock)
}

#[test]
fn esc_gives_the_move_tool_back_from_every_tool_in_every_persona() {
    let mut stuck = Vec::new();
    for persona in Persona::ALL {
        let tools = Ui::demo().persona_tools(persona);
        if !tools.contains(&Tool::Move) {
            continue;
        }
        for tool in tools {
            if tool == Tool::Move {
                continue;
            }
            // Straight after picking the tool: one Esc.
            let (ctx, mut app, mut dock) = fresh(persona);
            app.tool = tool;
            frame(&ctx, &mut app, &mut dock, vec![]);
            frame(&ctx, &mut app, &mut dock, vec![]);
            if escape_to_move(&ctx, &mut app, &mut dock) != Some(1) {
                stuck.push(format!(
                    "{persona:?}/{tool:?} (just picked): {:?}",
                    app.tool
                ));
            }
            // Picked with its key (Pencil N, Pen P ...), as a person does: one Esc.
            let shortcut = Ui::demo().keymap.get(crate::keymap::Action::Tool(tool));
            if let Some(sc) = shortcut {
                let (ctx, mut app, mut dock) = fresh(persona);
                let k = sc.to_egui();
                frame(
                    &ctx,
                    &mut app,
                    &mut dock,
                    vec![egui::Event::Key {
                        key: k.logical_key,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: k.modifiers,
                    }],
                );
                frame(&ctx, &mut app, &mut dock, vec![]);
                if app.tool == tool && escape_to_move(&ctx, &mut app, &mut dock) != Some(1) {
                    stuck.push(format!("{persona:?}/{tool:?} (by its key): {:?}", app.tool));
                }
            }
            // After using it on the canvas: at most two.
            let (ctx, mut app, mut dock) = fresh(persona);
            app.tool = tool;
            frame(&ctx, &mut app, &mut dock, vec![]);
            use_tool(&ctx, &mut app, &mut dock);
            if escape_to_move(&ctx, &mut app, &mut dock).is_none() {
                stuck.push(format!(
                    "{persona:?}/{tool:?} (after use): still {:?}",
                    app.tool
                ));
            }
        }
    }
    assert!(
        stuck.is_empty(),
        "Esc did not reach Move:\n{}",
        stuck.join("\n")
    );
}

#[test]
fn esc_with_the_move_tool_deselects() {
    for persona in [Persona::Vector, Persona::Pixel, Persona::Layout] {
        let (ctx, mut app, mut dock) = fresh(persona);
        let first = app.doc.walk().into_iter().next().expect("a layer");
        app.select_only(first);
        // In the Pixel persona a pixel selection goes first (one Esc), then the layers.
        let presses = if app.doc.selection().is_some() { 2 } else { 1 };
        for _ in 0..presses {
            frame(&ctx, &mut app, &mut dock, vec![esc()]);
            frame(&ctx, &mut app, &mut dock, vec![]);
        }
        assert!(app.doc.selection().is_none(), "{persona:?}");
        assert!(
            app.selection().is_empty(),
            "{persona:?}: Esc with the Move tool deselects"
        );
    }
}
