//! The snapping button of the options bar: a magnet that turns snapping on and off with one
//! click (the master switch of View > Snapping), lit while snapping is on, with a small arrow
//! (and a right-click menu) for what it snaps to. The options bar is the context line of both
//! layouts (a bar in the docked layout, a card in the floating one), so the button is there in
//! every persona that edits the page.

use crate::app::Ui;
use crate::keymap::Action;
use crate::persona::Persona;

/// Whether the persona shows the button (the Export persona has nothing to snap).
pub(crate) fn shown(app: &Ui) -> bool {
    app.persona != Persona::Export
}

/// The tooltip: the state and the shortcut.
pub(crate) fn tooltip(app: &Ui) -> String {
    let state = if app.settings.aids.snap.on {
        "On"
    } else {
        "Off"
    };
    let key = app
        .keymap
        .get(Action::ToggleSnapping)
        .map_or_else(String::new, |s| format!(" ({})", s.label()));
    format!(
        "Snapping: {state}{key}\nClick to turn it {}. The arrow or a right-click picks what it \
         snaps to. Hold Alt while dragging to skip it for that drag.",
        if app.settings.aids.snap.on {
            "off"
        } else {
            "on"
        }
    )
}

/// The magnet button and its arrow (kept narrow: the options bar is crowded in small windows).
pub(crate) fn show(ui: &mut egui::Ui, app: &mut Ui) {
    if !shown(app) {
        return;
    }
    let t = crate::theme::tokens();
    let on = app.settings.aids.snap.on;
    let side = crate::theme::CONTROL;
    let image = if on {
        crate::icons::Icon::Magnet.image_active(16.0, t.text)
    } else {
        crate::icons::Icon::Magnet.image(16.0, t.text_dim)
    };
    let button = ui
        .add(
            egui::Button::image(image)
                .selected(on)
                .frame_when_inactive(on)
                .min_size(egui::vec2(side - 4.0, side)),
        )
        .on_hover_text(tooltip(app));
    // Read as a switch by a screen reader: "Snapping", checked or not.
    button.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, on, "Snapping")
    });
    if button.clicked() {
        app.toggle_snapping();
    }
    let mut aids = app.settings.aids.clone();
    button.context_menu(|ui| kinds(ui, &mut aids));
    // The arrow: a narrow button with a painted chevron (egui's fonts lack the arrow glyphs).
    let (rect, arrow) = ui.allocate_exact_size(egui::vec2(10.0, side), egui::Sense::click());
    arrow.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "What snapping snaps to")
    });
    let arrow = arrow.on_hover_text("What snapping snaps to");
    let colour = if arrow.hovered() { t.text } else { t.text_dim };
    let c = rect.center();
    ui.painter().add(egui::Shape::convex_polygon(
        vec![
            c + egui::vec2(-3.5, -1.5),
            c + egui::vec2(3.5, -1.5),
            c + egui::vec2(0.0, 2.5),
        ],
        colour,
        egui::Stroke::NONE,
    ));
    egui::Popup::menu(&arrow).show(|ui| kinds(ui, &mut aids));
    if aids != app.settings.aids {
        app.apply_aids(aids);
    }
}

/// The switches of View > Snapping, for the menu of the button.
fn kinds(ui: &mut egui::Ui, aids: &mut crate::settings::ViewAids) {
    ui.checkbox(&mut aids.snap.on, "Snapping");
    ui.separator();
    ui.add_enabled_ui(aids.snap.on, |ui| {
        ui.checkbox(&mut aids.snap.pixels, "To whole pixels");
        ui.checkbox(&mut aids.snap.to_grid, "To grid (while it is shown)");
        ui.checkbox(&mut aids.snap.to_guides, "To guides");
        ui.checkbox(&mut aids.snap.to_layers, "To other layers (geometry)");
        ui.checkbox(&mut aids.snap.to_canvas, "To page edges and centre");
    });
}
