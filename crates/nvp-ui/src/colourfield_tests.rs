//! The colour fields with a real mouse and keyboard in simulated frames: the hex field replaces
//! its code when something is pasted (Ctrl+V or the right-click menu), the text colour reaches
//! the letters on every path, and layer effects, filters, adjustments and fill layers use the
//! one shared picker.

use crate::app::Ui;

/// Frames with a clock and AccessKit on, so controls are found by their names.
pub(crate) struct Rig {
    pub ctx: egui::Context,
    time: f64,
    nodes: Vec<(String, egui::Rect)>,
    pub out: Option<egui::FullOutput>,
}

pub(crate) fn key(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed: true,
        repeat: false,
        modifiers,
    }
}

impl Rig {
    pub fn new() -> Self {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        Self {
            ctx,
            time: 1.0,
            nodes: Vec::new(),
            out: None,
        }
    }

    /// One frame: `draw` puts the widgets up, then the edit menu runs as in the program.
    pub fn frame(&mut self, events: Vec<egui::Event>, draw: &mut dyn FnMut(&mut egui::Ui)) {
        self.time += 0.05;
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
            draw(u);
            crate::editmenu::end_frame(u.ctx());
        });
        out.textures_delta.clear();
        if let Some(update) = &out.platform_output.accesskit_update {
            self.nodes = update
                .nodes
                .iter()
                .filter_map(|(_, n)| {
                    let b = n.bounds()?;
                    let name = n.label()?.to_string();
                    Some((
                        name,
                        egui::Rect::from_min_max(
                            egui::pos2(b.x0 as f32, b.y0 as f32),
                            egui::pos2(b.x1 as f32, b.y1 as f32),
                        ),
                    ))
                })
                .collect();
        }
        self.out = Some(out);
    }

    /// Where the controls called `name` are, in the order they were made.
    pub fn all(&self, name: &str) -> Vec<egui::Rect> {
        self.nodes
            .iter()
            .filter(|(n, _)| n == name)
            .map(|(_, r)| *r)
            .collect()
    }

    pub fn find(&self, name: &str) -> egui::Rect {
        *self
            .all(name)
            .first()
            .unwrap_or_else(|| panic!("no control called {name}: {:?}", self.names()))
    }

    pub fn names(&self) -> Vec<String> {
        self.nodes.iter().map(|(n, _)| n.clone()).collect()
    }

    fn button(p: egui::Pos2, button: egui::PointerButton, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos: p,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    /// Moves there, presses, moves `jitter` while down, and lets go: three frames and one more.
    pub fn click_with(
        &mut self,
        p: egui::Pos2,
        button: egui::PointerButton,
        jitter: egui::Vec2,
        draw: &mut dyn FnMut(&mut egui::Ui),
    ) {
        self.frame(vec![egui::Event::PointerMoved(p)], draw);
        self.frame(vec![Self::button(p, button, true)], draw);
        if jitter != egui::Vec2::ZERO {
            self.frame(vec![egui::Event::PointerMoved(p + jitter)], draw);
        }
        self.frame(vec![Self::button(p + jitter, button, false)], draw);
        self.frame(vec![], draw);
    }

    pub fn click(&mut self, p: egui::Pos2, draw: &mut dyn FnMut(&mut egui::Ui)) {
        self.click_with(p, egui::PointerButton::Primary, egui::Vec2::ZERO, draw);
    }

    pub fn right_click(&mut self, p: egui::Pos2, draw: &mut dyn FnMut(&mut egui::Ui)) {
        self.click_with(p, egui::PointerButton::Secondary, egui::Vec2::ZERO, draw);
    }

    /// Whether the last frame asked the window for the clipboard text.
    pub fn asked_for_paste(&self) -> bool {
        self.out.as_ref().is_some_and(|o| {
            o.viewport_output
                .values()
                .any(|v| v.commands.contains(&egui::ViewportCommand::RequestPaste))
        })
    }

    /// Right-clicks `at`, chooses Paste in the menu, and hands the field `text` as the window
    /// would (the real clipboard is never read in tests).
    pub fn paste_with_menu(
        &mut self,
        at: egui::Pos2,
        text: &str,
        draw: &mut dyn FnMut(&mut egui::Ui),
    ) {
        self.right_click(at, draw);
        assert!(crate::editmenu::is_open(&self.ctx), "the edit menu opened");
        let paste = self.find("Paste");
        self.frame(vec![egui::Event::PointerMoved(paste.center())], draw);
        self.frame(
            vec![Self::button(
                paste.center(),
                egui::PointerButton::Primary,
                true,
            )],
            draw,
        );
        self.frame(
            vec![Self::button(
                paste.center(),
                egui::PointerButton::Primary,
                false,
            )],
            draw,
        );
        assert!(self.asked_for_paste(), "Paste asked for the clipboard");
        assert!(!crate::editmenu::is_open(&self.ctx), "the menu closed");
        self.frame(vec![egui::Event::Paste(text.into())], draw);
        self.frame(vec![], draw);
    }
}

