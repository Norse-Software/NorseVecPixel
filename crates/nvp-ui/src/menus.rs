//! Menu bar, persona switcher, options bar, tool column and status bar.
//! Every item does something; a row that is greyed out only waits for a document or a selection.

use crate::theme::FieldExt as _;
use egui::{Button, RichText};
use nvp_core::{LayerKind, RemoveLayer};

use crate::app::{Adjust, AdjustKind, FileAction, MarqueeShape, NewMask, Request, TransformOp, Ui};
use crate::canvas::ViewCmd;
use crate::keymap::Action;
use crate::layout::PanelRequest;
use crate::persona::{Persona, Tool};
use crate::theme::Named;

/// The path operations of the Vector menu (Convert to Curves, compound paths, Expand Stroke and
/// Appearance, Simplify, Offset Path, Average Nodes). All are destructive; each is one undo step.
fn vector_path_items(ui: &mut egui::Ui, app: &mut Ui) {
    let shape = app.selected.filter(|&id| app.doc.vector(id).is_some());
    let has_text = app.selection().iter().any(|&id| app.doc.text(id).is_some());
    if ui
        .add_enabled(has_text, Button::new("Convert to Curves"))
        .on_hover_text("Turn the selected text into a shape made of its letters' outlines")
        .clicked()
    {
        app.convert_to_curves_selected();
        ui.close();
    }
    ui.separator();
    if ui
        .add_enabled(
            app.has_document && app.selection().len() >= 2,
            Button::new("Create Compound"),
        )
        .on_hover_text(
            "Join the selected shapes into one shape; where they overlap there is a hole",
        )
        .clicked()
    {
        app.combine_shapes(crate::vectorui::CombineOp::Compound);
        ui.close();
    }
    if ui
        .add_enabled(shape.is_some(), Button::new("Release Compound"))
        .on_hover_text("Split a shape made of several outlines into one shape per outline")
        .clicked()
        && let Some(id) = shape
    {
        app.release_compound_message(id);
        ui.close();
    }
    ui.separator();
    if ui
        .add_enabled(shape.is_some(), Button::new("Expand Stroke"))
        .on_hover_text("Turn the outline of the selected shape into a filled shape")
        .clicked()
    {
        app.expand_stroke_selected();
        ui.close();
    }
    if ui
        .add_enabled(shape.is_some(), Button::new("Expand Appearance"))
        .on_hover_text("Make every fill and outline of the selected shape a shape of its own")
        .clicked()
    {
        app.expand_appearance_selected();
        ui.close();
    }
    ui.separator();
    ui.menu_button("Simplify", |ui| {
        for (label, preset) in [
            ("Light", nvp_vector::SimplifyPreset::Light),
            ("Medium", nvp_vector::SimplifyPreset::Medium),
            ("Strong", nvp_vector::SimplifyPreset::Strong),
        ] {
            if ui
                .add_enabled(shape.is_some(), Button::new(label))
                .on_hover_text(format!(
                    "Within {} px, keeps corners over {} degrees; uses the selected nodes' paths \
                     (all paths when no node is selected)",
                    preset.tolerance(),
                    preset.corner_degrees()
                ))
                .clicked()
            {
                app.simplify_preset(preset);
                ui.close();
            }
        }
    });
    ui.menu_button("Offset Path", |ui| {
        ui.weak("Distance: the Node tool's Offset setting");
        for (label, join) in [
            ("Round corners", crate::pathopsui::JoinChoice::Round),
            ("Sharp corners", crate::pathopsui::JoinChoice::Miter),
            ("Bevelled corners", crate::pathopsui::JoinChoice::Bevel),
        ] {
            if ui
                .add_enabled(shape.is_some(), Button::new(label))
                .clicked()
            {
                app.offset_with_join(join);
                ui.close();
            }
        }
        ui.separator();
        if ui
            .add_enabled(
                shape.is_some(),
                Button::new("Copy of Open Path to One Side"),
            )
            .on_hover_text("A copy of each open path moved sideways; the original stays")
            .clicked()
        {
            app.offset_open_one_side(crate::pathopsui::JoinChoice::Round);
            ui.close();
        }
    });
    ui.menu_button("Average Nodes", |ui| {
        for (label, axis) in [
            ("Both Axes", nvp_vector::AverageAxis::Both),
            ("Horizontal", nvp_vector::AverageAxis::Horizontal),
            ("Vertical", nvp_vector::AverageAxis::Vertical),
        ] {
            if ui
                .add_enabled(shape.is_some(), Button::new(label))
                .on_hover_text("Move the selected nodes to their mean position")
                .clicked()
            {
                app.average_selected_nodes(axis);
                ui.close();
            }
        }
    });
    ui.separator();
    let two_shapes = app
        .selection()
        .iter()
        .filter(|&&id| app.doc.vector(id).is_some())
        .count()
        >= 2;
    if ui
        .add_enabled(two_shapes, Button::new("Blend…"))
        .on_hover_text("Shapes in between two selected shapes, with the colours mixed")
        .clicked()
    {
        app.open_blend_dialog();
        ui.close();
    }
    ui.menu_button("Repeat", |ui| {
        for (label, mode) in [
            ("Linear…", crate::pathops2ui::RepeatMode::Linear),
            ("Radial…", crate::pathops2ui::RepeatMode::Radial),
            ("Grid…", crate::pathops2ui::RepeatMode::Grid),
            ("Along Path…", crate::pathops2ui::RepeatMode::AlongPath),
        ] {
            if ui
                .add_enabled(shape.is_some(), Button::new(label))
                .on_hover_text("Copies of the selected shape, as a group")
                .clicked()
            {
                app.open_repeat_dialog(mode);
                ui.close();
            }
        }
    });
    let arrangeable = {
        let sel = app.selection();
        sel.len() >= 2 && sel.iter().any(|&id| app.doc.vector(id).is_some())
    };
    if ui
        .add_enabled(arrangeable, Button::new("Arrange Along Path…"))
        .on_hover_text(
            "Put the selected objects on the selected path (a shape), or spread them inside it, \
             with a preview on the canvas",
        )
        .clicked()
    {
        app.open_arrange_dialog();
        ui.close();
    }
    ui.separator();
}

/// The list of adjustments to add, shared by the Layer menu, the Pixel menu and the panel.
pub fn adjustment_items(ui: &mut egui::Ui, app: &mut Ui) {
    for kind in nvp_core::adjust::KINDS {
        let label = nvp_core::Adjustment::label_of(kind);
        if kind == "lut3d" {
            // A look needs a file first.
            if ui.button(format!("{label}...")).clicked() {
                app.ask_for_path(crate::app::FileAction::LoadLut);
                ui.close();
            }
        } else if ui.button(label).clicked() {
            app.add_adjustment(kind);
            ui.close();
        }
    }
}

/// The list of live filters to add.
pub fn filter_items(ui: &mut egui::Ui, app: &mut Ui) {
    for kind in nvp_core::filter::KINDS {
        // Dehaze has no GPU version, so it cannot be a live layer.
        if nvp_core::Filter::default_for(kind).is_some_and(|f| f.is_cpu_only()) {
            continue;
        }
        if ui.button(nvp_core::Filter::label_of(kind)).clicked() {
            app.add_filter(kind);
            ui.close();
        }
    }
}

/// Mask commands, shared by the Pixel menu, the Layer menu and the Layers panel.
pub fn mask_items(ui: &mut egui::Ui, app: &mut Ui) {
    let has_layer = app.selected.is_some();
    let has_mask = app.selected.is_some_and(|id| app.doc.mask(id).is_some());
    for (label, kind, enabled) in [
        ("Add Mask: Reveal All", NewMask::RevealAll, has_layer),
        ("Add Mask: Hide All", NewMask::HideAll, has_layer),
        (
            "Add Mask from Selection",
            NewMask::FromSelection,
            has_layer && app.doc.selection().is_some(),
        ),
    ] {
        if ui.add_enabled(enabled, Button::new(label)).clicked() {
            app.add_mask(kind);
            ui.close();
        }
    }
    ui.separator();
    if ui
        .add_enabled(
            has_mask,
            Button::new("Invert Mask")
                .shortcut_text(app.keymap.hint(Action::InvertMask).trim().to_string()),
        )
        .clicked()
    {
        app.invert_mask();
        ui.close();
    }
    let enabled_now = app
        .selected
        .and_then(|id| app.doc.layer(id))
        .is_some_and(|l| l.mask_enabled);
    let toggle = if enabled_now {
        "Disable Mask"
    } else {
        "Enable Mask"
    };
    if ui.add_enabled(has_mask, Button::new(toggle)).clicked() {
        app.toggle_mask_enabled();
        ui.close();
    }
    let can_apply = has_mask
        && app
            .selected
            .and_then(|id| app.doc.layer(id))
            .is_some_and(|l| l.kind == nvp_core::LayerKind::Pixel);
    if ui
        .add_enabled(can_apply, Button::new("Apply Mask"))
        .clicked()
    {
        app.apply_mask();
        ui.close();
    }
    if ui
        .add_enabled(
            has_mask,
            Button::new(if app.view_mask {
                "Hide Mask View    \\"
            } else {
                "View Mask    \\"
            }),
        )
        .clicked()
    {
        app.view_mask = !app.view_mask;
        ui.close();
    }
    if ui
        .add_enabled(has_mask, Button::new("Delete Mask"))
        .clicked()
    {
        app.delete_mask();
        ui.close();
    }
}

/// A top-level menu whose body scrolls when it is taller than the room left below the menu
/// bar (the Edit and Layer menus ran past the bottom of a 1000 pt window, so Cut/Copy/Paste and
/// everything after Layer > Transform could not be reached).
///
/// Inside the one "Menu" button of a narrow floating top bar the menus are submenus, which open
/// beside their row: a row low in the list left the Window submenu only the room under it, so
/// most of it scrolled behind a scroll bar that does not show at rest, and the rows after
/// Shape looked cut off by the window edge. A submenu therefore asks for the window's height
/// (egui moves it up to fit the window), and the scroll bar shows at rest.
fn top_menu(ui: &mut egui::Ui, title: &'static str, add: impl FnOnce(&mut egui::Ui)) {
    let submenu = egui::containers::menu::is_in_menu(ui);
    ui.menu_button(crate::lang::menu_title(title), |ui| {
        let window = ui.ctx().content_rect();
        let bottom = window.bottom();
        let top = if submenu {
            window.top() + 16.0
        } else {
            ui.cursor().top()
        };
        let room = (bottom - top - 16.0).max(120.0);
        ui.spacing_mut().scroll = crate::theme::dock_scroll_style();
        // The popup's own available height is smaller than the room below the bar, and a
        // scroll area would shrink to it: ask for the room (a short menu still shrinks to its
        // items).
        egui::ScrollArea::vertical()
            .max_height(room)
            .min_scrolled_height(room)
            .show(ui, add);
    });
}

pub fn menu_bar(ui: &mut egui::Ui, app: &mut Ui) {
    egui::MenuBar::new().ui(ui, |ui| {
        // The logo (opens About) at the start of the row; the document state and the Autosave
        // switch at its end (topbar.rs). The row is mirrored when the interface runs right to
        // left.
        crate::lang::mirrored_row(ui, |ui| {
            crate::topbar::logo(ui, app);
            ui.add_space(6.0);
            menu_items(ui, app);
            crate::topbar::document_state(ui, app);
        });
    });
}

/// The titles of the top-level menus, in their order on the row.
pub const MENU_TITLES: [&str; 11] = [
    "File", "Edit", "Document", "Text", "Vector", "Pixel", "Layer", "View", "Window", "Plugins",
    "Help",
];

