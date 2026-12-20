//! Undo always takes back the newest change first: changes still being made (a text being
//! edited, a colour pick in a popup, a slider being dragged) are not yet in the history, and
//! Ctrl+Z must not jump over them to an older step of another layer.

use crate::app::Ui;
use crate::colourfield_tests::{Rig, key};
use nvp_core::{LayerId, TextOutline};

/// The program's order in one frame: the shortcuts, then the Text window, the options bar and
/// the canvas.
fn program(ui: &mut Ui) -> impl FnMut(&mut egui::Ui) + '_ {
    move |root| {
        let ctx = root.ctx().clone();
        crate::app::shortcuts(&ctx, ui);
        ui.settle_live_edits(&ctx);
        ui.poll_text_redraw();
        crate::textui::editor(&ctx, ui);
        crate::effectsui::window(&ctx, ui);
        egui::Panel::top("bar").show(root, |u| {
            u.horizontal(|u| crate::textui::options_colour(u, ui));
        });
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(root, |u| crate::canvas::show(u, ui));
    }
}

fn ctrl_z() -> egui::Event {
    key(egui::Key::Z, egui::Modifiers::COMMAND)
}

/// Two text layers; A got an outline as its own undo step (the newest one in the history).
fn two_texts() -> (Ui, LayerId, LayerId) {
    let mut ui = crate::textclick_tests::with_fonts();
    let a = crate::textclick_tests::text_layer(&mut ui, "Alpha");
    let b = crate::textclick_tests::text_layer(&mut ui, "Beta");
    let mut d = ui.doc.text(a).cloned().expect("text");
    d.outline = Some(TextOutline {
        width: 3.0,
        color: [255, 255, 200, 255],
    });
    ui.apply_text_data(a, d, "Outline");
    assert!(ui.doc.text(a).expect("a").outline.is_some());
    (ui, a, b)
}

/// The colour the text being edited has for all its letters.
fn session_colour(ui: &Ui) -> [u8; 4] {
    ui.text_session.as_ref().expect("editing").data.color
}

/// The Text window's colour field, with the program's shortcuts running.
fn type_colour(rig: &mut Rig, ui: &mut Ui, code: &str) {
    for _ in 0..3 {
        rig.frame(vec![], &mut program(ui));
    }
    let hex = *rig
        .all("Hex colour")
        .iter()
        .max_by(|a, b| a.top().total_cmp(&b.top()))
        .expect("the Text window's hex field");
    rig.click(hex.center(), &mut program(ui));
    rig.frame(vec![egui::Event::Text(code.into())], &mut program(ui));
    rig.frame(
        vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
        &mut program(ui),
    );
}

#[test]
fn ctrl_z_takes_back_the_colour_of_the_text_being_edited_not_the_outline_of_another_text() {
    let (mut ui, a, b) = two_texts();
    ui.tool = crate::persona::Tool::Text;
    ui.begin_text(Some(b), (0.0, 0.0));
    let mut rig = Rig::new();
    type_colour(&mut rig, &mut ui, "00a000");
    assert_eq!(session_colour(&ui), [0, 160, 0, 255], "the colour is live");
    // Ctrl+Z while the colour field may still have the keyboard.
    rig.frame(vec![ctrl_z()], &mut program(&mut ui));
    rig.frame(vec![], &mut program(&mut ui));
    assert!(
        ui.doc.text(a).expect("a").outline.is_some(),
        "the outline of the other text stays"
    );
    let now = ui
        .text_session
        .as_ref()
        .map_or_else(|| ui.doc.text(b).expect("b").color, |s| s.data.color);
    assert_eq!(now, [0, 0, 0, 255], "the colour of B is taken back");
    // The next Ctrl+Z goes on to the outline.
    rig.frame(vec![ctrl_z()], &mut program(&mut ui));
    rig.frame(vec![], &mut program(&mut ui));
    assert!(ui.doc.text(a).expect("a").outline.is_none());
}

#[test]
fn undo_from_the_menu_while_editing_takes_back_the_newest_change_of_the_editing_first() {
    let (mut ui, a, b) = two_texts();
    ui.begin_text(Some(b), (0.0, 0.0));
    // A colour pick (many live changes of one drag), then the end of the pick.
    for g in [40u8, 80, 120, 160] {
        ui.set_text_colour([0, g, 0, 255]);
    }
    ui.end_text_colour();
    // A second pick.
    ui.set_text_colour([0, 0, 200, 255]);
    ui.end_text_colour();
    ui.undo();
    assert_eq!(session_colour(&ui), [0, 160, 0, 255], "one step per pick");
    ui.undo();
    assert_eq!(session_colour(&ui), [0, 0, 0, 255]);
    assert!(ui.doc.text(a).expect("a").outline.is_some());
    ui.redo();
    assert_eq!(session_colour(&ui), [0, 160, 0, 255], "redo brings it back");
    ui.undo();
    // Nothing of the editing left to take back: the outline of A is next.
    ui.undo();
    assert!(ui.doc.text(a).expect("a").outline.is_none());
    assert_eq!(ui.doc.text(b).expect("b").color, [0, 0, 0, 255]);
}

