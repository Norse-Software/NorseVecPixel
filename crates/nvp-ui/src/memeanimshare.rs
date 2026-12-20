#![allow(clippy::chunks_exact_to_as_chunks)]
//! Share presets for ANIMATED memes and stickers: a target's size rule, format, frame rate,
//! length and byte limit, and the one function that renders an animation for it.
//!
//! The frames are composed once (on the graphics card when there is one, else by the reference
//! compositor: `renderqueue::frame_source`), cut to the target's size and kept as 8-bit pictures.
//! The byte limit is then met by `exportsize::fit_under` over a LADDER of settings, from the
//! smallest and roughest to the best: picture size, frames per second (every second or third
//! frame) and colour steps (a coarser palette makes lossless animation formats and GIF much
//! smaller) for the picture formats, quality (and the same size and rate steps) for the video
//! formats. Targets whose size is fixed by the service (sticker sizes) never change size, only
//! rate, colours or quality.
//!
//! The figures are DEFAULTS. Targets marked `confirmed: false` are not from a service's own
//! documentation; the others come from the services' published sticker rules and should still be
//! checked before relying on them. Telegram's video sticker rule and WhatsApp's animated rule are
//! the ones taken from the research notes; WhatsApp wants a lossy WebP, and the animated WebP this
//! program writes is lossless, so the file may be bigger than the service likes and a note says so.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use nvp_core::Document;
use nvp_video::{Frame, FrameSource, VideoFormat, VideoOptions};

use crate::exportsize::{self, Estimate, Method};
use crate::memeshare::{SizeRule, sizes};
use crate::renderqueue::{GpuShare, frame_source};

/// The file kinds the targets use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Gif,
    Apng,
    Webp,
    /// WebM with VP9 (needs the system's ffmpeg).
    WebmVp9,
    /// MP4: H.264 through the graphics card's encoder or the system's ffmpeg when there is one,
    /// else AV1.
    Mp4,
}

impl Kind {
    /// The format that really gets written on this machine.
    pub fn video(self) -> VideoFormat {
        match self {
            Kind::Gif => VideoFormat::Gif,
            Kind::Apng => VideoFormat::Apng,
            Kind::Webp => VideoFormat::WebpAnim,
            Kind::WebmVp9 => VideoFormat::WebmVp9,
            Kind::Mp4 => {
                if nvp_video::format_available(VideoFormat::Mp4H264).is_ok() {
                    VideoFormat::Mp4H264
                } else {
                    VideoFormat::Mp4Av1
                }
            }
        }
    }

    /// Whether the size of the file follows a quality number (video) rather than colour steps.
    pub fn is_video(self) -> bool {
        matches!(self, Kind::WebmVp9 | Kind::Mp4)
    }

    pub fn extension(self) -> &'static str {
        match self {
            Kind::Gif => "gif",
            Kind::Apng => "png",
            Kind::Webp => "webp",
            Kind::WebmVp9 => "webm",
            Kind::Mp4 => "mp4",
        }
    }
}

/// One animated share target.
#[derive(Clone, Copy, Debug)]
pub struct AnimTarget {
    pub id: &'static str,
    pub label: &'static str,
    pub kind: Kind,
    pub size: SizeRule,
    /// Largest file, in bytes (decimal units).
    pub limit: Option<u64>,
    /// Longest animation, in seconds (longer ones are cut).
    pub max_seconds: Option<f64>,
    /// Most frames per second.
    pub max_fps: u32,
    /// Whether the animation keeps its transparency.
    pub alpha: bool,
    /// True when the figures come from the service's published rules; false for plain defaults.
    pub confirmed: bool,
    pub note: &'static str,
}

impl AnimTarget {
    /// True when the service fixes the picture size, so the search never changes it.
    pub fn fixed_size(&self) -> bool {
        matches!(self.size, SizeRule::LongSide(_) | SizeRule::Square(_))
    }
}

