#![allow(clippy::chunks_exact_to_as_chunks)]
//! Video and animation export.
//!
//! | format | file | alpha | encoder |
//! |---|---|---|---|
//! | `png-seq`, `tiff-seq`, `exr-seq` | folder of numbered pictures | yes | `nvp-io` writers (EXR: float, linear light) |
//! | `gif`, `apng`, `webp-anim` | `.gif`, `.png`, `.webp` | GIF 1 bit, others 8 bit | `nvp-io::animstream` (the same writers the layer-frame export uses) |
//! | `prores4444` | `.mov` | yes (16 bit) | vendored pure-Rust ProRes 4444 (feature `prores`), with PCM sound |
//! | `mp4-av1` | `.mp4` | no | `rav1e` (pure Rust), or NVENC AV1 when present |
//! | `webm-av1` | `.webm` | yes (second AV1 stream as BlockAdditional, like VP9 alpha) | `rav1e` |
//! | `mkv-av1` | `.mkv` | yes, as webm-av1 | `rav1e`, with PCM sound |
//! | `webm-vp9` | `.webm` | yes | the system's ffmpeg (libvpx-vp9), found at run time |
//! | `mp4-h264`, `mp4-hevc` | `.mp4` | no | NVENC (driver, dlopen) or the system's ffmpeg; never built in |
//! | `mkv-ffv1` | `.mkv` | yes | the system's ffmpeg (lossless FFV1) |
//!
//! Frames come from a [`FrameSource`] (straight-alpha sRGB RGBA8, plus linear float pixels for
//! EXR and deep sequences). The source runs on its own thread in frame order, the conversions
//! (colour matrix, ProRes slices, GIF palettes, PNG compression) on worker threads, and the
//! encoder/muxer takes the results in order ([`pipeline`]); frame and result buffers are reused,
//! so a long export allocates nothing per frame in this crate.
//!
//! Sound: [`Sound`] is the stereo mixdown of the export range (see [`audio::mix`]). MOV and
//! Matroska store it as 16-bit PCM; WebM and MP4 need a compressed sound, which is added by the
//! system's ffmpeg when there is one (Opus in WebM, AAC in MP4: these encoders are never shipped);
//! otherwise, and for pictures, a `.wav` is written next to the output.
//!
//! H.264, HEVC and AAC are patent-licensed formats: this crate contains no encoder for them. They
//! are made only by the NVIDIA driver's NVENC (opened with `dlopen`) or by an ffmpeg the person
//! installed. See `docs/VIDEO_EXPORT.md`.
//!
//! Large parts (AV1, ProRes, NVENC, the MP4/MOV and Matroska muxers, the ffmpeg bridge and the
//! colour conversion) are adapted from the video crate of a sibling program by the same author
//! (MIT); see `docs/PROVENANCE.md`.

pub mod audio;
mod av1;
pub mod color;
mod error;
pub mod ffmpeg;
mod isobmff;
mod mkv;
#[cfg(feature = "nvenc")]
mod nvenc;
pub mod pipeline;
#[cfg(feature = "prores")]
mod prores;

pub use error::{VideoError, VideoResult};

use color::Planes16;
use isobmff::{Codec, ColorTag, Container, Muxer, TrackSpec};
use mkv::{DocType, MkvMuxer, MkvSpec};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// Frames per second as a fraction (29.97 = 30000/1001).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Fps {
    pub num: u32,
    pub den: u32,
}

impl Fps {
    pub const fn new(num: u32, den: u32) -> Fps {
        Fps { num, den }
    }

    pub fn as_f64(self) -> f64 {
        f64::from(self.num) / f64::from(self.den.max(1))
    }

    /// Seconds one frame is shown.
    pub fn frame_seconds(self) -> f64 {
        f64::from(self.den) / f64::from(self.num.max(1))
    }
}

/// One frame: straight-alpha sRGB RGBA8, and (when asked for) linear-light float pixels.
#[derive(Clone, Debug, Default)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// Linear RGBA (straight alpha, values may pass 1); empty unless the export wants it.
    pub linear: Vec<[f32; 4]>,
}

impl Frame {
    pub fn new(width: u32, height: u32, linear: bool) -> Frame {
        let n = width as usize * height as usize;
        Frame {
            width,
            height,
            rgba: vec![0; n * 4],
            linear: if linear {
                vec![[0.0; 4]; n]
            } else {
                Vec::new()
            },
        }
    }

    /// Whether the export wants the linear pixels too.
    pub fn wants_linear(&self) -> bool {
        !self.linear.is_empty()
    }
}

/// Where frames come from. `render` is called on one thread, in frame order 0, 1, 2, ...; it
/// fills `out` (already the right size). A source may work ahead internally (a GPU source keeps
/// several frames in flight); `lookahead` says how many, so the pipeline has buffers for them.
pub trait FrameSource: Send {
    fn render(&mut self, index: u64, out: &mut Frame) -> Result<(), String>;

    fn lookahead(&self) -> usize {
        0
    }
}

/// The sound of an export: interleaved stereo at `rate`, exactly as long as the frames.
#[derive(Clone, Debug)]
pub struct Sound {
    pub rate: u32,
    pub samples: Arc<Vec<i16>>,
}

/// Output formats.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VideoFormat {
    PngSeq,
    TiffSeq,
    ExrSeq,
    Gif,
    Apng,
    WebpAnim,
    ProRes4444,
    Mp4Av1,
    WebmAv1,
    MkvAv1,
    WebmVp9,
    Mp4H264,
    Mp4Hevc,
    MkvFfv1,
}

impl VideoFormat {
    pub const ALL: [VideoFormat; 14] = [
        VideoFormat::PngSeq,
        VideoFormat::TiffSeq,
        VideoFormat::ExrSeq,
        VideoFormat::Gif,
        VideoFormat::Apng,
        VideoFormat::WebpAnim,
        VideoFormat::ProRes4444,
        VideoFormat::Mp4Av1,
        VideoFormat::WebmAv1,
        VideoFormat::MkvAv1,
        VideoFormat::WebmVp9,
        VideoFormat::Mp4H264,
        VideoFormat::Mp4Hevc,
        VideoFormat::MkvFfv1,
    ];

