//! Viewing aids for vector work: Outline mode, Pixel Preview and isolation mode.
//!
//! None of them is saved or undoable; they only change what the canvas shows and what a click can
//! pick. Outline mode and isolation make a DISPLAY copy of the document (`display_document`):
//! the program composes that copy instead of the real one, so the renderers need no special case
//! (the copy shares the pixel tiles of the real document, only the shapes' pictures differ).
//! Pixel Preview switches the sharp detail render off, so shapes and text show as the pixels they
//! export to.

use nvp_core::{Document, LayerId, LayerKind, StrokeAlign, StrokeStyle, VectorData};

use crate::app::Ui;

/// The colour of the hairlines in outline mode.
pub const OUTLINE_COLOUR: [u8; 4] = [0, 110, 255, 255];
/// How much of its opacity a layer outside the isolated group keeps.
pub const DIM: f32 = 0.25;

/// A shape as a hairline of its paths: no fill, no extras, one even line `width` wide.
pub fn outline_look(v: &VectorData, width: f32) -> VectorData {
    let mut stroke = StrokeStyle::solid(OUTLINE_COLOUR, width);
    stroke.opts.align = StrokeAlign::Centre;
    VectorData {
        paths: v.paths.clone(),
        fill: None,
        stroke: Some(stroke),
        fill_rule: v.fill_rule,
        origin: v.origin,
        extras: Vec::new(),
        global_fill: None,
        global_stroke: None,
        overprint: false,
        repeater: None,
    }
}

/// Rounds a point to whole pixels.
pub fn round_point(p: (f32, f32)) -> (f32, f32) {
    (p.0.round(), p.1.round())
}

impl Ui {
    pub fn outline_view(&self) -> bool {
        self.outline_mode
    }

    pub fn set_outline_view(&mut self, on: bool) {
        self.outline_mode = on;
    }

    pub fn pixel_preview(&self) -> bool {
        self.pixel_preview
    }

    pub fn set_pixel_preview(&mut self, on: bool) {
        self.pixel_preview = on;
    }

    /// The group being isolated, when it still exists.
    pub fn isolated(&self) -> Option<LayerId> {
        self.isolated_group.filter(|&g| {
            self.doc
                .layer(g)
                .is_some_and(|l| l.kind == LayerKind::Group)
        })
    }

    pub fn enter_isolation(&mut self, group: LayerId) {
        if self
            .doc
            .layer(group)
            .is_some_and(|l| l.kind == LayerKind::Group)
        {
            self.isolated_group = Some(group);
            self.select_only(group);
        }
    }

    pub fn exit_isolation(&mut self) {
        self.isolated_group = None;
    }

    /// Whether a click may pick layer `id`: always, except in isolation mode, where only the
    /// isolated group and what it holds can be picked.
    pub fn pickable(&self, id: LayerId) -> bool {
        match self.isolated() {
            None => true,
            Some(g) => within(&self.doc, id, g),
        }
    }

    /// Whether the display differs from the document (outline mode, isolation or the Select and
    /// Mask preview).
    pub fn display_differs(&self) -> bool {
        self.outline_mode
            || self.isolated().is_some()
            || self.sel_mask_shows()
            || self.arrange_shows()
            || self.onion_shows()
    }

    /// Part of the display copy's key: changes whenever a preview shows something else.
    pub fn display_gen(&self) -> u64 {
        (self.sel_mask_gen() << 32)
            ^ self.arrange_gen()
            ^ if self.onion_shows() {
                self.anim.onion.signature().rotate_left(17)
                    ^ self.anim.time.0 as u64
                    ^ self.selected.map_or(0, |s| u64::from(s.0) << 40)
            } else {
                0
            }
    }

    /// The document as it is shown, or `None` when that is the document itself.
    pub fn display_document(&self) -> Option<Document> {
        if !self.display_differs() {
            return None;
        }
        let mut d = self.doc.clone();
        if self.outline_mode {
            for id in self.doc.walk() {
                let Some(v) = self.doc.vector(id) else {
                    continue;
                };
                let hairline = outline_look(v, 1.0);
                if let Ok((data, img, t)) = self.prepare_shape(id, &hairline) {
                    let _ = d.replace_pixels(id, img);
                    let _ = d.replace_vector(id, Some(data));
                    if let Some(l) = d.layer_mut(id) {
                        l.transform = t;
                    }
                }
            }
        }
        if let Some(g) = self.isolated() {
            dim_outside(&mut d, g);
        }
        self.sel_mask_overlay(&mut d);
        self.arrange_overlay(&mut d);
        self.onion_overlay(&mut d);
        Some(d)
    }
}

