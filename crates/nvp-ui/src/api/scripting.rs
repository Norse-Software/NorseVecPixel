//! Scripts for agents: run a whole script (loops, variables, conditions over registry commands)
//! in one call, check one, and use the person's saved scripts. The language is in
//! `crate::script`; every command a script calls is checked against the agent's own groups.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;
use crate::script::{self, Limits, Outcome, Script};
use crate::scriptui::UiHost;

pub static SPECS: &[Spec] = &[
    Spec {
        name: "script_run",
        group: Group::Read,
        summary: "Run a script: many commands with variables, loops and conditions, in one call.",
        help: "A script is JSON: a list of statements. A call is {\"name\": \"shape_add\", \
               \"args\": {...}, \"as\": \"var\", \"try\": true}; the others are {\"let\": {\"x\": \
               1}}, {\"if\": \"x > 3\", \"then\": [...], \"else\": [...]}, {\"for\": \"i\", \
               \"from\": 1, \"to\": 10, \"do\": [...]}, {\"for\": \"item\", \"in\": \"list\", \"do\": \
               [...]}, {\"while\": \"cond\", \"do\": [...]}, {\"print\": ...}, {\"fail\": ...}, \
               {\"break\": true}, {\"continue\": true}. In args and let, a text starting with = is \
               an expression (\"=i * 20 + 5\") and ${...} inside a text is replaced \
               (\"Star ${i}\"); conditions and loop bounds are always expressions. Functions: \
               len abs floor ceil round sqrt sin cos atan2 pi min max str num int range keys \
               contains join split append get hex rand upper lower. Every command the script \
               calls is checked against your groups like your own calls; tx_*, history_*, \
               script_run, plugin_run and render_screenshot cannot be called from a script. \
               The whole run is ONE undo step (inside your open transaction if there is one); \
               when it fails, everything it did is undone unless keep=true. Answers ok, calls, \
               steps, ms, printed (the last 200 lines), result (the variable result, if set), \
               vars (when vars=true; values over 64 KB left out) and error.",
        params: &[
            Param::opt(
                "script",
                Ty::Str,
                "The script as JSON text (a list of statements, or {\"name\", \"vars\", \"script\"}).",
            ),
            Param::opt(
                "saved",
                Ty::Str,
                "Instead of script: the name of a script the person saved (script_list).",
            ),
            Param::opt(
                "keep",
                Ty::Bool,
                "Keep what a failing script did instead of undoing it (default false).",
            ),
            Param::opt(
                "keep_going",
                Ty::Bool,
                "A failing call does not stop the script (default false; use \"try\" on one call instead where you can).",
            ),
            Param::opt(
                "max_calls",
                Ty::Int {
                    min: 1,
                    max: 100_000,
                },
                "The most command calls (default 100000).",
            ),
            Param::opt(
                "max_seconds",
                Ty::Int { min: 1, max: 600 },
                "The longest the script may run (default 60). The program does nothing else meanwhile.",
            ),
            Param::opt(
                "vars",
                Ty::Bool,
                "Answer with all variables (default false).",
            ),
        ],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: script_run,
    },
    Spec {
        name: "script_check",
        group: Group::Read,
        summary: "Check a script without running it.",
        help: "Reads the script and checks that every command it calls exists. Answers ok, \
               statements and commands (the commands it calls), or the first mistake with the \
               number of the statement.",
        params: &[Param::req("script", Ty::Str, "The script as JSON text.")],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: script_check,
    },
    Spec {
        name: "script_list",
        group: Group::Read,
        summary: "The scripts the person saved (Plugins > Scripts).",
        help: "Answers the names of the saved scripts, to run with script_run saved=<name>, \
               and the text of one when name is given.",
        params: &[Param::opt(
            "name",
            Ty::Str,
            "A saved script whose text to answer with.",
        )],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: script_list,
    },
    Spec {
        name: "script_save",
        group: Group::Settings,
        summary: "Save a script in the person's scripts folder.",
        help: "Checks the script and saves it as <name>.json in the scripts folder (the name \
               is made of letters, digits, - and _). Replaces a saved script of the same name.",
        params: &[
            Param::req("name", Ty::Str, "The name to save it under."),
            Param::req("script", Ty::Str, "The script as JSON text."),
        ],
        needs_doc: false,
        changes_doc: false,
        destructive: true,
        handler: script_save,
    },
];

fn text_of(ui: &mut Ui, a: &Args) -> Result<String, ApiError> {
    match (a.text("script"), a.text("saved")) {
        (Some(_), Some(_)) => Err(ApiError::new("give script or saved, not both")),
        (Some(t), None) => Ok(t.to_string()),
        (None, Some(name)) => {
            let dir = ui
                .scripts
                .dir()
                .ok_or_else(|| ApiError::new("there is no scripts folder"))?;
            crate::scriptui::load(&dir, name).map_err(ApiError::new)
        }
        (None, None) => Err(ApiError::new("give the script, or saved=<name>")),
    }
}

