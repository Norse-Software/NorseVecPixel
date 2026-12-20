//! Adapted from the video crate of a sibling program by the same author (MIT).
//!
//! Optional external encoder: the `ffmpeg` program (found on PATH at run time, or `NORSEVECPIXEL_FFMPEG=/path/to/ffmpeg`; `NORSEVECPIXEL_FFMPEG=0`
//! turns it off). Nothing is linked. Frames go to its stdin as raw straight RGBA in frame order.
//!
//! Used for what pure Rust cannot do (yet): VP9 with alpha in WebM (libvpx), lossless FFV1 with alpha in Matroska, and H.264/HEVC through
//! VA-API (Intel/AMD), NVENC (when the built-in NVENC path is missing) or the software encoders x264/x265. Each encoder is checked once
//! with a tiny test encode, so "listed by ffmpeg but no GPU" is found before an export starts. Output of ffmpeg is not guaranteed to be
//! byte-identical between ffmpeg versions or machines (the pure-Rust formats are).

use crate::error::{VideoError, VideoResult, io_err};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Mutex, OnceLock};

/// The ffmpeg program, if it can be used.
pub fn program() -> Option<PathBuf> {
    static P: OnceLock<Option<PathBuf>> = OnceLock::new();
    P.get_or_init(|| {
        let custom = std::env::var_os("NORSEVECPIXEL_FFMPEG");
        if custom.as_deref().is_some_and(|v| v == "0" || v.is_empty()) {
            return None;
        }
        let cand = custom.map_or_else(|| PathBuf::from("ffmpeg"), PathBuf::from);
        let ok = Command::new(&cand)
            .arg("-hide_banner")
            .arg("-version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        ok.then_some(cand)
    })
    .clone()
}

/// The VA-API render node, if there is one.
pub fn vaapi_device() -> Option<PathBuf> {
    let p = std::env::var_os("NORSEVECPIXEL_VAAPI_DEVICE")
        .map_or_else(|| PathBuf::from("/dev/dri/renderD128"), PathBuf::from);
    p.exists().then_some(p)
}

fn listed_encoders() -> &'static Vec<String> {
    static L: OnceLock<Vec<String>> = OnceLock::new();
    L.get_or_init(|| {
        let Some(p) = program() else {
            return Vec::new();
        };
        let Ok(out) = Command::new(p)
            .args(["-hide_banner", "-encoders"])
            .stderr(Stdio::null())
            .output()
        else {
            return Vec::new();
        };
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|l| {
                let mut it = l.split_whitespace();
                let flags = it.next()?;
                let name = it.next()?;
                (flags.len() == 6 && flags.starts_with('V')).then(|| name.to_owned())
            })
            .collect()
    })
}

/// Whether `encoder` really works here (listed and a 2-frame test encode succeeds). Cached.
pub fn works(encoder: &str) -> bool {
    static C: OnceLock<Mutex<HashMap<String, bool>>> = OnceLock::new();
    let cache = C.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(v) = cache.lock().ok().and_then(|m| m.get(encoder).copied()) {
        return v;
    }
    let ok = program().is_some()
        && listed_encoders().iter().any(|e| e == encoder)
        && test_encode(encoder);
    if let Ok(mut m) = cache.lock() {
        m.insert(encoder.to_owned(), ok);
    }
    ok
}

fn test_encode(encoder: &str) -> bool {
    let Some(p) = program() else { return false };
    let mut c = Command::new(p);
    c.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
    let vaapi = encoder.ends_with("_vaapi");
    if vaapi {
        let Some(dev) = vaapi_device() else {
            return false;
        };
        c.arg("-vaapi_device").arg(dev);
    }
    c.args([
        "-f",
        "lavfi",
        "-i",
        "color=c=black:s=256x256:r=30:d=0.1",
        "-frames:v",
        "2",
    ]);
    if vaapi {
        c.args(["-vf", "format=nv12,hwupload"]);
    } else if encoder == "libvpx-vp9" {
        c.args(["-pix_fmt", "yuva420p"]);
    } else if encoder != "ffv1" {
        c.args(["-pix_fmt", "yuv420p"]);
    }
    c.args(["-c:v", encoder, "-f", "null", "-"])
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    c.status().is_ok_and(|s| s.success())
}

/// The sound encoder arguments for a container (the system's ffmpeg encodes; nothing ships).
fn sound_codec(container: &str) -> [&'static str; 4] {
    if container == "mp4" {
        ["-c:a", "aac", "-b:a", "192k"]
    } else {
        ["-c:a", "libopus", "-b:a", "160k"]
    }
}

