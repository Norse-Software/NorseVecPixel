//! Editing text on the canvas with the mouse (press puts the caret, drag selects, double- and
//! triple-click, the Move tool's double-click) and the text colour controls (full picker, hex
//! field, one undo step per pick).

use nvp_core::LayerId;

use crate::app::Ui;
use crate::persona::Tool;

pub(crate) fn with_fonts() -> Ui {
    let mut ui = Ui::new();
    ui.saved_revision = ui.doc.revision();
    ui.doc = nvp_core::Document::new(600, 400, 72.0);
    ui.history = nvp_core::History::new();
    let mut lib = nvp_text::FontLibrary::empty();
    lib.add_font_data(include_bytes!("../../nvp-text/tests/fonts/DejaVuSans.ttf").to_vec());
    ui.set_fonts(lib);
    // 100 %, page in the middle of a 1000 x 900 canvas: screen = canvas point + (200, 250).
    ui.view.zoom = 1.0;
    ui.view.pan = egui::Vec2::ZERO;
    ui.view.pending = None;
    ui
}

/// A finished text layer with its box corner at (100, 100).
pub(crate) fn text_layer(ui: &mut Ui, text: &str) -> LayerId {
    ui.begin_text(None, (100.0, 100.0));
    let s = ui.text_session.as_mut().expect("session");
    s.data.text = text.into();
    s.data.family = "DejaVu Sans".into();
    s.data.size = 48.0;
    ui.update_text(false);
    ui.finish_text(true);
    ui.selected.expect("the new text is selected")
}

pub(crate) fn screen(p: (f32, f32)) -> egui::Pos2 {
    egui::pos2(p.0 + 200.0, p.1 + 250.0)
}

/// Drives the window parts that matter, one frame per call, with a clock.
pub(crate) struct Driver {
    pub(crate) ctx: egui::Context,
    pub(crate) time: f64,
}

impl Driver {
    pub(crate) fn new() -> Self {
        Self {
            ctx: egui::Context::default(),
            time: 1.0,
        }
    }

    pub(crate) fn frame(&mut self, ui: &mut Ui, events: Vec<egui::Event>) {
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
            crate::textui::typing(u.ctx(), ui);
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(u, |u| crate::canvas::show(u, ui));
        });
        out.textures_delta.clear();
    }

    pub(crate) fn button(p: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos: p,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    pub(crate) fn press(&mut self, ui: &mut Ui, at: (f32, f32)) {
        let p = screen(at);
        self.frame(ui, vec![egui::Event::PointerMoved(p)]);
        self.frame(ui, vec![Self::button(p, true)]);
    }

    pub(crate) fn move_to(&mut self, ui: &mut Ui, at: (f32, f32)) {
        self.frame(ui, vec![egui::Event::PointerMoved(screen(at))]);
    }

    pub(crate) fn release(&mut self, ui: &mut Ui, at: (f32, f32)) {
        self.frame(ui, vec![Self::button(screen(at), false)]);
        self.frame(ui, vec![]);
    }

    pub(crate) fn click(&mut self, ui: &mut Ui, at: (f32, f32)) {
        self.press(ui, at);
        self.frame(ui, vec![Self::button(screen(at), false)]);
    }
}

/// The selected byte range and the caret of the text being edited.
fn selection(ui: &Ui) -> (std::ops::Range<usize>, usize) {
    let lay = ui.edit_layout().expect("a text is being edited");
    let s = ui.text_session.as_ref().expect("session");
    (lay.range(s.sel), lay.focus_index(s.sel))
}

#[test]
fn a_press_on_text_with_the_text_tool_edits_it_with_the_caret_there() {
    let mut ui = with_fonts();
    let id = text_layer(&mut ui, "Hello world");
    ui.tool = Tool::Text;
    let mut d = Driver::new();
    // Just right of the H: the caret goes there, not to the end of the text.
    d.press(&mut ui, (104.0, 130.0));
    let s = ui.text_session.as_ref().expect("the press started editing");
    assert_eq!(s.layer, id);
    let (range, caret) = selection(&ui);
    assert!(range.is_empty());
    assert!(caret <= 1, "caret at the press, not at the end: {caret}");
    d.release(&mut ui, (104.0, 130.0));
}

