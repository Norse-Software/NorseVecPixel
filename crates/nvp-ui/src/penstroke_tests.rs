//! Pen strokes through whole egui frames (`app::shortcuts` and `canvas::show`, as the program
//! runs them): a frame that egui runs twice must not paint its pen positions twice, the
//! positions reported just before the pen lifts are painted, and Shift+click draws a straight
//! line from the end of the last stroke (Brush and Pencil).

use nvp_core::{LayerId, LayerKind};

use crate::app::Ui;
use crate::persona::Tool;
use crate::tablet::PenSample;

/// An empty 600 x 400 document at 100 %, page in the middle of a 1000 x 900 window, so canvas
/// pixel (x, y) is under screen point (x + 200, y + 250).
fn fresh() -> Ui {
    let mut ui = Ui::new();
    ui.doc = nvp_core::Document::new(600, 400, 72.0);
    ui.history = nvp_core::History::new();
    ui.view.zoom = 1.0;
    ui.view.pan = egui::Vec2::ZERO;
    ui.view.pending = None;
    ui.brush.radius = 4.0;
    ui.brush.hardness = 1.0;
    ui.brush.opacity = 1.0;
    ui.brush.flow = 1.0;
    ui.brush.color = [0, 0, 255];
    ui.settings.pen_size = false;
    ui.settings.pen_flow = false;
    ui
}

fn pixel_layer(ui: &mut Ui) -> LayerId {
    ui.add_layer(LayerKind::Pixel);
    ui.history = nvp_core::History::new();
    ui.selected.expect("the new layer is selected")
}

fn screen(x: f32, y: f32) -> egui::Pos2 {
    egui::pos2(x + 200.0, y + 250.0)
}

fn alpha(ui: &Ui, id: LayerId, x: u32, y: u32) -> u8 {
    ui.doc.pixels(id).expect("pixels").pixel(x, y)[3]
}

struct Driver {
    ctx: egui::Context,
    time: f64,
    mods: egui::Modifiers,
    /// Every frame is run twice by egui (as when a new grid sizes itself).
    discard: bool,
}

impl Driver {
    fn new() -> Self {
        Self {
            ctx: egui::Context::default(),
            time: 1.0,
            mods: egui::Modifiers::NONE,
            discard: false,
        }
    }

    fn frame(&mut self, ui: &mut Ui, events: Vec<egui::Event>) {
        self.time += 0.016;
        let mut events = events;
        events.insert(0, egui::Event::ModifiersChanged(self.mods));
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000.0, 900.0),
            )),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let discard = self.discard;
        let mut out = self.ctx.run_ui(raw, |u| {
            if discard && u.ctx().current_pass_index() == 0 {
                u.ctx().request_discard("test");
            }
            crate::app::shortcuts(u.ctx(), ui);
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(u, |u| crate::canvas::show(u, ui));
        });
        out.textures_delta.clear();
    }

    /// One frame with these pen reports, through the program's own conversion.
    fn pen(&mut self, ui: &mut Ui, reports: &[PenSample]) {
        let events = crate::tablet::apply_samples(
            &mut ui.stylus,
            &mut ui.pen_filter,
            reports,
            1.0,
            self.mods,
        );
        self.frame(ui, events);
    }

    fn button(&self, p: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos: p,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: self.mods,
        }
    }

    fn click(&mut self, ui: &mut Ui, p: egui::Pos2) {
        self.frame(ui, vec![egui::Event::PointerMoved(p)]);
        let press = self.button(p, true);
        self.frame(ui, vec![press]);
        let release = self.button(p, false);
        self.frame(ui, vec![release]);
        self.frame(ui, vec![]);
    }

    fn drag(&mut self, ui: &mut Ui, from: egui::Pos2, to: egui::Pos2, steps: usize) {
        self.frame(ui, vec![egui::Event::PointerMoved(from)]);
        let press = self.button(from, true);
        self.frame(ui, vec![press]);
        for k in 1..=steps {
            let p = from + (to - from) * (k as f32 / steps as f32);
            self.frame(ui, vec![egui::Event::PointerMoved(p)]);
        }
        let release = self.button(to, false);
        self.frame(ui, vec![release]);
        self.frame(ui, vec![]);
    }
}

fn report(p: egui::Pos2, down: bool, time: u32) -> PenSample {
    PenSample {
        x: p.x,
        y: p.y,
        pressure: if down { 0.7 } else { 0.0 },
        down,
        near: true,
        eraser: false,
        tilt: (0.0, 0.0),
        barrel: 0,
        time,
    }
}

