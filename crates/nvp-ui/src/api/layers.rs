//! Commands on layers: making, deleting, naming, ordering and the properties every layer has.

use nvp_core::{
    AddLayer, BlendMode, Command, DuplicateLayer, GroupLayers, LayerId, LayerKind, MoveLayer,
    RemoveLayer, RenameLayer, SetBlendMode, SetClipped, SetFillOpacity, SetLocked, SetOpacity,
    SetVisible, StrokeRecorder,
};
use serde_json::json;

use super::commands::layer_description;
use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;

const LAYER: Param = Param::req("layer", Ty::Layer, "The layer.");

pub static SPECS: &[Spec] = &[
    Spec {
        name: "layer_describe",
        group: Group::Read,
        summary: "Everything about one layer (and its children).",
        help: "Returns the layer's kind, name, visibility, lock, opacity, blend mode, bounds, \
               mask, effects, fill and text. Names and text are the document's content.",
        params: &[LAYER],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: layer_describe,
    },
    Spec {
        name: "layer_add_pixel",
        group: Group::Edit,
        summary: "Add an empty pixel layer on top.",
        help: "Goes on top inside \"parent\" (a group), or on top of everything. Returns its id.",
        params: &[
            Param::opt("name", Ty::Str, "Layer name, default \"Layer\"."),
            Param::opt("parent", Ty::Layer, "A group to put it in."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: layer_add_pixel,
    },
    Spec {
        name: "layer_add_group",
        group: Group::Edit,
        summary: "Add an empty group on top.",
        help: "Returns its id. Put layers in it with layer_move or layer_group.",
        params: &[
            Param::opt("name", Ty::Str, "Group name, default \"Group\"."),
            Param::opt("parent", Ty::Layer, "A group to put it in."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: layer_add_group,
    },
    Spec {
        name: "layer_delete",
        group: Group::Edit,
        summary: "Delete a layer with everything in it.",
        help: "Can be undone with history_undo.",
        params: &[LAYER],
        needs_doc: true,
        changes_doc: true,
        destructive: true,
        handler: layer_delete,
    },
    Spec {
        name: "layer_duplicate",
        group: Group::Edit,
        summary: "Copy a layer (with its children); the copy goes just above it.",
        help: "Returns the id of the copy.",
        params: &[LAYER],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: layer_duplicate,
    },
    Spec {
        name: "layer_rename",
        group: Group::Edit,
        summary: "Change a layer's name.",
        help: "",
        params: &[LAYER, Param::req("name", Ty::Str, "The new name.")],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: layer_rename,
    },
    Spec {
        name: "layer_set_visible",
        group: Group::Edit,
        summary: "Show or hide a layer.",
        help: "",
        params: &[LAYER, Param::req("visible", Ty::Bool, "true to show.")],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: layer_set_visible,
    },
    Spec {
        name: "layer_set_locked",
        group: Group::Edit,
        summary: "Lock or unlock a layer.",
        help: "A locked layer cannot be painted on or changed.",
        params: &[LAYER, Param::req("locked", Ty::Bool, "true to lock.")],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: layer_set_locked,
    },
    Spec {
        name: "layer_set_opacity",
        group: Group::Edit,
        summary: "Set a layer's opacity.",
        help: "",
        params: &[
            LAYER,
            Param::req(
                "opacity",
                Ty::Num { min: 0.0, max: 1.0 },
                "0 = invisible, 1 = solid.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: layer_set_opacity,
    },
    Spec {
        name: "layer_set_fill_opacity",
        group: Group::Edit,
        summary: "Set how much of the layer's own pixels shows; its styles stay as they are.",
        help: "",
        params: &[
            LAYER,
            Param::req("fill_opacity", Ty::Num { min: 0.0, max: 1.0 }, "0 to 1."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: layer_set_fill_opacity,
    },
    Spec {
        name: "layer_set_blend",
        group: Group::Edit,
        summary: "Set a layer's blend mode.",
        help: "The names are those shown in the Layers panel.",
        params: &[
            LAYER,
            Param::req("blend", Ty::Enum(BLEND_NAMES), "The blend mode."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: layer_set_blend,
    },
    Spec {
        name: "layer_set_clipped",
        group: Group::Edit,
        summary: "Clip a layer to the layer below it (or release it).",
        help: "A clipped layer only shows where the layer below (its base) has something.",
        params: &[LAYER, Param::req("clipped", Ty::Bool, "true to clip.")],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: layer_set_clipped,
    },
    Spec {
        name: "layer_move",
        group: Group::Edit,
        summary: "Move a layer in the stack, or into another group.",
        help: "\"index\" is the place among the siblings counted from the bottom (0 = lowest); \
               leave it out to put the layer on top. Without \"parent\" the layer stays in its \
               group; give \"root\" to take it out of any group.",
        params: &[
            LAYER,
            Param::opt(
                "parent",
                Ty::Str,
                "A group (id as text or name), or \"root\".",
            ),
            Param::opt(
                "index",
                Ty::Int {
                    min: 0,
                    max: 100_000,
                },
                "Place from the bottom.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: layer_move,
    },
    Spec {
        name: "layer_group",
        group: Group::Edit,
        summary: "Put layers that share a parent into a new group.",
        help: "The group takes the place of the topmost of them. Returns its id.",
        params: &[
            Param::req(
                "layers",
                Ty::Layers,
                "Two or more layers with the same parent.",
            ),
            Param::opt("name", Ty::Str, "Group name, default \"Group\"."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: layer_group,
    },
    Spec {
        name: "layer_select",
        group: Group::View,
        summary: "Select layers in the Layers panel (the first becomes the active one).",
        help: "Some commands act on \"selected\".",
        params: &[Param::req("layers", Ty::Layers, "The layers to select.")],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: layer_select,
    },
    Spec {
        name: "layer_deselect",
        group: Group::View,
        summary: "Deselect every layer in the Layers panel (no layer is active afterwards).",
        help: "Only the layer selection changes (no undo step); the pixel selection stays (use \
               selection_none for that). Commands that act on \"selected\" then have nothing to \
               act on.",
        params: &[],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: layer_deselect,
    },
    Spec {
        name: "paint_fill_rect",
        group: Group::Edit,
        summary: "Fill a rectangle of a pixel layer with a colour (replacing what was there).",
        help: "The layer must be a plain pixel layer that has not been moved, scaled or \
               rotated. The rectangle is in canvas pixels and is cut to the layer. Use \
               alpha (#rrggbbaa) for a see-through fill; #rrggbb00 clears.",
        params: &[
            LAYER,
            Param::req("rect", Ty::Rect, ""),
            Param::req("color", Ty::Color, "The fill colour."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: paint_fill_rect,
    },
];

/// The blend modes by the names the Layers panel shows.
const BLEND_NAMES: &[&str] = &[
    "Normal",
    "Darken",
    "Multiply",
    "Color Burn",
    "Linear Burn",
    "Lighten",
    "Screen",
    "Color Dodge",
    "Linear Dodge",
    "Overlay",
    "Soft Light",
    "Hard Light",
    "Vivid Light",
    "Linear Light",
    "Pin Light",
    "Hard Mix",
    "Difference",
    "Exclusion",
    "Subtract",
    "Divide",
    "Hue",
    "Saturation",
    "Color",
    "Luminosity",
    "Erase",
];

fn layer_describe(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    Ok(Out::json(json!({"layer": layer_description(ui, id)})))
}

fn parent_arg(ui: &Ui, a: &Args) -> Result<Option<LayerId>, ApiError> {
    if !a.has("parent") {
        return Ok(None);
    }
    let id = a.layer(ui, "parent")?;
    if ui.doc.layer(id).is_some_and(|l| l.kind.is_container()) {
        Ok(Some(id))
    } else {
        Err(ApiError::new(format!("layer {} is not a group", id.0)))
    }
}

fn add_layer(ui: &mut Ui, a: &Args, kind: LayerKind, default: &str) -> Result<Out, ApiError> {
    let parent = parent_arg(ui, a)?;
    let mut cmd = AddLayer::new(parent, a.text("name").unwrap_or(default), kind);
    cmd.apply(&mut ui.doc)
        .map_err(|e| ApiError::new(e.to_string()))?;
    let id = cmd.id();
    ui.api_record(Box::new(cmd));
    if let Some(id) = id {
        ui.select_only(id);
    }
    Ok(Out::json(json!({"ok": true, "layer": id.map(|i| i.0)})))
}

fn layer_add_pixel(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    add_layer(ui, a, LayerKind::Pixel, "Layer")
}

fn layer_add_group(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    add_layer(ui, a, LayerKind::Group, "Group")
}

fn layer_delete(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let parent = ui.doc.layer(id).and_then(|l| l.parent);
    ui.api_apply(Box::new(RemoveLayer::new(id)))?;
    if !ui
        .doc
        .layer(ui.selected.unwrap_or(LayerId(u32::MAX)))
        .is_some()
    {
        ui.selected = parent;
    }
    Ok(Out::ok("deleted"))
}

fn layer_duplicate(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let mut cmd = DuplicateLayer::new(id);
    cmd.apply(&mut ui.doc)
        .map_err(|e| ApiError::new(e.to_string()))?;
    let copy = cmd.copy();
    ui.api_record(Box::new(cmd));
    Ok(Out::json(json!({"ok": true, "layer": copy.map(|i| i.0)})))
}

fn layer_rename(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let name = a.text("name").unwrap_or("").trim();
    if name.is_empty() || name.chars().any(char::is_control) || name.chars().count() > 200 {
        return Err(ApiError::new(
            "a name is 1 to 200 characters without control characters",
        ));
    }
    ui.api_apply(Box::new(RenameLayer::new(id, name)))?;
    Ok(Out::ok("renamed"))
}

/// A locked layer cannot be changed by agents either (unlock it first).
fn editable(ui: &Ui, id: LayerId) -> Result<(), ApiError> {
    if ui.doc.layer(id).is_some_and(|l| l.locked) {
        return Err(ApiError::new(format!(
            "layer {} is locked: unlock it with layer_set_locked first",
            id.0
        )));
    }
    Ok(())
}

fn layer_set_visible(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    ui.api_apply(Box::new(SetVisible::new(
        id,
        a.flag("visible").unwrap_or(true),
    )))?;
    Ok(Out::ok("done"))
}

fn layer_set_locked(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    ui.api_apply(Box::new(SetLocked::new(
        id,
        a.flag("locked").unwrap_or(true),
    )))?;
    Ok(Out::ok("done"))
}

fn layer_set_opacity(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    editable(ui, id)?;
    ui.api_apply(Box::new(SetOpacity::new(
        id,
        a.num("opacity").unwrap_or(1.0) as f32,
    )))?;
    Ok(Out::ok("done"))
}

fn layer_set_fill_opacity(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    editable(ui, id)?;
    ui.api_apply(Box::new(SetFillOpacity::new(
        id,
        a.num("fill_opacity").unwrap_or(1.0) as f32,
    )))?;
    Ok(Out::ok("done"))
}

fn layer_set_blend(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    editable(ui, id)?;
    let want = a.text("blend").unwrap_or("Normal");
    let mode = BlendMode::ALL
        .iter()
        .copied()
        .find(|m| m.label() == want)
        .ok_or_else(|| ApiError::new(format!("unknown blend mode {want}")))?;
    ui.api_apply(Box::new(SetBlendMode::new(id, mode)))?;
    Ok(Out::ok("done"))
}

fn layer_set_clipped(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    editable(ui, id)?;
    ui.api_apply(Box::new(SetClipped::new(
        id,
        a.flag("clipped").unwrap_or(true),
    )))?;
    Ok(Out::ok("done"))
}

fn layer_move(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    editable(ui, id)?;
    let current_parent = ui.doc.layer(id).and_then(|l| l.parent);
    let parent = match a.text("parent") {
        None => current_parent,
        Some(p) if p.eq_ignore_ascii_case("root") => None,
        Some(p) => {
            let g = super::value::resolve_layer(ui, &json!(p))?;
            if !ui.doc.layer(g).is_some_and(|l| l.kind.is_container()) {
                return Err(ApiError::new(format!("layer {} is not a group", g.0)));
            }
            Some(g)
        }
    };
    let siblings = match parent {
        None => ui.doc.roots().len(),
        Some(p) => ui.doc.layer(p).map_or(0, |l| l.children.len()),
    };
    let top = if parent == current_parent {
        siblings.saturating_sub(1)
    } else {
        siblings
    };
    let index = a.int("index").map_or(top, |i| i as usize).min(top);
    ui.api_apply(Box::new(MoveLayer::new(id, parent, index)))?;
    Ok(Out::ok("moved"))
}

fn layer_group(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let ids = a.layers(ui, "layers")?;
    if ids.len() < 2 {
        return Err(ApiError::new("give at least two layers to group"));
    }
    let mut cmd = GroupLayers::new(ids, a.text("name").unwrap_or("Group"));
    cmd.apply(&mut ui.doc)
        .map_err(|e| ApiError::new(e.to_string()))?;
    let group = cmd.group();
    ui.api_record(Box::new(cmd));
    Ok(Out::json(json!({"ok": true, "group": group.map(|g| g.0)})))
}

fn layer_select(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let ids = a.layers(ui, "layers")?;
    ui.select_layers(&ids, false);
    Ok(Out::ok("selected"))
}

fn layer_deselect(ui: &mut Ui, _a: &Args) -> Result<Out, ApiError> {
    let had = ui.deselect_layers();
    Ok(Out::json(json!({"ok": true, "was_selected": had})))
}

fn paint_fill_rect(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    editable(ui, id)?;
    let plain = ui.doc.layer(id).is_some_and(|l| l.kind == LayerKind::Pixel)
        && ui.doc.text(id).is_none()
        && ui.doc.vector(id).is_none()
        && ui.doc.table(id).is_none()
        && ui.doc.imageframe(id).is_none();
    if !plain {
        return Err(ApiError::new(format!(
            "layer {} is not a plain pixel layer (text, shapes, tables, picture frames and groups are changed with their own commands)",
            id.0
        )));
    }
    if !ui.doc.effective_transform(id).is_identity() {
        return Err(ApiError::new(format!(
            "layer {} has been moved, scaled or rotated: apply or reset its transform first",
            id.0
        )));
    }
    let [rx, ry, rw, rh] = a.rect("rect").unwrap_or([0.0; 4]);
    let color = a.color("color").unwrap_or([0, 0, 0, 255]);
    let mut rec = StrokeRecorder::new(id);
    let mut count = 0u64;
    if let Some(img) = ui.doc.pixels_mut(id) {
        let (iw, ih) = (i64::from(img.width()), i64::from(img.height()));
        let x0 = (rx.floor() as i64).clamp(0, iw);
        let y0 = (ry.floor() as i64).clamp(0, ih);
        let x1 = ((rx + rw).ceil() as i64).clamp(0, iw);
        let y1 = ((ry + rh).ceil() as i64).clamp(0, ih);
        for ty in (y0 / 256)..=((y1 - 1).max(y0) / 256) {
            for tx in (x0 / 256)..=((x1 - 1).max(x0) / 256) {
                if x1 > x0 && y1 > y0 {
                    rec.touch(img, (tx as u32, ty as u32));
                }
            }
        }
        for y in y0..y1 {
            for x in x0..x1 {
                img.set_pixel(x as u32, y as u32, color);
            }
        }
        count = ((x1 - x0).max(0) * (y1 - y0).max(0)) as u64;
    }
    if count == 0 {
        return Err(ApiError::new("the rectangle is outside the layer"));
    }
    if let Some(cmd) = ui.doc.pixels(id).and_then(|img| rec.finish(img)) {
        ui.api_record(Box::new(cmd.labelled("Fill rectangle")));
    }
    Ok(Out::json(json!({"ok": true, "pixels": count})))
}

#[cfg(test)]
mod deselect_tests {
    use serde_json::json;

    use super::super::tests::{call, ui};

    #[test]
    fn layer_deselect_leaves_no_layer_selected_and_keeps_the_pixel_selection() {
        let mut ui = ui();
        call(&mut ui, "selection_all", json!({})).unwrap();
        assert!(
            ui.selected.is_some(),
            "the demo starts with a layer selected"
        );
        let r = call(&mut ui, "layer_deselect", json!({})).unwrap();
        assert_eq!(r["was_selected"], true);
        assert!(ui.selection().is_empty());
        assert!(ui.doc.selection().is_some(), "the pixel selection stays");
        let r = call(&mut ui, "layer_deselect", json!({})).unwrap();
        assert_eq!(r["was_selected"], false);
    }
}
