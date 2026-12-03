//! Symbols: a master (hidden group) and instances (groups of copies) that follow it.

use serde_json::json;

use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;

const SYMBOL: Param = Param::req(
    "symbol",
    Ty::Int {
        min: 0,
        max: 100000,
    },
    "Symbol id from symbol_list.",
);

pub static SPECS: &[Spec] = &[
    Spec {
        name: "symbol_list",
        group: Group::Read,
        summary: "List the symbols with their master layer and instances.",
        help: "To change a symbol, edit the layers inside its master (layer_describe shows \
               them; the master is hidden) and call symbol_update.",
        params: &[],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: symbol_list,
    },
    Spec {
        name: "symbol_create",
        group: Group::Edit,
        summary: "Make a symbol of some layers; they become its first instance.",
        help: "The layers must share one parent. Returns the symbol id, the master layer and \
               the instance.",
        params: &[
            Param::req("layers", Ty::Layers, "The layers that make the symbol."),
            Param::opt("name", Ty::Str, "Symbol name."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: symbol_create,
    },
    Spec {
        name: "symbol_place",
        group: Group::Edit,
        summary: "Add another instance of a symbol in the middle of the page.",
        help: "Move it afterwards with layer_move_to.",
        params: &[SYMBOL],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: symbol_place,
    },
    Spec {
        name: "symbol_update",
        group: Group::Edit,
        summary: "Make every instance a fresh copy of the master.",
        help: "Call after changing the master. Edits made inside an instance are lost, except the overrides set with symbol_override_set (a shape's fill colour, a text's words), which are put back on the new copies.",
        params: &[SYMBOL],
        needs_doc: true,
        changes_doc: true,
        destructive: true,
        handler: symbol_update,
    },
    Spec {
        name: "symbol_detach",
        group: Group::Edit,
        summary: "Turn an instance into an ordinary group.",
        help: "",
        params: &[Param::req("layer", Ty::Layer, "The instance (the group).")],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: symbol_detach,
    },
    Spec {
        name: "symbol_rename",
        group: Group::Edit,
        summary: "Rename a symbol.",
        help: "",
        params: &[SYMBOL, Param::req("name", Ty::Str, "New name.")],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: symbol_rename,
    },
    Spec {
        name: "symbol_delete",
        group: Group::Edit,
        summary: "Delete a symbol and its master; instances stay as plain groups.",
        help: "",
        params: &[SYMBOL],
        needs_doc: true,
        changes_doc: true,
        destructive: true,
        handler: symbol_delete,
    },
];

fn id_of(a: &Args) -> u32 {
    a.int("symbol").unwrap_or(0) as u32
}

fn known(ui: &Ui, id: u32) -> Result<(), ApiError> {
    if ui.doc.symbol(id).is_none() {
        return Err(ApiError::new(format!(
            "there is no symbol {id}; symbol_list shows them"
        )));
    }
    Ok(())
}

fn symbol_list(ui: &mut Ui, _a: &Args) -> Result<Out, ApiError> {
    let list: Vec<_> = ui
        .doc
        .symbols()
        .iter()
        .map(|s| {
            json!({
                "symbol": s.id,
                "name": s.name,
                "master": ui.doc.symbol_master(s.id).map(|m| m.0),
                "instances": ui.doc.instances_of(s.id).iter().map(|i| i.0).collect::<Vec<_>>(),
            })
        })
        .collect();
    Ok(Out::json(json!({"symbols": list})))
}

fn symbol_create(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let layers = a.layers(ui, "layers")?;
    ui.select_layers(&layers, false);
    ui.message = None;
    ui.api_run(|ui| ui.create_symbol())?;
    let symbol = ui
        .symbol_sel
        .ok_or_else(|| ApiError::new("the symbol was not made"))?;
    if let Some(name) = a.text("name") {
        let name = name.to_string();
        ui.api_run(|ui| ui.rename_symbol(symbol, &name))?;
    }
    Ok(Out::json(json!({
        "symbol": symbol,
        "master": ui.doc.symbol_master(symbol).map(|m| m.0),
        "instance": ui.selected.map(|i| i.0),
    })))
}

fn symbol_place(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = id_of(a);
    known(ui, id)?;
    ui.api_run(|ui| ui.place_symbol(id))?;
    Ok(Out::json(json!({"instance": ui.selected.map(|i| i.0)})))
}

fn symbol_update(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = id_of(a);
    known(ui, id)?;
    ui.api_run(|ui| ui.update_symbol(id))?;
    Ok(Out::ok("updated"))
}

fn symbol_detach(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let v = a
        .value("layer")
        .ok_or_else(|| ApiError::new("layer is required"))?;
    let id = super::value::resolve_layer(ui, v)?;
    if ui.doc.instance_symbol(id).is_none() {
        return Err(ApiError::new("that layer is not a symbol instance"));
    }
    ui.select_only(id);
    ui.api_run(|ui| ui.detach_selected_instance())?;
    Ok(Out::ok("detached"))
}

fn symbol_rename(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = id_of(a);
    known(ui, id)?;
    let name = a.text("name").unwrap_or("").to_string();
    if name.trim().is_empty() {
        return Err(ApiError::new("the name is empty"));
    }
    ui.api_run(|ui| ui.rename_symbol(id, &name))?;
    Ok(Out::ok("renamed"))
}

fn symbol_delete(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = id_of(a);
    known(ui, id)?;
    ui.api_run(|ui| ui.delete_symbol(id))?;
    Ok(Out::ok("deleted"))
}
