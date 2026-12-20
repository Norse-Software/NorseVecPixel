//! Character rigs and track modifiers for agents (model in `nvp_core::rig` and
//! `nvp_core::anim::modifier`). Pin places are animatable as `puppet/pin/<id>` (layer pixels),
//! a bone's length as `bone/length` and its IK target as `bone/ik_target` (canvas pixels):
//! animate them with `anim_set`.

use serde_json::{Value, json};

use nvp_core::LayerId;
use nvp_core::anim::{MOD_KINDS, ModKind, Prop};

use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;

const POS: Ty = Ty::Num {
    min: -1.0e6,
    max: 1.0e6,
};
const PIN: Ty = Ty::Int { min: 0, max: 65535 };
const KIND_IDS: [&str; 7] = [
    "wiggle", "spring", "delay", "smooth", "loop", "pingpong", "clamp",
];

pub static SPECS: &[Spec] = &[
    Spec {
        name: "puppet_add",
        group: Group::Edit,
        summary: "Lay a puppet mesh over a layer (puppet pins come next; one undo step).",
        help: "The mesh covers what the layer shows, in square cells of `cell` pixels (smaller \
               bends more smoothly). Nothing moves until pins are added and pulled. The layer \
               must be a pixel, shape or text layer without another warp. Answers the mesh size.",
        params: &[
            Param::req("layer", Ty::Layer, "The layer."),
            Param::opt(
                "cell",
                Ty::Int { min: 2, max: 512 },
                "Mesh cell size in pixels (default 16).",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: puppet_add,
    },
    Spec {
        name: "puppet_remove",
        group: Group::Edit,
        summary: "Take a layer's puppet off (the picture shows as it was; one undo step).",
        help: "The pins and their tracks go. With apply=true the bent picture becomes the \
               layer's pixels first.",
        params: &[
            Param::req("layer", Ty::Layer, "The layer."),
            Param::opt("apply", Ty::Bool, "Keep the bent picture as the pixels."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: true,
        handler: puppet_remove,
    },
    Spec {
        name: "puppet_pin_add",
        group: Group::Edit,
        summary: "Put a puppet pin on a layer's picture (one undo step).",
        help: "x, y are canvas pixels and must lie on the picture. A layer without a puppet gets \
               its mesh first. Answers the pin id; animate it as puppet/pin/<id>.",
        params: &[
            Param::req("layer", Ty::Layer, "The layer."),
            Param::req("x", POS, "Canvas x."),
            Param::req("y", POS, "Canvas y."),
            Param::opt(
                "stiffness",
                Ty::Num {
                    min: 0.05,
                    max: 20.0,
                },
                "How strongly the pin holds (1 = normal).",
            ),
            Param::opt(
                "radius",
                Ty::Num {
                    min: 0.0,
                    max: 1.0e6,
                },
                "How far the pin reaches in pixels (0 = the whole picture).",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: puppet_pin_add,
    },
    Spec {
        name: "puppet_pin_move",
        group: Group::Edit,
        summary: "Pull a puppet pin to a canvas point (a key at the playhead when animated).",
        help: "The picture bends to follow; one undo step. A pin that follows a bone cannot be \
               moved (unbind it with puppet_pin_set bone=\"\").",
        params: &[
            Param::req("layer", Ty::Layer, "The layer."),
            Param::req("pin", PIN, "The pin id."),
            Param::req("x", POS, "Canvas x."),
            Param::req("y", POS, "Canvas y."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: puppet_pin_move,
    },
    Spec {
        name: "puppet_pin_set",
        group: Group::Edit,
        summary: "Change a pin's stiffness, reach or bone (one undo step).",
        help: "bone: a bone layer the pin follows from now on, or an empty text to free it \
               (it stays where it is).",
        params: &[
            Param::req("layer", Ty::Layer, "The layer."),
            Param::req("pin", PIN, "The pin id."),
            Param::opt(
                "stiffness",
                Ty::Num {
                    min: 0.05,
                    max: 20.0,
                },
                "How strongly the pin holds.",
            ),
            Param::opt(
                "radius",
                Ty::Num {
                    min: 0.0,
                    max: 1.0e6,
                },
                "Reach in pixels (0 = everywhere).",
            ),
            Param::opt("bone", Ty::Str, "Bone layer id or name; \"\" = no bone."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: puppet_pin_set,
    },
    Spec {
        name: "puppet_pin_delete",
        group: Group::Edit,
        summary: "Take a puppet pin away (and its track; one undo step).",
        help: "The picture bends to the pins that are left.",
        params: &[
            Param::req("layer", Ty::Layer, "The layer."),
            Param::req("pin", PIN, "The pin id."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: true,
        handler: puppet_pin_delete,
    },
    Spec {
        name: "puppet_skin",
        group: Group::Edit,
        summary: "Let a puppet's mesh follow bones by weights from their distance (one undo \
                  step).",
        help: "Every mesh point follows up to four of the bones, the nearest most. An empty list \
               takes the skin off. Free pins still pull on top of it.",
        params: &[
            Param::req("layer", Ty::Layer, "The puppet layer."),
            Param::req("bones", Ty::Layers, "The bone layers (at most 64)."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: puppet_skin,
    },
    Spec {
        name: "puppet_get",
        group: Group::Read,
        summary: "A layer's puppet: mesh size, pins (rest, place on the canvas, stiffness, \
                  reach, bone) and skin.",
        help: "Changes nothing.",
        params: &[Param::req("layer", Ty::Layer, "The layer.")],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: puppet_get,
    },
    Spec {
        name: "bone_add",
        group: Group::Edit,
        summary: "Add a bone from a joint to a tip (canvas points), optionally inside another \
                  bone (one undo step).",
        help: "A bone is a group: layers moved into it turn with it, child bones too. Turn it by \
               animating its rotation (the joint is its anchor). Answers the layer id.",
        params: &[
            Param::req("x", POS, "Joint x."),
            Param::req("y", POS, "Joint y."),
            Param::req("tip_x", POS, "Tip x."),
            Param::req("tip_y", POS, "Tip y."),
            Param::opt("parent", Ty::Layer, "A bone or group to put it in."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: bone_add,
    },
    Spec {
        name: "bone_set",
        group: Group::Edit,
        summary: "Change a bone's length (one undo step).",
        help: "The length is in the bone's own pixels.",
        params: &[
            Param::req("layer", Ty::Layer, "The bone."),
            Param::req(
                "length",
                Ty::Num {
                    min: 0.0,
                    max: 100_000.0,
                },
                "Length in pixels.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: bone_set,
    },
    Spec {
        name: "ik_set",
        group: Group::Edit,
        summary: "Two-bone inverse kinematics on a bone inside a bone: the pair turns so the tip \
                  reaches a target (one undo step).",
        help: "target_x/target_y are canvas pixels (default: where the tip is); bend picks the \
               side the middle joint bends to. Animate the target as bone/ik_target. \
               enabled=false turns it off.",
        params: &[
            Param::req(
                "layer",
                Ty::Layer,
                "The end bone (its parent must be a bone).",
            ),
            Param::opt("enabled", Ty::Bool, "On (default) or off."),
            Param::opt("target_x", POS, "Target x."),
            Param::opt("target_y", POS, "Target y."),
            Param::opt("bend", Ty::Bool, "true = the middle joint bends clockwise."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: ik_set,
    },
    Spec {
        name: "rig_get",
        group: Group::Read,
        summary: "Every bone: parent, joint and tip on the canvas, length and IK.",
        help: "Changes nothing.",
        params: &[],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: rig_get,
    },
    Spec {
        name: "modifier_add",
        group: Group::Edit,
        summary: "Add a modifier (wiggle, spring, delay, smooth, loop, pingpong, clamp) to a \
                  property's track (one undo step).",
        help: "A property without a track gets one with its value now as a key. Modifiers work \
               after the keys, in list order, and the same time always gives the same value. \
               Settings: wiggle frequency (Hz), amplitude, octaves, seed, roughness; spring \
               frequency (Hz), decay; delay seconds; smooth window (s), samples; loop/pingpong \
               before (1 = also before the first key); clamp min, max. Answers the modifier's \
               index.",
        params: &[
            Param::req("layer", Ty::Layer, "The layer."),
            Param::req(
                "property",
                Ty::Str,
                "Property id (position, rotation, opacity ...).",
            ),
            Param::req("kind", Ty::Enum(&KIND_IDS), "The modifier."),
            Param::opt("settings", Ty::Numbers, "Its settings in order (see help)."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: modifier_add,
    },
    Spec {
        name: "modifier_set",
        group: Group::Edit,
        summary: "Change a modifier's settings or switch it on or off (one undo step).",
        help: "Only what is given changes. Settings out of range are brought into it.",
        params: &[
            Param::req("layer", Ty::Layer, "The layer."),
            Param::req("property", Ty::Str, "Property id."),
            Param::req(
                "index",
                Ty::Int { min: 0, max: 15 },
                "The modifier's index.",
            ),
            Param::opt("settings", Ty::Numbers, "Its settings in order."),
            Param::opt("enabled", Ty::Bool, "On or off."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: modifier_set,
    },
    Spec {
        name: "modifier_remove",
        group: Group::Edit,
        summary: "Take a modifier off a property's track (one undo step).",
        help: "The keys stay.",
        params: &[
            Param::req("layer", Ty::Layer, "The layer."),
            Param::req("property", Ty::Str, "Property id."),
            Param::req(
                "index",
                Ty::Int { min: 0, max: 15 },
                "The modifier's index.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: true,
        handler: modifier_remove,
    },
    Spec {
        name: "modifier_list",
        group: Group::Read,
        summary: "The modifiers of a layer's tracks, with their settings by name.",
        help: "Changes nothing. Kinds this version does not know are listed with known=false.",
        params: &[Param::req("layer", Ty::Layer, "The layer.")],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: modifier_list,
    },
];

fn e(s: String) -> ApiError {
    ApiError::new(s)
}

fn pin_arg(a: &Args) -> u16 {
    a.int("pin").unwrap_or(0).clamp(0, 65535) as u16
}

fn to_layer(ui: &Ui, id: LayerId, x: f64, y: f64) -> Result<[f32; 2], ApiError> {
    let inv = ui
        .doc
        .effective_transform(id)
        .inverse()
        .ok_or_else(|| ApiError::new("the layer is flattened"))?;
    let p = inv.apply((x as f32, y as f32));
    Ok([p.0, p.1])
}

fn prop_arg(a: &Args) -> Result<Prop, ApiError> {
    let w = a.text("property").unwrap_or_default();
    Prop::parse(w).ok_or_else(|| ApiError::new(format!("unknown property id '{w}'")))
}

/// Runs `f` as one agent step (or inside the open transaction) and turns its error into the
/// command's error.
fn step<T>(ui: &mut Ui, f: impl FnOnce(&mut Ui) -> Result<T, String>) -> Result<T, ApiError> {
    let mut out = None;
    ui.api_run(|ui| out = Some(f(ui)))?;
    out.unwrap_or_else(|| Err("nothing happened".into()))
        .map_err(e)
}

fn puppet_add(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let cell = a.int("cell").unwrap_or(0).clamp(0, 512) as u32;
    step(ui, |ui| ui.puppet_add(id, cell))?;
    let p = ui
        .doc
        .puppet(id)
        .ok_or_else(|| ApiError::new("no puppet"))?;
    Ok(Out::json(json!({
        "ok": true,
        "points": p.rest.len(),
        "triangles": p.tris.len(),
        "cell": p.cell,
    })))
}

fn puppet_remove(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    if a.flag("apply") == Some(true) {
        step(ui, |ui| ui.puppet_apply(id))?;
    } else {
        step(ui, |ui| ui.puppet_remove(id))?;
    }
    Ok(Out::ok("puppet removed"))
}

fn puppet_pin_add(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let at = to_layer(ui, id, a.num("x").unwrap_or(0.0), a.num("y").unwrap_or(0.0))?;
    let (st, rad) = (a.num("stiffness"), a.num("radius"));
    let pin = step(ui, |ui| {
        let pin = ui.puppet_pin_add(id, at)?;
        if st.is_some() || rad.is_some() {
            // Folded into the same agent step.
            ui.puppet_edit(id, "Pin settings", |p| {
                if let Some(q) = p.pin_mut(pin) {
                    if let Some(s) = st {
                        q.stiffness = s as f32;
                    }
                    if let Some(r) = rad {
                        q.radius = r as f32;
                    }
                }
                Ok(())
            })?;
        }
        Ok(pin)
    })?;
    Ok(Out::json(json!({
        "ok": true,
        "pin": pin,
        "property": Prop::PinPos(pin).id(),
    })))
}

fn puppet_pin_move(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let pin = pin_arg(a);
    let to = to_layer(ui, id, a.num("x").unwrap_or(0.0), a.num("y").unwrap_or(0.0))?;
    step(ui, |ui| ui.puppet_pin_move(id, pin, to))?;
    Ok(Out::ok("pin moved"))
}

fn puppet_pin_set(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let pin = pin_arg(a);
    let bone = match a.text("bone") {
        None => None,
        Some("") => Some(None),
        Some(t) => Some(Some(super::value::resolve_layer(ui, &json!(t))?)),
    };
    let (st, rad) = (a.num("stiffness"), a.num("radius"));
    step(ui, |ui| {
        if ui.doc.puppet(id).and_then(|p| p.pin(pin)).is_none() {
            return Err("there is no such pin".into());
        }
        if st.is_some() || rad.is_some() {
            ui.puppet_edit(id, "Pin settings", |p| {
                if let Some(q) = p.pin_mut(pin) {
                    if let Some(s) = st {
                        q.stiffness = s as f32;
                    }
                    if let Some(r) = rad {
                        q.radius = r as f32;
                    }
                }
                Ok(())
            })?;
        }
        if let Some(b) = bone {
            ui.puppet_pin_bind(id, pin, b)?;
        }
        Ok(())
    })?;
    Ok(Out::ok("pin changed"))
}

fn puppet_pin_delete(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let pin = pin_arg(a);
    step(ui, |ui| ui.puppet_pin_delete(id, pin))?;
    Ok(Out::ok("pin removed"))
}

fn puppet_skin(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let bones = a.layers(ui, "bones")?;
    step(ui, |ui| ui.puppet_skin(id, &bones))?;
    Ok(Out::ok(if bones.is_empty() {
        "skin removed"
    } else {
        "skinned"
    }))
}

fn puppet_get(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let p = ui
        .doc
        .puppet(id)
        .ok_or_else(|| ApiError::new("the layer has no puppet pins"))?;
    let eff = ui.doc.effective_transform(id);
    let targets = ui.doc.pin_targets(id);
    let pins: Vec<Value> = p
        .pins
        .iter()
        .zip(targets)
        .map(|(q, t)| {
            let c = eff.apply((t[0], t[1]));
            let r = eff.apply((q.rest[0], q.rest[1]));
            json!({
                "pin": q.id,
                "property": Prop::PinPos(q.id).id(),
                "rest": [r.0, r.1],
                "at": [c.0, c.1],
                "stiffness": q.stiffness,
                "radius": q.radius,
                "bone": q.bone.map(|(b, _)| b.0),
            })
        })
        .collect();
    Ok(Out::json(json!({
        "layer": id.0,
        "points": p.rest.len(),
        "triangles": p.tris.len(),
        "cell": p.cell,
        "pins": pins,
        "skin": p.skin.as_ref().map(|s| s.bones.iter().map(|b| b.0).collect::<Vec<_>>()),
    })))
}

fn bone_add(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let parent = if a.has("parent") {
        Some(a.layer(ui, "parent")?)
    } else {
        None
    };
    let n = |k: &str| a.num(k).unwrap_or(0.0) as f32;
    let (head, tip) = ([n("x"), n("y")], [n("tip_x"), n("tip_y")]);
    let id = step(ui, |ui| ui.bone_add(parent, head, tip))?;
    Ok(Out::json(json!({"ok": true, "layer": id.0})))
}

fn bone_set(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let len = a.num("length").unwrap_or(0.0) as f32;
    step(ui, |ui| ui.bone_edit(id, |b| b.length = len))?;
    Ok(Out::ok("bone changed"))
}

fn ik_set(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let enabled = a.flag("enabled").unwrap_or(true);
    let target = match (a.num("target_x"), a.num("target_y")) {
        (Some(x), Some(y)) => Some([x as f32, y as f32]),
        (None, None) => None,
        _ => return Err(ApiError::new("give both target_x and target_y")),
    };
    let bend = a.flag("bend");
    step(ui, |ui| ui.ik_set(id, target, bend, enabled))?;
    Ok(Out::json(json!({"ok": true, "tip": ui.bone_tip(id)})))
}

fn rig_get(ui: &mut Ui, _a: &Args) -> Result<Out, ApiError> {
    let bones: Vec<Value> = ui
        .doc
        .walk()
        .into_iter()
        .filter_map(|id| {
            let l = ui.doc.layer(id)?;
            let b = l.bone.as_deref()?;
            let h = ui.doc.effective_transform(id).apply((0.0, 0.0));
            Some(json!({
                "layer": id.0,
                "name": l.name,
                "parent": l.parent.map(|p| p.0),
                "joint": [h.0, h.1],
                "tip": ui.bone_tip(id),
                "length": b.length,
                "ik": b.ik.map(|i| json!({
                    "target": i.target, "bend": i.bend, "enabled": i.enabled,
                })),
            }))
        })
        .collect();
    Ok(Out::json(json!({ "bones": bones })))
}

fn modifier_add(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let p = prop_arg(a)?;
    let kind = ModKind::parse(a.text("kind").unwrap_or_default())
        .ok_or_else(|| ApiError::new("unknown modifier kind"))?;
    let settings = a.numbers("settings");
    let at = step(ui, |ui| {
        let at = ui.modifier_add(id, p, kind)?;
        if let Some(s) = settings.clone() {
            ui.modifier_edit(id, p, at, |m| m.params = s)?;
        }
        Ok(at)
    })?;
    Ok(Out::json(json!({"ok": true, "index": at})))
}

fn modifier_set(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let p = prop_arg(a)?;
    let index = a.int("index").unwrap_or(0).max(0) as usize;
    let settings = a.numbers("settings");
    let enabled = a.flag("enabled");
    step(ui, |ui| {
        ui.modifier_edit(id, p, index, |m| {
            if let Some(s) = settings {
                m.params = s;
            }
            if let Some(on) = enabled {
                m.enabled = on;
            }
        })
    })?;
    Ok(Out::ok("modifier changed"))
}

fn modifier_remove(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let p = prop_arg(a)?;
    let index = a.int("index").unwrap_or(0).max(0) as usize;
    step(ui, |ui| ui.modifier_remove(id, p, index))?;
    Ok(Out::ok("modifier removed"))
}

fn modifier_list(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let tracks: Vec<Value> = ui
        .doc
        .anim()
        .layer_tracks(id)
        .filter(|t| !t.modifiers.is_empty())
        .map(|t| {
            let mods: Vec<Value> = t
                .modifiers
                .iter()
                .enumerate()
                .map(|(i, m)| match m.kind() {
                    Some(k) => {
                        let mut s = serde_json::Map::new();
                        for (j, name) in k.params().iter().enumerate() {
                            s.insert((*name).into(), json!(m.param(j)));
                        }
                        json!({"index": i, "kind": k.id(), "known": true,
                               "enabled": m.enabled, "settings": s})
                    }
                    None => json!({"index": i, "kind": m.kind, "known": false,
                                   "enabled": m.enabled}),
                })
                .collect();
            json!({"property": t.prop.id(), "modifiers": mods})
        })
        .collect();
    let _ = MOD_KINDS;
    Ok(Out::json(json!({"layer": id.0, "tracks": tracks})))
}
