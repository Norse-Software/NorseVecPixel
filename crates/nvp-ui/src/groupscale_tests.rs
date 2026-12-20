//! Shapes inside a group that is scaled or turned stay sharp: the group's transform is handed
//! down to its children and baked into the shapes' paths (`Ui::transform_command`), and a smart
//! object made of an SVG drawing holds the drawing's shapes and draws them again when enlarged.

use nvp_core::{LayerId, LayerKind, SmartSource, Transform};

use crate::app::Ui;

/// A small drawing: a black box from (4, 4) to (40, 27) on a 44 x 31 page.
const ICON: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="44" height="31" viewBox="0 0 44 31">
<rect x="4" y="4" width="36" height="23" fill="#000"/>
<rect x="10" y="10" width="10" height="10" fill="#f00"/>
</svg>"##;

fn big_document() -> Ui {
    let mut ui = Ui::new();
    ui.doc = nvp_core::Document::new(1920, 1080, 72.0);
    ui.saved_revision = ui.doc.revision();
    ui
}

fn icon_file(tag: &str) -> std::path::PathBuf {
    let path =
        std::env::temp_dir().join(format!("nvp-groupscale-{}-{tag}.svg", std::process::id()));
    std::fs::write(&path, ICON).expect("write");
    path
}

/// How many pixels along row `y` between `x0` and `x1` are neither clear nor solid: a sharp
/// edge has one or two, an enlarged picture of one has as many as the enlargement.
fn soft_pixels(doc: &nvp_core::Document, y: u32, x0: u32, x1: u32) -> usize {
    let px = nvp_raster::composite_document(doc);
    let w = doc.canvas_size().0;
    (x0..x1)
        .filter(|&x| {
            let a = px[(y * w + x) as usize][3];
            a > 0.04 && a < 0.96
        })
        .count()
}

/// The left edge of the box after the drawing (placed in the middle of the canvas, at
/// 938, 524) is scaled 30 times about the canvas centre: 960 + (942 - 960) * 30 = 420.
const EDGE_ROW: u32 = 540;

fn scale_30() -> Transform {
    Transform::scale_about(30.0, 30.0, (960.0, 540.0))
}

#[test]
fn a_placed_svg_group_scaled_up_stays_sharp_in_one_undo_step() {
    let mut ui = big_document();
    let path = icon_file("group");
    ui.place_file(&path).expect("place");
    std::fs::remove_file(&path).ok();
    let g = ui.selected.expect("the placed group is selected");
    assert_eq!(ui.doc.layer(g).expect("group").kind, LayerKind::Group);
    let children = ui.doc.layer(g).expect("group").children.clone();
    assert!(children.iter().all(|&c| ui.doc.vector(c).is_some()));
    assert!(
        soft_pixels(&ui.doc, EDGE_ROW, 930, 950) <= 2,
        "sharp to start with"
    );

    let steps = ui.history.labels().count();
    let before = ui.doc.layer(g).expect("group").transform;
    ui.exec_transform(g, before.then(scale_30()));
    assert_eq!(ui.history.labels().count(), steps + 1, "one undo step");

    // The group keeps no transform; every shape baked the change into its paths.
    assert!(ui.doc.layer(g).expect("group").transform.is_identity());
    for &c in &children {
        assert!(ui.doc.vector(c).is_some(), "still a shape");
        let t = ui.doc.layer(c).expect("child").transform;
        assert!(t.integer_translation().is_some(), "pixels drawn 1:1");
    }
    let bounds = ui.canvas_bounds(g).expect("bounds");
    assert!(
        (bounds.x0 - 420.0).abs() < 1.5,
        "left edge at {}",
        bounds.x0
    );
    assert!(
        soft_pixels(&ui.doc, EDGE_ROW, 400, 440) <= 2,
        "the edge stays sharp: {} soft pixels",
        soft_pixels(&ui.doc, EDGE_ROW, 400, 440)
    );

    ui.undo();
    assert_eq!(ui.doc.layer(g).expect("group").transform, before);
    assert!(soft_pixels(&ui.doc, EDGE_ROW, 930, 950) <= 2);
    assert!((ui.canvas_bounds(g).expect("bounds").x0 - 942.0).abs() < 1.5);
    ui.redo();
    assert!((ui.canvas_bounds(g).expect("bounds").x0 - 420.0).abs() < 1.5);
}

#[test]
fn an_existing_scaled_group_becomes_sharp_at_its_next_move_and_survives_a_save() {
    let mut ui = big_document();
    let path = icon_file("old");
    ui.place_file(&path).expect("place");
    std::fs::remove_file(&path).ok();
    let g = ui.selected.expect("group");
    // A document saved by an older program: the scale is stored on the group.
    ui.doc.layer_mut(g).expect("group").transform = scale_30();
    assert!(
        soft_pixels(&ui.doc, EDGE_ROW, 400, 440) > 10,
        "the stored pixels are enlarged"
    );
    // Any move of the group hands the whole transform down.
    ui.exec_transform(g, scale_30().then(Transform::translate(5.0, 0.0)));
    assert!(ui.doc.layer(g).expect("group").transform.is_identity());
    assert!(soft_pixels(&ui.doc, EDGE_ROW, 405, 445) <= 2);

    let file =
        std::env::temp_dir().join(format!("nvp-groupscale-{}-round.nvp", std::process::id()));
    nvp_io::nvp::save(&file, &ui.doc).expect("save");
    let back = nvp_io::nvp::load(&file).expect("load");
    std::fs::remove_file(&file).ok();
    assert_eq!(
        nvp_raster::composite_document(&back),
        nvp_raster::composite_document(&ui.doc)
    );
}

