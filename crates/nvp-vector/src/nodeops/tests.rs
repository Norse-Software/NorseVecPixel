use super::*;
use crate::shapes::{ellipse, rectangle};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 33) as f32) / (1u64 << 31) as f32
    }
    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.next()
    }
    fn below(&mut self, n: usize) -> usize {
        ((self.next() * n as f32) as usize).min(n.saturating_sub(1))
    }
}

fn line(points: &[P]) -> SubPath {
    SubPath {
        nodes: points.iter().map(|p| Node::corner(p.0, p.1)).collect(),
        closed: false,
    }
}

fn flat(p: &SubPath) -> Vec<P> {
    let (mut pts, _) = flatten_indexed(p, 64);
    if p.closed {
        pts.pop();
    }
    pts
}

/// Distance from `p` to the polyline (closed or not).
fn dist_to(pts: &[P], closed: bool, p: P) -> f32 {
    let mut best = f32::MAX;
    let n = pts.len();
    let segs = if closed { n } else { n.saturating_sub(1) };
    for i in 0..segs {
        let (a, b) = (pts[i], pts[(i + 1) % n]);
        let ab = sub(b, a);
        let l2 = dot(ab, ab).max(1e-12);
        let t = (dot(sub(p, a), ab) / l2).clamp(0.0, 1.0);
        best = best.min(len(sub(p, add(a, mul(ab, t)))));
    }
    if n == 1 {
        best = len(sub(p, pts[0]));
    }
    best
}

fn random_path(rng: &mut Rng, closed: bool) -> SubPath {
    let n = 2 + rng.below(8);
    let mut nodes = Vec::new();
    for _ in 0..n {
        let (x, y) = (rng.range(-100.0, 100.0), rng.range(-100.0, 100.0));
        let mut node = Node::corner(x, y);
        if rng.next() < 0.6 {
            node.h_in = Some((x + rng.range(-30.0, 30.0), y + rng.range(-30.0, 30.0)));
        }
        if rng.next() < 0.6 {
            node.h_out = Some((x + rng.range(-30.0, 30.0), y + rng.range(-30.0, 30.0)));
        }
        nodes.push(node);
    }
    SubPath { nodes, closed }
}

fn all_finite(paths: &[SubPath]) -> bool {
    paths.iter().all(path_is_sane)
}

// ---------------------------------------------------------------------------- join

#[test]
fn joining_two_paths_puts_them_in_one_whichever_ends_are_given() {
    for (ea, eb) in [(1, 0), (0, 0), (1, 1), (0, 1)] {
        let mut paths = vec![
            line(&[(0.0, 0.0), (10.0, 0.0)]),
            line(&[(20.0, 0.0), (30.0, 0.0)]),
        ];
        assert!(join_paths(&mut paths, (0, ea), (1, eb), false));
        assert_eq!(paths.len(), 1);
        assert_eq!(paths[0].nodes.len(), 4);
        // The result is one continuous line of four nodes: no jump between neighbours > 20.
        for w in paths[0].nodes.windows(2) {
            assert!(len(sub(pos(&w[0]), pos(&w[1]))) <= 30.0 + 1e-3);
        }
    }
}

#[test]
fn joining_with_average_merges_the_two_ends_into_one_node_at_their_middle() {
    let mut paths = vec![
        line(&[(0.0, 0.0), (10.0, 0.0)]),
        line(&[(14.0, 4.0), (30.0, 4.0)]),
    ];
    paths[0].nodes[1].h_in = Some((8.0, 0.0));
    paths[1].nodes[0].h_out = Some((18.0, 4.0));
    assert!(join_paths(&mut paths, (0, 1), (1, 0), true));
    assert_eq!(paths[0].nodes.len(), 3);
    let m = paths[0].nodes[1];
    assert_eq!(pos(&m), (12.0, 2.0));
    // Handles kept their offset from their node.
    assert_eq!(m.h_in, Some((10.0, 2.0)));
    assert_eq!(m.h_out, Some((16.0, 2.0)));
}

#[test]
fn joining_the_two_ends_of_one_path_closes_it() {
    let mut paths = vec![line(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)])];
    assert!(join_paths(&mut paths, (0, 0), (0, 2), false));
    assert!(paths[0].closed);
    assert_eq!(paths[0].nodes.len(), 3);
    let mut paths = vec![line(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 1.0)])];
    assert!(join_paths(&mut paths, (0, 0), (0, 3), true));
    assert!(paths[0].closed);
    assert_eq!(paths[0].nodes.len(), 3);
    assert_eq!(pos(&paths[0].nodes[0]), (0.0, 0.5));
}

#[test]
fn joins_that_make_no_sense_are_refused() {
    let mut paths = vec![
        line(&[(0.0, 0.0), (10.0, 0.0), (20.0, 0.0)]),
        line(&[(0.0, 5.0), (10.0, 5.0)]),
    ];
    let before = paths.clone();
    assert!(
        !join_paths(&mut paths, (0, 1), (1, 0), false),
        "middle node"
    );
    assert!(!join_paths(&mut paths, (0, 0), (0, 0), false), "same node");
    assert!(
        !join_paths(&mut paths, (5, 0), (1, 0), false),
        "no such path"
    );
    assert!(
        !join_paths(&mut paths, (0, 9), (1, 0), false),
        "no such node"
    );
    paths[1].closed = true;
    let before2 = paths.clone();
    assert!(
        !join_paths(&mut paths, (0, 0), (1, 0), false),
        "closed path"
    );
    assert_eq!(paths, before2);
    assert_ne!(before, before2);
    // A path of two nodes cannot be closed on itself.
    let mut two = vec![line(&[(0.0, 0.0), (1.0, 1.0)])];
    assert!(!join_paths(&mut two, (0, 0), (0, 1), false));
    // A single-node path joins like any other.
    let mut dots = vec![line(&[(0.0, 0.0)]), line(&[(5.0, 0.0)])];
    assert!(join_paths(&mut dots, (0, 0), (1, 0), false));
    assert_eq!(dots[0].nodes.len(), 2);
}

// --------------------------------------------------------------------------- break

#[test]
fn breaking_an_open_path_gives_two_paths_with_a_node_each_at_the_break() {
    let mut p = line(&[(0.0, 0.0), (10.0, 0.0), (20.0, 0.0), (30.0, 0.0)]);
    p.nodes[1].h_in = Some((8.0, 0.0));
    p.nodes[1].h_out = Some((12.0, 0.0));
    let parts = break_at(&p, 1).unwrap();
    assert_eq!(parts.len(), 2);
    assert_eq!(parts[0].nodes.len(), 2);
    assert_eq!(parts[1].nodes.len(), 3);
    assert_eq!(pos(&parts[0].nodes[1]), pos(&parts[1].nodes[0]));
    assert_eq!(parts[0].nodes[1].h_out, None);
    assert_eq!(parts[0].nodes[1].h_in, Some((8.0, 0.0)));
    assert_eq!(parts[1].nodes[0].h_in, None);
    assert_eq!(parts[1].nodes[0].h_out, Some((12.0, 0.0)));
    assert!(break_at(&p, 0).is_none());
    assert!(break_at(&p, 3).is_none());
    assert!(break_at(&p, 9).is_none());
}