#[test]
fn press_and_drag_selects_letters_at_once_and_beyond_the_box() {
    let mut ui = with_fonts();
    text_layer(&mut ui, "Hello world");
    ui.tool = Tool::Text;
    let mut d = Driver::new();
    // The very first press on the text already selects while dragging (no click first).
    d.press(&mut ui, (102.0, 130.0));
    d.move_to(&mut ui, (112.0, 130.0));
    d.move_to(&mut ui, (180.0, 130.0));
    let (range, _) = selection(&ui);
    assert_eq!(range.start, 0);
    assert!(range.end >= 3, "the drag selected letters: {range:?}");
    // Leaving the box on the right keeps selecting, up to the end of the line.
    d.move_to(&mut ui, (580.0, 130.0));
    d.release(&mut ui, (580.0, 130.0));
    let (range, _) = selection(&ui);
    assert_eq!(range, 0..11, "dragged past the box: the whole line");
    assert!(!ui.text_session.as_ref().expect("session").dragging);
}

#[test]
fn a_drag_from_a_part_of_the_box_without_ink_selects_too() {
    let mut ui = with_fonts();
    let id = text_layer(&mut ui, "ace ace");
    ui.tool = Tool::Text;
    ui.begin_text(Some(id), (0.0, 0.0));
    // Above the small letters but inside the text box (the old test used the inked pixels and
    // took this press as one outside the text: editing was finished and started again).
    let ink = ui.doc.canvas_bounds(id).expect("ink");
    let y = 103.0;
    assert!(y < ink.y0, "the press is above the ink: {} < {}", y, ink.y0);
    let steps = ui.history.len();
    let mut d = Driver::new();
    d.press(&mut ui, (103.0, y));
    d.move_to(&mut ui, (170.0, y));
    d.release(&mut ui, (170.0, y));
    let (range, _) = selection(&ui);
    assert!(!range.is_empty(), "letters selected: {range:?}");
    assert_eq!(
        ui.history.len(),
        steps,
        "the editing was not finished and restarted"
    );
}

#[test]
fn double_click_selects_a_word_triple_click_the_line_and_ctrl_a_everything() {
    let mut ui = with_fonts();
    let id = text_layer(&mut ui, "Hello world");
    ui.tool = Tool::Text;
    ui.begin_text(Some(id), (0.0, 0.0));
    let mut d = Driver::new();
    let at = (130.0, 130.0);
    d.click(&mut ui, at);
    d.click(&mut ui, at);
    d.frame(&mut ui, vec![]);
    assert_eq!(selection(&ui).0, 0..5, "double-click: the word");
    d.click(&mut ui, at);
    d.frame(&mut ui, vec![]);
    assert_eq!(selection(&ui).0, 0..11, "triple-click: the line");
    // Click somewhere else to drop the selection, then Ctrl+A.
    d.frame(&mut ui, vec![]);
    ui.text_edit(crate::textui::EditOp::Move(
        nvp_text::Motion::TextEnd,
        false,
    ));
    assert!(selection(&ui).0.is_empty());
    let key = egui::Event::Key {
        key: egui::Key::A,
        physical_key: Some(egui::Key::A),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    };
    d.frame(&mut ui, vec![key]);
    assert_eq!(selection(&ui).0, 0..11, "Ctrl+A: all of the text");
}