#[test]
fn the_text_window_outline_and_colour_are_steps_of_their_own_while_editing() {
    let (mut ui, _a, b) = two_texts();
    ui.tool = crate::persona::Tool::Text;
    ui.begin_text(Some(b), (0.0, 0.0));
    let mut rig = Rig::new();
    for _ in 0..3 {
        rig.frame(vec![], &mut program(&mut ui));
    }
    // An outline through the window's Effects tab.
    let outline = rig.find("Outline");
    rig.click(outline.center(), &mut program(&mut ui));
    assert!(
        ui.text_session
            .as_ref()
            .expect("editing")
            .data
            .outline
            .is_some()
    );
    type_colour(&mut rig, &mut ui, "0000ff");
    ui.undo();
    let s = ui.text_session.as_ref().expect("editing");
    assert_eq!(s.data.color, [0, 0, 0, 255], "the colour goes first");
    assert!(s.data.outline.is_some(), "the outline stays");
    ui.undo();
    assert!(
        ui.text_session
            .as_ref()
            .expect("editing")
            .data
            .outline
            .is_none()
    );
}

#[test]
fn a_layer_effect_colour_still_being_picked_is_recorded_before_undo_runs() {
    let (mut ui, id) = crate::colourfield_tests::glowing();
    let before = crate::colourfield_tests::glow_colour(&ui, id);
    let steps = ui.history.len();
    ui.fx_open = true;
    let mut rig = Rig::new();
    for _ in 0..3 {
        rig.frame(vec![], &mut program(&mut ui));
    }
    let popup_hex =
        crate::colourfield_tests::open_popup(&mut rig, "Glow colour", &mut program(&mut ui));
    rig.click(popup_hex.center(), &mut program(&mut ui));
    rig.frame(
        vec![egui::Event::Text("00ff00".into())],
        &mut program(&mut ui),
    );
    assert_eq!(
        crate::colourfield_tests::glow_colour(&ui, id),
        [0.0, 1.0, 0.0]
    );
    assert_eq!(ui.history.len(), steps, "still being picked");
    // Ctrl+Z with the popup open: the pick is taken back, not the glow made before it.
    rig.frame(vec![ctrl_z()], &mut program(&mut ui));
    assert_eq!(crate::colourfield_tests::glow_colour(&ui, id), before);
    assert!(ui.doc.effects(id).is_some(), "the glow itself stays");
    ui.redo();
    assert_eq!(
        crate::colourfield_tests::glow_colour(&ui, id),
        [0.0, 1.0, 0.0]
    );
}

#[test]
fn adjustment_and_filter_changes_still_waiting_become_steps_before_undo() {
    let mut ui = crate::textclick_tests::with_fonts();
    let blur = ui
        .doc
        .add_filter_layer(None, "Blur", nvp_core::Filter::GaussianBlur { radius: 2.0 })
        .expect("filter");
    let older = ui.history.len();
    let a = crate::textclick_tests::text_layer(&mut ui, "A");
    assert_eq!(ui.history.len(), older + 1);
    // A slider drag of the filter, not finished yet.
    ui.filter_edit = Some((blur, ui.doc.filter(blur).cloned().expect("f")));
    let _ = ui
        .doc
        .set_filter(blur, nvp_core::Filter::GaussianBlur { radius: 9.0 });
    ui.undo();
    assert_eq!(
        ui.doc.filter(blur).cloned(),
        Some(nvp_core::Filter::GaussianBlur { radius: 2.0 })
    );
    assert!(ui.doc.text(a).is_some(), "the text made before stays");
}