/// Puts the sound of `wav` into the finished video `path` (copying the video stream), through
/// the external ffmpeg. Used for formats whose video is made here but whose container needs a
/// compressed sound (WebM: Opus, MP4: AAC).
pub fn add_sound(path: &Path, wav: &Path) -> VideoResult<u64> {
    let prog = program().ok_or_else(|| VideoError::Unavailable("ffmpeg was not found".into()))?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let fmt = match ext.as_str() {
        "mp4" => "mp4",
        "webm" => "webm",
        _ => "matroska",
    };
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".sound.part");
    let tmp = PathBuf::from(tmp);
    let mut c = Command::new(prog);
    c.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-i"])
        .arg(path)
        .arg("-i")
        .arg(wav);
    c.args([
        "-map",
        "0:v:0",
        "-map",
        "1:a:0",
        "-c:v",
        "copy",
        "-shortest",
    ]);
    c.args(sound_codec(fmt));
    if fmt == "mp4" {
        c.args(["-movflags", "+faststart"]);
    }
    c.args(["-f", fmt])
        .arg(&tmp)
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let out = c
        .output()
        .map_err(|e| VideoError::Unavailable(format!("could not start ffmpeg: {e}")))?;
    if !out.status.success() {
        let _ = std::fs::remove_file(&tmp);
        let log = String::from_utf8_lossy(&out.stderr);
        let tail: Vec<&str> = log.lines().rev().take(3).collect();
        return Err(VideoError::Encoder(format!(
            "ffmpeg could not add the sound: {}",
            tail.join(" | ")
        )));
    }
    std::fs::rename(&tmp, path).map_err(io_err(path))?;
    Ok(std::fs::metadata(path).map(|m| m.len()).unwrap_or(0))
}

/// What the ffmpeg path should make.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// VP9 in WebM, with alpha when `alpha`.
    WebmVp9,
    /// FFV1 in Matroska (lossless; BGRA with alpha).
    MkvFfv1,
    H264,
    Hevc,
}

/// Encoders to try for H.264/HEVC, best first; `vaapi_only` limits it to VA-API.
pub fn candidates(t: Target, vaapi_only: bool) -> Vec<&'static str> {
    match (t, vaapi_only) {
        (Target::H264, true) => vec!["h264_vaapi"],
        (Target::Hevc, true) => vec!["hevc_vaapi"],
        (Target::H264, false) => vec!["h264_nvenc", "h264_vaapi", "libx264"],
        (Target::Hevc, false) => vec!["hevc_nvenc", "hevc_vaapi", "libx265"],
        (Target::WebmVp9, _) => vec!["libvpx-vp9"],
        (Target::MkvFfv1, _) => vec!["ffv1"],
    }
}

/// The first encoder of `candidates` that works, or why none does.
pub fn pick(t: Target, vaapi_only: bool) -> Result<&'static str, String> {
    if program().is_none() {
        return Err(
            "ffmpeg was not found (install ffmpeg, or set NORSEVECPIXEL_FFMPEG=/path/to/ffmpeg)"
                .into(),
        );
    }
    let c = candidates(t, vaapi_only);
    c.iter().copied().find(|e| works(e)).ok_or_else(|| {
        format!(
            "ffmpeg has none of these encoders working here: {}",
            c.join(", ")
        )
    })
}

/// Smallest frame side the hardware encoders reached through ffmpeg take (NVENC refuses frames
/// below about 145 x 49, VA-API drivers have similar limits).
pub const HARDWARE_MIN_SIDE: u32 = 256;

/// `pick` for frames of `w` x `h`: hardware encoders are skipped for frames too small for them.
pub fn pick_sized(t: Target, w: u32, h: u32) -> Result<&'static str, String> {
    if program().is_none() {
        return Err(
            "ffmpeg was not found (install ffmpeg, or set NORSEVECPIXEL_FFMPEG=/path/to/ffmpeg)"
                .into(),
        );
    }
    let small = w.min(h) < HARDWARE_MIN_SIDE;
    let c: Vec<&str> = candidates(t, false)
        .into_iter()
        .filter(|e| !(small && (e.ends_with("_nvenc") || e.ends_with("_vaapi"))))
        .collect();
    c.iter().copied().find(|e| works(e)).ok_or_else(|| {
        format!(
            "ffmpeg has none of these encoders working here: {}",
            c.join(", ")
        )
    })
}