#[test]
fn a_double_click_with_the_move_tool_edits_with_the_caret_where_clicked() {
    let mut ui = with_fonts();
    let id = text_layer(&mut ui, "Hello world");
    ui.tool = Tool::Move;
    ui.selected = None;
    let mut d = Driver::new();
    let at = (190.0, 130.0);
    d.click(&mut ui, at);
    d.click(&mut ui, at);
    d.frame(&mut ui, vec![]);
    assert_eq!(ui.tool, Tool::Text);
    let s = ui.text_session.as_ref().expect("editing started");
    assert_eq!(s.layer, id);
    let (range, caret) = selection(&ui);
    assert!(range.is_empty(), "a caret, no selected word: {range:?}");
    assert!(
        caret > 0 && caret < 11,
        "the caret is where the double-click was: {caret}"
    );
    // The text did not move.
    assert_eq!(ui.doc.text(id).expect("text").text, "Hello world");
}

#[test]
fn the_options_bar_colour_is_one_undo_step_per_pick_and_live() {
    let mut ui = with_fonts();
    let id = text_layer(&mut ui, "Hello");
    let steps = ui.history.len();
    let red = [200, 10, 10, 255];
    // A drag across the picker: three live changes, one step.
    for c in [[10, 10, 10, 255], [100, 10, 10, 255], red] {
        ui.set_text_colour(c);
        assert_eq!(ui.doc.text(id).expect("text").color, c, "live");
    }
    ui.end_text_colour();
    assert_eq!(ui.history.len(), steps + 1);
    // The next pick is another step.
    ui.set_text_colour([0, 0, 255, 255]);
    ui.end_text_colour();
    assert_eq!(ui.history.len(), steps + 2);
    ui.undo();
    assert_eq!(ui.doc.text(id).expect("text").color, red);
    ui.undo();
    assert_eq!(ui.doc.text(id).expect("text").color, [0, 0, 0, 255]);
}

#[test]
fn while_editing_the_colour_goes_to_the_selected_letters_or_to_all() {
    let mut ui = with_fonts();
    let id = text_layer(&mut ui, "Hello world");
    ui.begin_text(Some(id), (0.0, 0.0));
    let green = [0, 160, 0, 255];
    ui.set_text_colour(green);
    let s = ui.text_session.as_ref().expect("session");
    assert_eq!(s.data.color, green, "no selection: the whole layer");
    // Select "Hello" and colour it alone.
    let lay = ui.edit_layout().expect("layout");
    let word = lay.at_index(0);
    let word = lay.motion(word, nvp_text::Motion::WordRight, true);
    ui.text_session.as_mut().expect("session").sel = word;
    let red = [220, 0, 0, 255];
    assert_eq!(ui.text_colour_now(), Some(green));
    ui.set_text_colour(red);
    assert_eq!(ui.text_colour_now(), Some(red));
    let s = ui.text_session.as_ref().expect("session");
    assert_eq!(s.data.color, green, "the layer keeps its colour");
    assert_eq!(s.data.style_at(0).color, Some(red));
    assert_ne!(s.data.style_at(8).color, Some(red));
    ui.finish_text(true);
    assert_eq!(ui.doc.text(id).expect("text").style_at(1).color, Some(red));
}