/// A pen stroke straight down from canvas (x, y0) to (x, y1), four reports a frame; the last
/// frame holds the final reports AND the lift.
fn pen_stroke(d: &mut Driver, ui: &mut Ui, x: f32, y0: f32, y1: f32) {
    let n = 40;
    let reports: Vec<PenSample> = (0..=n)
        .map(|i| {
            let y = y0 + (y1 - y0) * i as f32 / n as f32;
            report(screen(x, y), true, 1000 + 5 * i as u32)
        })
        .collect();
    let hover = PenSample {
        down: false,
        ..reports[0]
    };
    d.pen(ui, &[hover]);
    let chunks: Vec<&[PenSample]> = reports.chunks(4).collect();
    let (last, rest) = chunks.split_last().expect("chunks");
    for c in rest {
        d.pen(ui, c);
    }
    let mut end = last.to_vec();
    let lift = PenSample {
        down: false,
        pressure: 0.0,
        time: end.last().map_or(0, |r| r.time) + 5,
        ..*end.last().expect("report")
    };
    end.push(lift);
    d.pen(ui, &end);
    d.pen(ui, &[]);
    d.pen(
        ui,
        &[PenSample {
            near: false,
            ..lift
        }],
    );
}

/// Rows of column `x` that hold paint.
fn painted_rows(ui: &Ui, id: LayerId, x: u32) -> Vec<u32> {
    (0..400).filter(|&y| alpha(ui, id, x, y) > 0).collect()
}

#[test]
fn a_frame_that_egui_runs_twice_paints_its_pen_positions_once() {
    let picture = |discard: bool| {
        let mut ui = fresh();
        ui.settings.pen_smoothing = 0.0;
        ui.brush.flow = 0.3;
        let id = pixel_layer(&mut ui);
        ui.tool = Tool::Brush;
        let mut d = Driver::new();
        d.discard = discard;
        pen_stroke(&mut d, &mut ui, 100.0, 100.0, 200.0);
        let img = ui.doc.pixels(id).expect("pixels");
        (0..400u32)
            .flat_map(|y| (0..600u32).map(move |x| (x, y)))
            .map(|(x, y)| img.pixel(x, y)[3] as u32)
            .collect::<Vec<_>>()
    };
    let once = picture(false);
    let twice = picture(true);
    assert!(once.iter().any(|a| *a > 0), "the stroke painted");
    let differ = once.iter().zip(&twice).filter(|(a, b)| a != b).count();
    assert_eq!(
        differ, 0,
        "{differ} pixels differ when egui runs each frame twice"
    );
}

#[test]
fn the_positions_reported_just_before_the_pen_lifts_are_painted() {
    for smoothing in [0.0, crate::pensmooth::DEFAULT_STRENGTH] {
        let mut ui = fresh();
        ui.settings.pen_smoothing = smoothing;
        let id = pixel_layer(&mut ui);
        ui.tool = Tool::Brush;
        let mut d = Driver::new();
        pen_stroke(&mut d, &mut ui, 100.0, 100.0, 200.0);
        let rows = painted_rows(&ui, id, 100);
        let last = rows.last().copied().unwrap_or(0);
        assert!(
            last >= 200 + 3,
            "smoothing {smoothing}: the stroke reaches where the pen lifted (row {last})"
        );
        assert_eq!(ui.history.len(), 1, "one undo step");
    }
}

#[test]
fn shift_click_with_the_brush_draws_a_straight_line_from_the_last_stroke() {
    let mut ui = fresh();
    let id = pixel_layer(&mut ui);
    ui.tool = Tool::Brush;
    let mut d = Driver::new();
    d.drag(&mut ui, screen(100.0, 100.0), screen(100.0, 140.0), 4);
    assert_eq!(ui.history.len(), 1);
    assert_eq!(alpha(&ui, id, 300, 140), 0, "nothing there yet");
    d.mods = egui::Modifiers::SHIFT;
    d.click(&mut ui, screen(500.0, 140.0));
    assert_eq!(ui.history.len(), 2, "the line is one undo step");
    for x in [150, 300, 450, 500] {
        assert!(alpha(&ui, id, x, 140) > 0, "the line covers ({x}, 140)");
    }
    assert_eq!(alpha(&ui, id, 300, 160), 0, "and is straight");
    // And on from there.
    d.click(&mut ui, screen(500.0, 300.0));
    assert!(alpha(&ui, id, 500, 220) > 0);
    // Without Shift a click is just a dab.
    d.mods = egui::Modifiers::NONE;
    d.click(&mut ui, screen(100.0, 350.0));
    assert_eq!(alpha(&ui, id, 300, 325), 0, "no line without Shift");
    assert!(alpha(&ui, id, 100, 350) > 0);
}

