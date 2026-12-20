//! The render queue: jobs run, report and cancel; frames composed on the GPU equal the
//! reference renderer; and (ignored) the speed of every export path at 1080p and 4K.
//!
//! `cargo test --release -p nvp-ui perf_video -- --ignored --nocapture --test-threads=1`

#![allow(clippy::unwrap_used)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use nvp_core::anim::{AnimData, Key, Prop, Time, XfParts};
use nvp_core::{Command, Document};
use nvp_video::{Frame, FrameSource, VideoFormat, VideoOptions};

use crate::animui::ExportRange;
use crate::app::Ui;
use crate::renderqueue::{CpuFrames, GpuFrames, GpuShare, JobSpec, JobState};

/// A document of `w` x `h` with a gradient background and `n` pictures, one moving across the
/// canvas over `frames` frames at 30 fps.
fn moving_doc(w: u32, h: u32, n: usize, frames: i64) -> Document {
    let mut doc = Document::new(w, h, 72.0);
    let (pw, ph) = (w / 4, h / 4);
    let mut data = vec![0u8; (pw * ph * 4) as usize];
    for i in 0..=n {
        let (sw, sh) = if i == 0 { (w, h) } else { (pw, ph) };
        data.resize((sw * sh * 4) as usize, 0);
        for y in 0..sh {
            for x in 0..sw {
                let o = ((y * sw + x) * 4) as usize;
                data[o] = (x * 255 / sw) as u8;
                data[o + 1] = (y * 255 / sh) as u8;
                data[o + 2] = (i * 50 % 255) as u8;
                data[o + 3] = if i == 0 { 255 } else { 220 };
            }
        }
        let mut cmd =
            nvp_core::PlaceImage::new(format!("Picture {i}"), None, (sw, sh), data.clone());
        cmd.apply(&mut doc).unwrap();
        let id = *doc.walk().last().unwrap();
        let place = nvp_core::Transform::translate(
            (i as f32 * 0.13 % 0.7) * w as f32,
            (i as f32 * 0.29 % 0.7) * h as f32,
        );
        doc.layer_mut(id).unwrap().transform = place;
    }
    let moving = *doc.walk().last().unwrap();
    let mut a = AnimData::default();
    a.setup.fps = nvp_core::anim::Fps { num: 30, den: 1 };
    a.setup.duration = a.setup.fps.frame_time(frames);
    a.setup.work_end = a.setup.duration;
    a.set_xf_base(moving, XfParts::default());
    let end = a.setup.fps.frame_time(frames - 1);
    let t = a.track_mut(moving, Prop::Position).unwrap();
    t.put(Key::new(Time::ZERO, [0.0, 0.0, 0.0, 0.0]), false);
    t.put(
        Key::new(end, [w as f64 * 0.7, h as f64 * 0.5, 0.0, 0.0]),
        false,
    );
    doc.set_anim(Arc::new(a));
    doc
}

