//! The planar arrangement of several shapes: the pieces ("regions") their outlines cut the plane
//! into. This is what the Shape Builder tool and the Divide / Trim / Merge / Crop operations work
//! on.
//!
//! Method (textbook "overlay by signature"): the first shape is one atom; every further shape
//! splits each atom into "inside it" and "outside it" with the boolean operations of
//! `flo_curves` (see `boolean.rs`), and what lies outside every atom so far becomes a new atom.
//! Each atom is then cut into its connected faces by nesting the closed paths it is made of
//! (outer boundary at even depth, holes at odd depth). Curves stay curves. All library calls go
//! through `boolean::combine`, which guards against panics, so odd input gives fewer regions,
//! never a crash.

use nvp_core::{FillRule, SubPath, VectorData};

use crate::boolean::{BoolError, BoolOp, combine};
use crate::geometry::{contains, flatten};

/// Most shapes and regions handled at once (the work grows with their product).
pub const MAX_SHAPES: usize = 32;
pub const MAX_REGIONS: usize = 400;
/// Faces smaller than this (square pixels) are slivers from rounding and are dropped.
const MIN_AREA: f32 = 0.05;

/// One connected piece of the arrangement.
#[derive(Clone, Debug)]
pub struct Region {
    /// The outline and the holes, to be filled with the even-odd rule.
    pub paths: Vec<SubPath>,
    /// Indices (into the input) of every shape that covers the region, ascending.
    pub members: Vec<usize>,
    pub area: f32,
}

impl Region {
    /// The topmost covering shape (inputs are bottom first).
    pub fn top(&self) -> usize {
        self.members.last().copied().unwrap_or(0)
    }

    pub fn as_shape(&self) -> VectorData {
        shape_of(self.paths.clone())
    }

    /// Left, top, right, bottom.
    pub fn bounds(&self) -> Option<(f32, f32, f32, f32)> {
        let b = crate::bounds(&self.as_shape())?;
        Some((b.x0, b.y0, b.x1, b.y1))
    }
}

pub(crate) fn shape_of(paths: Vec<SubPath>) -> VectorData {
    VectorData {
        paths,
        fill: None,
        stroke: None,
        fill_rule: FillRule::EvenOdd,
        origin: (0, 0),
        extras: Vec::new(),
        global_fill: None,
        global_stroke: None,
        overprint: false,
        repeater: None,
    }
}

fn poly_area(pts: &[(f32, f32)]) -> f32 {
    let n = pts.len();
    let s: f64 = (0..n)
        .map(|i| {
            let (p, q) = (pts[i], pts[(i + 1) % n]);
            f64::from(p.0) * f64::from(q.1) - f64::from(q.0) * f64::from(p.1)
        })
        .sum();
    (s.abs() / 2.0) as f32
}

fn in_poly(pts: &[(f32, f32)], p: (f32, f32)) -> bool {
    let n = pts.len();
    let mut inside = false;
    for i in 0..n {
        let (a, b) = (pts[i], pts[(i + 1) % n]);
        if (a.1 <= p.1) != (b.1 <= p.1) {
            let t = (p.1 - a.1) / (b.1 - a.1);
            if a.0 + t * (b.0 - a.0) > p.0 {
                inside = !inside;
            }
        }
    }
    inside
}

/// For each polygon the polygons that contain it (by a majority of its corners), and the areas.
fn nesting(polys: &[&Vec<(f32, f32)>]) -> (Vec<Vec<usize>>, Vec<f32>) {
    let areas: Vec<f32> = polys.iter().map(|p| poly_area(p)).collect();
    let parents = (0..polys.len())
        .map(|i| {
            (0..polys.len())
                .filter(|&j| j != i && areas[j] > areas[i])
                .filter(|&j| {
                    let inside = polys[i].iter().filter(|&&p| in_poly(polys[j], p)).count();
                    inside * 2 > polys[i].len()
                })
                .collect()
        })
        .collect();
    (parents, areas)
}

