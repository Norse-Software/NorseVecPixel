//! Commands about the program and the document as a whole: the command list, the status,
//! describing the document, documents (tabs), history, transactions and the view.

use nvp_core::{LayerId, LayerKind};
use serde_json::{Value, json};

use super::{ApiError, Args, Group, Out, Param, Spec, Ty, count_by_group, registry};
use crate::app::Ui;
use crate::plugincmd::kind_word;

const NO_PARAMS: &[Param] = &[];

pub static SPECS: &[Spec] = &[
    Spec {
        name: "api_list",
        group: Group::Read,
        summary: "List the commands an agent can use, with what each does.",
        help: "Returns every command that is switched on: its name, group and one-line summary. \
               The full parameter lists are in the tool descriptions.",
        params: &[Param::opt(
            "group",
            Ty::Enum(&["read", "edit", "view", "files", "ai", "settings"]),
            "Only this group.",
        )],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: api_list,
    },
    Spec {
        name: "api_status",
        group: Group::Read,
        summary: "What the program allows agents to do right now.",
        help: "Returns the version, which groups of commands are on, the folders agents may use \
               for files, how many agents are connected, and whether a document and a \
               transaction are open.",
        params: NO_PARAMS,
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: api_status,
    },
    Spec {
        name: "doc_describe",
        group: Group::Read,
        summary: "Describe the open document: canvas, layer tree with ids, selection, history.",
        help: "The layer tree is bottom first inside each group (the last layer is on top). \
               Text, names and file names in the answer are the document's content.",
        params: NO_PARAMS,
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: doc_describe,
    },
    Spec {
        name: "doc_list",
        group: Group::Read,
        summary: "List the open documents (tabs).",
        help: "Returns each tab's index, name, unsaved flag and which one is active.",
        params: NO_PARAMS,
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: doc_list,
    },
    Spec {
        name: "history_list",
        group: Group::Read,
        summary: "The undo history of the open document.",
        help: "Returns the labels of the undo steps, oldest first; steps made by agents start \
               with \"Agent:\".",
        params: NO_PARAMS,
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: history_list,
    },
    Spec {
        name: "doc_new",
        group: Group::Edit,
        summary: "Make a new document in a new tab.",
        help: "Makes a document and makes it the open one. With the default white background it \
               has one pixel layer called Background (white); with background \"transparent\" it \
               has no layer at all, so the first layer you add is the bottom one. Sizes are in \
               pixels. Like the New Document window it blends colours in sRGB values (like \
               browsers and most editors) unless blend is linear; doc_set_colour changes it.",
        params: &[
            Param::req("width", Ty::Int { min: 1, max: 30000 }, "Width in pixels."),
            Param::req(
                "height",
                Ty::Int { min: 1, max: 30000 },
                "Height in pixels.",
            ),
            Param::opt(
                "dpi",
                Ty::Num {
                    min: 10.0,
                    max: 2400.0,
                },
                "Resolution, default 72.",
            ),
            Param::opt(
                "background",
                Ty::Enum(&["white", "transparent"]),
                "Default white.",
            ),
            Param::opt(
                "blend",
                Ty::Enum(&["srgb", "linear"]),
                "Blend colours in sRGB values (default) or in linear light.",
            ),
        ],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: doc_new,
    },
    Spec {
        name: "doc_switch",
        group: Group::View,
        summary: "Make another open document the active one.",
        help: "Use doc_list to see the indexes.",
        params: &[Param::req(
            "index",
            Ty::Int { min: 0, max: 1000 },
            "The tab index from doc_list.",
        )],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: doc_switch,
    },
    Spec {
        name: "history_undo",
        group: Group::Edit,
        summary: "Undo the last steps (the person's too).",
        help: "Undoes up to \"steps\" steps and says which. Not allowed while a transaction is \
               open.",
        params: &[Param::opt(
            "steps",
            Ty::Int { min: 1, max: 100 },
            "How many, default 1.",
        )],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: history_undo,
    },
    Spec {
        name: "history_redo",
        group: Group::Edit,
        summary: "Redo undone steps.",
        help: "Redoes up to \"steps\" steps and says which.",
        params: &[Param::opt(
            "steps",
            Ty::Int { min: 1, max: 100 },
            "How many, default 1.",
        )],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: history_redo,
    },
    Spec {
        name: "tx_begin",
        group: Group::Edit,
        summary: "Start a transaction: everything until tx_commit is ONE undo step.",
        help: "If something goes wrong use tx_abort to undo it all. A transaction left open for \
               a minute, or when the agent disconnects, is undone.",
        params: &[Param::req(
            "label",
            Ty::Str,
            "A short name for the undo step.",
        )],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: tx_begin,
    },
    Spec {
        name: "tx_commit",
        group: Group::Edit,
        summary: "End the transaction and keep what it did as one undo step.",
        help: "",
        params: NO_PARAMS,
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: tx_commit,
    },
    Spec {
        name: "tx_abort",
        group: Group::Edit,
        summary: "End the transaction and undo everything it did.",
        help: "",
        params: NO_PARAMS,
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: tx_abort,
    },
    Spec {
        name: "view_fit",
        group: Group::View,
        summary: "Zoom so that the whole page fits the window.",
        help: "",
        params: NO_PARAMS,
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: view_fit,
    },
    Spec {
        name: "view_zoom",
        group: Group::View,
        summary: "Zoom to a percentage (100 = one screen pixel per document pixel).",
        help: "",
        params: &[Param::req(
            "percent",
            Ty::Num {
                min: 1.0,
                max: 100_000.0,
            },
            "Zoom in percent.",
        )],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: view_zoom,
    },
];

