//! Quick Selection by name: the brush strokes of the Quick Selection tool given as points.

use nvp_core::SelectOp;
use nvp_raster::quickselect::Stroke;
use serde_json::json;

use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;

pub static SPECS: &[Spec] = &[Spec {
    name: "selection_quick",
    group: Group::Edit,
    summary: "Quick Selection: select the region a brush stroke asks for (graph cut on the \
              picture's colours), added to or taken from the selection.",
    help: "points is the path of the stroke as x, y pairs in canvas pixels (one pair = a \
           click); size is the brush diameter. The selection grows from the stroke to the edges \
           of the picture around it, as with the Quick Selection tool. add false takes the region \
           away from the selection instead. background is an optional second stroke (x, y \
           pairs) over what must not be selected. sample_all true (default) looks at the whole \
           picture, false at the selected layer alone. auto_enhance refines the edge against the \
           picture afterwards (Select and Mask with radius 2). One undo step.",
    params: &[
        Param::req(
            "points",
            Ty::Numbers,
            "The stroke: x, y pairs in canvas pixels.",
        ),
        Param::opt(
            "add",
            Ty::Bool,
            "true (default) adds to the selection, false subtracts.",
        ),
        Param::opt(
            "size",
            Ty::Num {
                min: 1.0,
                max: 1000.0,
            },
            "Brush diameter in canvas pixels. Default 30.",
        ),
        Param::opt(
            "background",
            Ty::Numbers,
            "A stroke over what must not be selected: x, y pairs.",
        ),
        Param::opt(
            "sample_all",
            Ty::Bool,
            "Look at the whole picture (true, default) or the selected layer alone.",
        ),
        Param::opt(
            "auto_enhance",
            Ty::Bool,
            "Refine the edge afterwards. Default false.",
        ),
    ],
    needs_doc: true,
    changes_doc: true,
    destructive: false,
    handler: selection_quick,
}];

fn pairs(a: &Args, name: &str) -> Result<Vec<(f32, f32)>, ApiError> {
    let v = a.numbers(name).unwrap_or_default();
    if !v.len().is_multiple_of(2) {
        return Err(ApiError::new(format!(
            "{name} must hold x, y pairs (an even count of numbers)"
        )));
    }
    Ok(v.chunks(2).map(|p| (p[0] as f32, p[1] as f32)).collect())
}

fn selection_quick(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let points = pairs(a, "points")?;
    if points.is_empty() {
        return Err(ApiError::new("points needs at least one x, y pair"));
    }
    let radius = (a.num("size").unwrap_or(30.0) as f32 / 2.0).max(0.5);
    let mut strokes = vec![Stroke {
        points,
        radius,
        foreground: true,
    }];
    let background = pairs(a, "background")?;
    if !background.is_empty() {
        strokes.push(Stroke {
            points: background,
            radius,
            foreground: false,
        });
    }
    let op = if a.flag("add").unwrap_or(true) {
        SelectOp::Add
    } else {
        SelectOp::Subtract
    };
    let sample_all = a.flag("sample_all").unwrap_or(true);
    let enhance = a.flag("auto_enhance").unwrap_or(false);
    let mut result = Ok(());
    ui.api_run(|ui| result = ui.quick_select(&strokes, op, sample_all, enhance))?;
    result.map_err(ApiError::new)?;
    let bounds = match ui.doc.selection().and_then(|s| s.bounds()) {
        Some((x0, y0, x1, y1)) => json!([x0, y0, x1 - x0, y1 - y0]),
        None => serde_json::Value::Null,
    };
    Ok(Out::json(json!({"ok": true, "selection": bounds})))
}

#[cfg(test)]
mod tests {
    use nvp_core::{Document, LayerKind};
    use serde_json::json;

    use super::super::tests::{call, ui};

    /// The API test program with a document holding a red disc on noise.
    fn ui_with_disc() -> crate::app::Ui {
        let mut doc = Document::new(120, 90, 72.0);
        let id = doc
            .add_layer(None, "Picture", LayerKind::Pixel)
            .expect("layer");
        let img = doc.pixels_mut(id).expect("pixels");
        let mut seed = 3u64;
        for y in 0..90u32 {
            for x in 0..120u32 {
                seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                let n = (seed >> 58) as u8;
                let inside = (x as f32 - 60.0).powi(2) + (y as f32 - 45.0).powi(2) <= 625.0;
                img.set_pixel(
                    x,
                    y,
                    if inside {
                        [30, 160, 60, 255]
                    } else {
                        [90 + n, 90 + n, 90 + n, 255]
                    },
                );
            }
        }
        let mut ui = ui();
        ui.replace_document(doc, None);
        ui.selected = Some(id);
        ui
    }

    #[test]
    fn selection_quick_adds_and_subtracts_in_one_step_each() {
        let mut ui = ui_with_disc();
        let steps = ui.history.labels().count();
        let r = call(
            &mut ui,
            "selection_quick",
            json!({"points": [55, 45, 65, 45], "size": 8}),
        )
        .unwrap();
        let b = r["selection"].as_array().unwrap();
        let (x, w) = (b[0].as_u64().unwrap(), b[2].as_u64().unwrap());
        assert!((33..=37).contains(&x) && (48..=54).contains(&w), "{r}");
        assert_eq!(ui.history.labels().count(), steps + 1, "one undo step");
        assert_eq!(ui.doc.selection().unwrap().get(60, 45), 255);
        assert_eq!(ui.doc.selection().unwrap().get(3, 3), 0);
        call(
            &mut ui,
            "selection_quick",
            json!({"points": [60, 45], "size": 6, "add": false, "auto_enhance": true}),
        )
        .unwrap();
        assert!(ui.doc.selection().is_none_or(|s| s.get(60, 45) == 0));
        assert_eq!(ui.history.labels().count(), steps + 2);
    }

    #[test]
    fn selection_quick_refuses_bad_points_with_a_reason() {
        let mut ui = ui_with_disc();
        let e = call(&mut ui, "selection_quick", json!({"points": [1, 2, 3]})).unwrap_err();
        assert!(e.contains("pairs"), "{e}");
        let e = call(&mut ui, "selection_quick", json!({"points": []})).unwrap_err();
        assert!(e.contains("at least one"), "{e}");
        let e = call(
            &mut ui,
            "selection_quick",
            json!({"points": [-500, -500], "background": [10, 10]}),
        )
        .unwrap_err();
        assert!(e.contains("Nothing to select"), "{e}");
        assert!(ui.doc.selection().is_none());
    }
}
