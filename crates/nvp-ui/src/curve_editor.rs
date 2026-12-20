//! A tone-curve editor: a press on a point grabs it, a press anywhere else adds a point there
//! (up to `MAX_CURVE_POINTS`) and grabs it, so a click adds and a drag adds and moves. A point
//! is removed by a right-click or a double-click on it, by Delete or Backspace while the editor
//! has the keyboard (the point last touched, drawn highlighted), or by dragging it out of the
//! box. The two end points can be moved but never removed by dragging out.
//!
//! The press is read from the pointer itself, not from egui's click or drag: egui only reports
//! a drag after the pointer moved a few points, and a click only on release, so a plain click
//! used to add nothing and the curve seemed to take a single point.

use egui::{Color32, Pos2, Sense, Stroke, Vec2};
use nvp_core::adjust::{Curve, MAX_CURVE_POINTS, eval_curve};

/// What happened to the curve this frame.
#[derive(Clone, Copy, Default)]
pub struct CurveEdit {
    pub changed: bool,
    /// The user let go (or made a one-shot change): a good moment to record an undo step.
    pub finished: bool,
}

const PICK_RADIUS: f32 = 9.0;
/// Closest two points may get along the input axis.
const MIN_GAP: f32 = 0.004;
/// How far outside the box (in points) a dragged point must be let go to be removed.
const DROP_OUT: f32 = 24.0;

/// The least side of the curve box where there is room: smaller, points sit close together.
pub const MIN_SIDE: f32 = 120.0;
/// The least side in a low view (a docked 1280 x 720 window has no room for `MIN_SIDE` under a
/// masked adjustment layer): still wide enough to grab and drag a point apart from the next.
pub const LOW_SIDE: f32 = 96.0;
/// The largest side of the curve box.
pub const MAX_SIDE: f32 = 260.0;

/// The side of the square curve box: as wide as the panel allows (`MIN_SIDE`..`MAX_SIDE`), but
/// no taller than `room` (the height that is left in view for it), never below `LOW_SIDE`.
pub fn box_side(width: f32, room: f32) -> f32 {
    let wide = width.clamp(MIN_SIDE, MAX_SIDE);
    if room.is_finite() {
        wide.min(room.floor()).max(LOW_SIDE)
    } else {
        wide
    }
}

/// The editor's state between frames (egui temp data under the box's id).
#[derive(Clone, Copy, Default, Debug)]
struct Grab {
    /// The point being dragged, and the offset from the pointer to it (screen points).
    dragging: Option<(usize, Vec2)>,
    /// The point last pressed or added: drawn highlighted, removed by Delete.
    active: Option<usize>,
    /// The point was dragged out of the box: it goes when the button is let go.
    out: bool,
    /// The pointer moved the point (so the press was more than a click).
    moved: bool,
}

/// Where to put a new point at input `x` without crowding a neighbour: the index, or `None`.
fn insert_at(curve: &Curve, x: f32, max_points: usize) -> Option<usize> {
    if curve.len() >= max_points {
        return None;
    }
    let at = curve.iter().position(|c| c.0 > x).unwrap_or(curve.len());
    let lo_ok = at == 0 || x - curve[at - 1].0 >= MIN_GAP;
    let hi_ok = at == curve.len() || curve[at].0 - x >= MIN_GAP;
    (lo_ok && hi_ok).then_some(at)
}

/// Whether the editor with this box id has the keyboard (then Delete and Backspace remove its
/// point and must not reach the document; see `app::shortcuts`).
pub fn owns_delete(ctx: &egui::Context) -> bool {
    let id: Option<egui::Id> = ctx.data(|d| d.get_temp(egui::Id::new(FOCUS_KEY)));
    id.is_some_and(|id| ctx.memory(|m| m.has_focus(id)))
}

const FOCUS_KEY: &str = "curve_editor_focus";

/// Draws the editor in a square box of `side` points (see `box_side`), with `hint` as its
/// tooltip when given (where no hint line fits under the box).
pub fn curve_editor(
    ui: &mut egui::Ui,
    curve: &mut Curve,
    tint: Color32,
    side: f32,
    hint: Option<&str>,
) -> CurveEdit {
    curve_editor_limited(ui, curve, tint, side, hint, MAX_CURVE_POINTS, None).0
}

