//! Measuring and probing paths.

use nvp_core::{FillRule, Node, Rect, SubPath, VectorData};

/// A path turned into straight segments: `(closed, points)` per subpath.
pub type Flat = Vec<(bool, Vec<(f32, f32)>)>;

const STEPS: usize = 24;

/// The segment from `a` to `b`: handles of the two ends decide whether it is a curve.
fn segment_points(a: &Node, b: &Node, out: &mut Vec<(f32, f32)>) {
    if a.h_out.is_none() && b.h_in.is_none() {
        out.push((b.x, b.y));
        return;
    }
    let c1 = a.h_out.unwrap_or((a.x, a.y));
    let c2 = b.h_in.unwrap_or((b.x, b.y));
    for i in 1..=STEPS {
        let t = i as f32 / STEPS as f32;
        let u = 1.0 - t;
        let (w0, w1, w2, w3) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
        out.push((
            w0 * a.x + w1 * c1.0 + w2 * c2.0 + w3 * b.x,
            w0 * a.y + w1 * c1.1 + w2 * c2.1 + w3 * b.y,
        ));
    }
}

/// Straight-segment version of a shape's paths, for measuring, hit tests and previews.
pub fn flatten(data: &VectorData) -> Flat {
    data.paths
        .iter()
        .map(|p| {
            let mut pts = Vec::new();
            if let Some(first) = p.nodes.first() {
                pts.push((first.x, first.y));
            }
            for w in p.nodes.windows(2) {
                segment_points(&w[0], &w[1], &mut pts);
            }
            if p.closed && p.nodes.len() > 1 {
                segment_points(&p.nodes[p.nodes.len() - 1], &p.nodes[0], &mut pts);
            }
            (p.closed, pts)
        })
        .collect()
}

/// The box around the fill area of the shape (strokes not included), or `None` if empty.
pub fn bounds(data: &VectorData) -> Option<Rect> {
    let mut r: Option<Rect> = None;
    for (_, pts) in flatten(data) {
        for (x, y) in pts {
            r = Some(match r {
                None => Rect {
                    x0: x,
                    y0: y,
                    x1: x,
                    y1: y,
                },
                Some(b) => Rect {
                    x0: b.x0.min(x),
                    y0: b.y0.min(y),
                    x1: b.x1.max(x),
                    y1: b.y1.max(y),
                },
            });
        }
    }
    r
}

/// Winding number of `flat` around `p` (counts crossings of a ray to the right).
fn winding(flat: &Flat, p: (f32, f32)) -> i32 {
    let mut w = 0;
    for (_, pts) in flat {
        let n = pts.len();
        if n < 2 {
            continue;
        }
        for i in 0..n {
            let (a, b) = (pts[i], pts[(i + 1) % n]); // every subpath is treated as closed for fills
            if (a.1 <= p.1) != (b.1 <= p.1) {
                let t = (p.1 - a.1) / (b.1 - a.1);
                if a.0 + t * (b.0 - a.0) > p.0 {
                    w += if b.1 > a.1 { 1 } else { -1 };
                }
            }
        }
    }
    w
}

/// Whether `p` is inside the filled area of the shape.
pub fn contains(data: &VectorData, p: (f32, f32)) -> bool {
    let w = winding(&flatten(data), p);
    match data.fill_rule {
        FillRule::NonZero => w != 0,
        FillRule::EvenOdd => w % 2 != 0,
    }
}

/// Distance from `p` to the nearest point on the outline of the paths, and the index of the
/// subpath and of the segment (node) the point is on. `None` for an empty shape.
pub fn distance_to_outline(data: &VectorData, p: (f32, f32)) -> Option<(f32, usize, usize, f32)> {
    let mut best: Option<(f32, usize, usize, f32)> = None;
    for (pi, path) in data.paths.iter().enumerate() {
        let count = path.nodes.len();
        let segments = if path.closed {
            count
        } else {
            count.saturating_sub(1)
        };
        for si in 0..segments {
            let (a, b) = (&path.nodes[si], &path.nodes[(si + 1) % count]);
            let mut pts = vec![(a.x, a.y)];
            segment_points(a, b, &mut pts);
            let n = pts.len() - 1;
            for (k, w) in pts.windows(2).enumerate() {
                let (d, t) = point_segment(p, w[0], w[1]);
                // Position along the whole segment, 0..=1.
                let along = (k as f32 + t) / n as f32;
                if best.is_none_or(|(bd, ..)| d < bd) {
                    best = Some((d, pi, si, along));
                }
            }
        }
    }
    best
}

