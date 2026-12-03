//! Minimum s-t cut / maximum flow on a sparse graph, by the search-tree algorithm of Boykov and
//! Kolmogorov, "An Experimental Comparison of Min-Cut/Max-Flow Algorithms for Energy
//! Minimization in Vision" (IEEE TPAMI 26(9), 2004). Written from the description in that
//! paper; no code of the authors' (GPL) library was used or read.
//!
//! Two search trees grow from the source S and the sink T through edges with spare capacity.
//! When they touch, the path between the terminals is augmented by its bottleneck; nodes whose
//! link to their parent became saturated are "orphans" and look for a new parent in their own
//! tree whose chain still reaches the terminal (the shortest such chain is preferred, tracked
//! with time stamps and distances as the paper suggests); orphans that find none become free.
//! The algorithm stops when no active node can grow its tree any more; the nodes of the S tree
//! are then exactly those still reachable from the source, i.e. the source side of a minimum
//! cut.
//!
//! Capacities are integers so that every saturation is exact and the result never depends on
//! rounding. Everything runs on one thread in a fixed order, so the cut is deterministic.

use std::collections::VecDeque;

const NONE: u32 = u32::MAX;
const TERMINAL: u32 = u32::MAX - 1;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tree {
    Free,
    Source,
    Sink,
}

#[derive(Clone, Copy, Debug)]
struct Arc {
    /// The node the arc goes to.
    to: u32,
    /// The next arc leaving the same node.
    next: u32,
    /// Spare capacity.
    cap: i32,
}

/// A graph for one cut. Arcs come in pairs (`2k`, `2k + 1`): an edge and its reverse.
#[derive(Clone, Debug)]
pub struct Graph {
    first: Vec<u32>,
    arcs: Vec<Arc>,
    /// Spare terminal capacity: positive = from the source, negative = to the sink.
    tcap: Vec<i64>,
    /// Flow already forced through both terminal links of a node.
    flow: i64,
    tree: Vec<Tree>,
}

impl Graph {
    /// A graph with `nodes` nodes and room for `edges` edges.
    pub fn new(nodes: usize, edges: usize) -> Self {
        Self {
            first: vec![NONE; nodes],
            arcs: Vec::with_capacity(edges * 2),
            tcap: vec![0; nodes],
            flow: 0,
            tree: vec![Tree::Free; nodes],
        }
    }

    pub fn nodes(&self) -> usize {
        self.first.len()
    }

    /// Adds an edge `a -> b` with capacity `ab` and its reverse with capacity `ba` (negative
    /// capacities count as 0). Out-of-range nodes and loops are ignored.
    pub fn add_edge(&mut self, a: usize, b: usize, ab: i32, ba: i32) {
        let n = self.first.len();
        if a >= n || b >= n || a == b || self.arcs.len() + 2 > (TERMINAL - 1) as usize {
            return;
        }
        let k = self.arcs.len() as u32;
        self.arcs.push(Arc {
            to: b as u32,
            next: self.first[a],
            cap: ab.max(0),
        });
        self.first[a] = k;
        self.arcs.push(Arc {
            to: a as u32,
            next: self.first[b],
            cap: ba.max(0),
        });
        self.first[b] = k + 1;
    }

    /// Adds capacities from the source to `i` and from `i` to the sink. Only their difference
    /// matters for the cut; the common part is counted as flow at once.
    pub fn add_terminal(&mut self, i: usize, source: i32, sink: i32) {
        if i >= self.first.len() {
            return;
        }
        let (s, t) = (i64::from(source.max(0)), i64::from(sink.max(0)));
        self.flow += s.min(t);
        self.tcap[i] += s - t;
    }

    /// Runs the algorithm and returns the maximum flow (= the capacity of the minimum cut).
    pub fn max_flow(&mut self) -> i64 {
        Solver::new(self).run()
    }

    /// After `max_flow`: true when node `i` is on the source side of the cut.
    pub fn source_side(&self, i: usize) -> bool {
        self.tree.get(i) == Some(&Tree::Source)
    }
}

struct Solver<'a> {
    g: &'a mut Graph,
    parent: Vec<u32>,
    stamp: Vec<u32>,
    dist: Vec<u32>,
    time: u32,
    active: VecDeque<u32>,
    queued: Vec<bool>,
    orphans: VecDeque<u32>,
}

impl<'a> Solver<'a> {
    fn new(g: &'a mut Graph) -> Self {
        let n = g.first.len();
        let mut s = Self {
            parent: vec![NONE; n],
            stamp: vec![0; n],
            dist: vec![0; n],
            time: 0,
            active: VecDeque::new(),
            queued: vec![false; n],
            orphans: VecDeque::new(),
            g,
        };
        for i in 0..n {
            let c = s.g.tcap[i];
            s.g.tree[i] = if c > 0 {
                Tree::Source
            } else if c < 0 {
                Tree::Sink
            } else {
                Tree::Free
            };
            if c != 0 {
                s.parent[i] = TERMINAL;
                s.dist[i] = 1;
                s.activate(i as u32);
            }
        }
        s
    }

