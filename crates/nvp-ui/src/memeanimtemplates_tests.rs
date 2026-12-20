//! The built-in ANIMATED meme templates: the generator (an ignored test) and the tests that keep
//! the committed files honest.
//!
//! An animated template is a static meme template (a layout from `templates()` above) with a
//! caption animation put on its captions by `Ui::meme_animate`, or the animated sticker. Every
//! file is an ordinary `.nvp` (the animation travels in the document) with the `meme.json`
//! entry. To remake them:
//!
//! ```text
//! NVP_WRITE_TEMPLATES=1 cargo test -p nvp-ui memeanimtemplates -- --ignored
//! ```
//!
//! That rewrites `assets/memes-animated/*.nvp` and the golden strips in
//! `tests/golden/memes-animated/` (three frames side by side, from the CPU composite).

use super::*;
use crate::animui::memeanim::CaptionAnim;
use crate::stickerui::StickerSpec;
use nvp_core::anim::Time;

struct AnimTemplate {
    id: &'static str,
    name: &'static str,
    description: &'static str,
    tags: &'static [&'static str],
    /// The static template it is made from; "" = the sticker.
    from: &'static str,
    kind: CaptionAnim,
    seconds: f64,
}

fn animated() -> Vec<AnimTemplate> {
    vec![
        AnimTemplate {
            id: "top-bottom-pop",
            name: "Top and bottom, captions pop in",
            description: "Two captions that pop in one after the other and hold.",
            tags: &["animated", "image", "caption", "classic"],
            from: "top-bottom",
            kind: CaptionAnim::PopIn,
            seconds: 2.5,
        },
        AnimTemplate {
            id: "subtitle-typed",
            name: "Subtitle typed out",
            description: "A subtitle under the picture that types itself letter by letter.",
            tags: &["animated", "subtitle", "typewriter"],
            from: "subtitle-bottom",
            kind: CaptionAnim::Typewriter,
            seconds: 4.0,
        },
        AnimTemplate {
            id: "caption-bar-shake",
            name: "Caption bar below, trembling",
            description: "A white caption bar whose text shakes, round and round.",
            tags: &["animated", "bar", "shake", "loop"],
            from: "caption-bar-below",
            kind: CaptionAnim::Shake,
            seconds: 3.0,
        },
        AnimTemplate {
            id: "before-after-slide",
            name: "Before and after, sliding in",
            description: "Two labelled pictures whose labels slide up and fade in.",
            tags: &["animated", "comparison", "slide"],
            from: "before-after",
            kind: CaptionAnim::SlideUp,
            seconds: 3.0,
        },
        AnimTemplate {
            id: "black-frame-wave",
            name: "Black frame title, wave",
            description: "A title on a black frame whose letters bob in a wave, round and round.",
            tags: &["animated", "frame", "wave", "loop"],
            from: "black-frame-title",
            kind: CaptionAnim::Wave,
            seconds: 4.0,
        },
        AnimTemplate {
            id: "round-sticker-pulse",
            name: "Round sticker, pulsing",
            description: "A round sticker with a die-cut border and a short word that pulses; a \
                          transparent square for chat sticker packs.",
            tags: &["animated", "sticker", "pulse", "loop"],
            from: "",
            kind: CaptionAnim::Pulse,
            seconds: 3.0,
        },
    ]
}

/// The sticker's tables (a static template shape: one round picture frame and one caption).
fn sticker_base() -> Template {
    Template {
        id: "round-sticker-pulse",
        name: "Round sticker, pulsing",
        description: "",
        tags: &["animated", "sticker", "pulse", "loop"],
        size: (512, 512),
        page: [255, 255, 255],
        style: "classic",
        items: vec![
            pic("Sticker picture", [48.0, 48.0, 416.0, 416.0], 3),
            Item::Caption {
                name: "Sticker word",
                rect: [96.0, 336.0, 320.0, 110.0],
                role: Role::Caption,
                style: "classic",
                size: 90.0,
                text: "YES",
                v: "centre",
                tint: None,
                align: None,
            },
        ],
    }
}

