//! The timeline of the Effects persona for agents: reading and writing keys, the playhead, the
//! time settings, pictures of frames and the PNG sequence export.

use serde_json::{Value as Json, json};

use nvp_core::anim::{Fps, Key, NamedEase, Prop, Time, prop};

use super::files::check_path;
use super::value::Finish;
use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;

const PROP_HELP: &str = "The property: position, anchor, scale, rotation, skew, opacity, \
    fill_opacity, visible, filter/N (setting N of a live filter layer), adjust/N (setting N of an \
    adjustment layer), effect/<slot>/N (setting N of a layer effect), shape/fill_colour, \
    shape/stroke_colour, shape/stroke_width, text/size, text/colour.";

pub static SPECS: &[Spec] = &[
    Spec {
        name: "anim_get",
        group: Group::Read,
        summary: "The timeline: frame rate, length, work area, playhead and every key.",
        help: "Answers fps, duration (seconds), frames (number of frames), work_start and \
               work_end (frames, both included), loop, playhead (frame) and tracks: one entry \
               per animated property with layer, prop, the value now and keys (frame, value, \
               interpolation in and out, steps). Values: position and anchor in canvas pixels \
               of the layer's parent, scale as factors (1 = 100 %), rotation and skew in \
               degrees, opacity 0..1, colours as four numbers 0..1. Give layer to see only that \
               layer's tracks.",
        params: &[Param::opt("layer", Ty::Layer, "Only this layer's tracks.")],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: anim_get,
    },
    Spec {
        name: "anim_set",
        group: Group::Edit,
        summary: "Put keys on one property of a layer (one undo step).",
        help: "keys is a flat list: a frame followed by the value's numbers, repeated (position \
               takes 2 numbers per key, scale 2, rotation 1, opacity 1, colours 4). Keys at \
               frames that have one are replaced. ease applies a named easing to the keys \
               written: linear, hold, easy_ease, ease_in, ease_out or steps (with steps). \
               Animating a transform channel makes the layer's transform follow its channels \
               from now on. Answers the number of keys of the track.",
        params: &[
            Param::req("layer", Ty::Layer, "The layer."),
            Param::req("prop", Ty::Str, PROP_HELP),
            Param::req(
                "keys",
                Ty::Numbers,
                "frame, value numbers, frame, value numbers, ... (frames from 0).",
            ),
            Param::opt(
                "ease",
                Ty::Enum(&NamedEase::WORDS),
                "A named easing for the keys written (default linear).",
            ),
            Param::opt(
                "steps",
                Ty::Int { min: 1, max: 1000 },
                "Number of steps for ease=steps.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: anim_set,
    },
    Spec {
        name: "anim_key_delete",
        group: Group::Edit,
        summary: "Delete keys of a property, or stop animating it (one undo step).",
        help: "Without frames every key of the property goes and it keeps the value it shows \
               at the playhead. With frames only the keys at those frames go.",
        params: &[
            Param::req("layer", Ty::Layer, "The layer."),
            Param::req("prop", Ty::Str, PROP_HELP),
            Param::opt("frames", Ty::Numbers, "Frames of the keys to delete."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: anim_key_delete,
    },
    Spec {
        name: "anim_time_set",
        group: Group::View,
        summary: "Move the playhead to a frame (the document shows that frame).",
        help: "Every animated property takes its value at that frame. Edits made afterwards \
               on animated properties become keys at this frame. Not an undo step.",
        params: &[Param::req(
            "frame",
            Ty::Int {
                min: 0,
                max: 10_000_000,
            },
            "The frame (clamped to the timeline).",
        )],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: anim_time_set,
    },
    Spec {
        name: "anim_setup_set",
        group: Group::Edit,
        summary: "Frame rate, length, work area (the range played and exported) and looping.",
        help: "fps may be a fraction such as 29.97 (stored exactly as 30000/1001). duration is \
               in seconds. work_start and work_end are frames (both included). One undo step.",
        params: &[
            Param::opt(
                "fps",
                Ty::Num {
                    min: 1.0,
                    max: 240.0,
                },
                "Frames per second.",
            ),
            Param::opt(
                "duration",
                Ty::Num {
                    min: 0.01,
                    max: 86_400.0,
                },
                "Length in seconds.",
            ),
            Param::opt(
                "work_start",
                Ty::Int {
                    min: 0,
                    max: 10_000_000,
                },
                "First frame of the work area.",
            ),
            Param::opt(
                "work_end",
                Ty::Int {
                    min: 0,
                    max: 10_000_000,
                },
                "Last frame of the work area.",
            ),
            Param::opt("loop", Ty::Bool, "Playback starts over at the end."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: anim_setup_set,
    },
    Spec {
        name: "render_frames",
        group: Group::Read,
        summary: "A contact sheet: small pictures of frames of the timeline side by side.",
        help: "Draws the frames with the exact reference renderer (the same on every machine) \
               and returns one PNG with them in a grid, left to right and top to bottom, each \
               at most cell pixels on its longer side. Give frames, or first, last and count \
               (evenly spread; default the work area, 6 frames). At most 48 frames.",
        params: &[
            Param::opt("frames", Ty::Numbers, "The frames to show."),
            Param::opt(
                "first",
                Ty::Int {
                    min: 0,
                    max: 10_000_000,
                },
                "First frame (default: work area start).",
            ),
            Param::opt(
                "last",
                Ty::Int {
                    min: 0,
                    max: 10_000_000,
                },
                "Last frame (default: work area end).",
            ),
            Param::opt("count", Ty::Int { min: 1, max: 48 }, "How many frames."),
            Param::opt(
                "cell",
                Ty::Int { min: 32, max: 512 },
                "Longest side of each picture (default 192).",
            ),
        ],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: render_frames,
    },
    Spec {
        name: "anim_export_frames",
        group: Group::Files,
        summary: "Write frames of the timeline as numbered PNG files into a folder.",
        help: "Writes <stem>_00000.png, <stem>_00001.png ... (the number is the frame) for the \
               work area, or first..last. Pictures come from the exact reference renderer, so \
               the same document gives the same bytes on every machine. Existing files of the \
               same names are replaced. Answers the files written.",
        params: &[
            Param::req("folder", Ty::Str, "An existing folder (absolute path)."),
            Param::opt(
                "stem",
                Ty::Str,
                "The start of the file names (default frame).",
            ),
            Param::opt(
                "first",
                Ty::Int {
                    min: 0,
                    max: 10_000_000,
                },
                "First frame (default: work area start).",
            ),
            Param::opt(
                "last",
                Ty::Int {
                    min: 0,
                    max: 10_000_000,
                },
                "Last frame (default: work area end).",
            ),
        ],
        needs_doc: true,
        changes_doc: false,
        destructive: true,
        handler: anim_export_frames,
    },
];

fn prop_arg(ui: &Ui, a: &Args, layer: nvp_core::LayerId) -> Result<Prop, ApiError> {
    let word = a.text("prop").unwrap_or_default();
    let p = Prop::parse(word)
        .ok_or_else(|| ApiError::new(format!("there is no property {word:?}; {PROP_HELP}")))?;
    if !prop::applies(&ui.doc, layer, p) {
        return Err(ApiError::new(format!(
            "{} cannot be animated on this layer (it applies to other kinds of layer, or the \
             setting number is past the end)",
            p.id()
        )));
    }
    Ok(p)
}

fn round(v: f64) -> f64 {
    (v * 1e4).round() / 1e4
}

fn anim_get(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let only = if a.has("layer") {
        Some(a.layer(ui, "layer")?)
    } else {
        None
    };
    let data = ui.doc.anim_arc();
    let s = data.setup;
    let (w0, w1) = s.work_frames();
    let mut tracks = Vec::new();
    for tr in data.tracks() {
        if only.is_some_and(|l| l != tr.layer) {
            continue;
        }
        let dims = tr.prop.dims();
        let keys: Vec<Json> = tr
            .keys
            .iter()
            .map(|k| {
                json!({
                    "frame": s.fps.frame_at(k.t),
                    "value": k.v[..dims].iter().copied().map(round).collect::<Vec<_>>(),
                    "in": k.inn.word(),
                    "out": k.out.word(),
                    "steps": k.steps,
                })
            })
            .collect();
        let now = ui
            .anim_value(tr.layer, tr.prop)
            .map(|v| v[..dims].iter().copied().map(round).collect::<Vec<_>>());
        tracks.push(json!({
            "layer": tr.layer.0,
            "prop": tr.prop.id(),
            "now": now,
            "keys": keys,
        }));
    }
    Ok(Out::json(json!({
        "fps": s.fps.as_f64(),
        "fps_exact": [s.fps.num, s.fps.den],
        "duration": s.duration.seconds(),
        "frames": s.frame_count(),
        "work_start": w0,
        "work_end": w1,
        "loop": s.loop_play,
        "playhead": ui.anim_frame(),
        "tracks": tracks,
    })))
}

fn anim_set(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let layer = a.layer(ui, "layer")?;
    let p = prop_arg(ui, a, layer)?;
    let nums = a.numbers("keys").unwrap_or_default();
    let dims = p.dims();
    if nums.is_empty() || !nums.len().is_multiple_of(dims + 1) {
        return Err(ApiError::new(format!(
            "keys must be groups of {} numbers (a frame, then {dims} value number(s)) for {}",
            dims + 1,
            p.id()
        )));
    }
    let ease = match a.text("ease") {
        Some(w) => NamedEase::parse(w, a.int("steps").unwrap_or(4).clamp(1, 1000) as u16),
        None => None,
    };
    let fps = ui.doc.anim().setup.fps;
    let last = ui.doc.anim().setup.frame_count() - 1;
    let mut data = ui.anim_editable(layer, p);
    let mut count = 0;
    for g in nums.chunks(dims + 1) {
        let f = g[0];
        if !f.is_finite() || f < 0.0 || f.fract() != 0.0 || f as i64 > last {
            return Err(ApiError::new(format!(
                "frame {f} is not a whole frame of the timeline (0..={last}); lengthen it with \
                 anim_setup_set duration first"
            )));
        }
        let mut v = [0.0; 4];
        for (i, x) in g[1..].iter().enumerate() {
            if !x.is_finite() {
                return Err(ApiError::new("a value is not a finite number"));
            }
            v[i] = *x;
        }
        let mut k = Key::new(fps.frame_time(f as i64), p.clamp(v));
        if let Some(e) = ease {
            e.apply(&mut k);
        }
        if let Some(tr) = data.track_mut(layer, p) {
            tr.put(k, ease.is_none());
            count = tr.keys.len();
        }
    }
    ui.api_run(|ui| ui.anim_commit(&format!("Key {}", p.label()), data))?;
    Ok(Out::json(
        json!({"ok": true, "keys": count, "prop": p.id()}),
    ))
}

fn anim_key_delete(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let layer = a.layer(ui, "layer")?;
    let p = prop_arg(ui, a, layer)?;
    let Some(tr) = ui.doc.anim().track(layer, p).cloned() else {
        return Err(ApiError::new(format!(
            "{} is not animated on this layer",
            p.id()
        )));
    };
    let fps = ui.doc.anim().setup.fps;
    let keys: Vec<_> = match a.numbers("frames") {
        Some(frames) => frames
            .iter()
            .filter(|f| f.is_finite())
            .map(|f| (layer, p, fps.frame_time(*f as i64)))
            .filter(|(_, _, t)| tr.key_at(*t).is_some())
            .collect(),
        None => tr.keys.iter().map(|k| (layer, p, k.t)).collect(),
    };
    if keys.is_empty() {
        return Err(ApiError::new("no key of the property is at those frames"));
    }
    let n = keys.len();
    ui.api_run(|ui| ui.anim_delete_keys(&keys))?;
    Ok(Out::json(json!({"ok": true, "deleted": n})))
}

fn anim_time_set(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    ui.anim_go_to_frame(a.int("frame").unwrap_or(0));
    Ok(Out::json(json!({"ok": true, "frame": ui.anim_frame()})))
}

fn anim_setup_set(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let mut s = ui.doc.anim().setup;
    if let Some(f) = a.num("fps") {
        let secs = s.duration.seconds();
        let (ws, we) = (s.work_start.seconds(), s.work_end.seconds());
        s.fps = Fps::from_f64(f).ok_or_else(|| ApiError::new("that frame rate is not usable"))?;
        s.duration = Time::from_seconds(secs);
        s.work_start = s.fps.snap(Time::from_seconds(ws));
        s.work_end = s.fps.snap(Time::from_seconds(we));
    }
    if let Some(d) = a.num("duration") {
        let was = s.duration;
        s.duration = Time::from_seconds(d);
        if s.work_end == was || s.work_end > s.duration {
            s.work_end = s.duration;
        }
    }
    if let Some(f) = a.int("work_start") {
        s.work_start = s.fps.frame_time(f);
    }
    if let Some(f) = a.int("work_end") {
        s.work_end = s.fps.frame_time(f + 1);
    }
    if let Some(l) = a.flag("loop") {
        s.loop_play = l;
    }
    ui.api_run(|ui| ui.anim_set_setup(s))?;
    let s = ui.doc.anim().setup;
    let (w0, w1) = s.work_frames();
    Ok(Out::json(json!({
        "ok": true,
        "fps": s.fps.as_f64(),
        "frames": s.frame_count(),
        "work_start": w0,
        "work_end": w1,
        "loop": s.loop_play,
    })))
}

/// The frames asked for: `frames`, or `count` spread over first..last.
fn frames_of(ui: &Ui, a: &Args, default_count: i64) -> Vec<i64> {
    let s = ui.doc.anim().setup;
    let last_frame = s.frame_count() - 1;
    if let Some(f) = a.numbers("frames") {
        return f
            .iter()
            .filter(|x| x.is_finite())
            .map(|x| (*x as i64).clamp(0, last_frame))
            .take(48)
            .collect();
    }
    let (w0, w1) = s.work_frames();
    let first = a.int("first").unwrap_or(w0).clamp(0, last_frame);
    let last = a.int("last").unwrap_or(w1).clamp(first, last_frame);
    let n = a.int("count").unwrap_or(default_count).clamp(1, 48);
    if n == 1 {
        return vec![first];
    }
    let mut v: Vec<i64> = (0..n)
        .map(|i| first + ((last - first) as f64 * i as f64 / (n - 1) as f64).round() as i64)
        .collect();
    v.dedup();
    v
}

fn render_frames(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    ui.ensure_sharp_painter();
    let frames = frames_of(ui, a, 6);
    let cell = a.int("cell").unwrap_or(192).clamp(32, 512) as u32;
    let doc = ui.doc.clone();
    let (cw, ch) = doc.canvas_size();
    let scale = (cell as f32 / cw.max(ch).max(1) as f32).min(1.0);
    let tw = ((cw as f32 * scale).round() as u32).max(1);
    let th = ((ch as f32 * scale).round() as u32).max(1);
    let cols = (frames.len() as f64).sqrt().ceil().max(1.0) as u32;
    let rows = (frames.len() as u32).div_ceil(cols);
    let gap = 4;
    let (sw, sh) = (cols * (tw + gap) + gap, rows * (th + gap) + gap);
    let shown = frames.clone();
    Ok(Out::later(move || {
        let mut sheet = vec![[0.5f32, 0.5, 0.5, 1.0]; (sw * sh) as usize];
        for (i, f) in shown.iter().enumerate() {
            let t = doc.anim().setup.fps.frame_time(*f);
            let posed = nvp_core::anim::document_at(&doc, t);
            let mut px = nvp_raster::composite_document(&posed);
            nvp_raster::flatten_on(&mut px, [255, 255, 255]);
            let Some((w, h, small)) =
                nvp_raster::crop_scale(&px, cw, ch, (0, 0, cw, ch), scale, cell)
            else {
                continue;
            };
            let (cx, cy) = (i as u32 % cols, i as u32 / cols);
            let (x0, y0) = (gap + cx * (tw + gap), gap + cy * (th + gap));
            for y in 0..h.min(th) {
                for x in 0..w.min(tw) {
                    sheet[((y0 + y) * sw + x0 + x) as usize] = small[(y * w + x) as usize];
                }
            }
        }
        let mut data = Vec::with_capacity(sheet.len() * 4);
        for p in &sheet {
            data.extend_from_slice(&nvp_color::linear_to_rgba8(*p));
        }
        let png = nvp_io::encode_png(&nvp_io::Rgba8Image {
            width: sw,
            height: sh,
            data,
            source_profile: None,
        });
        let finish: Finish = Box::new(move |_ui: &mut Ui| {
            let png = png.map_err(|e| ApiError::new(e.to_string()))?;
            Ok(Out::json(json!({
                "frames": shown,
                "columns": cols,
                "cell": [tw, th],
                "size": [sw, sh],
            }))
            .image(png))
        });
        finish
    }))
}

fn anim_export_frames(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let dir = check_path(ui, a.text("folder").unwrap_or_default(), true)?;
    if !dir.is_dir() {
        return Err(ApiError::new(format!("{} is not a folder", dir.display())));
    }
    ui.ensure_sharp_painter();
    let s = ui.doc.anim().setup;
    let (w0, w1) = s.work_frames();
    let range = crate::animui::ExportRange {
        first: a.int("first").unwrap_or(w0),
        last: a.int("last").unwrap_or(w1),
    };
    let stem = a.text("stem").unwrap_or("frame").to_string();
    let doc = ui.doc.clone();
    Ok(Out::later_watched(move |watch| {
        let r = crate::animui::export_png_sequence(
            &doc,
            &dir,
            &stem,
            range,
            &|| watch.is_cancelled(),
            &|_, _| {},
        );
        let finish: Finish = Box::new(move |_ui: &mut Ui| {
            let files = r.map_err(ApiError::new)?;
            Ok(Out::json(json!({
                "ok": true,
                "count": files.len(),
                "files": files.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
            })))
        });
        finish
    }))
}

#[cfg(test)]
#[path = "anim_tests.rs"]
mod tests;
