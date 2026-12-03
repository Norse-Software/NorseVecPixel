//! Plain groups drawn straight onto what is below them.
//!
//! A group is normally drawn into a picture of its own (on a transparent backdrop) which is then
//! blended onto the layers below it. For a PLAIN group (Normal, full opacity, no mask, no
//! effects, no blend ranges, not clipped, not a live group) whose visible children are all
//! Normal-mode, unclipped layers without blend ranges and with no adjustment or filter layer
//! among them, that gives the same picture as drawing the children one by one straight onto the
//! layers below: "source over" is associative. The renderers (`nvp-raster::composite`, the GPU
//! compositor) therefore open such groups up (`Document::draw_steps`) and save the group's
//! picture and its extra blending pass (with many placed SVG files, each a group of shapes, most
//! of the work).
//!
//! The edge rule (`edges.rs`) mixes drawn content on sRGB-encoded values. A group of drawn
//! content mixes ITS edges that way too, and "source over" on encoded values is just as
//! associative, so a group whose children all mix the same way as the group does opens up as
//! well; their own alpha must then not be faded by an opacity or a mask (that part of the rule
//! mixes in linear light, which is not associative with the encoded part). A group whose
//! children mix in different ways stays a picture of its own.

use crate::blend::BlendMode;
use crate::{Document, LayerId, LayerKind};

/// One step of drawing a list of layers (bottom first).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawStep {
    /// Draw this layer (a group as a picture of its own).
    Layer(LayerId),
    /// A plain group that was opened up: its children follow as steps of their own; the group
    /// itself draws nothing.
    Opened(LayerId),
}

impl Document {
    /// Whether group `id` gives the same picture when its visible children are drawn straight
    /// onto the layers below it (see the module comment).
    pub fn passes_through(&self, id: LayerId) -> bool {
        let Some(g) = self.layer(id) else {
            return false;
        };
        let has_ranges = |l: &crate::Layer| l.blend_if.is_some_and(|b| !b.is_open());
        let masked = |c: LayerId, l: &crate::Layer| l.mask_enabled && self.mask(c).is_some();
        if g.kind != LayerKind::Group
            || g.group_mode.is_live()
            || g.blend != BlendMode::Normal
            || g.opacity != 1.0
            || g.fill_opacity != 1.0
            || g.clipped
            || has_ranges(g)
            || masked(id, g)
            || g.effects.as_ref().is_some_and(|e| !e.is_identity())
        {
            return false;
        }
        let edges = self.blends_edges(id);
        for &c in &g.children {
            let Some(child) = self.layer(c) else {
                continue;
            };
            if !child.visible {
                continue;
            }
            if !matches!(
                child.kind,
                LayerKind::Pixel | LayerKind::Group | LayerKind::Fill
            ) || child.blend != BlendMode::Normal
                || child.clipped
                || has_ranges(child)
                || self.blends_edges(c) != edges
            {
                return false;
            }
            if edges && (child.opacity != 1.0 || child.fill_opacity != 1.0 || masked(c, child)) {
                return false;
            }
        }
        true
    }

    /// The steps that draw `ids` (bottom first) with every visible plain group opened up, also
    /// inside each other; `may_open` can keep a group closed (a renderer that has more to do
    /// with a group's own picture).
    pub fn draw_steps(&self, ids: &[LayerId], may_open: &dyn Fn(LayerId) -> bool) -> Vec<DrawStep> {
        let mut out = Vec::with_capacity(ids.len());
        self.push_steps(ids, may_open, &mut out, 0);
        out
    }

