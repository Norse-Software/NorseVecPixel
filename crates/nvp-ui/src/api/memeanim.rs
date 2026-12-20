//! Animated memes: caption animations, animated stickers and animated share exports.
//! Reference: docs/MEMES.md, "Animated memes".

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use nvp_core::filter::StickerOutline;
use serde_json::{Value, json};

use super::files::check_path;
use super::value::Finish;
use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::animui::memeanim::{CaptionAnim, MAX_SECONDS, MIN_SECONDS};
use crate::app::Ui;
use crate::memeanimshare::{self, AnimTarget};
use crate::stickerui::StickerSpec;

pub static SPECS: &[Spec] = &[
    Spec {
        name: "meme_animations",
        group: Group::Read,
        summary: "List the caption animations and the animated share targets.",
        help: "animations: id, label, what it does, whether it only suits text and whether it \
               runs round and round (shake, pulse and wave end where they began, so a loop has \
               no jump). targets: the animated share targets of meme_export_animated with the \
               file kind, size rule, byte limit, longest length, most frames per second, \
               whether transparency is kept, `available` (false when the machine lacks the \
               encoder, with `unavailable` saying why) and `confirmed`: false means the figures \
               are defaults, not taken from the service's own rules.",
        params: &[],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: meme_animations,
    },
    Spec {
        name: "meme_animate",
        group: Group::Edit,
        summary: "Animate the captions of the open meme (or other layers) with a ready-made move.",
        help: "animation: pop_in, typewriter, shake, slide_up, pulse, wave, or none (takes the \
               animation off again). It replaces any animation the layers had, sets the \
               timeline to `seconds` (1 to 6, default 3) and to loop or not (default loop), and \
               puts the playhead at the start. boxes names caption boxes (ids from \
               meme_templates; default all); layers adds other layers by id or name (a sticker's \
               group, a picture frame). typewriter and wave need text layers. Everything is \
               ordinary keys and text animators, so anim_get shows them and the timeline can \
               edit them. One undo step. Export with meme_export_animated.",
        params: &[
            Param::req("animation", Ty::Enum(&CaptionAnim::IDS), "The move."),
            Param::opt(
                "seconds",
                Ty::Num {
                    min: MIN_SECONDS,
                    max: MAX_SECONDS,
                },
                "Length of the animation in seconds. Default 3.",
            ),
            Param::opt(
                "loop",
                Ty::Bool,
                "Play (and export) round and round. Default true.",
            ),
            Param::opt(
                "boxes",
                Ty::Strings,
                "Caption box ids to animate; default all caption boxes.",
            ),
            Param::opt(
                "layers",
                Ty::Layers,
                "Other layers to animate (ids or names). With no boxes given and layers given, \
                 only these are animated.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: meme_animate,
    },
    Spec {
        name: "meme_animated_sticker",
        group: Group::Edit,
        summary: "Make an animated sticker of a layer: a die-cut outline and a loop.",
        help: "Like meme_sticker (a border round the layer's transparency, the canvas cut to the \
               sticker and made square by default) and then meme_animate on the sticker's group \
               with a loop that suits a sticker: pulse (default), pop_in, shake or slide_up. \
               Export it with meme_export_animated and a sticker target (telegram_sticker, \
               whatsapp_sticker, discord_sticker). One undo step.",
        params: &[
            Param::opt(
                "layer",
                Ty::Layer,
                "The picture's layer. Default: the selected layer.",
            ),
            Param::opt(
                "animation",
                Ty::Enum(&["pulse", "pop_in", "shake", "slide_up"]),
                "The loop. Default pulse.",
            ),
            Param::opt(
                "seconds",
                Ty::Num {
                    min: MIN_SECONDS,
                    max: MAX_SECONDS,
                },
                "Length in seconds. Default 3.",
            ),
            Param::opt(
                "width",
                Ty::Num {
                    min: 0.0,
                    max: 256.0,
                },
                "Border width in pixels. Default 12.",
            ),
            Param::opt(
                "margin",
                Ty::Int { min: 0, max: 2000 },
                "Transparent room outside the border, pixels. Default 8.",
            ),
            Param::opt("square", Ty::Bool, "Make the canvas square. Default true."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: meme_animated_sticker,
    },
    Spec {
        name: "meme_export_animated",
        group: Group::Files,
        summary: "Export the animation for a chat, social or sticker target (GIF, WebP, APNG, WebM, MP4).",
        help: "target picks a preset (meme_animations lists them). The frames are composed on the \
               graphics card when the program has one (else by the reference renderer), cut to \
               the target's size and kept; when the target has a byte limit, the best setting \
               that stays under it is searched: picture size, frames per second and colour \
               steps (or quality for video) are lowered step by step, and sticker targets keep \
               their exact size. Targets with a longest length cut the animation to it. path is \
               absolute inside an allowed folder; the extension is added when missing. Waits \
               until the file is written. Answers the size, frames, frames per second, bytes, \
               the setting chosen, whether the limit is met, the seconds it took and notes. \
               Needs an animated document (meme_animate); webm and mp4 need an encoder (see \
               `available` in meme_animations).",
        params: &[
            Param::req(
                "target",
                Ty::Enum(memeanimshare::IDS),
                "Animated share target id.",
            ),
            Param::req(
                "path",
                Ty::Str,
                "Absolute file path to write (extension added or checked against the target).",
            ),
            Param::opt(
                "overwrite",
                Ty::Bool,
                "Replace a file that exists. Default false.",
            ),
            Param::opt(
                "max_bytes",
                Ty::Int {
                    min: 1_000,
                    max: 1_000_000_000,
                },
                "Largest file in bytes; replaces the target's own limit (sticker targets keep \
                 their exact size and only lower colours, frames and quality).",
            ),
        ],
        needs_doc: true,
        changes_doc: false,
        destructive: true,
        handler: meme_export_animated,
    },
];

fn describe(t: &AnimTarget) -> Value {
    let avail = nvp_video::format_available(t.kind.video());
    json!({
        "id": t.id,
        "label": t.label,
        "file": t.kind.extension(),
        "size_rule": format!("{:?}", t.size),
        "byte_limit": t.limit,
        "max_seconds": t.max_seconds,
        "max_fps": t.max_fps,
        "keeps_transparency": t.alpha,
        "available": avail.is_ok(),
        "unavailable": avail.err(),
        "confirmed": t.confirmed,
        "note": t.note,
    })
}

fn meme_animations(_ui: &mut Ui, _a: &Args) -> Result<Out, ApiError> {
    let animations: Vec<Value> = CaptionAnim::ALL
        .iter()
        .map(|k| {
            json!({
                "id": k.id(),
                "label": k.label(),
                "does": k.description(),
                "text_only": k.text_only(),
                "loops_by_itself": k.cycles(),
            })
        })
        .collect();
    Ok(Out::json(json!({
        "animations": animations,
        "targets": memeanimshare::TARGETS.iter().map(describe).collect::<Vec<_>>(),
    })))
}

fn animation_of(a: &Args, default: &str) -> Result<CaptionAnim, ApiError> {
    let id = a.text("animation").unwrap_or(default);
    CaptionAnim::parse(id).ok_or_else(|| {
        ApiError::new(format!(
            "no animation '{id}': the animations are {}",
            CaptionAnim::IDS.join(", ")
        ))
    })
}

fn meme_animate(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let kind = animation_of(a, "pop_in")?;
    let seconds = a.num("seconds").unwrap_or(3.0);
    let looped = a.flag("loop").unwrap_or(true);
    let boxes: Vec<String> = a
        .strings("boxes")
        .unwrap_or_default()
        .into_iter()
        .map(str::to_owned)
        .collect();
    let layers = if a.has("layers") {
        a.layers(ui, "layers")?
    } else {
        Vec::new()
    };
    let mut done = None;
    let mut failed = None;
    ui.api_run(
        |ui| match ui.meme_animate(kind, seconds, looped, &boxes, &layers) {
            Ok(d) => done = Some(d),
            Err(e) => failed = Some(e),
        },
    )?;
    if let Some(e) = failed {
        return Err(ApiError::new(e));
    }
    let d = done.ok_or_else(|| ApiError::new("nothing was animated"))?;
    Ok(Out::json(json!({
        "ok": true,
        "animation": kind.id(),
        "layers": d.layers.iter().map(|l| l.0).collect::<Vec<_>>(),
        "frames": d.frames,
        "seconds": d.seconds,
        "loop": looped,
    })))
}

fn meme_animated_sticker(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let layer = if a.has("layer") {
        a.layer(ui, "layer")?
    } else {
        ui.selected
            .ok_or_else(|| ApiError::new("select a layer or give layer"))?
    };
    let kind = animation_of(a, "pulse")?;
    if kind == CaptionAnim::None || kind.text_only() {
        return Err(ApiError::new(
            "a sticker loops with pulse, pop_in, shake or slide_up",
        ));
    }
    let std = StickerOutline::standard();
    let outline = StickerOutline {
        width: a.num("width").map_or(std.width, |v| v as f32),
        ..std
    };
    let outline = StickerOutline::from_params(&outline.params())
        .ok_or_else(|| ApiError::new("the settings do not fit"))?;
    let spec = StickerSpec {
        outline,
        margin: a.int("margin").unwrap_or(8).clamp(0, 2000) as u32,
        fit_canvas: true,
        square: a.flag("square").unwrap_or(true),
    };
    let seconds = a.num("seconds").unwrap_or(3.0);
    let mut made = None;
    let mut failed = None;
    ui.api_run(
        |ui| match ui.meme_animated_sticker(layer, &spec, kind, seconds) {
            Ok(g) => made = Some(g),
            Err(e) => failed = Some(e),
        },
    )?;
    if let Some(e) = failed {
        return Err(ApiError::new(e));
    }
    let group = made.ok_or_else(|| ApiError::new("nothing was made"))?;
    let (w, h) = ui.doc.canvas_size();
    Ok(Out::json(json!({
        "ok": true,
        "group": group.0,
        "animation": kind.id(),
        "canvas": [w, h],
        "frames": crate::animui::memeanim::frames_of(&ui.doc),
    })))
}

fn meme_export_animated(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    ui.finish_pending_edits();
    let id = a.text("target").unwrap_or("");
    let t = memeanimshare::target(id)
        .ok_or_else(|| ApiError::new(format!("unknown target {id}: see meme_animations")))?;
    let Some(raw) = a.text("path") else {
        return Err(ApiError::new("give a path to write"));
    };
    let mut p = std::path::PathBuf::from(raw);
    let want = t.kind.extension();
    match p
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
    {
        None => {
            p.set_extension(want);
        }
        Some(e) if e == want => {}
        Some(e) => {
            return Err(ApiError::new(format!(
                "the target {} writes .{want} files, not .{e}",
                t.id
            )));
        }
    }
    let path = check_path(ui, &p.to_string_lossy(), false)?;
    if path.exists() && !a.flag("overwrite").unwrap_or(false) {
        return Err(ApiError::new(format!(
            "{} exists; pass overwrite: true to replace it",
            path.display()
        )));
    }
    let mut job = ui.meme_anim_job(id, &path).map_err(ApiError::new)?;
    job.limit = a.int("max_bytes").map(|n| n as u64);
    Ok(Out::later_watched(move |watch| {
        let cancel = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicBool::new(false));
        let result = std::thread::scope(|s| {
            let (c, d) = (cancel.clone(), done.clone());
            s.spawn(move || {
                while !d.load(Ordering::Relaxed) {
                    if watch.is_cancelled() {
                        c.store(true, Ordering::Relaxed);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(40));
                }
            });
            let r = job.run(cancel.clone());
            done.store(true, Ordering::Relaxed);
            r
        });
        let finish: Finish = Box::new(move |_ui: &mut Ui| match result {
            Ok(r) => Ok(Out::json(json!({
                "ok": true,
                "target": t.id,
                "path": r.path.display().to_string(),
                "width": r.width,
                "height": r.height,
                "frames": r.frames,
                "fps": (r.fps * 10.0).round() / 10.0,
                "bytes": r.bytes,
                "format": r.format.name(),
                "setting": r.setting,
                "fits": r.fits,
                "seconds": (r.seconds * 100.0).round() / 100.0,
                "notes": r.notes,
            }))),
            Err(e) => Err(ApiError::new(format!("export failed: {e}"))),
        });
        finish
    }))
}
