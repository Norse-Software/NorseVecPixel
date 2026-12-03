//! Picking a colour with the Colour panel's dropper and deselecting afterwards, driven through
//! whole egui frames (the Colour panel in an area over a full-window canvas, the program's
//! shortcuts first, as in the program). A pick from the panel must reach the panel's colour and
//! the selected shape as one undo step and give the tool back; Esc, Ctrl+D, Edit > Deselect and
//! a click on empty canvas with the Move tool must deselect the layers.

use nvp_core::{LayerId, Paint};

use crate::app::Ui;
use crate::colorui::ColorTarget;
use crate::colourfield_tests::{Rig, key};
use crate::persona::Tool;

/// A 600 x 400 document at 100 % (page centre (300, 200) at screen (500, 450)) with a red
/// patch at (20..120, 20..120) on a pixel layer and a blue rectangle shape, which is selected.
fn scene() -> (Ui, LayerId) {
    let mut ui = Ui::new();
    ui.doc = nvp_core::Document::new(600, 400, 72.0);
    let px = ui
        .doc
        .add_layer(None, "paint", nvp_core::LayerKind::Pixel)
        .expect("layer");
    ui.doc
        .pixels_mut(px)
        .expect("pixels")
        .fill_rect(20, 20, 100, 100, [200, 30, 30, 255]);
    ui.history = nvp_core::History::new();
    ui.view.zoom = 1.0;
    ui.view.pan = egui::Vec2::ZERO;
    ui.view.pending = None;
    ui.vector_style.fill = [58, 134, 255, 255];
    ui.add_shape(
        "Rectangle",
        vec![nvp_vector::rectangle(300.0, 150.0, 450.0, 300.0)],
    );
    let shape = ui.selected.expect("the new shape is selected");
    ui.history = nvp_core::History::new();
    ui.saved_revision = ui.doc.revision();
    ui.tool = Tool::Move;
    (ui, shape)
}

fn screen(p: (f32, f32)) -> egui::Pos2 {
    egui::pos2(p.0 - 300.0 + 500.0, p.1 - 200.0 + 450.0)
}

/// The program's frame in short: shortcuts, the canvas over the whole window, the Colour panel
/// in an area at the top left; a pick the canvas asked the GPU for is answered from the
/// document's own pixels.
fn draw(ui: &mut Ui) -> impl FnMut(&mut egui::Ui) + '_ {
    move |u: &mut egui::Ui| {
        crate::app::shortcuts(u.ctx(), ui);
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(u, |u| crate::canvas::show(u, ui));
        egui::Area::new(egui::Id::new("test colour panel"))
            .fixed_pos(egui::pos2(0.0, 0.0))
            .order(egui::Order::Foreground)
            .show(u.ctx(), |u| {
                u.set_width(280.0);
                crate::colorui::color_panel(u, ui);
            });
        if let Some(req) = ui.eyedropper.request.take() {
            let c = nvp_raster::composite_document(&ui.doc);
            let (w, _) = ui.doc.canvas_size();
            let lin = c[(req.y as usize) * w as usize + req.x as usize];
            let sample = crate::eyedropper::Sample::flat(nvp_color::linear_to_rgba8(lin));
            ui.eyedropper_result(req, Some(sample));
        }
    }
}

fn fill_of(ui: &Ui, id: LayerId) -> Option<[u8; 4]> {
    match ui.doc.vector(id)?.fill {
        Some(Paint::Solid(c)) => Some(c),
        _ => None,
    }
}

