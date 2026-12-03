//! "Pathfinder" operations on a stack of shapes (bottom first): Divide, Trim, Merge, Crop,
//! Outline and Minus Back. They work on the arrangement of the shapes (`builder.rs`): every
//! region knows which shapes cover it, and the topmost one decides its look.

use nvp_core::{FillRule, Paint, StrokeStyle, SubPath, VectorData};

use crate::boolean::{BoolOp, combine};
use crate::builder::{arrangement, hole_flags, shape_of, union_regions};
use crate::nodeops::{OffsetJoin, offset_path};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pathfinder {
    /// Cut all shapes into the pieces their outlines make; each piece keeps the look of the
    /// topmost shape that covers it.
    Divide,
    /// Remove the parts of lower shapes that are hidden by shapes above them (strokes are dropped).
    Trim,
    /// Trim, then join the pieces of neighbouring shapes that have the same solid fill.
    Merge,
    /// Keep only what lies inside the topmost shape; that shape itself disappears.
    Crop,
    /// Turn fills into strokes of the same colour (no geometry changes).
    Outline,
    /// The topmost shape with everything behind it cut away.
    MinusBack,
}

impl Pathfinder {
    pub const ALL: [Pathfinder; 6] = [
        Pathfinder::Divide,
        Pathfinder::Trim,
        Pathfinder::Merge,
        Pathfinder::Crop,
        Pathfinder::Outline,
        Pathfinder::MinusBack,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Pathfinder::Divide => "Divide",
            Pathfinder::Trim => "Trim",
            Pathfinder::Merge => "Merge",
            Pathfinder::Crop => "Crop",
            Pathfinder::Outline => "Outline",
            Pathfinder::MinusBack => "Minus Back",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Pathfinder::Divide => "Cut the shapes into the pieces their outlines make",
            Pathfinder::Trim => "Remove the hidden parts of the lower shapes",
            Pathfinder::Merge => "Trim, then join touching pieces with the same colour",
            Pathfinder::Crop => "Keep only what is inside the topmost shape",
            Pathfinder::Outline => "Turn the fills into lines of the same colour",
            Pathfinder::MinusBack => "The topmost shape with everything behind it cut away",
        }
    }

    /// The name used by the agent API.
    pub fn id(self) -> &'static str {
        match self {
            Pathfinder::Divide => "divide",
            Pathfinder::Trim => "trim",
            Pathfinder::Merge => "merge",
            Pathfinder::Crop => "crop",
            Pathfinder::Outline => "outline",
            Pathfinder::MinusBack => "minus_back",
        }
    }

    pub fn from_id(id: &str) -> Option<Pathfinder> {
        Self::ALL.into_iter().find(|p| p.id() == id)
    }
}

/// One shape of the result. `source` is the input shape whose look (and place in the stack)
/// it has.
#[derive(Clone, Debug)]
pub struct Piece {
    pub data: VectorData,
    pub source: usize,
}

fn with_paths(look: &VectorData, paths: Vec<SubPath>, keep_stroke: bool) -> VectorData {
    let mut d = look.clone();
    d.paths = paths;
    d.fill_rule = FillRule::EvenOdd;
    if !keep_stroke {
        d.stroke = None;
    }
    d
}

fn filled(d: &VectorData) -> bool {
    d.fill.is_some()
}

