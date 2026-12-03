//! How straight a pen stroke comes out. Synthetic pen reports (a hand with tremor, sensor noise
//! and a wobbling pressure, mapped to the screen like a tablet that covers a two-monitor layout,
//! so the hand's noise is more than twice as large across than up and down) go through the real
//! code: `tablet::apply_samples` (with `PenFilter`), `Xf::to_doc`, `canvas::dab_for` and
//! `StrokePath::feed`. The edges of the stroke are the envelope of its round dabs; their
//! roughness is measured in screen points after a straight line is fitted to them.
//!
//! `cargo test -p nvp-ui pensmooth -- --nocapture` prints the table.

use super::*;
use crate::canvas::Xf;
use crate::tablet::{PenSample, PenState};

/// SplitMix64, for repeatable noise.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 40) as f32 / (1u64 << 24) as f32
    }

    fn gauss(&mut self) -> f32 {
        let (u, v) = (self.next().max(1e-7), self.next());
        (-2.0 * u.ln()).sqrt() * (std::f32::consts::TAU * v).cos()
    }
}

/// A hand on a tablet, in millimetres on the tablet; `scale` is screen points per millimetre
/// (x, y).
#[derive(Clone, Copy)]
struct Hand {
    scale: (f32, f32),
    /// Root mean square of the 8-12 Hz tremor, per axis (mm).
    tremor: f32,
    /// Sensor noise per report (mm).
    noise: f32,
    /// Mean pressure and its noise per report.
    pressure: f32,
    pressure_noise: f32,
}

/// A 16:10 tablet (216 x 135 mm) over a 5120 x 1440 point layout, as on a two-monitor desk.
const STEADY: Hand = Hand {
    scale: (5120.0 / 216.0, 1440.0 / 135.0),
    tremor: 0.04,
    noise: 0.01,
    pressure: 0.55,
    pressure_noise: 0.02,
};

const RATE: f32 = 200.0;

/// The reports of a straight stroke from `from` along `dir` (unit), `length` points at `speed`
/// points a second, as the tablet sends them: down at the first, up after the last.
fn straight(
    from: egui::Pos2,
    dir: (f32, f32),
    length: f32,
    speed: f32,
    hand: Hand,
    seed: u64,
) -> Vec<PenSample> {
    let mut rng = Rng(seed);
    let waves: Vec<(f32, f32, f32, f32)> = (0..3)
        .map(|_| {
            (
                8.0 + 4.0 * rng.next(),
                rng.next() * std::f32::consts::TAU,
                8.0 + 4.0 * rng.next(),
                rng.next() * std::f32::consts::TAU,
            )
        })
        .collect();
    let amp = hand.tremor * (2.0f32 / 3.0).sqrt();
    let n = (length / speed * RATE).ceil() as usize + 1;
    let mut out = Vec::new();
    for i in 0..n {
        let t = i as f32 / RATE;
        let s = (speed * t).min(length);
        let (mut tx, mut ty) = (0.0, 0.0);
        for &(fx, px, fy, py) in &waves {
            tx += amp * (std::f32::consts::TAU * fx * t + px).sin();
            ty += amp * (std::f32::consts::TAU * fy * t + py).sin();
        }
        tx += hand.noise * rng.gauss();
        ty += hand.noise * rng.gauss();
        let pressure = (hand.pressure + hand.pressure_noise * rng.gauss()).clamp(0.05, 1.0);
        out.push(sample(
            from.x + dir.0 * s + tx * hand.scale.0,
            from.y + dir.1 * s + ty * hand.scale.1,
            pressure,
            true,
            (t * 1000.0).round() as u32 + 1000,
        ));
    }
    let last = *out.last().expect("reports");
    out.push(PenSample {
        down: false,
        pressure: 0.0,
        time: last.time + 5,
        ..last
    });
    out
}

fn sample(x: f32, y: f32, pressure: f32, down: bool, time: u32) -> PenSample {
    PenSample {
        x,
        y,
        pressure,
        down,
        near: true,
        eraser: false,
        tilt: (0.0, 0.0),
        barrel: 0,
        time,
    }
}

/// One dab as laid: centre (canvas pixels), its radius, and the radius it would have had before
/// the size was carried gradually from one report to the next (the report's own).
struct Laid {
    x: f32,
    y: f32,
    r: f32,
    r_step: f32,
}

