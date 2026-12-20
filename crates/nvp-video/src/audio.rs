//! Mixing the sound clips of a timeline into one stereo stream (export, playback, waveforms).
//!
//! A clip plays its decoded sound from `offset` seconds on, starting at `start` seconds of the
//! timeline, for at most `length` seconds, at `gain`. The clips are resampled to the mix rate by
//! Catmull-Rom (cubic) interpolation, added, and the sum is clipped to -1..1. The result is a
//! pure function of its inputs, so a playback buffer and an export of the same range hold the
//! same samples.

use nvp_io::audio::Pcm;

/// The rate sound is mixed at for export and playback.
pub const MIX_RATE: u32 = 48_000;

/// One clip of sound on the timeline.
#[derive(Clone, Copy, Debug)]
pub struct MixClip<'a> {
    pub pcm: &'a Pcm,
    /// Where the clip starts on the timeline (seconds).
    pub start: f64,
    /// Seconds of the sound skipped at its start.
    pub offset: f64,
    /// Longest the clip plays (seconds); `None` = to the end of the sound.
    pub length: Option<f64>,
    /// Linear gain (1 = as recorded).
    pub gain: f32,
}

#[inline]
fn cubic(p0: f32, p1: f32, p2: f32, p3: f32, t: f32) -> f32 {
    let a = -0.5 * p0 + 1.5 * p1 - 1.5 * p2 + 0.5 * p3;
    let b = p0 - 2.5 * p1 + 2.0 * p2 - 0.5 * p3;
    let c = -0.5 * p0 + 0.5 * p2;
    ((a * t + b) * t + c) * t + p1
}