/// Builds the document of an animated template and its manifest.
fn build_animated(t: &AnimTemplate, tmp: &Path) -> (Ui, MemeManifest) {
    let mut base = if t.from.is_empty() {
        sticker_base()
    } else {
        templates()
            .into_iter()
            .find(|b| b.id == t.from)
            .unwrap_or_else(|| panic!("no static template {}", t.from))
    };
    base.id = t.id;
    base.name = t.name;
    base.description = t.description;
    base.tags = t.tags;
    let mut b = build(&base, tmp);
    let captions: Vec<LayerId> = b.boxes.iter().map(|c| LayerId(c.layer as u32)).collect();
    if t.from.is_empty() {
        // A sticker has no page behind it: take the white background off, round the picture
        // frame, give it the die-cut border and animate the sticker and its word.
        let bg = b.ui.doc.walk().first().copied().expect("a background");
        call(&mut b.ui, "layer_delete", json!({"layer": bg.0}));
        let pic = LayerId(b.slots[0].layer as u32);
        call(
            &mut b.ui,
            "frame_set",
            json!({"layer": pic.0, "shape": "rounded", "radius": 208}),
        );
        let spec = StickerSpec {
            fit_canvas: false,
            ..StickerSpec::default()
        };
        let made = b.ui.make_sticker(pic, &spec).expect("sticker");
        let mut layers = captions.clone();
        layers.push(made.group.expect("the sticker's group"));
        b.ui.meme_animate(t.kind, t.seconds, true, &[], &layers)
            .expect("animate");
    } else {
        b.ui.meme_animate(t.kind, t.seconds, true, &[], &captions)
            .expect("animate");
    }
    let m = manifest(&base, &b);
    (b.ui, m)
}

fn anim_assets_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/memes-animated")
}

fn anim_golden_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/memes-animated")
}

/// A copy of `doc` that redraws animated text with the program's fonts when it is posed (a
/// document read from a file has no painter yet).
fn posable(doc: &nvp_core::Document) -> nvp_core::Document {
    let mut ui = test_ui();
    ui.doc = doc.clone();
    ui.ensure_sharp_painter();
    ui.doc
}

/// Three frames of the animation (start, a third, two thirds) side by side, each reduced to at
/// most 200 px on the long side, 8-bit sRGB on white.
fn strip(doc: &nvp_core::Document) -> nvp_io::Rgba8Image {
    let doc = &posable(doc);
    let setup = doc.anim().setup;
    let mut frames = Vec::new();
    for n in 0..3 {
        let t = Time(setup.duration.0 * n / 3);
        let posed = nvp_core::anim::document_at(doc, t);
        frames.push(picture(&posed, 200));
    }
    let h = frames.iter().map(|f| f.height).max().unwrap_or(1);
    let w: u32 = frames.iter().map(|f| f.width).sum();
    let mut data = vec![255u8; (w * h * 4) as usize];
    let mut x0 = 0;
    for f in &frames {
        for y in 0..f.height {
            let from = (y * f.width * 4) as usize;
            let to = ((y * w + x0) * 4) as usize;
            let n = (f.width * 4) as usize;
            data[to..to + n].copy_from_slice(&f.data[from..from + n]);
        }
        x0 += f.width;
    }
    nvp_io::Rgba8Image {
        width: w,
        height: h,
        data,
        source_profile: None,
    }
}

/// Regenerates `assets/memes-animated/*.nvp` and the golden strips.
#[test]
#[ignore = "writes the committed template files; run with NVP_WRITE_TEMPLATES=1"]
fn write_the_animated_templates() {
    if std::env::var_os("NVP_WRITE_TEMPLATES").is_none() {
        eprintln!("set NVP_WRITE_TEMPLATES=1 to write the files");
        return;
    }
    std::fs::create_dir_all(anim_assets_dir()).unwrap();
    std::fs::create_dir_all(anim_golden_dir()).unwrap();
    let tmp = scratch("anim-write");
    for t in animated() {
        let (ui, m) = build_animated(&t, &tmp);
        let file = anim_assets_dir().join(format!("{}.nvp", t.id));
        nvp_io::memetemplate::save_template(&file, &ui.doc, &m).expect("save");
        let png = nvp_io::encode_png(&strip(&ui.doc)).unwrap();
        std::fs::write(anim_golden_dir().join(format!("{}.png", t.id)), png).unwrap();
        eprintln!(
            "{}: {} bytes",
            t.id,
            std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0)
        );
    }
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn there_are_four_to_six_animated_templates_with_unique_descriptive_names() {
    let all = animated();
    assert!((4..=6).contains(&all.len()), "{}", all.len());
    let mut ids: Vec<_> = all.iter().map(|t| t.id).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), all.len());
    let statics: Vec<String> = templates().iter().map(|t| t.name.to_lowercase()).collect();
    for t in &all {
        assert!(t.tags.contains(&"animated"), "{}", t.id);
        assert!(!t.description.is_empty());
        assert!(!statics.contains(&t.name.to_lowercase()), "{}", t.id);
        assert!(
            t.id.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        );
        assert_ne!(t.kind, CaptionAnim::None);
        assert!((1.0..=6.0).contains(&t.seconds));
        // The same neutral-wording rule as the static templates.
        let text = format!("{} {} {}", t.id, t.name, t.description).to_lowercase();
        for banned in ["impact", "drake", "doge", "pepe", "troll"] {
            assert!(!text.contains(banned), "{}", t.id);
        }
    }
}

