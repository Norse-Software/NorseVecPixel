//! Text, tables and picture frames shown larger than their stored pixels (in a scaled or turned
//! group, or scaled on their own) are drawn again larger for the canvas and every export
//! (`nvp_core::sharp`, `sharpui.rs`), while their stored pixels, editing and undo stay as they
//! are.

use std::sync::Arc;

use nvp_core::{
    AddImageFrame, AddTextLayer, Document, ImageFrameData, LayerId, TextData, TiledImage, Transform,
};
use nvp_text::FontLibrary;

use crate::app::Ui;

fn library() -> FontLibrary {
    let mut lib = FontLibrary::empty();
    lib.add_font_data(include_bytes!("../../nvp-text/tests/fonts/DejaVuSans.ttf").to_vec());
    lib
}

fn ui() -> Ui {
    let mut ui = Ui::new();
    ui.doc = Document::new(800, 600, 72.0);
    ui.set_fonts(library());
    ui.text_defaults.family = "DejaVu Sans".into();
    ui.saved_revision = ui.doc.revision();
    ui
}

/// A text layer with its top-left corner at (x, y).
fn add_text(ui: &mut Ui, words: &str, x: f32, y: f32) -> LayerId {
    let data = TextData {
        text: words.into(),
        family: "DejaVu Sans".into(),
        size: 16.0,
        color: [0, 0, 0, 255],
        ..TextData::default()
    };
    let lib = ui.fonts.get().expect("fonts");
    let r = nvp_text::render_in(lib, &data, None).expect("drawn");
    let mut img = TiledImage::new(r.width, r.height);
    img.blit_rgba8(0, 0, r.width, r.height, &r.rgba);
    let before = ui.doc.walk();
    ui.exec(AddTextLayer::new("Text", None, data, img).at(Transform::translate(x, y)));
    new_layer(ui, &before)
}

fn new_layer(ui: &Ui, before: &[LayerId]) -> LayerId {
    *ui.doc
        .walk()
        .iter()
        .find(|i| !before.contains(i))
        .expect("a new layer")
}

/// The layers grouped (one undo step) and the group.
fn group(ui: &mut Ui, ids: &[LayerId]) -> LayerId {
    ui.select_layers(ids, false);
    ui.group_selection();
    let g = ui
        .doc
        .layer(ids[0])
        .and_then(|l| l.parent)
        .expect("grouped");
    assert_eq!(
        ui.doc.layer(g).expect("group").kind,
        nvp_core::LayerKind::Group
    );
    g
}

/// Every layer of the document drawn straight onto the canvas at its place (what a sharp result
/// looks like), as alpha per canvas pixel. `id` must be one of them.
fn reference_alpha(ui: &Ui, id: LayerId) -> Vec<f32> {
    let (w, h) = ui.doc.canvas_size();
    let mut out = vec![0.0f32; (w * h) as usize];
    let leaves: Vec<LayerId> = ui
        .doc
        .walk()
        .into_iter()
        .filter(|&l| {
            ui.doc
                .layer(l)
                .is_some_and(|l| l.kind != nvp_core::LayerKind::Group)
        })
        .collect();
    assert!(leaves.contains(&id));
    for l in leaves {
        let t = ui.doc.effective_transform(l);
        let p = crate::detail::layer_picture(&ui.doc, l, ui.fonts.get(), t, (w, h)).expect("drawn");
        for py in 0..p.size.1 as i32 {
            for px in 0..p.size.0 as i32 {
                let (x, y) = (p.origin.0 + px, p.origin.1 + py);
                if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 {
                    continue;
                }
                let i = ((py as u32 * p.size.0 + px as u32) * 4 + 3) as usize;
                let a = f32::from(p.rgba[i]) / 255.0;
                let o = &mut out[(y as u32 * w + x as u32) as usize];
                *o = a + *o * (1.0 - a);
            }
        }
    }
    out
}