/// Runs `op` over `shapes` (bottom first). Every shape must be filled except for `Outline`.
/// The result is in stacking order, bottom first.
#[allow(clippy::needless_range_loop)] // the loop index is a shape number, not just an element
pub fn pathfinder(shapes: &[VectorData], op: Pathfinder) -> Result<Vec<Piece>, String> {
    if shapes.len() < 2 && op != Pathfinder::Outline {
        return Err("select two or more shapes".into());
    }
    if shapes.is_empty() {
        return Err("select a shape".into());
    }
    if op != Pathfinder::Outline && shapes.iter().any(|s| !filled(s)) {
        return Err("only filled shapes can be used (turn the fill on first)".into());
    }
    let mut out: Vec<Piece> = Vec::new();
    match op {
        Pathfinder::Outline => {
            for (i, s) in shapes.iter().enumerate() {
                let Some(fill) = &s.fill else { continue };
                let colour = match fill {
                    Paint::Solid(c) => *c,
                    Paint::Pattern(_) => [0, 0, 0, 255],
                    Paint::Linear { stops, .. } | Paint::Radial { stops, .. } => {
                        stops.first().map_or([0, 0, 0, 255], |s| s.color)
                    }
                };
                let mut d = s.clone();
                let width = s.stroke.as_ref().map_or(1.0, |st| st.width.max(0.25));
                let mut stroke = s
                    .stroke
                    .clone()
                    .unwrap_or_else(|| StrokeStyle::solid(colour, width));
                stroke.paint = Paint::Solid(colour);
                d.fill = None;
                d.stroke = Some(stroke);
                out.push(Piece { data: d, source: i });
            }
            if out.is_empty() {
                return Err("no filled shape to outline".into());
            }
        }
        Pathfinder::MinusBack => {
            let top = shapes.len() - 1;
            let mut acc = shapes[top].clone();
            for lower in &shapes[..top] {
                match combine(&acc, lower, BoolOp::Subtract) {
                    Ok(p) => acc = with_paths(&shapes[top], p, true),
                    Err(crate::BoolError::EmptyResult) => {
                        return Err("nothing is left of the top shape".into());
                    }
                    Err(crate::BoolError::NothingToCombine) => {}
                    Err(e) => return Err(format!("cannot combine the shapes: {e}")),
                }
            }
            out.push(Piece {
                data: with_paths(&shapes[top], acc.paths, true),
                source: top,
            });
        }
        Pathfinder::Divide | Pathfinder::Trim | Pathfinder::Merge | Pathfinder::Crop => {
            let regions = arrangement(shapes);
            if regions.is_empty() {
                return Err("the shapes have no area".into());
            }
            let crop_top = shapes.len() - 1;
            match op {
                Pathfinder::Divide => {
                    for r in &regions {
                        out.push(Piece {
                            data: with_paths(&shapes[r.top()], r.paths.clone(), true),
                            source: r.top(),
                        });
                    }
                }
                Pathfinder::Crop => {
                    // Per remaining shape: the regions that lie inside the top shape and show it.
                    for i in 0..crop_top {
                        let parts: Vec<&crate::Region> = regions
                            .iter()
                            .filter(|r| {
                                r.members.contains(&crop_top)
                                    && r.members.iter().copied().filter(|&m| m != crop_top).max()
                                        == Some(i)
                            })
                            .collect();
                        if !parts.is_empty() {
                            out.push(Piece {
                                data: with_paths(&shapes[i], union_regions(&parts), true),
                                source: i,
                            });
                        }
                    }
                    if out.is_empty() {
                        return Err("nothing lies inside the top shape".into());
                    }
                }
                _ => {
                    // Trim: shape i keeps the regions where it is the topmost.
                    for i in 0..shapes.len() {
                        let parts: Vec<&crate::Region> =
                            regions.iter().filter(|r| r.top() == i).collect();
                        if !parts.is_empty() {
                            out.push(Piece {
                                data: with_paths(&shapes[i], union_regions(&parts), false),
                                source: i,
                            });
                        }
                    }
                    if op == Pathfinder::Merge {
                        out = merge_same_fill(out, shapes);
                    }
                }
            }
        }
    }
    if out.is_empty() {
        return Err("nothing is left".into());
    }
    Ok(out)
}

/// Joins the pieces that have exactly the same solid fill into one (placed at the highest source).
fn merge_same_fill(pieces: Vec<Piece>, shapes: &[VectorData]) -> Vec<Piece> {
    let mut out: Vec<Piece> = Vec::new();
    for p in pieces {
        let same = match &p.data.fill {
            Some(Paint::Solid(c)) => out
                .iter()
                .position(|q| q.data.fill == Some(Paint::Solid(*c))),
            _ => None,
        };
        match same {
            Some(at) => {
                let q = &out[at];
                let joined = combine(
                    &shape_of(q.data.paths.clone()),
                    &shape_of(p.data.paths.clone()),
                    BoolOp::Union,
                );
                let paths = joined.unwrap_or_else(|_| {
                    let mut all = q.data.paths.clone();
                    all.extend(p.data.paths.clone());
                    all
                });
                let source = q.source.max(p.source);
                out[at] = Piece {
                    data: with_paths(&shapes[source], paths, false),
                    source,
                };
            }
            None => out.push(p),
        }
    }
    out.sort_by_key(|p| p.source);
    out
}