#[test]
fn breaking_a_closed_path_opens_it_at_that_node() {
    let mut p = rectangle(0.0, 0.0, 10.0, 10.0);
    assert!(p.closed);
    let parts = break_at(&p, 2).unwrap();
    assert_eq!(parts.len(), 1);
    let q = &parts[0];
    assert!(!q.closed);
    assert_eq!(q.nodes.len(), p.nodes.len() + 1);
    assert_eq!(pos(&q.nodes[0]), pos(&p.nodes[2]));
    assert_eq!(pos(&q.nodes[q.nodes.len() - 1]), pos(&p.nodes[2]));
    // The outline is the same set of points, in the same order from the break.
    for k in 0..p.nodes.len() {
        assert_eq!(pos(&q.nodes[k]), pos(&p.nodes[(2 + k) % p.nodes.len()]));
    }
    p.nodes.truncate(1);
    assert!(break_at(&p, 0).is_none());
}

// ------------------------------------------------------------------------- delete

#[test]
fn deleting_a_node_between_straight_segments_leaves_one_straight_segment() {
    let mut p = line(&[(0.0, 0.0), (5.0, 3.0), (10.0, 0.0)]);
    assert!(delete_nodes(&mut p, &[1]));
    assert_eq!(p.nodes.len(), 2);
    assert!(p.nodes[0].h_out.is_none() && p.nodes[1].h_in.is_none());
}

#[test]
fn deleting_the_middle_of_a_smooth_arc_keeps_the_arc() {
    // A quarter-ish arc through five nodes on a circle of radius 100.
    let mut nodes = Vec::new();
    let k = 4.0 / 3.0 * (PI / 16.0).tan() * 100.0;
    for i in 0..=4 {
        let a = PI / 2.0 * i as f32 / 4.0;
        let (c, s) = (a.cos(), a.sin());
        nodes.push(Node {
            x: 100.0 * c,
            y: 100.0 * s,
            h_in: Some((100.0 * c + k * s, 100.0 * s - k * c)),
            h_out: Some((100.0 * c - k * s, 100.0 * s + k * c)),
            hide_edge: false,
        });
    }
    let mut p = SubPath {
        nodes,
        closed: false,
    };
    assert!(delete_nodes(&mut p, &[1, 3]));
    assert_eq!(p.nodes.len(), 3);
    for q in flat(&p) {
        let r = len(q);
        assert!((r - 100.0).abs() < 1.5, "radius {r}");
    }
}

#[test]
fn deleting_the_end_nodes_of_an_open_path_shortens_it_and_drops_dangling_handles() {
    let mut p = line(&[(0.0, 0.0), (10.0, 0.0), (20.0, 0.0), (30.0, 0.0)]);
    p.nodes[1].h_in = Some((8.0, 0.0));
    p.nodes[2].h_out = Some((22.0, 0.0));
    assert!(delete_nodes(&mut p, &[0, 3]));
    assert_eq!(p.nodes.len(), 2);
    assert_eq!(p.nodes[0].h_in, None);
    assert_eq!(p.nodes[1].h_out, None);
}

#[test]
fn deleting_too_many_nodes_removes_the_path() {
    let mut p = line(&[(0.0, 0.0), (10.0, 0.0), (20.0, 0.0)]);
    assert!(!delete_nodes(&mut p, &[0, 1]));
    let mut c = rectangle(0.0, 0.0, 10.0, 10.0);
    assert!(!delete_nodes(&mut c, &[0, 1, 2]));
    // Bad indices change nothing.
    let mut q = line(&[(0.0, 0.0), (10.0, 0.0)]);
    let before = q.clone();
    assert!(delete_nodes(&mut q, &[7]));
    assert_eq!(q, before);
}

#[test]
fn deleting_a_corner_of_a_closed_shape_wraps_round_the_start() {
    let mut r = rectangle(0.0, 0.0, 10.0, 10.0);
    assert!(delete_nodes(&mut r, &[0]));
    assert!(r.closed);
    assert_eq!(r.nodes.len(), 3);
    let mut e = ellipse(0.0, 0.0, 100.0, 60.0);
    let n = e.nodes.len();
    assert!(delete_nodes(&mut e, &[n - 1, 0]));
    assert_eq!(e.nodes.len(), n - 2);
    assert!(path_is_sane(&e));
}

// ------------------------------------------------------------------ kinds and smooth

#[test]
fn a_corner_gets_smooth_handles_and_a_smooth_node_can_become_a_corner_again() {
    let mut p = line(&[(0.0, 0.0), (10.0, 10.0), (20.0, 0.0)]);
    assert!(set_node_kind(&mut p, 1, NodeKind::Smooth));
    let n = p.nodes[1];
    let (hi, ho) = (n.h_in.unwrap(), n.h_out.unwrap());
    // Handles point along (20,0)-(0,0): horizontal, on opposite sides.
    assert!((hi.1 - 10.0).abs() < 1e-3 && (ho.1 - 10.0).abs() < 1e-3);
    assert!(hi.0 < 10.0 && ho.0 > 10.0);
    assert!(set_node_kind(&mut p, 1, NodeKind::Corner));
    assert!(p.nodes[1].h_in.is_none() && p.nodes[1].h_out.is_none());
    assert!(
        !set_node_kind(&mut p, 1, NodeKind::Corner),
        "already a corner"
    );
    // The ends of an open path have no two neighbours.
    assert!(!set_node_kind(&mut p, 0, NodeKind::Smooth));
    assert!(!set_node_kind(&mut p, 9, NodeKind::Smooth));
}

#[test]
fn smooth_keeps_handle_lengths_and_symmetric_makes_them_equal() {
    let mut p = line(&[(0.0, 0.0), (10.0, 0.0), (20.0, 5.0)]);
    p.nodes[1].h_in = Some((6.0, 0.0));
    p.nodes[1].h_out = Some((10.0, 8.0)); // not in line with h_in
    assert!(set_node_kind(&mut p, 1, NodeKind::Smooth));
    let n = p.nodes[1];
    let (iv, ov) = (
        sub(n.h_in.unwrap(), pos(&n)),
        sub(n.h_out.unwrap(), pos(&n)),
    );
    assert!((len(iv) - 4.0).abs() < 1e-3 && (len(ov) - 8.0).abs() < 1e-3);
    assert!(
        (iv.0 * ov.1 - iv.1 * ov.0).abs() < 1e-3 * len(iv) * len(ov),
        "in line"
    );
    assert!(dot(iv, ov) < 0.0, "on opposite sides");
    assert!(set_node_kind(&mut p, 1, NodeKind::Symmetric));
    let n = p.nodes[1];
    let (iv, ov) = (
        sub(n.h_in.unwrap(), pos(&n)),
        sub(n.h_out.unwrap(), pos(&n)),
    );
    assert!((len(iv) - len(ov)).abs() < 1e-3);
    assert!((len(iv) - 6.0).abs() < 1e-3);
}