#[test]
fn a_pick_from_the_colour_panel_recolours_the_selected_shape_and_gives_the_tool_back() {
    let (mut ui, shape) = scene();
    let mut rig = Rig::new();
    rig.frame(vec![], &mut draw(&mut ui));
    let dropper = rig.find("Pick a colour from the picture").center();
    rig.click(dropper, &mut draw(&mut ui));
    assert_eq!(ui.tool, Tool::Eyedropper, "the button starts the dropper");
    // Click the red patch.
    rig.click(screen((70.0, 70.0)), &mut draw(&mut ui));
    assert_eq!(
        fill_of(&ui, shape),
        Some([200, 30, 30, 255]),
        "the selected shape takes the picked colour"
    );
    assert_eq!(ui.panel_colour(ColorTarget::Fill), [200, 30, 30, 255]);
    assert_eq!(ui.history.len(), 1, "one undo step");
    assert_eq!(ui.tool, Tool::Move, "the tool before the pick comes back");
    ui.undo();
    assert_eq!(fill_of(&ui, shape), Some([58, 134, 255, 255]));

    // Esc while the dropper waits cancels it: nothing changes, the tool comes back.
    rig.click(dropper, &mut draw(&mut ui));
    assert_eq!(ui.tool, Tool::Eyedropper);
    rig.frame(
        vec![key(egui::Key::Escape, egui::Modifiers::NONE)],
        &mut draw(&mut ui),
    );
    assert_eq!(ui.tool, Tool::Move);
    assert_eq!(ui.selected, Some(shape), "the first Esc only ends the pick");
}

#[test]
fn the_stroke_target_of_the_panel_gets_the_pick() {
    let (mut ui, shape) = scene();
    ui.color_target = ColorTarget::Stroke;
    let mut rig = Rig::new();
    rig.frame(vec![], &mut draw(&mut ui));
    let dropper = rig.find("Pick a colour from the picture").center();
    rig.click(dropper, &mut draw(&mut ui));
    rig.click(screen((70.0, 70.0)), &mut draw(&mut ui));
    let stroke = ui
        .doc
        .vector(shape)
        .and_then(|d| d.stroke.as_ref())
        .map(|s| s.paint.clone());
    assert_eq!(stroke, Some(Paint::Solid([200, 30, 30, 255])));
    assert_eq!(fill_of(&ui, shape), Some([58, 134, 255, 255]));
}

#[test]
fn esc_ctrl_d_edit_deselect_and_an_empty_click_deselect_the_layers_after_a_pick() {
    let (mut ui, shape) = scene();
    let mut rig = Rig::new();
    rig.frame(vec![], &mut draw(&mut ui));
    let dropper = rig.find("Pick a colour from the picture").center();
    // Use the hex field first, then the dropper, as in the report.
    rig.click(rig.find("Hex colour").center(), &mut draw(&mut ui));
    rig.click(dropper, &mut draw(&mut ui));
    rig.click(screen((70.0, 70.0)), &mut draw(&mut ui));
    assert_eq!(ui.tool, Tool::Move);

    // Esc.
    rig.frame(
        vec![key(egui::Key::Escape, egui::Modifiers::NONE)],
        &mut draw(&mut ui),
    );
    assert_eq!(ui.selection(), Vec::<LayerId>::new(), "Esc deselects");

    // Ctrl+D with no pixel selection.
    ui.select_only(shape);
    rig.frame(
        vec![key(egui::Key::D, egui::Modifiers::COMMAND)],
        &mut draw(&mut ui),
    );
    assert!(ui.selected.is_none(), "Ctrl+D deselects the layers");

    // Ctrl+D with a pixel selection, in the Pixel persona (the scene's), drops that first and
    // keeps the layer to paint on (`movefocus_tests` has the Vector persona, where both go).
    ui.select_only(shape);
    ui.select_all();
    rig.frame(
        vec![key(egui::Key::D, egui::Modifiers::COMMAND)],
        &mut draw(&mut ui),
    );
    assert!(ui.doc.selection().is_none());
    assert_eq!(ui.selected, Some(shape));

    // Edit > Deselect is the same action.
    ui.run_action(crate::keymap::Action::Deselect);
    assert!(ui.selected.is_none());

    // A click on empty canvas (outside the page, nothing under the pointer) with Move.
    ui.select_only(shape);
    rig.click(egui::pos2(950.0, 860.0), &mut draw(&mut ui));
    assert!(ui.selected.is_none(), "a click on empty canvas deselects");
    // A click on the shape selects it again, a click inside its box keeps it.
    rig.click(screen((375.0, 225.0)), &mut draw(&mut ui));
    assert_eq!(ui.selected, Some(shape));
    // The pick, Select All and the pixel Deselect; layer selection changes are no undo steps.
    assert_eq!(ui.history.len(), 3);
}
