//! A click or drag with the Text tool starts typing at once, and the big Text window does not
//! open over the canvas unless it is asked for.

use crate::app::Ui;
use crate::persona::{Persona, Tool};
use crate::textclick_tests::{Driver, with_fonts};

fn window_shown(d: &mut Driver, ui: &mut Ui) -> bool {
    d.frame(ui, vec![]);
    let ctx = d.ctx.clone();
    d.time += 0.03;
    let now = d.time;
    let mut out = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000.0, 900.0),
            )),
            time: Some(now),
            ..Default::default()
        },
        |u| crate::textui::editor(u.ctx(), ui),
    );
    out.textures_delta.clear();
    ctx.memory(|m| m.area_rect(egui::Id::new("text_editor")))
        .is_some()
}

fn vector_text_tool() -> Ui {
    let mut ui = with_fonts();
    ui.persona = Persona::Vector;
    ui.tool = Tool::Text;
    ui
}

#[test]
fn a_click_starts_typing_at_once_without_the_text_window() {
    let mut ui = vector_text_tool();
    let mut d = Driver::new();
    d.click(&mut ui, (100.0, 100.0));
    d.frame(&mut ui, vec![]);
    assert!(ui.text_session.is_some(), "typing started on the click");
    assert!(ui.text_window_hidden);
    assert!(!window_shown(&mut d, &mut ui), "the Text window stays shut");
    ui.text_edit(crate::textui::EditOp::Insert("Hi".into()));
    assert_eq!(ui.text_session.as_ref().expect("session").data.text, "Hi");

    // Asking for the window (the options bar's Text settings) opens it.
    ui.text_window_hidden = false;
    assert!(
        window_shown(&mut d, &mut ui),
        "the window opens when asked for"
    );
}

#[test]
fn a_drag_makes_a_frame_and_types_into_it_without_the_text_window() {
    let mut ui = vector_text_tool();
    ui.tool = Tool::TextFrame;
    let mut d = Driver::new();
    d.press(&mut ui, (100.0, 100.0));
    d.move_to(&mut ui, (220.0, 160.0));
    d.release(&mut ui, (220.0, 160.0));
    assert!(ui.text_session.is_some(), "typing started in the new frame");
    assert!(!window_shown(&mut d, &mut ui));
}

#[test]
fn starting_text_from_a_menu_still_shows_the_window() {
    let mut ui = vector_text_tool();
    let mut d = Driver::new();
    ui.begin_text(None, (20.0, 20.0));
    assert!(!ui.text_window_hidden);
    assert!(window_shown(&mut d, &mut ui));
}
