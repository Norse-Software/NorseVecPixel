//! Overrides of symbol instances: another fill colour for a shape, or other words for a text of
//! the master, kept by one instance and re-applied when the symbol is updated (see
//! `nvp_core::overrides`).

use crate::theme::FieldExt as _;
use nvp_core::{
    Batch, Command, InstanceOverride, LayerId, Paint, SetOverrides, SetText, SetVector, TiledImage,
    Transform,
};

use crate::app::Ui;
use crate::theme::Named;

type Change = (Vec<u32>, Option<Option<[u8; 4]>>, Option<Option<String>>);

/// A layer of a symbol's master that an instance can override.
#[derive(Clone, Debug, PartialEq)]
pub struct Overridable {
    /// Child positions from the master group down to the layer.
    pub path: Vec<u32>,
    pub name: String,
    /// `true`: a shape (fill colour); `false`: a text layer (content).
    pub shape: bool,
}

impl Ui {
    /// The nearest instance group at or above `id`.
    pub fn instance_of_layer(&self, id: LayerId) -> Option<LayerId> {
        let mut at = Some(id);
        while let Some(l) = at {
            if self.doc.instance_symbol(l).is_some() {
                return Some(l);
            }
            at = self.doc.layer(l).and_then(|x| x.parent);
        }
        None
    }

    /// The shapes and texts of the master of `symbol`, in tree order.
    pub fn overridable(&self, symbol: u32) -> Vec<Overridable> {
        let Some(master) = self.doc.symbol_master(symbol) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        self.collect_overridable(master, &mut Vec::new(), &mut out);
        out
    }

    fn collect_overridable(&self, at: LayerId, path: &mut Vec<u32>, out: &mut Vec<Overridable>) {
        let Some(layer) = self.doc.layer(at) else {
            return;
        };
        for (i, &c) in layer.children.iter().enumerate() {
            path.push(i as u32);
            let name = self.doc.layer(c).map_or(String::new(), |l| l.name.clone());
            if self.doc.vector(c).is_some() {
                out.push(Overridable {
                    path: path.clone(),
                    name,
                    shape: true,
                });
            } else if self.doc.text(c).is_some() {
                out.push(Overridable {
                    path: path.clone(),
                    name,
                    shape: false,
                });
            } else if path.len() < nvp_core::overrides::MAX_PATH {
                self.collect_overridable(c, path, out);
            }
            path.pop();
        }
    }

    fn override_text_picture(
        &self,
        id: LayerId,
        data: &nvp_core::TextData,
    ) -> Result<TiledImage, String> {
        let lib = self
            .fonts
            .get()
            .ok_or("the fonts are still being loaded: try again in a moment")?;
        let frame = self.doc.frame(id).cloned().unwrap_or_default();
        let r = nvp_text::render_in(lib, &data.resolved(self.doc.styles()), Some(&frame))
            .map_err(|e| format!("the text cannot be drawn: {e}"))?;
        let mut img = TiledImage::new(r.width, r.height);
        img.blit_rgba8(0, 0, r.width, r.height, &r.rgba);
        Ok(img)
    }

