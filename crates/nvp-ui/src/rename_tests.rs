//! Renaming a layer with the mouse in whole window frames: the real bars, the dock with the
//! Layers panel, the canvas and the end-of-frame passes run as in the program, so what egui does
//! with the keyboard focus after a click is what the program sees.

use egui_dock::DockState;

use crate::app::Ui;
use crate::layout;
use crate::panels::Tab;
use nvp_core::LayerId;

const SIZE: (f32, f32) = (1600.0, 1000.0);

struct Win {
    ctx: egui::Context,
    app: Ui,
    dock: DockState<Tab>,
    t: f64,
}

impl Win {
    fn new() -> Self {
        let mut w = Self {
            ctx: egui::Context::default(),
            app: Ui::demo(),
            dock: layout::default_dock(),
            t: 0.0,
        };
        for _ in 0..6 {
            w.frame(vec![]);
        }
        w
    }

    /// One frame of the window, in the order the program draws it.
    fn frame(&mut self, events: Vec<egui::Event>) {
        self.t += 0.05;
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(SIZE.0, SIZE.1),
            )),
            time: Some(self.t),
            events,
            ..Default::default()
        };
        let (app, dock) = (&mut self.app, &mut self.dock);
        let mut out = self.ctx.run_ui(raw, |ui| {
            let ctx = ui.ctx().clone();
            crate::focusring::begin_frame(&ctx);
            crate::app::shortcuts(&ctx, app);
            crate::app::apply_panel_request(&ctx, app, dock);
            crate::app::chrome_regions(ui, app, dock);
            egui::CentralPanel::default().show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                crate::tabs::bar(ui, app);
                crate::canvas::show(ui, app);
            });
            crate::focusring::paint(&ctx);
            crate::editmenu::end_frame(&ctx);
        });
        out.textures_delta.clear();
    }

    fn row(&self, id: LayerId) -> egui::Rect {
        let rows: Vec<(LayerId, &'static str, egui::Rect)> = self
            .ctx
            .data(|d| d.get_temp(egui::Id::new("test_layer_rows")))
            .expect("the Layers list was drawn");
        rows.into_iter()
            .find(|(i, tag, _)| *i == id && (*tag == "plain" || *tag == "owner"))
            .expect("a row for the layer")
            .2
    }

    fn button(&mut self, p: egui::Pos2, button: egui::PointerButton, pressed: bool) {
        let e = egui::Event::PointerButton {
            pos: p,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        self.frame(vec![egui::Event::PointerMoved(p), e]);
    }

    /// A click as a mouse makes it: a press in one frame, the release in the next.
    fn click(&mut self, p: egui::Pos2, button: egui::PointerButton) {
        self.button(p, button, true);
        self.button(p, button, false);
    }

    /// The named node AccessKit sees this frame (its middle), after one frame.
    fn named(&mut self, want: &str, exact: bool) -> Option<egui::Pos2> {
        self.ctx.enable_accesskit();
        self.t += 0.05;
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(SIZE.0, SIZE.1),
            )),
            time: Some(self.t),
            ..Default::default()
        };
        let (app, dock) = (&mut self.app, &mut self.dock);
        let mut out = self.ctx.run_ui(raw, |ui| {
            let ctx = ui.ctx().clone();
            crate::app::chrome_regions(ui, app, dock);
            egui::CentralPanel::default().show(ui, |ui| {
                crate::tabs::bar(ui, app);
                crate::canvas::show(ui, app);
            });
            crate::editmenu::end_frame(&ctx);
        });
        out.textures_delta.clear();
        let update = out.platform_output.accesskit_update?;
        update.nodes.iter().find_map(|(_, node)| {
            let label = node.label()?;
            let b = node.bounds()?;
            (label == want || (!exact && label.starts_with(&format!("{want} "))))
                .then(|| egui::pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32))
        })
    }

    /// The field still open after ten quiet frames, with the keyboard and the whole name
    /// selected; typing and Enter then rename the layer as one undo step.
    fn the_field_stays_and_renames(&mut self, id: LayerId, how: &str) {
        for i in 0..10 {
            self.frame(vec![]);
            assert_eq!(
                self.app.renaming.as_ref().map(|r| r.0),
                Some(id),
                "{how}: the field is still open after {} frames",
                i + 1
            );
        }
        let focused = self
            .ctx
            .memory(|m| m.focused())
            .expect("something has focus");
        let state = egui::TextEdit::load_state(&self.ctx, focused).expect("a text field");
        let r = state.cursor.char_range().expect("a cursor");
        let name = self.app.doc.layer(id).unwrap().name.clone();
        let (a, b) = (r.primary.index.0, r.secondary.index.0);
        assert_eq!(
            (a.min(b), a.max(b)),
            (0, name.chars().count()),
            "{how}: the whole name is selected"
        );
        let steps = self.app.history.labels().count();
        self.frame(vec![egui::Event::Text("Renamed".into())]);
        self.frame(vec![egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert!(self.app.renaming.is_none(), "{how}: Enter ends it");
        assert_eq!(self.app.doc.layer(id).unwrap().name, "Renamed", "{how}");
        assert_eq!(self.app.history.labels().count(), steps + 1, "{how}");
    }
}

/// Another layer than the selected one, so a click on its row also changes the selection.
fn other_layer(app: &Ui) -> LayerId {
    let sel = app.selected;
    app.doc
        .roots()
        .iter()
        .rev()
        .copied()
        .find(|&id| {
            Some(id) != sel
                && app
                    .doc
                    .layer(id)
                    .is_some_and(|l| l.kind == nvp_core::LayerKind::Pixel)
        })
        .expect("a pixel layer")
}

/// A double-click on a layer's name opens a field that stays open.
#[test]
fn a_double_click_on_a_layer_name_opens_a_field_that_stays() {
    let mut w = Win::new();
    let id = other_layer(&w.app);
    let r = w.row(id);
    let p = egui::pos2(r.left() + 80.0, r.center().y);
    w.click(p, egui::PointerButton::Primary);
    w.click(p, egui::PointerButton::Primary);
    assert_eq!(w.app.renaming.as_ref().map(|r| r.0), Some(id), "opened");
    w.the_field_stays_and_renames(id, "double-click");
}

/// Rename Layer… in the row's right-click menu opens a field that stays open.
#[test]
fn rename_in_the_row_menu_opens_a_field_that_stays() {
    let mut w = Win::new();
    let id = other_layer(&w.app);
    let r = w.row(id);
    w.click(
        egui::pos2(r.right() - 50.0, r.center().y),
        egui::PointerButton::Secondary,
    );
    assert_eq!(w.app.selected, Some(id));
    let at = w
        .named("Rename Layer…", false)
        .expect("the menu shows Rename");
    w.click(at, egui::PointerButton::Primary);
    assert_eq!(w.app.renaming.as_ref().map(|r| r.0), Some(id), "opened");
    w.the_field_stays_and_renames(id, "row menu");
}

/// The row's right-click menu stays with its row when selecting the row moves the list (the
/// Edit layer / Edit mask row can appear above it).
#[test]
fn the_row_menu_stays_with_its_row() {
    let mut w = Win::new();
    let id = other_layer(&w.app);
    // A layer with a mask: selecting it adds the Edit layer / Edit mask row above the list.
    let (cw, ch) = w.app.doc.canvas_size();
    w.app
        .doc
        .set_mask(id, Some(nvp_core::LayerMask::reveal_all(cw, ch)))
        .unwrap();
    w.frame(vec![]);
    let r0 = w.row(id);
    w.click(
        egui::pos2(r0.right() - 50.0, r0.center().y),
        egui::PointerButton::Secondary,
    );
    w.frame(vec![]);
    assert!(
        w.row(id).top() > r0.top() + 10.0,
        "selecting the masked layer moved its row down"
    );
    let offset = |w: &mut Win| {
        let at = w
            .named("Rename Layer…", false)
            .expect("the menu shows Rename");
        at - w.row(id).min
    };
    let before = offset(&mut w);
    let row_before = w.row(id);
    // The mask goes (the Edit layer / Edit mask row with it) while the menu is open: the row
    // moves up again, and the menu with it.
    w.app.doc.set_mask(id, None).unwrap();
    w.frame(vec![]);
    let after = offset(&mut w);
    assert!(
        w.row(id).top() < row_before.top() - 10.0,
        "the row moved up"
    );
    assert!(
        (after - before).length() < 0.5,
        "the menu moves with the row: {before:?} then {after:?}"
    );
}

/// Layer > Rename Layer… in the menu bar opens a field that stays open.
#[test]
fn rename_in_the_layer_menu_opens_a_field_that_stays() {
    let mut w = Win::new();
    let id = w.app.selected.expect("a selected layer");
    let at = w.named("Layer", true).expect("the Layer menu");
    w.frame(vec![egui::Event::PointerMoved(at)]);
    w.click(at, egui::PointerButton::Primary);
    let item = w
        .named("Rename Layer…", false)
        .expect("the menu shows Rename");
    // A mouse rests on the item before it presses it.
    w.frame(vec![egui::Event::PointerMoved(item)]);
    w.click(item, egui::PointerButton::Primary);
    assert_eq!(w.app.renaming.as_ref().map(|r| r.0), Some(id), "opened");
    w.the_field_stays_and_renames(id, "Layer menu");
}

/// F2 keeps working the same way.
#[test]
fn f2_opens_a_field_that_stays() {
    let mut w = Win::new();
    let id = w.app.selected.expect("a selected layer");
    w.frame(vec![egui::Event::Key {
        key: egui::Key::F2,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    assert_eq!(w.app.renaming.as_ref().map(|r| r.0), Some(id), "opened");
    w.the_field_stays_and_renames(id, "F2");
}
