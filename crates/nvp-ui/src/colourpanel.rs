//! The "Document colours" part of the Swatches panel: global colours (a small corner mark) and
//! colour groups. The editing logic is in `colourbookui`.

use crate::app::Ui;
use crate::colorui::{ColorTarget, parse_hex, swatch};
use crate::theme::FieldExt as _;
use crate::theme::Named;

/// Draws the section. Returns a plain colour the person picked, which the panel applies as for
/// any other swatch.
pub fn document_colours(ui: &mut egui::Ui, app: &mut Ui) -> Option<[u8; 3]> {
    let mut picked: Option<[u8; 3]> = None;
    if !app.has_document {
        return None;
    }
    let book = app.doc.colour_book().clone();
    let current = {
        let t = app.color_target;
        let c = app.panel_colour(t);
        [c[0], c[1], c[2]]
    };
    let selection_colours = {
        let ids = app.selected_shapes();
        app.colours_in(&ids)
    };
    let mut global_apply: Option<u32> = None;
    let mut global_set: Option<(u32, [u8; 3])> = None;
    let mut global_rename: Option<(u32, String)> = None;
    let mut global_delete: Option<u32> = None;
    let mut global_spot: Option<(u32, Option<nvp_core::SpotInk>)> = None;
    let mut group_edit: Option<(u32, Vec<[u8; 3]>)> = None;
    let mut add_global = false;
    let mut new_group: Option<Vec<[u8; 3]>> = None;
    let mut group_rename: Option<(u32, String)> = None;
    let mut group_delete = None;
    let mut group_move: Option<(u32, i32)> = None;
    let mut open_recolour = false;
    let mut to_palette: Option<u32> = None;
    egui::CollapsingHeader::new("Document colours")
        .default_open(false)
        .show(ui, |ui| {
            ui.label("Global colours");
            ui.weak("A shape that takes a global colour follows it when the colour is edited.");
            ui.spacing_mut().item_spacing = egui::Vec2::splat(3.0);
            ui.horizontal_wrapped(|ui| {
                if book.globals.is_empty() {
                    ui.weak("None yet");
                }
                for g in &book.globals {
                    let r = swatch(ui, g.rgb, 20.0).on_hover_text(format!(
                        "{} {} ({}, used by {} shape(s))",
                        g.name,
                        crate::swatches::hex(g.rgb),
                        if g.spot.is_some() {
                            "global spot colour"
                        } else {
                            "global"
                        },
                        app.shapes_using_global(g.id)
                    ));
                    let r = crate::theme::named(r, &format!("Global colour {}", g.name));
                    // The mark: a small white corner with a dark edge, so it shows on any colour.
                    let corner = r.rect.right_bottom();
                    ui.painter().add(egui::Shape::convex_polygon(
                        vec![
                            corner,
                            corner - egui::vec2(8.0, 0.0),
                            corner - egui::vec2(0.0, 8.0),
                        ],
                        egui::Color32::WHITE,
                        egui::Stroke::new(1.0, egui::Color32::from_gray(40)),
                    ));
                    if r.clicked() {
                        global_apply = Some(g.id);
                    }
                    let id = g.id;
                    r.context_menu(|ui| {
                        let key = ui.id().with(("global_hex", id));
                        let mut hex = ui
                            .data_mut(|d| d.get_temp::<String>(key))
                            .unwrap_or_else(|| crate::swatches::hex(g.rgb));
                        let edit = ui
                            .add_field(egui::TextEdit::singleline(&mut hex).desired_width(90.0))
                            .named("Global colour code");
                        ui.data_mut(|d| d.insert_temp(key, hex.clone()));
                        let enter =
                            edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        if (enter || ui.button("Set this colour").clicked())
                            && let Some(rgb) = parse_hex(&hex)
                        {
                            global_set = Some((id, rgb));
                            ui.data_mut(|d| d.remove_temp::<String>(key));
                            ui.close();
                        }
                        if ui.button("Set to the current colour").clicked() {
                            global_set = Some((id, current));
                            ui.data_mut(|d| d.remove_temp::<String>(key));
                            ui.close();
                        }
                        let nkey = ui.id().with(("global_name", id));
                        let mut name = ui
                            .data_mut(|d| d.get_temp::<String>(nkey))
                            .unwrap_or_else(|| g.name.clone());
                        let ne = ui
                            .add_field(egui::TextEdit::singleline(&mut name).desired_width(120.0))
                            .named("Global colour name");
                        ui.data_mut(|d| d.insert_temp(nkey, name.clone()));
                        if ne.lost_focus() && name != g.name {
                            global_rename = Some((id, name));
                            ui.data_mut(|d| d.remove_temp::<String>(nkey));
                            ui.close();
                        }
                        let mut spot = g.spot.is_some();
                        if ui
                            .checkbox(&mut spot, "Spot colour (own ink in PDF)")
                            .on_hover_text(
                                "Printed with its own ink named like this colour (a Separation colour space in PDF export)",
                            )
                            .changed()
                        {
                            global_spot = Some((id, spot.then(nvp_core::SpotInk::default)));
                            ui.close();
                        }
                        ui.menu_button("Add to group", |ui| {
                            for grp in &book.groups {
                                if ui.button(&grp.name).clicked() {
                                    let mut cols = grp.colours.clone();
                                    cols.push(g.rgb);
                                    group_edit = Some((grp.id, cols));
                                    ui.close();
                                }
                            }
                            if book.groups.is_empty() {
                                ui.weak("No groups");
                            }
                        });
                        if ui.button("Delete").clicked() {
                            global_delete = Some(id);
                            ui.close();
                        }
                    });
                }
            });
            add_global = ui
                .button("Add the current colour as global")
                .on_hover_text("Makes a global colour of the colour shown in the panels")
                .clicked();
            ui.add_space(6.0);
            ui.label("Colour groups");
            for grp in &book.groups {
                ui.horizontal(|ui| {
                    let mut name = grp.name.clone();
                    let r = ui
                        .add_field(egui::TextEdit::singleline(&mut name).desired_width(110.0))
                        .named("Colour group name");
                    if r.lost_focus() && name != grp.name {
                        group_rename = Some((grp.id, name));
                    }
                    if ui.small_button("Up").clicked() {
                        group_move = Some((grp.id, -1));
                    }
                    if ui.small_button("Down").clicked() {
                        group_move = Some((grp.id, 1));
                    }
                    if ui.small_button("Delete group").clicked() {
                        group_delete = Some(grp.id);
                    }
                });
                let mut remove = None;
                ui.horizontal_wrapped(|ui| {
                    for (i, c) in grp.colours.iter().enumerate() {
                        let r = swatch(ui, *c, 18.0).on_hover_text(crate::swatches::hex(*c));
                        let r = crate::theme::named(
                            r,
                            &format!("{} colour {}", grp.name, crate::swatches::hex(*c)),
                        );
                        if r.clicked() {
                            picked = Some(*c);
                        }
                        r.context_menu(|ui| {
                            if ui.button("Remove from the group").clicked() {
                                remove = Some(i);
                                ui.close();
                            }
                        });
                    }
                });
                if let Some(i) = remove {
                    let mut cols = grp.colours.clone();
                    cols.remove(i);
                    group_edit = Some((grp.id, cols));
                }
                ui.horizontal(|ui| {
                    if ui.small_button("Add current colour").clicked() {
                        let mut cols = grp.colours.clone();
                        cols.push(current);
                        group_edit = Some((grp.id, cols));
                    }
                    if ui.small_button("Add colours of the selection").clicked() {
                        let mut cols = grp.colours.clone();
                        for c in &selection_colours {
                            if !cols.contains(c) {
                                cols.push(*c);
                            }
                        }
                        group_edit = Some((grp.id, cols));
                    }
                    if ui
                        .add_enabled(!grp.colours.is_empty(), egui::Button::new("Save as palette").small())
                        .on_hover_text(
                            "Keep these colours as one of your own palettes, shown in every document",
                        )
                        .clicked()
                    {
                        to_palette = Some(grp.id);
                    }
                });
            }
            ui.horizontal(|ui| {
                if ui.button("New group").clicked() {
                    new_group = Some(Vec::new());
                }
                if ui
                    .add_enabled(
                        !selection_colours.is_empty(),
                        egui::Button::new("New group from the selection"),
                    )
                    .clicked()
                {
                    new_group = Some(selection_colours.clone());
                }
            });
            open_recolour = ui.button("Recolour Artwork...").clicked();
        });
    if add_global {
        app.add_global_colour("Global colour", current);
    }
    if let Some(cols) = new_group {
        app.add_colour_group("Colour group", cols);
    }
    if let Some((id, name)) = group_rename {
        app.rename_colour_group(id, &name);
    }
    if let Some(id) = group_delete {
        app.delete_colour_group(id);
    }
    if let Some((id, by)) = group_move {
        app.move_colour_group(id, by);
    }
    if open_recolour {
        app.recolour.open = true;
    }
    if let Some(id) = to_palette
        && let Err(e) = app.palette_from_colour_group(id)
    {
        app.message = Some(e);
    }
    if let Some(id) = global_apply {
        let (fill, stroke) = match app.color_target {
            ColorTarget::Fill => (true, false),
            ColorTarget::Stroke => (false, true),
        };
        if app.selected_shapes().is_empty() {
            // Nothing selected: it is the colour for the next shapes.
            if let Some(g) = app.doc.colour_book().global(id) {
                picked = Some(g.rgb);
            }
        } else {
            app.apply_global_colour(id, fill, stroke);
        }
    }
    if let Some((id, rgb)) = global_set {
        match app.edit_global_colour(id, rgb) {
            Ok(n) => app.message = Some(format!("Global colour changed ({n} shape(s) follow)")),
            Err(e) => app.message = Some(e),
        }
    }
    if let Some((id, name)) = global_rename {
        app.rename_global_colour(id, &name);
    }
    if let Some(id) = global_delete {
        app.delete_global_colour(id);
    }
    if let Some((id, spot)) = global_spot {
        app.set_global_spot(id, spot);
    }
    if let Some((id, cols)) = group_edit {
        app.set_colour_group(id, cols);
    }
    picked
}