/// Distance from `p` to the segment `a`-`b` and where along it (0..=1) the nearest point is.
fn point_segment(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> (f32, f32) {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len2 = dx * dx + dy * dy;
    let t = if len2 <= f32::EPSILON {
        0.0
    } else {
        (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len2).clamp(0.0, 1.0)
    };
    let (cx, cy) = (a.0 + t * dx, a.1 + t * dy);
    ((p.0 - cx).hypot(p.1 - cy), t)
}

fn num(v: f32) -> String {
    let s = format!("{v:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-" || s == "-0" {
        "0".into()
    } else {
        s.to_string()
    }
}

/// The paths as SVG path data (`M ... C ... Z`).
pub fn path_data(paths: &[SubPath]) -> String {
    let mut out = String::new();
    for p in paths {
        let Some(first) = p.nodes.first() else {
            continue;
        };
        out.push_str(&format!("M{} {}", num(first.x), num(first.y)));
        let count = p.nodes.len();
        let segments = if p.closed { count } else { count - 1 };
        for i in 0..segments {
            let (a, b) = (&p.nodes[i], &p.nodes[(i + 1) % count]);
            if a.h_out.is_none() && b.h_in.is_none() {
                out.push_str(&format!("L{} {}", num(b.x), num(b.y)));
            } else {
                let c1 = a.h_out.unwrap_or((a.x, a.y));
                let c2 = b.h_in.unwrap_or((b.x, b.y));
                out.push_str(&format!(
                    "C{} {} {} {} {} {}",
                    num(c1.0),
                    num(c1.1),
                    num(c2.0),
                    num(c2.1),
                    num(b.x),
                    num(b.y)
                ));
            }
        }
        if p.closed {
            out.push('Z');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shapes::{ellipse, rectangle};

    fn shape(path: SubPath) -> VectorData {
        VectorData {
            paths: vec![path],
            ..VectorData::default()
        }
    }

    #[test]
    fn bounds_and_containment_of_a_rectangle_and_an_ellipse() {
        let r = shape(rectangle(10.0, 20.0, 50.0, 40.0));
        let b = bounds(&r).unwrap();
        assert_eq!((b.x0, b.y0, b.x1, b.y1), (10.0, 20.0, 50.0, 40.0));
        assert!(contains(&r, (30.0, 30.0)));
        assert!(!contains(&r, (5.0, 30.0)));
        assert!(!contains(&r, (30.0, 45.0)));

        let e = shape(ellipse(100.0, 100.0, 40.0, 20.0));
        let b = bounds(&e).unwrap();
        assert!((b.x0 - 60.0).abs() < 0.1 && (b.x1 - 140.0).abs() < 0.1);
        assert!((b.y0 - 80.0).abs() < 0.1 && (b.y1 - 120.0).abs() < 0.1);
        assert!(contains(&e, (100.0, 100.0)));
        assert!(contains(&e, (130.0, 100.0)));
        assert!(
            !contains(&e, (135.0, 112.0)),
            "the corner of the bounding box is outside"
        );
        assert!(bounds(&VectorData::default()).is_none());
    }

    #[test]
    fn even_odd_makes_a_hole_and_non_zero_does_not() {
        let mut d = shape(rectangle(0.0, 0.0, 100.0, 100.0));
        d.paths.push(rectangle(25.0, 25.0, 75.0, 75.0)); // same direction as the first
        d.fill_rule = FillRule::NonZero;
        assert!(contains(&d, (50.0, 50.0)));
        d.fill_rule = FillRule::EvenOdd;
        assert!(!contains(&d, (50.0, 50.0)), "the inner square is a hole");
        assert!(contains(&d, (10.0, 10.0)));
    }

    #[test]
    fn outline_distance_finds_the_nearest_segment() {
        let r = shape(rectangle(0.0, 0.0, 100.0, 50.0));
        let (d, path, seg, along) = distance_to_outline(&r, (60.0, -7.0)).unwrap();
        assert!((d - 7.0).abs() < 1e-4);
        assert_eq!((path, seg), (0, 0), "the top edge");
        assert!((along - 0.6).abs() < 1e-4);
        let (d, _, seg, _) = distance_to_outline(&r, (103.0, 25.0)).unwrap();
        assert!((d - 3.0).abs() < 1e-4);
        assert_eq!(seg, 1, "the right edge");
        // The closing edge of a closed path counts, an open path has no closing edge.
        let (_, _, seg, _) = distance_to_outline(&r, (-2.0, 25.0)).unwrap();
        assert_eq!(seg, 3);
        let mut open = r.clone();
        open.paths[0].closed = false;
        let (d, ..) = distance_to_outline(&open, (-2.0, 25.0)).unwrap();
        assert!(d > 20.0);
        assert!(distance_to_outline(&VectorData::default(), (0.0, 0.0)).is_none());
    }

    #[test]
    fn path_data_writes_lines_curves_and_closes() {
        let r = shape(rectangle(1.0, 2.0, 3.0, 4.0));
        assert_eq!(path_data(&r.paths), "M1 2L3 2L3 4L1 4L1 2Z");
        let e = shape(ellipse(0.0, 0.0, 10.0, 10.0));
        let d = path_data(&e.paths);
        assert!(d.starts_with("M0 -10C5.523 -10 10 -5.523 10 0"), "{d}");
        assert!(d.ends_with('Z'));
        assert_eq!(path_data(&[]), "");
    }
}
