//! Live groups in the UI: the group mode of selected groups (Layers panel row, Layer menu) and
//! the badge in the Layers panel. The rules are in `nvp_core::livegroup`.

use egui::Ui as EguiUi;
use nvp_core::{Command, GroupMode, LayerId, LayerKind, SetGroupMode};

use crate::app::Ui;

impl Ui {
    /// Sets the group mode of the groups among `ids` (other layers are skipped) as one undo
    /// step. Returns how many groups changed; an error when none of `ids` is a group.
    pub fn set_group_mode(&mut self, ids: &[LayerId], mode: GroupMode) -> Result<usize, String> {
        let groups: Vec<LayerId> = ids
            .iter()
            .copied()
            .filter(|&i| {
                self.doc
                    .layer(i)
                    .is_some_and(|l| l.kind == LayerKind::Group)
            })
            .collect();
        if groups.is_empty() {
            return Err("select a group first: only groups have a group mode".into());
        }
        let cmds: Vec<Box<dyn Command>> = groups
            .iter()
            .filter(|&&i| self.doc.layer(i).is_some_and(|l| l.group_mode != mode))
            .map(|&i| Box::new(SetGroupMode::new(i, mode)) as Box<dyn Command>)
            .collect();
        let n = cmds.len();
        self.exec_batch("Change group mode", cmds);
        Ok(n)
    }

    /// The selected layers that are groups.
    pub fn selected_groups(&mut self) -> Vec<LayerId> {
        self.selection()
            .into_iter()
            .filter(|&i| {
                self.doc
                    .layer(i)
                    .is_some_and(|l| l.kind == LayerKind::Group)
            })
            .collect()
    }
}

/// Tooltip for a mode.
pub fn mode_tip(mode: GroupMode) -> &'static str {
    match mode {
        GroupMode::Normal => "The children are painted one over the other",
        GroupMode::Mean => "The average of the children (noise reduction)",
        GroupMode::Median => {
            "The middle value of the children (removes what only a few frames have)"
        }
        GroupMode::Maximum => "The brightest value of the children (star trails, light painting)",
        GroupMode::Minimum => "The darkest value of the children",
        GroupMode::Range => "Brightest minus darkest: shows where the children differ",
        GroupMode::Sum => "The children added together, clipped to white",
        GroupMode::StdDev => "How much the children differ from their average",
        GroupMode::ToneBlend => "The average weighted by each child's opacity",
    }
}

/// The "Group mode" row of the Layers panel for the selected group (one undo step per choice).
pub fn group_mode_row(ui: &mut EguiUi, app: &mut Ui, id: LayerId, current: GroupMode) {
    ui.horizontal(|ui| {
        ui.label("Group mode");
        let mut chosen = None;
        let combo = egui::ComboBox::from_id_salt("group_mode")
            .selected_text(current.label())
            .show_ui(ui, |ui| {
                for mode in GroupMode::ALL {
                    if ui
                        .selectable_label(mode == current, mode.label())
                        .on_hover_text(mode_tip(mode))
                        .clicked()
                    {
                        chosen = Some(mode);
                    }
                }
            });
        crate::theme::label_as(combo.response, "Group mode")
            .on_hover_text("How the children of this group are combined");
        if let Some(mode) = chosen
            && let Err(e) = app.set_group_mode(&[id], mode)
        {
            app.message = Some(e);
        }
    });
}

/// The Layer > Group Mode submenu: applies to every selected group.
pub fn menu_items(ui: &mut EguiUi, app: &mut Ui) {
    let groups = app.selected_groups();
    let current = groups
        .first()
        .and_then(|&g| app.doc.layer(g))
        .map(|l| l.group_mode);
    for mode in GroupMode::ALL {
        if ui
            .add_enabled(
                !groups.is_empty(),
                egui::Button::selectable(current == Some(mode), mode.label()),
            )
            .on_hover_text(mode_tip(mode))
            .clicked()
        {
            if let Err(e) = app.set_group_mode(&groups, mode) {
                app.message = Some(e);
            }
            ui.close();
        }
    }
}

/// A short mark for the Layers panel row of a live group ("stack: Median").
pub fn badge(ui: &mut EguiUi, mode: GroupMode) {
    if mode.is_live() {
        crate::panels::badge(ui, mode.code(), false, false, egui::Sense::hover())
            .on_hover_text(format!("Live group: {}", mode.label()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setting_a_group_mode_is_one_undo_step_and_refuses_non_groups() {
        let mut app = Ui::demo();
        let g = app.doc.add_layer(None, "stack", LayerKind::Group).unwrap();
        let p = app.doc.add_layer(Some(g), "p", LayerKind::Pixel).unwrap();
        let other = app.doc.add_layer(None, "o", LayerKind::Group).unwrap();
        assert!(app.set_group_mode(&[p], GroupMode::Mean).is_err());
        let before = app.history.len();
        assert_eq!(app.set_group_mode(&[g, p, other], GroupMode::Median), Ok(2));
        assert_eq!(app.history.len(), before + 1);
        assert_eq!(app.doc.layer(g).unwrap().group_mode, GroupMode::Median);
        assert_eq!(app.doc.layer(other).unwrap().group_mode, GroupMode::Median);
        app.undo();
        assert_eq!(app.doc.layer(g).unwrap().group_mode, GroupMode::Normal);
        assert_eq!(app.doc.layer(other).unwrap().group_mode, GroupMode::Normal);
        app.redo();
        assert_eq!(app.doc.layer(g).unwrap().group_mode, GroupMode::Median);
        // Choosing the mode a group already has makes no step.
        let n = app.history.len();
        assert_eq!(app.set_group_mode(&[g], GroupMode::Median), Ok(0));
        assert_eq!(app.history.len(), n);
    }
}
