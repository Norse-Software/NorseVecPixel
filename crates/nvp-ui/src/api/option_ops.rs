//! Small commands that finished earlier "not done" lists: quick mask options, layer comp
//! visibility updates, channel overlays and SVG export options.

use serde_json::json;

use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;

pub static SPECS: &[Spec] = &[
    Spec {
        name: "quick_mask_options",
        group: Group::View,
        summary: "Choose what the red quick mask overlay covers and whether closed loops fill.",
        help: "With protected: false (the default) red covers what is selected; with true it \
               covers what is NOT selected (the protected areas). It only changes how the mask \
               is shown, never the selection. fill_loops (on by default) makes a quick mask \
               stroke that ends back near its start also fill its inside (clear it when \
               erasing); quick_mask_stroke judges this in canvas pixels as if the view were at \
               100 %: the stroke must be at least 120 px long, enclose about 40 x 40 px and \
               end within 24 px plus the brush radius of its start. Settings left out keep \
               their value. Works whether or not quick mask mode is on.",
        params: &[
            Param::opt(
                "protected",
                Ty::Bool,
                "true shows the unselected (protected) areas in red, false shows the selected \
                 ones.",
            ),
            Param::opt(
                "fill_loops",
                Ty::Bool,
                "true: a stroke that closes a loop also fills its inside; false: strokes only \
                 paint where the brush goes.",
            ),
        ],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: quick_mask_options,
    },
    Spec {
        name: "comp_update_visibility",
        group: Group::Edit,
        summary: "Record only which layers are shown into an existing comp.",
        help: "Keeps the opacity, blend mode, place, mask, fill opacity and effects the comp \
               already holds (comp_update records all of them). A layer the comp did not \
               know yet is added the way it looks now. One undo step.",
        params: &[Param::req(
            "comp",
            Ty::Int {
                min: 0,
                max: 100000,
            },
            "Comp id from comp_list.",
        )],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: comp_update_visibility,
    },
    Spec {
        name: "channel_show",
        group: Group::View,
        summary: "Show an extra channel over the canvas as a coloured film, or hide it.",
        help: "The film is semi-transparent: red for an ordinary channel, the ink colour and \
               solidity for a spot channel. Leave channel out to hide the film. It only \
               changes what the person sees, not the document.",
        params: &[Param::opt(
            "channel",
            Ty::Int {
                min: 0,
                max: 100000,
            },
            "Channel id from channel_list. Leave out to show no channel.",
        )],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: channel_show,
    },
];

fn channel_show(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.int("channel").map(|i| i as u32);
    if let Some(i) = id
        && !ui.doc.channels().iter().any(|c| c.id == i)
    {
        return Err(ApiError::new(format!(
            "no channel {i}; channel_list shows them"
        )));
    }
    ui.show_channel(id);
    Ok(Out::json(json!({"ok": true, "shown": id})))
}

fn quick_mask_options(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    if let Some(p) = a.flag("protected") {
        ui.quick_protect = p;
    }
    if let Some(f) = a.flag("fill_loops") {
        ui.quick_loop_fill = f;
    }
    Ok(Out::json(json!({
        "ok": true,
        "protected": ui.quick_protect,
        "fill_loops": ui.quick_loop_fill,
        "quick_mask": ui.in_quick_mask(),
    })))
}

