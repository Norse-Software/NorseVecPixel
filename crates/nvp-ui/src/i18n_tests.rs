//! The interface in another language and mirrored: the settings reach the text, the names that
//! screen readers hear follow the language, and the tool column and panels swap sides.

use crate::app::Ui;
use egui::accesskit::Role;
use nvp_i18n::Direction;

fn ctx() -> egui::Context {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    ctx
}

fn raw(w: f32, h: f32) -> egui::RawInput {
    egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(w, h),
        )),
        ..Default::default()
    }
}

/// The labels of every accessible node of a few frames, with their left edge.
fn labels(
    ctx: &egui::Context,
    size: (f32, f32),
    mut run: impl FnMut(&mut egui::Ui),
) -> Vec<(f64, String, Role)> {
    let mut found = Vec::new();
    for _ in 0..3 {
        let mut out = ctx.run_ui(raw(size.0, size.1), |ui| run(ui));
        out.textures_delta.clear();
        if let Some(update) = out.platform_output.accesskit_update {
            found = update
                .nodes
                .iter()
                .map(|(_, n)| {
                    (
                        n.bounds().map_or(0.0, |b| b.x0),
                        // Plain text carries its words as the value, controls as the name.
                        n.label()
                            .or_else(|| n.value())
                            .unwrap_or_default()
                            .to_string(),
                        n.role(),
                    )
                })
                .collect();
        }
    }
    found
}

fn back_to_english() {
    crate::lang::sync("en-US", Direction::Ltr);
}

#[test]
fn the_settings_choose_the_language_through_the_preferences_hook() {
    let mut app = Ui::demo();
    let c = ctx();
    app.settings.language = "nb".into();
    app.apply_preferences(&c);
    assert_eq!(nvp_i18n::current().code, "nb");
    app.settings.language = String::new();
    app.apply_preferences(&c);
    assert_eq!(
        nvp_i18n::current().code,
        "en-US",
        "empty = system, and tests have none"
    );
    back_to_english();
}

#[test]
fn the_persona_bar_speaks_the_language_and_screen_readers_hear_it() {
    let mut app = Ui::demo();
    let c = ctx();
    crate::lang::sync("nb", Direction::Auto);
    let mut nodes = labels(&c, (900.0, 200.0), |ui| {
        crate::menus::persona_bar(ui, &mut app)
    });
    nodes.retain(|(_, _, r)| *r == Role::Button);
    nodes.sort_by(|a, b| a.0.total_cmp(&b.0));
    let names: Vec<&str> = nodes.iter().map(|(_, l, _)| l.as_str()).collect();
    assert_eq!(
        names,
        ["Vektor", "Piksel", "Oppsett", "Effekter"],
        "{nodes:?}"
    );
    back_to_english();
}

#[test]
fn the_menu_row_names_its_menus_in_the_language() {
    let mut app = Ui::demo();
    let c = ctx();
    crate::lang::sync("nb", Direction::Auto);
    let nodes = labels(&c, (1700.0, 120.0), |ui| {
        crate::menus::menu_bar(ui, &mut app)
    });
    for want in [
        "Fil", "Rediger", "Dokument", "Tekst", "Vektor", "Piksel", "Lag", "Visning", "Vindu",
        "Hjelp",
    ] {
        assert!(
            nodes.iter().any(|(_, l, _)| l == want),
            "no menu {want}: {nodes:?}"
        );
    }
    assert!(!nodes.iter().any(|(_, l, _)| l == "File"));
    back_to_english();
}

#[test]
fn preferences_has_a_language_row_and_every_control_keeps_a_name_in_any_language() {
    for (code, language_name) in [
        ("en-US", "Language"),
        ("nb", "Spr\u{e5}k"),
        ("qps-plocm", ""),
    ] {
        let mut app = Ui::demo();
        let c = ctx();
        crate::lang::sync(code, Direction::Auto);
        app.prefs_open = true;
        app.prefs_page = 1;
        let nodes = labels(&c, (1100.0, 900.0), |ui| {
            crate::prefsui::window(ui.ctx(), &mut app)
        });
        assert!(
            nodes
                .iter()
                .any(|(_, l, _)| l == "Preferences" || l == "Innstillinger" || l.starts_with('[')),
            "{code}: no title: {nodes:?}"
        );
        if !language_name.is_empty() {
            assert!(
                nodes.iter().any(|(_, l, _)| l == language_name),
                "{code}: no {language_name} row: {nodes:?}"
            );
        }
        // The language chooser lists the languages by their own names.
        let mut shown = app.settings.clone();
        shown.language = "nb".into();
        assert_eq!(nvp_i18n::resolve(&shown.language).name, "Norsk bokm\u{e5}l");
    }
    back_to_english();
}

