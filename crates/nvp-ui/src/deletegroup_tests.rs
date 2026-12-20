//! Deleting the last content of a group takes the emptied group (and a bare effect wrapper)
//! along, in the same undo step.

use nvp_core::{LayerId, LayerKind};

use crate::app::Ui;

fn base() -> Ui {
    let mut ui = Ui::new();
    ui.doc = nvp_core::Document::new(200, 100, 72.0);
    ui
}

fn layer_count(ui: &Ui) -> usize {
    ui.doc.walk().len()
}

fn groups(ui: &Ui) -> usize {
    ui.doc
        .walk()
        .iter()
        .filter(|&&id| ui.doc.layer(id).is_some_and(|l| l.kind == LayerKind::Group))
        .count()
}

/// A layer with an Outer Glow is wrapped in a group; deleting the layer leaves no group with
/// a lone effect behind, and one undo brings the whole wrapper back.
#[test]
fn deleting_a_layer_with_effects_removes_its_wrapper_group_too() {
    let mut ui = base();
    ui.add_layer(LayerKind::Pixel);
    let content = ui.selected.expect("layer");
    let before = layer_count(&ui);
    ui.add_filter("outer_glow");
    assert_eq!(groups(&ui), 1, "the effect made a wrapper group");
    let with_effects = layer_count(&ui);

    ui.select_only(content);
    ui.delete_selected_layer();
    assert_eq!(groups(&ui), 0, "no ghost group is left");
    assert_eq!(layer_count(&ui), before - 1);

    ui.undo();
    assert_eq!(
        layer_count(&ui),
        with_effects,
        "one undo brings everything back"
    );
    assert_eq!(groups(&ui), 1);
}

/// Deleting every child of a plain group removes the group; deleting only some keeps it.
#[test]
fn a_plain_group_goes_when_its_last_child_is_deleted() {
    let mut ui = base();
    ui.add_layer(LayerKind::Pixel);
    let a = ui.selected.expect("a");
    ui.add_layer(LayerKind::Pixel);
    let b = ui.selected.expect("b");
    ui.select_only(a);
    ui.toggle_selected(b);
    ui.group_selection();
    let group: LayerId = ui.selected.expect("group");
    assert_eq!(ui.doc.layer(group).map(|l| l.kind), Some(LayerKind::Group));
    let total = layer_count(&ui);

    ui.select_only(a);
    ui.delete_selected_layer();
    assert!(
        ui.doc.layer(group).is_some(),
        "one child is left, the group stays"
    );
    assert_eq!(layer_count(&ui), total - 1);

    ui.select_only(b);
    ui.delete_selected_layer();
    assert!(ui.doc.layer(group).is_none(), "the emptied group is gone");

    ui.undo();
    assert!(ui.doc.layer(group).is_some() && ui.doc.layer(b).is_some());
}

/// Deleting the group itself still works as before.
#[test]
fn a_selected_group_is_deleted_with_its_children() {
    let mut ui = base();
    ui.add_layer(LayerKind::Pixel);
    let a = ui.selected.expect("a");
    ui.add_layer(LayerKind::Pixel);
    let b = ui.selected.expect("b");
    ui.select_only(a);
    ui.toggle_selected(b);
    ui.group_selection();
    let group = ui.selected.expect("group");
    ui.select_only(group);
    ui.delete_selected_layer();
    assert!(ui.doc.layer(group).is_none());
}