/// Every target, in the order they are listed.
pub const TARGETS: &[AnimTarget] = &[
    AnimTarget {
        id: "chat",
        label: "Chat (GIF, under 5 MB)",
        kind: Kind::Gif,
        size: SizeRule::MaxSide(480),
        limit: Some(5_000_000),
        max_seconds: None,
        max_fps: 25,
        alpha: false,
        confirmed: false,
        note: "A default for chat apps that limit animated pictures; the 5 MB figure is not from a service's rules.",
    },
    AnimTarget {
        id: "x",
        label: "X post (GIF, under 15 MB)",
        kind: Kind::Gif,
        size: SizeRule::MaxSide(720),
        limit: Some(15_000_000),
        max_seconds: None,
        max_fps: 25,
        alpha: false,
        confirmed: true,
        note: "The published limit for an animated GIF is 15 MB; one secondary source says the mobile apps stop at 5 MB.",
    },
    AnimTarget {
        id: "telegram_sticker",
        label: "Telegram video sticker (WebM VP9, 512 px, under 256 KB, 3 s)",
        kind: Kind::WebmVp9,
        size: SizeRule::LongSide(512),
        limit: Some(256_000),
        max_seconds: Some(3.0),
        max_fps: 30,
        alpha: true,
        confirmed: true,
        note: "One side exactly 512 px, at most 256 KB, 3 s, 30 frames per second, no sound; looping is recommended. Needs the system's ffmpeg for VP9.",
    },
    AnimTarget {
        id: "whatsapp_sticker",
        label: "WhatsApp animated sticker (WebP, 512 x 512, under 500 KB)",
        kind: Kind::Webp,
        size: SizeRule::Square(512),
        limit: Some(500_000),
        max_seconds: Some(10.0),
        max_fps: 20,
        alpha: true,
        confirmed: false,
        note: "WhatsApp wants a lossy animated WebP of at most 500 KB. This program writes a lossless animated WebP, made smaller by fewer colour steps and frames; the length and rate figures are defaults, not from the service.",
    },
    AnimTarget {
        id: "discord_sticker",
        label: "Discord sticker (APNG, 320 x 320, under 512 KB)",
        kind: Kind::Apng,
        size: SizeRule::Square(320),
        limit: Some(512_000),
        max_seconds: Some(5.0),
        max_fps: 20,
        alpha: true,
        confirmed: false,
        note: "Exactly 320 x 320 px, at most 512 KB. The 5 s length is a default, not from the service.",
    },
    AnimTarget {
        id: "gif",
        label: "GIF (original size)",
        kind: Kind::Gif,
        size: SizeRule::MaxSide(1080),
        limit: None,
        max_seconds: None,
        max_fps: 30,
        alpha: true,
        confirmed: true,
        note: "A looping animated GIF, at most 1080 px on the long side.",
    },
    AnimTarget {
        id: "webp",
        label: "Animated WebP (original size)",
        kind: Kind::Webp,
        size: SizeRule::MaxSide(1080),
        limit: None,
        max_seconds: None,
        max_fps: 30,
        alpha: true,
        confirmed: true,
        note: "A lossless animated WebP, at most 1080 px on the long side.",
    },
    AnimTarget {
        id: "apng",
        label: "Animated PNG (original size)",
        kind: Kind::Apng,
        size: SizeRule::MaxSide(1080),
        limit: None,
        max_seconds: None,
        max_fps: 30,
        alpha: true,
        confirmed: true,
        note: "A lossless animated PNG, at most 1080 px on the long side.",
    },
    AnimTarget {
        id: "mp4",
        label: "Video (MP4)",
        kind: Kind::Mp4,
        size: SizeRule::MaxSide(1080),
        limit: None,
        max_seconds: None,
        max_fps: 30,
        alpha: false,
        confirmed: true,
        note: "H.264 when the graphics card or the system's ffmpeg has an encoder, else AV1.",
    },
];

/// The ids, for a schema (same order as `TARGETS`).
pub const IDS: &[&str] = &[
    "chat",
    "x",
    "telegram_sticker",
    "whatsapp_sticker",
    "discord_sticker",
    "gif",
    "webp",
    "apng",
    "mp4",
];

/// The target with this id.
pub fn target(id: &str) -> Option<&'static AnimTarget> {
    TARGETS.iter().find(|t| t.id == id)
}

/// One rung of the search ladder.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rung {
    /// Share of the picture size (1 = as the target says).
    pub scale: f32,
    /// Every n-th frame is kept.
    pub every: u32,
    /// Colour steps per channel (256 = all).
    pub levels: u16,
    /// Video quality, 0 (best) .. 63.
    pub crf: u8,
}

const fn r(scale: f32, every: u32, levels: u16, crf: u8) -> Rung {
    Rung {
        scale,
        every,
        levels,
        crf,
    }
}