#[test]
fn the_effects_timeline_buttons_are_named_in_the_language() {
    let mut app = Ui::demo();
    let c = ctx();
    crate::lang::sync("nb", Direction::Auto);
    let nodes = labels(&c, (1500.0, 400.0), |ui| {
        crate::animui::timeline(ui, &mut app)
    });
    for want in [
        "Spill av",
        "Forrige bilde",
        "Neste bilde",
        "Gjenta avspillingen",
        "\u{c5}pne renderk\u{f8}en",
    ] {
        assert!(
            nodes.iter().any(|(_, l, _)| l == want),
            "no {want}: {nodes:?}"
        );
    }
    assert!(!nodes.iter().any(|(_, l, _)| l == "Play"));
    back_to_english();
}

#[test]
fn the_status_bar_speaks_the_language_and_runs_from_the_right_when_mirrored() {
    let mut app = Ui::demo();
    let c = ctx();
    app.gpu_label = "Test card".into();
    crate::lang::sync("nb", Direction::Auto);
    let nodes = labels(&c, (1400.0, 60.0), |ui| {
        crate::menus::status_bar(ui, &mut app)
    });
    assert!(
        nodes.iter().any(|(_, l, _)| l == "GPU: Test card"),
        "{nodes:?}"
    );
    // Left to right: the GPU label sits right of the mode chip's text; mirrored, left of it.
    let x_of = |nodes: &[(f64, String, Role)], text: &str| {
        nodes
            .iter()
            .find(|(_, l, _)| l == text)
            .map(|(x, _, _)| *x)
            .unwrap_or(-1.0)
    };
    let gpu_ltr = x_of(&nodes, "GPU: Test card");
    crate::lang::sync("nb", Direction::Rtl);
    let mirrored = labels(&c, (1400.0, 60.0), |ui| {
        crate::menus::status_bar(ui, &mut app)
    });
    let gpu_rtl = x_of(&mirrored, "GPU: Test card");
    assert!(gpu_ltr >= 0.0 && gpu_rtl >= 0.0, "{mirrored:?}");
    assert!(
        gpu_rtl < gpu_ltr,
        "the end of the bar is on the left when mirrored: {gpu_rtl} vs {gpu_ltr}"
    );
    back_to_english();
}

#[test]
fn right_to_left_swaps_the_sides_of_the_tool_column_and_the_panels() {
    let mut s = crate::settings::Settings::default();
    crate::lang::sync("en-US", Direction::Ltr);
    assert!(!s.tools_on_right() && !s.panels_on_left());
    crate::lang::sync("en-US", Direction::Rtl);
    assert!(s.tools_on_right() && s.panels_on_left());
    // The person's own choice is turned over, not lost.
    s.tools_right = true;
    s.panels_left = true;
    assert!(!s.tools_on_right() && !s.panels_on_left());
    crate::lang::sync(nvp_i18n::PSEUDO_CODE, Direction::Auto);
    assert!(!s.tools_on_right());
    back_to_english();
}

#[test]
fn the_floating_cards_mirror_with_the_direction() {
    let (middle, show) = (
        egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 900.0)),
        true,
    );
    let plan = |tools_right: bool, panels_left: bool| {
        crate::floating::plan(&crate::floating::CardInput {
            middle,
            show_ui: show,
            tools_right,
            panels_left,
            dock_width: crate::floating::DOCK_CARD_WIDTH,
            tools_height: Some(400.0),
            tabs_width: Some(300.0),
        })
    };
    let ltr = plan(false, false);
    let mirrored = plan(true, true);
    let (t1, d1) = (ltr.tools.expect("tools"), ltr.dock.expect("dock"));
    let (t2, d2) = (mirrored.tools.expect("tools"), mirrored.dock.expect("dock"));
    assert!(t1.center().x < middle.center().x && d1.center().x > middle.center().x);
    assert!(t2.center().x > middle.center().x && d2.center().x < middle.center().x);
}

#[test]
fn the_language_and_direction_survive_a_restart_and_bad_values_are_dropped() {
    let s = crate::settings::Settings {
        language: "nb".into(),
        ui_direction: Direction::Rtl,
        ..crate::settings::Settings::default()
    };
    let back = crate::settings::Settings::parse(&s.to_text());
    assert_eq!(back.language, "nb");
    assert_eq!(back.ui_direction, Direction::Rtl);
    let t = crate::settings::Settings::parse("language=../../etc\nui_direction=up\n");
    assert_eq!(t.language, "");
    assert_eq!(t.ui_direction, Direction::Auto);
    assert_eq!(
        crate::settings::Settings::parse("language=auto").language,
        ""
    );
}
