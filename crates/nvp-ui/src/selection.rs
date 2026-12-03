//! Selecting several layers at once.
//!
//! `Ui::selected` stays the one "active" layer (the one the panels edit). Further selected layers
//! live in `Ui::extra_selected`; they only count while `extra_for` is still the active layer, so
//! code that sets `selected` directly simply drops the extras instead of leaving stale ones.

use nvp_core::{LayerId, LayerKind, Rect, Transform};

use crate::app::Ui;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    HCenter,
    Right,
    Top,
    VCenter,
    Bottom,
}

impl Align {
    pub const ALL: [Align; 6] = [
        Align::Left,
        Align::HCenter,
        Align::Right,
        Align::Top,
        Align::VCenter,
        Align::Bottom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Align::Left => "Align Left",
            Align::HCenter => "Align Centre Horizontally",
            Align::Right => "Align Right",
            Align::Top => "Align Top",
            Align::VCenter => "Align Centre Vertically",
            Align::Bottom => "Align Bottom",
        }
    }
}

/// `v` carried over by the linear part of `t` (no translation): a direction, not a point.
pub fn linear(t: Transform, v: (f32, f32)) -> (f32, f32) {
    (t.a * v.0 + t.c * v.1, t.b * v.0 + t.d * v.1)
}

impl Ui {
    fn prune_selection(&mut self) {
        if self.extra_for != self.selected {
            self.extra_selected.clear();
            self.extra_for = self.selected;
        }
        let (doc, active) = (&self.doc, self.selected);
        self.extra_selected
            .retain(|&id| Some(id) != active && doc.layer(id).is_some());
    }

    /// Every selected layer, bottom first.
    pub fn selection(&mut self) -> Vec<LayerId> {
        self.prune_selection();
        let order = self.doc.walk();
        let mut ids: Vec<LayerId> = self
            .selected
            .into_iter()
            .chain(self.extra_selected.iter().copied())
            .collect();
        ids.sort_by_key(|id| order.iter().position(|o| o == id));
        ids.dedup();
        ids
    }

    pub fn is_selected(&self, id: LayerId) -> bool {
        Some(id) == self.selected
            || (self.extra_for == self.selected && self.extra_selected.contains(&id))
    }

    pub fn has_multi_selection(&mut self) -> bool {
        self.prune_selection();
        !self.extra_selected.is_empty()
    }

    /// No layer is selected any more (the panels then show the colour and look the next shape
    /// gets). Returns whether something was selected. Not an undo step, like every other change
    /// of the layer selection.
    pub fn deselect_layers(&mut self) -> bool {
        let had = self.selected.is_some() || !self.extra_selected.is_empty();
        self.selected = None;
        self.extra_selected.clear();
        self.extra_for = None;
        self.edit_mask = false;
        had
    }

    /// Only `id` is selected.
    pub fn select_only(&mut self, id: LayerId) {
        self.selected = Some(id);
        self.extra_selected.clear();
        self.extra_for = self.selected;
        self.edit_mask = false;
    }

    /// Adds `id` to the selection, or takes it out again. The last selected layer stays.
    pub fn toggle_selected(&mut self, id: LayerId) {
        self.prune_selection();
        if Some(id) == self.selected {
            if let Some(next) = self.extra_selected.pop() {
                self.selected = Some(next);
            }
        } else if let Some(at) = self.extra_selected.iter().position(|&x| x == id) {
            self.extra_selected.remove(at);
        } else {
            if let Some(active) = self.selected {
                self.extra_selected.push(active);
            }
            self.selected = Some(id);
        }
        self.extra_for = self.selected;
        self.edit_mask = false;
    }

    /// Selects everything from the active layer to `id` in the layer list.
    pub fn select_range_to(&mut self, id: LayerId) {
        let order = self.doc.walk();
        let (Some(a), Some(b)) = (
            self.selected
                .and_then(|s| order.iter().position(|&o| o == s)),
            order.iter().position(|&o| o == id),
        ) else {
            self.select_only(id);
            return;
        };
        let (lo, hi) = (a.min(b), a.max(b));
        self.extra_selected = order[lo..=hi]
            .iter()
            .copied()
            .filter(|&x| x != id)
            .collect();
        self.selected = Some(id);
        self.extra_for = self.selected;
        self.edit_mask = false;
    }

