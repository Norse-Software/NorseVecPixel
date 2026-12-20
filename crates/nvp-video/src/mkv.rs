//! Matroska / WebM muxer for one AV1 video track and an optional 16-bit PCM sound track (pure
//! Rust). Writes `<file>.part`, renames when done. Adapted from the video crate of a sibling
//! program by the same author (MIT); alpha (BlockAdditions) and the sound track are new here.
//!
//! Alpha: like VP8/VP9 alpha in WebM, the alpha picture is a second encoded stream carried as
//! BlockAdditional 1 of each video block (BlockGroup), with `AlphaMode` 1 on the track.
//! Sound: `A_PCM/INT/LIT` (Matroska only; WebM allows only Opus and Vorbis), written in 100 ms
//! blocks interleaved by time with the video blocks of each cluster.
//!
//! Layout: EBML header, Segment (size patched at the end) with SeekHead (Info, Tracks, Cues; the Cues position is patched), Info
//! (duration known in advance), Tracks (`V_AV1` with the `av1C` record as CodecPrivate, BT.709 limited range), Clusters (one per key
//! frame, at most 30 s; SimpleBlocks with millisecond timecodes) and Cues (one per cluster) so players can seek.
//! Temporal delimiter OBUs are dropped from the blocks as the AV1-in-Matroska mapping asks.

use crate::error::{VideoError, VideoResult, io_err};
use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocType {
    WebM,
    Matroska,
}

#[derive(Clone, Debug)]
pub struct MkvSpec {
    pub doc: DocType,
    pub codec_id: &'static str,
    pub codec_private: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub fps_num: u32,
    pub fps_den: u32,
    pub frames: u64,
    /// Video blocks carry an alpha picture (BlockAdditional 1).
    pub alpha: bool,
    /// 16-bit PCM sound to interleave: (rate, channels, samples). Matroska only.
    pub audio: Option<(u32, u16, std::sync::Arc<Vec<i16>>)>,
}

fn vint_size(n: u64) -> Vec<u8> {
    for len in 1..=8u32 {
        let max = (1u64 << (7 * len)) - 2;
        if n <= max {
            let mut v = Vec::with_capacity(len as usize);
            let marked = n | (1u64 << (7 * len));
            for i in (0..len).rev() {
                v.push((marked >> (8 * i)) as u8);
            }
            return v;
        }
    }
    vec![0x01, 0, 0, 0, 0, 0, 0, 0]
}

fn id_bytes(id: u32) -> Vec<u8> {
    let b = id.to_be_bytes();
    let skip = b.iter().position(|x| *x != 0).unwrap_or(3);
    b[skip..].to_vec()
}

fn el(id: u32, payload: &[u8]) -> Vec<u8> {
    let mut v = id_bytes(id);
    v.extend(vint_size(payload.len() as u64));
    v.extend_from_slice(payload);
    v
}

fn uint(id: u32, x: u64) -> Vec<u8> {
    let b = x.to_be_bytes();
    let skip = b.iter().position(|v| *v != 0).unwrap_or(7);
    el(id, &b[skip..])
}

/// A uint stored in exactly 8 bytes (to be patched later).
fn uint8(id: u32, x: u64) -> Vec<u8> {
    el(id, &x.to_be_bytes())
}

fn float(id: u32, x: f64) -> Vec<u8> {
    el(id, &x.to_be_bytes())
}

fn string(id: u32, s: &str) -> Vec<u8> {
    el(id, s.as_bytes())
}

/// Drops leading temporal delimiter OBUs (type 2).
fn strip_td(mut d: &[u8]) -> &[u8] {
    while d.len() >= 2 && (d[0] >> 3) & 0x0f == 2 && d[0] & 0x02 != 0 {
        let ext = usize::from(d[0] & 0x04 != 0);
        // leb128 size
        let mut size = 0usize;
        let mut i = 1 + ext;
        let mut shift = 0;
        loop {
            let Some(b) = d.get(i) else { return d };
            size |= usize::from(b & 0x7f) << shift;
            i += 1;
            shift += 7;
            if b & 0x80 == 0 || shift > 56 {
                break;
            }
        }
        if i + size > d.len() {
            return d;
        }
        d = &d[i + size..];
    }
    d
}

const SEGMENT: u32 = 0x1853_8067;
const CLUSTER: u32 = 0x1F43_B675;

/// An element and its time in ms.
type Timed = (u64, Vec<u8>);

pub struct MkvMuxer {
    final_path: PathBuf,
    tmp_path: PathBuf,
    out: BufWriter<File>,
    /// File offset of the Segment's data (positions in SeekHead and Cues are relative to it).
    seg_data: u64,
    /// Offset of the 8-byte Cues position value in the SeekHead.
    cues_pos_at: u64,
    pos: u64,
    spec: MkvSpec,
    frame: u64,
    /// The open cluster: its time and its video blocks (time in ms, element bytes).
    cluster: Option<(u64, Vec<Timed>)>,
    cues: Vec<(u64, u64)>,
    /// Sound frames already written.
    audio_done: u64,
}

