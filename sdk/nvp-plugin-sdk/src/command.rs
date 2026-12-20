//! Menu commands: the document summary comes in, a list of operations goes out. The program
//! checks all of them and carries them out as ONE undo step (or none, if one is wrong).

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// What the plugin is asked to do.
#[derive(Clone, Debug, Deserialize)]
pub struct CommandInput {
    /// The interface version of the input (1, or 2 for a plugin that speaks version 2).
    #[serde(default)]
    pub abi: i32,
    pub command: String,
    /// The command's settings by id.
    #[serde(default)]
    pub params: std::collections::BTreeMap<String, f64>,
    pub document: DocInfo,
    /// Version 2, when the command `reads` "pixels": the selected pixel layer, cut to the
    /// selection (or to its content).
    #[serde(default)]
    pub pixels: Option<Pixels>,
    /// Version 2, when the command `reads` "selection": the selection mask in its bounds.
    #[serde(default)]
    pub selection: Option<SelectionMask>,
    /// Version 2, when the command `reads` "contents": what `layer_get` answers for each
    /// selected layer (text, shape paths, effects, ...; see `docs/API.md`).
    #[serde(default)]
    pub contents: Vec<Value>,
}

impl CommandInput {
    /// A setting's value, or `default` when it is missing.
    pub fn param(&self, id: &str, default: f64) -> f64 {
        self.params.get(id).copied().unwrap_or(default)
    }
}

/// Pixels of a layer (version 2): RGBA8, sRGB, straight alpha, row by row.
#[derive(Clone, Debug, Deserialize)]
pub struct Pixels {
    pub layer: u32,
    /// Where the part starts in the layer's own pixels (the canvas when `aligned`).
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    /// The layer is not moved, scaled or turned: its pixels are canvas pixels.
    pub aligned: bool,
    /// Base64 of `width * height * 4` bytes.
    pub rgba: String,
}

impl Pixels {
    /// The pixels as bytes (`None` when the text is damaged).
    pub fn bytes(&self) -> Option<Vec<u8>> {
        crate::ai::base64_decode(&self.rgba)
            .filter(|b| b.len() == self.width as usize * self.height as usize * 4)
    }
}

/// The selection mask (version 2): one byte per pixel, 0 = not selected, 255 = selected.
#[derive(Clone, Debug, Deserialize)]
pub struct SelectionMask {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    /// Base64 of `width * height` bytes.
    pub mask: String,
}

impl SelectionMask {
    pub fn bytes(&self) -> Option<Vec<u8>> {
        crate::ai::base64_decode(&self.mask)
            .filter(|b| b.len() == self.width as usize * self.height as usize)
    }
}

/// A command of the program (the same ones agents use, `docs/API.md`) that a version 2 plugin
/// asks to run after its operations. Runs only with the permissions the user ticked.
#[derive(Clone, Debug)]
pub struct Call {
    pub name: String,
    pub args: Value,
}

