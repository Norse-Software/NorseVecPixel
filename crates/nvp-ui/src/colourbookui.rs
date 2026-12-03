//! Global colours, colour groups and Recolour Artwork: the editing side of
//! `nvp_core::colourbook` and `nvp_core::recolour`.
//!
//! Every change is ONE undo step: a global colour edit is a `SetColourBook` plus a `SetVector`
//! for every shape that follows it; a recolour is a `SetVector` per changed shape.

use crate::theme::FieldExt as _;
use nvp_core::recolour::{RecolourOp, colours_used_by};
use nvp_core::{
    ColourBook, Command, LayerId, SetColourBook, SetVector, VectorData,
    colourbook::{apply_global, follow_global},
};

use crate::app::Ui;
use crate::theme::Named;

/// The mode of the Recolour Artwork window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RecolourMode {
    /// Change each colour by hand.
    #[default]
    Change,
    /// Move hue, saturation and lightness of all of them together.
    Shift,
    /// A random colour of a colour group for each.
    Random,
    /// The nearest colour of a colour group for each.
    Map,
}

/// The state of the Recolour Artwork window.
#[derive(Default)]
pub struct RecolourState {
    pub open: bool,
    /// Recolour every shape of the document instead of the selected ones.
    pub all: bool,
    pub mode: RecolourMode,
    /// Colours the user changed in `Change` mode: (original, new).
    pub pairs: Vec<([u8; 3], [u8; 3])>,
    pub hue: f32,
    pub saturation: f32,
    pub lightness: f32,
    pub group: Option<u32>,
    pub seed: u64,
    /// The shapes the preview was started for.
    shapes: Vec<LayerId>,
    previewing: bool,
    group_name: String,
}

impl RecolourState {
    fn reset_settings(&mut self) {
        self.pairs.clear();
        self.hue = 0.0;
        self.saturation = 0.0;
        self.lightness = 0.0;
    }

    /// The operation the settings describe, or `None` when it would change nothing.
    pub fn op(&self, book: &ColourBook) -> Option<RecolourOp> {
        let group = || {
            self.group
                .and_then(|g| book.group(g))
                .map(|g| g.colours.clone())
        };
        match self.mode {
            RecolourMode::Change => {
                (!self.pairs.is_empty()).then(|| RecolourOp::Replace(self.pairs.clone()))
            }
            RecolourMode::Shift => (self.hue != 0.0
                || self.saturation != 0.0
                || self.lightness != 0.0)
                .then_some(RecolourOp::Shift {
                    hue: self.hue,
                    saturation: self.saturation,
                    lightness: self.lightness,
                }),
            RecolourMode::Random => group().map(|group| RecolourOp::Randomise {
                group,
                seed: self.seed,
            }),
            RecolourMode::Map => group().map(|group| RecolourOp::Map { group }),
        }
    }
}

impl Ui {
    // ------------------------------------------------------------------ the book

    /// A command that edits the colour book, or `None` when `f` changes nothing.
    pub(crate) fn book_command(
        &self,
        label: &'static str,
        f: impl FnOnce(&mut ColourBook),
    ) -> Option<Box<dyn Command>> {
        let mut book = self.doc.colour_book().clone();
        f(&mut book);
        book.sanitize();
        (book != *self.doc.colour_book())
            .then(|| Box::new(SetColourBook::new(label, book)) as Box<dyn Command>)
    }

    /// The id the next global colour or group gets.
    pub fn next_book_id(&self) -> u32 {
        self.doc.colour_book().next_id.max(1)
    }

    pub fn add_global_colour(&mut self, name: &str, rgb: [u8; 3]) -> Option<u32> {
        let id = self.next_book_id();
        let name = name.to_string();
        let cmd = self.book_command("Add global colour", |b| {
            b.add_global(&name, rgb);
        })?;
        self.exec_box(cmd);
        Some(id)
    }