/// The top-level menus (File ... Help), one after another: on the menu bar, or inside the one
/// "Menu" button of the floating top bar when the row is short.
pub fn menu_items(ui: &mut egui::Ui, app: &mut Ui) {
    top_menu(ui, "File", |ui| {
        if ui
            .add(item(format!("New{}", app.keymap.hint(Action::New))))
            .clicked()
        {
            app.request(Request::New);
            ui.close();
        }
        if ui
            .add(item(format!("Open…{}", app.keymap.hint(Action::Open))))
            .clicked()
        {
            app.request(Request::Open);
            ui.close();
        }
        ui.menu_button("Open Example", |ui| {
            for (id, title, _) in crate::effectexamples::EXAMPLES {
                if ui.button(title).clicked() {
                    if let Err(e) = app.open_example(id) {
                        app.message = Some(e);
                    }
                    ui.close();
                }
            }
        });
        ui.menu_button("Open Recent", |ui| {
            let recent: Vec<_> = app.recent.paths().to_vec();
            if recent.is_empty() {
                ui.add_enabled(false, Button::new("(none)"));
            }
            for path in recent {
                let label = path.file_name().map_or_else(
                    || path.display().to_string(),
                    |n| n.to_string_lossy().into_owned(),
                );
                if ui
                    .button(label)
                    .on_hover_text(path.display().to_string())
                    .clicked()
                {
                    app.request(Request::OpenPath(path));
                    ui.close();
                }
            }
            if !app.recent.paths().is_empty() {
                ui.separator();
                if ui.button("Clear list").clicked() {
                    app.recent.clear();
                    ui.close();
                }
            }
        });
        ui.separator();
        if ui
            .add_enabled(
                app.has_document,
                item(format!("Close{}", app.keymap.hint(Action::Close))),
            )
            .clicked()
        {
            app.request(Request::Close);
            ui.close();
        }
        ui.separator();
        if ui
            .add_enabled(
                app.has_document,
                item(format!("Save{}", app.keymap.hint(Action::Save))),
            )
            .clicked()
        {
            app.save();
            ui.close();
        }
        if ui
            .add_enabled(
                app.has_document,
                item(format!("Save As…{}", app.keymap.hint(Action::SaveAs))),
            )
            .clicked()
        {
            app.ask_for_path(FileAction::Save);
            ui.close();
        }
        ui.separator();
        for (label, action) in [
            ("Place Image…", FileAction::Place),
            ("Export…", FileAction::Export),
        ] {
            if ui
                .add_enabled(app.has_document, Button::new(label))
                .clicked()
            {
                app.ask_for_path(action);
                ui.close();
            }
        }
        if ui
            .add_enabled(
                app.has_document && app.has_artboards(),
                Button::new("Export Artboards…"),
            )
            .on_hover_text("Saves every artboard as its own picture")
            .clicked()
        {
            app.ask_for_path(FileAction::ExportArtboards);
            ui.close();
        }
        if ui
            .add_enabled(app.has_document, Button::new("Export PDF…"))
            .on_hover_text(
                "Writes every page (or the whole canvas) as a PDF with sharp text and shapes",
            )
            .clicked()
        {
            app.ask_for_path(FileAction::ExportPdf);
            ui.close();
        }
        if ui
            .add_enabled(app.has_document, Button::new("Export Lottie…"))
            .on_hover_text("Writes the animation as Lottie JSON for web and app players")
            .clicked()
        {
            app.ask_for_path(FileAction::ExportLottie);
            ui.close();
        }
        if ui
            .button("Import Lottie…")
            .on_hover_text("Opens a Lottie JSON animation as a new document")
            .clicked()
        {
            app.ask_for_path(FileAction::ImportLottie);
            ui.close();
        }
        if ui
            .add_enabled(
                app.has_document,
                item(format!("Print…{}", app.keymap.hint(Action::Print))),
            )
            .on_hover_text("Sends the document to a printer through the system's print service")
            .clicked()
        {
            app.open_print();
            ui.close();
        }
        if ui
            .button("Batch Process…")
            .on_hover_text("Runs a macro on every picture in a folder")
            .clicked()
        {
            app.macros.batch.open = true;
            ui.close();
        }
        if ui
            .button("Render Queue…")
            .on_hover_text("Videos, animated pictures and picture sequences of the timeline")
            .clicked()
        {
            app.render_queue.open = true;
            ui.close();
        }
        ui.separator();
        if ui
            .add(item(format!(
                "Preferences…{}",
                app.keymap.hint(Action::Preferences)
            )))
            .clicked()
        {
            app.prefs_open = true;
            ui.close();
        }
        ui.separator();
        if ui.button("Quit").clicked() {
            app.request(Request::Quit);
            ui.close();
        }
    });
    ui.add_enabled_ui(app.has_document, |ui| {
        top_menu(ui, "Edit", |ui| {
            if ui.add(item(format!("Undo{}", app.keymap.hint(Action::Undo)))).clicked() {
                app.undo();
                ui.close();
            }
            if ui.add(item(format!("Redo{}", app.keymap.hint(Action::Redo)))).clicked() {
                app.redo();
                ui.close();
            }
            ui.separator();
            if ui
                .add_enabled(app.selected.is_some(), Button::new("Delete Layer"))
                .clicked()
                && let Some(id) = app.selected.take()
            {
                app.exec(RemoveLayer::new(id));
                ui.close();
            }
            ui.separator();
            if ui
                .add(item(format!("Preferences…{}", app.keymap.hint(Action::Preferences))))
                .clicked()
            {
                app.prefs_open = true;
                ui.close();
            }
            if ui.button("Keyboard Shortcuts…").clicked() {
                app.keys_open = true;
                ui.close();
            }
            if ui.button("Customize Toolbar…").clicked() {
                app.toolbar_open = true;
                ui.close();
            }
            ui.separator();
            if ui.add(item(format!("Select All{}", app.keymap.hint(Action::SelectAll)))).clicked() {
                app.select_all();
                ui.close();
            }
            if ui.add(item(format!("Deselect{}", app.keymap.hint(Action::Deselect)))).clicked() {
                app.run_action(Action::Deselect);
                ui.close();
            }
            if ui.add(item(format!("Invert Selection{}", app.keymap.hint(Action::InvertSelection)))).clicked() {
                app.invert_selection();
                ui.close();
            }
            for (label, kind) in [
                ("Feather Selection…", AdjustKind::Feather),
                ("Grow Selection…", AdjustKind::Grow),
                ("Shrink Selection…", AdjustKind::Shrink),
            ] {
                if ui
                    .add_enabled(app.doc.selection().is_some(), Button::new(label))
                    .clicked()
                {
                    app.adjust = Some(Adjust { kind, amount: 5 });
                    ui.close();
                }
            }
            let has_sel = app.doc.selection().is_some();
            for (label, mode) in [
                ("Refine Edge…", crate::selectui::Mode::Refine),
                ("Border Selection…", crate::selectui::Mode::Border),
            ] {
                if ui.add_enabled(has_sel, Button::new(label)).clicked() {
                    app.select_ui.open_as(mode);
                    ui.close();
                }
            }
            if ui
                .add_enabled(
                    has_sel,
                    item(format!(
                        "Select and Mask…{}",
                        app.keymap.hint(Action::SelectAndMask)
                    )),
                )
                .clicked()
            {
                app.run_action(Action::SelectAndMask);
                ui.close();
            }
            for (label, mode) in [
                ("Colour Range…", crate::selectui::Mode::ColourRange),
                ("Select by Tone…", crate::selectui::Mode::Tone),
            ] {
                if ui.add_enabled(app.has_document, Button::new(label)).clicked() {
                    app.select_ui.open_as(mode);
                    ui.close();
                }
            }
            ui.menu_button("Selection from", |ui| {
                let layer = app.selected.filter(|_| app.has_document);
                let is_shape = layer.is_some_and(|id| app.doc.vector(id).is_some());
                let has_mask = layer.is_some_and(|id| app.doc.mask(id).is_some());
                if ui.add_enabled(layer.is_some(), Button::new("Layer Opacity")).clicked() {
                    if let Some(id) = layer
                        && let Err(e) = app.selection_from_layer(id, nvp_core::SelectOp::Replace)
                    {
                        app.message = Some(e);
                    }
                    ui.close();
                }
                if ui.add_enabled(has_mask, Button::new("Layer Mask")).clicked() {
                    if let Some(id) = layer
                        && let Err(e) =
                            app.selection_from_layer_mask(id, nvp_core::SelectOp::Replace)
                    {
                        app.message = Some(e);
                    }
                    ui.close();
                }
                if ui.add_enabled(is_shape, Button::new("Shape Outline")).clicked() {
                    if let Some(id) = layer
                        && let Err(e) = app.selection_from_shape(id, nvp_core::SelectOp::Replace)
                    {
                        app.message = Some(e);
                    }
                    ui.close();
                }
            });
            if ui.add_enabled(has_sel, Button::new("Make Shape from Selection")).clicked() {
                if let Err(e) = app.shape_from_selection(true, 0.75) {
                    app.message = Some(e);
                }
                ui.close();
            }
            if ui
                .add_enabled(
                    app.has_document,
                    item(format!(
                        "Free Transform{}",
                        app.keymap.hint(Action::FreeTransform)
                    )),
                )
                .clicked()
            {
                app.toggle_free_transform();
                ui.close();
            }
            if ui.add_enabled(has_sel, Button::new("Transform Selection")).clicked() {
                if let Err(e) = app.begin_selection_transform() {
                    app.message = Some(e);
                }
                ui.close();
            }
            if ui.add_enabled(has_sel, Button::new("Save Selection")).clicked() {
                let name = format!("Selection {}", app.doc.channels().len() + 1);
                app.selection_to_channel(&name);
                ui.close();
            }
            ui.menu_button("Load Selection", |ui| {
                let list: Vec<(u32, String)> = app
                    .doc
                    .channels()
                    .iter()
                    .map(|c| (c.id, c.name.clone()))
                    .collect();
                if list.is_empty() {
                    ui.add_enabled(false, Button::new("No saved selections"));
                }
                for (id, name) in list {
                    if ui.button(name).clicked() {
                        app.load_selection_channel(id);
                        ui.close();
                    }
                }
            });
            if ui
                .add_enabled(
                    app.has_document,
                    Button::selectable(app.quick_mask.is_some(), "Quick Mask Mode")
                        .shortcut_text(app.keymap.hint(Action::QuickMask).trim().to_string()),
                )
                .clicked()
            {
                app.toggle_quick_mask();
                ui.close();
            }
            if ui
                .add_enabled(
                    app.has_document,
                    Button::selectable(app.quick_protect, "Quick Mask Shows Protected Areas"),
                )
                .on_hover_text("Red covers what is NOT selected, instead of what is selected")
                .clicked()
            {
                app.quick_protect = !app.quick_protect;
                ui.close();
            }
            ui.separator();
            if ui.add(item(format!("Fill Selection{}", app.keymap.hint(Action::FillSelection)))).clicked() {
                app.fill_region(None, false, "Fill selection");
                ui.close();
            }
            if ui.add(item("Clear Selection Contents    Delete")).clicked() {
                app.fill_region(None, true, "Clear selection");
                ui.close();
            }
            ui.separator();
            if ui
                .add_enabled(app.has_document && app.selected.is_some(), item("Cut    Ctrl+X"))
                .clicked()
            {
                app.copy_layers(true);
                ui.close();
            }
            if ui
                .add_enabled(app.has_document && app.selected.is_some(), item("Copy    Ctrl+C"))
                .clicked()
            {
                app.copy_layers(false);
                ui.close();
            }
            if ui
                .add_enabled(app.has_document, item("Paste    Ctrl+V"))
                .clicked()
            {
                app.paste_from_clipboard();
                ui.close();
            }
            if ui
                .add_enabled(app.clip_backend.available(), Button::new("Paste as New Document"))
                .on_disabled_hover_text("Needs wl-clipboard (Wayland) or xclip (X11)")
                .clicked()
            {
                app.paste_as_new_document();
                ui.close();
            }
            if ui
                .add_enabled(
                    app.has_document && app.clip_backend.available(),
                    Button::new("Copy Meme"),
                )
                .on_hover_text("The whole picture goes to the clipboard as PNG, ready to paste into a chat")
                .on_disabled_hover_text("Needs a document and wl-clipboard (Wayland) or xclip (X11)")
                .clicked()
            {
                app.copy_meme_notice();
                ui.close();
            }
            ui.separator();
            let mut vector = app.settings.clipboard_vector;
            if ui
                .checkbox(&mut vector, "Copy vector layers as SVG")
                .on_hover_text(
                    "On: copied shapes and text reach other programs as editable SVG. \
                     Off: always as a picture (PNG).",
                )
                .changed()
            {
                app.settings.clipboard_vector = vector;
                app.settings.save(app.settings_file.as_deref());
            }
        });
        top_menu(ui, "Document", |ui| {
            if ui
                .add_enabled(app.has_document, Button::new("Document Info…"))
                .clicked()
            {
                app.info_dialog = Some(app.doc.info().clone());
                ui.close();
            }
            if ui
                .add_enabled(app.has_document, Button::new("Data Merge…"))
                .on_hover_text("Fill {Column} placeholders from a CSV, TSV or JSON file")
                .clicked()
            {
                app.merge.open = true;
                ui.close();
            }
            if ui
                .add_enabled(app.has_document, Button::new("Preflight…"))
                .on_hover_text("Check fonts, resolution, overset text, bleed and more")
                .clicked()
            {
                app.flight.preflight_open = true;
                ui.close();
            }
            if ui
                .add_enabled(app.has_document, Button::new("Package…"))
                .on_hover_text("Collect the document, its fonts and linked files")
                .clicked()
            {
                app.flight.package_open = true;
                ui.close();
            }
            ui.separator();
            if ui
                .add_enabled(
                    app.doc.selection().is_some(),
                    Button::new("Crop to Selection"),
                )
                .clicked()
            {
                app.crop_to_selection();
                ui.close();
            }
            if ui
                .add_enabled(app.has_document, Button::new("Crop to Aspect Ratio…"))
                .on_hover_text("Crop the canvas to a ratio such as 16:9")
                .clicked()
            {
                app.ratio_dialog = Some(crate::extraops::RatioDraft::default());
                ui.close();
            }
            if ui
                .add_enabled(app.has_document, Button::new("Duplicate Artboard"))
                .on_hover_text("Copy the artboard of the selected layer, with the layers inside it")
                .clicked()
            {
                app.duplicate_current_artboard();
                ui.close();
            }
            if ui
                .add_enabled(
                    app.doc.develop_source().is_some(),
                    Button::new("Re-develop RAW…"),
                )
                .on_hover_text("Develop the camera RAW file this document came from again, as a new layer")
                .clicked()
            {
                app.redevelop();
                ui.close();
            }
            ui.separator();
            if ui
                .add_enabled(app.has_document, Button::new("Add Snapshot"))
                .clicked()
            {
                app.take_snapshot("");
                ui.close();
            }
            if ui
                .add_enabled(app.has_document, Button::new("Resources…"))
                .on_hover_text("Pictures, fonts, colour profiles and styles the document uses")
                .clicked()
            {
                app.resources.open = true;
                ui.close();
            }
            if ui
                .add_enabled(app.has_document, Button::new("Font Manager…"))
                .clicked()
            {
                app.fontmgr_open = true;
                ui.close();
            }
            if ui
                .add_enabled(app.has_document, Button::new("Snapshots…"))
                .clicked()
            {
                app.snapshots_open = true;
                ui.close();
            }
            if ui
                .add_enabled(app.has_document, Button::new("Layer Comps…"))
                .on_hover_text("Named arrangements of the layers")
                .clicked()
            {
                app.comps_open = true;
                ui.close();
            }
            ui.separator();
            if ui
                .add_enabled(app.has_document, Button::new("Flatten"))
                .on_hover_text("Makes all visible layers one picture layer")
                .clicked()
            {
                app.flatten_image();
                ui.close();
            }
            if ui
                .add_enabled(app.has_document, Button::new("Resize Image…"))
                .clicked()
            {
                app.macros.resize_open = true;
                app.macros.resize.how = app.settings.resampling;
                ui.close();
            }
            if ui
                .add_enabled(app.has_document, Button::new("Colour Mode…"))
                .clicked()
            {
                app.colour_open = true;
                ui.close();
            }
            ui.menu_button("Bits per Channel", |ui| {
                let current = app.doc.depth();
                for (depth, label, tip) in [
                    (nvp_core::Depth::U8, "8 bits", "Rounds every value to 8 bits (undo brings the old values back)"),
                    (nvp_core::Depth::U16, "16 bits", "Finer colour steps; nothing changes in the picture"),
                    (nvp_core::Depth::F32, "32 bits (HDR, floating point)", "Linear light, values above white are kept; uses four times the memory of 8 bits"),
                ] {
                    if ui
                        .add_enabled(app.has_document, egui::Button::selectable(current == depth, label))
                        .on_hover_text(tip)
                        .clicked()
                        && current != depth
                    {
                        app.exec(nvp_core::ConvertDepth::to(depth));
                        ui.close();
                    }
                }
            });
            if ui
                .add_enabled(app.has_document, Button::new("Flip Image Horizontally"))
                .clicked()
            {
                app.flip_image(true);
                ui.close();
            }
            if ui
                .add_enabled(app.has_document, Button::new("Flip Image Vertically"))
                .clicked()
            {
                app.flip_image(false);
                ui.close();
            }
            ui.separator();
            if ui.button("Macros…").clicked() {
                app.macros.open = true;
                ui.close();
            }
        });
        top_menu(ui, "Text", |ui| {
            if ui
                .add_enabled(app.has_document, Button::new("Insert Table of Contents"))
                .clicked()
            {
                app.insert_toc();
                ui.close();
            }
            let tocs = app.toc_layers();
            if ui
                .add_enabled(!tocs.is_empty(), Button::new("Update Table of Contents"))
                .on_hover_text("Makes the text of every table of contents again from the headings")
                .clicked()
            {
                app.update_tocs(None, None);
                ui.close();
            }
            let selected_toc = app
                .selected
                .filter(|id| app.doc.text(*id).is_some_and(|t| t.toc.is_some()));
            if ui
                .add_enabled(
                    selected_toc.is_some(),
                    Button::new("Table of Contents Settings…"),
                )
                .clicked()
            {
                if let Some(id) = selected_toc
                    && let Some(t) = app.doc.text(id).and_then(|t| t.toc.clone())
                {
                    app.toc_dialog = Some((id, t));
                }
                ui.close();
            }
            ui.separator();
            if ui
                .add_enabled(app.has_document, Button::new("Insert Index"))
                .clicked()
            {
                app.insert_index();
                ui.close();
            }
            if ui
                .add_enabled(!app.index_layers().is_empty(), Button::new("Update Index"))
                .on_hover_text("Finds the index terms in the document again and lists their pages")
                .clicked()
            {
                app.update_indexes(None, None);
                ui.close();
            }
            let selected_index = app
                .selected
                .filter(|id| app.doc.text(*id).is_some_and(|t| t.index.is_some()));
            if ui
                .add_enabled(selected_index.is_some(), Button::new("Index Settings…"))
                .clicked()
            {
                if let Some(id) = selected_index
                    && let Some(i) = app.doc.text(id).and_then(|t| t.index.clone())
                {
                    app.index_dialog = Some((id, i));
                }
                ui.close();
            }
            if ui
                .add_enabled(
                    app.text_session.is_some() && !app.index_layers().is_empty(),
                    Button::new("Add Selection to Index"),
                )
                .on_hover_text("Makes the selected word or phrase an index term and updates the index")
                .clicked()
            {
                if let Some(t) = app.text_edit(crate::textui::EditOp::Copy) {
                    app.add_index_term(&t);
                }
                ui.close();
            }
            ui.separator();
            let on_area = app
                .selected
                .is_some_and(|id| app.doc.text(id).is_some_and(|t| t.footnote_area));
            if ui
                .add_enabled(
                    app.selected.is_some_and(|id| app.doc.text(id).is_some()),
                    Button::new(if on_area {
                        "Footnote Area Off"
                    } else {
                        "Make Footnote Area"
                    }),
                )
                .on_hover_text("The selected text frame shows the footnotes of its page")
                .clicked()
            {
                app.toggle_footnote_area();
                ui.close();
            }
            if ui
                .add_enabled(
                    !app.footnote_areas().is_empty(),
                    Button::new("Update Footnotes"),
                )
                .clicked()
            {
                app.update_footnotes();
                ui.close();
            }
            ui.separator();
            if ui
                .add_enabled(app.has_document, Button::new("Text on Path…"))
                .on_hover_text("Run the selected text along a shape, or pour it into one")
                .clicked()
            {
                app.open_text_path();
                ui.close();
            }
            if ui
                .add_enabled(app.has_document, Button::new("Run Text Along Selected Shape"))
                .on_hover_text(
                    "With a path or shape selected: write new text along it. With a text \
                     layer selected too: run that text along it",
                )
                .clicked()
            {
                app.attach_selected_text_to_selected_shape();
                ui.close();
            }
            if ui
                .add_enabled(app.has_document, Button::new("Pour Text into Selected Shape"))
                .on_hover_text("Select a text layer and a closed shape layer together first")
                .clicked()
            {
                app.fit_selected_text_to_selected_shape();
                ui.close();
            }
        });
        top_menu(ui, "Vector", |ui| {
            vector_path_items(ui, app);
        });
        top_menu(ui, "Pixel", |ui| {
            ui.menu_button("Filters", |ui| {
                for kind in nvp_core::filter::KINDS {
                    if ui
                        .button(format!("{}…", nvp_core::Filter::label_of(kind)))
                        .clicked()
                    {
                        app.filter_dialog = nvp_core::Filter::default_for(kind);
                        ui.close();
                    }
                }
                crate::pluginsui::filter_menu(ui, app);
            });
            ui.menu_button("New Mask", |ui| mask_items(ui, app));
            ui.menu_button("New Adjustment Layer", |ui| adjustment_items(ui, app));
            ui.menu_button("New Live Filter Layer", |ui| filter_items(ui, app));
        });
        top_menu(ui, "Layer", |ui| {
            if ui.button("New Pixel Layer").clicked() {
                app.add_layer(LayerKind::Pixel);
                ui.close();
            }
            if ui
                .button("AI Image…")
                .on_hover_text("Describe a picture and get it as a new layer")
                .clicked()
            {
                app.ai.open = true;
                ui.close();
            }
            if ui
                .add_enabled(
                    app.has_document && app.selected.is_some(),
                    item(format!(
                        "Duplicate Layer{}",
                        app.keymap.hint(Action::DuplicateLayer)
                    )),
                )
                .clicked()
            {
                app.duplicate_selected();
                ui.close();
            }
            if ui
                .button("New Shape...")
                .on_hover_text("Switches to the Shape tool: drag on the canvas to draw")
                .clicked()
            {
                app.tool = Tool::Shape;
                ui.close();
            }
            if ui.button("New Group").clicked() {
                app.add_layer(LayerKind::Group);
                ui.close();
            }
            ui.menu_button("New Fill Layer", |ui| {
                for (name, make) in [
                    ("Solid Colour", nvp_core::FillData::solid([0.5, 0.5, 0.5])),
                    (
                        "Gradient",
                        nvp_core::FillData::gradient([0.1, 0.1, 0.5], [0.95, 0.6, 0.2]),
                    ),
                    (
                        "Pattern",
                        nvp_core::FillData::pattern(1, [0.2, 0.2, 0.2], [0.9, 0.9, 0.9]),
                    ),
                ] {
                    if ui.add_enabled(app.has_document, Button::new(name)).clicked() {
                        app.new_fill_layer(name, make);
                        ui.close();
                    }
                }
            });
            if ui
                .add_enabled(app.fill_target().is_some(), Button::new("Fill Layer…"))
                .on_hover_text("Change what the selected fill layer fills with")
                .clicked()
            {
                app.open_fill_options();
                ui.close();
            }
            ui.separator();
            let text_layer = app.selected.filter(|&id| app.doc.text(id).is_some());
            if ui
                .add_enabled(text_layer.is_some(), Button::new("Rasterise Text"))
                .on_hover_text(
                    "Turn the text into ordinary pixels; it can no longer be edited as text",
                )
                .clicked()
                && let Some(id) = text_layer
            {
                app.rasterise_text(id);
                ui.close();
            }
            if ui
                .add_enabled(text_layer.is_some(), Button::new("Convert Text to Shape"))
                .on_hover_text(
                    "Turn the letters into editable curves; the text can no longer be edited as text",
                )
                .clicked()
                && let Some(id) = text_layer
            {
                app.text_to_shape(id);
                ui.close();
            }
            let shape_layer = app.selected.filter(|&id| app.doc.vector(id).is_some());
            if ui
                .add_enabled(shape_layer.is_some(), Button::new("Rasterise Shape"))
                .on_hover_text(
                    "Turn the shape into ordinary pixels; it can no longer be edited as a shape",
                )
                .clicked()
                && let Some(id) = shape_layer
            {
                app.rasterise_vector(id);
                ui.close();
            }
            let picture_frame = app.selected_image_frame();
            if ui
                .add_enabled(picture_frame.is_some(), Button::new("Rasterise Picture Frame"))
                .on_hover_text(
                    "Turn the frame into ordinary pixels; the picture can no longer be moved or zoomed inside it",
                )
                .clicked()
                && let Some(id) = picture_frame
            {
                app.rasterise_image_frame(id);
                ui.close();
            }
            let table_layer = app.selected.filter(|&id| app.doc.table(id).is_some());
            if ui
                .add_enabled(table_layer.is_some(), Button::new("Rasterise Table"))
                .on_hover_text("Turn the table into ordinary pixels; it can no longer be edited as a table")
                .clicked()
                && let Some(id) = table_layer
            {
                app.rasterise_table(id);
                ui.close();
            }
            crate::smartui::layer_menu(ui, app);
            ui.menu_button("Combine Shapes", |ui| {
                let can = app.shapes_to_combine().len() >= 2;
                for op in crate::vectorui::CombineOp::ALL {
                    if ui
                        .add_enabled(can, Button::new(op.label()))
                        .on_hover_text(op.hint())
                        .clicked()
                    {
                        app.combine_shapes(op);
                        ui.close();
                    }
                }
            });
            ui.menu_button("Pathfinder", |ui| {
                let can = app.selection().len() >= 2;
                for op in nvp_vector::Pathfinder::ALL {
                    if ui
                        .add_enabled(can, Button::new(op.label()))
                        .on_hover_text(op.hint())
                        .clicked()
                    {
                        app.run_pathfinder(op);
                        ui.close();
                    }
                }
            });
            let shape = app.selected.filter(|&id| app.doc.vector(id).is_some());
            if ui
                .add_enabled(shape.is_some(), Button::new("Release Compound Path"))
                .on_hover_text("Split a shape made of several outlines into one shape per outline")
                .clicked()
                && let Some(id) = shape
            {
                app.release_compound_message(id);
                ui.close();
            }
            if ui
                .add_enabled(shape.is_some(), Button::new("Contour…"))
                .on_hover_text("Concentric copies of the outline of the selected shape")
                .clicked()
            {
                app.contour_dialog = Some(crate::pathfinderui::ContourDialog::default());
                ui.close();
            }
            let (can_group, can_ungroup) = {
                let top = app.top_level_selection();
                (
                    top.len() >= 2,
                    top.iter()
                        .any(|&id| app.doc.layer(id).is_some_and(|l| l.kind == LayerKind::Group)),
                )
            };
            if ui
                .add_enabled(can_group, Button::new("Group Selection"))
                .on_hover_text("Ctrl+G: puts the selected layers into one group")
                .clicked()
            {
                app.group_selection();
                ui.close();
            }
            if ui
                .add_enabled(can_ungroup, Button::new("Ungroup"))
                .on_hover_text("Ctrl+Shift+G: dissolves the selected group")
                .clicked()
            {
                app.ungroup_selection();
                ui.close();
            }
            let selected = app.selection();
            let all_clipped = !selected.is_empty()
                && selected
                    .iter()
                    .all(|&id| app.doc.layer(id).is_some_and(|l| l.clipped));
            if ui
                .add_enabled(
                    !selected.is_empty(),
                    Button::new(if all_clipped {
                        "Release Clipping Mask"
                    } else {
                        "Create Clipping Mask"
                    }),
                )
                .on_hover_text(
                    "A clipped layer only shows where the layer below it has something",
                )
                .clicked()
            {
                app.toggle_clipping();
                ui.close();
            }
            if ui
                .add_enabled(app.has_document, Button::new("Recolour Artwork…"))
                .on_hover_text(
                    "Change, shift or map the colours of the selected shapes (or all of them)",
                )
                .clicked()
            {
                app.recolour.open = true;
                ui.close();
            }
            let can_symbol = !app.selection().is_empty() && app.symbol_edit.is_none();
            if ui
                .add_enabled(can_symbol, Button::new("Create Symbol"))
                .on_hover_text("Makes the selected layers a symbol you can place many times")
                .clicked()
            {
                app.create_symbol();
                ui.close();
            }
            let sym = app.selected_symbol();
            if ui
                .add_enabled(sym.is_some(), Button::new("Edit Symbol"))
                .on_hover_text("Shows the master of the symbol of the selected instance")
                .clicked()
                && let Some(s) = sym
            {
                app.edit_symbol(s);
                ui.close();
            }
            if ui
                .add_enabled(
                    app.selected.is_some_and(|s| app.doc.instance_symbol(s).is_some()),
                    Button::new("Detach from Symbol"),
                )
                .on_hover_text("The selected instance becomes an ordinary group")
                .clicked()
            {
                app.detach_selected_instance();
                ui.close();
            }
            let group_sel = app
                .selected
                .filter(|&s| app.doc.layer(s).is_some_and(|l| l.kind == LayerKind::Group));
            if app.isolated().is_some() {
                if ui
                    .add(Button::new("Exit Isolation"))
                    .on_hover_text("Show and pick all layers again (Esc)")
                    .clicked()
                {
                    app.exit_isolation();
                    ui.close();
                }
            } else if ui
                .add_enabled(group_sel.is_some(), Button::new("Isolate Group"))
                .on_hover_text(
                    "Dim everything outside the selected group and pick only inside it. \
                     Double-click a layer in a group does the same",
                )
                .clicked()
                && let Some(g) = group_sel
            {
                app.enter_isolation(g);
                ui.close();
            }
            ui.menu_button("Align", |ui| {
                let enough = !app.selection().is_empty();
                for how in crate::selection::Align::ALL {
                    if ui.add_enabled(enough, Button::new(how.label())).clicked() {
                        app.align_selection(how);
                        ui.close();
                    }
                }
                ui.separator();
                let three = app.selection().len() >= 3;
                if ui
                    .add_enabled(three, Button::new("Distribute Horizontally"))
                    .on_hover_text("Equal gaps between three or more layers")
                    .clicked()
                {
                    app.distribute_selection(true);
                    ui.close();
                }
                if ui
                    .add_enabled(three, Button::new("Distribute Vertically"))
                    .on_hover_text("Equal gaps between three or more layers")
                    .clicked()
                {
                    app.distribute_selection(false);
                    ui.close();
                }
            });
            if ui
                .button("Select All Layers")
                .on_hover_text("Selects every visible, unlocked layer (Ctrl+click or Shift+click in the Layers panel picks some)")
                .clicked()
            {
                app.select_all_layers();
                ui.close();
            }
            ui.menu_button("Select Similar Layers", |ui| {
                let any = app.selected.is_some();
                for (label, by) in [
                    (
                        "Same Name (without number)",
                        crate::arrangeui::SimilarBy::Name,
                    ),
                    ("Same First Word", crate::arrangeui::SimilarBy::FirstWord),
                    ("Same Fill Colour", crate::arrangeui::SimilarBy::Colour),
                    ("Same Kind", crate::arrangeui::SimilarBy::Kind),
                ] {
                    if ui
                        .add_enabled(any, Button::new(label))
                        .on_hover_text(
                            "Selects every visible, unlocked layer like the selected one(s)",
                        )
                        .clicked()
                    {
                        app.select_similar(by);
                        ui.close();
                    }
                }
            });
            ui.menu_button("Transform", |ui| {
                if ui
                    .add_enabled(
                        app.has_document,
                        item(format!(
                            "Free Transform{}",
                            app.keymap.hint(Action::FreeTransform)
                        )),
                    )
                    .on_hover_text(
                        "Scale, turn, skew and move the selected layers (or, with a selection \
                         tool, the selection) with handles and numbers; Enter commits, Esc cancels",
                    )
                    .clicked()
                {
                    app.toggle_free_transform();
                    ui.close();
                }
                if ui
                    .add_enabled(
                        app.has_document && app.last_xf.is_some(),
                        item(format!(
                            "Transform Again{}",
                            app.keymap.hint(Action::TransformAgain)
                        )),
                    )
                    .on_hover_text("Repeats the last Free Transform on what is selected now")
                    .clicked()
                {
                    if let Err(e) = app.transform_again() {
                        app.message = Some(e);
                    }
                    ui.close();
                }
                for (label, mode, tip) in [
                    (
                        "Distort",
                        crate::freexf::XfMode::Distort,
                        "Free Transform with four free corners",
                    ),
                    (
                        "Perspective",
                        crate::freexf::XfMode::Perspective,
                        "Free Transform with corners that move in pairs, as seen at an angle",
                    ),
                    (
                        "Warp",
                        crate::freexf::XfMode::Warp,
                        "Free Transform with a smooth grid or a warp preset (arc, bulge, flag ...)",
                    ),
                ] {
                    if ui
                        .add_enabled(app.has_document, Button::new(label))
                        .on_hover_text(tip)
                        .clicked()
                    {
                        app.start_free_mode(mode);
                        ui.close();
                    }
                }
                ui.separator();
                for (label, op) in [
                    ("Flip Horizontal", TransformOp::FlipHorizontal),
                    ("Flip Vertical", TransformOp::FlipVertical),
                    ("Rotate 90° Clockwise", TransformOp::Rotate(90.0)),
                    ("Rotate 90° Counter-clockwise", TransformOp::Rotate(-90.0)),
                    ("Rotate 180°", TransformOp::Rotate(180.0)),
                    ("Reset Transform", TransformOp::Reset),
                ] {
                    if ui.add(item(label)).clicked() {
                        app.transform_op(op);
                        ui.close();
                    }
                }
                ui.separator();
                if ui.button("Apply Transform").clicked() {
                    app.apply_transform();
                    ui.close();
                }
            });
            ui.separator();
            if ui
                .add_enabled(
                    app.selected.is_some(),
                    item(format!("Rename Layer…{}", app.keymap.hint(Action::RenameLayer))),
                )
                .on_hover_text("Type a new name for the selected layer in the Layers panel")
                .clicked()
            {
                app.begin_rename_selected();
                ui.close();
            }
            ui.menu_button("Arrange", |ui| {
                use crate::layermenu::Arrange;
                for (label, how) in [
                    ("Bring to Front", Arrange::Front),
                    ("Bring Forward", Arrange::Forward),
                    ("Send Backward", Arrange::Backward),
                    ("Send to Back", Arrange::Back),
                ] {
                    if ui
                        .add_enabled(app.selected.is_some(), Button::new(label))
                        .clicked()
                    {
                        app.arrange_layers(how);
                        ui.close();
                    }
                }
            });
            if ui
                .add_enabled(app.has_document, Button::new("Lock All Layers"))
                .on_hover_text("Lock every layer so none can be painted on or moved")
                .clicked()
            {
                app.lock_all_layers(true);
                ui.close();
            }
            if ui
                .add_enabled(app.has_document, Button::new("Unlock All Layers"))
                .clicked()
            {
                app.lock_all_layers(false);
                ui.close();
            }
            if ui
                .add_enabled(app.blend_target().is_some(), Button::new("Blend Options…"))
                .on_hover_text("Fill opacity and blend ranges (\"blend if\")")
                .clicked()
            {
                app.open_blend_options();
                ui.close();
            }
            if ui
                .add_enabled(app.effects_target().is_some(), Button::new("Layer Effects…"))
                .on_hover_text("Outer glow and other looks that follow the layer's shape")
                .clicked()
            {
                app.open_effects();
                ui.close();
            }
            ui.separator();
            let many = app.selection().len() > 1;
            for (label, kind, enabled, tip) in [
                (
                    "Merge Down",
                    crate::mergeui::MergeKind::Down,
                    app.selected.is_some(),
                    "Join the selected layer with the layer below it",
                ),
                (
                    "Merge Selected",
                    crate::mergeui::MergeKind::Selected,
                    many,
                    "Join the selected layers into one",
                ),
                (
                    "Merge Visible",
                    crate::mergeui::MergeKind::Visible,
                    app.has_document,
                    "Join every visible layer of the top level into one",
                ),
                (
                    "Stamp Visible",
                    crate::mergeui::MergeKind::StampVisible,
                    app.has_document,
                    "A new layer that looks like everything visible; nothing is removed",
                ),
            ] {
                let hint = match kind {
                    crate::mergeui::MergeKind::Down => app.keymap.hint(Action::MergeDown),
                    crate::mergeui::MergeKind::StampVisible => app.keymap.hint(Action::StampVisible),
                    _ => String::new(),
                };
                if ui
                    .add_enabled(enabled, Button::new(label).shortcut_text(hint.trim().to_string()))
                    .on_hover_text(tip)
                    .clicked()
                {
                    app.merge_layers(kind);
                    ui.close();
                }
            }
            ui.menu_button("Merge Pictures", |ui| {
                for (label, method) in [
                    ("HDR Merge…", crate::mergepics::Method::Hdr),
                    ("Focus Stack…", crate::mergepics::Method::Focus),
                    ("Image Stack…", crate::mergepics::Method::Stack),
                    ("Panorama…", crate::mergepics::Method::Panorama),
                    ("Auto-Align Layers…", crate::mergepics::Method::Align),
                ] {
                    if ui
                        .add_enabled(app.has_document, Button::new(label))
                        .on_hover_text(method.about())
                        .clicked()
                    {
                        app.open_merge_dialog(method);
                        ui.close();
                    }
                }
            });
            ui.menu_button("Frequency Separation", |ui| {
                ui.label("Splits the layer into a blurred low layer and a detail layer");
                ui.add(
                    crate::slider::Slider::new(&mut app.freq_radius, 0.5..=100.0)
                        .text("Blur radius")
                        .logarithmic(true),
                );
                if ui
                    .add_enabled(app.selected.is_some(), Button::new("Separate"))
                    .clicked()
                {
                    let radius = app.freq_radius;
                    if let Err(e) = app.frequency_separation(radius) {
                        app.message = Some(e);
                    }
                    ui.close();
                }
            });
            ui.menu_button("Group Mode", |ui| {
                crate::livegroupui::menu_items(ui, app);
            });
            ui.menu_button("Colour Tag", |ui| {
                let sel = app.selection();
                if ui
                    .add_enabled(!sel.is_empty(), Button::new("No tag"))
                    .clicked()
                {
                    app.tag_layers(&sel, 0);
                    ui.close();
                }
                for (i, name) in nvp_core::TAG_NAMES.iter().enumerate() {
                    let tag = (i + 1) as u8;
                    let text = egui::RichText::new(*name).color(crate::mergeui::tag_color(tag));
                    if ui.add_enabled(!sel.is_empty(), Button::new(text)).clicked() {
                        app.tag_layers(&sel, tag);
                        ui.close();
                    }
                }
            });
        });
        });
    top_menu(ui, "View", |ui| {
        let colour = app.doc.colour().clone();
        if ui
            .add_enabled(
                app.has_document,
                egui::Button::selectable(app.outline_mode, "Outline Mode"),
            )
            .on_hover_text("Draws every shape as a one pixel line of its paths, without fills")
            .clicked()
        {
            let on = !app.outline_mode;
            app.set_outline_view(on);
            ui.close();
        }
        if ui
                .add_enabled(
                    app.has_document,
                    egui::Button::selectable(app.pixel_preview, "Pixel Preview"),
                )
                .on_hover_text("Shows shapes and text as the pixels they export to, not enlarged sharp when you zoom in")
                .clicked()
            {
                let on = !app.pixel_preview;
                app.set_pixel_preview(on);
                ui.close();
            }
        ui.separator();
        if ui
            .add_enabled(
                app.has_document,
                egui::Button::selectable(colour.proof_on, "Proof Colours"),
            )
            .on_hover_text(
                "Shows the picture as the proof device (see Document > Colour Mode) would print it",
            )
            .clicked()
        {
            crate::modeui::toggle_proof(app);
            ui.close();
        }
        if ui
            .add_enabled(
                app.has_document,
                egui::Button::selectable(colour.gamut_warning, "Gamut Warning"),
            )
            .on_hover_text("Marks colours the proof or print device cannot reproduce")
            .clicked()
        {
            crate::modeui::toggle_gamut(app);
            ui.close();
        }
        let float = app.has_document && app.doc.is_float();
        ui.add_enabled_ui(float, |ui| {
            ui.menu_button("View Transform", |ui| crate::sceneui::view_menu(ui, app))
                .response
                .on_disabled_hover_text("For 32-bit float documents");
        });
        ui.separator();
        if ui.add(item("Toggle UI    Tab")).clicked() {
            app.show_ui = !app.show_ui;
            ui.close();
        }
        ui.separator();
        ui.menu_button("Interface Scale", |ui| {
            for scale in crate::settings::SCALES {
                let current = (app.settings.ui_scale - scale).abs() < 1e-3;
                if ui
                    .radio(current, format!("{:.0} %", scale * 100.0))
                    .clicked()
                {
                    app.set_ui_scale(scale);
                    ui.close();
                }
            }
            ui.separator();
            ui.weak("For large or high-resolution screens");
        });
        ui.menu_button("File Dialogs", |ui| {
            // Radio marks, like the other one-of-several choices in this menu (a selected
            // label in a menu looked like a hovered row, so the choice was not visible).
            let builtin = app.settings.builtin_file_dialog;
            if ui.radio(!builtin, "System dialog").clicked() {
                app.set_builtin_file_dialog(false);
                ui.close();
            }
            if ui.radio(builtin, "Built-in dialog").clicked() {
                app.set_builtin_file_dialog(true);
                ui.close();
            }
        });
        ui.separator();
        if ui
            .add_enabled(
                app.doc.selection().is_some(),
                Button::new("Zoom to Selection"),
            )
            .clicked()
        {
            if let Err(e) = app.zoom_to_selection() {
                app.message = Some(e);
            }
            ui.close();
        }
        if ui
            .add_enabled(app.selected.is_some(), Button::new("Zoom to Layer"))
            .clicked()
        {
            if let Some(id) = app.selected
                && let Err(e) = app.zoom_to_layer(id)
            {
                app.message = Some(e);
            }
            ui.close();
        }
        for (label, cmd) in [
            (
                format!("Zoom to Fit{}", app.keymap.hint(Action::FitToWindow)),
                ViewCmd::FitToWindow,
            ),
            (
                format!("Actual Size{}", app.keymap.hint(Action::ActualSize)),
                ViewCmd::ActualSize,
            ),
            (
                format!("Zoom In{}", app.keymap.hint(Action::ZoomIn)),
                ViewCmd::ZoomIn,
            ),
            (
                format!("Zoom Out{}", app.keymap.hint(Action::ZoomOut)),
                ViewCmd::ZoomOut,
            ),
        ] {
            if ui.add(item(label)).clicked() {
                app.view.pending = Some(cmd);
                ui.close();
            }
        }
        if ui
                .button("Zoom to Whole Pixels")
                .on_hover_text("The nearest scale where every pixel is the same number of screen pixels (pixel art)")
                .clicked()
            {
                app.zoom_whole_pixels();
                ui.close();
            }
        ui.separator();
        for (label, cmd) in [
            (
                format!(
                    "Rotate Clockwise 15°{}",
                    app.keymap.hint(Action::RotateRight)
                ),
                ViewCmd::RotateBy(15f32.to_radians()),
            ),
            (
                format!(
                    "Rotate Counter-clockwise 15°{}",
                    app.keymap.hint(Action::RotateLeft)
                ),
                ViewCmd::RotateBy(-15f32.to_radians()),
            ),
            (
                format!("Reset Rotation{}", app.keymap.hint(Action::ResetRotation)),
                ViewCmd::ResetRotation,
            ),
        ] {
            if ui.add(item(label)).clicked() {
                app.view.pending = Some(cmd);
                ui.close();
            }
        }
        ui.separator();
        let mut aids = app.settings.aids.clone();
        ui.menu_button("Guides and Rulers", |ui| {
                let here = app.persona.index();
                ui.checkbox(
                    &mut aids.rulers[here],
                    format!("Rulers in {}{}", app.persona.label(), app.keymap.hint(Action::ToggleRulers)),
                )
                .on_hover_text(
                    "Rulers show while the view is not rotated. Drag from a ruler to make a guide",
                );
                ui.menu_button("Rulers in every persona", |ui| {
                    for p in Persona::ALL {
                        ui.checkbox(&mut aids.rulers[p.index()], p.label());
                    }
                    ui.separator();
                    ui.weak("Each persona (Vector, Pixel, Layout) remembers its own choice");
                });
                ui.checkbox(&mut aids.guides, format!("Show Guides{}", app.keymap.hint(Action::ToggleGuides)));
                ui.checkbox(&mut aids.guides_locked, "Lock Guides");
                ui.separator();
                if ui.button("Add Guide...").clicked() {
                    app.guide_dialog = Some((true, 0.0));
                    ui.close();
                }
                if ui
                    .add_enabled(!app.doc.guides().is_empty(), Button::new("Clear Guides"))
                    .clicked()
                {
                    app.clear_guides();
                    ui.close();
                }
                ui.separator();
                ui.weak("Move the Move tool over a guide to drag it; drag it back onto a ruler to remove it");
            });
        ui.menu_button("Grid", |ui| {
                ui.checkbox(&mut aids.grid, format!("Show Grid{}", app.keymap.hint(Action::ToggleGrid)));
                ui.checkbox(&mut aids.baseline_grid, "Show Baseline Grid")
                    .on_hover_text("The baseline grids of text frames (set in the Text window or with text_set_baseline_grid)");
                ui.horizontal(|ui| {
                    ui.label("Spacing");
                    ui.add_field(
                        egui::DragValue::new(&mut aids.grid_size)
                            .range(crate::settings::GRID_SIZE_RANGE)
                            .suffix(" px"),
                    ).named("Spacing");
                });
                ui.horizontal(|ui| {
                    ui.label("Subdivisions");
                    ui.add_field(
                        egui::DragValue::new(&mut aids.grid_subdiv)
                            .range(crate::settings::GRID_SUBDIV_RANGE),
                    ).named("Subdivisions");
                });
            });
        ui.menu_button("Pixel Grid", |ui| {
            use crate::settings::PixelGrid;
            ui.radio_value(
                &mut aids.pixel_grid,
                PixelGrid::Auto,
                "Automatic (zoomed in far)",
            );
            ui.radio_value(&mut aids.pixel_grid, PixelGrid::Always, "Always");
            ui.radio_value(&mut aids.pixel_grid, PixelGrid::Never, "Never");
            ui.weak("Lines between single pixels, only on pixel layers");
        });
        ui.menu_button("Snapping", |ui| {
                ui.checkbox(&mut aids.snap.on, format!("Snapping{}", app.keymap.hint(Action::ToggleSnapping)))
                    .on_hover_text("Pull things onto nearby lines while you drag. Hold Alt to skip it for one drag");
                ui.add_enabled_ui(aids.snap.on, |ui| {
                    ui.checkbox(&mut aids.snap.to_guides, "To guides");
                    ui.checkbox(&mut aids.snap.to_grid, "To grid (while it is shown)");
                    ui.checkbox(&mut aids.snap.to_layers, "To other layers");
                    ui.checkbox(&mut aids.snap.to_canvas, "To page edges and centre");
                    ui.checkbox(&mut aids.snap.to_spacing, "To equal spacing")
                        .on_hover_text("While the Move tool drags, keep the same gap on both sides of neighbouring layers, or repeat a gap of a row");
                    ui.checkbox(&mut aids.snap.pixels, "To whole pixels")
                        .on_hover_text("Nodes, shape corners and new points land on whole pixels unless they snap to a line");
                });
            });
        if aids != app.settings.aids {
            app.apply_aids(aids);
        }
    });
    top_menu(ui, "Window", |ui| {
        for tab in crate::panels::Tab::ALL {
            let showing = app.open_panels.contains(&tab);
            if ui.selectable_label(showing, tab.name()).clicked() {
                app.panel_request = Some(PanelRequest::Toggle(tab));
                ui.close();
            }
        }
        ui.separator();
        if ui.button("Plugins…").clicked() {
            app.plugins.open = true;
            app.plugins
                .ensure_loaded(app.settings.plugin_dir.as_deref());
            ui.close();
        }
        if ui.button("Reset Panel Layout").clicked() {
            app.panel_request = Some(PanelRequest::Reset);
            ui.close();
        }
        if ui.button("Meme…").clicked() {
            app.meme.open = true;
            ui.close();
        }
        ui.menu_button("Workspaces", |ui| {
            if ui.button("Save Current Layout…").clicked() {
                app.workspaces.save_open = true;
                ui.close();
            }
            let saved = app.workspace_list();
            if !saved.is_empty() {
                ui.separator();
            }
            for ws in saved {
                let current = app.workspaces.current.as_deref().is_some_and(|c| {
                    crate::workspaces::slug(c) == crate::workspaces::slug(&ws.name)
                });
                if ui.selectable_label(current, &ws.name).clicked() {
                    if let Err(e) = app.workspace_load(&ws.name) {
                        app.message = Some(e);
                    }
                    ui.close();
                }
            }
            ui.separator();
            if ui.button("Manage Workspaces…").clicked() {
                app.workspaces.open = true;
                ui.close();
            }
            if ui.button("Reset to Default").clicked() {
                app.workspace_reset();
                ui.close();
            }
        });
        window_menu_hint(ui);
    });
    top_menu(ui, "Plugins", |ui| crate::pluginsui::plugins_menu(ui, app));
    top_menu(ui, "Help", |ui| {
        if ui
            .button("Input Monitor…")
            .on_hover_text("Shows what the mouse, pen and touch devices send to the program")
            .clicked()
        {
            app.input_monitor_open = true;
            ui.close();
        }
        ui.separator();
        if ui
            .add(item(format!(
                "Command Palette…{}",
                app.keymap.hint(Action::CommandPalette)
            )))
            .on_hover_text("Search every menu command, tool and panel")
            .clicked()
        {
            app.open_palette();
            ui.close();
        }
        if ui
            .add(item(format!(
                "Help Topics…{}",
                app.keymap.hint(Action::Help)
            )))
            .on_hover_text("Searchable help pages; F1 opens the page of the tool in use")
            .clicked()
        {
            let topic = if app.help.topic.is_empty() {
                "getting-started".to_string()
            } else {
                app.help.topic.clone()
            };
            app.open_help(&topic);
            ui.close();
        }
        if ui.button("Welcome Tour…").clicked() {
            app.start_tour();
            ui.close();
        }
        ui.separator();
        if ui
            .button("Check for Updates…")
            .on_hover_text(
                "Asks GitHub once for the newest release; nothing is checked unless you ask",
            )
            .clicked()
        {
            app.check_for_updates(Some(ui.ctx()));
            ui.close();
        }
        ui.separator();
        if ui
            .button("Report a Problem…")
            .on_hover_text("Shows a report you can read, edit and copy into a GitHub issue")
            .clicked()
        {
            app.open_report(crate::reportui::ReportKind::Problem);
            ui.close();
        }
        if ui
            .button("Request a Feature…")
            .on_hover_text("Shows a request you can read, edit and copy into a GitHub issue")
            .clicked()
        {
            app.open_report(crate::reportui::ReportKind::Feature);
            ui.close();
        }
        ui.separator();
        if ui.button("About Norse Vecpixel…").clicked() {
            app.about_open = true;
            ui.close();
        }
    });
}

