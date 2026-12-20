//! Plugin menu commands: the document summary a plugin is given, and carrying out the
//! operations it answers with. Every operation is checked and the whole answer is applied as ONE
//! undo step, or not at all.

use std::collections::HashMap;

use nvp_core::{
    AddLayer, BlendMode, Command, DuplicateLayer, GroupLayers, LayerId, LayerKind, RemoveLayer,
    RenameLayer, SetBlendMode, SetLocked, SetOpacity, SetVisible, StrokeRecorder, Transform,
};
use nvp_plugin::{DocSummary, LayerInfo, NewKind, Op, Reply, Target};
use serde_json::{Map, Value, json};

use crate::api::Group;

use crate::app::Ui;

/// What kind of layer to tell a plugin this is.
pub(crate) fn kind_word(ui: &Ui, id: LayerId, kind: LayerKind) -> &'static str {
    match kind {
        LayerKind::Group => "group",
        LayerKind::Adjustment => "adjustment",
        LayerKind::LiveFilter => "filter",
        LayerKind::Embedded => "smart",
        LayerKind::Fill => "fill",
        LayerKind::Pixel => {
            if ui.doc.text(id).is_some() {
                "text"
            } else if ui.doc.vector(id).is_some() {
                "vector"
            } else if ui.doc.table(id).is_some() {
                "table"
            } else if ui.doc.imageframe(id).is_some() {
                "picture"
            } else {
                "pixel"
            }
        }
        _ => "other",
    }
}

impl Ui {
    /// What a plugin command is told about the document.
    pub(crate) fn doc_summary(&mut self) -> DocSummary {
        let selected: Vec<u32> = self.selection().iter().map(|l| l.0).collect();
        let (width, height) = self.doc.canvas_size();
        let layers = self
            .doc
            .walk()
            .into_iter()
            .filter_map(|id| {
                let l = self.doc.layer(id)?;
                Some(LayerInfo {
                    id: id.0,
                    name: l.name.clone(),
                    kind: kind_word(self, id, l.kind).to_string(),
                    visible: l.visible,
                    locked: l.locked,
                    opacity: l.opacity,
                    blend: l.blend.label().to_string(),
                    parent: l.parent.map(|p| p.0),
                    bounds: self
                        .doc
                        .canvas_bounds(id)
                        .map(|b| [b.x0, b.y0, b.x1 - b.x0, b.y1 - b.y0]),
                })
            })
            .collect();
        DocSummary {
            name: self
                .current_path
                .as_deref()
                .and_then(|p| p.file_stem())
                .map_or_else(
                    || "Untitled".to_string(),
                    |s| s.to_string_lossy().into_owned(),
                ),
            width,
            height,
            dpi: self.doc.dpi,
            layers,
            selected,
            selection: self
                .doc
                .selection()
                .and_then(|s| s.bounds())
                .map(|(x0, y0, x1, y1)| [x0, y0, x1 - x0, y1 - y0]),
        }
    }

    /// Carries out a plugin's answer as one undo step. On any problem nothing is changed.
    pub(crate) fn apply_plugin_reply(&mut self, reply: &Reply) -> Result<String, String> {
        let mut done: Vec<Box<dyn Command>> = Vec::new();
        let mut made: HashMap<String, LayerId> = HashMap::new();
        let mut last_new: Option<LayerId> = None;
        let mut chosen: Option<Vec<LayerId>> = None;
        let mut failure: Option<String> = None;
        for (i, op) in reply.ops.iter().enumerate() {
            if let Err(e) =
                self.apply_plugin_op(op, &mut done, &mut made, &mut last_new, &mut chosen)
            {
                failure = Some(format!("operation {}: {e}", i + 1));
                break;
            }
        }
        if let Some(why) = failure {
            for c in done.iter_mut().rev() {
                let _ = c.revert(&mut self.doc);
            }
            return Err(why);
        }
        let changed = !done.is_empty();
        if changed {
            self.history
                .record(Box::new(nvp_core::Batch::applied("Plugin command", done)));
        }
        match chosen {
            Some(ids) => self.select_layers(&ids, false),
            None => {
                if let Some(id) = last_new {
                    self.select_only(id);
                }
            }
        }
        self.forget_document_caches();
        Ok(reply.message.clone().unwrap_or_else(|| {
            if changed {
                "Done".to_string()
            } else {
                "The plugin changed nothing".to_string()
            }
        }))
    }

