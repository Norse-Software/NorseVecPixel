//! Symbols in the interface: making a symbol from the selection, placing more instances,
//! editing the master and updating all instances (see `nvp_core::symbols`).
//!
//! While a symbol is being edited its master group is shown and its instances are hidden; the
//! visibility changes are made directly (not undo steps), and "Done" restores them and updates
//! the instances as one undo step.

use nvp_core::{
    Command, DeleteSymbol, DetachInstance, LayerId, MakeSymbol, PlaceInstance, RenameSymbol,
    SyncSymbol, Transform,
};

use crate::app::Ui;

/// A symbol being edited.
#[derive(Clone, Debug)]
pub struct SymbolEdit {
    pub symbol: u32,
    /// The instances that were visible and are hidden meanwhile.
    hidden: Vec<LayerId>,
}

impl Ui {
    /// The symbol a layer belongs to as an instance: itself or its nearest instance ancestor.
    pub fn symbol_of_layer(&self, id: LayerId) -> Option<u32> {
        let mut at = Some(id);
        while let Some(l) = at {
            if let Some(s) = self.doc.instance_symbol(l) {
                return Some(s);
            }
            at = self.doc.layer(l).and_then(|x| x.parent);
        }
        None
    }

    /// The symbol of the selected layer, if it is (inside) an instance.
    pub fn selected_symbol(&self) -> Option<u32> {
        self.selected.and_then(|s| self.symbol_of_layer(s))
    }

    /// Turns the selected layers into a symbol: they move into a hidden master group and an
    /// instance takes their place.
    pub fn create_symbol(&mut self) {
        let ids = self.top_level_selection();
        if ids.is_empty() {
            self.message = Some("Select the layers to make a symbol of first".into());
            return;
        }
        let parent = self.doc.layer(ids[0]).map(|l| l.parent);
        if ids
            .iter()
            .any(|&id| self.doc.layer(id).map(|l| l.parent) != parent)
        {
            self.message = Some("The layers must be in the same group to become a symbol".into());
            return;
        }
        if self.symbol_edit.is_some() {
            self.message = Some("Finish editing the open symbol first".into());
            return;
        }
        self.cancel_vector_edit();
        let name = format!("Symbol {}", self.doc.symbols().len() + 1);
        let mut cmd = MakeSymbol::new(ids, &name);
        // Run here (not through `exec`) to learn the new ids, then record it for undo.
        if let Err(e) = cmd.apply(&mut self.doc) {
            self.message = Some(format!("Cannot make the symbol: {e}"));
            return;
        }
        let made = cmd.result();
        self.history.record(Box::new(cmd));
        if let Some((symbol, instance)) = made {
            self.select_only(instance);
            self.symbol_sel = Some(symbol);
        }
    }

    /// Adds one more instance in the middle of the artboard (or canvas) the selection is on.
    pub fn place_symbol(&mut self, symbol: u32) {
        let Some(master) = self.doc.symbol_master(symbol) else {
            self.message = Some("That symbol has lost its master layer".into());
            return;
        };
        let page = self
            .selected
            .and_then(|s| self.artboard_of_layer(s))
            .and_then(|i| self.doc.artboards().get(i))
            .map(|a| a.rect())
            .unwrap_or_else(|| {
                let (w, h) = self.doc.canvas_size();
                nvp_core::Rect {
                    x0: 0.0,
                    y0: 0.0,
                    x1: w as f32,
                    y1: h as f32,
                }
            });
        let t = self
            .doc
            .layer(master)
            .map_or(Transform::IDENTITY, |l| l.transform);
        let at = match self.canvas_bounds(master) {
            Some(b) => Transform::translate(
                (page.x0 + page.x1) / 2.0 - (b.x0 + b.x1) / 2.0,
                (page.y0 + page.y1) / 2.0 - (b.y0 + b.y1) / 2.0,
            ),
            None => Transform::IDENTITY,
        };
        let mut cmd = PlaceInstance::new(symbol, t.then(at));
        match cmd.apply(&mut self.doc) {
            Ok(()) => {
                let instance = cmd.instance();
                self.history.record(Box::new(cmd));
                if let Some(i) = instance {
                    self.select_only(i);
                }
            }
            Err(e) => self.message = Some(format!("Cannot place the symbol: {e}")),
        }
    }