#[test]
fn shift_ctrl_click_keeps_the_line_to_fifteen_degree_steps() {
    let mut ui = fresh();
    let id = pixel_layer(&mut ui);
    ui.tool = Tool::Brush;
    let mut d = Driver::new();
    d.drag(&mut ui, screen(100.0, 100.0), screen(100.0, 101.0), 2);
    d.mods = egui::Modifiers::SHIFT | egui::Modifiers::COMMAND;
    // 4 degrees off the horizontal: the line goes straight across.
    d.click(&mut ui, screen(400.0, 121.0));
    assert!(alpha(&ui, id, 350, 101) > 0, "straight across");
    assert_eq!(alpha(&ui, id, 350, 118), 0, "not to the click");
}

#[test]
fn shift_click_with_the_pencil_makes_a_straight_path_from_the_last_end() {
    let mut ui = fresh();
    pixel_layer(&mut ui);
    ui.tool = Tool::Pencil;
    let mut d = Driver::new();
    d.drag(&mut ui, screen(100.0, 100.0), screen(200.0, 100.0), 10);
    let first = ui.selected.expect("a pencil shape");
    assert!(ui.doc.vector(first).is_some());
    d.mods = egui::Modifiers::SHIFT;
    d.click(&mut ui, screen(200.0, 300.0));
    let line = ui.selected.expect("a second shape");
    assert_ne!(line, first);
    let data = ui.doc.vector(line).expect("vector");
    let nodes = &data.paths[0].nodes;
    assert_eq!(nodes.len(), 2, "a straight line has two nodes");
    // Shape coordinates of both shapes: the line starts where the first one ended.
    let first_end = ui.doc.vector(first).expect("vector").paths[0]
        .nodes
        .last()
        .map(|n| (n.x, n.y))
        .expect("nodes");
    let (a, b) = ((nodes[0].x, nodes[0].y), (nodes[1].x, nodes[1].y));
    assert!(
        (a.0 - first_end.0).abs() < 0.5 && (a.1 - first_end.1).abs() < 0.5,
        "from the end of the last line: {a:?} vs {first_end:?}"
    );
    assert!(
        (b.0 - a.0).abs() < 0.5 && (b.1 - a.1 - 200.0).abs() < 0.5,
        "to the click 200 points below: {a:?} -> {b:?}"
    );
    assert!(nodes.iter().all(|n| n.h_in.is_none() && n.h_out.is_none()));
}

/// Points along a closed outline of nodes, 20 per segment.
fn outline_points(nodes: &[nvp_core::Node]) -> Vec<(f32, f32)> {
    let mut out = Vec::new();
    for i in 0..nodes.len() {
        let (a, b) = (&nodes[i], &nodes[(i + 1) % nodes.len()]);
        let c = [
            (a.x, a.y),
            a.h_out.unwrap_or((a.x, a.y)),
            b.h_in.unwrap_or((b.x, b.y)),
            (b.x, b.y),
        ];
        for k in 0..20 {
            let t = k as f32 / 20.0;
            let u = 1.0 - t;
            let w = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
            out.push((
                w.iter().zip(&c).map(|(w, p)| w * p.0).sum(),
                w.iter().zip(&c).map(|(w, p)| w * p.1).sum(),
            ));
        }
    }
    out
}

/// Roughness (rms of the distance from a fitted line, in screen points) of the upper side of a
/// pencil outline along y = 0 between x0 and x1.
fn upper_roughness(nodes: &[nvp_core::Node], x0: f32, x1: f32, zoom: f32) -> f32 {
    let mut cols: Vec<(f32, f32)> = Vec::new();
    let pts = outline_points(nodes);
    for k in 0..200 {
        let x = x0 + (x1 - x0) * k as f32 / 199.0;
        // The smallest y (upper side) of the outline where it crosses this column.
        let mut best = f32::MAX;
        for i in 0..pts.len() {
            let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
            if (a.0 - x) * (b.0 - x) <= 0.0 && (a.0 - b.0).abs() > 1e-6 {
                let t = (x - a.0) / (b.0 - a.0);
                best = best.min(a.1 + (b.1 - a.1) * t);
            }
        }
        if best < f32::MAX {
            cols.push((x, best));
        }
    }
    let m = cols.len() as f32;
    let (mx, my) = cols
        .iter()
        .fold((0.0, 0.0), |(a, b), p| (a + p.0 / m, b + p.1 / m));
    let (sxy, sxx) = cols.iter().fold((0.0, 0.0), |(a, b), p| {
        (a + (p.0 - mx) * (p.1 - my), b + (p.0 - mx) * (p.0 - mx))
    });
    let k = sxy / sxx.max(1e-9);
    (cols
        .iter()
        .map(|p| (p.1 - my - k * (p.0 - mx)).powi(2))
        .sum::<f32>()
        / m)
        .sqrt()
        * zoom
}