    /// The commands that make the copy at `ov.instance/path` show the override (`fill`/`text`
    /// given), or, for a part that is not overridden any more, what the master has. Nothing is
    /// applied.
    pub(crate) fn override_commands(
        &self,
        instance: LayerId,
        path: &[u32],
        fill: Option<[u8; 4]>,
        text: Option<&str>,
        symbol: u32,
    ) -> Result<Vec<Box<dyn Command>>, String> {
        let target = self
            .doc
            .layer_at_path(instance, path)
            .ok_or("the instance no longer has that layer: update the symbol first")?;
        let master = self
            .doc
            .symbol_master(symbol)
            .ok_or("the master is missing")?;
        let source = self.doc.layer_at_path(master, path);
        let mut cmds: Vec<Box<dyn Command>> = Vec::new();
        if let Some(cur) = self.doc.vector(target) {
            let mut new = cur.clone();
            match fill {
                Some(c) => new.fill = Some(Paint::Solid(c)),
                None => {
                    if let Some(m) = source.and_then(|s| self.doc.vector(s)) {
                        new.fill = m.fill.clone();
                    }
                }
            }
            new.global_fill = None;
            if new != *cur {
                let (data, img, t) = self.prepare_shape(target, &new)?;
                cmds.push(Box::new(SetVector::edit(
                    target,
                    "Symbol override",
                    data,
                    img,
                    t,
                )));
            }
        } else if let Some((_, cur)) = self.doc.text_part(target) {
            let want: String = match (text, source.and_then(|s| self.doc.text(s))) {
                (Some(t), _) => t.to_string(),
                (None, Some(m)) => m.text.clone(),
                (None, None) => cur.text.clone(),
            };
            if want != cur.text {
                let mut data = cur.clone();
                data.replace_range(0..data.text.len(), &want);
                data.sanitize();
                let img = self.override_text_picture(target, &data)?;
                let t: Transform = self
                    .doc
                    .layer(target)
                    .map_or(Transform::IDENTITY, |l| l.transform);
                cmds.push(Box::new(SetText::edit(target, data, img, t)));
            }
        } else {
            return Err("only shapes and texts can be overridden".into());
        }
        Ok(cmds)
    }

    /// Sets (or, with `None`, clears) the fill and/or text override of the layer at `path` in an
    /// instance, as one undo step. `fill` and `text` are `Some(change)`: `Some(Some(v))` sets,
    /// `Some(None)` clears, `None` leaves that part alone.
    pub fn set_instance_override(
        &mut self,
        instance: LayerId,
        path: &[u32],
        fill: Option<Option<[u8; 4]>>,
        text: Option<Option<String>>,
    ) -> Result<(), String> {
        self.settle();
        let symbol = self
            .doc
            .instance_symbol(instance)
            .ok_or("that layer is not a symbol instance (select the instance group)")?;
        let cmds = self.build_override_step(instance, path, fill, text, symbol)?;
        self.exec_batch("Override symbol instance", cmds);
        Ok(())
    }

    /// The commands (not applied) of an override change: the new list, then the redraws.
    pub(crate) fn build_override_step(
        &self,
        instance: LayerId,
        path: &[u32],
        fill: Option<Option<[u8; 4]>>,
        text: Option<Option<String>>,
        symbol: u32,
    ) -> Result<Vec<Box<dyn Command>>, String> {
        let mut list = self.doc.overrides().to_vec();
        let at = list
            .iter()
            .position(|o| o.instance == instance && o.path == path);
        let mut ov = at.map_or_else(
            || InstanceOverride {
                instance,
                path: path.to_vec(),
                fill: None,
                text: None,
            },
            |i| list[i].clone(),
        );
        if let Some(f) = fill {
            ov.fill = f;
        }
        if let Some(t) = text {
            ov.text = t;
        }
        let (f, t) = (ov.fill, ov.text.clone());
        match at {
            Some(i) if ov.is_empty() => {
                list.remove(i);
            }
            Some(i) => list[i] = ov,
            None if !ov.is_empty() => list.push(ov),
            None => {}
        }
        let mut cmds: Vec<Box<dyn Command>> = vec![Box::new(SetOverrides::new(
            "Override symbol instance",
            list,
        ))];
        cmds.extend(self.override_commands(instance, path, f, t.as_deref(), symbol)?);
        Ok(cmds)
    }