#[test]
fn smoothing_handles_works_on_closed_paths_and_ignores_open_ends() {
    let mut r = rectangle(0.0, 0.0, 10.0, 10.0);
    assert_eq!(smooth_handles(&mut r, &[]), 4);
    assert!(
        r.nodes
            .iter()
            .all(|n| n.h_in.is_some() && n.h_out.is_some())
    );
    let mut l = line(&[(0.0, 0.0), (5.0, 5.0), (10.0, 0.0)]);
    assert_eq!(smooth_handles(&mut l, &[]), 1);
    assert_eq!(smooth_handles(&mut l, &[0, 2, 7]), 0);
}

// ------------------------------------------------------------------------- reverse

#[test]
fn reversing_twice_gives_the_path_back_and_once_the_same_outline_backwards() {
    let mut rng = Rng(7);
    for closed in [false, true] {
        for _ in 0..50 {
            let p = random_path(&mut rng, closed);
            let mut q = p.clone();
            reverse_path(&mut q);
            // Same curve: sample both and compare the point sets.
            let (fa, fb) = (flat(&p), flat(&q));
            for a in fa.iter().step_by(7) {
                assert!(dist_to(&fb, closed, *a) < 0.5, "{a:?}");
            }
            reverse_path(&mut q);
            assert_eq!(p, q);
        }
    }
    let mut open = line(&[(0.0, 0.0), (1.0, 0.0), (2.0, 5.0)]);
    reverse_path(&mut open);
    assert_eq!(pos(&open.nodes[0]), (2.0, 5.0));
    let mut empty = SubPath {
        nodes: vec![],
        closed: true,
    };
    reverse_path(&mut empty);
}

// ------------------------------------------------------------------------ simplify

#[test]
fn simplifying_a_dense_arc_keeps_it_within_the_tolerance() {
    let nodes: Vec<Node> = (0..=60)
        .map(|i| {
            let a = PI * i as f32 / 60.0;
            Node::corner(100.0 * a.cos(), 100.0 * a.sin())
        })
        .collect();
    let p = SubPath {
        nodes,
        closed: false,
    };
    let q = simplify_path(&p, 0.5);
    assert!(q.nodes.len() < 10, "{} nodes", q.nodes.len());
    let fq = flat(&q);
    // Corners are never reached on a smooth sampled arc; the original points sit on the curve.
    for n in &p.nodes {
        assert!(dist_to(&fq, false, pos(n)) < 1.0);
    }
    assert_eq!(pos(&q.nodes[0]), pos(&p.nodes[0]));
}

#[test]
fn simplifying_keeps_the_corners_of_a_shape() {
    // A rectangle with extra nodes along its edges.
    let mut nodes = Vec::new();
    for i in 0..10 {
        nodes.push(Node::corner(i as f32 * 10.0, 0.0));
    }
    for i in 0..10 {
        nodes.push(Node::corner(100.0, i as f32 * 10.0));
    }
    for i in 0..10 {
        nodes.push(Node::corner(100.0 - i as f32 * 10.0, 100.0));
    }
    for i in 0..10 {
        nodes.push(Node::corner(0.0, 100.0 - i as f32 * 10.0));
    }
    let p = SubPath {
        nodes,
        closed: true,
    };
    let q = simplify_path(&p, 0.5);
    assert!(q.closed);
    assert_eq!(q.nodes.len(), 4, "{:?}", q.nodes);
    for c in [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)] {
        assert!(q.nodes.iter().any(|n| len(sub(pos(n), c)) < 1e-3), "{c:?}");
    }
}

#[test]
fn simplifying_a_closed_circle_of_points_stays_closed_and_round() {
    let nodes: Vec<Node> = (0..72)
        .map(|i| {
            let a = TAU_F * i as f32 / 72.0;
            Node::corner(50.0 * a.cos(), 50.0 * a.sin())
        })
        .collect();
    let p = SubPath {
        nodes,
        closed: true,
    };
    let q = simplify_path(&p, 0.3);
    assert!(q.closed && q.nodes.len() < 15, "{}", q.nodes.len());
    for r in flat(&q).iter().step_by(5) {
        assert!((len(*r) - 50.0).abs() < 0.8, "{}", len(*r));
    }
}

const TAU_F: f32 = std::f32::consts::TAU;

#[test]
fn simplify_changes_nothing_when_it_cannot_help() {
    let p = rectangle(0.0, 0.0, 10.0, 10.0);
    assert_eq!(simplify_path(&p, 1.0), p);
    let two = line(&[(0.0, 0.0), (1.0, 1.0)]);
    assert_eq!(simplify_path(&two, 1.0), two);
    let mut nan = line(&[(0.0, 0.0), (1.0, 1.0), (2.0, 0.0)]);
    nan.nodes[1].x = f32::NAN;
    assert_eq!(simplify_path(&nan, 1.0).nodes.len(), 3);
}

// -------------------------------------------------------------------------- offset

#[test]
fn offsetting_a_circle_gives_a_bigger_or_smaller_circle() {
    let c = ellipse(50.0, 50.0, 50.0, 50.0);
    let centre = (50.0, 50.0);
    for (d, want) in [(10.0, 60.0), (-20.0, 30.0)] {
        let out = offset_path(&c, d, OffsetJoin::Round);
        assert_eq!(out.len(), 1);
        assert!(out[0].closed);
        for p in flat(&out[0]).iter().step_by(3) {
            let r = len(sub(*p, centre));
            assert!((r - want).abs() < 0.8, "d {d}: radius {r}");
        }
    }
    // Reversed direction gives the same result.
    let mut rev = c.clone();
    reverse_path(&mut rev);
    let out = offset_path(&rev, 10.0, OffsetJoin::Round);
    for p in flat(&out[0]).iter().step_by(3) {
        assert!((len(sub(*p, centre)) - 60.0).abs() < 0.8);
    }
}