#[derive(Clone, Debug, Deserialize)]
pub struct DocInfo {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub dpi: f64,
    /// The selected layers' numbers.
    pub selected: Vec<u32>,
    /// The bounds of the pixel selection: x, y, width, height.
    pub selection: Option<[u32; 4]>,
    /// Bottom first.
    pub layers: Vec<LayerInfo>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct LayerInfo {
    pub id: u32,
    pub name: String,
    /// `pixel`, `group`, `text`, `vector`, `table`, `picture`, `adjustment` or `filter`.
    pub kind: String,
    pub visible: bool,
    pub locked: bool,
    pub opacity: f32,
    pub blend: String,
    pub parent: Option<u32>,
    pub bounds: Option<[f32; 4]>,
}

/// A layer: an existing one by number, or one made earlier in the same answer by the name given
/// with `as_name`.
#[derive(Clone, Debug, Serialize)]
#[serde(untagged)]
pub enum LayerRef {
    Id(u32),
    Made(String),
}

impl From<u32> for LayerRef {
    fn from(id: u32) -> Self {
        LayerRef::Id(id)
    }
}

/// One change. See `docs/PLUGINS.md` for the rules.
#[derive(Clone, Debug)]
pub enum Op {
    AddLayer {
        name: String,
        group: bool,
        parent: Option<LayerRef>,
        as_name: Option<String>,
    },
    Rename {
        layer: LayerRef,
        name: String,
    },
    SetVisible {
        layer: LayerRef,
        visible: bool,
    },
    SetLocked {
        layer: LayerRef,
        locked: bool,
    },
    SetOpacity {
        layer: LayerRef,
        opacity: f32,
    },
    SetBlend {
        layer: LayerRef,
        blend: String,
    },
    Move {
        layer: LayerRef,
        dx: f32,
        dy: f32,
    },
    Delete {
        layer: LayerRef,
    },
    Duplicate {
        layer: LayerRef,
        as_name: Option<String>,
    },
    Group {
        layers: Vec<LayerRef>,
        name: String,
        as_name: Option<String>,
    },
    FillRect {
        layer: LayerRef,
        x: i32,
        y: i32,
        w: u32,
        h: u32,
        color: [u8; 4],
    },
    Select {
        layers: Vec<LayerRef>,
    },
}

fn r(l: &LayerRef) -> Value {
    serde_json::to_value(l).unwrap_or(Value::Null)
}

impl Op {
    fn to_value(&self) -> Value {
        let mut v = match self {
            Op::AddLayer {
                name,
                group,
                parent,
                as_name,
            } => {
                let mut v = json!({"op": "add_layer", "name": name,
                    "kind": if *group { "group" } else { "pixel" }});
                if let Some(p) = parent {
                    v["parent"] = r(p);
                }
                if let Some(a) = as_name {
                    v["as"] = json!(a);
                }
                return v;
            }
            Op::Rename { layer, name } => json!({"op": "rename", "layer": r(layer), "name": name}),
            Op::SetVisible { layer, visible } => {
                json!({"op": "set_visible", "layer": r(layer), "visible": visible})
            }
            Op::SetLocked { layer, locked } => {
                json!({"op": "set_locked", "layer": r(layer), "locked": locked})
            }
            Op::SetOpacity { layer, opacity } => {
                json!({"op": "set_opacity", "layer": r(layer), "opacity": opacity})
            }
            Op::SetBlend { layer, blend } => {
                json!({"op": "set_blend", "layer": r(layer), "blend": blend})
            }
            Op::Move { layer, dx, dy } => {
                json!({"op": "move", "layer": r(layer), "dx": dx, "dy": dy})
            }
            Op::Delete { layer } => json!({"op": "delete", "layer": r(layer)}),
            Op::Duplicate { layer, .. } => json!({"op": "duplicate", "layer": r(layer)}),
            Op::Group { layers, name, .. } => json!({"op": "group",
                "layers": layers.iter().map(r).collect::<Vec<_>>(), "name": name}),
            Op::FillRect {
                layer,
                x,
                y,
                w,
                h,
                color,
            } => json!({"op": "fill_rect",
                "layer": r(layer), "x": x, "y": y, "w": w, "h": h, "color": color}),
            Op::Select { layers } => {
                json!({"op": "select", "layers": layers.iter().map(r).collect::<Vec<_>>()})
            }
        };
        match self {
            Op::Duplicate {
                as_name: Some(a), ..
            }
            | Op::Group {
                as_name: Some(a), ..
            } => {
                v["as"] = json!(a);
            }
            _ => {}
        }
        v
    }
}

/// What a command answers.
#[derive(Clone, Debug, Default)]
pub struct Reply {
    pub message: Option<String>,
    pub error: Option<String>,
    pub ops: Vec<Op>,
    /// Version 2: commands of the program, run after `ops` in the same undo step.
    pub calls: Vec<Call>,
}

impl Reply {
    pub fn new() -> Self {
        Self::default()
    }

    /// Nothing is changed; the user is told `why`.
    pub fn error(why: &str) -> Self {
        Self {
            error: Some(why.into()),
            ..Default::default()
        }
    }

    pub fn message(mut self, text: &str) -> Self {
        self.message = Some(text.into());
        self
    }

    pub fn op(mut self, op: Op) -> Self {
        self.ops.push(op);
        self
    }

    /// Version 2: asks the program to run its command `name` with `args` (an object).
    pub fn call(mut self, name: &str, args: Value) -> Self {
        self.calls.push(Call {
            name: name.into(),
            args,
        });
        self
    }

    pub fn to_json(&self) -> String {
        if let Some(e) = &self.error {
            return json!({"error": e}).to_string();
        }
        let ops: Vec<Value> = self.ops.iter().map(Op::to_value).collect();
        let mut v = json!({"message": self.message, "ops": ops});
        if !self.calls.is_empty() {
            v["calls"] = Value::Array(
                self.calls
                    .iter()
                    .map(|c| json!({"name": c.name, "args": c.args}))
                    .collect(),
            );
        }
        v.to_string()
    }
}