#[test]
fn each_animated_template_animates_its_captions_and_keeps_them_fitting() {
    let tmp = scratch("anim-build");
    for t in animated() {
        let (mut ui, m) = build_animated(&t, &tmp);
        let anim = ui.doc.anim_arc();
        assert!(!anim.is_empty(), "{}: no animation", t.id);
        let setup = anim.setup;
        let secs = setup.duration.seconds();
        assert!((secs - t.seconds).abs() < 0.05, "{}: {secs} s", t.id);
        assert!(setup.loop_play, "{}", t.id);
        for b in &m.boxes {
            let id = b.layer;
            let animated = anim.layer_tracks(id).next().is_some();
            assert!(animated, "{}: caption {} has no keys", t.id, b.id);
            // The picture frame is never touched.
            let got = call(&mut ui, "layer_get", json!({"layer": id.0}));
            assert_eq!(got["text"]["overflow"], json!(false), "{}: {got}", t.id);
        }
        // The animation really changes the picture, and a looping one ends where it began.
        let pd = posable(&ui.doc);
        let a = picture(&nvp_core::anim::document_at(&pd, Time::ZERO), 160);
        let mid = nvp_core::anim::document_at(&pd, Time(setup.duration.0 / 3));
        let b = picture(&mid, 160);
        let (mean, far) = difference(&a, &b);
        assert!(
            mean > 0.0 || far > 0.0,
            "{}: the first frame equals a later one",
            t.id
        );
        let tmpl = nvp_io::memetemplate::template_bytes(&ui.doc, &m).expect("saves");
        let back = nvp_io::memetemplate::load_template_bytes(&tmpl).expect("loads");
        assert_eq!(back.manifest, m, "{}", t.id);
        assert_eq!(back.doc.anim().track_count(), ui.doc.anim().track_count());
    }
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn the_cycling_templates_end_where_they_begin() {
    let tmp = scratch("anim-loop");
    for t in animated().iter().filter(|t| t.kind.cycles()) {
        let (ui, _) = build_animated(t, &tmp);
        let setup = ui.doc.anim().setup;
        let pd = posable(&ui.doc);
        let first = picture(&nvp_core::anim::document_at(&pd, Time::ZERO), 160);
        let last = picture(
            &nvp_core::anim::document_at(&pd, Time(setup.duration.0)),
            160,
        );
        let (mean, far) = difference(&first, &last);
        assert!(
            mean < 0.3 && far < 0.002,
            "{}: the loop jumps (mean {mean}, far {far})",
            t.id
        );
    }
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn the_committed_animated_files_are_what_the_generator_makes_now() {
    let tmp = scratch("anim-fresh");
    for t in animated() {
        let file = anim_assets_dir().join(format!("{}.nvp", t.id));
        let loaded = nvp_io::nvp::load(&file).unwrap_or_else(|e| {
            panic!("{}: cannot load {} ({e}); run NVP_WRITE_TEMPLATES=1 cargo test -p nvp-ui memeanimtemplates -- --ignored", t.id, file.display())
        });
        let (ui, m) = build_animated(&t, &tmp);
        let (mean, far) = difference(&strip(&loaded), &strip(&ui.doc));
        assert!(
            mean < 0.05 && far < 0.0005,
            "{}: the file differs from a fresh build (mean {mean}, far {far}); rewrite it with NVP_WRITE_TEMPLATES=1",
            t.id
        );
        assert_eq!(loaded.anim().setup, ui.doc.anim().setup, "{}", t.id);
        assert_eq!(loaded.anim().track_count(), ui.doc.anim().track_count());
        assert_eq!(read_manifest(&file).as_ref(), Some(&m), "{}", t.id);
    }
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn every_animated_template_looks_like_its_golden_strip() {
    for t in animated() {
        let file = anim_assets_dir().join(format!("{}.nvp", t.id));
        let doc = nvp_io::nvp::load(&file).expect("template loads");
        let got = strip(&doc);
        let want = nvp_io::read_image(&anim_golden_dir().join(format!("{}.png", t.id)))
            .unwrap_or_else(|e| panic!("{}: no golden strip ({e})", t.id));
        let (mean, far) = difference(&got, &want);
        assert!(
            mean < 0.6 && far < 0.004,
            "{}: differs from the golden strip (mean {mean}, far {far})",
            t.id
        );
    }
}

#[test]
fn the_animated_files_are_small_and_name_only_shipped_fonts() {
    let shipped: Vec<_> = nvp_text::DISPLAY_FONTS.iter().map(|f| f.0).collect();
    let mut total = 0;
    for t in animated() {
        let file = anim_assets_dir().join(format!("{}.nvp", t.id));
        let size = std::fs::metadata(&file).expect("file").len();
        assert!(size < 600_000, "{} is {size} bytes", t.id);
        total += size;
        let t2 = nvp_io::memetemplate::load_template(&file).expect("template");
        assert!(t2.notes.is_empty(), "{}: {:?}", t.id, t2.notes);
        assert_eq!(t2.manifest.id, t.id);
        assert_eq!(t2.manifest.name, t.name);
        for c in &t2.manifest.boxes {
            let (frame, data) = t2.doc.text_part(c.layer).expect("a text box");
            assert!(
                shipped.contains(&data.family.as_str()),
                "{}: {}",
                t.id,
                data.family
            );
            assert!(!frame.auto_size && frame.fit.is_some(), "{}", t.id);
        }
    }
    assert!(total < 3_000_000, "all animated templates: {total} bytes");
}

#[test]
fn the_assets_folder_holds_exactly_the_generated_animated_files() {
    let mut have: Vec<String> = std::fs::read_dir(anim_assets_dir())
        .expect("assets/memes-animated")
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    have.sort();
    let mut want: Vec<String> = animated().iter().map(|t| format!("{}.nvp", t.id)).collect();
    want.sort();
    assert_eq!(have, want);
}

#[test]
fn the_compiled_in_animated_table_is_the_committed_folder() {
    let ids: Vec<&str> = memetemplates::ANIMATED_FILES.iter().map(|f| f.0).collect();
    let want: Vec<&str> = animated().iter().map(|t| t.id).collect();
    assert_eq!(ids, want);
    for (id, bytes) in memetemplates::ANIMATED_FILES {
        let on_disk = std::fs::read(anim_assets_dir().join(format!("{id}.nvp"))).unwrap();
        assert!(
            on_disk == *bytes,
            "{id}: the compiled-in copy is old; rebuild"
        );
    }
}

#[test]
fn the_gallery_lists_the_animated_templates_and_opens_them_animated() {
    let mut ui = test_ui();
    let all = ui.meme_templates();
    for t in animated() {
        let info = all
            .iter()
            .find(|i| i.manifest.id == t.id)
            .unwrap_or_else(|| panic!("{} is not in the gallery", t.id));
        assert!(info.manifest.tags.iter().any(|g| g == "animated"));
    }
    let id = animated()[0].id;
    let boxes = ui.meme_new(id).expect("a new meme");
    assert!(!boxes.is_empty());
    assert!(!ui.doc.anim().is_empty(), "the new meme is animated");
    let first = ui.doc.meme_boxes()[0].layer;
    assert!(ui.doc.anim().layer_tracks(first).next().is_some());
}

#[test]
fn damaged_animated_template_files_are_refused_without_a_panic() {
    for (id, bytes) in memetemplates::ANIMATED_FILES {
        for cut in [0, 10, bytes.len() / 3, bytes.len() / 2, bytes.len() - 3] {
            let _ = nvp_io::memetemplate::load_template_bytes(&bytes[..cut]);
        }
        let mut flipped = bytes.to_vec();
        for i in (0..flipped.len()).step_by(997) {
            flipped[i] ^= 0x5A;
        }
        let _ = nvp_io::memetemplate::load_template_bytes(&flipped);
        let _ = id;
    }
}
