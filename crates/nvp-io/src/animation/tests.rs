use super::*;

/// A document of `n` frames, each a different flat colour with a hole, named with delays.
fn frames_doc(n: usize, w: u32, h: u32) -> Document {
    let mut doc = Document::new(w, h, 72.0);
    for i in 0..n {
        let id = doc
            .add_layer(
                None,
                frame_name(i + 1, 40 + 10 * i as u32),
                LayerKind::Pixel,
            )
            .unwrap();
        let px = doc.pixels_mut(id).unwrap();
        let c = [(i * 80 % 256) as u8, (255 - i * 60 % 256) as u8, 30, 255];
        for y in 0..h {
            for x in 0..w {
                if (x, y) != (0, 0) {
                    px.set_pixel(x, y, c);
                }
            }
        }
    }
    doc
}

fn frame_colour(doc: &Document, i: usize, x: u32, y: u32) -> [u8; 4] {
    let id = doc.roots()[i];
    doc.pixels(id).unwrap().pixel(x, y)
}

fn temp(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("nvp-anim-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

/// An animated WebP made by hand from lossless still frames (the `image` crate writes no
/// animated WebP): VP8X with the animation flag, ANIM, then one ANMF chunk per frame.
fn animated_webp(w: u32, h: u32, frames: &[([u8; 4], u32)]) -> Vec<u8> {
    use image::ImageEncoder;
    fn chunk(out: &mut Vec<u8>, tag: &[u8], data: &[u8]) {
        out.extend_from_slice(tag);
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(data);
        if data.len() % 2 == 1 {
            out.push(0);
        }
    }
    let u24 = |v: u32| {
        [
            (v & 0xff) as u8,
            ((v >> 8) & 0xff) as u8,
            ((v >> 16) & 0xff) as u8,
        ]
    };
    let mut body = Vec::new();
    let mut vp8x = vec![0x02 | 0x10, 0, 0, 0];
    vp8x.extend_from_slice(&u24(w - 1));
    vp8x.extend_from_slice(&u24(h - 1));
    chunk(&mut body, b"VP8X", &vp8x);
    chunk(&mut body, b"ANIM", &[0, 0, 0, 0, 0, 0]);
    for (c, delay) in frames {
        let px: Vec<u8> = (0..w * h).flat_map(|_| *c).collect();
        let mut still = Vec::new();
        image::codecs::webp::WebPEncoder::new_lossless(&mut still)
            .write_image(&px, w, h, image::ExtendedColorType::Rgba8)
            .unwrap();
        // The still file is RIFF....WEBP then its VP8L chunk: keep the chunk.
        let mut anmf = Vec::new();
        anmf.extend_from_slice(&u24(0));
        anmf.extend_from_slice(&u24(0));
        anmf.extend_from_slice(&u24(w - 1));
        anmf.extend_from_slice(&u24(h - 1));
        anmf.extend_from_slice(&u24(*delay));
        anmf.push(0x02); // do not blend: each frame replaces the canvas
        anmf.extend_from_slice(&still[12..]);
        chunk(&mut body, b"ANMF", &anmf);
    }
    let mut out = b"RIFF".to_vec();
    out.extend_from_slice(&((body.len() + 4) as u32).to_le_bytes());
    out.extend_from_slice(b"WEBP");
    out.extend_from_slice(&body);
    out
}

#[test]
fn delays_are_read_from_layer_names() {
    assert_eq!(delay_in_name("Frame 3 (80 ms)"), Some(80));
    assert_eq!(delay_in_name("Walk (120 ms) copy (40 ms)"), Some(40));
    assert_eq!(delay_in_name("Frame 3"), None);
    assert_eq!(delay_in_name("(x ms)"), None);
    assert_eq!(delay_in_name("(99999999 ms)"), Some(MAX_DELAY_MS));
    assert_eq!(frame_name(2, 70), "Frame 2 (70 ms)");
}

#[test]
fn only_animated_files_are_sniffed_as_animations() {
    let doc = frames_doc(2, 4, 3);
    let frames = frames_of(&doc, &AnimExport::default()).unwrap();
    let apng = encode_apng(4, 3, &frames, &AnimExport::default()).unwrap();
    let gif = encode_gif(4, 3, &frames, &AnimExport::default()).unwrap();
    assert_eq!(sniff(&apng), Some(AnimKind::Apng));
    assert_eq!(sniff(&gif), Some(AnimKind::Gif));
    let still = crate::encode_png(&crate::Rgba8Image {
        width: 2,
        height: 2,
        data: vec![9; 16],
        source_profile: None,
    })
    .unwrap();
    assert_eq!(sniff(&still), None);
    let webp = animated_webp(3, 2, &[([255, 0, 0, 255], 50), ([0, 0, 255, 255], 70)]);
    assert_eq!(sniff(&webp), Some(AnimKind::WebP));
    assert_eq!(sniff(b"RIFF\0\0\0\0WEBPVP8L"), None);
    assert_eq!(sniff(b""), None);
}

#[test]
fn an_apng_round_trip_keeps_every_frame_and_delay_exactly() {
    let doc = frames_doc(3, 7, 5);
    let path = temp("round.png");
    assert_eq!(export(&path, &doc, &AnimExport::default()).unwrap(), 3);
    assert_eq!(sniff_file(&path), Some(AnimKind::Apng));
    let back = import(&path).unwrap().doc;
    assert_eq!(back.canvas_size(), (7, 5));
    assert_eq!(back.roots().len(), 3);
    for i in 0..3 {
        let name = &back.layer(back.roots()[i]).unwrap().name;
        assert_eq!(delay_in_name(name), Some(40 + 10 * i as u32), "{name}");
        assert_eq!(frame_colour(&back, i, 3, 2), frame_colour(&doc, i, 3, 2));
        assert_eq!(
            frame_colour(&back, i, 0, 0)[3],
            0,
            "the hole stays transparent"
        );
    }
    std::fs::remove_dir_all(path.parent().unwrap()).ok();
}

#[test]
fn a_gif_round_trip_keeps_the_frames_their_delays_and_transparency() {
    let doc = frames_doc(4, 9, 6);
    let path = temp("round.gif");
    let opts = AnimExport {
        delay_ms: 200,
        loops: 3,
    };
    assert_eq!(export(&path, &doc, &opts).unwrap(), 4);
    let imported = import(&path).unwrap();
    let back = imported.doc;
    assert_eq!(back.roots().len(), 4);
    assert!(imported.warnings.iter().any(|w| w.contains("4 layers")));
    for i in 0..4 {
        let name = &back.layer(back.roots()[i]).unwrap().name;
        // GIF keeps hundredths of a second.
        assert_eq!(delay_in_name(name), Some(40 + 10 * i as u32), "{name}");
        let (a, b) = (frame_colour(&back, i, 4, 3), frame_colour(&doc, i, 4, 3));
        for c in 0..3 {
            assert!(a[c].abs_diff(b[c]) <= 8, "frame {i}: {a:?} vs {b:?}");
        }
        assert_eq!(frame_colour(&back, i, 0, 0)[3], 0);
    }
    std::fs::remove_dir_all(path.parent().unwrap()).ok();
}

#[test]
fn layers_without_a_delay_get_the_chosen_one_and_hidden_layers_are_not_frames() {
    let mut doc = frames_doc(3, 4, 4);
    let ids = doc.roots().to_vec();
    doc.layer_mut(ids[0]).unwrap().name = "Background".into();
    doc.layer_mut(ids[1]).unwrap().visible = false;
    let frames = frames_of(
        &doc,
        &AnimExport {
            delay_ms: 250,
            loops: 0,
        },
    )
    .unwrap();
    assert_eq!(frames.len(), 2);
    assert_eq!(frames[0].delay_ms, 250);
    assert_eq!(frames[1].delay_ms, 60);
    let empty = Document::new(4, 4, 72.0);
    assert!(frames_of(&empty, &AnimExport::default()).is_err());
    assert!(export(&temp("x.jpg"), &doc, &AnimExport::default()).is_err());
}

#[test]
fn an_animated_webp_opens_as_one_layer_per_frame() {
    let bytes = animated_webp(3, 2, &[([255, 0, 0, 255], 50), ([0, 0, 255, 255], 70)]);
    let back = import_bytes(&bytes).unwrap().doc;
    assert_eq!(back.roots().len(), 2);
    assert_eq!(frame_colour(&back, 0, 1, 1), [255, 0, 0, 255]);
    assert_eq!(frame_colour(&back, 1, 2, 0), [0, 0, 255, 255]);
    assert_eq!(
        delay_in_name(&back.layer(back.roots()[1]).unwrap().name),
        Some(70)
    );
}

#[test]
fn a_still_gif_is_one_ordinary_layer() {
    let doc = frames_doc(1, 5, 5);
    let frames = frames_of(&doc, &AnimExport::default()).unwrap();
    let gif = encode_gif(5, 5, &frames, &AnimExport::default()).unwrap();
    let back = import_bytes(&gif).unwrap();
    assert_eq!(back.doc.roots().len(), 1);
    assert_eq!(
        back.doc.layer(back.doc.roots()[0]).unwrap().name,
        "Background"
    );
    assert!(back.warnings.is_empty());
}

#[test]
fn the_frame_count_is_capped() {
    let frames: Vec<Frame> = (0..MAX_FRAMES + 5)
        .map(|i| Frame {
            rgba: vec![(i % 256) as u8, 0, 0, 255],
            delay_ms: 10,
        })
        .collect();
    let gif = encode_gif(1, 1, &frames, &AnimExport::default()).unwrap();
    let back = import_bytes(&gif).unwrap();
    assert_eq!(back.doc.roots().len(), MAX_FRAMES);
    assert!(back.warnings.iter().any(|w| w.contains("more than")));
}

#[test]
fn the_pixels_of_all_frames_together_are_capped() {
    // 10000 x 10000 = 100 MP per frame: the third frame would pass 200 MP. The GIF claims that
    // screen size with frames of one pixel, so the file is tiny.
    let frames: Vec<Frame> = (0..3)
        .map(|_| Frame {
            rgba: vec![1, 2, 3, 255],
            delay_ms: 10,
        })
        .collect();
    let mut gif = encode_gif(1, 1, &frames, &AnimExport::default()).unwrap();
    gif[6..8].copy_from_slice(&10_000u16.to_le_bytes());
    gif[8..10].copy_from_slice(&10_000u16.to_le_bytes());
    match import_bytes(&gif) {
        Ok(back) => {
            assert!(back.doc.roots().len() <= 2);
            assert!(back.warnings.iter().any(|w| w.contains("too large")));
        }
        // A decoder may also refuse the screen of that size: either is fine, never a third.
        Err(e) => assert!(!e.to_string().is_empty()),
    }
}

#[test]
fn damaged_animations_give_errors_or_fewer_frames_never_a_panic() {
    let doc = frames_doc(3, 6, 4);
    let frames = frames_of(&doc, &AnimExport::default()).unwrap();
    let files = [
        encode_gif(6, 4, &frames, &AnimExport::default()).unwrap(),
        encode_apng(6, 4, &frames, &AnimExport::default()).unwrap(),
        animated_webp(3, 2, &[([255, 0, 0, 255], 50), ([0, 9, 255, 128], 70)]),
    ];
    let mut seed = 0x9e37_79b9u32;
    for good in &files {
        for i in 0..150 {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let mut bad = good.clone();
            let at = 12 + (seed as usize) % (bad.len() - 12);
            bad[at] ^= 1 << (i % 8);
            let _ = import_bytes(&bad);
            let _ = import_bytes(&good[..(seed as usize) % good.len()]);
            let mut junk = good.clone();
            junk.extend(std::iter::repeat_n(0xAB, i));
            let _ = import_bytes(&junk);
        }
    }
    assert!(import_bytes(b"GIF89a").is_err());
    assert!(import_bytes(b"plain text").is_err());
}
