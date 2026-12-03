//! The layer list as the Layers panel shows it, and where a dragged row lands.
//!
//! The document keeps a layer's own filters and adjustments in a group of its own (made by
//! `Ui::add_effect_layer`): the group holds the layer at the bottom and only filter and
//! adjustment layers above it, so they act on that layer alone. The panel does not show such a
//! group as a group: it shows the layer, with an `fx` mark and a fold arrow, and its effects one
//! level deeper under it (with its layer styles), as people expect from other editors. Nothing
//! in the document changes for this; it is only how the list is drawn.

use std::collections::HashSet;

use nvp_core::{Document, LayerId, LayerKind};

/// How far a level of the tree is indented, in points.
pub(crate) const INDENT: f32 = 14.0;

/// What a row of the list stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RowKind {
    /// An ordinary layer, or a group (whose children follow, one level deeper).
    Plain,
    /// A layer with effects of its own: filter or adjustment layers in `wrapper` (the group made
    /// for them; `None` when the layer only has layer styles) and/or layer styles. `count` is
    /// how many there are; with `open` their rows follow, one level deeper.
    Owner {
        wrapper: Option<LayerId>,
        open: bool,
        count: usize,
    },
    /// A filter or adjustment layer that acts on one layer only (it sits in `wrapper`).
    Effect { wrapper: LayerId, last: bool },
    /// A layer style (key in `nvp_core::EFFECT_SLOTS`) of the row's layer.
    Style { key: &'static str, last: bool },
}

/// One row: the layer it shows, how deep it is drawn, and what it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Row {
    pub id: LayerId,
    pub depth: usize,
    pub kind: RowKind,
}

impl Row {
    /// The layer a drag of this row moves (a layer with its own effects moves with them), or
    /// `None` for a row that cannot be dragged (a layer style).
    pub(crate) fn subject(&self) -> Option<LayerId> {
        match self.kind {
            RowKind::Plain | RowKind::Effect { .. } => Some(self.id),
            RowKind::Owner { wrapper, .. } => Some(wrapper.unwrap_or(self.id)),
            RowKind::Style { .. } => None,
        }
    }

    /// A short word for the row's egui id (rows of one layer differ by it).
    pub(crate) fn tag(&self) -> &'static str {
        match self.kind {
            RowKind::Plain => "plain",
            RowKind::Owner { .. } => "owner",
            RowKind::Effect { .. } => "effect",
            RowKind::Style { key, .. } => key,
        }
    }

    /// Whether the line to the row above it is drawn (an effect or style under its layer), and
    /// whether it is the last such row of its layer.
    pub(crate) fn connector(&self) -> Option<bool> {
        match self.kind {
            RowKind::Effect { last, .. } | RowKind::Style { last, .. } => Some(last),
            _ => None,
        }
    }
}

fn is_effect(doc: &Document, id: LayerId) -> bool {
    doc.layer(id)
        .is_some_and(|l| matches!(l.kind, LayerKind::Adjustment | LayerKind::LiveFilter))
}

/// When `g` is a group that only gives one layer its own effects, that layer and the effect
/// layers (bottom first): an ordinary group (not a live group) whose bottom child is a layer
/// that is neither a group nor an effect, and whose other children (at least one) are all
/// filter or adjustment layers that are not clipped.
pub(crate) fn effect_wrapper(doc: &Document, g: LayerId) -> Option<(LayerId, Vec<LayerId>)> {
    let group = doc.layer(g)?;
    if group.kind != LayerKind::Group || group.group_mode.is_live() || group.children.len() < 2 {
        return None;
    }
    let content = *group.children.first()?;
    let c = doc.layer(content)?;
    if c.kind.is_container() || is_effect(doc, content) {
        return None;
    }
    let effects: Vec<LayerId> = group.children[1..].to_vec();
    let all_effects = effects
        .iter()
        .all(|&e| is_effect(doc, e) && doc.layer(e).is_some_and(|l| !l.clipped));
    all_effects.then_some((content, effects))
}

/// The group that gives `id` its own effects, when there is one.
pub(crate) fn wrapper_of(doc: &Document, id: LayerId) -> Option<LayerId> {
    let parent = doc.layer(id)?.parent?;
    let (content, _) = effect_wrapper(doc, parent)?;
    (content == id).then_some(parent)
}