    fn activate(&mut self, i: u32) {
        if !self.queued[i as usize] {
            self.queued[i as usize] = true;
            self.active.push_back(i);
        }
    }

    /// The spare capacity of arc `a` in the direction flow travels in tree `t`: away from the
    /// source in S (`a` leaves the S node), towards the sink in T (`a` enters the T node).
    fn sister(a: u32) -> u32 {
        a ^ 1
    }

    fn run(mut self) -> i64 {
        // Growth finds an arc joining the two trees; none = the flow is maximal.
        while let Some(bridge) = self.grow() {
            self.time = self.time.wrapping_add(1).max(1);
            self.augment(bridge);
            self.adopt();
        }
        self.g.flow
    }

    /// Grows the trees from the active nodes until an arc from an S node to a T node is found
    /// (returned as the arc index, leaving the S node). `None` = the flow is maximal.
    fn grow(&mut self) -> Option<u32> {
        while let Some(&i) = self.active.front() {
            let tree = self.g.tree[i as usize];
            if tree == Tree::Free {
                self.active.pop_front();
                self.queued[i as usize] = false;
                continue;
            }
            let mut a = self.g.first[i as usize];
            while a != NONE {
                let arc = self.g.arcs[a as usize];
                let j = arc.to as usize;
                // Spare capacity in the direction the tree grows.
                let spare = match tree {
                    Tree::Source => arc.cap,
                    _ => self.g.arcs[Self::sister(a) as usize].cap,
                };
                if spare > 0 {
                    let other = self.g.tree[j];
                    if other == Tree::Free {
                        self.g.tree[j] = tree;
                        // The parent link is stored as the arc leaving the child.
                        self.parent[j] = Self::sister(a);
                        self.stamp[j] = self.stamp[i as usize];
                        self.dist[j] = self.dist[i as usize].saturating_add(1);
                        self.activate(j as u32);
                    } else if other != tree {
                        // The trees touch. The node stays active (it may have more bridges).
                        return Some(if tree == Tree::Source {
                            a
                        } else {
                            Self::sister(a)
                        });
                    }
                }
                a = arc.next;
            }
            // Every neighbour looked at: the node becomes passive.
            self.active.pop_front();
            self.queued[i as usize] = false;
        }
        None
    }

    fn augment(&mut self, bridge: u32) {
        let s_node = self.g.arcs[Self::sister(bridge) as usize].to;
        let t_node = self.g.arcs[bridge as usize].to;
        // Bottleneck.
        let mut b = i64::from(self.g.arcs[bridge as usize].cap);
        let mut x = s_node as usize;
        loop {
            let p = self.parent[x];
            if p == TERMINAL {
                b = b.min(self.g.tcap[x]);
                break;
            }
            // Flow runs parent -> x, i.e. along the sister of the stored arc.
            b = b.min(i64::from(self.g.arcs[Self::sister(p) as usize].cap));
            x = self.g.arcs[p as usize].to as usize;
        }
        let mut x = t_node as usize;
        loop {
            let p = self.parent[x];
            if p == TERMINAL {
                b = b.min(-self.g.tcap[x]);
                break;
            }
            b = b.min(i64::from(self.g.arcs[p as usize].cap));
            x = self.g.arcs[p as usize].to as usize;
        }
        if b <= 0 {
            return;
        }
        let bi = b as i32;
        self.g.arcs[bridge as usize].cap -= bi;
        self.g.arcs[Self::sister(bridge) as usize].cap += bi;
        // Source side.
        let mut x = s_node as usize;
        loop {
            let p = self.parent[x];
            if p == TERMINAL {
                self.g.tcap[x] -= b;
                if self.g.tcap[x] == 0 {
                    self.make_orphan(x);
                }
                break;
            }
            let down = Self::sister(p) as usize;
            self.g.arcs[down].cap -= bi;
            self.g.arcs[p as usize].cap += bi;
            let next = self.g.arcs[p as usize].to as usize;
            if self.g.arcs[down].cap == 0 {
                self.make_orphan(x);
            }
            x = next;
        }
        // Sink side.
        let mut x = t_node as usize;
        loop {
            let p = self.parent[x];
            if p == TERMINAL {
                self.g.tcap[x] += b;
                if self.g.tcap[x] == 0 {
                    self.make_orphan(x);
                }
                break;
            }
            self.g.arcs[p as usize].cap -= bi;
            self.g.arcs[Self::sister(p) as usize].cap += bi;
            let next = self.g.arcs[p as usize].to as usize;
            if self.g.arcs[p as usize].cap == 0 {
                self.make_orphan(x);
            }
            x = next;
        }
        self.g.flow += b;
    }

