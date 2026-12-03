//! The Text on Path tool: hover a shape to see the line a text would follow, click it and type;
//! click existing path text to edit it. The text is attached through the same helpers as the
//! Text on Path window (`textpathui.rs`); while a text is being typed the settings in the options
//! bar change the open session (one undo step when it ends).

use crate::theme::FieldExt as _;
use egui::{Color32, Stroke};
use nvp_core::{LayerId, PathAlign, PathSide, TextPathSpec};

use crate::app::Ui;
use crate::canvas::Xf;
use crate::persona::Tool;
use crate::theme::Named;

/// How close (screen points) the pointer must be to a line to pick it.
const GRAB: f32 = 8.0;

/// A line under the pointer.
#[derive(Clone, Debug, PartialEq)]
pub struct PathHit {
    pub shape: LayerId,
    /// The point on the line nearest to the pointer (canvas pixels).
    pub at: (f32, f32),
    /// How far along the line that point is, 0..1.
    pub frac: f32,
    /// The line itself, for the highlight.
    pub line: Vec<(f32, f32)>,
    pub closed: bool,
}

#[derive(Default)]
pub struct PathToolState {
    pub hover: Option<PathHit>,
}

fn seg_len(a: (f32, f32), b: (f32, f32)) -> f32 {
    ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt()
}

