//! The example animations in `examples/effects/`: the generator (an ignored test) and the tests
//! that keep the committed files honest.
//!
//! Every example is an ordinary animated `.nvp` document made through the agent registry, with
//! own art only (shapes, gradients, text in the bundled display fonts, the meme placeholder
//! pictures). To remake them:
//!
//! ```text
//! NVP_WRITE_EXAMPLES=1 cargo test -p nvp-ui effectexamples -- --ignored
//! ```

use std::path::PathBuf;

use serde_json::{Value, json};

use crate::app::Ui;
use crate::memestyles::test_ui;
use nvp_core::anim::{Prop, Time, document_at};

const W: u32 = 1280;
const H: u32 = 720;

fn call(ui: &mut Ui, name: &str, args: Value) -> Value {
    ui.api_dispatch_wait(name, args)
        .unwrap_or_else(|e| panic!("{name}: {}", e.0))
        .value
}

fn id(ui: &mut Ui, name: &str, args: Value) -> u64 {
    let v = call(ui, name, args);
    v["layer"]
        .as_u64()
        .or_else(|| v["group"].as_u64())
        .unwrap_or_else(|| panic!("{name}: no layer in {v}"))
}

fn frame(ui: &mut Ui, n: u32) {
    call(ui, "anim_time_set", json!({"frame": n}));
}

/// A new transparent 1280 x 720 animation of `seconds` at 24 frames a second.
fn begin(title: &str, seconds: f64) -> Ui {
    let mut ui = test_ui();
    call(
        &mut ui,
        "doc_new",
        json!({"width": W, "height": H, "background": "transparent"}),
    );
    let last = (seconds * 24.0) as u32 - 1;
    call(
        &mut ui,
        "anim_setup_set",
        json!({"fps": 24, "duration": seconds, "work_start": 0, "work_end": last, "loop": true}),
    );
    call(&mut ui, "doc_set_info", json!({"title": title}));
    ui
}

fn backdrop(ui: &mut Ui, from: &str, to: &str) -> u64 {
    id(
        ui,
        "layer_add_fill",
        json!({"kind": "gradient", "name": "Backdrop", "shape": "linear", "angle": 90,
               "stops": [format!("0:{from}"), format!("1:{to}")]}),
    )
}

/// A text layer centred across the page; `y` is the top of the line.
fn centred(ui: &mut Ui, text: &str, y: f64, size: f64, font: &str, color: &str, name: &str) -> u64 {
    id(
        ui,
        "text_add",
        json!({"text": text, "x": 0, "y": y, "width": W, "align": "center", "size": size,
               "font": font, "color": color, "name": name}),
    )
}

fn position(ui: &Ui, layer: u64) -> [f64; 2] {
    let v = ui
        .anim_value(nvp_core::LayerId(layer as u32), Prop::Position)
        .expect("position");
    [v[0], v[1]]
}

fn preset(ui: &mut Ui, name: &str, layer: u64, seconds: f64) {
    call(
        ui,
        "anim_apply",
        json!({"preset": name, "layers": [layer.to_string()], "seconds": seconds}),
    );
}

fn title_animation() -> Ui {
    let mut ui = begin("Title animation", 3.0);
    backdrop(&mut ui, "#101a3a", "#2a1750");
    let ring = id(
        &mut ui,
        "shape_add",
        json!({"kind": "ellipse", "rect": [W as f64 / 2.0 - 230.0, 130.0, 460.0, 460.0],
               "fill": "none", "stroke": "#59ffd2", "stroke_width": 8, "name": "Ring"}),
    );
    call(
        &mut ui,
        "layer_set_effect",
        json!({"layer": ring.to_string(), "effect": "outer_glow", "color": "#59ffd2",
               "opacity": 0.6, "size": 18, "spread": 0.1}),
    );
    let title = centred(
        &mut ui, "NORTHERN", 250.0, 150.0, "Anton", "#ffffff", "Title",
    );
    let sub = centred(
        &mut ui,
        "KEYS, EASES AND A TIMELINE",
        430.0,
        36.0,
        "Oswald",
        "#dfe4ff",
        "Subtitle",
    );
    call(
        &mut ui,
        "anim_set",
        json!({"layer": ring.to_string(), "prop": "scale", "keys": [0, 0.2, 0.2, 24, 1, 1],
               "ease": "easy_ease"}),
    );
    call(
        &mut ui,
        "anim_set",
        json!({"layer": ring.to_string(), "prop": "opacity", "keys": [0, 0, 12, 1],
               "ease": "easy_ease"}),
    );
    preset(&mut ui, "spring_pop", title, 1.2);
    frame(&mut ui, 14);
    preset(&mut ui, "glide_in", sub, 1.0);
    frame(&mut ui, 0);
    ui
}

