//! The rest of the program: AI picture edits (prepared, the person confirms), plugin
//! commands (sandboxed, run in the background) and a few safe preferences.

use serde_json::json;

use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;
use nvp_ai::EditKind;

pub static SPECS: &[Spec] = &[
    Spec {
        name: "ai_edit",
        group: Group::Ai,
        summary: "Ask the AI service to change a picture: edit, fill, erase, upscale or extend.",
        help: "Prepares the request; the person confirms in the window and the answer becomes a \
               new layer (fill and erase also get a mask). instruct and upscale and extend take \
               the given layer; fill and erase take the current pixel selection (make one with \
               selection_rect first). The prompt is needed for instruct and fill; extend gives \
               pixels to add [left, right, top, bottom].",
        params: &[
            Param::req(
                "kind",
                Ty::Enum(&["instruct", "fill", "erase", "upscale", "extend"]),
                "What to do.",
            ),
            Param::opt("layer", Ty::Layer, "The layer (instruct, upscale, extend)."),
            Param::opt("prompt", Ty::Str, "What you want."),
            Param::opt(
                "extend",
                Ty::Numbers,
                "Pixels to add: left, right, top, bottom.",
            ),
        ],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: ai_edit,
    },
    Spec {
        name: "plugin_list",
        group: Group::Edit,
        summary: "List the installed plugins, their commands and the settings of each command.",
        help: "Plugins are small sandboxed programs the user installed. Settings are numbers; \
               a checkbox is 0 or 1, a choice is the number of the option.",
        params: &[],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: plugin_list,
    },
    Spec {
        name: "plugin_run",
        group: Group::Edit,
        summary: "Run a plugin's menu command on the open document.",
        help: "It works in the background; call plugin_status until it is done. The result is \
               one undo step. Settings not given use the plugin's defaults.",
        params: &[
            Param::req("plugin", Ty::Str, "Plugin id from plugin_list."),
            Param::req("command", Ty::Str, "Command id from plugin_list."),
            Param::opt(
                "values",
                Ty::Numbers,
                "The command's settings in the order plugin_list shows them.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: true,
        handler: plugin_run,
    },
    Spec {
        name: "plugin_status",
        group: Group::Edit,
        summary: "Is a plugin still working? Also the program's last message.",
        help: "",
        params: &[],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: plugin_status,
    },
    Spec {
        name: "settings_get",
        group: Group::Settings,
        summary: "Read the preferences an agent may change.",
        help: "theme, look, resampling, undo_steps, pixel_grid, autosave_minutes.",
        params: &[],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: settings_get,
    },
    Spec {
        name: "settings_set",
        group: Group::Settings,
        summary: "Change a preference: theme, colour look, resampling, undo steps, grids, guides, rulers, snapping.",
        help: "Only these. Folders, keys, plugins, AI services, the monitor profile, interface \
               layout, performance and agent permissions can only be changed by the person. Snapping only helps a person's mouse: agents give \
               exact coordinates.",
        params: &[
            Param::opt("rulers", Ty::Bool, "Show the rulers (in every persona)."),
            Param::opt("guides", Ty::Bool, "Show the guides."),
            Param::opt(
                "guides_locked",
                Ty::Bool,
                "Lock the guides against dragging.",
            ),
            Param::opt("grid", Ty::Bool, "Show the grid."),
            Param::opt(
                "grid_size",
                Ty::Int { min: 2, max: 2000 },
                "Grid spacing in pixels.",
            ),
            Param::opt(
                "grid_subdiv",
                Ty::Int { min: 1, max: 20 },
                "Grid subdivisions.",
            ),
            Param::opt("snap", Ty::Bool, "Snapping on or off (master switch)."),
            Param::opt("snap_to_guides", Ty::Bool, "Snap to guides."),
            Param::opt(
                "snap_to_grid",
                Ty::Bool,
                "Snap to the grid while it is shown.",
            ),
            Param::opt(
                "snap_to_layers",
                Ty::Bool,
                "Snap to edges and centres of other layers.",
            ),
            Param::opt("snap_to_canvas", Ty::Bool, "Snap to page edges and centre."),
            Param::opt(
                "snap_to_spacing",
                Ty::Bool,
                "Snap to equal gaps between neighbouring layers while the Move tool drags.",
            ),
            Param::opt(
                "theme",
                Ty::Enum(&["system", "dark", "light", "high_contrast"]),
                "Interface look.",
            ),
            Param::opt(
                "look",
                Ty::Enum(&["frost", "navy", "rose"]),
                "Interface colours: frost (the standard), navy or rose. High contrast ignores it.",
            ),
            Param::opt(
                "resampling",
                Ty::Enum(&["auto", "nearest", "bilinear", "bicubic", "lanczos"]),
                "Default resampling for transforms and resizing.",
            ),
            Param::opt(
                "undo_steps",
                Ty::Int { min: 10, max: 5000 },
                "How many undo steps are kept.",
            ),
            Param::opt(
                "pixel_grid",
                Ty::Enum(&["auto", "always", "never"]),
                "Lines between pixels at high zoom.",
            ),
            Param::opt(
                "autosave_minutes",
                Ty::Enum(&["0", "1", "2", "5", "10", "30"]),
                "Crash-recovery copies; 0 = off.",
            ),
            Param::opt(
                "baseline_grid",
                Ty::Bool,
                "Draw the baseline grids of text frames over the canvas.",
            ),
        ],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: settings_set,
    },
];

fn ai_edit(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    if ui.ai.api_state().0 != "idle" {
        return Err(ApiError::new(
            "an AI request is already waiting or running; ai_status shows it",
        ));
    }
    let kind = match a.text("kind").unwrap_or("") {
        "instruct" => EditKind::Instruct,
        "fill" => EditKind::Inpaint,
        "erase" => EditKind::Erase,
        "upscale" => EditKind::Upscale,
        "extend" => EditKind::Outpaint,
        other => return Err(ApiError::new(format!("unknown kind {other}"))),
    };
    let id = ui.settings.ai_provider.clone();
    let p = nvp_ai::provider(&id).ok_or_else(|| {
        ApiError::new("no AI service is chosen: the person picks one in Layer > AI Image")
    })?;
    if !p.info().actions.contains(&kind.action()) {
        return Err(ApiError::new(format!(
            "{} cannot do this; ai_services shows what each service offers",
            p.info().name
        )));
    }
    if let Some(v) = a.value("layer") {
        let l = super::value::resolve_layer(ui, v)?;
        ui.select_only(l);
    }
    ui.ai.prompt = a.text("prompt").unwrap_or("").to_string();
    if let Some(e) = a.numbers("extend") {
        let mut x = [0u32; 4];
        for (i, v) in e.iter().take(4).enumerate() {
            x[i] = *v as u32;
        }
        ui.ai.extend = x;
    }
    ui.message = None;
    match ui.prepare_edit(kind) {
        Some(c) => Ok(super::ai::submit(ui, c)),
        None => {
            Err(ApiError::new(ui.message.take().unwrap_or_else(|| {
                "the request could not be prepared".into()
            })))
        }
    }
}

fn plugin_list(ui: &mut Ui, _a: &Args) -> Result<Out, ApiError> {
    ui.plugins.ensure_loaded(ui.settings.plugin_dir.as_deref());
    let list: Vec<_> = ui
        .plugins
        .plugins()
        .iter()
        .filter_map(|p| {
            let m = p.manifest.as_ref()?;
            let commands: Vec<_> = m
                .commands
                .iter()
                .map(|c| {
                    json!({
                        "id": c.id,
                        "name": c.name,
                        "description": c.description,
                        "settings": c.params.iter().map(|s| json!({
                            "id": s.id, "label": s.label, "default": s.default_value(),
                        })).collect::<Vec<_>>(),
                    })
                })
                .collect();
            let granted: Vec<&str> = crate::api::Group::ALL
                .into_iter()
                .filter(|g| *g != crate::api::Group::Read && ui.plugin_groups(m) & g.bit() != 0)
                .map(crate::api::Group::key)
                .collect();
            Some(json!({
                "id": m.id, "name": m.name, "version": m.version,
                "ready": matches!(p.status, nvp_plugin::Status::Ready),
                "interface": p.abi,
                "permissions": m.permissions,
                "granted": granted,
                "commands": commands,
            }))
        })
        .collect();
    Ok(Out::json(json!({"plugins": list})))
}

fn plugin_run(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    ui.plugins.ensure_loaded(ui.settings.plugin_dir.as_deref());
    let pid = a.text("plugin").unwrap_or("");
    let cid = a.text("command").unwrap_or("");
    let plugin = ui
        .plugins
        .plugins()
        .iter()
        .find(|p| p.manifest.as_ref().is_some_and(|m| m.id == pid))
        .cloned()
        .ok_or_else(|| ApiError::new(format!("no plugin {pid}; plugin_list shows them")))?;
    let decl = plugin
        .manifest
        .as_ref()
        .and_then(|m| m.commands.iter().find(|c| c.id == cid))
        .ok_or_else(|| ApiError::new(format!("{pid} has no command {cid}")))?;
    let given = a.numbers("values").unwrap_or_default();
    let values: Vec<f32> = decl
        .params
        .iter()
        .enumerate()
        .map(|(i, p)| given.get(i).map_or(p.default_value(), |v| *v as f32))
        .collect();
    if ui.plugin_busy() {
        return Err(ApiError::new("a plugin is still working; plugin_status"));
    }
    ui.message = None;
    ui.start_plugin_command(plugin, cid.to_string(), values);
    if !ui.plugin_busy() {
        return Err(ApiError::new(
            ui.message
                .take()
                .unwrap_or_else(|| "the plugin did not start".into()),
        ));
    }
    Ok(Out::json(json!({"ok": true, "state": "working"})))
}

fn plugin_status(ui: &mut Ui, _a: &Args) -> Result<Out, ApiError> {
    Ok(Out::json(
        json!({"working": ui.plugin_busy(), "message": ui.message.clone()}),
    ))
}

fn settings_get(ui: &mut Ui, _a: &Args) -> Result<Out, ApiError> {
    let s = &ui.settings;
    Ok(Out::json(json!({
        "theme": theme_code(s.theme),
        "look": s.look.key(),
        "resampling": s.resampling.code(),
        "undo_steps": s.undo_steps,
        "pixel_grid": match s.aids.pixel_grid {
            crate::settings::PixelGrid::Auto => "auto",
            crate::settings::PixelGrid::Always => "always",
            crate::settings::PixelGrid::Never => "never",
        },
        "autosave_minutes": s.autosave_minutes,
        "baseline_grid": s.aids.baseline_grid,
        "rulers": s.aids.rulers.iter().all(|r| *r),
        "guides": s.aids.guides,
        "guides_locked": s.aids.guides_locked,
        "grid": s.aids.grid,
        "grid_size": s.aids.grid_size,
        "grid_subdiv": s.aids.grid_subdiv,
        "snap": s.aids.snap.on,
        "snap_to_guides": s.aids.snap.to_guides,
        "snap_to_grid": s.aids.snap.to_grid,
        "snap_to_layers": s.aids.snap.to_layers,
        "snap_to_canvas": s.aids.snap.to_canvas,
        "snap_to_spacing": s.aids.snap.to_spacing,
    })))
}

fn theme_code(t: crate::theme::ThemeChoice) -> &'static str {
    use crate::theme::ThemeChoice::*;
    match t {
        System => "system",
        Dark => "dark",
        Light => "light",
        HighContrast => "high_contrast",
    }
}

fn settings_set(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    use crate::settings::PixelGrid;
    use crate::theme::ThemeChoice::*;
    let mut s = ui.settings.clone();
    let mut changed = Vec::new();
    if let Some(t) = a.text("theme") {
        s.theme = match t {
            "dark" => Dark,
            "light" => Light,
            "high_contrast" => HighContrast,
            _ => System,
        };
        changed.push("theme");
    }
    if let Some(l) = a.text("look").and_then(crate::theme::Look::parse) {
        s.look = l;
        changed.push("look");
    }
    if let Some(r) = a
        .text("resampling")
        .and_then(nvp_core::Resampler::from_code)
    {
        s.resampling = r;
        changed.push("resampling");
    }
    if let Some(n) = a.int("undo_steps") {
        s.undo_steps = n.clamp(10, 5000) as u32;
        changed.push("undo_steps");
    }
    if let Some(g) = a.text("pixel_grid") {
        s.aids.pixel_grid = match g {
            "always" => PixelGrid::Always,
            "never" => PixelGrid::Never,
            _ => PixelGrid::Auto,
        };
        changed.push("pixel_grid");
    }
    if let Some(on) = a.flag("baseline_grid") {
        s.aids.baseline_grid = on;
        changed.push("baseline_grid");
    }
    if let Some(m) = a.text("autosave_minutes").and_then(|v| v.parse().ok()) {
        s.autosave_minutes = m;
        changed.push("autosave_minutes");
    }
    if let Some(on) = a.flag("rulers") {
        s.aids.rulers = [on; crate::persona::Persona::COUNT];
        changed.push("rulers");
    }
    for (key, slot) in [
        ("guides", &mut s.aids.guides),
        ("guides_locked", &mut s.aids.guides_locked),
        ("grid", &mut s.aids.grid),
        ("snap", &mut s.aids.snap.on),
        ("snap_to_guides", &mut s.aids.snap.to_guides),
        ("snap_to_grid", &mut s.aids.snap.to_grid),
        ("snap_to_layers", &mut s.aids.snap.to_layers),
        ("snap_to_canvas", &mut s.aids.snap.to_canvas),
        ("snap_to_spacing", &mut s.aids.snap.to_spacing),
    ] {
        if let Some(v) = a.flag(key) {
            *slot = v;
            changed.push(key);
        }
    }
    if let Some(n) = a.int("grid_size") {
        s.aids.grid_size = n.clamp(2, 2000) as u32;
        changed.push("grid_size");
    }
    if let Some(n) = a.int("grid_subdiv") {
        s.aids.grid_subdiv = n.clamp(1, 20) as u32;
        changed.push("grid_subdiv");
    }
    if changed.is_empty() {
        return Err(ApiError::new("give at least one setting"));
    }
    ui.set_preferences(s);
    Ok(Out::json(json!({"ok": true, "changed": changed})))
}
