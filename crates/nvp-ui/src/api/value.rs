//! Arguments and answers of commands: checking what an agent sent against the command's
//! parameters, and turning layer references into ids.

use nvp_core::LayerId;
use serde_json::{Map, Value, json};

use super::{ApiError, Spec, Ty};
use crate::app::Ui;

/// The second half of a long command: made on a worker thread, run on the UI thread when it
/// arrives (it applies what the worker computed and gives the real answer).
pub type Finish = Box<dyn FnOnce(&mut Ui) -> Result<Out, ApiError> + Send>;

/// What a command hands back: some JSON and maybe pictures.
#[derive(Default)]
pub struct Out {
    pub value: Value,
    /// PNG pictures, shown to the agent as images.
    pub images: Vec<Vec<u8>>,
    /// The program window is to be photographed (the longest side at most this many pixels);
    /// the picture is added when it arrives, a frame or two later.
    pub screenshot: Option<u32>,
    /// The command goes on in the background: the answer is sent when the worker is done, so
    /// the program keeps drawing (and answering other calls) meanwhile.
    pub later: Option<std::sync::mpsc::Receiver<Finish>>,
    /// Progress and the stop flag of the background work (`later_watched`).
    pub watch: Option<std::sync::Arc<nvp_raster::Watch>>,
}

impl Out {
    /// Runs `work` on a worker thread; the closure it returns finishes the command on the UI
    /// thread. A panic in `work` is caught and comes back as an error that names it.
    pub fn later(work: impl FnOnce() -> Finish + Send + 'static) -> Self {
        let (tx, rx) = std::sync::mpsc::sync_channel::<Finish>(1);
        let fallback = tx.clone();
        let spawned = std::thread::Builder::new()
            .name("agent-job".into())
            .spawn(move || {
                let finish = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work))
                    .unwrap_or_else(|p| panicked(nvp_guard::panic::payload_text(p.as_ref())));
                let _ = tx.send(finish);
            });
        if spawned.is_err() {
            let _ = fallback.send(Box::new(|_: &mut Ui| {
                Err(ApiError::new("the program could not start a worker thread"))
            }));
        }
        Self {
            later: Some(rx),
            ..Self::default()
        }
    }

    /// `later`, with a `Watch` the work reports to and that tells it to stop: the program
    /// cancels it when the job runs past its time limit. The work should give up (any answer
    /// will do) once `watch.is_cancelled()`.
    pub fn later_watched(work: impl FnOnce(&nvp_raster::Watch) -> Finish + Send + 'static) -> Self {
        let watch = std::sync::Arc::new(nvp_raster::Watch::new());
        let theirs = watch.clone();
        Self {
            watch: Some(watch),
            ..Self::later(move || work(&theirs))
        }
    }

    pub fn json(value: Value) -> Self {
        Self {
            value,
            ..Self::default()
        }
    }

    pub fn ok(message: &str) -> Self {
        Self::json(json!({"ok": true, "message": message}))
    }

    pub fn image(mut self, png: Vec<u8>) -> Self {
        self.images.push(png);
        self
    }
}

/// The answer of a background job whose worker panicked: an error with the panic's text and the
/// name of the command (`api_run_finish` sets `api.current` before it runs a finish).
fn panicked(why: String) -> Finish {
    Box::new(move |ui: &mut Ui| {
        Err(ApiError::new(format!(
            "{} failed in the background with an internal error (a bug): {why}; nothing was \
             changed",
            ui.api.current
        )))
    })
}

/// The answer of background work that stopped because it was cancelled (its time limit passed;
/// the caller has usually been answered already).
pub fn stopped() -> Finish {
    Box::new(|ui: &mut Ui| {
        Err(ApiError::new(format!(
            "{} was stopped before it finished; nothing was changed",
            ui.api.current
        )))
    })
}

/// Arguments that have been checked against the command's parameters: the names are known, the
/// required ones are there, types, ranges and choices are right.
pub struct Args {
    map: Map<String, Value>,
}