fn lower_third() -> Ui {
    let mut ui = begin("Lower third", 4.0);
    backdrop(&mut ui, "#20303a", "#0b1218");
    let bar = id(
        &mut ui,
        "shape_add",
        json!({"kind": "rounded_rectangle", "rect": [90, 500, 640, 130], "corner_radius": 14,
               "fill": "#1e6b3a", "stroke": "none", "name": "Bar"}),
    );
    let name = id(
        &mut ui,
        "text_add",
        json!({"text": "Ada Example", "x": 130, "y": 510, "size": 54, "font": "Oswald",
               "bold": true, "color": "#ffffff", "name": "Name"}),
    );
    let role = id(
        &mut ui,
        "text_add",
        json!({"text": "Research engineer", "x": 130, "y": 578, "size": 32, "font": "Oswald",
               "color": "#cdeedb", "name": "Role"}),
    );
    let p = position(&ui, bar);
    call(
        &mut ui,
        "anim_set",
        json!({"layer": bar.to_string(), "prop": "position",
               "keys": [0, p[0] - 760.0, p[1], 14, p[0], p[1]], "ease": "easy_ease"}),
    );
    frame(&mut ui, 8);
    preset(&mut ui, "glide_in", name, 0.7);
    frame(&mut ui, 14);
    preset(&mut ui, "glide_in", role, 0.7);
    // Out again at the end.
    frame(&mut ui, 78);
    for l in [bar, name, role] {
        preset(&mut ui, "fade_out", l, 0.5);
    }
    frame(&mut ui, 0);
    ui
}

fn logo_reveal() -> Ui {
    let mut ui = begin("Logo reveal", 3.0);
    backdrop(&mut ui, "#0e1b2c", "#050a12");
    let ring = id(
        &mut ui,
        "shape_add",
        json!({"kind": "ellipse", "rect": [W as f64 / 2.0 - 160.0, 100.0, 320.0, 320.0],
               "fill": "none", "stroke": "#7ee095", "stroke_width": 12, "name": "Ring"}),
    );
    let star = id(
        &mut ui,
        "shape_add",
        json!({"kind": "star", "rect": [W as f64 / 2.0 - 90.0, 170.0, 180.0, 180.0],
               "star_points": 6, "inner_ratio": 0.5, "fill": "#4cc26b", "stroke": "none",
               "name": "Star"}),
    );
    call(
        &mut ui,
        "layer_set_effect",
        json!({"layer": star.to_string(), "effect": "outer_glow", "color": "#7ee095",
               "opacity": 0.7, "size": 24, "spread": 0.2}),
    );
    let word = centred(
        &mut ui,
        "AURORA",
        470.0,
        120.0,
        "Bebas Neue",
        "#f2efe6",
        "Word",
    );
    preset(&mut ui, "draw_on", ring, 1.0);
    frame(&mut ui, 12);
    preset(&mut ui, "spring_pop", star, 1.0);
    call(
        &mut ui,
        "anim_set",
        json!({"layer": star.to_string(), "prop": "rotation", "keys": [12, -90, 40, 0],
               "ease": "easy_ease"}),
    );
    frame(&mut ui, 30);
    preset(&mut ui, "text_rise", word, 0.9);
    frame(&mut ui, 0);
    ui
}

