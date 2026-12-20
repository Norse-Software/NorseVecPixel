//! Ctrl+I inverts the mask of the selected layer (a rebindable keymap action); while a text is
//! being edited Ctrl+I stays italic and the mask is left alone.

use nvp_core::{LayerMask, SetMask};

use crate::app::Ui;
use crate::colourfield_tests::{Rig, key};
use crate::keymap::{Action, Shortcut};

fn ctrl_i() -> egui::Event {
    key(egui::Key::I, egui::Modifiers::COMMAND)
}

/// Shortcuts, then the canvas, as in the program.
fn program(ui: &mut Ui) -> impl FnMut(&mut egui::Ui) + '_ {
    move |root| {
        let ctx = root.ctx().clone();
        crate::app::shortcuts(&ctx, ui);
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(root, |u| crate::canvas::show(u, ui));
    }
}

fn with_mask(ui: &mut Ui, id: nvp_core::LayerId) {
    let (w, h) = ui.doc.canvas_size();
    let mut m = LayerMask::reveal_all(w, h);
    m.tile_for_edit((0, 0))[0] = 0;
    ui.exec(SetMask::new("mask", id, Some(m)));
}

#[test]
fn ctrl_i_is_invert_mask_and_nothing_else_has_it() {
    let keys = crate::keymap::Keymap::default();
    let ctrl_i = Shortcut::ctrl(egui::Key::I);
    assert_eq!(keys.get(Action::InvertMask), Some(ctrl_i));
    let others: Vec<Action> = Action::all()
        .into_iter()
        .filter(|&a| a != Action::InvertMask && keys.get(a) == Some(ctrl_i))
        .collect();
    assert!(others.is_empty(), "{others:?}");
}

#[test]
fn ctrl_i_inverts_the_mask_of_the_selected_layer_in_one_step() {
    let mut ui = crate::textclick_tests::with_fonts();
    let id = ui
        .doc
        .add_layer(None, "paint", nvp_core::LayerKind::Pixel)
        .expect("layer");
    ui.select_only(id);
    with_mask(&mut ui, id);
    let steps = ui.history.len();
    let mut rig = Rig::new();
    rig.frame(vec![], &mut program(&mut ui));
    rig.frame(vec![ctrl_i()], &mut program(&mut ui));
    let m = ui.doc.mask(id).expect("mask");
    assert_eq!(m.value(0, 0), 255);
    assert_eq!(m.value(5, 5), 0);
    assert_eq!(ui.history.len(), steps + 1);
    ui.undo();
    assert_eq!(ui.doc.mask(id).unwrap().value(5, 5), 255);
    // Without a mask nothing changes, and the status line says why.
    ui.delete_mask();
    let steps = ui.history.len();
    ui.message = None;
    rig.frame(vec![ctrl_i()], &mut program(&mut ui));
    assert_eq!(ui.history.len(), steps);
    assert!(ui.message.as_deref().unwrap_or("").contains("no mask"));
    // Rebound, the new key does it and Ctrl+I no longer does.
    with_mask(&mut ui, id);
    let _ = ui
        .keymap
        .set(Action::InvertMask, Some(Shortcut::ctrl_shift(egui::Key::M)));
    let steps = ui.history.len();
    rig.frame(vec![ctrl_i()], &mut program(&mut ui));
    assert_eq!(ui.history.len(), steps);
    rig.frame(
        vec![key(
            egui::Key::M,
            egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
        )],
        &mut program(&mut ui),
    );
    assert_eq!(ui.history.len(), steps + 1);
}

#[test]
fn while_text_is_edited_ctrl_i_stays_italic() {
    let mut ui = crate::textclick_tests::with_fonts();
    let id = crate::textclick_tests::text_layer(&mut ui, "Words");
    with_mask(&mut ui, id);
    ui.tool = crate::persona::Tool::Text;
    ui.edit_text_at(id, (110.0, 120.0));
    assert!(ui.text_session.is_some());
    ui.text_edit(crate::textui::EditOp::SelectAll);
    let mut rig = Rig::new();
    rig.frame(vec![], &mut program(&mut ui));
    rig.frame(vec![ctrl_i()], &mut program(&mut ui));
    let s = ui.text_session.as_ref().expect("still editing");
    assert!(
        s.data.spans.iter().any(|sp| sp.style.italic == Some(true)),
        "the letters became italic"
    );
    assert_eq!(
        ui.doc.mask(id).expect("mask").value(5, 5),
        255,
        "the mask is untouched"
    );
}
