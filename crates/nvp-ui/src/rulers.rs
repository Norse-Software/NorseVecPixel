//! Rulers, guides and the grid.
//!
//! Rulers run along the top and left of the canvas (they are only shown while the view is not
//! rotated). Drag out of a ruler to make a guide, drag a guide with the Move tool to move it,
//! and drag it back onto a ruler (or off the canvas) to delete it. The guides belong to the
//! document (`Document::guides`), every change is one undo step.

use crate::theme::FieldExt as _;
use egui::{Align2, Color32, FontId, Pos2, Rect, Stroke};
use nvp_core::{Guide, SetGuides};

use crate::app::Ui;
use crate::canvas::Xf;
use crate::theme::Named;

/// Thickness of a ruler.
pub const RULER: f32 = 18.0;
/// How close, in screen points, the pointer must be to grab a guide.
const GRAB: f32 = 4.0;
/// Lines further out than this are not drawn.
const BIG: f32 = 1.0e5;
const GUIDE: Color32 = Color32::from_rgb(0x2E, 0xC4, 0xFF);
const SNAPPED: Color32 = Color32::from_rgb(0xFF, 0x3C, 0xC8);

/// A guide being made or moved.
#[derive(Clone, Debug, PartialEq)]
pub struct GuideDrag {
    pub horizontal: bool,
    pub pos: f32,
    /// Which existing guide is being moved (`None`: a new one).
    pub index: Option<usize>,
    /// The pointer is over a ruler or off the canvas: letting go deletes (or cancels).
    pub over_ruler: bool,
}

/// Whether the rulers are drawn: they are switched on and the view is upright.
pub fn rulers_shown(app: &Ui) -> bool {
    app.settings.aids.rulers[app.persona.index()] && app.view.rotation.abs() < 1e-4
}

/// The distance between the numbered marks on a ruler: 1, 2 or 5 times a power of ten, the
/// smallest that leaves at least `min_px` screen points between marks.
pub fn nice_step(zoom: f32, min_px: f32) -> f32 {
    let zoom = zoom.max(1e-6);
    let mut step = 1.0f32;
    for _ in 0..12 {
        for m in [1.0, 2.0, 5.0] {
            if step * m * zoom >= min_px {
                return step * m;
            }
        }
        step *= 10.0;
    }
    step
}

/// The multiples of `step` between `lo` and `hi` (at most 400 of them).
pub fn ticks(lo: f32, hi: f32, step: f32) -> Vec<f32> {
    if !(step.is_finite() && step > 0.0 && lo.is_finite() && hi.is_finite() && hi >= lo) {
        return Vec::new();
    }
    let first = (lo / step).ceil() as i64;
    let last = (hi / step).floor() as i64;
    (first..=last).take(400).map(|i| i as f32 * step).collect()
}

fn strip_top(rect: Rect) -> Rect {
    Rect::from_min_max(
        Pos2::new(rect.min.x + RULER, rect.min.y),
        Pos2::new(rect.max.x, rect.min.y + RULER),
    )
}

fn strip_left(rect: Rect) -> Rect {
    Rect::from_min_max(
        Pos2::new(rect.min.x, rect.min.y + RULER),
        Pos2::new(rect.min.x + RULER, rect.max.y),
    )
}

impl Ui {
    /// Records a new list of guides as one undo step.
    pub fn set_guides(&mut self, label: &'static str, guides: Vec<Guide>) {
        if guides != self.doc.guides() {
            self.exec(SetGuides::new(label, guides));
        }
    }

    pub fn add_guide(&mut self, horizontal: bool, pos: f32) {
        let mut guides = self.doc.guides().to_vec();
        guides.push(Guide { horizontal, pos });
        self.set_guides("Add guide", guides);
    }

    pub fn clear_guides(&mut self) {
        self.set_guides("Clear guides", Vec::new());
    }

    /// Ends a guide drag: the guide is made, moved or deleted, depending on where it ended up.
    pub fn commit_guide_drag(&mut self) {
        let Some(d) = self.guide_drag.take() else {
            return;
        };
        let mut guides = self.doc.guides().to_vec();
        match d.index {
            None if !d.over_ruler => {
                guides.push(Guide {
                    horizontal: d.horizontal,
                    pos: d.pos,
                });
                self.set_guides("Add guide", guides);
            }
            Some(i) if i < guides.len() => {
                if d.over_ruler {
                    guides.remove(i);
                    self.set_guides("Delete guide", guides);
                } else {
                    guides[i].pos = d.pos;
                    self.set_guides("Move guide", guides);
                }
            }
            _ => {}
        }
    }
}