const PICTURE: &[Rung] = &[
    r(0.30, 3, 24, 0),
    r(0.40, 3, 32, 0),
    r(0.50, 3, 48, 0),
    r(0.50, 2, 64, 0),
    r(0.60, 2, 96, 0),
    r(0.70, 2, 128, 0),
    r(0.80, 2, 160, 0),
    r(0.90, 2, 192, 0),
    r(1.00, 2, 224, 0),
    r(1.00, 1, 256, 0),
];

const PICTURE_FIXED: &[Rung] = &[
    r(1.0, 3, 12, 0),
    r(1.0, 3, 16, 0),
    r(1.0, 3, 24, 0),
    r(1.0, 3, 32, 0),
    r(1.0, 2, 48, 0),
    r(1.0, 2, 64, 0),
    r(1.0, 2, 96, 0),
    r(1.0, 2, 128, 0),
    r(1.0, 1, 192, 0),
    r(1.0, 1, 256, 0),
];

const VIDEO: &[Rung] = &[
    r(0.50, 3, 256, 56),
    r(0.60, 2, 256, 52),
    r(0.75, 2, 256, 46),
    r(0.85, 1, 256, 42),
    r(1.00, 1, 256, 36),
    r(1.00, 1, 256, 30),
    r(1.00, 1, 256, 24),
    r(1.00, 1, 256, 18),
];

const VIDEO_FIXED: &[Rung] = &[
    r(1.0, 3, 256, 58),
    r(1.0, 2, 256, 54),
    r(1.0, 2, 256, 50),
    r(1.0, 1, 256, 46),
    r(1.0, 1, 256, 42),
    r(1.0, 1, 256, 38),
    r(1.0, 1, 256, 34),
    r(1.0, 1, 256, 30),
    r(1.0, 1, 256, 24),
];

/// The search ladder of a target, smallest file first.
pub fn ladder(t: &AnimTarget) -> &'static [Rung] {
    match (t.kind.is_video(), t.fixed_size()) {
        (false, false) => PICTURE,
        (false, true) => PICTURE_FIXED,
        (true, false) => VIDEO,
        (true, true) => VIDEO_FIXED,
    }
}

/// Frames kept in memory, in total pixels (about 500 MB of RGBA8).
const MEMORY_PIXELS: u64 = 125_000_000;

/// The size of the kept pictures for a canvas of `canvas` pixels: the size after the target's
/// rule (`memeshare::sizes`), made smaller (never for a fixed size) when `count` frames of it would
/// not fit the memory budget. Returns the resized picture and the final canvas.
pub fn kept_size(t: &AnimTarget, canvas: (u32, u32), count: u64) -> ((u32, u32), (u32, u32)) {
    let (mut resized, mut fin) = sizes(t.size, canvas.0, canvas.1);
    let px = u64::from(fin.0) * u64::from(fin.1) * count.max(1);
    if px > MEMORY_PIXELS && !t.fixed_size() {
        let k = (MEMORY_PIXELS as f64 / px as f64).sqrt();
        let shrink = |v: u32| ((f64::from(v) * k).round() as u32).max(2);
        resized = (shrink(resized.0), shrink(resized.1));
        fin = resized;
    }
    if t.kind.is_video() {
        // Video wants even sides.
        let even = |v: u32| (v & !1).max(16);
        resized = (even(resized.0), even(resized.1));
        fin = (even(fin.0), even(fin.1));
    }
    (resized, fin)
}

/// The picture size of a rung: the kept size scaled, even for video, at least 16 px for
/// video and 2 px for pictures; fixed targets keep their size.
pub fn rung_size(t: &AnimTarget, fin: (u32, u32), rung: &Rung) -> (u32, u32) {
    if t.fixed_size() || (rung.scale - 1.0).abs() < 1e-6 {
        return fin;
    }
    let one = |v: u32| {
        let s = (f64::from(v) * f64::from(rung.scale)).round() as u32;
        if t.kind.is_video() {
            (s & !1).max(16)
        } else {
            s.max(2)
        }
    };
    (one(fin.0), one(fin.1))
}

