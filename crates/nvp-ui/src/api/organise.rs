//! Organising layers: colour tags, finding, merging and layer comps.

use nvp_core::TAG_NAMES;
use serde_json::json;

use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;
use crate::mergeui::MergeKind;

const TAGS: &[&str] = &[
    "none", "red", "orange", "yellow", "green", "blue", "violet", "grey",
];
const COMP: Param = Param::req(
    "comp",
    Ty::Int {
        min: 0,
        max: 100000,
    },
    "Comp id from comp_list.",
);

pub static SPECS: &[Spec] = &[
    Spec {
        name: "layer_set_tag",
        group: Group::Edit,
        summary: "Give layers a colour tag (red, orange, yellow, green, blue, violet, grey) or none.",
        help: "Tags only help finding layers; they do not change the picture.",
        params: &[
            Param::req("layers", Ty::Layers, "The layers."),
            Param::req("tag", Ty::Enum(TAGS), "The tag."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: layer_set_tag,
    },
    Spec {
        name: "layer_set_link",
        group: Group::Edit,
        summary: "Give a layer a link for PDF export (a web address or page:N), or remove it.",
        help: "A click on the layer's area in an exported PDF opens the address (https://, \
               http://, mailto:) or goes to page N of the document (page:2). An empty link \
               removes it. PDF/X files leave links out (the standard allows none on the page).",
        params: &[
            Param::req("layer", Ty::Layer, "The layer."),
            Param::req(
                "link",
                Ty::Str,
                "https://..., http://..., mailto:... or page:N; empty = none.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: layer_set_link,
    },
    Spec {
        name: "layer_find",
        group: Group::Read,
        summary: "Find layers by part of the name and/or colour tag.",
        help: "Returns ids top to bottom with name, kind and tag. With no argument it lists \
               every layer.",
        params: &[
            Param::opt("name", Ty::Str, "Part of the name (case does not matter)."),
            Param::opt("tag", Ty::Enum(TAGS), "Only layers with this tag."),
        ],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: layer_find,
    },
    Spec {
        name: "layer_merge",
        group: Group::Edit,
        summary: "Merge layers into one pixel layer, or stamp what is visible into a new layer.",
        help: "how: down (the layer into the one below it), selected (the layers given, same \
               parent), visible (every visible top-level layer) or stamp (a new layer that \
               looks like everything visible; nothing is removed). Masks, styles and blend \
               modes are baked in. Text, shapes and fills lose their editability in the merged \
               layer. Returns the new layer.",
        params: &[
            Param::req(
                "how",
                Ty::Enum(&["down", "selected", "visible", "stamp"]),
                "What to merge.",
            ),
            Param::opt(
                "layers",
                Ty::Layers,
                "The layers for selected; for down the first one is the upper layer.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: true,
        handler: layer_merge,
    },
    Spec {
        name: "layer_frequency_separation",
        group: Group::Edit,
        summary: "Split a layer into a blurred low layer and a detail (high) layer that stack back into the original.",
        help: "Makes `<name> low` (a Gaussian blur of the layer's colour) and `<name> high` above it \
               (the detail as 0.5 + (layer - low) / 2, blend mode Linear Light) and hides the \
               original; stacked, the two look like it. One undo step. Works on what the layer \
               looks like on the page. Edit the low layer for colour and tone, the high layer for \
               texture. In an 8-bit document dark detail is quantised (max_error says by how \
               many of 255); convert to 16 bits first (doc_set_depth) for an exact result. \
               Semi-transparent pixels are not reproduced exactly (the two layers share the \
               alpha). Returns low, high and max_error.",
        params: &[
            Param::req("layer", Ty::Layer, "The pixel layer to separate."),
            Param::req(
                "radius",
                Ty::Num {
                    min: 0.5,
                    max: 100.0,
                },
                "Blur radius in pixels: details finer than this go to the high layer.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: layer_frequency_separation,
    },
    Spec {
        name: "comp_list",
        group: Group::Read,
        summary: "List the layer comps (named arrangements of the layers).",
        help: "",
        params: &[],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: comp_list,
    },
    Spec {
        name: "comp_add",
        group: Group::Edit,
        summary: "Record how the layers are now (shown, opacity, blend mode, place) as a comp.",
        help: "Returns the comp id.",
        params: &[Param::opt("name", Ty::Str, "Comp name.")],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: comp_add,
    },
    Spec {
        name: "comp_apply",
        group: Group::Edit,
        summary: "Show the layers the way a comp has them.",
        help: "One undo step. Layers made after the comp keep their state.",
        params: &[COMP],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: comp_apply,
    },
    Spec {
        name: "comp_update",
        group: Group::Edit,
        summary: "Record the layers as they are now into an existing comp.",
        help: "",
        params: &[COMP],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: comp_update,
    },
    Spec {
        name: "comp_delete",
        group: Group::Edit,
        summary: "Delete a comp (the layers are not touched).",
        help: "",
        params: &[COMP],
        needs_doc: true,
        changes_doc: true,
        destructive: true,
        handler: comp_delete,
    },
];

fn tag_number(name: &str) -> u8 {
    TAGS.iter().position(|t| *t == name).unwrap_or(0) as u8
}

fn layer_set_tag(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let ids = a.layers(ui, "layers")?;
    let tag = tag_number(a.text("tag").unwrap_or("none"));
    ui.api_run(|ui| ui.tag_layers(&ids, tag))?;
    Ok(Out::ok("tagged"))
}

fn layer_set_link(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let text = a.text("link").unwrap_or("").to_string();
    nvp_core::clean_link(&text).map_err(ApiError::new)?;
    let mut err = None;
    ui.api_run(|ui| err = ui.set_layer_link(id, &text).err())?;
    if let Some(e) = err {
        return Err(ApiError::new(e));
    }
    Ok(Out::json(
        json!({"ok": true, "layer": id.0, "link": ui.doc.link(id)}),
    ))
}

fn layer_find(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let tag = a.text("tag").map(tag_number);
    let found = ui.find_layers(a.text("name").unwrap_or(""), tag);
    let list: Vec<_> = found
        .iter()
        .filter_map(|&id| {
            let l = ui.doc.layer(id)?;
            Some(json!({
                "id": id.0, "name": l.name, "kind": crate::plugincmd::kind_word(ui, id, l.kind),
                "tag": (l.tag > 0).then(|| TAG_NAMES[usize::from(l.tag - 1) % TAG_NAMES.len()]),
            }))
        })
        .take(500)
        .collect();
    Ok(Out::json(json!({"count": found.len(), "layers": list})))
}

fn layer_merge(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let kind = match a.text("how").unwrap_or("") {
        "down" => MergeKind::Down,
        "selected" => MergeKind::Selected,
        "stamp" => MergeKind::StampVisible,
        _ => MergeKind::Visible,
    };
    if a.has("layers") {
        let ids = a.layers(ui, "layers")?;
        ui.select_layers(&ids, false);
        if kind == MergeKind::Down {
            ui.select_only(ids[0]);
        }
    } else if matches!(kind, MergeKind::Down | MergeKind::Selected) {
        return Err(ApiError::new("layers is needed for down and selected"));
    }
    ui.message = None;
    let mut made = None;
    ui.api_run(|ui| made = ui.merge_layers(kind))?;
    match made {
        Some(id) => Ok(Out::json(json!({"layer": id.0}))),
        None => Err(ApiError::new(
            ui.message
                .take()
                .unwrap_or_else(|| "nothing was merged".into()),
        )),
    }
}

fn layer_frequency_separation(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let radius = a.num("radius").unwrap_or(6.0) as f32;
    ui.select_only(id);
    let mut done = None;
    ui.api_run(|ui| done = Some(ui.frequency_separation(radius)))?;
    match done {
        Some(Ok(f)) => Ok(Out::json(json!({
            "low": f.low.0, "high": f.high.0, "max_error": f.max_error
        }))),
        Some(Err(e)) => Err(ApiError::new(e)),
        None => Err(ApiError::new("nothing was made")),
    }
}

fn known(ui: &Ui, a: &Args) -> Result<u32, ApiError> {
    let id = a.int("comp").unwrap_or(0) as u32;
    if !ui.doc.comps().iter().any(|c| c.id == id) {
        return Err(ApiError::new(format!("no comp {id}; comp_list shows them")));
    }
    Ok(id)
}

fn comp_list(ui: &mut Ui, _a: &Args) -> Result<Out, ApiError> {
    let list: Vec<_> = ui
        .doc
        .comps()
        .iter()
        .map(|c| json!({"comp": c.id, "name": c.name, "layers": c.layers.len()}))
        .collect();
    Ok(Out::json(json!({"comps": list})))
}

fn comp_add(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let name = a.text("name").unwrap_or("").to_string();
    ui.message = None;
    let mut id = None;
    ui.api_run(|ui| id = ui.add_comp(&name))?;
    id.map(|i| Out::json(json!({"comp": i}))).ok_or_else(|| {
        ApiError::new(
            ui.message
                .take()
                .unwrap_or_else(|| "no comp was made".into()),
        )
    })
}

fn comp_apply(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = known(ui, a)?;
    let mut n = None;
    ui.api_run(|ui| n = ui.apply_comp(id))?;
    Ok(Out::json(json!({"changed_layers": n.unwrap_or(0)})))
}

fn comp_update(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = known(ui, a)?;
    ui.api_run(|ui| ui.update_comp(id))?;
    Ok(Out::ok("updated"))
}

fn comp_delete(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = known(ui, a)?;
    ui.api_run(|ui| ui.delete_comp(id))?;
    Ok(Out::ok("deleted"))
}