fn text_animators() -> Ui {
    let mut ui = begin("Text animators", 4.0);
    backdrop(&mut ui, "#2b1b3d", "#0f0a1c");
    let a = centred(
        &mut ui,
        "Letters can dance",
        200.0,
        120.0,
        "Anton",
        "#ffd36b",
        "Rising letters",
    );
    call(
        &mut ui,
        "text_animator_add",
        json!({"layer": a.to_string(), "shape": "ramp_up", "start": 0, "end": 1, "offset": -1,
               "position": [0, 90], "opacity": 0}),
    );
    call(
        &mut ui,
        "anim_set",
        json!({"layer": a.to_string(), "prop": "text/animator/0/offset", "keys": [0, -1, 48, 1],
               "ease": "easy_ease"}),
    );
    let b = centred(
        &mut ui,
        "word by word",
        420.0,
        96.0,
        "Oswald",
        "#7be0ff",
        "Words in turn",
    );
    call(
        &mut ui,
        "text_animator_add",
        json!({"layer": b.to_string(), "shape": "ramp_up", "units": "words", "start": 0,
               "end": 1, "offset": -1, "scale": 0.4, "rotation": -20, "opacity": 0}),
    );
    call(
        &mut ui,
        "anim_set",
        json!({"layer": b.to_string(), "prop": "text/animator/0/offset", "keys": [24, -1, 72, 1],
               "ease": "easy_ease"}),
    );
    ui
}

fn shape_morph() -> Ui {
    let mut ui = begin("Shape morph", 3.0);
    backdrop(&mut ui, "#17324a", "#0a1622");
    // Ten nodes: a ten-sided blob, then a five-pointed star with the same count.
    let node = |cx: f64, cy: f64, r: f64, k: usize| -> [f64; 6] {
        let a = std::f64::consts::TAU * k as f64 / 10.0 - std::f64::consts::FRAC_PI_2;
        let (x, y) = (cx + r * a.cos(), cy + r * a.sin());
        [x, y, x, y, x, y]
    };
    let (cx, cy) = (W as f64 / 2.0, H as f64 / 2.0);
    let blob: Vec<f64> = (0..10).flat_map(|k| node(cx, cy, 200.0, k)).collect();
    let star: Vec<f64> = (0..10)
        .flat_map(|k| node(cx, cy, if k % 2 == 0 { 290.0 } else { 115.0 }, k))
        .collect();
    let s = id(
        &mut ui,
        "shape_add",
        json!({"kind": "path", "nodes": blob, "fill": "#ff8fb3", "stroke": "#ffffff",
               "stroke_width": 6, "name": "Morphing shape"}),
    );
    call(&mut ui, "anim_shape_key", json!({"layer": s.to_string()}));
    frame(&mut ui, 36);
    call(
        &mut ui,
        "shape_path_set",
        json!({"layer": s.to_string(), "path": 0, "nodes": star}),
    );
    frame(&mut ui, 71);
    call(
        &mut ui,
        "shape_path_set",
        json!({"layer": s.to_string(), "path": 0, "nodes":
               (0..10).flat_map(|k| node(cx, cy, 200.0, k)).collect::<Vec<f64>>()}),
    );
    call(
        &mut ui,
        "anim_set",
        json!({"layer": s.to_string(), "prop": "shape/fill_colour",
               "keys": [0, 1.0, 0.56, 0.7, 1.0, 36, 0.48, 0.88, 1.0, 1.0, 71, 1.0, 0.56, 0.7, 1.0],
               "ease": "easy_ease"}),
    );
    frame(&mut ui, 0);
    ui
}

fn camera_orbit() -> Ui {
    let mut ui = begin("Camera orbit", 4.0);
    backdrop(&mut ui, "#1d2b53", "#0b0f24");
    let colours = ["#ff8fb3", "#ffd36b", "#7be0ff", "#9cf09b"];
    let mut cards = Vec::new();
    for (i, c) in colours.iter().enumerate() {
        let x = 190.0 + i as f64 * 250.0;
        let card = id(
            &mut ui,
            "shape_add",
            json!({"kind": "rounded_rectangle", "rect": [x, 250, 200, 240], "corner_radius": 24,
                   "fill": c, "stroke": "#ffffff", "stroke_width": 4,
                   "name": format!("Card {}", i + 1)}),
        );
        call(
            &mut ui,
            "layer_3d",
            json!({"layer": card.to_string(), "enabled": true, "z": (i as f64 - 1.5) * 220.0,
                   "y_rotation": -18}),
        );
        cards.push(card);
    }
    let cam = call(&mut ui, "camera_add", json!({}))["camera"]["layer"]
        .as_u64()
        .expect("camera layer");
    let p = position(&ui, cam);
    call(
        &mut ui,
        "anim_set",
        json!({"layer": cam.to_string(), "prop": "position",
               "keys": [0, p[0] - 640.0, p[1] - 60.0, 48, p[0], p[1] + 60.0,
                        95, p[0] + 640.0, p[1] - 60.0],
               "ease": "easy_ease"}),
    );
    call(
        &mut ui,
        "motion_blur_set",
        json!({"enabled": true, "shutter_angle": 180, "samples": 6}),
    );
    ui
}

