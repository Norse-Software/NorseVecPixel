//! Sound playback that follows the playhead.
//!
//! When playback starts (or the playhead jumps while playing, or the sound changes), the clips
//! are mixed from the playhead to the end of the work area (at most `MAX_AHEAD` seconds) and
//! handed to the sound device; the device then plays at its own clock and the program checks
//! every frame that picture and sound still agree (`needs_restart`), starting the sound again
//! from the playhead when they drift apart by more than two frames.
//!
//! The device side needs the system sound library and is built only with the cargo feature
//! `audio-playback` (cpal). Without it the player does nothing and says why.

use std::time::Instant;

use nvp_core::anim::Time;

use crate::app::Ui;

/// Most seconds mixed ahead at once.
pub const MAX_AHEAD: f64 = 600.0;

/// Whether playback must start the sound again: the sound playing is for another document
/// state, or the place it plays at (`expected`) and the playhead (`actual`) differ by more than
/// two frames of `frame_len` flicks.
pub fn needs_restart(same_sound: bool, expected: Time, actual: Time, frame_len: i64) -> bool {
    !same_sound || (expected.0 - actual.0).abs() > 2 * frame_len.max(1)
}

#[cfg(feature = "audio-playback")]
mod device {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

    /// What the device thread plays: interleaved stereo at `rate`, from `pos`.
    pub struct Shared {
        pub buf: Vec<f32>,
        pub rate: u32,
        pub pos: f64,
        pub playing: bool,
    }

    pub struct Device {
        pub shared: Arc<Mutex<Shared>>,
        stop: Arc<AtomicBool>,
    }

    impl Drop for Device {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
        }
    }

    impl Device {
        /// Opens the default output on its own thread (the stream lives and dies there).
        pub fn open() -> Result<Device, String> {
            let shared = Arc::new(Mutex::new(Shared {
                buf: Vec::new(),
                rate: 48_000,
                pos: 0.0,
                playing: false,
            }));
            let stop = Arc::new(AtomicBool::new(false));
            let (tx, rx) = std::sync::mpsc::channel();
            let (sh, st) = (shared.clone(), stop.clone());
            std::thread::Builder::new()
                .name("sound-out".into())
                .spawn(move || {
                    let made = (|| -> Result<cpal::Stream, String> {
                        let host = cpal::default_host();
                        let dev = host
                            .default_output_device()
                            .ok_or("no sound output device")?;
                        let cfg = dev.default_output_config().map_err(|e| e.to_string())?;
                        if cfg.sample_format() != cpal::SampleFormat::F32 {
                            return Err(
                                "the sound device does not take floating-point samples".into()
                            );
                        }
                        let channels = usize::from(cfg.channels().max(1));
                        let out_rate = f64::from(cfg.sample_rate().0);
                        let sh2 = sh.clone();
                        let stream = dev
                            .build_output_stream(
                                &cfg.config(),
                                move |data: &mut [f32], _| {
                                    let Ok(mut s) = sh2.lock() else {
                                        data.fill(0.0);
                                        return;
                                    };
                                    let step = f64::from(s.rate) / out_rate;
                                    let frames = s.buf.len() / 2;
                                    for frame in data.chunks_mut(channels) {
                                        let i = s.pos as usize;
                                        let (l, r) = if s.playing && i < frames {
                                            (s.buf[i * 2], s.buf[i * 2 + 1])
                                        } else {
                                            (0.0, 0.0)
                                        };
                                        for (c, o) in frame.iter_mut().enumerate() {
                                            *o = match c {
                                                0 => l,
                                                1 => r,
                                                _ => 0.0,
                                            };
                                        }
                                        if channels == 1 {
                                            frame[0] = 0.5 * (l + r);
                                        }
                                        if s.playing {
                                            s.pos += step;
                                        }
                                    }
                                },
                                |e| eprintln!("sound output: {e}"),
                                None,
                            )
                            .map_err(|e| e.to_string())?;
                        stream.play().map_err(|e| e.to_string())?;
                        Ok(stream)
                    })();
                    match made {
                        Ok(stream) => {
                            let _ = tx.send(Ok(()));
                            while !st.load(Ordering::Relaxed) {
                                std::thread::sleep(std::time::Duration::from_millis(50));
                            }
                            drop(stream);
                        }
                        Err(e) => {
                            let _ = tx.send(Err(e));
                        }
                    }
                })
                .map_err(|e| e.to_string())?;
            rx.recv()
                .map_err(|_| "the sound thread stopped".to_string())??;
            Ok(Device { shared, stop })
        }
    }
}

