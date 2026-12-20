//! Memes from animated pictures, through the registry by name: open a GIF, caption it, export it
//! again under a size limit with every frame's delay and the captions kept.

use serde_json::json;

use super::tests::{call, ui};

const W: u32 = 160;
const H: u32 = 120;
/// The colour of each frame of the synthetic GIF, and its delay in milliseconds.
const FRAMES: [([u8; 3], u32); 5] = [
    ([200, 30, 30], 40),
    ([30, 170, 40], 40),
    ([40, 60, 210], 80),
    ([210, 190, 20], 120),
    ([180, 40, 180], 40),
];

fn meme_ui() -> crate::app::Ui {
    let mut ui = ui();
    let mut lib = nvp_text::FontLibrary::empty();
    lib.add_display_fonts();
    ui.set_fonts(lib);
    ui
}

fn folder(tag: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("nvp-meme-gif-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

/// A five-frame GIF: a flat colour with a darker diagonal stripe per frame.
fn write_gif(path: &std::path::Path) {
    let frames: Vec<nvp_io::animation::Frame> = FRAMES
        .iter()
        .map(|(c, delay)| {
            let mut rgba = Vec::with_capacity((W * H * 4) as usize);
            for y in 0..H {
                for x in 0..W {
                    let stripe = (x + y) % 40 < 6;
                    let k = if stripe { 3 } else { 4 };
                    rgba.extend_from_slice(&[c[0] / 4 * k, c[1] / 4 * k, c[2] / 4 * k, 255]);
                }
            }
            nvp_io::animation::Frame {
                rgba,
                delay_ms: *delay,
            }
        })
        .collect();
    let bytes = nvp_io::animation::encode_gif(W, H, &frames, &Default::default()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

/// The index of the frame colour a pixel is nearest to.
fn nearest(p: &[u8]) -> usize {
    (0..FRAMES.len())
        .min_by_key(|&i| {
            let c = FRAMES[i].0;
            (0..3)
                .map(|k| (i32::from(p[k]) - i32::from(c[k])).pow(2))
                .sum::<i32>()
        })
        .unwrap()
}

/// What an exported GIF shows: per frame the delay, the nearest frame colour in the middle of
/// the picture and the number of white pixels in the top quarter (the caption).
fn read_back(path: &std::path::Path) -> Vec<(u32, usize, usize)> {
    let doc = nvp_io::animation::import(path).unwrap().doc;
    let ids = nvp_io::animation::frame_layers(&doc);
    let (w, h) = doc.canvas_size();
    ids.iter()
        .map(|&id| {
            let name = doc.layer(id).unwrap().name.clone();
            let delay = nvp_io::animation::delay_in_name(&name).unwrap();
            let px = doc.pixels(id).unwrap();
            let mid = px.pixel(w / 2, h / 2);
            let mut white = 0;
            for y in 0..h / 4 {
                for x in 0..w {
                    let p = px.pixel(x, y);
                    if p[0] > 215 && p[1] > 215 && p[2] > 215 {
                        white += 1;
                    }
                }
            }
            (delay, nearest(&mid), white)
        })
        .collect()
}

/// The frame colours over time, one entry per 40 ms.
fn timeline(frames: &[(u32, usize, usize)]) -> Vec<usize> {
    let mut out = Vec::new();
    for (delay, colour, _) in frames {
        for _ in 0..((*delay as f64 / 40.0).round() as usize).max(1) {
            out.push(*colour);
        }
    }
    out
}

#[test]
fn an_animated_gif_gets_captions_and_exports_with_its_delays_under_a_size_limit() {
    let root = folder("e2e");
    let mut ui = meme_ui();
    ui.settings.agents_dirs = vec![root.clone()];
    let src = root.join("in.gif");
    write_gif(&src);
    // Open: one layer per frame, the delays in the names.
    call(
        &mut ui,
        "file_open",
        json!({"path": src.display().to_string()}),
    )
    .unwrap();
    assert_eq!(crate::memegif::frame_layers(&ui.doc).len(), 5);
    assert!(ui.meme_frames_waiting());
    // Captions first (they sit above the frames), then the timeline.
    let r = call(
        &mut ui,
        "meme_captions_add",
        json!({"captions": ["WHEN THE GIF", "GETS A CAPTION"]}),
    )
    .unwrap();
    assert_eq!(r["boxes"], json!(["top", "bottom"]));
    let a = call(&mut ui, "meme_use_as_animation", json!({})).unwrap();
    assert_eq!(a["frames"], 5);
    assert_eq!(a["fps"], 25.0);
    assert_eq!(a["seconds"], 0.32);
    assert!(!ui.meme_frames_waiting());
    // Export without a limit: every frame keeps its delay, the captions are on all of them.
    let big = root.join("big");
    let r = call(
        &mut ui,
        "meme_export_animated",
        json!({"target": "gif", "path": big.display().to_string()}),
    )
    .unwrap();
    assert_eq!(r["frames"], 8, "{r}");
    let frames = read_back(&root.join("big.gif"));
    // Expanded to 40 ms steps the picture plays red, green, blue x2, yellow x3, magenta.
    assert_eq!(timeline(&frames), [0, 1, 2, 2, 3, 3, 3, 4], "{frames:?}");
    let total: u32 = frames.iter().map(|f| f.0).sum();
    assert!((310..=330).contains(&total), "{total} ms");
    for (i, f) in frames.iter().enumerate() {
        assert!(f.2 > 60, "frame {i} has no caption: {} white pixels", f.2);
    }
    let big_bytes = r["bytes"].as_u64().unwrap();
    // A limit under that size: the search lowers the settings until the file fits.
    let limit = big_bytes * 6 / 10;
    let small = root.join("small");
    let r = call(
        &mut ui,
        "meme_export_animated",
        json!({"target": "gif", "path": small.display().to_string(), "max_bytes": limit}),
    )
    .unwrap();
    assert_eq!(r["fits"], true, "{r}");
    let bytes = std::fs::metadata(root.join("small.gif")).unwrap().len();
    assert!(bytes <= limit, "{bytes} > {limit}: {r}");
    assert_eq!(bytes, r["bytes"].as_u64().unwrap());
    let frames = read_back(&root.join("small.gif"));
    eprintln!("no limit: {big_bytes} bytes, limit {limit}: {r}");
    assert!(frames.iter().all(|f| f.2 > 10), "captions kept: {frames:?}");
    let total: u32 = frames.iter().map(|f| f.0).sum();
    assert!(
        (300..=340).contains(&total),
        "the length is kept: {total} ms"
    );
    // Undoing the two steps brings the plain frames back.
    call(&mut ui, "history_undo", json!({})).unwrap();
    call(&mut ui, "history_undo", json!({})).unwrap();
    assert!(ui.doc.meme_boxes().is_empty());
    assert!(ui.meme_frames_waiting());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn captions_and_timeline_commands_refuse_what_does_not_fit() {
    let mut ui = meme_ui();
    // A plain document has no frames.
    let e = call(&mut ui, "meme_use_as_animation", json!({})).unwrap_err();
    assert!(e.contains("frame layers"), "{e}");
    // Captions: two at most, a known style, once.
    let e = call(
        &mut ui,
        "meme_captions_add",
        json!({"captions": ["a", "b", "c"]}),
    )
    .unwrap_err();
    assert!(e.contains("one or two"), "{e}");
    assert!(call(&mut ui, "meme_captions_add", json!({"style": "nope"})).is_err());
    let steps = ui.history.len();
    call(
        &mut ui,
        "meme_captions_add",
        json!({"captions": ["ONE"], "style": "bar"}),
    )
    .unwrap();
    assert_eq!(ui.history.len(), steps + 1, "one undo step");
    assert_eq!(ui.doc.meme_boxes().len(), 2);
    let e = call(&mut ui, "meme_captions_add", json!({})).unwrap_err();
    assert!(e.contains("already"), "{e}");
    // The words can be changed with the ordinary meme commands afterwards.
    call(
        &mut ui,
        "meme_caption_set",
        json!({"box": "bottom", "text": "LATER"}),
    )
    .unwrap();
    call(&mut ui, "meme_style_set", json!({"style": "classic"})).unwrap();
    // Undo takes the captions away again.
    call(&mut ui, "history_undo", json!({})).unwrap();
    call(&mut ui, "history_undo", json!({})).unwrap();
    call(&mut ui, "history_undo", json!({})).unwrap();
    assert!(ui.doc.meme_boxes().is_empty());
}

#[test]
fn a_caption_animation_on_an_animated_picture_keeps_its_length() {
    let root = folder("keep");
    let mut ui = meme_ui();
    ui.settings.agents_dirs = vec![root.clone()];
    let src = root.join("in.gif");
    write_gif(&src);
    call(
        &mut ui,
        "file_open",
        json!({"path": src.display().to_string()}),
    )
    .unwrap();
    call(&mut ui, "meme_use_as_animation", json!({})).unwrap();
    let e = call(&mut ui, "meme_use_as_animation", json!({})).unwrap_err();
    assert!(e.contains("already"), "{e}");
    call(&mut ui, "meme_captions_add", json!({"captions": ["HI"]})).unwrap();
    let before = ui.doc.anim().setup.duration;
    call(
        &mut ui,
        "meme_animate",
        json!({"animation": "pop_in", "seconds": 5}),
    )
    .unwrap();
    assert_eq!(ui.doc.anim().setup.duration, before);
    assert!(ui.doc.anim().cel_sheets().next().is_some());
    let _ = std::fs::remove_dir_all(&root);
}