    /// Replaces the contents of all instances with copies of the master (one undo step).
    pub fn update_symbol(&mut self, symbol: u32) {
        if self.doc.symbol_master(symbol).is_none() {
            self.message = Some("That symbol has lost its master layer".into());
            return;
        }
        let steps = self.history.len();
        self.exec_with_fields(
            "Update symbol",
            vec![Box::new(SyncSymbol::new(symbol))],
            &[symbol],
        );
        self.reapply_overrides(symbol, steps);
        self.message = Some(format!(
            "Updated {} instance(s)",
            self.doc.instances_of(symbol).len()
        ));
    }

    /// Starts editing a symbol: its master is shown (and selected) and its instances are hidden.
    pub fn edit_symbol(&mut self, symbol: u32) {
        if self.symbol_edit.is_some() {
            self.finish_symbol_edit();
        }
        let Some(master) = self.doc.symbol_master(symbol) else {
            self.message = Some("That symbol has lost its master layer".into());
            return;
        };
        let hidden: Vec<LayerId> = self
            .doc
            .instances_of(symbol)
            .into_iter()
            .filter(|&i| self.doc.layer(i).is_some_and(|l| l.visible))
            .collect();
        for &i in &hidden {
            if let Some(l) = self.doc.layer_mut(i) {
                l.visible = false;
            }
        }
        if let Some(l) = self.doc.layer_mut(master) {
            l.visible = true;
        }
        self.symbol_edit = Some(SymbolEdit { symbol, hidden });
        self.select_only(master);
        self.symbol_sel = Some(symbol);
    }

    /// Ends symbol editing: the master is hidden again, the instances are shown again and
    /// updated.
    pub fn finish_symbol_edit(&mut self) {
        let Some(edit) = self.symbol_edit.take() else {
            return;
        };
        self.cancel_vector_edit();
        if let Some(master) = self.doc.symbol_master(edit.symbol)
            && let Some(l) = self.doc.layer_mut(master)
        {
            l.visible = false;
        }
        for i in edit.hidden {
            if let Some(l) = self.doc.layer_mut(i) {
                l.visible = true;
            }
        }
        self.update_symbol(edit.symbol);
    }

    /// Makes the selected instance an ordinary group again.
    pub fn detach_selected_instance(&mut self) {
        let Some(id) = self
            .selected
            .filter(|&s| self.doc.instance_symbol(s).is_some())
        else {
            self.message = Some("Select a symbol instance (the group itself) first".into());
            return;
        };
        self.exec(DetachInstance::new(id));
    }

    pub fn delete_symbol(&mut self, symbol: u32) {
        if self
            .symbol_edit
            .as_ref()
            .is_some_and(|e| e.symbol == symbol)
        {
            self.finish_symbol_edit();
        }
        self.selected = None;
        self.exec(DeleteSymbol::new(symbol));
        if self.symbol_sel == Some(symbol) {
            self.symbol_sel = None;
        }
    }

    pub fn rename_symbol(&mut self, symbol: u32, name: &str) {
        if self
            .doc
            .symbol(symbol)
            .is_some_and(|s| s.name != name.trim())
        {
            self.exec(RenameSymbol::new(symbol, name));
        }
    }
}