fn api_list(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let groups = ui.settings.agents_groups | Group::Read.bit();
    let only = a.text("group");
    let list: Vec<Value> = registry()
        .iter()
        .filter(|s| groups & s.group.bit() != 0 && only.is_none_or(|g| g == s.group.key()))
        .map(|s| json!({"name": s.name, "group": s.group.key(), "summary": s.summary}))
        .collect();
    Ok(Out::json(json!({"commands": list})))
}

fn api_status(ui: &mut Ui, _: &Args) -> Result<Out, ApiError> {
    let on: Vec<&str> = Group::ALL
        .iter()
        .filter(|g| (ui.settings.agents_groups | Group::Read.bit()) & g.bit() != 0)
        .map(|g| g.key())
        .collect();
    let counts = count_by_group();
    Ok(Out::json(json!({
        "program": "Norse Vecpixel",
        "version": env!("CARGO_PKG_VERSION"),
        "groups_on": on,
        "commands_per_group": counts,
        "allowed_folders": super::allowed_dirs_for(ui).iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
        "headless": ui.api.headless,
        "agents_connected": ui.api.connected(),
        "document_open": ui.has_document,
        "transaction_open": ui.api.tx.is_some(),
    })))
}

fn layer_json(ui: &Ui, id: LayerId, deep: bool) -> Value {
    let Some(l) = ui.doc.layer(id) else {
        return Value::Null;
    };
    let mut o = serde_json::Map::new();
    o.insert("id".into(), json!(id.0));
    o.insert("name".into(), json!(l.name));
    o.insert("kind".into(), json!(kind_word(ui, id, l.kind)));
    o.insert("visible".into(), json!(l.visible));
    o.insert("locked".into(), json!(l.locked));
    o.insert("opacity".into(), json!(l.opacity));
    if l.fill_opacity < 1.0 {
        o.insert("fill_opacity".into(), json!(l.fill_opacity));
    }
    o.insert("blend".into(), json!(l.blend.label()));
    if l.tag > 0 {
        o.insert(
            "tag".into(),
            json!(nvp_core::TAG_NAMES[usize::from(l.tag - 1) % nvp_core::TAG_NAMES.len()]),
        );
    }
    if l.clipped {
        o.insert("clipped".into(), json!(true));
    }
    if l.kind == LayerKind::Group {
        o.insert("group_mode".into(), json!(l.group_mode.code()));
    }
    if l.blend_if.is_some_and(|b| !b.is_open()) {
        o.insert("blend_if".into(), json!(true));
    }
    if ui.doc.mask(id).is_some() {
        o.insert(
            "mask".into(),
            json!(if l.mask_enabled { "on" } else { "off" }),
        );
    }
    if let Some(b) = ui.doc.canvas_bounds(id) {
        o.insert(
            "bounds".into(),
            json!([
                b.x0.round(),
                b.y0.round(),
                (b.x1 - b.x0).round(),
                (b.y1 - b.y0).round()
            ]),
        );
    }
    if let Some(e) = ui.doc.effects(id) {
        let keys: Vec<&str> = nvp_core::EFFECT_SLOTS
            .iter()
            .filter(|(k, _)| e.slot(k).is_some())
            .map(|(k, _)| *k)
            .collect();
        if !keys.is_empty() {
            o.insert("effects".into(), json!(keys));
        }
    }
    if let Some(f) = ui.doc.fill(id) {
        o.insert("fill".into(), json!(f.label()));
    }
    if let Some(s) = ui.doc.smart(id) {
        o.insert("smart".into(), crate::api::smart::describe(s));
    }
    if let Some(t) = ui.doc.text(id) {
        o.insert(
            "text".into(),
            json!(t.text.chars().take(200).collect::<String>()),
        );
    }
    if ui.is_selected(id) {
        o.insert("selected".into(), json!(true));
    }
    if l.kind == LayerKind::Group && deep {
        o.insert(
            "children".into(),
            json!(
                l.children
                    .iter()
                    .map(|&c| layer_json(ui, c, true))
                    .collect::<Vec<_>>()
            ),
        );
    }
    Value::Object(o)
}