    /// Selects `ids` (the last one becomes the active layer), keeping the current selection when
    /// `add` is set.
    pub fn select_layers(&mut self, ids: &[LayerId], add: bool) {
        let mut all = if add { self.selection() } else { Vec::new() };
        for &id in ids {
            if !all.contains(&id) {
                all.push(id);
            }
        }
        let Some(&active) = all.last() else { return };
        self.extra_selected = all[..all.len() - 1].to_vec();
        self.selected = Some(active);
        self.extra_for = self.selected;
        self.edit_mask = false;
    }

    /// Layers that can be picked with a rubber band or "select all": visible pixel, shape, text
    /// and group-free layers (not adjustment or filter layers).
    fn pickable_layers(&self) -> Vec<LayerId> {
        self.doc
            .walk()
            .into_iter()
            .filter(|&id| {
                self.doc.layer(id).is_some_and(|l| {
                    l.visible
                        && !l.locked
                        && !matches!(
                            l.kind,
                            LayerKind::Adjustment | LayerKind::LiveFilter | LayerKind::Group
                        )
                })
            })
            .collect()
    }

    pub fn select_all_layers(&mut self) {
        let ids = self.pickable_layers();
        self.select_layers(&ids, false);
    }

    /// Selects the layers whose content touches the canvas rectangle `r`.
    pub fn select_in_rect(&mut self, r: Rect, add: bool) {
        self.select_in_rect_where(r, add, false);
    }

    /// `select_in_rect`, with `vector_only` limited to vector objects (paths, text, tables and
    /// picture frames: the Move tool's Vector focus).
    pub fn select_in_rect_where(&mut self, r: Rect, add: bool, vector_only: bool) {
        let ids: Vec<LayerId> = self
            .pickable_layers()
            .into_iter()
            .filter(|&id| !vector_only || self.is_vector_object(id))
            .filter(|&id| {
                self.canvas_bounds(id)
                    .is_some_and(|b| b.x0 < r.x1 && b.x1 > r.x0 && b.y0 < r.y1 && b.y1 > r.y0)
            })
            .collect();
        if ids.is_empty() && !add {
            return;
        }
        self.select_layers(&ids, add);
    }

    /// The box around a layer's content on the canvas, with its transforms applied.
    pub fn canvas_bounds(&self, id: LayerId) -> Option<Rect> {
        let content = self.doc.content_rect(id)?;
        Some(content.transformed_bounds(self.doc.effective_transform(id)))
    }

    /// The selected layers that are not inside another selected layer (a selected group already
    /// carries its children) and are not locked.
    pub fn movable_selection(&mut self) -> Vec<LayerId> {
        let all = self.selection();
        all.iter()
            .copied()
            .filter(|&id| {
                let mut up = self.doc.layer(id).and_then(|l| l.parent);
                while let Some(p) = up {
                    if all.contains(&p) {
                        return false;
                    }
                    up = self.doc.layer(p).and_then(|l| l.parent);
                }
                self.doc.layer(id).is_some_and(|l| !l.locked)
                    && !matches!(
                        self.doc.layer(id).map(|l| l.kind),
                        Some(LayerKind::Adjustment | LayerKind::LiveFilter)
                    )
            })
            .collect()
    }

    /// Moves layer `id` by `d` canvas pixels, as the command that does it.
    pub(crate) fn shift_command(
        &mut self,
        id: LayerId,
        d: (f32, f32),
    ) -> Option<Box<dyn nvp_core::Command>> {
        let parents = self
            .doc
            .layer(id)?
            .parent
            .map_or(Transform::IDENTITY, |p| self.doc.effective_transform(p));
        let inv = parents.inverse()?;
        let local = linear(inv, d);
        let t = self.doc.layer(id)?.transform;
        self.transform_command(id, t.then(Transform::translate(local.0, local.1)))
    }