/// The guide under a screen position, if it is close enough to grab.
fn guide_at(app: &Ui, xf: Xf, p: Pos2) -> Option<usize> {
    let (x, y) = xf.to_doc(p);
    app.doc
        .guides()
        .iter()
        .enumerate()
        .filter_map(|(i, g)| {
            let d = if g.horizontal { y - g.pos } else { x - g.pos };
            let screen = d.abs() * xf.zoom;
            (screen <= GRAB).then_some((i, screen))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}

/// Pointer handling for making and moving guides. Returns `true` while a guide owns the pointer,
/// so the tools should leave it alone.
pub fn input(response: &egui::Response, ui: &egui::Ui, app: &mut Ui, xf: Xf, rect: Rect) -> bool {
    use egui::PointerButton::Primary;
    let pointer = ui.input(|i| i.pointer.interact_pos());
    let shown = rulers_shown(app);
    let aids = app.settings.aids.clone();

    if let Some(mut d) = app.guide_drag.clone() {
        if let Some(p) = pointer {
            let (x, y) = xf.to_doc(p);
            let raw = if d.horizontal { y } else { x };
            let alt = ui.input(|i| i.modifiers.alt);
            d.pos = if alt || !aids.snap.on {
                raw
            } else {
                let targets = app.snap_targets(&[]);
                let tol = crate::snap::TOLERANCE_PX / xf.zoom.max(1e-3);
                let snapped = if d.horizontal {
                    targets.snap_y(raw, tol)
                } else {
                    targets.snap_x(raw, tol)
                };
                snapped.unwrap_or(raw)
            };
            d.over_ruler = !rect.contains(p)
                || (shown
                    && if d.horizontal {
                        p.y < rect.min.y + RULER
                    } else {
                        p.x < rect.min.x + RULER
                    });
        }
        ui.ctx().set_cursor_icon(if d.horizontal {
            egui::CursorIcon::ResizeVertical
        } else {
            egui::CursorIcon::ResizeHorizontal
        });
        app.guide_drag = Some(d);
        if !ui.input(|i| i.pointer.primary_down()) {
            app.commit_guide_drag();
        }
        ui.ctx().request_repaint();
        return true;
    }

    // A click on a ruler is not a click on the picture under it.
    if shown
        && response.clicked_by(Primary)
        && let Some(p) = ui.input(|i| i.pointer.press_origin().or(i.pointer.interact_pos()))
        && (strip_top(rect).contains(p) || strip_left(rect).contains(p))
    {
        return true;
    }
    if aids.guides_locked || !response.drag_started_by(Primary) {
        // Show that a guide can be grabbed.
        if app.tool == crate::persona::Tool::Move
            && aids.guides
            && !aids.guides_locked
            && let Some(p) = ui.input(|i| i.pointer.hover_pos())
            && rect.contains(p)
            && let Some(i) = guide_at(app, xf, p)
        {
            ui.ctx().set_cursor_icon(if app.doc.guides()[i].horizontal {
                egui::CursorIcon::ResizeVertical
            } else {
                egui::CursorIcon::ResizeHorizontal
            });
        }
        return false;
    }
    let Some(press) = ui.input(|i| i.pointer.press_origin()) else {
        return false;
    };
    let (x, y) = xf.to_doc(press);
    if shown && strip_top(rect).contains(press) {
        app.guide_drag = Some(GuideDrag {
            horizontal: true,
            pos: y,
            index: None,
            over_ruler: true,
        });
        return true;
    }
    if shown && strip_left(rect).contains(press) {
        app.guide_drag = Some(GuideDrag {
            horizontal: false,
            pos: x,
            index: None,
            over_ruler: true,
        });
        return true;
    }
    if app.tool == crate::persona::Tool::Move
        && aids.guides
        && let Some(i) = guide_at(app, xf, press)
    {
        let g = app.doc.guides()[i];
        app.guide_drag = Some(GuideDrag {
            horizontal: g.horizontal,
            pos: g.pos,
            index: Some(i),
            over_ruler: false,
        });
        return true;
    }
    false
}

fn line(painter: &egui::Painter, xf: Xf, horizontal: bool, pos: f32, stroke: Stroke) {
    let (a, b) = if horizontal {
        (xf.to_screen(-BIG, pos), xf.to_screen(BIG, pos))
    } else {
        (xf.to_screen(pos, -BIG), xf.to_screen(pos, BIG))
    };
    painter.line_segment([a, b], stroke);
}

/// The grid, over the page only.
pub fn draw_grid(painter: &egui::Painter, app: &Ui, xf: Xf) {
    let aids = &app.settings.aids;
    if !aids.grid {
        return;
    }
    let (w, h) = (xf.doc_size.0, xf.doc_size.1);
    let major = aids.grid_size as f32;
    let minor = major / aids.grid_subdiv.max(1) as f32;
    let count = |step: f32| (w / step) as usize + (h / step) as usize;
    let draw = |step: f32, stroke: Stroke| {
        if step * xf.zoom < 4.0 || count(step) > 3000 {
            return;
        }
        for x in ticks(0.0, w, step) {
            painter.line_segment([xf.to_screen(x, 0.0), xf.to_screen(x, h)], stroke);
        }
        for y in ticks(0.0, h, step) {
            painter.line_segment([xf.to_screen(0.0, y), xf.to_screen(w, y)], stroke);
        }
    };
    if aids.grid_subdiv > 1 {
        draw(
            minor,
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(128, 128, 128, 50)),
        );
    }
    draw(
        major,
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(128, 128, 128, 120)),
    );
}