    /// Changes global colour `id` to `rgb` and every shape that follows it, as one command.
    pub(crate) fn global_edit_command(
        &self,
        id: u32,
        rgb: [u8; 3],
    ) -> Result<Option<Box<dyn Command>>, String> {
        let old = self
            .doc
            .colour_book()
            .global(id)
            .ok_or_else(|| format!("there is no global colour {id}"))?
            .rgb;
        if old == rgb {
            return Ok(None);
        }
        let mut cmds: Vec<Box<dyn Command>> = Vec::new();
        if let Some(c) = self.book_command("Edit global colour", |b| {
            if let Some(g) = b.globals.iter_mut().find(|g| g.id == id) {
                g.rgb = rgb;
            }
        }) {
            cmds.push(c);
        }
        for layer in self.doc.walk() {
            let Some(data) = self.doc.vector(layer) else {
                continue;
            };
            if let Some(new) = follow_global(data, id, old, rgb) {
                let (data, img, t) = self.prepare_shape(layer, &new)?;
                cmds.push(Box::new(SetVector::edit(
                    layer,
                    "Edit global colour",
                    data,
                    img,
                    t,
                )));
            }
        }
        Ok(Some(Box::new(nvp_core::Batch::new(
            "Edit global colour",
            cmds,
        ))))
    }

    /// Edits a global colour: every shape using it follows, in one undo step. Returns how many
    /// shapes changed.
    pub fn edit_global_colour(&mut self, id: u32, rgb: [u8; 3]) -> Result<usize, String> {
        self.settle();
        let Some(cmd) = self.global_edit_command(id, rgb)? else {
            return Ok(0);
        };
        let old = self.doc.colour_book().global(id).map_or(rgb, |g| g.rgb);
        let followers = self
            .doc
            .walk()
            .into_iter()
            .filter_map(|l| self.doc.vector(l))
            .filter(|d| follow_global(d, id, old, rgb).is_some())
            .count();
        self.exec_box(cmd);
        Ok(followers)
    }

    /// How many shapes have a fill or outline linked to global colour `id`.
    pub fn shapes_using_global(&self, id: u32) -> usize {
        self.doc
            .walk()
            .into_iter()
            .filter_map(|l| self.doc.vector(l))
            .filter(|d| d.global_fill == Some(id) || d.global_stroke == Some(id))
            .count()
    }

    /// Gives the fill and/or outline of `ids` global colour `gid`, linked to it.
    pub(crate) fn apply_global_command(
        &self,
        ids: &[LayerId],
        gid: u32,
        fill: bool,
        stroke: bool,
    ) -> Result<Option<Box<dyn Command>>, String> {
        let g = self
            .doc
            .colour_book()
            .global(gid)
            .ok_or_else(|| format!("there is no global colour {gid}"))?
            .clone();
        let mut cmds: Vec<Box<dyn Command>> = Vec::new();
        for &layer in ids {
            let Some(data) = self.doc.vector(layer) else {
                continue;
            };
            let new = apply_global(data, &g, fill, stroke);
            if new != *data {
                let (data, img, t) = self.prepare_shape(layer, &new)?;
                cmds.push(Box::new(SetVector::edit(
                    layer,
                    "Apply global colour",
                    data,
                    img,
                    t,
                )));
            }
        }
        Ok((!cmds.is_empty()).then(|| {
            Box::new(nvp_core::Batch::new("Apply global colour", cmds)) as Box<dyn Command>
        }))
    }

    /// Gives the selected shapes global colour `gid` (as their fill, or the outline).
    pub fn apply_global_colour(&mut self, gid: u32, fill: bool, stroke: bool) -> usize {
        self.settle();
        let ids = self.selected_shapes();
        match self.apply_global_command(&ids, gid, fill, stroke) {
            Ok(Some(cmd)) => {
                self.exec_box(cmd);
                ids.len()
            }
            Ok(None) => 0,
            Err(e) => {
                self.message = Some(e);
                0
            }
        }
    }

    pub fn rename_global_colour(&mut self, id: u32, name: &str) {
        let name = name.to_string();
        if let Some(cmd) = self.book_command("Rename global colour", |b| {
            if let Some(g) = b.globals.iter_mut().find(|g| g.id == id) {
                g.name = name;
            }
        }) {
            self.exec_box(cmd);
        }
    }