fn tick_until_done(ui: &mut Ui, limit: Duration) {
    let ctx = egui::Context::default();
    let start = Instant::now();
    while ui.render_queue_tick(&ctx) {
        assert!(start.elapsed() < limit, "the render queue did not finish");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn scratch(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("nvp-rq-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn queued_jobs_run_one_after_the_other_and_report() {
    let mut ui = Ui::demo();
    ui.doc = moving_doc(96, 64, 2, 8);
    ui.anim_force_pose();
    let d = scratch("jobs");
    let range = ExportRange::work_area(&ui.doc);
    let gif = ui
        .render_queue_add(JobSpec::new(VideoFormat::Gif, d.join("a.gif"), range))
        .unwrap();
    let seq = d.join("seq");
    std::fs::create_dir_all(&seq).unwrap();
    let png = ui
        .render_queue_add(JobSpec::new(
            VideoFormat::PngSeq,
            seq.clone(),
            ExportRange { first: 2, last: 4 },
        ))
        .unwrap();
    // Edits after adding do not reach the job.
    let id = ui.doc.roots()[0];
    ui.doc.layer_mut(id).unwrap().visible = false;
    tick_until_done(&mut ui, Duration::from_secs(120));
    for id in [gif, png] {
        let j = ui.render_queue.jobs.iter().find(|j| j.id == id).unwrap();
        assert!(matches!(j.state, JobState::Done(_)), "{:?}", j.state);
        assert_eq!(j.progress().0, j.progress().1);
    }
    let a = nvp_io::animation::import(&d.join("a.gif")).unwrap();
    assert_eq!(a.doc.roots().len(), 8);
    let mut names: Vec<String> = std::fs::read_dir(&seq)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(
        names,
        ["frame_00002.png", "frame_00003.png", "frame_00004.png"]
    );
    // The background (the first root) was visible when the job was added.
    let first = image_px(&seq.join("frame_00002.png"), 1, 60);
    assert_eq!(
        first[3], 255,
        "the job drew the document as it was when added"
    );
    ui.render_queue_clear_finished();
    assert!(ui.render_queue.jobs.is_empty());
    let _ = std::fs::remove_dir_all(&d);
}

fn image_px(path: &std::path::Path, x: u32, y: u32) -> [u8; 4] {
    let img = nvp_io::read_image(path).unwrap();
    let o = ((y * img.width + x) * 4) as usize;
    [
        img.data[o],
        img.data[o + 1],
        img.data[o + 2],
        img.data[o + 3],
    ]
}

#[test]
fn bad_jobs_are_refused_and_cancelled_jobs_leave_nothing() {
    let mut ui = Ui::demo();
    ui.doc = moving_doc(64, 48, 1, 400);
    ui.anim_force_pose();
    let d = scratch("cancel");
    let range = ExportRange::work_area(&ui.doc);
    assert!(
        ui.render_queue_add(JobSpec::new(
            VideoFormat::Gif,
            d.join("nowhere/x.gif"),
            range
        ))
        .is_err()
    );
    assert!(
        ui.render_queue_add(JobSpec::new(
            VideoFormat::Gif,
            d.join("x.gif"),
            ExportRange {
                first: 5000,
                last: 6000
            }
        ))
        .is_err()
    );
    let mut spec = JobSpec::new(VideoFormat::Mp4Av1, d.join("long.mp4"), range);
    spec.sound = false;
    let long = ui.render_queue_add(spec).unwrap();
    let waiting = ui
        .render_queue_add(JobSpec::new(VideoFormat::Gif, d.join("w.gif"), range))
        .unwrap();
    let ctx = egui::Context::default();
    assert!(ui.render_queue_tick(&ctx));
    assert!(ui.render_queue_cancel(waiting));
    std::thread::sleep(Duration::from_millis(200));
    assert!(ui.render_queue_cancel(long));
    tick_until_done(&mut ui, Duration::from_secs(60));
    let states: Vec<&str> = ui
        .render_queue
        .jobs
        .iter()
        .map(|j| j.state.word())
        .collect();
    assert_eq!(states, ["cancelled", "cancelled"]);
    assert!(!d.join("long.mp4").exists() && !d.join("w.gif").exists());
    assert!(
        !ui.render_queue_cancel(long),
        "a finished job cannot be cancelled"
    );
    let _ = std::fs::remove_dir_all(&d);
}

fn gpu() -> Option<GpuShare> {
    let mut all = nvp_gpu::GpuContext::all_vulkan();
    if all.is_empty() {
        return None;
    }
    let pick = all
        .iter()
        .position(|c| !c.info.name.to_lowercase().contains("llvmpipe"))
        .unwrap_or(0);
    let c = all.swap_remove(pick);
    println!("adapter: {}", c.info.name);
    Some(GpuShare {
        device: c.device,
        queue: c.queue,
    })
}

#[test]
fn frames_composed_on_the_gpu_equal_the_reference_renderer() {
    let Some(g) = gpu() else {
        eprintln!("no Vulkan adapter: skipped");
        return;
    };
    let doc = moving_doc(160, 96, 3, 6);
    let mut cpu = CpuFrames::new(doc.clone(), 0);
    let mut gpu = GpuFrames::new(g, doc, 0, 6, true).unwrap();
    let (mut a, mut b) = (Frame::new(160, 96, true), Frame::new(160, 96, true));
    for i in 0..6 {
        cpu.render(i, &mut a).unwrap();
        gpu.render(i, &mut b).unwrap();
        let worst = a
            .rgba
            .iter()
            .zip(&b.rgba)
            .map(|(x, y)| x.abs_diff(*y))
            .max()
            .unwrap();
        assert!(
            worst <= 3,
            "frame {i}: the GPU frame differs by {worst} codes"
        );
        let lin = a
            .linear
            .iter()
            .zip(&b.linear)
            .map(|(x, y)| (0..4).map(|c| (x[c] - y[c]).abs()).fold(0.0f32, f32::max))
            .fold(0.0f32, f32::max);
        assert!(lin < 0.01, "frame {i}: linear frames differ by {lin}");
    }
}

/// Frames/s of `source` into `opts`.
fn time_export(opts: &VideoOptions, mut source: Box<dyn FrameSource>) -> (f64, String) {
    let t = Instant::now();
    let r = nvp_video::export_video(opts, source.as_mut(), None).unwrap();
    let s = t.elapsed().as_secs_f64();
    (
        opts.frame_count as f64 / s,
        format!("{} {:.1} MB", r.encoder, r.bytes as f64 / 1e6),
    )
}

#[test]
#[ignore = "slow; measures export speed (run in release, one at a time)"]
fn perf_video() {
    let Some(g) = gpu() else {
        eprintln!("no Vulkan adapter");
        return;
    };
    let dir = scratch("perf");
    for (w, h, frames) in [(1920u32, 1080u32, 120u64), (3840, 2160, 60)] {
        let doc = moving_doc(w, h, 6, frames as i64);
        // Compose plus read-back alone (the frame source the exports use).
        let mut src = GpuFrames::new(g.clone(), doc.clone(), 0, frames, false).unwrap();
        let mut f = Frame::new(w, h, false);
        let t = Instant::now();
        for i in 0..frames {
            src.render(i, &mut f).unwrap();
        }
        let fps = frames as f64 / t.elapsed().as_secs_f64();
        println!("PERF {w}x{h} GPU compose + read-back: {fps:.1} frames/s");
        let mut cpu = CpuFrames::new(doc.clone(), 0);
        let t = Instant::now();
        let n = 6;
        for i in 0..n {
            cpu.render(i, &mut f).unwrap();
        }
        println!(
            "PERF {w}x{h} reference renderer: {:.2} frames/s",
            n as f64 / t.elapsed().as_secs_f64()
        );
        for format in [
            VideoFormat::ProRes4444,
            VideoFormat::Mp4Av1,
            VideoFormat::Mp4H264,
            VideoFormat::Mp4Hevc,
            VideoFormat::Gif,
            VideoFormat::WebpAnim,
            VideoFormat::PngSeq,
        ] {
            if let Err(e) = nvp_video::format_available(format) {
                println!("PERF {w}x{h} {}: not available ({e})", format.name());
                continue;
            }
            let path = if format.is_sequence() {
                let p = dir.join(format!("{}-{w}", format.name()));
                std::fs::create_dir_all(&p).unwrap();
                p
            } else {
                nvp_video::default_output_path(&dir, &format!("{}-{w}", format.name()), format)
            };
            let count = if matches!(format, VideoFormat::Mp4Av1) {
                frames.min(30)
            } else {
                frames
            };
            let mut o = VideoOptions::new(
                format,
                path,
                w,
                h,
                nvp_video::Fps { num: 30, den: 1 },
                count,
            );
            o.speed = 10;
            let src = Box::new(GpuFrames::new(g.clone(), doc.clone(), 0, count, false).unwrap());
            let (fps, what) = time_export(&o, src);
            println!(
                "PERF {w}x{h} {} ({count} frames): {fps:.1} frames/s, {what}",
                format.name()
            );
        }
        // The built-in AV1 encoder (rav1e, fastest speed) and AV1 with alpha in Matroska.
        for (format, alpha) in [(VideoFormat::Mp4Av1, false), (VideoFormat::MkvAv1, true)] {
            let count = 20;
            let path = nvp_video::default_output_path(
                &dir,
                &format!("rav1e-{}-{w}", format.name()),
                format,
            );
            let mut o = VideoOptions::new(
                format,
                path,
                w,
                h,
                nvp_video::Fps { num: 30, den: 1 },
                count,
            );
            o.speed = 10;
            o.alpha = alpha;
            o.encoder = nvp_video::EncoderChoice::Cpu;
            let src = Box::new(GpuFrames::new(g.clone(), doc.clone(), 0, count, false).unwrap());
            let (fps, what) = time_export(&o, src);
            println!(
                "PERF {w}x{h} {} rav1e ({count} frames): {fps:.1} frames/s, {what}",
                format.name()
            );
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}
