//! The Shape Builder tool: with two or more shapes selected, the pieces their outlines make are
//! shown; drag across pieces to merge them into one shape, Alt-drag to delete pieces. The work
//! itself is `Ui::run_shape_builder` (pathfinderui.rs).

use egui::{Color32, Pos2, Stroke};
use nvp_core::LayerId;
use nvp_vector as sv;

use crate::app::Ui;
use crate::canvas::Xf;
use crate::pathfinderui::Stack;
use crate::persona::Tool;

/// What the tool remembers between frames.
#[derive(Default)]
pub struct BuilderState {
    /// The shapes and document revision `stack` was made for.
    key: Option<(Vec<LayerId>, u64)>,
    stack: Option<Stack>,
    /// Why there is no stack (shown on the canvas).
    problem: Option<String>,
    hover: Option<usize>,
    /// The drag in progress: delete mode and the regions it has crossed.
    pub(crate) gesture: Option<(bool, Vec<usize>)>,
}

/// Brings the cached regions up to date with the selection and the document.
fn refresh(app: &mut Ui) {
    let ids: Vec<LayerId> = app
        .selection()
        .into_iter()
        .filter(|&id| app.doc.vector(id).is_some())
        .collect();
    let key = (ids.clone(), app.doc.revision());
    if app.builder.key.as_ref() == Some(&key) {
        return;
    }
    app.builder.key = Some(key);
    app.builder.hover = None;
    app.builder.gesture = None;
    app.builder.problem = None;
    app.builder.stack = None;
    if ids.len() < 2 {
        app.builder.problem = Some("Select two or more shapes".into());
        return;
    }
    let plain = ids
        .first()
        .and_then(|&id| app.doc.layer(id))
        .is_some_and(|l| {
            l.parent
                .is_none_or(|p| app.doc.effective_transform(p).is_identity())
        });
    if !plain {
        app.builder.problem = Some("The shapes are inside a moved group".into());
        return;
    }
    match app.shape_regions_of(&ids) {
        Ok(stack) => app.builder.stack = Some(stack),
        Err(e) => app.builder.problem = Some(e),
    }
}

pub fn input(response: &egui::Response, ui: &egui::Ui, app: &mut Ui, xf: Xf) {
    if ui.input(|i| i.key_pressed(egui::Key::Escape)) && app.builder.gesture.is_none() {
        app.tool = Tool::Move;
        return;
    }
    refresh(app);
    let Some(stack) = &app.builder.stack else {
        return;
    };
    let pointer = ui.input(|i| i.pointer.hover_pos());
    let under = pointer
        .filter(|_| response.hovered() || app.builder.gesture.is_some())
        .and_then(|p| sv::region_at(&stack.regions, xf.to_doc(p)));
    app.builder.hover = under;
    let (pressed, down, released, alt) = ui.input(|i| {
        (
            i.pointer.primary_pressed(),
            i.pointer.primary_down(),
            i.pointer.primary_released(),
            i.modifiers.alt,
        )
    });
    if pressed && response.hovered() {
        app.builder.gesture = Some((alt, Vec::new()));
    }
    if let Some((_, regions)) = &mut app.builder.gesture {
        if down
            && let Some(r) = under
            && !regions.contains(&r)
        {
            regions.push(r);
        }
        if released {
            if let Some(r) = under
                && !regions.contains(&r)
            {
                regions.push(r);
            }
            let (delete, regions) = app.builder.gesture.take().unwrap_or_default();
            if !regions.is_empty() {
                let ids = stack.ids.clone();
                let result = if delete {
                    app.run_shape_builder(&ids, &[], &regions)
                } else {
                    app.run_shape_builder(&ids, &regions, &[])
                };
                if let Err(e) = result {
                    app.message = Some(format!("Shape Builder: {e}"));
                }
            }
        }
        ui.ctx().request_repaint();
    }
}

