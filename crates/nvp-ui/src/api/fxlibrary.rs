//! Agent commands of the effects library (`nvp_core::fxlib`): list the effects with their
//! settings, add one as a live filter layer and change its settings. Settings are given as
//! `"name=value"` texts (numbers, `#rrggbb` colours, a choice by its name or number,
//! true/false), so one parameter covers every effect's own table.

use nvp_core::fxlib::{Category, LIBRARY, PKind, PSpec};
use nvp_core::{AddFilterLayer, Filter, Fx, FxKind, SetFilter};
use serde_json::{Value, json};

use super::styling::{TARGET, USE_SELECTION, point_at};
use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;

const EFFECT_IDS: [&str; 26] = {
    let mut ids = [""; 26];
    let mut i = 0;
    while i < 26 {
        ids[i] = LIBRARY[i].id;
        i += 1;
    }
    ids
};
const CATEGORY_IDS: [&str; 6] = [
    "transition",
    "generate",
    "keying",
    "distort",
    "stylise",
    "particles",
];

const SETTINGS: Param = Param::opt(
    "settings",
    Ty::Strings,
    "Settings as \"name=value\" texts, e.g. [\"progress=0.5\", \"angle=30\", \
     \"color=#ff8000\", \"style=Blocks\"]. Names and ranges: effect_list. Values outside a \
     range are brought into it; an unknown name or an unreadable value is an error.",
);

