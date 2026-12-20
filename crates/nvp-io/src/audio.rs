//! Sound files for the timeline: WAV (own reader), FLAC, Ogg Vorbis and MP3 (pure-Rust crates).
//!
//! Every reader gives [`Pcm`]: interleaved 32-bit float samples in -1..1, one or two channels
//! (files with more channels are mixed down to stereo), at the file's own sample rate. Mixing to
//! the export rate is done later (`nvp-video::audio`).
//!
//! The kind is found from the first bytes, never from the extension. Hostile files: the file
//! size, the decoded length (`MAX_SECONDS` at the file's rate), the channel count and the rate
//! are capped before anything big is made, every WAV chunk size is checked against the file,
//! and the crate decoders run under `catch_unwind` so a panic in one of them is an ordinary
//! error.

use crate::IoError;

/// Largest sound file read.
pub const MAX_FILE: u64 = 1 << 30;
/// Longest sound kept (an hour).
pub const MAX_SECONDS: u64 = 60 * 60;
/// Most channels a file may have (more are refused; up to this many are mixed to stereo).
pub const MAX_CHANNELS: u16 = 8;
/// Sample rates accepted.
pub const MIN_RATE: u32 = 4_000;
pub const MAX_RATE: u32 = 384_000;

/// Decoded sound: interleaved samples (-1..1), `channels` 1 or 2.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pcm {
    pub rate: u32,
    pub channels: u16,
    pub samples: Vec<f32>,
}

impl Pcm {
    /// Frames (one sample per channel).
    pub fn frames(&self) -> usize {
        self.samples.len() / usize::from(self.channels.max(1))
    }

    /// Length in seconds.
    pub fn seconds(&self) -> f64 {
        if self.rate == 0 {
            0.0
        } else {
            self.frames() as f64 / f64::from(self.rate)
        }
    }

    /// The sample of channel `c` (0 or 1) at frame `i` (0 outside; mono for both channels).
    #[inline]
    pub fn at(&self, i: usize, c: usize) -> f32 {
        let ch = usize::from(self.channels.max(1));
        self.samples
            .get(i * ch + c.min(ch - 1))
            .copied()
            .unwrap_or(0.0)
    }

    /// Lowest and highest sample of each of `buckets` equal parts (both channels together), for
    /// drawing a waveform.
    pub fn peaks(&self, buckets: usize) -> Vec<(f32, f32)> {
        let n = self.frames();
        if buckets == 0 || n == 0 {
            return Vec::new();
        }
        let ch = usize::from(self.channels.max(1));
        (0..buckets)
            .map(|b| {
                let a = b * n / buckets;
                let e = ((b + 1) * n / buckets).max(a + 1).min(n);
                let mut lo = 0f32;
                let mut hi = 0f32;
                for s in &self.samples[a * ch..e * ch] {
                    lo = lo.min(*s);
                    hi = hi.max(*s);
                }
                (lo, hi)
            })
            .collect()
    }
}

/// The kind of sound file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioKind {
    Wav,
    Flac,
    Vorbis,
    Mp3,
}

impl AudioKind {
    pub fn label(self) -> &'static str {
        match self {
            AudioKind::Wav => "WAV",
            AudioKind::Flac => "FLAC",
            AudioKind::Vorbis => "Ogg Vorbis",
            AudioKind::Mp3 => "MP3",
        }
    }

    /// The usual file extension.
    pub fn extension(self) -> &'static str {
        match self {
            AudioKind::Wav => "wav",
            AudioKind::Flac => "flac",
            AudioKind::Vorbis => "ogg",
            AudioKind::Mp3 => "mp3",
        }
    }
}

/// File extensions offered in file dialogs.
pub const AUDIO_EXTENSIONS: &[&str] = &["wav", "flac", "ogg", "oga", "mp3"];

