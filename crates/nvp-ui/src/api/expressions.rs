//! Expressions of the Effects persona for agents: set, read, switch on and off, check and
//! list. Every change is one undo step.

use serde_json::{Value as Json, json};

use nvp_core::anim::{Prop, expr, prop};

use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;

const PROP_HELP: &str = "The property, as in anim_set: position, anchor, scale, rotation, \
    skew, opacity, fill_opacity, filter/N, adjust/N, effect/<slot>/N, shape/fill_colour, \
    text/size and the others anim_get lists.";

const LANGUAGE: &str = "The language: numbers, lists of 2 to 4 numbers ([x, y]), + - * / % \
    ** (power), comparisons, && || !, c ? a : b, let name = ..., if (c) { .. } else { .. }; \
    the value is the last line's. Names: value (the keyed value), time (seconds), frame, fps, \
    duration, index, count, thisLayer, layer(\"Name\") or layer(index + 1) with .position \
    .scale .rotation .opacity .anchor .skew .prop(\"id\"), comp.width, comp.height. Functions: \
    wiggle(freq, amount, octaves, amount_per_octave, t), loopOut(\"cycle\"|\"pingpong\"|\
    \"offset\"|\"continue\"), loopIn(..), valueAtTime(t), key(n), keyTime(n), numKeys, \
    linear(t, t0, t1, a, b), ease, easeIn, easeOut, noise(x), random(), random(max), \
    random(min, max), seedRandom(n), sin cos tan asin acos atan atan2 sqrt pow exp log abs \
    floor ceil round sign fract mod min max clamp lerp smoothstep hypot, add sub mul div \
    length normalize dot cross rotate(point, degrees, centre), hslToRgb, rgb, \
    degreesToRadians, radiansToDegrees. Values use the program's units: opacity 0..1, scale \
    1 = 100 %, rotation in degrees, colours 0..1.";

