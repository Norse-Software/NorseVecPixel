//! Pathfinder operations, the Shape Builder, contours and releasing compound paths on shape
//! layers. The geometry lives in `nvp-vector` (`builder.rs`, `pathfinder.rs`); this file turns
//! shape layers into geometry and the result back into layers, as ONE undo step.
//!
//! Everything is done in the space of the shapes' shared parent (layer transform applied), like
//! `combine_shapes`.

use crate::theme::FieldExt as _;
use nvp_core::vector::{FillRule, VectorData};
use nvp_core::{
    AddVectorLayer, Batch, Command, GroupLayers, LayerId, MoveLayer, RemoveLayer, SubPath,
    Transform,
};
use nvp_vector as sv;

use crate::app::Ui;

const CLIP_MARGIN: i32 = 256;

/// Everything the tool and the commands need to know about a set of shapes.
pub struct Stack {
    /// The shape layers, bottom first.
    pub ids: Vec<LayerId>,
    /// Their shapes in the parent's space, in the same order.
    pub frames: Vec<VectorData>,
    pub regions: Vec<sv::Region>,
}

impl Ui {
    /// The given layers as a stack of shapes, bottom first. They must all be shape layers in one
    /// parent.
    pub fn shape_stack(&self, ids: &[LayerId]) -> Result<Vec<LayerId>, String> {
        let mut ids: Vec<LayerId> = ids.to_vec();
        ids.dedup();
        if ids.is_empty() {
            return Err("select two or more shapes".into());
        }
        if ids.iter().any(|&id| self.doc.vector(id).is_none()) {
            return Err("only shape layers can be used".into());
        }
        let parent = self.doc.layer(ids[0]).map(|l| l.parent);
        if ids
            .iter()
            .any(|&id| self.doc.layer(id).map(|l| l.parent) != parent)
        {
            return Err("the shapes must be in the same group".into());
        }
        let siblings = match parent.flatten() {
            Some(p) => self.doc.layer(p).map(|l| l.children.clone()),
            None => Some(self.doc.roots().to_vec()),
        }
        .unwrap_or_default();
        let at = |id: &LayerId| siblings.iter().position(|s| s == id).unwrap_or(usize::MAX);
        ids.sort_by_key(at);
        ids.dedup();
        Ok(ids)
    }

    /// A shape's paths and look in the space of its parent.
    pub(crate) fn shape_in_parent(&self, id: LayerId) -> Option<VectorData> {
        let v = self.doc.vector(id)?;
        let layer = self.doc.layer(id)?;
        let t =
            Transform::translate(-(v.origin.0 as f32), -(v.origin.1 as f32)).then(layer.transform);
        Some(v.transformed(t))
    }

    /// The regions the outlines of `ids` cut the plane into.
    pub fn shape_regions_of(&self, ids: &[LayerId]) -> Result<Stack, String> {
        let ids = self.shape_stack(ids)?;
        if ids.len() < 2 {
            return Err("select two or more shapes".into());
        }
        let frames: Vec<VectorData> = ids
            .iter()
            .filter_map(|&id| self.shape_in_parent(id))
            .collect();
        if frames.len() != ids.len() {
            return Err("a shape could not be read".into());
        }
        let regions = sv::arrangement(&frames);
        Ok(Stack {
            ids,
            frames,
            regions,
        })
    }

