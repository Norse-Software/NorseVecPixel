//! The path operations of the Vector menu, called by name.

use serde_json::json;

use super::tests::{call, id_of, two_overlapping_boxes, ui};
use crate::app::Ui;

fn open_line(ui: &mut Ui, points: &[i32]) -> (String, nvp_core::LayerId) {
    call(ui, "doc_new", json!({"width": 300, "height": 200})).unwrap();
    let r = call(
        ui,
        "shape_add",
        json!({"kind": "path", "points": points, "closed": false,
               "fill": "none", "stroke": "#000000", "stroke_width": 4}),
    )
    .unwrap();
    let id = id_of(&r, "layer");
    let layer = nvp_core::LayerId(id.parse().unwrap());
    (id, layer)
}

#[test]
fn shape_expand_appearance_splits_fill_outline_and_extras_in_one_step() {
    let mut ui = ui();
    let (a, _) = two_overlapping_boxes(&mut ui);
    let id = nvp_core::LayerId(a.parse().unwrap());
    // Only a fill: nothing to expand.
    assert!(call(&mut ui, "shape_expand_appearance", json!({"layer": a})).is_err());
    call(
        &mut ui,
        "shape_set",
        json!({"layer": a, "stroke": "#00ff00", "stroke_width": 6}),
    )
    .unwrap();
    call(
        &mut ui,
        "shape_appearance",
        json!({"layer": a, "action": "add_fill", "color": "#0000ff", "opacity": 0.5}),
    )
    .unwrap();
    let steps = ui.history.labels().count();
    let roots = ui.doc.roots().len();
    let r = call(&mut ui, "shape_expand_appearance", json!({"layer": a})).unwrap();
    let layers = r["layers"].as_array().unwrap();
    assert_eq!(layers.len(), 3, "main fill, main outline, one extra fill");
    assert!(r["group"].is_u64());
    assert_eq!(ui.history.labels().count(), steps + 1, "one undo step");
    let shapes: Vec<_> = layers
        .iter()
        .map(|l| {
            ui.doc
                .vector(nvp_core::LayerId(l.as_u64().unwrap() as u32))
                .unwrap()
        })
        .collect();
    for v in &shapes {
        assert!(v.stroke.is_none() && v.extras.is_empty() && v.fill.is_some());
    }
    // The outline became a ring: more outlines than the plain box has.
    assert!(shapes[1].paths.len() >= 2);
    // The extra's opacity went into its colour.
    match shapes[2].fill.as_ref().unwrap() {
        nvp_core::Paint::Solid(c) => assert!((120..=135).contains(&c[3]), "{c:?}"),
        other => panic!("{other:?}"),
    }
    ui.undo();
    assert_eq!(ui.history.labels().count(), steps);
    assert!(ui.doc.layer(id).is_some());
    assert_eq!(ui.doc.vector(id).unwrap().extras.len(), 1);
    assert_eq!(ui.doc.roots().len(), roots);
}

#[test]
fn shape_simplify_presets_save_nodes_and_stronger_saves_more() {
    let mut pts = Vec::new();
    for i in 0..40 {
        pts.push(i * 7);
        pts.push(100 + ((i as f32 * 0.5).sin() * 20.0) as i32 + (i % 2));
    }
    let mut counts = Vec::new();
    for preset in ["light", "medium", "strong"] {
        let mut ui = ui();
        let (id, layer) = open_line(&mut ui, &pts);
        let steps = ui.history.labels().count();
        let r = call(
            &mut ui,
            "shape_simplify",
            json!({"layer": id, "preset": preset}),
        );
        let after = match r {
            Ok(r) => {
                assert_eq!(ui.history.labels().count(), steps + 1);
                assert_eq!(r["nodes_before"], 40);
                r["nodes_after"].as_u64().unwrap()
            }
            Err(_) => 40,
        };
        assert_eq!(ui.doc.vector(layer).unwrap().node_count() as u64, after);
        counts.push(after);
    }
    assert!(
        counts[0] >= counts[1] && counts[1] >= counts[2],
        "{counts:?}"
    );
    assert!(counts[2] < 40);
    let mut ui = ui();
    let (id, _) = open_line(&mut ui, &pts);
    assert!(
        call(
            &mut ui,
            "shape_simplify",
            json!({"layer": id, "preset": "wild"})
        )
        .is_err()
    );
    let r = call(
        &mut ui,
        "shape_simplify",
        json!({"layer": id, "tolerance": 5.0, "corner_angle": 90.0}),
    )
    .unwrap();
    assert_eq!(r["corner_angle"], 90.0);
}