    fn resolve(&self, t: &Target, made: &HashMap<String, LayerId>) -> Result<LayerId, String> {
        let id = match t {
            Target::Id(n) => LayerId(*n),
            Target::Made(name) => *made
                .get(name)
                .ok_or_else(|| format!("no layer was made with the name \"{name}\" before"))?,
        };
        if self.doc.layer(id).is_some() {
            Ok(id)
        } else {
            Err(format!("there is no layer {}", id.0))
        }
    }

    /// A layer that may be changed (not locked).
    fn resolve_open(&self, t: &Target, made: &HashMap<String, LayerId>) -> Result<LayerId, String> {
        let id = self.resolve(t, made)?;
        if self.doc.layer(id).is_some_and(|l| l.locked) {
            return Err(format!("layer {} is locked", id.0));
        }
        Ok(id)
    }

    fn run(
        &mut self,
        mut c: Box<dyn Command>,
        done: &mut Vec<Box<dyn Command>>,
    ) -> Result<(), String> {
        c.apply(&mut self.doc).map_err(|e| e.to_string())?;
        done.push(c);
        Ok(())
    }

    fn apply_plugin_op(
        &mut self,
        op: &Op,
        done: &mut Vec<Box<dyn Command>>,
        made: &mut HashMap<String, LayerId>,
        last_new: &mut Option<LayerId>,
        chosen: &mut Option<Vec<LayerId>>,
    ) -> Result<(), String> {
        match op {
            Op::AddLayer {
                name,
                kind,
                parent,
                made: label,
            } => {
                let parent = parent.as_ref().map(|p| self.resolve(p, made)).transpose()?;
                let kind = match kind {
                    NewKind::Pixel => LayerKind::Pixel,
                    NewKind::Group => LayerKind::Group,
                };
                let mut add = AddLayer::new(parent, name.clone(), kind);
                add.apply(&mut self.doc).map_err(|e| e.to_string())?;
                let id = add.id().ok_or("the layer was not made")?;
                done.push(Box::new(add));
                if let Some(l) = label {
                    made.insert(l.clone(), id);
                }
                *last_new = Some(id);
            }
            Op::Rename { layer, name } => {
                let id = self.resolve_open(layer, made)?;
                self.run(Box::new(RenameLayer::new(id, name.clone())), done)?;
            }
            Op::SetVisible { layer, visible } => {
                let id = self.resolve_open(layer, made)?;
                self.run(Box::new(SetVisible::new(id, *visible)), done)?;
            }
            Op::SetLocked { layer, locked } => {
                let id = self.resolve(layer, made)?;
                self.run(Box::new(SetLocked::new(id, *locked)), done)?;
            }
            Op::SetOpacity { layer, opacity } => {
                let id = self.resolve_open(layer, made)?;
                self.run(Box::new(SetOpacity::new(id, *opacity)), done)?;
            }
            Op::SetBlend { layer, blend } => {
                let id = self.resolve_open(layer, made)?;
                let mode = BlendMode::ALL
                    .into_iter()
                    .find(|m| m.label().eq_ignore_ascii_case(blend))
                    .ok_or_else(|| format!("unknown blend mode \"{blend}\""))?;
                self.run(Box::new(SetBlendMode::new(id, mode)), done)?;
            }
            Op::Move { layer, dx, dy } => {
                let id = self.resolve_open(layer, made)?;
                let t = self
                    .doc
                    .layer(id)
                    .map(|l| l.transform)
                    .ok_or("no such layer")?;
                let now = t.then(Transform::translate(*dx, *dy));
                let cmd = self
                    .transform_command(id, now)
                    .ok_or("the layer cannot be moved")?;
                self.run(cmd, done)?;
            }
            Op::Delete { layer } => {
                let id = self.resolve_open(layer, made)?;
                self.run(Box::new(RemoveLayer::new(id)), done)?;
            }
            Op::Duplicate { layer, made: label } => {
                let id = self.resolve(layer, made)?;
                let mut dup = DuplicateLayer::new(id);
                dup.apply(&mut self.doc).map_err(|e| e.to_string())?;
                let copy = dup.copy().ok_or("the copy was not made")?;
                done.push(Box::new(dup));
                if let Some(l) = label {
                    made.insert(l.clone(), copy);
                }
                *last_new = Some(copy);
            }
            Op::Group {
                layers,
                name,
                made: label,
            } => {
                let ids = layers
                    .iter()
                    .map(|t| self.resolve_open(t, made))
                    .collect::<Result<Vec<_>, _>>()?;
                let mut group = GroupLayers::new(ids, name.clone());
                group.apply(&mut self.doc).map_err(|e| e.to_string())?;
                let g = group.group().ok_or("the group was not made")?;
                done.push(Box::new(group));
                if let Some(l) = label {
                    made.insert(l.clone(), g);
                }
                *last_new = Some(g);
            }
            Op::FillRect {
                layer,
                x,
                y,
                w,
                h,
                color,
            } => {
                let id = self.resolve_open(layer, made)?;
                let plain = self
                    .doc
                    .layer(id)
                    .is_some_and(|l| l.kind == LayerKind::Pixel)
                    && self.doc.text(id).is_none()
                    && self.doc.vector(id).is_none()
                    && self.doc.table(id).is_none()
                    && self.doc.imageframe(id).is_none();
                if !plain {
                    return Err(format!("layer {} is not a plain pixel layer", id.0));
                }
                if !self.doc.effective_transform(id).is_identity() {
                    return Err(format!("layer {} is moved or scaled: reset it first", id.0));
                }
                let mut rec = StrokeRecorder::new(id);
                if let Some(img) = self.doc.pixels_mut(id) {
                    let (iw, ih) = (img.width() as i64, img.height() as i64);
                    let (x0, y0) = ((*x as i64).clamp(0, iw), (*y as i64).clamp(0, ih));
                    let (x1, y1) = (
                        (*x as i64 + i64::from(*w)).clamp(0, iw),
                        (*y as i64 + i64::from(*h)).clamp(0, ih),
                    );
                    for py in y0..y1 {
                        for px in x0..x1 {
                            let (px, py) = (px as u32, py as u32);
                            rec.touch(img, (px / nvp_core::TILE_SIZE, py / nvp_core::TILE_SIZE));
                            img.set_pixel(px, py, *color);
                        }
                    }
                }
                if let Some(cmd) = self.doc.pixels(id).and_then(|img| rec.finish(img)) {
                    done.push(Box::new(cmd.labelled("Plugin fill")));
                }
            }
            Op::Select { layers } => {
                let ids = layers
                    .iter()
                    .map(|t| self.resolve(t, made))
                    .collect::<Result<Vec<_>, _>>()?;
                *chosen = Some(ids);
            }
        }
        Ok(())
    }