/// Which closed paths of a shape are holes (nested at an odd depth).
pub(crate) fn hole_flags(paths: &[SubPath]) -> Vec<bool> {
    let flat = flatten(&shape_of(paths.to_vec()));
    let polys: Vec<&Vec<(f32, f32)>> = flat.iter().map(|(_, p)| p).collect();
    if polys.iter().any(|p| p.len() < 3) {
        return vec![false; paths.len()];
    }
    nesting(&polys).0.iter().map(|p| p.len() % 2 == 1).collect()
}

/// Splits the closed paths of one atom into connected faces (an outline with its holes).
fn faces(paths: Vec<SubPath>) -> Vec<(Vec<SubPath>, f32)> {
    let flat = flatten(&shape_of(paths.clone()));
    let polys: Vec<&Vec<(f32, f32)>> = flat.iter().map(|(_, p)| p).collect();
    if polys.iter().any(|p| p.len() < 3) {
        // Something degenerate: keep the atom whole.
        let area = flat.iter().map(|(_, p)| poly_area(p)).sum::<f32>();
        return vec![(paths, area)];
    }
    let (parents, areas) = nesting(&polys);
    let mut out: Vec<(Vec<SubPath>, f32)> = Vec::new();
    let mut slot = vec![usize::MAX; polys.len()];
    for i in 0..polys.len() {
        if parents[i].len() % 2 == 0 {
            slot[i] = out.len();
            out.push((vec![paths[i].clone()], areas[i]));
        }
    }
    for i in 0..polys.len() {
        if parents[i].len() % 2 == 1 {
            // The smallest container is its outline.
            let owner = parents[i]
                .iter()
                .copied()
                .filter(|&j| slot[j] != usize::MAX)
                .min_by(|&a, &b| areas[a].total_cmp(&areas[b]));
            if let Some(o) = owner {
                out[slot[o]].0.push(paths[i].clone());
                out[slot[o]].1 -= areas[i];
            }
        }
    }
    out
}

/// A usable shape for the arrangement: it has some area.
fn usable(d: &VectorData) -> bool {
    crate::bounds(d).is_some_and(|b| b.x1 - b.x0 > 1e-3 && b.y1 - b.y0 > 1e-3)
}

/// The regions of the overlay of `shapes` (bottom first). Shapes without area are ignored (but
/// keep their index). Every shape is filled by its own fill rule, whatever its look.
pub fn arrangement(shapes: &[VectorData]) -> Vec<Region> {
    let mut atoms: Vec<(Vec<SubPath>, Vec<usize>)> = Vec::new();
    for (k, shape) in shapes.iter().enumerate().take(MAX_SHAPES) {
        if !usable(shape) {
            continue;
        }
        let mut next: Vec<(Vec<SubPath>, Vec<usize>)> = Vec::new();
        // What of this shape lies outside every atom so far.
        let mut rest: Option<Vec<SubPath>> = if atoms.is_empty() {
            Some(match combine(shape, shape, BoolOp::Union) {
                Ok(p) => p,
                Err(_) => shape.paths.clone(),
            })
        } else {
            Some(shape.paths.clone())
        };
        let mut rest_shape = shape.clone();
        for (paths, members) in atoms {
            let atom = shape_of(paths.clone());
            match combine(&atom, shape, BoolOp::Intersect) {
                Ok(inside) => {
                    let mut m = members.clone();
                    m.push(k);
                    next.push((inside, m));
                    match combine(&atom, shape, BoolOp::Subtract) {
                        Ok(outside) => next.push((outside, members)),
                        Err(BoolError::EmptyResult) => {}
                        Err(_) => next.push((paths.clone(), members)),
                    }
                }
                Err(_) => next.push((paths.clone(), members)),
            }
            if rest.is_some() {
                match combine(&rest_shape, &atom, BoolOp::Subtract) {
                    Ok(p) => {
                        rest_shape = shape_of(p.clone());
                        rest = Some(p);
                    }
                    Err(BoolError::EmptyResult) => rest = None,
                    Err(_) => {}
                }
            }
        }
        if let Some(paths) = rest {
            next.push((paths, vec![k]));
        }
        atoms = next;
        if atoms.len() > MAX_REGIONS {
            break;
        }
    }
    let mut regions = Vec::new();
    for (paths, members) in atoms {
        for (face, area) in faces(paths) {
            if area >= MIN_AREA {
                regions.push(Region {
                    paths: face,
                    members: members.clone(),
                    area,
                });
            }
        }
    }
    regions.truncate(MAX_REGIONS);
    regions
}

