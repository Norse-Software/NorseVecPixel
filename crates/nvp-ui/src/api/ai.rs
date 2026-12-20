//! AI services. An agent can only PREPARE a request: the program shows its confirmation
//! window (service, address, model, the exact picture and text), and nothing is sent until
//! the person presses Send there. `ai_status` tells the agent how it went.
//!
//! Headless (`norsevecpixel --mcp --allow-ai`) there is no window and the OPERATOR who started
//! the program with `--allow-ai` stands in for the person: a prepared request is sent at once
//! (`submit`), with the keys the operator gave in environment variables.

use serde_json::json;

use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::aiui::{Confirm, JobKind, MAX_VARIATIONS, host_of};
use crate::app::Ui;
use nvp_ai::AiRequest;

pub static SPECS: &[Spec] = &[
    Spec {
        name: "ai_services",
        group: Group::Ai,
        summary: "List the AI services, what each can do, and which one is chosen.",
        help: "Shows whether a key is stored (never the key). Keys and the choice of service \
               are set by the person in Layer > AI Image.",
        params: &[],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: ai_services,
    },
    Spec {
        name: "ai_generate_image",
        group: Group::Ai,
        summary: "Ask the chosen AI service for a picture; it becomes a new layer.",
        help: "This only prepares the request. The person sees a confirmation window and must \
               press Send; call ai_status to see when it is done. Costs may apply to the \
               person's account.",
        params: &[
            Param::req(
                "prompt",
                Ty::Str,
                "What the picture shows (up to 4000 characters).",
            ),
            Param::opt(
                "count",
                Ty::Int { min: 1, max: 4 },
                "Variations: how many pictures one confirmation asks for (default 1). Each is a \
                 separate request the service may bill separately; all become layers in one undo step.",
            ),
        ],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: ai_generate_image,
    },
    Spec {
        name: "ai_describe",
        group: Group::Ai,
        summary: "Ask the chosen AI service to describe a layer or the whole picture.",
        help: "Prepares the request; the person confirms. The words come back in ai_status. \
               Without a layer the whole picture is described. Nothing in the document changes.",
        params: &[Param::opt(
            "layer",
            Ty::Layer,
            "Describe this layer; leave out for the whole picture.",
        )],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: ai_describe,
    },
    Spec {
        name: "ai_remove_background",
        group: Group::Ai,
        summary: "Ask the AI service to cut out the subject of a layer (becomes a layer mask).",
        help: "Needs a service that supports it (Stability). Prepares the request; the person \
               confirms. Nothing is destroyed: the result is a mask.",
        params: &[Param::req(
            "layer",
            Ty::Layer,
            "A plain pixel layer without a mask.",
        )],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: ai_remove_background,
    },
    Spec {
        name: "ai_history_list",
        group: Group::Ai,
        summary: "List the AI requests of earlier runs (newest first, at most 50).",
        help: "Each entry has an id, the service, model, kind of request, the text, the time \
               (seconds since 1970), how it ended (done, failed, cancelled) and whether its \
               picture is still kept in memory for the window's Place again. Keys and pictures \
               are never listed.",
        params: &[],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: ai_history_list,
    },
    Spec {
        name: "ai_history_delete",
        group: Group::Ai,
        summary: "Delete one entry of the AI history, or all of them.",
        help: "Give an id from ai_history_list, or all=true to clear the list. This only \
               forgets the record; nothing in the document changes.",
        params: &[
            Param::opt(
                "id",
                Ty::Int {
                    min: 1,
                    max: i64::MAX,
                },
                "The entry to delete.",
            ),
            Param::opt("all", Ty::Bool, "Delete every entry."),
        ],
        needs_doc: false,
        changes_doc: false,
        destructive: true,
        handler: ai_history_delete,
    },
    Spec {
        name: "ai_prompt_list",
        group: Group::Ai,
        summary: "List the saved prompts of the prompt library.",
        help: "Names and texts, in the order they were saved. At most 100 prompts of 4000 \
               characters.",
        params: &[],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: ai_prompt_list,
    },
    Spec {
        name: "ai_prompt_save",
        group: Group::Ai,
        summary: "Save a prompt under a name (a name already there is replaced), or rename one.",
        help: "With rename_from, the prompt of that name gets the new name and keeps its text. \
               Without it, text is required and is saved under name. Names are 60 characters \
               at most, case does not matter.",
        params: &[
            Param::req("name", Ty::Str, "The name to save under."),
            Param::opt("text", Ty::Str, "The prompt (up to 4000 characters)."),
            Param::opt(
                "rename_from",
                Ty::Str,
                "Rename this saved prompt to name instead.",
            ),
        ],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: ai_prompt_save,
    },
    Spec {
        name: "ai_prompt_delete",
        group: Group::Ai,
        summary: "Delete a saved prompt.",
        help: "Names are matched without regard to case.",
        params: &[Param::req("name", Ty::Str, "The prompt's name.")],
        needs_doc: false,
        changes_doc: false,
        destructive: true,
        handler: ai_prompt_delete,
    },
    Spec {
        name: "ai_status",
        group: Group::Ai,
        summary: "What the AI part is doing: idle, confirming (waiting for the person) or working.",
        help: "Also returns the last description and the program's last message.",
        params: &[],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: ai_status,
    },
];