#[test]
fn offsetting_a_square_has_sharp_or_round_corners_as_asked() {
    let sq = rectangle(0.0, 0.0, 100.0, 100.0);
    let miter = offset_path(&sq, 10.0, OffsetJoin::Miter(4.0));
    let b = flat(&miter[0]);
    let (x0, x1) = b
        .iter()
        .fold((f32::MAX, f32::MIN), |a, p| (a.0.min(p.0), a.1.max(p.0)));
    assert!(
        (x0 + 10.0).abs() < 0.2 && (x1 - 110.0).abs() < 0.2,
        "{x0} {x1}"
    );
    assert!(
        b.iter().any(|p| len(sub(*p, (-10.0, -10.0))) < 0.3),
        "sharp corner"
    );
    let round = offset_path(&sq, 10.0, OffsetJoin::Round);
    let r = flat(&round[0]);
    assert!(
        !r.iter().any(|p| len(sub(*p, (-10.0, -10.0))) < 2.0),
        "rounded corner"
    );
    // The rounded corner is a circle of radius 10 round the corner.
    for p in &r {
        let d = dist_to(&flat(&sq), true, *p);
        assert!((d - 10.0).abs() < 0.5, "{p:?} {d}");
    }
    // An inward offset shrinks it; one that passes the middle gives nothing.
    let inner = offset_path(&sq, -10.0, OffsetJoin::Miter(4.0));
    let i = flat(&inner[0]);
    assert!(
        i.iter()
            .all(|p| (9.5..=90.5).contains(&p.0) && (9.5..=90.5).contains(&p.1))
    );
    assert!(offset_path(&sq, -80.0, OffsetJoin::Round).is_empty());
}

#[test]
fn a_low_miter_limit_cuts_sharp_corners_off() {
    let tri = SubPath {
        nodes: vec![
            Node::corner(0.0, 0.0),
            Node::corner(100.0, 0.0),
            Node::corner(100.0, 5.0),
        ],
        closed: true,
    };
    let sharp = offset_path(&tri, 5.0, OffsetJoin::Miter(100.0));
    let cut = offset_path(&tri, 5.0, OffsetJoin::Miter(2.0));
    let far = |o: &[SubPath]| flat(&o[0]).iter().map(|p| p.0).fold(f32::MIN, f32::max);
    assert!(far(&sharp) < 200.0);
    assert!(far(&cut) <= far(&sharp) + 1e-3);
    let reach = |o: &[SubPath]| {
        flat(&o[0])
            .iter()
            .map(|p| len(sub(*p, (0.0, 0.0))))
            .fold(0.0f32, f32::max)
    };
    assert!(reach(&cut) < reach(&sharp));
}

#[test]
fn offsetting_an_open_path_gives_a_closed_outline_around_it() {
    let l = line(&[(0.0, 0.0), (100.0, 0.0)]);
    let out = offset_path(&l, 5.0, OffsetJoin::Round);
    assert_eq!(out.len(), 1);
    assert!(out[0].closed);
    let f = flat(&out[0]);
    for p in &f {
        assert!(dist_to(&[(0.0, 0.0), (100.0, 0.0)], false, *p) < 5.0 + 0.3);
    }
    assert!(f.iter().any(|p| p.0 < -4.0), "round start");
    assert!(f.iter().any(|p| p.0 > 104.0), "round end");
    assert!(f.iter().any(|p| (p.1 - 5.0).abs() < 0.2) && f.iter().any(|p| (p.1 + 5.0).abs() < 0.2));
    // Butt ends with a miter join.
    let butt = offset_path(&l, 5.0, OffsetJoin::Miter(4.0));
    let fb = flat(&butt[0]);
    assert!(fb.iter().all(|p| p.0 >= -0.1 && p.0 <= 100.1));
}

#[test]
fn degenerate_offsets_do_not_panic() {
    assert!(offset_path(&line(&[]), 5.0, OffsetJoin::Round).is_empty());
    assert!(offset_path(&line(&[(1.0, 1.0)]), 5.0, OffsetJoin::Round).is_empty());
    let same = line(&[(1.0, 1.0), (1.0, 1.0), (1.0, 1.0)]);
    assert!(offset_path(&same, 5.0, OffsetJoin::Round).is_empty());
    let zero = rectangle(0.0, 0.0, 10.0, 10.0);
    assert_eq!(
        offset_path(&zero, 0.0, OffsetJoin::Round),
        vec![zero.clone()]
    );
    assert!(offset_path(&zero, f32::NAN, OffsetJoin::Round).is_empty());
    assert!(offset_path(&zero, f32::INFINITY, OffsetJoin::Round).is_empty());
    let flat_rect = rectangle(0.0, 0.0, 10.0, 0.0);
    let _ = offset_path(&flat_rect, 3.0, OffsetJoin::Round);
    let mut back = line(&[(0.0, 0.0), (10.0, 0.0), (0.0, 0.0)]);
    back.closed = true;
    let _ = offset_path(&back, 3.0, OffsetJoin::Miter(4.0));
    back.closed = false;
    let _ = offset_path(&back, 3.0, OffsetJoin::Miter(4.0));
    let _ = offset_path(&back, 3.0, OffsetJoin::Round);
}

#[test]
fn random_paths_never_break_offset_simplify_or_the_edit_operations() {
    let mut rng = Rng(12345);
    for round in 0..400 {
        let closed = round % 2 == 0;
        let p = random_path(&mut rng, closed);
        for d in [-30.0, -3.0, 0.5, 4.0, 40.0] {
            for join in [OffsetJoin::Round, OffsetJoin::Miter(3.0)] {
                let out = offset_path(&p, d, join);
                assert!(all_finite(&out), "offset {d}");
            }
        }
        let s = simplify_path(&p, rng.range(0.05, 20.0));
        assert!(path_is_sane(&s) && s.nodes.len() <= p.nodes.len());
        let mut q = p.clone();
        let idx: Vec<usize> = (0..p.nodes.len()).filter(|_| rng.next() < 0.4).collect();
        let kept = delete_nodes(&mut q, &idx);
        assert!(!kept || path_is_sane(&q));
        let mut q = p.clone();
        smooth_handles(&mut q, &[]);
        assert!(path_is_sane(&q));
        for kind in [NodeKind::Smooth, NodeKind::Symmetric, NodeKind::Corner] {
            let mut q = p.clone();
            for i in 0..p.nodes.len() {
                set_node_kind(&mut q, i, kind);
            }
            assert!(path_is_sane(&q));
        }
        if let Some(parts) = break_at(&p, rng.below(p.nodes.len())) {
            assert!(all_finite(&parts));
        }
        let expanded = expand_stroke(
            std::slice::from_ref(&p),
            &StrokeStyle {
                width: rng.range(0.5, 20.0),
                cap: LineCap::Round,
                join: LineJoin::Round,
                ..StrokeStyle::solid([0, 0, 0, 255], 1.0)
            },
        );
        assert!(all_finite(&expanded));
    }
}

// ---------------------------------------------------------------- expand stroke