fn comp_update_visibility(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.int("comp").unwrap_or(0) as u32;
    if !ui.doc.comps().iter().any(|c| c.id == id) {
        return Err(ApiError::new(format!("no comp {id}; comp_list shows them")));
    }
    ui.api_run(|ui| ui.update_comp_visibility(id))?;
    Ok(Out::ok("visibility recorded"))
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use crate::api::host::test_link;
    use crate::app::Ui;

    fn ui() -> Ui {
        let mut ui = Ui::demo();
        test_link(&mut ui);
        ui
    }

    fn call(ui: &mut Ui, name: &str, args: Value) -> Result<Value, String> {
        ui.api_dispatch(name, args)
            .map(|o| o.value)
            .map_err(|e| e.0)
    }

    #[test]
    fn quick_mask_options_switch_the_overlay_and_the_new_keys_work() {
        use crate::keymap::Action;
        let mut ui = ui();
        let r = call(&mut ui, "quick_mask_options", json!({"protected": true})).unwrap();
        assert_eq!(r["protected"], true);
        assert!(ui.quick_protect);
        call(&mut ui, "quick_mask_options", json!({"protected": false})).unwrap();
        assert!(!ui.quick_protect);
        // Q toggles quick mask, Ctrl+E merges down, Ctrl+Alt+Shift+E stamps.
        assert!(ui.keymap.get(Action::QuickMask).is_some());
        ui.run_action(Action::QuickMask);
        assert!(ui.in_quick_mask());
        ui.run_action(Action::QuickMask);
        assert!(!ui.in_quick_mask());
        let n = ui.doc.walk().len();
        ui.run_action(Action::StampVisible);
        assert_eq!(ui.doc.walk().len(), n + 1);
        // The stamp sits on top of the demo's adjustment layers, which Merge Down refuses.
        ui.run_action(Action::MergeDown);
        assert!(ui.doc.walk().len() <= n + 1);
    }

    #[test]
    fn a_channel_can_be_shown_over_the_canvas() {
        let mut ui = ui();
        ui.exec(nvp_core::SetSelection::new(
            "sel",
            Some(nvp_core::TiledMask::rect(300, 300, 10, 10, 60, 60)),
        ));
        let (w, h) = ui.doc.canvas_size();
        assert!(w > 0 && h > 0);
        let id = call(
            &mut ui,
            "channel_add",
            json!({"from": "selection", "name": "S"}),
        )
        .unwrap()["channel"]
            .as_u64()
            .unwrap();
        call(&mut ui, "channel_show", json!({"channel": id})).unwrap();
        assert_eq!(ui.channels_ui.shown, Some(id as u32));
        assert!(call(&mut ui, "channel_show", json!({"channel": 9999})).is_err());
        call(&mut ui, "channel_show", json!({})).unwrap();
        assert_eq!(ui.channels_ui.shown, None);
    }

    #[test]
    fn comps_remember_mask_fill_and_effects_and_update_visibility_alone() {
        let mut ui = ui();
        let id = ui.doc.roots()[0];
        ui.select_only(id);
        // A mask to switch, a fill opacity and an effect to remember.
        let (w, h) = ui.doc.canvas_size();
        ui.exec(nvp_core::SetMask::new(
            "Add mask",
            id,
            Some(nvp_core::LayerMask::reveal_all(w, h)),
        ));
        let fx = nvp_core::LayerEffects {
            outer_glow: Some(nvp_core::OuterGlow::standard()),
            ..Default::default()
        };
        ui.exec(nvp_core::SetEffects::new(id, Some(fx)));
        ui.exec(nvp_core::SetFillOpacity::new(id, 0.4));
        let comp = call(&mut ui, "comp_add", json!({"name": "A"})).unwrap()["comp"]
            .as_u64()
            .unwrap();
        // Change all three, then show the comp: they come back as one undo step.
        ui.exec(nvp_core::SetMaskEnabled::new(id, false));
        ui.exec(nvp_core::SetEffects::new(id, None));
        ui.exec(nvp_core::SetFillOpacity::new(id, 1.0));
        let steps = ui.history.len();
        let r = call(&mut ui, "comp_apply", json!({"comp": comp})).unwrap();
        assert_eq!(r["changed_layers"], 1);
        assert_eq!(ui.history.len(), steps + 1);
        let l = ui.doc.layer(id).unwrap();
        assert!(l.mask_enabled);
        assert_eq!(l.fill_opacity, 0.4);
        assert_eq!(l.effects, Some(fx));
        // Update visibility only: hiding a layer is recorded, the effects of the comp stay.
        ui.exec(nvp_core::SetEffects::new(id, None));
        ui.exec(nvp_core::SetVisible::new(id, false));
        call(&mut ui, "comp_update_visibility", json!({"comp": comp})).unwrap();
        let c = ui
            .doc
            .comps()
            .iter()
            .find(|c| u64::from(c.id) == comp)
            .unwrap();
        let cl = c.layers.iter().find(|l| l.id == id).unwrap();
        assert!(!cl.visible);
        assert_eq!(
            cl.extras.unwrap().effects,
            Some(fx),
            "effects were not re-recorded"
        );
        assert!(call(&mut ui, "comp_update_visibility", json!({"comp": 999})).is_err());
    }
}