/// Mean alpha difference between the composite and the reference over the pixels either one
/// covers.
fn mean_error(doc: &Document, reference: &[f32]) -> f32 {
    let px = nvp_raster::composite_document(doc);
    let (mut sum, mut n) = (0.0f32, 0usize);
    for (p, r) in px.iter().zip(reference) {
        if p[3] > 0.02 || *r > 0.02 {
            sum += (p[3] - r).abs();
            n += 1;
        }
    }
    assert!(n > 100, "something is drawn: {n} pixels");
    sum / n as f32
}

/// The worst error a sharp drawing shows against the reference (soft edges are sampled once
/// more), and the least an enlarged picture shows.
const SHARP: f32 = 0.06;

#[test]
fn text_in_a_scaled_group_is_drawn_sharp_and_stays_editable() {
    let mut ui = ui();
    let a = add_text(&mut ui, "Sharp words", 40.0, 40.0);
    let b = add_text(&mut ui, "More", 40.0, 70.0);
    let g = group(&mut ui, &[a, b]);
    let pixels_before = ui.doc.pixels(a).map(|p| (p.width(), p.height()));
    let steps = ui.history.labels().count();
    ui.exec_transform(g, Transform::scale_about(6.0, 6.0, (40.0, 40.0)));
    assert_eq!(ui.history.labels().count(), steps + 1, "one undo step");

    let reference = reference_alpha(&ui, a);
    // Without the painter (as before): the 1x picture enlarged six times.
    let blurry = mean_error(&ui.doc, &reference);
    ui.ensure_sharp_painter();
    let sharp = mean_error(&ui.doc, &reference);
    assert!(
        blurry > 2.0 * SHARP,
        "the stored picture enlarged is soft: {blurry}"
    );
    assert!(sharp < SHARP, "drawn again sharp: {sharp} (was {blurry})");

    // The stored picture, the text and the transform are untouched: editing works on them.
    assert_eq!(
        ui.doc.pixels(a).map(|p| (p.width(), p.height())),
        pixels_before
    );
    assert_eq!(ui.doc.text(a).map(|t| t.text.as_str()), Some("Sharp words"));
    let (k, img) = ui.doc.sharp_picture(a).expect("a sharper picture");
    assert_eq!(k, 8.0, "six times larger is drawn in the next step, 8");
    assert_eq!(
        img.width(),
        (pixels_before.expect("pixels").0 as f32 * k).ceil() as u32
    );

    // An edit of the words gives a fresh sharp picture of the new words.
    let mut changed = ui.doc.text(a).cloned().expect("text");
    changed.text = "Other words".into();
    let lib = ui.fonts.get().expect("fonts");
    let r = nvp_text::render_in(lib, &changed, None).expect("drawn");
    let mut pic = TiledImage::new(r.width, r.height);
    pic.blit_rgba8(0, 0, r.width, r.height, &r.rgba);
    let t = ui.doc.layer(a).expect("layer").transform;
    ui.exec(nvp_core::SetText::edit(a, changed, pic, t));
    let (_, again) = ui.doc.sharp_picture(a).expect("a sharper picture");
    assert!(!Arc::ptr_eq(&img, &again), "drawn again after the edit");
    let reference = reference_alpha(&ui, a);
    assert!(
        mean_error(&ui.doc, &reference) < SHARP,
        "the new words sharp"
    );

    // Undo puts the old words back, still sharp.
    ui.undo();
    assert_eq!(ui.doc.text(a).map(|t| t.text.as_str()), Some("Sharp words"));
    let reference = reference_alpha(&ui, a);
    assert!(mean_error(&ui.doc, &reference) < SHARP, "undone, sharp");
}