    /// Aligns the selected layers to each other (a single layer aligns to the canvas).
    pub fn align_selection(&mut self, how: Align) {
        let ids = self.movable_selection();
        let boxes: Vec<(LayerId, Rect)> = ids
            .iter()
            .filter_map(|&id| self.canvas_bounds(id).map(|b| (id, b)))
            .collect();
        if boxes.is_empty() {
            self.message = Some("Select the layers to align".into());
            return;
        }
        let target = if boxes.len() == 1 {
            // A single layer aligns to its page: the artboard it lies in, or the canvas.
            let (w, h) = self.doc.canvas_size();
            self.artboard_of_layer(boxes[0].0)
                .and_then(|i| self.doc.artboards().get(i))
                .map_or(
                    Rect {
                        x0: 0.0,
                        y0: 0.0,
                        x1: w as f32,
                        y1: h as f32,
                    },
                    |a| a.rect(),
                )
        } else {
            boxes
                .iter()
                .skip(1)
                .fold(boxes[0].1, |u, (_, b)| u.union(*b))
        };
        let mut commands = Vec::new();
        for (id, b) in boxes {
            let d = match how {
                Align::Left => (target.x0 - b.x0, 0.0),
                Align::Right => (target.x1 - b.x1, 0.0),
                Align::HCenter => ((target.x0 + target.x1) / 2.0 - (b.x0 + b.x1) / 2.0, 0.0),
                Align::Top => (0.0, target.y0 - b.y0),
                Align::Bottom => (0.0, target.y1 - b.y1),
                Align::VCenter => (0.0, (target.y0 + target.y1) / 2.0 - (b.y0 + b.y1) / 2.0),
            };
            let d = (d.0.round(), d.1.round());
            if d != (0.0, 0.0)
                && let Some(c) = self.shift_command(id, d)
            {
                commands.push(c);
            }
        }
        self.exec_batch("Align", commands);
    }

    /// Spreads the selected layers so the gaps between them are equal (three or more layers).
    pub fn distribute_selection(&mut self, horizontal: bool) {
        let ids = self.movable_selection();
        let mut boxes: Vec<(LayerId, Rect)> = ids
            .iter()
            .filter_map(|&id| self.canvas_bounds(id).map(|b| (id, b)))
            .collect();
        if boxes.len() < 3 {
            self.message = Some("Select three or more layers to distribute".into());
            return;
        }
        let lo = |r: &Rect| if horizontal { r.x0 } else { r.y0 };
        let hi = |r: &Rect| if horizontal { r.x1 } else { r.y1 };
        boxes.sort_by(|a, b| lo(&a.1).total_cmp(&lo(&b.1)));
        let start = lo(&boxes[0].1);
        let end = boxes.iter().map(|b| hi(&b.1)).fold(f32::MIN, f32::max);
        let total: f32 = boxes.iter().map(|b| hi(&b.1) - lo(&b.1)).sum();
        let gap = (end - start - total) / (boxes.len() - 1) as f32;
        let mut at = start;
        let mut commands = Vec::new();
        for (id, b) in boxes {
            let d = (at - lo(&b)).round();
            let d = if horizontal { (d, 0.0) } else { (0.0, d) };
            if d != (0.0, 0.0)
                && let Some(c) = self.shift_command(id, d)
            {
                commands.push(c);
            }
            at += hi(&b) - lo(&b) + gap;
        }
        self.exec_batch(
            if horizontal {
                "Distribute horizontally"
            } else {
                "Distribute vertically"
            },
            commands,
        );
    }

    /// The selected layers that are not inside another selected layer.
    pub fn top_level_selection(&mut self) -> Vec<LayerId> {
        let all = self.selection();
        all.iter()
            .copied()
            .filter(|&id| {
                let mut up = self.doc.layer(id).and_then(|l| l.parent);
                while let Some(p) = up {
                    if all.contains(&p) {
                        return false;
                    }
                    up = self.doc.layer(p).and_then(|l| l.parent);
                }
                true
            })
            .collect()
    }

    /// Puts the selected layers into a new group (Ctrl+G), in the topmost one's place.
    pub fn group_selection(&mut self) {
        let ids = self.top_level_selection();
        if ids.len() < 2 {
            self.message = Some("Select two or more layers to group".into());
            return;
        }
        let parent = self.doc.layer(ids[0]).map(|l| l.parent);
        if ids
            .iter()
            .any(|&id| self.doc.layer(id).map(|l| l.parent) != parent)
        {
            self.message = Some("The layers must be in the same group to be grouped".into());
            return;
        }
        self.cancel_vector_edit();
        self.layer_counter += 1;
        let name = format!("Group {}", self.layer_counter);
        let before = self.doc.walk();
        self.exec(nvp_core::GroupLayers::new(ids, name));
        if let Some(group) = self.doc.walk().into_iter().find(|i| !before.contains(i)) {
            self.select_only(group);
        }
    }

