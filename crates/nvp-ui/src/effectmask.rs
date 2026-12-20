//! A new adjustment or live filter layer made while there is a pixel selection takes that
//! selection as its layer mask, and the selection is dropped, in the same undo step as the new
//! layer (so Undo brings the selection back). Every route that makes such a layer goes through
//! `Ui::add_effect_layer_as`: the menus, the Layers panel, the command palette, a look-up table
//! and the agent API (`adjustment_add` / `filter_add`, which may say `use_selection: false`).
//! Macro playback adds its layers without a selection, as macros never record selections.

use nvp_core::{Command, LayerId, LayerMask, SetMask, SetSelection};

use crate::app::Ui;

impl Ui {
    /// Turns the selection into the mask of the new effect layer `id` and drops the selection;
    /// the applied commands are added to `done`. Nothing happens without a selection. A layer
    /// inside a moved, scaled or turned group would need the selection resampled: it keeps no
    /// mask, the selection stays, and the status line says why.
    pub(crate) fn selection_to_effect_mask(
        &mut self,
        id: LayerId,
        done: &mut Vec<Box<dyn Command>>,
    ) {
        let Some(sel) = self.doc.selection().cloned() else {
            return;
        };
        let (w, h) = self.doc.canvas_size();
        if sel.width() != w || sel.height() != h {
            return;
        }
        if !self.doc.effective_transform(id).is_identity() {
            self.message = Some(
                "The new layer sits in a moved or scaled group: the selection was kept and not \
                 used as its mask"
                    .into(),
            );
            return;
        }
        let steps: [Box<dyn Command>; 2] = [
            Box::new(SetMask::new(
                "Mask from selection",
                id,
                Some(LayerMask::from_selection(&sel)),
            )),
            Box::new(SetSelection::new("Deselect", None)),
        ];
        let mut applied = 0;
        for mut c in steps {
            if c.apply(&mut self.doc).is_ok() {
                done.push(c);
                applied += 1;
            }
        }
        if applied == 2 {
            self.message =
                Some("The selection became the new layer's mask (Undo brings it back)".into());
        }
    }
}

#[cfg(test)]
mod tests {
    use nvp_core::{LayerKind, SetSelection, TiledMask};

    use crate::app::Ui;

    fn with_selection() -> Ui {
        let mut ui = Ui::demo();
        let (w, h) = ui.doc.canvas_size();
        ui.exec(SetSelection::new(
            "test",
            Some(TiledMask::rect(w, h, 100, 100, 400, 300)),
        ));
        ui
    }

    #[test]
    fn a_new_adjustment_takes_the_selection_as_its_mask_in_one_step() {
        let mut ui = with_selection();
        ui.selected = None;
        let steps = ui.history.len();
        ui.add_adjustment("invert");
        let id = ui.selected.unwrap();
        assert_eq!(ui.doc.layer(id).unwrap().kind, LayerKind::Adjustment);
        let m = ui.doc.mask(id).expect("a mask from the selection");
        assert_eq!(m.value(200, 200), 255);
        assert_eq!(m.value(50, 50), 0);
        assert!(ui.doc.selection().is_none(), "the selection is dropped");
        assert_eq!(ui.history.len(), steps + 1, "one undo step");
        ui.undo();
        assert!(ui.doc.layer(id).is_none());
        assert_eq!(ui.doc.selection().unwrap().get(200, 200), 255, "back");
        ui.redo();
        assert!(ui.doc.mask(id).is_some());
        assert!(ui.doc.selection().is_none());
    }

    #[test]
    fn a_filter_on_one_layer_keeps_its_own_group_and_takes_the_mask() {
        let mut ui = with_selection();
        let layer = ui
            .doc
            .walk()
            .into_iter()
            .find(|&id| ui.doc.layer(id).is_some_and(|l| l.kind == LayerKind::Pixel))
            .unwrap();
        ui.select_only(layer);
        let steps = ui.history.len();
        ui.add_filter("gaussian_blur");
        let f = ui.selected.unwrap();
        assert_eq!(ui.doc.layer(f).unwrap().kind, LayerKind::LiveFilter);
        // Still the group of its own round the layer.
        let parent = ui.doc.layer(f).unwrap().parent.unwrap();
        assert_eq!(ui.doc.layer(layer).unwrap().parent, Some(parent));
        assert_eq!(ui.doc.mask(f).unwrap().value(150, 150), 255);
        assert!(
            ui.doc.mask(layer).is_none(),
            "the layer itself keeps no mask"
        );
        assert!(ui.doc.selection().is_none());
        assert_eq!(ui.history.len(), steps + 1);
        ui.undo();
        assert!(ui.doc.selection().is_some());
        assert_ne!(ui.doc.layer(layer).unwrap().parent, Some(parent));
    }

    #[test]
    fn without_a_selection_nothing_changes_and_layer_styles_are_not_touched() {
        let mut ui = Ui::demo();
        ui.doc.set_selection(None);
        ui.selected = None;
        ui.add_adjustment("invert");
        assert!(ui.doc.mask(ui.selected.unwrap()).is_none());
        // Layer effects leave a selection alone.
        let mut ui = with_selection();
        let layer = ui.doc.walk()[0];
        let fx = nvp_core::LayerEffects {
            outer_glow: Some(nvp_core::OuterGlow::standard()),
            ..Default::default()
        };
        ui.exec(nvp_core::SetEffects::new(layer, Some(fx)));
        assert!(ui.doc.selection().is_some());
    }

    #[test]
    fn agents_get_the_same_unless_they_keep_the_selection() {
        use serde_json::json;
        let mut ui = with_selection();
        crate::api::test_link(&mut ui);
        let r = ui
            .api_dispatch(
                "filter_add",
                json!({"filter": "gaussian_blur", "use_selection": false}),
            )
            .unwrap()
            .value;
        assert_eq!(r["masked"], false);
        assert!(ui.doc.selection().is_some(), "kept");
        let r = ui
            .api_dispatch("adjustment_add", json!({"kind": "invert"}))
            .unwrap()
            .value;
        assert_eq!(r["masked"], true);
        assert!(ui.doc.selection().is_none(), "dropped");
        let id = nvp_core::LayerId(r["layer"].as_u64().unwrap() as _);
        assert_eq!(ui.doc.mask(id).unwrap().value(200, 200), 255);
    }

    #[test]
    fn quick_mask_ends_first_and_its_result_becomes_the_mask() {
        let mut ui = with_selection();
        ui.selected = None;
        ui.begin_quick_mask().unwrap();
        let brush = nvp_raster::Brush {
            radius: 10.0,
            hardness: 1.0,
            ..Default::default()
        };
        ui.quick_mask_dab(&brush, 255, 1000.0, 1000.0);
        ui.quick_mask_stroke_end();
        ui.add_adjustment("invert");
        assert!(!ui.in_quick_mask());
        let m = ui.doc.mask(ui.selected.unwrap()).unwrap();
        assert_eq!(m.value(1000, 1000), 255);
        assert_eq!(m.value(200, 200), 255);
    }
}
