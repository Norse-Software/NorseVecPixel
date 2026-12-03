//! Renaming layers (double-click on the name in the Layers panel, F2, Layer > Rename Layer…,
//! the command palette) and the right-click menu of the layers: on a row of the Layers panel,
//! and on the canvas with the Move tool over a layer.
//!
//! Every action of the menu runs an existing `Ui` method, so it does exactly what the Layer
//! menu and the shortcuts do (and the same registry commands cover it for agents).

use std::collections::HashSet;

use egui::Button;
use nvp_core::{LayerId, LayerKind, MoveLayer, SetLocked, SetVisible};

use crate::app::Ui;
use crate::keymap::Action;
use crate::layertree::look_target;
use crate::menus::item;

/// Where Arrange puts the selected layers among their siblings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arrange {
    Front,
    Forward,
    Backward,
    Back,
}

impl Arrange {
    pub const ALL: [Arrange; 4] = [
        Arrange::Front,
        Arrange::Forward,
        Arrange::Backward,
        Arrange::Back,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Arrange::Front => "Bring to Front",
            Arrange::Forward => "Bring Forward",
            Arrange::Backward => "Send Backward",
            Arrange::Back => "Send to Back",
        }
    }
}

/// The new order of `current` (bottom first) after `how` is applied to the layers in `chosen`;
/// the chosen layers keep their order among themselves.
pub(crate) fn reorder(
    current: &[LayerId],
    chosen: &HashSet<LayerId>,
    how: Arrange,
) -> Vec<LayerId> {
    let picked = |id: &LayerId| chosen.contains(id);
    let mut v = current.to_vec();
    match how {
        Arrange::Front => {
            v = current.iter().copied().filter(|id| !picked(id)).collect();
            v.extend(current.iter().copied().filter(picked));
        }
        Arrange::Back => {
            v = current.iter().copied().filter(picked).collect();
            v.extend(current.iter().copied().filter(|id| !picked(id)));
        }
        Arrange::Forward => {
            for i in (0..v.len().saturating_sub(1)).rev() {
                if picked(&v[i]) && !picked(&v[i + 1]) {
                    v.swap(i, i + 1);
                }
            }
        }
        Arrange::Backward => {
            for i in 1..v.len() {
                if picked(&v[i]) && !picked(&v[i - 1]) {
                    v.swap(i, i - 1);
                }
            }
        }
    }
    v
}

impl Ui {
    /// Opens the name field of the selected layer in the Layers panel (F2, Layer > Rename
    /// Layer…). Returns false when nothing is selected.
    pub fn begin_rename_selected(&mut self) -> bool {
        match self.selected.filter(|&id| self.doc.layer(id).is_some()) {
            Some(id) => self.begin_rename(id),
            None => {
                self.message = Some("Select a layer to rename".into());
                false
            }
        }
    }

    /// Opens the name field of `id` in the Layers panel, with the whole name selected: the
    /// panel is brought to the front and the groups (and effect folds) around the layer are
    /// opened, so its row can be seen. Enter or a click elsewhere keeps the new name (one undo
    /// step), Esc keeps the old one.
    pub fn begin_rename(&mut self, id: LayerId) -> bool {
        self.open_rename(id, true)
    }

    /// `begin_rename` without bringing the panel forward (it is the panel that asks).
    pub(crate) fn open_rename(&mut self, id: LayerId, show_panel: bool) -> bool {
        let Some(layer) = self.doc.layer(id) else {
            return false;
        };
        let name = layer.name.clone();
        let mut up = layer.parent;
        while let Some(p) = up {
            self.fx_collapsed.remove(&p);
            // A group that only holds this layer's own effects is folded under the layer.
            if let Some((content, _)) = crate::layertree::effect_wrapper(&self.doc, p) {
                self.fx_collapsed.remove(&content);
            }
            up = self.doc.layer(p).and_then(|l| l.parent);
        }
        self.renaming = Some((id, name));
        if show_panel {
            self.panel_request = Some(crate::layout::PanelRequest::Show(
                crate::panels::Tab::Layers,
            ));
        }
        true
    }

    /// The selected layers as Arrange, Hide and Show see them: the top-level ones, a layer with
    /// its own effects counted as the group that holds them.
    fn arrange_subjects(&mut self) -> Vec<LayerId> {
        let mut out: Vec<LayerId> = Vec::new();
        for id in self.top_level_selection() {
            let t = look_target(&self.doc, id);
            if !out.contains(&t) {
                out.push(t);
            }
        }
        out
    }

