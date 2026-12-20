//! The expression editor, the pick-whip and the problems shown in the timeline.

use nvp_core::LayerKind;
use nvp_core::anim::Prop;
use nvp_core::anim::expr::ProblemKind;

use super::exprui::Whip;
use crate::app::Ui;

fn two() -> (Ui, nvp_core::LayerId, nvp_core::LayerId) {
    let mut ui = Ui::demo();
    let a = ui.doc.add_layer(None, "Lead", LayerKind::Pixel).unwrap();
    let b = ui.doc.add_layer(None, "Tail", LayerKind::Pixel).unwrap();
    (ui, a, b)
}

#[test]
fn opening_the_editor_gives_a_property_an_expression_in_one_undo_step() {
    let (mut ui, _a, b) = two();
    let steps = ui.history.len();
    ui.expr_open(b, Prop::Rotation);
    assert_eq!(ui.history.len(), steps + 1);
    assert_eq!(ui.anim.expr.editing, Some((b, Prop::Rotation)));
    assert_eq!(ui.anim.expr.draft, "value");
    let tr = ui.doc.anim().track(b, Prop::Rotation).unwrap();
    assert_eq!(tr.expression.as_deref(), Some("value"));
    // Opening again changes nothing.
    ui.expr_open(b, Prop::Rotation);
    assert_eq!(ui.history.len(), steps + 1);
    ui.undo();
    assert!(ui.doc.anim().track(b, Prop::Rotation).is_none());
}

#[test]
fn the_pick_whip_links_into_the_editor_or_straight_into_the_expression() {
    let (mut ui, a, b) = two();
    // Into the open editor: "value" is replaced, later links are added.
    ui.expr_open(b, Prop::Rotation);
    ui.expr_pick_whip(Whip(b, Prop::Rotation), (a, Prop::Rotation));
    assert_eq!(ui.anim.expr.draft, "layer(\"Lead\").rotation");
    ui.anim.expr.draft.push_str(" +");
    ui.expr_pick_whip(Whip(b, Prop::Rotation), (a, Prop::Opacity));
    assert_eq!(
        ui.anim.expr.draft,
        "layer(\"Lead\").rotation + layer(\"Lead\").opacity"
    );
    // Without the editor the link becomes the expression (one step).
    ui.anim.expr.editing = None;
    let steps = ui.history.len();
    ui.expr_pick_whip(Whip(b, Prop::Position), (a, Prop::Position));
    assert_eq!(ui.history.len(), steps + 1);
    let tr = ui.doc.anim().track(b, Prop::Position).unwrap();
    assert_eq!(tr.expression.as_deref(), Some("layer(\"Lead\").position"));
}

#[test]
fn problems_are_listed_for_the_timeline_and_edits_do_not_key_driven_properties() {
    let (mut ui, a, b) = two();
    ui.expr_set(a, Prop::Rotation, Some("layer(\"Tail\").rotation"))
        .unwrap();
    ui.expr_set(b, Prop::Rotation, Some("layer(\"Lead\").rotation"))
        .unwrap();
    ui.expr_set(b, Prop::Opacity, Some("1 +* 2")).unwrap();
    let p = ui.expr_problem_of(a, Prop::Rotation).unwrap();
    assert_eq!(p.kind, ProblemKind::Cycle);
    let p = ui.expr_problem_of(b, Prop::Opacity).unwrap();
    assert_eq!(p.kind, ProblemKind::Syntax);
    assert_eq!((p.error.line, p.error.col), (1, 4));
    // A property an expression drives gets no key from an edit.
    ui.expr_set(b, Prop::Opacity, Some("0.5")).unwrap();
    ui.anim_force_pose();
    assert!((ui.doc.layer(b).unwrap().opacity - 0.5).abs() < 1e-6);
    let keys = ui.doc.anim().track(b, Prop::Opacity).unwrap().keys.len();
    ui.exec(nvp_core::SetOpacity::new(b, 0.2));
    ui.anim_settle_edits();
    assert_eq!(
        ui.doc.anim().track(b, Prop::Opacity).unwrap().keys.len(),
        keys
    );
    assert!(
        (ui.doc.layer(b).unwrap().opacity - 0.5).abs() < 1e-6,
        "the expression wins"
    );
}

/// A renamed layer breaks the links that name it at once: the problem shows in the timeline and
/// the Inspector without waiting for the playhead to move (it used to stay hidden until then).
#[test]
fn renaming_a_linked_layer_shows_the_problem_at_once() {
    let (mut ui, a, b) = two();
    ui.expr_set(b, Prop::Position, Some("layer(\"Lead\").position"))
        .unwrap();
    assert!(ui.expr_problem_of(b, Prop::Position).is_none());
    ui.exec(nvp_core::RenameLayer::new(a, "Leader"));
    let p = ui
        .expr_problem_of(b, Prop::Position)
        .expect("the broken link is reported straight away");
    assert!(p.error.to_string().contains("Lead"), "{}", p.error);
    ui.exec(nvp_core::RenameLayer::new(a, "Lead"));
    assert!(ui.expr_problem_of(b, Prop::Position).is_none());
}