/// The baseline grids of the text frames that have one (View > Show Baseline Grid).
pub fn draw_baseline_grids(painter: &egui::Painter, app: &Ui, xf: Xf) {
    if !app.settings.aids.baseline_grid {
        return;
    }
    let stroke = Stroke::new(1.0, Color32::from_rgba_unmultiplied(70, 150, 230, 130));
    for id in app.doc.walk() {
        if !app.doc.layer(id).is_some_and(|l| l.visible) {
            continue;
        }
        let Some((frame, data)) = app.doc.text_part(id) else {
            continue;
        };
        let Some(grid) = frame.baseline_grid.filter(|_| !frame.auto_size) else {
            continue;
        };
        let pad = nvp_text::padding(&data) as f32;
        let t = app.doc.effective_transform(id);
        let [il, it, ir, ib] = frame.insets;
        let (x0, x1) = (pad + il, pad + frame.width - ir);
        let bottom = frame.height - ib - it;
        let mut y = grid.first;
        let mut n = 0;
        while y <= bottom && n < 600 {
            let a = t.apply((x0, pad + it + y));
            let b = t.apply((x1, pad + it + y));
            painter.line_segment([xf.to_screen(a.0, a.1), xf.to_screen(b.0, b.1)], stroke);
            y += grid.step;
            n += 1;
        }
    }
}

/// The grid between single pixels, over the selected pixel layer (and inside the page).
pub fn draw_pixel_grid(painter: &egui::Painter, app: &Ui, xf: Xf, ppp: f32) {
    if !app.settings.aids.pixel_grid.shows_at(xf.zoom * ppp) {
        return;
    }
    let Some(id) = app.selected else { return };
    let plain = app
        .doc
        .layer(id)
        .is_some_and(|l| l.kind == nvp_core::LayerKind::Pixel)
        && app.doc.text(id).is_none()
        && app.doc.table(id).is_none()
        && app.doc.imageframe(id).is_none()
        && app.doc.vector(id).is_none();
    if !plain {
        return;
    }
    let Some(b) = app.doc.canvas_bounds(id) else {
        return;
    };
    let clip = painter.clip_rect();
    // The part of the layer that is on the page and on screen, in canvas pixels.
    let seen = [
        clip.left_top(),
        clip.right_top(),
        clip.right_bottom(),
        clip.left_bottom(),
    ]
    .map(|p| xf.to_doc(p));
    let lo = |f: fn(&(f32, f32)) -> f32| seen.iter().map(f).fold(f32::MAX, f32::min);
    let hi = |f: fn(&(f32, f32)) -> f32| seen.iter().map(f).fold(f32::MIN, f32::max);
    let x0 = b.x0.max(0.0).max(lo(|p| p.0)).floor();
    let y0 = b.y0.max(0.0).max(lo(|p| p.1)).floor();
    let x1 = b.x1.min(xf.doc_size.0).min(hi(|p| p.0)).ceil();
    let y1 = b.y1.min(xf.doc_size.1).min(hi(|p| p.1)).ceil();
    if !(x1 > x0 && y1 > y0) || (x1 - x0) + (y1 - y0) > 4000.0 {
        return;
    }
    let stroke = Stroke::new(1.0, Color32::from_rgba_unmultiplied(128, 128, 128, 90));
    let mut x = x0;
    while x <= x1 {
        painter.line_segment([xf.to_screen(x, y0), xf.to_screen(x, y1)], stroke);
        x += 1.0;
    }
    let mut y = y0;
    while y <= y1 {
        painter.line_segment([xf.to_screen(x0, y), xf.to_screen(x1, y)], stroke);
        y += 1.0;
    }
}

