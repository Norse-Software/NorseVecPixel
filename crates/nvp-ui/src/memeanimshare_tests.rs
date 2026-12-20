//! Tests of the animated share presets: scaling, the ladders, the byte-limit search over real
//! encoders, the fixed sizes of stickers, the length cut and cancelling.

use super::*;
use nvp_core::anim::Fps;
use std::sync::atomic::AtomicBool;

fn scratch(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("nvp-meme-anim-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

/// A square that moves over a noisy backdrop: `n` frames of `w` x `h`, straight alpha. With
/// `transparent` the backdrop has no pixels.
fn moving(w: u32, h: u32, n: usize, transparent: bool) -> Vec<Vec<u8>> {
    (0..n)
        .map(|i| {
            let mut f = vec![0u8; (w * h * 4) as usize];
            for y in 0..h {
                for x in 0..w {
                    let p = ((y * w + x) * 4) as usize;
                    // A repeatable texture (so the encoders have something to do).
                    let v = ((x * 7 + y * 13 + (x * y) % 29) % 251) as u8;
                    if transparent {
                        f[p + 3] = 0;
                    } else {
                        f[p..p + 4].copy_from_slice(&[v, v / 2 + 40, 255 - v, 255]);
                    }
                    let sx = (i as u32 * 6) % (w - 30);
                    if x >= sx && x < sx + 30 && (30..60).contains(&y) {
                        f[p..p + 4].copy_from_slice(&[230, 40, 40, 255]);
                    }
                }
            }
            f
        })
        .collect()
}

fn frames(w: u32, h: u32, n: usize, transparent: bool) -> Arc<Frames> {
    Arc::new(Frames {
        size: (w, h),
        frames: moving(w, h, n, transparent),
    })
}

fn spec(path: PathBuf) -> RenderSpec {
    RenderSpec {
        fps: Fps { num: 30, den: 1 },
        looped: true,
        path,
        limit: None,
    }
}

fn no_cancel() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(false))
}

#[test]
fn scaling_keeps_flat_colours_and_does_not_darken_edges_with_transparent_pixels() {
    let src: Vec<u8> = (0..16)
        .flat_map(|_| [200u8, 100, 50, 255])
        .collect::<Vec<_>>();
    let mut out = vec![0u8; 4 * 4];
    scale_rgba8(&src, (4, 4), (2, 2), &mut out);
    assert!(out.chunks(4).all(|p| p == [200, 100, 50, 255]));
    // Half of the source is transparent black: the colour of the rest must not be dragged down.
    let mut src = Vec::new();
    for x in 0..4 {
        src.extend_from_slice(if x < 2 {
            &[240, 240, 240, 255]
        } else {
            &[0, 0, 0, 0]
        });
    }
    let mut out = vec![0u8; 4];
    scale_rgba8(&src, (4, 1), (1, 1), &mut out);
    assert_eq!(&out[..3], &[240, 240, 240], "premultiplied average");
    assert_eq!(out[3], 128);
    // Enlarging is bilinear and keeps the corners.
    let src = [0u8, 0, 0, 255, 255, 255, 255, 255];
    let mut out = vec![0u8; 4 * 4];
    scale_rgba8(&src, (2, 1), (4, 1), &mut out);
    assert_eq!(out[0], 0);
    assert_eq!(out[12], 255);
    assert!(out[4] < out[8], "a ramp");
    // Wrong sizes and empty pictures change nothing and do not panic.
    let mut out = vec![7u8; 8];
    scale_rgba8(&[1, 2, 3], (1, 1), (2, 1), &mut out);
    scale_rgba8(&[], (0, 0), (2, 1), &mut out);
    assert_eq!(out, vec![7u8; 8]);
}

#[test]
fn posterising_snaps_to_evenly_spaced_steps() {
    let full = posterize_table(256);
    assert!((0..256).all(|v| usize::from(full[v]) == v));
    let two = posterize_table(2);
    assert_eq!((two[0], two[127], two[128], two[255]), (0, 0, 255, 255));
    let four = posterize_table(4);
    let mut seen: Vec<u8> = four.to_vec();
    seen.sort_unstable();
    seen.dedup();
    assert_eq!(seen, vec![0, 85, 170, 255]);
    assert!(four.windows(2).all(|w| w[0] <= w[1]));
    // Nonsense level counts are brought into range.
    assert_eq!(posterize_table(0)[200], posterize_table(2)[200]);
    assert_eq!(posterize_table(9999)[200], 200);
}

