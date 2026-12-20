//! Menu commands: the document goes to the plugin as a JSON summary and the plugin answers with
//! a JSON list of operations. The program checks every operation and carries them out as ONE
//! undo step; a plugin never touches the document itself.
//!
//! Input (what the plugin reads): `{"abi": 1, "command": "<id>", "params": {"<setting id>": number},
//! "document": {"name", "width", "height", "dpi", "selected": [layer ids], "selection":
//! [x, y, w, h] or null, "layers": [{"id", "name", "kind", "visible", "locked", "opacity",
//! "blend", "parent": id or null, "bounds": [x, y, w, h] or null}]}}` with the layers bottom
//! first.
//!
//! Output: `{"message": "...", "error": "...", "ops": [{"op": ..., ...}]}`; see `docs/PLUGINS.md`
//! for the operations.

use serde_json::{Value, json};

/// The most operations one answer may hold.
pub const MAX_OPS: usize = 500;
/// The most layers listed to a plugin.
pub const MAX_LAYERS: usize = 2000;
/// The biggest answer that is read (bytes).
pub const MAX_REPLY_BYTES: usize = 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub struct LayerInfo {
    pub id: u32,
    pub name: String,
    /// "pixel", "group", "text", "vector", "adjustment", "filter", ...
    pub kind: String,
    pub visible: bool,
    pub locked: bool,
    pub opacity: f32,
    pub blend: String,
    pub parent: Option<u32>,
    /// Where its content is on the page: x, y, width, height.
    pub bounds: Option<[f32; 4]>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DocSummary {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub dpi: f64,
    pub layers: Vec<LayerInfo>,
    pub selected: Vec<u32>,
    /// The bounds of the pixel selection: x, y, width, height.
    pub selection: Option<[u32; 4]>,
}

/// The text handed to a plugin of interface version 1.
pub fn command_input(command: &str, doc: &DocSummary, params: &[(String, f32)]) -> String {
    command_input_with(command, doc, params, 1, serde_json::Map::new())
}

/// The text handed to the plugin: version `abi`, and for version 2 the parts the command asked
/// to read (`extra`: `pixels`, `selection`, `contents`) next to the document summary.
pub fn command_input_with(
    command: &str,
    doc: &DocSummary,
    params: &[(String, f32)],
    abi: i32,
    extra: serde_json::Map<String, Value>,
) -> String {
    let layers: Vec<Value> = doc
        .layers
        .iter()
        .take(MAX_LAYERS)
        .map(|l| {
            json!({
                "id": l.id, "name": l.name, "kind": l.kind, "visible": l.visible,
                "locked": l.locked, "opacity": l.opacity, "blend": l.blend,
                "parent": l.parent, "bounds": l.bounds,
            })
        })
        .collect();
    let params: serde_json::Map<String, Value> =
        params.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
    let mut v = json!({
        "abi": abi,
        "command": command,
        "params": params,
        "document": {
            "name": doc.name, "width": doc.width, "height": doc.height, "dpi": doc.dpi,
            "selected": doc.selected, "selection": doc.selection, "layers": layers,
        },
    });
    if let Value::Object(m) = &mut v {
        for (k, x) in extra {
            if !m.contains_key(&k) {
                m.insert(k, x);
            }
        }
    }
    v.to_string()
}

/// The most registry calls one answer may hold.
pub const MAX_CALLS: usize = 2000;

/// A registry command a version 2 plugin asks the program to run (the same commands agents
/// use; see `docs/API.md`). The program checks the name, the arguments and the plugin's
/// permissions before anything runs.
#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    pub name: String,
    pub args: Value,
}

fn parse_call(v: &Value) -> Result<Call, String> {
    let o = v.as_object().ok_or("a call must be an object")?;
    let name = o
        .get("name")
        .and_then(Value::as_str)
        .filter(|n| {
            !n.is_empty()
                && n.len() <= 60
                && n.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        })
        .ok_or("a call needs \"name\": a command name (a-z, 0-9, _)")?;
    let args = match o.get("args") {
        None | Some(Value::Null) => Value::Object(serde_json::Map::new()),
        Some(a @ Value::Object(_)) => a.clone(),
        Some(_) => return Err("\"args\" must be an object".into()),
    };
    Ok(Call {
        name: name.to_string(),
        args,
    })
}

