//! Commands on the pixel selection (the marching ants), not the selection of layers.

use nvp_core::{SetSelection, TiledMask};
use serde_json::json;

use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;

const NONE: &[Param] = &[];

pub static SPECS: &[Spec] = &[
    Spec {
        name: "selection_all",
        group: Group::Edit,
        summary: "Select the whole canvas.",
        help: "",
        params: NONE,
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: selection_all,
    },
    Spec {
        name: "selection_none",
        group: Group::Edit,
        summary: "Remove the pixel selection.",
        help: "",
        params: NONE,
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: selection_none,
    },
    Spec {
        name: "selection_invert",
        group: Group::Edit,
        summary: "Invert the pixel selection.",
        help: "With nothing selected this selects everything.",
        params: NONE,
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: selection_invert,
    },
    Spec {
        name: "selection_rect",
        group: Group::Edit,
        summary: "Select a rectangle (replacing the selection).",
        help: "The rectangle is in canvas pixels and is cut to the canvas.",
        params: &[Param::req("rect", Ty::Rect, "")],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: selection_rect,
    },
];

fn bounds_json(ui: &Ui) -> serde_json::Value {
    match ui.doc.selection().and_then(|s| s.bounds()) {
        Some((x0, y0, x1, y1)) => json!([x0, y0, x1 - x0, y1 - y0]),
        None => serde_json::Value::Null,
    }
}

fn selection_all(ui: &mut Ui, _: &Args) -> Result<Out, ApiError> {
    let (w, h) = ui.doc.canvas_size();
    ui.api_apply(Box::new(SetSelection::new(
        "Select all",
        Some(TiledMask::all(w, h)),
    )))?;
    Ok(Out::json(json!({"ok": true, "selection": bounds_json(ui)})))
}

fn selection_none(ui: &mut Ui, _: &Args) -> Result<Out, ApiError> {
    if ui.doc.selection().is_some() {
        ui.api_apply(Box::new(SetSelection::new("Deselect", None)))?;
    }
    Ok(Out::ok("nothing is selected"))
}

fn selection_invert(ui: &mut Ui, _: &Args) -> Result<Out, ApiError> {
    let (w, h) = ui.doc.canvas_size();
    let mut mask = ui
        .doc
        .selection()
        .cloned()
        .unwrap_or_else(|| TiledMask::new(w, h));
    mask.invert();
    let result = (!mask.is_empty()).then_some(mask);
    ui.api_apply(Box::new(SetSelection::new("Invert selection", result)))?;
    Ok(Out::json(json!({"ok": true, "selection": bounds_json(ui)})))
}

fn selection_rect(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let (w, h) = ui.doc.canvas_size();
    let [x, y, rw, rh] = a.rect("rect").unwrap_or([0.0; 4]);
    let x0 = x.floor().clamp(0.0, f64::from(w)) as u32;
    let y0 = y.floor().clamp(0.0, f64::from(h)) as u32;
    let x1 = (x + rw).ceil().clamp(0.0, f64::from(w)) as u32;
    let y1 = (y + rh).ceil().clamp(0.0, f64::from(h)) as u32;
    if x1 <= x0 || y1 <= y0 {
        return Err(ApiError::new(
            "the rectangle is empty or outside the canvas",
        ));
    }
    ui.api_apply(Box::new(SetSelection::new(
        "Rectangular selection",
        Some(TiledMask::rect(w, h, x0, y0, x1, y1)),
    )))?;
    Ok(Out::json(json!({"ok": true, "selection": bounds_json(ui)})))
}