/// The hint at the foot of the Window menu. Menus lay their rows out justified, and a wrapped
/// label then spreads its words over the whole width (uneven gaps); this one wraps ragged and
/// keeps clear of the menu's scroll bar.
const WINDOW_MENU_HINT: &str = "Drag a panel's tab to move it";

fn window_menu_hint(ui: &mut egui::Ui) {
    ui.add_space(2.0);
    let width = (ui.available_width() - 14.0).max(40.0);
    ui.allocate_ui_with_layout(
        egui::vec2(width, 0.0),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            ui.set_max_width(width);
            ui.add(egui::Label::new(egui::RichText::new(WINDOW_MENU_HINT).weak()).wrap());
        },
    );
    ui.add_space(2.0);
}

pub fn persona_bar(ui: &mut egui::Ui, app: &mut Ui) {
    // A segmented control: a well (the track) holding plain words; the chosen persona is a
    // raised segment with a pearl edge, in the medium weight. The program's icon sits at the
    // start of the menu bar (topbar.rs).
    let t = crate::theme::tokens();
    segmented_track(ui, |ui| {
        for p in Persona::ALL {
            let selected = app.persona == p;
            let font = if selected {
                crate::uifont::medium(ui.ctx(), crate::theme::TEXT_LABEL)
            } else {
                egui::FontId::proportional(crate::theme::TEXT_BODY)
            };
            let text = RichText::new(p.display_label())
                .font(font)
                .color(if selected {
                    crate::theme::text_on(crate::theme::selection())
                } else {
                    t.text_dim
                });
            let response = ui
                .add(segment(text, selected, 64.0))
                .on_hover_text(p.display_description());
            response.ctx.accesskit_node_builder(response.id, |node| {
                node.set_description(p.display_description());
            });
            if response.clicked() {
                app.persona = p;
                app.tool = app.persona_tools(p).first().copied().unwrap_or_default();
            }
        }
    });
}