/// The nearest point of the polyline to `p`: (distance, point, length along the line, total).
fn nearest(
    line: &[(f32, f32)],
    closed: bool,
    p: (f32, f32),
) -> Option<(f32, (f32, f32), f32, f32)> {
    let n = line.len();
    if n < 2 {
        return None;
    }
    let segs = if closed { n } else { n - 1 };
    let total: f32 = (0..segs).map(|i| seg_len(line[i], line[(i + 1) % n])).sum();
    let (mut best, mut run) = (None::<(f32, (f32, f32), f32)>, 0.0);
    for i in 0..segs {
        let (a, b) = (line[i], line[(i + 1) % n]);
        let l = seg_len(a, b);
        let t = if l > 1e-6 {
            (((p.0 - a.0) * (b.0 - a.0) + (p.1 - a.1) * (b.1 - a.1)) / (l * l)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let q = (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
        let d = seg_len(p, q);
        if best.is_none_or(|b| d < b.0) {
            best = Some((d, q, run + l * t));
        }
        run += l;
    }
    best.map(|(d, q, along)| (d, q, along, total))
}

fn line_length(line: &[(f32, f32)], closed: bool) -> f32 {
    nearest(line, closed, (0.0, 0.0)).map_or(0.0, |n| n.3)
}

impl Ui {
    /// The shape line within `tol` canvas pixels of `p`: the longest outline of the shape (the
    /// one a text follows), the nearest shape wins.
    pub fn path_hit(&self, p: (f32, f32), tol: f32) -> Option<PathHit> {
        let mut best: Option<(f32, PathHit)> = None;
        for id in self.doc.walk().into_iter().rev() {
            if !self.is_text_shape(id) || !self.doc.layer(id).is_some_and(|l| l.visible) {
                continue;
            }
            let Some(outlines) = self.shape_outlines(id) else {
                continue;
            };
            let Some((closed, line)) = outlines
                .into_iter()
                .max_by(|a, b| line_length(&a.1, a.0).total_cmp(&line_length(&b.1, b.0)))
            else {
                continue;
            };
            let Some((d, at, along, total)) = nearest(&line, closed, p) else {
                continue;
            };
            if d <= tol && best.as_ref().is_none_or(|b| d < b.0) {
                let frac = if total > 0.0 { along / total } else { 0.0 };
                best = Some((
                    d,
                    PathHit {
                        shape: id,
                        at,
                        frac,
                        line,
                        closed,
                    },
                ));
            }
        }
        best.map(|b| b.1)
    }

    /// The visible text layer that runs along a path and has letters near canvas point `p`
    /// (not the one being typed).
    pub fn path_text_at(&self, p: (f32, f32), tol: f32) -> Option<LayerId> {
        let open = self.text_session.as_ref().map(|s| s.layer);
        self.doc.walk().into_iter().rev().find(|&id| {
            Some(id) != open
                && self.doc.text(id).is_some_and(|t| t.path.is_some())
                && self.doc.layer(id).is_some_and(|l| l.visible)
                && self.doc.pixels(id).is_some_and(|img| {
                    let Some(inv) = self.doc.effective_transform(id).inverse() else {
                        return false;
                    };
                    let (cx, cy) = inv.apply(p);
                    let r = tol.ceil() as i32;
                    (-r..=r).any(|dy| {
                        (-r..=r).any(|dx| {
                            let (x, y) = ((cx as i32) + dx, (cy as i32) + dy);
                            x >= 0
                                && y >= 0
                                && (x as u32) < img.width()
                                && (y as u32) < img.height()
                                && img.pixel(x as u32, y as u32)[3] > 40
                        })
                    })
                })
        })
    }

    /// Starts new text that runs along the line `hit`, beginning where it was clicked. The
    /// session is open afterwards, so typing works at once.
    pub fn begin_path_text(&mut self, hit: &PathHit) -> Result<(), String> {
        if self.fonts.get().is_none() {
            return Err("The fonts are still loading, try again in a moment".into());
        }
        self.begin_text(None, hit.at);
        let Some(session) = &self.text_session else {
            return Err("The text could not be started".into());
        };
        let (id, data) = (session.layer, session.data.clone());
        let base = TextPathSpec {
            start: hit.frac,
            ..Default::default()
        };
        let Some((mut spec, transform)) = self.path_for(hit.shape, &data, Some(&base)) else {
            self.finish_text(false);
            return Err("That shape has no line to run along".into());
        };
        if !spec.sanitize() {
            self.finish_text(false);
            return Err("That shape has no line to run along".into());
        }
        if let Some(s) = &mut self.text_session {
            s.data.path = Some(spec);
        }
        self.update_text(false);
        if let Some(l) = self.doc.layer_mut(id) {
            l.transform = transform;
        }
        Ok(())
    }

    /// The path settings of the text being typed, else of the selected path text.
    pub fn path_tool_spec(&self) -> Option<TextPathSpec> {
        if let Some(s) = &self.text_session {
            return s.data.path.clone();
        }
        self.selected
            .and_then(|id| self.doc.text(id))
            .and_then(|t| t.path.clone())
    }

    /// Changes the path settings of the text being typed (part of the session, so one undo step
    /// when it ends) or of the selected path text (`live` for sliders: call
    /// `finish_path_edit` when the drag ends).
    pub fn path_tool_change(
        &mut self,
        live: bool,
        change: impl FnOnce(&mut TextPathSpec),
    ) -> Result<(), String> {
        if let Some(s) = &mut self.text_session {
            let Some(p) = s.data.path.as_mut() else {
                return Err("This text does not run along a path".into());
            };
            change(p);
            self.update_text(false);
            return Ok(());
        }
        let id = self
            .selected
            .filter(|&i| self.doc.text(i).is_some_and(|t| t.path.is_some()))
            .ok_or_else(|| "Select a text that runs along a path".to_string())?;
        self.set_text_path(id, live, change)
    }
}

/// Mouse handling: hover shows the line, a click starts or edits a text on a path.
pub fn input(response: &egui::Response, ui: &egui::Ui, app: &mut Ui, xf: Xf) {
    let pos = ui.input(|i| i.pointer.interact_pos());
    let tol = GRAB / xf.zoom.max(1e-3);
    app.path_tool.hover = match pos {
        Some(pos) if response.hovered() => {
            let p = xf.to_doc(pos);
            if app.path_text_at(p, tol).is_some() {
                None
            } else {
                app.path_hit(p, tol)
            }
        }
        _ => None,
    };
    if !response.clicked_by(egui::PointerButton::Primary) {
        return;
    }
    let Some(pos) = pos else { return };
    let p = xf.to_doc(pos);
    if let Some(id) = app.path_text_at(p, tol) {
        app.finish_path_edit();
        app.begin_text(Some(id), p);
    } else if let Some(hit) = app.path_hit(p, tol) {
        app.finish_text(true);
        app.finish_path_edit();
        if let Err(e) = app.begin_path_text(&hit) {
            app.message = Some(e);
        }
    } else if app.text_session.is_some() {
        app.finish_text(true);
    } else {
        app.message = Some("Click on the outline of a shape or path to put text on it".into());
    }
}

/// The highlight of the line under the pointer.
pub fn draw(painter: &egui::Painter, app: &Ui, xf: Xf) {
    if app.tool != Tool::TextOnPath {
        return;
    }
    let Some(hit) = &app.path_tool.hover else {
        return;
    };
    let mut pts: Vec<egui::Pos2> = hit.line.iter().map(|p| xf.to_screen_pos(*p)).collect();
    if hit.closed
        && let Some(first) = pts.first().copied()
    {
        pts.push(first);
    }
    let colour = Color32::from_rgb(0x22, 0xB8, 0xCF);
    painter.add(egui::Shape::line(
        pts,
        Stroke::new(3.0, colour.gamma_multiply(0.75)),
    ));
    painter.circle_filled(xf.to_screen_pos(hit.at), 4.5, colour);
}

/// The options bar of the tool.
pub fn options(ui: &mut egui::Ui, app: &mut Ui) {
    let Some(p) = app.path_tool_spec() else {
        crate::menus::tool_hint(
            ui,
            "Hover a shape and click its outline, then type. Click path text to edit it",
        );
        return;
    };
    let mut error: Option<String> = None;
    let mut start = p.start * 100.0;
    let r = ui
        .add_field(
            egui::DragValue::new(&mut start)
                .range(-100.0..=200.0)
                .suffix(" %"),
        )
        .named("Start along the path");
    let started = r.changed();
    let mut finished = r.drag_stopped() || (r.lost_focus() && !r.dragged());
    let mut side = p.side;
    egui::ComboBox::from_id_salt("pt_side")
        .selected_text(match side {
            PathSide::Above => "Above",
            PathSide::Below => "Below",
        })
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut side, PathSide::Above, "Above");
            ui.selectable_value(&mut side, PathSide::Below, "Below");
        })
        .named("Side of the path");
    let mut align = p.align;
    egui::ComboBox::from_id_salt("pt_align")
        .selected_text(match align {
            PathAlign::Start => "Starts at offset",
            PathAlign::Centre => "Centred",
            PathAlign::End => "Ends at offset",
        })
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut align, PathAlign::Start, "Starts at offset");
            ui.selectable_value(&mut align, PathAlign::Centre, "Centred");
            ui.selectable_value(&mut align, PathAlign::End, "Ends at offset");
        })
        .named("Alignment along the path");
    let mut spacing = p.spacing;
    let r = ui
        .add_field(
            egui::DragValue::new(&mut spacing)
                .range(-20.0..=100.0)
                .suffix(" px"),
        )
        .named("Extra letter space on the path");
    let spaced = r.changed();
    finished |= r.drag_stopped() || (r.lost_focus() && !r.dragged());
    let mut flip = p.flip;
    ui.checkbox(&mut flip, "Backwards")
        .named("Run backwards along the path");
    let discrete = side != p.side || align != p.align || flip != p.flip;
    if started || spaced || discrete {
        let r = app.path_tool_change(!discrete, |q| {
            q.start = start / 100.0;
            q.side = side;
            q.align = align;
            q.spacing = spacing;
            q.flip = flip;
        });
        if let Err(e) = r {
            error = Some(e);
        }
        if discrete {
            app.finish_path_edit();
        }
    }
    if finished {
        app.finish_path_edit();
    }
    if let Some(e) = error {
        app.message = Some(e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app_with_ellipse() -> (Ui, LayerId) {
        let mut app = Ui::demo();
        crate::textpathui::open_for_test(&mut app, false);
        let shape = app.text_shapes().last().unwrap().0;
        // Drop the text the helper made: the tool makes its own.
        let text = app.selected.unwrap();
        app.exec(nvp_core::RemoveLayer::new(text));
        app.selected = None;
        app.tool = Tool::TextOnPath;
        (app, shape)
    }

    #[test]
    fn the_nearest_point_and_fraction_are_found_on_a_line() {
        let line = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)];
        let (d, q, along, total) = nearest(&line, false, (5.0, 3.0)).unwrap();
        assert!((d - 3.0).abs() < 1e-4 && (q.0 - 5.0).abs() < 1e-4 && q.1.abs() < 1e-4);
        assert!((along - 5.0).abs() < 1e-4 && (total - 20.0).abs() < 1e-4);
        let (.., total) = nearest(&line, true, (0.0, 5.0)).unwrap();
        assert!(total > 30.0, "the closing segment counts");
    }

    #[test]
    fn only_the_outline_is_hit_not_the_middle_or_far_away() {
        let (app, shape) = app_with_ellipse();
        // The ellipse is [50, 50, 200, 120]: its left end is at (50, 110).
        let hit = app.path_hit((52.0, 110.0), 8.0).expect("on the outline");
        assert_eq!(hit.shape, shape);
        assert!(app.path_hit((125.0, 110.0), 8.0).is_none());
        assert!(app.path_hit((600.0, 600.0), 8.0).is_none());
    }

    #[test]
    fn clicking_a_path_starts_text_that_can_be_typed_at_once_and_is_one_undo_step() {
        let (mut app, shape) = app_with_ellipse();
        let steps = app.history.len();
        let hit = app.path_hit((52.0, 110.0), 8.0).unwrap();
        app.begin_path_text(&hit).unwrap();
        assert!(app.text_session.is_some());
        assert!(app.path_tool_spec().is_some_and(|p| p.layer == Some(shape)));
        app.text_edit(crate::textui::EditOp::Insert("Around".into()));
        app.path_tool_change(true, |p| p.side = PathSide::Below)
            .unwrap();
        app.path_tool_change(true, |p| p.spacing = 4.0).unwrap();
        app.finish_text(true);
        assert_eq!(
            app.history.len(),
            steps + 1,
            "typing and settings: one step"
        );
        let id = app.selected.unwrap();
        let t = app.doc.text(id).unwrap();
        assert_eq!(t.text, "Around");
        let p = t.path.as_ref().unwrap();
        assert_eq!(p.side, PathSide::Below);
        assert!((p.spacing - 4.0).abs() < 1e-6);
        assert_eq!(p.layer, Some(shape));
        app.undo();
        assert!(app.doc.text(id).is_none());
    }

    #[test]
    fn existing_path_text_is_found_by_its_letters_and_settings_change_in_one_step() {
        let (mut app, _) = app_with_ellipse();
        let hit = app.path_hit((52.0, 110.0), 8.0).unwrap();
        app.begin_path_text(&hit).unwrap();
        app.text_edit(crate::textui::EditOp::Insert("Hello there".into()));
        app.finish_text(true);
        let id = app.selected.unwrap();
        let spot = (30..260)
            .flat_map(|x| (30..160).map(move |y| (x as f32, y as f32)))
            .find(|&p| app.path_text_at(p, 1.0).is_some())
            .expect("some letter pixel");
        assert_eq!(app.path_text_at(spot, 1.0), Some(id));
        assert!(app.path_text_at((900.0, 900.0), 1.0).is_none());
        let steps = app.history.len();
        for v in [0.1, 0.2, 0.3] {
            app.path_tool_change(true, |p| p.start = v).unwrap();
        }
        app.finish_path_edit();
        assert_eq!(app.history.len(), steps + 1);
        app.begin_text(Some(id), spot);
        assert!(
            app.path_tool_spec()
                .is_some_and(|p| (p.start - 0.3).abs() < 1e-6)
        );
        app.finish_text(true);
    }
}