    fn push_steps(
        &self,
        ids: &[LayerId],
        may_open: &dyn Fn(LayerId) -> bool,
        out: &mut Vec<DrawStep>,
        depth: usize,
    ) {
        for &id in ids {
            let open = depth < 64
                && self
                    .layer(id)
                    .is_some_and(|l| l.visible && l.kind == LayerKind::Group)
                && may_open(id)
                && self.passes_through(id);
            if open {
                out.push(DrawStep::Opened(id));
                let children = self
                    .layer(id)
                    .map(|l| l.children.clone())
                    .unwrap_or_default();
                self.push_steps(&children, may_open, out, depth + 1);
            } else {
                out.push(DrawStep::Layer(id));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn group_of(doc: &mut Document, n: usize) -> (LayerId, Vec<LayerId>) {
        let g = doc.add_layer(None, "G", LayerKind::Group).unwrap();
        let kids = (0..n)
            .map(|i| {
                doc.add_layer(Some(g), format!("L{i}"), LayerKind::Pixel)
                    .unwrap()
            })
            .collect();
        (g, kids)
    }

    #[test]
    fn plain_groups_open_and_anything_that_needs_its_own_picture_does_not() {
        let mut doc = Document::new(64, 64, 72.0);
        let bg = doc.add_layer(None, "bg", LayerKind::Pixel).unwrap();
        let (g, kids) = group_of(&mut doc, 3);
        assert!(doc.passes_through(g));
        let steps = doc.draw_steps(doc.roots(), &|_| true);
        assert_eq!(
            steps,
            vec![
                DrawStep::Layer(bg),
                DrawStep::Opened(g),
                DrawStep::Layer(kids[0]),
                DrawStep::Layer(kids[1]),
                DrawStep::Layer(kids[2]),
            ]
        );
        // A renderer may keep it closed.
        assert_eq!(doc.draw_steps(&[g], &|_| false), vec![DrawStep::Layer(g)]);
        // Children with opacity or a mask are fine in a group of plain pixels.
        doc.layer_mut(kids[1]).unwrap().opacity = 0.4;
        assert!(doc.passes_through(g));

        type Change = fn(&mut Document, LayerId, &[LayerId]);
        let breakers: [(&str, Change); 7] = [
            ("group opacity", |d, g, _| {
                d.layer_mut(g).unwrap().opacity = 0.5
            }),
            ("group blend", |d, g, _| {
                d.layer_mut(g).unwrap().blend = BlendMode::Multiply
            }),
            ("child blend", |d, _, k| {
                d.layer_mut(k[0]).unwrap().blend = BlendMode::Screen
            }),
            ("clipped child", |d, _, k| {
                d.layer_mut(k[2]).unwrap().clipped = true
            }),
            ("fill opacity", |d, g, _| {
                d.layer_mut(g).unwrap().fill_opacity = 0.5
            }),
            ("adjustment inside", |d, g, _| {
                d.add_layer(Some(g), "A", LayerKind::Adjustment).unwrap();
            }),
            ("live group", |d, g, _| {
                d.layer_mut(g).unwrap().group_mode = crate::livegroup::GroupMode::Mean
            }),
        ];
        for (what, change) in breakers {
            let mut d = doc.clone();
            change(&mut d, g, &kids);
            assert!(!d.passes_through(g), "{what}");
        }
        // A hidden child does not count; a hidden group is not opened.
        let mut d = doc.clone();
        d.layer_mut(kids[0]).unwrap().blend = BlendMode::Screen;
        d.layer_mut(kids[0]).unwrap().visible = false;
        assert!(d.passes_through(g));
        d.layer_mut(g).unwrap().visible = false;
        assert_eq!(d.draw_steps(&[g], &|_| true), vec![DrawStep::Layer(g)]);
    }

    #[test]
    fn nested_plain_groups_open_all_the_way_down() {
        let mut doc = Document::new(32, 32, 72.0);
        let outer = doc.add_layer(None, "outer", LayerKind::Group).unwrap();
        let inner = doc
            .add_layer(Some(outer), "inner", LayerKind::Group)
            .unwrap();
        let a = doc.add_layer(Some(inner), "a", LayerKind::Pixel).unwrap();
        let b = doc.add_layer(Some(outer), "b", LayerKind::Pixel).unwrap();
        assert_eq!(
            doc.draw_steps(&[outer], &|_| true),
            vec![
                DrawStep::Opened(outer),
                DrawStep::Opened(inner),
                DrawStep::Layer(a),
                DrawStep::Layer(b),
            ]
        );
        // The inner group with its own opacity is drawn as a picture inside the opened outer.
        doc.layer_mut(inner).unwrap().opacity = 0.5;
        assert_eq!(
            doc.draw_steps(&[outer], &|_| true),
            vec![
                DrawStep::Opened(outer),
                DrawStep::Layer(inner),
                DrawStep::Layer(b),
            ]
        );
    }
}