#[test]
fn expanding_a_stroke_gives_a_filled_outline_of_the_same_width() {
    let l = line(&[(0.0, 0.0), (100.0, 0.0)]);
    let style = StrokeStyle::solid([0, 0, 0, 255], 10.0);
    let out = expand_stroke(std::slice::from_ref(&l), &style);
    assert_eq!(out.len(), 1);
    assert!(out[0].closed);
    let f = flat(&out[0]);
    let (y0, y1) = f
        .iter()
        .fold((f32::MAX, f32::MIN), |a, p| (a.0.min(p.1), a.1.max(p.1)));
    assert!(
        (y0 + 5.0).abs() < 0.1 && (y1 - 5.0).abs() < 0.1,
        "{y0} {y1}"
    );
    let (x0, x1) = f
        .iter()
        .fold((f32::MAX, f32::MIN), |a, p| (a.0.min(p.0), a.1.max(p.0)));
    assert!(x0.abs() < 0.1 && (x1 - 100.0).abs() < 0.1, "butt ends");
    let round = StrokeStyle {
        cap: LineCap::Round,
        ..style.clone()
    };
    let out = expand_stroke(std::slice::from_ref(&l), &round);
    let f = flat(&out[0]);
    assert!(f.iter().any(|p| p.0 < -4.5) && f.iter().any(|p| p.0 > 104.5));
}

#[test]
fn expanding_a_closed_stroke_gives_an_outer_and_an_inner_outline_and_dashes_split_it() {
    let sq = rectangle(0.0, 0.0, 100.0, 100.0);
    let style = StrokeStyle::solid([0, 0, 0, 255], 10.0);
    let out = expand_stroke(std::slice::from_ref(&sq), &style);
    assert_eq!(out.len(), 2, "outer and inner");
    let dashed = StrokeStyle {
        dash: vec![20.0, 10.0],
        ..style.clone()
    };
    let out = expand_stroke(std::slice::from_ref(&sq), &dashed);
    assert!(out.len() > 8, "{} pieces", out.len());
    assert!(out.iter().all(|p| p.closed));
}

#[test]
fn expanding_a_stroke_follows_curves_and_path_brushes() {
    let c = ellipse(50.0, 50.0, 50.0, 50.0);
    let out = expand_stroke(
        std::slice::from_ref(&c),
        &StrokeStyle::solid([0, 0, 0, 255], 8.0),
    );
    assert_eq!(out.len(), 2);
    let radii: Vec<f32> = out
        .iter()
        .flat_map(flat)
        .map(|p| len(sub(p, (50.0, 50.0))))
        .collect();
    assert!(
        radii
            .iter()
            .all(|r| (r - 54.0).abs() < 0.8 || (r - 46.0).abs() < 0.8)
    );
    let brush = StrokeStyle {
        brush: Some(nvp_core::pathbrush::PathBrush::tapered()),
        ..StrokeStyle::solid([0, 0, 0, 255], 12.0)
    };
    let l = line(&[(0.0, 0.0), (100.0, 0.0)]);
    let out = expand_stroke(std::slice::from_ref(&l), &brush);
    assert!(!out.is_empty() && out.iter().all(|p| p.closed));
}

#[test]
fn expanding_nothing_gives_nothing() {
    let l = line(&[(0.0, 0.0), (10.0, 0.0)]);
    for w in [0.0, -3.0, f32::NAN] {
        let style = StrokeStyle::solid([0, 0, 0, 255], w);
        assert!(expand_stroke(std::slice::from_ref(&l), &style).is_empty());
    }
    let style = StrokeStyle::solid([0, 0, 0, 255], 3.0);
    assert!(expand_stroke(&[], &style).is_empty());
    assert!(expand_stroke(&[line(&[])], &style).is_empty());
}

// ------------------------------------------------------------- selections of nodes

fn three_dots() -> Vec<SubPath> {
    vec![
        line(&[(0.0, 10.0), (3.0, 40.0)]),
        line(&[(20.0, 0.0), (50.0, 60.0)]),
    ]
}

#[test]
fn moving_nodes_takes_their_handles_along() {
    let mut paths = three_dots();
    paths[0].nodes[1].h_in = Some((1.0, 38.0));
    move_nodes(&mut paths, &[(0, 1), (1, 0), (9, 9)], 5.0, -2.0);
    assert_eq!(pos(&paths[0].nodes[1]), (8.0, 38.0));
    assert_eq!(paths[0].nodes[1].h_in, Some((6.0, 36.0)));
    assert_eq!(pos(&paths[1].nodes[0]), (25.0, -2.0));
    assert_eq!(pos(&paths[1].nodes[1]), (50.0, 60.0));
    move_nodes(&mut paths, &[(0, 0)], f32::NAN, 0.0);
    assert_eq!(pos(&paths[0].nodes[0]), (0.0, 10.0));
}

#[test]
fn aligning_nodes_uses_the_box_around_them() {
    let sel = [(0, 0), (0, 1), (1, 0), (1, 1)];
    let cases = [
        (Align::Left, (0.0, 10.0), (0.0, 40.0)),
        (Align::Right, (50.0, 10.0), (50.0, 40.0)),
        (Align::Centre, (25.0, 10.0), (25.0, 40.0)),
        (Align::Top, (0.0, 0.0), (3.0, 0.0)),
        (Align::Bottom, (0.0, 60.0), (3.0, 60.0)),
        (Align::Middle, (0.0, 30.0), (3.0, 30.0)),
    ];
    for (how, a, b) in cases {
        let mut paths = three_dots();
        assert!(align_nodes(&mut paths, &sel, how));
        assert_eq!(pos(&paths[0].nodes[0]), a, "{how:?}");
        assert_eq!(pos(&paths[0].nodes[1]), b, "{how:?}");
    }
    let mut paths = three_dots();
    paths[0].nodes[0].h_out = Some((5.0, 10.0));
    align_nodes(&mut paths, &sel, Align::Left);
    assert_eq!(
        paths[0].nodes[0].h_out,
        Some((5.0, 10.0)),
        "already at the left"
    );
    let mut paths = three_dots();
    paths[0].nodes[0].h_out = Some((5.0, 10.0));
    align_nodes(&mut paths, &sel, Align::Right);
    assert_eq!(
        paths[0].nodes[0].h_out,
        Some((55.0, 10.0)),
        "handle went along"
    );
    assert!(!align_nodes(&mut paths, &[(0, 0)], Align::Left));
    assert!(!align_nodes(&mut paths, &[(0, 0), (7, 7)], Align::Left));
}