/// Scales straight-alpha RGBA8 pixels from `from` to `to`: an area average on premultiplied colour
/// when shrinking, bilinear when enlarging. `out` is filled (it must be `to.0 * to.1 * 4` long).
pub fn scale_rgba8(src: &[u8], from: (u32, u32), to: (u32, u32), out: &mut [u8]) {
    let (sw, sh) = (from.0 as usize, from.1 as usize);
    let (tw, th) = (to.0 as usize, to.1 as usize);
    if src.len() != sw * sh * 4 || out.len() != tw * th * 4 || sw == 0 || sh == 0 {
        return;
    }
    if (sw, sh) == (tw, th) {
        out.copy_from_slice(src);
        return;
    }
    let shrink = tw <= sw && th <= sh;
    let (kx, ky) = (sw as f32 / tw as f32, sh as f32 / th as f32);
    for y in 0..th {
        for x in 0..tw {
            let o = (y * tw + x) * 4;
            if shrink {
                let (x0, x1) = (
                    (x as f32 * kx).floor() as usize,
                    (((x + 1) as f32 * kx).ceil() as usize).min(sw).max(1),
                );
                let (y0, y1) = (
                    (y as f32 * ky).floor() as usize,
                    (((y + 1) as f32 * ky).ceil() as usize).min(sh).max(1),
                );
                let (mut r, mut g, mut b, mut a, mut n) = (0f32, 0f32, 0f32, 0f32, 0f32);
                for yy in y0..y1.max(y0 + 1).min(sh) {
                    for xx in x0..x1.max(x0 + 1).min(sw) {
                        let p = (yy * sw + xx) * 4;
                        let al = f32::from(src[p + 3]);
                        r += f32::from(src[p]) * al;
                        g += f32::from(src[p + 1]) * al;
                        b += f32::from(src[p + 2]) * al;
                        a += al;
                        n += 1.0;
                    }
                }
                if a > 0.0 {
                    out[o] = (r / a).round() as u8;
                    out[o + 1] = (g / a).round() as u8;
                    out[o + 2] = (b / a).round() as u8;
                    out[o + 3] = (a / n).round() as u8;
                } else {
                    out[o..o + 4].copy_from_slice(&[0, 0, 0, 0]);
                }
            } else {
                let fx = ((x as f32 + 0.5) * kx - 0.5).clamp(0.0, (sw - 1) as f32);
                let fy = ((y as f32 + 0.5) * ky - 0.5).clamp(0.0, (sh - 1) as f32);
                let (x0, y0) = (fx.floor() as usize, fy.floor() as usize);
                let (x1, y1) = ((x0 + 1).min(sw - 1), (y0 + 1).min(sh - 1));
                let (wx, wy) = (fx - x0 as f32, fy - y0 as f32);
                let mut acc = [0f32; 4];
                let mut asum = 0f32;
                for (xx, yy, w) in [
                    (x0, y0, (1.0 - wx) * (1.0 - wy)),
                    (x1, y0, wx * (1.0 - wy)),
                    (x0, y1, (1.0 - wx) * wy),
                    (x1, y1, wx * wy),
                ] {
                    let p = (yy * sw + xx) * 4;
                    let al = f32::from(src[p + 3]);
                    for c in 0..3 {
                        acc[c] += f32::from(src[p + c]) * al * w;
                    }
                    asum += al * w;
                }
                if asum > 0.0 {
                    out[o] = (acc[0] / asum).round() as u8;
                    out[o + 1] = (acc[1] / asum).round() as u8;
                    out[o + 2] = (acc[2] / asum).round() as u8;
                    out[o + 3] = asum.round() as u8;
                } else {
                    out[o..o + 4].copy_from_slice(&[0, 0, 0, 0]);
                }
            }
        }
    }
}

/// A table that maps a channel value to the nearest of `levels` evenly spaced steps.
pub fn posterize_table(levels: u16) -> [u8; 256] {
    let mut t = [0u8; 256];
    let l = levels.clamp(2, 256);
    for (v, slot) in t.iter_mut().enumerate() {
        if l >= 256 {
            *slot = v as u8;
        } else {
            let step = f32::from(l - 1);
            *slot = ((v as f32 * step / 255.0).round() * 255.0 / step).round() as u8;
        }
    }
    t
}

/// The frames of an animation, cut to the target's final size and kept as RGBA8 (straight
/// alpha; transparent parts already put on white for targets without transparency).
#[derive(Debug)]
pub struct Frames {
    pub size: (u32, u32),
    pub frames: Vec<Vec<u8>>,
}