pub static SPECS: &[Spec] = &[
    Spec {
        name: "expression_set",
        group: Group::Edit,
        summary: "Give a property an expression, or take it away (one undo step).",
        help: LANGUAGE,
        params: &[
            Param::req("layer", Ty::Layer, "The layer."),
            Param::req("prop", Ty::Str, PROP_HELP),
            Param::opt(
                "expression",
                Ty::Str,
                "The expression; empty or left out takes it away (the keys stay).",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: expression_set,
    },
    Spec {
        name: "expression_get",
        group: Group::Read,
        summary: "A property's expression, whether it is on, its value now and any problem.",
        help: "Answers expression (or null), on, value (what the property shows at the \
               playhead) and problem (a mistake, a missing layer, a cycle or a failure while \
               running, with line and column for mistakes in the text).",
        params: &[
            Param::req("layer", Ty::Layer, "The layer."),
            Param::req("prop", Ty::Str, PROP_HELP),
        ],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: expression_get,
    },
    Spec {
        name: "expression_enable",
        group: Group::Edit,
        summary: "Switch a property's expression on or off; it is kept (one undo step).",
        help: "Off, the property shows its keys again.",
        params: &[
            Param::req("layer", Ty::Layer, "The layer."),
            Param::req("prop", Ty::Str, PROP_HELP),
            Param::req("on", Ty::Bool, "On or off."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: expression_enable,
    },
    Spec {
        name: "expression_check",
        group: Group::Read,
        summary: "Check an expression without setting it.",
        help: "Answers ok, and either error (message, line, column) or reads (the layers it \
               names, the properties it reads) and uses_time. Give prop to check it as an \
               expression of that property (default position).",
        params: &[
            Param::req("expression", Ty::Str, "The expression."),
            Param::opt("prop", Ty::Str, PROP_HELP),
        ],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: expression_check,
    },
    Spec {
        name: "expression_list",
        group: Group::Read,
        summary: "Every expression of the document with its problems.",
        help: "Answers expressions (layer, prop, expression, on, problem) and problems (all \
               problems at the playhead).",
        params: &[],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: expression_list,
    },
];

fn prop_of(ui: &Ui, a: &Args, layer: nvp_core::LayerId) -> Result<Prop, ApiError> {
    let word = a.text("prop").unwrap_or_default();
    let p = Prop::parse(word)
        .ok_or_else(|| ApiError::new(format!("there is no property {word:?}; {PROP_HELP}")))?;
    if !prop::applies(&ui.doc, layer, p) {
        return Err(ApiError::new(format!(
            "{} does not apply to this layer",
            p.id()
        )));
    }
    Ok(p)
}

fn problem_json(p: &expr::Problem) -> Json {
    let kind = match p.kind {
        expr::ProblemKind::Syntax => "mistake",
        expr::ProblemKind::Link => "missing",
        expr::ProblemKind::Cycle => "cycle",
        expr::ProblemKind::Run => "running",
    };
    json!({
        "layer": p.layer.0,
        "prop": p.prop.id(),
        "kind": kind,
        "message": p.error.msg,
        "line": p.error.line,
        "column": p.error.col,
    })
}

fn expression_set(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let layer = a.layer(ui, "layer")?;
    let p = prop_of(ui, a, layer)?;
    let text = a.text("expression").filter(|t| !t.trim().is_empty());
    if let Some(t) = text
        && let Err(e) = expr::check(t, p)
    {
        return Err(ApiError::new(format!(
            "the expression has a mistake at {e}"
        )));
    }
    ui.expr_set(layer, p, text).map_err(ApiError::new)?;
    ui.anim_pose();
    let problem = ui.expr_problem_of(layer, p);
    Ok(Out::json(json!({
        "layer": layer.0,
        "prop": p.id(),
        "expression": text,
        "problem": problem.as_ref().map(problem_json),
        "value": ui.anim_value(layer, p).map(|v| v[..p.dims()].to_vec()),
    })))
}

fn expression_get(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let layer = a.layer(ui, "layer")?;
    let p = prop_of(ui, a, layer)?;
    ui.anim_pose();
    let tr = ui.doc.anim().track(layer, p);
    let text = tr.and_then(|t| t.expression.clone());
    let on = tr.is_some_and(|t| t.expression_on);
    let problem = ui.expr_problem_of(layer, p);
    Ok(Out::json(json!({
        "layer": layer.0,
        "prop": p.id(),
        "expression": text,
        "on": on,
        "value": ui.anim_value(layer, p).map(|v| v[..p.dims()].to_vec()),
        "problem": problem.as_ref().map(problem_json),
    })))
}

fn expression_enable(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let layer = a.layer(ui, "layer")?;
    let p = prop_of(ui, a, layer)?;
    let on = a.flag("on").unwrap_or(true);
    ui.expr_enable(layer, p, on).map_err(ApiError::new)?;
    ui.anim_pose();
    Ok(Out::json(json!({
        "layer": layer.0,
        "prop": p.id(),
        "on": on,
        "value": ui.anim_value(layer, p).map(|v| v[..p.dims()].to_vec()),
    })))
}

fn expression_check(_ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let text = a.text("expression").unwrap_or_default();
    let p = match a.text("prop") {
        Some(w) => {
            Prop::parse(w).ok_or_else(|| ApiError::new(format!("there is no property {w:?}")))?
        }
        None => Prop::Position,
    };
    Ok(Out::json(match expr::check(text, p) {
        Ok(info) => json!({
            "ok": true,
            "reads": info.layers,
            "props": info.props,
            "uses_time": info.uses_time,
        }),
        Err(e) => json!({
            "ok": false,
            "error": e.msg,
            "line": e.line,
            "column": e.col,
        }),
    }))
}

fn expression_list(ui: &mut Ui, _a: &Args) -> Result<Out, ApiError> {
    ui.anim_pose();
    let problems: Vec<expr::Problem> = ui.expr_problems().to_vec();
    let list: Vec<Json> = ui
        .doc
        .anim()
        .expressions()
        .map(|(l, p, text, on)| {
            let pr = problems.iter().find(|x| x.layer == l && x.prop == p);
            json!({
                "layer": l.0,
                "prop": p.id(),
                "expression": text,
                "on": on,
                "problem": pr.map(problem_json),
            })
        })
        .collect();
    Ok(Out::json(json!({
        "expressions": list,
        "problems": problems.iter().map(problem_json).collect::<Vec<_>>(),
    })))
}