    /// Moves the selected layers to the top or bottom of their group, or one step up or down
    /// (past one layer that is not selected). One undo step; nothing happens when they are
    /// already there.
    pub fn arrange_layers(&mut self, how: Arrange) -> bool {
        let subjects = self.arrange_subjects();
        let mut parents: Vec<Option<LayerId>> = Vec::new();
        for &id in &subjects {
            let p = self.doc.layer(id).and_then(|l| l.parent);
            if !parents.contains(&p) {
                parents.push(p);
            }
        }
        let mut commands: Vec<Box<dyn nvp_core::Command>> = Vec::new();
        for parent in parents {
            let current: Vec<LayerId> = match parent {
                Some(p) => self
                    .doc
                    .layer(p)
                    .map_or_else(Vec::new, |l| l.children.clone()),
                None => self.doc.roots().to_vec(),
            };
            let chosen: HashSet<LayerId> = subjects
                .iter()
                .copied()
                .filter(|&id| self.doc.layer(id).and_then(|l| l.parent) == parent)
                .collect();
            let want = reorder(&current, &chosen, how);
            let mut now = current;
            for (i, &id) in want.iter().enumerate() {
                if now.get(i) == Some(&id) {
                    continue;
                }
                let Some(j) = now.iter().position(|&x| x == id) else {
                    continue;
                };
                now.remove(j);
                now.insert(i, id);
                commands.push(Box::new(MoveLayer::new(id, parent, i)));
            }
        }
        if commands.is_empty() {
            return false;
        }
        self.exec_batch("Arrange layers", commands);
        true
    }

    /// Whether the active layer shows (as the panel's eye says).
    fn active_visible(&self) -> Option<bool> {
        let id = self.selected?;
        self.doc
            .layer(look_target(&self.doc, id))
            .map(|l| l.visible)
    }

    /// Hides the selected layers when the active one shows, else shows them. One undo step.
    pub fn toggle_selected_visibility(&mut self) {
        let Some(visible) = self.active_visible() else {
            return;
        };
        let commands: Vec<Box<dyn nvp_core::Command>> = self
            .arrange_subjects()
            .into_iter()
            .filter(|&id| self.doc.layer(id).is_some_and(|l| l.visible == visible))
            .map(|id| Box::new(SetVisible::new(id, !visible)) as Box<dyn nvp_core::Command>)
            .collect();
        if !commands.is_empty() {
            self.exec_batch(
                if visible {
                    "Hide layers"
                } else {
                    "Show layers"
                },
                commands,
            );
        }
    }

    /// Locks the selected layers when the active one is unlocked, else unlocks them. One undo
    /// step.
    pub fn toggle_selected_lock(&mut self) {
        let Some(locked) = self
            .selected
            .and_then(|id| self.doc.layer(id))
            .map(|l| l.locked)
        else {
            return;
        };
        let commands: Vec<Box<dyn nvp_core::Command>> = self
            .selection()
            .into_iter()
            .filter(|&id| self.doc.layer(id).is_some_and(|l| l.locked == locked))
            .map(|id| Box::new(SetLocked::new(id, !locked)) as Box<dyn nvp_core::Command>)
            .collect();
        if !commands.is_empty() {
            self.exec_batch(
                if locked {
                    "Unlock layers"
                } else {
                    "Lock layers"
                },
                commands,
            );
        }
    }

    /// The right-click on a layer: an unselected layer becomes the selection first; a selected
    /// one keeps the selection it is part of (so the menu acts on all of it).
    pub(crate) fn select_for_menu(&mut self, id: LayerId) {
        let look = look_target(&self.doc, id);
        if !self.is_selected(id) && !(look != id && self.is_selected(look)) {
            self.select_only(id);
        }
    }
}

/// A row that is greyed out says why when the pointer rests on it.
fn row(ui: &mut egui::Ui, enabled: bool, button: Button<'_>, why: &str) -> bool {
    ui.add_enabled(enabled, button)
        .on_disabled_hover_text(why)
        .clicked()
}