/// Concentric copies of a shape's outline: step `k` (1..=`steps`) is moved out by `k * distance`
/// (in by that much when `distance` is negative). Holes move the other way, so a ring's inner
/// edge shrinks while its outer edge grows. Copies that collapse are left out, and so is
/// everything after the first one that vanished.
pub fn contour(
    shape: &VectorData,
    steps: usize,
    distance: f32,
    join: OffsetJoin,
) -> Vec<Vec<SubPath>> {
    if !distance.is_finite() || distance == 0.0 {
        return Vec::new();
    }
    let holes = hole_flags(&shape.paths);
    let mut out = Vec::new();
    for k in 1..=steps.min(100) {
        let d = distance * k as f32;
        let mut paths = Vec::new();
        for (p, &hole) in shape.paths.iter().zip(&holes) {
            if p.closed {
                paths.extend(offset_path(p, if hole { -d } else { d }, join));
            }
        }
        if paths.is_empty() {
            break;
        }
        out.push(paths);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{contains, ellipse, rectangle};

    fn solid(p: SubPath, c: [u8; 4]) -> VectorData {
        VectorData {
            paths: vec![p],
            fill: Some(Paint::Solid(c)),
            ..VectorData::default()
        }
    }

    const RED: [u8; 4] = [255, 0, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];

    fn stack() -> Vec<VectorData> {
        vec![
            solid(rectangle(0.0, 0.0, 100.0, 100.0), RED),
            solid(rectangle(50.0, 50.0, 150.0, 150.0), BLUE),
        ]
    }

    fn at(p: &Piece, pt: (f32, f32)) -> bool {
        contains(&p.data, pt)
    }

    #[test]
    fn divide_gives_three_pieces_with_the_look_of_the_topmost_shape() {
        let r = pathfinder(&stack(), Pathfinder::Divide).unwrap();
        assert_eq!(r.len(), 3);
        let overlap = r.iter().find(|p| at(p, (75.0, 75.0))).unwrap();
        assert_eq!(overlap.data.fill, Some(Paint::Solid(BLUE)));
        assert_eq!(overlap.source, 1);
        let lower = r.iter().find(|p| at(p, (10.0, 10.0))).unwrap();
        assert_eq!(lower.data.fill, Some(Paint::Solid(RED)));
    }

    #[test]
    fn trim_cuts_the_hidden_part_of_the_lower_shape() {
        let r = pathfinder(&stack(), Pathfinder::Trim).unwrap();
        assert_eq!(r.len(), 2);
        let red = r.iter().find(|p| p.source == 0).unwrap();
        assert!(at(red, (10.0, 10.0)) && !at(red, (75.0, 75.0)));
        let blue = r.iter().find(|p| p.source == 1).unwrap();
        assert!(at(blue, (75.0, 75.0)) && at(blue, (140.0, 140.0)));
        assert!(red.data.stroke.is_none());
    }

    #[test]
    fn merge_joins_same_coloured_pieces_but_not_different_ones() {
        let mut s = stack();
        assert_eq!(pathfinder(&s, Pathfinder::Merge).unwrap().len(), 2);
        s[1].fill = Some(Paint::Solid(RED));
        let r = pathfinder(&s, Pathfinder::Merge).unwrap();
        assert_eq!(r.len(), 1, "same colour becomes one shape");
        assert!(at(&r[0], (10.0, 10.0)) && at(&r[0], (140.0, 140.0)) && at(&r[0], (75.0, 75.0)));
        assert!(!at(&r[0], (140.0, 10.0)));
    }

    #[test]
    fn crop_keeps_what_is_inside_the_top_shape() {
        let s = vec![
            solid(rectangle(0.0, 0.0, 100.0, 100.0), RED),
            solid(ellipse(100.0, 100.0, 60.0, 60.0), BLUE),
        ];
        let r = pathfinder(&s, Pathfinder::Crop).unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].source, 0);
        assert!(at(&r[0], (90.0, 90.0)));
        assert!(!at(&r[0], (10.0, 10.0)), "outside the circle");
        assert!(!at(&r[0], (130.0, 130.0)), "outside the rectangle");
        // Nothing overlaps: nothing is left.
        let far = vec![
            solid(rectangle(0.0, 0.0, 10.0, 10.0), RED),
            solid(rectangle(50.0, 50.0, 60.0, 60.0), BLUE),
        ];
        assert!(pathfinder(&far, Pathfinder::Crop).is_err());
    }

    #[test]
    fn minus_back_cuts_everything_behind_out_of_the_top_shape() {
        let r = pathfinder(&stack(), Pathfinder::MinusBack).unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].source, 1);
        assert!(at(&r[0], (140.0, 140.0)) && !at(&r[0], (75.0, 75.0)));
        // Completely covered: nothing remains.
        let covered = vec![
            solid(rectangle(0.0, 0.0, 100.0, 100.0), RED),
            solid(rectangle(10.0, 10.0, 20.0, 20.0), BLUE),
        ];
        assert!(pathfinder(&covered, Pathfinder::MinusBack).is_err());
    }

    #[test]
    fn outline_turns_fills_into_strokes_and_bad_input_is_refused() {
        let r = pathfinder(&stack(), Pathfinder::Outline).unwrap();
        assert_eq!(r.len(), 2);
        assert!(r[0].data.fill.is_none());
        assert_eq!(r[0].data.stroke.as_ref().unwrap().paint, Paint::Solid(RED));
        let mut s = stack();
        s[0].fill = None;
        assert!(pathfinder(&s, Pathfinder::Trim).is_err());
        assert!(pathfinder(&s[..1], Pathfinder::Divide).is_err());
        assert!(pathfinder(&[], Pathfinder::Outline).is_err());
        assert_eq!(
            Pathfinder::from_id("minus_back"),
            Some(Pathfinder::MinusBack)
        );
    }

    #[test]
    fn contour_makes_concentric_copies_and_ring_holes_move_the_other_way() {
        let rect = solid(rectangle(0.0, 0.0, 100.0, 100.0), RED);
        let out = contour(&rect, 3, 10.0, OffsetJoin::Miter(4.0));
        assert_eq!(out.len(), 3);
        let shape = |i: usize| shape_of(out[i].clone());
        assert!(contains(&shape(0), (-8.0, 50.0)) && !contains(&shape(0), (-12.0, 50.0)));
        assert!(contains(&shape(2), (-28.0, 50.0)) && !contains(&shape(2), (-32.0, 50.0)));
        // Inward copies collapse after a few steps: no more than fit.
        let inward = contour(&rect, 20, -10.0, OffsetJoin::Miter(4.0));
        assert!(!inward.is_empty() && inward.len() < 20, "{}", inward.len());
        // A ring: outer edge grows, inner edge (the hole) shrinks.
        let ring = VectorData {
            paths: vec![
                rectangle(0.0, 0.0, 200.0, 200.0),
                rectangle(60.0, 60.0, 140.0, 140.0),
            ],
            ..VectorData::default()
        };
        let out = contour(&ring, 1, 10.0, OffsetJoin::Miter(4.0));
        assert_eq!(out.len(), 1);
        let s = shape_of(out[0].clone());
        assert!(contains(&s, (-5.0, 100.0)), "outer edge moved out");
        assert!(
            contains(&s, (66.0, 100.0)),
            "hole edge moved in (ring got thicker)"
        );
        assert!(!contains(&s, (100.0, 100.0)));
        assert!(contour(&rect, 3, 0.0, OffsetJoin::Round).is_empty());
        assert!(contour(&rect, 3, f32::NAN, OffsetJoin::Round).is_empty());
    }
}