#[test]
fn distributing_nodes_spaces_them_evenly_between_the_outermost() {
    let mut paths = vec![line(&[(0.0, 0.0), (10.0, 5.0), (70.0, 9.0), (100.0, 3.0)])];
    let sel = [(0, 0), (0, 1), (0, 2), (0, 3)];
    assert!(distribute_nodes(&mut paths, &sel, true));
    let xs: Vec<f32> = paths[0].nodes.iter().map(|n| n.x).collect();
    for (i, x) in xs.iter().enumerate() {
        assert!((x - i as f32 * 100.0 / 3.0).abs() < 1e-3, "{xs:?}");
    }
    assert!(distribute_nodes(&mut paths, &sel, false));
    let ys: Vec<f32> = paths[0].nodes.iter().map(|n| n.y).collect();
    assert!((ys[0]).abs() < 1e-3 && (ys[3] - 3.0).abs() < 1e-3);
    assert!(!distribute_nodes(&mut paths, &sel[..2], true));
}

// ------------------------------------------------------------------- apply_op

#[test]
fn apply_op_runs_each_operation_and_explains_refusals() {
    let mut paths = vec![
        line(&[(0.0, 0.0), (10.0, 0.0)]),
        line(&[(20.0, 0.0), (30.0, 0.0)]),
    ];
    assert!(apply_op(&mut paths, &PathOp::Join { average: false }, &[(0, 1)]).is_err());
    assert_eq!(
        apply_op(
            &mut paths,
            &PathOp::Join { average: false },
            &[(0, 1), (1, 0)]
        ),
        Ok(1)
    );
    assert_eq!(paths.len(), 1);
    assert_eq!(apply_op(&mut paths, &PathOp::Break, &[(0, 1)]), Ok(1));
    assert_eq!(paths.len(), 2);
    assert!(apply_op(&mut paths, &PathOp::Break, &[(0, 0)]).is_err());
    assert!(apply_op(&mut paths, &PathOp::Break, &[]).is_err());
    assert!(apply_op(&mut paths, &PathOp::DeleteNodes, &[]).is_err());
    assert_eq!(apply_op(&mut paths, &PathOp::Reverse, &[]), Ok(2));
    let mut sq = vec![rectangle(0.0, 0.0, 100.0, 100.0)];
    assert_eq!(
        apply_op(&mut sq, &PathOp::Kind(NodeKind::Smooth), &[(0, 0), (0, 2)]),
        Ok(2)
    );
    assert_eq!(apply_op(&mut sq, &PathOp::SmoothHandles, &[]), Ok(2));
    assert!(apply_op(&mut sq, &PathOp::Kind(NodeKind::Corner), &[(5, 5)]).is_err());
    let mut sq = vec![rectangle(0.0, 0.0, 100.0, 100.0)];
    assert_eq!(
        apply_op(
            &mut sq,
            &PathOp::Offset {
                distance: 5.0,
                join: OffsetJoin::Round
            },
            &[]
        ),
        Ok(1)
    );
    assert!(
        apply_op(&mut sq, &PathOp::Simplify { tolerance: 1.0 }, &[]).is_err() || !sq.is_empty()
    );
}

#[test]
fn deleting_every_node_of_one_path_through_apply_op_removes_only_that_path() {
    let mut paths = vec![
        line(&[(0.0, 0.0), (10.0, 0.0), (20.0, 0.0)]),
        line(&[(0.0, 5.0), (10.0, 5.0), (20.0, 5.0)]),
    ];
    let r = apply_op(&mut paths, &PathOp::DeleteNodes, &[(0, 0), (0, 1), (1, 1)]);
    assert_eq!(r, Ok(3));
    assert_eq!(paths.len(), 1);
    assert_eq!(paths[0].nodes.len(), 2);
    assert_eq!(paths[0].nodes[0].y, 5.0);
}

#[test]
fn random_selections_through_apply_op_never_panic() {
    let mut rng = Rng(99);
    for _ in 0..300 {
        let count = 1 + rng.below(3);
        let mut paths: Vec<SubPath> = (0..count)
            .map(|_| {
                let closed = rng.next() < 0.4;
                random_path(&mut rng, closed)
            })
            .collect();
        let sel: Vec<NodeRef> = (0..rng.below(6))
            .map(|_| (rng.below(count + 1), rng.below(10)))
            .collect();
        let ops = [
            PathOp::Join {
                average: rng.next() < 0.5,
            },
            PathOp::Break,
            PathOp::DeleteNodes,
            PathOp::Kind(NodeKind::Smooth),
            PathOp::Kind(NodeKind::Symmetric),
            PathOp::Kind(NodeKind::Corner),
            PathOp::SmoothHandles,
            PathOp::Simplify { tolerance: 2.0 },
            PathOp::Reverse,
            PathOp::Offset {
                distance: rng.range(-20.0, 20.0),
                join: OffsetJoin::Round,
            },
        ];
        let op = ops[rng.below(ops.len())];
        let _ = apply_op(&mut paths, &op, &sel);
        assert!(all_finite(&paths));
    }
}

// ------------------------------------------------------------- Further path operations

#[test]
fn bevel_join_cuts_every_outer_corner_flat() {
    let sq = rectangle(0.0, 0.0, 100.0, 100.0);
    let out = offset_path(&sq, 10.0, OffsetJoin::Bevel);
    assert_eq!(out.len(), 1);
    // A bevelled square has eight corners; the miter version has four.
    assert_eq!(out[0].nodes.len(), 8);
    let b = flat(&out[0]);
    let (x0, x1) = b
        .iter()
        .fold((f32::MAX, f32::MIN), |a, p| (a.0.min(p.0), a.1.max(p.0)));
    assert!((x0 + 10.0).abs() < 0.2 && (x1 - 110.0).abs() < 0.2);
    // The bevel stays inside the miter point.
    assert!(
        b.iter()
            .all(|p| dist_to(&flat(&sq), true, *p) <= 10.0 + 0.2)
    );
}

#[test]
fn one_sided_offset_of_an_open_line_keeps_the_original_and_one_copy() {
    let l = line(&[(0.0, 0.0), (100.0, 0.0)]);
    // Travelling right on a y-down screen, a positive distance is up (negative y).
    let up = offset_open_side(&l, 10.0, OffsetJoin::Round);
    assert_eq!(up.len(), 1);
    assert!(!up[0].closed);
    let pts = flat(&up[0]);
    assert!(pts.iter().all(|p| (p.1 + 10.0).abs() < 0.1));
    let down = offset_open_side(&l, -10.0, OffsetJoin::Round);
    assert!(flat(&down[0]).iter().all(|p| (p.1 - 10.0).abs() < 0.1));
    // Closed paths are not handled here.
    let sq = rectangle(0.0, 0.0, 10.0, 10.0);
    assert!(offset_open_side(&sq, 3.0, OffsetJoin::Round).is_empty());
    assert!(offset_open_side(&l, f32::NAN, OffsetJoin::Round).is_empty());
}