#[test]
fn the_hex_field_takes_a_pasted_or_typed_code() {
    assert_eq!(
        crate::colorui::last_code("#000000#12AB34"),
        Some([0x12, 0xab, 0x34])
    );
    assert_eq!(
        crate::colorui::last_code("color: 12ab34;"),
        Some([0x12, 0xab, 0x34])
    );
    assert_eq!(crate::colorui::last_code("#12ab3"), None);
    assert_eq!(crate::colorui::last_code("#12ab345"), None);

    let ctx = egui::Context::default();
    let id = egui::Id::new("hex_test");
    let mut rgb = [0u8, 0, 0];
    let run = |events: Vec<egui::Event>, rgb: &mut [u8; 3]| {
        let mut got = crate::colorui::Picked::default();
        let raw = egui::RawInput {
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |u| {
            egui::CentralPanel::default().show(u, |u| {
                got = crate::colorui::hex_field(u, id, rgb);
            });
        });
        out.textures_delta.clear();
        got
    };
    run(vec![], &mut rgb);
    ctx.memory_mut(|m| m.request_focus(id.with("edit")));
    run(vec![], &mut rgb);
    // Ctrl+V while the field has the keyboard (the old code is selected when it gets focus,
    // and even pasted after it the last full code wins).
    let got = run(vec![egui::Event::Paste("#12AB34".into())], &mut rgb);
    assert!(got.changed);
    assert_eq!(rgb, [0x12, 0xab, 0x34]);
    // A short code is taken on Enter, which also ends the pick.
    run(
        vec![
            egui::Event::Key {
                key: egui::Key::A,
                physical_key: Some(egui::Key::A),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            },
            egui::Event::Text("f80".into()),
        ],
        &mut rgb,
    );
    let got = run(
        vec![egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: Some(egui::Key::Enter),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
        &mut rgb,
    );
    assert!(got.finished);
    assert_eq!(rgb, [0xff, 0x88, 0x00]);
}

#[test]
fn the_colour_popup_and_the_hex_field_have_names_for_screen_readers() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut c = [10u8, 20, 30, 255];
    let mut frame = |events: Vec<egui::Event>| {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 800.0),
            )),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |u| {
            egui::CentralPanel::default().show(u, |u| {
                crate::colorui::colour_row(u, "Text colour", &mut c);
            });
        });
        out.textures_delta.clear();
        out
    };
    let out = frame(vec![]);
    let update = out.platform_output.accesskit_update.expect("accesskit");
    let names: Vec<String> = update
        .nodes
        .iter()
        .filter_map(|(_, n)| n.label().map(str::to_string))
        .collect();
    assert!(names.iter().any(|n| n == "Text colour"), "{names:?}");
    assert!(names.iter().any(|n| n == "Hex colour"), "{names:?}");
    // Open the popup: the picker is there and its number fields are named.
    let button = update
        .nodes
        .iter()
        .find(|(_, n)| n.label() == Some("Text colour"))
        .and_then(|(_, n)| n.bounds())
        .expect("button bounds");
    let p = egui::pos2(
        ((button.x0 + button.x1) / 2.0) as f32,
        ((button.y0 + button.y1) / 2.0) as f32,
    );
    let b = |pressed| egui::Event::PointerButton {
        pos: p,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame(vec![egui::Event::PointerMoved(p), b(true), b(false)]);
    let out = frame(vec![]);
    let update = out.platform_output.accesskit_update.expect("accesskit");
    let names: Vec<String> = update
        .nodes
        .iter()
        .filter_map(|(_, n)| n.label().map(str::to_string))
        .collect();
    assert!(
        names.iter().filter(|n| *n == "Hex colour").count() >= 2,
        "the popup has its own hex field: {names:?}"
    );
    assert!(names.iter().any(|n| n == "Wheel"), "{names:?}");
}

/// One frame of a 1280 x 720 program with the text pass, the canvas and the Text window.
/// Returns the names and screen bounds AccessKit saw (when it is on).
fn small_screen_frame(
    ctx: &egui::Context,
    ui: &mut Ui,
    events: Vec<egui::Event>,
) -> Vec<(String, egui::Rect)> {
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 720.0),
        )),
        events,
        ..Default::default()
    };
    let mut out = ctx.run_ui(raw, |u| {
        crate::textui::typing(u.ctx(), ui);
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(u, |u| crate::canvas::show(u, ui));
        crate::textui::editor(u.ctx(), ui);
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

fn named(nodes: &[(String, egui::Rect)], name: &str) -> egui::Rect {
    nodes
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, r)| *r)
        .unwrap_or_else(|| panic!("{name} in {nodes:?}"))
}