    fn make_orphan(&mut self, x: usize) {
        self.parent[x] = NONE;
        self.orphans.push_back(x as u32);
    }

    /// Spare capacity of the link from `j` (a candidate parent) to `x` in tree `tree`, where
    /// `a` is the arc `x -> j`.
    fn link_spare(&self, tree: Tree, a: u32) -> i32 {
        match tree {
            Tree::Source => self.g.arcs[Self::sister(a) as usize].cap,
            _ => self.g.arcs[a as usize].cap,
        }
    }

    /// The length of `j`'s chain to its terminal, or `None` when it ends at an orphan.
    fn origin_distance(&mut self, j: usize) -> Option<u32> {
        let mut d = 0u32;
        let mut y = j;
        loop {
            if self.stamp[y] == self.time {
                d = d.saturating_add(self.dist[y]);
                break;
            }
            let p = self.parent[y];
            d = d.saturating_add(1);
            if p == TERMINAL {
                self.stamp[y] = self.time;
                self.dist[y] = 1;
                break;
            }
            if p == NONE {
                return None;
            }
            y = self.g.arcs[p as usize].to as usize;
        }
        // Mark the chain as checked for this round.
        let mut y = j;
        let mut dd = d;
        while self.stamp[y] != self.time {
            self.stamp[y] = self.time;
            self.dist[y] = dd;
            dd = dd.saturating_sub(1);
            y = self.g.arcs[self.parent[y] as usize].to as usize;
        }
        Some(d)
    }

    fn adopt(&mut self) {
        while let Some(x) = self.orphans.pop_front() {
            let x = x as usize;
            let tree = self.g.tree[x];
            if tree == Tree::Free || self.parent[x] != NONE {
                continue;
            }
            // Look for the neighbour in the same tree with the shortest valid chain.
            let mut best: Option<(u32, u32)> = None;
            let mut a = self.g.first[x];
            while a != NONE {
                let arc = self.g.arcs[a as usize];
                let j = arc.to as usize;
                if self.g.tree[j] == tree
                    && self.link_spare(tree, a) > 0
                    && let Some(d) = self.origin_distance(j)
                    && best.is_none_or(|(_, bd)| d < bd)
                {
                    best = Some((a, d));
                }
                a = arc.next;
            }
            if let Some((a, d)) = best {
                self.parent[x] = a;
                self.stamp[x] = self.time;
                self.dist[x] = d.saturating_add(1);
                continue;
            }
            // No parent: x leaves its tree. Its neighbours that could feed it become active,
            // its children become orphans.
            let mut a = self.g.first[x];
            while a != NONE {
                let arc = self.g.arcs[a as usize];
                let j = arc.to as usize;
                if self.g.tree[j] == tree {
                    if self.link_spare(tree, a) > 0 {
                        self.activate(j as u32);
                    }
                    let p = self.parent[j];
                    if p != NONE && p != TERMINAL && self.g.arcs[p as usize].to as usize == x {
                        self.make_orphan(j);
                    }
                }
                a = arc.next;
            }
            self.g.tree[x] = Tree::Free;
        }
    }
}

