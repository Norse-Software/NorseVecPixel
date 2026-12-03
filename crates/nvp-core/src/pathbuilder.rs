//! Builds subpaths from the drawing commands SVG and other formats use.

use crate::vector::{Node, SubPath};

/// Collects `move_to` / `line_to` / `cubic_to` / `close` calls into subpaths. Curves set the
/// handles of the nodes at their two ends.
#[derive(Default)]
pub struct PathBuilder {
    done: Vec<SubPath>,
    nodes: Vec<Node>,
}

impl PathBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn move_to(&mut self, x: f32, y: f32) {
        self.finish(false);
        self.nodes.push(Node::corner(x, y));
    }

    pub fn line_to(&mut self, x: f32, y: f32) {
        self.nodes.push(Node::corner(x, y));
    }

    pub fn cubic_to(&mut self, c1: (f32, f32), c2: (f32, f32), x: f32, y: f32) {
        if let Some(last) = self.nodes.last_mut() {
            last.h_out = Some(c1);
        }
        self.nodes.push(Node {
            x,
            y,
            h_in: Some(c2),
            h_out: None,
            hide_edge: false,
        });
    }

    /// A quadratic curve, turned into the equivalent cubic one.
    pub fn quad_to(&mut self, c: (f32, f32), x: f32, y: f32) {
        let (px, py) = self.nodes.last().map_or((x, y), |n| (n.x, n.y));
        let c1 = (px + 2.0 / 3.0 * (c.0 - px), py + 2.0 / 3.0 * (c.1 - py));
        let c2 = (x + 2.0 / 3.0 * (c.0 - x), y + 2.0 / 3.0 * (c.1 - y));
        self.cubic_to(c1, c2, x, y);
    }

    /// Closes the current subpath. If the last node sits on the first one, they are merged (a
    /// closing curve then gives the first node its incoming handle).
    pub fn close(&mut self) {
        self.finish(true);
    }

    fn finish(&mut self, closed: bool) {
        let mut nodes = std::mem::take(&mut self.nodes);
        if nodes.is_empty() {
            return;
        }
        if closed && nodes.len() > 1 {
            let (first, last) = (nodes[0], nodes[nodes.len() - 1]);
            if (first.x - last.x).abs() < 1e-4 && (first.y - last.y).abs() < 1e-4 {
                nodes[0].h_in = last.h_in;
                nodes.pop();
            }
        }
        self.done.push(SubPath { nodes, closed });
    }

    pub fn build(mut self) -> Vec<SubPath> {
        self.finish(false);
        self.done
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curves_set_handles_and_closing_merges_the_end_node() {
        let mut b = PathBuilder::new();
        b.move_to(0.0, 0.0);
        b.cubic_to((5.0, 0.0), (10.0, 5.0), 10.0, 10.0);
        b.line_to(0.0, 10.0);
        b.cubic_to((0.0, 6.0), (-2.0, 2.0), 0.0, 0.0);
        b.close();
        b.move_to(20.0, 20.0);
        b.line_to(30.0, 30.0);
        let paths = b.build();
        assert_eq!(paths.len(), 2);
        assert!(paths[0].closed && !paths[1].closed);
        assert_eq!(
            paths[0].nodes.len(),
            3,
            "the node on top of the start was merged"
        );
        assert_eq!(paths[0].nodes[0].h_out, Some((5.0, 0.0)));
        assert_eq!(paths[0].nodes[0].h_in, Some((-2.0, 2.0)));
        assert_eq!(paths[0].nodes[1].h_in, Some((10.0, 5.0)));
        assert_eq!(paths[0].nodes[2].h_out, Some((0.0, 6.0)));
    }

    #[test]
    fn quadratic_curves_become_cubic_ones() {
        let mut b = PathBuilder::new();
        b.move_to(0.0, 0.0);
        b.quad_to((6.0, 0.0), 6.0, 6.0);
        let p = b.build();
        assert_eq!(p[0].nodes[0].h_out, Some((4.0, 0.0)));
        assert_eq!(p[0].nodes[1].h_in, Some((6.0, 2.0)));
    }
}
