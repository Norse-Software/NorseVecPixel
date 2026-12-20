//! Files placed in the background (`placement.rs`): order, one undo step per file, root level,
//! picture frames, Cancel, and a document that changes while files are being read.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use nvp_core::LayerKind;

use crate::app::Ui;

const ICON: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="200">
<rect x="10" y="10" width="380" height="180" fill="#08f"/>
<rect x="40" y="40" width="50" height="50" fill="#f00"/></svg>"##;

fn temp(tag: &str, ext: &str) -> PathBuf {
    std::env::temp_dir().join(format!("nvp-placement-{}-{tag}.{ext}", std::process::id()))
}

fn png(tag: &str, w: u32, h: u32, rgba: [u8; 4]) -> PathBuf {
    let path = temp(tag, "png");
    let px = vec![nvp_color::rgba8_to_linear(rgba); (w * h) as usize];
    nvp_io::write_image_linear(&path, w, h, &px).expect("write png");
    path
}

fn svg(tag: &str) -> PathBuf {
    let path = temp(tag, "svg");
    std::fs::write(&path, ICON).expect("write svg");
    path
}

/// A document of 200 x 100 that places in the background, like the window.
fn background_ui() -> Ui {
    let mut ui = Ui::new();
    ui.doc = nvp_core::Document::new(200, 100, 72.0);
    ui.saved_revision = ui.doc.revision();
    ui.history = nvp_core::History::new();
    ui.place_async = true;
    ui
}