#[test]
fn every_target_has_a_ladder_that_only_gets_better() {
    for t in TARGETS {
        let l = ladder(t);
        assert!(l.len() >= 8, "{}", t.id);
        let mut last = (0.0f32, 0u16, 64u8);
        for (i, r) in l.iter().enumerate() {
            let rate = r.scale * r.scale / r.every as f32;
            assert!(
                rate + 1e-6 >= last.0,
                "{} rung {i}: size or rate falls",
                t.id
            );
            assert!(r.levels >= last.1, "{} rung {i}: colour steps fall", t.id);
            if t.kind.is_video() {
                assert!(r.crf <= last.2, "{} rung {i}: quality falls", t.id);
                last.2 = r.crf;
            }
            last.0 = rate;
            last.1 = r.levels;
            if t.fixed_size() {
                assert_eq!(r.scale, 1.0, "{}: a fixed size must not change", t.id);
            }
        }
        let top = l.last().unwrap();
        assert_eq!((top.scale, top.every), (1.0, 1), "{}", t.id);
    }
}

#[test]
fn the_targets_are_listed_and_sticker_sizes_are_exact() {
    assert_eq!(IDS.len(), TARGETS.len());
    for (id, t) in IDS.iter().zip(TARGETS) {
        assert_eq!(*id, t.id);
        assert!(target(id).is_some());
    }
    assert!(target("nope").is_none());
    // The stickers: the sizes the services publish.
    let discord = target("discord_sticker").unwrap();
    assert_eq!(kept_size(discord, (1200, 800), 90).1, (320, 320));
    let telegram = target("telegram_sticker").unwrap();
    let ((w, h), fin) = kept_size(telegram, (1200, 800), 90);
    assert_eq!((w, h), fin);
    assert_eq!(w.max(h), 512);
    assert_eq!(w % 2, 0, "video sizes are even");
    assert_eq!(telegram.max_seconds, Some(3.0));
    assert_eq!(telegram.limit, Some(256_000));
    let whatsapp = target("whatsapp_sticker").unwrap();
    assert_eq!(kept_size(whatsapp, (1200, 800), 90).1, (512, 512));
    // Figures not taken from a service's rules say so.
    assert!(!target("chat").unwrap().confirmed);
    assert!(!whatsapp.confirmed);
    assert!(telegram.confirmed);
    // A long, big animation is made smaller so the kept frames fit the memory budget, but a
    // sticker size never changes.
    let gif = target("gif").unwrap();
    let ((w, h), _) = kept_size(gif, (4000, 4000), 600);
    assert!(
        u64::from(w) * u64::from(h) * 600 <= MEMORY_PIXELS + 1_000_000,
        "{w}x{h}"
    );
    assert_eq!(kept_size(discord, (4000, 4000), 5000).1, (320, 320));
    // The frame rate is cut down by whole steps.
    let thirty = Fps { num: 30, den: 1 };
    assert_eq!(least_every(thirty, 30), 1);
    assert_eq!(least_every(thirty, 25), 2);
    assert_eq!(least_every(thirty, 12), 3);
}

#[test]
fn rung_sizes_follow_the_scale_and_are_even_for_video() {
    let gif = target("gif").unwrap();
    let half = Rung {
        scale: 0.5,
        every: 1,
        levels: 256,
        crf: 0,
    };
    assert_eq!(rung_size(gif, (480, 270), &half), (240, 135));
    let mp4 = target("mp4").unwrap();
    let w = rung_size(mp4, (481, 271), &half);
    assert_eq!((w.0 % 2, w.1 % 2), (0, 0));
    let tiny = Rung {
        scale: 0.01,
        ..half
    };
    assert!(rung_size(mp4, (100, 100), &tiny).0 >= 16);
    assert!(rung_size(gif, (100, 100), &tiny).0 >= 2);
    let discord = target("discord_sticker").unwrap();
    assert_eq!(rung_size(discord, (320, 320), &half), (320, 320));
}