    /// Replaces the shapes `ids` by new shape layers made from `pieces` (paths and look in the
    /// parent's space; the usize says which of `ids` lends its name). The new layers take the
    /// place of the old ones in the stack. One undo step; nothing changes on failure.
    pub fn replace_shapes(
        &mut self,
        label: &str,
        ids: &[LayerId],
        pieces: Vec<(VectorData, usize)>,
        group: Option<&str>,
        keep_old: Option<bool>,
    ) -> Result<Vec<LayerId>, String> {
        if pieces.is_empty() {
            return Err("nothing is left".into());
        }
        self.cancel_vector_edit();
        let parent = self.doc.layer(ids[0]).and_then(|l| l.parent);
        let siblings: Vec<LayerId> = match parent {
            Some(p) => self
                .doc
                .layer(p)
                .map(|l| l.children.clone())
                .unwrap_or_default(),
            None => self.doc.roots().to_vec(),
        };
        let slot = ids
            .iter()
            .filter_map(|id| siblings.iter().position(|s| s == id))
            .min()
            .unwrap_or(siblings.len());
        let plain = parent.is_none_or(|p| self.doc.effective_transform(p).is_identity());
        let (cw, ch) = self.doc.canvas_size();
        let m = CLIP_MARGIN;
        let clip = plain.then_some((-m, -m, cw as i32 + m, ch as i32 + m));
        let names: Vec<String> = ids
            .iter()
            .map(|&id| {
                self.doc
                    .layer(id)
                    .map(|l| l.name.clone())
                    .unwrap_or_default()
            })
            .collect();
        // Render everything first so a failure changes nothing.
        let mut rendered = Vec::new();
        for (data, source) in pieces {
            let (data, img) = Self::render_shape(&data, clip).map_err(|e| e.to_string())?;
            let t = Transform::translate(data.origin.0 as f32, data.origin.1 as f32);
            let name = names.get(source).cloned().unwrap_or_else(|| "Shape".into());
            rendered.push((name, data, img, t));
        }
        let remove_old = keep_old.is_none();
        let above = keep_old.unwrap_or(true);
        let mut applied: Vec<Box<dyn Command>> = Vec::new();
        let mut new_ids = Vec::new();
        let result = (|| -> Result<(), String> {
            for (name, data, img, t) in rendered {
                let mut cmd = AddVectorLayer::new(name, parent, data, img, t);
                cmd.apply(&mut self.doc).map_err(|e| e.to_string())?;
                new_ids.push(cmd.id().ok_or("the layer was not made")?);
                applied.push(Box::new(cmd));
            }
            if remove_old {
                for &id in ids {
                    let mut cmd = RemoveLayer::new(id);
                    cmd.apply(&mut self.doc).map_err(|e| e.to_string())?;
                    applied.push(Box::new(cmd));
                }
            }
            let place = if remove_old || !above {
                slot
            } else {
                slot + ids.len()
            };
            for (k, &id) in new_ids.iter().enumerate() {
                let mut cmd = MoveLayer::new(id, parent, place + k);
                cmd.apply(&mut self.doc).map_err(|e| e.to_string())?;
                applied.push(Box::new(cmd));
            }
            if let Some(name) = group {
                let mut members: Vec<LayerId> = if remove_old { Vec::new() } else { ids.to_vec() };
                members.extend(&new_ids);
                let mut cmd = GroupLayers::new(members, name);
                cmd.apply(&mut self.doc).map_err(|e| e.to_string())?;
                applied.push(Box::new(cmd));
            }
            Ok(())
        })();
        if let Err(e) = result {
            for mut c in applied.into_iter().rev() {
                let _ = c.revert(&mut self.doc);
            }
            return Err(e);
        }
        self.history
            .record(Box::new(Batch::applied(label, applied)));
        self.node_sel = None;
        self.select_layers(&new_ids, false);
        Ok(new_ids)
    }

    /// Runs a Pathfinder operation on `ids` (any order; the stacking decides). The originals are
    /// replaced by the result.
    pub fn run_pathfinder_on(
        &mut self,
        ids: &[LayerId],
        op: sv::Pathfinder,
    ) -> Result<Vec<LayerId>, String> {
        let ids = self.shape_stack(ids)?;
        let frames: Vec<VectorData> = ids
            .iter()
            .filter_map(|&id| self.shape_in_parent(id))
            .collect();
        if frames.len() != ids.len() {
            return Err("a shape could not be read".into());
        }
        let mut pieces = sv::pathfinder(&frames, op)?;
        pieces.sort_by_key(|p| p.source);
        let pieces = pieces.into_iter().map(|p| (p.data, p.source)).collect();
        self.replace_shapes(op.label(), &ids, pieces, None, None)
    }

    /// The Layer > Pathfinder menu: works on the selected shapes.
    pub fn run_pathfinder(&mut self, op: sv::Pathfinder) {
        let ids = self.selection();
        if let Err(e) = self.run_pathfinder_on(&ids, op) {
            self.message = Some(format!("{}: {e}", op.label()));
        }
    }

    /// The Shape Builder: regions in `merge` become one shape, those in `delete` go, the others
    /// stay as shapes of their own. Region numbers are the ones `shape_regions_of` lists.
    pub fn run_shape_builder(
        &mut self,
        ids: &[LayerId],
        merge: &[usize],
        delete: &[usize],
    ) -> Result<Vec<LayerId>, String> {
        let stack = self.shape_regions_of(ids)?;
        let n = stack.regions.len();
        if let Some(bad) = merge.iter().chain(delete).find(|&&r| r >= n) {
            return Err(format!(
                "there is no region {bad}: the shapes have {n} regions (0..{})",
                n.saturating_sub(1)
            ));
        }
        if merge.is_empty() && delete.is_empty() {
            return Err("give regions to merge or delete".into());
        }
        let built = sv::build_regions(&stack.regions, merge, delete);
        let mut pieces: Vec<(VectorData, usize)> = built
            .into_iter()
            .filter(|(paths, _)| !paths.is_empty())
            .map(|(paths, top)| {
                let mut d = stack.frames[top].clone();
                d.paths = paths;
                d.fill_rule = FillRule::EvenOdd;
                (d, top)
            })
            .collect();
        pieces.sort_by_key(|p| p.1);
        self.replace_shapes("Shape Builder", &stack.ids, pieces, None, None)
    }

