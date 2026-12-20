//! Sound clips on the timeline.
//!
//! A clip holds the ORIGINAL sound file (its bytes, shared with every copy of the document and
//! with undo steps) and where it plays: from `start` on the timeline, skipping `offset` of the
//! sound, for at most `length`, at `gain_db`. Decoding, mixing and playback live outside the core
//! (`nvp-io::audio`, `nvp-video::audio`, the program): the model only keeps what a file stores.

use std::sync::Arc;

use super::time::{MAX_TIME, Time};

/// Most sound clips in one document.
pub const MAX_AUDIO_CLIPS: usize = 64;
/// Most bytes of sound files in one document.
pub const MAX_AUDIO_BYTES: usize = 1 << 30;

/// A sound file kept in the document.
#[derive(Debug)]
pub struct AudioData {
    /// The file's name (for people).
    pub name: String,
    /// Its extension (`wav`, `flac`, `ogg`, `mp3`), lower case.
    pub ext: String,
    pub bytes: Arc<[u8]>,
    /// A hash of the bytes: the key of decoded copies held by the program.
    pub key: u64,
}

impl AudioData {
    pub fn new(name: &str, ext: &str, bytes: Arc<[u8]>) -> AudioData {
        let mut key = 0xcbf2_9ce4_8422_2325u64;
        for b in bytes.iter() {
            key = (key ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3);
        }
        key ^= bytes.len() as u64;
        AudioData {
            name: clean_name(name),
            ext: ext
                .chars()
                .filter(char::is_ascii_alphanumeric)
                .take(8)
                .collect::<String>()
                .to_ascii_lowercase(),
            bytes,
            key,
        }
    }
}

impl PartialEq for AudioData {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
            && self.bytes.len() == other.bytes.len()
            && self.ext == other.ext
            && self.name == other.name
    }
}

fn clean_name(s: &str) -> String {
    let s: String = s.chars().filter(|c| !c.is_control()).take(120).collect();
    let s = s.trim().to_string();
    if s.is_empty() { "Sound".into() } else { s }
}

/// One clip of sound on the timeline.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioClip {
    /// Unique in the document.
    pub id: u32,
    pub name: String,
    pub data: Arc<AudioData>,
    /// Where the clip starts on the timeline.
    pub start: Time,
    /// How much of the sound's start is skipped.
    pub offset: Time,
    /// Longest it plays (`None` = to the end of the sound).
    pub length: Option<Time>,
    /// Loudness change in decibels (-96 = silent .. +24).
    pub gain_db: f32,
    pub muted: bool,
}

impl AudioClip {
    pub fn new(id: u32, data: Arc<AudioData>) -> AudioClip {
        AudioClip {
            id,
            name: data.name.clone(),
            data,
            start: Time::ZERO,
            offset: Time::ZERO,
            length: None,
            gain_db: 0.0,
            muted: false,
        }
    }

    /// The clip made safe: times in range, a finite gain, a clean name.
    pub fn cleaned(mut self) -> AudioClip {
        self.name = clean_name(&self.name);
        self.start = Time(self.start.0.clamp(-MAX_TIME, MAX_TIME));
        self.offset = Time(self.offset.0.clamp(0, MAX_TIME));
        self.length = self.length.map(|l| Time(l.0.clamp(0, MAX_TIME)));
        self.gain_db = if self.gain_db.is_finite() {
            self.gain_db.clamp(-96.0, 24.0)
        } else {
            0.0
        };
        self
    }

    /// The linear gain (0 when muted).
    pub fn gain(&self) -> f32 {
        if self.muted || self.gain_db <= -96.0 {
            0.0
        } else {
            10f32.powf(self.gain_db / 20.0)
        }
    }
}

impl super::AnimData {
    /// The sound clips, in the order they were added.
    pub fn audio(&self) -> &[AudioClip] {
        &self.audio
    }

    pub fn has_audio(&self) -> bool {
        !self.audio.is_empty()
    }

    pub fn audio_clip(&self, id: u32) -> Option<&AudioClip> {
        self.audio.iter().find(|c| c.id == id)
    }

    /// Adds a clip (its id is chosen here and returned). Refused past the caps.
    pub fn add_audio(&mut self, clip: AudioClip) -> Result<u32, String> {
        if self.audio.len() >= MAX_AUDIO_CLIPS {
            return Err(format!(
                "a document can hold at most {MAX_AUDIO_CLIPS} sound clips"
            ));
        }
        let bytes: usize = self.audio.iter().map(|c| c.data.bytes.len()).sum();
        if bytes + clip.data.bytes.len() > MAX_AUDIO_BYTES {
            return Err("the sound files of a document can be at most 1 GB together".into());
        }
        let id = self.audio.iter().map(|c| c.id).max().unwrap_or(0) + 1;
        let mut clip = clip.cleaned();
        clip.id = id;
        self.audio.push(clip);
        self.touch();
        Ok(id)
    }

    /// Replaces the clip with the same id.
    pub fn set_audio_clip(&mut self, clip: AudioClip) -> bool {
        let clip = clip.cleaned();
        let Some(c) = self.audio.iter_mut().find(|c| c.id == clip.id) else {
            return false;
        };
        *c = clip;
        self.touch();
        true
    }

    pub fn remove_audio(&mut self, id: u32) -> Option<AudioClip> {
        let i = self.audio.iter().position(|c| c.id == id)?;
        let c = self.audio.remove(i);
        self.touch();
        Some(c)
    }

    /// Installs clips read from a file (ids kept when unique, caps applied).
    pub fn load_audio(&mut self, clips: Vec<AudioClip>) {
        let mut bytes = 0usize;
        for c in clips.into_iter().take(MAX_AUDIO_CLIPS) {
            if self.audio.iter().any(|o| o.id == c.id)
                || bytes + c.data.bytes.len() > MAX_AUDIO_BYTES
            {
                continue;
            }
            bytes += c.data.bytes.len();
            self.audio.push(c.cleaned());
        }
        self.touch();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anim::AnimData;

    #[test]
    fn clips_are_added_cleaned_changed_and_removed_with_new_generations() {
        let data = Arc::new(AudioData::new(
            "beat\n.wav",
            "WAV",
            Arc::from(vec![1u8, 2, 3]),
        ));
        assert_eq!((data.name.as_str(), data.ext.as_str()), ("beat.wav", "wav"));
        let mut a = AnimData::default();
        let g0 = a.generation();
        let mut c = AudioClip::new(0, data.clone());
        c.gain_db = f32::NAN;
        c.offset = Time(-5);
        let id = a.add_audio(c).unwrap();
        assert_ne!(a.generation(), g0);
        let got = a.audio_clip(id).unwrap();
        assert_eq!((got.gain_db, got.offset), (0.0, Time::ZERO));
        let mut moved = got.clone();
        moved.start = Time(1000);
        assert!(a.set_audio_clip(moved));
        assert_eq!(a.audio_clip(id).unwrap().start, Time(1000));
        let before = a.clone();
        assert!(a.remove_audio(id).is_some());
        assert_ne!(before, a);
        for _ in 0..MAX_AUDIO_CLIPS {
            a.add_audio(AudioClip::new(0, data.clone())).unwrap();
        }
        assert!(a.add_audio(AudioClip::new(0, data)).is_err());
        let mut m = AudioClip::new(
            1,
            Arc::new(AudioData::new("x", "wav", Arc::from(vec![0u8]))),
        );
        m.muted = true;
        assert_eq!(m.gain(), 0.0);
    }
}