/// The kind of sound file `bytes` start with.
pub fn sniff(bytes: &[u8]) -> Option<AudioKind> {
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WAVE" {
        return Some(AudioKind::Wav);
    }
    if bytes.starts_with(b"fLaC") {
        return Some(AudioKind::Flac);
    }
    if bytes.starts_with(b"OggS") {
        return Some(AudioKind::Vorbis);
    }
    if bytes.starts_with(b"ID3") {
        return Some(AudioKind::Mp3);
    }
    // An MPEG audio frame header: 11 sync bits, layer III.
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] & 0xE0 == 0xE0 && bytes[1] & 0x06 == 0x02 {
        return Some(AudioKind::Mp3);
    }
    None
}

fn bad(msg: impl Into<String>) -> IoError {
    IoError::Corrupt(msg.into())
}

/// Reads a sound file.
pub fn read(path: &std::path::Path) -> Result<Pcm, IoError> {
    let len = std::fs::metadata(path)?.len();
    if len > MAX_FILE {
        return Err(bad("the sound file is larger than 1 GB"));
    }
    decode(&std::fs::read(path)?)
}

/// Decodes a sound file held in memory.
pub fn decode(bytes: &[u8]) -> Result<Pcm, IoError> {
    if bytes.len() as u64 > MAX_FILE {
        return Err(bad("the sound file is larger than 1 GB"));
    }
    let kind = sniff(bytes)
        .ok_or_else(|| bad("not a sound file this program reads (WAV, FLAC, Ogg Vorbis or MP3)"))?;
    let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match kind {
        AudioKind::Wav => wav(bytes),
        AudioKind::Flac => flac(bytes),
        AudioKind::Vorbis => vorbis(bytes),
        AudioKind::Mp3 => mp3(bytes),
    }));
    let pcm =
        run.map_err(|_| bad(format!("the {} decoder failed on this file", kind.label())))??;
    if pcm.samples.is_empty() {
        return Err(bad(format!("the {} file holds no sound", kind.label())));
    }
    Ok(pcm)
}

fn check_format(rate: u32, channels: u16) -> Result<(), IoError> {
    if !(MIN_RATE..=MAX_RATE).contains(&rate) {
        return Err(bad(format!("sample rate {rate} Hz is out of range")));
    }
    if channels == 0 || channels > MAX_CHANNELS {
        return Err(bad(format!(
            "{channels} channels are not supported (1 to {MAX_CHANNELS})"
        )));
    }
    Ok(())
}

fn max_frames(rate: u32) -> u64 {
    u64::from(rate) * MAX_SECONDS
}

/// Collects interleaved samples with `channels` channels into stereo or mono.
struct Collector {
    channels: usize,
    out_ch: usize,
    limit: usize,
    frame: Vec<f32>,
    pos: usize,
    out: Vec<f32>,
    full: bool,
}

impl Collector {
    fn new(channels: u16, rate: u32, hint_frames: u64) -> Self {
        let channels = usize::from(channels);
        let out_ch = channels.min(2);
        let limit = max_frames(rate) as usize;
        let reserve = (hint_frames.min(limit as u64) as usize).saturating_mul(out_ch);
        Self {
            channels,
            out_ch,
            limit,
            frame: vec![0.0; channels],
            pos: 0,
            out: Vec::with_capacity(reserve.min(1 << 27)),
            full: false,
        }
    }

