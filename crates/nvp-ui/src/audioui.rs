//! Sound on the timeline: importing sound files, the decoded copies the program keeps, the
//! waveform rows of the timeline, and the stereo mixdown that goes into video exports and
//! playback.
//!
//! The document keeps each sound FILE as it came (`nvp_core::anim::AudioData`); the program
//! decodes it once (`AudioCache`, keyed by a hash of the bytes) and mixes the clips with
//! `nvp_video::audio::mix` (a pure function of the clips and the range, so playback and export
//! hold the same samples).

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use egui::{Rect, Sense, vec2};
use nvp_core::Document;
use nvp_core::anim::{AudioClip, AudioData, Time};
use nvp_io::audio::Pcm;
use nvp_video::audio::{MIX_RATE, MixClip};

use crate::animui::timeline::{Lane, NAMES_W, ROW_H};
use crate::app::Ui;
use crate::theme;

/// Columns of a waveform picture are cached per this many timeline pixels.
const PEAK_BUCKETS: usize = 2048;

/// A decode running on a worker: the sound and its waveform, set once.
type Peaks = Arc<Vec<(f32, f32)>>;
type Decoded = (Result<Arc<Pcm>, String>, Peaks);
type Decoding = Arc<std::sync::OnceLock<Decoded>>;

/// Where a sound is for drawing the timeline (which never waits for a decode).
pub enum Sound {
    /// Being read on a worker.
    Reading,
    /// Cannot be read.
    Failed(String),
    /// Ready: the sound and its waveform.
    Ready(Arc<Pcm>, Peaks),
}

/// Decoded sound files and their waveforms.
#[derive(Default)]
pub struct AudioCache {
    pcm: HashMap<u64, Arc<Pcm>>,
    peaks: HashMap<u64, Arc<Vec<(f32, f32)>>>,
    failed: HashMap<u64, String>,
    pending: HashMap<u64, Decoding>,
}

impl AudioCache {
    /// Takes in the decodes that finished.
    fn absorb(&mut self, key: u64) {
        let Some(cell) = self.pending.get(&key) else {
            return;
        };
        let Some((pcm, peaks)) = cell.get() else {
            return;
        };
        match pcm {
            Ok(p) => {
                self.pcm.insert(key, p.clone());
                self.peaks.insert(key, peaks.clone());
            }
            Err(e) => {
                self.failed.insert(key, e.clone());
            }
        }
        self.pending.remove(&key);
    }

    /// The sound for drawing: never waits. A sound not yet known is read on a worker thread
    /// (a five minute file takes a tenth of a second to a second; the window keeps drawing).
    pub fn sound(&mut self, data: &Arc<AudioData>) -> Sound {
        self.absorb(data.key);
        if let Some(p) = self.pcm.get(&data.key).cloned() {
            // Decoded by an import or an export: only the waveform is missing (a few ms).
            if let Some(w) = self.peaks(data) {
                return Sound::Ready(p, w);
            }
        }
        if let Some(e) = self.failed.get(&data.key) {
            return Sound::Failed(e.clone());
        }
        if !self.pending.contains_key(&data.key) {
            let cell: Decoding = Arc::default();
            let (out, d) = (cell.clone(), data.clone());
            let spawned = std::thread::Builder::new()
                .name("sound-decode".into())
                .spawn(move || {
                    nvp_raster::lower_thread_priority();
                    let r = decode_one(&d);
                    let _ = out.set(r);
                });
            if spawned.is_err() {
                // No thread: decode here, as before.
                return match self.pcm(data) {
                    Ok(_) => self.sound(data),
                    Err(e) => Sound::Failed(e),
                };
            }
            self.pending.insert(data.key, cell);
        }
        Sound::Reading
    }

    /// The decoded sound of `data` (decoded now when it is not yet; waits for a decode that is
    /// already running).
    pub fn pcm(&mut self, data: &AudioData) -> Result<Arc<Pcm>, String> {
        if let Some(cell) = self.pending.get(&data.key).cloned() {
            cell.wait();
            self.absorb(data.key);
        }
        if let Some(p) = self.pcm.get(&data.key) {
            return Ok(p.clone());
        }
        if let Some(e) = self.failed.get(&data.key) {
            return Err(e.clone());
        }
        match nvp_io::audio::decode(&data.bytes) {
            Ok(p) => {
                let p = Arc::new(p);
                self.pcm.insert(data.key, p.clone());
                Ok(p)
            }
            Err(e) => {
                let e = e.to_string();
                self.failed.insert(data.key, e.clone());
                Err(e)
            }
        }
    }

