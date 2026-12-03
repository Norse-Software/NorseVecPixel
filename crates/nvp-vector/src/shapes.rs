//! Ready-made shapes as closed (or open) subpaths.

use nvp_core::{Node, SubPath};

/// The control point distance that makes four cubic curves a near-perfect circle.
const KAPPA: f32 = 0.552_284_8;

fn closed(nodes: Vec<Node>) -> SubPath {
    SubPath {
        nodes,
        closed: true,
    }
}

pub fn rectangle(x0: f32, y0: f32, x1: f32, y1: f32) -> SubPath {
    let (x0, x1) = (x0.min(x1), x0.max(x1));
    let (y0, y1) = (y0.min(y1), y0.max(y1));
    closed(vec![
        Node::corner(x0, y0),
        Node::corner(x1, y0),
        Node::corner(x1, y1),
        Node::corner(x0, y1),
    ])
}

/// A rectangle with quarter-circle corners of `radius` (cut down so it always fits).
pub fn rounded_rectangle(x0: f32, y0: f32, x1: f32, y1: f32, radius: f32) -> SubPath {
    let (x0, x1) = (x0.min(x1), x0.max(x1));
    let (y0, y1) = (y0.min(y1), y0.max(y1));
    let r = radius.max(0.0).min((x1 - x0) / 2.0).min((y1 - y0) / 2.0);
    if r <= 0.0 {
        return rectangle(x0, y0, x1, y1);
    }
    let k = r * KAPPA;
    // Each corner contributes two nodes: where the straight edge ends and where the next begins.
    let n = |x: f32, y: f32, hi: Option<(f32, f32)>, ho: Option<(f32, f32)>| Node {
        x,
        y,
        h_in: hi,
        h_out: ho,
        hide_edge: false,
    };
    closed(vec![
        n(x0 + r, y0, Some((x0 + r - k, y0)), None),
        n(x1 - r, y0, None, Some((x1 - r + k, y0))),
        n(x1, y0 + r, Some((x1, y0 + r - k)), None),
        n(x1, y1 - r, None, Some((x1, y1 - r + k))),
        n(x1 - r, y1, Some((x1 - r + k, y1)), None),
        n(x0 + r, y1, None, Some((x0 + r - k, y1))),
        n(x0, y1 - r, Some((x0, y1 - r + k)), None),
        n(x0, y0 + r, None, Some((x0, y0 + r - k))),
    ])
}

pub fn ellipse(cx: f32, cy: f32, rx: f32, ry: f32) -> SubPath {
    let (rx, ry) = (rx.abs(), ry.abs());
    let (kx, ky) = (rx * KAPPA, ry * KAPPA);
    closed(vec![
        Node {
            x: cx,
            y: cy - ry,
            h_in: Some((cx - kx, cy - ry)),
            h_out: Some((cx + kx, cy - ry)),
            hide_edge: false,
        },
        Node {
            x: cx + rx,
            y: cy,
            h_in: Some((cx + rx, cy - ky)),
            h_out: Some((cx + rx, cy + ky)),
            hide_edge: false,
        },
        Node {
            x: cx,
            y: cy + ry,
            h_in: Some((cx + kx, cy + ry)),
            h_out: Some((cx - kx, cy + ry)),
            hide_edge: false,
        },
        Node {
            x: cx - rx,
            y: cy,
            h_in: Some((cx - rx, cy + ky)),
            h_out: Some((cx - rx, cy - ky)),
            hide_edge: false,
        },
    ])
}

/// A regular polygon with `sides` corners (3 or more) on a circle of `radius`; `rotation` in
/// degrees turns it (0 puts the first corner straight up).
pub fn polygon(cx: f32, cy: f32, radius: f32, sides: u32, rotation: f32) -> SubPath {
    let sides = sides.clamp(3, 200);
    closed(
        (0..sides)
            .map(|i| {
                let a = (rotation - 90.0).to_radians()
                    + std::f32::consts::TAU * i as f32 / sides as f32;
                Node::corner(cx + radius * a.cos(), cy + radius * a.sin())
            })
            .collect(),
    )
}

/// A star with `points` tips; `inner` is the radius of the notches between them.
pub fn star(cx: f32, cy: f32, outer: f32, inner: f32, points: u32, rotation: f32) -> SubPath {
    let points = points.clamp(3, 100);
    closed(
        (0..points * 2)
            .map(|i| {
                let r = if i % 2 == 0 { outer } else { inner };
                let a = (rotation - 90.0).to_radians()
                    + std::f32::consts::PI * i as f32 / points as f32;
                Node::corner(cx + r * a.cos(), cy + r * a.sin())
            })
            .collect(),
    )
}

pub fn line(x0: f32, y0: f32, x1: f32, y1: f32) -> SubPath {
    SubPath {
        nodes: vec![Node::corner(x0, y0), Node::corner(x1, y1)],
        closed: false,
    }
}
