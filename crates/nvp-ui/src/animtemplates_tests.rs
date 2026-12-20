//! Built-in templates, settings, saving and importing, previews and Lottie through the program.

use super::*;
use nvp_core::template::Category;

fn fonts() -> Fonts {
    let mut lib = nvp_text::FontLibrary::empty();
    lib.add_font_data(include_bytes!("../../nvp-text/tests/fonts/DejaVuSans.ttf").to_vec());
    let f: Fonts = Arc::new(std::sync::OnceLock::new());
    let _ = f.set(lib);
    f
}

fn ui() -> Ui {
    let mut ui = Ui::new();
    let mut lib = nvp_text::FontLibrary::empty();
    lib.add_font_data(include_bytes!("../../nvp-text/tests/fonts/DejaVuSans.ttf").to_vec());
    ui.set_fonts(lib);
    ui
}

fn folder(tag: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("nvp-anim-tpl-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

/// Mean difference of two RGBA pictures in 0..255 levels (colour weighted by alpha).
fn mean_diff(a: &[u8], b: &[u8]) -> f64 {
    assert_eq!(a.len(), b.len());
    let mut sum = 0.0;
    for (p, q) in a.chunks(4).zip(b.chunks(4)) {
        for c in 0..3 {
            let x = f64::from(p[c]) * f64::from(p[3]) / 255.0;
            let y = f64::from(q[c]) * f64::from(q[3]) / 255.0;
            sum += (x - y).abs();
        }
        sum += (f64::from(p[3]) - f64::from(q[3])).abs();
    }
    sum / (a.len() as f64)
}

#[test]
fn every_built_in_template_builds_with_settings_that_reach_its_layers() {
    let f = fonts();
    assert!(
        (12..=20).contains(&BUILTINS.len()),
        "{} built-ins",
        BUILTINS.len()
    );
    let mut ids = HashSet::new();
    let mut cats = std::collections::BTreeSet::new();
    for (i, b) in BUILTINS.iter().enumerate() {
        assert!(ids.insert(b.id), "id {} twice", b.id);
        cats.insert(b.category);
        let doc = build_builtin(i, 1.0, Some(&f)).unwrap();
        assert_eq!(doc.canvas_size(), b.size, "{}", b.id);
        let m = doc.template().expect("manifest");
        assert_eq!(m.id, b.id);
        assert!(!doc.anim().is_empty(), "{} has no animation", b.id);
        assert!(
            m.params.len() >= 2,
            "{} has {} settings",
            b.id,
            m.params.len()
        );
        assert!(m.params.iter().any(|p| p.kind == ParamKind::Duration));
        // Every target fits (check_against would drop it otherwise).
        let mut notes = Vec::new();
        let mut copy = m.clone();
        copy.check_against(&doc, &mut notes);
        assert!(notes.is_empty(), "{}: {notes:?}", b.id);
        // Every setting has a value to show (pictures excepted).
        for p in &m.params {
            if p.kind != ParamKind::Picture {
                assert!(current_value(&doc, p).is_some(), "{} / {}", b.id, p.id);
            }
        }
        // The middle of the animation draws something.
        let mid = nvp_core::anim::document_at(&doc, secs(b.poster));
        let px = rgba8_of(&mid);
        assert!(px.chunks(4).any(|p| p[3] > 0), "{} draws nothing", b.id);
    }
    for c in Category::ALL {
        if c != Category::Other {
            assert!(cats.contains(&c), "no built-in template in {c:?}");
        }
    }
}

#[test]
fn a_template_makes_a_document_whose_settings_change_in_one_undo_step_each() {
    let mut ui = ui();
    ui.template_apply(
        "clean-title",
        &[("title".into(), ParamValue::Text("Hello there".into()))],
    )
    .unwrap();
    let m = ui.doc.template().unwrap().clone();
    let title = m.param("title").unwrap().targets[0].layer;
    assert_eq!(ui.doc.text(title).unwrap().text, "Hello there");
    assert!(
        ui.doc.pixels(title).unwrap().content_bounds().is_some(),
        "text drawn"
    );

    // A colour: one undo step, undone again.
    let steps = ui.history.len();
    ui.template_set_param("accent", &ParamValue::Colour([200, 30, 30, 255]))
        .unwrap();
    assert_eq!(ui.history.len(), steps + 1);
    let accent = m.param("accent").unwrap().targets[0].layer;
    assert!(matches!(
        ui.doc.vector(accent).unwrap().fill,
        Some(Paint::Solid([200, 30, 30, 255]))
    ));
    ui.undo();
    assert!(
        matches!(ui.doc.vector(accent).unwrap().fill, Some(Paint::Solid(c)) if c != [200, 30, 30, 255])
    );

    // Text: one step.
    ui.template_set_param("subtitle", &ParamValue::Text("Second line".into()))
        .unwrap();
    assert_eq!(ui.history.len(), steps + 1);

    // The length retimes every key and the timeline.
    let before: Vec<i64> = ui
        .doc
        .anim()
        .tracks()
        .flat_map(|t| t.keys.iter().map(|k| k.t.0))
        .collect();
    ui.template_set_param("length", &ParamValue::Number(8.0))
        .unwrap();
    assert_eq!(ui.doc.anim().setup.duration, secs(8.0));
    let after: Vec<i64> = ui
        .doc
        .anim()
        .tracks()
        .flat_map(|t| t.keys.iter().map(|k| k.t.0))
        .collect();
    for (a, b) in before.iter().zip(&after) {
        assert!(((*b as f64) - (*a as f64) * 2.0).abs() <= 2.0, "{a} -> {b}");
    }
    ui.undo();
    assert_eq!(ui.doc.anim().setup.duration, secs(4.0));

    // A wrong kind of value is refused and changes nothing.
    let steps = ui.history.len();
    assert!(
        ui.template_set_param("title", &ParamValue::Bool(true))
            .is_err()
    );
    assert!(
        ui.template_set_param("nothing", &ParamValue::Bool(true))
            .is_err()
    );
    assert_eq!(ui.history.len(), steps);
}

#[test]
fn toggles_pictures_and_background_colours_reach_their_layers() {
    let mut ui = ui();
    ui.template_apply("story-announce", &[]).unwrap();
    let m = ui.doc.template().unwrap().clone();
    let button = m.param("show-button").unwrap();
    ui.template_set_param("show-button", &ParamValue::Bool(false))
        .unwrap();
    for t in &button.targets {
        assert!(!ui.doc.layer(t.layer).unwrap().visible);
    }
    let img = nvp_io::Rgba8Image {
        width: 40,
        height: 30,
        data: [10u8, 200, 30, 255].repeat(40 * 30),
        source_profile: None,
    };
    ui.template_set_param("picture", &ParamValue::Picture(img))
        .unwrap();
    let frame = m.param("picture").unwrap().targets[0].layer;
    let pic = ui.doc.imageframe(frame).unwrap().picture.clone().unwrap();
    assert_eq!((pic.width(), pic.height()), (40, 30));
    ui.template_set_param("background", &ParamValue::Colour([255, 255, 0, 255]))
        .unwrap();
    let bg = m.param("background").unwrap().targets[0].layer;
    assert!(matches!(ui.doc.fill(bg), Some(FillData::Solid { color, .. }) if color[2] < 0.01));
}

#[test]
fn a_saved_template_shows_in_the_list_and_makes_documents_again() {
    let dir = folder("save");
    let mut ui = ui();
    ui.anim_templates.dir_override = Some(dir.clone());
    ui.template_apply(
        "bar-lower-third",
        &[("name".into(), ParamValue::Text("Bo Person".into()))],
    )
    .unwrap();
    let path = ui.template_save("My lower third", None).unwrap();
    assert!(path.starts_with(&dir) && path.exists());
    let list = ui.template_list();
    let mine = list
        .iter()
        .find(|t| t.manifest.id == "my-lower-third")
        .expect("listed");
    assert!(matches!(mine.source, Source::File(_)));
    ui.template_apply(
        "my-lower-third",
        &[("role".into(), ParamValue::Text("Host".into()))],
    )
    .unwrap();
    let m = ui.doc.template().unwrap().clone();
    let name = m.param("name").unwrap().targets[0].layer;
    let role = m.param("role").unwrap().targets[0].layer;
    assert_eq!(ui.doc.text(name).unwrap().text, "Bo Person");
    assert_eq!(ui.doc.text(role).unwrap().text, "Host");

    // A document without a manifest gets one from its texts and the length.
    let mut doc = Document::new(400, 300, 72.0);
    let lib = ui.fonts.get();
    let data = TextData {
        text: "Words".into(),
        size: 30.0,
        ..TextData::default()
    };
    let img =
        crate::memeui::caption_picture(lib, None, None, &data, &FrameData::fixed(200.0, 60.0));
    let mut c = AddTextLayer::new("Words", None, data, img).frame(FrameData::fixed(200.0, 60.0));
    c.apply(&mut doc).unwrap();
    let m = manifest_for(&doc, "Plain words");
    assert_eq!(m.params.len(), 1);
    assert_eq!(m.params[0].kind, ParamKind::Text);

    // Importing a file copies it into the folder (checked first).
    let other = folder("import");
    let file = other.join("x.nvp");
    let t = ui
        .template_document(&ui.template_find("logo-spin").unwrap())
        .unwrap();
    let mut m = t.template().unwrap().clone();
    m.id = "imported-spin".into();
    m.name = "Imported spin".into();
    nvp_io::animtemplate::save_template(&file, &t, &m).unwrap();
    ui.template_import(&file).unwrap();
    assert!(dir.join("imported-spin.nvp").exists());
    std::fs::write(other.join("bad.nvp"), b"not a template").unwrap();
    assert!(ui.template_import(&other.join("bad.nvp")).is_err());
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&other);
}

#[test]
fn previews_are_made_on_the_worker_and_kept() {
    let mut ui = ui();
    let infos: Vec<TemplateInfo> = ui.template_list().into_iter().take(3).collect();
    let main = std::thread::current().id();
    assert!(ui.template_previews_wait(&infos, std::time::Duration::from_secs(120)));
    assert_eq!(ui.anim_templates.previews_made(), 3);
    for info in &infos {
        let p = ui.anim_templates.preview(&info.key()).unwrap();
        assert_eq!(p.frames.len(), PREVIEW_FRAMES);
        assert!(p.w.max(p.h) <= PREVIEW_SIDE && p.w.max(p.h) >= PREVIEW_SIDE - 2);
        // The pictures move.
        assert!(
            p.frames.iter().any(|f| f != &p.frames[0]),
            "{} does not move",
            info.manifest.id
        );
    }
    // Asking again does not make them again.
    ui.template_previews_tick(None, &infos);
    assert!(ui.anim_templates.waiting.is_empty());
    assert_eq!(std::thread::current().id(), main);
}

#[test]
fn a_template_exported_as_lottie_comes_back_looking_the_same() {
    let f = fonts();
    for id in [
        "clean-title",
        "bar-lower-third",
        "circle-reveal",
        "logo-spin",
    ] {
        let i = BUILTINS.iter().position(|b| b.id == id).unwrap();
        let doc = build_builtin(i, 0.25, Some(&f)).unwrap();
        let (v, _notes) = nvp_io::lottie::export(&doc, f.get());
        let bytes = serde_json::to_vec(&v).unwrap();
        let imp = nvp_io::lottie::import(&bytes).unwrap();
        let back = finish_lottie(imp, &f);
        assert_eq!(back.canvas_size(), doc.canvas_size());
        for t in [0.3, 1.0, 2.0] {
            let a = rgba8_of(&nvp_core::anim::document_at(&doc, secs(t)));
            let b = rgba8_of(&nvp_core::anim::document_at(&back, secs(t)));
            let d = mean_diff(&a, &b);
            eprintln!("lottie round trip {id} at {t} s: mean difference {d:.2} levels");
            assert!(d < 1.0, "{id} at {t} s differs by {d:.2} levels");
        }
    }
}

#[test]
fn values_from_text_follow_the_kind_of_setting() {
    assert!(matches!(
        parse_value(ParamKind::Colour, "#ff0000"),
        Ok(ParamValue::Colour([255, 0, 0, 255]))
    ));
    assert!(parse_value(ParamKind::Colour, "red-ish").is_err());
    assert!(
        matches!(parse_value(ParamKind::Number, " 2.5 "), Ok(ParamValue::Number(x)) if x == 2.5)
    );
    assert!(parse_value(ParamKind::Duration, "NaN").is_err());
    assert!(matches!(
        parse_value(ParamKind::Toggle, "off"),
        Ok(ParamValue::Bool(false))
    ));
    assert!(parse_value(ParamKind::Toggle, "maybe").is_err());
    assert!(parse_value(ParamKind::Picture, "/x.png").is_err());
    let long: String = "a".repeat(nvp_core::MAX_TEXT_CHARS + 50);
    assert!(
        matches!(parse_value(ParamKind::Text, &long), Ok(ParamValue::Text(t)) if t.chars().count() == nvp_core::MAX_TEXT_CHARS)
    );
}

/// The gallery's cost: every built-in template built small and posed over its length.
/// `cargo test -p nvp-ui --release animtemplates::tests::perf_previews -- --ignored --nocapture`
#[test]
#[ignore]
fn perf_previews() {
    let f = fonts();
    let ui = ui();
    let infos = ui.template_list();
    let mut total = 0.0;
    let mut worst: (f64, String) = (0.0, String::new());
    for info in &infos {
        let p = make_preview(info, Some(&f), PREVIEW_SIDE, PREVIEW_FRAMES).unwrap();
        total += p.ms;
        if p.ms > worst.0 {
            worst = (p.ms, info.manifest.id.clone());
        }
        println!(
            "{:<20} {:>7.1} ms ({} frames {}x{})",
            info.manifest.id,
            p.ms,
            p.frames.len(),
            p.w,
            p.h
        );
    }
    println!(
        "{} templates: {total:.0} ms together, {:.1} ms each on average, slowest {} {:.1} ms",
        infos.len(),
        total / infos.len() as f64,
        worst.1,
        worst.0
    );
    // Making a document at full size (what Use does on the UI thread).
    let start = std::time::Instant::now();
    for i in 0..BUILTINS.len() {
        build_builtin(i, 1.0, Some(&f)).unwrap();
    }
    println!(
        "full-size build: {:.1} ms per template",
        start.elapsed().as_secs_f64() * 1000.0 / BUILTINS.len() as f64
    );
}

/// The gallery and the settings form of an open template fit the Effects persona and name
/// their controls, docked and floating, at 1280 x 720 and 1920 x 1200.
#[test]
fn the_gallery_and_the_form_fit_and_name_their_controls() {
    for layout in [
        crate::floating::UiLayout::Docked,
        crate::floating::UiLayout::Floating,
    ] {
        for size in [(1280.0, 720.0), (1920.0, 1200.0)] {
            let mut ui = ui();
            ui.template_apply("bar-lower-third", &[]).unwrap();
            ui.persona = crate::persona::Persona::Effects;
            ui.settings.layout = layout;
            ui.settings.theme = crate::theme::ThemeChoice::Dark;
            let mut dock = crate::layout::default_dock();
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size.0, size.1));
            let mut update = None;
            for i in 0..4 {
                let raw = egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(f64::from(i) * 0.05),
                    ..Default::default()
                };
                let mut out = ctx.run_ui(raw, |c| {
                    crate::theme::apply_look(c.ctx(), ui.settings.look, crate::theme::Mode::Dark);
                    crate::app::chrome_regions(c, &mut ui, &mut dock);
                    egui::CentralPanel::default().show(c, |c| crate::tabs::bar(c, &mut ui));
                });
                out.textures_delta.clear();
                update = out.platform_output.accesskit_update;
            }
            let update = update.expect("accesskit");
            let find = |name: &str| {
                update
                    .nodes
                    .iter()
                    .find(|(_, n)| n.label() == Some(name))
                    .and_then(|(_, n)| n.bounds())
                    .map(|b| {
                        egui::Rect::from_min_max(
                            egui::pos2(b.x0 as f32, b.y0 as f32),
                            egui::pos2(b.x1 as f32, b.y1 as f32),
                        )
                    })
            };
            let ctxt = format!("{layout:?} {size:?}");
            for name in [
                "Name",
                "Export the animation",
                "Search templates",
                "Category: All",
            ] {
                let r = find(name).unwrap_or_else(|| panic!("{ctxt}: no '{name}'"));
                assert!(screen.contains_rect(r), "{ctxt}: '{name}' {r:?} outside");
            }
            let unnamed: Vec<_> = update
                .nodes
                .iter()
                .filter(|(_, n)| {
                    matches!(
                        n.role(),
                        egui::accesskit::Role::Button | egui::accesskit::Role::TextInput
                    ) && n.label().is_none_or(|l| l.trim().is_empty())
                        && n.value().is_none()
                })
                .map(|(id, n)| format!("{id:?} {:?} {:?}", n.role(), n.bounds()))
                .collect();
            assert!(
                unnamed.is_empty(),
                "{ctxt}: controls without a name: {unnamed:?}"
            );
        }
    }
}