/// The sound side of playback (see the module comment).
#[derive(Default)]
pub struct Player {
    #[cfg(feature = "audio-playback")]
    device: Option<device::Device>,
    /// Why there is no sound (shown once in the status line).
    pub problem: Option<String>,
    told: bool,
    /// What plays: (sound state key, timeline place at `since`, since).
    playing: Option<(u64, Time, Instant)>,
}

impl Player {
    /// Whether this build can play sound at all.
    pub fn built_in() -> bool {
        cfg!(feature = "audio-playback")
    }

    fn stop(&mut self) {
        #[cfg(feature = "audio-playback")]
        if let Some(d) = &self.device
            && let Ok(mut s) = d.shared.lock()
        {
            s.playing = false;
        }
        self.playing = None;
    }

    /// Starts `samples` (interleaved stereo at `rate`) now, standing for the timeline from `at`.
    fn start(&mut self, key: u64, at: Time, samples: Vec<f32>, rate: u32) {
        #[cfg(feature = "audio-playback")]
        {
            if self.device.is_none() && self.problem.is_none() {
                match device::Device::open() {
                    Ok(d) => self.device = Some(d),
                    Err(e) => self.problem = Some(e),
                }
            }
            if let Some(d) = &self.device
                && let Ok(mut s) = d.shared.lock()
            {
                s.buf = samples;
                s.rate = rate;
                s.pos = 0.0;
                s.playing = true;
            }
        }
        #[cfg(not(feature = "audio-playback"))]
        {
            let _ = (samples, rate);
            if self.problem.is_none() {
                self.problem =
                    Some("this build plays no sound (built without sound playback)".into());
            }
        }
        self.playing = Some((key, at, Instant::now()));
    }
}

impl Ui {
    /// Keeps the sound in step with the playhead (called every frame after `anim_tick`).
    pub fn audio_follow(&mut self) {
        if !self.anim.playing || !self.has_document || !self.doc.anim().has_audio() {
            if self.audio_player.playing.is_some() {
                self.audio_player.stop();
            }
            return;
        }
        let a = self.doc.anim_arc();
        let key = a.generation() ^ self.epoch.rotate_left(32);
        let fps = a.setup.fps;
        let now = self.anim.time;
        if let Some((k, at, since)) = self.audio_player.playing {
            let expected = Time(at.0 + Time::from_seconds(since.elapsed().as_secs_f64()).0);
            if !needs_restart(k == key, expected, now, fps.frame_len()) {
                return;
            }
        }
        let end = a.setup.work_end;
        let seconds =
            ((end.0 - now.0) as f64 / nvp_core::anim::FLICKS as f64).clamp(0.0, MAX_AHEAD);
        let clips = crate::audioui::mix_clips(&self.doc, &mut self.audio_cache);
        let rate = nvp_video::audio::MIX_RATE;
        let mix: Vec<nvp_video::audio::MixClip<'_>> = clips
            .iter()
            .map(
                |(pcm, start, offset, length, gain)| nvp_video::audio::MixClip {
                    pcm,
                    start: *start,
                    offset: *offset,
                    length: *length,
                    gain: *gain,
                },
            )
            .collect();
        let mut buf = Vec::new();
        nvp_video::audio::mix(
            &mix,
            rate,
            now.seconds(),
            (seconds * f64::from(rate)) as usize,
            &mut buf,
        );
        self.audio_player.start(key, now, buf, rate);
        if let Some(p) = &self.audio_player.problem
            && !self.audio_player.told
        {
            self.audio_player.told = true;
            self.message = Some(format!("Sound: {p}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sound_restarts_when_it_drifts_or_changes() {
        let f = 23_520_000; // one frame at 30 fps in flicks
        assert!(!needs_restart(true, Time(0), Time(f), f));
        assert!(needs_restart(true, Time(0), Time(3 * f), f));
        assert!(needs_restart(true, Time(3 * f), Time(0), f));
        assert!(needs_restart(false, Time(0), Time(0), f));
    }
}