fn script_run(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let text = text_of(ui, a)?;
    let parsed = Script::parse(&text).map_err(ApiError::new)?;
    parsed
        .check_commands(|c| super::find(c).is_some())
        .map_err(ApiError::new)?;
    if ui.scripts.running.is_some() {
        return Err(ApiError::new("a script is running in the program's window"));
    }
    let limits = Limits {
        calls: a.int("max_calls").unwrap_or(100_000) as u64,
        time: Duration::from_secs(a.int("max_seconds").unwrap_or(60) as u64),
        ..Limits::default()
    };
    let keep = a.flag("keep").unwrap_or(false);
    // The agent's own groups: a script can do nothing its caller cannot.
    let groups = ui.settings.agents_groups | Group::Read.bit();
    let own_tx = ui.api.tx.is_none();
    if own_tx {
        ui.api_begin_tx("script")?;
    }
    // Inside the agent's own transaction, what the script does can be taken back alone.
    let mark = ui.api.tx.as_ref().map_or(0, |t| t.cmds.len());
    let started = Instant::now();
    let mut host = UiHost {
        ui: &mut *ui,
        groups,
        printed: Vec::new(),
        failures: Vec::new(),
    };
    let mut run = script::Run::new(&parsed, limits);
    run.keep_going = a.flag("keep_going").unwrap_or(false);
    let outcome = run
        .resume(&mut host, None)
        .cloned()
        .unwrap_or(Outcome::Done);
    let (printed, failures) = (host.printed, host.failures);
    let ms = started.elapsed().as_secs_f64() * 1000.0;
    let ok = outcome == Outcome::Done;
    if !ok && !keep {
        // Take back only what the script did.
        if let Some(tx) = &mut ui.api.tx {
            let mark = mark.min(tx.cmds.len());
            let mut done = tx.cmds.split_off(mark);
            for c in done.iter_mut().rev() {
                let _ = c.revert(&mut ui.doc);
            }
        }
    }
    if own_tx {
        let n = ui.api.tx.as_ref().map_or(0, |t| t.cmds.len());
        if let Some(tx) = ui.api.tx.take()
            && n > 0
        {
            let label = if parsed.name.is_empty() {
                "Agent: script".to_string()
            } else {
                format!("Agent: script {}", parsed.name)
            };
            ui.history
                .record(Box::new(nvp_core::Batch::applied(label, tx.cmds)));
        }
    }
    ui.forget_document_caches();
    let skip = printed.len().saturating_sub(200);
    let mut answer = json!({
        "ok": ok,
        "calls": run.calls,
        "steps": run.steps(),
        "ms": (ms * 10.0).round() / 10.0,
        "printed": &printed[skip..],
        "result": run.var("result").cloned().unwrap_or(Value::Null),
    });
    if a.flag("vars").unwrap_or(false) {
        answer["vars"] = run.vars_object(64 * 1024);
    }
    if !failures.is_empty() {
        answer["failed_calls"] = json!(failures.iter().take(50).collect::<Vec<_>>());
    }
    match outcome {
        Outcome::Done => {}
        Outcome::Failed(e) => {
            answer["error"] = json!(e);
            answer["undone"] = json!(!keep);
        }
        Outcome::Stopped => answer["error"] = json!("stopped"),
    }
    Ok(Out::json(answer))
}

fn script_check(_ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let parsed = Script::parse(a.text("script").unwrap_or("")).map_err(ApiError::new)?;
    parsed
        .check_commands(|c| super::find(c).is_some())
        .map_err(ApiError::new)?;
    Ok(Out::json(json!({
        "ok": true,
        "statements": parsed.statements,
        "commands": parsed.commands(),
    })))
}

fn script_list(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let names = ui.scripts.saved().to_vec();
    let mut answer = json!({"scripts": names});
    if let Some(name) = a.text("name") {
        let dir = ui
            .scripts
            .dir()
            .ok_or_else(|| ApiError::new("there is no scripts folder"))?;
        answer["text"] = json!(crate::scriptui::load(&dir, name).map_err(ApiError::new)?);
    }
    Ok(Out::json(answer))
}