    /// After an update of the symbol: puts the overrides of its instances onto the fresh copies
    /// and folds that into the update's undo step. `steps_before` is the history length before
    /// the update ran.
    pub(crate) fn reapply_overrides(&mut self, symbol: u32, steps_before: usize) {
        if self.history.len() != steps_before + 1 {
            return;
        }
        let mut applied: Vec<Box<dyn Command>> = Vec::new();
        for inst in self.doc.instances_of(symbol) {
            let list: Vec<InstanceOverride> =
                self.doc.overrides_of(inst).into_iter().cloned().collect();
            for ov in list {
                match self.override_commands(inst, &ov.path, ov.fill, ov.text.as_deref(), symbol) {
                    Ok(cmds) => {
                        for mut c in cmds {
                            if c.apply(&mut self.doc).is_ok() {
                                applied.push(c);
                            }
                        }
                    }
                    Err(e) => self.message = Some(format!("Override skipped: {e}")),
                }
            }
        }
        if applied.is_empty() {
            return;
        }
        let mut steps = self.history.take_last(1);
        steps.extend(applied);
        self.history
            .record(Box::new(Batch::applied("Update symbol", steps)));
    }
}

/// The Overrides section of the Symbols panel, for the selected instance.
pub fn section(ui: &mut egui::Ui, app: &mut Ui) {
    let Some(inst) = app.selected.and_then(|s| app.instance_of_layer(s)) else {
        return;
    };
    let Some(symbol) = app.doc.instance_symbol(inst) else {
        return;
    };
    let targets = app.overridable(symbol);
    let name = app
        .doc
        .layer(inst)
        .map_or(String::new(), |l| l.name.clone());
    egui::CollapsingHeader::new(format!("Overrides of \"{name}\""))
        .default_open(true)
        .show(ui, |ui| {
            if targets.is_empty() {
                ui.weak("The master has no shapes or texts to override.");
                return;
            }
            ui.weak(
                "A different fill colour for a shape, or other words for a text. They stay when \
                 the symbol is updated. Everything else comes from the master.",
            );
            let current = {
                let t = app.color_target;
                let c = app.panel_colour(t);
                [c[0], c[1], c[2], 255]
            };
            let mut change: Option<Change> =
                None;
            for t in &targets {
                let ov = app
                    .doc
                    .overrides_of(inst)
                    .into_iter()
                    .find(|o| o.path == t.path)
                    .cloned();
                ui.horizontal(|ui| {
                    ui.label(&t.name);
                    if t.shape {
                        let shown = ov.as_ref().and_then(|o| o.fill);
                        if let Some(c) = shown {
                            let (r, _) = ui.allocate_exact_size(
                                egui::vec2(18.0, 14.0),
                                egui::Sense::hover(),
                            );
                            ui.painter().rect_filled(
                                r,
                                2.0,
                                egui::Color32::from_rgb(c[0], c[1], c[2]),
                            );
                        }
                        if ui
                            .button("Use the current colour")
                            .on_hover_text("Fills this shape of the instance with the colour shown in the panels")
                            .clicked()
                        {
                            change = Some((t.path.clone(), Some(Some(current)), None));
                        }
                        if ui
                            .add_enabled(shown.is_some(), egui::Button::new("Reset"))
                            .clicked()
                        {
                            change = Some((t.path.clone(), Some(None), None));
                        }
                    }
                });
                if !t.shape {
                    let key = ui.id().with(("override_text", inst.0, t.path.clone()));
                    let now = app
                        .doc
                        .layer_at_path(inst, &t.path)
                        .and_then(|l| app.doc.text(l))
                        .map(|d| d.text.clone())
                        .unwrap_or_default();
                    let mut draft = ui.data_mut(|d| d.get_temp::<String>(key)).unwrap_or(now.clone());
                    let r = ui
                        .add_field(egui::TextEdit::multiline(&mut draft).desired_rows(2).desired_width(f32::INFINITY))
                        .named(&format!("Text of {}", t.name));
                    ui.data_mut(|d| d.insert_temp(key, draft.clone()));
                    ui.horizontal(|ui| {
                        if (r.lost_focus() && draft != now)
                            || ui.button("Set text").clicked() && draft != now
                        {
                            change = Some((t.path.clone(), None, Some(Some(draft.clone()))));
                            ui.data_mut(|d| d.remove_temp::<String>(key));
                        }
                        if ui
                            .add_enabled(
                                ov.as_ref().is_some_and(|o| o.text.is_some()),
                                egui::Button::new("Reset text"),
                            )
                            .clicked()
                        {
                            change = Some((t.path.clone(), None, Some(None)));
                            ui.data_mut(|d| d.remove_temp::<String>(key));
                        }
                    });
                }
            }
            if let Some((path, fill, text)) = change
                && let Err(e) = app.set_instance_override(inst, &path, fill, text)
            {
                app.message = Some(e);
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fill_of(ui: &Ui, id: LayerId) -> [u8; 4] {
        match ui.doc.vector(id).and_then(|v| v.fill.clone()) {
            Some(Paint::Solid(c)) => c,
            other => panic!("not solid: {other:?}"),
        }
    }

    fn colour(ui: &mut Ui, id: LayerId, c: [u8; 4]) {
        ui.edit_shapes(&[id], "colour", |d| {
            let mut d = d.clone();
            d.fill = Some(Paint::Solid(c));
            d
        });
    }

    /// A symbol of two shapes (a red square and a blue circle) with one instance.
    fn symbol_with_two_shapes() -> (Ui, u32, LayerId) {
        let mut ui = Ui::new();
        ui.doc = nvp_core::Document::new(600, 400, 72.0);
        ui.history = nvp_core::History::new();
        ui.add_shape("a", vec![nvp_vector::rectangle(100.0, 100.0, 160.0, 140.0)]);
        let a = ui.selected.expect("a");
        colour(&mut ui, a, [255, 0, 0, 255]);
        ui.selected = None;
        ui.add_shape("b", vec![nvp_vector::ellipse(220.0, 120.0, 30.0, 20.0)]);
        let b = ui.selected.expect("b");
        colour(&mut ui, b, [0, 0, 255, 255]);
        ui.select_layers(&[a, b], false);
        ui.create_symbol();
        let sid = ui.symbol_sel.expect("symbol");
        let inst = ui.doc.instances_of(sid)[0];
        (ui, sid, inst)
    }

    fn child(ui: &Ui, inst: LayerId, n: usize) -> LayerId {
        ui.doc.layer(inst).unwrap().children[n]
    }

    #[test]
    fn a_fill_override_shows_on_one_instance_only_and_survives_an_update() {
        let (mut ui, sid, inst) = symbol_with_two_shapes();
        ui.place_symbol(sid);
        let other = ui.doc.instances_of(sid)[1];
        let targets = ui.overridable(sid);
        assert_eq!(targets.len(), 2);
        assert!(targets.iter().all(|t| t.shape));
        let steps = ui.history.len();
        ui.set_instance_override(inst, &targets[0].path, Some(Some([0, 200, 0, 255])), None)
            .unwrap();
        assert_eq!(ui.history.len(), steps + 1, "one undo step");
        assert_eq!(fill_of(&ui, child(&ui, inst, 0)), [0, 200, 0, 255]);
        assert_eq!(fill_of(&ui, child(&ui, other, 0)), [255, 0, 0, 255]);
        // The master changes (the other shape turns yellow); the update brings that to both
        // instances, but the override stays.
        let master = ui.doc.symbol_master(sid).unwrap();
        let mchild = ui.doc.layer(master).unwrap().children[1];
        colour(&mut ui, mchild, [255, 255, 0, 255]);
        let steps = ui.history.len();
        ui.update_symbol(sid);
        assert_eq!(ui.history.len(), steps + 1, "the update stays one step");
        assert_eq!(fill_of(&ui, child(&ui, inst, 0)), [0, 200, 0, 255]);
        assert_eq!(fill_of(&ui, child(&ui, inst, 1)), [255, 255, 0, 255]);
        assert_eq!(fill_of(&ui, child(&ui, other, 0)), [255, 0, 0, 255]);
        // Undo goes back to before the update; redo brings the override back with it.
        ui.undo();
        assert_eq!(fill_of(&ui, child(&ui, inst, 1)), [0, 0, 255, 255]);
        assert_eq!(fill_of(&ui, child(&ui, inst, 0)), [0, 200, 0, 255]);
        ui.redo();
        assert_eq!(fill_of(&ui, child(&ui, inst, 0)), [0, 200, 0, 255]);
        assert_eq!(fill_of(&ui, child(&ui, inst, 1)), [255, 255, 0, 255]);
    }

    #[test]
    fn clearing_an_override_gives_the_masters_fill_back_and_it_undoes() {
        let (mut ui, sid, inst) = symbol_with_two_shapes();
        let path = ui.overridable(sid)[1].path.clone();
        ui.set_instance_override(inst, &path, Some(Some([1, 2, 3, 255])), None)
            .unwrap();
        assert_eq!(fill_of(&ui, child(&ui, inst, 1)), [1, 2, 3, 255]);
        ui.set_instance_override(inst, &path, Some(None), None)
            .unwrap();
        assert_eq!(fill_of(&ui, child(&ui, inst, 1)), [0, 0, 255, 255]);
        assert!(ui.doc.overrides().is_empty());
        ui.undo();
        assert_eq!(fill_of(&ui, child(&ui, inst, 1)), [1, 2, 3, 255]);
        assert_eq!(ui.doc.overrides().len(), 1);
    }

    #[test]
    fn what_cannot_be_overridden_is_refused() {
        let (mut ui, sid, inst) = symbol_with_two_shapes();
        assert!(
            ui.set_instance_override(inst, &[7], Some(Some([0; 4])), None)
                .is_err()
        );
        let master = ui.doc.symbol_master(sid).unwrap();
        assert!(
            ui.set_instance_override(master, &[0], Some(Some([0; 4])), None)
                .is_err()
        );
        assert!(ui.doc.overrides().is_empty());
    }

    #[test]
    fn a_text_override_replaces_the_words_and_survives_an_update() {
        let mut ui = Ui::new();
        ui.doc = nvp_core::Document::new(600, 400, 72.0);
        ui.history = nvp_core::History::new();
        let mut lib = nvp_text::FontLibrary::empty();
        lib.add_font_data(include_bytes!("../../nvp-text/tests/fonts/DejaVuSans.ttf").to_vec());
        ui.set_fonts(lib);
        let data = nvp_core::TextData {
            text: "Hello".into(),
            family: "DejaVu Sans".into(),
            size: 24.0,
            ..nvp_core::TextData::default()
        };
        let frame = nvp_core::FrameData::default();
        let r = nvp_text::render_in(ui.fonts.get().unwrap(), &data, Some(&frame)).unwrap();
        let mut img = TiledImage::new(r.width, r.height);
        img.blit_rgba8(0, 0, r.width, r.height, &r.rgba);
        let mut add = nvp_core::AddTextLayer::new("Hello", None, data, img).frame(frame);
        add.apply(&mut ui.doc).unwrap();
        let tid = add.id().unwrap();
        ui.history.record(Box::new(add));
        ui.select_only(tid);
        ui.create_symbol();
        let sid = ui.symbol_sel.unwrap();
        let inst = ui.doc.instances_of(sid)[0];
        let path = ui.overridable(sid)[0].path.clone();
        assert!(!ui.overridable(sid)[0].shape);
        ui.set_instance_override(inst, &path, None, Some(Some("World wide".into())))
            .unwrap();
        assert_eq!(ui.doc.text(child(&ui, inst, 0)).unwrap().text, "World wide");
        let master_text = ui
            .doc
            .layer(ui.doc.symbol_master(sid).unwrap())
            .unwrap()
            .children[0];
        assert_eq!(ui.doc.text(master_text).unwrap().text, "Hello");
        ui.update_symbol(sid);
        assert_eq!(ui.doc.text(child(&ui, inst, 0)).unwrap().text, "World wide");
        // Cleared: the master's words again.
        ui.set_instance_override(inst, &path, None, Some(None))
            .unwrap();
        assert_eq!(ui.doc.text(child(&ui, inst, 0)).unwrap().text, "Hello");
    }
}