    /// Makes a global colour a spot colour (printed with its own ink, named like the colour) or
    /// a process colour again (`None`); one undo step.
    pub fn set_global_spot(&mut self, id: u32, spot: Option<nvp_core::SpotInk>) {
        if self
            .doc
            .colour_book()
            .global(id)
            .is_none_or(|g| g.spot == spot.map(nvp_core::SpotInk::cleaned))
        {
            return;
        }
        if let Some(cmd) = self.book_command("Spot colour", |b| {
            if let Some(g) = b.globals.iter_mut().find(|g| g.id == id) {
                g.spot = spot;
            }
        }) {
            self.exec_box(cmd);
        }
    }

    /// Removes a global colour. Shapes keep their colour, they just stop following.
    pub fn delete_global_colour(&mut self, id: u32) {
        if let Some(cmd) = self.book_command("Delete global colour", |b| {
            b.globals.retain(|g| g.id != id);
        }) {
            self.exec_box(cmd);
        }
    }

    pub fn add_colour_group(&mut self, name: &str, colours: Vec<[u8; 3]>) -> Option<u32> {
        let id = self.next_book_id();
        let name = name.to_string();
        let cmd = self.book_command("Add colour group", |b| {
            b.add_group(&name, colours);
        })?;
        self.exec_box(cmd);
        Some(id)
    }

    pub fn rename_colour_group(&mut self, id: u32, name: &str) {
        let name = name.to_string();
        if let Some(cmd) = self.book_command("Rename colour group", |b| {
            if let Some(g) = b.groups.iter_mut().find(|g| g.id == id) {
                g.name = name;
            }
        }) {
            self.exec_box(cmd);
        }
    }

    pub fn delete_colour_group(&mut self, id: u32) {
        if let Some(cmd) = self.book_command("Delete colour group", |b| {
            b.groups.retain(|g| g.id != id);
        }) {
            self.exec_box(cmd);
        }
    }

    /// Moves a group up (-1) or down (+1) in the list.
    pub fn move_colour_group(&mut self, id: u32, by: i32) {
        if let Some(cmd) = self.book_command("Reorder colour groups", |b| {
            if let Some(i) = b.groups.iter().position(|g| g.id == id) {
                let j = (i as i64 + i64::from(by)).clamp(0, b.groups.len() as i64 - 1) as usize;
                let g = b.groups.remove(i);
                b.groups.insert(j, g);
            }
        }) {
            self.exec_box(cmd);
        }
    }

    /// Replaces the colours of a group (adding, removing or reordering colours).
    pub fn set_colour_group(&mut self, id: u32, colours: Vec<[u8; 3]>) {
        if let Some(cmd) = self.book_command("Edit colour group", |b| {
            if let Some(g) = b.groups.iter_mut().find(|g| g.id == id) {
                g.colours = colours;
            }
        }) {
            self.exec_box(cmd);
        }
    }

    // ------------------------------------------------------------------ recolour

    /// The shapes a recolour works on: `ids` if given, else the selected shapes, else every
    /// shape of the document.
    pub fn recolour_scope(&mut self, all: bool) -> Vec<LayerId> {
        if !all {
            let sel = self.selected_shapes();
            if !sel.is_empty() {
                return sel;
            }
        }
        self.doc
            .walk()
            .into_iter()
            .filter(|&l| self.doc.vector(l).is_some())
            .collect()
    }

    /// The distinct colours used by `ids`.
    pub fn colours_in(&self, ids: &[LayerId]) -> Vec<[u8; 3]> {
        colours_used_by(ids.iter().filter_map(|&l| self.doc.vector(l)))
    }

    /// The recoloured data for each of `ids`, from `originals`; the mapping covers all of them.
    pub(crate) fn recoloured(
        originals: &[(LayerId, VectorData)],
        op: &RecolourOp,
    ) -> Vec<(LayerId, VectorData)> {
        let used = colours_used_by(originals.iter().map(|(_, d)| d));
        let mapping = op.mapping(&used);
        originals
            .iter()
            .map(|(id, d)| (*id, RecolourOp::apply_mapping(d, &mapping)))
            .collect()
    }