#[test]
fn the_text_window_fits_a_1280_by_720_screen_and_its_tabs_scroll_inside() {
    let mut ui = with_fonts();
    ui.tool = Tool::Text;
    ui.begin_text(None, (100.0, 50.0));
    {
        // Every optional row shown: a fixed frame, an outline and a shadow.
        let s = ui.text_session.as_mut().expect("session");
        s.frame.auto_size = false;
        s.data.outline = Some(nvp_core::TextOutline {
            width: 2.0,
            color: [255, 255, 255, 255],
        });
        s.data.shadow = Some(nvp_core::TextShadow {
            dx: 2.0,
            dy: 2.0,
            blur: 2.0,
            color: [0, 0, 0, 170],
        });
    }
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut nodes = Vec::new();
    for _ in 0..4 {
        nodes = small_screen_frame(&ctx, &mut ui, vec![]);
    }
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 720.0));
    let win = ctx
        .memory(|m| m.area_rect(egui::Id::new("text_editor")))
        .expect("the Text window is shown");
    assert!(screen.contains_rect(win), "{win:?} inside {screen:?}");
    for name in [
        "Done",
        "Cancel",
        "Close",
        "Font size",
        "Bold",
        "Text colour",
    ] {
        let r = named(&nodes, name);
        assert!(
            win.contains_rect(r),
            "{name} {r:?} inside the window {win:?}"
        );
    }
    // The rarer groups are tabs: only the open one (Effects) is in the window, and what does
    // not fit in its body scrolls inside it instead of making the window taller than the screen.
    assert!(
        !nodes.iter().any(|(n, _)| n == "heading or layer"),
        "the Fields tab is closed"
    );
    let tab = named(&nodes, "Shadow angle");
    assert!(win.contains_rect(tab), "{tab:?} inside the window");
}

#[test]
fn typing_and_esc_on_the_canvas_reach_the_text_while_its_window_is_open() {
    let mut ui = with_fonts();
    ui.tool = Tool::Text;
    ui.begin_text(None, (100.0, 50.0));
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut nodes = Vec::new();
    for _ in 0..3 {
        nodes = small_screen_frame(&ctx, &mut ui, vec![]);
    }
    assert!(
        !crate::dialogshell::blocks_shortcuts(&ctx),
        "a tool window does not hold the keyboard"
    );
    small_screen_frame(&ctx, &mut ui, vec![egui::Event::Text("Hi".into())]);
    small_screen_frame(&ctx, &mut ui, vec![egui::Event::Text("!".into())]);
    assert_eq!(
        ui.text_session.as_ref().expect("still typing").data.text,
        "Hi!",
        "the letters reached the text on the canvas"
    );
    // A click on a chip of the window changes the look and the typing goes on afterwards.
    let bold = named(&nodes, "Bold").center();
    let b = |pressed| egui::Event::PointerButton {
        pos: bold,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    small_screen_frame(&ctx, &mut ui, vec![egui::Event::PointerMoved(bold)]);
    small_screen_frame(&ctx, &mut ui, vec![b(true)]);
    small_screen_frame(&ctx, &mut ui, vec![b(false)]);
    {
        let d = &ui.text_session.as_ref().expect("session").data;
        assert!(
            d.bold || d.style_at(0).bold == Some(true),
            "the Bold chip made the text bold"
        );
    }
    small_screen_frame(&ctx, &mut ui, vec![egui::Event::Text("?".into())]);
    assert_eq!(
        ui.text_session.as_ref().expect("still typing").data.text,
        "Hi!?"
    );
    // Esc goes to the text (it finishes it), not to the window.
    let steps = ui.history.len();
    small_screen_frame(
        &ctx,
        &mut ui,
        vec![crate::colourfield_tests::key(
            egui::Key::Escape,
            egui::Modifiers::NONE,
        )],
    );
    assert!(ui.text_session.is_none(), "Esc finished the editing");
    assert_eq!(ui.history.len(), steps + 1, "one undo step for the text");
    let id = ui.selected.expect("the new text is selected");
    assert_eq!(ui.doc.text(id).expect("text").text, "Hi!?");
}