/// The layer whose blend mode, opacity and visibility the panel shows for `id`: the group that
/// gives it its own effects (that group took over the layer's look when it was made), else the
/// layer itself.
pub(crate) fn look_target(doc: &Document, id: LayerId) -> LayerId {
    wrapper_of(doc, id).unwrap_or(id)
}

/// The keys of the layer styles `id` has, top of the picture first.
fn styles_of(doc: &Document, id: LayerId) -> Vec<&'static str> {
    let Some(fx) = doc.effects(id) else {
        return Vec::new();
    };
    let mut keys: Vec<&'static str> = fx.filters().into_iter().map(|(k, _)| k).collect();
    keys.reverse();
    keys
}

/// The rows of the list, topmost layer first. `collapsed` holds the layers whose effects, and
/// the groups whose layers, are folded away.
pub(crate) fn rows(doc: &Document, collapsed: &HashSet<LayerId>) -> Vec<Row> {
    let mut out = Vec::new();
    let roots = doc.roots().to_vec();
    add_list(doc, &roots, 0, collapsed, &mut out);
    out
}

fn add_list(
    doc: &Document,
    ids: &[LayerId],
    depth: usize,
    collapsed: &HashSet<LayerId>,
    out: &mut Vec<Row>,
) {
    for &id in ids.iter().rev() {
        let Some(layer) = doc.layer(id) else {
            continue;
        };
        if let Some((content, effects)) = effect_wrapper(doc, id) {
            add_owner(doc, content, Some((id, effects)), depth, collapsed, out);
            continue;
        }
        if !styles_of(doc, id).is_empty() && !is_effect(doc, id) {
            add_owner(doc, id, None, depth, collapsed, out);
        } else {
            out.push(Row {
                id,
                depth,
                kind: RowKind::Plain,
            });
        }
        // A folded group hides its layers (the same set as folded effects).
        if layer.kind.is_container() && !collapsed.contains(&id) {
            let children = layer.children.clone();
            add_list(doc, &children, depth + 1, collapsed, out);
        }
    }
}

fn add_owner(
    doc: &Document,
    content: LayerId,
    wrapped: Option<(LayerId, Vec<LayerId>)>,
    depth: usize,
    collapsed: &HashSet<LayerId>,
    out: &mut Vec<Row>,
) {
    let styles = styles_of(doc, content);
    let (wrapper, effects) = match wrapped {
        Some((w, e)) => (Some(w), e),
        None => (None, Vec::new()),
    };
    let count = effects.len() + styles.len();
    let open = !collapsed.contains(&content);
    out.push(Row {
        id: content,
        depth,
        kind: RowKind::Owner {
            wrapper,
            open,
            count,
        },
    });
    if !open {
        return;
    }
    let mut left = count;
    if let Some(w) = wrapper {
        // Topmost (last applied) first, like the rest of the list.
        for &e in effects.iter().rev() {
            left -= 1;
            out.push(Row {
                id: e,
                depth: depth + 1,
                kind: RowKind::Effect {
                    wrapper: w,
                    last: left == 0,
                },
            });
        }
    }
    for key in styles {
        left -= 1;
        out.push(Row {
            id: content,
            depth: depth + 1,
            kind: RowKind::Style {
                key,
                last: left == 0,
            },
        });
    }
}

/// Where a dragged layer would land: its new parent and index (among the parent's children
/// without the dragged layer, bottom first), and what to draw: a line at `line_y` starting at
/// `line_x`, or, with `into`, an outline round that layer's row.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DropSpot {
    pub parent: Option<LayerId>,
    pub index: usize,
    /// The row to outline when the layer goes inside it (a group, or a layer's own effects).
    pub into: Option<LayerId>,
    pub line_y: f32,
    pub line_x: f32,
}

/// The children of `parent` (the top level for `None`) without the `dragged` layers, bottom
/// first.
fn siblings(doc: &Document, parent: Option<LayerId>, dragged: &[LayerId]) -> Vec<LayerId> {
    let all: Vec<LayerId> = match parent {
        Some(p) => doc.layer(p).map_or_else(Vec::new, |l| l.children.clone()),
        None => doc.roots().to_vec(),
    };
    all.into_iter().filter(|c| !dragged.contains(c)).collect()
}

