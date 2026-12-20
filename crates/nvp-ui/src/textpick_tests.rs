//! The text colour dropper (picking from the picture while text is edited), the text opacity
//! control, and a plain click on the empty ground round the page with the Text tool.

use crate::app::Ui;
use crate::eyedropper::{PickRequest, Sample};
use crate::persona::Tool;
use crate::textclick_tests::{Driver, text_layer, with_fonts};

/// A finished pick at canvas pixel (10, 10) of colour `c`.
fn picked(ui: &mut Ui, c: [u8; 4]) {
    let req = PickRequest {
        x: 10,
        y: 10,
        commit: true,
        finished: true,
        keep: false,
        want_grid: false,
    };
    ui.eyedropper_result(req, Some(Sample::flat(c)));
}

/// Edits the text of `id` with its first word selected.
fn edit_with_first_word(ui: &mut Ui, id: nvp_core::LayerId) {
    ui.tool = Tool::Text;
    ui.begin_text(Some(id), (0.0, 0.0));
    let lay = ui.edit_layout().expect("layout");
    let word = lay.motion(lay.at_index(0), nvp_text::Motion::WordRight, true);
    ui.text_session.as_mut().expect("session").sel = word;
}

#[test]
fn the_dropper_colours_the_selected_letters_and_editing_goes_on() {
    let mut ui = with_fonts();
    let id = text_layer(&mut ui, "Hello world");
    edit_with_first_word(&mut ui, id);
    // Half see-through letters keep their opacity: the pick only sets red, green and blue.
    ui.set_text_colour([0, 0, 0, 128]);
    ui.end_text_colour();
    let undo_before = ui.text_session.as_ref().expect("session").can_undo();
    assert!(undo_before);
    let steps = undo_steps(&ui);

    ui.start_text_pick();
    assert!(ui.eyedropper.text_pick);
    assert_eq!(ui.tool, Tool::Text, "the Text tool stays");
    assert!(ui.text_session.is_some(), "editing goes on");

    // A click on the page samples instead of moving the caret.
    let sel = selected_range(&ui);
    let mut d = Driver::new();
    d.click(&mut ui, (400.0, 300.0));
    d.frame(&mut ui, vec![]);
    assert!(
        ui.eyedropper.request.is_some(),
        "the click asked for the colour under it"
    );
    assert!(
        selected_range(&ui) == sel,
        "the caret and selection did not move"
    );

    // The answer arrives (the GPU read-back is done by the window).
    picked(&mut ui, [10, 200, 30, 255]);
    assert!(
        !ui.eyedropper.text_pick,
        "one pick, then the dropper is done"
    );
    let s = ui.text_session.as_ref().expect("still editing");
    assert_eq!(s.data.style_at(0).color, Some([10, 200, 30, 128]));
    assert_ne!(s.data.style_at(8).color.unwrap_or(s.data.color)[1], 200);
    assert_eq!(undo_steps(&ui), steps + 1, "one undo step for the pick");
    // Typing goes on in the same text.
    ui.text_edit(crate::textui::EditOp::Move(
        nvp_text::Motion::TextEnd,
        false,
    ));
    ui.text_edit(crate::textui::EditOp::Insert("!".into()));
    assert_eq!(
        ui.text_session.as_ref().expect("session").data.text,
        "Hello world!"
    );
    ui.finish_text(true);
    assert_eq!(
        ui.doc.text(id).expect("text").style_at(1).color,
        Some([10, 200, 30, 128])
    );
}

/// The selected byte range of the text being edited.
fn selected_range(ui: &Ui) -> std::ops::Range<usize> {
    let lay = ui.edit_layout().expect("layout");
    lay.range(ui.text_session.as_ref().expect("session").sel)
}

/// How many undo steps the text being edited holds.
fn undo_steps(ui: &Ui) -> usize {
    ui.text_session.as_ref().map_or(0, |s| s.undo_len())
}

