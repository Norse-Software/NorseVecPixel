//! Pen pressure curves: how hard a press must be for a dab to get its size or its paint. A
//! curve maps the pressure the pen reports (0..=1) to the share of the brush it gives (0..=1),
//! through up to `MAX_POINTS` points joined by the monotone cubic of the Curves adjustment
//! (`nvp_core::adjust::eval_curve`, no overshoot). The output never falls when the pressure
//! rises: every point is at least as high as the one before it.
//!
//! Size and flow have a curve each (`Settings::pen_size_curve`, `pen_flow_curve`). Older
//! settings had one number, a power (`pen_curve`): `PressureCurve::from_power` turns it into a
//! curve with the same shape.

use egui::{Color32, Pos2, Stroke};

/// Most points a pressure curve may have.
pub const MAX_POINTS: usize = 6;
/// Two points closer than this along the pressure axis are one point.
const MIN_GAP: f32 = 0.001;

/// A pressure response curve, always clean: 2..=`MAX_POINTS` points inside the unit square,
/// sorted by pressure, output never falling.
#[derive(Clone, Debug, PartialEq)]
pub struct PressureCurve {
    points: Vec<(f32, f32)>,
}

impl Default for PressureCurve {
    fn default() -> Self {
        Self::linear()
    }
}

impl PressureCurve {
    /// Output equals pressure.
    pub fn linear() -> Self {
        Self {
            points: vec![(0.0, 0.0), (1.0, 1.0)],
        }
    }

    /// The curve `pressure ^ power` of the old single setting (0.3..=3), sampled at six points, closer
    /// together where the curve bends most (near 0 for a soft curve, near 1 for a firm one).
    pub fn from_power(power: f32) -> Self {
        let g = if power.is_finite() {
            power.clamp(0.3, 3.0)
        } else {
            1.0
        };
        if (g - 1.0).abs() < 1e-3 {
            return Self::linear();
        }
        let pts: Vec<(f32, f32)> = (0..MAX_POINTS)
            .map(|i| {
                let t = i as f32 / (MAX_POINTS - 1) as f32;
                let x = if g < 1.0 {
                    t * t * t
                } else {
                    1.0 - (1.0 - t) * (1.0 - t)
                };
                (x, x.powf(g))
            })
            .collect();
        Self::new(&pts)
    }

    /// A clean curve from any points (hostile values are dropped or clamped; fewer than two
    /// usable points give the straight curve).
    pub fn new(points: &[(f32, f32)]) -> Self {
        let mut pts: Vec<(f32, f32)> = points
            .iter()
            .filter(|(x, y)| x.is_finite() && y.is_finite())
            // On the grid of the text form, so a curve reads back exactly as it was.
            .map(|&(x, y)| (round4(x.clamp(0.0, 1.0)), round4(y.clamp(0.0, 1.0))))
            .collect();
        pts.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut clean: Vec<(f32, f32)> = Vec::with_capacity(pts.len());
        for p in pts {
            match clean.last_mut() {
                // The later point of two at the same pressure wins (the one just dragged there).
                Some(last) if p.0 - last.0 < MIN_GAP => *last = (last.0, p.1),
                _ => clean.push(p),
            }
        }
        if clean.len() > MAX_POINTS {
            // Keep the ends and the first points between them.
            let last = clean[clean.len() - 1];
            clean.truncate(MAX_POINTS - 1);
            clean.push(last);
        }
        if clean.len() < 2 {
            return Self::linear();
        }
        // The output never falls when the pressure rises.
        let mut top = 0.0f32;
        for p in &mut clean {
            top = top.max(p.1);
            p.1 = top;
        }
        Self { points: clean }
    }

    pub fn points(&self) -> &[(f32, f32)] {
        &self.points
    }

    /// The share of the brush (0..=1) a press of `pressure` gives.
    pub fn eval(&self, pressure: f32) -> f32 {
        let p = if pressure.is_finite() {
            pressure.clamp(0.0, 1.0)
        } else {
            0.0
        };
        nvp_core::adjust::eval_curve(&self.points, p).clamp(0.0, 1.0)
    }

    pub fn is_linear(&self) -> bool {
        self.points == [(0.0, 0.0), (1.0, 1.0)]
    }