#[test]
fn a_text_layer_scaled_on_its_own_and_a_turned_group_are_sharp_too() {
    let mut ui = ui();
    let a = add_text(&mut ui, "Alone", 30.0, 30.0);
    let t = ui.doc.layer(a).expect("layer").transform;
    ui.exec_transform(a, t.then(Transform::scale_about(5.0, 5.0, (30.0, 30.0))));
    let reference = reference_alpha(&ui, a);
    let blurry = mean_error(&ui.doc, &reference);
    ui.ensure_sharp_painter();
    let sharp = mean_error(&ui.doc, &reference);
    assert!(blurry > 2.0 * SHARP && sharp < SHARP, "{blurry} -> {sharp}");

    // Turned and scaled in a group.
    let mut ui = ui_turned();
    let id = ui.0;
    let reference = reference_alpha(&ui.1, id);
    let blurry = mean_error(&ui.1.doc, &reference);
    ui.1.ensure_sharp_painter();
    let sharp = mean_error(&ui.1.doc, &reference);
    assert!(blurry > 2.0 * SHARP && sharp < SHARP, "{blurry} -> {sharp}");
}

fn ui_turned() -> (LayerId, Ui) {
    let mut ui = ui();
    let a = add_text(&mut ui, "Turned", 200.0, 200.0);
    let b = add_text(&mut ui, "Too", 200.0, 230.0);
    let g = group(&mut ui, &[a, b]);
    let turn = Transform::rotate_about(25.0, (200.0, 200.0)).then(Transform::scale_about(
        4.0,
        4.0,
        (200.0, 200.0),
    ));
    ui.exec_transform(g, turn);
    (a, ui)
}

#[test]
fn a_table_in_a_scaled_group_is_sharp() {
    let mut ui = ui();
    let before = ui.doc.walk();
    ui.add_table((20.0, 20.0), (120.0, 60.0));
    let table = new_layer(&ui, &before);
    assert!(ui.doc.table(table).is_some());
    let other = add_text(&mut ui, "Caption", 20.0, 100.0);
    let g = group(&mut ui, &[table, other]);
    ui.exec_transform(g, Transform::scale_about(4.0, 4.0, (20.0, 20.0)));
    let reference = reference_alpha(&ui, table);
    let blurry = mean_error(&ui.doc, &reference);
    ui.ensure_sharp_painter();
    let sharp = mean_error(&ui.doc, &reference);
    assert!(blurry > 2.0 * SHARP && sharp < SHARP, "{blurry} -> {sharp}");
    assert!(ui.doc.table(table).is_some(), "still a table");
}

#[test]
fn a_picture_frame_in_a_scaled_group_shows_its_full_picture() {
    let mut ui = ui();
    // A 200 px picture of stripes 4 px wide in a 40 px frame: the stored frame picture has them
    // under a pixel wide, softened; enlarged five times only the full picture shows them crisp.
    let mut pic = TiledImage::new(200, 200);
    let rows: Vec<u8> = (0..200 * 200)
        .flat_map(|i| {
            let on = ((i % 200) / 4) % 2 == 0;
            [0, 0, 0, if on { 255 } else { 0 }]
        })
        .collect();
    pic.blit_rgba8(0, 0, 200, 200, &rows);
    let data = ImageFrameData {
        picture: Some(Arc::new(pic)),
        ..ImageFrameData::empty(40.0, 40.0)
    };
    let shown = nvp_raster::render_image_frame(&data);
    let before = ui.doc.walk();
    ui.exec(AddImageFrame::new(
        "Frame",
        None,
        data,
        shown,
        Transform::translate(20.0, 20.0),
    ));
    let frame = new_layer(&ui, &before);
    let other = add_text(&mut ui, "Caption", 20.0, 70.0);
    let g = group(&mut ui, &[frame, other]);
    ui.exec_transform(g, Transform::scale_about(5.0, 5.0, (20.0, 20.0)));
    let reference = reference_alpha(&ui, frame);
    let blurry = mean_error(&ui.doc, &reference);
    ui.ensure_sharp_painter();
    let sharp = mean_error(&ui.doc, &reference);
    assert!(
        blurry > 2.0 * SHARP && sharp < 2.0 * SHARP,
        "{blurry} -> {sharp}"
    );
    assert!(
        ui.doc
            .imageframe(frame)
            .is_some_and(|f| f.picture.as_ref().is_some_and(|p| p.width() == 200)),
        "the frame keeps its full picture"
    );
}