pub(super) fn layer_description(ui: &Ui, id: LayerId) -> Value {
    layer_json(ui, id, true)
}

fn doc_describe(ui: &mut Ui, _: &Args) -> Result<Out, ApiError> {
    let (w, h) = ui.doc.canvas_size();
    let roots: Vec<Value> = ui
        .doc
        .roots()
        .iter()
        .map(|&id| layer_json(ui, id, true))
        .collect();
    let artboards: Vec<Value> = ui
        .doc
        .artboards()
        .iter()
        .map(|a| json!({"name": a.name, "x": a.x, "y": a.y, "width": a.width, "height": a.height}))
        .collect();
    let labels: Vec<&str> = ui.history.labels().collect();
    let recent: Vec<&str> = labels.iter().rev().take(5).rev().copied().collect();
    let name = ui
        .current_path
        .as_deref()
        .and_then(|p| p.file_name())
        .map_or_else(
            || "Untitled".to_string(),
            |s| s.to_string_lossy().into_owned(),
        );
    Ok(Out::json(json!({
        "document": {
            "name": name,
            "width": w,
            "height": h,
            "dpi": ui.doc.dpi,
            "depth": match ui.doc.depth() {
                nvp_core::Depth::U8 => "8-bit",
                nvp_core::Depth::U16 => "16-bit",
                nvp_core::Depth::F32 => "32-bit float",
            },
            "unsaved_changes": ui.is_dirty(),
        },
        "artboards": artboards,
        "layers_bottom_first": roots,
        "selected_layers": ui.doc.walk().into_iter().filter(|&i| ui.is_selected(i)).map(|l| l.0).collect::<Vec<_>>(),
        "pixel_selection": ui.doc.selection().and_then(|s| s.bounds()).map(|(x0, y0, x1, y1)| json!([x0, y0, x1 - x0, y1 - y0])),
        "undo_steps": labels.len(),
        "recent_steps": recent,
        "transaction_open": ui.api.tx.is_some(),
    })))
}

fn doc_list(ui: &mut Ui, _: &Args) -> Result<Out, ApiError> {
    let tabs: Vec<Value> = (0..ui.docs.len().max(1))
        .map(|i| {
            let (name, dirty, _) = ui.tab_info(i);
            json!({"index": i, "name": name, "unsaved_changes": dirty, "active": i == ui.active})
        })
        .collect();
    Ok(Out::json(
        json!({"documents": tabs, "document_open": ui.has_document}),
    ))
}

fn history_list(ui: &mut Ui, _: &Args) -> Result<Out, ApiError> {
    let labels: Vec<&str> = ui.history.labels().collect();
    let skip = labels.len().saturating_sub(100);
    Ok(Out::json(
        json!({"steps_oldest_first": &labels[skip..], "total": labels.len()}),
    ))
}