    /// `x:y` pairs separated by spaces, as written in settings.txt.
    pub fn to_text(&self) -> String {
        self.points
            .iter()
            .map(|(x, y)| format!("{}:{}", round4(*x), round4(*y)))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Reads `to_text`; `None` when nothing usable is there.
    pub fn parse(text: &str) -> Option<Self> {
        let pts: Vec<(f32, f32)> = text
            .split_whitespace()
            .take(64)
            .filter_map(|pair| {
                let (x, y) = pair.split_once(':')?;
                Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
            })
            .collect();
        (pts.len() >= 2).then(|| Self::new(&pts))
    }
}

fn round4(v: f32) -> f32 {
    (v * 10_000.0).round() / 10_000.0
}

/// The size and flow of a brush for a dab pressed with `pressure`: the size shrinks to a tenth
/// and the flow to 15 % at no pressure, as before the curves existed.
pub fn size_share(curve: &PressureCurve, pressure: f32) -> f32 {
    0.1 + 0.9 * curve.eval(pressure)
}

pub fn flow_share(curve: &PressureCurve, pressure: f32) -> f32 {
    0.15 + 0.85 * curve.eval(pressure)
}

/// The editor of one pressure curve: the shared curve editor limited to `MAX_POINTS` points,
/// with a mark at `live` (the pen's pressure now, when a pen touches). Returns true when the
/// curve changed.
pub fn editor(
    ui: &mut egui::Ui,
    curve: &mut PressureCurve,
    name: &str,
    side: f32,
    live: Option<f32>,
) -> bool {
    let mut pts = curve.points().to_vec();
    let tint = crate::theme::tokens().accent;
    let (edit, rect) = ui
        .push_id(name, |ui| {
            crate::curve_editor::curve_editor_limited(
                ui,
                &mut pts,
                tint,
                side,
                Some("Pen pressure left to right, what the brush gets bottom to top"),
                MAX_POINTS,
                Some(name),
            )
        })
        .inner;
    if let Some(p) = live.filter(|p| p.is_finite()) {
        // Where the pen's pressure now lands on the curve.
        let x = rect.left() + p.clamp(0.0, 1.0) * side;
        let y = rect.bottom() - curve.eval(p) * side;
        let stroke = Stroke::new(1.0, crate::theme::tokens().text_dim);
        ui.painter().line_segment(
            [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
            stroke,
        );
        ui.painter()
            .circle_filled(Pos2::new(x, y), 3.5, Color32::from_rgb(230, 90, 60));
    }
    if edit.changed {
        let new = PressureCurve::new(&pts);
        if new != *curve {
            *curve = new;
            return true;
        }
    }
    false
}

/// What the live test pad keeps between frames: the dabs drawn on it.
#[derive(Clone, Default)]
struct PadInk {
    dabs: Vec<(Pos2, f32, f32)>,
}

/// A small area to try the curves on: pressing and dragging on it with the pen draws dabs whose
/// size and strength follow the curves (nothing reaches the document). A mouse presses fully.
pub fn test_pad(ui: &mut egui::Ui, size: &PressureCurve, flow: &PressureCurve, pen: Option<f32>) {
    let width = ui.available_width().clamp(160.0, 420.0);
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(width, 64.0), egui::Sense::click_and_drag());
    let response = crate::theme::named(response, "Pressure test pad");
    let key = response.id.with("ink");
    let mut ink: PadInk = ui.data(|d| d.get_temp(key)).unwrap_or_default();
    if response.is_pointer_button_down_on()
        && let Some(p) = ui.input(|i| i.pointer.interact_pos())
        && rect.contains(p)
    {
        let pressure = pen.unwrap_or(1.0);
        let r = 1.0 + 14.0 * size_share(size, pressure);
        let a = flow_share(flow, pressure);
        if ink.dabs.last().is_none_or(|l| l.0.distance(p) >= r * 0.3) {
            ink.dabs.push((p, r, a));
            if ink.dabs.len() > 4000 {
                ink.dabs.drain(..1000);
            }
        }
    }
    let t = crate::theme::tokens();
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, t.well);
    for (p, r, a) in &ink.dabs {
        painter.circle_filled(*p, *r, t.text.gamma_multiply(*a));
    }
    painter.rect_stroke(
        rect,
        4.0,
        Stroke::new(1.0, t.hairline),
        egui::StrokeKind::Inside,
    );
    if ink.dabs.is_empty() {
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "Draw here with the pen to try the curves",
            egui::FontId::proportional(crate::theme::TEXT_SMALL),
            t.text_dim,
        );
    }
    let clear = ui
        .add(crate::dialogshell::secondary_button("Clear the test pad"))
        .clicked();
    if clear {
        ink.dabs.clear();
    }
    ui.data_mut(|d| d.insert_temp(key, ink));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_straight_curve_gives_what_it_gets() {
        let c = PressureCurve::linear();
        for p in [0.0, 0.2, 0.5, 0.9, 1.0] {
            assert!((c.eval(p) - p).abs() < 1e-5);
        }
        assert!(c.is_linear());
        assert_eq!(c.eval(f32::NAN), 0.0);
        assert_eq!(c.eval(7.0), 1.0);
    }

    #[test]
    fn the_old_power_becomes_a_curve_of_the_same_shape() {
        for g in [0.3f32, 0.5, 1.7, 3.0] {
            let c = PressureCurve::from_power(g);
            assert_eq!(c.points().len(), MAX_POINTS);
            for p in [0.1f32, 0.3, 0.5, 0.8] {
                let want = p.powf(g);
                assert!(
                    (c.eval(p) - want).abs() < 0.03,
                    "power {g} at {p}: {} vs {want}",
                    c.eval(p)
                );
            }
        }
        assert!(PressureCurve::from_power(1.0).is_linear());
        assert!(PressureCurve::from_power(f32::NAN).is_linear());
        // A soft curve gives more at light touch than a firm one.
        assert!(
            PressureCurve::from_power(0.5).eval(0.3) > PressureCurve::from_power(2.0).eval(0.3)
        );
    }

    #[test]
    fn hostile_points_become_a_clean_monotone_curve() {
        let c = PressureCurve::new(&[
            (0.9, 0.2),
            (f32::NAN, 0.5),
            (0.1, 0.8),
            (-3.0, -1.0),
            (2.0, 5.0),
            (0.5, 0.1),
            (0.5004, 0.3),
            (0.6, 0.6),
            (0.7, 0.65),
            (0.8, 0.66),
        ]);
        let pts = c.points();
        assert!(pts.len() <= MAX_POINTS && pts.len() >= 2, "{pts:?}");
        assert!(
            pts.windows(2).all(|w| w[0].0 < w[1].0 && w[0].1 <= w[1].1),
            "{pts:?}"
        );
        assert!(
            pts.iter()
                .all(|(x, y)| (0.0..=1.0).contains(x) && (0.0..=1.0).contains(y))
        );
        assert_eq!(pts.last().copied(), Some((1.0, 1.0)));
        // The output never falls anywhere between the points either.
        let mut last = 0.0;
        for i in 0..=200 {
            let v = c.eval(i as f32 / 200.0);
            assert!(v + 1e-6 >= last, "falls at {i}");
            last = v;
        }
        assert!(PressureCurve::new(&[]).is_linear());
        assert!(PressureCurve::new(&[(0.5, 0.5)]).is_linear());
    }

    #[test]
    fn curves_survive_their_text_form() {
        let c = PressureCurve::new(&[(0.0, 0.1), (0.3, 0.2), (0.6, 0.7), (1.0, 0.9)]);
        let back = PressureCurve::parse(&c.to_text()).expect("reads back");
        assert_eq!(back, c);
        assert!(PressureCurve::parse("").is_none());
        assert!(PressureCurve::parse("junk 1:x").is_none());
        let wild = PressureCurve::parse("0:0 0.5:9 1:-4").expect("clamped");
        assert!(wild.points().windows(2).all(|w| w[0].1 <= w[1].1));
    }

    #[test]
    fn a_threshold_curve_gives_nothing_below_its_start() {
        // A first point moved right: light presses below it get the first point's output.
        let c = PressureCurve::new(&[(0.3, 0.0), (1.0, 1.0)]);
        assert_eq!(c.eval(0.1), 0.0);
        assert!(c.eval(0.65) > 0.4 && c.eval(0.65) < 0.6);
        assert!((size_share(&c, 0.1) - 0.1).abs() < 1e-6);
        assert!((flow_share(&c, 1.0) - 1.0).abs() < 1e-6);
    }
}
