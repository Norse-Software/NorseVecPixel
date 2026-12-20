//! The program itself: personas, tools and macros.

use serde_json::json;

use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;
use crate::persona::{Persona, Tool};

pub static SPECS: &[Spec] = &[
    Spec {
        name: "persona_set",
        group: Group::View,
        summary: "Switch persona (Vector, Pixel, Layout, Effects).",
        help: "A persona decides which tools and panels are shown. The first tool of the \
               persona becomes the active tool. The AI and export commands (file_export, export_run, \
               slices) work in any persona.",
        params: &[Param::req(
            "persona",
            Ty::Enum(&["Vector", "Pixel", "Layout", "Effects"]),
            "The persona.",
        )],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: persona_set,
    },
    Spec {
        name: "tool_list",
        group: Group::View,
        summary: "List the tools of the current persona and the active tool.",
        help: "Tool names are the ones tool_set takes: \"tools\" is the column people see, \
               \"more\" the persona's tools left out of it. Mouse tools only matter for people \
               watching: agents change the document through commands, not through tools.",
        params: &[],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: tool_list,
    },
    Spec {
        name: "tool_set",
        group: Group::View,
        summary: "Choose the active tool (so a person watching can continue with it).",
        help: "The tool must be shown in the current persona (tool_list).",
        params: &[Param::req("tool", Ty::Str, "Tool name from tool_list.")],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: tool_set,
    },
    Spec {
        name: "macro_list",
        group: Group::Edit,
        summary: "List the saved macros (name and number of steps).",
        help: "Macros are recorded by the user in Document > Macros and kept in the macro \
               folder. Steps work on the whole picture, not on layer ids.",
        params: &[],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: macro_list,
    },
    Spec {
        name: "macro_play",
        group: Group::Edit,
        summary: "Run a saved macro on the open document.",
        help: "One undo step. A macro that fails leaves the document as it was.",
        params: &[Param::req("name", Ty::Str, "Macro name from macro_list.")],
        needs_doc: true,
        changes_doc: true,
        destructive: true,
        handler: macro_play,
    },
];

fn persona_set(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let want = a.text("persona").unwrap_or("");
    let p = Persona::from_label(want)
        .filter(|p| p.label() == want)
        .ok_or_else(|| ApiError::new(format!("unknown persona {want}")))?;
    ui.persona = p;
    ui.tool = ui.persona_tools(p).first().copied().unwrap_or_default();
    Ok(Out::json(json!({"ok": true, "tool": ui.tool.id()})))
}

fn tool_list(ui: &mut Ui, _a: &Args) -> Result<Out, ApiError> {
    let tools: Vec<String> = ui
        .persona_tools(ui.persona)
        .iter()
        .map(|t| t.id())
        .collect();
    let shown = ui.persona_tools(ui.persona);
    let more: Vec<String> = ui
        .persona
        .tools()
        .iter()
        .chain(ui.persona.more_tools())
        .filter(|t| !shown.contains(t))
        .map(|t| t.id())
        .collect();
    Ok(Out::json(
        json!({"persona": ui.persona.label(), "active": ui.tool.id(), "tools": tools, "more": more}),
    ))
}

fn tool_set(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let name = a.text("tool").unwrap_or("");
    let tool = Tool::from_id(name)
        .ok_or_else(|| ApiError::new(format!("unknown tool {name}; tool_list shows the tools")))?;
    if !ui.persona_offers(ui.persona, tool) {
        return Err(ApiError::new(format!(
            "{name} is not a tool of the {} persona; persona_set first or pick from tool_list",
            ui.persona.label()
        )));
    }
    ui.tool = tool;
    Ok(Out::ok("ok"))
}

fn macro_list(ui: &mut Ui, _a: &Args) -> Result<Out, ApiError> {
    let list: Vec<_> = ui
        .macro_library()
        .iter()
        .map(|(_, m)| json!({"name": m.name, "steps": m.steps.len()}))
        .collect();
    Ok(Out::json(json!({"macros": list})))
}

fn macro_play(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let name = a.text("name").unwrap_or("");
    let found = ui
        .macro_library()
        .iter()
        .find(|(_, m)| m.name.eq_ignore_ascii_case(name))
        .map(|(_, m)| m.clone())
        .ok_or_else(|| ApiError::new(format!("no macro called {name}; macro_list shows them")))?;
    ui.message = None;
    ui.api_run(|ui| ui.play_macro(&found))?;
    Ok(Out::ok("done"))
}
