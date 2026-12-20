//! 3D layers, the camera, lights, depth of field and motion blur for agents (model in
//! `nvp_core::space3d`). Every value set here is also an animatable property: animate it with
//! `anim_set` and the property ids 3d/z, 3d/x_rotation, 3d/y_rotation, 3d/orientation,
//! 3d/anchor_z, camera/zoom, camera/target, camera/focus, camera/aperture, light/intensity,
//! light/colour, light/cone, light/feather.

use serde_json::{Value, json};

use nvp_core::space3d::{LightKind, MotionBlur};
use nvp_core::{LayerId, LayerKind};

use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;

const KINDS: [&str; 4] = ["ambient", "parallel", "point", "spot"];

const POS: Ty = Ty::Num {
    min: -1.0e6,
    max: 1.0e6,
};
const ANGLE: Ty = Ty::Num {
    min: -36_000.0,
    max: 36_000.0,
};

const LAYER_3D_PARAMS: &[Param] = &[
    Param::req("layer", Ty::Layer, "The layer (not a group)."),
    Param::opt("enabled", Ty::Bool, "The 3D switch."),
    Param::opt("z", POS, "Z position (positive = away from the viewer)."),
    Param::opt("x_rotation", ANGLE, "X rotation in degrees."),
    Param::opt("y_rotation", ANGLE, "Y rotation in degrees."),
    Param::opt(
        "orientation",
        Ty::Numbers,
        "Orientation: three angles (x, y, z).",
    ),
    Param::opt(
        "anchor_z",
        POS,
        "How far the plane sits from its anchor along Z.",
    ),
    Param::opt("lit", Ty::Bool, "Takes light from the scene's lights."),
    Param::opt("motion_blur", Ty::Bool, "The layer's motion-blur switch."),
];

const CAMERA_PARAMS: &[Param] = &[
    Param::opt("x", POS, "Position x (canvas pixels)."),
    Param::opt("y", POS, "Position y (canvas pixels)."),
    Param::opt("z", POS, "Position z (negative = in front of the canvas)."),
    Param::opt(
        "zoom",
        Ty::Num {
            min: 1.0,
            max: 1.0e6,
        },
        "Focal length in canvas pixels.",
    ),
    Param::opt(
        "target",
        Ty::Numbers,
        "Point of interest x, y, z (the camera looks at it).",
    ),
    Param::opt(
        "one_node",
        Ty::Bool,
        "true: no point of interest; the camera is turned by orientation and rotations.",
    ),
    Param::opt(
        "orientation",
        Ty::Numbers,
        "Orientation: three angles (x, y, z).",
    ),
    Param::opt("x_rotation", ANGLE, "X rotation in degrees."),
    Param::opt("y_rotation", ANGLE, "Y rotation in degrees."),
    Param::opt(
        "depth_of_field",
        Ty::Bool,
        "Blur 3D layers away from the focus distance.",
    ),
    Param::opt(
        "focus",
        Ty::Num {
            min: 1.0,
            max: 1.0e6,
        },
        "Focus distance from the camera.",
    ),
    Param::opt(
        "aperture",
        Ty::Num {
            min: 0.0,
            max: 1000.0,
        },
        "Blur radius of a layer twice as far as the focus distance.",
    ),
];

const LIGHT_PARAMS: &[Param] = &[
    Param::opt(
        "kind",
        Ty::Enum(&KINDS),
        "ambient, parallel, point or spot.",
    ),
    Param::opt("x", POS, "Position x."),
    Param::opt("y", POS, "Position y."),
    Param::opt("z", POS, "Position z."),
    Param::opt(
        "target",
        Ty::Numbers,
        "Where a parallel or spot light points: x, y, z.",
    ),
    Param::opt("colour", Ty::Color, "Light colour."),
    Param::opt(
        "intensity",
        Ty::Num {
            min: 0.0,
            max: 10.0,
        },
        "1 = 100 %.",
    ),
    Param::opt(
        "cone",
        Ty::Num {
            min: 1.0,
            max: 179.0,
        },
        "Spot cone angle in degrees.",
    ),
    Param::opt(
        "feather",
        Ty::Num { min: 0.0, max: 1.0 },
        "Share of the spot cone that fades out.",
    ),
];