// ------------------------------------------------------------------ the hex field (paste)

/// A colour row (button + hex field) in a panel.
fn row(c: &mut [u8; 4]) -> impl FnMut(&mut egui::Ui) + '_ {
    move |root| {
        egui::CentralPanel::default().show(root, |u| {
            u.horizontal(|u| crate::colorui::colour_row(u, "Colour", c));
        });
    }
}

#[test]
fn clicking_the_hex_field_selects_the_code_so_typing_replaces_it_even_with_a_shaky_hand() {
    let mut c = [255u8, 255, 255, 255];
    let mut rig = Rig::new();
    rig.frame(vec![], &mut row(&mut c));
    let hex = rig.find("Hex colour");
    // The button moves a few points while it is down: still a click, the code stays selected.
    rig.click_with(
        hex.center(),
        egui::PointerButton::Primary,
        egui::vec2(3.0, 1.0),
        &mut row(&mut c),
    );
    rig.frame(vec![egui::Event::Text("ff0000".into())], &mut row(&mut c));
    assert_eq!(c, [255, 0, 0, 255], "the typed code replaced the old one");
}

#[test]
fn a_pasted_code_replaces_the_old_code_wherever_the_caret_is() {
    let mut c = [255u8, 255, 255, 255];
    let mut rig = Rig::new();
    rig.frame(vec![], &mut row(&mut c));
    let hex = rig.find("Hex colour");
    rig.click(hex.center(), &mut row(&mut c));
    // The caret at the end of the old code: a paste without '#' made `#FFFFFFFF0000`, which is
    // no colour at all.
    rig.frame(
        vec![key(egui::Key::End, egui::Modifiers::NONE)],
        &mut row(&mut c),
    );
    rig.frame(vec![egui::Event::Paste("FF0000".into())], &mut row(&mut c));
    assert_eq!(c, [255, 0, 0, 255]);
    // And again, with '#', in the middle of the code.
    rig.frame(
        vec![key(egui::Key::ArrowLeft, egui::Modifiers::NONE)],
        &mut row(&mut c),
    );
    rig.frame(vec![egui::Event::Paste("#00ff00".into())], &mut row(&mut c));
    assert_eq!(c, [0, 255, 0, 255]);
    // Something that is no colour changes nothing.
    rig.frame(vec![egui::Event::Paste("hello".into())], &mut row(&mut c));
    rig.frame(
        vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
        &mut row(&mut c),
    );
    assert_eq!(c, [0, 255, 0, 255]);
}

#[test]
fn the_right_click_menu_pastes_a_code_over_the_old_one() {
    let mut c = [255u8, 255, 255, 255];
    let mut rig = Rig::new();
    rig.frame(vec![], &mut row(&mut c));
    let hex = rig.find("Hex colour");
    rig.paste_with_menu(hex.center(), "#1E90FF", &mut row(&mut c));
    assert_eq!(c, [0x1e, 0x90, 0xff, 255]);
    // A second paste replaces that one too (the field selected its new code).
    rig.paste_with_menu(hex.center(), "336699", &mut row(&mut c));
    assert_eq!(c, [0x33, 0x66, 0x99, 255]);
}

#[test]
fn the_right_click_menu_works_in_the_hex_field_of_the_colour_popup() {
    let mut c = [255u8, 255, 255, 255];
    let mut rig = Rig::new();
    rig.frame(vec![], &mut row(&mut c));
    let button = rig.find("Colour");
    let row_hex = rig.find("Hex colour");
    rig.click(button.center(), &mut row(&mut c));
    let hexes = rig.all("Hex colour");
    assert_eq!(hexes.len(), 2, "the popup has its own hex field");
    // The popup's field is the one that is not in the row.
    let popup_hex = hexes
        .into_iter()
        .find(|r| *r != row_hex)
        .expect("the popup's hex field");
    rig.paste_with_menu(popup_hex.center(), "#804020", &mut row(&mut c));
    assert_eq!(c, [0x80, 0x40, 0x20, 255]);
    assert!(
        rig.names().iter().any(|n| n == "Wheel"),
        "the colour popup stayed open while the menu was used"
    );
}

