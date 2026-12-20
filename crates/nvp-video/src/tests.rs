//! Export round trips. Where the system has `ffmpeg`/`ffprobe` they are used as an outside
//! check (decoding our files); without them those parts are skipped (never linked).

use super::*;
use std::process::Command;

/// A test picture: a gradient with a square moving right, the left quarter half transparent.
struct Moving {
    w: u32,
    h: u32,
}

impl FrameSource for Moving {
    fn render(&mut self, i: u64, out: &mut Frame) -> Result<(), String> {
        let (w, h) = (self.w as usize, self.h as usize);
        for y in 0..h {
            for x in 0..w {
                let p = &mut out.rgba[(y * w + x) * 4..(y * w + x) * 4 + 4];
                let in_sq =
                    x >= 4 + i as usize * 2 && x < 20 + i as usize * 2 && (8..24).contains(&y);
                let c = if in_sq {
                    [240, 40, 40]
                } else {
                    [(x * 255 / w) as u8, (y * 255 / h) as u8, 128]
                };
                let a = if x < w / 4 { 128 } else { 255 };
                p.copy_from_slice(&[c[0], c[1], c[2], a]);
                if let Some(l) = out.linear.get_mut(y * w + x) {
                    *l = [
                        f32::from(c[0]) / 255.0,
                        f32::from(c[1]) / 255.0,
                        f32::from(c[2]) / 255.0,
                        f32::from(a) / 255.0,
                    ];
                }
            }
        }
        Ok(())
    }
}

fn dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "nvp-video-test-{}-{}",
        std::process::id(),
        rand_tag()
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn rand_tag() -> u64 {
    use std::sync::atomic::AtomicU64;
    static N: AtomicU64 = AtomicU64::new(0);
    N.fetch_add(1, Ordering::Relaxed)
}

fn have(prog: &str) -> bool {
    Command::new(prog)
        .arg("-version")
        .output()
        .is_ok_and(|o| o.status.success())
}

/// `ffprobe` stream lines: codec_name,codec_type,width,height,nb_read_frames.
fn probe(path: &Path) -> Option<String> {
    if !have("ffprobe") {
        return None;
    }
    let o = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-count_frames",
            "-show_entries",
            "stream=codec_name,codec_type,nb_read_frames,sample_rate,channels",
            "-of",
            "csv=p=0",
        ])
        .arg(path)
        .output()
        .ok()?;
    Some(String::from_utf8_lossy(&o.stdout).into_owned())
}

/// The first frame decoded by ffmpeg as RGBA.
fn decode_first(path: &Path, w: u32, h: u32) -> Option<Vec<u8>> {
    if !have("ffmpeg") {
        return None;
    }
    let o = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(path)
        .args(["-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgba", "-"])
        .output()
        .ok()?;
    (o.stdout.len() == (w * h * 4) as usize).then_some(o.stdout)
}

fn sound(frames: u64, fps: Fps) -> Sound {
    let n = (frames as f64 * fps.frame_seconds() * 48_000.0).round() as usize;
    let samples: Vec<i16> = (0..n * 2)
        .map(|i| (((i / 2) as f32 * 0.05).sin() * 8000.0) as i16)
        .collect();
    Sound {
        rate: 48_000,
        samples: Arc::new(samples),
    }
}

fn run(format: VideoFormat, name: &str, with_sound: bool) -> (VideoReport, PathBuf) {
    let d = dir();
    let fps = Fps::new(24, 1);
    let path = default_output_path(&d, name, format);
    let mut o = VideoOptions::new(format, &path, 64, 32, fps, 12);
    o.speed = 10;
    o.jobs = 3;
    if with_sound {
        o.sound = Some(sound(12, fps));
    }
    let mut src = Moving { w: 64, h: 32 };
    let r = export_video(&o, &mut src, None).unwrap_or_else(|e| panic!("{}: {e}", format.name()));
    (r, path)
}

#[test]
fn prores_4444_with_alpha_and_pcm_sound_reads_back() {
    if !cfg!(feature = "prores") {
        return;
    }
    let (r, path) = run(VideoFormat::ProRes4444, "clip", true);
    assert!(r.bytes > 1000 && r.notes.is_empty(), "{r:?}");
    if let Some(p) = probe(&path) {
        assert!(p.contains("prores,video,12"), "{p}");
        assert!(p.contains("pcm_s16le,audio,48000,2"), "{p}");
    }
    if let Some(px) = decode_first(&path, 64, 32) {
        // The square (left edge at x = 4) and its colour; the left quarter is half transparent.
        let at = |x: usize, y: usize| &px[(y * 64 + x) * 4..(y * 64 + x) * 4 + 4];
        let sq = at(18, 16);
        assert!(sq[0] > 220 && sq[1] < 70 && sq[3] > 250, "{sq:?}");
        assert!(
            (i32::from(at(2, 2)[3]) - 128).abs() <= 2,
            "alpha {:?}",
            at(2, 2)
        );
        // Right of the square's edge (inside the same macroblock) the gradient goes on: with
        // the chroma blocks in the wrong order its colour would be the square's.
        for y in [10, 16, 22] {
            let g = at(23, y);
            let want = [23 * 255 / 64, (y * 255 / 32) as i32, 128];
            for c in 0..3 {
                assert!(
                    (i32::from(g[c]) - want[c]).abs() <= 24,
                    "({y}) {g:?} vs {want:?}"
                );
            }
        }
    }
}