    /// Splits a compound shape into one shape per subpath, each with the look of the original.
    pub fn release_compound(&mut self, id: LayerId) -> Result<Vec<LayerId>, String> {
        let frame = self
            .shape_in_parent(id)
            .ok_or_else(|| "that is not a shape layer".to_string())?;
        if frame.paths.len() < 2 {
            return Err("the shape has only one path".into());
        }
        let pieces: Vec<(VectorData, usize)> = frame
            .paths
            .iter()
            .map(|p| {
                let mut d = frame.clone();
                d.paths = vec![p.clone()];
                (d, 0)
            })
            .collect();
        self.replace_shapes("Release compound path", &[id], pieces, None, None)
    }

    /// Menu version of `release_compound`: tells the person when it cannot be done.
    pub fn release_compound_message(&mut self, id: LayerId) {
        if let Err(e) = self.release_compound(id) {
            self.message = Some(format!("Release compound path: {e}"));
        }
    }

    /// Concentric copies of a shape's outline, grouped with the shape: `steps` copies, each
    /// `distance` further out (in when negative).
    pub fn make_contour(
        &mut self,
        id: LayerId,
        steps: usize,
        distance: f32,
        miter: bool,
    ) -> Result<Vec<LayerId>, String> {
        let frame = self
            .shape_in_parent(id)
            .ok_or_else(|| "that is not a shape layer".to_string())?;
        if steps == 0 || distance == 0.0 || !distance.is_finite() {
            return Err("give a number of steps and a distance that is not zero".into());
        }
        let join = if miter {
            sv::OffsetJoin::Miter(4.0)
        } else {
            sv::OffsetJoin::Round
        };
        let mut copies: Vec<Vec<SubPath>> = sv::contour(&frame, steps, distance, join);
        if copies.is_empty() {
            return Err("the outline collapses at that distance".into());
        }
        // Outer copies lie below the shape (the biggest at the bottom), inner ones above it.
        if distance > 0.0 {
            copies.reverse();
        }
        let name = self
            .doc
            .layer(id)
            .map(|l| format!("{} contour", l.name))
            .unwrap_or_else(|| "Contour".into());
        let pieces: Vec<(VectorData, usize)> = copies
            .into_iter()
            .map(|paths| {
                let mut d = frame.clone();
                d.paths = paths;
                d.fill_rule = FillRule::EvenOdd;
                (d, 0)
            })
            .collect();
        self.replace_shapes("Contour", &[id], pieces, Some(&name), Some(distance < 0.0))
    }
}

/// The settings window of Layer > Contour.
#[derive(Clone, Debug)]
pub struct ContourDialog {
    pub steps: u32,
    pub distance: f32,
    pub miter: bool,
}

impl Default for ContourDialog {
    fn default() -> Self {
        Self {
            steps: 3,
            distance: 8.0,
            miter: false,
        }
    }
}