// ------------------------------------------------------------------ text colour

/// The canvas, the Text window and the Text tool's options bar, as the program draws them.
pub(crate) fn text_ui(ui: &mut Ui) -> impl FnMut(&mut egui::Ui) + '_ {
    move |root| {
        let ctx = root.ctx().clone();
        crate::textui::typing(&ctx, ui);
        crate::textui::editor(&ctx, ui);
        egui::Panel::top("bar").show(root, |u| {
            u.horizontal(|u| crate::textui::options_colour(u, ui));
        });
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(root, |u| crate::canvas::show(u, ui));
    }
}

/// The colour the letter at byte `i` really has (styles and own colours spelled out).
fn shown_colour(ui: &Ui, id: nvp_core::LayerId, i: usize) -> [u8; 4] {
    let d = ui.doc.text(id).expect("text").resolved(ui.doc.styles());
    d.style_at(i).color.unwrap_or(d.color)
}

/// A text layer whose letters all got red as their own colour (the colour was once given to
/// all of the text selected), as many texts are.
fn red_letters(ui: &mut Ui) -> nvp_core::LayerId {
    let id = crate::textclick_tests::text_layer(ui, "Hello world");
    let mut d = ui.doc.text(id).cloned().expect("text");
    d.apply_style(
        0..d.text.len(),
        &nvp_core::SpanStyle {
            color: Some([220, 0, 0, 255]),
            ..Default::default()
        },
    );
    ui.apply_text_data(id, d, "Red letters");
    assert_eq!(shown_colour(ui, id, 3), [220, 0, 0, 255]);
    id
}

/// Whether the text layer's picture has a pixel near `c` (the canvas was redrawn).
fn picture_has(ui: &Ui, id: nvp_core::LayerId, c: [u8; 3]) -> bool {
    let img = ui.doc.pixels(id).expect("pixels");
    let (w, h) = (img.width(), img.height());
    (0..h).any(|y| {
        (0..w).any(|x| {
            let p = img.pixel(x, y);
            p[3] > 200
                && p[..3]
                    .iter()
                    .zip(c)
                    .all(|(a, b)| (i32::from(*a) - i32::from(b)).abs() < 40)
        })
    })
}

/// Types `code` into the Text window's hex field and presses Enter.
pub(crate) fn type_in_text_window(rig: &mut Rig, ui: &mut Ui, code: &str) {
    // The window is laid out in its first frames (and placed by its anchor after that).
    for _ in 0..3 {
        rig.frame(vec![], &mut text_ui(ui));
    }
    // The Text window's field is the second one called "Hex colour" (the options bar's comes
    // first, at the top of the window).
    let hexes = rig.all("Hex colour");
    let hex = *hexes
        .iter()
        .max_by(|a, b| a.top().total_cmp(&b.top()))
        .expect("the Text window's hex field");
    rig.click(hex.center(), &mut text_ui(ui));
    assert!(
        rig.ctx.text_edit_focused(),
        "the click reached the hex field"
    );
    rig.frame(vec![egui::Event::Text(code.into())], &mut text_ui(ui));

    rig.frame(
        vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
        &mut text_ui(ui),
    );
}

#[test]
fn the_text_window_colour_reaches_letters_that_had_their_own_colour_and_done_keeps_it() {
    let mut ui = crate::textclick_tests::with_fonts();
    let id = red_letters(&mut ui);
    // Editing with only a caret (a double-click with the Move tool): the controls change all
    // of the text.
    ui.tool = crate::persona::Tool::Text;
    ui.begin_text(Some(id), (0.0, 0.0));
    let mut rig = Rig::new();
    type_in_text_window(&mut rig, &mut ui, "00a000");
    // Live: the letters on the canvas are green before Done.
    assert!(
        picture_has(&ui, id, [0, 160, 0]),
        "the canvas shows it at once"
    );
    let done = {
        rig.frame(vec![], &mut text_ui(&mut ui));
        rig.find("Done")
    };
    rig.click(done.center(), &mut text_ui(&mut ui));
    assert!(ui.text_session.is_none(), "Done finished the editing");
    for i in [0, 4, 10] {
        assert_eq!(shown_colour(&ui, id, i), [0, 160, 0, 255], "letter {i}");
    }
    assert!(picture_has(&ui, id, [0, 160, 0]));
    assert!(!picture_has(&ui, id, [220, 0, 0]), "no red letters left");
}