#[test]
fn a_pencil_line_with_pen_pressure_has_smooth_sides() {
    // A shaky hand along y = 0 (canvas), seen at 400 %: points every 2 screen points with a
    // wobble of about 1.5 screen points across and a noisy pressure, as the trail gives them.
    let zoom = 4.0;
    let mut seed = 99u64;
    let mut rnd = || {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((seed >> 33) as f32 / (1u64 << 31) as f32) - 0.5
    };
    let mut points = Vec::new();
    let mut pressure = Vec::new();
    for i in 0..150 {
        let x = i as f32 * 2.0 / zoom;
        let wobble = (i as f32 * 0.9).sin() * 1.0 + rnd() * 1.0;
        points.push((x, wobble / zoom));
        pressure.push((0.6 + rnd() * 0.08).clamp(0.0, 1.0));
    }
    let size = 12.0 / zoom;
    let smooth = crate::settings::Settings::default().pencil_smooth;
    let tolerance = crate::vectorui::pencil_tolerance(smooth, zoom);
    // What the program did before: the sides straight from the hand's points, fitted to 0.6.
    let old = {
        let n = pressure.len();
        let even: Vec<f32> = (0..n)
            .map(|i| {
                let (a, b) = (i.saturating_sub(2), (i + 2).min(n - 1));
                pressure[a..=b].iter().sum::<f32>() / (b - a + 1) as f32
            })
            .collect();
        let half: Vec<f32> = even.iter().map(|p| size / 2.0 * (0.1 + 0.9 * p)).collect();
        nvp_vector::fit_curve(
            &nvp_vector::variable_width_outline(&points, &half),
            tolerance.min(0.6),
        )
    };
    let new = crate::vectorui::pencil_pressure_outline(
        &points,
        &pressure,
        tolerance,
        size,
        &crate::pencurve::PressureCurve::linear(),
    );
    let (x0, x1) = (points[20].0, points[129].0);
    let (before, after) = (
        upper_roughness(&old, x0, x1, zoom),
        upper_roughness(&new, x0, x1, zoom),
    );
    eprintln!("pencil with pressure, side roughness (screen points): {before:.2} -> {after:.2}");
    assert!(after < 0.5 * before && after < 0.4, "{before} -> {after}");
}

#[test]
fn the_pencil_smoothing_is_the_same_on_screen_at_every_zoom() {
    for s in [0.0, 30.0, 100.0] {
        let at = |z: f32| crate::vectorui::pencil_tolerance(s, z) * z;
        assert!((at(1.0) - at(16.0)).abs() < 1e-4 && (at(0.25) - at(1.0)).abs() < 1e-4);
    }
    assert!(crate::vectorui::pencil_tolerance(100.0, 1.0) > 10.0);
    assert!(crate::vectorui::pencil_tolerance(f32::NAN, 1.0).is_finite());
}

#[test]
fn a_pencil_with_a_stamp_brush_keeps_its_stamps_when_drawn_with_a_pen() {
    let mut ui = fresh();
    pixel_layer(&mut ui);
    ui.tool = Tool::Pencil;
    ui.settings.pen_size = true;
    ui.vector_style.brush = Some(nvp_core::PathBrush::stamp(nvp_core::StampShape::Star));
    let mut d = Driver::new();
    pen_stroke(&mut d, &mut ui, 300.0, 100.0, 300.0);
    pen_stroke(&mut d, &mut ui, 300.0, 100.0, 250.0);
    let id = ui.selected.expect("a pencil shape");
    let data = ui.doc.vector(id).expect("vector");
    let stroke = data
        .stroke
        .as_ref()
        .expect("an outline, not a filled outline");
    assert!(
        matches!(stroke.brush, Some(nvp_core::PathBrush::Stamp { .. })),
        "the stamp brush is on the line"
    );
}