pub static SPECS: &[Spec] = &[
    Spec {
        name: "layer_3d",
        group: Group::Edit,
        summary: "Make a layer 3D (Z position, X/Y rotation, orientation) and set its \
                  motion-blur switch (one undo step).",
        help: "A 3D layer is a flat picture turned and placed in 3D space and seen through the \
               camera (the default camera, or the topmost camera layer): its 2D transform still \
               places it in its plane, its Z rotation is the 2D rotation. 3D layers next to \
               each other are drawn far to near. Lights shade layers that take light. \
               motion_blur works for 2D and 3D layers while the comp's motion blur is on \
               (motion_blur_set). Answers the settings.",
        params: LAYER_3D_PARAMS,
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: layer_3d,
    },
    Spec {
        name: "camera_add",
        group: Group::Edit,
        summary: "Add a camera layer that sees the 3D layers (one undo step).",
        help: "Without settings the camera sits in front of the canvas centre and looks at it, \
               so nothing changes until it is moved, turned or zoomed. A camera is an empty \
               group; the topmost visible one is used. Animate it like any layer (position) \
               and with camera/zoom, camera/target, camera/focus, camera/aperture, 3d/z. \
               Answers the layer id.",
        params: CAMERA_PARAMS,
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: camera_add,
    },
    Spec {
        name: "camera_set",
        group: Group::Edit,
        summary: "Change a camera layer: position, point of interest, zoom, depth of field \
                  (one undo step).",
        help: "Only the settings given change. See camera_add.",
        params: &[
            Param::req("layer", Ty::Layer, "The camera layer."),
            Param::opt("x", POS, "Position x (canvas pixels)."),
            Param::opt("y", POS, "Position y (canvas pixels)."),
            Param::opt("z", POS, "Position z (negative = in front of the canvas)."),
            Param::opt(
                "zoom",
                Ty::Num {
                    min: 1.0,
                    max: 1.0e6,
                },
                "Focal length in canvas pixels.",
            ),
            Param::opt("target", Ty::Numbers, "Point of interest x, y, z."),
            Param::opt("one_node", Ty::Bool, "true: no point of interest."),
            Param::opt("orientation", Ty::Numbers, "Orientation: three angles."),
            Param::opt("x_rotation", ANGLE, "X rotation in degrees."),
            Param::opt("y_rotation", ANGLE, "Y rotation in degrees."),
            Param::opt("depth_of_field", Ty::Bool, "Depth of field."),
            Param::opt(
                "focus",
                Ty::Num {
                    min: 1.0,
                    max: 1.0e6,
                },
                "Focus distance.",
            ),
            Param::opt(
                "aperture",
                Ty::Num {
                    min: 0.0,
                    max: 1000.0,
                },
                "Blur radius at twice the focus distance.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: camera_set,
    },
    Spec {
        name: "light_add",
        group: Group::Edit,
        summary: "Add a light that shades 3D layers (one undo step).",
        help: "ambient lights every lit 3D layer evenly; parallel shines from its position \
               towards its target; point from its position in every direction; spot like a \
               point light inside a cone towards its target. Each lit 3D layer gets one shade \
               (from its anchor). Animate with light/intensity, light/colour, light/cone, \
               light/feather, 3d/z and position. Answers the layer id.",
        params: LIGHT_PARAMS,
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: light_add,
    },
    Spec {
        name: "light_set",
        group: Group::Edit,
        summary: "Change a light layer (one undo step).",
        help: "Only the settings given change. See light_add.",
        params: &[
            Param::req("layer", Ty::Layer, "The light layer."),
            Param::opt(
                "kind",
                Ty::Enum(&KINDS),
                "ambient, parallel, point or spot.",
            ),
            Param::opt("x", POS, "Position x."),
            Param::opt("y", POS, "Position y."),
            Param::opt("z", POS, "Position z."),
            Param::opt("target", Ty::Numbers, "Target x, y, z."),
            Param::opt("colour", Ty::Color, "Light colour."),
            Param::opt(
                "intensity",
                Ty::Num {
                    min: 0.0,
                    max: 10.0,
                },
                "1 = 100 %.",
            ),
            Param::opt(
                "cone",
                Ty::Num {
                    min: 1.0,
                    max: 179.0,
                },
                "Spot cone angle.",
            ),
            Param::opt(
                "feather",
                Ty::Num { min: 0.0, max: 1.0 },
                "Spot cone feather.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: light_set,
    },
    Spec {
        name: "motion_blur_set",
        group: Group::Edit,
        summary: "The comp's motion blur: on/off, shutter angle and phase, samples (one undo \
                  step).",
        help: "Layers with their own motion-blur switch (layer_3d motion_blur) are blurred \
               along their motion over the time the shutter is open: shutter_angle degrees of a \
               frame (180 = half), starting shutter_phase degrees from the frame's time (-90 = \
               centred on it for a 180 degree shutter). samples is the most time samples per \
               frame (2..16); a layer that moves little gets fewer, one that stands still none. \
               Answers the settings.",
        params: &[
            Param::opt("enabled", Ty::Bool, "The comp switch."),
            Param::opt(
                "shutter_angle",
                Ty::Num {
                    min: 0.0,
                    max: 720.0,
                },
                "Degrees of a frame the shutter is open.",
            ),
            Param::opt(
                "shutter_phase",
                Ty::Num {
                    min: -360.0,
                    max: 360.0,
                },
                "Degrees of a frame at which it opens.",
            ),
            Param::opt(
                "samples",
                Ty::Int { min: 2, max: 16 },
                "Most samples per frame.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: motion_blur_set,
    },
    Spec {
        name: "scene_get",
        group: Group::Read,
        summary: "The 3D scene now: camera, lights, 3D and motion-blurred layers in drawing \
                  order with their depth, blur samples and light.",
        help: "Changes nothing. depth is the distance in front of the camera of a 3D layer's \
               anchor; samples is how many time samples its motion blur uses at the playhead \
               (1 = none); shade is the light it receives (1 = unlit).",
        params: &[],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: scene_get,
    },
];

fn err(e: String) -> ApiError {
    ApiError::new(e)
}

fn three(a: &Args, name: &str) -> Result<Option<[f32; 3]>, ApiError> {
    match a.numbers(name) {
        None => Ok(None),
        Some(v) if v.len() == 3 && v.iter().all(|x| x.is_finite()) => {
            Ok(Some([v[0] as f32, v[1] as f32, v[2] as f32]))
        }
        Some(_) => Err(ApiError::new(format!(
            "{name} takes three numbers (x, y, z)"
        ))),
    }
}

fn space_json(ui: &Ui, id: LayerId) -> Value {
    let s = ui.doc.space(id).cloned().unwrap_or_default();
    let mut o = json!({
        "layer": id.0,
        "three_d": s.three_d,
        "motion_blur": s.motion_blur,
        "z": s.z,
        "x_rotation": s.x_rotation,
        "y_rotation": s.y_rotation,
        "orientation": s.orientation,
        "anchor_z": s.anchor_z,
        "lit": s.lit,
    });
    if let Some(c) = s.camera {
        o["camera"] = json!({
            "zoom": c.zoom,
            "target": c.target,
            "depth_of_field": c.dof,
            "focus": c.focus,
            "aperture": c.aperture,
        });
    }
    if let Some(l) = s.light {
        o["light"] = json!({
            "kind": l.kind.code(),
            "colour": l.colour,
            "intensity": l.intensity,
            "target": l.target,
            "cone": l.cone,
            "feather": l.feather,
        });
    }
    let t = ui.doc.layer(id).map(|l| l.transform).unwrap_or_default();
    o["x"] = json!(t.tx);
    o["y"] = json!(t.ty);
    o
}

fn layer_3d(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let layer = a.layer(ui, "layer")?;
    let orientation = three(a, "orientation")?;
    let mut res = Ok(());
    ui.api_run(|ui| {
        res = ui.edit_layer_space(layer, |s| {
            if let Some(v) = a.flag("enabled") {
                s.three_d = v;
            }
            if let Some(v) = a.flag("motion_blur") {
                s.motion_blur = v;
            }
            if let Some(v) = a.flag("lit") {
                s.lit = v;
            }
            if let Some(v) = a.num("z") {
                s.z = v as f32;
            }
            if let Some(v) = a.num("x_rotation") {
                s.x_rotation = v as f32;
            }
            if let Some(v) = a.num("y_rotation") {
                s.y_rotation = v as f32;
            }
            if let Some(v) = a.num("anchor_z") {
                s.anchor_z = v as f32;
            }
            if let Some(v) = orientation {
                s.orientation = v;
            }
        });
    })?;
    res.map_err(err)?;
    Ok(Out::json(
        json!({"ok": true, "layer": space_json(ui, layer)}),
    ))
}

/// Applies camera settings of `a` to node `id` (one undo step for the space, one for a move).
fn apply_camera(ui: &mut Ui, id: LayerId, a: &Args) -> Result<(), ApiError> {
    let target = three(a, "target")?;
    let orientation = three(a, "orientation")?;
    if ui.doc.space(id).and_then(|s| s.camera).is_none() {
        return Err(ApiError::new("this layer is not a camera"));
    }
    move_node(ui, id, a)?;
    let mut res = Ok(());
    ui.api_run(|ui| {
        res = ui.edit_layer_space(id, |s| {
            if let Some(v) = a.num("z") {
                s.z = v as f32;
            }
            if let Some(v) = orientation {
                s.orientation = v;
            }
            if let Some(v) = a.num("x_rotation") {
                s.x_rotation = v as f32;
            }
            if let Some(v) = a.num("y_rotation") {
                s.y_rotation = v as f32;
            }
            if let Some(c) = s.camera.as_mut() {
                if let Some(v) = a.num("zoom") {
                    c.zoom = v as f32;
                }
                if a.flag("one_node") == Some(true) {
                    c.target = None;
                }
                if let Some(t) = target {
                    c.target = Some(t);
                }
                if let Some(v) = a.flag("depth_of_field") {
                    c.dof = v;
                }
                if let Some(v) = a.num("focus") {
                    c.focus = v as f32;
                }
                if let Some(v) = a.num("aperture") {
                    c.aperture = v as f32;
                }
            }
        });
    })?;
    res.map_err(err)
}

/// Moves a camera or light to x, y (canvas) when given.
fn move_node(ui: &mut Ui, id: LayerId, a: &Args) -> Result<(), ApiError> {
    if !a.has("x") && !a.has("y") {
        return Ok(());
    }
    let t = ui.doc.layer(id).map(|l| l.transform).unwrap_or_default();
    let x = a.num("x").map_or(t.tx, |v| v as f32);
    let y = a.num("y").map_or(t.ty, |v| v as f32);
    let moved = nvp_core::Transform { tx: x, ty: y, ..t };
    ui.api_run(|ui| {
        ui.exec(nvp_core::SetTransform::new(id, moved));
        ui.anim_settle_edits();
    })
}

fn camera_add(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    three(a, "target")?;
    three(a, "orientation")?;
    let mut made = Err(String::new());
    ui.api_run(|ui| made = ui.add_camera())?;
    let id = made.map_err(err)?;
    apply_camera(ui, id, a)?;
    Ok(Out::json(json!({"ok": true, "camera": space_json(ui, id)})))
}

fn camera_set(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    apply_camera(ui, id, a)?;
    Ok(Out::json(json!({"ok": true, "camera": space_json(ui, id)})))
}

fn apply_light(ui: &mut Ui, id: LayerId, a: &Args) -> Result<(), ApiError> {
    let target = three(a, "target")?;
    if ui.doc.space(id).and_then(|s| s.light).is_none() {
        return Err(ApiError::new("this layer is not a light"));
    }
    let kind = match a.text("kind") {
        Some(k) => Some(LightKind::from_code(k).ok_or_else(|| ApiError::new("unknown kind"))?),
        None => None,
    };
    move_node(ui, id, a)?;
    let mut res = Ok(());
    ui.api_run(|ui| {
        res = ui.edit_layer_space(id, |s| {
            if let Some(v) = a.num("z") {
                s.z = v as f32;
            }
            if let Some(l) = s.light.as_mut() {
                if let Some(k) = kind {
                    l.kind = k;
                }
                if let Some(t) = target {
                    l.target = t;
                }
                if let Some(c) = a.color("colour") {
                    l.colour = [c[0], c[1], c[2]].map(|v| f32::from(v) / 255.0);
                }
                if let Some(v) = a.num("intensity") {
                    l.intensity = v as f32;
                }
                if let Some(v) = a.num("cone") {
                    l.cone = v as f32;
                }
                if let Some(v) = a.num("feather") {
                    l.feather = v as f32;
                }
            }
        });
    })?;
    res.map_err(err)
}

fn light_add(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    three(a, "target")?;
    let kind = match a.text("kind") {
        Some(k) => LightKind::from_code(k).ok_or_else(|| ApiError::new("unknown kind"))?,
        None => LightKind::Point,
    };
    let mut made = Err(String::new());
    ui.api_run(|ui| made = ui.add_light(kind))?;
    let id = made.map_err(err)?;
    apply_light(ui, id, a)?;
    Ok(Out::json(json!({"ok": true, "light": space_json(ui, id)})))
}

fn light_set(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    apply_light(ui, id, a)?;
    Ok(Out::json(json!({"ok": true, "light": space_json(ui, id)})))
}

fn blur_json(b: MotionBlur) -> Value {
    json!({
        "enabled": b.on,
        "shutter_angle": b.angle,
        "shutter_phase": b.phase,
        "samples": b.samples,
    })
}

fn motion_blur_set(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let mut b = ui.doc.anim().setup.motion_blur;
    if let Some(v) = a.flag("enabled") {
        b.on = v;
    }
    if let Some(v) = a.num("shutter_angle") {
        b.angle = v as f32;
    }
    if let Some(v) = a.num("shutter_phase") {
        b.phase = v as f32;
    }
    if let Some(v) = a.int("samples") {
        b.samples = v.clamp(2, 16) as u32;
    }
    ui.api_run(|ui| ui.set_motion_blur(b))?;
    Ok(Out::json(json!({
        "ok": true,
        "motion_blur": blur_json(ui.doc.anim().setup.motion_blur),
    })))
}

fn scene_get(ui: &mut Ui, _a: &Args) -> Result<Out, ApiError> {
    let rendered = ui.doc.for_render();
    let mut camera = Value::Null;
    let mut lights = Vec::new();
    let mut layers = Vec::new();
    let active = ui.doc.active_camera();
    // In drawing order (bottom first), through the render copy (3D layers sorted by depth).
    let mut order: Vec<LayerId> = Vec::new();
    let mut stack: Vec<LayerId> = rendered.roots().iter().rev().copied().collect();
    while let Some(id) = stack.pop() {
        order.push(id);
        if let Some(l) = rendered.layer(id) {
            stack.extend(l.children.iter().rev().copied());
        }
        if order.len() > 100_000 {
            break;
        }
    }
    for id in order {
        if id.0 as usize >= ui.doc.layer_slots().len() || ui.doc.layer(id).is_none() {
            continue;
        }
        let Some(s) = ui.doc.space(id) else { continue };
        let mut o = space_json(ui, id);
        o["name"] = json!(ui.doc.layer(id).map_or("", |l| l.name.as_str()));
        if s.camera.is_some() {
            o["active"] = json!(Some(id) == active);
            if Some(id) == active || camera.is_null() {
                camera = o;
            }
            continue;
        }
        if s.light.is_some() {
            lights.push(o);
            continue;
        }
        if ui.doc.layer(id).is_some_and(|l| l.kind == LayerKind::Group) {
            continue;
        }
        let shown = rendered.shown_space(id);
        o["samples"] = json!(shown.map_or(1, |s| s.maps.len()));
        o["depth"] = json!(shown.map(|s| s.depth));
        o["shade"] = json!(shown.map_or([1.0; 3], |s| s.shade));
        o["drawn"] = json!(rendered.layer(id).is_some_and(|l| l.visible));
        layers.push(o);
    }
    Ok(Out::json(json!({
        "camera": camera,
        "lights": lights,
        "layers": layers,
        "motion_blur": blur_json(ui.doc.anim().setup.motion_blur),
    })))
}

#[cfg(test)]
#[path = "space3d_tests.rs"]
mod tests;
