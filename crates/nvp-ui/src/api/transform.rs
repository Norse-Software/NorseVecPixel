//! Free Transform for agents: `transform_free` (scale, skew, turn about a pivot, then move, on
//! layers or the selection outline, one undo step; also Distort, Perspective and Warp with
//! corners, presets or a grid) and `transform_again` (repeat the last affine one).

use nvp_core::Resampler;
use serde_json::{Value, json};

use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;
use crate::freexf::{FreeSpec, XfMesh, XfMode, XfTarget};

const ANCHORS: &[&str] = &[
    "top_left",
    "top",
    "top_right",
    "left",
    "centre",
    "right",
    "bottom_left",
    "bottom",
    "bottom_right",
];
const INTERP: &[&str] = &["auto", "nearest", "bilinear", "bicubic", "lanczos"];
const MODES: &[&str] = &["free", "distort", "perspective", "warp"];
const PRESETS: &[&str] = &[
    "custom",
    "arc",
    "arc_lower",
    "arc_upper",
    "arch",
    "bulge",
    "shell_lower",
    "shell_upper",
    "flag",
    "wave",
    "fish",
    "rise",
    "fisheye",
    "inflate",
    "squeeze",
    "twist",
];

const fn num(name: &'static str, min: f64, max: f64, doc: &'static str) -> Param {
    Param::opt(name, Ty::Num { min, max }, doc)
}