    /// The command groups a plugin may use: those it declared AND the user ticked (looking is
    /// always allowed). Nothing is granted silently.
    pub(crate) fn plugin_groups(&self, manifest: &nvp_plugin::Manifest) -> u32 {
        let ticked = self.settings.plugin_perms.get(&manifest.id);
        let mut groups = Group::Read.bit();
        for g in [Group::Edit, Group::View, Group::Files] {
            let key = g.key().to_string();
            if manifest.permissions.contains(&key) && ticked.is_some_and(|t| t.contains(&key)) {
                groups |= g.bit();
            }
        }
        groups
    }

    /// What a version 2 command asked to read, as parts of its input: `pixels` (the selected
    /// pixel layer, cut to the selection or its content), `selection` (the selection mask
    /// cut to its bounds) and `contents` (`layer_get` of each selected layer). Bounded:
    /// at most `MAX_READ_PIXELS` pixels, `MAX_READ_LAYERS` layers.
    pub(crate) fn plugin_reads(&mut self, reads: &[String]) -> Result<Map<String, Value>, String> {
        let mut m = Map::new();
        let selection = self.doc.selection().and_then(|s| s.bounds());
        if reads.iter().any(|r| r == "pixels") {
            let id = self
                .selected
                .filter(|id| self.doc.pixels(*id).is_some())
                .ok_or("the command reads pixels: select a pixel layer first")?;
            let img = self.doc.pixels(id).ok_or("the layer has no pixels")?;
            let aligned = self.doc.effective_transform(id).is_identity();
            let (w, h) = (img.width(), img.height());
            let rect = match (selection, aligned) {
                (Some((x0, y0, x1, y1)), true) => {
                    Some((x0.min(w), y0.min(h), x1.min(w), y1.min(h)))
                }
                _ => img.content_bounds(),
            };
            let value = match rect {
                Some((x0, y0, x1, y1)) if x1 > x0 && y1 > y0 => {
                    let (rw, rh) = (x1 - x0, y1 - y0);
                    if u64::from(rw) * u64::from(rh) > MAX_READ_PIXELS {
                        return Err(format!(
                            "the command reads pixels, but the part is {rw} x {rh} (more than {} million pixels): select a smaller part",
                            MAX_READ_PIXELS / 1_000_000
                        ));
                    }
                    let mut data = Vec::with_capacity((rw * rh * 4) as usize);
                    for y in y0..y1 {
                        for x in x0..x1 {
                            data.extend_from_slice(&img.pixel(x, y));
                        }
                    }
                    json!({"layer": id.0, "x": x0, "y": y0, "width": rw, "height": rh,
                           "aligned": aligned, "rgba": nvp_core::base64::encode(&data)})
                }
                _ => json!({"layer": id.0, "x": 0, "y": 0, "width": 0, "height": 0,
                            "aligned": aligned, "rgba": ""}),
            };
            m.insert("pixels".into(), value);
        }
        if reads.iter().any(|r| r == "selection") {
            let value = match (self.doc.selection(), selection) {
                (Some(mask), Some((x0, y0, x1, y1))) => {
                    let (rw, rh) = (x1 - x0, y1 - y0);
                    if u64::from(rw) * u64::from(rh) > MAX_READ_PIXELS * 4 {
                        return Err("the selection is too big for a plugin to read".into());
                    }
                    let mut data = Vec::with_capacity((rw * rh) as usize);
                    for y in y0..y1 {
                        for x in x0..x1 {
                            data.push(mask.get(x, y));
                        }
                    }
                    json!({"x": x0, "y": y0, "width": rw, "height": rh,
                           "mask": nvp_core::base64::encode(&data)})
                }
                _ => Value::Null,
            };
            m.insert("selection".into(), value);
        }
        if reads.iter().any(|r| r == "contents") {
            let ids: Vec<u32> = self
                .selection()
                .iter()
                .take(MAX_READ_LAYERS)
                .map(|l| l.0)
                .collect();
            let mut list = Vec::new();
            for id in ids {
                let out = self
                    .api_dispatch_as("layer_get", json!({"layer": id}), 0, "plugin")
                    .map_err(|e| e.0)?;
                list.push(out.value);
            }
            m.insert("contents".into(), Value::Array(list));
        }
        Ok(m)
    }