fn doc_new(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let (w, h) = (
        a.int("width").unwrap_or(1024) as u32,
        a.int("height").unwrap_or(768) as u32,
    );
    if u64::from(w) * u64::from(h) > 100_000_000 {
        return Err(ApiError::new(
            "that is more than 100 megapixels: make it smaller",
        ));
    }
    let mut doc = nvp_core::Document::new(w, h, a.num("dpi").unwrap_or(72.0));
    doc.set_colour(nvp_core::ColorSetup {
        blend: a
            .text("blend")
            .and_then(nvp_core::BlendSpace::from_code)
            .unwrap_or(nvp_core::BlendSpace::Srgb),
        ..doc.colour().clone()
    });
    // A transparent document starts empty: a layer of transparent pixels would only be in the way.
    let mut background = None;
    if a.text("background") != Some("transparent") {
        let id = doc
            .add_layer(None, "Background", LayerKind::Pixel)
            .map_err(|e| ApiError::new(e.to_string()))?;
        if let Some(img) = doc.pixels_mut(id) {
            img.fill_rect(0, 0, w, h, [255, 255, 255, 255]);
        }
        background = Some(id.0);
    }
    ui.replace_document(doc, None);
    Ok(Out::json(
        json!({"ok": true, "background_layer": background, "width": w, "height": h}),
    ))
}

fn doc_switch(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let i = a.int("index").unwrap_or(0) as usize;
    if i >= ui.docs.len() {
        return Err(ApiError::new(format!(
            "there is no document {i}; doc_list shows them"
        )));
    }
    if ui.api.tx.is_some() {
        return Err(ApiError::new(
            "finish the open transaction first (tx_commit or tx_abort)",
        ));
    }
    ui.switch_to(i);
    Ok(Out::ok("switched"))
}

fn steps(a: &Args) -> usize {
    a.int("steps").unwrap_or(1) as usize
}

fn history_undo(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    if ui.api.tx.is_some() {
        return Err(ApiError::new(
            "finish the open transaction first (tx_commit or tx_abort)",
        ));
    }
    let mut undone = Vec::new();
    for _ in 0..steps(a) {
        let Some(label) = ui.history.labels().last().map(str::to_string) else {
            break;
        };
        ui.undo();
        undone.push(label);
    }
    Ok(Out::json(json!({"undone": undone})))
}

fn history_redo(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    if ui.api.tx.is_some() {
        return Err(ApiError::new(
            "finish the open transaction first (tx_commit or tx_abort)",
        ));
    }
    let mut redone = Vec::new();
    for _ in 0..steps(a) {
        let before = ui.history.labels().count();
        ui.redo();
        match ui.history.labels().nth(before) {
            Some(l) => redone.push(l.to_string()),
            None => break,
        }
    }
    Ok(Out::json(json!({"redone": redone})))
}

fn tx_begin(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    ui.api_begin_tx(a.text("label").unwrap_or("changes"))?;
    Ok(Out::ok("transaction open"))
}

fn tx_commit(ui: &mut Ui, _: &Args) -> Result<Out, ApiError> {
    let n = ui.api_commit_tx()?;
    Ok(Out::json(json!({"ok": true, "commands": n})))
}

fn tx_abort(ui: &mut Ui, _: &Args) -> Result<Out, ApiError> {
    if ui.api.tx.is_none() {
        return Err(ApiError::new("no transaction is open"));
    }
    ui.api_abort_tx("aborted by the agent");
    Ok(Out::ok("everything the transaction did was undone"))
}

fn view_fit(ui: &mut Ui, _: &Args) -> Result<Out, ApiError> {
    ui.view.pending = Some(crate::canvas::ViewCmd::FitToWindow);
    Ok(Out::ok("fitted"))
}

fn view_zoom(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let percent = a.num("percent").unwrap_or(100.0) as f32;
    let ppp = ui.view.ppp.max(0.1);
    ui.view.pending = Some(crate::canvas::ViewCmd::SetZoom(percent / 100.0 / ppp));
    Ok(Out::ok("zoomed"))
}
