//! Snapping: while a tool drags something, the position is pulled onto nearby lines (guides,
//! the grid, the page edges and centre, the edges and centres of other layers) when it comes
//! within a few screen pixels of one. Holding Alt turns snapping off for that drag.
//!
//! The maths here is plain numbers (`Targets`), the part that looks at the document is `Ui`.

use nvp_core::{LayerId, LayerKind, Rect};

use crate::app::Ui;

/// How close, in screen pixels, a position must be to a line to snap to it.
pub const TOLERANCE_PX: f32 = 6.0;

/// Lines the tools can snap to, in canvas pixels.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Targets {
    /// Vertical lines (their x positions).
    pub xs: Vec<f32>,
    /// Horizontal lines (their y positions).
    pub ys: Vec<f32>,
    /// Distance between the fine grid lines, when snapping to the grid.
    pub grid: Option<f32>,
}

/// The lines a drag snapped to, so they can be shown.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hits {
    pub xs: Vec<f32>,
    pub ys: Vec<f32>,
}

impl Hits {
    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.xs.is_empty() && self.ys.is_empty()
    }
}

/// The line in `lines` nearest to `v`, if it is within `tol`.
fn nearest(v: f32, lines: &[f32], tol: f32) -> Option<f32> {
    lines
        .iter()
        .copied()
        .filter(|l| (l - v).abs() <= tol)
        .min_by(|a, b| (a - v).abs().total_cmp(&(b - v).abs()))
}

/// The grid line (a multiple of `step`) nearest to `v`, if it is within `tol`.
fn nearest_grid(v: f32, step: f32, tol: f32) -> Option<f32> {
    if !(step.is_finite() && step > 0.0) {
        return None;
    }
    let line = (v / step).round() * step;
    ((line - v).abs() <= tol).then_some(line)
}

impl Targets {
    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.xs.is_empty() && self.ys.is_empty() && self.grid.is_none()
    }

    fn snap_axis(&self, v: f32, lines: &[f32], tol: f32) -> Option<f32> {
        let line = nearest(v, lines, tol);
        let grid = self.grid.and_then(|g| nearest_grid(v, g, tol));
        match (line, grid) {
            // A real line beats the grid unless the grid is clearly closer.
            (Some(l), Some(g)) => Some(if (g - v).abs() + 0.5 < (l - v).abs() {
                g
            } else {
                l
            }),
            (l, g) => l.or(g),
        }
    }

    /// Where x `v` would land, if a vertical line is near.
    pub fn snap_x(&self, v: f32, tol: f32) -> Option<f32> {
        self.snap_axis(v, &self.xs, tol)
    }

    pub fn snap_y(&self, v: f32, tol: f32) -> Option<f32> {
        self.snap_axis(v, &self.ys, tol)
    }

    /// A point pulled onto the nearest lines, each axis on its own, and the lines it used.
    pub fn snap_point(&self, p: (f32, f32), tol: f32) -> ((f32, f32), Hits) {
        let mut hits = Hits::default();
        let x = self.snap_x(p.0, tol).inspect(|&x| hits.xs.push(x));
        let y = self.snap_y(p.1, tol).inspect(|&y| hits.ys.push(y));
        ((x.unwrap_or(p.0), y.unwrap_or(p.1)), hits)
    }

    /// How far a span with edges `lo`, its middle and `hi` must move so that one of the three
    /// lies on a line, and that line. The closest of the three wins.
    fn span_offset(&self, lo: f32, hi: f32, tol: f32, x_axis: bool) -> Option<(f32, f32)> {
        let mut best: Option<(f32, f32)> = None;
        for edge in [lo, (lo + hi) / 2.0, hi] {
            let target = if x_axis {
                self.snap_x(edge, tol)
            } else {
                self.snap_y(edge, tol)
            };
            if let Some(t) = target
                && best.is_none_or(|(o, _)| (t - edge).abs() < o.abs())
            {
                best = Some((t - edge, t));
            }
        }
        best
    }

    /// A box pulled onto the nearest lines: the offset to move it by, and the lines used.
    pub fn snap_box(&self, b: Rect, tol: f32) -> ((f32, f32), Hits) {
        let mut hits = Hits::default();
        let dx = self.span_offset(b.x0, b.x1, tol, true).map(|(o, t)| {
            hits.xs.push(t);
            o
        });
        let dy = self.span_offset(b.y0, b.y1, tol, false).map(|(o, t)| {
            hits.ys.push(t);
            o
        });
        ((dx.unwrap_or(0.0), dy.unwrap_or(0.0)), hits)
    }
}