const MIDDLE: egui::Pos2 = egui::pos2(500.0, 450.0);

fn xf(zoom: f32) -> Xf {
    Xf {
        center: MIDDLE,
        zoom,
        rotation: 0.0,
        doc_size: (4000.0, 4000.0),
    }
}

/// Runs the reports through the program's pen path, `frame_hz` frames a second.
fn lay(reports: &[PenSample], frame_hz: f32, strength: f32, zoom: f32, radius: f32) -> Vec<Laid> {
    let settings = crate::settings::Settings::default();
    let brush = nvp_raster::Brush {
        radius,
        hardness: 1.0,
        ..Default::default()
    };
    let mut pen = PenState::default();
    let mut filter = PenFilter::new(strength);
    let mut path = nvp_raster::StrokePath::with_style(nvp_raster::BrushStyle::default());
    let xf = xf(zoom);
    let mut out = Vec::new();
    let t0 = reports.first().map_or(0, |s| s.time);
    let mut frame = 0usize;
    let mut i = 0;
    let mut last = None;
    while i < reports.len() {
        frame += 1;
        let until = t0 as f32 + frame as f32 * 1000.0 / frame_hz;
        let mut chunk = Vec::new();
        while i < reports.len() && (reports[i].time as f32) < until {
            chunk.push(reports[i]);
            i += 1;
        }
        crate::tablet::apply_samples(&mut pen, &mut filter, &chunk, 1.0, egui::Modifiers::NONE);
        for p in pen.trail.iter().filter(|p| p.down) {
            let (x, y) = xf.to_doc(p.pos);
            let b = crate::canvas::dab_for(&settings, &brush, p);
            for d in path.feed(&b, x, y) {
                out.push(Laid {
                    x: d.x,
                    y: d.y,
                    r: d.brush.radius,
                    r_step: b.radius,
                });
            }
            last = Some(b);
        }
    }
    if let Some(b) = last {
        for d in path.release(&b) {
            out.push(Laid {
                x: d.x,
                y: d.y,
                r: d.brush.radius,
                r_step: b.radius,
            });
        }
    }
    out
}

/// Roughness of both edges of a stroke along `dir`: (root mean square, largest) distance of the
/// edge from the straight line fitted to it, in screen points. `step` = the old way (each dab as
/// big as its own report says).
fn roughness(dabs: &[Laid], dir: (f32, f32), zoom: f32, step: bool) -> (f32, f32) {
    let n = (-dir.1, dir.0);
    let Some(first) = dabs.first() else {
        return (f32::NAN, f32::NAN);
    };
    let local: Vec<(f32, f32, f32)> = dabs
        .iter()
        .map(|d| {
            let (dx, dy) = (d.x - first.x, d.y - first.y);
            (
                dx * dir.0 + dy * dir.1,
                dx * n.0 + dy * n.1,
                if step { d.r_step } else { d.r },
            )
        })
        .collect();
    let (s0, s1) = local
        .iter()
        .fold((f32::MAX, f32::MIN), |(a, b), d| (a.min(d.0), b.max(d.0)));
    let span = s1 - s0;
    let (from, to) = (s0 + span * 0.1, s1 - span * 0.1);
    let samples = 600;
    let mut worst = (0.0f32, 0.0f32);
    for side in [1.0f32, -1.0] {
        let mut edge = Vec::new();
        for k in 0..=samples {
            let s = from + (to - from) * k as f32 / samples as f32;
            let e = local
                .iter()
                .filter(|d| (s - d.0).abs() < d.2)
                .map(|d| side * d.1 + (d.2 * d.2 - (s - d.0) * (s - d.0)).sqrt())
                .fold(f32::MIN, f32::max);
            if e > f32::MIN {
                edge.push((s, e));
            }
        }
        // Least-squares line, then the distances from it.
        let m = edge.len() as f32;
        let (sx, sy) = edge.iter().fold((0.0, 0.0), |(a, b), p| (a + p.0, b + p.1));
        let (mx, my) = (sx / m, sy / m);
        let (sxy, sxx) = edge.iter().fold((0.0, 0.0), |(a, b), p| {
            (a + (p.0 - mx) * (p.1 - my), b + (p.0 - mx) * (p.0 - mx))
        });
        let k = if sxx > 0.0 { sxy / sxx } else { 0.0 };
        let res: Vec<f32> = edge.iter().map(|p| p.1 - (my + k * (p.0 - mx))).collect();
        let rms = (res.iter().map(|r| r * r).sum::<f32>() / m).sqrt();
        let max = res.iter().fold(0.0f32, |a, r| a.max(r.abs()));
        worst = (worst.0.max(rms), worst.1.max(max));
    }
    (worst.0 * zoom, worst.1 * zoom)
}

