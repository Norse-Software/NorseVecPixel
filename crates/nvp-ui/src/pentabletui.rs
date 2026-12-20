//! Preferences > Pen and tablet: the pressure curves with a pad to try them, what pressure and
//! tilt change, the pen smoothing, the jobs of the tablet's pad buttons, rings, strips and
//! dials, and the touch gestures. Everything here is the person's own hardware response, so no
//! agent command sets it (see `api::uicoverage`).

use crate::app::Ui;
use crate::keymap::Action;
use crate::padmap::{MAX_PAD_BUTTONS, TurnUse};
use crate::pencurve::PressureCurve;
use crate::settings::Settings;
use crate::theme::Named as _;

/// Pad buttons listed before "Show all buttons" is pressed.
const FIRST_BUTTONS: usize = 8;

/// The side of each curve box.
const CURVE_SIDE: f32 = 120.0;

/// Which half of the page shows: the pressure, or the pad and touch (egui temp data under this
/// key; the page does not fit the Preferences window's fixed height in one).
pub(crate) const SECTION_KEY: &str = "pentablet_section";

pub fn page(ui: &mut egui::Ui, app: &mut Ui, s: &mut Settings) {
    let key = egui::Id::new(SECTION_KEY);
    let mut pad_part: bool = ui.data(|d| d.get_temp(key)).unwrap_or(false);
    ui.horizontal(|ui| {
        ui.selectable_value(&mut pad_part, false, "Pressure");
        ui.selectable_value(&mut pad_part, true, "Pad and touch");
    });
    ui.data_mut(|d| d.insert_temp(key, pad_part));
    ui.add_space(4.0);
    if pad_part {
        pad_and_touch(ui, app, s);
    } else {
        pressure(ui, app, s);
    }
}

fn pressure(ui: &mut egui::Ui, app: &mut Ui, s: &mut Settings) {
    // The pen's pressure now, while it touches (for the marks on the curves and the pad).
    let live = (app.stylus.near && app.stylus.down).then_some(app.stylus.pressure);
    ui.horizontal_wrapped(|ui| {
        ui.label("Pressure changes");
        ui.checkbox(&mut s.pen_size, "Size")
            .on_hover_text("A harder press makes a bigger dab");
        ui.checkbox(&mut s.pen_flow, "Flow")
            .on_hover_text("A harder press lays down more paint");
        ui.checkbox(&mut s.pen_tilt, "Tilt")
            .on_hover_text("A leaning pen turns and flattens the dab");
    });
    ui.horizontal(|ui| {
        curve_column(ui, "Size curve", &mut s.pen_size_curve, s.pen_size, live);
        ui.add_space(12.0);
        curve_column(ui, "Flow curve", &mut s.pen_flow_curve, s.pen_flow, live);
    });
    ui.weak(
        "Left to right: how hard you press. Bottom to top: how much of the brush size or paint \
         you get. Click to add a point (up to 6), drag to move, right-click to remove.",
    );
    crate::pencurve::test_pad(ui, &s.pen_size_curve, &s.pen_flow_curve, live);
    ui.horizontal(|ui| {
        ui.label("Pen smoothing");
        let mut percent = s.pen_smoothing * 100.0;
        if ui
            .add(crate::slider::Slider::new(&mut percent, 0.0..=100.0).suffix(" %"))
            .named("Pen smoothing")
            .on_hover_text("Takes the wobble of the hand out of pen strokes (0 = off)")
            .changed()
        {
            s.pen_smoothing = (percent / 100.0).clamp(0.0, 1.0);
        }
    });
    ui.weak(format!("Pen: {}", app.pen_status));
}

fn pad_and_touch(ui: &mut egui::Ui, app: &mut Ui, s: &mut Settings) {
    crate::theme::section_head(ui, "Tablet pad");
    ui.weak("The buttons, rings and strips on the tablet do nothing until you give them a job.");
    ui.label(match &app.input_log.last_pad {
        Some(last) => format!("Last from the pad: {last}"),
        None => "Press a pad button to see its number here.".into(),
    });
    let all_key = egui::Id::new("pentablet_all_buttons");
    let all: bool = ui.data(|d| d.get_temp(all_key)).unwrap_or(false);
    let shown = if all {
        MAX_PAD_BUTTONS
    } else {
        // Every button that already has a job is listed.
        let last_set = s
            .pad
            .buttons
            .iter()
            .rposition(Option::is_some)
            .map_or(0, |i| i + 1);
        FIRST_BUTTONS.max(last_set)
    };
    // Two buttons a row.
    egui::Grid::new("pentablet_buttons")
        .num_columns(4)
        .show(ui, |ui| {
            for (i, slot) in s.pad.buttons.iter_mut().enumerate().take(shown) {
                let name = format!("Pad button {}", i + 1);
                ui.label(format!("Button {}", i + 1));
                action_choice(ui, &name, slot);
                if i % 2 == 1 || i + 1 == shown {
                    ui.end_row();
                }
            }
        });
    egui::Grid::new("pentablet_turns")
        .num_columns(6)
        .show(ui, |ui| {
            for (name, slot) in [
                ("Rings", &mut s.pad.ring),
                ("Strips", &mut s.pad.strip),
                ("Dials", &mut s.pad.dial),
            ] {
                ui.label(name);
                turn_choice(ui, &format!("Pad {}", name.to_lowercase()), slot);
            }
            ui.end_row();
        });
    ui.horizontal(|ui| {
        if shown < MAX_PAD_BUTTONS
            && ui
                .button("Show all buttons")
                .on_hover_text("Large tablets have up to 18 pad buttons")
                .clicked()
        {
            ui.data_mut(|d| d.insert_temp(all_key, true));
        }
        if !s.pad.is_empty() && ui.button("Give every pad control nothing to do").clicked() {
            s.pad = Default::default();
        }
    });

    ui.add_space(8.0);
    crate::theme::section_head(ui, "Touch");
    ui.horizontal(|ui| {
        crate::theme::toggle_switch(ui, &mut s.touch_gestures).named("Touch gestures");
        ui.label("Touch gestures on the canvas");
    });
    ui.weak(
        "Two fingers move, pinch and turn the view; a quick tap with two fingers undoes, with \
         three redoes. One finger draws like the mouse. Off while the pen is near the tablet.",
    );
}

