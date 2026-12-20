//! Measurements of the edge quality. The first one asserts the edge-quality targets
//! of that document; the others print numbers and are ignored; run them with
//! `cargo test --release -p nvp-vector --test edge_quality -- --ignored --nocapture`.
//!
//! * `anti_aliasing_accuracy`: how close the coverage `nvp_vector::render` (vello_cpu exact-area
//!   edges) gives an edge pixel is to the exact area the shape covers (stratified 32 x 32 point
//!   sampling of the true geometry), and how many different coverage levels it uses on edges.
//!   The old tiny-skia coverage is printed next to it for comparison.
//! * `edges_composited_in_linear_light`: what an anti-aliased black line on white looks like on
//!   screen after the CPU reference compositor (linear light), depending on where the line sits
//!   inside the pixel grid.
//! * `detail_render_cost`: what one "detail render" (every shape drawn again at screen size, as
//!   `nvp-ui/src/detail.rs::vector_picture` does) costs in time and picture memory.

#![allow(clippy::unwrap_used)]

use nvp_core::{Document, FillRule, LayerKind, Node, Paint, StrokeStyle, SubPath, VectorData};

const W: i32 = 160;
const H: i32 = 160;

fn shape(paths: Vec<SubPath>, fill: bool, stroke: Option<StrokeStyle>) -> VectorData {
    VectorData {
        paths,
        fill: fill.then_some(Paint::Solid([0, 0, 0, 255])),
        stroke,
        fill_rule: FillRule::NonZero,
        origin: (0, 0),
        extras: Vec::new(),
        global_fill: None,
        global_stroke: None,
        overprint: false,
        repeater: None,
    }
}

fn polygon(points: &[(f64, f64)]) -> SubPath {
    SubPath {
        nodes: points
            .iter()
            .map(|p| Node::corner(p.0 as f32, p.1 as f32))
            .collect(),
        closed: true,
    }
}

/// Coverage per pixel of the canvas `W` x `H`, from a rendered shape.
fn coverage(data: &VectorData, backend: nvp_vector::RasterBackend) -> Vec<f64> {
    let r = nvp_vector::render_with(data, Some((0, 0, W, H)), backend).expect("drawn");
    let mut out = vec![0.0; (W * H) as usize];
    for y in 0..r.height as i32 {
        for x in 0..r.width as i32 {
            let (cx, cy) = (x + r.origin.0, y + r.origin.1);
            if (0..W).contains(&cx) && (0..H).contains(&cy) {
                let a = r.rgba[((y * r.width as i32 + x) * 4 + 3) as usize];
                out[(cy * W + cx) as usize] = f64::from(a) / 255.0;
            }
        }
    }
    out
}

/// Exact area coverage by 32 x 32 stratified point samples per pixel. To keep it quick, a
/// pixel whose 8 x 8 samples, and those of its eight neighbours, are all in (or all out) is
/// taken as fully in (or out); this gives the same numbers as sampling every pixel finely.
fn reference(inside: impl Fn(f64, f64) -> bool) -> Vec<f64> {
    let count = |px: i32, py: i32, n: i32| -> i32 {
        let mut c = 0;
        for j in 0..n {
            for i in 0..n {
                let x = f64::from(px) + (f64::from(i) + 0.5) / f64::from(n);
                let y = f64::from(py) + (f64::from(j) + 0.5) / f64::from(n);
                c += i32::from(inside(x, y));
            }
        }
        c
    };
    let coarse: Vec<i32> = (0..W * H).map(|i| count(i % W, i / W, 8)).collect();
    let at = |x: i32, y: i32| coarse[(y.clamp(0, H - 1) * W + x.clamp(0, W - 1)) as usize];
    let mut out = vec![0.0; (W * H) as usize];
    for py in 0..H {
        for px in 0..W {
            let c = at(px, py);
            // A thin sliver of an edge can miss every coarse sample, so a pixel next to one
            // that differs is measured finely too.
            let sure = (c == 0 || c == 64)
                && (-1..=1).all(|dy| (-1..=1).all(|dx| at(px + dx, py + dy) == c));
            out[(py * W + px) as usize] = if sure {
                f64::from(c / 64)
            } else {
                f64::from(count(px, py, 32)) / 1024.0
            };
        }
    }
    out
}

fn in_polygon(p: &[(f64, f64)], x: f64, y: f64) -> bool {
    let mut wn = 0;
    for i in 0..p.len() {
        let (x0, y0) = p[i];
        let (x1, y1) = p[(i + 1) % p.len()];
        let side = (x1 - x0) * (y - y0) - (x - x0) * (y1 - y0);
        if y0 <= y {
            if y1 > y && side > 0.0 {
                wn += 1;
            }
        } else if y1 <= y && side < 0.0 {
            wn -= 1;
        }
    }
    wn != 0
}