#[test]
fn esc_ends_a_pick_and_the_text_is_still_edited() {
    let mut ui = with_fonts();
    let id = text_layer(&mut ui, "Hello");
    edit_with_first_word(&mut ui, id);
    ui.start_text_pick();
    let mut d = Driver::new();
    d.frame(
        &mut ui,
        vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    assert!(!ui.eyedropper.text_pick, "Esc ended the pick");
    assert!(ui.text_session.is_some(), "and not the editing");
    assert_eq!(ui.tool, Tool::Text);
}

#[test]
fn a_pick_for_a_selected_text_layer_is_one_history_step() {
    let mut ui = with_fonts();
    let id = text_layer(&mut ui, "Hello");
    ui.tool = Tool::Text;
    let steps = ui.history.len();
    ui.start_text_pick();
    picked(&mut ui, [0, 0, 250, 255]);
    assert_eq!(ui.doc.text(id).expect("text").color, [0, 0, 250, 255]);
    assert_eq!(ui.history.len(), steps + 1);
    ui.undo();
    assert_eq!(ui.doc.text(id).expect("text").color, [0, 0, 0, 255]);
}

#[test]
fn another_tool_drops_a_waiting_pick() {
    let mut ui = with_fonts();
    let id = text_layer(&mut ui, "Hello");
    edit_with_first_word(&mut ui, id);
    ui.start_text_pick();
    ui.tool = Tool::Brush;
    ui.forget_stale_panel_pick();
    assert!(!ui.eyedropper.text_pick);
}

#[test]
fn opacity_changes_only_the_alpha_of_each_letter() {
    let sheet = nvp_core::StyleSheet::default();
    let mut data = nvp_core::TextData {
        text: "Hello world".into(),
        color: [10, 20, 30, 255],
        ..Default::default()
    };
    data.apply_style(
        0..2,
        &nvp_core::SpanStyle {
            color: Some([200, 0, 0, 255]),
            ..Default::default()
        },
    );
    // The selection "llo w" crosses a red part and the layer's own colour.
    crate::textui::set_letter_alpha(&mut data, Some(1..7), 64, &sheet);
    assert_eq!(data.style_at(0).color, Some([200, 0, 0, 255]), "outside");
    assert_eq!(data.style_at(1).color, Some([200, 0, 0, 64]));
    assert_eq!(data.style_at(3).color, Some([10, 20, 30, 64]));
    assert_eq!(
        data.style_at(8).color.unwrap_or(data.color),
        [10, 20, 30, 255],
        "outside"
    );
    // All of the text.
    crate::textui::set_letter_alpha(&mut data, None, 128, &sheet);
    assert_eq!(data.color, [10, 20, 30, 128]);
    for i in 0..data.text.len() {
        assert_eq!(
            data.style_at(i).color.unwrap_or(data.color)[3],
            128,
            "at {i}"
        );
    }
    assert_eq!(
        data.style_at(0).color,
        Some([200, 0, 0, 128]),
        "red stays red"
    );
    // Percent and alpha round trip.
    for a in [0u8, 1, 64, 128, 147, 200, 255] {
        let back = crate::textui::alpha_of_percent(crate::textui::opacity_percent(a));
        assert!(back.abs_diff(a) <= 2, "{a} -> {back}");
    }
    assert_eq!(crate::textui::opacity_percent(255), 100);
    assert_eq!(crate::textui::alpha_of_percent(100), 255);
}

/// The names the screen reader sees in one frame of the Text window.
fn window_names(ui: &mut Ui) -> Vec<String> {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut names = Vec::new();
    for _ in 0..4 {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1600.0, 1000.0),
            )),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |u| crate::textui::editor(u.ctx(), ui));
        out.textures_delta.clear();
        names = out
            .platform_output
            .accesskit_update
            .map(|u| {
                u.nodes
                    .iter()
                    .filter_map(|(_, n)| n.label().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
    }
    names
}

#[test]
fn the_text_window_shows_the_dropper_and_the_opacity_in_the_character_group() {
    let mut ui = with_fonts();
    let id = text_layer(&mut ui, "Hello");
    ui.tool = Tool::Text;
    ui.begin_text(Some(id), (0.0, 0.0));
    let names = window_names(&mut ui);
    for name in ["Pick the text colour from the picture", "Text opacity"] {
        assert!(names.iter().any(|n| n == name), "{name} missing: {names:?}");
    }
}

#[test]
fn a_click_round_the_page_finishes_the_text_and_gives_the_move_tool() {
    let mut ui = with_fonts();
    let id = text_layer(&mut ui, "Hello");
    ui.tool = Tool::Text;
    ui.begin_text(Some(id), (0.0, 0.0));
    ui.set_text_colour([0, 120, 0, 255]);
    ui.end_text_colour();
    let layers = ui.doc.walk().len();
    let mut d = Driver::new();
    // Left of the page (the page spans 0..600 x 0..400).
    d.click(&mut ui, (-100.0, 50.0));
    d.frame(&mut ui, vec![]);
    assert!(ui.text_session.is_none(), "the Text window closed");
    assert_eq!(
        ui.doc.text(id).expect("text").color,
        [0, 120, 0, 255],
        "the change is kept"
    );
    assert_eq!(ui.tool, Tool::Move);
    assert_eq!(ui.doc.walk().len(), layers, "no new text out there");

    // Without a text being edited the Text tool goes back to Move too, making nothing.
    ui.tool = Tool::Text;
    d.click(&mut ui, (300.0, 450.0));
    d.frame(&mut ui, vec![]);
    assert_eq!(ui.tool, Tool::Move);
    assert!(ui.text_session.is_none());
    assert_eq!(ui.doc.walk().len(), layers);

    // On the page the Text tool still starts a new text.
    ui.tool = Tool::Text;
    d.click(&mut ui, (300.0, 300.0));
    assert!(
        ui.text_session.is_some(),
        "a click on the page starts a text"
    );
}

#[test]
fn a_click_round_the_page_leaves_drawing_tools_alone() {
    let mut ui = with_fonts();
    let mut d = Driver::new();
    for tool in [
        Tool::Brush,
        Tool::Pencil,
        Tool::Eraser,
        Tool::Pen,
        Tool::Shape,
    ] {
        ui.tool = tool;
        d.click(&mut ui, (-100.0, 50.0));
        d.frame(&mut ui, vec![]);
        assert_eq!(ui.tool, tool, "{tool:?} keeps working outside the page");
        // Leave whatever the tool started.
        crate::vectorui::finish_pen(&mut ui, false);
    }
}

#[test]
fn a_layer_sticking_out_of_the_page_is_not_empty_ground() {
    let mut ui = with_fonts();
    // A text that runs past the right edge of the page.
    ui.begin_text(None, (520.0, 100.0));
    let s = ui.text_session.as_mut().expect("session");
    s.data.text = "Hello world".into();
    s.data.family = "DejaVu Sans".into();
    s.data.size = 48.0;
    ui.update_text(false);
    ui.finish_text(true);
    let id = ui.selected.expect("text");
    assert!(!ui.outside_page_and_empty((640.0, 130.0)));
    assert!(ui.outside_page_and_empty((640.0, 380.0)));
    // A click on the part outside edits it, the Text tool stays.
    ui.tool = Tool::Text;
    let mut d = Driver::new();
    d.click(&mut ui, (640.0, 130.0));
    d.frame(&mut ui, vec![]);
    assert_eq!(ui.tool, Tool::Text);
    assert_eq!(ui.text_session.as_ref().map(|s| s.layer), Some(id));
}