/// Takes `count` frames from `source` (canvas `canvas`) and keeps them at the target's size.
pub fn collect(
    t: &AnimTarget,
    source: &mut dyn FrameSource,
    canvas: (u32, u32),
    count: u64,
    cancel: &AtomicBool,
) -> Result<Frames, String> {
    let (resized, fin) = kept_size(t, canvas, count);
    let mut frames = Vec::with_capacity(count as usize);
    let mut frame = Frame::new(canvas.0, canvas.1, false);
    let mut shrunk = vec![0u8; resized.0 as usize * resized.1 as usize * 4];
    for i in 0..count {
        if cancel.load(Ordering::Relaxed) {
            return Err("the export was stopped".into());
        }
        source.render(i, &mut frame)?;
        scale_rgba8(&frame.rgba, canvas, resized, &mut shrunk);
        let mut out = vec![0u8; fin.0 as usize * fin.1 as usize * 4];
        if resized == fin {
            out.copy_from_slice(&shrunk);
        } else {
            let (ox, oy) = ((fin.0 - resized.0) / 2, (fin.1 - resized.1) / 2);
            for y in 0..resized.1 as usize {
                let from = y * resized.0 as usize * 4;
                let to = ((oy as usize + y) * fin.0 as usize + ox as usize) * 4;
                let n = resized.0 as usize * 4;
                out[to..to + n].copy_from_slice(&shrunk[from..from + n]);
            }
        }
        if !t.alpha {
            for p in out.chunks_exact_mut(4) {
                let a = u32::from(p[3]);
                for c in &mut p[..3] {
                    *c = ((u32::from(*c) * a + 255 * (255 - a) + 127) / 255) as u8;
                }
                p[3] = 255;
            }
        }
        frames.push(out);
    }
    Ok(Frames { size: fin, frames })
}

/// The frames of a rung, handed to the encoder.
struct Candidate {
    frames: Arc<Frames>,
    size: (u32, u32),
    every: u32,
    table: Option<[u8; 256]>,
}

impl FrameSource for Candidate {
    fn render(&mut self, index: u64, out: &mut Frame) -> Result<(), String> {
        let n = (index as usize * self.every as usize).min(self.frames.frames.len() - 1);
        let src = &self.frames.frames[n];
        out.width = self.size.0;
        out.height = self.size.1;
        out.rgba
            .resize(self.size.0 as usize * self.size.1 as usize * 4, 0);
        scale_rgba8(src, self.frames.size, self.size, &mut out.rgba);
        if let Some(t) = &self.table {
            for p in out.rgba.chunks_exact_mut(4) {
                p[0] = t[usize::from(p[0])];
                p[1] = t[usize::from(p[1])];
                p[2] = t[usize::from(p[2])];
            }
        }
        Ok(())
    }
}

/// An animation rendered for a target.
#[derive(Debug)]
pub struct AnimShared {
    pub path: PathBuf,
    pub bytes: u64,
    pub format: VideoFormat,
    pub width: u32,
    pub height: u32,
    pub frames: u64,
    /// Frames per second of the file.
    pub fps: f64,
    /// What the search chose, in words.
    pub setting: String,
    /// False when the file is over the target's byte limit even at the lowest setting.
    pub fits: bool,
    pub notes: Vec<String>,
    /// Seconds spent encoding all the candidates and the final file.
    pub seconds: f64,
}

/// What `render` needs besides the frames.
#[derive(Clone, Debug)]
pub struct RenderSpec {
    /// The document's frame rate.
    pub fps: nvp_core::anim::Fps,
    /// Play forever (else once).
    pub looped: bool,
    pub path: PathBuf,
    /// A byte limit that replaces the target's (None = the target's own).
    pub limit: Option<u64>,
}

fn video_options(
    t: &AnimTarget,
    spec: &RenderSpec,
    rung: &Rung,
    size: (u32, u32),
    count: u64,
    path: &Path,
) -> VideoOptions {
    let fps = nvp_video::Fps {
        num: spec.fps.num,
        den: spec.fps.den * rung.every.max(1),
    };
    let mut o = VideoOptions::new(t.kind.video(), path, size.0, size.1, fps, count);
    o.alpha = t.alpha;
    o.background = [255, 255, 255];
    o.loops = if spec.looped { 0 } else { 1 };
    o.speed = 10;
    if t.kind.is_video() {
        o.crf = rung.crf;
    }
    o
}