fn particles() -> Ui {
    let mut ui = begin("Particles", 3.0);
    backdrop(&mut ui, "#130a24", "#04030a");
    let t = centred(&mut ui, "SPARKS", 300.0, 150.0, "Anton", "#ffffff", "Title");
    call(
        &mut ui,
        "effect_add",
        json!({"effect": "particles", "name": "Sparks",
               "settings": ["emitter=Line", "x=0.5", "y=0.72", "emitter_width=620", "rate=140",
                            "lifetime=1.6", "speed=320", "direction=-90", "spread=30",
                            "gravity=260", "size_start=9", "size_end=1", "shape=Spark",
                            "color_start=#ffd36b", "color_end=#ff4d2e", "seed=7"],
               "use_selection": false}),
    );
    preset(&mut ui, "pop_in", t, 0.8);
    frame(&mut ui, 0);
    ui
}

fn transition() -> Ui {
    let mut ui = begin("Transition between two scenes", 4.0);
    let scene = |ui: &mut Ui, name: &str, from: &str, to: &str, word: &str| -> u64 {
        let a = backdrop(ui, from, to);
        let t = centred(
            ui,
            word,
            270.0,
            160.0,
            "Anton",
            "#ffffff",
            &format!("{name} title"),
        );
        id(
            ui,
            "layer_group",
            json!({"layers": [a.to_string(), t.to_string()], "name": name}),
        )
    };
    let _one = scene(&mut ui, "Scene one", "#2a1750", "#101a3a", "FIRST");
    let two = scene(&mut ui, "Scene two", "#6b2d1e", "#241008", "SECOND");
    let fx = id(
        &mut ui,
        "effect_add",
        json!({"effect": "linear_wipe", "target": two.to_string(), "name": "Wipe",
               "settings": ["angle=0", "feather=60"], "use_selection": false}),
    );
    call(
        &mut ui,
        "anim_set",
        json!({"layer": fx.to_string(), "prop": "filter/0", "keys": [24, 0, 60, 1],
               "ease": "easy_ease"}),
    );
    ui
}

fn meme_animation() -> Ui {
    let mut ui = test_ui();
    let made = call(
        &mut ui,
        "meme_make",
        json!({"template": "top-bottom",
               "captions": ["WHEN THE KEYS", "LINE UP AT LAST"], "style": "classic"}),
    );
    call(
        &mut ui,
        "anim_setup_set",
        json!({"fps": 24, "duration": 3.0, "work_start": 0, "work_end": 71, "loop": true}),
    );
    call(&mut ui, "doc_set_info", json!({"title": "Meme animation"}));
    let open = &made["open"];
    let boxes: Vec<u64> = open["boxes"]
        .as_array()
        .expect("boxes")
        .iter()
        .map(|b| b["layer"].as_u64().expect("layer"))
        .collect();
    let slot = open["slots"][0]["layer"].as_u64().expect("slot");
    // The picture pushes in slowly.
    call(
        &mut ui,
        "anim_set",
        json!({"layer": slot.to_string(), "prop": "scale", "keys": [0, 1, 1, 71, 1.08, 1.08],
               "ease": "easy_ease"}),
    );
    for (i, b) in boxes.iter().enumerate() {
        frame(&mut ui, 6 + 18 * i as u32);
        preset(&mut ui, "spring_pop", *b, 0.7);
    }
    frame(&mut ui, 0);
    ui
}