    /// Lowest and highest sample of `PEAK_BUCKETS` equal parts of the sound.
    pub fn peaks(&mut self, data: &AudioData) -> Option<Arc<Vec<(f32, f32)>>> {
        if let Some(p) = self.peaks.get(&data.key) {
            return Some(p.clone());
        }
        let pcm = self.pcm(data).ok()?;
        if let Some(p) = self.peaks.get(&data.key) {
            return Some(p.clone());
        }
        let p = Arc::new(pcm.peaks(PEAK_BUCKETS));
        self.peaks.insert(data.key, p.clone());
        Some(p)
    }

    /// Forgets sounds no open document uses any more.
    pub fn keep_only(&mut self, keys: &[u64]) {
        self.pcm.retain(|k, _| keys.contains(k));
        self.peaks.retain(|k, _| keys.contains(k));
        self.failed.retain(|k, _| keys.contains(k));
        self.pending.retain(|k, _| keys.contains(k));
    }
}

/// Reads a sound file and its waveform (what the worker does).
fn decode_one(data: &AudioData) -> Decoded {
    match nvp_io::audio::decode(&data.bytes) {
        Ok(p) => {
            let peaks = Arc::new(p.peaks(PEAK_BUCKETS));
            (Ok(Arc::new(p)), peaks)
        }
        Err(e) => (Err(e.to_string()), Arc::default()),
    }
}

/// One clip as mixer input: sound, start, offset, length (seconds) and linear gain.
pub type ClipMix = (Arc<Pcm>, f64, f64, Option<f64>, f32);

/// The clips of `doc` that sound (decoded, not muted), as mixer input.
pub fn mix_clips(doc: &Document, cache: &mut AudioCache) -> Vec<ClipMix> {
    doc.anim()
        .audio()
        .iter()
        .filter(|c| c.gain() > 0.0)
        .filter_map(|c| {
            let pcm = cache.pcm(&c.data).ok()?;
            Some((
                pcm,
                c.start.seconds(),
                c.offset.seconds(),
                c.length.map(Time::seconds),
                c.gain(),
            ))
        })
        .collect()
}

/// The stereo sound of `count` frames from `first` (48 kHz, exactly as long as the frames),
/// or `None` when the document has no sound there.
pub fn mixdown(
    doc: &Document,
    cache: &mut AudioCache,
    first: i64,
    count: u64,
) -> Option<nvp_video::Sound> {
    let clips = mix_clips(doc, cache);
    if clips.is_empty() || count == 0 {
        return None;
    }
    let fps = doc.anim().setup.fps;
    let from = fps.frame_time(first).seconds();
    let frames = (count as f64 * f64::from(fps.den) / f64::from(fps.num) * f64::from(MIX_RATE))
        .round() as usize;
    let mix: Vec<MixClip<'_>> = clips
        .iter()
        .map(|(pcm, start, offset, length, gain)| MixClip {
            pcm,
            start: *start,
            offset: *offset,
            length: *length,
            gain: *gain,
        })
        .collect();
    let samples = nvp_video::audio::mix_i16(&mix, MIX_RATE, from, frames);
    Some(nvp_video::Sound {
        rate: MIX_RATE,
        samples: Arc::new(samples),
    })
}

impl Ui {
    /// Adds a sound file at the playhead (one undo step). Answers the clip's id.
    pub fn audio_import(&mut self, path: &Path) -> Result<u32, String> {
        let at = self.anim.time;
        self.audio_import_at(path, at)
    }

    /// Adds a sound file starting at `at` on the timeline (one undo step).
    pub fn audio_import_at(&mut self, path: &Path, at: Time) -> Result<u32, String> {
        if !self.has_document {
            return Err("open or create a document first".into());
        }
        let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
        if meta.len() > nvp_io::audio::MAX_FILE {
            return Err("the sound file is larger than 1 GB".into());
        }
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let kind = nvp_io::audio::sniff(&bytes).ok_or("not a WAV, FLAC, Ogg Vorbis or MP3 file")?;
        let name = path
            .file_name()
            .map_or_else(|| "Sound".into(), |n| n.to_string_lossy().into_owned());
        let data = AudioData::new(&name, kind.extension(), Arc::from(bytes));
        // Decode now: a file that cannot be read is refused before it reaches the document.
        self.audio_cache.pcm(&data)?;
        let mut clip = AudioClip::new(0, Arc::new(data));
        clip.start = at;
        let mut anim = (*self.doc.anim_arc()).clone();
        let id = anim.add_audio(clip)?;
        self.anim_commit("Add sound", anim);
        self.message = Some(format!("Added the sound {name}"));
        Ok(id)
    }