impl Args {
    pub fn empty() -> Self {
        Self { map: Map::new() }
    }

    pub fn has(&self, name: &str) -> bool {
        self.map.contains_key(name)
    }

    pub fn value(&self, name: &str) -> Option<&Value> {
        self.map.get(name)
    }

    pub fn int(&self, name: &str) -> Option<i64> {
        self.map.get(name).and_then(Value::as_i64)
    }

    pub fn num(&self, name: &str) -> Option<f64> {
        self.map.get(name).and_then(Value::as_f64)
    }

    pub fn flag(&self, name: &str) -> Option<bool> {
        self.map.get(name).and_then(Value::as_bool)
    }

    pub fn text(&self, name: &str) -> Option<&str> {
        self.map.get(name).and_then(Value::as_str)
    }

    pub fn rect(&self, name: &str) -> Option<[f64; 4]> {
        let a = self.map.get(name)?.as_array()?;
        Some([
            a.first()?.as_f64()?,
            a.get(1)?.as_f64()?,
            a.get(2)?.as_f64()?,
            a.get(3)?.as_f64()?,
        ])
    }

    pub fn numbers(&self, name: &str) -> Option<Vec<f64>> {
        self.map
            .get(name)?
            .as_array()?
            .iter()
            .map(Value::as_f64)
            .collect()
    }

    pub fn strings(&self, name: &str) -> Option<Vec<&str>> {
        self.map
            .get(name)?
            .as_array()?
            .iter()
            .map(Value::as_str)
            .collect()
    }

    pub fn color(&self, name: &str) -> Option<[u8; 4]> {
        parse_color(self.text(name)?)
    }

    /// The layer a parameter names.
    pub fn layer(&self, ui: &Ui, name: &str) -> Result<LayerId, ApiError> {
        let v = self
            .map
            .get(name)
            .ok_or_else(|| ApiError::new(format!("{name} is missing")))?;
        resolve_layer(ui, v)
    }

    pub fn layers(&self, ui: &Ui, name: &str) -> Result<Vec<LayerId>, ApiError> {
        let list = self
            .map
            .get(name)
            .and_then(Value::as_array)
            .ok_or_else(|| ApiError::new(format!("{name} must be a list of layers")))?;
        list.iter().map(|v| resolve_layer(ui, v)).collect()
    }
}

/// `#rrggbb` or `#rrggbbaa`.
pub fn parse_color(s: &str) -> Option<[u8; 4]> {
    let h = s.trim().strip_prefix('#')?;
    if !(h.len() == 6 || h.len() == 8) || !h.is_ascii() {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
    Some([
        byte(0)?,
        byte(2)?,
        byte(4)?,
        if h.len() == 8 { byte(6)? } else { 255 },
    ])
}

/// A layer from what an agent wrote: an id (number or text), `"selected"`, or a name.
pub fn resolve_layer(ui: &Ui, v: &Value) -> Result<LayerId, ApiError> {
    let exists = |id: LayerId| ui.doc.layer(id).is_some();
    let by_id = |n: u64| -> Result<LayerId, ApiError> {
        let id =
            LayerId(u32::try_from(n).map_err(|_| ApiError::new(format!("there is no layer {n}")))?);
        if exists(id) {
            Ok(id)
        } else {
            Err(ApiError::new(format!(
                "there is no layer {n}; doc_describe lists the layers"
            )))
        }
    };
    match v {
        Value::Number(n) => by_id(
            n.as_u64()
                .ok_or_else(|| ApiError::new("a layer id is a whole number"))?,
        ),
        Value::String(s) => {
            let s = s.trim();
            if s.eq_ignore_ascii_case("selected") {
                return ui.selected.filter(|&id| exists(id)).ok_or_else(|| {
                    ApiError::new(
                        "no layer is selected: select one with layer_select or give an id",
                    )
                });
            }
            if let Ok(n) = s.parse::<u64>() {
                return by_id(n);
            }
            let named: Vec<LayerId> = ui
                .doc
                .walk()
                .into_iter()
                .filter(|&id| ui.doc.layer(id).is_some_and(|l| l.name == s))
                .collect();
            match named.as_slice() {
                [one] => Ok(*one),
                [] => Err(ApiError::new(format!(
                    "no layer is called \"{s}\"; doc_describe lists the layers"
                ))),
                many => Err(ApiError::new(format!(
                    "{} layers are called \"{s}\" (ids {}); use an id",
                    many.len(),
                    many.iter()
                        .map(|i| i.0.to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                ))),
            }
        }
        _ => Err(ApiError::new(
            "a layer is given as its id, \"selected\" or its name",
        )),
    }
}

fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "text",
        Value::Array(_) => "a list",
        Value::Object(_) => "an object",
    }
}