/// The height of a segment inside a segmented control's track.
pub const SEGMENT_HEIGHT: f32 = crate::theme::CONTROL_LG - 2.0 * SEGMENT_INSET;
/// The room between a segmented control's track and its segments.
pub const SEGMENT_INSET: f32 = 3.0;

/// The track of a segmented control (Frost): a well with the segments in a row inside it.
pub fn segmented_track<R>(
    ui: &mut egui::Ui,
    content: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<R> {
    let t = crate::theme::tokens();
    let hc = crate::theme::mode() == crate::theme::Mode::HighContrast;
    egui::Frame::new()
        .fill(t.input)
        .stroke(if hc {
            egui::Stroke::new(2.0, t.hairline)
        } else {
            egui::Stroke::NONE
        })
        .corner_radius(crate::theme::RADIUS + SEGMENT_INSET as u8)
        .inner_margin(egui::Margin::same(SEGMENT_INSET as i8))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                content(ui)
            })
            .inner
        })
}

/// One segment of a segmented control: frameless in the track, the chosen one raised with a
/// pearl edge.
pub fn segment(
    text: impl Into<egui::WidgetText>,
    selected: bool,
    min_width: f32,
) -> Button<'static> {
    let t = crate::theme::tokens();
    let mut b = Button::new(text)
        .min_size(egui::vec2(min_width, SEGMENT_HEIGHT))
        .selected(selected)
        .frame_when_inactive(selected)
        .corner_radius(crate::theme::RADIUS);
    if selected {
        b = b.fill(t.raised).stroke(egui::Stroke::new(
            if crate::theme::mode() == crate::theme::Mode::HighContrast {
                2.0
            } else {
                1.0
            },
            t.pearl,
        ));
    }
    b
}

/// Settings for the active tool (brush size etc.).
/// Returns the size of the row's contents (tests check that it never grows past one control).
pub fn options_bar(ui: &mut egui::Ui, app: &mut Ui) -> egui::Vec2 {
    app.sync_tool_brush();
    // A calmer row: the tool chip, then clusters of a dim label and its control, a hairline
    // only between groups of meaning. The bar has one fixed height (theme::OPTIONS_BAR_HEIGHT);
    // a row longer than the window scrolls sideways instead of being cut off.
    ui.scope(|ui| {
        let sp = ui.spacing_mut();
        sp.item_spacing.x = 8.0;
        sp.slider_width = 96.0;
        sp.combo_width = 96.0;
        ui.visuals_mut().widgets.noninteractive.fg_stroke.color = crate::theme::tokens().text_dim;
        // No scroll bar: its floating handle lay over the buttons (worst in the floating layout).
        // The faded ends, the wheel and dragging scroll the row instead.
        let out = egui::ScrollArea::horizontal()
            .id_salt("options_bar")
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.set_min_height(crate::theme::CONTROL);
                    options_bar_rows(ui, app);
                });
            });
        let (left, right) = scroll_cuts(
            out.state.offset.x,
            out.inner_rect.width(),
            out.content_size.x,
        );
        paint_scroll_fades(ui, out.inner_rect, left, right);
        // The faded ends are buttons of their own: a press there scrolls the row a step toward
        // that end and never reaches the control half hidden under the fade (it is registered
        // after the row's controls, so it lies on top of them).
        for (on, at_right) in [(left, false), (right, true)] {
            let Some(zone) = scroll_fade_rect(out.inner_rect, at_right).filter(|_| on) else {
                continue;
            };
            let id = ui.id().with(("options_bar_fade", at_right));
            let response = ui
                .interact(zone, id, egui::Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if response.clicked() {
                let mut state = out.state;
                state.offset.x = scroll_step(
                    state.offset.x,
                    out.inner_rect.width(),
                    out.content_size.x,
                    at_right,
                );
                state.store(ui.ctx(), out.id);
                ui.ctx().request_repaint();
            }
        }
        out.content_size
    })
    .inner
}

/// Whether a sideways scrolling row of `content` points shown `view` points wide from
/// `offset` hides something at its left and at its right end.
pub(crate) fn scroll_cuts(offset: f32, view: f32, content: f32) -> (bool, bool) {
    const SLACK: f32 = 1.0;
    (offset > SLACK, offset + view < content - SLACK)
}

/// The width of the fade at a cut end of the options bar.
pub(crate) const SCROLL_FADE: f32 = 28.0;

/// The faded end of a bar `rect` (None when the bar is too narrow to fade).
fn scroll_fade_rect(rect: egui::Rect, at_right: bool) -> Option<egui::Rect> {
    if rect.width() < SCROLL_FADE * 3.0 {
        return None;
    }
    Some(if at_right {
        egui::Rect::from_x_y_ranges(rect.right() - SCROLL_FADE..=rect.right(), rect.y_range())
    } else {
        egui::Rect::from_x_y_ranges(rect.left()..=rect.left() + SCROLL_FADE, rect.y_range())
    })
}

/// The offset after one click on a faded end: most of a view further toward that end, never
/// past either end of the row.
pub(crate) fn scroll_step(offset: f32, view: f32, content: f32, toward_right: bool) -> f32 {
    let step = (view * 0.6).max(SCROLL_FADE);
    let max = (content - view).max(0.0);
    let to = if toward_right {
        offset + step
    } else {
        offset - step
    };
    to.clamp(0.0, max)
}

/// A fade into the bar's own colour with a small chevron at each end of `rect` that hides
/// more of the row, so a cut field ("10...") says the row goes on and scrolls sideways.
fn paint_scroll_fades(ui: &egui::Ui, rect: egui::Rect, left: bool, right: bool) {
    let t = crate::theme::tokens();
    let painter = ui.painter_at(rect);
    let clear = egui::Color32::from_rgba_premultiplied(0, 0, 0, 0);
    for (on, at_right) in [(left, false), (right, true)] {
        if !on || scroll_fade_rect(rect, at_right).is_none() {
            continue;
        }
        let (x0, x1) = if at_right {
            (rect.right() - SCROLL_FADE, rect.right())
        } else {
            (rect.left() + SCROLL_FADE, rect.left())
        };
        // From clear at x0 to the bar's colour at the cut edge x1.
        let mut mesh = egui::Mesh::default();
        mesh.colored_vertex(egui::pos2(x0, rect.top()), clear);
        mesh.colored_vertex(egui::pos2(x1, rect.top()), t.chrome);
        mesh.colored_vertex(egui::pos2(x0, rect.bottom()), clear);
        mesh.colored_vertex(egui::pos2(x1, rect.bottom()), t.chrome);
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(1, 3, 2);
        painter.add(egui::Shape::mesh(mesh));
        let cx = if at_right { x1 - 7.0 } else { x1 + 7.0 };
        let dir = if at_right { 1.0 } else { -1.0 };
        let cy = rect.center().y;
        painter.add(egui::Shape::line(
            vec![
                egui::pos2(cx - 2.5 * dir, cy - 4.0),
                egui::pos2(cx + 1.5 * dir, cy),
                egui::pos2(cx - 2.5 * dir, cy + 4.0),
            ],
            egui::Stroke::new(1.5, t.text_dim),
        ));
    }
}

fn hint_id() -> egui::Id {
    egui::Id::new("options_bar_tool_hint")
}

/// A short hint for the tool in use ("Drag to draw · Enter applies"). It is shown in the status
/// bar, so the options bar keeps its room for settings.
pub fn tool_hint(ui: &egui::Ui, text: impl Into<String>) {
    let text: String = text.into();
    ui.ctx().data_mut(|d| {
        let all = match d.get_temp::<String>(hint_id()) {
            Some(before) if !before.is_empty() => format!("{before} · {text}"),
            _ => text,
        };
        d.insert_temp(hint_id(), all);
    });
}

/// The hint the options bar left this frame (taken: the next frame sets its own).
pub fn take_tool_hint(ctx: &egui::Context) -> Option<String> {
    ctx.data_mut(|d| {
        let h = d.get_temp::<String>(hint_id());
        d.remove_temp::<String>(hint_id());
        h.filter(|h| !h.is_empty())
    })
}

/// Width of the tool chip at the start of the options bar.
pub const TOOL_CHIP_WIDTH: f32 = 72.0;

/// The start of the options bar: the tool's icon and name in the medium weight in a fixed slot,
/// then a hairline.
fn tool_chip(ui: &mut egui::Ui, app: &Ui) {
    let t = crate::theme::tokens();
    let tool = app.tool;
    let font = crate::uifont::medium(ui.ctx(), crate::theme::TEXT_LABEL);
    let galley = ui
        .painter()
        .layout_no_wrap(tool.label().to_string(), font, t.text);
    let w = (16.0 + 6.0 + galley.size().x).max(TOOL_CHIP_WIDTH);
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(w, crate::theme::CONTROL), egui::Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, tool.label()));
    let icon = egui::Rect::from_min_size(
        egui::pos2(rect.left(), rect.center().y - 8.0),
        egui::vec2(16.0, 16.0),
    );
    tool.icon().image(16.0, t.text).paint_at(ui, icon);
    ui.painter().galley(
        egui::pos2(icon.right() + 6.0, rect.center().y - galley.size().y / 2.0),
        galley,
        t.text,
    );
    ui.separator();
}

/// The pen pressure settings of the Brush and Eraser, folded into one button: "Pen  2 on"
/// opens them.
fn pen_popover(ui: &mut egui::Ui, app: &mut Ui) {
    let before = (
        app.settings.pen_size,
        app.settings.pen_flow,
        app.settings.pen_tilt,
        app.settings.pen_smoothing,
    );
    let on = [before.0, before.1, before.2]
        .iter()
        .filter(|b| **b)
        .count();
    let t = crate::theme::tokens();
    let mut text = egui::text::LayoutJob::default();
    text.append(
        "Pen",
        0.0,
        egui::TextFormat::simple(egui::FontId::proportional(crate::theme::TEXT_BODY), t.text),
    );
    text.append(
        &format!("{on} on"),
        6.0,
        egui::TextFormat::simple(
            egui::FontId::proportional(crate::theme::TEXT_SMALL),
            t.text_dim,
        ),
    );
    let (r, _) = egui::containers::menu::MenuButton::new(text).ui(ui, |ui| {
        ui.label(RichText::new("Pen pressure changes").color(t.text_dim));
        ui.checkbox(&mut app.settings.pen_size, "Size")
            .on_hover_text("A harder press makes a bigger dab");
        ui.checkbox(&mut app.settings.pen_flow, "Flow")
            .on_hover_text("A harder press lays down more paint");
        ui.checkbox(&mut app.settings.pen_tilt, "Tilt")
            .on_hover_text(
                "A leaning pen turns and flattens the dab, like the side of a pencil lead",
            );
        if ui
            .button("Pressure curves...")
            .on_hover_text(
                "Shape how hard you must press for size and for paint, with a pad to try them",
            )
            .clicked()
        {
            app.prefs_open = true;
            app.prefs_page = crate::prefsui::PEN_PAGE;
            ui.close();
        }
        pen_smoothing_slider(ui, app);
        app.pen_map_hint(ui);
    });
    r.named("Pen pressure")
        .on_hover_text("What the pressure and tilt of a pen change");
    let now = (
        app.settings.pen_size,
        app.settings.pen_flow,
        app.settings.pen_tilt,
        app.settings.pen_smoothing,
    );
    if now != before {
        app.settings.save(app.settings_file.as_deref());
    }
}

/// The strength of the pen smoothing (`pensmooth`), shared by the Brush, Eraser and Pencil.
/// The caller saves the settings when it changed.
fn pen_smoothing_slider(ui: &mut egui::Ui, app: &mut Ui) {
    ui.horizontal(|ui| {
        ui.label("Pen smoothing");
        let mut percent = app.settings.pen_smoothing * 100.0;
        let r = ui
            .add(crate::slider::Slider::new(&mut percent, 0.0..=100.0).suffix(" %"))
            .named("Pen smoothing")
            .on_hover_text(
                "Takes the wobble of the hand and the noise of the pen out of strokes drawn with \
                 a pen (0 = off). Slow lines are smoothed most, fast ones are hardly delayed.",
            );
        if r.changed() {
            app.settings.pen_smoothing = (percent / 100.0).clamp(0.0, 1.0);
        }
    });
}