/// Fills a region with horizontal lines (works for any outline and for holes).
fn hatch(painter: &egui::Painter, region: &sv::Region, xf: Xf, colour: Color32) {
    let data = region.as_shape();
    let flat = sv::flatten(&data);
    let Some(b) = sv::bounds(&data) else { return };
    let step = (3.0 / xf.zoom.max(1e-3)).max(0.05);
    let mut y = b.y0 + step / 2.0;
    let mut guard = 0;
    while y < b.y1 && guard < 4000 {
        guard += 1;
        let mut xs: Vec<f32> = Vec::new();
        for (_, pts) in &flat {
            let n = pts.len();
            for i in 0..n {
                let (p, q) = (pts[i], pts[(i + 1) % n]);
                if (p.1 <= y) != (q.1 <= y) {
                    xs.push(p.0 + (y - p.1) / (q.1 - p.1) * (q.0 - p.0));
                }
            }
        }
        xs.sort_by(f32::total_cmp);
        for pair in xs.chunks(2).filter(|p| p.len() == 2) {
            painter.line_segment(
                [xf.to_screen(pair[0], y), xf.to_screen(pair[1], y)],
                Stroke::new(3.0, colour),
            );
        }
        y += step;
    }
}

pub fn draw(painter: &egui::Painter, app: &Ui, xf: Xf) {
    if app.tool != Tool::ShapeBuilder {
        return;
    }
    let Some(stack) = &app.builder.stack else {
        if let Some(p) = &app.builder.problem {
            painter.text(
                painter.clip_rect().left_top() + egui::vec2(14.0, 14.0),
                egui::Align2::LEFT_TOP,
                format!("Shape Builder: {p}"),
                egui::FontId::proportional(13.0),
                crate::theme::tokens().text_dim,
            );
        }
        return;
    };
    for r in &stack.regions {
        for (_, pts) in sv::flatten(&r.as_shape()) {
            let line: Vec<Pos2> = pts.iter().map(|p| xf.to_screen(p.0, p.1)).collect();
            if line.len() > 1 {
                painter.add(egui::Shape::closed_line(
                    line,
                    Stroke::new(1.0, Color32::from_rgba_unmultiplied(0x4C, 0x9A, 0xFF, 200)),
                ));
            }
        }
    }
    if let Some((delete, regions)) = &app.builder.gesture {
        let colour = if *delete {
            Color32::from_rgba_unmultiplied(0xE0, 0x40, 0x40, 170)
        } else {
            Color32::from_rgba_unmultiplied(0x40, 0xC0, 0x60, 170)
        };
        for &i in regions {
            if let Some(r) = stack.regions.get(i) {
                hatch(painter, r, xf, colour);
            }
        }
    }
    if let Some(r) = app.builder.hover.and_then(|i| stack.regions.get(i)) {
        hatch(
            painter,
            r,
            xf,
            Color32::from_rgba_unmultiplied(0x4C, 0x9A, 0xFF, 110),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_core::vector::Paint;

    #[test]
    fn the_tool_finds_regions_for_the_selected_shapes_and_explains_when_it_cannot() {
        let mut ui = Ui::new();
        ui.tool = Tool::ShapeBuilder;
        refresh(&mut ui);
        assert!(ui.builder.stack.is_none());
        assert!(
            ui.builder
                .problem
                .as_deref()
                .unwrap_or("")
                .contains("two or more")
        );
        let mut ids = Vec::new();
        for x0 in [100.0, 150.0] {
            let mut data =
                ui.vector_style
                    .shape(vec![sv::rectangle(x0, x0, x0 + 100.0, x0 + 100.0)]);
            data.fill = Some(Paint::Solid([200, 0, 0, 255]));
            ui.add_shape_data("Box", data);
            ids.push(ui.selected.unwrap());
        }
        ui.select_layers(&ids, false);
        refresh(&mut ui);
        let stack = ui.builder.stack.as_ref().expect("regions");
        assert_eq!(stack.regions.len(), 3);
        assert_eq!(
            sv::region_at(&stack.regions, (175.0, 175.0)).map(|i| stack.regions[i].members.len()),
            Some(2)
        );
    }
}