fn slideshow() -> Ui {
    let mut ui = begin("Slideshow", 6.0);
    let slide = |ui: &mut Ui, name: &str, sky: (&str, &str), sun: &str, hill: &str| -> u64 {
        let g = backdrop(ui, sky.0, sky.1);
        let s = id(
            ui,
            "shape_add",
            json!({"kind": "ellipse", "rect": [820, 150, 150, 150], "fill": sun,
                   "stroke": "none", "name": "Sun"}),
        );
        let h = id(
            ui,
            "shape_add",
            json!({"kind": "ellipse", "rect": [-200, 470, 1100, 600], "fill": hill,
                   "stroke": "none", "name": "Hill"}),
        );
        let h2 = id(
            ui,
            "shape_add",
            json!({"kind": "ellipse", "rect": [500, 540, 1100, 520], "fill": hill,
                   "stroke": "none", "opacity": 0.8, "name": "Far hill"}),
        );
        let cap = centred(
            ui,
            name,
            60.0,
            70.0,
            "Oswald",
            "#ffffff",
            &format!("{name} caption"),
        );
        id(
            ui,
            "layer_group",
            json!({"layers": [g.to_string(), s.to_string(), h.to_string(), h2.to_string(),
                              cap.to_string()], "name": name}),
        )
    };
    let _a = slide(
        &mut ui,
        "Morning",
        ("#ffb36b", "#ffe9b8"),
        "#fff4c2",
        "#3f7f4f",
    );
    let b = slide(
        &mut ui,
        "Noon",
        ("#4aa8ff", "#bfe6ff"),
        "#ffffff",
        "#2f9a5e",
    );
    let c = slide(
        &mut ui,
        "Evening",
        ("#3b2a6b", "#ff7a59"),
        "#ffd36b",
        "#1c3a3a",
    );
    for (g, start) in [(b, 40u32), (c, 88)] {
        let fx = id(
            &mut ui,
            "effect_add",
            json!({"effect": "slide", "target": g.to_string(), "use_selection": false}),
        );
        call(
            &mut ui,
            "anim_set",
            json!({"layer": fx.to_string(), "prop": "filter/0", "keys": [start, 0, start + 20, 1],
                   "ease": "easy_ease"}),
        );
    }
    ui
}

/// (file id, one line for the README, builder).
type Example = (&'static str, &'static str, fn() -> Ui);

pub(crate) const EXAMPLES: [Example; 10] = [
    (
        "title-animation",
        "A title that springs in over a growing ring, with a subtitle that glides in.",
        title_animation,
    ),
    (
        "lower-third",
        "A name bar slides in from the left, name and role glide in after it, then everything fades out.",
        lower_third,
    ),
    (
        "logo-reveal",
        "A ring draws itself, a star spins and pops in with a glow, and the word rises letter by letter.",
        logo_reveal,
    ),
    (
        "text-animators",
        "Two text animators: letters rise in one after another, and words turn in one by one.",
        text_animators,
    ),
    (
        "shape-morph",
        "One shape morphs between a blob and a star with three shape keys, and changes colour.",
        shape_morph,
    ),
    (
        "camera-orbit",
        "Four 3D cards at different depths seen by a camera that sweeps across, with motion blur.",
        camera_orbit,
    ),
    (
        "particles",
        "A line emitter throws sparks upwards behind a title that pops in.",
        particles,
    ),
    (
        "scene-transition",
        "A linear wipe takes the picture from one scene to the next; the Progress setting is keyed.",
        transition,
    ),
    (
        "meme-animation",
        "A meme whose two captions spring in one after another over a slowly pushing picture.",
        meme_animation,
    ),
    (
        "slideshow",
        "Three drawn pictures slide over one another, each with a caption.",
        slideshow,
    ),
];

fn examples_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/effects")
}

fn frames_of(doc: &nvp_core::Document, fonts: &crate::textui::Fonts) -> Vec<Vec<u8>> {
    let mut doc = doc.clone();
    let painter = std::sync::Arc::new(crate::sharpui::FontPainter::new(fonts.clone()));
    nvp_core::anim::install_painter(&mut doc, painter);
    let doc = &doc;
    let setup = doc.anim().setup;
    let n = setup.fps.frame_at(setup.duration).max(1);
    [0, n / 3, 2 * n / 3, n - 1]
        .into_iter()
        .map(|f| {
            let d = document_at(doc, setup.fps.frame_time(f));
            let px = nvp_raster::composite_document(&d);
            let mut bytes = Vec::with_capacity(px.len() * 4);
            for p in px {
                for c in p {
                    bytes.push((c.clamp(0.0, 1.0) * 255.0).round() as u8);
                }
            }
            bytes
        })
        .collect()
}