#[test]
fn masked_layers_layers_at_their_size_and_documents_without_fonts_keep_their_pixels() {
    let mut ui = ui();
    let a = add_text(&mut ui, "Plain", 30.0, 30.0);
    ui.ensure_sharp_painter();
    // At its own size and upright: the stored picture is right.
    assert!(ui.doc.sharp_picture(a).is_none());
    let t = ui.doc.layer(a).expect("layer").transform;
    ui.exec_transform(a, t.then(Transform::scale_about(3.0, 3.0, (30.0, 30.0))));
    assert!(ui.doc.sharp_picture(a).is_some());
    let plain = ui.doc.effective_transform(a);
    let shown = ui.doc.display_transform(a);
    let (k, _) = ui.doc.sharp_picture(a).expect("sharp");
    let p = plain.apply((10.0, 10.0));
    let q = shown.apply((10.0 * k, 10.0 * k));
    assert!(
        (p.0 - q.0).abs() < 1e-3 && (p.1 - q.1).abs() < 1e-3,
        "same place"
    );

    // A mask is looked up in the layer's own pixels: such a layer keeps them.
    let size = ui
        .doc
        .pixels(a)
        .map(|p| (p.width(), p.height()))
        .expect("pixels");
    let mask = nvp_core::LayerMask::reveal_all(size.0, size.1);
    ui.exec(nvp_core::SetMask::new("Add mask", a, Some(mask)));
    assert!(ui.doc.sharp_picture(a).is_none());
    assert_eq!(ui.doc.display_transform(a), ui.doc.effective_transform(a));

    // No fonts yet: nothing is drawn, the stored pixels show.
    let mut ui = Ui::new();
    ui.doc = Document::new(400, 300, 72.0);
    let b = add_text_without_fonts(&mut ui);
    ui.ensure_sharp_painter();
    assert!(ui.doc.sharp_picture(b).is_none());
}

fn add_text_without_fonts(ui: &mut Ui) -> LayerId {
    let data = TextData {
        text: "Waiting".into(),
        ..TextData::default()
    };
    let mut img = TiledImage::new(60, 20);
    img.fill_rect(0, 0, 60, 20, [0, 0, 0, 255]);
    let before = ui.doc.walk();
    ui.exec(
        AddTextLayer::new("Text", None, data, img).at(Transform::scale_about(4.0, 4.0, (0.0, 0.0))),
    );
    new_layer(ui, &before)
}

#[test]
fn pdf_text_stays_vector_and_in_place_with_sharper_pictures() {
    let mut ui = ui();
    let a = add_text(&mut ui, "In place", 40.0, 40.0);
    let b = add_text(&mut ui, "Here", 40.0, 70.0);
    let g = group(&mut ui, &[a, b]);
    ui.exec_transform(g, Transform::scale_about(4.0, 4.0, (40.0, 40.0)));
    let lib = library();
    let opts = nvp_pdf::PdfOptions::default();
    let plain = nvp_pdf::pdf_bytes(&ui.doc, &lib, &opts).expect("pdf").0;
    let again = nvp_pdf::pdf_bytes(&ui.doc, &lib, &opts).expect("pdf").0;
    ui.ensure_sharp_painter();
    assert!(ui.doc.sharp_picture(a).is_some());
    let with = nvp_pdf::pdf_bytes(&ui.doc, &lib, &opts).expect("pdf").0;
    // The file carries a fresh identifier in its trailer each time: everything before it is the
    // same.
    let body = |v: &[u8]| {
        let at = v
            .windows(7)
            .rposition(|w| w == b"trailer")
            .expect("a trailer");
        v[..at].to_vec()
    };
    assert!(body(&plain) == body(&again), "plain files agree");
    assert!(
        body(&plain) == body(&with),
        "the text is written from its own grid either way"
    );
}
