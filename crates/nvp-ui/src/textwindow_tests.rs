//! The Text window's layout (character controls always in view, rarer groups as tabs of one
//! fixed size), new text without effects, the font list's two parts, the text slider scales and
//! the shadow's direction dial and sliders.

use egui::accesskit::Role;
use nvp_core::{TextOutline, TextShadow};

use crate::app::Ui;
use crate::textclick_tests::with_fonts;
use crate::textui::TextTab;

/// A control the screen reader sees: its name, role and place on screen (points).
#[derive(Debug, Clone)]
struct Node {
    name: String,
    role: Role,
    rect: egui::Rect,
}

/// One frame of the Text window on a `w` x `h` screen; returns the window's rect and the
/// named controls.
fn frame(
    ctx: &egui::Context,
    ui: &mut Ui,
    size: (f32, f32),
    events: Vec<egui::Event>,
) -> (egui::Rect, Vec<Node>) {
    ctx.enable_accesskit();
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(size.0, size.1),
        )),
        events,
        ..Default::default()
    };
    let mut out = ctx.run_ui(raw, |u| crate::textui::editor(u.ctx(), ui));
    out.textures_delta.clear();
    let ppp = f64::from(ctx.pixels_per_point());
    let nodes = out
        .platform_output
        .accesskit_update
        .map(|u| {
            u.nodes
                .iter()
                .filter_map(|(_, n)| {
                    let b = n.bounds()?;
                    Some(Node {
                        name: n.label().or(n.value()).unwrap_or_default().to_string(),
                        role: n.role(),
                        rect: egui::Rect::from_min_max(
                            egui::pos2((b.x0 / ppp) as f32, (b.y0 / ppp) as f32),
                            egui::pos2((b.x1 / ppp) as f32, (b.y1 / ppp) as f32),
                        ),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let win = ctx
        .memory(|m| m.area_rect(egui::Id::new("text_editor")))
        .unwrap_or(egui::Rect::NOTHING);
    (win, nodes)
}

fn settle(ctx: &egui::Context, ui: &mut Ui, size: (f32, f32)) -> (egui::Rect, Vec<Node>) {
    for _ in 0..3 {
        frame(ctx, ui, size, vec![]);
    }
    frame(ctx, ui, size, vec![])
}

fn typing_with_effects() -> Ui {
    let mut ui = with_fonts();
    ui.begin_text(None, (100.0, 100.0));
    let s = ui.text_session.as_mut().expect("session");
    s.data.text = "Hello".into();
    s.data.family = "DejaVu Sans".into();
    s.data.size = 48.0;
    s.data.outline = Some(TextOutline {
        width: 4.0,
        color: [255, 255, 255, 255],
    });
    s.data.shadow = Some(TextShadow {
        dx: 0.0,
        dy: 10.0,
        blur: 3.0,
        color: [0, 0, 0, 200],
    });
    ui.update_text(false);
    ui
}

fn find<'a>(nodes: &'a [Node], name: &str) -> Option<&'a Node> {
    nodes.iter().find(|n| n.name == name)
}

const CHARACTER: [&str; 7] = [
    "Font size",
    "Bold",
    "Underline",
    "Letter spacing",
    "Line spacing (all)",
    "Left",
    "Justify",
];

#[test]
fn new_text_starts_without_outline_or_shadow_after_a_text_that_had_them() {
    let mut ui = typing_with_effects();
    ui.settings.agents_enabled = true;
    ui.finish_text(true);
    let id = ui.selected.expect("text");
    assert!(ui.doc.text(id).expect("text").shadow.is_some());
    // The next text takes the font and size, not the effects.
    ui.begin_text(None, (300.0, 300.0));
    let s = ui.text_session.as_ref().expect("session");
    assert_eq!(s.data.family, "DejaVu Sans");
    assert_eq!(s.data.size, 48.0);
    assert!(s.data.shadow.is_none(), "no shadow on new text");
    assert!(s.data.outline.is_none(), "no outline on new text");
    ui.finish_text(false);
    // Nor through the agent API.
    let out = ui
        .api_dispatch("text_add", serde_json::json!({"text": "Plain"}))
        .expect("text_add");
    let made = nvp_core::LayerId(out.value["layer"].as_u64().expect("id") as u32);
    let t = ui.doc.text(made).expect("text");
    assert!(t.shadow.is_none() && t.outline.is_none());
}

#[test]
fn the_character_controls_stay_in_view_and_the_window_keeps_its_size_on_every_tab() {
    for size in [(1600.0, 1000.0), (1280.0, 720.0)] {
        let mut ui = typing_with_effects();
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx, crate::theme::Mode::Dark);
        let mut heights = Vec::new();
        for tab in TextTab::ALL {
            ui.text_tab = tab;
            let (win, nodes) = settle(&ctx, &mut ui, size);
            assert!(win.is_positive(), "the window is shown");
            assert!(
                win.bottom() <= size.1 + 0.5,
                "{tab:?} at {size:?}: the window ends at {} past the screen",
                win.bottom()
            );
            for name in CHARACTER {
                let n = find(&nodes, name)
                    .unwrap_or_else(|| panic!("{tab:?}: {name} is in the window"));
                assert!(
                    win.contains_rect(n.rect.shrink(0.5)),
                    "{tab:?} at {size:?}: {name} at {:?} is outside the window {win:?}",
                    n.rect
                );
            }
            heights.push(win.height());
        }
        let (lo, hi) = heights
            .iter()
            .fold((f32::MAX, f32::MIN), |(a, b), h| (a.min(*h), b.max(*h)));
        assert!(
            hi - lo < 1.0,
            "the window keeps one height on every tab at {size:?}: {heights:?}"
        );
    }
}

#[test]
fn every_tab_of_the_text_window_shows_its_own_controls() {
    let mut ui = typing_with_effects();
    let ctx = egui::Context::default();
    for (tab, name) in [
        (TextTab::Effects, "Shadow angle"),
        (TextTab::Effects, "Outline width"),
        (TextTab::Paragraph, "Language of the text"),
        (TextTab::Frame, "Wrap at a width"),
        (TextTab::Frame, "Inset left"),
        (TextTab::Fields, "note text"),
    ] {
        ui.text_tab = tab;
        let (_, nodes) = settle(&ctx, &mut ui, (1600.0, 1000.0));
        assert!(find(&nodes, name).is_some(), "{tab:?} shows {name}");
        // The other tabs' controls are not there.
        if tab != TextTab::Effects {
            assert!(find(&nodes, "Shadow angle").is_none());
        }
    }
}

#[test]
fn the_shadow_has_a_direction_dial_and_sliders_with_fields() {
    let mut ui = typing_with_effects();
    ui.text_tab = TextTab::Effects;
    let ctx = egui::Context::default();
    let (_, nodes) = settle(&ctx, &mut ui, (1600.0, 1000.0));
    for name in [
        "Shadow angle",
        "Shadow distance",
        "Shadow blur",
        "Shadow opacity",
        "Outline width",
    ] {
        let n = find(&nodes, name).unwrap_or_else(|| panic!("{name}"));
        assert_eq!(n.role, Role::Slider, "{name} is a slider");
    }
    assert!(find(&nodes, "Shadow angle value").is_some(), "degree field");
    // The stored offset (0, 10) reads as 90 degrees, 10 px.
    let dial = find(&nodes, "Shadow angle").expect("dial").clone();
    // A press on the left of the dial points the shadow left and keeps the distance.
    let at = egui::pos2(dial.rect.left() + 3.0, dial.rect.center().y);
    let b = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame(
        &ctx,
        &mut ui,
        (1600.0, 1000.0),
        vec![egui::Event::PointerMoved(at)],
    );
    frame(&ctx, &mut ui, (1600.0, 1000.0), vec![b(true)]);
    frame(&ctx, &mut ui, (1600.0, 1000.0), vec![b(false)]);
    let s = ui
        .text_session
        .as_ref()
        .and_then(|s| s.data.shadow)
        .expect("shadow");
    assert!((s.dx + 10.0).abs() < 0.05 && s.dy.abs() < 0.05, "{s:?}");
    assert_eq!(s.blur, 3.0, "blur untouched");
    assert_eq!(s.color[3], 200, "opacity untouched");
}

#[test]
fn shadow_and_outline_settings_work_by_name() {
    let mut ui = with_fonts();
    ui.settings.agents_enabled = true;
    let out = ui
        .api_dispatch(
            "text_add",
            serde_json::json!({"text": "Hi", "x": 50, "y": 60, "font": "DejaVu Sans"}),
        )
        .expect("text_add");
    let id = nvp_core::LayerId(out.value["layer"].as_u64().expect("id") as u32);
    let before = ui.doc.canvas_bounds(id).expect("bounds");
    ui.api_dispatch(
        "text_set",
        serde_json::json!({"layer": id.0, "shadow_angle": 180, "shadow_distance": 12,
            "shadow_blur": 2, "shadow_opacity": 0.5, "outline_width": 3}),
    )
    .expect("text_set");
    let t = ui.doc.text(id).expect("text");
    let s = t.shadow.expect("shadow on");
    assert!((s.dx + 12.0).abs() < 0.01 && s.dy.abs() < 0.01, "{s:?}");
    assert_eq!(s.blur, 2.0);
    assert_eq!(s.color[3], 128);
    assert_eq!(t.outline.expect("outline on").width, 3.0);
    // The letters did not move although the picture got more room round them: the right edge
    // only grows by the 3 px outline (the shadow falls to the left), the top by the outline and
    // the blurred shadow.
    let after = ui.doc.canvas_bounds(id).expect("bounds");
    assert!(
        (after.x1 - before.x1 - 3.0).abs() <= 1.0 && (before.y0 - after.y0) <= 9.0,
        "{before:?} -> {after:?}"
    );
    // Opacity alone keeps the place; off removes it.
    ui.api_dispatch(
        "text_set",
        serde_json::json!({"layer": id.0, "shadow_opacity": 1.0}),
    )
    .expect("text_set");
    let s = ui.doc.text(id).and_then(|t| t.shadow).expect("shadow");
    assert!((s.dx + 12.0).abs() < 0.01 && s.color[3] == 255);
    ui.api_dispatch(
        "text_set",
        serde_json::json!({"layer": id.0, "shadow": false, "outline": false}),
    )
    .expect("text_set");
    let t = ui.doc.text(id).expect("text");
    assert!(t.shadow.is_none() && t.outline.is_none());
}

#[test]
fn the_spacing_tracks_put_normal_values_where_they_can_be_set() {
    let letter = crate::textui::spacing_mapping(crate::textui::LETTER_SPACING_TRACK);
    let line = crate::textui::spacing_mapping(crate::textui::LINE_SPACING_TRACK);
    assert!(crate::textui::LETTER_SPACING_TRACK.0 <= -20.0);
    assert!(crate::textui::LETTER_SPACING_TRACK.1 >= 150.0);
    // 0 px about a third along, a lot of room for small changes.
    let zero = letter.place(0.0);
    assert!((0.2..0.4).contains(&zero), "0 px at {zero}");
    assert!(letter.place(20.0) - zero > 0.08, "20 px is a real move");
    // Line spacing: 1.0 no longer squeezed at the left, 1.0 to 1.2 well apart.
    let one = line.place(1.0);
    assert!((0.25..0.45).contains(&one), "1.0 at {one}");
    assert!(line.place(1.2) - one > 0.07);
    assert!((line.value(0.0) - 0.7).abs() < 1e-6 && (line.value(1.0) - 3.0).abs() < 1e-6);
}

#[test]
fn the_font_list_has_most_used_and_all_fonts_and_no_generic_names() {
    // 10 to 15 rows of all fonts on a usual screen, with or without most used fonts.
    for used in [0, 3, 10] {
        let n = crate::textui::all_fonts_rows(1000.0, used);
        assert!((10..=15).contains(&n), "{n} rows with {used} most used");
    }
    const { assert!(crate::textui::RECENT_FONTS >= 8 && crate::textui::RECENT_FONTS <= 12) };
    // The open list shows the most used font and the installed one, never sans-serif.
    let mut ui = with_fonts();
    ui.count_font_use("DejaVu Sans");
    ui.text_defaults.family = "DejaVu Sans".into();
    ui.begin_text(None, (100.0, 100.0));
    let ctx = egui::Context::default();
    let size = (1000.0, 900.0);
    settle(&ctx, &mut ui, size);
    let combo: egui::Rect = ctx
        .data(|d| d.get_temp(egui::Id::new("test_font_combo")))
        .expect("the font drop-down");
    let p = combo.center();
    let b = |pressed| egui::Event::PointerButton {
        pos: p,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame(&ctx, &mut ui, size, vec![egui::Event::PointerMoved(p)]);
    frame(&ctx, &mut ui, size, vec![b(true)]);
    frame(&ctx, &mut ui, size, vec![b(false)]);
    let (_, nodes) = settle(&ctx, &mut ui, size);
    let names: Vec<&str> = nodes.iter().map(|n| n.name.as_str()).collect();
    assert!(names.contains(&"Most used"), "{names:?}");
    assert!(names.contains(&"All fonts"), "{names:?}");
    let rows = nodes.iter().filter(|n| n.name == "DejaVu Sans").count();
    assert!(rows >= 2, "in both parts: {names:?}");
    for g in ["sans-serif", "serif", "monospace"] {
        assert!(!names.contains(&g), "{g} is not offered");
    }
}
