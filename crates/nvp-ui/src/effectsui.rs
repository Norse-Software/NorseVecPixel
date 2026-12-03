//! The Layer Effects window: effects that belong to the selected layer and follow its shape
//! (strokes, shadows, glows, overlays). Edits are live while a slider is dragged and become one undo step.

use nvp_core::{LayerEffects, LayerId, LayerKind, SetEffects};

use crate::app::Ui;

impl Ui {
    /// The selected layer, when it can have effects.
    pub fn effects_target(&self) -> Option<LayerId> {
        let id = self.selected?;
        let l = self.doc.layer(id)?;
        (!matches!(l.kind, LayerKind::Adjustment | LayerKind::LiveFilter)).then_some(id)
    }

    /// Opens the window for the selected layer.
    pub fn open_effects(&mut self) {
        if self.effects_target().is_none() {
            self.message = Some("Select a layer first (not an adjustment or filter layer)".into());
            return;
        }
        self.fx_open = true;
    }

    /// Records the live Layer Effects change still waiting (a colour pick, a slider) as one
    /// undo step.
    pub(crate) fn commit_fx_edit(&mut self) {
        let Some((id, before)) = self.fx_edit.take() else {
            return;
        };
        if self.doc.layer(id).is_none() {
            return;
        }
        let now = self.doc.effects(id).copied();
        if before != now {
            // Put the old setting back so the command records the real before and after.
            let _ = self.doc.set_effects(id, before);
            self.exec(SetEffects::new(id, now));
        }
    }

    /// Live changes of layer effects, live filters, adjustments and fill layers still waiting
    /// to become undo steps are recorded once nothing is being picked or dragged any more: also
    /// when the window or panel that made them was closed in the middle of a colour pick.
    /// Called once a frame, before the windows are drawn.
    pub(crate) fn settle_live_edits(&mut self, ctx: &egui::Context) {
        let waiting = self.fx_edit.is_some()
            || self.filter_edit.is_some()
            || self.adj_edit.is_some()
            || self.fill_edit.is_some();
        if !waiting || !crate::colorui::pick_settled(ctx) {
            return;
        }
        self.commit_fx_edit();
        self.commit_filter_edit();
        self.commit_adj_edit();
        self.finish_fill_edit();
    }
}

/// The effects as the window lists them, top of the picture first.
pub(crate) const LABELS: [(&str, &str); 10] = [
    ("stroke", "Stroke"),
    ("bevel", "Bevel"),
    ("inner_shadow", "Inner shadow"),
    ("inner_glow", "Inner glow"),
    ("satin", "Satin"),
    ("pattern_overlay", "Pattern overlay"),
    ("gradient_overlay", "Gradient overlay"),
    ("color_overlay", "Colour overlay"),
    ("outer_glow", "Outer glow"),
    ("drop_shadow", "Drop shadow"),
];

pub fn window(ctx: &egui::Context, app: &mut Ui) {
    if !app.fx_open {
        return;
    }
    let mut open = true;
    let win_id = egui::Id::new("Layer Effects");
    crate::dialogshell::tool(ctx, win_id, egui::Window::new("Layer Effects"))
        // Wide enough for a label column, a usable slider track and its number field.
        .default_size([440.0, 560.0])
        .show(ctx, |ui| {
            if crate::dialogshell::title_row(ui, "Layer Effects", None, true) {
                open = false;
            }
            let Some(id) = app.effects_target() else {
                ui.weak("Select a layer to give it effects.");
                return;
            };
            let name = app
                .doc
                .layer(id)
                .map(|l| l.name.clone())
                .unwrap_or_default();
            ui.label(egui::RichText::new(name).strong());
            ui.weak("Effects follow the shape of the layer and move, hide and blend with it.");
            let live = app.doc.effects(id).copied();
            // The list fills the window, so the sliders grow with it when it is made wider.
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for &(key, label) in &LABELS {
                        let cur_filter = live.and_then(|e| e.slot(key));
                        let mut on = cur_filter.is_some();
                        if ui.checkbox(&mut on, label).changed() {
                            // One step each time it is switched on or off.
                            let mut e = live.unwrap_or_default();
                            e.set_slot(key, on.then(|| LayerEffects::standard(key)).flatten());
                            // A pick still waiting is its own step first.
                            app.commit_fx_edit();
                            app.exec(SetEffects::new(id, Some(e)));
                            return;
                        }
                        let Some(mut f) = cur_filter else { continue };
                        ui.indent(key, |ui| {
                            let (changed, finished) = crate::panels::filter_sliders(ui, &mut f);
                            if changed {
                                let mut e = live.unwrap_or_default();
                                e.set_slot(key, Some(f));
                                let new = e.cleaned();
                                if Some(new) != live {
                                    if app.fx_edit.as_ref().is_some_and(|(e, _)| *e != id) {
                                        // A change of another layer is still waiting.
                                        app.commit_fx_edit();
                                    }
                                    if app.fx_edit.is_none() {
                                        app.fx_edit = Some((id, app.doc.effects(id).copied()));
                                    }
                                    let _ = app.doc.set_effects(id, Some(new));
                                }
                            }
                            if finished {
                                app.commit_fx_edit();
                            }
                        });
                    }
                });
        });
    app.fx_open = open;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effects_are_for_ordinary_layers_and_one_undo_step_each() {
        let mut ui = Ui::demo();
        let adj = ui.doc.walk().into_iter().find(|&i| {
            ui.doc
                .layer(i)
                .is_some_and(|l| l.kind == LayerKind::Adjustment)
        });
        if let Some(a) = adj {
            ui.select_only(a);
            assert!(ui.effects_target().is_none());
        }
        let ink = ui
            .doc
            .walk()
            .into_iter()
            .find(|&i| ui.doc.layer(i).is_some_and(|l| l.name == "Ink"))
            .unwrap();
        ui.select_only(ink);
        assert_eq!(ui.effects_target(), Some(ink));
        ui.exec(SetEffects::new(
            ink,
            Some(LayerEffects {
                outer_glow: Some(nvp_core::OuterGlow::standard()),
                ..Default::default()
            }),
        ));
        assert!(ui.doc.effects(ink).is_some());
        let before = nvp_raster::composite_document(&ui.doc);
        ui.undo();
        assert!(ui.doc.effects(ink).is_none());
        assert_ne!(
            nvp_raster::composite_document(&ui.doc),
            before,
            "the glow was visible"
        );
    }
}