fn options_bar_rows(ui: &mut egui::Ui, app: &mut Ui) {
    if app.free_xf.as_ref().is_some_and(|f| !f.implicit) {
        // The bar keeps its fixed height; the Free Transform settings stay on one row.
        crate::snapbutton::show(ui, app);
        crate::freexf::options(ui, app);
        return;
    }
    if app.sel_xf.is_some() {
        crate::snapbutton::show(ui, app);
        crate::selmove::options(ui, app);
        return;
    }
    tool_chip(ui, app);
    crate::snapbutton::show(ui, app);
    match app.tool {
        Tool::Brush | Tool::Eraser => {
            if app.editable_mask_layer().is_some() {
                ui.colored_label(crate::theme::tokens().warning, "MASK");
            }
            let name = app
                .brush_origin
                .as_ref()
                .and_then(|r| app.brush_lib.get(r))
                .map_or("Custom brush", |p| p.name.as_str());
            let modified = if app.brush_modified() { " *" } else { "" };
            // As wide as the name with its " *" from the start: the mark appears during the
            // first drag of a slider, and the wider chip moved that slider under the pointer.
            let font = egui::TextStyle::Button.resolve(ui.style());
            let wide = ui
                .painter()
                .layout_no_wrap(format!("{name} *"), font, egui::Color32::WHITE)
                .size()
                .x
                + 2.0 * ui.spacing().button_padding.x;
            if ui
                .add(Button::new(format!("{name}{modified}")).min_size(egui::vec2(wide, 0.0)))
                .on_hover_text("Edit this brush")
                .clicked()
            {
                app.open_brush_dialog();
            }
            // The quick mask's own option comes first: at the end of the long Brush row it
            // was past the right edge of a 1600 pt floating bar and needed scrolling.
            crate::selectui::quick_mask_options(ui, app);
            ui.label("Size");
            let mut size = app.brush.radius * 2.0;
            if ui
                .add(
                    crate::slider::Slider::new(&mut size, 1.0..=600.0)
                        .logarithmic(true)
                        .max_decimals(0)
                        .suffix(" px"),
                )
                .named("Size")
                .changed()
            {
                app.brush.radius = (size / 2.0).max(0.5);
            }
            ui.label("Hardness");
            ui.add(crate::slider::Slider::new(&mut app.brush.hardness, 0.0..=1.0).percent())
                .named("Hardness");
            ui.label("Opacity");
            ui.add(crate::slider::Slider::new(&mut app.brush.opacity, 0.01..=1.0).percent())
                .named("Opacity");
            ui.separator();
            ui.label("Stabiliser");
            crate::brushui::stabiliser_controls(ui, app);
            crate::symmetryui::options(ui, app);
            ui.checkbox(&mut app.pixel_perfect, "Pixel perfect")
                .on_hover_text("Paint on whole pixels and leave out the inner corner of L-shaped turns (use a hard brush of size 1)");
            ui.separator();
            pen_popover(ui, app);
        }
        Tool::Marquee => {
            ui.selectable_value(&mut app.marquee_shape, MarqueeShape::Rectangle, "Rectangle");
            ui.selectable_value(&mut app.marquee_shape, MarqueeShape::Ellipse, "Ellipse");
            tool_hint(
                ui,
                "Shift adds · Alt subtracts · Shift+Alt intersects · click to deselect",
            );
        }
        Tool::Move => {
            ui.checkbox(&mut app.auto_select, "Auto-select");
            // In the Vector persona the tool picks paths, text and frames only, unless "All"
            // is chosen (a pixel layer under the paths is then picked too).
            if app.persona == Persona::Vector {
                for focus in crate::mover::MoveFocus::ALL {
                    let tip = match focus {
                        crate::mover::MoveFocus::Vector => {
                            "Pick paths, text and frames only: pixel layers stay where they are"
                        }
                        crate::mover::MoveFocus::All => "Pick any layer, pixel layers too",
                    };
                    ui.selectable_value(&mut app.move_focus, focus, focus.label())
                        .on_hover_text(tip);
                }
            }
            tool_hint(
                ui,
                "Drag to move · handles scale · corners keep proportions (Shift = free) · drag outside a corner to rotate",
            );
        }
        Tool::Dodge
        | Tool::Burn
        | Tool::Sponge
        | Tool::Smudge
        | Tool::BlurBrush
        | Tool::SharpenBrush
        | Tool::RedEye
        | Tool::ColourReplace => retouch_options(ui, app),
        Tool::Liquify => crate::liquifyui::liquify_options(ui, app),
        Tool::SpotHeal => crate::liquifyui::spot_heal_options(ui, app),
        Tool::Patch => crate::patchui::patch_options(ui, app),
        Tool::CloneStamp | Tool::Heal => {
            if app.editable_mask_layer().is_some() {
                ui.colored_label(crate::theme::tokens().warning, "MASK");
            }
            ui.label("Size");
            ui.add(crate::slider::Slider::new(
                &mut app.brush.radius,
                1.0..=300.0,
            ))
            .named("Size");
            ui.label("Hardness");
            ui.add(crate::slider::Slider::new(&mut app.brush.hardness, 0.0..=1.0).percent())
                .named("Hardness");
            ui.label("Opacity");
            ui.add(crate::slider::Slider::new(&mut app.brush.opacity, 0.01..=1.0).percent())
                .named("Opacity");
            ui.checkbox(&mut app.clone_aligned, "Aligned");
            ui.separator();
            ui.label("Stabiliser");
            crate::brushui::stabiliser_controls(ui, app);
            crate::symmetryui::options(ui, app);
            ui.checkbox(&mut app.pixel_perfect, "Pixel perfect")
                .on_hover_text("Paint on whole pixels and leave out the inner corner of L-shaped turns (use a hard brush of size 1)");
            tool_hint(ui, "Alt+click sets the source (same layer)");
        }
        Tool::Shape => {
            egui::ComboBox::from_id_salt("shape_kind")
                .selected_text(app.shape_kind.label())
                .show_ui(ui, |ui| {
                    for k in crate::vectorui::ShapeKind::ALL {
                        ui.selectable_value(&mut app.shape_kind, k, k.label());
                    }
                })
                .named("Shape");
            match app.shape_kind {
                crate::vectorui::ShapeKind::RoundedRectangle => {
                    ui.label("Corner");
                    ui.add_field(
                        egui::DragValue::new(&mut app.shape_corner)
                            .range(0.0..=2000.0)
                            .suffix(" px"),
                    )
                    .named("Corner");
                }
                crate::vectorui::ShapeKind::Polygon | crate::vectorui::ShapeKind::Star => {
                    ui.label("Sides");
                    ui.add_field(egui::DragValue::new(&mut app.shape_sides).range(3..=64))
                        .named("Sides");
                    if app.shape_kind == crate::vectorui::ShapeKind::Star {
                        ui.label("Depth");
                        ui.add(
                            crate::slider::Slider::new(&mut app.star_ratio, 0.05..=0.95).percent(),
                        )
                        .named("Depth");
                    }
                }
                _ => {}
            }
            ui.separator();
            crate::vectorui::style_controls(ui, &mut app.vector_style);
        }
        Tool::Pen => {
            tool_hint(
                ui,
                "Click = corner, drag = curve, click first point to close, Enter = finish",
            );
            ui.separator();
            crate::vectorui::style_controls(ui, &mut app.vector_style);
        }
        Tool::Eyedropper => crate::eyedropper::options(ui, app),
        Tool::Artboard => {
            egui::ComboBox::from_id_salt("artboard_bar_preset")
                .selected_text(format!("{} x {}", app.new_artboard.0, app.new_artboard.1))
                .show_ui(ui, |ui| {
                    for (name, w, h) in crate::artboards::PRESETS {
                        ui.selectable_value(&mut app.new_artboard, (w, h), name);
                    }
                })
                .named("Artboard");
            if ui
                .button("Add artboard")
                .on_hover_text("Adds one of this size to the right of the others")
                .clicked()
            {
                let (w, h) = app.new_artboard;
                app.add_artboard(w, h);
            }
            if let Some(i) = app.artboard_sel
                && let Some(a) = app.doc.artboards().get(i)
            {
                ui.separator();
                ui.monospace(format!(
                    "{}: {} x {} at {}, {}",
                    a.name, a.width, a.height, a.x, a.y
                ));
            } else {
                tool_hint(
                    ui,
                    "Drag on empty canvas to draw an artboard; click one to select it",
                );
            }
        }
        Tool::Pencil => {
            let before = (
                app.settings.pen_size,
                app.settings.pencil_smooth,
                app.settings.pen_smoothing,
            );
            ui.label("Smoothing");
            ui.add(crate::slider::Slider::new(
                &mut app.settings.pencil_smooth,
                0.0..=100.0,
            ))
            .named("Smoothing")
            .on_hover_text(
                "How far the curve may stray from your hand to stay smooth (the same on screen \
                 at every zoom)",
            );
            pen_smoothing_slider(ui, app);
            ui.checkbox(&mut app.settings.pen_size, "Pen pressure")
                .on_hover_text("With a pen, a harder press makes the line thicker (the line becomes a filled shape)");
            let now = (
                app.settings.pen_size,
                app.settings.pencil_smooth,
                app.settings.pen_smoothing,
            );
            if before != now {
                app.settings.save(app.settings_file.as_deref());
            }
            if app.pen_map_hint_shown() {
                egui::containers::menu::MenuButton::new("Pen mapping")
                    .ui(ui, |ui| {
                        ui.set_max_width(360.0);
                        app.pen_map_hint(ui);
                    })
                    .0
                    .named("Pen mapping hint")
                    .on_hover_text("The pen may be mapped across all your screens");
            }
            ui.separator();
            crate::vectorui::style_controls(ui, &mut app.vector_style);
        }
        Tool::Corner => {
            ui.label("Radius");
            ui.add_field(
                egui::DragValue::new(&mut app.corner_radius)
                    .range(0.0..=5000.0)
                    .suffix(" px"),
            )
            .named("Radius");
            let has_shape = app.selected.is_some_and(|id| app.doc.vector(id).is_some());
            if ui
                .add_enabled(has_shape, egui::Button::new("Round all corners"))
                .clicked()
            {
                crate::vectorui::round_all_corners(app);
            }
            tool_hint(ui, "Click a corner to round it");
        }
        Tool::ShapeBuilder => {
            tool_hint(
                ui,
                "Drag across pieces to merge them; Alt-drag removes pieces",
            );
        }
        Tool::TextOnPath => crate::pathtool::options(ui, app),
        Tool::Knife | Tool::Scissors => crate::pathops2ui::options(ui, app),
        Tool::QuickSelect => crate::quickselui::options(ui, app),
        Tool::Node => crate::vectorui::node_options(ui, app),
        Tool::PictureFrame => crate::imageframeui::options(ui, app),
        Tool::Perspective | Tool::MeshWarp => crate::warpui::options(ui, app),
        Tool::Table => crate::tableui::options(ui, app),
        Tool::Text => {
            crate::fontsize::options(ui, app);
            if app.fonts.get().is_none() {
                tool_hint(ui, "Loading the installed fonts...");
            } else {
                tool_hint(ui, "Click the canvas to add text, or click text to edit it");
            }
            ui.separator();
            crate::textui::options_colour(ui, app);
            if app.text_session.is_some() {
                let open = !app.text_window_hidden;
                if ui
                    .selectable_label(open, "Text settings")
                    .on_hover_text("Show or hide the Text window (font, effects, paragraph ...)")
                    .clicked()
                {
                    app.text_window_hidden = open;
                }
            }
            // The secondary action comes last, after the settings.
            ui.separator();
            let text_layer = app.selected.filter(|&id| app.doc.text(id).is_some());
            if ui
                .add_enabled(
                    text_layer.is_some() && app.text_session.is_none(),
                    egui::Button::new("Edit selected text"),
                )
                .clicked()
                && let Some(id) = text_layer
            {
                app.begin_text(Some(id), (0.0, 0.0));
            }
        }
        Tool::Crop => {
            if let Some(mut b) = app.crop {
                let (mut x, mut y, mut w, mut h) = (b.x0, b.y0, b.width(), b.height());
                for (label, v) in [("X", &mut x), ("Y", &mut y), ("W", &mut w), ("H", &mut h)] {
                    ui.label(label);
                    ui.add_field(egui::DragValue::new(v).suffix(" px"))
                        .named(label);
                }
                b = crate::crop::CropBox {
                    x0: x,
                    y0: y,
                    x1: x + w.max(1),
                    y1: y + h.max(1),
                };
                app.crop = Some(b);
                if ui.button("Apply").clicked() {
                    app.crop_canvas(b);
                }
                if ui.button("Reset").clicked() {
                    app.crop = None;
                }
            }
            tool_hint(
                ui,
                "Drag to draw · handles resize · Enter applies · Esc resets",
            );
        }
        Tool::Lasso => {
            tool_hint(
                ui,
                "Drag to draw · Shift adds · Alt subtracts · Shift+Alt intersects",
            );
        }
        Tool::MagicWand | Tool::Fill => {
            ui.label("Tolerance");
            let mut t = u32::from(app.wand_tolerance);
            ui.add(crate::slider::Slider::new(&mut t, 0..=255))
                .named("Tolerance");
            app.wand_tolerance = t as u8;
            ui.checkbox(&mut app.wand_contiguous, "Contiguous");
            if app.tool == Tool::MagicWand {
                tool_hint(ui, "Shift adds · Alt subtracts");
            } else {
                ui.label("Opacity");
                ui.add(crate::slider::Slider::new(&mut app.brush.opacity, 0.01..=1.0).percent())
                    .named("Opacity");
            }
        }
        _ => {}
    }
}

/// A tile of the tool column, and the gap between two tiles: one flat column (the tool column
/// of the Granitt concept) whose Pixel persona fits a window about 1000 pt high; lower windows
/// scroll it (the scroll bar stays faintly visible, and the chosen tool is scrolled into view).
pub const TOOL_TILE: egui::Vec2 = egui::vec2(34.0, 28.0);
pub const TOOL_GAP: f32 = 1.0;
/// Width of the tool column.
pub const TOOL_COLUMN_WIDTH: f32 = 44.0;
/// The extra room of the short line between two families of tools (3 pt, so the Pixel column
/// with the Slice tool still fits a 1000 pt window).
pub const TOOL_FAMILY_GAP: f32 = 3.0;
/// Width of the accent mark beside the chosen tool.
pub const SELECTED_MARK: f32 = 3.0;

/// The tool tiles the column drew last (screen rectangles, in list order) and the part of the
/// column that shows them, for tests and the layout check.
#[derive(Clone, Debug)]
#[cfg_attr(not(test), allow(dead_code))]
pub struct ToolColumnRects {
    pub tiles: Vec<egui::Rect>,
    pub view: egui::Rect,
    pub content_height: f32,
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn tool_column_rects(ctx: &egui::Context) -> Option<ToolColumnRects> {
    ctx.data(|d| d.get_temp(egui::Id::new("tool_column_rects")))
}

/// The accent mark beside a chosen tile or row (Frost: "selected = raised fill + 3 pt accent
/// mark"), drawn just left of `rect`.
pub fn selected_mark(painter: &egui::Painter, rect: egui::Rect) {
    let h = (rect.height() * 0.6).max(8.0);
    let mark = egui::Rect::from_center_size(
        egui::pos2(rect.left() - SELECTED_MARK / 2.0 - 1.5, rect.center().y),
        egui::vec2(SELECTED_MARK, h),
    );
    painter.rect_filled(mark, SELECTED_MARK / 2.0, crate::theme::tokens().accent);
}

pub fn tool_column(ui: &mut egui::Ui, app: &mut Ui) {
    let shown_id = egui::Id::new("tool_column_shown_tool");
    let last_shown: Option<Tool> = ui.data(|d| d.get_temp(shown_id));
    ui.spacing_mut().scroll = crate::theme::dock_scroll_style();
    let out = egui::ScrollArea::vertical().show(ui, |ui| {
        ui.vertical_centered(|ui| {
            ui.add_space(crate::theme::SPACE_SM);
            ui.spacing_mut().item_spacing.y = TOOL_GAP;
            let tools = app.persona_tools(app.persona);
            let mut rects: Vec<egui::Rect> = Vec::new();
            let mut family = None;
            for tool in tools.iter().copied() {
                if family.is_some_and(|f| f != tool.family()) {
                    let (r, _) = ui.allocate_exact_size(
                        egui::vec2(TOOL_TILE.x, TOOL_FAMILY_GAP),
                        egui::Sense::hover(),
                    );
                    let w = TOOL_TILE.x * 0.55;
                    ui.painter().hline(
                        (r.center().x - w / 2.0)..=(r.center().x + w / 2.0),
                        r.center().y,
                        egui::Stroke::new(1.0, crate::theme::tokens().hairline),
                    );
                }
                family = Some(tool.family());
                let selected = app.tool == tool;
                let t = crate::theme::tokens();
                let tint = if selected {
                    // The text colour of the look (not pure black or white: `Icon::image`
                    // turns neutral greys around for the light look, which made the chosen
                    // tool white on the light selection tile).
                    t.text
                } else {
                    t.text_dim
                };
                // Frameless at rest; a fill on hover and for the chosen tool, which also shows
                // the solid (active) form of its icon on the raised tile with an accent mark.
                let picture = if selected {
                    tool.icon().image_active(20.0, tint)
                } else {
                    tool.icon().image(20.0, tint)
                };
                let b = Button::image(picture)
                    .min_size(TOOL_TILE)
                    .selected(selected)
                    .frame_when_inactive(selected)
                    .corner_radius(crate::theme::RADIUS_TAB)
                    .sense(egui::Sense::click_and_drag());
                let response = crate::theme::named(ui.add(b), tool.label());
                if selected {
                    // Inside the tile's left edge: the column leaves only about 2 pt beside
                    // the tile, so a mark left of it was cut off by the column's clip.
                    let r = response.rect;
                    selected_mark(ui.painter(), r.with_min_x(r.left() + SELECTED_MARK + 3.0));
                    if last_shown != Some(tool) {
                        response.scroll_to_me_animation(None, egui::style::ScrollAnimation::none());
                    }
                }
                rects.push(response.rect);
                if response.drag_started() {
                    app.tool_drag = Some(tool);
                }
                // A short tip on hover; the long description on a middle click. The short tip
                // would sit on top of the long one, so it waits while that is showing.
                if app.tool_help.is_none() && !response.middle_clicked() && app.tool_drag.is_none()
                {
                    response
                        .clone()
                        .on_hover_text(format!("{}\nMiddle-click for details", tool.label()));
                }
                if response.clicked() {
                    app.tool = tool;
                }
                if response.middle_clicked() {
                    app.tool_help = if app.tool_help == Some(tool) {
                        None
                    } else {
                        Some(tool)
                    };
                }
                if app.tool_help == Some(tool) {
                    if !response.hovered() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        app.tool_help = None;
                    } else {
                        egui::Area::new(egui::Id::new(("tool_help", tool.label())))
                            .order(egui::Order::Tooltip)
                            .fixed_pos(egui::pos2(
                                response.rect.right() + 10.0,
                                response.rect.top(),
                            ))
                            .interactable(false)
                            .show(ui.ctx(), |ui| {
                                egui::Frame::popup(ui.style()).show(ui, |ui| {
                                    ui.set_max_width(340.0);
                                    ui.label(egui::RichText::new(tool.label()).strong());
                                    ui.add_space(2.0);
                                    ui.label(tool.description());
                                });
                            });
                    }
                }
            }
            crate::keysui::drag_tools(ui, app, app.persona, &tools, &rects, true);
            // A tool picked by its key (or the command palette) that the column leaves out:
            // shown under a line while it is the active tool, so the column always says which
            // tool is in use.
            if !tools.contains(&app.tool) {
                let (r, _) = ui.allocate_exact_size(
                    egui::vec2(TOOL_TILE.x, TOOL_FAMILY_GAP),
                    egui::Sense::hover(),
                );
                let w = TOOL_TILE.x * 0.55;
                ui.painter().hline(
                    (r.center().x - w / 2.0)..=(r.center().x + w / 2.0),
                    r.center().y,
                    egui::Stroke::new(1.0, crate::theme::tokens().hairline),
                );
                let tool = app.tool;
                let picture = tool.icon().image_active(20.0, crate::theme::tokens().text);
                let b = Button::image(picture)
                    .min_size(TOOL_TILE)
                    .selected(true)
                    .corner_radius(crate::theme::RADIUS_TAB);
                let response = crate::theme::named(ui.add(b), tool.label());
                let r = response.rect;
                selected_mark(ui.painter(), r.with_min_x(r.left() + SELECTED_MARK + 3.0));
                response.on_hover_text(format!(
                    "{}\nNot in this column: Edit > Customize Toolbar adds it",
                    tool.label()
                ));
            }
            ui.add_space(crate::theme::SPACE_SM);
            rects
        })
        .inner
    });
    let rects = ToolColumnRects {
        tiles: out.inner,
        view: out.inner_rect,
        content_height: out.content_size.y,
    };
    let tool = app.tool;
    ui.data_mut(|d| {
        d.insert_temp(egui::Id::new("tool_column_rects"), rects);
        d.insert_temp(shown_id, tool);
    });
}

/// Size of the status bar's text.
const STATUS_TEXT: f32 = crate::theme::TEXT_SMALL;

/// A small dot between the parts of the status bar (quieter than a full-height line).
fn status_dot(ui: &mut egui::Ui) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(9.0, 12.0), egui::Sense::hover());
    ui.painter()
        .circle_filled(r.center(), 1.5, crate::theme::tokens().text_disabled);
}

/// The persona and the tool, on a quiet chip at the start of the status bar.
fn mode_chip(ui: &mut egui::Ui, text: &str) {
    let t = crate::theme::tokens();
    let galley = ui.painter().layout_no_wrap(
        text.to_string(),
        egui::FontId::proportional(STATUS_TEXT),
        t.text_dim,
    );
    let size = egui::vec2(galley.size().x + 12.0, crate::theme::STATUS_CONTROL);
    let (rect, r) = ui.allocate_exact_size(size, egui::Sense::hover());
    ui.painter()
        .rect_filled(rect, crate::theme::RADIUS, t.raised);
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, t.text_dim);
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, text));
}

/// Range of the status bar zoom slider, in percent (the canvas itself goes much further).
const SLIDER_MIN_PERCENT: f64 = 2.0;
const SLIDER_MAX_PERCENT: f64 = 6400.0;

/// The magnifier button (back to 100 %) and the zoom slider, left of the graphics card name.
/// Laid out right to left, so the slider comes first and the magnifier ends up on its left.
fn zoom_slider(ui: &mut egui::Ui, app: &mut Ui) {
    let percent = (app.view.zoom * app.view.ppp * 100.0) as f64;
    let mut value = percent.clamp(SLIDER_MIN_PERCENT, SLIDER_MAX_PERCENT);
    ui.spacing_mut().slider_width = 130.0;
    ui.spacing_mut().slider_rail_height = 3.0;
    let slider = ui
        .add(
            crate::slider::Slider::new(&mut value, SLIDER_MIN_PERCENT..=SLIDER_MAX_PERCENT)
                .logarithmic(true)
                .show_value(false)
                .neutral()
                .height(crate::theme::STATUS_CONTROL),
        )
        .on_hover_text("Zoom (drag, or use Ctrl+scroll over the canvas)")
        .named("Zoom");
    if slider.changed() {
        let z = (value / 100.0) as f32 / app.view.ppp;
        app.view.pending = Some(crate::canvas::ViewCmd::SetZoom(z));
    }
    let magnifier = ui
        .add(
            egui::Button::image(
                crate::icons::Icon::Magnifier.image(14.0, crate::theme::tokens().text_dim),
            )
            .frame(false),
        )
        .on_hover_text("Back to 100 %");
    crate::theme::named(magnifier.clone(), "Zoom back to 100 percent");
    if magnifier.clicked() {
        app.view.pending = Some(crate::canvas::ViewCmd::ActualSize);
    }
    status_dot(ui);
}

/// What the status bar says when nothing else needs saying.
/// Room for the zoom figure at the right end of the status bar ("100000 %" fits).
const ZOOM_LABEL_WIDTH: f32 = 60.0;