/// Waits for the background redraw of the text being edited to be taken in.
fn wait_for_redraw(ui: &mut Ui) {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while ui.poll_text_redraw() {
        assert!(std::time::Instant::now() < until, "the redraw finished");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

/// Whether the picture of layer `id` has an opaque pixel near `c`.
fn picture_has(ui: &Ui, id: LayerId, c: [u8; 3]) -> bool {
    let img = ui.doc.pixels(id).expect("pixels");
    (0..img.height()).any(|y| {
        (0..img.width()).any(|x| {
            let p = img.pixel(x, y);
            p[3] > 200
                && p[..3]
                    .iter()
                    .zip(c)
                    .all(|(a, b)| (i32::from(*a) - i32::from(b)).abs() < 40)
        })
    })
}

#[test]
fn a_slow_text_is_redrawn_in_the_background_and_shows_the_newest_colour() {
    let (mut ui, _a, b) = two_texts();
    ui.begin_text(Some(b), (0.0, 0.0));
    ui.text_redraw.always_background = true;
    // A pick moving fast: the changes come quicker than the worker draws.
    for g in [40u8, 80, 120, 160, 200] {
        ui.set_text_colour([0, g, 0, 255]);
    }
    assert!(ui.text_redraw.job.is_some(), "drawn on the worker thread");
    wait_for_redraw(&mut ui);
    assert!(picture_has(&ui, b, [0, 200, 0]), "the newest colour shows");
    assert!(!picture_has(&ui, b, [0, 40, 0]), "no older picture is left");
    ui.end_text_colour();
    // Undo while a redraw for the newer state is still running: the old picture must not come
    // back over the undone state.
    ui.set_text_colour([0, 0, 220, 255]);
    ui.undo();
    wait_for_redraw(&mut ui);
    assert_eq!(session_colour(&ui), [0, 200, 0, 255]);
    assert!(picture_has(&ui, b, [0, 200, 0]));
    assert!(
        !picture_has(&ui, b, [0, 0, 220]),
        "the undone colour is gone"
    );
    ui.finish_text(true);
    assert_eq!(ui.doc.text(b).expect("b").color, [0, 200, 0, 255]);
    assert!(picture_has(&ui, b, [0, 200, 0]));
}

#[test]
fn the_text_window_redraws_a_slow_text_without_holding_the_frame() {
    let (mut ui, _a, b) = two_texts();
    ui.tool = crate::persona::Tool::Text;
    ui.begin_text(Some(b), (0.0, 0.0));
    ui.text_redraw.always_background = true;
    let mut rig = Rig::new();
    type_colour(&mut rig, &mut ui, "a00000");
    // The frames go on while the worker draws; the picture arrives in a later frame.
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while ui.text_redraw.job.is_some() {
        assert!(std::time::Instant::now() < until);
        rig.frame(vec![], &mut program(&mut ui));
    }
    assert!(picture_has(&ui, b, [160, 0, 0]));
}

/// How long one live change of a big text costs: the redraw of its picture and a frame of the
/// program. `cargo test -p nvp-ui --release --lib text_pick_cost -- --ignored --nocapture`
#[test]
#[ignore]
fn text_pick_cost() {
    let mut ui = crate::textclick_tests::with_fonts();
    ui.doc = nvp_core::Document::new(3840, 2160, 72.0);
    ui.history = nvp_core::History::new();
    let id = crate::textclick_tests::text_layer(&mut ui, "Big title\nsecond line\nthird");
    let mut d = ui.doc.text(id).cloned().expect("text");
    d.size = 320.0;
    d.outline = Some(TextOutline {
        width: 12.0,
        color: [255, 255, 255, 255],
    });
    d.shadow = Some(nvp_core::TextShadow {
        dx: 10.0,
        dy: 10.0,
        blur: 24.0,
        color: [0, 0, 0, 160],
    });
    ui.apply_text_data(id, d, "Big");
    ui.tool = crate::persona::Tool::Text;
    ui.begin_text(Some(id), (0.0, 0.0));
    let mut rig = Rig::new();
    for _ in 0..3 {
        rig.frame(vec![], &mut program(&mut ui));
    }
    let n = 10;
    let t = std::time::Instant::now();
    for i in 0..n {
        ui.set_text_colour([0, (i * 20) as u8, 0, 255]);
    }
    eprintln!("set_text_colour (redraw): {:?} each", t.elapsed() / n);
    let img = ui.doc.pixels(id).expect("pixels");
    eprintln!(
        "picture {} x {}, error {:?}",
        img.width(),
        img.height(),
        ui.text_session.as_ref().and_then(|s| s.error_text())
    );
    let t = std::time::Instant::now();
    for i in 0..n {
        ui.text_session.as_mut().expect("editing").data.color = [(i * 20) as u8, 0, 0, 255];
        ui.update_text(false);
    }
    eprintln!("update_text: {:?} each", t.elapsed() / n);
    let t = std::time::Instant::now();
    for _ in 0..n {
        rig.frame(vec![], &mut program(&mut ui));
    }
    eprintln!("program frame without a change: {:?} each", t.elapsed() / n);
    // The same pick with the redraw on the worker thread: what one frame of the drag costs.
    ui.text_redraw.always_background = true;
    let t = std::time::Instant::now();
    for i in 0..n {
        ui.set_text_colour([0, 0, (i * 20) as u8, 255]);
        rig.frame(vec![], &mut program(&mut ui));
    }
    eprintln!(
        "frame of a pick, redraw in the background: {:?} each",
        t.elapsed() / n
    );
    wait_for_redraw(&mut ui);
}