    /// Name on the command line and in the agent API.
    pub fn name(self) -> &'static str {
        match self {
            VideoFormat::PngSeq => "png-seq",
            VideoFormat::TiffSeq => "tiff-seq",
            VideoFormat::ExrSeq => "exr-seq",
            VideoFormat::Gif => "gif",
            VideoFormat::Apng => "apng",
            VideoFormat::WebpAnim => "webp-anim",
            VideoFormat::ProRes4444 => "prores4444",
            VideoFormat::Mp4Av1 => "mp4-av1",
            VideoFormat::WebmAv1 => "webm-av1",
            VideoFormat::MkvAv1 => "mkv-av1",
            VideoFormat::WebmVp9 => "webm-vp9",
            VideoFormat::Mp4H264 => "mp4-h264",
            VideoFormat::Mp4Hevc => "mp4-hevc",
            VideoFormat::MkvFfv1 => "mkv-ffv1",
        }
    }

    /// What people read in the render queue.
    pub fn label(self) -> &'static str {
        match self {
            VideoFormat::PngSeq => "PNG sequence",
            VideoFormat::TiffSeq => "TIFF sequence",
            VideoFormat::ExrSeq => "OpenEXR sequence (float)",
            VideoFormat::Gif => "Animated GIF",
            VideoFormat::Apng => "Animated PNG",
            VideoFormat::WebpAnim => "Animated WebP",
            VideoFormat::ProRes4444 => "ProRes 4444 (.mov, alpha)",
            VideoFormat::Mp4Av1 => "AV1 MP4",
            VideoFormat::WebmAv1 => "AV1 WebM (alpha)",
            VideoFormat::MkvAv1 => "AV1 Matroska (alpha)",
            VideoFormat::WebmVp9 => "VP9 WebM (alpha, system ffmpeg)",
            VideoFormat::Mp4H264 => "H.264 MP4 (NVENC or system ffmpeg)",
            VideoFormat::Mp4Hevc => "HEVC MP4 (NVENC or system ffmpeg)",
            VideoFormat::MkvFfv1 => "FFV1 Matroska (lossless, system ffmpeg)",
        }
    }

    pub fn parse(s: &str) -> Option<VideoFormat> {
        Self::ALL.into_iter().find(|f| f.name() == s)
    }

    /// File extension of a single-file format (`None` for sequences, which are folders).
    pub fn extension(self) -> Option<&'static str> {
        match self {
            VideoFormat::PngSeq | VideoFormat::TiffSeq | VideoFormat::ExrSeq => None,
            VideoFormat::ProRes4444 => Some("mov"),
            VideoFormat::Gif => Some("gif"),
            VideoFormat::Apng => Some("png"),
            VideoFormat::WebpAnim => Some("webp"),
            VideoFormat::WebmAv1 | VideoFormat::WebmVp9 => Some("webm"),
            VideoFormat::MkvAv1 | VideoFormat::MkvFfv1 => Some("mkv"),
            VideoFormat::Mp4Av1 | VideoFormat::Mp4H264 | VideoFormat::Mp4Hevc => Some("mp4"),
        }
    }

    pub fn is_sequence(self) -> bool {
        self.extension().is_none()
    }

    /// The format keeps transparency (GIF: one transparent colour).
    pub fn has_alpha(self) -> bool {
        !matches!(
            self,
            VideoFormat::Mp4Av1 | VideoFormat::Mp4H264 | VideoFormat::Mp4Hevc
        )
    }

    /// Needs the external ffmpeg program.
    pub fn needs_ffmpeg(self) -> bool {
        matches!(self, VideoFormat::WebmVp9 | VideoFormat::MkvFfv1)
    }

    /// Needs linear float pixels from the source.
    pub fn wants_linear(self, deep: bool) -> bool {
        matches!(self, VideoFormat::ExrSeq | VideoFormat::TiffSeq)
            || (deep && self == VideoFormat::PngSeq)
    }

    /// The sound is stored inside the file by this crate (otherwise ffmpeg adds it, or a .wav
    /// goes next to the file).
    pub fn stores_pcm(self) -> bool {
        matches!(self, VideoFormat::ProRes4444 | VideoFormat::MkvAv1)
    }
}

/// Which encoder runs the MP4 formats.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum EncoderChoice {
    /// NVENC when the driver has it for this codec, else the pure-Rust encoder (AV1) or ffmpeg.
    #[default]
    Auto,
    /// Pure Rust, on the processor.
    Cpu,
    /// NVIDIA hardware encoder; an error when it is not there.
    Nvenc,
    /// The external ffmpeg with the best encoder it has.
    Ffmpeg,
}

impl EncoderChoice {
    pub fn parse(s: &str) -> Option<EncoderChoice> {
        match s {
            "auto" => Some(EncoderChoice::Auto),
            "cpu" => Some(EncoderChoice::Cpu),
            "nvenc" => Some(EncoderChoice::Nvenc),
            "ffmpeg" => Some(EncoderChoice::Ffmpeg),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            EncoderChoice::Auto => "auto",
            EncoderChoice::Cpu => "cpu",
            EncoderChoice::Nvenc => "nvenc",
            EncoderChoice::Ffmpeg => "ffmpeg",
        }
    }
}

/// Progress of an export.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    pub done: u64,
    pub total: u64,
}

#[derive(Clone, Debug)]
pub struct VideoOptions {
    pub format: VideoFormat,
    pub encoder: EncoderChoice,
    /// The output file, or the folder of a sequence.
    pub path: PathBuf,
    /// Sequences: the file name stem (`stem_00012.png`).
    pub stem: String,
    /// Sequences: the number of the first frame in the file names.
    pub first_number: i64,
    pub width: u32,
    pub height: u32,
    pub fps: Fps,
    pub frame_count: u64,
    /// Quality, 0 (best, biggest) ..= 63 like other AV1 encoders' CRF; default 18.
    pub crf: u8,
    /// Encoder speed 0 (slowest) ..= 10 (fastest), default 6.
    pub speed: u8,
    /// 8 or 10 bit for the AV1/HEVC formats (default 8).
    pub bit_depth: u8,
    /// Keep transparency where the format can (default true); otherwise the frames go over
    /// `background`.
    pub alpha: bool,
    /// ProRes alpha precision, 16 (default) or 8 bit.
    pub prores_alpha_bits: u8,
    /// ProRes 4444 XQ.
    pub prores_xq: bool,
    /// Colour transparent areas are put over when the format has no alpha.
    pub background: [u8; 3],
    /// Sequences: 16 bits per channel (PNG, TIFF).
    pub deep: bool,
    /// Worker threads for conversions; 0 = all cores but one.
    pub jobs: usize,
    /// GIF, APNG and animated WebP: times the animation plays, 0 = forever.
    pub loops: u16,
    /// The sound of the range (stereo mixdown), if any.
    pub sound: Option<Sound>,
    pub cancel: Option<Arc<AtomicBool>>,
}