    #[inline]
    fn push(&mut self, v: f32) {
        if self.full {
            return;
        }
        self.frame[self.pos] = if v.is_finite() {
            v.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        self.pos += 1;
        if self.pos == self.channels {
            self.pos = 0;
            match self.channels {
                1 => self.out.push(self.frame[0]),
                2 => self.out.extend_from_slice(&self.frame[..2]),
                n => {
                    // Odd channels go left, even right (front pairs come first in every layout).
                    let (mut l, mut r) = (0.0, 0.0);
                    for (i, s) in self.frame.iter().enumerate() {
                        if i % 2 == 0 {
                            l += s;
                        } else {
                            r += s;
                        }
                    }
                    let k = 2.0 / n as f32;
                    self.out.push((l * k).clamp(-1.0, 1.0));
                    self.out.push((r * k).clamp(-1.0, 1.0));
                }
            }
            if self.out.len() / self.out_ch >= self.limit {
                self.full = true;
            }
        }
    }

    fn finish(self, rate: u32) -> Pcm {
        Pcm {
            rate,
            channels: self.out_ch as u16,
            samples: self.out,
        }
    }
}

fn le16(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn le32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// WAV: PCM 8/16/24/32-bit integers or 32/64-bit floats, plain or "extensible" format chunk.
fn wav(b: &[u8]) -> Result<Pcm, IoError> {
    if b.len() < 12 {
        return Err(bad("the WAV file is cut short"));
    }
    let mut at = 12usize;
    let mut fmt: Option<(u16, u16, u32, u16, u16)> = None;
    let mut data: Option<&[u8]> = None;
    let mut chunks = 0;
    while at + 8 <= b.len() {
        chunks += 1;
        if chunks > 10_000 {
            return Err(bad("the WAV file has too many chunks"));
        }
        let id = &b[at..at + 4];
        let size = le32(b, at + 4) as usize;
        let body_start = at + 8;
        // A data chunk may claim more than the file holds (streams written without a final
        // size): take what is there. Other chunks must fit.
        let body_end = body_start.saturating_add(size);
        if id == b"data" {
            data = Some(&b[body_start..body_end.min(b.len())]);
            if fmt.is_some() {
                break;
            }
        } else if body_end > b.len() {
            return Err(bad("a WAV chunk runs past the end of the file"));
        } else if id == b"fmt " {
            if size < 16 {
                return Err(bad("the WAV format chunk is too short"));
            }
            let mut tag = le16(b, body_start);
            let channels = le16(b, body_start + 2);
            let rate = le32(b, body_start + 4);
            let align = le16(b, body_start + 12);
            let bits = le16(b, body_start + 14);
            if tag == 0xFFFE {
                if size < 40 {
                    return Err(bad("the WAV extensible format chunk is too short"));
                }
                // The sub-format GUID starts with the plain format tag.
                tag = le16(b, body_start + 24);
            }
            fmt = Some((tag, channels, rate, align, bits));
        }
        // Chunks are padded to an even size.
        at = body_end.saturating_add(size & 1);
    }
    let (tag, channels, rate, align, bits) =
        fmt.ok_or_else(|| bad("the WAV file has no format chunk"))?;
    let data = data.ok_or_else(|| bad("the WAV file has no sound data"))?;
    check_format(rate, channels)?;
    let bytes_per = match (tag, bits) {
        (1, 8) => 1,
        (1, 16) => 2,
        (1, 24) => 3,
        (1, 32) | (3, 32) => 4,
        (3, 64) => 8,
        _ => {
            return Err(bad(format!(
                "WAV format {tag} with {bits} bits is not supported (PCM 8/16/24/32 bit or float 32/64 bit)"
            )));
        }
    };
    let frame_bytes = bytes_per * usize::from(channels);
    if usize::from(align) != frame_bytes {
        return Err(bad("the WAV block size does not match its format"));
    }
    let frames = data.len() / frame_bytes;
    let mut c = Collector::new(channels, rate, frames as u64);
    for s in data[..frames * frame_bytes].chunks_exact(bytes_per) {
        let v = match (tag, bytes_per) {
            (1, 1) => (f32::from(s[0]) - 128.0) / 128.0,
            (1, 2) => f32::from(i16::from_le_bytes([s[0], s[1]])) / 32768.0,
            (1, 3) => (i32::from_le_bytes([0, s[0], s[1], s[2]]) >> 8) as f32 / 8_388_608.0,
            (1, 4) => i32::from_le_bytes([s[0], s[1], s[2], s[3]]) as f32 / 2_147_483_648.0,
            (3, 4) => f32::from_le_bytes([s[0], s[1], s[2], s[3]]),
            _ => f64::from_le_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]]) as f32,
        };
        c.push(v);
        if c.full {
            break;
        }
    }
    Ok(c.finish(rate))
}

