//! Video export, the render queue and sound clips for agents.

use serde_json::{Value as Json, json};

use nvp_video::{EncoderChoice, VideoFormat};

use super::files::check_path;
use super::value::Finish;
use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::animui::ExportRange;
use crate::app::Ui;
use crate::renderqueue::{JobSpec, JobState};

/// The format names (`VideoFormat::name`), in `VideoFormat::ALL` order.
pub const FORMAT_NAMES: [&str; 14] = [
    "png-seq",
    "tiff-seq",
    "exr-seq",
    "gif",
    "apng",
    "webp-anim",
    "prores4444",
    "mp4-av1",
    "webm-av1",
    "mkv-av1",
    "webm-vp9",
    "mp4-h264",
    "mp4-hevc",
    "mkv-ffv1",
];

const ENCODERS: [&str; 4] = ["auto", "cpu", "nvenc", "ffmpeg"];

const FORMAT_HELP: &str = "png-seq, tiff-seq, exr-seq (numbered pictures in a folder), gif, \
    apng, webp-anim (animated pictures), prores4444 (.mov with alpha), mp4-av1, webm-av1, \
    mkv-av1 (AV1; WebM and Matroska keep alpha), webm-vp9 (VP9 with alpha, needs the system's \
    ffmpeg), mp4-h264, mp4-hevc (only through the graphics card's encoder or the system's \
    ffmpeg; never part of this program), mkv-ffv1 (lossless, system ffmpeg).";

const JOB_PARAMS: &[Param] = &[
    Param::req("format", Ty::Enum(&FORMAT_NAMES), FORMAT_HELP),
    Param::req(
        "path",
        Ty::Str,
        "The file to write (absolute), or for sequences an existing folder.",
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
        "Last frame, included (default: work area end).",
    ),
    Param::opt(
        "encoder",
        Ty::Enum(&ENCODERS),
        "auto (default: the graphics card's encoder when it has one for the format, else the \
         built-in one), cpu, nvenc or ffmpeg.",
    ),
    Param::opt(
        "quality",
        Ty::Int { min: 0, max: 63 },
        "0 (best, biggest) to 63; default 18 (AV1, VP9, H.264, HEVC).",
    ),
    Param::opt(
        "alpha",
        Ty::Bool,
        "Keep transparency where the format can (default true).",
    ),
    Param::opt(
        "background",
        Ty::Str,
        "#rrggbb put under transparent parts when the format has no alpha (default black).",
    ),
    Param::opt(
        "deep",
        Ty::Bool,
        "Sequences: 16 bits per channel (PNG, TIFF).",
    ),
    Param::opt(
        "loops",
        Ty::Int {
            min: 0,
            max: 65_535,
        },
        "Animated pictures: times played, 0 = forever (default).",
    ),
    Param::opt(
        "stem",
        Ty::Str,
        "Sequences: the start of the file names (default frame).",
    ),
    Param::opt(
        "sound",
        Ty::Bool,
        "Put the timeline's sound in (default true; formats without sound get a .wav next to \
         them).",
    ),
];