pub fn status_bar(ui: &mut egui::Ui, app: &mut Ui) {
    // Quiet: small secondary text on the chrome, small dots between the parts.
    let t = crate::theme::tokens();
    ui.style_mut().text_styles.insert(
        egui::TextStyle::Body,
        egui::FontId::proportional(STATUS_TEXT),
    );
    ui.style_mut().text_styles.insert(
        egui::TextStyle::Button,
        egui::FontId::proportional(STATUS_TEXT),
    );
    ui.spacing_mut().interact_size.y = crate::theme::STATUS_CONTROL;
    ui.visuals_mut().widgets.noninteractive.fg_stroke.color = t.text_dim;
    // The right-hand items are laid out first; the hint then takes what is left and is cut
    // off with "…" instead of overlapping them in a narrow window.
    ui.with_layout(crate::lang::end_layout(), |ui| {
        // A fixed width for the zoom figure: when it grew from "72 %" to "3700 %" the zoom
        // slider and the magnifier left of it moved under the pointer while it was dragged.
        ui.allocate_ui_with_layout(
            egui::vec2(ZOOM_LABEL_WIDTH, ui.available_height()),
            crate::lang::end_layout(),
            |ui| {
                ui.set_min_width(ZOOM_LABEL_WIDTH);
                ui.label(format!("{} %", app.view.zoom_percent()));
            },
        );
        if app.view.rotation_degrees().abs() > 0.05 {
            status_dot(ui);
            // The angle of a turned view; a click turns it back to 0.
            let r = ui
                .add(
                    egui::Button::new(crate::viewspin::angle_label(app.view.rotation))
                        .frame_when_inactive(false),
                )
                .on_hover_text(nvp_i18n::tr!(
                    "status-rotation-tip",
                    shortcut = app
                        .keymap
                        .get(Action::ResetRotation)
                        .map_or_else(String::new, |s| format!(" ({})", s.label()))
                ));
            crate::theme::named(r.clone(), nvp_i18n::tr("status-rotation-name"));
            if r.clicked() {
                app.run_action(Action::ResetRotation);
            }
        }
        status_dot(ui);
        ui.label(nvp_i18n::tr!("status-gpu", name = app.gpu_label.as_str()));
        if app.has_document && app.doc.is_deep() {
            status_dot(ui);
            ui.label(nvp_i18n::tr("status-bits-16"));
        }
        if app.has_document && app.doc.is_float() {
            status_dot(ui);
            ui.add_field(
                egui::DragValue::new(&mut app.hdr_ev)
                    .range(-12.0..=12.0)
                    .speed(0.05)
                    .max_decimals(1)
                    .prefix("EV "),
            )
            .named(nvp_i18n::tr("status-hdr-exposure"))
            .on_hover_text(nvp_i18n::tr_attr("status-hdr-exposure", "tooltip"));
            ui.label(nvp_i18n::tr("status-bits-32"));
            if let Some(view) = app.scene_status() {
                // The view transform and working space; a click opens Document > Colour Mode.
                let r = ui
                    .add(
                        egui::Label::new(egui::RichText::new(view).weak())
                            .sense(egui::Sense::click()),
                    )
                    .on_hover_text("View transform and working space (Document > Colour Mode)");
                crate::theme::named(r.clone(), "View transform");
                if r.clicked() {
                    app.colour_open = true;
                }
            }
        }
        zoom_slider(ui, app);
        if let Some(notice) = app.update.notice.clone() {
            let r = ui
                .add(
                    egui::Button::new(egui::RichText::new(notice).color(t.accent))
                        .frame_when_inactive(false),
                )
                .named("Update notice")
                .on_hover_text("Opens Help > About with the Updates card");
            if r.clicked() {
                app.open_update_notice();
            }
            status_dot(ui);
        }
        if app.api.running() {
            let n = app.api.connected();
            let r = ui
                .add(
                    egui::Button::new(nvp_i18n::tr!("status-agents", count = n))
                        .frame_when_inactive(false),
                )
                .named(nvp_i18n::tr_attr("status-agents", "name"))
                .on_hover_text(nvp_i18n::tr_attr("status-agents", "tooltip"));
            if r.clicked() {
                app.prefs_open = true;
                app.prefs_page = crate::prefsui::AGENTS_PAGE;
            }
            status_dot(ui);
        }
        if app.gpu_too_big {
            ui.colored_label(t.danger, nvp_i18n::tr("status-canvas-too-large"));
        } else if app.proxy_scale < 1.0 {
            ui.colored_label(
                t.warning,
                nvp_i18n::tr!(
                    "status-long-canvas",
                    percent = nvp_i18n::percent(f64::from(app.proxy_scale))
                ),
            );
        } else if app.gpu_skipped_layers > 0 {
            ui.colored_label(
                t.warning,
                nvp_i18n::tr!("status-layers-too-large", count = app.gpu_skipped_layers),
            );
        }
        if app.gpu_over_budget {
            ui.colored_label(t.warning, nvp_i18n::tr("status-gpu-over-budget"));
        }
        status_dot(ui);
        ui.with_layout(crate::lang::start_layout(), |ui| {
            mode_chip(
                ui,
                &format!("{} · {}", app.persona.display_label(), app.tool.label()),
            );
            if app.viewed_mask().is_some() {
                ui.colored_label(t.warning, nvp_i18n::tr("status-mask-view"));
            }
            status_dot(ui);
            let now = ui.input(|i| i.time);
            if let Some(left) = crate::statusmsg::expire(app, now) {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_secs_f64(left));
            }
            // A program message first; otherwise the tool's hint (from the options bar) and the
            // general navigation hint.
            let hint = take_tool_hint(ui.ctx());
            let (text, colour) = match (app.message.as_deref(), hint) {
                (Some(m), _) => (m.to_string(), t.text),
                (None, Some(h)) => (h, t.text_dim),
                (None, None) => (
                    nvp_i18n::tr("status-navigation-hint").to_string(),
                    t.text_faint,
                ),
            };
            ui.add(egui::Label::new(egui::RichText::new(text).color(colour)).truncate());
        });
    });
}

/// Options bar of the retouch brushes: size, hardness, opacity and the tool's own settings.
fn retouch_options(ui: &mut egui::Ui, app: &mut Ui) {
    use nvp_raster::RetouchTool as R;
    if app.editable_mask_layer().is_some() {
        ui.colored_label(crate::theme::tokens().warning, "MASK");
        crate::menus::tool_hint(ui, "Retouch brushes work on pixel layers, not masks");
    }
    ui.label("Size");
    ui.add(crate::slider::Slider::new(
        &mut app.brush.radius,
        1.0..=300.0,
    ))
    .named("Size");
    ui.label("Hardness");
    ui.add(crate::slider::Slider::new(&mut app.brush.hardness, 0.0..=1.0).percent())
        .named("Hardness");
    ui.label("Opacity");
    ui.add(crate::slider::Slider::new(&mut app.brush.opacity, 0.01..=1.0).percent())
        .named("Opacity");
    let kind = crate::canvas::retouch_tool_of(app.tool);
    if matches!(kind, Some(R::Dodge | R::Burn)) {
        ui.label("Range");
        egui::ComboBox::from_id_salt("retouch_range")
            .selected_text(app.retouch.range.label())
            .show_ui(ui, |ui| {
                for r in nvp_raster::RetouchRange::ALL {
                    ui.selectable_value(&mut app.retouch.range, r, r.label());
                }
            })
            .named("Range");
    }
    if kind == Some(R::Sponge) {
        ui.label("Mode");
        ui.selectable_value(&mut app.retouch.saturate, true, "Saturate");
        ui.selectable_value(&mut app.retouch.saturate, false, "Desaturate");
    }
    if kind == Some(R::RedEye) {
        ui.label("Red from");
        ui.add(crate::slider::Slider::new(&mut app.retouch.red_min, 0.0..=1.0).percent())
            .named("Red from");
        ui.label("Darken");
        ui.add(crate::slider::Slider::new(&mut app.retouch.darken, 0.0..=1.0).percent())
            .named("Darken");
    }
    if kind == Some(R::ColourReplace) {
        ui.label("Tolerance");
        ui.add(crate::slider::Slider::new(&mut app.retouch.tolerance, 0.0..=1.0).percent())
            .named("Tolerance");
        ui.label("Hue");
        ui.add(crate::slider::Slider::new(
            &mut app.retouch.hue,
            -180.0..=180.0,
        ))
        .named("Hue");
        ui.label("Saturation");
        ui.add(crate::slider::Slider::new(&mut app.retouch.saturation, -1.0..=1.0).percent())
            .named("Saturation");
        ui.label("Lightness");
        ui.add(crate::slider::Slider::new(&mut app.retouch.lightness, -1.0..=1.0).percent())
            .named("Lightness");
    }
    let label = match kind {
        Some(R::Dodge | R::Burn) => "Exposure",
        Some(R::Sponge) => "Flow",
        _ => "Strength",
    };
    ui.label(label);
    ui.add(crate::slider::Slider::new(&mut app.retouch.strength, 0.01..=1.0).percent())
        .named(label);
}

#[cfg(test)]
mod access_tests {
    /// A shortcut typed into a label (spaces, then the keys) must go through `item`, which draws
    /// it right-aligned and dimmed. Plain `button`/`Button::new` literals may not hold such a run.
    #[test]
    fn no_menu_label_has_an_inline_shortcut_run() {
        let src = include_str!("menus.rs");
        let end = src.find("#[cfg(test)]").unwrap_or(src.len());
        let mut bad = Vec::new();
        for m in [".button(\"", "Button::new(\""] {
            let mut from = 0;
            while let Some(p) = src[from..end].find(m) {
                let at = from + p + m.len();
                let lit = src[at..].split('"').next().unwrap_or("");
                if lit.contains("   ") {
                    bad.push(lit.to_string());
                }
                from = at;
            }
        }
        assert!(bad.is_empty(), "inline shortcut text in labels: {bad:?}");
    }

    use super::*;
    use egui::accesskit::Role;
    use egui_dock::TabViewer;