#[test]
fn the_side_op_adds_a_path_and_skips_closed_ones() {
    let mut paths = vec![
        line(&[(0.0, 0.0), (50.0, 0.0), (50.0, 50.0)]),
        rectangle(0.0, 0.0, 10.0, 10.0),
    ];
    let op = PathOp::OffsetSide {
        distance: 5.0,
        join: OffsetJoin::Bevel,
    };
    assert_eq!(apply_op(&mut paths, &op, &[]), Ok(1));
    assert_eq!(paths.len(), 3);
    let mut only_closed = vec![rectangle(0.0, 0.0, 10.0, 10.0)];
    assert!(apply_op(&mut only_closed, &op, &[]).is_err());
}

#[test]
fn average_moves_nodes_to_the_mean_on_the_chosen_axis() {
    let base = vec![line(&[(0.0, 0.0), (10.0, 20.0), (20.0, 40.0)])];
    let sel = [(0, 0), (0, 2)];
    let mut both = base.clone();
    assert!(average_nodes(&mut both, &sel, AverageAxis::Both));
    assert_eq!(pos(&both[0].nodes[0]), (10.0, 20.0));
    assert_eq!(pos(&both[0].nodes[2]), (10.0, 20.0));
    assert_eq!(pos(&both[0].nodes[1]), (10.0, 20.0));
    let mut h = base.clone();
    assert!(average_nodes(&mut h, &sel, AverageAxis::Horizontal));
    assert_eq!(pos(&h[0].nodes[0]), (0.0, 20.0));
    assert_eq!(pos(&h[0].nodes[2]), (20.0, 20.0));
    let mut v = base.clone();
    assert!(average_nodes(&mut v, &sel, AverageAxis::Vertical));
    assert_eq!(pos(&v[0].nodes[0]), (10.0, 0.0));
    assert_eq!(pos(&v[0].nodes[2]), (10.0, 40.0));
    let mut one = base;
    assert!(!average_nodes(&mut one, &[(0, 1)], AverageAxis::Both));
    assert!(apply_op(&mut one, &PathOp::Average(AverageAxis::Both), &[(0, 1)]).is_err());
}

#[test]
fn stronger_simplify_presets_keep_fewer_nodes() {
    // A wavy open line with many nodes.
    let pts: Vec<P> = (0..60)
        .map(|i| {
            (
                i as f32 * 5.0,
                (i as f32 * 0.4).sin() * 8.0 + (i % 2) as f32 * 0.6,
            )
        })
        .collect();
    let l = line(&pts);
    let count = |p: SimplifyPreset| {
        simplify_path_with(&l, p.tolerance(), p.corner_degrees())
            .nodes
            .len()
    };
    let (a, b, c) = (
        count(SimplifyPreset::Light),
        count(SimplifyPreset::Medium),
        count(SimplifyPreset::Strong),
    );
    assert!(a >= b && b >= c, "{a} {b} {c}");
    assert!(c < pts.len());
    assert_eq!(
        SimplifyPreset::from_id("medium"),
        Some(SimplifyPreset::Medium)
    );
    // The default entry still behaves as before.
    assert_eq!(
        simplify_path(&l, 2.0).nodes.len(),
        simplify_path_with(&l, 2.0, DEFAULT_CORNER_DEGREES)
            .nodes
            .len()
    );
    // A tighter corner angle keeps more corners.
    let zig = line(&[
        (0.0, 0.0),
        (10.0, 6.0),
        (20.0, 0.0),
        (30.0, 6.0),
        (40.0, 0.0),
    ]);
    let keep = simplify_path_with(&zig, 20.0, 5.0).nodes.len();
    let lose = simplify_path_with(&zig, 20.0, 170.0).nodes.len();
    assert!(keep >= lose);
}

// ---------------------------------------------------------------------- hidden edges

/// The segments of `p` whose stroke is hidden, each as the (x, y) of its two ends.
fn hidden_ends(p: &SubPath) -> Vec<(P, P)> {
    let n = p.nodes.len();
    (0..p.segment_count())
        .filter(|&s| p.edge_hidden(s))
        .map(|s| (pos(&p.nodes[s]), pos(&p.nodes[(s + 1) % n])))
        .collect()
}

fn rectangle_path() -> SubPath {
    SubPath {
        nodes: vec![
            Node::corner(0.0, 0.0),
            Node::corner(100.0, 0.0),
            Node::corner(100.0, 100.0),
            Node::corner(0.0, 100.0),
        ],
        closed: true,
    }
}

/// A closed square 0..100 with the top edge (0,0)-(100,0) hidden.
fn square_hidden_top() -> SubPath {
    let mut p = rectangle_path();
    p.set_edge_hidden(0, true);
    p
}

/// The same segment, whichever way round it is written.
fn same_seg(a: (P, P), b: (P, P)) -> bool {
    let near = |p: P, q: P| (p.0 - q.0).abs() < 1e-3 && (p.1 - q.1).abs() < 1e-3;
    (near(a.0, b.0) && near(a.1, b.1)) || (near(a.0, b.1) && near(a.1, b.0))
}

const TOP: (P, P) = ((0.0, 0.0), (100.0, 0.0));

#[test]
fn reversing_a_closed_or_open_path_keeps_the_hidden_segment() {
    let mut p = square_hidden_top();
    reverse_path(&mut p);
    let h = hidden_ends(&p);
    assert!(h.len() == 1 && same_seg(h[0], TOP), "{h:?}");
    let mut o = line(&[(0.0, 0.0), (10.0, 0.0), (20.0, 0.0), (30.0, 0.0)]);
    o.set_edge_hidden(0, true);
    reverse_path(&mut o);
    let h = hidden_ends(&o);
    assert!(
        h.len() == 1 && same_seg(h[0], ((0.0, 0.0), (10.0, 0.0))),
        "{h:?}"
    );
}

#[test]
fn breaking_a_path_keeps_hidden_segments_and_the_new_ends_hide_nothing() {
    let p = square_hidden_top();
    // Break the closed square at node 2: an open path 2, 3, 0, 1, 2.
    let parts = break_at(&p, 2).unwrap();
    assert_eq!(parts.len(), 1);
    let h = hidden_ends(&parts[0]);
    assert!(h.len() == 1 && same_seg(h[0], TOP), "{h:?}");
    assert!(!parts[0].nodes.last().unwrap().hide_edge);
    // Break at node 1, the end of the hidden segment: it stays hidden as the last segment.
    let parts = break_at(&p, 1).unwrap();
    let h = hidden_ends(&parts[0]);
    assert!(h.len() == 1 && same_seg(h[0], TOP), "{h:?}");
    // An open path broken in the middle: the first part ends without a flag.
    let mut o = line(&[(0.0, 0.0), (10.0, 0.0), (20.0, 0.0), (30.0, 0.0)]);
    o.set_edge_hidden(1, true);
    o.set_edge_hidden(2, true);
    let parts = break_at(&o, 2).unwrap();
    assert_eq!(hidden_ends(&parts[0]).len(), 1);
    assert!(!parts[0].nodes[2].hide_edge);
    assert!(same_seg(
        hidden_ends(&parts[1])[0],
        ((20.0, 0.0), (30.0, 0.0))
    ));
}