    /// Changes a clip (one undo step).
    pub fn audio_set_clip(&mut self, clip: AudioClip) -> bool {
        let mut anim = (*self.doc.anim_arc()).clone();
        if !anim.set_audio_clip(clip) {
            return false;
        }
        self.anim_commit("Change sound", anim);
        true
    }

    /// Removes a clip (one undo step).
    pub fn audio_remove(&mut self, id: u32) -> bool {
        let mut anim = (*self.doc.anim_arc()).clone();
        if anim.remove_audio(id).is_none() {
            return false;
        }
        self.anim_commit("Remove sound", anim);
        true
    }

    /// The length of a clip as it plays (seconds), when its sound can be decoded.
    pub fn audio_clip_seconds(&mut self, clip: &AudioClip) -> Option<f64> {
        let pcm = self.audio_cache.pcm(&clip.data).ok()?;
        let avail = (pcm.seconds() - clip.offset.seconds()).max(0.0);
        Some(clip.length.map_or(avail, |l| l.seconds().min(avail)))
    }
}

/// The sound rows of the timeline: one per clip with its waveform where it plays. A drag moves
/// the clip in time (one undo step when let go).
pub fn sound_rows(ui: &mut egui::Ui, app: &mut Ui, lane: Lane) {
    let clips: Vec<AudioClip> = app.doc.anim().audio().to_vec();
    let fps = app.doc.anim().setup.fps;
    for clip in clips {
        let (r, resp) =
            ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click_and_drag());
        let names = Rect::from_min_max(r.min, egui::pos2(r.left() + NAMES_W, r.bottom()));
        let t = theme::tokens();
        // Names column: mute switch, name, remove.
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(names.shrink2(vec2(4.0, 1.0)))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        let mut on = !clip.muted;
        let label = format!("Sound {}", clip.name);
        let c = child.checkbox(&mut on, "");
        if theme::label_as(c, &format!("Play {label}"))
            .on_hover_text("Plays in playback and exports")
            .changed()
        {
            let mut c2 = clip.clone();
            c2.muted = !on;
            app.audio_set_clip(c2);
        }
        child.label(egui::RichText::new(&clip.name).color(t.text));
        let x = child.small_button("x");
        if theme::named(x, &format!("Remove {label}"))
            .on_hover_text("Remove this sound from the timeline")
            .clicked()
        {
            app.audio_remove(clip.id);
            continue;
        }
        // The lane: where the clip plays and its waveform.
        let id = egui::Id::new(("sound_drag", clip.id));
        let mut shift: i64 = ui.ctx().data(|d| d.get_temp(id)).unwrap_or(0);
        let resp = theme::label_as(resp, &format!("{label} on the timeline"));
        if resp.dragged() && resp.interact_pointer_pos().is_some_and(|p| p.x >= lane.x0) {
            let moved = resp.drag_delta().x;
            let acc: f32 = ui.ctx().data(|d| d.get_temp(id.with("px"))).unwrap_or(0.0) + moved;
            ui.ctx().data_mut(|d| d.insert_temp(id.with("px"), acc));
            shift = (acc / lane.cell()).round() as i64;
            ui.ctx().data_mut(|d| d.insert_temp(id, shift));
        }
        if resp.drag_stopped() {
            ui.ctx().data_mut(|d| {
                d.remove::<i64>(id);
                d.remove::<f32>(id.with("px"));
            });
            if shift != 0 {
                let mut c2 = clip.clone();
                c2.start = Time(clip.start.0 + shift * fps.frame_len());
                app.audio_set_clip(c2);
            }
            shift = 0;
        }
        let (pcm, peaks) = match app.audio_cache.sound(&clip.data) {
            Sound::Ready(p, w) => (p, w),
            Sound::Reading => {
                ui.painter().text(
                    egui::pos2(lane.x0 + 4.0, r.center().y),
                    egui::Align2::LEFT_CENTER,
                    "Reading the sound...",
                    egui::FontId::proportional(theme::TEXT_SMALL),
                    t.text_dim,
                );
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(60));
                continue;
            }
            Sound::Failed(_) => {
                ui.painter().text(
                    egui::pos2(lane.x0 + 4.0, r.center().y),
                    egui::Align2::LEFT_CENTER,
                    "This sound cannot be read",
                    egui::FontId::proportional(theme::TEXT_SMALL),
                    t.danger,
                );
                continue;
            }
        };
        let seconds = {
            let avail = (pcm.seconds() - clip.offset.seconds()).max(0.0);
            clip.length.map_or(avail, |l| l.seconds().min(avail))
        };
        let start_frame = fps.frame_at(clip.start) + shift;
        let frames = (seconds * fps.as_f64()).ceil() as i64;
        let x0 = lane.x0 + start_frame as f32 * lane.cell();
        let x1 = x0 + frames as f32 * lane.cell();
        let lane_rect = Rect::from_min_max(
            egui::pos2(lane.x0, r.top()),
            egui::pos2(lane.x0 + lane.width, r.bottom()),
        );
        let body = Rect::from_min_max(
            egui::pos2(x0.max(lane_rect.left()), r.top() + 2.0),
            egui::pos2(x1.min(lane_rect.right()), r.bottom() - 2.0),
        );
        if body.width() <= 0.0 {
            continue;
        }
        let p = ui.painter().with_clip_rect(lane_rect);
        let fill = if clip.muted { t.hover } else { t.raised };
        p.rect_filled(body, 3.0, fill);
        let total = pcm.seconds().max(1e-6);
        let ink = if clip.muted {
            t.text_disabled
        } else {
            t.accent
        };
        let mid = body.center().y;
        let half = body.height() * 0.5;
        let step = 1.0_f32;
        let mut x = body.left();
        let mut mesh = egui::Mesh::default();
        mesh.reserve_triangles(((body.width() / step) as usize + 1) * 2);
        mesh.reserve_vertices(((body.width() / step) as usize + 1) * 4);
        while x < body.right() {
            // The part of the sound under this column.
            let s0 =
                clip.offset.seconds() + f64::from(x - x0) / f64::from(lane.cell()) / fps.as_f64();
            let s1 = s0 + f64::from(step) / f64::from(lane.cell()) / fps.as_f64();
            let b0 = ((s0 / total) * peaks.len() as f64).floor().max(0.0) as usize;
            let b1 = (((s1 / total) * peaks.len() as f64).ceil() as usize)
                .clamp(b0 + 1, peaks.len().max(1));
            if b0 < peaks.len() {
                let (lo, hi) = peaks[b0..b1.min(peaks.len())]
                    .iter()
                    .fold((0.0f32, 0.0f32), |(a, b), (l, h)| (a.min(*l), b.max(*h)));
                mesh.add_colored_rect(
                    Rect::from_min_max(
                        egui::pos2(x - 0.5, mid - hi * half),
                        egui::pos2(x + 0.5, mid - lo * half + 0.5),
                    ),
                    ink,
                );
            }
            x += step;
        }
        // One shape for the whole waveform (a column each as its own shape was a thousand
        // allocations a frame per clip).
        p.add(egui::Shape::mesh(mesh));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone_wav(seconds: f64) -> Vec<u8> {
        let n = (seconds * 48_000.0) as usize;
        let mut s = Vec::with_capacity(n * 2);
        for i in 0..n {
            let v = (i as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * 0.5;
            s.push(v);
            s.push(v);
        }
        nvp_io::audio::encode_wav16(&s, 2, 48_000)
    }

    #[test]
    fn a_sound_file_is_added_at_the_playhead_in_one_step_and_mixed_into_the_range() {
        let dir = std::env::temp_dir().join(format!("nvp-audioui-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("tone.wav");
        std::fs::write(&path, tone_wav(1.0)).unwrap();
        let mut ui = Ui::demo();
        let fps = ui.doc.anim().setup.fps;
        ui.anim.time = fps.frame_time(12);
        let steps = ui.history.len();
        let id = ui.audio_import(&path).unwrap();
        assert_eq!(ui.history.len(), steps + 1);
        let clip = ui.doc.anim().audio_clip(id).unwrap().clone();
        assert_eq!(clip.start, fps.frame_time(12));
        // Silence before the clip, the tone after it starts.
        let sound = mixdown(&ui.doc, &mut ui.audio_cache, 0, 24).unwrap();
        let per_frame = (48_000.0 / fps.as_f64()) as usize;
        let before = &sound.samples[..per_frame * 2 * 11];
        assert!(before.iter().all(|s| *s == 0));
        let after = &sound.samples[per_frame * 2 * 13..];
        assert!(after.iter().any(|s| s.abs() > 8000));
        // Muted: no sound at all.
        let mut m = clip.clone();
        m.muted = true;
        assert!(ui.audio_set_clip(m));
        assert!(mixdown(&ui.doc, &mut ui.audio_cache, 0, 24).is_none());
        ui.undo();
        ui.undo();
        assert!(!ui.doc.anim().has_audio());
        // A file that is not sound is refused and changes nothing.
        let bad = dir.join("bad.wav");
        std::fs::write(&bad, b"RIFF\x10\x00\x00\x00WAVEjunkjunkjunk").unwrap();
        assert!(ui.audio_import(&bad).is_err());
        assert!(!ui.doc.anim().has_audio());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