impl Ui {
    /// The layers in `ids` and everything below them in the layer tree.
    fn with_descendants(&self, ids: &[LayerId]) -> Vec<LayerId> {
        let mut out = Vec::new();
        let mut stack: Vec<LayerId> = ids.to_vec();
        while let Some(id) = stack.pop() {
            if out.contains(&id) {
                continue;
            }
            out.push(id);
            if let Some(l) = self.doc.layer(id) {
                stack.extend(l.children.iter().copied());
            }
        }
        out
    }

    /// The lines to snap to right now, without the layers in `exclude` (and what is inside
    /// them): what is being dragged must not snap to itself.
    pub fn build_snap_targets(&self, exclude: &[LayerId]) -> Targets {
        let aids = &self.settings.aids;
        let snap = &aids.snap;
        let mut t = Targets::default();
        if !snap.on {
            return t;
        }
        if snap.to_guides && aids.guides {
            for g in self.doc.guides() {
                if g.horizontal {
                    t.ys.push(g.pos);
                } else {
                    t.xs.push(g.pos);
                }
            }
        }
        if snap.to_canvas {
            // The edges and middle of every page: the artboards, or the whole canvas.
            for (i, a) in self.pages().iter().enumerate() {
                if self.snap_skip_artboard == Some(i) && self.has_artboards() {
                    continue;
                }
                let r = a.rect();
                t.xs.extend([r.x0, (r.x0 + r.x1) / 2.0, r.x1]);
                t.ys.extend([r.y0, (r.y0 + r.y1) / 2.0, r.y1]);
                // The margins of a page.
                if a.margins != [0; 4] {
                    let m = a.live_area_for(self.doc.is_left_page(i));
                    t.xs.extend([m.x0, m.x1]);
                    t.ys.extend([m.y0, m.y1]);
                }
            }
        }
        if snap.to_layers {
            let skip = self.with_descendants(exclude);
            for id in self.doc.walk() {
                let Some(l) = self.doc.layer(id) else {
                    continue;
                };
                if skip.contains(&id)
                    || !l.visible
                    || matches!(
                        l.kind,
                        LayerKind::Group | LayerKind::Adjustment | LayerKind::LiveFilter
                    )
                {
                    continue;
                }
                if let Some(b) = self.canvas_bounds(id) {
                    t.xs.extend([b.x0, (b.x0 + b.x1) / 2.0, b.x1]);
                    t.ys.extend([b.y0, (b.y0 + b.y1) / 2.0, b.y1]);
                }
            }
        }
        if snap.to_grid && aids.grid {
            t.grid = Some(aids.grid_size as f32 / aids.grid_subdiv.max(1) as f32);
        }
        for v in [&mut t.xs, &mut t.ys] {
            v.sort_by(f32::total_cmp);
            v.dedup();
        }
        t
    }

    /// Like `build_snap_targets`, but kept until the document changes (for tools that ask on
    /// every pointer movement).
    pub fn snap_targets(&mut self, exclude: &[LayerId]) -> Targets {
        let revision = self.doc.revision();
        if let Some((r, ex, t)) = &self.snap_cache
            && *r == revision
            && ex == exclude
        {
            return t.clone();
        }
        let t = self.build_snap_targets(exclude);
        self.snap_cache = Some((revision, exclude.to_vec(), t.clone()));
        t
    }