    /// Carries out a plugin's answer: its operations, then its registry calls (version 2),
    /// all as ONE undo step under `groups`. On any problem everything is taken back.
    pub(crate) fn apply_plugin_answer(
        &mut self,
        reply: &Reply,
        abi: i32,
        groups: u32,
    ) -> Result<String, String> {
        if !reply.calls.is_empty() && abi < 2 {
            return Err("calls need a plugin of interface version 2".into());
        }
        if reply.calls.is_empty() {
            return self.apply_plugin_reply(reply);
        }
        if self.api.tx.is_some() {
            return Err("an agent's transaction is open; try again when it has finished".into());
        }
        let before = self.history.len();
        let picked = (self.selected, self.extra_selected.clone(), self.extra_for);
        let message = self.apply_plugin_reply(reply)?;
        self.api_begin_tx("Plugin command").map_err(|e| e.0)?;
        for (i, call) in reply.calls.iter().enumerate() {
            if let Err(e) = self.api_dispatch_as(&call.name, call.args.clone(), groups, "plugin") {
                self.api_abort_tx("the plugin's call failed");
                let made = self.history.len().saturating_sub(before);
                for mut c in self.history.take_last(made).into_iter().rev() {
                    let _ = c.revert(&mut self.doc);
                }
                // The layers the operations made (and selected) are gone again.
                (self.selected, self.extra_selected, self.extra_for) = picked;
                self.forget_document_caches();
                return Err(format!("call {} ({}): {}", i + 1, call.name, e.0));
            }
        }
        if let Some(tx) = self.api.tx.take()
            && !tx.cmds.is_empty()
        {
            self.history.record(Box::new(nvp_core::Batch::applied(
                "Plugin command",
                tx.cmds,
            )));
        }
        self.fold_steps(before, "Plugin command");
        self.forget_document_caches();
        Ok(if reply.message.is_some() {
            message
        } else {
            format!("Done ({} call(s))", reply.calls.len())
        })
    }
}