/// Mixes `frames` stereo frames at `rate`, starting at `from` seconds of the timeline, into
/// `out` (cleared first, interleaved left/right).
pub fn mix(clips: &[MixClip<'_>], rate: u32, from: f64, frames: usize, out: &mut Vec<f32>) {
    out.clear();
    out.resize(frames * 2, 0.0);
    if rate == 0 || !from.is_finite() {
        return;
    }
    let rate_f = f64::from(rate);
    for c in clips {
        let src_rate = f64::from(c.pcm.rate);
        let n = c.pcm.frames();
        if n == 0
            || src_rate <= 0.0
            || !c.start.is_finite()
            || !c.offset.is_finite()
            || c.gain == 0.0
            || !c.gain.is_finite()
        {
            continue;
        }
        let offset = c.offset.max(0.0);
        let avail = (n as f64 / src_rate - offset).max(0.0);
        let len = c
            .length
            .filter(|l| l.is_finite())
            .map_or(avail, |l| l.clamp(0.0, avail));
        // Output frames this clip covers.
        let a = ((c.start - from) * rate_f).ceil().max(0.0);
        let b = ((c.start + len - from) * rate_f).ceil().min(frames as f64);
        if b <= a {
            continue;
        }
        let same_rate = c.pcm.rate == rate;
        let from_samples = (from * rate_f).round();
        for i in a as usize..b as usize {
            // From the sample number on the timeline, so a range mixed in pieces lands on the
            // same samples as the whole range.
            let t_tl = (from_samples + i as f64) / rate_f;
            let pos = (t_tl - c.start + offset) * src_rate;
            let (l, r) = if same_rate {
                let k = pos.round() as usize;
                (c.pcm.at(k, 0), c.pcm.at(k, 1))
            } else {
                let k = pos.floor();
                let t = (pos - k) as f32;
                let k = k as i64;
                let s = |j: i64, ch: usize| {
                    if j < 0 || j as usize >= n {
                        0.0
                    } else {
                        c.pcm.at(j as usize, ch)
                    }
                };
                (
                    cubic(s(k - 1, 0), s(k, 0), s(k + 1, 0), s(k + 2, 0), t),
                    cubic(s(k - 1, 1), s(k, 1), s(k + 1, 1), s(k + 2, 1), t),
                )
            };
            out[i * 2] += l * c.gain;
            out[i * 2 + 1] += r * c.gain;
        }
    }
    for s in out.iter_mut() {
        *s = s.clamp(-1.0, 1.0);
    }
}

/// `mix` for a whole range, as 16-bit samples (what the containers store).
pub fn mix_i16(clips: &[MixClip<'_>], rate: u32, from: f64, frames: usize) -> Vec<i16> {
    let mut f = Vec::new();
    mix(clips, rate, from, frames, &mut f);
    f.into_iter().map(nvp_io::audio::to_i16).collect()
}

/// Decibels to a linear gain (-inf.. +24 dB).
pub fn db_to_gain(db: f32) -> f32 {
    if !db.is_finite() || db <= -96.0 {
        0.0
    } else {
        10f32.powf(db.min(24.0) / 20.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rate: u32, secs: f64, ch: u16) -> Pcm {
        let n = (f64::from(rate) * secs) as usize;
        let mut samples = Vec::new();
        for i in 0..n {
            let v =
                ((i as f64) * 220.0 * std::f64::consts::TAU / f64::from(rate)).sin() as f32 * 0.5;
            for _ in 0..ch {
                samples.push(v);
            }
        }
        Pcm {
            rate,
            channels: ch,
            samples,
        }
    }

    #[test]
    fn a_clip_lands_where_it_starts_and_ends_where_it_stops() {
        let p = tone(48_000, 1.0, 1);
        let c = MixClip {
            pcm: &p,
            start: 0.5,
            offset: 0.0,
            length: Some(0.25),
            gain: 1.0,
        };
        let mut out = Vec::new();
        mix(&[c], 48_000, 0.0, 48_000, &mut out);
        assert!(out[..24_000 * 2].iter().all(|v| *v == 0.0));
        assert!(out[24_000 * 2..36_000 * 2].iter().any(|v| v.abs() > 0.4));
        assert!(out[36_000 * 2..].iter().all(|v| *v == 0.0));
        // Mono plays on both sides.
        assert_eq!(out[24_100 * 2], out[24_100 * 2 + 1]);
    }

    #[test]
    fn resampling_keeps_a_tone_and_mixing_is_the_same_in_pieces() {
        let p = tone(44_100, 0.5, 2);
        let c = MixClip {
            pcm: &p,
            start: 0.0,
            offset: 0.1,
            length: None,
            gain: 0.5,
        };
        let mut whole = Vec::new();
        mix(&[c], 48_000, 0.0, 12_000, &mut whole);
        let peak = whole.iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!((peak - 0.25).abs() < 0.01, "{peak}");
        let mut a = Vec::new();
        let mut b = Vec::new();
        mix(&[c], 48_000, 0.0, 6_000, &mut a);
        mix(&[c], 48_000, 6_000.0 / 48_000.0, 6_000, &mut b);
        a.extend(b);
        assert_eq!(a, whole, "a range mixed in two pieces equals the whole");
    }

    #[test]
    fn hostile_clip_values_mix_nothing_and_loud_sums_are_clipped() {
        let p = tone(48_000, 0.1, 1);
        let bad = [
            MixClip {
                pcm: &p,
                start: f64::NAN,
                offset: 0.0,
                length: None,
                gain: 1.0,
            },
            MixClip {
                pcm: &p,
                start: 0.0,
                offset: f64::INFINITY,
                length: None,
                gain: 1.0,
            },
            MixClip {
                pcm: &p,
                start: 0.0,
                offset: 0.0,
                length: None,
                gain: f32::NAN,
            },
            MixClip {
                pcm: &p,
                start: 1e300,
                offset: 0.0,
                length: None,
                gain: 1.0,
            },
        ];
        let mut out = Vec::new();
        mix(&bad, 48_000, 0.0, 4800, &mut out);
        assert!(out.iter().all(|v| *v == 0.0));
        let loud = [MixClip {
            pcm: &p,
            start: 0.0,
            offset: 0.0,
            length: None,
            gain: 8.0,
        }; 3];
        mix(&loud, 48_000, 0.0, 4800, &mut out);
        assert!(out.iter().all(|v| v.abs() <= 1.0) && out.contains(&1.0));
        assert_eq!(db_to_gain(0.0), 1.0);
        assert_eq!(db_to_gain(-200.0), 0.0);
    }
}