pub static SPECS: &[Spec] = &[
    Spec {
        name: "transform_free",
        group: Group::Edit,
        summary: "Free Transform: scale, skew, turn and move layers or the selection outline.",
        help: "Works like Ctrl+T followed by Enter. The target's box (one layer: its own content \
               box, also when it is already turned; several layers: the box around them on the \
               canvas; selection: the outline's box) is scaled by scale_x/scale_y, slanted by \
               skew_x/skew_y, turned clockwise by rotate, all about the pivot, and then moved by \
               move_x/move_y. The pivot is pivot_x/pivot_y (canvas pixels) when given, else the \
               reference point anchor of the box (default centre). Shapes stay sharp (the \
               transform is baked into their paths); other layers keep the transform, unless \
               resample is true: then plain pixel layers are resampled with interpolation. A \
               selected group is transformed as a whole. One undo step; repeat it with \
               transform_again. MODES: after those numbers, mode distort or perspective sends \
               the box's corners to `corners` (8 numbers: x, y of top-left, top-right, \
               bottom-right, bottom-left on the canvas; they must make a convex shape), mode \
               warp bends it with a preset (preset, bend, h_distort, v_distort, all percent) or \
               a grid (`mesh`, mesh_cols x mesh_rows points on the canvas, row-major). Pixel \
               layers and smart objects get a non-destructive warp (warp_apply bakes it), \
               shapes are bent and stay sharp, text layers are converted to shapes first (same \
               undo step), the selection outline is bent. A group is bent child by child (not \
               with a mask, live mode or an already warped child); a pixel layer's mask bends \
               with it. Picture frames, tables, fill layers and shapes or text with a mask are \
               refused in these modes. transform_again only \
               repeats free (affine) transforms.",
        params: &[
            Param::opt(
                "target",
                Ty::Enum(&["layers", "selection"]),
                "What to transform. Default layers (the selected ones, or those in `layers`).",
            ),
            Param::opt(
                "layers",
                Ty::Layers,
                "The layers to transform together. Default the selected layers.",
            ),
            num(
                "move_x",
                -1.0e6,
                1.0e6,
                "Canvas pixels to move right after the rest.",
            ),
            num(
                "move_y",
                -1.0e6,
                1.0e6,
                "Canvas pixels to move down after the rest.",
            ),
            num(
                "scale_x",
                -1000.0,
                1000.0,
                "Horizontal factor (1 = unchanged, negative mirrors).",
            ),
            num(
                "scale_y",
                -1000.0,
                1000.0,
                "Vertical factor. Default scale_x.",
            ),
            num(
                "rotate",
                -3600.0,
                3600.0,
                "Degrees clockwise about the pivot.",
            ),
            num(
                "skew_x",
                -85.0,
                85.0,
                "Horizontal slant in degrees (positive moves the bottom to the right).",
            ),
            num(
                "skew_y",
                -85.0,
                85.0,
                "Vertical slant in degrees (positive moves the right side down).",
            ),
            num(
                "pivot_x",
                -1.0e6,
                1.0e6,
                "Pivot on the canvas (with pivot_y).",
            ),
            num(
                "pivot_y",
                -1.0e6,
                1.0e6,
                "Pivot on the canvas (with pivot_x).",
            ),
            Param::opt(
                "anchor",
                Ty::Enum(ANCHORS),
                "Reference point of the box used as the pivot when no pivot_x/pivot_y is given. \
                 Default centre.",
            ),
            Param::opt(
                "interpolation",
                Ty::Enum(INTERP),
                "Resampling for resample. Default the Preferences choice.",
            ),
            Param::opt(
                "resample",
                Ty::Bool,
                "Bake plain pixel layers into new pixels now. Default false.",
            ),
            Param::opt(
                "mode",
                Ty::Enum(MODES),
                "free (default), distort, perspective or warp (see help).",
            ),
            Param::opt(
                "corners",
                Ty::Numbers,
                "distort/perspective: 8 canvas numbers x, y of the top-left, top-right, \
                 bottom-right and bottom-left corner. Default the frame as it is.",
            ),
            Param::opt(
                "preset",
                Ty::Enum(PRESETS),
                "warp: the preset (custom = a flat grid, or `mesh`). Default custom.",
            ),
            num(
                "bend",
                -100.0,
                100.0,
                "warp: how strongly the preset bends, percent. Default 50.",
            ),
            num(
                "h_distort",
                -100.0,
                100.0,
                "warp: horizontal distortion, percent (positive = right side taller).",
            ),
            num(
                "v_distort",
                -100.0,
                100.0,
                "warp: vertical distortion, percent (positive = bottom wider).",
            ),
            Param::opt(
                "mesh",
                Ty::Numbers,
                "warp: the grid's points on the canvas, x, y pairs, row-major \
                 (mesh_cols x mesh_rows of them).",
            ),
            Param::opt(
                "mesh_cols",
                Ty::Int { min: 2, max: 8 },
                "warp: points per row of `mesh`. Default 4.",
            ),
            Param::opt(
                "mesh_rows",
                Ty::Int { min: 2, max: 8 },
                "warp: points per column of `mesh`. Default 4.",
            ),
            Param::opt(
                "open",
                Ty::Bool,
                "Leave the Free Transform running instead of committing it: the frame or warp \
                 grid stays on the canvas with a live preview, for a person to finish (Enter) \
                 or cancel (Esc). Nothing is recorded until then; the next command that \
                 changes the document commits it. Default false.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: transform_free,
    },
    Spec {
        name: "transform_again",
        group: Group::Edit,
        summary: "Repeat the last Free Transform on what is selected now.",
        help: "Like Ctrl+Shift+T: the last committed Free Transform (by hand or transform_free) \
               is applied again about the same place of the new box: on the selection outline \
               when the last one was the selection, else on the selected layers. Fails when \
               nothing was transformed yet in this session of the program. One undo step.",
        params: &[],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: transform_again,
    },
];

fn result(ui: &mut Ui, selection: bool) -> Out {
    if selection {
        let sel = match ui.doc.selection().and_then(|s| s.bounds()) {
            Some((x0, y0, x1, y1)) => json!([x0, y0, x1 - x0, y1 - y0]),
            None => Value::Null,
        };
        return Out::json(json!({"ok": true, "selection": sel}));
    }
    let layers: Vec<Value> = ui
        .movable_selection()
        .into_iter()
        .map(|id| {
            let b = ui
                .canvas_bounds(id)
                .map(|b| json!([b.x0, b.y0, b.x1 - b.x0, b.y1 - b.y0]));
            json!({"layer": id.0, "bounds": b})
        })
        .collect();
    Out::json(json!({"ok": true, "layers": layers}))
}

fn transform_free(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let selection = a.text("target") == Some("selection");
    let target = if selection {
        XfTarget::Selection
    } else if a.has("layers") {
        let ids = a.layers(ui, "layers")?;
        if ids.is_empty() {
            return Err(ApiError::new("layers is empty"));
        }
        ui.select_layers(&ids, false);
        XfTarget::Layers(ids)
    } else {
        XfTarget::Layers(ui.movable_selection())
    };
    let n = |name: &str| a.num(name).map(|v| v as f32);
    let sx = n("scale_x").unwrap_or(1.0);
    let sy = n("scale_y").unwrap_or(sx);
    if sx.abs() < 1e-4 || sy.abs() < 1e-4 {
        return Err(ApiError::new("scale_x and scale_y must not be 0"));
    }
    let pivot = match (n("pivot_x"), n("pivot_y")) {
        (Some(x), Some(y)) => Some((x, y)),
        (None, None) => None,
        _ => return Err(ApiError::new("give both pivot_x and pivot_y, or neither")),
    };
    let anchor = a
        .text("anchor")
        .and_then(|t| ANCHORS.iter().position(|&s| s == t))
        .map_or((0, 0), |i| ((i % 3) as i8 - 1, (i / 3) as i8 - 1));
    let mode = a
        .text("mode")
        .and_then(XfMode::from_code)
        .unwrap_or(XfMode::Free);
    let corners = match a.numbers("corners") {
        None => None,
        Some(v) if v.len() == 8 => {
            let p = |i: usize| (v[2 * i] as f32, v[2 * i + 1] as f32);
            Some([p(0), p(1), p(2), p(3)])
        }
        Some(_) => return Err(ApiError::new("corners needs exactly 8 numbers")),
    };
    if corners.is_some() && !mode.is_quad() {
        return Err(ApiError::new("corners needs mode distort or perspective"));
    }
    let has_warp = ["preset", "bend", "h_distort", "v_distort", "mesh"]
        .iter()
        .any(|k| a.has(k));
    if has_warp && mode != XfMode::Warp {
        return Err(ApiError::new(
            "preset, bend, h_distort, v_distort and mesh need mode warp",
        ));
    }
    let warp = (mode == XfMode::Warp && !a.has("mesh")).then(|| {
        let pct = |k: &str, d: f32| n(k).map_or(d, |v| v / 100.0);
        nvp_core::WarpSpec {
            preset: a
                .text("preset")
                .and_then(nvp_core::WarpPreset::from_code)
                .unwrap_or_default(),
            bend: pct("bend", 0.5),
            h: pct("h_distort", 0.0),
            v: pct("v_distort", 0.0),
        }
    });
    let mesh = match a.numbers("mesh") {
        None => None,
        Some(v) => {
            let cols = a.int("mesh_cols").unwrap_or(4) as u32;
            let rows = a.int("mesh_rows").unwrap_or(4) as u32;
            if v.len() != (2 * cols * rows) as usize {
                return Err(ApiError::new(format!(
                    "mesh needs {} numbers ({cols} x {rows} points)",
                    2 * cols * rows
                )));
            }
            Some(XfMesh {
                cols,
                rows,
                points: v.chunks(2).map(|c| (c[0] as f32, c[1] as f32)).collect(),
            })
        }
    };
    let spec = FreeSpec {
        mode,
        corners,
        warp,
        mesh,
        dx: n("move_x").unwrap_or(0.0),
        dy: n("move_y").unwrap_or(0.0),
        sx,
        sy,
        rot: n("rotate").unwrap_or(0.0),
        skew_x: n("skew_x").unwrap_or(0.0),
        skew_y: n("skew_y").unwrap_or(0.0),
        pivot,
        anchor,
        interp: a.text("interpolation").and_then(Resampler::from_code),
        resample: a.flag("resample").unwrap_or(false),
    };
    if a.flag("open").unwrap_or(false) {
        ui.settle();
        ui.free_transform_open(Some(target), spec)
            .map_err(ApiError::new)?;
        let mut out = result(ui, selection);
        out.value["open"] = json!(true);
        return Ok(out);
    }
    let mut outcome = Ok(());
    ui.api_run(|ui| outcome = ui.free_transform_by(Some(target), spec))?;
    outcome.map_err(ApiError::new)?;
    Ok(result(ui, selection))
}

fn transform_again(ui: &mut Ui, _a: &Args) -> Result<Out, ApiError> {
    let selection = ui.last_xf.is_some_and(|l| l.selection);
    let mut outcome = Ok(());
    ui.api_run(|ui| outcome = ui.transform_again())?;
    outcome.map_err(ApiError::new)?;
    Ok(result(ui, selection))
}

#[cfg(test)]
mod tests {
    use nvp_core::{SetSelection, TiledMask};
    use serde_json::{Value, json};

    use crate::app::Ui;

    fn call(ui: &mut Ui, name: &str, args: Value) -> Result<Value, String> {
        ui.api_dispatch_wait(name, args)
            .map(|o| o.value)
            .map_err(|e| e.0)
    }

    fn agent() -> Ui {
        let mut ui = Ui::demo();
        crate::api::host::test_link(&mut ui);
        ui
    }

    #[test]
    fn transform_free_can_stay_open_and_the_next_edit_commits_it() {
        let mut ui = agent();
        ui.add_shape("box", vec![nvp_vector::rectangle(10.0, 10.0, 50.0, 30.0)]);
        let id = ui.selected.unwrap();
        let steps = ui.history.len();
        let v = call(
            &mut ui,
            "transform_free",
            json!({"layers": [id.0], "mode": "warp", "preset": "flag", "open": true}),
        )
        .unwrap();
        assert_eq!(v["open"], true);
        assert!(ui.free_xf.is_some(), "the session stays open");
        assert_eq!(ui.history.len(), steps, "nothing recorded yet");
        // Looking does not finish it; an edit does, as one step, before its own.
        call(&mut ui, "doc_describe", json!({})).unwrap();
        assert!(ui.free_xf.is_some());
        call(
            &mut ui,
            "layer_rename",
            json!({"layer": id.0, "name": "flag"}),
        )
        .unwrap();
        assert!(ui.free_xf.is_none());
        assert_eq!(ui.history.len(), steps + 2);
    }

    #[test]
    fn transform_free_scales_layers_about_a_pivot_as_one_step() {
        let mut ui = agent();
        ui.add_shape("box", vec![nvp_vector::rectangle(10.0, 10.0, 50.0, 30.0)]);
        let id = ui.selected.unwrap();
        let steps = ui.history.len();
        let v = call(
            &mut ui,
            "transform_free",
            json!({"layers": [id.0], "scale_x": 2, "anchor": "top_left", "skew_x": 10}),
        )
        .unwrap();
        assert_eq!(v["ok"], true);
        assert_eq!(ui.history.len(), steps + 1);
        assert!(ui.doc.vector(id).is_some(), "stays a shape");
        let b = ui.canvas_bounds(id).unwrap();
        assert!(
            (b.x0 - 10.0).abs() < 1.0 && (b.y0 - 10.0).abs() < 1.0,
            "{b:?}"
        );
        // 80 wide plus the slant of 40 px of height by 10 degrees (about 7 px).
        assert!((b.x1 - b.x0 - 87.0).abs() < 2.0, "{b:?}");
        // Repeat: twice as wide again about the same corner.
        call(&mut ui, "transform_again", json!({})).unwrap();
        assert_eq!(ui.history.len(), steps + 2);
        let b2 = ui.canvas_bounds(id).unwrap();
        assert!(b2.x1 - b2.x0 > 150.0, "{b2:?}");
        // Errors are explained.
        assert!(call(&mut ui, "transform_free", json!({"pivot_x": 3})).is_err());
        assert!(call(&mut ui, "transform_free", json!({"scale_x": 0})).is_err());
    }

    #[test]
    fn transform_free_distorts_warps_and_puts_pixels_in_perspective() {
        let mut ui = agent();
        // A shape: distorted by corners, stays a shape.
        ui.add_shape("box", vec![nvp_vector::rectangle(10.0, 10.0, 50.0, 30.0)]);
        let shape = ui.selected.unwrap();
        let steps = ui.history.len();
        call(
            &mut ui,
            "transform_free",
            json!({"layers": [shape.0], "mode": "distort",
                   "corners": [10, 10, 50, 10, 70, 50, 10, 30]}),
        )
        .unwrap();
        assert_eq!(ui.history.len(), steps + 1);
        assert!(ui.doc.vector(shape).is_some());
        let b = ui.canvas_bounds(shape).unwrap();
        assert!(
            (b.x1 - 70.0).abs() < 1.5 && (b.y1 - 50.0).abs() < 1.5,
            "{b:?}"
        );
        // A pixel layer: a perspective warp, not baked.
        ui.add_layer(nvp_core::LayerKind::Pixel);
        let px = ui.selected.unwrap();
        ui.doc
            .pixels_mut(px)
            .unwrap()
            .fill_rect(20, 20, 40, 40, [0, 0, 255, 255]);
        call(
            &mut ui,
            "transform_free",
            json!({"layers": [px.0], "mode": "perspective",
                   "corners": [20, 20, 60, 20, 70, 60, 10, 60]}),
        )
        .unwrap();
        assert!(matches!(
            ui.doc.warp(px).map(|w| &w.kind),
            Some(nvp_core::WarpKind::Perspective { .. })
        ));
        // Warp with a preset on another pixel layer.
        ui.add_layer(nvp_core::LayerKind::Pixel);
        let px2 = ui.selected.unwrap();
        ui.doc
            .pixels_mut(px2)
            .unwrap()
            .fill_rect(100, 20, 40, 40, [0, 255, 0, 255]);
        call(
            &mut ui,
            "transform_free",
            json!({"layers": [px2.0], "mode": "warp", "preset": "flag", "bend": 60}),
        )
        .unwrap();
        assert!(matches!(
            ui.doc.warp(px2).map(|w| &w.kind),
            Some(nvp_core::WarpKind::Mesh {
                cols: 4,
                rows: 4,
                ..
            })
        ));
        // Mistakes are explained.
        assert!(call(&mut ui, "transform_free", json!({"corners": [1, 2, 3]})).is_err());
        assert!(
            call(
                &mut ui,
                "transform_free",
                json!({"mode": "distort", "corners": [0, 0, 10, 0, 0, 10, 10, 10]})
            )
            .is_err(),
            "a folded quad"
        );
        assert!(call(&mut ui, "transform_free", json!({"preset": "arc"})).is_err());
    }

    #[test]
    fn transform_free_moves_the_selection_outline() {
        let mut ui = agent();
        let (w, h) = ui.doc.canvas_size();
        ui.exec(SetSelection::new(
            "t",
            Some(TiledMask::rect(w, h, 20, 20, 60, 60)),
        ));
        let v = call(
            &mut ui,
            "transform_free",
            json!({"target": "selection", "move_x": 5, "move_y": -3}),
        )
        .unwrap();
        assert_eq!(v["selection"], json!([25, 17, 40, 40]));
        let v = call(&mut ui, "transform_again", json!({})).unwrap();
        assert_eq!(v["selection"], json!([30, 14, 40, 40]));
        ui.deselect();
        assert!(call(&mut ui, "transform_free", json!({"target": "selection"})).is_err());
    }
}