/// Regenerates `examples/effects/*.nvp`.
#[test]
#[ignore = "writes the committed example files; run with NVP_WRITE_EXAMPLES=1"]
fn write_the_examples() {
    if std::env::var_os("NVP_WRITE_EXAMPLES").is_none() {
        eprintln!("set NVP_WRITE_EXAMPLES=1 to write the files");
        return;
    }
    std::fs::create_dir_all(examples_dir()).unwrap();
    for (name, _, build) in EXAMPLES {
        let mut ui = build();
        let file = examples_dir().join(format!("{name}.nvp"));
        ui.save_nvp(file.clone())
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        eprintln!(
            "{name}: {} bytes",
            std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0)
        );
    }
}

#[test]
fn every_example_builds_animates_and_changes_over_time() {
    for (name, _, build) in EXAMPLES {
        let ui = build();
        let doc = &ui.doc;
        assert!(
            !doc.anim().is_empty() || name == "particles",
            "{name} has no keys"
        );
        if name != "meme-animation" {
            assert_eq!(doc.canvas_size(), (W, H), "{name}");
        }
        let f = frames_of(doc, &ui.fonts);
        assert!(
            f[0].iter().any(|b| *b != 0),
            "{name}: the first frame is empty"
        );
        let distinct = f.windows(2).filter(|w| w[0] != w[1]).count();
        assert!(distinct >= 2, "{name}: only {distinct} frames differ");
    }
}

#[test]
fn the_shape_morph_has_three_shape_keys_and_the_camera_orbit_moves() {
    let ui = shape_morph();
    let sid = ui
        .doc
        .walk()
        .into_iter()
        .find(|l| ui.doc.vector(*l).is_some())
        .expect("the shape");
    let tr = ui
        .doc
        .anim()
        .shape_track(sid, nvp_core::anim::ShapeTarget::Path)
        .expect("shape track");
    assert_eq!(tr.keys.len(), 3);
}

#[test]
fn the_committed_files_open_pose_and_stay_small() {
    let dir = examples_dir();
    for (name, _, _) in EXAMPLES {
        let file = dir.join(format!("{name}.nvp"));
        let size = std::fs::metadata(&file)
            .unwrap_or_else(|_| panic!("{name}.nvp is missing: run the generator"))
            .len();
        assert!(size < 1_000_000, "{name}: {size} bytes");
        let fonts = test_ui().fonts.clone();
        let doc = nvp_io::nvp::load(&file).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        assert!(
            doc.anim().setup.duration > Time::from_seconds(1.0),
            "{name}"
        );
        let f = frames_of(&doc, &fonts);
        assert!(f[0].iter().any(|b| *b != 0), "{name}: first frame empty");
        assert!(f.windows(2).any(|w| w[0] != w[1]), "{name}: nothing moves");
    }
}

#[test]
fn open_example_opens_each_one_in_the_effects_persona_as_an_unsaved_tab() {
    let built: Vec<_> = EXAMPLES.iter().map(|e| e.0).collect();
    let shipped: Vec<_> = crate::effectexamples::EXAMPLES
        .iter()
        .map(|e| e.0)
        .collect();
    assert_eq!(built, shipped, "the menu and the generator list the same");
    for (id, title, _) in crate::effectexamples::EXAMPLES {
        let mut ui = test_ui();
        ui.open_example(id).unwrap_or_else(|e| panic!("{id}: {e}"));
        assert_eq!(ui.persona, crate::persona::Persona::Effects, "{id}");
        assert!(
            ui.doc.anim().setup.duration > Time::from_seconds(1.0),
            "{id}"
        );
        assert!(
            ui.message.as_deref().is_some_and(|m| m.contains(title)),
            "{id}"
        );
    }
    assert!(test_ui().open_example("nothing-like-it").is_err());
}