/// Checks `raw` against the command's parameters.
pub fn validate(spec: &Spec, raw: Value) -> Result<Args, ApiError> {
    let Value::Object(mut map) = raw else {
        return Err(ApiError::new("the arguments must be an object"));
    };
    // Clients send null for what they leave out.
    map.retain(|_, v| !v.is_null());
    for key in map.keys() {
        if !spec.params.iter().any(|p| p.name == key) {
            let known: Vec<&str> = spec.params.iter().map(|p| p.name).collect();
            return Err(ApiError::new(format!(
                "{} has no parameter \"{key}\"; its parameters are: {}",
                spec.name,
                if known.is_empty() {
                    "none".to_string()
                } else {
                    known.join(", ")
                }
            )));
        }
    }
    for p in spec.params {
        let Some(v) = map.get_mut(p.name) else {
            if p.required {
                return Err(ApiError::new(format!(
                    "{} needs the parameter \"{}\": {}",
                    spec.name, p.name, p.doc
                )));
            }
            continue;
        };
        let bad = |what: &str, v: &Value| {
            ApiError::new(format!(
                "\"{}\" must be {what}, not {}",
                p.name,
                type_name(v)
            ))
        };
        match p.ty {
            Ty::Int { min, max } => {
                // Clients often send 3.0 for 3.
                if let Some(f) = v.as_f64().filter(|f| f.fract() == 0.0 && v.is_f64()) {
                    *v = json!(f as i64);
                }
                let n = v.as_i64().ok_or_else(|| bad("a whole number", v))?;
                if n < min || n > max {
                    return Err(ApiError::new(format!(
                        "\"{}\" must be between {min} and {max}, not {n}",
                        p.name
                    )));
                }
            }
            Ty::Num { min, max } => {
                let n = v.as_f64().ok_or_else(|| bad("a number", v))?;
                if !n.is_finite() || n < min || n > max {
                    return Err(ApiError::new(format!(
                        "\"{}\" must be between {min} and {max}, not {n}",
                        p.name
                    )));
                }
            }
            Ty::Bool => {
                if !v.is_boolean() {
                    return Err(bad("true or false", v));
                }
            }
            Ty::Str => {
                if !v.is_string() {
                    return Err(bad("text", v));
                }
            }
            Ty::Enum(values) => {
                let s = v.as_str().ok_or_else(|| bad("text", v))?;
                if !values.contains(&s) {
                    return Err(ApiError::new(format!(
                        "\"{}\" must be one of: {}",
                        p.name,
                        values.join(", ")
                    )));
                }
            }
            Ty::Layer => {
                if !(v.is_string() || v.is_u64()) {
                    return Err(bad("a layer id, \"selected\" or a name", v));
                }
            }
            Ty::Layers => {
                let a = v.as_array().ok_or_else(|| bad("a list of layers", v))?;
                if a.is_empty() || a.len() > 500 || !a.iter().all(|x| x.is_string() || x.is_u64()) {
                    return Err(ApiError::new(format!(
                        "\"{}\" must be a list of 1 to 500 layers (ids as text, \"selected\" or names)",
                        p.name
                    )));
                }
            }
            Ty::Rect => {
                let ok = v.as_array().is_some_and(|a| {
                    a.len() == 4 && a.iter().all(|x| x.as_f64().is_some_and(f64::is_finite))
                });
                if !ok {
                    return Err(ApiError::new(format!(
                        "\"{}\" must be four numbers: x, y, width, height",
                        p.name
                    )));
                }
            }
            Ty::Numbers => {
                let ok = v.as_array().is_some_and(|a| {
                    a.len() <= 4000 && a.iter().all(|x| x.as_f64().is_some_and(f64::is_finite))
                });
                if !ok {
                    return Err(ApiError::new(format!(
                        "\"{}\" must be a list of at most 4000 numbers",
                        p.name
                    )));
                }
            }
            Ty::Strings => {
                let ok = v.as_array().is_some_and(|a| {
                    a.len() <= 500 && a.iter().all(|x| x.as_str().is_some_and(|s| s.len() <= 200))
                });
                if !ok {
                    return Err(ApiError::new(format!(
                        "\"{}\" must be a list of at most 500 short texts",
                        p.name
                    )));
                }
            }
            Ty::Color => {
                if v.as_str().and_then(parse_color).is_none() {
                    return Err(ApiError::new(format!(
                        "\"{}\" must be a colour like \"#ff8800\" or \"#ff880080\"",
                        p.name
                    )));
                }
            }
        }
    }
    Ok(Args { map })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{Group, Param};

    fn noop(_: &mut Ui, _: &Args) -> Result<Out, ApiError> {
        Ok(Out::default())
    }

    static SPEC: Spec = Spec {
        name: "t",
        group: Group::Edit,
        summary: "",
        help: "",
        params: &[
            Param::req("n", Ty::Int { min: 1, max: 10 }, "a count"),
            Param::opt("mode", Ty::Enum(&["a", "b"]), "a mode"),
            Param::opt("c", Ty::Color, "a colour"),
            Param::opt("r", Ty::Rect, "a rectangle"),
        ],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: noop,
    };

    #[test]
    fn arguments_are_checked_with_helpful_messages() {
        let ok = validate(
            &SPEC,
            json!({"n": 3.0, "mode": "a", "c": "#ff8800", "r": [0, 0, 5, 5]}),
        )
        .unwrap();
        assert_eq!(ok.int("n"), Some(3));
        assert_eq!(ok.color("c"), Some([255, 136, 0, 255]));
        assert_eq!(ok.rect("r"), Some([0.0, 0.0, 5.0, 5.0]));
        // Nulls are the same as missing.
        assert!(validate(&SPEC, json!({"n": 2, "mode": null})).is_ok());
        for (args, wanted) in [
            (json!({}), "needs the parameter \"n\""),
            (json!({"n": 11}), "between 1 and 10"),
            (json!({"n": "x"}), "whole number"),
            (json!({"n": 1, "mode": "z"}), "one of: a, b"),
            (json!({"n": 1, "c": "red"}), "colour like"),
            (json!({"n": 1, "r": [1, 2, 3]}), "four numbers"),
            (json!({"n": 1, "zzz": 1}), "no parameter \"zzz\""),
            (json!([1]), "must be an object"),
        ] {
            let e = validate(&SPEC, args).err().expect("refused");
            assert!(e.0.contains(wanted), "{} / {wanted}", e.0);
        }
    }

    #[test]
    fn colours_parse_strictly() {
        assert_eq!(parse_color("#000000"), Some([0, 0, 0, 255]));
        assert_eq!(parse_color("#11223344"), Some([0x11, 0x22, 0x33, 0x44]));
        for bad in ["", "#12345", "112233", "#gg0000", "#1234567", "#é12345"] {
            assert_eq!(parse_color(bad), None, "{bad}");
        }
    }
}