/// Polls like the window's frames do until the job is done.
fn wait(ui: &mut Ui) {
    let start = Instant::now();
    while ui.poll_placing() {
        assert!(start.elapsed() < Duration::from_secs(60), "placing hangs");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn names(ui: &Ui) -> Vec<String> {
    ui.doc
        .roots()
        .iter()
        .map(|&id| ui.doc.layer(id).expect("layer").name.clone())
        .collect()
}

fn remove(paths: &[PathBuf]) {
    for p in paths {
        std::fs::remove_file(p).ok();
    }
}

#[test]
fn files_placed_in_the_background_keep_their_order_and_one_undo_step_each() {
    let a = png("order-a", 30, 20, [255, 0, 0, 255]);
    let b = svg("order-b");
    let c = png("order-c", 10, 10, [0, 0, 255, 255]);
    let mut ui = background_ui();
    let roots = ui.doc.roots().len();
    ui.place_files(vec![a.clone(), b.clone(), c.clone()], false, false);
    // Nothing is in yet: the call only started the worker (the window keeps drawing).
    assert!(ui.placing.is_some(), "the files are read in the background");
    assert_eq!(ui.doc.roots().len(), roots);
    wait(&mut ui);
    assert!(ui.placing.is_none());
    let got = names(&ui);
    let stem = |p: &PathBuf| p.file_stem().unwrap().to_string_lossy().into_owned();
    assert_eq!(
        &got[roots..],
        &[stem(&a), stem(&b), stem(&c)],
        "in the order given"
    );
    // The SVG is a group of shapes at the root, fitted to the 200 x 100 canvas.
    let g = ui.doc.roots()[roots + 1];
    assert_eq!(ui.doc.layer(g).unwrap().kind, LayerKind::Group);
    assert!(
        ui.doc
            .layer(g)
            .unwrap()
            .children
            .iter()
            .all(|&c| ui.doc.vector(c).is_some())
    );
    let m = ui.message.clone().unwrap_or_default();
    assert!(m.contains("Placed 3 file(s)"), "{m}");
    // One undo step per file, the last file first.
    for left in [2, 1, 0] {
        ui.undo();
        assert_eq!(ui.doc.roots().len(), roots + left);
    }
    remove(&[a, b, c]);
}

#[test]
fn a_background_svg_is_placed_like_a_synchronous_one() {
    let path = svg("same");
    let mut bg = background_ui();
    bg.place_files(vec![path.clone()], false, false);
    wait(&mut bg);
    let mut now = background_ui();
    now.place_async = false;
    now.place_file(&path).expect("place");
    let pa = nvp_raster::composite_document(&bg.doc);
    let pb = nvp_raster::composite_document(&now.doc);
    assert_eq!(pa.len(), pb.len());
    let worst = pa
        .iter()
        .zip(&pb)
        .flat_map(|(x, y)| (0..4).map(move |i| (x[i] - y[i]).abs()))
        .fold(0.0f32, f32::max);
    assert!(worst < 1e-6, "same picture; worst {worst}");
    assert_eq!(bg.history.len(), 1);
    std::fs::remove_file(&path).ok();
}

/// Builds `found` into a fresh 200 x 100 document at `place`; the document.
fn built(found: nvp_io::svg_shapes::SvgShapes, place: crate::svgimport::Place) -> Ui {
    let mut ui = background_ui();
    ui.build_svg(found, None, place).expect("built");
    ui
}

/// Every layer's look: kind, transform, shape and every pixel.
fn layers_of(ui: &Ui) -> Vec<String> {
    ui.doc
        .walk()
        .into_iter()
        .map(|id| {
            let l = ui.doc.layer(id).expect("layer");
            let px = ui.doc.pixels(id).map(|img| {
                let mut all = Vec::new();
                for y in 0..img.height() {
                    for x in 0..img.width() {
                        all.extend(img.pixel(x, y));
                    }
                }
                (img.width(), img.height(), all)
            });
            format!(
                "{:?} {:?} {:?} {:?}",
                l.kind,
                l.transform,
                ui.doc.vector(id),
                px
            )
        })
        .collect()
}

#[test]
fn shapes_drawn_on_the_worker_are_the_pictures_the_builder_would_draw() {
    use crate::svgimport::{Place, predraw_svg};
    let path = svg("predraw");
    let canvas = (200, 100);
    let read = || crate::guardio::read_svg_shapes_fitted(&path, canvas).expect("read");
    let (found, k) = read();
    let place = Place::centred(found.size, k, canvas);
    let plain = layers_of(&built(found, place));
    // Drawn ahead: the same layers, pixel for pixel.
    let (mut found, _) = read();
    predraw_svg(&mut found, place, canvas);
    let drawn = found
        .items
        .iter()
        .filter(|i| matches!(i, nvp_io::svg_shapes::SvgItem::Shape(s) if s.drawn.is_some()))
        .count();
    assert_eq!(drawn, 2, "both shapes drawn ahead");
    assert_eq!(layers_of(&built(found, place)), plain);
    // The builder really takes the picture drawn ahead (it draws nothing itself).
    let (mut found, _) = read();
    predraw_svg(&mut found, place, canvas);
    if let Some(nvp_io::svg_shapes::SvgItem::Shape(s)) = found.items.first_mut() {
        let d = s.drawn.as_mut().expect("drawn");
        let (w, h) = (d.pixels.width(), d.pixels.height());
        d.pixels.fill_rect(0, 0, w, h, [1, 2, 3, 255]);
    }
    let ui = built(found, place);
    let first = ui.doc.walk()[0];
    let img = ui.doc.pixels(first).expect("pixels");
    assert_eq!(img.pixel(img.width() / 2, img.height() / 2), [1, 2, 3, 255]);
    // Drawn for another canvas or another place: not used, drawn again.
    for (other_place, other_canvas) in [
        (place, (300, 100)),
        (
            Place {
                k: place.k * 0.5,
                ..place
            },
            canvas,
        ),
    ] {
        let (mut found, _) = read();
        predraw_svg(&mut found, other_place, other_canvas);
        assert_eq!(layers_of(&built(found, place)), plain);
    }
    std::fs::remove_file(&path).ok();
}

#[test]
fn cancel_places_nothing_more_and_says_so() {
    let files: Vec<PathBuf> = (0..12).map(|i| svg(&format!("cancel-{i}"))).collect();
    let mut ui = background_ui();
    let roots = ui.doc.roots().len();
    ui.place_files(files.clone(), false, false);
    ui.cancel_placing();
    assert!(ui.placing.is_none());
    assert!(!ui.poll_placing());
    assert_eq!(ui.doc.roots().len(), roots, "nothing read was put in");
    let m = ui.message.clone().unwrap_or_default();
    assert!(m.contains("cancelled") && m.contains("0 of 12"), "{m}");
    remove(&files);
}

#[test]
fn a_tab_change_stops_the_job_and_places_nothing_in_either_document() {
    let files: Vec<PathBuf> = (0..3).map(|i| svg(&format!("tab-{i}"))).collect();
    let mut ui = background_ui();
    let roots = ui.doc.roots().len();
    ui.place_files(files.clone(), false, false);
    // The person opens another tab before the files are in.
    ui.add_tab();
    ui.doc = nvp_core::Document::new(50, 50, 72.0);
    let other = ui.doc.roots().len();
    assert!(!ui.poll_placing(), "the job stops");
    assert!(ui.placing.is_none());
    assert_eq!(
        ui.doc.roots().len(),
        other,
        "nothing went into the other tab"
    );
    let m = ui.message.clone().unwrap_or_default();
    assert!(m.contains("document changed"), "{m}");
    ui.switch_to(0);
    assert_eq!(ui.doc.roots().len(), roots, "nor into the first one later");
    remove(&files);
}

#[test]
fn nothing_goes_in_while_an_edit_is_half_done() {
    let a = png("edit", 8, 8, [0, 255, 0, 255]);
    let mut ui = background_ui();
    let roots = ui.doc.roots().len();
    ui.page_draft = Some((0, [0; 4], 0));
    ui.place_files(vec![a.clone()], false, false);
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(400) {
        assert!(ui.poll_placing(), "it waits");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(ui.doc.roots().len(), roots);
    ui.page_draft = None;
    wait(&mut ui);
    assert_eq!(ui.doc.roots().len(), roots + 1);
    std::fs::remove_file(&a).ok();
}

#[test]
fn files_added_while_a_job_runs_follow_the_first_ones() {
    let first: Vec<PathBuf> = (0..3).map(|i| svg(&format!("add-{i}"))).collect();
    let later = png("add-later", 12, 12, [9, 9, 9, 255]);
    let mut ui = background_ui();
    let roots = ui.doc.roots().len();
    ui.place_files(first.clone(), false, false);
    ui.place_files(vec![later.clone()], false, false);
    assert_eq!(ui.placing.as_ref().unwrap().progress().1, 4);
    wait(&mut ui);
    let got = names(&ui);
    assert_eq!(got.len(), roots + 4);
    let stem = |p: &PathBuf| p.file_stem().unwrap().to_string_lossy().into_owned();
    let want: Vec<String> = first.iter().chain([&later]).map(stem).collect();
    assert_eq!(&got[roots..], &want[..], "the later file comes last");
    remove(&first);
    std::fs::remove_file(&later).ok();
}

#[test]
fn a_selected_picture_frame_takes_the_picture_and_an_svg_as_a_picture() {
    let a = png("frame", 40, 40, [255, 0, 0, 255]);
    let s = svg("frame");
    let mut ui = background_ui();
    ui.add_image_frame((10.0, 10.0), (50.0, 50.0));
    let frame = ui.selected_image_frame().expect("a frame");
    let layers = ui.doc.walk().len();
    ui.place_files(vec![a.clone()], false, false);
    wait(&mut ui);
    assert_eq!(ui.doc.walk().len(), layers, "no new layer");
    assert!(ui.doc.imageframe(frame).unwrap().picture.is_some());
    ui.selected = Some(frame);
    ui.place_files(vec![s.clone()], false, false);
    wait(&mut ui);
    assert_eq!(
        ui.doc.walk().len(),
        layers,
        "the SVG went into the frame too"
    );
    remove(&[a, s]);
}

#[test]
fn a_drop_on_the_start_page_opens_the_first_and_places_the_rest_into_it() {
    let a = png("start-a", 64, 48, [255, 0, 0, 255]);
    let s = svg("start-b");
    let mut ui = Ui::new();
    ui.saved_revision = ui.doc.revision();
    ui.place_async = true;
    assert!(ui.pristine);
    ui.files_dropped(vec![a.clone(), s.clone()]);
    wait(&mut ui);
    assert_eq!(
        ui.doc.canvas_size(),
        (64, 48),
        "the picture is the document"
    );
    assert_eq!(ui.doc.roots().len(), 2, "and the SVG a group in it");
    let g = ui.doc.roots()[1];
    assert_eq!(ui.doc.layer(g).unwrap().kind, LayerKind::Group);
    remove(&[a, s]);
}

#[test]
fn a_broken_file_is_reported_and_the_others_still_go_in() {
    let bad = temp("bad", "png");
    std::fs::write(&bad, b"not a picture").unwrap();
    let good = png("good", 8, 8, [1, 2, 3, 255]);
    let mut ui = background_ui();
    let roots = ui.doc.roots().len();
    ui.place_files(vec![bad.clone(), good.clone()], false, false);
    wait(&mut ui);
    assert_eq!(ui.doc.roots().len(), roots + 1);
    let m = ui.message.clone().unwrap_or_default();
    assert!(m.contains("Placed 1 file(s)") && m.contains("bad"), "{m}");
    remove(&[bad, good]);
}

#[test]
fn a_drop_on_the_empty_workspace_opens_the_first_and_places_the_rest() {
    let a = png("empty-a", 40, 30, [0, 200, 0, 255]);
    let b = png("empty-b", 8, 8, [0, 0, 200, 255]);
    let mut ui = Ui::new();
    ui.start_empty();
    ui.place_async = true;
    assert!(!ui.has_document);
    ui.files_dropped(vec![a.clone(), b.clone()]);
    wait(&mut ui);
    assert!(ui.has_document, "{:?}", ui.message);
    assert_eq!(ui.doc.canvas_size(), (40, 30));
    assert_eq!(ui.doc.roots().len(), 2);
    remove(&[a, b]);
}