#[test]
fn the_text_window_colour_goes_to_the_selected_letters_only_and_cancel_takes_it_back() {
    let mut ui = crate::textclick_tests::with_fonts();
    let id = crate::textclick_tests::text_layer(&mut ui, "Hello world");
    ui.tool = crate::persona::Tool::Text;
    ui.begin_text(Some(id), (0.0, 0.0));
    let lay = ui.edit_layout().expect("layout");
    let word = lay.motion(lay.at_index(0), nvp_text::Motion::WordRight, true);
    ui.text_session.as_mut().expect("session").sel = word;
    let mut rig = Rig::new();
    type_in_text_window(&mut rig, &mut ui, "0000ff");
    let s = ui.text_session.as_ref().expect("session");
    assert_eq!(s.data.style_at(1).color, Some([0, 0, 255, 255]));
    assert_ne!(s.data.style_at(8).color, Some([0, 0, 255, 255]));
    // Cancel undoes all the changes of the editing.
    rig.frame(vec![], &mut text_ui(&mut ui));
    let cancel = rig.find("Cancel");
    rig.click(cancel.center(), &mut text_ui(&mut ui));
    assert!(ui.text_session.is_none());
    assert_eq!(shown_colour(&ui, id, 1), [0, 0, 0, 255]);
}

#[test]
fn the_options_bar_colour_reaches_letters_that_had_their_own_colour_with_and_without_editing() {
    let mut ui = crate::textclick_tests::with_fonts();
    let id = red_letters(&mut ui);
    // Not editing: the button shows the colour the letters have, and a pick colours them all.
    assert_eq!(ui.text_colour_now(), Some([220, 0, 0, 255]));
    let steps = ui.history.len();
    ui.set_text_colour([0, 0, 255, 255]);
    ui.end_text_colour();
    assert_eq!(shown_colour(&ui, id, 3), [0, 0, 255, 255]);
    assert!(picture_has(&ui, id, [0, 0, 255]));
    assert_eq!(ui.history.len(), steps + 1, "one undo step");
    ui.undo();
    assert_eq!(shown_colour(&ui, id, 3), [220, 0, 0, 255]);
    // Editing with only a caret: all of the text, kept by finishing.
    ui.begin_text(Some(id), (0.0, 0.0));
    assert_eq!(ui.text_colour_now(), Some([220, 0, 0, 255]));
    ui.set_text_colour([0, 160, 0, 255]);
    assert!(picture_has(&ui, id, [0, 160, 0]), "live while editing");
    ui.finish_text(true);
    assert_eq!(shown_colour(&ui, id, 3), [0, 160, 0, 255]);
}

#[test]
fn a_whole_text_colour_beats_the_colour_of_a_paragraph_style() {
    let mut ui = crate::textclick_tests::with_fonts();
    let id = crate::textclick_tests::text_layer(&mut ui, "Hello world");
    let mut sheet = ui.doc.styles().clone();
    let style = sheet
        .add_para(
            "Red",
            nvp_core::ParaFormat::default(),
            nvp_core::SpanStyle {
                color: Some([220, 0, 0, 255]),
                ..Default::default()
            },
            None,
        )
        .expect("style");
    let _ = ui.doc.set_styles(sheet);
    let mut d = ui.doc.text(id).cloned().expect("text");
    d.set_para_style(0..d.text.len(), Some(style));
    ui.apply_text_data(id, d, "Styled");
    assert_eq!(shown_colour(&ui, id, 2), [220, 0, 0, 255]);
    ui.set_text_colour([0, 0, 255, 255]);
    ui.end_text_colour();
    assert_eq!(shown_colour(&ui, id, 2), [0, 0, 255, 255]);
}

// ------------------------------------------------------------------ effects and filters

