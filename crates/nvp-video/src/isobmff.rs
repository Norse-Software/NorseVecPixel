//! Minimal ISO-BMFF / QuickTime writer for one video track: `.mov` (ProRes) and `.mp4` (AV1, H.264, HEVC).
//!
//! The samples are streamed into an `mdat` as they arrive; `moov` is written at the end. With `faststart` (MP4 default) the finished
//! file is rewritten with `moov` in front of `mdat`, which is what web upload and progressive playback prefer.
//! One chunk holds all samples (a single `stco`/`co64` entry), constant frame duration, no edit list, no B-frames (decode order =
//! presentation order), so no `ctts`.
//!
//! A `.mov` may also carry 16-bit PCM sound (`sowt`, little endian) as a second track, written
//! as one chunk after the video. Adapted from the video crate of a sibling program by the same
//! author (MIT); the sound track is new here.

use crate::error::{VideoError, VideoResult, io_err};
use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Container {
    /// QuickTime (`ftyp` = `qt  `), used for ProRes.
    Mov,
    /// ISO base media (`ftyp` = `isom`).
    Mp4,
}

/// Colour description (ISO/IEC 23091-2 code points).
#[derive(Clone, Copy, Debug)]
pub struct ColorTag {
    pub primaries: u16,
    pub transfer: u16,
    pub matrix: u16,
    pub full_range: bool,
}

impl ColorTag {
    /// BT.709 primaries and matrix, limited range. `transfer` 1 = BT.709 (what almost all players and Resolve expect for an untagged-gamma graphic).
    pub const BT709: ColorTag = ColorTag {
        primaries: 1,
        transfer: 1,
        matrix: 1,
        full_range: false,
    };
}

#[derive(Clone, Debug)]
pub enum Codec {
    /// `ap4h` etc. `alpha` sets the sample entry depth to 32 (colour plus alpha), as Apple's files do.
    ProRes { fourcc: [u8; 4], alpha: bool },
    /// `av1C` payload as made by rav1e (`container_sequence_header`) or built from an NVENC sequence header.
    Av1 { av1c: Vec<u8> },
    /// `avcC` payload (AVCDecoderConfigurationRecord).
    Avc { avcc: Vec<u8> },
    /// `hvcC` payload (HEVCDecoderConfigurationRecord).
    Hevc { hvcc: Vec<u8> },
}

#[derive(Clone, Debug)]
pub struct TrackSpec {
    pub container: Container,
    pub codec: Codec,
    pub width: u32,
    pub height: u32,
    /// Frame rate as num/den.
    pub fps_num: u32,
    pub fps_den: u32,
    pub color: ColorTag,
    /// Rewrite with `moov` first when finished (MP4 only).
    pub faststart: bool,
    /// 16-bit PCM sound (rate, channels, interleaved samples); `.mov` only.
    pub audio: Option<(u32, u16, std::sync::Arc<Vec<i16>>)>,
}

struct Sample {
    size: u32,
    sync: bool,
}

pub struct Muxer {
    spec: TrackSpec,
    final_path: PathBuf,
    tmp_path: PathBuf,
    out: BufWriter<File>,
    ftyp_len: u64,
    mdat_start: u64,
    pos: u64,
    samples: Vec<Sample>,
    timescale: u32,
    sample_duration: u32,
    /// File offset of the sound chunk.
    audio_at: u64,
}

fn bx(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(payload.len() + 8);
    v.extend_from_slice(&((payload.len() + 8) as u32).to_be_bytes());
    v.extend_from_slice(kind);
    v.extend_from_slice(payload);
    v
}

fn full(kind: &[u8; 4], version: u8, flags: u32, payload: &[u8]) -> Vec<u8> {
    let mut p = Vec::with_capacity(payload.len() + 4);
    p.push(version);
    p.extend_from_slice(&flags.to_be_bytes()[1..]);
    p.extend_from_slice(payload);
    bx(kind, &p)
}

