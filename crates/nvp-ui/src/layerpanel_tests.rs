//! The buttons at the bottom of the Layers panel, clicked with a simulated mouse and found by
//! their names (the New Group button, and every other button of the strip doing what
//! its name says).

use nvp_core::{History, LayerId, LayerKind};

use crate::app::Ui;
use crate::colourfield_tests::Rig;

/// Bottom to top: pixel layers `p1`, `p2`; `p2` is selected.
fn scene() -> (Ui, LayerId, LayerId) {
    let mut ui = Ui::new();
    ui.doc = nvp_core::Document::new(64, 64, 72.0);
    let p1 = ui.doc.add_layer(None, "p1", LayerKind::Pixel).unwrap();
    let p2 = ui.doc.add_layer(None, "p2", LayerKind::Pixel).unwrap();
    ui.select_only(p2);
    ui.history = History::new();
    (ui, p1, p2)
}

fn draw(ui: &mut Ui) -> impl FnMut(&mut egui::Ui) + '_ {
    move |u: &mut egui::Ui| {
        egui::CentralPanel::default().show(u, |u| {
            u.allocate_ui(egui::vec2(300.0, 800.0), |u| {
                u.set_max_width(300.0);
                crate::panels::layers_body(u, ui)
            });
        });
    }
}

fn start(ui: &mut Ui) -> Rig {
    let mut rig = Rig::new();
    for _ in 0..3 {
        rig.frame(vec![], &mut draw(ui));
    }
    rig
}

const NEW_GROUP: &str = "New group (groups the selected layers when there are several)";

fn count(ui: &Ui) -> usize {
    ui.doc.walk().len()
}

/// With one layer (or none) selected the button makes an empty group, in one undo
/// step, and selects it, exactly as Layer > New Group does.
#[test]
fn the_new_group_button_makes_an_empty_group_in_one_step() {
    let (mut ui, _, _) = scene();
    let mut rig = start(&mut ui);
    let n = count(&ui);
    rig.click(rig.find(NEW_GROUP).center(), &mut draw(&mut ui));
    assert_eq!(count(&ui), n + 1, "a layer was added");
    let g = ui.selected.expect("the new group is selected");
    assert_eq!(ui.doc.layer(g).map(|l| l.kind), Some(LayerKind::Group));
    assert_eq!(ui.history.labels().count(), 1, "one undo step");
    ui.undo();
    assert_eq!(count(&ui), n);

    // Nothing selected: still a group.
    ui.deselect_layers();
    rig.frame(vec![], &mut draw(&mut ui));
    rig.click(rig.find(NEW_GROUP).center(), &mut draw(&mut ui));
    assert_eq!(count(&ui), n + 1);
}

/// With two layers selected the button groups them (Ctrl+G), in one undo step.
#[test]
fn the_new_group_button_groups_the_selected_layers() {
    let (mut ui, p1, p2) = scene();
    ui.select_layers(&[p1, p2], false);
    let mut rig = start(&mut ui);
    rig.click(rig.find(NEW_GROUP).center(), &mut draw(&mut ui));
    let g = ui.selected.expect("the group is selected");
    assert_eq!(
        ui.doc.layer(g).map(|l| l.children.clone()),
        Some(vec![p1, p2])
    );
    assert_eq!(ui.doc.roots().to_vec(), vec![g]);
    assert_eq!(ui.history.labels().count(), 1, "one undo step");
    ui.undo();
    assert_eq!(ui.doc.roots().to_vec(), vec![p1, p2]);
}

/// Every other button of the strip does what its name says.
#[test]
fn every_button_of_the_layers_strip_works() {
    let (mut ui, p1, p2) = scene();
    let mut rig = start(&mut ui);

    let n = count(&ui);
    rig.click(
        rig.find("New pixel layer (right-click for more)").center(),
        &mut draw(&mut ui),
    );
    assert_eq!(count(&ui), n + 1, "new pixel layer");
    let new = ui.selected.unwrap();
    assert!(new != p1 && new != p2);

    rig.click(rig.find("Duplicate layer").center(), &mut draw(&mut ui));
    assert_eq!(count(&ui), n + 2, "duplicate");
    let copy = ui.selected.unwrap();

    let at = |ui: &Ui, id| ui.doc.roots().iter().position(|&r| r == id);
    let before = at(&ui, copy);
    rig.click(rig.find("Move layer down").center(), &mut draw(&mut ui));
    assert_eq!(at(&ui, copy), before.map(|i| i - 1), "move down");
    rig.click(rig.find("Move layer up").center(), &mut draw(&mut ui));
    assert_eq!(at(&ui, copy), before, "move up");

    rig.click(rig.find("Delete layer (Del)").center(), &mut draw(&mut ui));
    assert!(ui.doc.layer(copy).is_none(), "delete");

    // The three menus: each item makes what it says.
    ui.select_only(p2);
    rig.frame(vec![], &mut draw(&mut ui));
    rig.click(
        rig.find("New adjustment layer").center(),
        &mut draw(&mut ui),
    );
    rig.click(rig.find("Invert").center(), &mut draw(&mut ui));
    let adj = ui.selected.unwrap();
    assert_eq!(
        ui.doc.layer(adj).map(|l| l.kind),
        Some(LayerKind::Adjustment),
        "adjustment menu"
    );

    ui.select_only(p1);
    rig.frame(vec![], &mut draw(&mut ui));
    rig.click(
        rig.find("New live filter layer").center(),
        &mut draw(&mut ui),
    );
    rig.click(rig.find("Gaussian Blur").center(), &mut draw(&mut ui));
    let blur = ui.selected.unwrap();
    assert_eq!(
        ui.doc.layer(blur).map(|l| l.kind),
        Some(LayerKind::LiveFilter),
        "filter menu"
    );

    ui.select_only(p1);
    rig.frame(vec![], &mut draw(&mut ui));
    rig.click(rig.find("Layer mask").center(), &mut draw(&mut ui));
    rig.click(
        rig.find("Add Mask: Reveal All").center(),
        &mut draw(&mut ui),
    );
    assert!(ui.doc.mask(p1).is_some(), "mask menu");

    // The find toggle opens the find row and closes it again.
    let open = |rig: &Rig| -> bool {
        rig.ctx
            .data(|d| d.get_temp(egui::Id::new("layers_find_open")))
            .unwrap_or(false)
    };
    let find = "Find layers by name or colour tag";
    rig.click(rig.find(find).center(), &mut draw(&mut ui));
    assert!(open(&rig), "find opens");
    rig.click(rig.find(find).center(), &mut draw(&mut ui));
    assert!(!open(&rig), "find closes");
}