const DIRECTIONS: [(&str, (f32, f32)); 3] = [
    ("vertical", (0.0, 1.0)),
    ("horizontal", (1.0, 0.0)),
    (
        "diagonal",
        (
            std::f32::consts::FRAC_1_SQRT_2,
            std::f32::consts::FRAC_1_SQRT_2,
        ),
    ),
];

/// Brush radius in canvas pixels for a zoom: about 24 screen points, at least 2 pixels.
fn radius_for(zoom: f32) -> f32 {
    (24.0 / zoom).max(2.0)
}

/// (before, after) roughness of slow, careful strokes: before = no smoothing and dab sizes that
/// step from report to report (the program until now), after = the default smoothing.
fn measure(dir: (f32, f32), zoom: f32, frame_hz: f32, seed: u64) -> ((f32, f32), (f32, f32)) {
    let from = egui::pos2(MIDDLE.x - dir.0 * 150.0, MIDDLE.y - dir.1 * 150.0);
    let reports = straight(from, dir, 300.0, 120.0, STEADY, seed);
    let r = radius_for(zoom);
    let before = roughness(&lay(&reports, frame_hz, 0.0, zoom, r), dir, zoom, true);
    let after = roughness(
        &lay(&reports, frame_hz, DEFAULT_STRENGTH, zoom, r),
        dir,
        zoom,
        false,
    );
    (before, after)
}

#[test]
fn slow_pen_strokes_come_out_straight_at_every_zoom_and_frame_rate() {
    eprintln!("edge roughness, screen points (rms / max), before -> after:");
    for (name, dir) in DIRECTIONS {
        for zoom in [1.0f32, 4.0, 16.0] {
            for hz in [60.0f32, 144.0] {
                let (b, a) = measure(dir, zoom, hz, 7 + zoom as u64);
                eprintln!(
                    "  {name:10} {:5.0} % {hz:3.0} Hz: {:.2} / {:.2} -> {:.2} / {:.2}",
                    zoom * 100.0,
                    b.0,
                    b.1,
                    a.0,
                    a.1
                );
                assert!(
                    a.0 <= 0.5 * b.0,
                    "{name} at {zoom}x: smoothing should halve the roughness ({b:?} -> {a:?})"
                );
                assert!(
                    a.0 < 0.6 && a.1 < 2.0,
                    "{name} at {zoom}x, {hz} Hz: edges still rough: {a:?}"
                );
            }
        }
    }
}

#[test]
fn how_the_pen_reports_are_grouped_into_frames_changes_nothing() {
    let reports = straight(
        egui::pos2(500.0, 300.0),
        (0.0, 1.0),
        300.0,
        150.0,
        STEADY,
        3,
    );
    for strength in [0.0, DEFAULT_STRENGTH, 1.0] {
        let a = lay(&reports, 60.0, strength, 4.0, 6.0);
        let b = lay(&reports, 144.0, strength, 4.0, 6.0);
        assert_eq!(a.len(), b.len());
        for (p, q) in a.iter().zip(&b) {
            assert_eq!((p.x, p.y, p.r), (q.x, q.y, q.r));
        }
    }
}

#[test]
fn a_noisy_pressure_no_longer_makes_the_dab_size_wobble() {
    let hand = Hand {
        tremor: 0.0,
        noise: 0.0,
        ..STEADY
    };
    let reports = straight(egui::pos2(500.0, 300.0), (0.0, 1.0), 300.0, 120.0, hand, 11);
    let spread = |dabs: &[Laid], step: bool| {
        let rs: Vec<f32> = dabs[dabs.len() / 10..dabs.len() * 9 / 10]
            .iter()
            .map(|d| if step { d.r_step } else { d.r })
            .collect();
        let mean = rs.iter().sum::<f32>() / rs.len() as f32;
        (rs.iter().map(|r| (r - mean) * (r - mean)).sum::<f32>() / rs.len() as f32).sqrt() / mean
    };
    let before = spread(&lay(&reports, 60.0, 0.0, 1.0, 20.0), true);
    let after = spread(&lay(&reports, 60.0, DEFAULT_STRENGTH, 1.0, 20.0), false);
    eprintln!(
        "dab size spread: {:.2} % -> {:.2} %",
        before * 100.0,
        after * 100.0
    );
    assert!(after < 0.4 * before, "{before} -> {after}");
}