/// The right-click menu of a layer row (or of a layer on the canvas). It acts on the selection,
/// which `Ui::select_for_menu` made first. `style` is a layer-style row: it has no name and no
/// layer of its own, so only the effects window is offered there. `from_panel`: the menu of a
/// Layers panel row (Rename then does not bring the panel forward: it is in view).
pub(crate) fn layer_menu(ui: &mut egui::Ui, app: &mut Ui, style: bool, from_panel: bool) {
    ui.set_min_width(220.0);
    if style {
        if ui.button("Layer Effects…").clicked() {
            app.open_effects();
            ui.close();
        }
        row(
            ui,
            false,
            item("Rename Layer…"),
            "A layer style has no name of its own: rename the layer it belongs to",
        );
        return;
    }
    let Some(active) = app.selected.filter(|&id| app.doc.layer(id).is_some()) else {
        ui.label("No layer selected");
        return;
    };
    let keys = app.keymap.clone();
    let hint = |a: Action| keys.hint(a);
    if row(
        ui,
        true,
        item(format!("Rename Layer…{}", hint(Action::RenameLayer))),
        "",
    ) {
        app.open_rename(active, !from_panel);
        ui.close();
    }
    if row(
        ui,
        true,
        item(format!("Duplicate Layer{}", hint(Action::DuplicateLayer))),
        "",
    ) {
        app.duplicate_selected();
        ui.close();
    }
    if row(
        ui,
        true,
        Button::new("Delete Layer").shortcut_text("Delete"),
        "",
    ) {
        app.delete_selected_layer();
        ui.close();
    }
    ui.separator();
    let top = app.top_level_selection();
    let can_group = top.len() >= 2
        && top.iter().all(|&id| {
            app.doc.layer(id).map(|l| l.parent) == app.doc.layer(top[0]).map(|l| l.parent)
        });
    let can_ungroup = top.iter().any(|&id| {
        app.doc
            .layer(id)
            .is_some_and(|l| l.kind == LayerKind::Group)
    });
    if row(
        ui,
        can_group,
        item(format!("Group Selection{}", hint(Action::Group))),
        if top.len() < 2 {
            "Select two or more layers to group them (Ctrl+click or Shift+click in the list)"
        } else {
            "The layers must be in the same group to be grouped"
        },
    ) {
        app.group_selection();
        ui.close();
    }
    if row(
        ui,
        can_ungroup,
        item(format!("Ungroup{}", hint(Action::Ungroup))),
        "Only a group can be ungrouped",
    ) {
        app.ungroup_selection();
        ui.close();
    }
    ui.menu_button("Arrange", |ui| {
        for how in Arrange::ALL {
            if ui.button(how.label()).clicked() {
                app.arrange_layers(how);
                ui.close();
            }
        }
    });
    ui.separator();
    let visible = app.active_visible().unwrap_or(true);
    if ui
        .button(if visible { "Hide Layer" } else { "Show Layer" })
        .clicked()
    {
        app.toggle_selected_visibility();
        ui.close();
    }
    let locked = app.doc.layer(active).is_some_and(|l| l.locked);
    if ui
        .button(if locked { "Unlock Layer" } else { "Lock Layer" })
        .clicked()
    {
        app.toggle_selected_lock();
        ui.close();
    }
    let selection = app.selection();
    let all_clipped = selection
        .iter()
        .all(|&id| app.doc.layer(id).is_some_and(|l| l.clipped));
    if ui
        .button(if all_clipped {
            "Release Clipping Mask"
        } else {
            "Create Clipping Mask"
        })
        .on_hover_text("A clipped layer only shows where the layer below it has something")
        .clicked()
    {
        app.toggle_clipping();
        ui.close();
    }
    ui.separator();
    let below = {
        let l = app.doc.layer(active);
        let siblings: &[LayerId] = match l.and_then(|l| l.parent) {
            Some(p) => app.doc.layer(p).map_or(&[], |g| g.children.as_slice()),
            None => app.doc.roots(),
        };
        siblings
            .iter()
            .position(|&c| c == active)
            .is_some_and(|i| i > 0)
    };
    if row(
        ui,
        below,
        item(format!("Merge Down{}", hint(Action::MergeDown))),
        "There is no layer below this one in its group",
    ) {
        app.merge_layers(crate::mergeui::MergeKind::Down);
        ui.close();
    }
    if row(
        ui,
        selection.len() > 1,
        Button::new("Merge Selected"),
        "Select two or more layers to merge them",
    ) {
        app.merge_layers(crate::mergeui::MergeKind::Selected);
        ui.close();
    }
    let text = app.doc.text(active).is_some();
    let shape = app.doc.vector(active).is_some();
    let label = if text {
        "Rasterise Text"
    } else if shape {
        "Rasterise Shape"
    } else {
        "Rasterise"
    };
    if row(
        ui,
        text || shape,
        Button::new(label),
        "Only text and shape layers can be turned into pixels",
    ) {
        if text {
            app.rasterise_text(active);
        } else {
            app.rasterise_vector(active);
        }
        ui.close();
    }
}

/// The id of the canvas's layer menu.
pub(crate) const CANVAS_MENU: &str = "canvas_layer_menu";

