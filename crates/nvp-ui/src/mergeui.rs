//! Merging layers, colour tags and finding layers.

use nvp_core::{Batch, Command, LayerId, LayerKind, MoveLayer, PlaceImage, RemoveLayer, SetTag};

use crate::app::Ui;

/// What to merge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeKind {
    /// The selected layer into the layer below it.
    Down,
    /// All selected layers into one.
    Selected,
    /// Every visible layer of the top level into one.
    Visible,
    /// A new layer holding what everything visible looks like; nothing is removed.
    StampVisible,
}

impl Ui {
    /// Merges layers as one undo step. The result is an ordinary pixel layer (Normal, 100 %)
    /// in the place of the highest merged layer; masks, styles and blend modes of the merged
    /// layers are baked in. Returns the new layer.
    pub fn merge_layers(&mut self, kind: MergeKind) -> Option<LayerId> {
        if !self.has_document {
            return None;
        }
        self.settle();
        let (ids, name) = match self.merge_set(kind) {
            Ok(x) => x,
            Err(e) => {
                self.message = Some(e);
                return None;
            }
        };
        let parent = self.doc.layer(ids[0]).and_then(|l| l.parent);
        let siblings = match parent {
            Some(p) => self.doc.layer(p).map(|l| l.children.clone()),
            None => Some(self.doc.roots().to_vec()),
        }
        .unwrap_or_default();
        let top = ids
            .iter()
            .filter_map(|i| siblings.iter().position(|s| s == i))
            .max()
            .unwrap_or(siblings.len());
        let pixels = nvp_raster::composite_layers(&self.doc, &ids);
        let (w, h) = self.doc.canvas_size();
        let data: Vec<f32> = pixels.iter().flat_map(|p| p.iter().copied()).collect();
        let before = self.doc.walk();
        let mut place: Box<dyn Command> = Box::new(PlaceImage::new32(name, parent, (w, h), data));
        let mut done: Vec<Box<dyn Command>> = Vec::new();
        if let Err(e) = place.apply(&mut self.doc) {
            self.message = Some(format!("Cannot merge: {e}"));
            return None;
        }
        done.push(place);
        let new = self.doc.walk().into_iter().find(|i| !before.contains(i))?;
        let keep = kind == MergeKind::StampVisible;
        // The new layer goes where the highest merged layer was (stamp: on top of the level).
        let at = if keep { siblings.len() } else { top };
        let mut mv: Box<dyn Command> = Box::new(MoveLayer::new(new, parent, at));
        if mv.apply(&mut self.doc).is_ok() {
            done.push(mv);
        }
        if !keep {
            for id in ids {
                let mut rm: Box<dyn Command> = Box::new(RemoveLayer::new(id));
                if let Err(e) = rm.apply(&mut self.doc) {
                    // Put everything back.
                    for mut c in done.into_iter().rev() {
                        let _ = c.revert(&mut self.doc);
                    }
                    self.message = Some(format!("Cannot merge: {e}"));
                    return None;
                }
                done.push(rm);
            }
        }
        let label = match kind {
            MergeKind::Down => "Merge down",
            MergeKind::Selected => "Merge layers",
            MergeKind::Visible => "Merge visible",
            MergeKind::StampVisible => "Stamp visible",
        };
        self.history.record(Box::new(Batch::applied(label, done)));
        self.select_only(new);
        Some(new)
    }

