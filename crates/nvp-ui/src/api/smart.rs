//! Smart objects: layers that hold an embedded picture or document and show it through their
//! transform without losing detail (see `nvp_core::smart`).

use serde_json::{Value, json};

use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;

const LAYER: Param = Param::req("layer", Ty::Layer, "The smart object layer.");
const PATH: Param = Param::req(
    "path",
    Ty::Str,
    "Absolute path of a picture (PNG, JPEG, WebP, TIFF, HDR, EXR, SVG) or a .nvp document, \
     inside an allowed folder.",
);

pub static SPECS: &[Spec] = &[
    Spec {
        name: "smart_describe",
        group: Group::Read,
        summary: "What a smart object holds: a picture or a document, its own size and depth.",
        help: "The size is the contents' own size in pixels; the layer's transform decides how \
               big it is shown. layer_describe on the layer shows the same under \"smart\".",
        params: &[LAYER],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: smart_describe,
    },
    Spec {
        name: "smart_convert",
        group: Group::Edit,
        summary: "Make some layers one smart object.",
        help: "One plain pixel layer becomes a picture smart object that keeps its place, \
               transform, opacity, blend mode and mask. Anything else (several layers, text, \
               shapes, groups) becomes an embedded document of the canvas's size holding copies \
               of the layers; the smart object takes the place of the topmost one. Scale it \
               afterwards with layer_transform: scaling down and up again loses nothing. Filters \
               added with filter_add on the selected smart object stay separate layers.",
        params: &[
            Param::req(
                "layers",
                Ty::Layers,
                "The layers to put into the smart object.",
            ),
            Param::opt("name", Ty::Str, "Name of the new layer."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: smart_convert,
    },
    Spec {
        name: "smart_place",
        group: Group::Files,
        summary: "Add a picture or .nvp file as a new smart object.",
        help: "Centred on the canvas and scaled down to fit when larger. A .nvp file is embedded \
               as a document with all its layers; a picture keeps its full bit depth.",
        params: &[PATH],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: smart_place,
    },
    Spec {
        name: "smart_replace",
        group: Group::Files,
        summary: "Replace the contents of a smart object with a picture or .nvp file.",
        help: "The layer keeps its transform, mask, effects and filters, so a smaller or larger \
               picture is shown at its own size through the same transform.",
        params: &[LAYER, PATH],
        needs_doc: true,
        changes_doc: true,
        destructive: true,
        handler: smart_replace,
    },
    Spec {
        name: "smart_export",
        group: Group::Files,
        summary: "Write the contents of a smart object to a file.",
        help: "A .nvp path gets the embedded document with its layers (a picture becomes a \
               one-layer document); a picture path (PNG, TIFF, JPEG, WebP, EXR) gets the \
               contents as one picture at their own size.",
        params: &[
            LAYER,
            Param::req(
                "path",
                Ty::Str,
                "Absolute path to write, inside an allowed folder.",
            ),
            Param::opt("overwrite", Ty::Bool, "Replace an existing file."),
        ],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: smart_export,
    },
    Spec {
        name: "smart_rasterise",
        group: Group::Edit,
        summary: "Turn a smart object into an ordinary pixel layer at the size it is shown.",
        help: "The layer's own transform is baked into the pixels when nothing stands in the way \
               (a warp, or a transformed group around it, keeps the transform on the layer).",
        params: &[LAYER],
        needs_doc: true,
        changes_doc: true,
        destructive: true,
        handler: smart_rasterise,
    },
];

/// What `layer_describe` and `smart_describe` say about a smart object.
pub(crate) fn describe(s: &nvp_core::SmartObject) -> Value {
    let (w, h) = s.native_size();
    let bits = match s.picture().depth() {
        nvp_core::Depth::U8 => 8,
        nvp_core::Depth::U16 => 16,
        nvp_core::Depth::F32 => 32,
    };
    let mut v = json!({
        "source": s.kind_name(),
        "name": s.name,
        "size": [w, h],
        "bits": bits,
        "levels": s.depth(),
    });
    if let Some(d) = s.document() {
        v["layers"] = json!(d.layer_slots().iter().flatten().count());
    }
    v
}

fn smart_layer(ui: &Ui, a: &Args) -> Result<nvp_core::LayerId, ApiError> {
    let id = a.layer(ui, "layer")?;
    if ui.doc.smart(id).is_none() {
        return Err(ApiError::new(format!(
            "layer {} is not a smart object (smart_convert makes one)",
            id.0
        )));
    }
    Ok(id)
}

fn smart_describe(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = smart_layer(ui, a)?;
    let s = ui
        .doc
        .smart(id)
        .ok_or_else(|| ApiError::new("not a smart object"))?;
    let mut v = describe(s);
    v["layer"] = json!(id.0);
    Ok(Out::json(v))
}

fn smart_convert(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let layers = a.layers(ui, "layers")?;
    let name = a.text("name").map(str::to_string);
    let mut made = None;
    ui.api_run(|ui| made = ui.convert_layers_to_smart(&layers, name.as_deref()))?;
    let id = made.ok_or_else(|| ApiError::new("the smart object was not made"))?;
    let s = ui
        .doc
        .smart(id)
        .ok_or_else(|| ApiError::new("the smart object was not made"))?;
    Ok(Out::json(json!({"layer": id.0, "smart": describe(s)})))
}

fn smart_place(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let path = super::files::check_path(ui, a.text("path").unwrap_or(""), true)?;
    let mut result = Err(String::new());
    ui.api_run(|ui| result = ui.place_smart_file(&path))?;
    let id = result.map_err(ApiError::new)?;
    let s = ui
        .doc
        .smart(id)
        .ok_or_else(|| ApiError::new("the smart object was not made"))?;
    Ok(Out::json(json!({"layer": id.0, "smart": describe(s)})))
}

fn smart_replace(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = smart_layer(ui, a)?;
    let path = super::files::check_path(ui, a.text("path").unwrap_or(""), true)?;
    let mut result = Err(String::new());
    ui.api_run(|ui| result = ui.replace_smart_contents(id, &path))?;
    let msg = result.map_err(ApiError::new)?;
    let s = ui
        .doc
        .smart(id)
        .ok_or_else(|| ApiError::new("not a smart object"))?;
    Ok(Out::json(
        json!({"ok": true, "message": msg, "smart": describe(s)}),
    ))
}

fn smart_export(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = smart_layer(ui, a)?;
    let path = super::files::check_path(ui, a.text("path").unwrap_or(""), false)?;
    if path.exists() && !a.flag("overwrite").unwrap_or(false) {
        return Err(ApiError::new(format!(
            "{} exists; pass overwrite: true to replace it",
            path.display()
        )));
    }
    let msg = ui.export_smart_contents(id, &path).map_err(ApiError::new)?;
    Ok(Out::json(json!({"ok": true, "message": msg})))
}

fn smart_rasterise(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = smart_layer(ui, a)?;
    if ui.doc.layer(id).is_some_and(|l| l.locked) {
        return Err(ApiError::new(format!(
            "layer {} is locked: unlock it first",
            id.0
        )));
    }
    ui.api_run(|ui| {
        ui.rasterise_smart_object(id);
    })?;
    if ui.doc.smart(id).is_some() {
        return Err(ApiError::new("the smart object could not be rasterised"));
    }
    Ok(Out::json(json!({"ok": true, "layer": id.0})))
}