fn cat(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

fn u32b(v: u32) -> [u8; 4] {
    v.to_be_bytes()
}

fn u16b(v: u16) -> [u8; 2] {
    v.to_be_bytes()
}

impl Muxer {
    pub fn create(path: &Path, spec: TrackSpec) -> VideoResult<Muxer> {
        if spec.fps_num == 0 || spec.fps_den == 0 || spec.width == 0 || spec.height == 0 {
            return Err(VideoError::Invalid(
                "muxer needs a non-zero size and frame rate".into(),
            ));
        }
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir).map_err(io_err(dir))?;
        }
        let tmp_path = {
            let mut s = path.as_os_str().to_owned();
            s.push(".part");
            PathBuf::from(s)
        };
        let file = File::create(&tmp_path).map_err(io_err(&tmp_path))?;
        let mut out = BufWriter::with_capacity(1 << 20, file);
        let ftyp = ftyp(&spec);
        out.write_all(&ftyp).map_err(io_err(&tmp_path))?;
        // `mdat` with a 64-bit size, patched at the end.
        out.write_all(&1u32.to_be_bytes())
            .map_err(io_err(&tmp_path))?;
        out.write_all(b"mdat").map_err(io_err(&tmp_path))?;
        out.write_all(&0u64.to_be_bytes())
            .map_err(io_err(&tmp_path))?;
        let ftyp_len = ftyp.len() as u64;
        // Media timescale: whole rates get num*1000 (30 fps -> 30000 with duration 1000), fractions (30000/1001) keep their numerator.
        let mult = if spec.fps_den == 1 {
            1000
        } else {
            10_000u32.div_ceil(spec.fps_num).max(1)
        };
        let (timescale, sample_duration) = (
            spec.fps_num.saturating_mul(mult),
            spec.fps_den.saturating_mul(mult),
        );
        Ok(Muxer {
            spec,
            final_path: path.to_path_buf(),
            tmp_path,
            out,
            ftyp_len,
            mdat_start: ftyp_len + 16,
            pos: ftyp_len + 16,
            samples: Vec::new(),
            timescale,
            sample_duration,
            audio_at: 0,
        })
    }

    /// Appends one encoded frame in decode order. Sizes are limited to 4 GiB per sample.
    pub fn push(&mut self, data: &[u8], sync: bool) -> VideoResult<()> {
        let size = u32::try_from(data.len())
            .map_err(|_| VideoError::Encoder("a single frame is larger than 4 GiB".into()))?;
        self.out.write_all(data).map_err(io_err(&self.tmp_path))?;
        self.pos += u64::from(size);
        self.samples.push(Sample { size, sync });
        Ok(())
    }

    /// Writes `moov`, finishes the file and returns its final size in bytes.
    pub fn finish(mut self) -> VideoResult<u64> {
        let tmp = self.tmp_path.clone();
        // The sound goes into mdat after the video, as one chunk.
        if let Some((_, _, pcm)) = self.spec.audio.clone()
            && self.spec.container == Container::Mov
        {
            self.audio_at = self.pos;
            let mut buf = Vec::with_capacity(pcm.len().min(1 << 20) * 2);
            for part in pcm.chunks(1 << 19) {
                buf.clear();
                for v in part {
                    buf.extend_from_slice(&v.to_le_bytes());
                }
                self.out.write_all(&buf).map_err(io_err(&tmp))?;
                self.pos += buf.len() as u64;
            }
        }
        let mdat_size = self.pos - self.ftyp_len;
        self.out.flush().map_err(io_err(&tmp))?;
        let mut file = self.out.get_ref().try_clone().map_err(io_err(&tmp))?;
        file.seek(SeekFrom::Start(self.ftyp_len + 8))
            .map_err(io_err(&tmp))?;
        file.write_all(&mdat_size.to_be_bytes())
            .map_err(io_err(&tmp))?;
        drop(file);
        // One chunk holds every sample, so only the offset of the first sample is stored and 32 bits always suffice.
        let faststart = self.spec.faststart && self.spec.container == Container::Mp4;
        let total = if faststart {
            // Final layout: ftyp, moov, mdat (moov has the same size whatever the offset).
            let moov = self.moov(self.ftyp_len + self.moov(0).len() as u64 + 16);
            let mut src = File::open(&tmp).map_err(io_err(&tmp))?;
            let dst_file = File::create(&self.final_path).map_err(io_err(&self.final_path))?;
            let mut dst = BufWriter::with_capacity(1 << 20, dst_file);
            let mut ftyp_buf = vec![0u8; self.ftyp_len as usize];
            src.read_exact(&mut ftyp_buf).map_err(io_err(&tmp))?;
            dst.write_all(&ftyp_buf).map_err(io_err(&self.final_path))?;
            dst.write_all(&moov).map_err(io_err(&self.final_path))?;
            std::io::copy(&mut src, &mut dst).map_err(io_err(&self.final_path))?;
            dst.flush().map_err(io_err(&self.final_path))?;
            drop(src);
            let _ = std::fs::remove_file(&tmp);
            self.ftyp_len + moov.len() as u64 + mdat_size
        } else {
            let moov = self.moov(self.mdat_start);
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .open(&tmp)
                .map_err(io_err(&tmp))?;
            f.write_all(&moov).map_err(io_err(&tmp))?;
            f.flush().map_err(io_err(&tmp))?;
            drop(f);
            std::fs::rename(&tmp, &self.final_path).map_err(io_err(&self.final_path))?;
            self.pos + moov.len() as u64
        };
        Ok(total)
    }

    fn moov(&self, first_offset: u64) -> Vec<u8> {
        let n = self.samples.len() as u64;
        let media_dur = n * u64::from(self.sample_duration);
        let movie_ts = 1000u64;
        let movie_dur = media_dur * movie_ts / u64::from(self.timescale);
        let (w, h) = (self.spec.width, self.spec.height);

        let mut mvhd = Vec::new();
        mvhd.extend_from_slice(&u32b(0)); // creation
        mvhd.extend_from_slice(&u32b(0)); // modification
        mvhd.extend_from_slice(&u32b(movie_ts as u32));
        mvhd.extend_from_slice(&u32b(movie_dur.min(u64::from(u32::MAX)) as u32));
        mvhd.extend_from_slice(&u32b(0x0001_0000)); // rate
        mvhd.extend_from_slice(&u16b(0x0100)); // volume
        mvhd.extend_from_slice(&[0u8; 10]);
        mvhd.extend_from_slice(&matrix());
        mvhd.extend_from_slice(&[0u8; 24]);
        let sound = self
            .spec
            .audio
            .as_ref()
            .filter(|_| self.spec.container == Container::Mov);
        mvhd.extend_from_slice(&u32b(if sound.is_some() { 3 } else { 2 })); // next track id
        let mvhd = full(b"mvhd", 0, 0, &mvhd);

        let mut tkhd = Vec::new();
        tkhd.extend_from_slice(&u32b(0));
        tkhd.extend_from_slice(&u32b(0));
        tkhd.extend_from_slice(&u32b(1)); // track id
        tkhd.extend_from_slice(&u32b(0));
        tkhd.extend_from_slice(&u32b(movie_dur.min(u64::from(u32::MAX)) as u32));
        tkhd.extend_from_slice(&[0u8; 8]);
        tkhd.extend_from_slice(&u16b(0)); // layer
        tkhd.extend_from_slice(&u16b(0)); // alternate group
        tkhd.extend_from_slice(&u16b(0)); // volume
        tkhd.extend_from_slice(&u16b(0));
        tkhd.extend_from_slice(&matrix());
        tkhd.extend_from_slice(&u32b(w << 16));
        tkhd.extend_from_slice(&u32b(h << 16));
        let tkhd = full(b"tkhd", 0, 3, &tkhd);

        let mut mdhd = Vec::new();
        mdhd.extend_from_slice(&u32b(0));
        mdhd.extend_from_slice(&u32b(0));
        mdhd.extend_from_slice(&u32b(self.timescale));
        mdhd.extend_from_slice(&u32b(media_dur.min(u64::from(u32::MAX)) as u32));
        mdhd.extend_from_slice(&u16b(0x55c4)); // "und"
        mdhd.extend_from_slice(&u16b(0));
        let mdhd = full(b"mdhd", 0, 0, &mdhd);

        let hdlr = match self.spec.container {
            Container::Mov => {
                let mut p = Vec::new();
                p.extend_from_slice(b"mhlr");
                p.extend_from_slice(b"vide");
                p.extend_from_slice(&[0u8; 12]);
                p.push(12);
                p.extend_from_slice(b"VideoHandler");
                full(b"hdlr", 0, 0, &p)
            }
            Container::Mp4 => {
                let mut p = Vec::new();
                p.extend_from_slice(&u32b(0));
                p.extend_from_slice(b"vide");
                p.extend_from_slice(&[0u8; 12]);
                p.extend_from_slice(b"VideoHandler\0");
                full(b"hdlr", 0, 0, &p)
            }
        };

        let vmhd = full(b"vmhd", 0, 1, &[0u8; 8]);
        let url = full(b"url ", 0, 1, &[]);
        let mut dref = u32b(1).to_vec();
        dref.extend_from_slice(&url);
        let dinf = bx(b"dinf", &full(b"dref", 0, 0, &dref));

        let stsd = {
            let mut p = u32b(1).to_vec();
            p.extend_from_slice(&self.sample_entry());
            full(b"stsd", 0, 0, &p)
        };
        let stts = {
            let mut p = u32b(1).to_vec();
            p.extend_from_slice(&u32b(n as u32));
            p.extend_from_slice(&u32b(self.sample_duration));
            full(b"stts", 0, 0, &p)
        };
        let stss = if self.samples.iter().all(|s| s.sync) {
            Vec::new()
        } else {
            let mut p = Vec::new();
            let idx: Vec<u32> = self
                .samples
                .iter()
                .enumerate()
                .filter(|(_, s)| s.sync)
                .map(|(i, _)| i as u32 + 1)
                .collect();
            p.extend_from_slice(&u32b(idx.len() as u32));
            for i in idx {
                p.extend_from_slice(&u32b(i));
            }
            full(b"stss", 0, 0, &p)
        };
        let stsc = {
            let mut p = u32b(1).to_vec();
            p.extend_from_slice(&u32b(1));
            p.extend_from_slice(&u32b(n as u32));
            p.extend_from_slice(&u32b(1));
            full(b"stsc", 0, 0, &p)
        };
        let stsz = {
            let mut p = u32b(0).to_vec();
            p.extend_from_slice(&u32b(n as u32));
            for s in &self.samples {
                p.extend_from_slice(&u32b(s.size));
            }
            full(b"stsz", 0, 0, &p)
        };
        let stco = {
            let mut p = u32b(1).to_vec();
            p.extend_from_slice(&u32b(first_offset as u32));
            full(b"stco", 0, 0, &p)
        };
        let stbl = bx(b"stbl", &cat(&[&stsd, &stts, &stss, &stsc, &stsz, &stco]));
        let minf = bx(b"minf", &cat(&[&vmhd, &dinf, &stbl]));
        let mdia = bx(b"mdia", &cat(&[&mdhd, &hdlr, &minf]));
        let trak = bx(b"trak", &cat(&[&tkhd, &mdia]));
        let sound_trak = sound
            .map(|(rate, ch, pcm)| self.sound_trak(*rate, *ch, pcm.len() as u64, movie_ts))
            .unwrap_or_default();
        bx(b"moov", &cat(&[&mvhd, &trak, &sound_trak]))
    }

    /// The `trak` of the PCM sound (QuickTime sound description version 0, `sowt`).
    fn sound_trak(&self, rate: u32, ch: u16, samples: u64, movie_ts: u64) -> Vec<u8> {
        let ch16 = ch.max(1);
        let frames = samples / u64::from(ch16);
        let movie_dur = frames * movie_ts / u64::from(rate.max(1));
        let mut tkhd = Vec::new();
        tkhd.extend_from_slice(&u32b(0));
        tkhd.extend_from_slice(&u32b(0));
        tkhd.extend_from_slice(&u32b(2)); // track id
        tkhd.extend_from_slice(&u32b(0));
        tkhd.extend_from_slice(&u32b(movie_dur.min(u64::from(u32::MAX)) as u32));
        tkhd.extend_from_slice(&[0u8; 8]);
        tkhd.extend_from_slice(&u16b(0));
        tkhd.extend_from_slice(&u16b(0));
        tkhd.extend_from_slice(&u16b(0x0100)); // volume
        tkhd.extend_from_slice(&u16b(0));
        tkhd.extend_from_slice(&matrix());
        tkhd.extend_from_slice(&u32b(0));
        tkhd.extend_from_slice(&u32b(0));
        let tkhd = full(b"tkhd", 0, 3, &tkhd);
        let mut mdhd = Vec::new();
        mdhd.extend_from_slice(&u32b(0));
        mdhd.extend_from_slice(&u32b(0));
        mdhd.extend_from_slice(&u32b(rate));
        mdhd.extend_from_slice(&u32b(frames.min(u64::from(u32::MAX)) as u32));
        mdhd.extend_from_slice(&u16b(0x55c4));
        mdhd.extend_from_slice(&u16b(0));
        let mdhd = full(b"mdhd", 0, 0, &mdhd);
        let mut p = Vec::new();
        p.extend_from_slice(b"mhlr");
        p.extend_from_slice(b"soun");
        p.extend_from_slice(&[0u8; 12]);
        p.push(12);
        p.extend_from_slice(b"SoundHandler");
        let hdlr = full(b"hdlr", 0, 0, &p);
        let smhd = full(b"smhd", 0, 0, &[0u8; 4]);
        let url = full(b"url ", 0, 1, &[]);
        let mut dref = u32b(1).to_vec();
        dref.extend_from_slice(&url);
        let dinf = bx(b"dinf", &full(b"dref", 0, 0, &dref));
        let mut se = Vec::new();
        se.extend_from_slice(&[0u8; 6]);
        se.extend_from_slice(&u16b(1)); // data reference index
        se.extend_from_slice(&u16b(0)); // version
        se.extend_from_slice(&u16b(0)); // revision
        se.extend_from_slice(&u32b(0)); // vendor
        se.extend_from_slice(&u16b(ch16));
        se.extend_from_slice(&u16b(16));
        se.extend_from_slice(&u16b(0)); // compression id
        se.extend_from_slice(&u16b(0)); // packet size
        se.extend_from_slice(&u32b(rate.min(65_535) << 16));
        let mut stsd = u32b(1).to_vec();
        stsd.extend_from_slice(&bx(b"sowt", &se));
        let stsd = full(b"stsd", 0, 0, &stsd);
        let n = frames.min(u64::from(u32::MAX)) as u32;
        let stts = full(b"stts", 0, 0, &cat(&[&u32b(1), &u32b(n), &u32b(1)]));
        let stsc = full(
            b"stsc",
            0,
            0,
            &cat(&[&u32b(1), &u32b(1), &u32b(n), &u32b(1)]),
        );
        let stsz = full(b"stsz", 0, 0, &cat(&[&u32b(u32::from(ch16) * 2), &u32b(n)]));
        let stco = if self.audio_at > u64::from(u32::MAX) {
            full(
                b"co64",
                0,
                0,
                &cat(&[&u32b(1), &self.audio_at.to_be_bytes()]),
            )
        } else {
            full(
                b"stco",
                0,
                0,
                &cat(&[&u32b(1), &u32b(self.audio_at as u32)]),
            )
        };
        let stbl = bx(b"stbl", &cat(&[&stsd, &stts, &stsc, &stsz, &stco]));
        let minf = bx(b"minf", &cat(&[&smhd, &dinf, &stbl]));
        let mdia = bx(b"mdia", &cat(&[&mdhd, &hdlr, &minf]));
        bx(b"trak", &cat(&[&tkhd, &mdia]))
    }

    fn sample_entry(&self) -> Vec<u8> {
        let s = &self.spec;
        let (fourcc, depth, config): ([u8; 4], u16, Vec<u8>) = match &s.codec {
            Codec::ProRes { fourcc, alpha } => (*fourcc, if *alpha { 32 } else { 24 }, Vec::new()),
            Codec::Av1 { av1c } => (*b"av01", 24, bx(b"av1C", av1c)),
            Codec::Avc { avcc } => (*b"avc1", 24, bx(b"avcC", avcc)),
            Codec::Hevc { hvcc } => (*b"hvc1", 24, bx(b"hvcC", hvcc)),
        };
        let mut p = Vec::new();
        p.extend_from_slice(&[0u8; 6]);
        p.extend_from_slice(&u16b(1)); // data reference index
        p.extend_from_slice(&[0u8; 16]);
        p.extend_from_slice(&u16b(s.width as u16));
        p.extend_from_slice(&u16b(s.height as u16));
        p.extend_from_slice(&u32b(0x0048_0000));
        p.extend_from_slice(&u32b(0x0048_0000));
        p.extend_from_slice(&u32b(0));
        p.extend_from_slice(&u16b(1)); // frame count
        let name: &[u8] = match &s.codec {
            Codec::ProRes { .. } => b"Apple ProRes 4444",
            Codec::Av1 { .. } => b"AV1 Coding",
            Codec::Avc { .. } => b"AVC Coding",
            Codec::Hevc { .. } => b"HEVC Coding",
        };
        let mut nm = [0u8; 32];
        nm[0] = name.len().min(31) as u8;
        nm[1..=name.len().min(31)].copy_from_slice(&name[..name.len().min(31)]);
        p.extend_from_slice(&nm);
        p.extend_from_slice(&u16b(depth));
        p.extend_from_slice(&0xffffu16.to_be_bytes());
        p.extend_from_slice(&config);
        let c = s.color;
        match s.container {
            Container::Mov => {
                let mut v = b"nclc".to_vec();
                v.extend_from_slice(&u16b(c.primaries));
                v.extend_from_slice(&u16b(c.transfer));
                v.extend_from_slice(&u16b(c.matrix));
                p.extend_from_slice(&bx(b"colr", &v));
                p.extend_from_slice(&bx(b"fiel", &[1, 0]));
            }
            Container::Mp4 => {
                let mut v = b"nclx".to_vec();
                v.extend_from_slice(&u16b(c.primaries));
                v.extend_from_slice(&u16b(c.transfer));
                v.extend_from_slice(&u16b(c.matrix));
                v.push(if c.full_range { 0x80 } else { 0 });
                p.extend_from_slice(&bx(b"colr", &v));
            }
        }
        p.extend_from_slice(&bx(b"pasp", &cat(&[&u32b(1), &u32b(1)])));
        bx(&fourcc, &p)
    }
}

fn matrix() -> [u8; 36] {
    let mut m = [0u8; 36];
    m[0..4].copy_from_slice(&u32b(0x0001_0000));
    m[16..20].copy_from_slice(&u32b(0x0001_0000));
    m[32..36].copy_from_slice(&u32b(0x4000_0000));
    m
}

fn ftyp(spec: &TrackSpec) -> Vec<u8> {
    match spec.container {
        Container::Mov => {
            let mut p = b"qt  ".to_vec();
            p.extend_from_slice(&u32b(0x0200_0000));
            p.extend_from_slice(b"qt  ");
            bx(b"ftyp", &p)
        }
        Container::Mp4 => {
            let mut p = b"isom".to_vec();
            p.extend_from_slice(&u32b(512));
            let brands: &[&[u8; 4]] = match spec.codec {
                Codec::Av1 { .. } => &[b"isom", b"iso6", b"av01", b"mp41"],
                Codec::Hevc { .. } => &[b"isom", b"iso6", b"hvc1", b"mp41"],
                _ => &[b"isom", b"iso2", b"avc1", b"mp41"],
            };
            for b in brands {
                p.extend_from_slice(*b);
            }
            bx(b"ftyp", &p)
        }
    }
}
