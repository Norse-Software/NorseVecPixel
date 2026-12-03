//! The importer against real PSD files (see tests/fixtures/NOTICE.md).

use std::path::PathBuf;

use nvp_core::LayerKind;
use nvp_io::psd::import;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

#[test]
fn layers_written_by_a_psd_editor_are_visible_and_ordered_bottom_first() {
    let imp = import(&fixture("two-layers-red-green-1x1.psd")).expect("import");
    let names: Vec<_> = imp
        .doc
        .walk()
        .iter()
        .map(|id| imp.doc.layer(*id).expect("layer").name.clone())
        .collect();
    // The file lists Green first (the bottom of the stack) and Red last (the top).
    assert_eq!(names, ["Green", "Red"]);
    for id in imp.doc.walk() {
        let l = imp.doc.layer(id).expect("layer");
        assert!(
            l.visible,
            "{} must be visible (PSD flag bit 1 means hidden)",
            l.name
        );
        assert_eq!(l.opacity, 1.0);
    }
    let green = imp.doc.layer(imp.doc.roots()[0]).expect("layer");
    assert_eq!(
        imp.doc.pixels(green.id).expect("pixels").pixel(0, 0),
        [0, 255, 0, 255]
    );
    let red = imp.doc.layer(imp.doc.roots()[1]).expect("layer");
    assert_eq!(
        imp.doc.pixels(red.id).expect("pixels").pixel(0, 0),
        [255, 0, 0, 255]
    );
}

#[test]
fn groups_import_with_their_members_inside() {
    let imp = import(&fixture("green-1x1-one-group-one-layer-inside.psd")).expect("import");
    let group = imp.doc.layer(imp.doc.roots()[0]).expect("layer");
    assert_eq!(
        (group.name.as_str(), group.kind),
        ("group", LayerKind::Group)
    );
    assert_eq!(group.children.len(), 1);
    let member = imp.doc.layer(group.children[0]).expect("layer");
    assert_eq!(member.name, "First Layer");
    assert!(member.visible && group.visible);
}

#[test]
fn a_layer_that_starts_left_of_and_above_the_canvas_is_cut_to_the_canvas() {
    // The layer is 9 x 9 pixels placed at (-4, -4) on a 1 x 1 canvas: only its middle pixel
    // lies on the canvas.
    let imp = import(&fixture("negative-top-left-layer.psd")).expect("import");
    assert_eq!(imp.doc.walk().len(), 1);
    assert!(
        !imp.warnings
            .iter()
            .any(|w| w.contains("could not be decoded")),
        "{:?}",
        imp.warnings
    );
    let id = imp.doc.walk()[0];
    let px = imp.doc.pixels(id).expect("pixels").pixel(0, 0);
    assert_eq!(px[3], 255, "{px:?}");
}