/// (mean, max) absolute error on edge pixels in 0..255 units, and the number of distinct
/// partial coverage levels used.
fn compare(got: &[f64], want: &[f64]) -> (f64, f64, usize) {
    let (mut sum, mut max, mut n) = (0.0f64, 0.0f64, 0);
    let mut levels = std::collections::BTreeSet::new();
    for (g, w) in got.iter().zip(want) {
        let edge = (*w > 0.0 && *w < 1.0) || (*g > 0.0 && *g < 1.0);
        if edge {
            let e = (g - w).abs() * 255.0;
            sum += e;
            max = max.max(e);
            n += 1;
            if *g > 0.0 && *g < 1.0 {
                levels.insert((g * 255.0).round() as i32);
            }
        }
    }
    (sum / f64::from(n.max(1)), max, levels.len())
}

fn rotated_square(cx: f64, cy: f64, half: f64, deg: f64) -> Vec<(f64, f64)> {
    let (s, c) = deg.to_radians().sin_cos();
    [(-half, -half), (half, -half), (half, half), (-half, half)]
        .iter()
        .map(|(x, y)| (cx + c * x - s * y, cy + s * x + c * y))
        .collect()
}

fn thin_quad(a: (f64, f64), b: (f64, f64), w: f64) -> Vec<(f64, f64)> {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let l = dx.hypot(dy);
    let (nx, ny) = (-dy / l * w / 2.0, dx / l * w / 2.0);
    vec![
        (a.0 + nx, a.1 + ny),
        (b.0 + nx, b.1 + ny),
        (b.0 - nx, b.1 - ny),
        (a.0 - nx, a.1 - ny),
    ]
}