fn ai_services(ui: &mut Ui, _a: &Args) -> Result<Out, ApiError> {
    let chosen = ui.settings.ai_provider.clone();
    let list: Vec<_> = nvp_ai::providers()
        .iter()
        .map(|p| {
            let i = p.info();
            let key = if i.needs_key {
                ui.ai_services.keys.get(i.id).ok().flatten().is_some()
            } else {
                true
            };
            json!({
                "id": i.id,
                "name": i.name,
                "actions": i.actions.iter().map(|a| format!("{a:?}")).collect::<Vec<_>>(),
                "key_stored": key,
                "chosen": i.id == chosen,
            })
        })
        .collect();
    Ok(Out::json(json!({"services": list})))
}

fn busy(ui: &Ui) -> Result<(), ApiError> {
    if ui.ai.api_state().0 != "idle" {
        return Err(ApiError::new(
            "an AI request is already waiting or running; ai_status shows it",
        ));
    }
    Ok(())
}

/// The chosen service must offer the action; the window greys the button, the API says why.
fn can(ui: &Ui, action: nvp_ai::Action) -> Result<(), ApiError> {
    let id = &ui.settings.ai_provider;
    let p = nvp_ai::provider(id).ok_or_else(|| {
        ApiError::new("no AI service is chosen: the person picks one in Layer > AI Image")
    })?;
    if !p.info().actions.contains(&action) {
        return Err(ApiError::new(format!(
            "{} cannot do this; ai_services shows what each service offers",
            p.info().name
        )));
    }
    Ok(())
}

fn ai_generate_image(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    busy(ui)?;
    can(ui, nvp_ai::Action::TextToImage)?;
    let prompt = a.text("prompt").unwrap_or("").trim().to_string();
    if prompt.is_empty() {
        return Err(ApiError::new("the prompt is empty"));
    }
    if prompt.chars().count() > crate::aistore::MAX_PROMPT_CHARS {
        return Err(ApiError::new(format!(
            "the prompt is longer than {} characters",
            crate::aistore::MAX_PROMPT_CHARS
        )));
    }
    let count = a
        .int("count")
        .unwrap_or(1)
        .clamp(1, i64::from(MAX_VARIATIONS)) as u32;
    let id = ui.settings.ai_provider.clone();
    let config = ui.ai_config(&id).ok_or_else(|| {
        ApiError::new("no AI service is chosen: the person picks one in Layer > AI Image")
    })?;
    let side = ui.settings.ai_size;
    Ok(submit(
        ui,
        Confirm {
            host: host_of(&config.endpoint),
            provider_id: id,
            config,
            request: AiRequest::TextToImage {
                prompt,
                width: side,
                height: side,
            },
            kind: JobKind::Picture,
            preview: None,
            subject: String::new(),
            count,
        },
    ))
}

/// Hands a prepared request over: to the person's confirmation window, or (headless with
/// `--allow-ai`) straight to the service.
pub(crate) fn submit(ui: &mut Ui, c: Confirm) -> Out {
    if ui.api.headless && ui.api.ai_auto_send {
        ui.ai_send(c);
        let started = ui.ai.api_state().0 == "working";
        return Out::json(json!({
            "ok": started,
            "state": if started { "working" } else { "idle" },
            "note": if started {
                "Sent to the service (the operator allowed AI with --allow-ai). Call ai_status to follow it."
            } else {
                "The request could not be sent; ai_status shows the message."
            },
        }));
    }
    ui.ai.ask(c);
    Out::json(json!({
        "ok": true,
        "state": "confirming",
        "note": "A confirmation window is open in the program. The person must press Send; call ai_status to follow it.",
    }))
}