#[test]
fn turned_groups_inside_groups_hand_the_turn_down_and_look_the_same() {
    let mut ui = big_document();
    ui.add_shape("a", vec![nvp_vector::rectangle(100.0, 100.0, 200.0, 160.0)]);
    let a = ui.selected.expect("a");
    ui.add_shape("b", vec![nvp_vector::rectangle(220.0, 100.0, 300.0, 160.0)]);
    let b = ui.selected.expect("b");
    ui.select_layers(&[a, b], false);
    ui.group_selection();
    let inner = ui.selected.expect("inner group");
    // Made at the top level (a selected group would take the new shape in).
    ui.selected = None;
    ui.add_shape("c", vec![nvp_vector::rectangle(100.0, 200.0, 300.0, 240.0)]);
    let c = ui.selected.expect("c");
    ui.select_layers(&[inner, c], false);
    ui.group_selection();
    let outer = ui.selected.expect("outer group");
    assert_ne!(inner, outer);
    assert_eq!(ui.doc.layer(inner).expect("inner").parent, Some(outer));

    let turn = Transform::rotate_about(30.0, (200.0, 130.0));
    // What the page should look like: the turn stored on the group, as before.
    let mut expected = ui.doc.clone();
    expected.layer_mut(outer).expect("outer").transform = turn;
    let want = nvp_raster::composite_document(&expected);

    ui.exec_transform(outer, turn);
    for id in [outer, inner] {
        assert!(ui.doc.layer(id).expect("group").transform.is_identity());
    }
    let got = nvp_raster::composite_document(&ui.doc);
    let worst = got
        .iter()
        .zip(&want)
        .map(|(g, w)| (g[3] - w[3]).abs())
        .fold(0.0f32, f32::max);
    // Only the edges differ: drawn afresh instead of resampled.
    assert!(worst < 0.6, "worst alpha difference {worst}");
    let sum: f32 = got.iter().map(|p| p[3]).sum();
    let sum_want: f32 = want.iter().map(|p| p[3]).sum();
    assert!((sum - sum_want).abs() / sum_want < 0.01, "same area");
}

#[test]
fn symbol_instances_and_masked_groups_keep_their_transform() {
    let mut ui = big_document();
    ui.add_shape("a", vec![nvp_vector::rectangle(100.0, 100.0, 200.0, 160.0)]);
    let a = ui.selected.expect("a");
    ui.select_only(a);
    ui.create_symbol();
    let instance: LayerId = ui.selected.expect("instance");
    assert!(ui.doc.instance_symbol(instance).is_some());
    let children = ui.doc.layer(instance).expect("instance").children.clone();
    let child_t: Vec<Transform> = children
        .iter()
        .map(|&c| ui.doc.layer(c).expect("child").transform)
        .collect();
    let t = Transform::scale_about(2.0, 2.0, (150.0, 130.0));
    ui.exec_transform(instance, t);
    assert_eq!(ui.doc.layer(instance).expect("instance").transform, t);
    for (c, before) in children.iter().zip(child_t) {
        assert_eq!(ui.doc.layer(*c).expect("child").transform, before);
    }

    ui.add_shape("m", vec![nvp_vector::rectangle(400.0, 100.0, 500.0, 160.0)]);
    let m = ui.selected.expect("m");
    ui.select_only(m);
    ui.group_selection();
    let g = ui.selected.expect("group");
    ui.exec(nvp_core::SetMask::new(
        "Add mask",
        g,
        Some(nvp_core::LayerMask::reveal_all(1920, 1080)),
    ));
    assert!(ui.doc.mask(g).is_some());
    ui.exec_transform(g, t);
    assert_eq!(
        ui.doc.layer(g).expect("group").transform,
        t,
        "the mask follows the group"
    );
}

#[test]
fn a_smart_object_of_an_svg_holds_its_shapes_and_draws_them_again_when_enlarged() {
    let mut ui = big_document();
    let path = icon_file("smart");
    let id = ui.place_smart_file(&path).expect("smart place");
    std::fs::remove_file(&path).ok();
    let obj = ui.doc.smart(id).expect("smart object");
    let SmartSource::Document(inner) = obj.source() else {
        panic!("the contents are a document of shapes");
    };
    assert_eq!(inner.canvas_size(), (44, 31));
    assert!(inner.walk().iter().any(|&l| inner.vector(l).is_some()));
    assert!(soft_pixels(&ui.doc, EDGE_ROW, 930, 950) <= 2);

    let steps = ui.history.labels().count();
    let before = ui.doc.layer(id).expect("layer").transform;
    ui.exec_transform(id, before.then(scale_30()));
    assert_eq!(ui.history.labels().count(), steps + 1, "one undo step");
    let obj = ui.doc.smart(id).expect("still a smart object");
    assert!(obj.native_size().0 >= 44 * 29, "contents drawn larger");
    assert!((ui.canvas_bounds(id).expect("bounds").x0 - 420.0).abs() < 2.0);
    assert!(
        soft_pixels(&ui.doc, EDGE_ROW, 400, 440) <= 3,
        "sharp: {} soft pixels",
        soft_pixels(&ui.doc, EDGE_ROW, 400, 440)
    );

    ui.undo();
    assert_eq!(ui.doc.smart(id).expect("smart").native_size(), (44, 31));
    assert_eq!(ui.doc.layer(id).expect("layer").transform, before);
}