/// The guides, the one being dragged, and the lines a drag has snapped to.
pub fn draw_guides(painter: &egui::Painter, ui: &egui::Ui, app: &Ui, xf: Xf) {
    let moving = app.guide_drag.as_ref().and_then(|d| d.index);
    if app.settings.aids.guides {
        for (i, g) in app.doc.guides().iter().enumerate() {
            if Some(i) != moving {
                line(painter, xf, g.horizontal, g.pos, Stroke::new(1.0, GUIDE));
            }
        }
    }
    if let Some(d) = &app.guide_drag {
        let colour = if d.over_ruler {
            Color32::from_rgb(0xFF, 0x60, 0x60)
        } else {
            GUIDE
        };
        line(painter, xf, d.horizontal, d.pos, Stroke::new(1.5, colour));
        if let Some(p) = ui.input(|i| i.pointer.hover_pos()) {
            painter.text(
                p + egui::vec2(14.0, 14.0),
                Align2::LEFT_TOP,
                if d.over_ruler {
                    "release to remove".to_string()
                } else {
                    format!("{} {:.1}", if d.horizontal { "y" } else { "x" }, d.pos)
                },
                FontId::monospace(11.0),
                crate::theme::tokens().text,
            );
        }
    }
    for &x in &app.snap_hits.xs {
        line(painter, xf, false, x, Stroke::new(1.0, SNAPPED));
    }
    for &y in &app.snap_hits.ys {
        line(painter, xf, true, y, Stroke::new(1.0, SNAPPED));
    }
    for m in &app.snap_hits.gaps {
        draw_measure(painter, xf, m);
    }
}

/// The length of a gap as shown on a measure line: whole pixels without decimals.
pub fn measure_label(length: f32) -> String {
    if (length - length.round()).abs() < 0.05 {
        format!("{:.0}", length.round())
    } else {
        format!("{length:.1}")
    }
}

/// One equal gap: a line across the gap with a short tick at each end and its length in
/// canvas pixels in a small label, in the snap line colour.
fn draw_measure(painter: &egui::Painter, xf: Xf, m: &crate::snap::Measure) {
    let point = |v: f32| {
        if m.along_x {
            xf.to_screen(v, m.at)
        } else {
            xf.to_screen(m.at, v)
        }
    };
    // Lines one pixel wide sit on pixel centres so they stay crisp (in an upright view).
    use egui::emath::GuiRounding as _;
    let ppp = painter.pixels_per_point();
    let (a, b) = (
        point(m.from).round_to_pixel_center(ppp),
        point(m.to).round_to_pixel_center(ppp),
    );
    let along = b - a;
    if !(along.x.is_finite() && along.y.is_finite()) || along.length() < 1.0 {
        return;
    }
    let stroke = Stroke::new(1.0, SNAPPED);
    let across = egui::vec2(-along.y, along.x).normalized() * 4.0;
    painter.line_segment([a, b], stroke);
    for end in [a, b] {
        painter.line_segment([end - across, end + across], stroke);
    }
    // The label: the length on the snap colour, edged with the panel colour of the look so
    // it stands apart from the artwork.
    let ink = crate::theme::text_on(SNAPPED);
    let galley = painter.layout_no_wrap(measure_label(m.length()), FontId::proportional(11.0), ink);
    let size = galley.size() + egui::vec2(8.0, 2.0);
    let centre = a + along / 2.0 + across.normalized() * (size.y / 2.0 + 3.0);
    let rect = Rect::from_center_size(centre, size).round_to_pixels(ppp);
    painter.rect(
        rect,
        3.0,
        SNAPPED,
        Stroke::new(1.0, crate::theme::tokens().panel),
        egui::StrokeKind::Outside,
    );
    painter.galley(rect.min + egui::vec2(4.0, 1.0), galley, ink);
}