#[test]
fn a_tight_limit_picks_a_lower_rung_and_the_file_decodes_to_the_right_frames() {
    let dir = scratch("gif");
    let f = frames(160, 120, 30, false);
    let mut t = *target("gif").unwrap();
    t.size = SizeRule::Original;
    // Without a limit: the best rung.
    let free = render(
        &t,
        f.clone(),
        &spec(dir.join("free.gif")),
        &dir,
        &no_cancel(),
    )
    .unwrap();
    assert!(free.fits && free.frames == 30 && (free.width, free.height) == (160, 120));
    // With a limit well under it: a smaller file under the limit, fewer frames or pixels.
    t.limit = Some(free.bytes / 3);
    let small = render(
        &t,
        f.clone(),
        &spec(dir.join("small.gif")),
        &dir,
        &no_cancel(),
    )
    .unwrap();
    assert!(small.fits, "{small:?}");
    assert!(
        small.bytes <= free.bytes / 3,
        "{} vs {}",
        small.bytes,
        free.bytes
    );
    assert!(small.frames < 30 || small.width < 160, "{small:?}");
    assert!(
        small.setting.contains("frames per second"),
        "{}",
        small.setting
    );
    let bytes = std::fs::read(dir.join("small.gif")).unwrap();
    assert_eq!(
        std::fs::metadata(dir.join("small.gif")).unwrap().len(),
        small.bytes
    );
    let doc = nvp_io::animation::import_bytes(&bytes).unwrap().doc;
    assert_eq!(doc.canvas_size(), (small.width, small.height));
    assert_eq!(doc.walk().len() as u64, small.frames);
    // An impossible limit: the lowest rung is written and the answer says it does not fit.
    t.limit = Some(10);
    let hopeless = render(&t, f, &spec(dir.join("never.gif")), &dir, &no_cancel()).unwrap();
    assert!(!hopeless.fits);
    assert!(hopeless.notes.iter().any(|n| n.contains("over the limit")));
    assert!(dir.join("never.gif").exists());
    assert!(hopeless.bytes <= free.bytes);
    // No half-written file is left next to the output.
    assert!(
        std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .all(|e| !e.file_name().to_string_lossy().starts_with(".part-"))
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_discord_sticker_is_an_exact_square_apng_under_its_limit_with_transparency() {
    let dir = scratch("apng");
    let f = frames(200, 150, 24, true);
    // The canvas is not square: the picture is fitted and centred on transparent padding.
    let (_, fin) = kept_size(target("discord_sticker").unwrap(), (200, 150), 24);
    assert_eq!(fin, (320, 320));
    let big = Arc::new(Frames {
        size: (320, 320),
        frames: (0..24)
            .map(|i| {
                let mut out = vec![0u8; 320 * 320 * 4];
                scale_rgba8(
                    &f.frames[i],
                    (200, 150),
                    (240, 180),
                    &mut out[..240 * 180 * 4],
                );
                // Place the 240 x 180 picture in the middle of the square.
                let mut sq = vec![0u8; 320 * 320 * 4];
                for y in 0..180usize {
                    let to = ((70 + y) * 320 + 40) * 4;
                    sq[to..to + 240 * 4].copy_from_slice(&out[y * 240 * 4..(y + 1) * 240 * 4]);
                }
                sq
            })
            .collect(),
    });
    let t = target("discord_sticker").unwrap();
    let r = render(t, big, &spec(dir.join("s.png")), &dir, &no_cancel()).unwrap();
    assert!(r.fits, "{r:?}");
    assert!(r.bytes <= 512_000);
    assert_eq!((r.width, r.height), (320, 320));
    let doc = nvp_io::animation::import_bytes(&std::fs::read(dir.join("s.png")).unwrap())
        .unwrap()
        .doc;
    assert_eq!(doc.canvas_size(), (320, 320));
    // The corner of the first frame is transparent.
    let px = nvp_raster::composite_document(&doc);
    assert_eq!(px[0][3], 0.0, "transparent corner");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn animated_webp_for_whatsapp_keeps_its_square_and_frames_under_the_limit() {
    let dir = scratch("webp");
    let f = frames(512, 512, 20, true);
    let t = target("whatsapp_sticker").unwrap();
    let r = render(t, f, &spec(dir.join("w.webp")), &dir, &no_cancel()).unwrap();
    assert_eq!((r.width, r.height), (512, 512));
    assert!(r.fits && r.bytes <= 500_000, "{r:?}");
    assert!(r.fps <= 20.0 + 1e-9, "the rate is capped: {}", r.fps);
    assert!(
        r.notes.iter().any(|n| n.contains("defaults")),
        "{:?}",
        r.notes
    );
    let bytes = std::fs::read(dir.join("w.webp")).unwrap();
    assert_eq!(&bytes[..4], b"RIFF");
    assert_eq!(
        nvp_io::animation::sniff(&bytes),
        Some(nvp_io::animation::AnimKind::WebP)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_video_sticker_is_vp9_with_alpha_under_256_kb_when_ffmpeg_is_there() {
    let t = target("telegram_sticker").unwrap();
    if let Err(why) = nvp_video::format_available(t.kind.video()) {
        eprintln!("skipped: {why}");
        return;
    }
    let dir = scratch("vp9");
    let f = frames(512, 384, 30, true);
    let r = render(t, f, &spec(dir.join("t.webm")), &dir, &no_cancel()).unwrap();
    assert!(r.bytes <= 256_000 && r.fits, "{r:?}");
    assert_eq!(r.width.max(r.height), 512);
    assert!(r.fps <= 30.0);
    let bytes = std::fs::read(dir.join("t.webm")).unwrap();
    assert_eq!(&bytes[..4], &[0x1A, 0x45, 0xDF, 0xA3], "an EBML header");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn av1_mp4_is_written_when_there_is_no_h264_encoder() {
    let dir = scratch("mp4");
    let f = frames(64, 48, 6, false);
    let t = target("mp4").unwrap();
    let r = render(t, f, &spec(dir.join("v.mp4")), &dir, &no_cancel()).unwrap();
    assert!(r.bytes > 0);
    let b = std::fs::read(dir.join("v.mp4")).unwrap();
    assert_eq!(&b[4..8], b"ftyp");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cancelling_stops_the_export_and_leaves_no_file() {
    let dir = scratch("cancel");
    let f = frames(80, 60, 12, false);
    let cancel = Arc::new(AtomicBool::new(true));
    let mut t = *target("gif").unwrap();
    t.limit = Some(1000);
    let e = render(&t, f, &spec(dir.join("c.gif")), &dir, &cancel).unwrap_err();
    assert!(!e.is_empty());
    assert!(!dir.join("c.gif").exists());
    // Collecting frames stops too.
    let mut src = VecSource {
        frames: moving(80, 60, 4, false),
        size: (80, 60),
    };
    let e = collect(target("gif").unwrap(), &mut src, (80, 60), 4, &cancel).unwrap_err();
    assert!(e.contains("stopped"), "{e}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn no_frames_and_hostile_sizes_are_refused() {
    let dir = scratch("hostile");
    let none = Arc::new(Frames {
        size: (8, 8),
        frames: Vec::new(),
    });
    let t = target("gif").unwrap();
    assert!(render(t, none, &spec(dir.join("n.gif")), &dir, &no_cancel()).is_err());
    // Frame sources that fail, or answer nothing, do not panic.
    struct Failing;
    impl FrameSource for Failing {
        fn render(&mut self, _: u64, _: &mut Frame) -> Result<(), String> {
            Err("no card".into())
        }
    }
    let e = collect(t, &mut Failing, (8, 8), 3, &AtomicBool::new(false)).unwrap_err();
    assert_eq!(e, "no card");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Frames from memory, for `collect`.
struct VecSource {
    frames: Vec<Vec<u8>>,
    size: (u32, u32),
}

impl FrameSource for VecSource {
    fn render(&mut self, i: u64, out: &mut Frame) -> Result<(), String> {
        out.width = self.size.0;
        out.height = self.size.1;
        out.rgba = self.frames[i as usize % self.frames.len()].clone();
        Ok(())
    }
}

#[test]
fn collecting_cuts_the_frames_to_the_target_and_puts_opaque_targets_on_white() {
    let src: Vec<Vec<u8>> = (0..3)
        .map(|_| (0..64 * 32).flat_map(|_| [200u8, 0, 0, 0]).collect())
        .collect();
    let mut s = VecSource {
        frames: src,
        size: (64, 32),
    };
    let cancel = AtomicBool::new(false);
    // Chat: no transparency, so fully transparent pixels become white.
    let chat = target("chat").unwrap();
    let f = collect(chat, &mut s, (64, 32), 3, &cancel).unwrap();
    assert_eq!(f.frames.len(), 3);
    assert_eq!(f.size, (64, 32));
    assert_eq!(&f.frames[0][..4], &[255, 255, 255, 255]);
    // Whatsapp: a square, padding transparent, centred.
    let wa = target("whatsapp_sticker").unwrap();
    let f = collect(wa, &mut s, (64, 32), 3, &cancel).unwrap();
    assert_eq!(f.size, (512, 512));
    assert_eq!(f.frames[0][3], 0, "the corner is padding");
}

#[test]
fn the_job_needs_an_animation_a_known_target_and_an_encoder() {
    let mut ui = crate::memestyles::test_ui();
    let dir = scratch("job");
    let p = dir.join("a.gif");
    assert!(
        ui.meme_anim_job("gif", &p)
            .unwrap_err()
            .contains("no animation")
    );
    ui.meme_new("top-and-bottom").unwrap();
    ui.meme_animate(
        crate::animui::memeanim::CaptionAnim::Pulse,
        2.0,
        true,
        &[],
        &[],
    )
    .unwrap();
    assert!(
        ui.meme_anim_job("nope", &p)
            .unwrap_err()
            .contains("telegram_sticker")
    );
    // The extension follows the target.
    let job = ui.meme_anim_job("gif", &dir.join("x.png")).unwrap();
    assert_eq!(job.path.extension().unwrap(), "gif");
    assert_eq!(job.count, 60);
    assert!(job.looped);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Prints the encode time of a 3 s, 512 x 512 loop per format (ignored: it is a measurement).
#[test]
#[ignore = "a timing measurement: cargo test --release -p nvp-ui memeanimshare -- --ignored --nocapture"]
fn encode_time_of_a_three_second_sticker_loop() {
    let dir = scratch("perf");
    let f = frames(512, 512, 90, true);
    for id in ["gif", "apng", "webp", "mp4", "telegram_sticker"] {
        let mut t = *target(id).unwrap();
        t.size = SizeRule::Original;
        t.limit = None;
        t.max_fps = 30;
        t.alpha = id != "mp4";
        if let Err(why) = nvp_video::format_available(t.kind.video()) {
            eprintln!("{id}: skipped ({why})");
            continue;
        }
        let path = dir.join(format!("p.{}", t.kind.extension()));
        let started = Instant::now();
        let r = render(&t, f.clone(), &spec(path), &dir, &no_cancel()).unwrap();
        eprintln!(
            "{id}: {:.2} s for {} frames of {} x {} ({} KB, {})",
            started.elapsed().as_secs_f64(),
            r.frames,
            r.width,
            r.height,
            r.bytes / 1000,
            r.format.name()
        );
    }
    // The limit search for each limited target (several candidates are encoded).
    for id in [
        "chat",
        "whatsapp_sticker",
        "discord_sticker",
        "telegram_sticker",
    ] {
        let t = *target(id).unwrap();
        if nvp_video::format_available(t.kind.video()).is_err() {
            continue;
        }
        let (_, fin) = kept_size(&t, (512, 512), 90);
        let g = frames(fin.0, fin.1, 90, t.alpha);
        let path = dir.join(format!("l.{}", t.kind.extension()));
        let started = Instant::now();
        let r = render(&t, g, &spec(path), &dir, &no_cancel()).unwrap();
        eprintln!(
            "search {id}: {:.2} s, {} KB, fits {} ({})",
            started.elapsed().as_secs_f64(),
            r.bytes / 1000,
            r.fits,
            r.setting
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}
