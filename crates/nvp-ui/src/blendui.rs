//! The Blend Options window: fill opacity and "blend if" ranges of the selected layer.
//! Edits are live while a slider is dragged and become one undo step when it is let go.

use nvp_core::{BlendIf, LayerId, LayerKind, SetBlendIf, SetFillOpacity};

use crate::app::Ui;
use crate::theme::Named;

impl Ui {
    /// The selected layer, when it can have blend options (adjustment and filter layers work
    /// on what is below them and have none).
    pub fn blend_target(&self) -> Option<LayerId> {
        let id = self.selected?;
        let l = self.doc.layer(id)?;
        (!matches!(l.kind, LayerKind::Adjustment | LayerKind::LiveFilter)).then_some(id)
    }

    pub fn open_blend_options(&mut self) {
        if self.blend_target().is_none() {
            self.message = Some("Select a layer first (not an adjustment or filter layer)".into());
            return;
        }
        self.blend_open = true;
    }

    /// Puts the values on the layer, live (not an undo step).
    fn set_blend_live(&mut self, id: LayerId, fill: f32, blend_if: Option<BlendIf>) {
        if let Some(l) = self.doc.layer_mut(id) {
            l.fill_opacity = fill.clamp(0.0, 1.0);
            l.blend_if = blend_if.map(BlendIf::cleaned).filter(|b| !b.is_open());
        }
    }

    /// Ends a drag: the layer gets its old values back and one undo step is recorded.
    pub(crate) fn finish_blend_edit(&mut self) {
        let Some((id, old_fill, old_if)) = self.blend_edit.take() else {
            return;
        };
        let Some(l) = self.doc.layer(id) else { return };
        let (fill, bi) = (l.fill_opacity, l.blend_if);
        self.set_blend_live(id, old_fill, old_if);
        let mut cmds: Vec<Box<dyn nvp_core::Command>> = Vec::new();
        if fill != old_fill {
            cmds.push(Box::new(SetFillOpacity::new(id, fill)));
        }
        if bi != old_if {
            cmds.push(Box::new(SetBlendIf::new(id, bi)));
        }
        if !cmds.is_empty() {
            self.exec_batch("Blend options", cmds);
        }
    }
}

const RANGE_NAMES: [&str; 4] = ["Dark start", "Dark full", "Light full", "Light end"];

pub fn window(ctx: &egui::Context, app: &mut Ui) {
    if !app.blend_open {
        return;
    }
    let mut open = true;
    let win_id = egui::Id::new("Blend Options");
    crate::dialogshell::tool(ctx, win_id, egui::Window::new("Blend Options"))
        .default_width(320.0)
        .show(ctx, |ui| {
            if crate::dialogshell::title_row(ui, "Blend Options", None, true) {
                open = false;
            }
            let Some(id) = app.blend_target() else {
                ui.weak("Select a layer to change how it blends.");
                return;
            };
            let Some(layer) = app.doc.layer(id) else {
                return;
            };
            let name = layer.name.clone();
            let (mut fill, mut bi) = (layer.fill_opacity, layer.blend_if.unwrap_or_default());
            let start = (fill, layer.blend_if);
            ui.label(egui::RichText::new(name).strong());
            let (mut changed, mut finished) = (false, false);
            let mut pct = fill * 100.0;
            let r = ui
                .add(
                    crate::slider::Slider::new(&mut pct, 0.0..=100.0)
                        .text("Fill opacity")
                        .suffix(" %"),
                )
                .named("Fill opacity");
            changed |= r.changed();
            finished |= r.drag_stopped() || (r.changed() && !r.dragged());
            fill = pct / 100.0;
            ui.weak(
                "Fades the layer's own pixels; its styles (shadow, stroke ...) stay as they are.",
            );
            ui.separator();
            ui.strong("Blend if (brightness 0 to 255)");
            for (title, range) in [("This layer", &mut bi.this), ("Layer below", &mut bi.under)] {
                ui.label(title);
                for (i, label) in RANGE_NAMES.iter().enumerate() {
                    let r = ui
                        .add(crate::slider::Slider::new(&mut range[i], 0.0..=255.0).text(*label))
                        .named(&format!("{title} {label}"));
                    changed |= r.changed();
                    finished |= r.drag_stopped() || (r.changed() && !r.dragged());
                }
            }
            let reset = crate::dialogshell::footer(
                ui,
                |_| {},
                |ui| {
                    ui.add(crate::dialogshell::secondary_button("Reset"))
                        .clicked()
                },
            )
            .1;
            if reset {
                (fill, bi) = (1.0, BlendIf::default());
                changed = true;
                finished = true;
            }
            if changed {
                let bi = bi.cleaned();
                let new_if = (!bi.is_open()).then_some(bi);
                if (fill, new_if) != start {
                    if app.blend_edit.as_ref().is_none_or(|(e, _, _)| *e != id) {
                        app.blend_edit = Some((id, start.0, start.1));
                    }
                    app.set_blend_live(id, fill, new_if);
                }
            }
            if finished {
                app.finish_blend_edit();
            }
        });
    app.blend_open = open;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drag_is_live_and_one_undo_step() {
        let mut ui = Ui::demo();
        let id = ui.doc.walk().into_iter().find(|&i| {
            ui.blend_target() == Some(i) || {
                ui.select_only(i);
                ui.blend_target() == Some(i)
            }
        });
        let id = id.expect("a layer");
        ui.select_only(id);
        let steps = ui.history.labels().count();
        // The window does this while a slider is dragged...
        ui.blend_edit = Some((id, 1.0, None));
        ui.set_blend_live(
            id,
            0.4,
            Some(BlendIf {
                this: [0.0, 0.0, 200.0, 255.0],
                under: [0.0, 0.0, 255.0, 255.0],
            }),
        );
        assert_eq!(ui.history.labels().count(), steps, "nothing recorded yet");
        // ...and when it is let go:
        ui.finish_blend_edit();
        assert_eq!(ui.history.labels().count(), steps + 1);
        assert_eq!(ui.doc.layer(id).map(|l| l.fill_opacity), Some(0.4));
        assert!(ui.doc.layer(id).is_some_and(|l| l.blend_if.is_some()));
        ui.undo();
        assert_eq!(ui.doc.layer(id).map(|l| l.fill_opacity), Some(1.0));
        assert!(ui.doc.layer(id).is_some_and(|l| l.blend_if.is_none()));
    }
}