fn script_save(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let dir = ui
        .scripts
        .dir()
        .ok_or_else(|| ApiError::new("there is no scripts folder"))?;
    let file = crate::scriptui::save(
        &dir,
        a.text("name").unwrap_or(""),
        a.text("script").unwrap_or(""),
    )
    .map_err(ApiError::new)?;
    ui.scripts.forget_saved();
    Ok(Out::json(json!({"ok": true, "file": file})))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::app::Ui;

    fn ui() -> Ui {
        let mut ui = Ui::demo();
        crate::api::test_link(&mut ui);
        ui
    }

    #[test]
    fn script_run_runs_loops_over_the_registry_as_one_undo_step() {
        let mut ui = ui();
        let before = ui.doc.walk().len();
        let steps = ui.history.len();
        let script = json!([
            {"let": {"made": []}},
            {"for": "i", "from": 1, "to": 3, "do": [
                {"name": "layer_add_pixel", "args": {"name": "Layer ${i}"}, "as": "r"},
                {"let": {"made": "=append(made, r.layer)"}}
            ]},
            {"if": "len(made) == 3", "then": [{"print": "three"}], "else": [{"fail": "wrong"}]},
            {"let": {"result": "=len(made)"}}
        ]);
        let out = ui
            .api_dispatch("script_run", json!({"script": script.to_string()}))
            .unwrap();
        assert_eq!(out.value["ok"], true, "{}", out.value);
        assert_eq!(out.value["calls"], 3);
        assert_eq!(out.value["result"], 3);
        assert_eq!(out.value["printed"], json!(["three"]));
        assert_eq!(ui.doc.walk().len(), before + 3);
        assert_eq!(ui.history.len(), steps + 1, "one step");
        ui.undo();
        assert_eq!(ui.doc.walk().len(), before);
    }

    #[test]
    fn a_failing_script_is_undone_unless_kept_and_inside_a_transaction_only_its_part() {
        let mut ui = ui();
        let before = ui.doc.walk().len();
        let script = json!([
            {"name": "layer_add_pixel", "args": {"name": "A"}},
            {"name": "layer_set_opacity", "args": {"layer": "no such layer", "opacity": 0.5}}
        ])
        .to_string();
        let out = ui
            .api_dispatch("script_run", json!({"script": script}))
            .unwrap();
        assert_eq!(out.value["ok"], false);
        assert!(
            out.value["error"].as_str().unwrap().contains("statement 2"),
            "{}",
            out.value
        );
        assert_eq!(ui.doc.walk().len(), before, "undone");
        let out = ui
            .api_dispatch("script_run", json!({"script": script, "keep": true}))
            .unwrap();
        assert_eq!(out.value["undone"], false);
        assert_eq!(ui.doc.walk().len(), before + 1, "kept");
        // Inside an agent's transaction: the agent's own change stays, the script's goes.
        ui.api_dispatch("tx_begin", json!({"label": "Agent work"}))
            .unwrap();
        ui.api_dispatch("layer_add_pixel", json!({"name": "Mine"}))
            .unwrap();
        ui.api_dispatch("script_run", json!({"script": script}))
            .unwrap();
        ui.api_dispatch("tx_commit", json!({})).unwrap();
        assert_eq!(ui.doc.walk().len(), before + 2);
        // try: a failing call is a value the script can look at.
        let tried = json!([
            {"name": "layer_set_opacity", "args": {"layer": "nope", "opacity": 1}, "as": "r", "try": true},
            {"let": {"result": "=r.ok == false && len(r.error) > 0"}}
        ]);
        let out = ui
            .api_dispatch("script_run", json!({"script": tried.to_string()}))
            .unwrap();
        assert_eq!(out.value["result"], true, "{}", out.value);
    }

    #[test]
    fn scripts_cannot_do_more_than_their_caller_and_bad_scripts_are_refused() {
        let mut ui = ui();
        ui.settings.agents_groups = crate::api::Group::Read.bit();
        let out = ui
            .api_dispatch(
                "script_run",
                json!({"script": r#"[{"name": "layer_add_pixel"}]"#}),
            )
            .unwrap();
        assert!(
            out.value["error"].as_str().unwrap().contains("not allowed"),
            "{}",
            out.value
        );
        crate::api::test_link(&mut ui);
        for (bad, why) in [
            ("not json", "JSON"),
            (r#"[{"name": "no_such_thing"}]"#, "not a command"),
            (r#"[{"while": "true"}]"#, ""),
            (r#"[{"break": true}]"#, "inside a loop"),
            (r#"[{"let": {"1x": 1}}]"#, "variable name"),
            (r#"[{"name": "x", "let": {}}]"#, "cannot be"),
        ] {
            let r = ui.api_dispatch("script_check", json!({"script": bad}));
            if why.is_empty() {
                assert!(r.is_ok());
            } else {
                let e = r.err().expect(bad).0;
                assert!(e.contains(why), "{bad}: {e}");
            }
        }
        // A script cannot start itself, steer transactions or undo.
        let out = ui
            .api_dispatch(
                "script_run",
                json!({"script": r#"[{"name": "script_run", "args": {"script": "[]"}}]"#}),
            )
            .unwrap();
        assert!(
            out.value["error"]
                .as_str()
                .unwrap()
                .contains("cannot be used")
        );
        // Bounded: an endless loop stops at its call limit or its step limit.
        let out = ui
            .api_dispatch(
                "script_run",
                json!({"script": r#"[{"while": "true", "do": [{"name": "doc_describe"}]}]"#, "max_calls": 50}),
            )
            .unwrap();
        assert_eq!(out.value["calls"], 50);
        assert!(out.value["error"].as_str().unwrap().contains("50"));
        let out = ui
            .api_dispatch(
                "script_run",
                json!({"script": r#"[{"while": "true", "do": []}]"#, "max_seconds": 1}),
            )
            .unwrap();
        assert!(out.value["error"].as_str().is_some(), "{}", out.value);
    }

    #[test]
    fn saved_scripts_are_listed_saved_and_run_by_name() {
        let mut ui = ui();
        let dir = std::env::temp_dir().join(format!("nvp-api-scripts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        ui.scripts.dir_override = Some(dir.clone());
        let r = ui.api_dispatch(
            "script_save",
            json!({"name": "two layers", "script": r#"[{"name": "layer_add_pixel"}, {"name": "layer_add_pixel"}]"#}),
        );
        assert_eq!(r.unwrap().value["file"], "two-layers.json");
        let out = ui
            .api_dispatch("script_list", json!({"name": "two-layers"}))
            .unwrap();
        assert_eq!(out.value["scripts"], json!(["two-layers"]));
        assert!(
            out.value["text"]
                .as_str()
                .unwrap()
                .contains("layer_add_pixel")
        );
        let before = ui.doc.walk().len();
        let out = ui
            .api_dispatch("script_run", json!({"saved": "two-layers"}))
            .unwrap();
        assert_eq!(out.value["ok"], true);
        assert_eq!(ui.doc.walk().len(), before + 2);
        assert!(
            ui.api_dispatch("script_save", json!({"name": "x", "script": "[{}]"}))
                .is_err()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 10 000 registry calls from one script, and how long they take.
    /// `cargo test --release -p nvp-ui script_perf -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn script_perf_ten_thousand_calls() {
        let mut ui = ui();
        let id = ui
            .api_dispatch("layer_add_pixel", json!({"name": "Target"}))
            .unwrap()
            .value["layer"]
            .clone();
        for (what, body) in [
            ("doc_describe (read)", json!({"name": "doc_describe"})),
            (
                "layer_set_opacity (edit)",
                json!({"name": "layer_set_opacity", "args": {"layer": id, "opacity": "=(i % 100) / 100"}}),
            ),
        ] {
            let script = json!([{"for": "i", "from": 1, "to": 10_000, "do": [body]}]);
            let t = std::time::Instant::now();
            let out = ui
                .api_dispatch(
                    "script_run",
                    json!({"script": script.to_string(), "max_seconds": 600}),
                )
                .unwrap();
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            assert_eq!(out.value["calls"], 10_000, "{}", out.value);
            assert_eq!(out.value["ok"], true, "{}", out.value);
            println!(
                "10 000 x {what}: {ms:.1} ms in all, {:.2} us per call, {} steps",
                ms * 1000.0 / 10_000.0,
                out.value["steps"]
            );
            // The same command called directly, to see what the script itself adds.
            let (name, args) = (
                body["name"].as_str().unwrap().to_string(),
                body.get("args").cloned().unwrap_or(json!({})),
            );
            let args = if name == "layer_set_opacity" {
                json!({"layer": id, "opacity": 0.5})
            } else {
                args
            };
            let t = std::time::Instant::now();
            for _ in 0..1000 {
                ui.api_dispatch(&name, args.clone()).unwrap();
            }
            println!(
                "  direct api_dispatch of {name}: {:.2} us per call",
                t.elapsed().as_secs_f64() * 1000.0
            );
        }
        let layer = ui.doc.layer(nvp_core::LayerId(id.as_u64().unwrap() as u32));
        assert_eq!(layer.unwrap().opacity, 0.5, "the edits really ran");
        let script =
            json!([{"for": "i", "from": 1, "to": 100_000, "do": [{"let": {"x": "=i * 2 + 1"}}]}]);
        let t = std::time::Instant::now();
        let out = ui
            .api_dispatch("script_run", json!({"script": script.to_string()}))
            .unwrap();
        println!(
            "100 000 loop turns with one let each (no calls): {:.1} ms, {} steps",
            t.elapsed().as_secs_f64() * 1000.0,
            out.value["steps"]
        );
    }
}