pub static SPECS: &[Spec] = &[
    Spec {
        name: "video_export",
        group: Group::Files,
        summary: "Write the timeline as a video, an animated picture or a picture sequence.",
        help: "Waits until the file is written and answers its size, the encoder used and the \
               frames per second reached. Frames are composed on the graphics card when the \
               program has one (else by the reference renderer). Existing files of the same \
               name are replaced. Use render_queue_add to queue several exports instead.",
        params: JOB_PARAMS,
        needs_doc: true,
        changes_doc: false,
        destructive: true,
        handler: video_export,
    },
    Spec {
        name: "render_queue_add",
        group: Group::Files,
        summary: "Queue an export of the timeline (runs after the jobs before it).",
        help: "The job keeps a copy of the document as it is now; later edits do not change \
               it. Answers the job id. Follow it with render_queue_list; stop it with \
               render_queue_cancel.",
        params: JOB_PARAMS,
        needs_doc: true,
        changes_doc: false,
        destructive: true,
        handler: render_queue_add,
    },
    Spec {
        name: "render_queue_list",
        group: Group::Read,
        summary: "The render queue: every job with its state, progress and time left.",
        help: "state is waiting, running, done, failed or cancelled; done and failed carry a \
               message. frames_done / frames, fps (frames per second) and eta (seconds left) \
               while running.",
        params: &[],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: render_queue_list,
    },
    Spec {
        name: "render_queue_cancel",
        group: Group::Files,
        summary: "Cancel a waiting or running job of the render queue.",
        help: "A running job stops after the frame it is on and leaves no half-written file.",
        params: &[Param::req(
            "job",
            Ty::Int {
                min: 1,
                max: 1_000_000_000,
            },
            "The job id.",
        )],
        needs_doc: false,
        changes_doc: false,
        destructive: false,
        handler: render_queue_cancel,
    },
    Spec {
        name: "audio_add",
        group: Group::Files,
        summary: "Add a sound file (WAV, FLAC, Ogg Vorbis, MP3) to the timeline (one undo step).",
        help: "The file is kept inside the document. It plays from the frame given (default \
               the playhead), goes into video exports and plays with the timeline. Answers the \
               clip id and its length in seconds.",
        params: &[
            Param::req("path", Ty::Str, "The sound file (absolute path)."),
            Param::opt(
                "frame",
                Ty::Int {
                    min: -10_000_000,
                    max: 10_000_000,
                },
                "Where it starts on the timeline (default: the playhead).",
            ),
            Param::opt(
                "gain_db",
                Ty::Num {
                    min: -96.0,
                    max: 24.0,
                },
                "Loudness change in decibels (default 0).",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: audio_add,
    },
];

fn spec_of(ui: &Ui, a: &Args) -> Result<JobSpec, ApiError> {
    let word = a.text("format").unwrap_or_default();
    let format = VideoFormat::parse(word)
        .ok_or_else(|| ApiError::new(format!("unknown format {word:?}")))?;
    let path = check_path(ui, a.text("path").unwrap_or_default(), format.is_sequence())?;
    if format.is_sequence() && !path.is_dir() {
        return Err(ApiError::new(format!("{} is not a folder", path.display())));
    }
    let (w0, w1) = ui.doc.anim().setup.work_frames();
    let range = ExportRange {
        first: a.int("first").unwrap_or(w0),
        last: a.int("last").unwrap_or(w1),
    };
    let mut s = JobSpec::new(format, path, range);
    if let Some(e) = a.text("encoder") {
        s.encoder = EncoderChoice::parse(e).unwrap_or(EncoderChoice::Auto);
    }
    if let Some(q) = a.int("quality") {
        s.crf = q.clamp(0, 63) as u8;
    }
    if let Some(b) = a.flag("alpha") {
        s.alpha = b;
    }
    if let Some(h) = a.text("background") {
        s.background = crate::colorui::parse_hex(h)
            .ok_or_else(|| ApiError::new(format!("{h:?} is not a #rrggbb colour")))?;
    }
    if let Some(d) = a.flag("deep") {
        s.deep = d;
    }
    if let Some(l) = a.int("loops") {
        s.loops = l.clamp(0, 65_535) as u16;
    }
    if let Some(stem) = a.text("stem") {
        s.stem = crate::animui::clean_stem(stem);
    }
    if let Some(snd) = a.flag("sound") {
        s.sound = snd;
    }
    Ok(s)
}

fn video_export(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let spec = spec_of(ui, a)?;
    // The same checks as a queued job, then the job is run at once on a worker.
    let id = ui.render_queue_add(spec).map_err(ApiError::new)?;
    let job = ui
        .render_queue
        .jobs
        .pop()
        .filter(|j| j.id == id)
        .ok_or_else(|| ApiError::new("the export could not be prepared"))?;
    let (opts, source) = ui.render_job_parts(job).map_err(ApiError::new)?;
    Ok(Out::later_watched(move |watch| {
        let cancel = opts.cancel.clone().unwrap_or_default();
        let stopper = std::sync::Arc::clone(&cancel);
        let mut opts = opts;
        opts.cancel = Some(cancel);
        let started = std::time::Instant::now();
        let r = source()
            .map_err(nvp_video::VideoError::Unavailable)
            .and_then(|mut src| {
                let mut cb = |p: nvp_video::Progress| {
                    if watch.is_cancelled() {
                        stopper.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                    let _ = p;
                };
                nvp_video::export_video(&opts, src.as_mut(), Some(&mut cb))
            });
        let secs = started.elapsed().as_secs_f64();
        let finish: Finish = Box::new(move |_ui: &mut Ui| match r {
            Ok(rep) => Ok(Out::json(json!({
                "ok": true,
                "path": rep.path.display().to_string(),
                "format": rep.format.name(),
                "frames": rep.frames,
                "bytes": rep.bytes,
                "encoder": rep.encoder,
                "seconds": (secs * 100.0).round() / 100.0,
                "fps": if secs > 0.0 { ((rep.frames as f64 / secs) * 10.0).round() / 10.0 } else { 0.0 },
                "notes": rep.notes,
            }))),
            Err(e) => Err(ApiError::new(format!("export failed: {e}"))),
        });
        finish
    }))
}

fn render_queue_add(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let spec = spec_of(ui, a)?;
    let id = ui.render_queue_add(spec).map_err(ApiError::new)?;
    Ok(Out::json(json!({"ok": true, "job": id})))
}

fn render_queue_list(ui: &mut Ui, _a: &Args) -> Result<Out, ApiError> {
    let jobs: Vec<Json> = ui
        .render_queue
        .jobs
        .iter()
        .map(|j| {
            let (done, total) = j.progress();
            let message = match &j.state {
                JobState::Done(m) | JobState::Failed(m) => Some(m.clone()),
                _ => None,
            };
            json!({
                "job": j.id,
                "name": j.name,
                "format": j.spec.format.name(),
                "path": j.spec.output.display().to_string(),
                "first": j.spec.range.first,
                "last": j.spec.range.last,
                "state": j.state.word(),
                "message": message,
                "frames_done": done,
                "frames": total,
                "fps": (j.frames_per_second() * 10.0).round() / 10.0,
                "eta": j.eta_seconds().map(|s| s.round()),
            })
        })
        .collect();
    Ok(Out::json(json!({ "jobs": jobs })))
}

fn render_queue_cancel(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.int("job").unwrap_or(0) as u32;
    if ui.render_queue_cancel(id) {
        Ok(Out::ok("cancelled"))
    } else {
        Err(ApiError::new(format!(
            "there is no waiting or running job {id}"
        )))
    }
}

fn audio_add(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let path = check_path(ui, a.text("path").unwrap_or_default(), true)?;
    let fps = ui.doc.anim().setup.fps;
    let at = a.int("frame").map_or(ui.anim.time, |f| fps.frame_time(f));
    ui.api_run(|ui| {
        if let Err(e) = ui.audio_import_at(&path, at) {
            ui.message = Some(e);
        }
    })?;
    let clip = ui
        .doc
        .anim()
        .audio()
        .last()
        .cloned()
        .ok_or_else(|| ApiError::new("the sound was not added"))?;
    if let Some(g) = a.num("gain_db") {
        let mut c = clip.clone();
        c.gain_db = g as f32;
        ui.api_run(|ui| {
            ui.audio_set_clip(c);
        })?;
    }
    let seconds = ui.audio_clip_seconds(&clip).unwrap_or(0.0);
    Ok(Out::json(json!({
        "ok": true,
        "clip": clip.id,
        "name": clip.name,
        "seconds": (seconds * 1000.0).round() / 1000.0,
        "frame": fps.frame_at(clip.start),
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_format_names_are_the_formats() {
        let names: Vec<&str> = VideoFormat::ALL.iter().map(|f| f.name()).collect();
        assert_eq!(names, FORMAT_NAMES.to_vec());
    }
}