    /// Clips the selected layers to the layer below them, or releases them when they are all
    /// clipped already. One undo step.
    pub fn toggle_clipping(&mut self) {
        let ids: Vec<LayerId> = self.selection();
        if ids.is_empty() {
            return;
        }
        let all = ids
            .iter()
            .all(|&id| self.doc.layer(id).is_some_and(|l| l.clipped));
        let cmds: Vec<Box<dyn nvp_core::Command>> = ids
            .iter()
            .filter(|&&id| self.doc.layer(id).is_some_and(|l| l.clipped == all))
            .map(|&id| Box::new(nvp_core::SetClipped::new(id, !all)) as Box<dyn nvp_core::Command>)
            .collect();
        if cmds.is_empty() {
            return;
        }
        self.exec_batch(
            if all {
                "Release clipping mask"
            } else {
                "Clipping mask"
            },
            cmds,
        );
    }

    /// Dissolves the selected groups (Ctrl+Shift+G); their layers stay where they are on the
    /// canvas and become the selection. Groups with their own opacity, blend mode or mask are
    /// left alone, because dissolving them would change the picture.
    pub fn ungroup_selection(&mut self) {
        let groups: Vec<LayerId> = self
            .top_level_selection()
            .into_iter()
            .filter(|&id| {
                self.doc
                    .layer(id)
                    .is_some_and(|l| l.kind == LayerKind::Group)
            })
            .collect();
        if groups.is_empty() {
            self.message = Some("Select a group to ungroup".into());
            return;
        }
        let plain: Vec<LayerId> = groups
            .iter()
            .copied()
            .filter(|&g| nvp_core::UngroupLayer::is_plain(&self.doc, g))
            .collect();
        if plain.is_empty() {
            self.message = Some(
                "This group has its own opacity, blend mode or mask; ungrouping would change how it looks"
                    .into(),
            );
            return;
        }
        let children: Vec<LayerId> = plain
            .iter()
            .filter_map(|&g| self.doc.layer(g))
            .flat_map(|l| l.children.clone())
            .collect();
        let commands = plain
            .into_iter()
            .map(|g| Box::new(nvp_core::UngroupLayer::new(g)) as Box<dyn nvp_core::Command>)
            .collect();
        self.selected = None;
        self.exec_batch("Ungroup layers", commands);
        self.select_layers(&children, false);
    }

    /// The Layers panel's New Group button: with two or more layers selected they are put into a
    /// new group (as Layer > Group Selection, Ctrl+G); otherwise an empty group is made, as
    /// Layer > New Group does. Either way one undo step, and the group becomes the selection.
    pub fn new_group_from_panel(&mut self) {
        if !self.has_document {
            self.message = Some("Create or open a document first".into());
            return;
        }
        if self.top_level_selection().len() >= 2 {
            self.group_selection();
        } else {
            self.add_layer(LayerKind::Group);
        }
    }

    /// Edit > Deselect, Ctrl+D, the second Esc with the Move tool and a click on empty canvas
    /// or on the empty part of the Layers panel: nothing stays selected (layers, the nodes of
    /// a path and the pixel selection; dropping the pixel selection is an undo step, the rest
    /// is not). In the Pixel persona a pixel selection is dropped on its own and the active
    /// layer stays, so painting goes on where it was (the habit of photo editors); the next
    /// deselect then deselects the layers too. Returns whether anything was selected.
    pub fn deselect_all(&mut self) -> bool {
        if !self.has_document {
            return false;
        }
        self.end_quick_mask();
        let had_pixels = self.doc.selection().is_some();
        if had_pixels {
            self.exec(nvp_core::SetSelection::new("Deselect", None));
            if self.persona == crate::persona::Persona::Pixel {
                return true;
            }
        }
        let had_nodes = !self.selected_nodes().is_empty() || self.node_sel.is_some();
        self.clear_node_selection();
        let had_layers = self.deselect_layers();
        had_pixels || had_nodes || had_layers
    }

