//! More ways to make and use a pixel selection: ellipse, lasso, magic wand, feather / grow /
//! shrink, and filling or clearing what is selected. (`select.rs` has the first four.)

use nvp_core::SelectOp;
use serde_json::json;

use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::{AdjustKind, Ui};

const MODES: &[&str] = &["replace", "add", "subtract", "intersect"];
const MODE_DOC: &str = "How it meets the present selection. Default replace.";

pub static SPECS: &[Spec] = &[
    Spec {
        name: "selection_ellipse",
        group: Group::Edit,
        summary: "Select an ellipse that fits a rectangle.",
        help: "The rectangle is in canvas pixels.",
        params: &[
            Param::req("rect", Ty::Rect, ""),
            Param::opt("mode", Ty::Enum(MODES), MODE_DOC),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: selection_ellipse,
    },
    Spec {
        name: "selection_lasso",
        group: Group::Edit,
        summary: "Select the area inside a polygon.",
        help: "points is a flat list x0, y0, x1, y1, ... in canvas pixels (3 to 1000 corners); \
               the polygon closes by itself.",
        params: &[
            Param::req(
                "points",
                Ty::Numbers,
                "Corners as x0, y0, x1, y1, ... in canvas pixels.",
            ),
            Param::opt("mode", Ty::Enum(MODES), MODE_DOC),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: selection_lasso,
    },
    Spec {
        name: "selection_wand",
        group: Group::Edit,
        summary: "Select pixels of a similar colour (the magic wand).",
        help: "Starts at x, y (canvas pixels) of the layer as it looks on the page. tolerance is the \
               biggest difference per channel, 0 to 255.",
        params: &[
            Param::req("layer", Ty::Layer, "The pixel layer to look at."),
            Param::req(
                "x",
                Ty::Int {
                    min: 0,
                    max: 200_000,
                },
                "Canvas x.",
            ),
            Param::req(
                "y",
                Ty::Int {
                    min: 0,
                    max: 200_000,
                },
                "Canvas y.",
            ),
            Param::opt("tolerance", Ty::Int { min: 0, max: 255 }, "Default 32."),
            Param::opt(
                "contiguous",
                Ty::Bool,
                "Only connected pixels (default true).",
            ),
            Param::opt("mode", Ty::Enum(MODES), MODE_DOC),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: selection_wand,
    },
    Spec {
        name: "selection_modify",
        group: Group::Edit,
        summary: "Feather, grow or shrink the pixel selection.",
        help: "amount is in pixels. Needs a selection.",
        params: &[
            Param::req(
                "how",
                Ty::Enum(&["feather", "grow", "shrink"]),
                "What to do to the edge.",
            ),
            Param::req("amount", Ty::Int { min: 1, max: 200 }, "Pixels."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: selection_modify,
    },
    Spec {
        name: "selection_fill",
        group: Group::Edit,
        summary: "Fill the selected area of a pixel layer with a colour, or clear it.",
        help: "Without a selection the whole layer is filled. clear: true removes the paint instead \
               (color is then not needed). The alpha of color is the opacity of the fill. Text and \
               shape layers must be rasterised first; the layer must not be locked.",
        params: &[
            Param::req("layer", Ty::Layer, "A pixel layer."),
            Param::opt("color", Ty::Color, "The fill colour (default black)."),
            Param::opt("clear", Ty::Bool, "Remove paint instead of adding it."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: selection_fill,
    },
];

fn mode(a: &Args) -> SelectOp {
    match a.text("mode") {
        Some("add") => SelectOp::Add,
        Some("subtract") => SelectOp::Subtract,
        Some("intersect") => SelectOp::Intersect,
        _ => SelectOp::Replace,
    }
}

fn selection_json(ui: &Ui) -> serde_json::Value {
    match ui.doc.selection().and_then(|s| s.bounds()) {
        Some((x0, y0, x1, y1)) => json!([x0, y0, x1 - x0, y1 - y0]),
        None => serde_json::Value::Null,
    }
}

fn done(ui: &mut Ui) -> Result<Out, ApiError> {
    Ok(Out::json(
        json!({"ok": true, "selection": selection_json(ui)}),
    ))
}

fn selection_ellipse(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let (w, h) = ui.doc.canvas_size();
    let [x, y, rw, rh] = a.rect("rect").unwrap_or([0.0; 4]);
    if rw <= 0.0 || rh <= 0.0 {
        return Err(ApiError::new(
            "the rectangle must have a width and a height",
        ));
    }
    let shape =
        nvp_core::TiledMask::ellipse(w, h, x as f32, y as f32, (x + rw) as f32, (y + rh) as f32);
    if shape.is_empty() {
        return Err(ApiError::new("the ellipse lies outside the canvas"));
    }
    let op = mode(a);
    ui.api_run(|ui| ui.commit_selection(shape, op, "Elliptical selection"))?;
    done(ui)
}

fn selection_lasso(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let nums = a.numbers("points").unwrap_or_default();
    if !nums.len().is_multiple_of(2) || nums.len() < 6 || nums.len() > 2000 {
        return Err(ApiError::new(
            "points needs x, y pairs: 3 to 1000 corners (6 to 2000 numbers)",
        ));
    }
    if nums.iter().any(|v| !v.is_finite() || v.abs() > 1e6) {
        return Err(ApiError::new("the coordinates must be ordinary numbers"));
    }
    let pts: Vec<(f32, f32)> = nums.chunks(2).map(|c| (c[0] as f32, c[1] as f32)).collect();
    let (w, h) = ui.doc.canvas_size();
    let shape = nvp_raster::lasso(w, h, &pts);
    if shape.is_empty() {
        return Err(ApiError::new("the polygon covers no pixel of the canvas"));
    }
    let op = mode(a);
    ui.api_run(|ui| ui.commit_selection(shape, op, "Lasso selection"))?;
    done(ui)
}

fn selection_wand(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let (w, h) = ui.doc.canvas_size();
    let x = a.int("x").unwrap_or(0) as u32;
    let y = a.int("y").unwrap_or(0) as u32;
    if x >= w || y >= h {
        return Err(ApiError::new("x, y lie outside the canvas"));
    }
    let (old_t, old_c) = (ui.wand_tolerance, ui.wand_contiguous);
    ui.wand_tolerance = a.int("tolerance").unwrap_or(32) as u8;
    ui.wand_contiguous = a.flag("contiguous").unwrap_or(true);
    let shape = ui.wand_at(id, x, y);
    ui.wand_tolerance = old_t;
    ui.wand_contiguous = old_c;
    let Some(shape) = shape else {
        return Err(ApiError::new(format!(
            "layer {} has no pixels (use a pixel layer)",
            id.0
        )));
    };
    if shape.is_empty() {
        return Err(ApiError::new("the wand found no pixels"));
    }
    let op = mode(a);
    ui.api_run(|ui| ui.commit_selection(shape, op, "Magic wand"))?;
    done(ui)
}

fn selection_modify(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let kind = match a.text("how") {
        Some("feather") => AdjustKind::Feather,
        Some("grow") => AdjustKind::Grow,
        _ => AdjustKind::Shrink,
    };
    let amount = a.int("amount").unwrap_or(1) as i32;
    ui.api_run(|ui| ui.adjust_selection(kind, amount))?;
    done(ui)
}

fn selection_fill(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let clear = a.flag("clear").unwrap_or(false);
    let c = a.color("color").unwrap_or([0, 0, 0, 255]);
    // The menu command works on the selected layer with the paint colour: borrow both.
    let (brush_c, brush_o) = (ui.brush.color, ui.brush.opacity);
    ui.brush.color = [c[0], c[1], c[2]];
    ui.brush.opacity = f32::from(c[3]) / 255.0;
    let result = with_selection(ui, &[id], |ui| {
        ui.api_run(|ui| {
            ui.fill_region(
                None,
                clear,
                if clear {
                    "Clear selection"
                } else {
                    "Fill selection"
                },
            )
        })
    });
    ui.brush.color = brush_c;
    ui.brush.opacity = brush_o;
    result?;
    Ok(Out::ok(if clear { "cleared" } else { "filled" }))
}

/// Runs `f` with exactly `ids` selected in the Layers panel (the menu commands act on the
/// selection), then puts the person's selection back.
pub(super) fn with_selection<R>(
    ui: &mut Ui,
    ids: &[nvp_core::LayerId],
    f: impl FnOnce(&mut Ui) -> R,
) -> R {
    let saved = (ui.selected, ui.extra_selected.clone(), ui.extra_for);
    ui.select_layers(ids, false);
    let r = f(ui);
    ui.selected = saved.0;
    ui.extra_selected = saved.1;
    ui.extra_for = saved.2;
    r
}