pub static SPECS: &[Spec] = &[
    Spec {
        name: "effect_list",
        group: Group::Read,
        summary: "List the effects library (transitions, generators, keys, distortions, \
                  particles) with their settings.",
        help: "Each effect has an id, a category, what it does and its settings (name, kind, \
               range, default, choices). Use the ids with effect_add and the setting names with \
               effect_add / effect_set. Every number setting can be animated with anim_key \
               (property filter.N, N = its number in the list). Filter by category or by words.",
        params: &[
            Param::opt("category", Ty::Enum(&CATEGORY_IDS), "Only this category."),
            Param::opt(
                "search",
                Ty::Str,
                "Only effects whose name, id or description holds these words.",
            ),
        ],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: effect_list,
    },
    Spec {
        name: "effect_add",
        group: Group::Edit,
        summary: "Add a library effect as a live filter layer.",
        help: "A transition reveals the layers it filters as progress goes from 0 to 1 (put \
               it with target on the layer, and key progress). Generators draw over what is \
               below with their opacity; keys make colours transparent; particles are \
               simulated from the layer's own time. Returns the new layer's id.",
        params: &[
            Param::req("effect", Ty::Enum(&EFFECT_IDS), "The effect (effect_list)."),
            TARGET,
            Param::opt("name", Ty::Str, "Layer name (default: the effect's name)."),
            USE_SELECTION,
            SETTINGS,
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: effect_add,
    },
    Spec {
        name: "effect_set",
        group: Group::Edit,
        summary: "Change settings of a library effect layer (or put them back to standard).",
        help: "Only the settings given change. reset: true first puts every setting back to \
               its standard value (the effect's time is kept).",
        params: &[
            Param::req("layer", Ty::Layer, "The effect layer."),
            SETTINGS,
            Param::opt(
                "reset",
                Ty::Bool,
                "Put every setting back to its standard value first.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: effect_set,
    },
];

fn hex(c: [f32; 3]) -> String {
    let e = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", e(c[0]), e(c[1]), e(c[2]))
}

fn setting_json(slot: usize, spec: &PSpec) -> Value {
    let mut v = json!({"name": spec.id, "label": spec.label, "number": slot});
    let m = v.as_object_mut().expect("object");
    match spec.kind {
        PKind::Num { min, max, def } => {
            m.insert("kind".into(), json!("number"));
            m.insert("min".into(), json!(min));
            m.insert("max".into(), json!(max));
            m.insert("default".into(), json!(def));
        }
        PKind::Int { min, max, def } => {
            m.insert("kind".into(), json!("whole number"));
            m.insert("min".into(), json!(min));
            m.insert("max".into(), json!(max));
            m.insert("default".into(), json!(def));
        }
        PKind::Choice { options, def } => {
            m.insert("kind".into(), json!("choice"));
            m.insert("choices".into(), json!(options));
            m.insert("default".into(), json!(options[def as usize]));
        }
        PKind::Switch { def } => {
            m.insert("kind".into(), json!("switch"));
            m.insert("default".into(), json!(def));
        }
        PKind::Colour { def } => {
            m.insert("kind".into(), json!("colour"));
            m.insert("default".into(), json!(hex(def)));
        }
        PKind::Clock => {}
    }
    v
}

/// The settings of an effect by name (for layer_get and the answers here).
pub(super) fn fx_json(fx: &Fx) -> Value {
    let mut m = serde_json::Map::new();
    m.insert("kind".into(), json!(fx.kind.id()));
    for (slot, spec) in Fx::shown_params(fx.kind) {
        let v = match spec.kind {
            PKind::Num { .. } => json!(fx.p[slot]),
            PKind::Int { .. } => json!(fx.p[slot] as i64),
            PKind::Choice { options, .. } => {
                json!(options[(fx.p[slot].max(0.0) as usize).min(options.len() - 1)])
            }
            PKind::Switch { .. } => json!(fx.p[slot] >= 0.5),
            PKind::Colour { .. } => json!(hex([fx.p[slot], fx.p[slot + 1], fx.p[slot + 2]])),
            PKind::Clock => continue,
        };
        m.insert(spec.id.to_string(), v);
    }
    Value::Object(m)
}

/// Applies `"name=value"` texts to `fx`.
pub(crate) fn apply_settings(fx: &mut Fx, texts: &[&str]) -> Result<(), String> {
    for t in texts {
        let (name, value) = t
            .split_once('=')
            .ok_or_else(|| format!("\"{t}\" is not name=value"))?;
        let (name, value) = (name.trim(), value.trim());
        let (slot, spec) = Fx::slot(fx.kind, name)
            .filter(|(_, s)| s.shown())
            .ok_or_else(|| {
                format!(
                    "{} has no setting {name}; effect_list lists them",
                    fx.kind.id()
                )
            })?;
        let bad = || format!("{name}: cannot read \"{value}\"");
        match spec.kind {
            PKind::Num { .. } | PKind::Int { .. } => {
                let v: f32 = value.parse().map_err(|_| bad())?;
                if !v.is_finite() {
                    return Err(bad());
                }
                fx.p[slot] = spec.tame(v, 0);
            }
            PKind::Choice { options, .. } => {
                let i = options
                    .iter()
                    .position(|o| o.eq_ignore_ascii_case(value))
                    .or_else(|| value.parse::<usize>().ok().filter(|i| *i < options.len()))
                    .ok_or_else(|| format!("{name}: choose one of {}", options.join(", ")))?;
                fx.p[slot] = i as f32;
            }
            PKind::Switch { .. } => {
                let on = match value.to_ascii_lowercase().as_str() {
                    "true" | "on" | "yes" | "1" => true,
                    "false" | "off" | "no" | "0" => false,
                    _ => return Err(bad()),
                };
                fx.p[slot] = if on { 1.0 } else { 0.0 };
            }
            PKind::Colour { .. } => {
                let c = super::value::parse_color(value).ok_or_else(bad)?;
                for j in 0..3 {
                    fx.p[slot + j] = f32::from(c[j]) / 255.0;
                }
            }
            PKind::Clock => return Err(bad()),
        }
    }
    Ok(())
}

fn effect_list(_: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let category = a.text("category").and_then(Category::parse);
    let words: Vec<String> = a
        .text("search")
        .unwrap_or("")
        .split_whitespace()
        .map(str::to_lowercase)
        .collect();
    let list: Vec<Value> = LIBRARY
        .iter()
        .filter(|i| category.is_none_or(|c| i.category == c))
        .filter(|i| {
            let hay = format!("{} {} {}", i.id, i.label, i.help).to_lowercase();
            words.iter().all(|w| hay.contains(w.as_str()))
        })
        .map(|i| {
            let settings: Vec<Value> = Fx::shown_params(i.kind)
                .map(|(slot, s)| setting_json(slot, s))
                .collect();
            json!({
                "id": i.id,
                "name": i.label,
                "category": i.category.id(),
                "what": i.help,
                "settings": settings,
            })
        })
        .collect();
    Ok(Out::json(json!({"effects": list})))
}

fn effect_add(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.text("effect").unwrap_or("dissolve");
    let kind = FxKind::parse(id).ok_or_else(|| ApiError::new(format!("unknown effect {id}")))?;
    let mut fx = Fx::new(kind);
    apply_settings(&mut fx, &a.strings("settings").unwrap_or_default()).map_err(ApiError::new)?;
    point_at(ui, a)?;
    let name = a
        .text("name")
        .map_or_else(|| kind.info().label.to_string(), str::to_string);
    let new = ui
        .add_effect_layer_as(
            "New effect layer",
            move |parent| Box::new(AddFilterLayer::new(parent, name, Filter::Fx(fx))),
            true,
            a.flag("use_selection").unwrap_or(true),
        )
        .ok_or_else(|| {
            ApiError::new(
                ui.message
                    .clone()
                    .unwrap_or_else(|| "could not add the layer".into()),
            )
        })?;
    Ok(Out::json(
        json!({"ok": true, "layer": new.0, "settings": fx_json(&fx)}),
    ))
}

fn effect_set(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let Some(Filter::Fx(current)) = ui.doc.filter(id).copied() else {
        return Err(ApiError::new(format!(
            "layer {} is not a library effect layer (use filter_set for other filters)",
            id.0
        )));
    };
    let mut fx = current;
    if a.flag("reset") == Some(true) {
        fx = Fx::new(current.kind);
        if let Some(c) = Fx::clock_slot(current.kind) {
            fx.p[c] = current.p[c];
        }
    }
    apply_settings(&mut fx, &a.strings("settings").unwrap_or_default()).map_err(ApiError::new)?;
    if fx.p != current.p {
        ui.api_apply(Box::new(SetFilter::new(id, Filter::Fx(fx))))?;
    }
    Ok(Out::json(json!({"ok": true, "settings": fx_json(&fx)})))
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use crate::api::host::test_link;
    use crate::app::Ui;

    fn ui() -> Ui {
        let mut ui = Ui::demo();
        test_link(&mut ui);
        ui
    }

    fn call(ui: &mut Ui, name: &str, args: Value) -> Result<Value, String> {
        ui.api_dispatch(name, args)
            .map(|o| o.value)
            .map_err(|e| e.0)
    }

    fn effect(ui: &Ui, id: nvp_core::LayerId) -> nvp_core::Fx {
        match ui.doc.filter(id) {
            Some(nvp_core::Filter::Fx(fx)) => *fx,
            _ => panic!("a library effect"),
        }
    }

    #[test]
    fn every_effect_is_listed_with_its_settings() {
        let mut ui = ui();
        let out = call(&mut ui, "effect_list", json!({})).unwrap();
        let list = out["effects"].as_array().unwrap();
        assert_eq!(list.len(), nvp_core::FxKind::all().count());
        assert!(
            list.iter()
                .all(|e| !e["settings"].as_array().unwrap().is_empty())
        );
        // The clock is never offered.
        assert!(
            list.iter()
                .flat_map(|e| e["settings"].as_array().unwrap())
                .all(|s| s["name"] != "clock")
        );
        let keys = call(&mut ui, "effect_list", json!({"category": "keying"})).unwrap();
        assert!(
            keys["effects"]
                .as_array()
                .unwrap()
                .iter()
                .all(|e| e["category"] == "keying")
        );
        let found = call(&mut ui, "effect_list", json!({"search": "wipe clock"})).unwrap();
        assert_eq!(found["effects"][0]["id"], "clock_wipe");
    }

    #[test]
    fn an_effect_is_added_changed_reset_and_undone_by_name() {
        let mut ui = ui();
        let out = call(
            &mut ui,
            "effect_add",
            json!({"effect": "linear_wipe", "settings": ["progress=0.3", "angle=45"],
                       "use_selection": false}),
        )
        .unwrap();
        let id = nvp_core::LayerId(out["layer"].as_u64().unwrap() as u32);
        let fx = effect(&ui, id);
        assert_eq!((fx.get("progress"), fx.get("angle")), (0.3, 45.0));
        call(
            &mut ui,
            "effect_set",
            json!({"layer": id.0, "settings": ["feather=5", "progress=2"]}),
        )
        .unwrap();
        let fx = effect(&ui, id);
        assert_eq!(fx.get("feather"), 5.0);
        assert_eq!(fx.get("progress"), 1.0, "brought into range");
        let got = call(&mut ui, "layer_get", json!({"layer": id.0})).unwrap();
        assert!(got.to_string().contains("linear_wipe"));
        call(&mut ui, "effect_set", json!({"layer": id.0, "reset": true})).unwrap();
        let fx = effect(&ui, id);
        assert_eq!(fx, nvp_core::Fx::new(nvp_core::FxKind::LinearWipe));
        call(&mut ui, "history_undo", json!({})).unwrap();
        let fx = effect(&ui, id);
        assert_eq!(fx.get("feather"), 5.0, "the reset was one undo step");
    }

    #[test]
    fn choices_colours_and_switches_are_read_by_name() {
        let mut ui = ui();
        let out = call(
            &mut ui,
            "effect_add",
            json!({"effect": "particles",
                       "settings": ["shape=Spark", "color_start=#ff8000", "rate=120"],
                       "use_selection": false}),
        )
        .unwrap();
        assert_eq!(out["settings"]["color_start"], "#ff8000");
        assert_eq!(out["settings"]["rate"], 120.0);
        let id = out["layer"].as_u64().unwrap();
        let out = call(
            &mut ui,
            "effect_set",
            json!({"layer": id, "settings": ["shape=1"]}),
        )
        .unwrap();
        assert_eq!(out["settings"]["shape"], "Dot");
    }

    #[test]
    fn hostile_settings_are_refused_with_reasons() {
        let mut ui = ui();
        for (settings, says) in [
            (json!(["nonsense"]), "name=value"),
            (json!(["angle=abc"]), "cannot read"),
            (json!(["angle=NaN"]), "cannot read"),
            (json!(["angle=inf"]), "cannot read"),
            (json!(["width=3"]), "no setting"),
            (json!(["clock=3"]), "no setting"),
        ] {
            let e = call(
                &mut ui,
                "effect_add",
                json!({"effect": "linear_wipe", "settings": settings}),
            )
            .unwrap_err();
            assert!(e.contains(says), "{e}");
        }
        let e = call(
            &mut ui,
            "effect_add",
            json!({"effect": "halftone", "settings": ["style=Stars"]}),
        )
        .unwrap_err();
        assert!(e.contains("choose one of"), "{e}");
        // filter_add points at the right commands for a library effect.
        let e = call(&mut ui, "filter_add", json!({"filter": "dissolve"})).unwrap_err();
        assert!(e.contains("effect_add"), "{e}");
        // effect_set on an ordinary filter layer is refused.
        let out = call(&mut ui, "filter_add", json!({"filter": "gaussian_blur"})).unwrap();
        let e = call(
            &mut ui,
            "effect_set",
            json!({"layer": out["layer"], "settings": []}),
        )
        .unwrap_err();
        assert!(e.contains("not a library effect"), "{e}");
    }
}
