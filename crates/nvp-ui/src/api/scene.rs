//! Scene-referred colour of 32-bit float documents (`nvp_core::scene`): the working space and
//! the view transform. The colour transform live filter goes through `filter_add` (kind
//! `colour_transform`), the input space of float files through `file_open` / `file_place`
//! (`input_space`) and the output transform of pictures through `file_export`
//! (`output_transform`).

use nvp_core::{ViewTransform, WorkingSpace};
use serde_json::json;

use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;

const SPACES: &[&str] = &["srgb_linear", "acescg", "rec2020_linear"];
const VIEWS: &[&str] = &["standard", "filmic", "rec709", "pq"];

pub static SPECS: &[Spec] = &[
    Spec {
        name: "doc_set_working_space",
        group: Group::Edit,
        summary: "Set the linear working space of a 32-bit float document.",
        help: "The working space says which primaries the document's linear values have: \
               srgb_linear (sRGB / Rec. 709, the default), acescg (AP1 primaries, ACES white) \
               or rec2020_linear. With convert: true every float pixel layer is converted so \
               the colours stay the same; with convert: false (default) the numbers stay and \
               are read as the new space (for a picture that was in that space all along). One \
               undo step. 8-bit and 16-bit documents are refused (their values are display \
               colours).",
        params: &[
            Param::req("space", Ty::Enum(SPACES), "The new working space."),
            Param::opt(
                "convert",
                Ty::Bool,
                "Convert the pixels to keep the colours (default false: keep the numbers).",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: doc_set_working_space,
    },
    Spec {
        name: "view_transform_set",
        group: Group::View,
        summary: "Set the view transform of a 32-bit float document (screen and picture exports).",
        help: "standard = the sRGB curve (values above white clip), filmic = a soft curve over \
               16.5 stops (mid grey 0.18 stays mid grey, highlights roll off), rec709 = the \
               BT.1886 monitor curve (gamma 2.4), pq = Rec. 2020 with the ST 2084 curve (the \
               screen shows an HDR10 preview clipped at 1000 nits and scaled into the SDR \
               range; pictures exported through it hold the HDR10 signal). exposure is in \
               stops (-10..10), gamma raises the display values to 1/gamma (0.2..5). Like the \
               zoom this is no undo step and does not change the picture; it is saved with \
               the document and used by file_export (output_transform: view) and video \
               export. Omitted settings keep their value.",
        params: &[
            Param::opt("transform", Ty::Enum(VIEWS), "The view transform."),
            Param::opt(
                "exposure",
                Ty::Num {
                    min: -10.0,
                    max: 10.0,
                },
                "Stops applied before the transform.",
            ),
            Param::opt(
                "gamma",
                Ty::Num { min: 0.2, max: 5.0 },
                "Display gamma applied after the transform (1 = none).",
            ),
        ],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: view_transform_set,
    },
    Spec {
        name: "view_transform_get",
        group: Group::Read,
        summary: "The working space and view transform of the open document.",
        help: "Answers float (whether the document is 32-bit, the only depth they apply to), \
               working, transform, exposure, gamma and matrix (working values -> the linear \
               values of the view's display primaries, three rows).",
        params: &[],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: view_transform_get,
    },
];

fn doc_set_working_space(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let space = a
        .text("space")
        .and_then(WorkingSpace::from_code)
        .ok_or_else(|| ApiError::new("unknown working space"))?;
    let convert = a.flag("convert").unwrap_or(false);
    let mut result = Err(String::new());
    ui.api_run(|ui| result = ui.set_working_space(space, convert))?;
    let message = result.map_err(ApiError::new)?;
    Ok(Out::json(json!({
        "ok": true,
        "message": message,
        "working": ui.doc.colour().scene.working.code(),
    })))
}

fn view_transform_set(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    if !ui.doc.is_float() {
        return Err(ApiError::new(
            "view transforms are for 32-bit float documents: doc_set_depth bits 32 first",
        ));
    }
    let mut view = ui.doc.colour().scene.view;
    if let Some(t) = a.text("transform") {
        view.transform =
            ViewTransform::from_code(t).ok_or_else(|| ApiError::new("unknown transform"))?;
    }
    if let Some(e) = a.num("exposure") {
        view.exposure = e as f32;
    }
    if let Some(g) = a.num("gamma") {
        view.gamma = g as f32;
    }
    ui.set_view_settings(view);
    view_transform_get(ui, a)
}

fn view_transform_get(ui: &mut Ui, _a: &Args) -> Result<Out, ApiError> {
    let scene = ui.doc.colour().scene;
    let v = scene.view();
    Ok(Out::json(json!({
        "float": ui.doc.is_float(),
        "working": scene.working.code(),
        "transform": scene.view.transform.code(),
        "exposure": scene.view.exposure,
        "gamma": scene.view.gamma,
        "matrix": v.matrix,
    })))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::tests::{call, ui};
    use crate::app::Ui;

    fn float_ui() -> Ui {
        let mut ui = ui();
        call(&mut ui, "doc_new", json!({"width": 8, "height": 8})).unwrap();
        call(&mut ui, "doc_set_depth", json!({"bits": 32})).unwrap();
        assert!(ui.doc.is_float());
        let l = call(&mut ui, "layer_add_pixel", json!({"name": "p"})).unwrap();
        call(
            &mut ui,
            "paint_fill_rect",
            json!({"layer": l["layer"], "rect": [0, 0, 8, 8], "color": "#c08040"}),
        )
        .unwrap();
        ui
    }

    #[test]
    fn working_space_and_view_commands_work_by_name() {
        let mut ui = float_ui();
        let r = call(
            &mut ui,
            "doc_set_working_space",
            json!({"space": "acescg", "convert": true}),
        )
        .unwrap();
        assert_eq!(r["working"], "acescg");
        let steps = ui.history.len();
        let r = call(
            &mut ui,
            "view_transform_set",
            json!({"transform": "filmic", "exposure": -1.5, "gamma": 1.1}),
        )
        .unwrap();
        assert_eq!(r["transform"], "filmic");
        assert!((r["exposure"].as_f64().unwrap() + 1.5).abs() < 1e-6);
        assert_eq!(ui.history.len(), steps, "a view change is no undo step");
        let r = call(&mut ui, "view_transform_get", json!({})).unwrap();
        assert_eq!(r["working"], "acescg");
        assert_eq!(r["float"], true);
        assert!(r["matrix"].as_array().is_some_and(|m| m.len() == 3));
        // Undo takes the conversion back but keeps the view.
        ui.undo();
        let r = call(&mut ui, "view_transform_get", json!({})).unwrap();
        assert_eq!(r["working"], "srgb_linear");
        assert_eq!(r["transform"], "filmic");
        // Refusals with reasons.
        assert!(call(&mut ui, "doc_set_working_space", json!({"space": "xyz"})).is_err());
        let mut plain = super::super::tests::ui();
        call(&mut plain, "doc_new", json!({"width": 4, "height": 4})).unwrap();
        let e = call(
            &mut plain,
            "view_transform_set",
            json!({"transform": "filmic"}),
        )
        .unwrap_err();
        assert!(e.contains("32-bit"), "{e}");
        assert!(
            call(
                &mut plain,
                "doc_set_working_space",
                json!({"space": "acescg"})
            )
            .is_err()
        );
    }

    #[test]
    fn the_colour_transform_filter_and_the_output_transform_work_by_name() {
        let mut ui = float_ui();
        let r = call(
            &mut ui,
            "filter_add",
            json!({"filter": "colour_transform", "from_space": 0, "to_space": 1}),
        )
        .unwrap();
        assert!(!r["layer"].is_null(), "{r}");
        let dir = std::env::temp_dir().join(format!("nvp-scene-api-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        ui.settings.agents_dirs = vec![dir.clone()];
        call(
            &mut ui,
            "view_transform_set",
            json!({"transform": "filmic"}),
        )
        .unwrap();
        for (name, word) in [("view.png", "view"), ("none.png", "none")] {
            call(
                &mut ui,
                "file_export",
                json!({"path": dir.join(name).display().to_string(),
                       "output_transform": word, "bits": 8}),
            )
            .unwrap();
        }
        let a = std::fs::read(dir.join("view.png")).unwrap();
        let b = std::fs::read(dir.join("none.png")).unwrap();
        assert_ne!(a, b, "the filmic curve was used");
        std::fs::remove_dir_all(&dir).ok();
    }
}