#[test]
fn anti_aliasing_accuracy() {
    // (name, shape, exact coverage, line width when it is a thin line)
    let mut cases: Vec<(String, VectorData, Vec<f64>, Option<f64>)> = Vec::new();
    for deg in [2.0, 30.0] {
        let p = rotated_square(80.3, 80.7, 50.0, deg);
        let want = reference(|x, y| in_polygon(&p, x, y));
        cases.push((
            format!("square turned {deg} degrees"),
            shape(vec![polygon(&p)], true, None),
            want,
            None,
        ));
    }
    for (r, name) in [(60.3, "circle r 60.3"), (4.2, "dot r 4.2")] {
        let (cx, cy) = (80.4, 79.8);
        let want = reference(|x, y| (x - cx).powi(2) + (y - cy).powi(2) < r * r);
        let path = nvp_vector::ellipse(cx as f32, cy as f32, r as f32, r as f32);
        cases.push((name.into(), shape(vec![path], true, None), want, None));
    }
    for w in [1.0, 0.5, 0.25] {
        let p = thin_quad((5.0, 40.3), (155.0, 58.7), w);
        let want = reference(|x, y| in_polygon(&p, x, y));
        cases.push((
            format!("filled line {w} px wide, 7 degrees"),
            shape(vec![polygon(&p)], true, None),
            want.clone(),
            Some(w),
        ));
        // The same line as a stroke (the stroke outline is filled, no hairline mode).
        let line = nvp_vector::line(5.0, 40.3, 155.0, 58.7);
        cases.push((
            format!("stroked line {w} px wide, 7 degrees"),
            shape(
                vec![line],
                false,
                Some(StrokeStyle::solid([0, 0, 0, 255], w as f32)),
            ),
            want,
            Some(w),
        ));
    }
    eprintln!(
        "case | mean err | max err (0..255) | partial levels | ink vs exact | tiny-skia mean / max / levels"
    );
    let mut failures = Vec::new();
    for (name, data, want, line) in cases {
        let got = coverage(&data, nvp_vector::RasterBackend::Vello);
        let (mean, max, levels) = compare(&got, &want);
        let (ink, ink_ref): (f64, f64) = (got.iter().sum(), want.iter().sum());
        let old = compare(&coverage(&data, nvp_vector::RasterBackend::TinySkia), &want);
        eprintln!(
            "{name:36} | {mean:6.2} | {max:6.1} | {levels:4} | {:+.2} % | {:.2} / {:.1} / {}",
            (ink / ink_ref - 1.0) * 100.0,
            old.0,
            old.1,
            old.2
        );
        // Targets: mean <= 1.5, max <= 6 of 255, and >= 150
        // partial levels. A line w px wide can only reach coverage w, so it can use at most
        // about w x 255 levels; lines need 120 x w (135 / 73 / 39 measured).
        let min_levels = match line {
            Some(w) => (120.0 * w) as usize,
            None if name.starts_with("dot") => 0,
            None => 150,
        };
        if mean > 1.5 || max > 6.0 || levels < min_levels {
            failures.push(format!(
                "{name}: mean {mean:.2}, max {max:.1}, levels {levels} (need {min_levels})"
            ));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

fn linear_to_srgb(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

#[test]
#[ignore]
fn edges_composited_in_linear_light() {
    // A black vertical line one pixel wide over white, at whole and half-pixel positions, through
    // the CPU reference compositor (the GPU compositor matches it). "Ink" = the sum over a row
    // of (1 - displayed sRGB value); an exactly aligned line has ink 1.0.
    eprintln!(
        "line x | displayed sRGB values across the row | ink (linear light) | ink (blended as encoded values)"
    );
    for x0 in [10.0f32, 10.25, 10.5] {
        let mut doc = Document::new(24, 4, 72.0);
        let bg = doc.add_layer(None, "white", LayerKind::Pixel).unwrap();
        doc.pixels_mut(bg)
            .unwrap()
            .fill_rect(0, 0, 24, 4, [255, 255, 255, 255]);
        let data = shape(
            vec![nvp_vector::rectangle(x0, -1.0, x0 + 1.0, 5.0)],
            true,
            None,
        );
        let r = nvp_vector::render(&data, Some((0, 0, 24, 4))).unwrap();
        let id = doc.add_layer(None, "line", LayerKind::Pixel).unwrap();
        let (ox, oy) = (r.origin.0.max(0) as u32, r.origin.1.max(0) as u32);
        doc.pixels_mut(id)
            .unwrap()
            .blit_rgba8(ox, oy, r.width, r.height, &r.rgba);
        let out = nvp_raster::composite_document(&doc);
        let row: Vec<f32> = (8..14).map(|x| linear_to_srgb(out[24 + x][0])).collect();
        let ink: f32 = row.iter().map(|v| 1.0 - v).sum();
        // The coverage of the same pixels, as a renderer blending encoded values shows them.
        let cover: Vec<f32> = (8..14)
            .map(|x| {
                let (px, py) = (x - r.origin.0, 1 - r.origin.1);
                if px < 0 || py < 0 || px >= r.width as i32 || py >= r.height as i32 {
                    0.0
                } else {
                    f32::from(r.rgba[((py * r.width as i32 + px) * 4 + 3) as usize]) / 255.0
                }
            })
            .collect();
        let ink_gamma: f32 = cover.iter().sum();
        let shown: Vec<String> = row.iter().map(|v| format!("{v:.3}")).collect();
        eprintln!("{x0:5} | {} | {ink:.3} | {ink_gamma:.3}", shown.join(" "));
    }
}

#[test]
#[ignore]
fn detail_render_cost() {
    // A screen-sized detail render (2400 x 1500 physical pixels, a 1600 x 1000 point canvas at
    // 1.5x) of 1400 small logos plus 40 shapes that cover most of the view, at 4x.
    let (tw, th) = (2400, 1500);
    let mut shapes = Vec::new();
    for i in 0..1400 {
        let (x, y) = ((i % 50) as f32 * 12.0, (i / 50) as f32 * 13.0);
        shapes.push(shape(
            vec![nvp_vector::star(x + 5.0, y + 5.0, 4.5, 2.0, 5, 0.0)],
            true,
            None,
        ));
    }
    for i in 0..40 {
        let k = i as f32 * 3.0;
        shapes.push(shape(
            vec![nvp_vector::ellipse(300.0 + k, 190.0, 290.0, 180.0)],
            true,
            Some(StrokeStyle::solid([0, 0, 0, 255], 2.0)),
        ));
    }
    for (what, part) in [
        ("1400 small stars", &shapes[..1400]),
        ("40 large ellipses", &shapes[1400..]),
    ] {
        for scale in [1.5f32, 4.0] {
            let t = std::time::Instant::now();
            let mut bytes = 0usize;
            let mut drawn = 0;
            for s in part {
                let moved =
                    s.transformed(nvp_core::Transform::scale_about(scale, scale, (0.0, 0.0)));
                if let Ok(r) = nvp_vector::render(&moved, Some((0, 0, tw, th))) {
                    bytes += r.rgba.len();
                    drawn += 1;
                }
            }
            eprintln!(
                "{what}: {drawn} drawn at {scale}x into {tw} x {th}: {:?}, pictures {} MB (one thread)",
                t.elapsed(),
                bytes / 1_000_000
            );
        }
    }
}