/// The Contour window (called every frame).
pub fn contour_window(ctx: &egui::Context, app: &mut Ui) {
    use crate::theme::Named as _;
    let Some(mut d) = app.contour_dialog.clone() else {
        return;
    };
    let mut open = true;
    let mut run = false;
    let mut cancel = false;
    crate::dialogshell::window(ctx, "Contour", "Contour")
        .resizable(false)
        .show(ctx, |ui| {
            if crate::dialogshell::title_row(ui, "Contour", None, true) {
                open = false;
            }
            ui.horizontal(|ui| {
                ui.label("Steps");
                ui.add_field(egui::DragValue::new(&mut d.steps).range(1..=100))
                    .named("Steps");
            });
            ui.horizontal(|ui| {
                ui.label("Distance");
                ui.add_field(
                    egui::DragValue::new(&mut d.distance)
                        .range(-1000.0..=1000.0)
                        .suffix(" px"),
                )
                .named("Distance");
            });
            ui.weak("Positive distances grow outwards, negative ones go inwards");
            ui.checkbox(&mut d.miter, "Sharp corners")
                .named("Sharp corners");
            crate::dialogshell::footer(
                ui,
                |_| {},
                |ui| {
                    run = ui
                        .add(crate::dialogshell::primary_button("Make contour"))
                        .clicked();
                    cancel = ui
                        .add(crate::dialogshell::secondary_button("Cancel"))
                        .clicked();
                },
            );
        });
    if run {
        if let Some(id) = app.selected.filter(|&id| app.doc.vector(id).is_some())
            && let Err(e) = app.make_contour(id, d.steps as usize, d.distance, d.miter)
        {
            app.message = Some(format!("Contour: {e}"));
        }
        app.contour_dialog = None;
    } else if cancel || !open {
        app.contour_dialog = None;
    } else {
        app.contour_dialog = Some(d);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_core::vector::Paint;

    fn two_shapes(ui: &mut Ui) -> (LayerId, LayerId) {
        for (i, (x0, c)) in [(100.0, [255, 0, 0, 255]), (150.0, [0, 0, 255, 255])]
            .into_iter()
            .enumerate()
        {
            let mut data =
                ui.vector_style
                    .shape(vec![sv::rectangle(x0, x0, x0 + 100.0, x0 + 100.0)]);
            data.fill = Some(Paint::Solid(c));
            ui.add_shape_data(&format!("Box {i}"), data);
        }
        let ids = ui.doc.roots().to_vec();
        (ids[ids.len() - 2], ids[ids.len() - 1])
    }

    #[test]
    fn pathfinder_divide_is_one_undo_step_and_keeps_the_pieces_in_the_stack() {
        let mut ui = Ui::new();
        let (a, b) = two_shapes(&mut ui);
        let before = ui.doc.roots().len();
        let steps = ui.history.labels().count();
        let made = ui
            .run_pathfinder_on(&[b, a], sv::Pathfinder::Divide)
            .unwrap();
        assert_eq!(made.len(), 3);
        assert_eq!(ui.history.labels().count(), steps + 1);
        assert_eq!(ui.doc.roots().len(), before + 1);
        assert!(ui.doc.layer(a).is_none() && ui.doc.layer(b).is_none());
        // The overlap piece is blue (topmost) and lies where both were.
        let blue = made
            .iter()
            .filter(|&&id| {
                ui.doc
                    .vector(id)
                    .is_some_and(|v| v.fill == Some(Paint::Solid([0, 0, 255, 255])))
            })
            .count();
        assert_eq!(blue, 2);
        ui.undo();
        assert!(ui.doc.layer(a).is_some() && ui.doc.layer(b).is_some());
        assert_eq!(ui.doc.roots().len(), before);
        assert!(made.iter().all(|&id| ui.doc.layer(id).is_none()));
        ui.redo();
        assert_eq!(ui.doc.roots().len(), before + 1);
    }

    #[test]
    fn shape_builder_merges_and_deletes_regions() {
        let mut ui = Ui::new();
        let (a, b) = two_shapes(&mut ui);
        let stack = ui.shape_regions_of(&[a, b]).unwrap();
        assert_eq!(stack.regions.len(), 3);
        let find = |m: &[usize]| stack.regions.iter().position(|r| r.members == m).unwrap();
        let (only_a, both, only_b) = (find(&[0]), find(&[0, 1]), find(&[1]));
        let made = ui
            .run_shape_builder(&[a, b], &[only_a, both], &[only_b])
            .unwrap();
        assert_eq!(
            made.len(),
            1,
            "the merged piece; the other region was deleted"
        );
        let v = ui.doc.vector(made[0]).unwrap();
        assert!(sv::contains(v, (110.0, 110.0)) || v.origin != (0, 0));
        assert!(ui.run_shape_builder(&[a, b], &[], &[]).is_err());
        assert!(ui.run_shape_builder(&[a], &[0], &[]).is_err());
    }

    #[test]
    fn release_compound_and_contour_make_new_layers() {
        let mut ui = Ui::new();
        ui.add_shape(
            "Two",
            vec![
                sv::rectangle(10.0, 10.0, 60.0, 60.0),
                sv::rectangle(100.0, 10.0, 160.0, 60.0),
            ],
        );
        let id = ui.selected.unwrap();
        let made = ui.release_compound(id).unwrap();
        assert_eq!(made.len(), 2);
        assert!(
            made.iter()
                .all(|&m| ui.doc.vector(m).unwrap().paths.len() == 1)
        );
        assert!(ui.release_compound(made[0]).is_err());

        let steps = ui.history.labels().count();
        let c = ui.make_contour(made[0], 3, 8.0, true).unwrap();
        assert_eq!(c.len(), 3);
        assert_eq!(ui.history.labels().count(), steps + 1);
        let group = ui.doc.layer(c[0]).and_then(|l| l.parent);
        assert!(group.is_some(), "grouped with the original");
        assert!(ui.make_contour(made[0], 0, 8.0, true).is_err());
    }
}
