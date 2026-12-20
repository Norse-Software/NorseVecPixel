//! Frame-by-frame cels, layer time (remap, stretch, reverse, freeze, loops, speed ramps),
//! precomp clips and markers for agents. Each change is one undo step.

use serde_json::json;

use nvp_core::LayerId;
use nvp_core::anim::clip::marker_colour;
use nvp_core::anim::{Key, LoopMode, MARKER_COLOURS, NamedEase, Time};

use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::animui::MarkerFormat;
use crate::app::Ui;

const FRAME: Ty = Ty::Int {
    min: -10_000_000,
    max: 10_000_000,
};
const COUNT: Ty = Ty::Int { min: 0, max: 8 };
const UNIT: Ty = Ty::Num { min: 0.0, max: 1.0 };
const LOOPS: [&str; 3] = ["once", "loop", "pingpong"];
const FORMATS: [&str; 2] = ["srt", "chapters"];

pub static SPECS: &[Spec] = &[
    Spec {
        name: "anim_cel_layer",
        group: Group::Edit,
        summary: "Make a frame layer for frame-by-frame drawing (one undo step).",
        help: "A group that is no frame layer yet becomes one: its children become cels shown \
               one after the other from the playhead (bottom child first), each for hold \
               frames. Any other layer (or none) gets a new frame layer above it with one blank \
               cel. Paint with the brush tools on a frame layer and the paint goes into the cel \
               at the playhead. Answers the frame layer and its cels.",
        params: &[
            Param::opt(
                "layer",
                Ty::Layer,
                "A group to turn into a frame layer, or where the new one goes.",
            ),
            Param::opt(
                "hold",
                Ty::Int { min: 1, max: 1000 },
                "Frames each child shows (default 1).",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: anim_cel_layer,
    },
    Spec {
        name: "anim_cel_add",
        group: Group::Edit,
        summary: "A new cel at a frame of a frame layer: blank or a copy of the cel there.",
        help: "layer is the frame layer (or one of its cels; default the selection). The new \
               cel shows from frame (default the playhead) until the next exposure. duplicate: \
               copy the drawing that shows there. Answers the new cel.",
        params: &[
            Param::opt("layer", Ty::Layer, "The frame layer (or a cel of it)."),
            Param::opt(
                "duplicate",
                Ty::Bool,
                "Copy the cel that shows (default false: blank).",
            ),
            Param::opt(
                "frame",
                FRAME,
                "Where the cel starts (default: the playhead).",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: anim_cel_add,
    },
    Spec {
        name: "anim_cel_expose",
        group: Group::Edit,
        summary: "Show a cel (or a blank frame) from a frame of a frame layer on.",
        help: "cel is a child of the frame layer, or \"blank\" for an empty frame. It shows from \
               frame (in the frame layer's own time) until the next exposure.",
        params: &[
            Param::req("layer", Ty::Layer, "The frame layer."),
            Param::req("frame", FRAME, "The frame."),
            Param::req(
                "cel",
                Ty::Str,
                "A cel of the frame layer (id or name) or \"blank\".",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: anim_cel_expose,
    },
    Spec {
        name: "anim_cel_hold",
        group: Group::Edit,
        summary: "Set how many frames the cel showing at a frame holds (later ones move).",
        help: "Changes the exposure that shows at frame (default the playhead); every later \
               exposure moves by the difference, like an exposure sheet.",
        params: &[
            Param::req("layer", Ty::Layer, "The frame layer."),
            Param::req(
                "frames",
                Ty::Int {
                    min: 1,
                    max: 100_000,
                },
                "The hold in frames.",
            ),
            Param::opt(
                "frame",
                FRAME,
                "A frame inside the exposure (default: the playhead).",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: anim_cel_hold,
    },
    Spec {
        name: "anim_cel_delete",
        group: Group::Edit,
        summary: "Remove the exposure starting at a frame (the cel layer stays).",
        help: "The drawing before it then holds longer; with ripple the later exposures move \
               up instead.",
        params: &[
            Param::req("layer", Ty::Layer, "The frame layer."),
            Param::req("frame", FRAME, "Where the exposure starts."),
            Param::opt(
                "ripple",
                Ty::Bool,
                "Move later exposures up (default false).",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: anim_cel_delete,
    },
    Spec {
        name: "anim_cel_list",
        group: Group::Read,
        summary: "The exposure sheet of a frame layer.",
        help: "Every exposure: start frame, hold in frames, the cel (id and name) or blank, and \
               which cel shows at the playhead.",
        params: &[Param::req("layer", Ty::Layer, "The frame layer.")],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: anim_cel_list,
    },
    Spec {
        name: "anim_cel_onion",
        group: Group::View,
        summary: "Onion skin and light table settings (a view setting, no undo step).",
        help: "on shows faint drawings before (tinted red) and after (green) the one at the \
               playhead; before/after are how many; opacity of the nearest, falloff per step, \
               tint strength. pin puts a cel on the light table (shown faintly on every \
               frame), unpin takes it off; clear_light_table empties it.",
        params: &[
            Param::opt("on", Ty::Bool, "Onion skin on or off."),
            Param::opt("before", COUNT, "Drawings before."),
            Param::opt("after", COUNT, "Drawings after."),
            Param::opt("opacity", UNIT, "Strength of the nearest ghost."),
            Param::opt("falloff", UNIT, "Fade per further ghost."),
            Param::opt("tint", UNIT, "How strongly ghosts are tinted."),
            Param::opt("pin", Ty::Layer, "A cel to pin on the light table."),
            Param::opt("unpin", Ty::Layer, "A cel to take off the light table."),
            Param::opt("clear_light_table", Ty::Bool, "Empty the light table."),
        ],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: anim_cel_onion,
    },
    Spec {
        name: "anim_remap",
        group: Group::Edit,
        summary: "A layer's or clip's own time: start, speed, reverse, loop, freeze, remap, ramp.",
        help: "Everything inside a group or symbol instance runs on its clock too. start = the \
               frame where the layer's own time zero plays; speed in percent (50 = half speed, \
               twice as long); reverse plays backwards from the end of length; loop = once | \
               loop | pingpong after length frames (0 = the timeline); freeze = hold the \
               layer's own frame (-1 = run again). remap = pairs [frame, own frame, ...]: \
               keys from timeline frames to the layer's frames (replace start/speed/reverse), \
               eased with ease (a NamedEase word: linear, easy_ease ...). ramp = [from frame, \
               to frame, from %, to %]: an eased speed ramp. posterize = steps per second of \
               its own time (stepped motion). clear removes the clock. Answers \
               the clock.",
        params: &[
            Param::req("layer", Ty::Layer, "The layer, group or symbol instance."),
            Param::opt("start", FRAME, "Frame where its own time zero plays."),
            Param::opt(
                "speed",
                Ty::Num {
                    min: 1.0,
                    max: 10_000.0,
                },
                "Speed in percent.",
            ),
            Param::opt("reverse", Ty::Bool, "Play backwards."),
            Param::opt("loop", Ty::Enum(&LOOPS), "What happens after its length."),
            Param::opt(
                "length",
                Ty::Int {
                    min: 0,
                    max: 10_000_000,
                },
                "Its length in frames (0 = the timeline).",
            ),
            Param::opt(
                "freeze",
                FRAME,
                "Hold this frame of its own time (-1: run again).",
            ),
            Param::opt("remap", Ty::Numbers, "Pairs: timeline frame, own frame."),
            Param::opt("ease", Ty::Str, "Ease of the remap keys (default linear)."),
            Param::opt("ramp", Ty::Numbers, "from frame, to frame, from %, to %."),
            Param::opt(
                "posterize",
                Ty::Num {
                    min: 0.0,
                    max: 240.0,
                },
                "Show only this many frames per second of its own time (choppy, stepped \
                 motion); 0 turns it off.",
            ),
            Param::opt("clear", Ty::Bool, "Remove the clock."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: anim_remap,
    },
    Spec {
        name: "anim_precomp_make",
        group: Group::Edit,
        summary: "Make layers a precomp: a symbol with its own timeline played by an instance.",
        help: "The layers (default the selection; one group) move into a hidden master and an \
               instance takes their place; their animation plays inside the clip. Give the \
               instance its own time with anim_remap (start, speed, loop ...); place more with \
               anim_precomp_place. Answers the symbol and the instance.",
        params: &[Param::opt(
            "layers",
            Ty::Layers,
            "The layers (default: the selection).",
        )],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: anim_precomp_make,
    },
    Spec {
        name: "anim_precomp_place",
        group: Group::Edit,
        summary: "Place one more instance of a precomp, starting at a frame.",
        help: "The new instance plays the symbol's timeline from start (default the playhead), \
               looped with loop. Answers the instance.",
        params: &[
            Param::req(
                "symbol",
                Ty::Int {
                    min: 0,
                    max: 1_000_000,
                },
                "The symbol id.",
            ),
            Param::opt(
                "start",
                FRAME,
                "Frame where it starts (default: the playhead).",
            ),
            Param::opt("loop", Ty::Enum(&LOOPS), "What happens after its length."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: anim_precomp_place,
    },
    Spec {
        name: "anim_precomp_edit",
        group: Group::View,
        summary: "Edit a precomp in place (its master shows), or finish with done.",
        help: "symbol or instance names the precomp. While editing, the timeline shows a \
               breadcrumb; keys made then are the master's, played by every instance. done \
               ends editing and updates the instances.",
        params: &[
            Param::opt(
                "symbol",
                Ty::Int {
                    min: 0,
                    max: 1_000_000,
                },
                "The symbol id.",
            ),
            Param::opt("instance", Ty::Layer, "An instance of it."),
            Param::opt("done", Ty::Bool, "Finish editing."),
        ],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: anim_precomp_edit,
    },
    Spec {
        name: "anim_precomp_list",
        group: Group::Read,
        summary: "The precomps (symbols): their instances and each instance's clock.",
        help: "For every symbol: id, name, master layer, instances with their clock (start \
               frame, speed %, reverse, loop, length, freeze) and whether it is being edited.",
        params: &[],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: anim_precomp_list,
    },
    Spec {
        name: "anim_marker_add",
        group: Group::Edit,
        summary: "Add a marker (named, coloured) to the timeline or a layer.",
        help: "At frame (default the playhead). duration in frames makes it a span (a chapter \
               or subtitle length). colour: red, orange, yellow, green, cyan, blue, violet, \
               grey or 0..7. Answers its id.",
        params: &[
            Param::opt("name", Ty::Str, "The name."),
            Param::opt("frame", FRAME, "Where (default: the playhead)."),
            Param::opt(
                "duration",
                Ty::Int {
                    min: 0,
                    max: 10_000_000,
                },
                "Length in frames.",
            ),
            Param::opt("colour", Ty::Str, "Colour name or number."),
            Param::opt(
                "layer",
                Ty::Layer,
                "A layer marker (default: the timeline's).",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: anim_marker_add,
    },
    Spec {
        name: "anim_marker_set",
        group: Group::Edit,
        summary: "Change a marker: name, frame, duration, colour.",
        help: "Only the given settings change.",
        params: &[
            Param::req(
                "id",
                Ty::Int {
                    min: 1,
                    max: 1_000_000,
                },
                "The marker id.",
            ),
            Param::opt("name", Ty::Str, "The name."),
            Param::opt("frame", FRAME, "Where."),
            Param::opt(
                "duration",
                Ty::Int {
                    min: 0,
                    max: 10_000_000,
                },
                "Length in frames.",
            ),
            Param::opt("colour", Ty::Str, "Colour name or number."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: anim_marker_set,
    },
    Spec {
        name: "anim_marker_delete",
        group: Group::Edit,
        summary: "Delete a marker.",
        help: "One undo step.",
        params: &[Param::req(
            "id",
            Ty::Int {
                min: 1,
                max: 1_000_000,
            },
            "The marker id.",
        )],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: anim_marker_delete,
    },
    Spec {
        name: "anim_marker_list",
        group: Group::Read,
        summary: "Every marker: id, frame, duration, name, colour, layer.",
        help: "Sorted by time.",
        params: &[],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: anim_marker_list,
    },
    Spec {
        name: "anim_marker_jump",
        group: Group::View,
        summary: "Move the playhead to the next (or previous) marker.",
        help: "Timeline markers and those of the selected layers count. Answers the frame, or \
               an error when there is none that way.",
        params: &[Param::opt(
            "forward",
            Ty::Bool,
            "Next (default) or previous.",
        )],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: anim_marker_jump,
    },
    Spec {
        name: "anim_marker_export",
        group: Group::Read,
        summary: "The timeline markers as SubRip subtitles or a chapter list (text).",
        help: "format srt: each marker is a subtitle until its end (its duration, else the next \
               marker, else two seconds). chapters: one \"HH:MM:SS.mmm Name\" line per marker, \
               with an Intro chapter at zero when the first marker is later. Layer markers are \
               left out. Answers the text; anim_marker_write writes it to a file.",
        params: &[Param::req("format", Ty::Enum(&FORMATS), "srt or chapters.")],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: anim_marker_export,
    },
    Spec {
        name: "anim_marker_write",
        group: Group::Files,
        summary: "Write the timeline markers to a subtitle (.srt) or chapter (.txt) file.",
        help: "As anim_marker_export, into a file in an allowed folder; overwrite: true to \
               replace one.",
        params: &[
            Param::req("format", Ty::Enum(&FORMATS), "srt or chapters."),
            Param::req("path", Ty::Str, "The file."),
            Param::opt("overwrite", Ty::Bool, "Replace an existing file."),
        ],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: anim_marker_write,
    },
];

fn err(e: impl Into<String>) -> ApiError {
    ApiError::new(e.into())
}

fn frame_t(ui: &Ui, f: i64) -> Time {
    ui.doc.anim().setup.fps.frame_time(f)
}

fn frame_of(ui: &Ui, t: Time) -> i64 {
    ui.doc.anim().setup.fps.frame_at(t)
}

fn frame_layer(ui: &Ui, a: &Args) -> Result<LayerId, ApiError> {
    let id = if a.has("layer") {
        a.layer(ui, "layer")?
    } else {
        ui.selected
            .ok_or_else(|| err("give layer (no layer is selected)"))?
    };
    ui.frame_layer_of(id)
        .ok_or_else(|| err("that layer is no frame layer (make one with anim_cel_layer)"))
}

fn cels_json(ui: &Ui, f: LayerId) -> serde_json::Value {
    let ids: Vec<u32> = ui
        .doc
        .layer(f)
        .map(|l| l.children.iter().map(|c| c.0).collect())
        .unwrap_or_default();
    json!(ids)
}

fn anim_cel_layer(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let of = if a.has("layer") {
        Some(a.layer(ui, "layer")?)
    } else {
        ui.selected
    };
    let hold = a.int("hold").unwrap_or(1);
    let mut res = Err(String::new());
    ui.api_run(|ui| res = ui.anim_make_frame_layer(of, hold))?;
    let f = res.map_err(err)?;
    Ok(Out::json(
        json!({"ok": true, "layer": f.0, "cels": cels_json(ui, f)}),
    ))
}

fn anim_cel_add(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let f = frame_layer(ui, a)?;
    if let Some(fr) = a.int("frame") {
        ui.anim_go_to_frame(fr);
    }
    let dup = a.flag("duplicate").unwrap_or(false);
    let mut res = Err(String::new());
    ui.api_run(|ui| res = ui.anim_new_cel_in(f, dup))?;
    let c = res.map_err(err)?;
    Ok(Out::json(json!({"ok": true, "cel": c.0, "layer": f.0})))
}

fn anim_cel_expose(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let f = frame_layer(ui, a)?;
    let frame = a.int("frame").unwrap_or(0);
    let word = a.text("cel").unwrap_or("blank");
    let cel = if word.eq_ignore_ascii_case("blank") || word.eq_ignore_ascii_case("none") {
        None
    } else {
        let id = super::value::resolve_layer(ui, &json!(word))?;
        if ui.doc.layer(id).and_then(|l| l.parent) != Some(f) {
            return Err(err("that cel is not a child of the frame layer"));
        }
        Some(id)
    };
    let mut ok = false;
    ui.api_run(|ui| ok = ui.anim_expose(f, frame, cel))?;
    if !ok {
        return Err(err("the exposure could not be set"));
    }
    Ok(Out::json(json!({"ok": true})))
}

fn anim_cel_hold(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let f = frame_layer(ui, a)?;
    if let Some(fr) = a.int("frame") {
        ui.anim_go_to_frame(fr);
    }
    let frames = a.int("frames").unwrap_or(1);
    let mut ok = false;
    ui.api_run(|ui| ok = ui.anim_set_hold_here(f, frames))?;
    if !ok {
        return Err(err("no exposure shows at that frame"));
    }
    Ok(Out::json(json!({"ok": true})))
}

fn anim_cel_delete(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let f = frame_layer(ui, a)?;
    let t = frame_t(ui, a.int("frame").unwrap_or(0));
    let ripple = a.flag("ripple").unwrap_or(false);
    let mut ok = false;
    ui.api_run(|ui| {
        ok = ui.anim_edit_sheet(f, "Delete exposure", |s, end| s.remove(t, ripple, end))
    })?;
    if !ok {
        return Err(err("no exposure starts at that frame"));
    }
    Ok(Out::json(json!({"ok": true})))
}

fn anim_cel_list(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let f = frame_layer(ui, a)?;
    let sheet = ui.doc.anim().cel_sheet(f).cloned().unwrap_or_default();
    let end = ui.doc.anim().setup.duration;
    let list: Vec<serde_json::Value> = sheet
        .exposures
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let name = e
                .cel
                .and_then(|c| ui.doc.layer(c))
                .map(|l| l.name.clone());
            json!({
                "frame": frame_of(ui, e.t),
                "hold": frame_of(ui, Time(sheet.hold(i, end).0 + ui.doc.anim().setup.fps.frame_len() / 2)),
                "cel": e.cel.map(|c| c.0),
                "name": name,
            })
        })
        .collect();
    let showing = sheet.exposed_at(ui.anim_local(f)).map(|c| c.0);
    Ok(Out::json(json!({
        "layer": f.0,
        "cels": cels_json(ui, f),
        "exposures": list,
        "showing": showing,
    })))
}

fn anim_cel_onion(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let mut o = ui.anim.onion.clone();
    if let Some(v) = a.flag("on") {
        o.on = v;
    }
    if let Some(v) = a.int("before") {
        o.before = v as u8;
    }
    if let Some(v) = a.int("after") {
        o.after = v as u8;
    }
    if let Some(v) = a.num("opacity") {
        o.opacity = v as f32;
    }
    if let Some(v) = a.num("falloff") {
        o.falloff = v as f32;
    }
    if let Some(v) = a.num("tint") {
        o.tint = v as f32;
    }
    if a.has("pin") {
        let c = a.layer(ui, "pin")?;
        if ui.frame_layer_of(c).is_none_or(|f| f == c) {
            return Err(err("only a cel of a frame layer can go on the light table"));
        }
        if !o.light_table.contains(&c) {
            o.light_table.push(c);
        }
    }
    if a.has("unpin") {
        let c = a.layer(ui, "unpin")?;
        o.light_table.retain(|&x| x != c);
    }
    if a.flag("clear_light_table").unwrap_or(false) {
        o.light_table.clear();
    }
    ui.anim.onion = o.cleaned();
    let o = &ui.anim.onion;
    Ok(Out::json(json!({
        "on": o.on, "before": o.before, "after": o.after, "opacity": o.opacity,
        "falloff": o.falloff, "tint": o.tint,
        "light_table": o.light_table.iter().map(|c| c.0).collect::<Vec<_>>(),
    })))
}

fn clock_json(ui: &Ui, id: LayerId) -> serde_json::Value {
    let Some(m) = ui.doc.anim().time_map(id) else {
        return json!(null);
    };
    json!({
        "start": frame_of(ui, m.offset),
        "speed": m.speed * 100.0,
        "reverse": m.reverse,
        "loop": m.mode.word(),
        "length": frame_of(ui, m.length),
        "freeze": m.freeze.map(|f| frame_of(ui, f)),
        "posterize": m.posterize,
        "remap": m.remap.iter().map(|k| json!([frame_of(ui, k.t), frame_of(ui, Time::from_seconds(k.v[0]))])).collect::<Vec<_>>(),
    })
}

fn anim_remap(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    if a.flag("clear").unwrap_or(false) {
        ui.api_run(|ui| {
            ui.anim_set_time_map(id, None);
        })?;
        return Ok(Out::json(json!({"ok": true, "clock": clock_json(ui, id)})));
    }
    let mut m = ui.anim_time_map(id);
    if let Some(f) = a.int("start") {
        m.offset = frame_t(ui, f);
    }
    if let Some(s) = a.num("speed") {
        m.speed = s / 100.0;
    }
    if let Some(r) = a.flag("reverse") {
        m.reverse = r;
    }
    if let Some(w) = a.text("loop") {
        m.mode = LoopMode::parse(w).ok_or_else(|| err("loop is once, loop or pingpong"))?;
    }
    if let Some(l) = a.int("length") {
        m.length = frame_t(ui, l);
    }
    if let Some(f) = a.int("freeze") {
        m.freeze = (f >= 0).then(|| frame_t(ui, f));
    }
    if let Some(p) = a.num("posterize") {
        m.posterize = p;
    }
    if let Some(list) = a.numbers("remap") {
        if list.len() % 2 != 0 || list.len() < 4 {
            return Err(err(
                "remap takes pairs: timeline frame, own frame (at least two pairs)",
            ));
        }
        let ease = match a.text("ease") {
            Some(w) => {
                Some(NamedEase::parse(w, 4).ok_or_else(|| err(format!("unknown ease {w}")))?)
            }
            None => None,
        };
        let fps = ui.doc.anim().setup.fps;
        m.remap = list
            .chunks(2)
            .map(|p| {
                let own = fps.frame_time(p[1].round() as i64).seconds();
                let mut k = Key::new(fps.frame_time(p[0].round() as i64), [own, 0.0, 0.0, 0.0]);
                if let Some(e) = ease {
                    e.apply(&mut k);
                }
                k
            })
            .collect();
    }
    if let Some(r) = a.numbers("ramp") {
        if r.len() != 4 {
            return Err(err(
                "ramp takes four numbers: from frame, to frame, from %, to %",
            ));
        }
        let setup = ui.doc.anim().setup;
        m.remap = m.speed_ramp(
            setup.fps.frame_time(r[0].round() as i64),
            setup.fps.frame_time(r[1].round() as i64),
            r[2] / 100.0,
            r[3] / 100.0,
            setup.duration,
        );
    }
    ui.api_run(|ui| {
        ui.anim_set_time_map(id, Some(m));
    })?;
    Ok(Out::json(json!({"ok": true, "clock": clock_json(ui, id)})))
}

fn anim_precomp_make(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    if a.has("layers") {
        let ids = a.layers(ui, "layers")?;
        ui.select_layers(&ids, false);
    }
    let mut res = Err(String::new());
    ui.api_run(|ui| res = ui.anim_precomp_make())?;
    let (sym, inst) = res.map_err(err)?;
    Ok(Out::json(
        json!({"ok": true, "symbol": sym, "instance": inst.0}),
    ))
}

fn anim_precomp_place(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let sym = a.int("symbol").unwrap_or(0) as u32;
    if ui.doc.symbol_master(sym).is_none() {
        return Err(err("no such symbol (see anim_precomp_list)"));
    }
    let start = a.int("start").map_or(ui.anim.time, |f| frame_t(ui, f));
    let mode = match a.text("loop") {
        Some(w) => LoopMode::parse(w).ok_or_else(|| err("loop is once, loop or pingpong"))?,
        None => LoopMode::Once,
    };
    let mut inst = None;
    ui.api_run(|ui| {
        ui.place_symbol(sym);
        let i = ui
            .selected
            .filter(|&i| ui.doc.instance_symbol(i) == Some(sym));
        if let Some(i) = i {
            ui.anim_set_time_map(
                i,
                Some(nvp_core::anim::TimeMap {
                    offset: start,
                    mode,
                    ..Default::default()
                }),
            );
        }
        inst = i;
    })?;
    let inst = inst.ok_or_else(|| err("the instance could not be placed"))?;
    Ok(Out::json(
        json!({"ok": true, "instance": inst.0, "clock": clock_json(ui, inst)}),
    ))
}

fn anim_precomp_edit(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    if a.flag("done").unwrap_or(false) {
        if ui.symbol_edit.is_none() {
            return Err(err("no precomp is being edited"));
        }
        ui.api_run(|ui| ui.finish_symbol_edit())?;
        return Ok(Out::json(json!({"ok": true, "editing": null})));
    }
    let sym = if let Some(s) = a.int("symbol") {
        s as u32
    } else if a.has("instance") {
        let i = a.layer(ui, "instance")?;
        ui.symbol_of_layer(i)
            .ok_or_else(|| err("that layer is no precomp instance"))?
    } else {
        return Err(err("give symbol or instance (or done: true)"));
    };
    if ui.doc.symbol_master(sym).is_none() {
        return Err(err("no such symbol"));
    }
    ui.edit_symbol(sym);
    Ok(Out::json(
        json!({"ok": true, "editing": sym, "breadcrumb": ui.anim_breadcrumb()}),
    ))
}

fn anim_precomp_list(ui: &mut Ui, _a: &Args) -> Result<Out, ApiError> {
    let list: Vec<serde_json::Value> = ui
        .doc
        .symbols()
        .iter()
        .map(|s| {
            let inst: Vec<serde_json::Value> = ui
                .doc
                .instances_of(s.id)
                .into_iter()
                .map(|i| json!({"instance": i.0, "clock": clock_json(ui, i)}))
                .collect();
            json!({
                "symbol": s.id,
                "name": s.name,
                "master": s.master.0,
                "instances": inst,
                "editing": ui.symbol_edit.as_ref().is_some_and(|e| e.symbol == s.id),
            })
        })
        .collect();
    Ok(Out::json(json!({"precomps": list})))
}

fn colour_arg(a: &Args) -> Result<Option<u8>, ApiError> {
    match a.text("colour") {
        None => Ok(None),
        Some(w) => marker_colour(w).map(Some).ok_or_else(|| {
            let names: Vec<&str> = MARKER_COLOURS.iter().map(|(n, _)| *n).collect();
            err(format!("colour is one of {} or 0..7", names.join(", ")))
        }),
    }
}

fn marker_json(ui: &Ui, m: &nvp_core::anim::Marker) -> serde_json::Value {
    json!({
        "id": m.id,
        "frame": frame_of(ui, m.t),
        "duration": frame_of(ui, m.duration),
        "name": m.name,
        "colour": MARKER_COLOURS[m.colour as usize].0,
        "layer": m.layer.map(|l| l.0),
    })
}

fn anim_marker_add(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let layer = if a.has("layer") {
        Some(a.layer(ui, "layer")?)
    } else {
        None
    };
    let at = a.int("frame").map(|f| frame_t(ui, f.max(0)));
    let colour = colour_arg(a)?;
    let duration = a.int("duration").map(|d| frame_t(ui, d));
    let name = a.text("name").unwrap_or("").to_string();
    let mut id = None;
    ui.api_run(|ui| id = ui.anim_add_marker(&name, layer, at))?;
    let id = id.ok_or_else(|| err("the marker could not be added (too many markers?)"))?;
    if colour.is_some() || duration.is_some() {
        let mut m = ui
            .doc
            .anim()
            .marker(id)
            .cloned()
            .ok_or_else(|| err("lost"))?;
        if let Some(c) = colour {
            m.colour = c;
        }
        if let Some(d) = duration {
            m.duration = d;
        }
        // Folded into the same agent step when a transaction is open; else a second step.
        ui.api_run(|ui| {
            ui.anim_set_marker(m);
        })?;
    }
    let m = ui
        .doc
        .anim()
        .marker(id)
        .cloned()
        .ok_or_else(|| err("lost"))?;
    Ok(Out::json(
        json!({"ok": true, "id": id, "marker": marker_json(ui, &m)}),
    ))
}

fn anim_marker_set(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.int("id").unwrap_or(0) as u32;
    let mut m = ui
        .doc
        .anim()
        .marker(id)
        .cloned()
        .ok_or_else(|| err("no such marker (see anim_marker_list)"))?;
    if let Some(n) = a.text("name") {
        m.name = n.to_string();
    }
    if let Some(f) = a.int("frame") {
        m.t = frame_t(ui, f.max(0));
    }
    if let Some(d) = a.int("duration") {
        m.duration = frame_t(ui, d);
    }
    if let Some(c) = colour_arg(a)? {
        m.colour = c;
    }
    ui.api_run(|ui| {
        ui.anim_set_marker(m);
    })?;
    let m = ui
        .doc
        .anim()
        .marker(id)
        .cloned()
        .ok_or_else(|| err("lost"))?;
    Ok(Out::json(
        json!({"ok": true, "marker": marker_json(ui, &m)}),
    ))
}

fn anim_marker_delete(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.int("id").unwrap_or(0) as u32;
    let mut ok = false;
    ui.api_run(|ui| ok = ui.anim_delete_marker(id))?;
    if !ok {
        return Err(err("no such marker"));
    }
    Ok(Out::json(json!({"ok": true})))
}

fn anim_marker_list(ui: &mut Ui, _a: &Args) -> Result<Out, ApiError> {
    let list: Vec<serde_json::Value> = ui
        .doc
        .anim()
        .markers()
        .iter()
        .map(|m| marker_json(ui, m))
        .collect();
    Ok(Out::json(json!({"markers": list})))
}

fn anim_marker_jump(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let forward = a.flag("forward").unwrap_or(true);
    if !ui.anim_jump_marker(forward) {
        return Err(err(if forward {
            "no marker after the playhead"
        } else {
            "no marker before the playhead"
        }));
    }
    Ok(Out::json(json!({"ok": true, "frame": ui.anim_frame()})))
}

fn format_of(a: &Args) -> Result<MarkerFormat, ApiError> {
    MarkerFormat::parse(a.text("format").unwrap_or(""))
        .ok_or_else(|| err("format is srt or chapters"))
}

fn anim_marker_export(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let f = format_of(a)?;
    Ok(Out::json(json!({"text": ui.anim_marker_text(f)})))
}

fn anim_marker_write(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let f = format_of(a)?;
    let path = super::files::check_path(ui, a.text("path").unwrap_or(""), false)?;
    if path.exists() && !a.flag("overwrite").unwrap_or(false) {
        return Err(err(format!(
            "{} exists; pass overwrite: true to replace it",
            path.display()
        )));
    }
    let text = ui.anim_marker_text(f);
    nvp_core::atomicfile::write_bytes(&path, text.as_bytes())
        .map_err(|e| err(format!("could not write {}: {e}", path.display())))?;
    Ok(Out::json(
        json!({"ok": true, "path": path.display().to_string(), "bytes": text.len()}),
    ))
}

#[cfg(test)]
#[path = "animclips_tests.rs"]
mod tests;