#[test]
fn fast_curves_are_hardly_delayed_and_the_stroke_ends_where_the_pen_did() {
    // A circle of 80 points radius drawn in 0.4 s (1250 points a second), no noise.
    let c = egui::pos2(500.0, 450.0);
    let r = 80.0;
    let n = (0.4 * RATE) as usize;
    let mut reports: Vec<PenSample> = (0..=n)
        .map(|i| {
            let a = i as f32 / n as f32 * std::f32::consts::TAU * 0.9;
            sample(
                c.x + r * a.cos(),
                c.y + r * a.sin(),
                0.8,
                true,
                1000 + (i as f32 * 5.0) as u32,
            )
        })
        .collect();
    let end = *reports.last().expect("reports");
    reports.push(PenSample {
        down: false,
        time: end.time + 5,
        ..end
    });
    let mut pen = PenState::default();
    let mut filter = PenFilter::new(DEFAULT_STRENGTH);
    crate::tablet::apply_samples(&mut pen, &mut filter, &reports, 1.0, egui::Modifiers::NONE);
    let drawn: Vec<egui::Pos2> = pen.trail.iter().filter(|p| p.down).map(|p| p.pos).collect();
    let off_circle = drawn
        .iter()
        .map(|p| ((p.x - c.x).hypot(p.y - c.y) - r).abs())
        .fold(0.0f32, f32::max);
    eprintln!("fast circle: furthest {off_circle:.2} points off the circle");
    assert!(off_circle < 1.5, "{off_circle}");
    let last = drawn.last().expect("points");
    assert!(
        (last.x - end.x).abs() < 1e-3 && (last.y - end.y).abs() < 1e-3,
        "the stroke ends where the pen lifted: {last:?} vs {end:?}"
    );
    assert!(!pen.down, "the pen is up again");
}

#[test]
fn smoothing_off_hands_every_report_on_unchanged() {
    let reports = straight(
        egui::pos2(500.0, 300.0),
        (0.0, 1.0),
        100.0,
        150.0,
        STEADY,
        5,
    );
    let mut pen = PenState::default();
    let mut filter = PenFilter::new(0.0);
    crate::tablet::apply_samples(&mut pen, &mut filter, &reports, 1.0, egui::Modifiers::NONE);
    assert_eq!(pen.trail.len(), reports.len());
    for (p, s) in pen.trail.iter().zip(&reports) {
        assert_eq!(
            (p.pos.x, p.pos.y, p.pressure, p.down),
            (s.x, s.y, s.pressure, s.down)
        );
    }
}

#[test]
fn hostile_reports_never_poison_the_filter() {
    let mut f = PenFilter::new(0.7);
    let p = |x: f32, y: f32| crate::tablet::PenPoint {
        pos: egui::pos2(x, y),
        pressure: 0.5,
        down: true,
        tilt: (0.0, 0.0),
    };
    let _ = f.sample(p(10.0, 10.0), 100);
    let out = f.sample(p(f32::NAN, 10.0), 100);
    assert_eq!(out.len(), 1);
    let out = f.sample(p(20.0, 10.0), 0);
    assert!(
        out.iter()
            .all(|q| q.pos.x.is_finite() && q.pos.y.is_finite())
    );
    let out = f.sample(p(30.0, 10.0), u32::MAX);
    assert!(out.iter().all(|q| q.pos.x.is_finite()));
    let mut g = PenFilter::new(f32::NAN);
    assert_eq!(g.sample(p(1.0, 2.0), 5)[0].pos, egui::pos2(1.0, 2.0));
    assert_eq!(g.sample(p(3.0, 2.0), 10)[0].pos, egui::pos2(3.0, 2.0));
}

#[test]
fn stronger_smoothing_smooths_more() {
    let (a, b, c) = (params(0.0), params(0.5), params(1.0));
    assert!(a.0 > b.0 && b.0 > c.0, "lowest cut-off falls");
    assert!(a.1 > b.1 && b.1 > c.1, "speed response falls");
    assert!(a.2 > b.2 && b.2 > c.2, "pressure cut-off falls");
}