#[derive(Clone, Debug)]
pub struct FfmpegSettings {
    pub target: Target,
    pub encoder: &'static str,
    pub width: u32,
    pub height: u32,
    pub fps_num: u32,
    pub fps_den: u32,
    /// 0 (best) ..= 63 (mapped to each encoder's scale).
    pub crf: u8,
    /// 0 (slowest) ..= 10.
    pub speed: u8,
    pub alpha: bool,
    pub ten_bit: bool,
    /// A WAV file to put in as the sound track (Opus in WebM/Matroska, AAC in MP4, made by the
    /// external ffmpeg; nothing of these encoders ships with this program).
    pub audio: Option<PathBuf>,
}

pub struct FfmpegJob {
    child: Child,
    stdin: Option<ChildStdin>,
    err: Option<std::thread::JoinHandle<String>>,
    tmp: PathBuf,
    path: PathBuf,
}

fn container(path: &Path, t: Target) -> &'static str {
    match t {
        Target::WebmVp9 => "webm",
        Target::MkvFfv1 => "matroska",
        _ => {
            if path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("mkv"))
            {
                "matroska"
            } else {
                "mp4"
            }
        }
    }
}

impl FfmpegJob {
    pub fn start(path: &Path, s: &FfmpegSettings) -> VideoResult<FfmpegJob> {
        let prog = program()
            .ok_or_else(|| VideoError::Unavailable("ffmpeg was not found (install ffmpeg, or set NORSEVECPIXEL_FFMPEG=/path/to/ffmpeg)".into()))?;
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir).map_err(io_err(dir))?;
        }
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(".part");
        let tmp = PathBuf::from(tmp);
        let mut c = Command::new(prog);
        c.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"]);
        let vaapi = s.encoder.ends_with("_vaapi");
        if vaapi {
            let dev = vaapi_device().ok_or_else(|| {
                VideoError::Unavailable("no VA-API device (/dev/dri/renderD128)".into())
            })?;
            c.arg("-vaapi_device").arg(dev);
        }
        c.args([
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "-s",
            &format!("{}x{}", s.width, s.height),
            "-framerate",
            &format!("{}/{}", s.fps_num, s.fps_den),
            "-i",
            "pipe:0",
        ]);
        if let Some(wav) = &s.audio {
            c.arg("-i").arg(wav);
            c.args(["-map", "0:v:0", "-map", "1:a:0", "-shortest"]);
            c.args(sound_codec(container(path, s.target)));
        }
        let crf = u32::from(s.crf.min(63));
        let tags = [
            "-colorspace",
            "bt709",
            "-color_primaries",
            "bt709",
            "-color_trc",
            "bt709",
            "-color_range",
            "tv",
        ];
        // `setparams` puts BT.709 primaries/transfer on the frames too: ffmpeg 7+ takes the colour of the frames over the encoder
        // options, and without it VP9 in WebM had unknown primaries/transfer (checked with ffprobe).
        let yuv = |fmt: &str| {
            format!(
                "scale=out_color_matrix=bt709:out_range=tv,format={fmt},setparams=color_primaries=bt709:color_trc=bt709:colorspace=bt709:range=tv"
            )
        };
        match s.target {
            Target::WebmVp9 => {
                let fmt = if s.alpha { "yuva420p" } else { "yuv420p" };
                c.args([
                    "-vf",
                    &yuv(fmt),
                    "-c:v",
                    "libvpx-vp9",
                    "-b:v",
                    "0",
                    "-crf",
                    &crf.to_string(),
                    "-row-mt",
                    "1",
                    "-deadline",
                    "good",
                ]);
                c.args([
                    "-cpu-used",
                    &(u32::from(s.speed.min(10)) * 8 / 10).min(8).to_string(),
                    "-auto-alt-ref",
                    if s.alpha { "0" } else { "1" },
                ]);
                c.args(tags);
            }
            Target::MkvFfv1 => {
                c.args([
                    "-c:v",
                    "ffv1",
                    "-level",
                    "3",
                    "-g",
                    "1",
                    "-slices",
                    "4",
                    "-slicecrc",
                    "1",
                    "-pix_fmt",
                    if s.alpha { "bgra" } else { "bgr0" },
                ]);
                // RGB stays RGB: tag it as sRGB (BT.709 primaries, sRGB transfer, full range) so readers do not guess.
                c.args(["-vf", "setparams=color_primaries=bt709:color_trc=iec61966-2-1:colorspace=gbr:range=pc"]);
                c.args([
                    "-color_primaries",
                    "bt709",
                    "-color_trc",
                    "iec61966-2-1",
                    "-colorspace",
                    "rgb",
                    "-color_range",
                    "pc",
                ]);
            }
            Target::H264 | Target::Hevc => {
                let fmt = if s.ten_bit && s.target == Target::Hevc {
                    "p010le"
                } else {
                    "nv12"
                };
                if vaapi {
                    c.args([
                        "-vf",
                        &format!("{},hwupload", yuv(fmt)),
                        "-c:v",
                        s.encoder,
                        "-rc_mode",
                        "CQP",
                        "-qp",
                        &(crf.clamp(1, 51)).to_string(),
                    ]);
                } else if s.encoder.ends_with("_nvenc") {
                    let preset = match s.speed {
                        0..=3 => "p7",
                        4..=7 => "p4",
                        _ => "p1",
                    };
                    c.args([
                        "-vf",
                        &yuv(if fmt == "p010le" { "p010le" } else { "yuv420p" }),
                        "-c:v",
                        s.encoder,
                        "-preset",
                        preset,
                        "-rc",
                        "vbr",
                        "-cq",
                        &crf.clamp(1, 51).to_string(),
                        "-b:v",
                        "0",
                    ]);
                } else {
                    let preset = match s.speed {
                        0..=2 => "slow",
                        3..=5 => "medium",
                        6..=8 => "fast",
                        _ => "veryfast",
                    };
                    let pf = if fmt == "p010le" {
                        "yuv420p10le"
                    } else {
                        "yuv420p"
                    };
                    c.args([
                        "-vf",
                        &yuv(pf),
                        "-c:v",
                        s.encoder,
                        "-preset",
                        preset,
                        "-crf",
                        &crf.clamp(0, 51).to_string(),
                    ]);
                }
                if s.target == Target::Hevc && container(path, s.target) == "mp4" {
                    c.args(["-tag:v", "hvc1"]);
                }
                if container(path, s.target) == "mp4" {
                    c.args(["-movflags", "+faststart"]);
                }
                c.args(tags);
            }
        }
        c.args(["-f", container(path, s.target)]).arg(&tmp);
        c.stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let mut child = c
            .spawn()
            .map_err(|e| VideoError::Unavailable(format!("could not start ffmpeg: {e}")))?;
        let stdin = child.stdin.take();
        let err = child.stderr.take().map(|mut e| {
            std::thread::spawn(move || {
                let mut s = String::new();
                let _ = e.read_to_string(&mut s);
                s
            })
        });
        Ok(FfmpegJob {
            child,
            stdin,
            err,
            tmp,
            path: path.to_path_buf(),
        })
    }

    /// One frame of straight RGBA8.
    pub fn push(&mut self, rgba: &[u8]) -> VideoResult<()> {
        let Some(w) = self.stdin.as_mut() else {
            return Err(VideoError::Encoder("ffmpeg input is closed".into()));
        };
        w.write_all(rgba).map_err(|e| {
            VideoError::Encoder(format!(
                "ffmpeg stopped taking frames ({e}){}",
                self.stderr_tail()
            ))
        })
    }

    fn stderr_tail(&mut self) -> String {
        let _ = self.child.try_wait();
        String::new()
    }

    /// Closes the input, waits, renames the file. Returns its size.
    pub fn finish(mut self) -> VideoResult<u64> {
        drop(self.stdin.take());
        let status = self
            .child
            .wait()
            .map_err(|e| VideoError::Encoder(format!("ffmpeg: {e}")))?;
        let log = self
            .err
            .take()
            .and_then(|h| h.join().ok())
            .unwrap_or_default();
        if !status.success() {
            let _ = std::fs::remove_file(&self.tmp);
            let tail: Vec<&str> = log.lines().rev().take(4).collect();
            return Err(VideoError::Encoder(format!(
                "ffmpeg failed ({status}): {}",
                tail.into_iter().rev().collect::<Vec<_>>().join(" | ")
            )));
        }
        std::fs::rename(&self.tmp, &self.path).map_err(io_err(&self.path))?;
        Ok(std::fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0))
    }

    /// Stops ffmpeg and removes the partial file.
    pub fn abort(mut self) {
        drop(self.stdin.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_file(&self.tmp);
    }
}
