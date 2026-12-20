//! Timing of the Effects persona with long and heavy timelines (ignored tests, run by hand):
//! `cargo test --release -p nvp-ui animui::perf_tests -- --ignored --nocapture`.

use std::sync::Arc;
use std::time::Instant;

use nvp_core::anim::{AnimData, Fps, Key, NamedEase, Prop, Time, XfParts};
use nvp_core::{Document, LayerId, LayerKind};

use crate::app::Ui;
use crate::persona::Persona;

fn sec(s: f64) -> Time {
    Time::from_seconds(s)
}

/// An Effects document of `n` layers with `keys` keys on each of position and opacity over
/// `minutes` minutes at 30 fps.
fn heavy(n: usize, keys: usize, minutes: f64) -> (Ui, Vec<LayerId>) {
    let mut doc = Document::new(1920, 1080, 72.0);
    let mut data = AnimData::default();
    let mut ids = Vec::new();
    let length = minutes * 60.0;
    for i in 0..n {
        let id = doc
            .add_layer(None, format!("Layer {i}"), LayerKind::Pixel)
            .unwrap();
        ids.push(id);
        if keys == 0 {
            continue;
        }
        data.set_xf_base(id, XfParts::default());
        for p in [Prop::Position, Prop::Opacity] {
            let tr = data.track_mut(id, p).unwrap();
            for k in 0..keys {
                let t = sec(length * k as f64 / keys as f64);
                let v = if p == Prop::Position {
                    [(k % 7) as f64 * 100.0, 500.0, 0.0, 0.0]
                } else {
                    [(k % 2) as f64, 0.0, 0.0, 0.0]
                };
                let mut key = Key::new(t, v);
                NamedEase::EasyEase.apply(&mut key);
                tr.put(key, false);
            }
        }
    }
    let mut ui = Ui::new();
    ui.create_document(doc);
    ui.persona = Persona::Effects;
    let mut s = data.setup;
    s.fps = Fps { num: 30, den: 1 };
    s.duration = sec(length);
    s.work_start = Time::ZERO;
    s.work_end = s.duration;
    data.setup = s;
    ui.doc.set_anim(Arc::new(data));
    ui.history = nvp_core::History::new();
    ui.mark_clean();
    (ui, ids)
}

fn draw_frames(ui: &mut Ui, frames: u32, size: (f32, f32)) -> (f64, f64) {
    let mut dock = crate::layout::default_dock();
    let ctx = egui::Context::default();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size.0, size.1));
    let mut worst = 0.0f64;
    let mut total = 0.0f64;
    for i in 0..frames + 3 {
        let raw = egui::RawInput {
            screen_rect: Some(screen),
            time: Some(f64::from(i) * 0.016),
            ..Default::default()
        };
        let t0 = Instant::now();
        let mut out = ctx.run_ui(raw, |c| {
            crate::theme::apply_look(c.ctx(), ui.settings.look, crate::theme::Mode::Dark);
            crate::app::chrome_regions(c, ui, &mut dock);
            egui::CentralPanel::default().show(c, |c| crate::tabs::bar(c, ui));
        });
        out.textures_delta.clear();
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        if i >= 3 {
            total += ms;
            worst = worst.max(ms);
        }
    }
    (total / f64::from(frames), worst)
}