/// Whether `id` is one of the `dragged` layers or lies inside one of them.
fn inside(doc: &Document, dragged: &[LayerId], id: LayerId) -> bool {
    let mut up = Some(id);
    while let Some(c) = up {
        if dragged.contains(&c) {
            return true;
        }
        up = doc.layer(c).and_then(|l| l.parent);
    }
    false
}

/// The index of the last row that belongs to row `i` (its effect and style rows).
fn block_end(rows: &[(Row, egui::Rect)], i: usize) -> usize {
    let depth = rows[i].0.depth;
    let mut end = i;
    while end + 1 < rows.len()
        && rows[end + 1].0.depth > depth
        && rows[end + 1].0.connector().is_some()
    {
        end += 1;
    }
    end
}

/// The row of the layer an effect or style row belongs to.
fn owner_of(rows: &[(Row, egui::Rect)], i: usize) -> Option<usize> {
    let depth = rows[i].0.depth.checked_sub(1)?;
    (0..i)
        .rev()
        .find(|&j| rows[j].0.depth == depth && matches!(rows[j].0.kind, RowKind::Owner { .. }))
}

/// Works out the drop position for pointer height `y` over the rows (topmost first, as drawn).
///
/// - Upper half of a row: above that layer; lower half: below it (below a layer with its own
///   effects means below all of them).
/// - A group: the upper 30 % puts the layer above the group, the rest inside it, on top.
/// - A filter or adjustment layer dropped on a layer that has its own effects (below the upper
///   30 %) joins them, on top; over the effect rows it goes between them. Other layers dropped
///   on effect or style rows go below that layer and its effects.
/// - Below the last row: to the bottom of the list. Never into the layer itself.
#[cfg(test)]
pub(crate) fn drop_spot(
    doc: &Document,
    dragged: LayerId,
    rows: &[(Row, egui::Rect)],
    y: f32,
) -> Option<DropSpot> {
    drop_spot_many(doc, &[dragged], rows, y)
}

/// `drop_spot` for several layers dragged together (bottom first): the index counts the
/// parent's children without any of them, none of them may land inside itself or another, and
/// they join a layer's own effects only when they are all filter or adjustment layers.
pub(crate) fn drop_spot_many(
    doc: &Document,
    dragged: &[LayerId],
    rows: &[(Row, egui::Rect)],
    y: f32,
) -> Option<DropSpot> {
    if dragged.is_empty() {
        return None;
    }
    let (first, last) = (rows.first()?, rows.last()?);
    if y < first.1.top() - first.1.height() {
        return None;
    }
    // Rows touch; with gaps between them the boundary is half way.
    let i = (0..rows.len()).find(|&i| {
        let bottom = match rows.get(i + 1) {
            Some(next) => (rows[i].1.bottom() + next.1.top()) / 2.0,
            None => rows[i].1.bottom(),
        };
        y < bottom
    });
    let Some(i) = i else {
        // Below everything: the bottom of the top level.
        return Some(DropSpot {
            parent: None,
            index: 0,
            into: None,
            line_y: last.1.bottom(),
            line_x: last.1.left(),
        });
    };
    let (row, rect) = rows[i];
    let frac = ((y - rect.top()) / rect.height().max(1.0)).clamp(0.0, 1.0);
    let dragged_is_effect = dragged.iter().all(|&d| is_effect(doc, d));
    let x_at = |depth: usize| rect.left() + depth as f32 * INDENT;

    // "Above" or "below" `target` (which stands for row `at`).
    let beside = |target: LayerId, at: usize, above: bool| -> Option<DropSpot> {
        if inside(doc, dragged, target) {
            return None;
        }
        let parent = doc.layer(target)?.parent;
        let sibs = siblings(doc, parent, dragged);
        let pos = sibs.iter().position(|&c| c == target)?;
        // Rows run top to bottom, the list bottom to top: "above" is the higher index.
        let (index, line_y) = if above {
            (pos + 1, rows[at].1.top())
        } else {
            (pos, rows[block_end(rows, at)].1.bottom())
        };
        Some(DropSpot {
            parent,
            index,
            into: None,
            line_y,
            line_x: rows[at].1.left() + rows[at].0.depth as f32 * INDENT,
        })
    };
    // Inside `group`, on top; `row_id` is the row to outline.
    let into = |group: LayerId, row_id: LayerId| -> Option<DropSpot> {
        if inside(doc, dragged, group) {
            return None;
        }
        Some(DropSpot {
            parent: Some(group),
            index: siblings(doc, Some(group), dragged).len(),
            into: Some(row_id),
            line_y: rect.center().y,
            line_x: x_at(row.depth + 1),
        })
    };

    match row.kind {
        RowKind::Plain => {
            let container = doc.layer(row.id)?.kind.is_container();
            if container && frac >= 0.3 {
                into(row.id, row.id)
            } else {
                beside(row.id, i, frac < 0.5)
            }
        }
        RowKind::Owner { wrapper, .. } => {
            let target = wrapper.unwrap_or(row.id);
            match wrapper {
                Some(w) if dragged_is_effect && frac >= 0.3 => into(w, row.id),
                _ => beside(target, i, frac < 0.5),
            }
        }
        RowKind::Effect { wrapper, .. } => {
            if dragged_is_effect {
                beside(row.id, i, frac < 0.5)
            } else {
                let owner = owner_of(rows, i)?;
                beside(wrapper, owner, false)
            }
        }
        RowKind::Style { .. } => {
            let owner = owner_of(rows, i)?;
            let target = rows[owner].0.subject()?;
            beside(target, owner, false)
        }
    }
}