    /// Runs `body` with AccessKit on and returns the controls (buttons, check boxes, sliders,
    /// number and text fields, drop-downs) that have no name for a screen reader.
    fn unnamed(app: &mut Ui, mut body: impl FnMut(&mut egui::Ui, &mut Ui)) -> (Vec<String>, usize) {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 900.0),
            )),
            ..Default::default()
        };
        let (mut missing, mut named) = (Vec::new(), 0);
        for _ in 0..2 {
            let mut out = ctx.run_ui(raw.clone(), |ui| body(ui, app));
            out.textures_delta.clear();
            let Some(update) = out.platform_output.accesskit_update else {
                continue;
            };
            missing.clear();
            named = 0;
            for (_, node) in &update.nodes {
                let wanted = matches!(
                    node.role(),
                    Role::Button
                        | Role::CheckBox
                        | Role::Slider
                        | Role::SpinButton
                        | Role::TextInput
                        | Role::MultilineTextInput
                        | Role::ComboBox
                        | Role::RadioButton
                );
                if !wanted {
                    continue;
                }
                let has_name = node.label().is_some_and(|l| !l.trim().is_empty())
                    || node
                        .value()
                        .is_some_and(|v| node.role() == Role::Button && !v.is_empty());
                // The number box that belongs to a slider is named by the slider next to it.
                let beside_slider = node.role() == Role::SpinButton
                    && node.bounds().is_some_and(|b| {
                        update.nodes.iter().any(|(_, n)| {
                            n.role() == Role::Slider
                                && n.bounds().is_some_and(|s| {
                                    (s.y0 - b.y0).abs() < 8.0 && (b.x0 - s.x1).abs() < 16.0
                                })
                        })
                    });
                if has_name || beside_slider {
                    named += 1;
                } else {
                    // The text just before it on the same row says where it is in the code.
                    let b = node.bounds();
                    let near = update
                        .nodes
                        .iter()
                        .filter(|(_, n)| n.role() == Role::Label)
                        .filter_map(|(_, n)| {
                            let (nb, t) = (n.bounds()?, n.value().or_else(|| n.label())?);
                            let b = b?;
                            ((nb.y0 - b.y0).abs() < 8.0 && nb.x1 <= b.x0 + 1.0)
                                .then(|| (b.x0 - nb.x1, t.to_string()))
                        })
                        .min_by(|a, c| a.0.total_cmp(&c.0))
                        .map(|x| x.1);
                    missing.push(format!("{:?} after {:?}", node.role(), near));
                }
            }
        }
        (missing, named)
    }

    /// The persona row has three buttons (Export is a window and a panel, not a persona), and
    /// each tells a screen reader in one sentence what it is for.
    #[test]
    fn the_persona_buttons_describe_what_each_persona_is_for() {
        let mut app = Ui::demo();
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 200.0),
            )),
            ..Default::default()
        };
        let mut found = Vec::new();
        for _ in 0..2 {
            let mut out = ctx.run_ui(raw.clone(), |ui| persona_bar(ui, &mut app));
            out.textures_delta.clear();
            let Some(update) = out.platform_output.accesskit_update else {
                continue;
            };
            let mut buttons: Vec<_> = update
                .nodes
                .iter()
                .filter(|(_, n)| n.role() == Role::Button)
                .map(|(_, n)| {
                    (
                        n.bounds().map_or(0.0, |b| b.x0),
                        n.label().unwrap_or_default().to_string(),
                        n.description().unwrap_or_default().to_string(),
                    )
                })
                .collect();
            // Left to right, as they stand in the row.
            buttons.sort_by(|a, b| a.0.total_cmp(&b.0));
            found = buttons.into_iter().map(|(_, l, d)| (l, d)).collect();
        }
        let labels: Vec<&str> = found.iter().map(|(l, _)| l.as_str()).collect();
        assert_eq!(
            labels,
            ["Vector", "Pixel", "Layout", "Effects"],
            "{found:?}"
        );
        for (label, description) in &found {
            let p = Persona::from_label(label).expect("a persona");
            assert_eq!(description, p.description());
            assert!(!description.is_empty());
        }
    }

    /// A screen reader needs a name for every button. Picture-only buttons get theirs from
    /// `theme::named`; this runs the tool column and the layers panel and looks for unnamed ones.
    #[test]
    fn picture_buttons_have_names_for_screen_readers() {
        let mut app = Ui::demo();
        let (missing, named) = unnamed(&mut app, |ui, app| {
            tool_column(ui, app);
            crate::panels::layers_body(ui, app);
        });
        assert!(named > 10, "only {named} named controls found");
        assert!(missing.is_empty(), "controls without a name: {missing:?}");
    }

    /// The menu bar row (logo, menus, document state, Autosave switch), the persona row and the
    /// status bar, with a saved document so the switch is enabled.
    #[test]
    fn the_bars_name_their_controls() {
        let mut app = Ui::demo();
        app.current_path = Some(std::path::PathBuf::from("/tmp/named.nvp"));
        let (missing, named) = unnamed(&mut app, |ui, app| {
            menu_bar(ui, app);
            persona_bar(ui, app);
            status_bar(ui, app);
            crate::tabs::bar(ui, app);
        });
        assert!(named > 15, "only {named} named controls found");
        assert!(missing.is_empty(), "controls without a name: {missing:?}");
    }

    /// Every panel of the dock, with something selected so the panels have content.
    #[test]
    fn every_panel_names_its_controls() {
        let mut report = Vec::new();
        for tab in crate::panels::Tab::ALL {
            let mut app = Ui::demo();
            let (missing, named) = unnamed(&mut app, |ui, app| {
                let mut tab = tab;
                crate::panels::PanelViewer { ui: app }.ui(ui, &mut tab);
            });
            if !missing.is_empty() {
                report.push(format!(
                    "{}: {} unnamed of {}: {missing:?}",
                    tab.name(),
                    missing.len(),
                    missing.len() + named
                ));
            }
        }
        assert!(report.is_empty(), "{report:#?}");
    }

    /// The settings of every live filter kind (Layers panel, Filters dialog, Layer Effects), the
    /// Lens Flare's style list, colour and seed included.
    #[test]
    fn every_filter_names_its_settings() {
        let mut report = Vec::new();
        for kind in nvp_core::filter::KINDS {
            let mut app = Ui::demo();
            let mut f = nvp_core::Filter::default_for(kind).unwrap();
            let (missing, named) = unnamed(&mut app, |ui, _| {
                crate::panels::filter_sliders(ui, &mut f);
            });
            // Luma to alpha has no settings at all.
            if !missing.is_empty() || (named == 0 && kind != "luma_to_alpha") {
                report.push(format!("{kind}: {named} named, unnamed {missing:?}"));
            }
            if kind == "lens_flare" {
                assert!(named >= 15, "lens flare: only {named} named controls");
            }
        }
        assert!(report.is_empty(), "{report:#?}");
    }

    type Window = (&'static str, fn(&mut Ui), fn(&egui::Context, &mut Ui));

    /// Every window and dialog, opened in the demo document.
    /// A pen seen on two screens in Hyprland, so the pen mapping hint shows (with a snippet).
    fn pen_on_two_screens(a: &mut Ui) {
        a.stylus.samples = 3;
        a.pen_desktop = crate::penmap::Desktop::Hyprland;
        a.pen_outputs = vec![
            crate::penmap::Output {
                name: "DP-1".into(),
                width: 2560,
                height: 1440,
                ..Default::default()
            },
            crate::penmap::Output {
                name: "HDMI-A-1".into(),
                x: 2560,
                width: 1920,
                height: 1080,
                ..Default::default()
            },
        ];
    }

    #[test]
    fn the_pen_mapping_hint_names_its_controls_and_can_be_dismissed() {
        let mut app = Ui::demo();
        app.settings_file = None;
        assert!(!app.pen_map_hint_shown(), "no pen seen yet");
        pen_on_two_screens(&mut app);
        assert!(app.pen_map_hint_shown());
        let (missing, named) = unnamed(&mut app, |ui, a| a.pen_map_hint(ui));
        assert!(missing.is_empty(), "unnamed: {missing:?}");
        assert!(named >= 3, "copy, snippet and dismiss are named ({named})");
        app.settings.pen_map_hint_hidden = true;
        assert!(!app.pen_map_hint_shown());
        assert!(
            app.pen_map_hint_applies(),
            "the Input Monitor still explains it"
        );
        let text = app.settings.to_text();
        assert!(text.contains("pen_map_hint_hidden=1"));
        assert!(crate::settings::Settings::parse(&text).pen_map_hint_hidden);
        assert!(!crate::settings::Settings::parse("").pen_map_hint_hidden);
    }

    #[test]
    fn every_window_names_its_controls() {
        let windows: Vec<Window> = vec![
            (
                "Input Monitor (pen mapping hint)",
                |a| {
                    a.input_monitor_open = true;
                    pen_on_two_screens(a);
                },
                crate::inputmon::window,
            ),
            (
                "Preferences",
                |a| a.prefs_open = true,
                crate::prefsui::window,
            ),
            (
                "Render Queue",
                |a| a.render_queue.open = true,
                crate::renderqueue::window,
            ),
            (
                "Render Queue (more settings, a waiting job)",
                |a| {
                    a.render_queue.open = true;
                    a.render_queue.draft.more = true;
                    a.render_queue.running = false;
                    let out = std::env::temp_dir().join("rq-names.gif");
                    let range = crate::animui::ExportRange::work_area(&a.doc);
                    let spec =
                        crate::renderqueue::JobSpec::new(nvp_video::VideoFormat::Gif, out, range);
                    a.render_queue_add(spec).unwrap();
                },
                crate::renderqueue::window,
            ),
            (
                "Preferences (Interface: look and colours)",
                |a| {
                    a.prefs_open = true;
                    a.prefs_page = 1;
                },
                crate::prefsui::window,
            ),
            (
                "Preferences (Pen and tablet: curves, pad, touch)",
                |a| {
                    a.prefs_open = true;
                    a.prefs_page = crate::prefsui::PEN_PAGE;
                    a.settings.pad.buttons[0] = Some(crate::keymap::Action::Undo);
                    a.take_pad_event(crate::tablet::PadEvent::Button {
                        button: 2,
                        pressed: true,
                    });
                },
                crate::prefsui::window,
            ),
            (
                "Report a Problem",
                |a| a.open_report(crate::reportui::ReportKind::Problem),
                crate::reportui::window,
            ),
            (
                "Request a Feature",
                |a| a.open_report(crate::reportui::ReportKind::Feature),
                crate::reportui::window,
            ),
            (
                "Contour",
                |a| a.contour_dialog = Some(crate::pathfinderui::ContourDialog::default()),
                crate::pathfinderui::contour_window,
            ),
            (
                "Blend",
                |a| a.open_blend_dialog(),
                crate::pathops2ui::window,
            ),
            (
                "Arrange Along Path",
                |a| a.open_arrange_dialog(),
                crate::arrangeui::window,
            ),
            (
                "Merge Pictures (HDR)",
                |a| a.open_merge_dialog(crate::mergepics::Method::Hdr),
                crate::mergepics::window,
            ),
            (
                "Merge Pictures (focus stack)",
                |a| a.open_merge_dialog(crate::mergepics::Method::Focus),
                crate::mergepics::window,
            ),
            (
                "Merge Pictures (image stack)",
                |a| a.open_merge_dialog(crate::mergepics::Method::Stack),
                crate::mergepics::window,
            ),
            (
                "Merge Pictures (panorama)",
                |a| a.open_merge_dialog(crate::mergepics::Method::Panorama),
                crate::mergepics::window,
            ),
            (
                "Meme",
                |a| {
                    let _ = a.meme_new("top-and-bottom");
                },
                crate::memeui::window,
            ),
            (
                "Meme (More open, animated)",
                |a| {
                    let _ = a.meme_new("top-and-bottom");
                    a.finish_text(true);
                    a.meme.more_open = true;
                    let _ = a.meme_animate(
                        crate::animui::memeanim::CaptionAnim::PopIn,
                        2.0,
                        true,
                        &[],
                        &[],
                    );
                },
                crate::memeui::window,
            ),
            (
                "Meme (an animated picture waiting)",
                |a| {
                    let mut doc = nvp_core::Document::new(120, 90, 72.0);
                    for n in 1..=3 {
                        let name = nvp_io::animation::frame_name(n, 40);
                        let _ = doc.add_layer(None, name, nvp_core::LayerKind::Pixel);
                    }
                    a.create_document(doc);
                    a.meme.open = true;
                    a.meme.more_open = true;
                },
                crate::memeui::window,
            ),
            (
                "Arrange Along Path (fill, fixed spacing)",
                |a| {
                    a.open_arrange_dialog();
                    if let Some(s) = a.arrange.as_mut() {
                        s.opts.spacing = Some(30.0);
                        s.opts.end = Some(50.0);
                    }
                },
                crate::arrangeui::window,
            ),
            (
                "Arrange Along Path (fill, fixed gap)",
                |a| {
                    a.open_arrange_dialog();
                    if let Some(s) = a.arrange.as_mut() {
                        s.opts.mode = crate::arrangeui::Mode::Fill;
                        s.opts.spacing = Some(4.0);
                    }
                },
                crate::arrangeui::window,
            ),
            (
                "Arrange Along Path (fill, pixel selection)",
                |a| {
                    a.open_arrange_dialog();
                    if let Some(s) = a.arrange.as_mut() {
                        s.from_selection = true;
                        s.opts.mode = crate::arrangeui::Mode::Fill;
                        s.opts.by_size = true;
                    }
                },
                crate::arrangeui::window,
            ),
            (
                "Repeat linear",
                |a| a.open_repeat_dialog(crate::pathops2ui::RepeatMode::Linear),
                crate::pathops2ui::window,
            ),
            (
                "Repeat radial",
                |a| a.open_repeat_dialog(crate::pathops2ui::RepeatMode::Radial),
                crate::pathops2ui::window,
            ),
            (
                "Repeat grid",
                |a| a.open_repeat_dialog(crate::pathops2ui::RepeatMode::Grid),
                crate::pathops2ui::window,
            ),
            (
                "Repeat along path",
                |a| a.open_repeat_dialog(crate::pathops2ui::RepeatMode::AlongPath),
                crate::pathops2ui::window,
            ),
            (
                "Input monitor",
                |a| a.input_monitor_open = true,
                crate::inputmon::window,
            ),
            (
                "Keyboard shortcuts",
                |a| a.keys_open = true,
                crate::keysui::shortcuts_window,
            ),
            (
                "Customize toolbar",
                |a| a.toolbar_open = true,
                crate::keysui::toolbar_window,
            ),
            (
                "Font manager",
                |a| a.fontmgr_open = true,
                crate::fontmgrui::window,
            ),
            (
                "Develop (RAW)",
                crate::rawui::open_for_test,
                crate::rawui::window,
            ),
            (
                "Refine edge",
                |a| a.select_ui.open_as(crate::selectui::Mode::Refine),
                crate::selectui::window,
            ),
            (
                "Border",
                |a| a.select_ui.open_as(crate::selectui::Mode::Border),
                crate::selectui::window,
            ),
            (
                "Colour range",
                |a| a.select_ui.open_as(crate::selectui::Mode::ColourRange),
                crate::selectui::window,
            ),
            (
                "Tone range",
                |a| a.select_ui.open_as(crate::selectui::Mode::Tone),
                crate::selectui::window,
            ),
            (
                "Select and Mask",
                |a| {
                    a.select_all();
                    a.begin_select_and_mask().expect("a selection");
                    if let Some(s) = &mut a.sel_mask {
                        s.brush = crate::selmask::RefineBrush::RefineEdge;
                        s.output = crate::selmask::Output::NewLayer;
                        s.params.decontaminate = true;
                    }
                },
                crate::selmask::window,
            ),
            (
                "Snapshots",
                |a| a.snapshots_open = true,
                crate::snapshotsui::window,
            ),
            (
                "Text on path (not attached)",
                |a| crate::textpathui::open_for_test(a, false),
                crate::textpathui::window,
            ),
            (
                "Text on path (attached)",
                |a| crate::textpathui::open_for_test(a, true),
                crate::textpathui::window,
            ),
            (
                "Layer Comps",
                |a| a.comps_open = true,
                crate::compsui::window,
            ),
            (
                "Recolour artwork",
                |a| a.recolour.open = true,
                crate::colourbookui::recolour_window,
            ),
            (
                "Macros",
                |a| a.macros.open = true,
                crate::macrosui::macros_window,
            ),
            (
                "Resize",
                |a| {
                    a.macros.resize_open = true;
                    a.macros.resize.how = a.settings.resampling;
                },
                crate::macrosui::resize_window,
            ),
            (
                "Batch",
                |a| a.macros.batch.open = true,
                crate::macrosui::batch_window,
            ),
            (
                "Plugins",
                |a| a.plugins.open = true,
                crate::pluginsui::windows,
            ),
            (
                "Scripts",
                |a| a.scripts.open = true,
                crate::scriptui::window,
            ),
            (
                "Layer effects",
                |a| a.fx_open = true,
                crate::effectsui::window,
            ),
            (
                "Expression editor",
                |a| {
                    if let Some(id) = a.selected {
                        a.expr_open(id, nvp_core::anim::Prop::Opacity);
                    }
                },
                crate::animui::exprui::window,
            ),
            (
                "Blend options",
                |a| a.blend_open = true,
                crate::blendui::window,
            ),
            ("Fill layer", |a| a.fill_open = true, crate::fillui::window),
            ("AI image", |a| a.ai.open = true, crate::aiui::window),
            (
                "AI progress",
                |a| {
                    a.ai.show_progress_for_test();
                },
                crate::aiui::progress_window,
            ),
            (
                "Resources",
                |a| a.resources.open = true,
                crate::resourcesui::window,
            ),
            ("About", |a| a.about_open = true, crate::aboutui::window),
            (
                "About, update available",
                |a| {
                    a.about_open = true;
                    a.update
                        .job
                        .set_phase(crate::updateui::tests_support::newer());
                },
                crate::aboutui::window,
            ),
            (
                "About, downloading an update",
                |a| {
                    a.about_open = true;
                    a.update.job.set_phase(nvp_update::Phase::Downloading {
                        version: "26.12.1".into(),
                        done: 10,
                        total: 100,
                    });
                },
                crate::aboutui::window,
            ),
            (
                "About, update installed",
                |a| {
                    a.about_open = true;
                    a.update
                        .job
                        .set_phase(crate::updateui::tests_support::installed());
                },
                crate::aboutui::window,
            ),
            (
                "About, update failed",
                |a| {
                    a.about_open = true;
                    a.update
                        .job
                        .set_phase(nvp_update::Phase::Failed(nvp_update::Error::new(
                            nvp_update::ErrorKind::BadSignature,
                            "bad",
                        )));
                },
                crate::aboutui::window,
            ),
            (
                "Update reminder",
                |a| {
                    a.update.reminder_open = true;
                    a.update.reminder_age = Some(75);
                },
                crate::updateui::reminder_window,
            ),
            (
                "Placing files",
                |a| {
                    a.place_async = true;
                    let missing = std::env::temp_dir().join("nvp-placing-card-missing.png");
                    a.place_files(vec![missing], false, false);
                    if let Some(job) = a.placing.as_mut() {
                        job.show_now();
                    }
                },
                crate::placement::progress_window,
            ),
            (
                "Help topics",
                |a| a.open_help("brushes"),
                crate::helpui::window,
            ),
            ("Welcome tour", |a| a.start_tour(), crate::helpui::tour),
            (
                "Workspaces",
                |a| a.workspaces.open = true,
                crate::workspaces::window,
            ),
            (
                "Command palette",
                |a| a.open_palette(),
                crate::palette::window,
            ),
            (
                "Colour mode",
                |a| a.colour_open = true,
                crate::modeui::window,
            ),
            (
                "Licences",
                |a| {
                    a.about_open = true;
                    a.about_tab = crate::aboutui::AboutTab::Licences;
                },
                crate::aboutui::window,
            ),
            (
                "Guide",
                |a| a.guide_dialog = Some((true, 10.0)),
                crate::rulers::guide_dialog,
            ),
            (
                "Data merge (empty)",
                |a| a.merge.open = true,
                crate::datamergewin::window,
            ),
            (
                "Data merge (loaded)",
                |a| {
                    a.merge.open = true;
                    a.merge.source = Some(std::sync::Arc::new(
                        nvp_core::DataSource::from_rows(
                            "people.csv",
                            vec![
                                vec!["Name".into(), "Photo".into()],
                                vec!["Ann".into(), "ann.png".into()],
                            ],
                        )
                        .expect("table"),
                    ));
                },
                crate::datamergewin::window,
            ),
            (
                "Preflight",
                |a| a.flight.preflight_open = true,
                crate::flightui::windows,
            ),
            (
                "Package",
                |a| a.flight.package_open = true,
                crate::flightui::windows,
            ),
            (
                "Crop to ratio",
                |a| a.ratio_dialog = Some(crate::extraops::RatioDraft::default()),
                crate::extraops::ratio_window,
            ),
            (
                "Import PDF",
                |a| {
                    a.pdf_ask = Some(crate::pdfimportui::PdfAsk {
                        path: "/tmp/x.pdf".into(),
                        count: 12,
                        all: false,
                        page: 3,
                        dpi: 96.0,
                        place: false,
                    })
                },
                crate::pdfimportui::ask_window,
            ),
            (
                "Document info",
                |a| a.info_dialog = Some(a.doc.info().clone()),
                crate::fieldsui::dialogs,
            ),
            (
                "Export (PNG)",
                |a| a.file_chosen(crate::app::FileAction::Export, "/tmp/x.png".into()),
                crate::exportdialog::dialog,
            ),
            (
                "Export (JPEG, Advanced open, no transparency)",
                |a| {
                    a.file_chosen(crate::app::FileAction::Export, "/tmp/x.jpg".into());
                    a.export_ui.advanced = true;
                },
                crate::exportdialog::dialog,
            ),
            (
                "Export (PNG, background colour, indexed)",
                |a| {
                    a.file_chosen(crate::app::FileAction::Export, "/tmp/x.png".into());
                    a.export_ui.advanced = true;
                    a.export_ui.keep_transparency = false;
                    a.export_options.indexed = Some(Default::default());
                },
                crate::exportdialog::dialog,
            ),
            (
                "Export (TIFF, Advanced open)",
                |a| {
                    a.file_chosen(crate::app::FileAction::Export, "/tmp/x.tif".into());
                    a.export_ui.advanced = true;
                },
                crate::exportdialog::dialog,
            ),
            (
                "Export (SVG, Advanced open)",
                |a| {
                    a.file_chosen(crate::app::FileAction::Export, "/tmp/x.svg".into());
                    a.export_ui.advanced = true;
                },
                crate::exportdialog::dialog,
            ),
            (
                "Export (PDF, Advanced open)",
                |a| {
                    a.file_chosen(crate::app::FileAction::Export, "/tmp/x.png".into());
                    a.set_export_format(crate::exportdialog::DialogFormat::Pdf);
                    a.export_ui.advanced = true;
                },
                crate::exportdialog::dialog,
            ),
            (
                "Export artboards",
                |a| {
                    a.file_chosen(crate::app::FileAction::ExportArtboards, "/tmp/x.png".into());
                },
                crate::exportdialog::dialog,
            ),
            (
                "Export PDF",
                |a| a.pdf_dialog = Some("/tmp/x.pdf".into()),
                crate::pdfui::dialog,
            ),
            (
                "New document",
                |a| a.new_dialog = Some(crate::newdoc::NewDocDialog::default()),
                crate::newdoc::show,
            ),
        ];
        let mut report = Vec::new();
        for (name, open, show) in windows {
            let mut app = Ui::demo();
            if let Some(id) = app.doc.roots().first().copied() {
                app.select_only(id);
            }
            open(&mut app);
            let (missing, named) = unnamed(&mut app, |ui, app| show(&ui.ctx().clone(), app));
            if !missing.is_empty() {
                report.push(format!(
                    "{name}: {} unnamed of {}: {missing:?}",
                    missing.len(),
                    missing.len() + named
                ));
            }
        }
        assert!(report.is_empty(), "{report:#?}");
    }

    /// The options bar and the panels that depend on a selection, for every tool.
    #[test]
    fn options_bar_fractions_are_shown_as_percentages_for_every_tool() {
        let mut report = Vec::new();
        for tool in crate::persona::Tool::ALL {
            let mut app = Ui::demo();
            if let Some(id) = app.doc.roots().first().copied() {
                app.select_only(id);
            }
            app.tool = tool;
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(2400.0, 900.0),
                )),
                ..Default::default()
            };
            for _ in 0..2 {
                let mut out = ctx.run_ui(raw.clone(), |ui| {
                    options_bar(ui, &mut app);
                });
                out.textures_delta.clear();
                let Some(update) = out.platform_output.accesskit_update else {
                    continue;
                };
                for (_, node) in &update.nodes {
                    if node.role() != Role::Slider {
                        continue;
                    }
                    let (Some(lo), Some(hi)) = (node.min_numeric_value(), node.max_numeric_value())
                    else {
                        continue;
                    };
                    // A fraction (0..1 or -1..1) in the bar is a percentage, like the brush's.
                    let fraction = lo >= -1.0 && hi == 1.0;
                    let shown = node.value().is_some_and(|v| v.ends_with('%'));
                    if fraction && !shown {
                        report.push(format!(
                            "{}: {:?} {lo}..{hi}",
                            tool.label(),
                            node.label().unwrap_or_default()
                        ));
                    }
                }
            }
        }
        report.sort();
        report.dedup();
        assert!(
            report.is_empty(),
            "fractions shown as plain numbers: {report:#?}"
        );
    }

    #[test]
    fn the_options_bar_names_its_controls_for_every_tool() {
        let mut report = Vec::new();
        for tool in crate::persona::Tool::ALL {
            let mut app = Ui::demo();
            if let Some(id) = app.doc.roots().first().copied() {
                app.select_only(id);
            }
            app.tool = tool;
            let (missing, _) = unnamed(&mut app, |ui, a| {
                options_bar(ui, a);
            });
            if !missing.is_empty() {
                report.push(format!("{}: {missing:?}", tool.label()));
            }
        }
        let mut app = Ui::demo();
        let (w, h) = app.doc.canvas_size();
        app.exec(nvp_core::SetSelection::new(
            "t",
            Some(nvp_core::TiledMask::rect(w, h, 10, 10, 50, 50)),
        ));
        app.begin_selection_transform().unwrap();
        let (missing, _) = unnamed(&mut app, |ui, a| {
            options_bar(ui, a);
        });
        if !missing.is_empty() {
            report.push(format!("Transform Selection: {missing:?}"));
        }
        // Free Transform: on layers and on the selection, options bar and Transform panel.
        for selection in [false, true] {
            let mut app = Ui::demo();
            if selection {
                let (w, h) = app.doc.canvas_size();
                app.exec(nvp_core::SetSelection::new(
                    "t",
                    Some(nvp_core::TiledMask::rect(w, h, 10, 10, 50, 50)),
                ));
                app.tool = crate::persona::Tool::Marquee;
            } else if let Some(id) = app.doc.roots().first().copied() {
                app.select_only(id);
            }
            app.begin_free_transform(None).unwrap();
            let (missing, named) = unnamed(&mut app, |ui, a| {
                options_bar(ui, a);
            });
            if !missing.is_empty() || named < 10 {
                report.push(format!("Free Transform bar: {named} named, {missing:?}"));
            }
            let (missing, _) = unnamed(&mut app, |ui, app| {
                let mut tab = crate::panels::Tab::Transform;
                crate::panels::PanelViewer { ui: app }.ui(ui, &mut tab);
            });
            if !missing.is_empty() {
                report.push(format!("Free Transform panel: {missing:?}"));
            }
            // Distort, Perspective and Warp (custom grid and a preset) show other controls.
            for (mode, preset) in [
                (crate::freexf::XfMode::Distort, None),
                (crate::freexf::XfMode::Warp, None),
                (crate::freexf::XfMode::Warp, Some(nvp_core::WarpPreset::Arc)),
            ] {
                if let Err(e) = app.set_free_mode(mode) {
                    report.push(format!("{mode:?}: {e}"));
                    continue;
                }
                if let Some(p) = preset {
                    let _ = app.set_free_warp(nvp_core::WarpSpec {
                        preset: p,
                        ..nvp_core::WarpSpec::default()
                    });
                }
                let (missing, named) = unnamed(&mut app, |ui, a| {
                    options_bar(ui, a);
                });
                if !missing.is_empty() || named < 6 {
                    report.push(format!(
                        "Free Transform {mode:?}: {named} named, {missing:?}"
                    ));
                }
                let (missing, _) = unnamed(&mut app, |ui, app| {
                    let mut tab = crate::panels::Tab::Transform;
                    crate::panels::PanelViewer { ui: app }.ui(ui, &mut tab);
                });
                if !missing.is_empty() {
                    report.push(format!("Free Transform panel {mode:?}: {missing:?}"));
                }
            }
        }
        assert!(report.is_empty(), "{report:#?}");
    }

    /// The typesetting controls (paragraph, text and frame), as the Text window and the Text
    /// Styles panel show them, with every optional part switched on.
    #[test]
    fn the_typesetting_controls_have_names() {
        for styles in [false, true] {
            let mut app = Ui::demo();
            let mut extra = nvp_core::ParaExtra {
                hyphenate: Some(true),
                lang: Some(nvp_core::Lang::De),
                last_line: Some(nvp_core::LastLine::Centre),
                word_spacing: Some(1.0),
                letter_spacing: Some(1.0),
                widows: Some(2),
                orphans: Some(2),
                keep_together: Some(true),
                keep_with_next: Some(true),
                snap_to_grid: Some(true),
                rule_above: Some(nvp_core::ParaRule::default()),
                rule_below: Some(nvp_core::ParaRule::default()),
                shading: Some([200, 200, 100, 255]),
                optical_margin: Some(true),
                optical_right: Some(true),
                word_spacing_min: Some(-1.0),
                word_spacing_max: Some(5.0),
            };
            let mut data = nvp_core::TextData::default();
            let mut grid = Some(nvp_core::BaselineGrid {
                first: 2.0,
                step: 14.0,
            });
            let (missing, named) = unnamed(&mut app, |ui, _| {
                crate::typoui::para_rows(ui, &mut extra, styles, nvp_core::Lang::EnUs);
                crate::typoui::text_rows(ui, &mut data);
                crate::typoui::grid_row(ui, &mut grid);
            });
            assert!(named > 20, "{named} controls");
            assert!(missing.is_empty(), "styles={styles}: {missing:?}");
        }
    }

    /// Panels and windows that only show their controls when something is selected or being edited.
    #[test]
    fn controls_that_appear_with_a_selection_have_names_too() {
        use crate::panels::{PanelViewer, Tab};
        let mut report = Vec::new();
        let mut check = |what: &str, app: &mut Ui, body: &mut dyn FnMut(&mut egui::Ui, &mut Ui)| {
            let (missing, named) = unnamed(app, |ui, a| body(ui, a));
            assert!(named > 0, "{what}: nothing was drawn");
            if !missing.is_empty() {
                report.push(format!("{what}: {missing:?}"));
            }
        };
        // A shape is selected.
        let mut app = Ui::demo();
        app.add_shape("Box", vec![nvp_vector::rectangle(10.0, 10.0, 90.0, 60.0)]);
        // A palette with a selected swatch shows its swatches and edit buttons.
        app.set_document_palette("t", nvp_core::Palette::builtin("Dusk 16").unwrap());
        app.indexed.sel = Some(2);
        for tab in [
            Tab::Palette,
            Tab::Shape,
            Tab::Stroke,
            Tab::Appearance,
            Tab::Color,
            Tab::Transform,
            Tab::Layers,
            Tab::Symbols,
        ] {
            check(tab.name(), &mut app, &mut |ui, a| {
                let mut t = tab;
                PanelViewer { ui: a }.ui(ui, &mut t);
            });
        }
        // A shape with a solid outline, then with a pattern outline: the Stroke panel's Paint
        // row and the pattern controls.
        let mut app = Ui::demo();
        app.vector_style.stroke_on = true;
        app.add_shape("Ring", vec![nvp_vector::rectangle(10.0, 10.0, 90.0, 60.0)]);
        for pattern in [false, true] {
            if pattern {
                let ids = app.selected_shapes();
                app.edit_shapes(&ids, "t", |cur| {
                    let mut d = cur.clone();
                    if let Some(s) = &mut d.stroke {
                        s.paint = nvp_core::Paint::Pattern(nvp_core::PatternPaint::builtin(
                            1, [0.0; 3], [1.0; 3], 16.0,
                        ));
                    }
                    d
                });
            }
            check(
                if pattern {
                    "Stroke panel, pattern outline"
                } else {
                    "Stroke panel, solid outline"
                },
                &mut app,
                &mut |ui, a| {
                    let mut t = Tab::Stroke;
                    PanelViewer { ui: a }.ui(ui, &mut t);
                },
            );
        }
        // A dashed outline and a gradient fill: the Dash offset and Spread controls.
        let mut app = Ui::demo();
        app.vector_style.stroke_on = true;
        app.add_shape(
            "Dashed",
            vec![nvp_vector::rectangle(10.0, 10.0, 90.0, 60.0)],
        );
        let ids = app.selected_shapes();
        app.edit_shapes(&ids, "t", |cur| {
            let mut d = crate::vectorui::with_fill_kind(cur, crate::vectorui::FillKind::Linear);
            if let Some(s) = &mut d.stroke {
                s.dash = vec![4.0, 4.0];
            }
            d
        });
        for tab in [Tab::Stroke, Tab::Shape] {
            check(
                &format!("{} with dashes and a gradient", tab.name()),
                &mut app,
                &mut |ui, a| {
                    let mut t = tab;
                    PanelViewer { ui: a }.ui(ui, &mut t);
                },
            );
        }
        // A gradient outline with a six-number dash list: stops, Spread, dash editor.
        for kind in [
            crate::vectorui::FillKind::Linear,
            crate::vectorui::FillKind::Radial,
        ] {
            let mut app = Ui::demo();
            app.vector_style.stroke_on = true;
            app.add_shape("Grad", vec![nvp_vector::rectangle(10.0, 10.0, 90.0, 60.0)]);
            let ids = app.selected_shapes();
            app.edit_shapes(&ids, "t", |cur| {
                let mut d = cur.clone();
                let b = nvp_vector::bounds(cur).unwrap();
                if let Some(s) = &mut d.stroke {
                    s.paint = crate::vectorui::paint_of_kind(&s.paint, kind, b);
                    s.dash = vec![4.0, 2.0, 4.0, 2.0, 4.0, 2.0];
                }
                d
            });
            for tab in [Tab::Stroke, Tab::Shape] {
                check(
                    &format!(
                        "{} with a {kind:?} gradient outline and six dashes",
                        tab.name()
                    ),
                    &mut app,
                    &mut |ui, a| {
                        let mut t = tab;
                        PanelViewer { ui: a }.ui(ui, &mut t);
                    },
                );
            }
        }
        // Appearance extras of every paint kind: kind row, stops, spread, pattern controls.
        {
            use crate::appearanceui::{Op, apply_op};
            use crate::vectorui::FillKind;
            let mut app = Ui::demo();
            app.add_shape(
                "Extras",
                vec![nvp_vector::rectangle(10.0, 10.0, 90.0, 60.0)],
            );
            let ids = app.selected_shapes();
            app.edit_shapes(&ids, "t", |cur| {
                let mut d = apply_op(cur, &Op::AddStroke([1, 2, 3, 255], 3.0));
                d = apply_op(&d, &Op::AddStroke([1, 2, 3, 255], 3.0));
                d = apply_op(&d, &Op::AddFill([9, 9, 9, 255]));
                d = apply_op(&d, &Op::AddFill([9, 9, 9, 255]));
                d = apply_op(&d, &Op::Kind(0, FillKind::Linear));
                d = apply_op(&d, &Op::Kind(1, FillKind::Radial));
                d = apply_op(&d, &Op::Kind(2, FillKind::Pattern));
                apply_op(&d, &Op::Kind(3, FillKind::Solid))
            });
            check(
                "Appearance with extra gradients and patterns",
                &mut app,
                &mut |ui, a| {
                    let mut t = Tab::Appearance;
                    PanelViewer { ui: a }.ui(ui, &mut t);
                },
            );
        }
        // A live group is selected (the Group mode row and the row's badge).
        let mut app = Ui::demo();
        let g = app.doc.add_layer(None, "Stack", LayerKind::Group).unwrap();
        app.doc.layer_mut(g).unwrap().group_mode = nvp_core::GroupMode::Median;
        app.select_only(g);
        check("Layers with a live group", &mut app, &mut |ui, a| {
            let mut t = Tab::Layers;
            PanelViewer { ui: a }.ui(ui, &mut t);
        });
        // A text is being typed.
        let mut app = Ui::demo();
        app.begin_text(None, (20.0, 20.0));
        app.text_edit(crate::textui::EditOp::Insert("Hello".into()));
        check("Text window", &mut app, &mut |ui, a| {
            crate::textui::editor(&ui.ctx().clone(), a)
        });
        check("Text styles", &mut app, &mut |ui, a| {
            let mut t = Tab::Styles;
            PanelViewer { ui: a }.ui(ui, &mut t);
        });
        // Every tab of the Text window, with the outline and the shadow on.
        if let Some(s) = app.text_session.as_mut() {
            s.data.outline = Some(nvp_core::TextOutline {
                width: 3.0,
                color: [255, 255, 255, 255],
            });
            s.data.shadow = Some(nvp_core::TextShadow {
                dx: 4.0,
                dy: 4.0,
                blur: 2.0,
                color: [0, 0, 0, 170],
            });
        }
        for tab in crate::textui::TextTab::ALL {
            app.text_tab = tab;
            check(
                &format!("Text window, {tab:?} tab"),
                &mut app,
                &mut |ui, a| crate::textui::editor(&ui.ctx().clone(), a),
            );
        }
        // The brush dialog.
        let mut app = Ui::demo();
        app.open_brush_dialog();
        check("Brush dialog", &mut app, &mut |ui, a| {
            crate::brushui::dialog(&ui.ctx().clone(), a)
        });
        // Every tab of the brush dialog with every engine part switched on.
        let mut app = Ui::demo();
        app.brush_texture_builtin(crate::brushui::BuiltinTexture::Paper);
        app.brush_style.dual = Some(nvp_raster::DualBrush::default());
        app.brush_style.mixer = Some(nvp_raster::Mixer::default());
        app.brush_style.stabiliser.mode = nvp_raster::StabMode::Rope;
        app.symmetry.mode = nvp_raster::SymMode::Radial;
        for (tab, name) in crate::brushui::DialogTab::ALL {
            app.open_brush_dialog();
            if let Some(d) = app.brush_dialog.as_mut() {
                d.tab = tab;
            }
            check(&format!("Brush dialog, {name}"), &mut app, &mut |ui, a| {
                crate::brushui::dialog(&ui.ctx().clone(), a)
            });
        }
        // The Brush and Clone options bars with symmetry and the stabiliser on.
        for tool in [Tool::Brush, Tool::CloneStamp] {
            app.tool = tool;
            check(&format!("Options bar, {tool:?}"), &mut app, &mut |ui, a| {
                options_bar(ui, a);
            });
        }
        // The Fill Layer, Blend Options and Layer Effects windows with a layer to work on.
        for fill in [
            nvp_core::FillData::solid([0.4; 3]),
            nvp_core::FillData::gradient([0.0; 3], [1.0; 3]),
            nvp_core::FillData::pattern(1, [0.0; 3], [1.0; 3]),
            nvp_core::FillData::image_pattern(crate::fillui::builtin_patterns().remove(0)),
        ] {
            let mut app = Ui::demo();
            app.new_fill_layer("Fill", fill);
            check("Fill Layer window", &mut app, &mut |ui, a| {
                crate::fillui::window(&ui.ctx().clone(), a)
            });
        }
        let mut app = Ui::demo();
        app.blend_open = true;
        check("Blend Options window", &mut app, &mut |ui, a| {
            crate::blendui::window(&ui.ctx().clone(), a)
        });
        assert!(report.is_empty(), "{report:#?}");
    }
}