    /// One command that recolours `ids` (nothing when no colour changes).
    pub(crate) fn recolour_command(
        &self,
        ids: &[LayerId],
        op: &RecolourOp,
    ) -> Result<Option<Box<dyn Command>>, String> {
        let originals: Vec<(LayerId, VectorData)> = ids
            .iter()
            .filter_map(|&l| self.doc.vector(l).map(|d| (l, d.clone())))
            .collect();
        let mut cmds: Vec<Box<dyn Command>> = Vec::new();
        for (id, new) in Self::recoloured(&originals, op) {
            if self.doc.vector(id) == Some(&new) {
                continue;
            }
            let (data, img, t) = self.prepare_shape(id, &new)?;
            cmds.push(Box::new(SetVector::edit(
                id,
                "Recolour Artwork",
                data,
                img,
                t,
            )));
        }
        Ok((!cmds.is_empty())
            .then(|| Box::new(nvp_core::Batch::new("Recolour Artwork", cmds)) as Box<dyn Command>))
    }

    /// Recolours `ids` as one undo step. Returns how many shapes changed.
    pub fn recolour_shapes(&mut self, ids: &[LayerId], op: &RecolourOp) -> Result<usize, String> {
        self.settle();
        let before: Vec<Option<VectorData>> =
            ids.iter().map(|&l| self.doc.vector(l).cloned()).collect();
        let Some(cmd) = self.recolour_command(ids, op)? else {
            return Ok(0);
        };
        self.exec_box(cmd);
        Ok(ids
            .iter()
            .zip(before)
            .filter(|(l, b)| self.doc.vector(**l) != b.as_ref())
            .count())
    }

    /// Shows the recolour live on the canvas (not recorded until `commit_recolour`).
    fn preview_recolour(&mut self, ids: &[LayerId], op: Option<&RecolourOp>) {
        self.begin_vector_edits(ids);
        let originals: Vec<(LayerId, VectorData)> = self
            .vector_edit
            .iter()
            .map(|e| (e.layer, e.data.clone()))
            .collect();
        let shown = match op {
            Some(op) => Self::recoloured(&originals, op),
            None => originals,
        };
        for (id, data) in shown {
            self.live_vector(id, &data);
        }
    }
}