/// `id` is `group` or lies inside it.
fn within(doc: &Document, id: LayerId, group: LayerId) -> bool {
    let mut cur = Some(id);
    while let Some(c) = cur {
        if c == group {
            return true;
        }
        cur = doc.layer(c).and_then(|l| l.parent);
    }
    false
}

/// Fades every layer that is neither the group, inside it, nor one of its ancestors. Only the top
/// of each faded subtree is touched: its children follow through the opacity of their parent.
fn dim_outside(d: &mut Document, group: LayerId) {
    let mut ancestors = Vec::new();
    let mut cur = d.layer(group).and_then(|l| l.parent);
    while let Some(p) = cur {
        ancestors.push(p);
        cur = d.layer(p).and_then(|l| l.parent);
    }
    for id in d.walk() {
        if id == group || ancestors.contains(&id) || within(d, id, group) {
            continue;
        }
        let parent = d.layer(id).and_then(|l| l.parent);
        let top = parent.is_none_or(|p| ancestors.contains(&p));
        if top && let Some(l) = d.layer_mut(id) {
            l.opacity *= DIM;
        }
    }
}

/// The names from the top down to `group`, like "Poster > Icons > Arrow".
pub fn breadcrumb(doc: &Document, group: LayerId) -> String {
    let mut names = Vec::new();
    let mut cur = Some(group);
    while let Some(c) = cur {
        let Some(l) = doc.layer(c) else { break };
        names.push(l.name.clone());
        cur = l.parent;
    }
    names.reverse();
    names.join(" > ")
}

/// Esc leaves isolation mode, but only when no tool is in the middle of something (a stroke, a
/// drag, an open text, a crop box, a pen path ...): then Esc belongs to the tool and isolation
/// stays. When Esc does leave isolation it is CONSUMED, so the tool's own Esc handling never
/// sees it and the tool is not reset. Runs from `shortcuts`, before the canvas.
pub fn isolation_escape(ctx: &egui::Context, app: &mut Ui) {
    if app.isolated().is_none() || app.tool_busy() || ctx.text_edit_focused() {
        return;
    }
    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        app.exit_isolation();
    }
}

impl Ui {
    /// Whether a tool operation is in progress, so Esc is that tool's (cancel) and not the
    /// program's.
    pub fn tool_busy(&self) -> bool {
        self.text_session.is_some()
            || self.stroke.is_some()
            || self.pen.is_some()
            || self.move_drag.is_some()
            || self.crop.is_some()
            || self.crop_drag.is_some()
            || self.sel_move.is_some()
            || self.sel_xf.is_some()
            || self.free_xf.is_some()
            || self.sel_mask.is_some()
            || self.quick_sel.busy()
            || self.slice_drag.is_some()
            || self.frame_drag.is_some()
            || self.image_drag.is_some()
            || self.table_drag.is_some()
            || self.guide_drag.is_some()
            || self.warp_drag.is_some()
            || self.liquify.is_some()
            || self.quick_mask.is_some()
            || self.node_dragging
            || self.node_band.is_some()
            || !self.vector_edit.is_empty()
            || self.builder.gesture.is_some()
    }
}