#[cfg(test)]
mod bar_tests {
    use super::*;

    /// In a narrow, justified menu the Window menu's hint wraps ragged (not spread over the
    /// width) and keeps clear of the right edge, where the scroll bar is.
    #[test]
    fn the_window_menu_hint_wraps_ragged_clear_of_the_scroll_bar() {
        let ctx = egui::Context::default();
        let mut texts: Vec<(bool, egui::Rect)> = Vec::new();
        let mut column = egui::Rect::NOTHING;
        for _ in 0..2 {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                egui::Area::new(egui::Id::new("menu_hint_test"))
                    .fixed_pos(egui::pos2(10.0, 10.0))
                    .show(ui.ctx(), |ui| {
                        ui.set_width(130.0);
                        ui.with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| {
                            column = ui.max_rect();
                            window_menu_hint(ui);
                        });
                    });
            });
            out.textures_delta.clear();
            texts = out
                .shapes
                .iter()
                .filter_map(|c| match &c.shape {
                    egui::Shape::Text(t) if t.galley.text().contains("Drag") => Some((
                        t.galley.job.justify,
                        t.galley.rect.translate(t.pos.to_vec2()),
                    )),
                    _ => None,
                })
                .collect();
        }
        let (justified, rect) = *texts.first().expect("the hint is drawn");
        assert!(!justified, "the words are not spread over the width");
        assert!(
            rect.right() <= column.right() - 12.0,
            "{rect:?} reaches the scroll bar of {column:?}"
        );
    }

    #[test]
    fn the_status_bar_items_stay_put_when_the_zoom_figure_grows() {
        // Where the "GPU:" text starts (left of the zoom figure) at a zoom.
        fn gpu_x(ctx: &egui::Context, app: &mut Ui, zoom: f32) -> f32 {
            app.view.zoom = zoom / app.view.ppp;
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1600.0, 40.0),
                )),
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| status_bar(ui, app));
            out.textures_delta.clear();
            fn find(shape: &egui::Shape) -> Option<f32> {
                match shape {
                    egui::Shape::Text(t) if t.galley.text().starts_with("GPU:") => Some(t.pos.x),
                    egui::Shape::Vec(v) => v.iter().find_map(find),
                    _ => None,
                }
            }
            out.shapes
                .iter()
                .find_map(|c| find(&c.shape))
                .expect("GPU text")
        }
        let ctx = egui::Context::default();
        let mut app = Ui::new();
        let small = gpu_x(&ctx, &mut app, 0.72);
        for zoom in [37.0, 1000.0] {
            let x = gpu_x(&ctx, &mut app, zoom);
            assert!((x - small).abs() < 0.5, "{small} -> {x} at {zoom}");
        }
    }

    /// The row the options bar draws for `app`, measured in the room its fixed-height frame
    /// leaves (one control high) at `width`.
    fn row_height(ctx: &egui::Context, app: &mut Ui, width: f32) -> f32 {
        let mut h = 0.0;
        for _ in 0..3 {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 300.0),
                )),
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| {
                crate::theme::apply(ui.ctx(), crate::theme::Mode::Dark);
                h = ui
                    .allocate_ui(egui::vec2(width, crate::theme::CONTROL), |ui| {
                        options_bar(ui, app)
                    })
                    .inner
                    .y;
            });
            out.textures_delta.clear();
        }
        h
    }

    /// A row cut at the right end of the bar fades out with a chevron there (it scrolls
    /// sideways); a row that fits has no fade, and scrolled to the end it fades at the left.
    #[test]
    fn a_cut_options_row_fades_out_at_the_edge_that_hides_more() {
        assert_eq!(scroll_cuts(0.0, 300.0, 900.0), (false, true));
        assert_eq!(scroll_cuts(600.0, 300.0, 900.0), (true, false));
        assert_eq!(scroll_cuts(200.0, 300.0, 900.0), (true, true));
        assert_eq!(
            scroll_cuts(0.0, 300.0, 300.5),
            (false, false),
            "within a point"
        );
        // The fade meshes the bar paints at `width` (the Brush tool has a long row).
        let fades = |width: f32| {
            let ctx = egui::Context::default();
            let mut app = Ui::new();
            app.tool = Tool::Brush;
            let mut found = Vec::new();
            for _ in 0..3 {
                let raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 300.0),
                    )),
                    ..Default::default()
                };
                let mut out = ctx.run_ui(raw, |ui| {
                    crate::theme::apply(ui.ctx(), crate::theme::Mode::Dark);
                    options_bar(ui, &mut app);
                });
                out.textures_delta.clear();
                let chrome = crate::theme::tokens().chrome;
                found = out
                    .shapes
                    .iter()
                    .filter_map(|c| match &c.shape {
                        egui::Shape::Mesh(m)
                            if m.vertices.len() == 4
                                && m.vertices.iter().any(|v| v.color == chrome) =>
                        {
                            Some(m.calc_bounds())
                        }
                        _ => None,
                    })
                    .collect::<Vec<_>>();
            }
            found
        };
        let narrow = fades(320.0);
        assert_eq!(narrow.len(), 1, "one fade at the cut end: {narrow:?}");
        assert!(
            narrow[0].right() >= 300.0,
            "at the right end: {:?}",
            narrow[0]
        );
        assert!(fades(3000.0).is_empty(), "a row that fits is not faded");
    }

    /// A click on the chevron at a cut end scrolls the row toward that end and never opens the
    /// control half hidden under it (it used to open the Symmetry combo below the fade).
    #[test]
    fn a_click_on_the_fade_scrolls_the_row_and_reaches_no_control() {
        assert_eq!(scroll_step(0.0, 300.0, 900.0, true), 180.0);
        assert_eq!(
            scroll_step(500.0, 300.0, 900.0, true),
            600.0,
            "stops at the end"
        );
        assert_eq!(
            scroll_step(100.0, 300.0, 900.0, false),
            0.0,
            "stops at the start"
        );
        let ctx = egui::Context::default();
        let mut app = Ui::new();
        app.tool = Tool::Brush;
        let width = 320.0;
        let at = egui::pos2(width - 6.0, crate::theme::CONTROL / 2.0);
        let frame = |ctx: &egui::Context, app: &mut Ui, events: Vec<egui::Event>| {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 300.0),
                )),
                events,
                ..Default::default()
            };
            let mut left_fade = false;
            let mut out = ctx.run_ui(raw, |ui| {
                crate::theme::apply(ui.ctx(), crate::theme::Mode::Dark);
                ui.allocate_ui(egui::vec2(width, crate::theme::CONTROL), |ui| {
                    options_bar(ui, app)
                });
            });
            out.textures_delta.clear();
            let chrome = crate::theme::tokens().chrome;
            for c in &out.shapes {
                if let egui::Shape::Mesh(m) = &c.shape
                    && m.vertices.len() == 4
                    && m.vertices.iter().any(|v| v.color == chrome)
                    && m.calc_bounds().left() < 1.0
                {
                    left_fade = true;
                }
            }
            left_fade
        };
        for _ in 0..3 {
            assert!(!frame(&ctx, &mut app, vec![]), "not scrolled yet");
        }
        frame(&ctx, &mut app, vec![egui::Event::PointerMoved(at)]);
        let press = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(&ctx, &mut app, vec![press(true)]);
        frame(&ctx, &mut app, vec![press(false)]);
        let mut scrolled = false;
        for _ in 0..3 {
            scrolled = frame(&ctx, &mut app, vec![]);
        }
        assert!(scrolled, "the row scrolled: its left end is cut now");
        assert!(
            !egui::Popup::is_any_open(&ctx),
            "no combo opened under the fade"
        );
    }

    #[test]
    fn the_brush_size_slider_stays_put_when_the_brush_becomes_modified() {
        // Where the "Size" label of the Brush options starts.
        fn size_x(ctx: &egui::Context, app: &mut Ui) -> f32 {
            let mut x = None;
            for _ in 0..2 {
                let raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1600.0, 300.0),
                    )),
                    ..Default::default()
                };
                let mut out = ctx.run_ui(raw, |ui| {
                    crate::theme::apply(ui.ctx(), crate::theme::Mode::Dark);
                    options_bar(ui, app);
                });
                out.textures_delta.clear();
                fn find(shape: &egui::Shape) -> Option<f32> {
                    match shape {
                        egui::Shape::Text(t) if t.galley.text() == "Size" => Some(t.pos.x),
                        egui::Shape::Vec(v) => v.iter().find_map(find),
                        _ => None,
                    }
                }
                x = out.shapes.iter().find_map(|c| find(&c.shape));
            }
            x.expect("Size label")
        }
        let ctx = egui::Context::default();
        let mut app = Ui::new();
        app.tool = Tool::Brush;
        app.select_brush(crate::brushlib::BrushRef::Builtin(0));
        assert!(!app.brush_modified());
        let before = size_x(&ctx, &mut app);
        app.brush.radius += 10.0;
        assert!(app.brush_modified());
        let after = size_x(&ctx, &mut app);
        assert!((after - before).abs() < 0.5, "{before} -> {after}");
    }

    /// Every tool's settings fit one row of the fixed bar, so the canvas below never moves when
    /// the tool changes, and the tool's hint goes to the status bar.
    #[test]
    fn every_tool_fits_the_fixed_options_bar_and_hints_go_to_the_status_bar() {
        assert_eq!(crate::theme::MENU_BAR_HEIGHT, 30.0);
        assert_eq!(crate::theme::PERSONA_BAR_HEIGHT, 36.0);
        assert_eq!(crate::theme::OPTIONS_BAR_HEIGHT, 39.0);
        assert_eq!(crate::theme::STATUS_BAR_HEIGHT, 26.0);
        let mut app = Ui::demo();
        let ctx = egui::Context::default();
        let mut tall = Vec::new();
        for tool in Tool::ALL {
            app.tool = tool;
            let h = row_height(&ctx, &mut app, 1600.0);
            if h > crate::theme::CONTROL + 0.5 {
                tall.push(format!("{tool:?}: {h}"));
            }
        }
        assert!(tall.is_empty(), "{tall:?}");
        app.tool = Tool::Marquee;
        let mut hint = None;
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            options_bar(ui, &mut app);
            hint = take_tool_hint(ui.ctx());
        });
        out.textures_delta.clear();
        assert!(hint.is_some(), "the marquee has a hint for the status bar");
        assert_eq!(take_tool_hint(&ctx), None, "a hint is taken once");
    }

    /// The Pixel persona has the most tools; all of them (the standard column and every tool
    /// left out of it, as a column made in Customize Toolbar) fit the tool column of a window
    /// about 1000 pt high (1030 pt: the bars above and below the column and its margins taken
    /// off), and the column is over 100 pt shorter than with 32 pt tiles and the usual 4 pt
    /// spacing.
    #[test]
    fn the_pixel_tools_fit_a_window_about_a_thousand_points_high() {
        let pixel = crate::persona::Persona::Pixel;
        let tools = (pixel.tools().len() + pixel.more_tools().len()) as f32;
        let column = tools * TOOL_TILE.y + (tools - 1.0) * TOOL_GAP;
        let before = tools * 32.0 + (tools - 1.0) * 4.0;
        let room = 1030.0
            - crate::theme::MENU_BAR_HEIGHT
            - crate::theme::PERSONA_BAR_HEIGHT
            - crate::theme::OPTIONS_BAR_HEIGHT
            - crate::theme::STATUS_BAR_HEIGHT
            - 16.0;
        assert!(
            column <= room,
            "{tools} tools take {column} pt, the room is {room} pt"
        );
        assert!(before - column >= 100.0, "{before} -> {column}");
    }

    /// The status bar's row fits the 24 pt bar (its controls are 18 pt high), with a message
    /// showing.
    #[test]
    fn the_status_bar_fits_its_fixed_height() {
        let mut app = Ui::demo();
        app.message = Some("Saved".to_string());
        let ctx = egui::Context::default();
        let mut h = 0.0;
        for _ in 0..2 {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                h = ui
                    .allocate_ui(egui::vec2(1400.0, crate::theme::STATUS_CONTROL), |ui| {
                        status_bar(ui, &mut app);
                        ui.min_rect().height()
                    })
                    .inner;
            });
            out.textures_delta.clear();
        }
        assert!(h <= crate::theme::STATUS_CONTROL + 0.5, "{h}");
    }
}

/// A menu row whose label may end in a shortcut hint (four spaces, then the keys, as made by
/// `Keymap::hint`): the keys are drawn right-aligned and dimmed, the label alone names the row.
pub fn item(text: impl Into<String>) -> Button<'static> {
    let text: String = text.into();
    match text.split_once("    ") {
        Some((label, keys)) => {
            Button::new(label.to_string()).shortcut_text(keys.trim().to_string())
        }
        None => Button::new(text.clone()),
    }
}