/// The least `every` that keeps `fps` at most `max`.
pub fn least_every(fps: nvp_core::anim::Fps, max: u32) -> u32 {
    let f = fps.as_f64();
    if f <= f64::from(max) {
        1
    } else {
        (f / f64::from(max)).ceil() as u32
    }
}

/// Renders `frames` for `t` into `spec.path`: encodes the rungs the byte limit search asks for,
/// then writes the best one that fits (the lowest rung when none does). `cancel` stops it between
/// candidates.
pub fn render(
    t: &AnimTarget,
    frames: Arc<Frames>,
    spec: &RenderSpec,
    scratch: &Path,
    cancel: &Arc<AtomicBool>,
) -> Result<AnimShared, String> {
    if frames.frames.is_empty() {
        return Err("there are no frames to export".into());
    }
    nvp_video::format_available(t.kind.video())?;
    let started = Instant::now();
    let min_every = least_every(spec.fps, t.max_fps);
    let rungs: Vec<Rung> = ladder(t)
        .iter()
        .map(|r| Rung {
            every: r.every.max(min_every),
            ..*r
        })
        .collect();
    let mut notes = Vec::new();
    if min_every > 1 {
        notes.push(format!(
            "The animation runs at {:.0} frames per second; the target allows {}, so one frame in {} is kept.",
            spec.fps.as_f64(),
            t.max_fps,
            min_every
        ));
    }
    if !t.confirmed {
        notes
            .push("Some figures of this target are defaults, not from the service's rules.".into());
    }
    if t.id == "whatsapp_sticker" {
        notes.push(t.note.to_string());
    }
    if t.kind == Kind::Mp4 {
        notes.push(format!("Written with {}.", t.kind.video().label()));
    }
    let ext = t.kind.video().extension().unwrap_or("bin");
    let mut done: Vec<Option<(PathBuf, u64, u64)>> = vec![None; rungs.len()];
    let encode = |i: usize, done: &mut Vec<Option<(PathBuf, u64, u64)>>| -> Result<u64, String> {
        if let Some((_, bytes, _)) = &done[i] {
            return Ok(*bytes);
        }
        let rung = &rungs[i];
        let size = rung_size(t, frames.size, rung);
        let count = (frames.frames.len() as u64).div_ceil(u64::from(rung.every.max(1)));
        let path = scratch.join(format!("cand-{i}.{ext}"));
        let mut opts = video_options(t, spec, rung, size, count, &path);
        opts.cancel = Some(cancel.clone());
        let mut src = Candidate {
            frames: frames.clone(),
            size,
            every: rung.every.max(1),
            table: (rung.levels < 256).then(|| posterize_table(rung.levels)),
        };
        let report = nvp_video::export_video(&opts, &mut src, None).map_err(|e| e.to_string())?;
        done[i] = Some((path, report.bytes, count));
        Ok(report.bytes)
    };
    let top = rungs.len() - 1;
    let limit = spec.limit.or(t.limit);
    let (chosen, fits) = match limit {
        None => (top, true),
        Some(limit) => {
            let mut probe = |v: u16| -> Option<Result<Estimate, String>> {
                if cancel.load(Ordering::Relaxed) {
                    return None;
                }
                Some(encode(usize::from(v), &mut done).map(|bytes| Estimate {
                    bytes,
                    method: Method::Exact,
                    encoded_pixels: 0,
                }))
            };
            let found = exportsize::fit_under(limit, 0, top as u16, &mut probe)
                .ok_or("the export was stopped")??;
            (usize::from(found.value), found.fits)
        }
    };
    encode(chosen, &mut done)?;
    let (cand, bytes, count) = done[chosen].clone().ok_or("the export produced no file")?;
    // Written next to the destination and renamed, so a stopped export leaves no half file.
    let part = spec.path.with_file_name(format!(
        ".part-{}",
        spec.path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    ));
    std::fs::copy(&cand, &part).map_err(|e| format!("cannot write the file: {e}"))?;
    if let Err(e) = std::fs::rename(&part, &spec.path) {
        let _ = std::fs::remove_file(&part);
        return Err(format!("cannot write the file: {e}"));
    }
    let rung = rungs[chosen];
    let size = rung_size(t, frames.size, &rung);
    let setting = if t.kind.is_video() {
        format!(
            "{:.0} % size, {:.0} frames per second, quality {}",
            rung.scale * 100.0,
            spec.fps.as_f64() / f64::from(rung.every),
            63 - u32::from(rung.crf)
        )
    } else {
        format!(
            "{:.0} % size, {:.0} frames per second, {} colour steps",
            rung.scale * 100.0,
            spec.fps.as_f64() / f64::from(rung.every),
            rung.levels
        )
    };
    if !fits {
        notes.push(format!(
            "Even at the lowest setting the file is {bytes} bytes, over the limit of {}.",
            limit.unwrap_or(0)
        ));
    }
    Ok(AnimShared {
        path: spec.path.clone(),
        bytes,
        format: t.kind.video(),
        width: size.0,
        height: size.1,
        frames: count,
        fps: spec.fps.as_f64() / f64::from(rung.every),
        setting,
        fits,
        notes,
        seconds: started.elapsed().as_secs_f64(),
    })
}