/// `curve_editor` with at most `max_points` points and an own AccessKit name (`name`, else the
/// tone-curve name); also returns the box, so callers can draw marks on it.
pub fn curve_editor_limited(
    ui: &mut egui::Ui,
    curve: &mut Curve,
    tint: Color32,
    side: f32,
    hint: Option<&str>,
    max_points: usize,
    name: Option<&str>,
) -> (CurveEdit, egui::Rect) {
    let max_points = max_points.clamp(2, MAX_CURVE_POINTS);
    let (response, painter) = ui.allocate_painter(
        Vec2::splat(side),
        Sense::click_and_drag() | Sense::FOCUSABLE,
    );
    let rect = response.rect;
    #[cfg(test)]
    ui.ctx()
        .data_mut(|d| d.insert_temp(egui::Id::new("test_curve_box"), rect));
    ui.ctx()
        .data_mut(|d| d.insert_temp(egui::Id::new(FOCUS_KEY), response.id));
    let to_screen = |x: f32, y: f32| Pos2::new(rect.left() + x * side, rect.bottom() - y * side);
    let to_curve = |p: Pos2| {
        (
            ((p.x - rect.left()) / side).clamp(0.0, 1.0),
            ((rect.bottom() - p.y) / side).clamp(0.0, 1.0),
        )
    };
    let nearest = |p: Pos2, curve: &Curve| {
        curve
            .iter()
            .enumerate()
            .map(|(i, &(x, y))| (i, to_screen(x, y).distance(p)))
            .filter(|(_, d)| *d <= PICK_RADIUS)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    };

    let key = response.id.with("grab");
    let mut grab: Grab = ui.data(|d| d.get_temp(key)).unwrap_or_default();
    if grab.active.is_some_and(|i| i >= curve.len()) {
        grab.active = None;
    }
    if grab.dragging.is_some_and(|(i, _)| i >= curve.len()) {
        grab.dragging = None;
    }
    let mut edit = CurveEdit::default();
    let (pressed, released, pointer, down) = ui.input(|i| {
        (
            i.pointer.primary_pressed(),
            i.pointer.primary_released(),
            i.pointer.interact_pos(),
            i.pointer.primary_down(),
        )
    });

    // Remove a point: right-click or double-click on it.
    let remove_at = if response.secondary_clicked() || response.double_clicked() {
        pointer.and_then(|p| nearest(p, curve))
    } else {
        None
    };
    if let Some(i) = remove_at {
        if curve.len() > 2 {
            curve.remove(i);
            edit = CurveEdit {
                changed: true,
                finished: true,
            };
        }
        grab = Grab::default();
    } else if pressed
        && let Some(p) = pointer
        && response.hovered()
    {
        // A press grabs the point under it, or adds one on the curve at that input.
        response.request_focus();
        let picked = nearest(p, curve).or_else(|| {
            let (x, _) = to_curve(p);
            let at = insert_at(curve, x, max_points)?;
            curve.insert(at, (x, eval_curve(curve, x)));
            edit.changed = true;
            Some(at)
        });
        grab = Grab {
            dragging: picked.map(|i| (i, to_screen(curve[i].0, curve[i].1) - p)),
            active: picked.or(grab.active),
            out: false,
            moved: false,
        };
    }

    // Dragging the grabbed point.
    if let (Some((i, offset)), Some(p), true) = (grab.dragging, pointer, down)
        && !pressed
    {
        let target = p + offset;
        let ends = i == 0 || i + 1 == curve.len();
        grab.out = !ends && curve.len() > 2 && !rect.expand(DROP_OUT).contains(target);
        let (x, y) = to_curve(target);
        let lo = if i == 0 {
            0.0
        } else {
            curve[i - 1].0 + MIN_GAP
        };
        let hi = if i + 1 == curve.len() {
            1.0
        } else {
            curve[i + 1].0 - MIN_GAP
        };
        let new = (x.clamp(lo, hi.max(lo)), y);
        if new != curve[i] {
            curve[i] = new;
            grab.moved = true;
            edit.changed = true;
        }
    }
    if released && grab.dragging.is_some() {
        if let Some((i, _)) = grab.dragging
            && grab.out
            && i < curve.len()
            && curve.len() > 2
        {
            curve.remove(i);
            grab.active = None;
            edit.changed = true;
        }
        grab.dragging = None;
        grab.out = false;
        edit.finished = true;
    }

    // Delete or Backspace while the editor has the keyboard removes the active point.
    if response.has_focus()
        && grab.dragging.is_none()
        && let Some(i) = grab.active
        && curve.len() > 2
        && i > 0
        && i + 1 < curve.len()
        && ui.input_mut(|inp| {
            inp.consume_key(egui::Modifiers::NONE, egui::Key::Delete)
                || inp.consume_key(egui::Modifiers::NONE, egui::Key::Backspace)
        })
    {
        curve.remove(i);
        grab.active = None;
        edit = CurveEdit {
            changed: true,
            finished: true,
        };
    }
    ui.data_mut(|d| d.insert_temp(key, grab));

    let tk = crate::theme::tokens();
    painter.rect_filled(rect, 2.0, tk.well);
    for i in 1..4 {
        let t = i as f32 / 4.0;
        let grid = Stroke::new(1.0, tk.well_grid);
        painter.line_segment([to_screen(t, 0.0), to_screen(t, 1.0)], grid);
        painter.line_segment([to_screen(0.0, t), to_screen(1.0, t)], grid);
    }
    painter.line_segment(
        [to_screen(0.0, 0.0), to_screen(1.0, 1.0)],
        Stroke::new(1.0, tk.text_disabled),
    );
    // The curve as it will be: without a point that is about to be dropped.
    let shown: Curve = match grab.dragging {
        Some((i, _)) if grab.out => curve
            .iter()
            .enumerate()
            .filter(|(j, _)| *j != i)
            .map(|(_, c)| *c)
            .collect(),
        _ => curve.clone(),
    };
    let line: Vec<Pos2> = (0..=64)
        .map(|i| {
            let x = i as f32 / 64.0;
            to_screen(x, eval_curve(&shown, x))
        })
        .collect();
    painter.add(egui::Shape::line(line, Stroke::new(1.5, tint)));
    for (i, &(x, y)) in curve.iter().enumerate() {
        let c = to_screen(x, y);
        if grab.out && grab.dragging.is_some_and(|(d, _)| d == i) {
            painter.circle_stroke(c, 4.0, Stroke::new(1.0, tk.text_disabled));
        } else if grab.active == Some(i) {
            painter.circle_filled(c, 5.5, tint);
            painter.circle_stroke(c, 5.5, Stroke::new(1.5, tk.text));
        } else {
            painter.circle_filled(c, 4.0, tk.text);
            painter.circle_stroke(c, 4.0, Stroke::new(1.0, tint));
        }
    }
    painter.rect_stroke(
        rect,
        2.0,
        Stroke::new(1.0, tk.hairline),
        egui::StrokeKind::Inside,
    );
    let default_name =
        "Curve (click to add a point, drag to move, right-click or drag out to remove)";
    let response = crate::theme::named(response, name.unwrap_or(default_name));
    if let Some(hint) = hint {
        response.on_hover_text(hint);
    }
    (edit, rect)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_core::adjust::identity_curve;

    const SIDE: f32 = 200.0;

    struct Rig {
        ctx: egui::Context,
        curve: Curve,
        edits: Vec<CurveEdit>,
        rect: egui::Rect,
        focus_owned: bool,
        time: f64,
    }

    impl Rig {
        fn new() -> Self {
            let mut r = Rig {
                ctx: egui::Context::default(),
                curve: identity_curve(),
                edits: Vec::new(),
                rect: egui::Rect::NOTHING,
                focus_owned: false,
                time: 1.0,
            };
            r.frame(vec![]);
            r
        }

        fn frame(&mut self, events: Vec<egui::Event>) {
            self.time += 0.05;
            let raw = egui::RawInput {
                time: Some(self.time),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(400.0, 400.0),
                )),
                events,
                ..Default::default()
            };
            let curve = &mut self.curve;
            let edits = &mut self.edits;
            let mut out = self.ctx.run_ui(raw, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let e = curve_editor(ui, curve, Color32::WHITE, SIDE, None);
                    edits.push(e);
                });
            });
            out.textures_delta.clear();
            self.rect = self
                .ctx
                .data(|d| d.get_temp(egui::Id::new("test_curve_box")))
                .unwrap();
            self.focus_owned = owns_delete(&self.ctx);
        }

        fn at(&self, x: f32, y: f32) -> Pos2 {
            Pos2::new(self.rect.left() + x * SIDE, self.rect.bottom() - y * SIDE)
        }

        fn button(&mut self, p: Pos2, pressed: bool, button: egui::PointerButton) {
            self.frame(vec![
                egui::Event::PointerMoved(p),
                egui::Event::PointerButton {
                    pos: p,
                    button,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]);
        }

        /// A second between gestures: no two clicks count as a double-click by accident.
        fn pause(&mut self) {
            self.time += 1.0;
        }

        fn click(&mut self, p: Pos2) {
            self.pause();
            self.frame(vec![egui::Event::PointerMoved(p)]);
            self.button(p, true, egui::PointerButton::Primary);
            self.button(p, false, egui::PointerButton::Primary);
        }

        fn drag(&mut self, from: Pos2, to: Pos2) {
            self.pause();
            self.frame(vec![egui::Event::PointerMoved(from)]);
            self.button(from, true, egui::PointerButton::Primary);
            for k in 1..=6 {
                let p = from + (to - from) * (k as f32 / 6.0);
                self.frame(vec![egui::Event::PointerMoved(p)]);
            }
            self.button(to, false, egui::PointerButton::Primary);
        }

        fn finished(&mut self) -> usize {
            let n = self.edits.iter().filter(|e| e.finished).count();
            self.edits.clear();
            n
        }
    }

    #[test]
    fn plain_clicks_add_point_after_point_up_to_the_limit() {
        let mut r = Rig::new();
        for k in 1..=3 {
            let x = k as f32 * 0.25;
            r.click(r.at(x, x));
            assert_eq!(r.curve.len(), 2 + k, "click {k} adds a point");
        }
        // Clicks off the line add a point on the curve at that input (the curve does not jump).
        r.click(r.at(0.1, 0.9));
        assert_eq!(r.curve.len(), 6);
        assert!((r.curve[1].0 - 0.1).abs() < 0.01 && (r.curve[1].1 - 0.1).abs() < 0.01);
        for k in 0..20 {
            let x = 0.03 + k as f32 * 0.047;
            r.click(r.at(x, x));
        }
        assert_eq!(r.curve.len(), MAX_CURVE_POINTS, "never more than the limit");
        let mut xs: Vec<f32> = r.curve.iter().map(|c| c.0).collect();
        let sorted = {
            let mut s = xs.clone();
            s.sort_by(f32::total_cmp);
            s
        };
        assert_eq!(xs, sorted, "the points stay in order");
        xs.dedup();
        assert_eq!(xs.len(), MAX_CURVE_POINTS);
    }

    #[test]
    fn a_drag_from_empty_space_adds_and_moves_a_point_as_one_finished_edit() {
        let mut r = Rig::new();
        r.finished();
        r.drag(r.at(0.5, 0.5), r.at(0.5, 0.8));
        assert_eq!(r.curve.len(), 3);
        assert!((r.curve[1].1 - 0.8).abs() < 0.02, "{:?}", r.curve);
        assert_eq!(r.finished(), 1, "one undo step for the drag");
        // A second drag on another place adds another point; a drag of the first moves it.
        r.drag(r.at(0.25, 0.25), r.at(0.25, 0.1));
        assert_eq!(r.curve.len(), 4);
        r.drag(r.at(0.5, 0.8), r.at(0.55, 0.7));
        assert_eq!(r.curve.len(), 4, "a drag on a point moves it");
        assert!((r.curve[2].1 - 0.7).abs() < 0.02, "{:?}", r.curve);
        assert_eq!(r.finished(), 2);
    }

    #[test]
    fn points_are_removed_by_right_click_drag_out_and_delete_but_not_the_ends() {
        let mut r = Rig::new();
        for x in [0.25, 0.5, 0.75] {
            r.click(r.at(x, x));
        }
        assert_eq!(r.curve.len(), 5);
        // Right-click on the middle point.
        let p = r.at(0.5, 0.5);
        r.pause();
        r.frame(vec![egui::Event::PointerMoved(p)]);
        r.button(p, true, egui::PointerButton::Secondary);
        r.button(p, false, egui::PointerButton::Secondary);
        assert_eq!(r.curve.len(), 4);
        assert!(r.curve.iter().all(|c| (c.0 - 0.5).abs() > 0.01));
        // Drag the 0.75 point far out of the box.
        let out = r.at(0.75, 0.75) + egui::vec2(0.0, -SIDE);
        r.drag(r.at(0.75, 0.75), out);
        assert_eq!(r.curve.len(), 3);
        // Click the 0.25 point (it becomes the active one) and press Delete.
        r.click(r.at(0.25, 0.25));
        assert_eq!(r.curve.len(), 3, "a click on a point adds nothing");
        assert!(r.focus_owned, "the editor holds the keyboard");
        r.frame(vec![egui::Event::Key {
            key: egui::Key::Delete,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert_eq!(r.curve.len(), 2);
        // The ends are never dragged out.
        r.drag(r.at(1.0, 1.0), r.at(1.0, 1.0) + egui::vec2(SIDE, -SIDE));
        assert_eq!(r.curve.len(), 2);
    }
}