/// The Symbols panel.
pub fn panel(ui: &mut egui::Ui, app: &mut Ui) {
    if let Some(edit) = app.symbol_edit.clone() {
        let name = app
            .doc
            .symbol(edit.symbol)
            .map_or("?".to_string(), |s| s.name.clone());
        ui.colored_label(
            crate::theme::selection().gamma_multiply(2.0),
            format!("Editing symbol \"{name}\""),
        );
        ui.weak("Change the layers of the master, then press Done: every instance is updated.");
        if ui.button("Done").clicked() {
            app.finish_symbol_edit();
        }
        ui.separator();
    }
    ui.horizontal(|ui| {
        let can = !app.selection().is_empty() && app.symbol_edit.is_none();
        if ui
            .add_enabled(can, egui::Button::new("Create from selection"))
            .on_hover_text(
                "Turns the selected layers into a symbol you can place many times. They move into a hidden master; an instance takes their place",
            )
            .clicked()
        {
            app.create_symbol();
        }
    });
    ui.separator();
    let symbols = app.doc.symbols().to_vec();
    if symbols.is_empty() {
        ui.weak("No symbols yet. Select some layers (a logo, an icon, a button) and press Create from selection.");
        return;
    }
    for s in &symbols {
        let count = app.doc.instances_of(s.id).len();
        let broken = app.doc.symbol_master(s.id).is_none();
        let editing = app.symbol_edit.as_ref().is_some_and(|e| e.symbol == s.id);
        let label = format!(
            "{}   x {}{}",
            s.name,
            count,
            if broken { "   (master missing)" } else { "" }
        );
        if ui
            .selectable_label(app.symbol_sel == Some(s.id), label)
            .clicked()
        {
            app.symbol_sel = Some(s.id);
        }
        if app.symbol_sel == Some(s.id) {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(!broken, egui::Button::new("Place"))
                    .on_hover_text("Adds another instance in the middle of the page")
                    .clicked()
                {
                    app.place_symbol(s.id);
                }
                if editing {
                    if ui.button("Done").clicked() {
                        app.finish_symbol_edit();
                    }
                } else if ui
                    .add_enabled(!broken, egui::Button::new("Edit"))
                    .on_hover_text("Shows the master and hides the instances while you change it")
                    .clicked()
                {
                    app.edit_symbol(s.id);
                }
                if ui
                    .add_enabled(!broken && !editing, egui::Button::new("Update"))
                    .on_hover_text(
                        "Replaces the contents of every instance with the master's layers",
                    )
                    .clicked()
                {
                    app.update_symbol(s.id);
                }
                if ui
                    .button("Delete")
                    .on_hover_text("The instances stay as ordinary groups")
                    .clicked()
                {
                    app.delete_symbol(s.id);
                }
            });
            let mut name = s.name.clone();
            let edit = ui.text_edit_singleline(&mut name);
            if edit.lost_focus() && name.trim() != s.name {
                app.rename_symbol(s.id, name.trim());
            }
        }
    }
    ui.separator();
    crate::symboloverrides::section(ui, app);
    ui.weak(
        "Changes made inside an instance are lost the next time the symbol is updated, except \
         the overrides above (fill colour of a shape, words of a text).",
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_core::Paint;

    fn ui_with_two_shapes() -> (Ui, LayerId, LayerId) {
        let mut ui = Ui::new();
        ui.doc = nvp_core::Document::new(600, 400, 72.0);
        ui.history = nvp_core::History::new();
        ui.add_shape("a", vec![nvp_vector::rectangle(100.0, 100.0, 160.0, 140.0)]);
        let a = ui.selected.expect("a");
        ui.selected = None;
        ui.add_shape("b", vec![nvp_vector::ellipse(220.0, 120.0, 30.0, 20.0)]);
        let b = ui.selected.expect("b");
        (ui, a, b)
    }

    fn fill_of(ui: &Ui, id: LayerId) -> Option<Paint> {
        ui.doc.vector(id).and_then(|v| v.fill.clone())
    }

    #[test]
    fn making_a_symbol_is_one_undo_step_and_leaves_an_instance_in_place() {
        let (mut ui, a, b) = ui_with_two_shapes();
        ui.select_layers(&[a, b], false);
        let steps = ui.history.labels().count();
        let bounds_before = ui.canvas_bounds(a).expect("bounds");
        ui.create_symbol();
        assert_eq!(ui.history.labels().count(), steps + 1);
        let sid = ui.symbol_sel.expect("symbol");
        let instance = ui.selected.expect("instance selected");
        assert_eq!(ui.doc.instance_symbol(instance), Some(sid));
        assert_eq!(ui.selected_symbol(), Some(sid));
        let master = ui.doc.symbol_master(sid).expect("master");
        assert!(!ui.doc.layer(master).expect("master").visible);
        // The picture looks the same: the first copy sits exactly where the original was.
        let copy_a = ui.doc.layer(instance).expect("instance").children[0];
        assert_eq!(ui.canvas_bounds(copy_a).expect("bounds"), bounds_before);
        assert!(
            ui.doc.vector(copy_a).is_some(),
            "copies of shapes are still shapes"
        );
        // A layer inside an instance belongs to its symbol too.
        assert_eq!(ui.symbol_of_layer(copy_a), Some(sid));
        assert_eq!(ui.symbol_of_layer(master), None);
        ui.undo();
        assert!(ui.doc.symbols().is_empty());
        assert!(ui.doc.layer(a).expect("a").visible);
        ui.redo();
        assert_eq!(ui.doc.symbols().len(), 1);
    }

    #[test]
    fn creating_a_symbol_is_refused_without_a_selection_across_groups_or_while_editing() {
        let (mut ui, a, b) = ui_with_two_shapes();
        ui.selected = None;
        let steps = ui.history.labels().count();
        ui.create_symbol();
        assert_eq!(ui.history.labels().count(), steps);
        assert!(ui.message.as_deref().unwrap_or("").contains("Select"));

        // One layer inside a group and one outside.
        ui.selected = None;
        ui.add_shape("c", vec![nvp_vector::rectangle(300.0, 100.0, 340.0, 140.0)]);
        let c = ui.selected.expect("c");
        ui.select_layers(&[a, c], false);
        ui.group_selection();
        let g = ui.selected.expect("group");
        assert_eq!(ui.doc.layer(a).expect("a").parent, Some(g));
        ui.select_layers(&[b, a], false);
        ui.create_symbol();
        assert!(
            ui.doc.symbols().is_empty(),
            "layers from different groups: no symbol"
        );
        assert!(ui.message.as_deref().unwrap_or("").contains("same group"));
        assert!(ui.doc.layer(g).is_some());

        // While a symbol is open for editing, no second one is made.
        let (mut ui, a, _b) = ui_with_two_shapes();
        ui.select_only(a);
        ui.create_symbol();
        let sid = ui.symbol_sel.expect("symbol");
        ui.edit_symbol(sid);
        let n = ui.doc.symbols().len();
        let master_child = ui
            .doc
            .layer(ui.selected.expect("master"))
            .expect("m")
            .children[0];
        ui.select_only(master_child);
        ui.create_symbol();
        assert_eq!(ui.doc.symbols().len(), n);
    }

    #[test]
    fn placing_adds_an_instance_in_the_middle_of_the_page_on_top() {
        let (mut ui, a, b) = ui_with_two_shapes();
        ui.select_layers(&[a, b], false);
        ui.create_symbol();
        let sid = ui.symbol_sel.expect("symbol");
        let steps = ui.history.labels().count();
        ui.place_symbol(sid);
        assert_eq!(ui.history.labels().count(), steps + 1);
        let placed = ui.selected.expect("placed");
        assert_eq!(ui.doc.instances_of(sid).len(), 2);
        assert_eq!(ui.doc.roots().last(), Some(&placed));
        let r = ui.canvas_bounds(placed).expect("bounds");
        let (cx, cy) = ((r.x0 + r.x1) / 2.0, (r.y0 + r.y1) / 2.0);
        assert!(
            (cx - 300.0).abs() < 1.5 && (cy - 200.0).abs() < 1.5,
            "centre ({cx}, {cy})"
        );
        ui.undo();
        assert_eq!(ui.doc.instances_of(sid).len(), 1);

        // With artboards the symbol goes to the middle of the artboard the selection is on.
        ui.add_artboard(300, 400);
        let first = ui.doc.instances_of(sid)[0];
        ui.select_only(first);
        ui.place_symbol(sid);
        let placed = ui.selected.expect("placed");
        let r = ui.canvas_bounds(placed).expect("bounds");
        assert!(
            ((r.x0 + r.x1) / 2.0 - 300.0).abs() < 1.5,
            "the first artboard is 0..600 wide"
        );
        // A broken symbol says so.
        ui.place_symbol(999);
        assert!(ui.message.as_deref().unwrap_or("").contains("master"));
    }

    #[test]
    fn editing_the_master_and_pressing_done_updates_every_instance_in_one_step() {
        let (mut ui, a, b) = ui_with_two_shapes();
        ui.select_layers(&[a, b], false);
        ui.create_symbol();
        let sid = ui.symbol_sel.expect("symbol");
        ui.place_symbol(sid);
        let (first, second) = {
            let v = ui.doc.instances_of(sid);
            (v[0], v[1])
        };
        let master = ui.doc.symbol_master(sid).expect("master");

        ui.edit_symbol(sid);
        assert!(ui.symbol_edit.is_some());
        assert!(
            ui.doc.layer(master).expect("m").visible,
            "the master is shown"
        );
        assert!(
            !ui.doc.layer(first).expect("i").visible,
            "the instances are hidden"
        );
        assert!(!ui.doc.layer(second).expect("i").visible);
        assert_eq!(ui.selected, Some(master));

        // Recolour the first shape of the master.
        let master_a = ui.doc.layer(master).expect("m").children[0];
        ui.edit_shapes(&[master_a], "Edit shape", |d| nvp_core::VectorData {
            fill: Some(Paint::Solid([1, 200, 3, 255])),
            ..d.clone()
        });
        let before_instance = ui.doc.layer(second).expect("i").children[0];
        assert_ne!(
            fill_of(&ui, before_instance),
            Some(Paint::Solid([1, 200, 3, 255]))
        );

        let steps = ui.history.labels().count();
        ui.finish_symbol_edit();
        assert!(ui.symbol_edit.is_none());
        assert_eq!(
            ui.history.labels().count(),
            steps + 1,
            "the update is one step"
        );
        assert!(
            !ui.doc.layer(master).expect("m").visible,
            "the master is hidden again"
        );
        assert!(
            ui.doc.layer(first).expect("i").visible && ui.doc.layer(second).expect("i").visible
        );
        for inst in [first, second] {
            let child = ui.doc.layer(inst).expect("i").children[0];
            assert_eq!(fill_of(&ui, child), Some(Paint::Solid([1, 200, 3, 255])));
        }
        // The placed one keeps where it was put.
        assert_ne!(
            ui.doc.layer(second).expect("i").transform,
            ui.doc.layer(first).expect("i").transform
        );
        ui.undo();
        let child = ui.doc.layer(second).expect("i").children[0];
        assert_ne!(fill_of(&ui, child), Some(Paint::Solid([1, 200, 3, 255])));
        ui.redo();
        let child = ui.doc.layer(second).expect("i").children[0];
        assert_eq!(fill_of(&ui, child), Some(Paint::Solid([1, 200, 3, 255])));
    }

    #[test]
    fn an_instance_that_was_hidden_stays_hidden_and_saving_finishes_the_editing() {
        let (mut ui, a, _b) = ui_with_two_shapes();
        ui.select_only(a);
        ui.create_symbol();
        let sid = ui.symbol_sel.expect("symbol");
        let first = ui.doc.instances_of(sid)[0];
        ui.exec(nvp_core::SetVisible::new(first, false));
        ui.edit_symbol(sid);
        ui.finish_symbol_edit();
        assert!(
            !ui.doc.layer(first).expect("i").visible,
            "the user's choice is kept"
        );

        // Saving while editing closes the editing first.
        ui.exec(nvp_core::SetVisible::new(first, true));
        ui.edit_symbol(sid);
        let path = std::env::temp_dir().join(format!("nvp-symbol-save-{}.nvp", std::process::id()));
        ui.save_nvp(path.clone()).expect("saved");
        assert!(ui.symbol_edit.is_none());
        let back = nvp_io::nvp::load(&path).expect("loaded");
        let master = back.symbol_master(sid).expect("master");
        assert!(!back.layer(master).expect("m").visible);
        assert!(back.layer(back.instances_of(sid)[0]).expect("i").visible);
        let _ = std::fs::remove_file(&path);
        // Opening another document drops the editing state.
        ui.edit_symbol(sid);
        ui.create_document(nvp_core::Document::new(10, 10, 72.0));
        assert!(ui.symbol_edit.is_none() && ui.symbol_sel.is_none());
    }

    #[test]
    fn detaching_deleting_and_renaming_work_through_the_interface() {
        let (mut ui, a, b) = ui_with_two_shapes();
        ui.select_layers(&[a, b], false);
        ui.create_symbol();
        let sid = ui.symbol_sel.expect("symbol");
        let inst = ui.doc.instances_of(sid)[0];
        ui.rename_symbol(sid, "  Mark ");
        assert_eq!(ui.doc.symbol(sid).expect("s").name, "Mark");
        let steps = ui.history.labels().count();
        ui.rename_symbol(sid, "Mark");
        assert_eq!(
            ui.history.labels().count(),
            steps,
            "same name: nothing recorded"
        );

        // Selecting something that is not an instance gives a message.
        ui.select_only(ui.doc.layer(inst).expect("i").children[0]);
        ui.detach_selected_instance();
        assert!(ui.message.as_deref().unwrap_or("").contains("instance"));
        ui.select_only(inst);
        ui.detach_selected_instance();
        assert_eq!(ui.doc.instance_symbol(inst), None);
        assert!(ui.doc.layer(inst).is_some());
        ui.undo();
        assert_eq!(ui.doc.instance_symbol(inst), Some(sid));

        ui.delete_symbol(sid);
        assert!(ui.doc.symbols().is_empty());
        assert!(
            ui.doc.layer(inst).is_some(),
            "the instance stays as a group"
        );
        assert_eq!(ui.symbol_sel, None);
        ui.undo();
        assert_eq!(ui.doc.symbols().len(), 1);
    }

    #[test]
    fn the_symbols_panel_draws_with_and_without_symbols_and_while_editing() {
        let (mut ui, a, _b) = ui_with_two_shapes();
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(400.0, 600.0),
            )),
            ..Default::default()
        };
        let run = |ui: &mut Ui| {
            let mut out = ctx.run_ui(raw.clone(), |ui_| panel(ui_, ui));
            out.textures_delta.clear();
            out.shapes.len()
        };
        let empty = run(&mut ui);
        ui.select_only(a);
        ui.create_symbol();
        let sid = ui.symbol_sel.expect("symbol");
        let with = run(&mut ui);
        assert!(with > empty);
        ui.edit_symbol(sid);
        assert!(run(&mut ui) > 0);
        ui.finish_symbol_edit();
    }
}