/// A 4-connected grid graph of `w` x `h` nodes (node = `y * w + x`).
pub fn grid(w: usize, h: usize) -> Graph {
    let edges = w.saturating_sub(1) * h + w * h.saturating_sub(1);
    Graph::new(w * h, edges)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Edmonds-Karp on a dense matrix: the answer key.
    fn reference(n: usize, edges: &[(usize, usize, i32, i32)], term: &[(i32, i32)]) -> i64 {
        let s = n;
        let t = n + 1;
        let m = n + 2;
        let mut c = vec![vec![0i64; m]; m];
        for &(a, b, ab, ba) in edges {
            if a != b {
                c[a][b] += i64::from(ab.max(0));
                c[b][a] += i64::from(ba.max(0));
            }
        }
        for (i, &(so, si)) in term.iter().enumerate() {
            c[s][i] += i64::from(so.max(0));
            c[i][t] += i64::from(si.max(0));
        }
        let mut flow = 0;
        loop {
            let mut prev = vec![usize::MAX; m];
            prev[s] = s;
            let mut q = VecDeque::from([s]);
            while let Some(u) = q.pop_front() {
                for v in 0..m {
                    if prev[v] == usize::MAX && c[u][v] > 0 {
                        prev[v] = u;
                        q.push_back(v);
                    }
                }
            }
            if prev[t] == usize::MAX {
                return flow;
            }
            let mut b = i64::MAX;
            let mut v = t;
            while v != s {
                b = b.min(c[prev[v]][v]);
                v = prev[v];
            }
            let mut v = t;
            while v != s {
                c[prev[v]][v] -= b;
                c[v][prev[v]] += b;
                v = prev[v];
            }
            flow += b;
        }
    }

    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            self.0 >> 33
        }
        fn below(&mut self, n: u64) -> u64 {
            self.next() % n.max(1)
        }
    }

    fn cut_capacity(
        g: &Graph,
        n: usize,
        edges: &[(usize, usize, i32, i32)],
        term: &[(i32, i32)],
    ) -> i64 {
        let mut c = 0;
        for &(a, b, ab, ba) in edges {
            if a == b {
                continue;
            }
            if g.source_side(a) && !g.source_side(b) {
                c += i64::from(ab.max(0));
            }
            if g.source_side(b) && !g.source_side(a) {
                c += i64::from(ba.max(0));
            }
        }
        for (i, &(so, si)) in term.iter().enumerate().take(n) {
            if g.source_side(i) {
                c += i64::from(si.max(0));
            } else {
                c += i64::from(so.max(0));
            }
        }
        c
    }

    #[test]
    fn random_graphs_give_the_reference_flow_and_a_cut_of_the_same_capacity() {
        let mut r = Lcg(7);
        for round in 0..400 {
            let n = 1 + r.below(14) as usize;
            let ne = r.below(40) as usize;
            let edges: Vec<_> = (0..ne)
                .map(|_| {
                    (
                        r.below(n as u64) as usize,
                        r.below(n as u64) as usize,
                        r.below(10) as i32 - 2,
                        r.below(10) as i32 - 2,
                    )
                })
                .collect();
            let term: Vec<_> = (0..n)
                .map(|_| (r.below(12) as i32 - 3, r.below(12) as i32 - 3))
                .collect();
            let mut g = Graph::new(n, ne);
            for &(a, b, ab, ba) in &edges {
                g.add_edge(a, b, ab, ba);
            }
            for (i, &(so, si)) in term.iter().enumerate() {
                g.add_terminal(i, so, si);
            }
            let f = g.max_flow();
            let want = reference(n, &edges, &term);
            assert_eq!(f, want, "round {round}");
            // Max-flow min-cut: the S tree is a cut of exactly that capacity.
            assert_eq!(cut_capacity(&g, n, &edges, &term), f, "round {round}");
        }
    }

    #[test]
    fn a_grid_is_cut_along_its_weakest_column() {
        let (w, h) = (12, 6);
        let mut g = grid(w, h);
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                if x + 1 < w {
                    let c = if x == 7 { 1 } else { 50 };
                    g.add_edge(i, i + 1, c, c);
                }
                if y + 1 < h {
                    g.add_edge(i, i + w, 50, 50);
                }
            }
            g.add_terminal(y * w, 1000, 0);
            g.add_terminal(y * w + w - 1, 0, 1000);
        }
        assert_eq!(g.max_flow(), h as i64);
        for y in 0..h {
            for x in 0..w {
                assert_eq!(g.source_side(y * w + x), x <= 7, "{x},{y}");
            }
        }
    }

    #[test]
    fn empty_and_disconnected_graphs_are_fine() {
        let mut g = Graph::new(0, 0);
        assert_eq!(g.max_flow(), 0);
        let mut g = Graph::new(3, 0);
        g.add_terminal(0, 5, 2);
        g.add_terminal(1, 0, 4);
        g.add_edge(0, 7, 3, 3); // ignored: no such node
        g.add_edge(2, 2, 3, 3); // ignored: a loop
        assert_eq!(g.max_flow(), 2);
        assert!(g.source_side(0));
        assert!(!g.source_side(1));
        assert!(!g.source_side(2));
        assert!(!g.source_side(99));
    }

    #[test]
    fn a_large_grid_runs_and_is_deterministic() {
        let (w, h) = (200, 150);
        let build = || {
            let mut r = Lcg(99);
            let mut g = grid(w, h);
            for y in 0..h {
                for x in 0..w {
                    let i = y * w + x;
                    if x + 1 < w {
                        let c = 1 + r.below(30) as i32;
                        g.add_edge(i, i + 1, c, c);
                    }
                    if y + 1 < h {
                        let c = 1 + r.below(30) as i32;
                        g.add_edge(i, i + w, c, c);
                    }
                    let d = r.below(40) as i32 - 20;
                    g.add_terminal(i, d.max(0), (-d).max(0));
                }
            }
            g
        };
        let mut a = build();
        let mut b = build();
        assert_eq!(a.max_flow(), b.max_flow());
        assert!((0..w * h).all(|i| a.source_side(i) == b.source_side(i)));
    }
}