fn flac(b: &[u8]) -> Result<Pcm, IoError> {
    let mut r = claxon::FlacReader::new(std::io::Cursor::new(b))
        .map_err(|e| bad(format!("cannot read the FLAC file: {e}")))?;
    let info = r.streaminfo();
    let channels = u16::try_from(info.channels).unwrap_or(0);
    check_format(info.sample_rate, channels)?;
    if !(4..=32).contains(&info.bits_per_sample) {
        return Err(bad("the FLAC sample size is out of range"));
    }
    let scale = 1.0 / (1u64 << (info.bits_per_sample - 1)) as f32;
    let mut c = Collector::new(channels, info.sample_rate, info.samples.unwrap_or(0));
    for s in r.samples() {
        let s = s.map_err(|e| bad(format!("the FLAC file is damaged: {e}")))?;
        c.push(s as f32 * scale);
        if c.full {
            break;
        }
    }
    Ok(c.finish(info.sample_rate))
}

fn vorbis(b: &[u8]) -> Result<Pcm, IoError> {
    let mut r = lewton::inside_ogg::OggStreamReader::new(std::io::Cursor::new(b))
        .map_err(|e| bad(format!("cannot read the Ogg Vorbis file: {e}")))?;
    let rate = r.ident_hdr.audio_sample_rate;
    let channels = u16::from(r.ident_hdr.audio_channels);
    check_format(rate, channels)?;
    let mut c = Collector::new(channels, rate, 0);
    while let Some(packet) = r
        .read_dec_packet_itl()
        .map_err(|e| bad(format!("the Ogg Vorbis file is damaged: {e}")))?
    {
        for s in packet {
            c.push(f32::from(s) / 32768.0);
        }
        if c.full {
            break;
        }
    }
    Ok(c.finish(rate))
}

fn mp3(b: &[u8]) -> Result<Pcm, IoError> {
    let mut r: nanomp3::SliceReader<'_, f32> = nanomp3::SliceReader::new(b);
    let ch = r
        .channels()
        .map(|c| u16::from(c.num()))
        .ok_or_else(|| bad("no MP3 frames were found in the file"))?;
    let rate = r.sample_rate();
    check_format(rate, ch)?;
    let mut c = Collector::new(ch, rate, 0);
    // A stream that changes format half-way ends there (what came before is kept).
    while let Ok(Some(frame)) = r.read_frame() {
        for s in frame {
            c.push(*s);
        }
        if c.full {
            break;
        }
    }
    if c.out.is_empty() {
        return Err(bad("no MP3 frames were found in the file"));
    }
    Ok(c.finish(rate))
}

/// Writes 16-bit PCM WAV bytes (stereo or mono) for `samples` at `rate`.
pub fn encode_wav16(samples: &[f32], channels: u16, rate: u32) -> Vec<u8> {
    let data_len = samples.len() * 2;
    let mut v = Vec::with_capacity(44 + data_len);
    v.extend_from_slice(b"RIFF");
    v.extend_from_slice(&((36 + data_len) as u32).to_le_bytes());
    v.extend_from_slice(b"WAVEfmt ");
    v.extend_from_slice(&16u32.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&channels.to_le_bytes());
    v.extend_from_slice(&rate.to_le_bytes());
    v.extend_from_slice(&(rate * u32::from(channels) * 2).to_le_bytes());
    v.extend_from_slice(&(channels * 2).to_le_bytes());
    v.extend_from_slice(&16u16.to_le_bytes());
    v.extend_from_slice(b"data");
    v.extend_from_slice(&(data_len as u32).to_le_bytes());
    for s in samples {
        v.extend_from_slice(&to_i16(*s).to_le_bytes());
    }
    v
}