    /// A canvas point pulled onto the nearest snap lines. `zoom` turns the screen tolerance
    /// into canvas pixels; `off` (Alt held) skips snapping. The lines used are remembered in
    /// `snap_hits` so they get drawn.
    pub fn snap_point(
        &mut self,
        p: (f32, f32),
        exclude: &[LayerId],
        zoom: f32,
        off: bool,
    ) -> (f32, f32) {
        if off || !self.settings.aids.snap.on {
            return p;
        }
        let targets = self.snap_targets(exclude);
        let (mut p, hits) = targets.snap_point(p, TOLERANCE_PX / zoom.max(1e-3));
        // A point that did not land on a line goes to the nearest whole pixel (per axis).
        if self.settings.aids.snap.pixels {
            let r = crate::viewaids::round_point(p);
            if hits.xs.is_empty() {
                p.0 = r.0;
            }
            if hits.ys.is_empty() {
                p.1 = r.1;
            }
        }
        self.snap_hits.xs.extend(hits.xs);
        self.snap_hits.ys.extend(hits.ys);
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t() -> Targets {
        Targets {
            xs: vec![0.0, 100.0, 250.0],
            ys: vec![0.0, 80.0],
            grid: None,
        }
    }

    #[test]
    fn a_point_snaps_to_the_nearest_line_within_the_tolerance_on_each_axis() {
        let ((x, y), hits) = t().snap_point((103.0, 200.0), 6.0);
        assert_eq!((x, y), (100.0, 200.0), "x snapped, y too far from any line");
        assert_eq!(hits.xs, vec![100.0]);
        assert!(hits.ys.is_empty());
        let ((x, y), hits) = t().snap_point((97.0, 84.0), 6.0);
        assert_eq!((x, y), (100.0, 80.0));
        assert_eq!((hits.xs.len(), hits.ys.len()), (1, 1));
        // Just outside the tolerance: unchanged.
        let ((x, _), hits) = t().snap_point((107.0, 40.0), 6.0);
        assert_eq!(x, 107.0);
        assert!(hits.is_empty());
        // Of two lines in reach, the nearer one.
        let two = Targets {
            xs: vec![100.0, 105.0],
            ..Targets::default()
        };
        assert_eq!(two.snap_x(103.5, 6.0), Some(105.0));
        assert_eq!(two.snap_x(101.0, 6.0), Some(100.0));
    }

    #[test]
    fn the_grid_snaps_to_multiples_and_a_real_line_wins_unless_the_grid_is_clearly_nearer() {
        let g = Targets {
            xs: vec![103.0],
            grid: Some(16.0),
            ..Targets::default()
        };
        assert_eq!(g.snap_x(33.0, 4.0), Some(32.0), "the grid alone");
        assert_eq!(
            g.snap_x(40.0, 4.0),
            None,
            "8 away from the nearest multiple"
        );
        // Near both: the line at 103 against the multiple 96 or 112.
        assert_eq!(g.snap_x(104.0, 6.0), Some(103.0));
        // The multiple 112 is much nearer than the line 103 to 111.5.
        assert_eq!(g.snap_x(111.5, 10.0), Some(112.0));
        // A bad grid step does nothing (and cannot divide by zero).
        let bad = Targets {
            grid: Some(0.0),
            ..Targets::default()
        };
        assert_eq!(bad.snap_x(5.0, 6.0), None);
        let nan = Targets {
            grid: Some(f32::NAN),
            ..Targets::default()
        };
        assert_eq!(nan.snap_y(5.0, 6.0), None);
    }

    #[test]
    fn a_box_snaps_by_its_edge_or_its_middle_whichever_is_closest() {
        let b = |x0, x1, y0, y1| Rect { x0, y0, x1, y1 };
        // Left edge 3 px past the line at 100: moves back by 3.
        let ((dx, dy), hits) = t().snap_box(b(103.0, 150.0, 300.0, 340.0), 6.0);
        assert_eq!((dx, dy), (-3.0, 0.0));
        assert_eq!(hits.xs, vec![100.0]);
        // Right edge near 250.
        let ((dx, _), _) = t().snap_box(b(180.0, 247.0, 300.0, 340.0), 6.0);
        assert_eq!(dx, 3.0);
        // The middle (175) is 2 from nothing, edges far: the middle of 150..350 is 250.
        let ((dx, _), hits) = t().snap_box(b(150.0, 350.0, 300.0, 340.0), 6.0);
        assert_eq!(dx, 0.0);
        assert_eq!(hits.xs, vec![250.0]);
        // Both axes at once, and nothing in reach.
        let ((dx, dy), hits) = t().snap_box(b(102.0, 140.0, 78.0, 120.0), 6.0);
        assert_eq!((dx, dy), (-2.0, 2.0));
        assert_eq!((hits.xs.len(), hits.ys.len()), (1, 1));
        let ((dx, dy), hits) = t().snap_box(b(120.0, 140.0, 120.0, 150.0), 6.0);
        assert_eq!((dx, dy), (0.0, 0.0));
        assert!(hits.is_empty());
    }

    #[test]
    fn nothing_snaps_when_there_are_no_targets() {
        let none = Targets::default();
        assert!(none.is_empty());
        let (p, hits) = none.snap_point((12.3, 45.6), 6.0);
        assert_eq!(p, (12.3, 45.6));
        assert!(hits.is_empty());
    }

    fn ui_with_two_shapes() -> (Ui, LayerId, LayerId) {
        let mut ui = Ui::new();
        ui.add_shape("a", vec![nvp_vector::rectangle(100.0, 100.0, 200.0, 160.0)]);
        let a = ui.selected.expect("a");
        ui.selected = None;
        ui.add_shape("b", vec![nvp_vector::rectangle(300.0, 250.0, 380.0, 330.0)]);
        let b = ui.selected.expect("b");
        (ui, a, b)
    }

    #[test]
    fn targets_come_from_guides_the_page_and_other_visible_layers_only() {
        let (mut ui, a, b) = ui_with_two_shapes();
        ui.doc.set_guides(vec![
            nvp_core::Guide::vertical(777.0),
            nvp_core::Guide::horizontal(55.0),
        ]);
        let (w, h) = ui.doc.canvas_size();
        let t = ui.build_snap_targets(&[b]);
        for x in [777.0, 0.0, w as f32 / 2.0, w as f32, 100.0, 150.0, 200.0] {
            assert!(t.xs.contains(&x), "x {x} missing from {:?}", t.xs);
        }
        for y in [55.0, 0.0, h as f32 / 2.0, 100.0, 130.0, 160.0] {
            assert!(t.ys.contains(&y), "y {y} missing from {:?}", t.ys);
        }
        assert!(
            !t.xs.contains(&300.0) && !t.xs.contains(&380.0),
            "the dragged layer is left out"
        );
        assert!(t.grid.is_none(), "the grid is off");

        // A hidden layer is not a target.
        ui.exec(nvp_core::SetVisible::new(a, false));
        let t = ui.build_snap_targets(&[b]);
        assert!(!t.xs.contains(&100.0));
        // The master switch and each kind of target can be turned off.
        ui.settings.aids.snap.to_guides = false;
        ui.settings.aids.snap.to_canvas = false;
        let t = ui.build_snap_targets(&[]);
        assert!(!t.xs.contains(&777.0) && !t.xs.contains(&0.0));
        assert!(t.xs.contains(&300.0), "layers are still targets");
        ui.settings.aids.snap.on = false;
        assert!(ui.build_snap_targets(&[]).is_empty());
        // Hidden guides are not snapped to either; the grid only counts while it is shown.
        ui.settings.aids.snap = crate::settings::SnapSettings::default();
        ui.settings.aids.guides = false;
        assert!(!ui.build_snap_targets(&[]).xs.contains(&777.0));
        ui.settings.aids.grid = true;
        ui.settings.aids.grid_size = 40;
        ui.settings.aids.grid_subdiv = 4;
        assert_eq!(ui.build_snap_targets(&[]).grid, Some(10.0));
        ui.settings.aids.snap.to_grid = false;
        assert_eq!(ui.build_snap_targets(&[]).grid, None);
    }

    #[test]
    fn a_group_excludes_its_children_and_snap_point_uses_the_zoom_for_the_tolerance() {
        let (mut ui, a, b) = ui_with_two_shapes();
        ui.select_layers(&[a, b], false);
        ui.group_selection();
        let g = ui.selected.expect("group");
        let t = ui.build_snap_targets(&[g]);
        assert!(
            !t.xs.contains(&100.0) && !t.xs.contains(&380.0),
            "children of the group are left out"
        );

        // At zoom 1 the tolerance is 6 canvas pixels, at zoom 4 it is 1.5.
        let p = ui.snap_point((203.0, 500.0), &[], 1.0, false);
        assert_eq!(p.0, 200.0, "the edge of the first shape");
        assert!(ui.snap_hits.xs.contains(&200.0));
        ui.snap_hits = Hits::default();
        let p = ui.snap_point((203.0, 500.0), &[], 4.0, false);
        assert_eq!(p.0, 203.0, "too far when zoomed in");
        // Alt held, or snapping off: untouched.
        let p = ui.snap_point((201.0, 500.0), &[], 1.0, true);
        assert_eq!(p, (201.0, 500.0));
        ui.settings.aids.snap.on = false;
        assert_eq!(
            ui.snap_point((201.0, 500.0), &[], 1.0, false),
            (201.0, 500.0)
        );
    }
}