/// The region that contains `p`, preferring the smallest one if outlines overlap.
pub fn region_at(regions: &[Region], p: (f32, f32)) -> Option<usize> {
    regions
        .iter()
        .enumerate()
        .filter(|(_, r)| contains(&r.as_shape(), p))
        .min_by(|a, b| a.1.area.total_cmp(&b.1.area))
        .map(|(i, _)| i)
}

/// The union of the given regions as clean paths (even-odd). Regions that touch are joined; if
/// the library fails the outlines are simply put together.
pub fn union_regions(regions: &[&Region]) -> Vec<SubPath> {
    let mut acc: Option<VectorData> = None;
    for r in regions {
        let shape = r.as_shape();
        acc = Some(match acc {
            None => shape,
            Some(a) => match combine(&a, &shape, BoolOp::Union) {
                Ok(p) => shape_of(p),
                Err(_) => {
                    let mut paths = a.paths;
                    paths.extend(shape.paths);
                    shape_of(paths)
                }
            },
        });
    }
    acc.map(|a| a.paths).unwrap_or_default()
}

/// What the Shape Builder leaves: the regions in `merge` become one piece, those in `delete`
/// disappear, every other region stays a piece of its own. Each piece is `(paths, topmost
/// covering shape)`; a merged piece belongs to the topmost shape among its parts.
pub fn build(regions: &[Region], merge: &[usize], delete: &[usize]) -> Vec<(Vec<SubPath>, usize)> {
    let merged: Vec<&Region> = merge
        .iter()
        .filter(|i| !delete.contains(i))
        .filter_map(|&i| regions.get(i))
        .collect();
    let mut out = Vec::new();
    for (i, r) in regions.iter().enumerate() {
        if delete.contains(&i) || merge.contains(&i) {
            continue;
        }
        out.push((r.paths.clone(), r.top()));
    }
    if !merged.is_empty() {
        let top = merged.iter().map(|r| r.top()).max().unwrap_or(0);
        out.push((union_regions(&merged), top));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ellipse, line, rectangle};

    fn solid(p: SubPath) -> VectorData {
        VectorData {
            paths: vec![p],
            ..VectorData::default()
        }
    }

    fn two_rects() -> Vec<VectorData> {
        vec![
            solid(rectangle(0.0, 0.0, 100.0, 100.0)),
            solid(rectangle(50.0, 50.0, 150.0, 150.0)),
        ]
    }

    fn members_at(r: &[Region], p: (f32, f32)) -> Option<Vec<usize>> {
        region_at(r, p).map(|i| r[i].members.clone())
    }

    #[test]
    fn two_overlapping_rectangles_give_three_regions() {
        let r = arrangement(&two_rects());
        assert_eq!(r.len(), 3);
        let mut m: Vec<Vec<usize>> = r.iter().map(|r| r.members.clone()).collect();
        m.sort();
        assert_eq!(m, vec![vec![0], vec![0, 1], vec![1]]);
        let area = |members: &[usize]| {
            r.iter()
                .find(|r| r.members == members)
                .map_or(0.0, |r| r.area)
        };
        assert!((area(&[0]) - 7500.0).abs() < 1.0);
        assert!((area(&[0, 1]) - 2500.0).abs() < 1.0);
        assert!((area(&[1]) - 7500.0).abs() < 1.0);
        assert_eq!(members_at(&r, (75.0, 75.0)), Some(vec![0, 1]));
        assert_eq!(members_at(&r, (10.0, 10.0)), Some(vec![0]));
        assert_eq!(region_at(&r, (500.0, 10.0)), None);
    }

    #[test]
    fn merging_two_regions_gives_their_union_and_deleting_keeps_the_others() {
        let r = arrangement(&two_rects());
        let find = |m: &[usize]| r.iter().position(|r| r.members == m).unwrap();
        let (a, ab) = (find(&[0]), find(&[0, 1]));
        let out = build(&r, &[a, ab], &[]);
        assert_eq!(out.len(), 2, "merged piece and the untouched region");
        let merged = out
            .iter()
            .find(|(p, _)| contains(&shape_of(p.clone()), (10.0, 10.0)))
            .unwrap();
        let shape = shape_of(merged.0.clone());
        // The union of the first rectangle and the overlap is the first rectangle.
        assert!(contains(&shape, (10.0, 10.0)) && contains(&shape, (75.0, 75.0)));
        assert!(!contains(&shape, (140.0, 140.0)));
        let total: f32 = flatten(&shape).iter().map(|(_, p)| poly_area(p)).sum();
        assert!((total - 10_000.0).abs() < 2.0, "area {total}");

        let out = build(&r, &[], &[ab]);
        assert_eq!(out.len(), 2);
        assert!(
            out.iter()
                .all(|(p, _)| !contains(&shape_of(p.clone()), (75.0, 75.0)))
        );
        // A region both merged and deleted is deleted.
        assert_eq!(build(&r, &[ab], &[ab]).len(), 2);
    }

    #[test]
    fn a_circle_in_a_rectangle_gives_a_ring_and_a_disc() {
        let r = arrangement(&[
            solid(rectangle(0.0, 0.0, 200.0, 200.0)),
            solid(ellipse(100.0, 100.0, 40.0, 40.0)),
        ]);
        assert_eq!(r.len(), 2);
        let ring = r.iter().find(|r| r.members == [0]).unwrap();
        assert_eq!(ring.paths.len(), 2, "outline and hole");
        let expect = 40_000.0 - std::f32::consts::PI * 1600.0;
        assert!(
            (ring.area - expect).abs() < 40.0,
            "{} vs {expect}",
            ring.area
        );
        assert!(!contains(&ring.as_shape(), (100.0, 100.0)));
        assert_eq!(members_at(&r, (100.0, 100.0)), Some(vec![0, 1]));
    }

    #[test]
    fn disjoint_shapes_and_nested_islands() {
        let r = arrangement(&[
            solid(rectangle(0.0, 0.0, 50.0, 50.0)),
            solid(rectangle(100.0, 0.0, 150.0, 50.0)),
        ]);
        assert_eq!(r.len(), 2);
        let r = arrangement(&[
            solid(rectangle(0.0, 0.0, 300.0, 300.0)),
            solid(rectangle(50.0, 50.0, 250.0, 250.0)),
            solid(rectangle(100.0, 100.0, 200.0, 200.0)),
        ]);
        assert_eq!(r.len(), 3);
        assert_eq!(r.iter().map(|r| r.area).sum::<f32>().round(), 90_000.0);
    }

    #[test]
    fn degenerate_input_never_panics() {
        assert!(arrangement(&[]).is_empty());
        let empty = VectorData {
            paths: vec![],
            ..VectorData::default()
        };
        let flat = solid(line(0.0, 0.0, 100.0, 0.0));
        let one_node = solid(SubPath {
            nodes: vec![nvp_core::Node::corner(1.0, 1.0)],
            closed: true,
        });
        let r = arrangement(&[
            empty,
            flat,
            one_node,
            solid(rectangle(0.0, 0.0, 10.0, 10.0)),
        ]);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].members, vec![3]);
        // Identical shapes, shared edges, tangent circles.
        let same = arrangement(&[
            solid(rectangle(0.0, 0.0, 10.0, 10.0)),
            solid(rectangle(0.0, 0.0, 10.0, 10.0)),
        ]);
        assert_eq!(same.len(), 1);
        assert_eq!(same[0].members, vec![0, 1]);
        let _ = arrangement(&[
            solid(rectangle(0.0, 0.0, 10.0, 10.0)),
            solid(rectangle(10.0, 0.0, 20.0, 10.0)),
            solid(ellipse(30.0, 5.0, 10.0, 5.0)),
        ]);
        assert!(build(&[], &[3], &[4]).is_empty());
        assert_eq!(region_at(&[], (0.0, 0.0)), None);
        assert!(union_regions(&[]).is_empty());
    }
}