/// The Recolour Artwork window.
pub fn recolour_window(ctx: &egui::Context, app: &mut Ui) {
    if !app.recolour.open {
        return;
    }
    let mut open = true;
    let mut apply = false;
    let mut cancel = false;
    let ids = {
        let all = app.recolour.all;
        app.recolour_scope(all)
    };
    if app.recolour.shapes != ids {
        // Another selection: drop the preview of the old one and start over.
        if app.recolour.previewing {
            app.cancel_vector_edit();
        }
        app.recolour.previewing = false;
        app.recolour.shapes = ids.clone();
        app.recolour.reset_settings();
    }
    // The colours as they were before the preview.
    let used = if app.recolour.previewing && !app.vector_edit.is_empty() {
        colours_used_by(app.vector_edit.iter().map(|e| &e.data))
    } else {
        app.colours_in(&ids)
    };
    let book = app.doc.colour_book().clone();
    let mut changed = false;
    let win_id = egui::Id::new("Recolour Artwork");
    crate::dialogshell::tool(ctx, win_id, egui::Window::new("Recolour Artwork"))
        .default_width(360.0)
        .show(ctx, |ui| {
            if crate::dialogshell::title_row(ui, "Recolour Artwork", None, true) {
                open = false;
            }
            let r = ui.checkbox(&mut app.recolour.all, "Every shape in the document");
            changed |= r.changed();
            ui.weak(format!(
                "{} shape(s), {} colour(s). Solid colours and gradient stops are recoloured.",
                ids.len(),
                used.len()
            ));
            ui.horizontal(|ui| {
                for (m, name) in [
                    (RecolourMode::Change, "Change colours"),
                    (RecolourMode::Shift, "Shift all"),
                    (RecolourMode::Random, "Random from group"),
                    (RecolourMode::Map, "Map to group"),
                ] {
                    if ui.selectable_label(app.recolour.mode == m, name).clicked() {
                        app.recolour.mode = m;
                        changed = true;
                    }
                }
            });
            ui.separator();
            match app.recolour.mode {
                RecolourMode::Change => {
                    egui::ScrollArea::vertical()
                        .max_height(220.0)
                        .show(ui, |ui| {
                            for &c in &used {
                                ui.horizontal(|ui| {
                                    let mut now = app
                                        .recolour
                                        .pairs
                                        .iter()
                                        .find(|(f, _)| *f == c)
                                        .map_or(c, |(_, t)| *t);
                                    let was = now;
                                    ui.label(crate::swatches::hex(c));
                                    ui.label("becomes");
                                    crate::colorui::colour_popup_rgb(
                                        ui,
                                        &format!("New colour for {}", crate::swatches::hex(c)),
                                        &mut now,
                                    );
                                    if now != was {
                                        app.recolour.pairs.retain(|(f, _)| *f != c);
                                        if now != c {
                                            app.recolour.pairs.push((c, now));
                                        }
                                        changed = true;
                                    }
                                });
                            }
                        });
                }
                RecolourMode::Shift => {
                    for (label, v, range) in [
                        ("Hue", &mut app.recolour.hue, -180.0..=180.0),
                        ("Saturation", &mut app.recolour.saturation, -1.0..=1.0),
                        ("Lightness", &mut app.recolour.lightness, -1.0..=1.0),
                    ] {
                        let r = ui
                            .add(crate::slider::Slider::new(v, range).text(label))
                            .named(label);
                        changed |= r.changed();
                    }
                }
                RecolourMode::Random | RecolourMode::Map => {
                    if book.groups.is_empty() {
                        ui.weak("Make a colour group first (Swatches panel, or below).");
                    } else {
                        let name = app
                            .recolour
                            .group
                            .and_then(|g| book.group(g))
                            .map_or("Pick a group", |g| g.name.as_str())
                            .to_string();
                        let combo = egui::ComboBox::from_id_salt("recolour_group")
                            .selected_text(name)
                            .show_ui(ui, |ui| {
                                for g in &book.groups {
                                    if ui
                                        .selectable_label(app.recolour.group == Some(g.id), &g.name)
                                        .clicked()
                                    {
                                        app.recolour.group = Some(g.id);
                                        changed = true;
                                    }
                                }
                            });
                        crate::theme::label_as(combo.response, "Colour group");
                    }
                    if app.recolour.mode == RecolourMode::Random && ui.button("Shuffle").clicked() {
                        app.recolour.seed = app.recolour.seed.wrapping_add(1);
                        changed = true;
                    }
                }
            }
            ui.separator();
            ui.horizontal(|ui| {
                ui.add_field(
                    egui::TextEdit::singleline(&mut app.recolour.group_name)
                        .desired_width(120.0)
                        .hint_text("group name"),
                )
                .named("New group name");
                if ui
                    .button("Save colours as group")
                    .on_hover_text("Keep the colours listed above as a colour group")
                    .clicked()
                {
                    let name = std::mem::take(&mut app.recolour.group_name);
                    let name = if name.trim().is_empty() {
                        "Colours".into()
                    } else {
                        name
                    };
                    app.add_colour_group(&name, used.clone());
                }
            });
            let can_apply = app.recolour.op(&book).is_some();
            crate::dialogshell::footer(
                ui,
                |_| {},
                |ui| {
                    if ui
                        .add_enabled(can_apply, crate::dialogshell::primary_button("Apply"))
                        .clicked()
                    {
                        apply = true;
                    }
                    if ui
                        .add(crate::dialogshell::secondary_button("Cancel"))
                        .clicked()
                    {
                        cancel = true;
                    }
                },
            );
        });
    if changed {
        let op = app.recolour.op(&book);
        if op.is_some() {
            app.preview_recolour(&ids, op.as_ref());
            app.recolour.previewing = true;
        } else if app.recolour.previewing {
            app.cancel_vector_edit();
            app.recolour.previewing = false;
        }
    }
    if apply {
        if app.recolour.previewing {
            app.commit_vector_edit("Recolour Artwork");
            app.recolour.previewing = false;
            app.recolour.reset_settings();
            app.message = Some("Recoloured".into());
        }
        open = false;
    }
    if cancel || !open {
        if app.recolour.previewing {
            app.cancel_vector_edit();
        }
        app.recolour.previewing = false;
        app.recolour.shapes.clear();
        app.recolour.open = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_core::{Node, Paint, SubPath};

    fn ui_with_shapes() -> (Ui, LayerId, LayerId) {
        let mut ui = Ui::demo();
        let mk = |ui: &mut Ui, x: f32, c: [u8; 4]| {
            ui.api_new_shape(
                "s",
                None,
                VectorData {
                    paths: vec![SubPath {
                        nodes: vec![
                            Node::corner(x, 0.0),
                            Node::corner(x + 30.0, 0.0),
                            Node::corner(x + 30.0, 30.0),
                            Node::corner(x, 30.0),
                        ],
                        closed: true,
                    }],
                    fill: Some(Paint::Solid(c)),
                    ..VectorData::default()
                },
            )
            .unwrap()
        };
        let (a, ia) = mk(&mut ui, 0.0, [255, 0, 0, 255]);
        let (b, ib) = mk(&mut ui, 50.0, [255, 0, 0, 128]);
        ui.history.record(Box::new(a));
        ui.history.record(Box::new(b));
        (ui, ia, ib)
    }

    fn fill_of(ui: &Ui, id: LayerId) -> [u8; 4] {
        match ui.doc.vector(id).unwrap().fill {
            Some(Paint::Solid(c)) => c,
            _ => panic!("not solid"),
        }
    }

    #[test]
    fn editing_a_global_colour_moves_every_shape_using_it_in_one_undo_step() {
        let (mut ui, a, b) = ui_with_shapes();
        let gid = ui.add_global_colour("Brand", [255, 0, 0]).unwrap();
        ui.select_layers(&[a, b], false);
        assert_eq!(ui.apply_global_colour(gid, true, false), 2);
        assert_eq!(ui.shapes_using_global(gid), 2);
        let steps = ui.history.len();
        assert_eq!(ui.edit_global_colour(gid, [0, 0, 255]).unwrap(), 2);
        assert_eq!(ui.history.len(), steps + 1, "one undo step");
        assert_eq!(fill_of(&ui, a), [0, 0, 255, 255]);
        assert_eq!(fill_of(&ui, b), [0, 0, 255, 128], "alpha stays");
        assert_eq!(ui.doc.colour_book().globals[0].rgb, [0, 0, 255]);
        // Undo brings back both the colour and the shapes; redo goes forward again.
        ui.undo();
        assert_eq!(fill_of(&ui, a), [255, 0, 0, 255]);
        assert_eq!(ui.doc.colour_book().globals[0].rgb, [255, 0, 0]);
        ui.redo();
        assert_eq!(fill_of(&ui, b), [0, 0, 255, 128]);
        assert_eq!(ui.doc.colour_book().globals[0].rgb, [0, 0, 255]);
    }

    #[test]
    fn a_shape_given_another_colour_by_hand_stops_following() {
        let (mut ui, a, b) = ui_with_shapes();
        let gid = ui.add_global_colour("Brand", [255, 0, 0]).unwrap();
        ui.select_layers(&[a, b], false);
        ui.apply_global_colour(gid, true, false);
        ui.edit_shapes(&[a], "Edit shape", |d| {
            let mut d = d.clone();
            d.fill = Some(Paint::Solid([1, 2, 3, 255]));
            d
        });
        assert_eq!(ui.edit_global_colour(gid, [9, 9, 9]).unwrap(), 1);
        assert_eq!(fill_of(&ui, a), [1, 2, 3, 255]);
        assert_eq!(fill_of(&ui, b), [9, 9, 9, 128]);
    }

    #[test]
    fn groups_are_added_renamed_reordered_and_deleted_with_undo() {
        let (mut ui, _, _) = ui_with_shapes();
        let g1 = ui
            .add_colour_group(" Warm ", vec![[255, 0, 0], [255, 128, 0]])
            .unwrap();
        let g2 = ui.add_colour_group("Cool", vec![[0, 0, 255]]).unwrap();
        assert_ne!(g1, g2);
        assert_eq!(ui.doc.colour_book().groups[0].name, "Warm");
        ui.move_colour_group(g2, -1);
        assert_eq!(ui.doc.colour_book().groups[0].id, g2);
        ui.rename_colour_group(g1, "Hot");
        assert_eq!(ui.doc.colour_book().group(g1).unwrap().name, "Hot");
        ui.set_colour_group(g1, vec![[1, 1, 1]]);
        assert_eq!(
            ui.doc.colour_book().group(g1).unwrap().colours,
            vec![[1, 1, 1]]
        );
        ui.delete_colour_group(g2);
        assert!(ui.doc.colour_book().group(g2).is_none());
        ui.undo();
        assert!(ui.doc.colour_book().group(g2).is_some());
    }

    #[test]
    fn recolour_changes_shapes_together_in_one_step_and_undoes() {
        let (mut ui, a, b) = ui_with_shapes();
        let steps = ui.history.len();
        let n = ui
            .recolour_shapes(
                &[a, b],
                &RecolourOp::Replace(vec![([255, 0, 0], [0, 200, 0])]),
            )
            .unwrap();
        assert_eq!(n, 2);
        assert_eq!(ui.history.len(), steps + 1);
        assert_eq!(fill_of(&ui, a), [0, 200, 0, 255]);
        assert_eq!(fill_of(&ui, b), [0, 200, 0, 128]);
        ui.undo();
        assert_eq!(fill_of(&ui, a), [255, 0, 0, 255]);
        // Nothing to change = no step.
        let steps = ui.history.len();
        assert_eq!(
            ui.recolour_shapes(&[a], &RecolourOp::Replace(vec![([1, 1, 1], [2, 2, 2])]))
                .unwrap(),
            0
        );
        assert_eq!(ui.history.len(), steps);
    }

    #[test]
    fn recolour_maps_onto_a_group_by_perceptual_distance() {
        let (mut ui, a, b) = ui_with_shapes();
        let group = vec![[0, 0, 250], [250, 20, 20]];
        ui.recolour_shapes(&[a, b], &RecolourOp::Map { group })
            .unwrap();
        assert_eq!(fill_of(&ui, a), [250, 20, 20, 255]);
    }

    #[test]
    fn the_live_preview_shows_the_change_and_cancel_puts_everything_back() {
        let (mut ui, a, b) = ui_with_shapes();
        let op = RecolourOp::Shift {
            hue: 120.0,
            saturation: 0.0,
            lightness: 0.0,
        };
        ui.preview_recolour(&[a, b], Some(&op));
        assert_eq!(fill_of(&ui, a), [0, 255, 0, 255]);
        // A second preview with other settings starts from the ORIGINAL colours again.
        let op2 = RecolourOp::Shift {
            hue: 240.0,
            saturation: 0.0,
            lightness: 0.0,
        };
        ui.preview_recolour(&[a, b], Some(&op2));
        assert_eq!(fill_of(&ui, a), [0, 0, 255, 255]);
        let steps = ui.history.len();
        ui.cancel_vector_edit();
        assert_eq!(fill_of(&ui, a), [255, 0, 0, 255]);
        assert_eq!(ui.history.len(), steps);
        // Apply = one step.
        ui.preview_recolour(&[a, b], Some(&op));
        ui.commit_vector_edit("Recolour Artwork");
        assert_eq!(ui.history.len(), steps + 1);
        assert_eq!(fill_of(&ui, b), [0, 255, 0, 128]);
    }
}