#[test]
fn shape_offset_has_bevel_joins_and_a_one_sided_copy_of_open_paths() {
    let mut ui = ui();
    call(&mut ui, "doc_new", json!({"width": 300, "height": 200})).unwrap();
    let r = call(
        &mut ui,
        "shape_add",
        json!({"kind": "rectangle", "rect": [50, 50, 100, 100], "fill": "#ff0000"}),
    )
    .unwrap();
    let sq = id_of(&r, "layer");
    let sq_id = nvp_core::LayerId(sq.parse().unwrap());
    call(
        &mut ui,
        "shape_offset",
        json!({"layer": sq, "distance": 10, "join_style": "bevel"}),
    )
    .unwrap();
    assert_eq!(
        ui.doc.vector(sq_id).unwrap().paths[0].nodes.len(),
        8,
        "a bevelled square has eight corners"
    );
    ui.undo();
    call(
        &mut ui,
        "shape_offset",
        json!({"layer": sq, "distance": 10, "join_style": "miter"}),
    )
    .unwrap();
    assert_eq!(ui.doc.vector(sq_id).unwrap().paths[0].nodes.len(), 4);
    // A closed path has no "one side".
    assert!(
        call(
            &mut ui,
            "shape_offset",
            json!({"layer": sq, "distance": 10, "side": "one_side"})
        )
        .is_err()
    );

    let (id, layer) = open_line(&mut ui, &[20, 100, 120, 100, 120, 160]);
    let steps = ui.history.labels().count();
    let r = call(
        &mut ui,
        "shape_offset",
        json!({"layer": id, "distance": 12, "side": "one_side", "join_style": "bevel"}),
    )
    .unwrap();
    assert_eq!(r["changed"], 1);
    assert_eq!(ui.history.labels().count(), steps + 1);
    let v = ui.doc.vector(layer).unwrap();
    assert_eq!(v.paths.len(), 2, "original plus one copy");
    assert!(!v.paths[1].closed);
    // Travelling right, a positive distance is up on a y-down screen.
    assert!(v.paths[1].nodes[0].y < v.paths[0].nodes[0].y);
    ui.undo();
    assert_eq!(ui.doc.vector(layer).unwrap().paths.len(), 1);
    assert!(
        call(
            &mut ui,
            "shape_offset",
            json!({"layer": id, "distance": 5, "join_style": "x"})
        )
        .is_err()
    );
}

#[test]
fn shape_average_nodes_moves_nodes_to_their_mean() {
    let mut ui = ui();
    let (id, layer) = open_line(&mut ui, &[10, 10, 50, 90, 90, 50]);
    let steps = ui.history.labels().count();
    call(
        &mut ui,
        "shape_average_nodes",
        json!({"layer": id, "axis": "horizontal", "path": 0, "nodes": [0, 2]}),
    )
    .unwrap();
    assert_eq!(ui.history.labels().count(), steps + 1);
    let v = ui.doc.vector(layer).unwrap();
    let (a, b) = (v.paths[0].nodes[0], v.paths[0].nodes[2]);
    assert_eq!((a.y, b.y), (30.0, 30.0));
    assert_eq!((a.x, b.x), (10.0, 90.0));
    call(
        &mut ui,
        "shape_average_nodes",
        json!({"layer": id, "path": 0, "nodes": [0, 1, 2]}),
    )
    .unwrap();
    let n = &ui.doc.vector(layer).unwrap().paths[0].nodes;
    assert_eq!((n[0].x, n[1].x), (n[2].x, n[2].x));
    // One node is not enough; a node that does not exist or a bad axis is an error.
    for bad in [
        json!({"layer": id, "path": 0, "nodes": [1]}),
        json!({"layer": id, "path": 0, "nodes": [0, 9]}),
        json!({"layer": id, "axis": "diagonal", "path": 0, "nodes": [0, 1]}),
    ] {
        assert!(call(&mut ui, "shape_average_nodes", bad).is_err());
    }
}

#[test]
fn the_vector_menu_methods_work_on_the_selection() {
    let mut ui = ui();
    let (a, b) = two_overlapping_boxes(&mut ui);
    let (ia, ib) = (
        nvp_core::LayerId(a.parse().unwrap()),
        nvp_core::LayerId(b.parse().unwrap()),
    );
    // Create Compound over two selected boxes, then Release Compound.
    let base = ui.doc.roots().len();
    ui.select_layers(&[ia, ib], false);
    ui.combine_shapes(crate::vectorui::CombineOp::Compound);
    assert_eq!(ui.doc.roots().len(), base - 1, "{:?}", ui.message);
    let id = ui.selected.unwrap();
    assert_eq!(ui.doc.vector(id).unwrap().paths.len(), 2);
    assert!(ui.release_compound(id).is_ok());
    assert_eq!(ui.doc.roots().len(), base);
    // Convert to Curves refuses shapes with a reason and does not change the document.
    let steps = ui.history.labels().count();
    let ids = ui.selection();
    assert!(ui.convert_to_curves(&ids).is_err());
    assert_eq!(ui.history.labels().count(), steps);
}