fn ai_describe(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    busy(ui)?;
    can(ui, nvp_ai::Action::DescribeImage)?;
    let c = if let Some(v) = a.value("layer") {
        let id = super::value::resolve_layer(ui, v)?;
        ui.select_only(id);
        ui.prepare_describe_layer()
    } else {
        ui.prepare_describe_page()
    };
    match c {
        Some(c) => {
            ui.message = None;
            Ok(submit(ui, c))
        }
        None => {
            Err(ApiError::new(ui.message.take().unwrap_or_else(|| {
                "this service cannot describe pictures".into()
            })))
        }
    }
}

fn ai_remove_background(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    busy(ui)?;
    can(ui, nvp_ai::Action::RemoveBackground)?;
    let v = a
        .value("layer")
        .ok_or_else(|| ApiError::new("layer is required"))?;
    let id = super::value::resolve_layer(ui, v)?;
    ui.select_only(id);
    match ui.prepare_cutout() {
        Some(c) => {
            ui.message = None;
            Ok(submit(ui, c))
        }
        None => {
            Err(ApiError::new(ui.message.take().unwrap_or_else(|| {
                "this service cannot remove backgrounds".into()
            })))
        }
    }
}

fn ai_status(ui: &mut Ui, _a: &Args) -> Result<Out, ApiError> {
    let (state, words) = ui.ai.api_state();
    Ok(Out::json(json!({
        "state": state,
        "description": words,
        "message": ui.message.clone(),
    })))
}

fn ai_history_list(ui: &mut Ui, _a: &Args) -> Result<Out, ApiError> {
    let list: Vec<_> = ui
        .ai
        .store
        .history()
        .into_iter()
        .map(|e| {
            json!({
                "id": e.id,
                "service": e.provider,
                "model": e.model,
                "action": e.action,
                "prompt": e.prompt,
                "time": e.time,
                "status": e.status.word(),
                "error": match &e.status {
                    crate::aistore::Status::Failed(m) => Some(m.clone()),
                    _ => None,
                },
                "has_thumbnail": e.thumb.is_some(),
                "kept": ui.ai.is_kept(e.id),
            })
        })
        .collect();
    Ok(Out::json(json!({"entries": list})))
}

fn ai_history_delete(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    if a.flag("all").unwrap_or(false) {
        ui.ai.clear_history();
        return Ok(Out::json(json!({"ok": true, "cleared": true})));
    }
    let id = a
        .int("id")
        .ok_or_else(|| ApiError::new("give an id from ai_history_list, or all=true"))?;
    if !ui.ai.delete_history_entry(id as u64) {
        return Err(ApiError::new(format!(
            "no history entry has the id {id}; ai_history_list shows them"
        )));
    }
    Ok(Out::json(json!({"ok": true, "deleted": id})))
}

fn ai_prompt_list(ui: &mut Ui, _a: &Args) -> Result<Out, ApiError> {
    let list: Vec<_> = ui
        .ai
        .store
        .prompts()
        .into_iter()
        .map(|p| json!({"name": p.name, "text": p.text}))
        .collect();
    Ok(Out::json(json!({"prompts": list})))
}

fn ai_prompt_save(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let name = a.text("name").unwrap_or("");
    if let Some(from) = a.text("rename_from") {
        ui.ai
            .store
            .rename_prompt(from, name)
            .map_err(ApiError::new)?;
        return Ok(Out::json(json!({"ok": true, "renamed": name.trim()})));
    }
    let text = a
        .text("text")
        .ok_or_else(|| ApiError::new("text is required (or give rename_from)"))?;
    ui.ai.store.save_prompt(name, text).map_err(ApiError::new)?;
    Ok(Out::json(json!({"ok": true, "saved": name.trim()})))
}

fn ai_prompt_delete(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let name = a.text("name").unwrap_or("");
    if !ui.ai.store.delete_prompt(name) {
        return Err(ApiError::new(
            "no prompt has that name; ai_prompt_list shows them",
        ));
    }
    Ok(Out::json(json!({"ok": true, "deleted": name})))
}