impl MkvMuxer {
    pub fn create(path: &Path, spec: MkvSpec) -> VideoResult<MkvMuxer> {
        if spec.fps_num == 0 || spec.fps_den == 0 {
            return Err(VideoError::Invalid("muxer needs a frame rate".into()));
        }
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir).map_err(io_err(dir))?;
        }
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(".part");
        let tmp_path = PathBuf::from(tmp);
        let file = File::create(&tmp_path).map_err(io_err(&tmp_path))?;
        let mut out = BufWriter::with_capacity(1 << 20, file);
        let doc = if spec.doc == DocType::WebM {
            "webm"
        } else {
            "matroska"
        };
        let mut ebml = Vec::new();
        ebml.extend(uint(0x4286, 1));
        ebml.extend(uint(0x42F7, 1));
        ebml.extend(uint(0x42F2, 4));
        ebml.extend(uint(0x42F3, 8));
        ebml.extend(string(0x4282, doc));
        ebml.extend(uint(0x4287, 4));
        ebml.extend(uint(0x4285, 2));
        let mut head = el(0x1A45_DFA3, &ebml);
        head.extend(id_bytes(SEGMENT));
        head.extend_from_slice(&[0x01, 0, 0, 0, 0, 0, 0, 0]); // size, patched
        let seg_data = head.len() as u64;
        // Info and Tracks first (their sizes are known), so their positions can go in the SeekHead.
        let dur_ms =
            spec.frames as f64 * f64::from(spec.fps_den) * 1000.0 / f64::from(spec.fps_num);
        let mut info = Vec::new();
        info.extend(uint(0x2A_D7B1, 1_000_000));
        info.extend(string(0x4D80, "Norse Vecpixel"));
        info.extend(string(0x5741, "Norse Vecpixel"));
        info.extend(float(0x4489, dur_ms));
        let info = el(0x1549_A966, &info);
        let mut colour = Vec::new();
        colour.extend(uint(0x55B1, 1));
        colour.extend(uint(0x55B9, 1));
        colour.extend(uint(0x55BA, 1));
        colour.extend(uint(0x55BB, 1));
        let mut video = Vec::new();
        video.extend(uint(0xB0, u64::from(spec.width)));
        video.extend(uint(0xBA, u64::from(spec.height)));
        if spec.alpha {
            video.extend(uint(0x53C0, 1)); // AlphaMode
        }
        video.extend(el(0x55B0, &colour));
        let mut te = Vec::new();
        te.extend(uint(0xD7, 1));
        te.extend(uint(0x73C5, 1));
        te.extend(uint(0x83, 1));
        te.extend(uint(0x9C, 0));
        te.extend(string(0x86, spec.codec_id));
        if !spec.codec_private.is_empty() {
            te.extend(el(0x63A2, &spec.codec_private));
        }
        te.extend(uint(
            0x23_E383,
            (1_000_000_000u64 * u64::from(spec.fps_den)) / u64::from(spec.fps_num),
        ));
        if spec.alpha {
            te.extend(uint(0x55EE, 1)); // MaxBlockAdditionID
        }
        te.extend(el(0xE0, &video));
        let mut tracks_body = el(0xAE, &te);
        if spec.doc == DocType::WebM && spec.audio.is_some() {
            return Err(VideoError::Invalid(
                "WebM files cannot hold PCM sound".into(),
            ));
        }
        if let Some((rate, ch, _)) = &spec.audio {
            let mut audio = Vec::new();
            audio.extend(float(0xB5, f64::from(*rate)));
            audio.extend(uint(0x9F, u64::from(*ch)));
            audio.extend(uint(0x6264, 16));
            let mut ta = Vec::new();
            ta.extend(uint(0xD7, 2));
            ta.extend(uint(0x73C5, 2));
            ta.extend(uint(0x83, 2));
            ta.extend(uint(0x9C, 0));
            ta.extend(string(0x86, "A_PCM/INT/LIT"));
            ta.extend(el(0xE1, &audio));
            tracks_body.extend(el(0xAE, &ta));
        }
        let tracks = el(0x1654_AE6B, &tracks_body);
        let seek = |id: u32, pos: u64| -> Vec<u8> {
            let mut s = el(0x53AB, &id_bytes(id));
            s.extend(uint8(0x53AC, pos));
            el(0x4DBB, &s)
        };
        // SeekHead size is fixed (8-byte positions), so the offsets can be computed before writing it.
        let probe = {
            let mut s = seek(0x1549_A966, 0);
            s.extend(seek(0x1654_AE6B, 0));
            s.extend(seek(0x1C53_BB6B, 0));
            el(0x114D_9B74, &s)
        };
        let info_pos = probe.len() as u64;
        let tracks_pos = info_pos + info.len() as u64;
        let mut s = seek(0x1549_A966, info_pos);
        s.extend(seek(0x1654_AE6B, tracks_pos));
        let cues_seek = seek(0x1C53_BB6B, 0);
        let cues_value_in_seek = cues_seek.len() - 8;
        let before_cues = s.len();
        s.extend(cues_seek);
        let sh_head = el(0x114D_9B74, &s);
        let sh_header_len = sh_head.len() - s.len();
        let cues_pos_at = seg_data + (sh_header_len + before_cues + cues_value_in_seek) as u64;
        head.extend(sh_head);
        head.extend(info);
        head.extend(tracks);
        out.write_all(&head).map_err(io_err(&tmp_path))?;
        Ok(MkvMuxer {
            final_path: path.to_path_buf(),
            tmp_path,
            out,
            seg_data,
            cues_pos_at,
            pos: head.len() as u64,
            spec,
            frame: 0,
            cluster: None,
            cues: Vec::new(),
            audio_done: 0,
        })
    }

    fn ms(&self, frame: u64) -> u64 {
        (frame * u64::from(self.spec.fps_den) * 1000 + u64::from(self.spec.fps_num) / 2)
            / u64::from(self.spec.fps_num)
    }

    /// Sound blocks from the written point up to `end_ms`, as (time, element) in 100 ms pieces.
    fn audio_blocks(&mut self, cluster_ms: u64, end_ms: u64) -> Vec<(u64, Vec<u8>)> {
        let Some((rate, ch, pcm)) = self.spec.audio.clone() else {
            return Vec::new();
        };
        let ch = u64::from(ch.max(1));
        let total = pcm.len() as u64 / ch;
        let end = (end_ms * u64::from(rate) / 1000).min(total);
        let piece = u64::from(rate) / 10;
        let mut out = Vec::new();
        while self.audio_done < end {
            let a = self.audio_done;
            let b = (a + piece).min(end);
            let t = a * 1000 / u64::from(rate);
            let rel = i16::try_from(t.saturating_sub(cluster_ms)).unwrap_or(i16::MAX);
            let mut block = vec![0x82];
            block.extend_from_slice(&rel.to_be_bytes());
            block.push(0x80);
            for s in &pcm[(a * ch) as usize..(b * ch) as usize] {
                block.extend_from_slice(&s.to_le_bytes());
            }
            out.push((t, el(0xA3, &block)));
            self.audio_done = b;
        }
        out
    }

    fn close_cluster(&mut self, end_ms: u64) -> VideoResult<()> {
        let Some((t, mut blocks)) = self.cluster.take() else {
            return Ok(());
        };
        blocks.extend(self.audio_blocks(t, end_ms));
        // Blocks in time order (stable: video before sound at the same time).
        blocks.sort_by_key(|(bt, _)| *bt);
        let mut payload = uint(0xE7, t);
        for (_, b) in blocks {
            payload.extend(b);
        }
        let c = el(CLUSTER, &payload);
        self.cues.push((t, self.pos - self.seg_data));
        self.out.write_all(&c).map_err(io_err(&self.tmp_path))?;
        self.pos += c.len() as u64;
        Ok(())
    }

    pub fn push(&mut self, data: &[u8], key: bool) -> VideoResult<()> {
        self.push_with_alpha(data, None, key)
    }

    /// One video frame; `alpha` = the encoded alpha picture of the same frame.
    pub fn push_with_alpha(
        &mut self,
        data: &[u8],
        alpha: Option<&[u8]>,
        key: bool,
    ) -> VideoResult<()> {
        let t = self.ms(self.frame);
        let prev = if self.frame == 0 {
            0
        } else {
            self.ms(self.frame - 1)
        };
        self.frame += 1;
        let start_new = match &self.cluster {
            None => true,
            Some((ct, _)) => key || t - ct > 30_000,
        };
        if start_new {
            self.close_cluster(t)?;
            self.cluster = Some((t, Vec::new()));
        }
        let Some((ct, body)) = self.cluster.as_mut() else {
            return Ok(());
        };
        let rel = i16::try_from(t - *ct).unwrap_or(i16::MAX);
        let d = strip_td(data);
        match alpha {
            None => {
                let mut block = vec![0x81];
                block.extend_from_slice(&rel.to_be_bytes());
                block.push(if key { 0x80 } else { 0x00 });
                block.extend_from_slice(d);
                body.push((t, el(0xA3, &block)));
            }
            Some(a) => {
                let mut block = vec![0x81];
                block.extend_from_slice(&rel.to_be_bytes());
                block.push(0x00);
                block.extend_from_slice(d);
                let mut more = uint(0xEE, 1);
                more.extend(el(0xA5, strip_td(a)));
                let mut group = el(0xA1, &block);
                group.extend(el(0x75A1, &el(0xA6, &more)));
                if !key {
                    // ReferenceBlock: the previous frame (signed, relative to this block).
                    let back = (prev as i64 - t as i64).clamp(-32768, -1) as i16;
                    group.extend(el(0xFB, &back.to_be_bytes()));
                }
                body.push((t, el(0xA0, &group)));
            }
        }
        Ok(())
    }

    /// Writes the cues, patches the sizes and renames the file. Returns the final size.
    pub fn finish(mut self) -> VideoResult<u64> {
        let end = self.ms(self.frame);
        self.close_cluster(end)?;
        // Sound longer than the video: one more cluster for the rest.
        if let Some((rate, ch, pcm)) = &self.spec.audio
            && self.audio_done < pcm.len() as u64 / u64::from((*ch).max(1))
        {
            let end_ms = (pcm.len() as u64 / u64::from((*ch).max(1))) * 1000 / u64::from(*rate) + 1;
            self.cluster = Some((end, Vec::new()));
            self.close_cluster(end_ms)?;
        }
        let cues_pos = self.pos - self.seg_data;
        let mut cues = Vec::new();
        for (t, p) in &self.cues {
            let mut tp = uint(0xF7, 1);
            tp.extend(uint(0xF1, *p));
            let mut cp = uint(0xB3, *t);
            cp.extend(el(0xB7, &tp));
            cues.extend(el(0xBB, &cp));
        }
        let cues = el(0x1C53_BB6B, &cues);
        let tmp = self.tmp_path.clone();
        self.out.write_all(&cues).map_err(io_err(&tmp))?;
        self.pos += cues.len() as u64;
        let seg_size = self.pos - self.seg_data;
        self.out
            .seek(SeekFrom::Start(self.seg_data - 8))
            .map_err(io_err(&tmp))?;
        let mut sz = seg_size.to_be_bytes();
        sz[0] = 0x01;
        self.out.write_all(&sz).map_err(io_err(&tmp))?;
        self.out
            .seek(SeekFrom::Start(self.cues_pos_at))
            .map_err(io_err(&tmp))?;
        self.out
            .write_all(&cues_pos.to_be_bytes())
            .map_err(io_err(&tmp))?;
        self.out.flush().map_err(io_err(&tmp))?;
        drop(self.out);
        std::fs::rename(&tmp, &self.final_path).map_err(io_err(&self.final_path))?;
        Ok(self.pos)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vints_and_ids() {
        assert_eq!(vint_size(1), vec![0x81]);
        assert_eq!(vint_size(127), vec![0x40, 0x7f]);
        assert_eq!(vint_size(500), vec![0x41, 0xf4]);
        assert_eq!(id_bytes(0x1A45_DFA3), vec![0x1A, 0x45, 0xDF, 0xA3]);
        assert_eq!(id_bytes(0xA3), vec![0xA3]);
        assert_eq!(
            strip_td(&[0x12, 0x00, 0x0A, 0x01, 0xff]),
            &[0x0A, 0x01, 0xff]
        );
        assert_eq!(strip_td(&[0x0A, 0x01, 0xff]), &[0x0A, 0x01, 0xff]);
    }

    #[test]
    fn writes_a_webm_with_patched_sizes() {
        let dir = std::env::temp_dir().join(format!("nvp-mkv-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("tmp");
        let p = dir.join("a.webm");
        let spec = MkvSpec {
            doc: DocType::WebM,
            codec_id: "V_AV1",
            codec_private: vec![0x81, 0, 0, 0],
            width: 64,
            height: 32,
            fps_num: 30,
            fps_den: 1,
            frames: 3,
            alpha: false,
            audio: None,
        };
        let mut m = MkvMuxer::create(&p, spec).expect("create");
        for i in 0..3 {
            m.push(&[0x12, 0x00, 0x32, 0x01, i], i == 0).expect("push");
        }
        let n = m.finish().expect("finish");
        let b = std::fs::read(&p).expect("read");
        assert_eq!(b.len() as u64, n);
        assert_eq!(&b[..4], &[0x1A, 0x45, 0xDF, 0xA3]);
        assert!(b.windows(4).any(|w| w == b"webm"));
        let seg = b
            .windows(4)
            .position(|w| w == [0x18, 0x53, 0x80, 0x67])
            .expect("segment");
        let size = u64::from_be_bytes([
            0,
            b[seg + 5],
            b[seg + 6],
            b[seg + 7],
            b[seg + 8],
            b[seg + 9],
            b[seg + 10],
            b[seg + 11],
        ]);
        assert_eq!(size as usize, b.len() - (seg + 12));
    }
}