/// Everything an animated export needs, made on the UI thread and run anywhere.
pub struct Job {
    pub doc: Document,
    pub gpu: Option<GpuShare>,
    pub target: &'static AnimTarget,
    pub path: PathBuf,
    pub first: i64,
    pub count: u64,
    pub looped: bool,
    /// A byte limit that replaces the target's (None = the target's own).
    pub limit: Option<u64>,
}

impl std::fmt::Debug for Job {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Job")
            .field("target", &self.target.id)
            .field("path", &self.path)
            .field("count", &self.count)
            .finish()
    }
}

impl Job {
    /// Composes the frames and writes the file. Blocks; run it on a worker thread.
    pub fn run(self, cancel: Arc<AtomicBool>) -> Result<AnimShared, String> {
        let t = self.target;
        nvp_video::format_available(t.kind.video())?;
        let canvas = self.doc.canvas_size();
        let fps = self.doc.anim().setup.fps;
        let mut count = self.count;
        if let Some(s) = t.max_seconds {
            count = count.min((fps.as_f64() * s).floor().max(1.0) as u64);
        }
        let scratch =
            nvp_guard::child::Scratch::new("norsevecpixel-meme-anim").map_err(|e| e.to_string())?;
        let mut src = frame_source(self.gpu, self.doc, self.first, count, false)?;
        let frames = collect(t, src.as_mut(), canvas, count, &cancel)?;
        drop(src);
        let spec = RenderSpec {
            fps,
            looped: self.looped,
            path: self.path,
            limit: self.limit,
        };
        let mut out = render(t, Arc::new(frames), &spec, scratch.path(), &cancel)?;
        if count < self.count {
            out.notes.push(format!(
                "Cut to {:.1} seconds, the longest this target takes.",
                t.max_seconds.unwrap_or(0.0)
            ));
        }
        Ok(out)
    }
}

impl crate::app::Ui {
    /// Prepares an animated export of the open meme for target `id` into `path` (the extension is
    /// added when missing). Errors say what is missing (no animation, no encoder).
    pub fn meme_anim_job(&mut self, id: &str, path: &Path) -> Result<Job, String> {
        let t = target(id).ok_or_else(|| {
            format!(
                "no animated target '{id}': the targets are {}",
                IDS.join(", ")
            )
        })?;
        if !self.has_document {
            return Err("there is no document to export".into());
        }
        if self.doc.anim().is_empty() {
            return Err(
                "the document has no animation: animate the captions first (meme_animate)".into(),
            );
        }
        nvp_video::format_available(t.kind.video())?;
        // The copy that is composed must redraw animated text with this program's fonts.
        self.ensure_sharp_painter();
        let ext = t.kind.extension();
        let mut path = path.to_path_buf();
        if path
            .extension()
            .is_none_or(|e| !e.to_string_lossy().eq_ignore_ascii_case(ext))
        {
            path.set_extension(ext);
        }
        let (first, last) = self.doc.anim().setup.work_frames();
        Ok(Job {
            doc: self.doc.clone(),
            gpu: self.gpu_share.clone(),
            target: t,
            path,
            first,
            count: (last - first + 1).max(1) as u64,
            looped: self.doc.anim().setup.loop_play,
            limit: None,
        })
    }
}

#[cfg(test)]
#[path = "memeanimshare_tests.rs"]
mod tests;