/// The bar that shows while a group is isolated (Esc leaves it: see `isolation_escape`).
pub fn isolation_bar(ctx: &egui::Context, app: &mut Ui) {
    use crate::theme::Named;
    let Some(g) = app.isolated() else {
        return;
    };
    let text = format!("Isolation mode: {}", breadcrumb(&app.doc, g));
    // Over the top left of the canvas; in the floating layout of its free part (below the
    // options card, beside the tool card).
    let area = egui::Area::new(egui::Id::new("isolation_bar"));
    let area = match app.canvas_free {
        Some(free) => area.fixed_pos(free.min + egui::vec2(28.0, 28.0)),
        None => area.anchor(egui::Align2::LEFT_TOP, egui::vec2(90.0, 96.0)),
    };
    area.order(egui::Order::Foreground).show(ctx, |ui| {
        egui::Frame::popup(ui.style()).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(text);
                if ui
                    .button("Exit")
                    .named("Exit isolation mode")
                    .on_hover_text("Show and pick all layers again (Esc)")
                    .clicked()
                {
                    app.exit_isolation();
                }
            });
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_core::{Node, SubPath};

    fn square() -> VectorData {
        VectorData {
            paths: vec![SubPath {
                nodes: vec![
                    Node::corner(0.0, 0.0),
                    Node::corner(20.0, 0.0),
                    Node::corner(20.0, 20.0),
                    Node::corner(0.0, 20.0),
                ],
                closed: true,
            }],
            fill: Some(nvp_core::Paint::Solid([255, 0, 0, 255])),
            stroke: Some(StrokeStyle::solid([0, 255, 0, 255], 6.0)),
            extras: vec![nvp_core::Extra::fill(nvp_core::Paint::Solid([
                0, 0, 255, 255,
            ]))],
            ..VectorData::default()
        }
    }

    #[test]
    fn an_outline_is_one_hairline_without_fill_or_extras() {
        let o = outline_look(&square(), 1.0);
        assert!(o.fill.is_none() && o.extras.is_empty());
        assert_eq!(o.stroke.as_ref().map(|s| s.width), Some(1.0));
        let r = nvp_vector::render(&o, None).expect("renders");
        // Inside the square nothing is drawn; on the edge something is.
        let alpha = |x: i32, y: i32| {
            let (px, py) = (x - r.origin.0, y - r.origin.1);
            r.rgba[((py as u32 * r.width + px as u32) * 4 + 3) as usize]
        };
        assert_eq!(alpha(10, 10), 0, "no fill");
        assert!(alpha(10, 0) > 0 || alpha(10, -1) > 0, "the edge is drawn");
    }

    #[test]
    fn points_round_to_whole_pixels() {
        assert_eq!(round_point((3.4, -2.6)), (3.0, -3.0));
        assert_eq!(round_point((0.5, 1.5)), (1.0, 2.0));
    }

    #[test]
    fn isolation_dims_what_is_outside_and_limits_picking() {
        let mut ui = crate::app::Ui::demo();
        let all = ui.doc.walk();
        let a = all[0];
        let g = ui
            .doc
            .add_layer(None, "G", LayerKind::Group)
            .expect("group");
        ui.doc.layer_mut(a).expect("layer").opacity = 1.0;
        assert!(ui.pickable(a));
        ui.enter_isolation(g);
        assert_eq!(ui.isolated(), Some(g));
        assert!(ui.pickable(g));
        assert!(
            !ui.pickable(a),
            "a layer outside the group cannot be picked"
        );
        let shown = ui.display_document().expect("a display copy");
        assert!((shown.layer(a).expect("layer").opacity - DIM).abs() < 1e-6);
        assert_eq!(shown.layer(g).expect("group").opacity, 1.0);
        assert_eq!(
            ui.doc.layer(a).expect("layer").opacity,
            1.0,
            "the document is untouched"
        );
        ui.exit_isolation();
        assert!(ui.pickable(a));
        assert!(ui.display_document().is_none());
    }

    #[test]
    fn a_deleted_group_ends_isolation() {
        let mut ui = crate::app::Ui::demo();
        let g = ui
            .doc
            .add_layer(None, "G", LayerKind::Group)
            .expect("group");
        ui.enter_isolation(g);
        let _ = ui.doc.remove_layer(g);
        assert_eq!(ui.isolated(), None);
    }

    #[test]
    fn esc_leaves_isolation_only_when_no_tool_is_busy_and_keeps_the_tool() {
        let ctx = egui::Context::default();
        let esc = || {
            vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }]
        };
        let pass = |ui: &mut crate::app::Ui| {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 700.0),
                )),
                events: esc(),
                ..Default::default()
            };
            let mut seen_by_tool = false;
            let mut out = ctx.run_ui(raw, |u| {
                let c = u.ctx().clone();
                isolation_escape(&c, ui);
                seen_by_tool = c.input(|i| i.key_pressed(egui::Key::Escape));
            });
            out.textures_delta.clear();
            seen_by_tool
        };
        let mut ui = crate::app::Ui::demo();
        let g = ui
            .doc
            .add_layer(None, "G", LayerKind::Group)
            .expect("group");
        ui.tool = crate::persona::Tool::Brush;
        ui.enter_isolation(g);
        // A crop box is a tool operation: Esc is the tool's, isolation stays.
        ui.crop = Some(crate::crop::CropBox {
            x0: 0,
            y0: 0,
            x1: 10,
            y1: 10,
        });
        assert!(pass(&mut ui), "the tool still sees Esc");
        assert_eq!(ui.isolated(), Some(g));
        ui.crop = None;
        // Nothing busy: Esc leaves isolation, the tool is untouched and never sees the key.
        let seen = pass(&mut ui);
        assert_eq!(ui.isolated(), None);
        assert!(!seen, "the key was consumed");
        assert_eq!(ui.tool, crate::persona::Tool::Brush);
    }
}