#[test]
fn av1_in_mp4_webm_and_matroska_with_alpha_and_sound() {
    let (r, path) = run(VideoFormat::Mp4Av1, "clip", false);
    assert!(r.bytes > 100);
    if let Some(p) = probe(&path) {
        assert!(p.contains("av1,video,12"), "{p}");
    }
    if let Some(px) = decode_first(&path, 64, 32) {
        let sq = &px[(16 * 64 + 18) * 4..(16 * 64 + 18) * 4 + 4];
        assert!(sq[0] > 180 && sq[1] < 100, "{sq:?}");
    }
    let (r, path) = run(VideoFormat::MkvAv1, "clip", true);
    let bytes = std::fs::read(&path).unwrap();
    let groups = bytes.windows(2).filter(|w| *w == [0x75, 0xA1]).count();
    assert!(
        groups >= 12,
        "every frame carries its alpha picture ({groups})"
    );
    assert!(!r.notes.is_empty());
    if let Some(p) = probe(&path) {
        assert!(p.contains("av1,video,12"), "{p}");
        assert!(p.contains("pcm_s16le,audio,48000,2"), "{p}");
    }
    let (_, path) = run(VideoFormat::WebmAv1, "clip", false);
    if let Some(p) = probe(&path) {
        assert!(p.contains("av1,video,12"), "{p}");
    }
}

#[test]
fn animated_pictures_and_sequences() {
    for f in [VideoFormat::Gif, VideoFormat::Apng] {
        let (_, path) = run(f, "anim", false);
        let a = nvp_io::animation::import(&path).unwrap();
        assert_eq!(a.doc.roots().len(), 12, "{}", f.name());
    }
    let (_, path) = run(VideoFormat::WebpAnim, "anim", false);
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(
        nvp_io::animation::sniff(&bytes),
        Some(nvp_io::animation::AnimKind::WebP)
    );
    let a = nvp_io::animation::import(&path).unwrap();
    assert_eq!(a.doc.roots().len(), 12);
    for f in [
        VideoFormat::PngSeq,
        VideoFormat::ExrSeq,
        VideoFormat::TiffSeq,
    ] {
        let (r, path) = run(f, "seq", true);
        let files = std::fs::read_dir(&path).unwrap().count();
        assert_eq!(
            files,
            13,
            "12 frames and the sound next to them ({})",
            f.name()
        );
        assert!(r.notes.iter().any(|n| n.contains(".wav")));
    }
}

#[test]
fn ffmpeg_and_nvenc_formats_work_where_the_system_has_them() {
    if format_available(VideoFormat::WebmVp9).is_ok() {
        let (r, path) = run(VideoFormat::WebmVp9, "vp9", true);
        assert!(r.encoder.contains("libvpx"));
        if let Some(p) = probe(&path) {
            assert!(p.contains("vp9,video,12"), "{p}");
            assert!(p.contains("opus,audio"), "{p}");
        }
    }
    let (h264, _, _) = nvenc_caps();
    match format_available(VideoFormat::Mp4H264) {
        Ok(()) => {
            let (r, path) = run(VideoFormat::Mp4H264, "h264", true);
            if h264 {
                // A 64 x 32 frame is below NVENC's smallest size: the program says so and
                // uses the system's software encoder.
                assert!(
                    r.encoder.contains("NVENC") || r.notes.iter().any(|n| n.contains("NVENC")),
                    "{r:?}"
                );
            }
            if let Some(p) = probe(&path) {
                assert!(p.contains("h264,video,12"), "{p}");
                assert!(p.contains("aac,audio"), "{p}");
            }
        }
        Err(why) => assert!(why.contains("patent")),
    }
}

#[test]
fn bad_options_are_refused_and_a_cancel_leaves_no_file() {
    let d = dir();
    let mut src = Moving { w: 64, h: 32 };
    let o = VideoOptions::new(
        VideoFormat::Mp4Av1,
        d.join("x.mp4"),
        64,
        32,
        Fps::new(0, 1),
        3,
    );
    assert!(export_video(&o, &mut src, None).is_err());
    let o = VideoOptions::new(
        VideoFormat::Mp4Av1,
        d.join("x.mp4"),
        8,
        8,
        Fps::new(24, 1),
        3,
    );
    assert!(export_video(&o, &mut src, None).is_err());
    let mut o = VideoOptions::new(
        VideoFormat::Mp4Av1,
        d.join("x.mp4"),
        64,
        32,
        Fps::new(24, 1),
        500,
    );
    let c = Arc::new(AtomicBool::new(true));
    o.cancel = Some(c);
    assert!(matches!(
        export_video(&o, &mut src, None),
        Err(VideoError::Cancelled)
    ));
    assert!(!d.join("x.mp4").exists() && !d.join("x.mp4.part").exists());
}