/// The two rulers, with a mark for the pointer.
pub fn draw_rulers(painter: &egui::Painter, ui: &egui::Ui, app: &Ui, xf: Xf, rect: Rect) {
    if !rulers_shown(app) {
        return;
    }
    let (bg, corner, ink) = crate::theme::ruler_colours();
    let font = FontId::monospace(9.0);
    let top = strip_top(rect);
    let left = strip_left(rect);
    painter.rect_filled(top, 0.0, bg);
    painter.rect_filled(left, 0.0, bg);
    painter.rect_filled(
        Rect::from_min_size(rect.min, egui::vec2(RULER, RULER)),
        0.0,
        corner,
    );
    let step = nice_step(xf.zoom, 60.0);
    let minor = step
        / if (step.log10().fract() - std::f32::consts::LOG10_2).abs() < 0.01 {
            4.0
        } else {
            5.0
        };

    // Horizontal ruler: x runs along it (the view is upright, so screen x is canvas x).
    let (x_lo, _) = xf.to_doc(Pos2::new(top.min.x, top.max.y));
    let (x_hi, _) = xf.to_doc(Pos2::new(top.max.x, top.max.y));
    for (step, long) in [(minor, false), (step, true)] {
        if step * xf.zoom < 4.0 {
            continue;
        }
        for x in ticks(x_lo, x_hi, step) {
            let sx = xf.to_screen(x, 0.0).x;
            let len = if long { RULER } else { RULER * 0.35 };
            painter.line_segment(
                [Pos2::new(sx, top.max.y - len), Pos2::new(sx, top.max.y)],
                Stroke::new(1.0, ink),
            );
            if long {
                painter.text(
                    Pos2::new(sx + 2.0, top.min.y + 1.0),
                    Align2::LEFT_TOP,
                    format!("{x:.0}"),
                    font.clone(),
                    ink,
                );
            }
        }
    }
    // Vertical ruler.
    let (_, y_lo) = xf.to_doc(Pos2::new(left.max.x, left.min.y));
    let (_, y_hi) = xf.to_doc(Pos2::new(left.max.x, left.max.y));
    for (step, long) in [(minor, false), (step, true)] {
        if step * xf.zoom < 4.0 {
            continue;
        }
        for y in ticks(y_lo, y_hi, step) {
            let sy = xf.to_screen(0.0, y).y;
            let len = if long { RULER } else { RULER * 0.35 };
            painter.line_segment(
                [Pos2::new(left.max.x - len, sy), Pos2::new(left.max.x, sy)],
                Stroke::new(1.0, ink),
            );
            if long {
                // The numbers read upwards, turned a quarter, so they fit in the narrow ruler.
                let galley = painter.layout_no_wrap(format!("{y:.0}"), font.clone(), ink);
                painter.add(
                    egui::epaint::TextShape::new(
                        Pos2::new(left.min.x + 2.0, sy - 2.0),
                        galley,
                        ink,
                    )
                    .with_angle(-std::f32::consts::FRAC_PI_2),
                );
            }
        }
    }
    // Where the pointer is.
    if let Some(p) = ui.input(|i| i.pointer.hover_pos())
        && rect.contains(p)
    {
        let mark = Stroke::new(1.0, GUIDE);
        painter.line_segment([Pos2::new(p.x, top.min.y), Pos2::new(p.x, top.max.y)], mark);
        painter.line_segment(
            [Pos2::new(left.min.x, p.y), Pos2::new(left.max.x, p.y)],
            mark,
        );
    }
}