#[test]
fn every_colour_of_effects_filters_adjustments_and_fills_uses_the_shared_picker() {
    // egui's own colour button takes the numbers as linear light (these are sRGB as shown) and
    // has no hex field: none is left where colours of layers are set.
    for (file, src) in [
        ("panels.rs", include_str!("panels.rs")),
        ("effectsui.rs", include_str!("effectsui.rs")),
        ("fillui.rs", include_str!("fillui.rs")),
        ("vectorui.rs", include_str!("vectorui.rs")),
        ("appearanceui.rs", include_str!("appearanceui.rs")),
        ("channelsui.rs", include_str!("channelsui.rs")),
        ("selectui.rs", include_str!("selectui.rs")),
        ("selmask.rs", include_str!("selmask.rs")),
        ("colourbookui.rs", include_str!("colourbookui.rs")),
    ] {
        assert!(
            !src.contains(&["color", "_edit_button"].concat()),
            "{file} still uses egui's own colour button"
        );
    }
    // Every live filter and layer effect with a colour shows the shared button and its hex
    // field.
    let mut with_colour = Vec::new();
    for kind in nvp_core::filter::KINDS {
        let Some(mut f) = nvp_core::Filter::default_for(kind) else {
            continue;
        };
        if let nvp_core::Filter::Dehaze { auto_light, .. } = &mut f {
            *auto_light = false;
        }
        let mut rig = Rig::new();
        rig.frame(vec![], &mut |root| {
            egui::CentralPanel::default().show(root, |u| {
                crate::panels::filter_sliders(u, &mut f);
            });
        });
        let names = rig.names();
        let buttons = names
            .iter()
            .filter(|n| n.ends_with("olour") && *n != "Hex colour")
            .count();
        let hexes = names.iter().filter(|n| *n == "Hex colour").count();
        assert_eq!(buttons, hexes, "{kind}: a hex field per colour: {names:?}");
        if buttons > 0 {
            with_colour.push(kind);
        }
    }
    for kind in [
        "outer_glow",
        "drop_shadow",
        "inner_shade",
        "satin",
        "color_overlay",
        "stroke",
        "gradient_overlay",
        "pattern_overlay",
        "bevel",
        "lens_flare",
        "dehaze",
    ] {
        assert!(
            with_colour.contains(&kind),
            "{kind} has a colour: {with_colour:?}"
        );
    }
}

#[test]
fn colour_settings_are_srgb_numbers_as_shown() {
    assert_eq!(crate::colorui::srgb_to_u8([0.5, 0.5, 0.5]), [128, 128, 128]);
    assert_eq!(crate::colorui::srgb_to_u8([-1.0, 2.0, 0.2]), [0, 255, 51]);
    let mut c = [0.5f32, 0.5, 0.5];
    let mut draw = |root: &mut egui::Ui| {
        egui::CentralPanel::default().show(root, |u| {
            u.horizontal(|u| crate::colorui::colour_row_srgb(u, "Colour", &mut c));
        });
    };
    let mut rig = Rig::new();
    rig.frame(vec![], &mut draw);
    let hex = rig.find("Hex colour");
    rig.click(hex.center(), &mut draw);
    rig.frame(vec![egui::Event::Text("#ff8000".into())], &mut draw);
    // #80 is 0.502 as shown (egui's button would have stored 0.216, the same grey in linear
    // light, and the effect would have been drawn much darker).
    assert_eq!(c, [1.0, 128.0 / 255.0, 0.0]);
}

/// The Layer Effects window, with the program's once-a-frame settling of live edits.
pub(crate) fn fx_ui(ui: &mut Ui) -> impl FnMut(&mut egui::Ui) + '_ {
    move |root| {
        let ctx = root.ctx().clone();
        ui.settle_live_edits(&ctx);
        crate::effectsui::window(&ctx, ui);
    }
}

pub(crate) fn glow_colour(ui: &Ui, id: nvp_core::LayerId) -> [f32; 3] {
    match ui.doc.effects(id).and_then(|e| e.slot("outer_glow")) {
        Some(nvp_core::Filter::OuterGlow { color, .. }) => color,
        other => panic!("no outer glow: {other:?}"),
    }
}