#[test]
#[ignore = "timing, run by hand"]
fn long_timeline_ui_cost() {
    // (layers, keys per track, minutes, layers opened with their properties)
    for (n, keys, minutes, open) in [
        (1000usize, 50usize, 3.0, 0usize),
        (1000, 50, 3.0, 40),
        (4, 10_000, 5.0, 4),
    ] {
        let (mut ui, ids) = heavy(n, keys, minutes);
        for id in ids.iter().take(open) {
            ui.anim.open.insert(*id);
        }
        ui.selected = ids.first().copied();
        ui.anim_go_to_frame(0);
        let (mean, worst) = draw_frames(&mut ui, 30, (1920.0, 1200.0));
        // Scrubbing: the playhead jumps over the whole comp.
        let frames = ui.doc.anim().setup.frame_count();
        let t0 = Instant::now();
        let reps = 200;
        for i in 0..reps {
            ui.anim_go_to_frame((i * 7919) % frames);
        }
        let scrub = t0.elapsed().as_secs_f64() * 1000.0 / reps as f64;
        // The same with auto-key on (every pose then notes the untracked values).
        ui.anim.autokey = true;
        let t0 = Instant::now();
        for i in 0..reps {
            ui.anim_go_to_frame((i * 7919 + 1) % frames);
        }
        let scrub_auto = t0.elapsed().as_secs_f64() * 1000.0 / reps as f64;
        ui.anim.autokey = false;
        // One key edit through the history (copy on write of one track + equality check).
        let mut data = (*ui.doc.anim_arc()).clone();
        if let Some(tr) = data.track_mut(ids[0], Prop::Opacity) {
            tr.put(Key::new(sec(1.234), [0.5, 0.0, 0.0, 0.0]), false);
        }
        let t0 = Instant::now();
        ui.anim_commit("Edit key", data);
        let edit = t0.elapsed().as_secs_f64() * 1000.0;
        let t0 = Instant::now();
        ui.undo();
        let undo = t0.elapsed().as_secs_f64() * 1000.0;
        eprintln!(
            "ui {n} layers x {keys} keys ({} keys), {open} open: timeline+inspector frame mean {mean:.3} ms worst {worst:.3} ms, scrub {scrub:.3} ms (auto-key {scrub_auto:.3} ms), key edit commit {edit:.3} ms, undo {undo:.3} ms",
            ui.doc.anim().key_count()
        );
    }
}

/// Sound on a long timeline: decoding and waveform of a 5 minute sound, and the cost of the
/// sound rows in a timeline frame.
#[test]
#[ignore = "timing, run by hand"]
fn long_timeline_sound_cost() {
    let (mut ui, _) = heavy(20, 0, 5.0);
    // Five minutes of stereo 48 kHz.
    let n = 48_000 * 300;
    let mut samples = Vec::with_capacity(n * 2);
    for i in 0..n {
        let v = (i as f32 * 0.03).sin() * (0.5 + 0.5 * (i as f32 * 0.00002).sin());
        samples.push(v);
        samples.push(v * 0.9);
    }
    let bytes = nvp_io::audio::encode_wav16(&samples, 2, 48_000);
    for clips in [1usize, 8] {
        let mut anim = (*ui.doc.anim_arc()).clone();
        while anim.audio().len() < clips {
            let data = nvp_core::anim::AudioData::new(
                &format!("take {}", anim.audio().len()),
                "wav",
                Arc::from(bytes.clone()),
            );
            // Different bytes give each clip its own decoded copy.
            let mut b = bytes.clone();
            let l = b.len();
            b[l - 1] = anim.audio().len() as u8;
            let data = if anim.audio().is_empty() {
                data
            } else {
                nvp_core::anim::AudioData::new("take", "wav", Arc::from(b))
            };
            let clip = nvp_core::anim::AudioClip::new(0, Arc::new(data));
            anim.add_audio(clip).unwrap();
        }
        ui.doc.set_anim(Arc::new(anim));
        let clip = ui.doc.anim().audio()[0].clone();
        let t0 = Instant::now();
        let pcm = ui.audio_cache.pcm(&clip.data).unwrap();
        let decode = t0.elapsed().as_secs_f64() * 1000.0;
        let t0 = Instant::now();
        let _ = ui.audio_cache.peaks(&clip.data).unwrap();
        let peaks = t0.elapsed().as_secs_f64() * 1000.0;
        for c in ui.doc.anim().audio().to_vec() {
            let _ = ui.audio_cache.peaks(&c.data);
        }
        let (mean, worst) = draw_frames(&mut ui, 30, (1920.0, 1200.0));
        eprintln!(
            "sound {clips} clips of 5 min ({:.0} s): decode {decode:.1} ms, peaks {peaks:.1} ms, timeline frame mean {mean:.3} ms worst {worst:.3} ms",
            pcm.seconds()
        );
    }
}