/// The "Add Guide" window.
pub fn guide_dialog(ctx: &egui::Context, app: &mut Ui) {
    let Some((mut horizontal, mut pos)) = app.guide_dialog else {
        return;
    };
    let mut close = false;
    let mut add = false;
    crate::dialogshell::window(ctx, "Add Guide", "Add Guide").show(ctx, |ui| {
        close |= crate::dialogshell::title_row(ui, "Add Guide", None, true);
        ui.horizontal(|ui| {
            ui.radio_value(&mut horizontal, true, "Horizontal");
            ui.radio_value(&mut horizontal, false, "Vertical");
        });
        ui.horizontal(|ui| {
            ui.label(if horizontal { "y" } else { "x" });
            ui.add_field(egui::DragValue::new(&mut pos).speed(1.0).suffix(" px"))
                .named(if horizontal {
                    "Guide y position"
                } else {
                    "Guide x position"
                });
        });
        crate::dialogshell::footer(
            ui,
            |_| {},
            |ui| {
                add = ui.add(crate::dialogshell::primary_button("Add")).clicked();
                close |= ui
                    .add(crate::dialogshell::secondary_button("Close"))
                    .clicked();
            },
        );
    });
    if add {
        app.add_guide(horizontal, pos);
    }
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        close = true;
    }
    app.guide_dialog = if close { None } else { Some((horizontal, pos)) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rulers::GuideDrag;

    #[test]
    fn ruler_marks_are_one_two_or_five_times_a_power_of_ten_and_never_too_close() {
        assert_eq!(nice_step(1.0, 60.0), 100.0);
        assert_eq!(nice_step(0.5, 60.0), 200.0);
        assert_eq!(nice_step(8.0, 60.0), 10.0);
        assert_eq!(nice_step(64.0, 60.0), 1.0);
        assert_eq!(nice_step(0.02, 60.0), 5000.0);
        for zoom in [0.02f32, 0.07, 0.3, 1.0, 2.5, 7.0, 33.0, 64.0] {
            let s = nice_step(zoom, 60.0);
            assert!(s * zoom >= 60.0, "zoom {zoom}: step {s}");
            assert!([1.0, 2.0, 5.0].iter().any(|m| {
                let p = (s / m).log10();
                (p - p.round()).abs() < 1e-4
            }));
        }
        // Absurd zooms stay finite.
        assert!(nice_step(0.0, 60.0).is_finite());
        assert!(nice_step(f32::NAN, 60.0).is_finite());
    }

    #[test]
    fn ticks_are_the_multiples_inside_the_range() {
        assert_eq!(ticks(0.0, 100.0, 25.0), vec![0.0, 25.0, 50.0, 75.0, 100.0]);
        assert_eq!(ticks(-30.0, 30.0, 20.0), vec![-20.0, 0.0, 20.0]);
        assert!(ticks(5.0, 4.0, 1.0).is_empty());
        assert!(ticks(0.0, 10.0, 0.0).is_empty());
        assert!(ticks(f32::NAN, 10.0, 1.0).is_empty());
        assert_eq!(
            ticks(0.0, 1.0e9, 1.0).len(),
            400,
            "a huge range cannot run away"
        );
    }

    #[test]
    fn guides_are_added_moved_and_deleted_in_single_undo_steps() {
        let mut ui = Ui::new();
        let steps = ui.history.labels().count();
        // A new guide dragged to a place on the canvas.
        ui.guide_drag = Some(GuideDrag {
            horizontal: false,
            pos: 120.0,
            index: None,
            over_ruler: false,
        });
        ui.commit_guide_drag();
        assert_eq!(ui.doc.guides(), &[Guide::vertical(120.0)]);
        assert_eq!(ui.history.labels().count(), steps + 1);
        assert!(ui.guide_drag.is_none());
        // Letting go while still over the ruler makes nothing.
        ui.guide_drag = Some(GuideDrag {
            horizontal: true,
            pos: 5.0,
            index: None,
            over_ruler: true,
        });
        ui.commit_guide_drag();
        assert_eq!(ui.doc.guides().len(), 1);
        assert_eq!(ui.history.labels().count(), steps + 1);
        // Moving the guide.
        ui.add_guide(true, 40.0);
        ui.guide_drag = Some(GuideDrag {
            horizontal: false,
            pos: 150.0,
            index: Some(0),
            over_ruler: false,
        });
        ui.commit_guide_drag();
        assert_eq!(
            ui.doc.guides(),
            &[Guide::vertical(150.0), Guide::horizontal(40.0)]
        );
        // Dragging it back onto the ruler deletes it.
        ui.guide_drag = Some(GuideDrag {
            horizontal: false,
            pos: 150.0,
            index: Some(0),
            over_ruler: true,
        });
        ui.commit_guide_drag();
        assert_eq!(ui.doc.guides(), &[Guide::horizontal(40.0)]);
        // A move to the same place records nothing; a stale index is ignored.
        let steps = ui.history.labels().count();
        ui.guide_drag = Some(GuideDrag {
            horizontal: true,
            pos: 40.0,
            index: Some(0),
            over_ruler: false,
        });
        ui.commit_guide_drag();
        ui.guide_drag = Some(GuideDrag {
            horizontal: true,
            pos: 1.0,
            index: Some(9),
            over_ruler: false,
        });
        ui.commit_guide_drag();
        assert_eq!(ui.history.labels().count(), steps);
        // Clearing is one step and undo brings them all back.
        ui.add_guide(false, 7.0);
        ui.clear_guides();
        assert!(ui.doc.guides().is_empty());
        ui.undo();
        assert_eq!(ui.doc.guides().len(), 2);
        ui.undo();
        ui.undo();
        ui.undo();
        ui.undo();
        ui.undo();
        assert!(ui.doc.guides().is_empty(), "everything undone");
    }

    #[test]
    fn rulers_are_hidden_when_the_view_is_rotated_or_switched_off() {
        let mut ui = Ui::new();
        ui.persona = crate::persona::Persona::Vector;
        assert!(rulers_shown(&ui));
        ui.view.rotation = 0.3;
        assert!(!rulers_shown(&ui));
        ui.view.rotation = 0.0;
        ui.settings.aids.rulers = [false; 4];
        assert!(!rulers_shown(&ui));
        // The switch is per persona: Pixel has none by default, Vector has them.
        ui.settings.aids.rulers = [true, false, true, false];
        ui.persona = crate::persona::Persona::Pixel;
        assert!(!rulers_shown(&ui));
        ui.persona = crate::persona::Persona::Vector;
        assert!(rulers_shown(&ui));
        ui.persona = crate::persona::Persona::Layout;
        assert!(rulers_shown(&ui));
    }

    #[test]
    fn grid_and_rulers_and_guides_draw_a_frame_without_trouble() {
        let mut ui = Ui::new();
        ui.settings.aids.grid = true;
        ui.add_guide(true, 100.0);
        ui.add_guide(false, 200.0);
        ui.guide_drag = Some(GuideDrag {
            horizontal: true,
            pos: 50.0,
            index: None,
            over_ruler: false,
        });
        ui.snap_hits.xs.push(10.0);
        // Equal-gap measures, also a degenerate and a hostile one.
        for (from, to, at) in [(20.0, 60.0, 30.0), (5.0, 5.0, 5.0), (f32::NAN, 1e30, 0.0)] {
            ui.snap_hits.gaps.push(crate::snap::Measure {
                along_x: from < 10.0,
                from,
                to,
                at,
            });
        }
        let ctx = egui::Context::default();
        let rect = Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0));
        let mut raw = egui::RawInput {
            screen_rect: Some(rect),
            ..Default::default()
        };
        raw.events
            .push(egui::Event::PointerMoved(Pos2::new(300.0, 200.0)));
        let (w, h) = ui.doc.canvas_size();
        let mut counts = Vec::new();
        for zoom in [0.02f32, 1.0, 64.0] {
            let xf = Xf {
                center: rect.center(),
                zoom,
                rotation: 0.0,
                doc_size: (w as f32, h as f32),
            };
            let mut out = ctx.run_ui(raw.clone(), |ui_| {
                let painter = ui_.painter().clone();
                draw_grid(&painter, &ui, xf);
                draw_guides(&painter, ui_, &ui, xf);
                draw_rulers(&painter, ui_, &ui, xf, rect);
            });
            out.textures_delta.clear();
            counts.push(out.shapes.len());
            raw.events.clear();
        }
        assert!(counts.iter().all(|&c| c > 0), "{counts:?}");
        // The grid is skipped when it would be a dense blur or a huge number of lines.
        ui.settings.aids.grid_size = 2;
        ui.settings.aids.grid_subdiv = 20;
        let xf = Xf {
            center: rect.center(),
            zoom: 0.02,
            rotation: 0.0,
            doc_size: (w as f32, h as f32),
        };
        let mut out = ctx.run_ui(raw.clone(), |ui_| {
            let painter = ui_.painter().clone();
            draw_grid(&painter, &ui, xf);
        });
        out.textures_delta.clear();
    }
}