/// Whether moving `dragged` to `spot` would leave it where it is.
#[cfg(test)]
pub(crate) fn changes_nothing(doc: &Document, dragged: LayerId, spot: &DropSpot) -> bool {
    let Some(l) = doc.layer(dragged) else {
        return true;
    };
    if l.parent != spot.parent {
        return false;
    }
    let all: Vec<LayerId> = match l.parent {
        Some(p) => doc.layer(p).map_or_else(Vec::new, |g| g.children.clone()),
        None => doc.roots().to_vec(),
    };
    all.iter().position(|&c| c == dragged) == Some(spot.index)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_core::{Adjustment, Filter};

    fn add_filter(doc: &mut Document, parent: Option<LayerId>, name: &str) -> LayerId {
        let id = doc.add_layer(parent, name, LayerKind::LiveFilter).unwrap();
        let blur = Filter::default_for("gaussian_blur").unwrap();
        doc.set_filter(id, blur).unwrap();
        id
    }

    /// Top level, bottom first: background wrapped with a blur (as `add_effect_layer` does),
    /// a text-like layer `t`, a global adjustment `adj`, a group `g` holding `c`.
    struct Scene {
        doc: Document,
        bg: LayerId,
        wrap: LayerId,
        blur: LayerId,
        t: LayerId,
        adj: LayerId,
        g: LayerId,
        c: LayerId,
    }

    fn scene() -> Scene {
        let mut doc = Document::new(10, 10, 72.0);
        let wrap = doc.add_layer(None, "Background", LayerKind::Group).unwrap();
        let bg = doc
            .add_layer(Some(wrap), "Background", LayerKind::Pixel)
            .unwrap();
        let blur = add_filter(&mut doc, Some(wrap), "Gaussian Blur");
        let t = doc.add_layer(None, "t", LayerKind::Pixel).unwrap();
        let adj = doc.add_layer(None, "adj", LayerKind::Adjustment).unwrap();
        doc.set_adjustment(adj, Adjustment::Invert).unwrap();
        let g = doc.add_layer(None, "g", LayerKind::Group).unwrap();
        let c = doc.add_layer(Some(g), "c", LayerKind::Pixel).unwrap();
        Scene {
            doc,
            bg,
            wrap,
            blur,
            t,
            adj,
            g,
            c,
        }
    }

    fn laid_out(rows: Vec<Row>) -> Vec<(Row, egui::Rect)> {
        rows.into_iter()
            .enumerate()
            .map(|(i, r)| {
                let top = i as f32 * 20.0;
                (
                    r,
                    egui::Rect::from_min_max(egui::pos2(0.0, top), egui::pos2(200.0, top + 20.0)),
                )
            })
            .collect()
    }

    fn y_of(rows: &[(Row, egui::Rect)], id: LayerId, kind: &str, frac: f32) -> f32 {
        let r = rows
            .iter()
            .find(|(r, _)| r.id == id && r.tag() == kind)
            .unwrap()
            .1;
        r.top() + r.height() * frac
    }

    #[test]
    fn a_layers_own_effects_are_drawn_under_it_and_global_ones_stay_layers() {
        let s = scene();
        let rows = rows(&s.doc, &HashSet::new());
        let shown: Vec<(LayerId, usize, &str)> =
            rows.iter().map(|r| (r.id, r.depth, r.tag())).collect();
        assert_eq!(
            shown,
            vec![
                (s.g, 0, "plain"),
                (s.c, 1, "plain"),
                (s.adj, 0, "plain"),
                (s.t, 0, "plain"),
                // The wrapper group is not a row: the background stands for it, and its blur
                // is under it, never above it.
                (s.bg, 0, "owner"),
                (s.blur, 1, "effect"),
            ]
        );
        assert_eq!(
            rows[4].kind,
            RowKind::Owner {
                wrapper: Some(s.wrap),
                open: true,
                count: 1
            }
        );
        assert_eq!(rows[5].connector(), Some(true));
        assert_eq!(
            rows[4].subject(),
            Some(s.wrap),
            "the layer moves with its effects"
        );
        assert_eq!(look_target(&s.doc, s.bg), s.wrap);
        assert_eq!(look_target(&s.doc, s.t), s.t);
    }

    #[test]
    fn folding_hides_the_effects_and_styles_get_rows_too() {
        let mut s = scene();
        let mut fx = nvp_core::LayerEffects::default();
        fx.set_slot(
            "drop_shadow",
            nvp_core::LayerEffects::standard("drop_shadow"),
        );
        fx.set_slot("outer_glow", nvp_core::LayerEffects::standard("outer_glow"));
        s.doc.set_effects(s.t, Some(fx)).unwrap();
        let open = rows(&s.doc, &HashSet::new());
        let t_rows: Vec<&str> = open
            .iter()
            .filter(|r| r.id == s.t)
            .map(|r| r.tag())
            .collect();
        assert_eq!(t_rows, vec!["owner", "drop_shadow", "outer_glow"]);
        let last = open.iter().find(|r| r.tag() == "outer_glow").unwrap();
        assert_eq!(last.connector(), Some(true));
        assert_eq!(last.subject(), None, "a style row is not dragged");
        let folded = rows(&s.doc, &HashSet::from([s.t, s.bg]));
        assert!(folded.iter().all(|r| r.connector().is_none()));
        assert_eq!(folded.len(), open.len() - 3);
    }

    #[test]
    fn groups_that_are_not_one_layers_effects_stay_groups() {
        let mut s = scene();
        // A second ordinary layer in the wrapper: an ordinary group from now on.
        s.doc
            .add_layer(Some(s.wrap), "more", LayerKind::Pixel)
            .unwrap();
        assert!(effect_wrapper(&s.doc, s.wrap).is_none());
        let r = rows(&s.doc, &HashSet::new());
        assert!(r.iter().any(|r| r.id == s.wrap && r.kind == RowKind::Plain));
        // A group with only effects in it is a group too.
        let lone = s.doc.add_layer(None, "lone", LayerKind::Group).unwrap();
        add_filter(&mut s.doc, Some(lone), "f");
        assert!(effect_wrapper(&s.doc, lone).is_none());
    }

    #[test]
    fn dropping_on_the_upper_or_lower_half_puts_the_layer_above_or_below() {
        let s = scene();
        let rows = laid_out(rows(&s.doc, &HashSet::new()));
        // `t` onto the upper half of `adj`: above it.
        let spot = drop_spot(&s.doc, s.t, &rows, y_of(&rows, s.adj, "plain", 0.1)).unwrap();
        let roots = s.doc.roots().to_vec();
        let adj_pos = roots.iter().position(|&r| r == s.adj).unwrap() - 1; // `t` left out
        assert_eq!((spot.parent, spot.index), (None, adj_pos + 1));
        assert_eq!(spot.line_y, y_of(&rows, s.adj, "plain", 0.0));
        // Lower half of the background: below the background AND its blur.
        let spot = drop_spot(&s.doc, s.t, &rows, y_of(&rows, s.bg, "owner", 0.8)).unwrap();
        assert_eq!((spot.parent, spot.index), (None, 0));
        assert_eq!(spot.line_y, y_of(&rows, s.blur, "effect", 1.0));
        // On the blur's row, an ordinary layer also goes below the background with its blur.
        let spot = drop_spot(&s.doc, s.t, &rows, y_of(&rows, s.blur, "effect", 0.2)).unwrap();
        assert_eq!((spot.parent, spot.index, spot.into), (None, 0, None));
        // The gap below the last row and anything under it: the bottom of the list.
        let spot = drop_spot(&s.doc, s.t, &rows, 5000.0).unwrap();
        assert_eq!((spot.parent, spot.index), (None, 0));
        // Far above the list: nowhere.
        assert!(drop_spot(&s.doc, s.t, &rows, -100.0).is_none());
    }

    #[test]
    fn groups_take_layers_inside_and_effects_join_a_layers_effects() {
        let s = scene();
        let rows = laid_out(rows(&s.doc, &HashSet::new()));
        let spot = drop_spot(&s.doc, s.t, &rows, y_of(&rows, s.g, "plain", 0.6)).unwrap();
        assert_eq!(
            (spot.parent, spot.index, spot.into),
            (Some(s.g), 1, Some(s.g))
        );
        let spot = drop_spot(&s.doc, s.t, &rows, y_of(&rows, s.g, "plain", 0.1)).unwrap();
        assert_eq!(
            spot.parent, None,
            "the top of a group's row is above the group"
        );
        // A group never goes into itself or its child.
        assert!(drop_spot(&s.doc, s.g, &rows, y_of(&rows, s.c, "plain", 0.5)).is_none());
        assert!(drop_spot(&s.doc, s.g, &rows, y_of(&rows, s.g, "plain", 0.6)).is_none());
        // The global adjustment dropped on the background row: one of its own effects now.
        let spot = drop_spot(&s.doc, s.adj, &rows, y_of(&rows, s.bg, "owner", 0.6)).unwrap();
        assert_eq!((spot.parent, spot.into), (Some(s.wrap), Some(s.bg)));
        assert_eq!(spot.index, 2, "on top of the background and its blur");
        // ... or between the effects, over their rows.
        let spot = drop_spot(&s.doc, s.adj, &rows, y_of(&rows, s.blur, "effect", 0.8)).unwrap();
        assert_eq!((spot.parent, spot.index), (Some(s.wrap), 1));
        // An ordinary layer dropped on the background's row is not put among its effects.
        let spot = drop_spot(&s.doc, s.c, &rows, y_of(&rows, s.bg, "owner", 0.6)).unwrap();
        assert_eq!(spot.parent, None);
        // The background's own row and blur row are no place for the background.
        assert!(drop_spot(&s.doc, s.wrap, &rows, y_of(&rows, s.blur, "effect", 0.5)).is_none());
    }

    #[test]
    fn the_spot_really_reorders_the_document_and_a_drop_in_place_is_noticed() {
        let mut s = scene();
        let rows = laid_out(rows(&s.doc, &HashSet::new()));
        // `t` dropped just above itself or just below itself: nothing to do.
        let spot = drop_spot(&s.doc, s.t, &rows, y_of(&rows, s.adj, "plain", 0.9)).unwrap();
        assert!(changes_nothing(&s.doc, s.t, &spot));
        // Background (with its blur) above `adj`.
        let spot = drop_spot(&s.doc, s.wrap, &rows, y_of(&rows, s.adj, "plain", 0.2)).unwrap();
        assert!(!changes_nothing(&s.doc, s.wrap, &spot));
        s.doc.move_layer(s.wrap, spot.parent, spot.index).unwrap();
        let roots = s.doc.roots().to_vec();
        let at = |id| roots.iter().position(|&r| r == id).unwrap();
        assert_eq!(at(s.wrap), at(s.adj) + 1, "right above the adjustment");
        assert_eq!(s.doc.layer(s.blur).unwrap().parent, Some(s.wrap));
    }
}