/// A layer an operation names: an existing layer by its number, or one made earlier in the same
/// answer by the name given with `"as"`.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Id(u32),
    Made(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NewKind {
    Pixel,
    Group,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    AddLayer {
        name: String,
        kind: NewKind,
        parent: Option<Target>,
        made: Option<String>,
    },
    Rename {
        layer: Target,
        name: String,
    },
    SetVisible {
        layer: Target,
        visible: bool,
    },
    SetLocked {
        layer: Target,
        locked: bool,
    },
    SetOpacity {
        layer: Target,
        opacity: f32,
    },
    SetBlend {
        layer: Target,
        blend: String,
    },
    /// Moves the layer on the page.
    Move {
        layer: Target,
        dx: f32,
        dy: f32,
    },
    Delete {
        layer: Target,
    },
    Duplicate {
        layer: Target,
        made: Option<String>,
    },
    Group {
        layers: Vec<Target>,
        name: String,
        made: Option<String>,
    },
    /// Paints a rectangle (page coordinates) of one colour on a pixel layer.
    FillRect {
        layer: Target,
        x: i32,
        y: i32,
        w: u32,
        h: u32,
        color: [u8; 4],
    },
    /// Makes these layers the selected ones.
    Select {
        layers: Vec<Target>,
    },
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Reply {
    pub ops: Vec<Op>,
    pub message: Option<String>,
    /// Registry calls (interface version 2), run after the operations, in the same undo step.
    pub calls: Vec<Call>,
}

fn text(v: &Value, key: &str, max: usize) -> Result<String, String> {
    let s = v
        .get(key)
        .and_then(|x| x.as_str())
        .ok_or_else(|| format!("\"{key}\" is missing or not text"))?;
    if s.chars().count() > max || s.chars().any(|c| c.is_control()) {
        return Err(format!("\"{key}\" is too long or has control characters"));
    }
    Ok(s.to_string())
}

fn number(v: &Value, key: &str) -> Result<f64, String> {
    let n = v
        .get(key)
        .and_then(|x| x.as_f64())
        .ok_or_else(|| format!("\"{key}\" is missing or not a number"))?;
    if n.is_finite() && n.abs() <= 1.0e7 {
        Ok(n)
    } else {
        Err(format!("\"{key}\" is out of range"))
    }
}

fn target(v: &Value) -> Result<Target, String> {
    match v {
        Value::Number(n) => n
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .map(Target::Id)
            .ok_or_else(|| "a layer number is not valid".into()),
        Value::String(s) if !s.is_empty() && s.len() <= 40 => Ok(Target::Made(s.clone())),
        _ => Err("a layer must be a number or the name given with \"as\"".into()),
    }
}

fn layer_of(v: &Value, key: &str) -> Result<Target, String> {
    target(v.get(key).ok_or_else(|| format!("\"{key}\" is missing"))?)
}

fn made_name(v: &Value) -> Result<Option<String>, String> {
    match v.get("as") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if !s.is_empty() && s.len() <= 40 => Ok(Some(s.clone())),
        _ => Err("\"as\" must be a short name".into()),
    }
}

fn targets(v: &Value, key: &str) -> Result<Vec<Target>, String> {
    let list = v
        .get(key)
        .and_then(|x| x.as_array())
        .ok_or_else(|| format!("\"{key}\" must be a list"))?;
    if list.is_empty() || list.len() > 500 {
        return Err(format!("\"{key}\" must hold 1 to 500 layers"));
    }
    list.iter().map(target).collect()
}

fn parse_op(v: &Value) -> Result<Op, String> {
    let name = v
        .get("op")
        .and_then(|o| o.as_str())
        .ok_or("an operation has no \"op\"")?;
    Ok(match name {
        "add_layer" => Op::AddLayer {
            name: text(v, "name", 200)?,
            kind: match v.get("kind").and_then(|k| k.as_str()).unwrap_or("pixel") {
                "pixel" => NewKind::Pixel,
                "group" => NewKind::Group,
                other => return Err(format!("a new layer cannot be of kind \"{other}\"")),
            },
            parent: match v.get("parent") {
                None | Some(Value::Null) => None,
                Some(p) => Some(target(p)?),
            },
            made: made_name(v)?,
        },
        "rename" => Op::Rename {
            layer: layer_of(v, "layer")?,
            name: text(v, "name", 200)?,
        },
        "set_visible" => Op::SetVisible {
            layer: layer_of(v, "layer")?,
            visible: v
                .get("visible")
                .and_then(|x| x.as_bool())
                .ok_or("\"visible\" must be true or false")?,
        },
        "set_locked" => Op::SetLocked {
            layer: layer_of(v, "layer")?,
            locked: v
                .get("locked")
                .and_then(|x| x.as_bool())
                .ok_or("\"locked\" must be true or false")?,
        },
        "set_opacity" => Op::SetOpacity {
            layer: layer_of(v, "layer")?,
            opacity: number(v, "opacity")?.clamp(0.0, 1.0) as f32,
        },
        "set_blend" => Op::SetBlend {
            layer: layer_of(v, "layer")?,
            blend: text(v, "blend", 40)?,
        },
        "move" => Op::Move {
            layer: layer_of(v, "layer")?,
            dx: number(v, "dx")? as f32,
            dy: number(v, "dy")? as f32,
        },
        "delete" => Op::Delete {
            layer: layer_of(v, "layer")?,
        },
        "duplicate" => Op::Duplicate {
            layer: layer_of(v, "layer")?,
            made: made_name(v)?,
        },
        "group" => Op::Group {
            layers: targets(v, "layers")?,
            name: text(v, "name", 200)?,
            made: made_name(v)?,
        },
        "fill_rect" => {
            let c = v
                .get("color")
                .and_then(|c| c.as_array())
                .filter(|c| c.len() == 4)
                .ok_or("\"color\" must be [red, green, blue, alpha] (0 to 255)")?;
            let mut color = [0u8; 4];
            for (slot, x) in color.iter_mut().zip(c) {
                let n = x
                    .as_f64()
                    .filter(|n| n.is_finite())
                    .ok_or("a colour value is not a number")?;
                *slot = n.round().clamp(0.0, 255.0) as u8;
            }
            let (w, h) = (number(v, "w")?, number(v, "h")?);
            if w < 0.0 || h < 0.0 {
                return Err("a rectangle cannot have a negative size".into());
            }
            Op::FillRect {
                layer: layer_of(v, "layer")?,
                x: number(v, "x")?.round() as i32,
                y: number(v, "y")?.round() as i32,
                w: w.round() as u32,
                h: h.round() as u32,
                color,
            }
        }
        "select" => Op::Select {
            layers: targets(v, "layers")?,
        },
        other => return Err(format!("unknown operation \"{other}\"")),
    })
}

/// Reads the plugin's answer. Anything that is not exactly as described is an error, and then
/// nothing is done.
pub fn parse_reply(bytes: &[u8]) -> Result<Reply, String> {
    if bytes.is_empty() {
        return Ok(Reply::default());
    }
    if bytes.len() > MAX_REPLY_BYTES {
        return Err("the answer is too big".into());
    }
    let v: Value =
        serde_json::from_slice(bytes).map_err(|e| format!("the answer is not JSON: {e}"))?;
    if !v.is_object() {
        return Err("the answer must be a JSON object".into());
    }
    if let Some(e) = v.get("error").and_then(|e| e.as_str()) {
        return Err(e.chars().filter(|c| !c.is_control()).take(300).collect());
    }
    let message = v
        .get("message")
        .and_then(|m| m.as_str())
        .map(|m| m.chars().filter(|c| !c.is_control()).take(300).collect());
    let ops = match v.get("ops") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(list)) => {
            if list.len() > MAX_OPS {
                return Err(format!("more than {MAX_OPS} operations"));
            }
            list.iter()
                .enumerate()
                .map(|(i, o)| parse_op(o).map_err(|e| format!("operation {}: {e}", i + 1)))
                .collect::<Result<Vec<_>, _>>()?
        }
        Some(_) => return Err("\"ops\" must be a list".into()),
    };
    let calls = match v.get("calls") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(list)) => {
            if list.len() > MAX_CALLS {
                return Err(format!("more than {MAX_CALLS} calls"));
            }
            list.iter()
                .enumerate()
                .map(|(i, c)| parse_call(c).map_err(|e| format!("call {}: {e}", i + 1)))
                .collect::<Result<Vec<_>, _>>()?
        }
        Some(_) => return Err("\"calls\" must be a list".into()),
    };
    Ok(Reply {
        ops,
        message,
        calls,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary() -> DocSummary {
        DocSummary {
            name: "Poster".into(),
            width: 800,
            height: 600,
            dpi: 72.0,
            layers: vec![LayerInfo {
                id: 3,
                name: "Logo".into(),
                kind: "pixel".into(),
                visible: true,
                locked: false,
                opacity: 0.5,
                blend: "Multiply".into(),
                parent: None,
                bounds: Some([10.0, 20.0, 30.0, 40.0]),
            }],
            selected: vec![3],
            selection: Some([1, 2, 3, 4]),
        }
    }

    #[test]
    fn the_plugin_is_told_about_the_document_and_its_settings() {
        let text = command_input("tidy", &summary(), &[("amount".into(), 2.5)]);
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            (v["abi"].as_i64(), v["command"].as_str()),
            (Some(1), Some("tidy"))
        );
        assert_eq!(v["params"]["amount"], 2.5);
        let d = &v["document"];
        assert_eq!(
            (d["width"].as_u64(), d["name"].as_str()),
            (Some(800), Some("Poster"))
        );
        assert_eq!(d["selected"][0], 3);
        assert_eq!(d["selection"][2], 3);
        let l = &d["layers"][0];
        assert_eq!(
            (l["id"].as_u64(), l["blend"].as_str(), l["parent"].is_null()),
            (Some(3), Some("Multiply"), true)
        );
        assert_eq!(l["bounds"][3], 40.0);
    }

    #[test]
    fn a_good_answer_becomes_operations() {
        let reply = parse_reply(
            br##"{"message": "Done", "ops": [
              {"op": "add_layer", "name": "Guide", "kind": "group", "as": "g"},
              {"op": "rename", "layer": 3, "name": "Logo (final)"},
              {"op": "set_opacity", "layer": 3, "opacity": 3},
              {"op": "move", "layer": 3, "dx": 10, "dy": -5.5},
              {"op": "fill_rect", "layer": 3, "x": 1, "y": 2, "w": 30, "h": 40, "color": [255, 0, 0, 128]},
              {"op": "group", "layers": [3, "g"], "name": "Both", "as": "both"},
              {"op": "select", "layers": ["both"]}]}"##,
        )
        .unwrap();
        assert_eq!(reply.message.as_deref(), Some("Done"));
        assert_eq!(reply.ops.len(), 7);
        assert!(
            matches!(&reply.ops[0], Op::AddLayer { kind: NewKind::Group, made: Some(m), .. } if m == "g")
        );
        assert!(matches!(&reply.ops[2], Op::SetOpacity { opacity, .. } if *opacity == 1.0));
        assert!(matches!(
            &reply.ops[4],
            Op::FillRect {
                color: [255, 0, 0, 128],
                w: 30,
                ..
            }
        ));
        assert!(
            matches!(&reply.ops[5], Op::Group { layers, .. } if layers == &[Target::Id(3), Target::Made("g".into())])
        );
        assert_eq!(parse_reply(b"").unwrap(), Reply::default());
        assert_eq!(parse_reply(b"{}").unwrap().ops.len(), 0);
    }

    #[test]
    fn an_answer_that_is_not_exactly_right_is_refused_whole() {
        for (bad, why) in [
            (r#"{"ops": [{"op": "format_disk"}]}"#, "unknown op"),
            (r#"{"ops": [{"op": "rename", "layer": 3}]}"#, "missing name"),
            (
                r#"{"ops": [{"op": "rename", "layer": -1, "name": "x"}]}"#,
                "bad layer",
            ),
            (
                r#"{"ops": [{"op": "move", "layer": 3, "dx": 1e30, "dy": 0}]}"#,
                "range",
            ),
            (
                r#"{"ops": [{"op": "fill_rect", "layer": 3, "x": 0, "y": 0, "w": -1, "h": 1, "color": [0,0,0,0]}]}"#,
                "negative",
            ),
            (
                r#"{"ops": [{"op": "fill_rect", "layer": 3, "x": 0, "y": 0, "w": 1, "h": 1, "color": [0,0,0]}]}"#,
                "colour",
            ),
            (
                r#"{"ops": [{"op": "add_layer", "name": "x", "kind": "text"}]}"#,
                "kind",
            ),
            (
                r#"{"ops": [{"op": "group", "layers": [], "name": "x"}]}"#,
                "empty group",
            ),
            (r#"{"ops": 5}"#, "ops type"),
            ("[1, 2]", "not an object"),
            ("not json", "json"),
            (
                r#"{"error": "no layer is selected"}"#,
                "the plugin's own error",
            ),
        ] {
            assert!(parse_reply(bad.as_bytes()).is_err(), "{why}");
        }
        let many = format!(
            r#"{{"ops": [{}]}}"#,
            vec![r#"{"op": "delete", "layer": 1}"#; MAX_OPS + 1].join(",")
        );
        assert!(parse_reply(many.as_bytes()).is_err());
        let e =
            parse_reply(br#"{"ops": [{"op": "delete", "layer": 1}, {"op": "x"}]}"#).unwrap_err();
        assert!(e.contains("operation 2"), "{e}");
        assert_eq!(
            parse_reply(br#"{"error": "no layer is selected"}"#).unwrap_err(),
            "no layer is selected"
        );
        assert!(parse_reply(&vec![b' '; MAX_REPLY_BYTES + 1]).is_err());
    }

    #[test]
    fn version_2_answers_carry_registry_calls_and_inputs_carry_reads() {
        let reply = parse_reply(
            br##"{"ops": [], "calls": [
              {"name": "shape_add", "args": {"kind": "ellipse", "rect": [0, 0, 10, 10]}},
              {"name": "doc_describe"}]}"##,
        )
        .unwrap();
        assert_eq!(reply.calls.len(), 2);
        assert_eq!(reply.calls[0].name, "shape_add");
        assert_eq!(reply.calls[1].args, json!({}));
        for bad in [
            r#"{"calls": [{"args": {}}]}"#,
            r#"{"calls": [{"name": "Shape Add"}]}"#,
            r#"{"calls": [{"name": "x", "args": [1]}]}"#,
            r#"{"calls": {"name": "x"}}"#,
        ] {
            assert!(parse_reply(bad.as_bytes()).is_err(), "{bad}");
        }
        let many = format!(
            r#"{{"calls": [{}]}}"#,
            vec![r#"{"name": "doc_describe"}"#; MAX_CALLS + 1].join(",")
        );
        assert!(parse_reply(many.as_bytes()).is_err());
        let mut extra = serde_json::Map::new();
        extra.insert("pixels".into(), json!({"width": 1}));
        extra.insert("abi".into(), json!(99));
        let v: Value =
            serde_json::from_str(&command_input_with("make", &summary(), &[], 2, extra)).unwrap();
        assert_eq!(
            v["abi"], 2,
            "extra parts cannot replace the summary's own fields"
        );
        assert_eq!(v["pixels"]["width"], 1);
    }
}