    /// What a drag of a row in the Layers panel moves: when the pressed row (`layer`, whose
    /// drag moves `subject`) is part of a larger selection, every selected layer that is not
    /// inside another selected one (a layer with its own effects moves with them); otherwise
    /// `subject` alone. Bottom first, in the order of the layer list.
    pub fn layers_to_drag(&mut self, layer: LayerId, subject: LayerId) -> Vec<LayerId> {
        if !(self.is_selected(layer) || self.is_selected(subject)) || !self.has_multi_selection() {
            return vec![subject];
        }
        let mut ids: Vec<LayerId> = self
            .top_level_selection()
            .into_iter()
            .map(|id| crate::layertree::wrapper_of(&self.doc, id).unwrap_or(id))
            .collect();
        if !ids.contains(&subject) {
            ids.push(subject);
        }
        // A wrapper chosen together with its own layer, or a layer inside another chosen one,
        // goes along with the outer one.
        let inside = |doc: &nvp_core::Document, id: LayerId, set: &[LayerId]| {
            let mut up = doc.layer(id).and_then(|l| l.parent);
            while let Some(p) = up {
                if set.contains(&p) {
                    return true;
                }
                up = doc.layer(p).and_then(|l| l.parent);
            }
            false
        };
        let all = ids.clone();
        ids.retain(|&id| !inside(&self.doc, id, &all));
        let order = self.doc.walk();
        ids.sort_by_key(|id| order.iter().position(|o| o == id));
        ids.dedup();
        ids
    }

    /// Moves `ids` (bottom first) into `parent` at `index` (counted from the bottom among the
    /// parent's children that are not moved), keeping their order: they end up next to each
    /// other, the lowest at `index`. One undo step; nothing happens (and false is returned)
    /// when they are already there in that order or a move is impossible.
    pub fn move_layers_to(
        &mut self,
        ids: &[LayerId],
        parent: Option<LayerId>,
        index: usize,
    ) -> bool {
        if ids.is_empty() || !self.has_document {
            return false;
        }
        let children = |doc: &nvp_core::Document| -> Vec<LayerId> {
            match parent {
                Some(p) => doc.layer(p).map_or_else(Vec::new, |l| l.children.clone()),
                None => doc.roots().to_vec(),
            }
        };
        let rest: Vec<LayerId> = children(&self.doc)
            .into_iter()
            .filter(|c| !ids.contains(c))
            .collect();
        let at = index.min(rest.len());
        let mut wanted = rest[..at].to_vec();
        wanted.extend_from_slice(ids);
        wanted.extend_from_slice(&rest[at..]);
        let all_there = ids
            .iter()
            .all(|&id| self.doc.layer(id).is_some_and(|l| l.parent == parent));
        if all_there && children(&self.doc) == wanted {
            return false;
        }
        self.liquify_commit();
        let mut done: Vec<Box<dyn nvp_core::Command>> = Vec::new();
        let mut below = at.checked_sub(1).map(|i| rest[i]);
        let mut failed = false;
        for &id in ids {
            let now: Vec<LayerId> = children(&self.doc)
                .into_iter()
                .filter(|&c| c != id)
                .collect();
            let i = below.map_or(Some(0), |b| now.iter().position(|&c| c == b).map(|p| p + 1));
            let Some(i) = i else {
                failed = true;
                break;
            };
            let mut cmd: Box<dyn nvp_core::Command> =
                Box::new(nvp_core::MoveLayer::new(id, parent, i));
            if cmd.apply(&mut self.doc).is_err() {
                failed = true;
                break;
            }
            done.push(cmd);
            below = Some(id);
        }
        if failed {
            for mut cmd in done.into_iter().rev() {
                let _ = cmd.revert(&mut self.doc);
            }
            return false;
        }
        let label = if ids.len() == 1 {
            "Move layer"
        } else {
            "Move layers"
        };
        self.history
            .record(Box::new(nvp_core::Batch::applied(label, done)));
        true
    }

    /// Runs several commands as one undo step (nothing happens for an empty list; a single
    /// command is run as itself).
    pub fn exec_batch(
        &mut self,
        label: &'static str,
        mut commands: Vec<Box<dyn nvp_core::Command>>,
    ) {
        let cmd: Box<dyn nvp_core::Command> = match commands.len() {
            0 => return,
            1 => commands.remove(0),
            _ => Box::new(nvp_core::Batch::new(label, commands)),
        };
        self.exec_box(cmd);
    }
}