/// A float sample as 16-bit PCM (rounded, clipped).
#[inline]
pub fn to_i16(s: f32) -> i16 {
    (s.clamp(-1.0, 1.0) * 32767.0).round() as i16
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(rate: u32, ch: u16, secs: f32) -> Vec<f32> {
        let n = (rate as f32 * secs) as usize;
        let mut v = Vec::new();
        for i in 0..n {
            let s = (i as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin() * 0.5;
            for c in 0..ch {
                v.push(if c == 0 { s } else { -s });
            }
        }
        v
    }

    #[test]
    fn a_wav_written_here_reads_back_within_one_step() {
        let s = sine(48_000, 2, 0.25);
        let bytes = encode_wav16(&s, 2, 48_000);
        assert_eq!(sniff(&bytes), Some(AudioKind::Wav));
        let p = decode(&bytes).unwrap();
        assert_eq!((p.rate, p.channels, p.samples.len()), (48_000, 2, s.len()));
        for (a, b) in p.samples.iter().zip(&s) {
            assert!((a - b).abs() < 1.0 / 16000.0);
        }
        let pk = p.peaks(10);
        assert_eq!(pk.len(), 10);
        assert!(pk.iter().all(|(lo, hi)| *lo < -0.45 && *hi > 0.45));
    }

    fn wav_with(tag: u16, ch: u16, bits: u16, data: &[u8]) -> Vec<u8> {
        let mut v = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
        v.extend_from_slice(&16u32.to_le_bytes());
        v.extend_from_slice(&tag.to_le_bytes());
        v.extend_from_slice(&ch.to_le_bytes());
        v.extend_from_slice(&44_100u32.to_le_bytes());
        v.extend_from_slice(&0u32.to_le_bytes());
        v.extend_from_slice(&(ch * bits / 8).to_le_bytes());
        v.extend_from_slice(&bits.to_le_bytes());
        v.extend_from_slice(b"data");
        v.extend_from_slice(&(data.len() as u32).to_le_bytes());
        v.extend_from_slice(data);
        v
    }

    #[test]
    fn wav_sample_formats_and_channel_mixdown() {
        // 24-bit: full scale negative.
        let p = decode(&wav_with(1, 1, 24, &[0, 0, 0x80])).unwrap();
        assert_eq!(p.samples, vec![-1.0]);
        // Float 32, four channels -> stereo.
        let mut d = Vec::new();
        for v in [0.5f32, 0.25, 0.5, 0.25] {
            d.extend_from_slice(&v.to_le_bytes());
        }
        let p = decode(&wav_with(3, 4, 32, &d)).unwrap();
        assert_eq!(p.channels, 2);
        assert_eq!(p.samples, vec![0.5, 0.25]);
        // 8 bit unsigned.
        let p = decode(&wav_with(1, 1, 8, &[128, 255])).unwrap();
        assert_eq!(p.samples[0], 0.0);
    }

    #[test]
    fn hostile_sound_files_are_errors_never_panics() {
        let good = encode_wav16(&sine(8_000, 1, 0.1), 1, 8_000);
        // Truncations and bit flips of a WAV.
        for cut in 0..good.len().min(60) {
            let _ = decode(&good[..cut]);
        }
        let mut seed = 0x1234_5678u32;
        for _ in 0..400 {
            let mut b = good.clone();
            for _ in 0..4 {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let i = (seed >> 8) as usize % b.len();
                b[i] ^= (seed >> 24) as u8 | 1;
            }
            let _ = decode(&b);
        }
        // Absurd format fields.
        assert!(decode(&wav_with(1, 0, 16, &[0; 8])).is_err());
        assert!(decode(&wav_with(1, 200, 16, &[0; 8])).is_err());
        assert!(decode(&wav_with(7, 1, 16, &[0; 8])).is_err());
        assert!(decode(&wav_with(1, 1, 12, &[0; 8])).is_err());
        // Garbage behind every magic number.
        for magic in [
            &b"fLaC"[..],
            b"OggS",
            b"ID3\x03\0\0\0\0\0\x10",
            b"\xFF\xFB\x90\x00",
        ] {
            let mut b = magic.to_vec();
            for i in 0..4000u32 {
                b.push((i.wrapping_mul(2_654_435_761) >> 13) as u8);
            }
            let _ = decode(&b);
            for cut in [0, 4, 10, 40, 400] {
                let _ = decode(&b[..cut.min(b.len())]);
            }
        }
        assert!(decode(b"not sound").is_err());
    }
}