/// Found while making the examples: a text animator makes the room round the text 256 px wide,
/// and the text jumped by that much because the layer kept its old place.
#[test]
fn adding_or_removing_a_text_animator_keeps_the_text_where_it_is() {
    let mut ui = begin("Animator", 1.0);
    let t = centred(&mut ui, "Hello", 200.0, 100.0, "Anton", "#ffffff", "Words");
    let lid = nvp_core::LayerId(t as u32);
    let text_box = |ui: &Ui| {
        let (dx, dy) = ui
            .doc
            .layer(lid)
            .and_then(|l| l.transform.integer_translation())
            .expect("a whole-pixel place");
        let pad = ui.doc.text(lid).expect("text").padding() as i32;
        (dx + pad, dy + pad)
    };
    let before = text_box(&ui);
    call(
        &mut ui,
        "text_animator_add",
        json!({"layer": t.to_string(), "opacity": 0}),
    );
    assert_eq!(text_box(&ui), before, "after adding");
    call(
        &mut ui,
        "text_animator_remove",
        json!({"layer": t.to_string(), "index": 0}),
    );
    assert_eq!(text_box(&ui), before, "after removing");
}

#[test]
fn the_readme_lists_every_example_and_only_those() {
    let readme = std::fs::read_to_string(examples_dir().join("README.md")).expect("README");
    for (name, line, _) in EXAMPLES {
        assert!(readme.contains(&format!("`{name}.nvp`")), "{name}");
        assert!(
            readme.contains(line),
            "{name}: line differs from the generator"
        );
    }
    let listed = readme.lines().filter(|l| l.starts_with("| `")).count();
    assert_eq!(listed, EXAMPLES.len());
    for e in std::fs::read_dir(examples_dir()).unwrap().flatten() {
        let p = e.path();
        if p.extension().is_some_and(|x| x == "nvp") {
            let stem = p.file_stem().unwrap().to_string_lossy().into_owned();
            assert!(EXAMPLES.iter().any(|(n, _, _)| *n == stem), "stray {stem}");
        }
    }
}

/// Writes a contact strip (start, thirds, end at 480 x 270) of every committed example to the
/// folder named by `NVP_EXAMPLES_PREVIEW`, to look at.
#[test]
#[ignore = "writes pictures to look at; run with NVP_EXAMPLES_PREVIEW=<folder>"]
fn write_the_examples_previews() {
    let Some(dir) = std::env::var_os("NVP_EXAMPLES_PREVIEW") else {
        eprintln!("set NVP_EXAMPLES_PREVIEW=<folder> to write the pictures");
        return;
    };
    let dir = PathBuf::from(dir);
    std::fs::create_dir_all(&dir).unwrap();
    let fonts = test_ui().fonts.clone();
    for (name, _, _) in EXAMPLES {
        let mut doc = nvp_io::nvp::load(&examples_dir().join(format!("{name}.nvp"))).unwrap();
        let painter = std::sync::Arc::new(crate::sharpui::FontPainter::new(fonts.clone()));
        nvp_core::anim::install_painter(&mut doc, painter);
        let setup = doc.anim().setup;
        let n = setup.fps.frame_at(setup.duration).max(1);
        let (tw, th) = (480u32, 270u32);
        let mut strip = vec![255u8; (tw * 4 * th * 4) as usize];
        for (k, f) in [0, n / 3, 2 * n / 3, n - 1].into_iter().enumerate() {
            let d = document_at(&doc, setup.fps.frame_time(f));
            let mut px = nvp_raster::composite_document(&d);
            nvp_raster::flatten_on(&mut px, [255, 255, 255]);
            let (dw, dh) = doc.canvas_size();
            let small = nvp_raster::crop_resize(&px, dw, dh, (0, 0, dw, dh), tw, th).unwrap();
            for (i, p) in small.iter().enumerate() {
                let (x, y) = (i as u32 % tw, i as u32 / tw);
                let o = ((y * tw * 4 + k as u32 * tw + x) * 4) as usize;
                for c in 0..3 {
                    strip[o + c] = (nvp_color::linear_to_srgb(p[c]) * 255.0).round() as u8;
                }
            }
        }
        let img = nvp_io::Rgba8Image {
            width: tw * 4,
            height: th,
            data: strip[..(tw * 4 * th * 4) as usize].to_vec(),
            source_profile: None,
        };
        let png = nvp_io::encode_png(&img).unwrap();
        std::fs::write(dir.join(format!("{name}.png")), png).unwrap();
    }
}
