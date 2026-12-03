//! AI services. An agent can only PREPARE a request: the program shows its confirmation
//! window (service, address, model, the exact picture and text), and nothing is sent until
//! the person presses Send there. `ai_status` tells the agent how it went.
//!
//! Headless (`norsevecpixel --mcp --allow-ai`) there is no window and the OPERATOR who started
//! the program with `--allow-ai` stands in for the person: a prepared request is sent at once
//! (`submit`), with the keys the operator gave in environment variables.

use serde_json::json;

use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::aiui::{Confirm, JobKind, host_of};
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
        params: &[Param::req(
            "prompt",
            Ty::Str,
            "What the picture shows (up to 4000 characters).",
        )],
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