    /// The layers a merge takes in, bottom first, and the name of the result.
    fn merge_set(&mut self, kind: MergeKind) -> Result<(Vec<LayerId>, String), String> {
        fn usable(doc: &nvp_core::Document, id: LayerId) -> Result<(), String> {
            let l = doc.layer(id).ok_or("That layer is gone")?;
            if l.locked {
                return Err(format!("\"{}\" is locked", l.name));
            }
            if matches!(l.kind, LayerKind::Adjustment | LayerKind::LiveFilter) {
                return Err(
                    "Adjustment and filter layers cannot be merged (they act on what is below them)"
                        .into(),
                );
            }
            Ok(())
        }
        match kind {
            MergeKind::Down => {
                let id = self.selected.ok_or("Select a layer first")?;
                let l = self.doc.layer(id).ok_or("Select a layer first")?;
                let list = match l.parent {
                    Some(p) => self.doc.layer(p).map(|x| x.children.clone()),
                    None => Some(self.doc.roots().to_vec()),
                }
                .unwrap_or_default();
                let pos = list
                    .iter()
                    .position(|i| *i == id)
                    .ok_or("Layer not found")?;
                let below = pos
                    .checked_sub(1)
                    .map(|p| list[p])
                    .ok_or("There is no layer below to merge into")?;
                usable(&self.doc, id)?;
                usable(&self.doc, below)?;
                let name = self
                    .doc
                    .layer(below)
                    .map(|b| b.name.clone())
                    .unwrap_or_default();
                Ok((vec![below, id], name))
            }
            MergeKind::Selected => {
                let mut ids = self.top_level_selection();
                if ids.len() < 2 {
                    return Err("Select two or more layers to merge".into());
                }
                let parent = self.doc.layer(ids[0]).map(|l| l.parent);
                if ids
                    .iter()
                    .any(|&i| self.doc.layer(i).map(|l| l.parent) != parent)
                {
                    return Err("The layers must be in the same group to be merged".into());
                }
                for &i in &ids {
                    usable(&self.doc, i)?;
                }
                let order = self.doc.walk();
                ids.sort_by_key(|i| order.iter().position(|o| o == i));
                Ok((ids, "Merged".into()))
            }
            MergeKind::Visible | MergeKind::StampVisible => {
                let ids: Vec<LayerId> = self
                    .doc
                    .roots()
                    .iter()
                    .copied()
                    .filter(|&i| self.doc.layer(i).is_some_and(|l| l.visible))
                    .collect();
                if ids.is_empty() || (kind == MergeKind::Visible && ids.len() < 2) {
                    return Err("There are no visible layers to merge".into());
                }
                if kind == MergeKind::Visible {
                    for &i in &ids {
                        usable(&self.doc, i)?;
                    }
                }
                Ok((
                    ids,
                    if kind == MergeKind::Visible {
                        "Merged".into()
                    } else {
                        "Stamp".into()
                    },
                ))
            }
        }
    }

    /// Sets the colour tag (0 = none) of the given layers, as one undo step.
    pub fn tag_layers(&mut self, ids: &[LayerId], tag: u8) {
        let cmds: Vec<Box<dyn Command>> = ids
            .iter()
            .filter(|&&i| self.doc.layer(i).is_some_and(|l| l.tag != tag))
            .map(|&i| Box::new(SetTag::new(i, tag)) as Box<dyn Command>)
            .collect();
        if !cmds.is_empty() {
            self.exec_batch("Colour tag", cmds);
        }
    }

    /// Layers whose name contains `query` (case-insensitive) and, when `tag` is given, that have
    /// that tag; top to bottom in the order of the Layers panel.
    pub fn find_layers(&self, query: &str, tag: Option<u8>) -> Vec<LayerId> {
        let q = query.trim().to_lowercase();
        let mut found: Vec<LayerId> = self
            .doc
            .walk()
            .into_iter()
            .filter(|&id| {
                self.doc.layer(id).is_some_and(|l| {
                    (q.is_empty() || l.name.to_lowercase().contains(&q))
                        && tag.is_none_or(|t| l.tag == t)
                })
            })
            .collect();
        found.reverse();
        found
    }
}

/// The colour a tag is shown in.
pub fn tag_color(tag: u8) -> egui::Color32 {
    match tag {
        1 => egui::Color32::from_rgb(0xE5, 0x4B, 0x4B),
        2 => egui::Color32::from_rgb(0xF0, 0x8A, 0x24),
        3 => egui::Color32::from_rgb(0xE8, 0xC5, 0x2E),
        4 => egui::Color32::from_rgb(0x4C, 0xB0, 0x5C),
        5 => egui::Color32::from_rgb(0x3D, 0x8B, 0xE0),
        6 => egui::Color32::from_rgb(0x9A, 0x62, 0xD6),
        _ => crate::theme::tokens().text_dim,
    }
}