impl VideoOptions {
    pub fn new(
        format: VideoFormat,
        path: impl Into<PathBuf>,
        width: u32,
        height: u32,
        fps: Fps,
        frame_count: u64,
    ) -> VideoOptions {
        VideoOptions {
            format,
            encoder: EncoderChoice::Auto,
            path: path.into(),
            stem: "frame".into(),
            first_number: 0,
            width,
            height,
            fps,
            frame_count,
            crf: 18,
            speed: 6,
            bit_depth: 8,
            alpha: true,
            prores_alpha_bits: 16,
            prores_xq: false,
            background: [0, 0, 0],
            deep: false,
            jobs: 0,
            loops: 0,
            sound: None,
            cancel: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct VideoReport {
    /// What was written (can differ from the request after a fallback; see `notes`).
    pub format: VideoFormat,
    /// The file, or the folder of a sequence.
    pub path: PathBuf,
    pub frames: u64,
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
    /// Encoder that did the work, e.g. `rav1e`, `NVENC (hevc)`.
    pub encoder: String,
    pub elapsed_seconds: f64,
    /// Messages for the person: fallbacks and why.
    pub notes: Vec<String>,
}

/// An encoder this build knows and whether it works here.
#[derive(Clone, Debug)]
pub struct EncoderInfo {
    pub name: &'static str,
    pub formats: Vec<VideoFormat>,
    pub available: bool,
    /// How it works, or why it is missing.
    pub detail: String,
}

/// Whether NVENC works on this machine (probed once with real test encodes): (H.264, HEVC, AV1).
pub fn nvenc_caps() -> (bool, bool, bool) {
    #[cfg(feature = "nvenc")]
    {
        let c = nvenc::probe();
        (c.h264, c.hevc, c.av1)
    }
    #[cfg(not(feature = "nvenc"))]
    {
        (false, false, false)
    }
}

/// The encoders this build knows and whether they work on this machine now (NVENC and every
/// ffmpeg encoder are probed with a tiny test encode, once per process).
pub fn available_encoders() -> Vec<EncoderInfo> {
    let mut v = vec![
        EncoderInfo {
            name: "pictures",
            formats: vec![
                VideoFormat::PngSeq,
                VideoFormat::TiffSeq,
                VideoFormat::ExrSeq,
            ],
            available: true,
            detail: "built in: PNG/TIFF 8 or 16 bit, OpenEXR float".into(),
        },
        EncoderInfo {
            name: "animated-pictures",
            formats: vec![VideoFormat::Gif, VideoFormat::Apng, VideoFormat::WebpAnim],
            available: true,
            detail: "built in: GIF (palette per frame), APNG and lossless animated WebP with alpha"
                .into(),
        },
        EncoderInfo {
            name: "rav1e",
            formats: vec![
                VideoFormat::Mp4Av1,
                VideoFormat::WebmAv1,
                VideoFormat::MkvAv1,
            ],
            available: true,
            detail:
                "built in: pure Rust AV1, 8/10 bit 4:2:0, alpha as a second stream in WebM/Matroska"
                    .into(),
        },
    ];
    v.push(EncoderInfo {
        name: "prores",
        formats: vec![VideoFormat::ProRes4444],
        available: cfg!(feature = "prores"),
        detail: if cfg!(feature = "prores") {
            "built in: ProRes 4444 with 16-bit alpha and PCM sound".into()
        } else {
            "left out of this build".into()
        },
    });
    #[cfg(feature = "nvenc")]
    {
        let caps = nvenc::probe();
        let mut formats = Vec::new();
        if caps.av1 {
            formats.push(VideoFormat::Mp4Av1);
        }
        if caps.h264 {
            formats.push(VideoFormat::Mp4H264);
        }
        if caps.hevc {
            formats.push(VideoFormat::Mp4Hevc);
        }
        v.push(EncoderInfo {
            name: "nvenc",
            available: !formats.is_empty(),
            formats,
            detail: caps.detail.clone(),
        });
    }
    let have = ffmpeg::program().is_some();
    for (name, enc, fmts, what) in [
        (
            "ffmpeg-vp9",
            "libvpx-vp9",
            vec![VideoFormat::WebmVp9],
            "VP9 WebM with alpha (libvpx)",
        ),
        (
            "ffmpeg-ffv1",
            "ffv1",
            vec![VideoFormat::MkvFfv1],
            "lossless FFV1 Matroska with alpha",
        ),
        (
            "ffmpeg-nvenc",
            "h264_nvenc",
            vec![VideoFormat::Mp4H264, VideoFormat::Mp4Hevc],
            "NVENC through ffmpeg",
        ),
        (
            "ffmpeg-vaapi",
            "h264_vaapi",
            vec![VideoFormat::Mp4H264],
            "H.264 on VA-API (Intel/AMD hardware)",
        ),
        (
            "ffmpeg-x264",
            "libx264",
            vec![VideoFormat::Mp4H264],
            "software H.264",
        ),
        (
            "ffmpeg-x265",
            "libx265",
            vec![VideoFormat::Mp4Hevc],
            "software HEVC",
        ),
    ] {
        let ok = have && ffmpeg::works(enc);
        let detail = if !have {
            "ffmpeg not found (install it, or set NORSEVECPIXEL_FFMPEG=/path/to/ffmpeg)".to_owned()
        } else if ok {
            format!("system ffmpeg: {what}")
        } else {
            format!("the system ffmpeg has no working {enc}")
        };
        v.push(EncoderInfo {
            name,
            formats: fmts,
            available: ok,
            detail,
        });
    }
    v
}

/// Whether `format` can be made on this machine now, and if not why (no probing of ffmpeg
/// encoders beyond the cached checks).
pub fn format_available(format: VideoFormat) -> Result<(), String> {
    match format {
        VideoFormat::ProRes4444 if !cfg!(feature = "prores") => {
            Err("ProRes is left out of this build".into())
        }
        VideoFormat::WebmVp9 | VideoFormat::MkvFfv1 => {
            let t = ffmpeg_target(format).ok_or("no ffmpeg target")?;
            ffmpeg::pick(t, false)
                .map(|_| ())
                .map_err(|why| format!("{} needs the system's ffmpeg: {why}", format.label()))
        }
        VideoFormat::Mp4H264 | VideoFormat::Mp4Hevc => {
            let (h264, hevc, _) = nvenc_caps();
            if (format == VideoFormat::Mp4H264 && h264) || (format == VideoFormat::Mp4Hevc && hevc)
            {
                return Ok(());
            }
            let t = ffmpeg_target(format).ok_or("no ffmpeg target")?;
            ffmpeg::pick(t, false).map(|_| ()).map_err(|why| {
                format!(
                    "{} is a patent-licensed format this program does not contain; it needs NVENC (NVIDIA driver) or the system's ffmpeg ({why})",
                    format.label()
                )
            })
        }
        _ => Ok(()),
    }
}

/// Renders and encodes. Blocks; `progress` is called after each frame is stored.
pub fn export_video(
    opts: &VideoOptions,
    source: &mut dyn FrameSource,
    mut progress: Option<&mut dyn FnMut(Progress)>,
) -> VideoResult<VideoReport> {
    let started = std::time::Instant::now();
    validate(opts)?;
    let mut report = match opts.format {
        VideoFormat::PngSeq | VideoFormat::TiffSeq | VideoFormat::ExrSeq => {
            export_sequence(opts, source, &mut progress)?
        }
        VideoFormat::Gif => export_gif(opts, source, &mut progress)?,
        VideoFormat::Apng => export_apng(opts, source, &mut progress)?,
        VideoFormat::WebpAnim => export_webp(opts, source, &mut progress)?,
        VideoFormat::ProRes4444 => export_prores(opts, source, &mut progress)?,
        VideoFormat::Mp4Av1 | VideoFormat::Mp4H264 | VideoFormat::Mp4Hevc => {
            export_mp4(opts, source, &mut progress)?
        }
        VideoFormat::WebmAv1 | VideoFormat::MkvAv1 => export_mkv_av1(opts, source, &mut progress)?,
        VideoFormat::WebmVp9 | VideoFormat::MkvFfv1 => {
            let t = ffmpeg_target(opts.format)
                .ok_or_else(|| VideoError::Invalid("not an ffmpeg format".into()))?;
            let e = ffmpeg::pick(t, false).map_err(|why| {
                VideoError::Unavailable(format!(
                    "{} needs the system's ffmpeg: {why}",
                    opts.format.label()
                ))
            })?;
            export_ffmpeg(opts, source, &mut progress, t, e, Vec::new())?
        }
    };
    add_sound(opts, &mut report)?;
    report.elapsed_seconds = started.elapsed().as_secs_f64();
    Ok(report)
}

/// Puts the sound in place for formats the muxers here cannot hold it in.
fn add_sound(o: &VideoOptions, report: &mut VideoReport) -> VideoResult<()> {
    let Some(sound) = &o.sound else { return Ok(()) };
    if report.format.stores_pcm() || report.encoder.starts_with("ffmpeg") {
        return Ok(());
    }
    let wav_bytes = || {
        let mut v = Vec::with_capacity(44 + sound.samples.len() * 2);
        v.extend_from_slice(&nvp_io::audio::encode_wav16(&[], 2, sound.rate)[..44]);
        let data = (sound.samples.len() * 2) as u32;
        v[4..8].copy_from_slice(&(36 + data).to_le_bytes());
        v[40..44].copy_from_slice(&data.to_le_bytes());
        for s in sound.samples.iter() {
            v.extend_from_slice(&s.to_le_bytes());
        }
        v
    };
    let sidecar = |report: &mut VideoReport, why: &str| -> VideoResult<()> {
        let wav = if report.format.is_sequence() {
            report.path.join(format!("{}.wav", o.stem))
        } else {
            report.path.with_extension("wav")
        };
        std::fs::write(&wav, wav_bytes()).map_err(error::io_err(&wav))?;
        report.notes.push(format!(
            "{why}; the sound was written next to it as {}.",
            wav.display()
        ));
        Ok(())
    };
    let in_video = matches!(
        report.format,
        VideoFormat::Mp4Av1 | VideoFormat::WebmAv1 | VideoFormat::Mp4H264 | VideoFormat::Mp4Hevc
    );
    if in_video && ffmpeg::program().is_some() {
        let tmp = {
            let mut s = report.path.as_os_str().to_owned();
            s.push(".sound.wav");
            PathBuf::from(s)
        };
        std::fs::write(&tmp, wav_bytes()).map_err(error::io_err(&tmp))?;
        let r = ffmpeg::add_sound(&report.path, &tmp);
        let _ = std::fs::remove_file(&tmp);
        match r {
            Ok(bytes) => {
                report.bytes = bytes;
                report.notes.push(format!(
                    "the sound was added by the system's ffmpeg ({})",
                    if report.format.extension() == Some("mp4") {
                        "AAC"
                    } else {
                        "Opus"
                    }
                ));
                Ok(())
            }
            Err(e) => sidecar(report, &format!("adding the sound failed ({e})")),
        }
    } else if in_video {
        sidecar(
            report,
            "this file type needs a compressed sound, which needs the system's ffmpeg",
        )
    } else {
        sidecar(
            report,
            &format!("{} has no sound track", report.format.label()),
        )
    }
}

fn validate(o: &VideoOptions) -> VideoResult<()> {
    if o.frame_count == 0 {
        return Err(VideoError::Invalid("nothing to export: 0 frames".into()));
    }
    if o.fps.num == 0 || o.fps.den == 0 {
        return Err(VideoError::Invalid("fps must be positive".into()));
    }
    if o.width == 0 || o.height == 0 || o.width > 16384 || o.height > 16384 {
        return Err(VideoError::Invalid(format!(
            "size {}x{} is out of range (1..=16384)",
            o.width, o.height
        )));
    }
    let picture = matches!(
        o.format,
        VideoFormat::Gif | VideoFormat::Apng | VideoFormat::WebpAnim
    );
    if o.format == VideoFormat::WebpAnim && (o.width > 16383 || o.height > 16383) {
        return Err(VideoError::Invalid(
            "animated WebP is at most 16383x16383 pixels".into(),
        ));
    }
    if !o.format.is_sequence() && !picture && (o.width < 16 || o.height < 16) {
        return Err(VideoError::Invalid(
            "video formats need at least 16x16 pixels".into(),
        ));
    }
    if o.prores_alpha_bits != 8 && o.prores_alpha_bits != 16 {
        return Err(VideoError::Invalid(
            "ProRes alpha bits must be 8 or 16".into(),
        ));
    }
    if o.bit_depth != 8 && o.bit_depth != 10 {
        return Err(VideoError::Invalid("bit depth must be 8 or 10".into()));
    }
    if let Some(ext) = o.format.extension().filter(|_| o.path.is_dir()) {
        return Err(VideoError::Invalid(format!(
            "{} is a folder; give a file name ending in .{ext}",
            o.path.display()
        )));
    }
    if let Some(s) = &o.sound
        && (s.rate == 0 || s.samples.len() % 2 != 0)
    {
        return Err(VideoError::Invalid(
            "the sound must be stereo with a rate".into(),
        ));
    }
    Ok(())
}

fn tick(progress: &mut Option<&mut dyn FnMut(Progress)>, done: u64, total: u64) {
    if let Some(cb) = progress.as_mut() {
        cb(Progress { done, total });
    }
}

fn new_report(
    o: &VideoOptions,
    format: VideoFormat,
    encoder: &str,
    bytes: u64,
    notes: Vec<String>,
) -> VideoReport {
    VideoReport {
        format,
        path: o.path.clone(),
        frames: o.frame_count,
        width: o.width,
        height: o.height,
        bytes,
        encoder: encoder.into(),
        elapsed_seconds: 0.0,
        notes,
    }
}

fn part_path(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(".part");
    PathBuf::from(s)
}

fn dims(o: &VideoOptions) -> (u32, u32, bool) {
    (o.width, o.height, o.format.wants_linear(o.deep))
}

/// Straight RGBA over the background when the export has no alpha (into `out`, reused).
fn straight_into(o: &VideoOptions, f: &Frame, out: &mut Vec<u8>) {
    out.clear();
    out.extend_from_slice(&f.rgba);
    if !o.alpha {
        let bg = o.background;
        for px in out.chunks_exact_mut(4) {
            let a = u32::from(px[3]);
            if a < 255 {
                let m = |c: u8, b: u8| {
                    ((u32::from(c) * a + u32::from(b) * (255 - a) + 127) / 255) as u8
                };
                px[0] = m(px[0], bg[0]);
                px[1] = m(px[1], bg[1]);
                px[2] = m(px[2], bg[2]);
            }
            px[3] = 255;
        }
    }
}

/// `stem_00012.png`: five digits (more when the frame number needs them).
pub fn sequence_name(stem: &str, number: i64, ext: &str) -> String {
    format!("{stem}_{number:05}.{ext}")
}

fn export_sequence(
    o: &VideoOptions,
    source: &mut dyn FrameSource,
    progress: &mut Option<&mut dyn FnMut(Progress)>,
) -> VideoResult<VideoReport> {
    std::fs::create_dir_all(&o.path).map_err(error::io_err(&o.path))?;
    let ext = match o.format {
        VideoFormat::TiffSeq => "tiff",
        VideoFormat::ExrSeq => "exr",
        _ => "png",
    };
    let total = o.frame_count;
    let bytes = AtomicU64::new(0);
    let options = nvp_io::ExportOptions {
        sixteen_bit: o.deep,
        ..Default::default()
    };
    pipeline::run(
        total,
        o.jobs,
        &o.cancel,
        source,
        dims(o),
        |i, f: &Frame, buf: &mut Vec<u8>| {
            let path = o
                .path
                .join(sequence_name(&o.stem, o.first_number + i as i64, ext));
            let part = part_path(&path);
            let written = if f.wants_linear() {
                let r = if o.format == VideoFormat::ExrSeq {
                    nvp_io::write_exr(&part, f.width, f.height, &f.linear)
                } else {
                    // The writers choose the format by the extension: write under the real
                    // name's extension in the part file's place.
                    let tmp = part.with_extension(format!("part.{ext}"));
                    let r = nvp_io::write_image_linear_with(
                        &tmp, f.width, f.height, &f.linear, &options,
                    );
                    if r.is_ok() {
                        let _ = std::fs::rename(&tmp, &part);
                    } else {
                        let _ = std::fs::remove_file(&tmp);
                    }
                    r
                };
                r.map_err(VideoError::Picture)
            } else {
                buf.clear();
                png_fast(f, buf)?;
                std::fs::write(&part, &buf[..]).map_err(error::io_err(&part))
            };
            if let Err(e) = written {
                let _ = std::fs::remove_file(&part);
                return Err(e);
            }
            std::fs::rename(&part, &path).map_err(error::io_err(&path))?;
            bytes.fetch_add(
                std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0),
                Ordering::Relaxed,
            );
            Ok(())
        },
        |i, _| {
            tick(progress, i + 1, total);
            Ok(())
        },
    )?;
    Ok(new_report(
        o,
        o.format,
        "built-in picture writers",
        bytes.load(Ordering::Relaxed),
        Vec::new(),
    ))
}

/// An 8-bit RGBA PNG with fast compression (sequences are big; speed over the last few percent).
fn png_fast(f: &Frame, out: &mut Vec<u8>) -> VideoResult<()> {
    let mut enc = png::Encoder::new(&mut *out, f.width, f.height);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_compression(png::Compression::Fast);
    let e = |e: png::EncodingError| VideoError::Encoder(format!("png: {e}"));
    let mut w = enc.write_header().map_err(e)?;
    w.write_image_data(&f.rgba).map_err(e)?;
    w.finish().map_err(e)
}

fn export_gif(
    o: &VideoOptions,
    source: &mut dyn FrameSource,
    progress: &mut Option<&mut dyn FnMut(Progress)>,
) -> VideoResult<VideoReport> {
    let part = part_path(&o.path);
    let file = std::fs::File::create(&part).map_err(error::io_err(&part))?;
    let mut g = nvp_io::animstream::GifStream::new(
        std::io::BufWriter::new(file),
        o.width,
        o.height,
        o.loops,
    )?;
    let secs = o.fps.frame_seconds();
    let total = o.frame_count;
    let (w, h) = (o.width, o.height);
    let r = pipeline::run(
        total,
        o.jobs,
        &o.cancel,
        source,
        dims(o),
        |_, f: &Frame, out: &mut (Vec<u8>, Option<nvp_io::animstream::GifFrame>)| {
            straight_into(o, f, &mut out.0);
            out.1 = Some(nvp_io::animstream::GifStream::<std::fs::File>::prepare(
                w, h, &mut out.0, 10,
            )?);
            Ok(())
        },
        |i, out| {
            if let Some(frame) = out.1.take() {
                g.push(frame, secs)?;
            }
            tick(progress, i + 1, total);
            Ok(())
        },
    );
    let finished = r
        .and_then(|()| g.finish().map_err(VideoError::Picture))
        .and_then(|mut f| std::io::Write::flush(&mut f).map_err(error::io_err(&part)));
    if let Err(e) = finished {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    std::fs::rename(&part, &o.path).map_err(error::io_err(&o.path))?;
    let bytes = std::fs::metadata(&o.path).map(|m| m.len()).unwrap_or(0);
    let mut notes = Vec::new();
    if o.fps.as_f64() > 50.0 {
        notes.push("GIF stores delays in 1/100 s and many viewers slow frames shorter than 2/100 s down; 25 or 30 fps is safer.".into());
    }
    Ok(new_report(
        o,
        VideoFormat::Gif,
        "GIF (palette per frame)",
        bytes,
        notes,
    ))
}

fn export_apng(
    o: &VideoOptions,
    source: &mut dyn FrameSource,
    progress: &mut Option<&mut dyn FnMut(Progress)>,
) -> VideoResult<VideoReport> {
    let total = o.frame_count;
    let n =
        u32::try_from(total).map_err(|_| VideoError::Invalid("too many frames for APNG".into()))?;
    let part = part_path(&o.path);
    let file = std::fs::File::create(&part).map_err(error::io_err(&part))?;
    let mut p = nvp_io::animstream::ApngStream::new(
        std::io::BufWriter::new(file),
        o.width,
        o.height,
        n,
        u32::from(o.loops),
    )?;
    let secs = o.fps.frame_seconds();
    let r = pipeline::run(
        total,
        o.jobs,
        &o.cancel,
        source,
        dims(o),
        |_, f: &Frame, out: &mut Vec<u8>| {
            straight_into(o, f, out);
            Ok(())
        },
        |i, px| {
            p.push(px, secs)?;
            tick(progress, i + 1, total);
            Ok(())
        },
    );
    if let Err(e) = r.and_then(|()| p.finish().map_err(VideoError::Picture)) {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    std::fs::rename(&part, &o.path).map_err(error::io_err(&o.path))?;
    let bytes = std::fs::metadata(&o.path).map(|m| m.len()).unwrap_or(0);
    Ok(new_report(o, VideoFormat::Apng, "APNG", bytes, Vec::new()))
}

fn export_webp(
    o: &VideoOptions,
    source: &mut dyn FrameSource,
    progress: &mut Option<&mut dyn FnMut(Progress)>,
) -> VideoResult<VideoReport> {
    let total = o.frame_count;
    let part = part_path(&o.path);
    let file = std::fs::File::create(&part).map_err(error::io_err(&part))?;
    let bg = if o.alpha {
        [0, 0, 0, 0]
    } else {
        [o.background[0], o.background[1], o.background[2], 255]
    };
    let mut w = nvp_io::animstream::WebpStream::new(
        std::io::BufWriter::new(file),
        o.width,
        o.height,
        o.loops,
        bg,
    )?;
    let secs = o.fps.frame_seconds();
    let r = pipeline::run(
        total,
        o.jobs,
        &o.cancel,
        source,
        dims(o),
        |_, f: &Frame, out: &mut Vec<u8>| {
            straight_into(o, f, out);
            Ok(())
        },
        |i, px| {
            w.push(px, secs)?;
            tick(progress, i + 1, total);
            Ok(())
        },
    );
    if let Err(e) = r.and_then(|()| w.finish().map_err(VideoError::Picture)) {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    std::fs::rename(&part, &o.path).map_err(error::io_err(&o.path))?;
    let bytes = std::fs::metadata(&o.path).map(|m| m.len()).unwrap_or(0);
    Ok(new_report(
        o,
        VideoFormat::WebpAnim,
        "lossless WebP",
        bytes,
        vec!["WebP is lossless here (no lossy WebP encoder exists in pure Rust).".to_owned()],
    ))
}

fn sound_spec(o: &VideoOptions) -> Option<(u32, u16, Arc<Vec<i16>>)> {
    o.sound.as_ref().map(|s| (s.rate, 2, s.samples.clone()))
}

#[cfg(feature = "prores")]
fn export_prores(
    o: &VideoOptions,
    source: &mut dyn FrameSource,
    progress: &mut Option<&mut dyn FnMut(Progress)>,
) -> VideoResult<VideoReport> {
    let settings = prores::ProResSettings {
        width: o.width,
        height: o.height,
        fps_num: o.fps.num,
        fps_den: o.fps.den,
        alpha: o.alpha,
        alpha_bits: o.prores_alpha_bits,
        quant_index: None,
        xq: o.prores_xq,
    };
    let spec = TrackSpec {
        container: Container::Mov,
        codec: Codec::ProRes {
            fourcc: prores::fourcc(&settings),
            alpha: o.alpha,
        },
        width: o.width,
        height: o.height,
        fps_num: o.fps.num,
        fps_den: o.fps.den,
        color: ColorTag::BT709,
        faststart: false,
        audio: sound_spec(o),
    };
    let mut mux = Muxer::create(&o.path, spec)?;
    let total = o.frame_count;
    let r = pipeline::run(
        total,
        o.jobs,
        &o.cancel,
        source,
        dims(o),
        |_, f: &Frame, out: &mut (Planes16, Vec<u8>, Vec<u8>)| {
            if o.alpha {
                out.1 = prores::encode_frame(&settings, &f.rgba, &mut out.0)?;
            } else {
                straight_into(o, f, &mut out.2);
                out.1 = prores::encode_frame(&settings, &out.2, &mut out.0)?;
            }
            Ok(())
        },
        |i, out| {
            mux.push(&out.1, true)?;
            tick(progress, i + 1, total);
            Ok(())
        },
    );
    finish_mux(
        o,
        mux,
        r,
        VideoFormat::ProRes4444,
        "ProRes 4444 (built in)",
        Vec::new(),
    )
}

#[cfg(not(feature = "prores"))]
fn export_prores(
    _: &VideoOptions,
    _: &mut dyn FrameSource,
    _: &mut Option<&mut dyn FnMut(Progress)>,
) -> VideoResult<VideoReport> {
    Err(VideoError::Unavailable(
        "ProRes is left out of this build".into(),
    ))
}

fn finish_mux(
    o: &VideoOptions,
    mux: Muxer,
    r: VideoResult<()>,
    format: VideoFormat,
    encoder: &str,
    notes: Vec<String>,
) -> VideoResult<VideoReport> {
    match r {
        Ok(()) => {
            let bytes = mux.finish()?;
            Ok(new_report(o, format, encoder, bytes, notes))
        }
        Err(e) => {
            drop(mux);
            let _ = std::fs::remove_file(part_path(&o.path));
            Err(e)
        }
    }
}

fn av1_settings(o: &VideoOptions, full_range: bool) -> av1::Av1Settings {
    av1::Av1Settings {
        width: o.width,
        height: o.height,
        fps_num: o.fps.num,
        fps_den: o.fps.den,
        crf: o.crf,
        speed: o.speed,
        bit_depth: o.bit_depth,
        threads: 0,
        full_range,
    }
}

fn export_mp4(
    o: &VideoOptions,
    source: &mut dyn FrameSource,
    progress: &mut Option<&mut dyn FnMut(Progress)>,
) -> VideoResult<VideoReport> {
    #[allow(unused_mut)]
    let mut notes = Vec::new();
    let format = o.format;
    #[cfg(feature = "nvenc")]
    if matches!(o.encoder, EncoderChoice::Auto | EncoderChoice::Nvenc) {
        let codec = nvenc::Codec::of(format);
        match nvenc::Session::open(&nvenc::Settings::from_options(o, codec)) {
            Ok(s) => return export_nvenc(o, source, progress, s, codec, notes),
            Err(e) => {
                if o.encoder == EncoderChoice::Nvenc {
                    return Err(VideoError::Unavailable(format!("NVENC: {e}")));
                }
                notes.push(format!("NVENC is not available ({e})."));
            }
        }
    }
    if o.encoder == EncoderChoice::Nvenc && !cfg!(feature = "nvenc") {
        return Err(VideoError::Unavailable(
            "NVENC is left out of this build".into(),
        ));
    }
    // H.264/HEVC without NVENC: the system's ffmpeg, or nothing (these encoders are never built in).
    if format != VideoFormat::Mp4Av1 || o.encoder == EncoderChoice::Ffmpeg {
        let target = ffmpeg_target(format).unwrap_or(ffmpeg::Target::H264);
        return match ffmpeg::pick_sized(target, o.width, o.height) {
            Ok(enc) => export_ffmpeg(o, source, progress, target, enc, notes),
            Err(why) => Err(VideoError::Unavailable(format!(
                "{} is a patent-licensed format this program does not contain; it needs NVENC (an NVIDIA driver) or the system's ffmpeg ({why}). AV1 MP4 is built in.",
                format.label()
            ))),
        };
    }
    let mut stream = av1::Av1Stream::new(&av1_settings(o, false))?;
    let spec = TrackSpec {
        container: Container::Mp4,
        codec: Codec::Av1 {
            av1c: stream.av1c().to_vec(),
        },
        width: o.width,
        height: o.height,
        fps_num: o.fps.num,
        fps_den: o.fps.den,
        color: ColorTag::BT709,
        faststart: true,
        audio: None,
    };
    let mut mux = Muxer::create(&o.path, spec)?;
    let total = o.frame_count;
    let (bits, bg) = (u32::from(o.bit_depth), o.background);
    let (w, h) = (o.width as usize, o.height as usize);
    let r = pipeline::run(
        total,
        o.jobs,
        &o.cancel,
        source,
        dims(o),
        |_, f: &Frame, planes: &mut Planes16| {
            color::rgba_to_yuv420(&f.rgba, w, h, bits, bg, false, planes);
            Ok(())
        },
        |i, planes| {
            stream.send(planes, &mut mux)?;
            tick(progress, i + 1, total);
            Ok(())
        },
    );
    let r = r.and_then(|()| stream.finish(&mut mux));
    finish_mux(o, mux, r, format, "rav1e (built in)", notes)
}

#[cfg(feature = "nvenc")]
fn export_nvenc(
    o: &VideoOptions,
    source: &mut dyn FrameSource,
    progress: &mut Option<&mut dyn FnMut(Progress)>,
    mut session: nvenc::Session,
    codec: nvenc::Codec,
    notes: Vec<String>,
) -> VideoResult<VideoReport> {
    let spec = TrackSpec {
        container: Container::Mp4,
        codec: session.codec_config()?,
        width: o.width,
        height: o.height,
        fps_num: o.fps.num,
        fps_den: o.fps.den,
        color: ColorTag::BT709,
        faststart: true,
        audio: None,
    };
    let mut mux = Muxer::create(&o.path, spec)?;
    let total = o.frame_count;
    let (bits, bg) = (u32::from(o.bit_depth), o.background);
    let (w, h) = (o.width as usize, o.height as usize);
    let r = pipeline::run(
        total,
        o.jobs,
        &o.cancel,
        source,
        dims(o),
        |_, f: &Frame, planes: &mut Planes16| {
            color::rgba_to_yuv420(&f.rgba, w, h, bits, bg, false, planes);
            Ok(())
        },
        |i, planes| {
            session.encode(planes, i, &mut |d, k| mux.push(d, k))?;
            tick(progress, i + 1, total);
            Ok(())
        },
    );
    let r = r.and_then(|()| session.finish(&mut |d, k| mux.push(d, k)));
    let name = format!("NVENC ({}, hardware)", codec.name());
    finish_mux(o, mux, r, o.format, &name, notes)
}

/// Collects encoded packets (the alpha stream's, to pair them with the colour stream's).
#[derive(Default)]
struct Packets(std::collections::VecDeque<(Vec<u8>, bool)>);

impl PacketSink for Packets {
    fn packet(&mut self, data: &[u8], key: bool) -> VideoResult<()> {
        self.0.push_back((data.to_vec(), key));
        Ok(())
    }
}

/// Where encoded frames go.
pub(crate) trait PacketSink {
    /// One encoded frame in decode order; `key` = sync sample.
    fn packet(&mut self, data: &[u8], key: bool) -> VideoResult<()>;
}

impl PacketSink for Muxer {
    fn packet(&mut self, data: &[u8], key: bool) -> VideoResult<()> {
        self.push(data, key)
    }
}

impl PacketSink for MkvMuxer {
    fn packet(&mut self, data: &[u8], key: bool) -> VideoResult<()> {
        self.push(data, key)
    }
}

/// Pairs the colour and alpha packets of the same frame and writes them as one block.
fn flush_pairs(color: &mut Packets, alpha: &mut Packets, mux: &mut MkvMuxer) -> VideoResult<()> {
    while !color.0.is_empty() && !alpha.0.is_empty() {
        let (Some((c, key)), Some((a, _))) = (color.0.pop_front(), alpha.0.pop_front()) else {
            break;
        };
        mux.push_with_alpha(&c, Some(&a), key)?;
    }
    Ok(())
}

fn export_mkv_av1(
    o: &VideoOptions,
    source: &mut dyn FrameSource,
    progress: &mut Option<&mut dyn FnMut(Progress)>,
) -> VideoResult<VideoReport> {
    let alpha = o.alpha;
    let mut stream = av1::Av1Stream::new(&av1_settings(o, false))?;
    let mut astream = if alpha {
        // The alpha picture: key frames at the same places as the colour stream (both encoders
        // get the same settings and see every frame), full range.
        Some(av1::Av1Stream::new(&av1_settings(o, true))?)
    } else {
        None
    };
    let doc = if o.format == VideoFormat::WebmAv1 {
        DocType::WebM
    } else {
        DocType::Matroska
    };
    let spec = MkvSpec {
        doc,
        codec_id: "V_AV1",
        codec_private: stream.av1c().to_vec(),
        width: o.width,
        height: o.height,
        fps_num: o.fps.num,
        fps_den: o.fps.den,
        frames: o.frame_count,
        alpha,
        audio: if doc == DocType::Matroska {
            sound_spec(o)
        } else {
            None
        },
    };
    let mut mux = MkvMuxer::create(&o.path, spec)?;
    let total = o.frame_count;
    let (bits, bg) = (u32::from(o.bit_depth), o.background);
    let (w, h) = (o.width as usize, o.height as usize);
    let mut cp = Packets::default();
    let mut ap = Packets::default();
    let r = pipeline::run(
        total,
        o.jobs,
        &o.cancel,
        source,
        dims(o),
        |_, f: &Frame, out: &mut (Planes16, Planes16)| {
            // With alpha the colour is not put over the background: a player that ignores the
            // alpha shows black where it is transparent, like other alpha videos.
            let bg = if alpha { [0, 0, 0] } else { bg };
            color::rgba_to_yuv420(&f.rgba, w, h, bits, bg, alpha, &mut out.0);
            if alpha {
                color::alpha_picture(&out.0, bits, &mut out.1);
            }
            Ok(())
        },
        |i, planes| {
            match astream.as_mut() {
                Some(a) => {
                    stream.send(&planes.0, &mut cp)?;
                    a.send(&planes.1, &mut ap)?;
                    flush_pairs(&mut cp, &mut ap, &mut mux)?;
                }
                None => stream.send(&planes.0, &mut mux)?,
            }
            tick(progress, i + 1, total);
            Ok(())
        },
    );
    let r = r.and_then(|()| match astream {
        Some(a) => {
            stream.finish(&mut cp)?;
            a.finish(&mut ap)?;
            flush_pairs(&mut cp, &mut ap, &mut mux)?;
            if cp.0.is_empty() && ap.0.is_empty() {
                Ok(())
            } else {
                Err(VideoError::Encoder(
                    "the colour and alpha streams gave different frame counts".into(),
                ))
            }
        }
        None => stream.finish(&mut mux),
    });
    match r {
        Ok(()) => {
            let bytes = mux.finish()?;
            let notes = if alpha {
                vec!["AV1 with alpha is stored like VP9 alpha (a second stream per frame); few players show it yet. For editors use ProRes 4444; for browsers VP9 WebM.".to_owned()]
            } else {
                Vec::new()
            };
            Ok(new_report(
                o,
                o.format,
                "rav1e (built in) + Matroska",
                bytes,
                notes,
            ))
        }
        Err(e) => {
            drop(mux);
            let _ = std::fs::remove_file(part_path(&o.path));
            Err(e)
        }
    }
}

/// The ffmpeg target of a format that needs ffmpeg.
pub(crate) fn ffmpeg_target(f: VideoFormat) -> Option<ffmpeg::Target> {
    match f {
        VideoFormat::WebmVp9 => Some(ffmpeg::Target::WebmVp9),
        VideoFormat::MkvFfv1 => Some(ffmpeg::Target::MkvFfv1),
        VideoFormat::Mp4H264 => Some(ffmpeg::Target::H264),
        VideoFormat::Mp4Hevc => Some(ffmpeg::Target::Hevc),
        _ => None,
    }
}

/// VP9 WebM, FFV1 MKV, or H.264/HEVC through the system's ffmpeg (`encoder` already checked).
fn export_ffmpeg(
    o: &VideoOptions,
    source: &mut dyn FrameSource,
    progress: &mut Option<&mut dyn FnMut(Progress)>,
    target: ffmpeg::Target,
    encoder: &'static str,
    notes: Vec<String>,
) -> VideoResult<VideoReport> {
    let alpha = o.alpha && matches!(target, ffmpeg::Target::WebmVp9 | ffmpeg::Target::MkvFfv1);
    // The sound goes in through a temporary WAV.
    let wav = match &o.sound {
        Some(s) => {
            let p = {
                let mut x = o.path.as_os_str().to_owned();
                x.push(".sound.wav");
                PathBuf::from(x)
            };
            let mut v = nvp_io::audio::encode_wav16(&[], 2, s.rate);
            let data = (s.samples.len() * 2) as u32;
            v[4..8].copy_from_slice(&(36 + data).to_le_bytes());
            v[40..44].copy_from_slice(&data.to_le_bytes());
            for x in s.samples.iter() {
                v.extend_from_slice(&x.to_le_bytes());
            }
            std::fs::write(&p, v).map_err(error::io_err(&p))?;
            Some(p)
        }
        None => None,
    };
    let s = ffmpeg::FfmpegSettings {
        target,
        encoder,
        width: o.width,
        height: o.height,
        fps_num: o.fps.num,
        fps_den: o.fps.den,
        crf: o.crf,
        speed: o.speed,
        alpha,
        ten_bit: o.bit_depth == 10,
        audio: wav.clone(),
    };
    let result = (|| {
        let mut job = ffmpeg::FfmpegJob::start(&o.path, &s)?;
        let total = o.frame_count;
        let mut oo = o.clone();
        oo.alpha = alpha;
        let r = pipeline::run(
            total,
            o.jobs,
            &o.cancel,
            source,
            dims(o),
            |_, f: &Frame, out: &mut Vec<u8>| {
                straight_into(&oo, f, out);
                Ok(())
            },
            |i, px| {
                job.push(px)?;
                tick(progress, i + 1, total);
                Ok(())
            },
        );
        match r {
            Ok(()) => job.finish(),
            Err(e) => {
                job.abort();
                Err(e)
            }
        }
    })();
    if let Some(w) = &wav {
        let _ = std::fs::remove_file(w);
    }
    let bytes = result?;
    let mut notes = notes;
    notes.push(format!("encoded by the system's ffmpeg ({encoder}); the file can differ slightly between ffmpeg versions."));
    let label = if encoder.ends_with("_nvenc") {
        format!("ffmpeg {encoder} (NVENC hardware)")
    } else {
        format!("ffmpeg {encoder}")
    };
    Ok(new_report(o, o.format, &label, bytes, notes))
}

/// A running export on its own thread.
pub struct ExportJob {
    handle: Option<std::thread::JoinHandle<VideoResult<VideoReport>>>,
    done: Arc<AtomicU64>,
    total: u64,
    cancel: Arc<AtomicBool>,
    started: std::time::Instant,
}

impl ExportJob {
    /// (frames done, total).
    pub fn progress(&self) -> (u64, u64) {
        (self.done.load(Ordering::Relaxed), self.total)
    }

    /// Seconds left, from the speed so far (`None` before the first frames).
    pub fn eta_seconds(&self) -> Option<f64> {
        let done = self.done.load(Ordering::Relaxed);
        let t = self.started.elapsed().as_secs_f64();
        (done >= 2 && t > 0.2).then(|| t / done as f64 * (self.total.saturating_sub(done)) as f64)
    }

    /// Frames per second so far.
    pub fn frames_per_second(&self) -> f64 {
        let t = self.started.elapsed().as_secs_f64();
        if t <= 0.0 {
            0.0
        } else {
            self.done.load(Ordering::Relaxed) as f64 / t
        }
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub fn is_finished(&self) -> bool {
        self.handle
            .as_ref()
            .is_none_or(std::thread::JoinHandle::is_finished)
    }

    /// Waits for the result.
    pub fn join(mut self) -> VideoResult<VideoReport> {
        match self.handle.take() {
            Some(h) => h
                .join()
                .unwrap_or_else(|_| Err(VideoError::Encoder("the export thread crashed".into()))),
            None => Err(VideoError::Cancelled),
        }
    }
}

/// Starts [`export_video`] on a new thread with `make_source` building the source there (a GPU
/// source must be made on the thread that uses it).
pub fn spawn_export<F>(mut opts: VideoOptions, make_source: F) -> ExportJob
where
    F: FnOnce() -> Result<Box<dyn FrameSource>, String> + Send + 'static,
{
    let cancel = opts.cancel.clone().unwrap_or_default();
    opts.cancel = Some(cancel.clone());
    let done = Arc::new(AtomicU64::new(0));
    let total = opts.frame_count;
    let d2 = done.clone();
    let handle = std::thread::Builder::new()
        .name("video-export".into())
        .spawn(move || {
            let mut source = make_source().map_err(VideoError::Unavailable)?;
            let mut cb = |p: Progress| d2.store(p.done, Ordering::Relaxed);
            export_video(&opts, source.as_mut(), Some(&mut cb))
        });
    ExportJob {
        handle: handle.ok(),
        done,
        total,
        cancel,
        started: std::time::Instant::now(),
    }
}

/// Default output path: `name` + the format's extension, or `name` (a folder) for sequences.
pub fn default_output_path(dir: &Path, name: &str, format: VideoFormat) -> PathBuf {
    match format.extension() {
        Some(ext) => dir.join(format!("{name}.{ext}")),
        None => dir.join(name),
    }
}

#[cfg(test)]
mod tests;