/// A text layer with an outer glow, selected, and the Layer Effects window open.
pub(crate) fn glowing() -> (Ui, nvp_core::LayerId) {
    let mut ui = crate::textclick_tests::with_fonts();
    let id = crate::textclick_tests::text_layer(&mut ui, "Glow");
    ui.select_only(id);
    let mut e = nvp_core::LayerEffects::default();
    e.set_slot("outer_glow", nvp_core::LayerEffects::standard("outer_glow"));
    ui.exec(nvp_core::SetEffects::new(id, Some(e)));
    ui.fx_open = true;
    (ui, id)
}

/// Opens the colour popup of `button` and returns where its own hex field is.
pub(crate) fn open_popup(
    rig: &mut Rig,
    button: &str,
    draw: &mut dyn FnMut(&mut egui::Ui),
) -> egui::Rect {
    let b = rig.find(button);
    let row_hex = rig.find("Hex colour");
    rig.click(b.center(), draw);
    rig.all("Hex colour")
        .into_iter()
        .find(|r| *r != row_hex)
        .expect("the popup's hex field")
}

#[test]
fn an_outer_glow_colour_picked_in_the_popup_is_live_and_one_undo_step() {
    let (mut ui, id) = glowing();
    let before = glow_colour(&ui, id);
    let picture = nvp_raster::composite_document(&ui.doc);
    let steps = ui.history.len();
    let mut rig = Rig::new();
    for _ in 0..3 {
        rig.frame(vec![], &mut fx_ui(&mut ui));
    }
    let popup_hex = open_popup(&mut rig, "Glow colour", &mut fx_ui(&mut ui));
    rig.click(popup_hex.center(), &mut fx_ui(&mut ui));
    rig.frame(
        vec![egui::Event::Text("00ff00".into())],
        &mut fx_ui(&mut ui),
    );
    // Live: the glow is green and drawn so before the pick ends.
    assert_eq!(glow_colour(&ui, id), [0.0, 1.0, 0.0]);
    assert_ne!(nvp_raster::composite_document(&ui.doc), picture);
    assert_eq!(
        ui.history.len(),
        steps,
        "not a step while the popup is open"
    );
    // A click outside closes the popup: the pick is one undo step.
    rig.click(egui::pos2(990.0, 890.0), &mut fx_ui(&mut ui));
    assert!(!egui::Popup::is_any_open(&rig.ctx));
    assert_eq!(ui.history.len(), steps + 1);
    assert_eq!(glow_colour(&ui, id), [0.0, 1.0, 0.0]);
    ui.undo();
    assert_eq!(glow_colour(&ui, id), before);
}

#[test]
fn an_outer_glow_colour_can_be_pasted_with_the_right_click_menu() {
    let (mut ui, id) = glowing();
    let steps = ui.history.len();
    let mut rig = Rig::new();
    for _ in 0..3 {
        rig.frame(vec![], &mut fx_ui(&mut ui));
    }
    let hex = rig.find("Hex colour");
    rig.paste_with_menu(hex.center(), "#FF00FF", &mut fx_ui(&mut ui));
    assert_eq!(
        glow_colour(&ui, id),
        [1.0, 0.0, 1.0],
        "the pasted code replaced the old one"
    );
    rig.frame(
        vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
        &mut fx_ui(&mut ui),
    );
    rig.frame(vec![], &mut fx_ui(&mut ui));
    assert_eq!(ui.history.len(), steps + 1, "one undo step");
}

#[test]
fn a_pick_left_open_when_the_effects_window_closes_still_becomes_an_undo_step() {
    let (mut ui, id) = glowing();
    let before = glow_colour(&ui, id);
    let steps = ui.history.len();
    let mut rig = Rig::new();
    for _ in 0..3 {
        rig.frame(vec![], &mut fx_ui(&mut ui));
    }
    let popup_hex = open_popup(&mut rig, "Glow colour", &mut fx_ui(&mut ui));
    rig.click(popup_hex.center(), &mut fx_ui(&mut ui));
    rig.frame(
        vec![egui::Event::Text("0000ff".into())],
        &mut fx_ui(&mut ui),
    );
    assert_eq!(glow_colour(&ui, id), [0.0, 0.0, 1.0]);
    // The window goes away in the middle of the pick (closed, or another panel took over).
    ui.fx_open = false;
    for _ in 0..3 {
        rig.frame(vec![], &mut fx_ui(&mut ui));
    }
    assert_eq!(ui.history.len(), steps + 1);
    ui.undo();
    assert_eq!(glow_colour(&ui, id), before);
}