/// With the Move tool, a right click (not a drag: that pans) on a layer of the canvas opens
/// the same menu for it; a right click on empty canvas opens nothing. A layer that is not
/// already selected (alone or inside a selected group) becomes the selection first.
pub(crate) fn canvas_menu(response: &egui::Response, app: &mut Ui, xf: crate::canvas::Xf) {
    let hit = if response.secondary_clicked() {
        response
            .interact_pointer_pos()
            .and_then(|p| crate::mover::pick_layer_in(&app.doc, xf.to_doc(p), app.isolated()))
    } else {
        None
    };
    if let Some(h) = hit
        && !crate::mover::covered_by_selection(app, h)
    {
        app.select_for_menu(h);
    }
    use egui::SetOpenCommand;
    let set = if hit.is_some() {
        Some(SetOpenCommand::Bool(true))
    } else if response.secondary_clicked() || response.clicked() {
        Some(SetOpenCommand::Bool(false))
    } else {
        None
    };
    egui::Popup::menu(response)
        .id(egui::Id::new(CANVAS_MENU))
        .open_memory(set)
        .at_pointer_fixed()
        .show(|ui| layer_menu(ui, app, false, false));
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_core::{Document, History};

    fn ids(n: u32) -> Vec<LayerId> {
        (1..=n).map(LayerId).collect()
    }

    #[test]
    fn reorder_keeps_the_chosen_layers_in_their_own_order() {
        let v = ids(5);
        let chosen: HashSet<LayerId> = [v[0], v[2]].into_iter().collect();
        let names = |w: Vec<LayerId>| w.iter().map(|l| l.0).collect::<Vec<_>>();
        assert_eq!(names(reorder(&v, &chosen, Arrange::Front)), [2, 4, 5, 1, 3]);
        assert_eq!(names(reorder(&v, &chosen, Arrange::Back)), [1, 3, 2, 4, 5]);
        assert_eq!(
            names(reorder(&v, &chosen, Arrange::Forward)),
            [2, 1, 4, 3, 5]
        );
        assert_eq!(
            names(reorder(&v, &chosen, Arrange::Backward)),
            [1, 3, 2, 4, 5]
        );
        // At the top already: forward changes nothing.
        let top: HashSet<LayerId> = [v[3], v[4]].into_iter().collect();
        assert_eq!(names(reorder(&v, &top, Arrange::Forward)), [1, 2, 3, 4, 5]);
    }

    fn app() -> (Ui, [LayerId; 3]) {
        let mut app = Ui::new();
        app.doc = Document::new(32, 32, 72.0);
        app.history = History::new();
        let a = app.doc.add_layer(None, "a", LayerKind::Pixel).unwrap();
        let b = app.doc.add_layer(None, "b", LayerKind::Pixel).unwrap();
        let c = app.doc.add_layer(None, "c", LayerKind::Pixel).unwrap();
        app.select_only(a);
        (app, [a, b, c])
    }

    #[test]
    fn arranging_is_one_undo_step_and_moves_a_layer_with_its_own_effects() {
        let (mut app, [a, b, c]) = app();
        assert!(app.arrange_layers(Arrange::Front));
        assert_eq!(app.doc.roots(), &[b, c, a]);
        assert!(!app.arrange_layers(Arrange::Front), "already at the front");
        app.undo();
        assert_eq!(app.doc.roots(), &[a, b, c]);
        // A layer with a blur of its own moves together with it (the group that holds both).
        app.select_only(b);
        app.add_filter("gaussian_blur");
        app.select_only(b);
        let wrapper = app
            .doc
            .layer(b)
            .and_then(|l| l.parent)
            .expect("the wrapper");
        assert!(app.arrange_layers(Arrange::Back));
        assert_eq!(app.doc.roots().first(), Some(&wrapper));
        assert_eq!(app.doc.layer(b).and_then(|l| l.parent), Some(wrapper));
    }

    #[test]
    fn hide_lock_and_rename_act_on_the_selection() {
        let (mut app, [a, b, _]) = app();
        app.toggle_selected(b);
        app.toggle_selected_visibility();
        assert!(!app.doc.layer(a).unwrap().visible && !app.doc.layer(b).unwrap().visible);
        app.toggle_selected_visibility();
        assert!(app.doc.layer(a).unwrap().visible && app.doc.layer(b).unwrap().visible);
        app.toggle_selected_lock();
        assert!(app.doc.layer(a).unwrap().locked && app.doc.layer(b).unwrap().locked);
        app.undo();
        assert!(!app.doc.layer(a).unwrap().locked && !app.doc.layer(b).unwrap().locked);
        assert!(app.begin_rename_selected());
        assert_eq!(app.renaming.as_ref().map(|r| r.0), app.selected);
    }

    #[test]
    fn renaming_opens_the_folded_group_around_the_layer() {
        let (mut app, _) = app();
        let g = app.doc.add_layer(None, "g", LayerKind::Group).unwrap();
        let inner = app.doc.add_layer(Some(g), "in", LayerKind::Pixel).unwrap();
        app.fx_collapsed.insert(g);
        assert!(app.begin_rename(inner));
        assert!(!app.fx_collapsed.contains(&g));
        assert_eq!(app.renaming, Some((inner, "in".to_string())));
    }
}