#[test]
fn joining_paths_keeps_hidden_segments_and_the_joining_segment_shows_its_line() {
    let mut a = line(&[(0.0, 0.0), (10.0, 0.0), (20.0, 0.0)]);
    a.set_edge_hidden(0, true);
    let mut b = line(&[(40.0, 0.0), (50.0, 0.0), (60.0, 0.0)]);
    b.set_edge_hidden(1, true);
    // Join a's start with b's end: both are turned round first.
    let mut paths = vec![a.clone(), b.clone()];
    assert!(join_paths(&mut paths, (0, 0), (1, 2), false));
    let h = hidden_ends(&paths[0]);
    assert_eq!(h.len(), 2, "{h:?}");
    assert!(h.iter().any(|&s| same_seg(s, ((0.0, 0.0), (10.0, 0.0)))));
    assert!(h.iter().any(|&s| same_seg(s, ((50.0, 0.0), (60.0, 0.0)))));
    // Averaged join: the merged node keeps the right-hand path's first segment shown.
    let mut paths = vec![a.clone(), b.clone()];
    assert!(join_paths(&mut paths, (0, 2), (1, 0), true));
    assert_eq!(hidden_ends(&paths[0]).len(), 2);
    // Closing a path: the new closing segment shows, even over a stale flag on the end node.
    let mut c = line(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)]);
    c.set_edge_hidden(1, true);
    c.nodes[3].hide_edge = true;
    let mut paths = vec![c];
    assert!(join_paths(&mut paths, (0, 0), (0, 3), false));
    assert!(paths[0].closed);
    let h = hidden_ends(&paths[0]);
    assert!(
        h.len() == 1 && same_seg(h[0], ((10.0, 0.0), (10.0, 10.0))),
        "{h:?}"
    );
}

#[test]
fn deleting_nodes_merges_segments_and_hides_only_what_was_all_hidden() {
    let mut p = SubPath {
        nodes: vec![
            Node::corner(0.0, 0.0),
            Node::corner(50.0, -20.0),
            Node::corner(100.0, 0.0),
            Node::corner(100.0, 100.0),
            Node::corner(0.0, 100.0),
        ],
        closed: true,
    };
    p.set_edge_hidden(1, true);
    p.set_edge_hidden(2, true);
    // Delete node 2: segments 1 and 2 merge, both were hidden: the merged one stays hidden.
    let mut q = p.clone();
    assert!(delete_nodes(&mut q, &[2]));
    let h = hidden_ends(&q);
    assert!(
        h.len() == 1 && same_seg(h[0], ((50.0, -20.0), (100.0, 100.0))),
        "{h:?}"
    );
    // Only the first of two merged pieces hidden: the merged one shows.
    let mut r = p.clone();
    r.set_edge_hidden(2, false);
    assert!(delete_nodes(&mut r, &[2]));
    assert!(hidden_ends(&r).is_empty(), "{:?}", hidden_ends(&r));
    // Delete node 1: segment 0 (shown) and 1 (hidden) merge and show; segment 2 stays hidden.
    let mut q = p.clone();
    assert!(delete_nodes(&mut q, &[1]));
    let h = hidden_ends(&q);
    assert!(
        h.len() == 1 && same_seg(h[0], ((100.0, 0.0), (100.0, 100.0))),
        "{h:?}"
    );
}

#[test]
fn edge_stroke_op_hides_and_shows_segments_between_selected_neighbours() {
    let hide = PathOp::EdgeStroke { hidden: true };
    let mut paths = vec![rectangle_path()];
    assert!(apply_op(&mut paths, &hide, &[(0, 1)]).is_err());
    assert!(
        apply_op(&mut paths, &hide, &[(0, 0), (0, 2)]).is_err(),
        "nodes 0 and 2 are no neighbours"
    );
    // Nodes 3 and 0 are neighbours through the closing segment.
    assert_eq!(apply_op(&mut paths, &hide, &[(0, 0), (0, 3)]).unwrap(), 1);
    assert!(paths[0].edge_hidden(3));
    // Three neighbouring nodes: two segments.
    assert_eq!(
        apply_op(&mut paths, &hide, &[(0, 0), (0, 1), (0, 2)]).unwrap(),
        2
    );
    let show = PathOp::EdgeStroke { hidden: false };
    let all = [(0, 0), (0, 1), (0, 2), (0, 3)];
    assert_eq!(apply_op(&mut paths, &show, &all).unwrap(), 3);
    assert!(!nvp_core::has_hidden_edges(&paths));
}

#[test]
fn moving_smoothing_and_rebuilding_ops_keep_or_clear_hidden_segments_as_documented() {
    // Kept: node moves, kind changes, smoothing (the nodes stay).
    let mut paths = vec![square_hidden_top()];
    move_nodes(&mut paths, &[(0, 2)], 5.0, 5.0);
    apply_op(&mut paths, &PathOp::Kind(NodeKind::Smooth), &[(0, 0)]).unwrap();
    apply_op(&mut paths, &PathOp::SmoothHandles, &[]).unwrap();
    assert!(paths[0].edge_hidden(0) && !paths[0].edge_hidden(1));
    // Simplify that removes nodes makes a new outline: cleared. One that removes nothing
    // gives the path back as it was, flags and all.
    let mut busy = SubPath {
        nodes: [
            (0.0, 0.0),
            (50.0, 0.0),
            (100.0, 0.0),
            (100.0, 50.0),
            (100.0, 100.0),
        ]
        .iter()
        .chain([(50.0, 100.0), (0.0, 100.0), (0.0, 50.0)].iter())
        .map(|p| Node::corner(p.0, p.1))
        .collect(),
        closed: true,
    };
    busy.set_edge_hidden(0, true);
    let simple = simplify_path(&busy, 1.0);
    assert!(simple.nodes.len() < busy.nodes.len());
    assert!(!simple.has_hidden_edges());
    assert!(simplify_path(&square_hidden_top(), 1.0).edge_hidden(0));
    // Offset makes new outlines: cleared.
    for o in offset_path(&square_hidden_top(), 5.0, OffsetJoin::Round) {
        assert!(!o.has_hidden_edges());
    }
    // Expanding the stroke leaves the hidden edge out.
    let style = nvp_core::StrokeStyle::solid([0, 0, 0, 255], 10.0);
    let data = VectorData {
        paths: expand_stroke(&[square_hidden_top()], &style),
        ..VectorData::default()
    };
    assert!(
        !crate::contains(&data, (50.0, -2.0)),
        "no outline over the hidden edge"
    );
    assert!(
        crate::contains(&data, (-2.0, 50.0)),
        "the left edge is expanded"
    );
}