/// The most pixels a plugin command may read.
pub const MAX_READ_PIXELS: u64 = 4_000_000;
/// The most layers whose contents a plugin command may read.
pub const MAX_READ_LAYERS: usize = 50;

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(json: &str) -> Reply {
        nvp_plugin::parse_reply(json.as_bytes()).unwrap()
    }

    fn named(ui: &Ui, name: &str) -> LayerId {
        ui.doc
            .walk()
            .into_iter()
            .find(|&i| ui.doc.layer(i).is_some_and(|l| l.name == name))
            .unwrap_or_else(|| panic!("no layer {name}"))
    }

    #[test]
    fn a_fill_layer_is_called_a_fill_layer_not_other() {
        let mut ui = Ui::demo();
        let before = ui.doc_summary().layers.len();
        ui.new_fill_layer(
            "Grey",
            nvp_core::FillData::Solid {
                color: [0.5, 0.5, 0.5],
                alpha: 1.0,
            },
        );
        let s = ui.doc_summary();
        assert_eq!(s.layers.len(), before + 1);
        assert!(s.layers.iter().any(|l| l.kind == "fill"));
        assert!(s.layers.iter().all(|l| l.kind != "other"));
    }

    #[test]
    fn the_document_summary_lists_the_layers_bottom_first_with_their_kinds() {
        let mut ui = Ui::demo();
        let s = ui.doc_summary();
        assert_eq!(s.layers.len(), ui.doc.walk().len());
        assert_eq!(s.layers[0].name, "Background");
        assert!(s.layers.iter().any(|l| l.kind == "group"));
        assert!(s.layers.iter().any(|l| l.kind == "adjustment"));
        assert_eq!((s.width, s.height), ui.doc.canvas_size());
        let ink = named(&ui, "Ink");
        ui.select_only(ink);
        assert_eq!(ui.doc_summary().selected, vec![ink.0]);
    }

    #[test]
    fn an_answer_is_applied_whole_as_one_undo_step_and_undoes_in_one() {
        let mut ui = Ui::demo();
        let ink = named(&ui, "Ink");
        let before = ui.doc.walk().len();
        let json = format!(
            r#"{{"message": "Tidied", "ops": [
              {{"op": "add_layer", "name": "Swatch", "as": "s"}},
              {{"op": "fill_rect", "layer": "s", "x": 5, "y": 6, "w": 10, "h": 10, "color": [255, 0, 0, 255]}},
              {{"op": "rename", "layer": {0}, "name": "Ink (checked)"}},
              {{"op": "set_opacity", "layer": {0}, "opacity": 0.5}},
              {{"op": "set_blend", "layer": {0}, "blend": "multiply"}},
              {{"op": "move", "layer": {0}, "dx": 30, "dy": -10}},
              {{"op": "group", "layers": ["s", {0}], "name": "Both", "as": "g"}},
              {{"op": "select", "layers": ["g"]}}]}}"#,
            ink.0
        );
        let old_transform = ui.doc.layer(ink).unwrap().transform;
        assert_eq!(ui.apply_plugin_reply(&reply(&json)).unwrap(), "Tidied");
        let swatch = named(&ui, "Swatch");
        assert_eq!(ui.doc.pixels(swatch).unwrap().pixel(7, 8), [255, 0, 0, 255]);
        assert_eq!(ui.doc.pixels(swatch).unwrap().pixel(0, 0)[3], 0);
        let l = ui.doc.layer(ink).unwrap();
        assert_eq!(
            (l.name.as_str(), l.opacity, l.blend),
            ("Ink (checked)", 0.5, BlendMode::Multiply)
        );
        assert_ne!(l.transform, old_transform);
        let both = named(&ui, "Both");
        assert_eq!(ui.doc.layer(swatch).unwrap().parent, Some(both));
        assert_eq!(ui.selected, Some(both));
        assert_eq!(ui.doc.walk().len(), before + 2);
        ui.undo();
        assert_eq!(ui.doc.walk().len(), before, "the whole answer is one step");
        let l = ui.doc.layer(ink).unwrap();
        assert_eq!((l.name.as_str(), l.opacity), ("Ink", 1.0));
        assert_eq!(l.transform, old_transform);
        ui.redo();
        assert_eq!(ui.doc.walk().len(), before + 2);
    }

    #[test]
    fn an_answer_with_one_bad_operation_changes_nothing() {
        let mut ui = Ui::demo();
        let ink = named(&ui, "Ink");
        let walk = ui.doc.walk();
        let revision_free =
            |ui: &Ui| ui.doc.walk() == walk && ui.doc.layer(ink).unwrap().name == "Ink";
        // A layer that does not exist, a handle never made, a locked layer, a text-less fill.
        for (bad, why) in [
            (
                format!(
                    r#"{{"ops": [{{"op": "rename", "layer": {0}, "name": "X"}}, {{"op": "delete", "layer": 99999}}]}}"#,
                    ink.0
                ),
                "missing layer",
            ),
            (
                format!(
                    r#"{{"ops": [{{"op": "rename", "layer": {0}, "name": "X"}}, {{"op": "delete", "layer": "never"}}]}}"#,
                    ink.0
                ),
                "unknown handle",
            ),
            (
                format!(
                    r#"{{"ops": [{{"op": "rename", "layer": {0}, "name": "X"}}, {{"op": "set_blend", "layer": {0}, "blend": "nope"}}]}}"#,
                    ink.0
                ),
                "blend",
            ),
        ] {
            assert!(ui.apply_plugin_reply(&reply(&bad)).is_err(), "{why}");
            assert!(revision_free(&ui), "{why}: the document was left changed");
        }
        // A locked layer cannot be changed by a plugin, but it can be unlocked in the same answer
        // only by an explicit operation.
        ui.doc.layer_mut(ink).unwrap().locked = true;
        let locked = format!(
            r#"{{"ops": [{{"op": "rename", "layer": {0}, "name": "X"}}]}}"#,
            ink.0
        );
        let e = ui.apply_plugin_reply(&reply(&locked)).unwrap_err();
        assert!(e.contains("locked"), "{e}");
        let unlock = format!(
            r#"{{"ops": [{{"op": "set_locked", "layer": {0}, "locked": false}}, {{"op": "rename", "layer": {0}, "name": "X"}}]}}"#,
            ink.0
        );
        assert!(ui.apply_plugin_reply(&reply(&unlock)).is_ok());
        // Painting only works on a plain pixel layer.
        let fill = r#"{"ops": [{"op": "add_layer", "name": "G", "kind": "group", "as": "g"},
            {"op": "fill_rect", "layer": "g", "x": 0, "y": 0, "w": 5, "h": 5, "color": [0,0,0,255]}]}"#;
        assert!(ui.apply_plugin_reply(&reply(fill)).is_err());
        assert!(
            ui.doc
                .walk()
                .iter()
                .all(|&i| ui.doc.layer(i).unwrap().name != "G")
        );
    }
}