/// One curve with its title, a straight-line reset and two shapes to start from.
fn curve_column(
    ui: &mut egui::Ui,
    name: &str,
    curve: &mut PressureCurve,
    on: bool,
    live: Option<f32>,
) {
    ui.vertical(|ui| {
        ui.set_width(CURVE_SIDE + 4.0);
        if on {
            ui.label(name);
        } else {
            ui.weak(format!("{name} (off)"));
        }
        crate::pencurve::editor(ui, curve, name, CURVE_SIDE, live);
        ui.horizontal(|ui| {
            for (label, tip, c) in [
                (
                    "Soft",
                    "A light touch already gives a lot",
                    PressureCurve::from_power(0.5),
                ),
                ("Straight", "As hard as you press", PressureCurve::linear()),
                (
                    "Firm",
                    "You must press harder",
                    PressureCurve::from_power(2.0),
                ),
            ] {
                if ui
                    .small_button(label)
                    .named(&format!("{name}: {label}"))
                    .on_hover_text(tip)
                    .clicked()
                {
                    *curve = c;
                }
            }
        });
    });
}

/// The job of a pad button: nothing, or any action that can have a shortcut.
fn action_choice(ui: &mut egui::Ui, name: &str, slot: &mut Option<Action>) {
    let shown = slot.map_or_else(|| "Nothing".to_string(), Action::label);
    egui::ComboBox::from_id_salt(("pad_button", name))
        .selected_text(shown)
        .height(320.0)
        .show_ui(ui, |ui| {
            ui.selectable_value(slot, None, "Nothing");
            for a in Action::all() {
                ui.selectable_value(slot, Some(a), a.label());
            }
        })
        .response
        .named(name);
}

fn turn_choice(ui: &mut egui::Ui, name: &str, slot: &mut TurnUse) {
    egui::ComboBox::from_id_salt(("pad_turn", name))
        .selected_text(slot.label())
        .show_ui(ui, |ui| {
            for u in TurnUse::ALL {
                ui.selectable_value(slot, u, u.label());
            }
        })
        .response
        .named(name);
}

#[cfg(test)]
mod tests {
    use crate::app::Ui;

    /// Runs the Preferences window on the Pen and tablet page (its pad half when `pad_part`)
    /// and returns the AccessKit names and the height the page needed.
    fn names(app: &mut Ui, pad_part: bool) -> (Vec<String>, f32) {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        ctx.data_mut(|d| d.insert_temp(egui::Id::new(super::SECTION_KEY), pad_part));
        let mut names = Vec::new();
        for _ in 0..3 {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1400.0, 1000.0),
                )),
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| crate::prefsui::window(ui.ctx(), app));
            out.textures_delta.clear();
            names = out
                .platform_output
                .accesskit_update
                .map(|u| {
                    u.nodes
                        .iter()
                        .filter_map(|(_, n)| n.label().map(String::from))
                        .collect()
                })
                .unwrap_or_default();
        }
        let used: f32 = ctx
            .data(|d| d.get_temp(egui::Id::new("test_prefs_page_height")))
            .unwrap_or(f32::INFINITY);
        (names, used)
    }

    #[test]
    fn the_pen_page_shows_both_curves_the_pad_and_the_touch_switch() {
        let mut app = Ui::new();
        app.prefs_open = true;
        app.prefs_page = crate::prefsui::PEN_PAGE;
        let (pressure, used) = names(&mut app, false);
        assert!(used <= 560.5, "the pressure half fits the page: {used}");
        let (pad, used) = names(&mut app, true);
        assert!(used <= 560.5, "the pad half fits the page: {used}");
        for (names, want) in [
            (&pressure, "Size curve"),
            (&pressure, "Flow curve"),
            (&pressure, "Pressure test pad"),
            (&pressure, "Size curve: Soft"),
            (&pressure, "Pen smoothing"),
            (&pad, "Pad button 1"),
            (&pad, "Pad button 8"),
            (&pad, "Pad rings"),
            (&pad, "Pad strips"),
            (&pad, "Pad dials"),
            (&pad, "Touch gestures"),
        ] {
            assert!(names.iter().any(|n| n == want), "{want}: {names:?}");
        }
        assert!(!pad.iter().any(|n| n == "Pad button 9"), "eight at first");
    }
}
