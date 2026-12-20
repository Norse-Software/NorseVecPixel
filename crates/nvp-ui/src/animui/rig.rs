//! Character rigs in the Effects persona (model in `nvp_core::rig`): puppet pins, bones,
//! inverse kinematics, and the modifiers of tracks (`nvp_core::anim::modifier`).
//!
//! The Pin tool puts pins on the selected layer (a click; the mesh is made with the first pin)
//! and drags them (live, one undo step on release; an animated pin gets a key, like any edit);
//! Alt+click takes a pin away. The Bone tool draws a bone by dragging from its joint to its tip;
//! a bone drawn while a bone is selected becomes its child. Every change is one undo step.

use egui::{Color32, Pos2, Response, Stroke};
use nvp_core::anim::{AnimData, ModKind, Modifier, Prop, Value, prop};
use nvp_core::rig::{Bone, Ik, Puppet, PuppetPin, Skin, auto_weights};
use nvp_core::{Batch, Command, LayerId, LayerKind, SetBone, SetPuppet, Transform};

use crate::app::Ui;
use crate::canvas::Xf;
use crate::persona::Tool;
use crate::theme;

/// Mesh cell of a new puppet (pixels).
pub const DEFAULT_CELL: u32 = 16;
/// Grab reach of a pin or bone end, screen points.
const GRAB: f32 = 9.0;

/// A pin being dragged: the layer, the pin, and the puppet as it was.
#[derive(Clone, Debug)]
pub struct PinDrag {
    layer: LayerId,
    pin: u16,
    before: std::sync::Arc<Puppet>,
    moved: bool,
}

/// The rig tools' state of one document.
#[derive(Clone, Debug, Default)]
pub struct RigState {
    pub pin_drag: Option<PinDrag>,
    /// A bone being drawn: its joint on the canvas and where the pointer is.
    pub bone_draw: Option<([f32; 2], [f32; 2])>,
    /// The pin picked last (its settings show in the Inspector).
    pub pin: Option<(LayerId, u16)>,
    /// Mesh cell for new puppets (0 = the default).
    pub cell: u32,
}

fn err(e: nvp_core::DocError) -> String {
    e.to_string()
}

impl Ui {
    /// The layer's puppet made new over what it shows (cells of `cell` pixels, 0 = default).
    pub fn puppet_make(&self, id: LayerId, cell: u32) -> Result<Puppet, String> {
        let layer = self.doc.layer(id).ok_or("there is no such layer")?;
        if layer.kind != LayerKind::Pixel {
            return Err("puppet pins go on a pixel, shape or text layer".into());
        }
        let img = self.doc.pixels(id).ok_or("the layer has no pixels")?;
        let (x0, y0, x1, y1) = img
            .content_bounds()
            .ok_or("the layer is empty: there is nothing to pin")?;
        let src = [x0 as i32, y0 as i32, (x1 - x0) as i32, (y1 - y0) as i32];
        let (w, h) = (img.width() as i32, img.height() as i32);
        let cell = if cell == 0 { DEFAULT_CELL } else { cell };
        let mut p = Puppet::build(src, cell, |x, y| {
            if x < 0 || y < 0 || x >= w || y >= h {
                0
            } else {
                img.pixel(x as u32, y as u32)[3]
            }
        })
        .ok_or("nothing of the layer shows: there is nothing to pin")?;
        p.bind_layer = self.doc.effective_transform(id);
        Ok(p)
    }

    /// Gives a layer puppet pins (an empty puppet; one undo step).
    pub fn puppet_add(&mut self, id: LayerId, cell: u32) -> Result<(), String> {
        let p = self.puppet_make(id, cell)?;
        self.run_rig(Box::new(SetPuppet::new(id, Some(p), "Add puppet pins")))
    }

    /// Takes the puppet off a layer: the picture is shown as it was (one undo step). The pins'
    /// tracks go with it.
    pub fn puppet_remove(&mut self, id: LayerId) -> Result<(), String> {
        if self.doc.puppet(id).is_none() {
            return Err("the layer has no puppet pins".into());
        }
        let mut steps: Vec<Box<dyn Command>> = Vec::new();
        let mut data = (*self.doc.anim_arc()).clone();
        let pins: Vec<u16> = self
            .doc
            .puppet(id)
            .map(|p| p.pins.iter().map(|q| q.id).collect())
            .unwrap_or_default();
        let mut had = false;
        for pin in pins {
            had |= data.remove_track(id, Prop::PinPos(pin)).is_some();
        }
        if had {
            steps.push(Box::new(nvp_core::anim::SetAnim::new(
                "Remove pin tracks",
                data,
            )));
        }
        steps.push(Box::new(SetPuppet::new(id, None, "Remove puppet pins")));
        self.run_rig(Box::new(Batch::new("Remove puppet pins", steps)))
    }

    /// Makes the bent picture the layer's pixels and takes the puppet off (one undo step).
    pub fn puppet_apply(&mut self, id: LayerId) -> Result<(), String> {
        if self.doc.puppet(id).is_none() {
            return Err("the layer has no puppet pins".into());
        }
        let warp = self
            .doc
            .warp(id)
            .cloned()
            .ok_or("the puppet is not shown")?;
        let img = self.doc.pixels(id).ok_or("the layer has no pixels")?;
        let mask = self
            .doc
            .mask(id)
            .filter(|_| self.doc.layer(id).is_some_and(|l| l.mask_enabled));
        let linear = !self.doc.blend_space().is_encoded();
        let shown = nvp_raster::puppet::render_triangles(img, mask, &warp, linear)
            .ok_or("the bent picture is too large to apply")?;
        let mut bake = nvp_core::BakeWarp::new(id, shown.image, shown.offset);
        if mask.is_some() {
            bake = bake.with_mask_folded();
        }
        let mut data = (*self.doc.anim_arc()).clone();
        if let Some(p) = self.doc.puppet(id) {
            for q in &p.pins {
                data.remove_track(id, Prop::PinPos(q.id));
            }
        }
        let steps: Vec<Box<dyn Command>> = vec![
            Box::new(nvp_core::anim::SetAnim::new("Remove pin tracks", data)),
            Box::new(bake),
            Box::new(SetPuppet::new(id, None, "Apply puppet")),
        ];
        self.run_rig(Box::new(Batch::new("Apply puppet", steps)))
    }

    /// Changes a layer's puppet with `f` (one undo step labelled `label`).
    pub fn puppet_edit(
        &mut self,
        id: LayerId,
        label: &str,
        f: impl FnOnce(&mut Puppet) -> Result<(), String>,
    ) -> Result<(), String> {
        let mut p = self
            .doc
            .puppet(id)
            .cloned()
            .ok_or("the layer has no puppet pins")?;
        f(&mut p)?;
        if Some(&p) == self.doc.puppet(id) {
            return Ok(());
        }
        self.run_rig(Box::new(SetPuppet::new(id, Some(p), label)))
    }

    /// Adds a pin at layer point `at` (the mesh is made first when the layer has none). Returns
    /// the pin's id. One undo step.
    pub fn puppet_pin_add(&mut self, id: LayerId, at: [f32; 2]) -> Result<u16, String> {
        let fresh = self.doc.puppet(id).is_none();
        let mut p = match self.doc.puppet(id) {
            Some(p) => p.clone(),
            None => self.puppet_make(id, self.anim.rig.cell)?,
        };
        if !p.covers(at) {
            return Err("pins go on the picture (the mesh does not reach there)".into());
        }
        let pin = p
            .next_pin_id()
            .ok_or("the puppet has as many pins as it can")?;
        p.pins.push(PuppetPin::new(pin, at));
        let label = if fresh { "Add puppet pins" } else { "Add pin" };
        self.run_rig(Box::new(SetPuppet::new(id, Some(p), label)))?;
        self.anim.rig.pin = Some((id, pin));
        Ok(pin)
    }

    /// Pulls a pin to layer point `to`: an animated pin gets a key at the playhead.
    pub fn puppet_pin_move(&mut self, id: LayerId, pin: u16, to: [f32; 2]) -> Result<(), String> {
        let p = self.doc.puppet(id).ok_or("the layer has no puppet pins")?;
        let q = p.pin(pin).ok_or("there is no such pin")?;
        if q.bone.is_some() {
            return Err("the pin follows a bone; unbind it to move it".into());
        }
        self.anim_set_value(
            id,
            Prop::PinPos(pin),
            [to[0] as f64, to[1] as f64, 0.0, 0.0],
        );
        Ok(())
    }

    /// Takes a pin away (and its track). One undo step.
    pub fn puppet_pin_delete(&mut self, id: LayerId, pin: u16) -> Result<(), String> {
        let mut p = self
            .doc
            .puppet(id)
            .cloned()
            .ok_or("the layer has no puppet pins")?;
        let before = p.pins.len();
        p.pins.retain(|q| q.id != pin);
        if p.pins.len() == before {
            return Err("there is no such pin".into());
        }
        let mut steps: Vec<Box<dyn Command>> = Vec::new();
        let mut data = (*self.doc.anim_arc()).clone();
        if data.remove_track(id, Prop::PinPos(pin)).is_some() {
            steps.push(Box::new(nvp_core::anim::SetAnim::new(
                "Remove pin track",
                data,
            )));
        }
        steps.push(Box::new(SetPuppet::new(id, Some(p), "Remove pin")));
        if self.anim.rig.pin == Some((id, pin)) {
            self.anim.rig.pin = None;
        }
        self.run_rig(Box::new(Batch::new("Remove pin", steps)))
    }

    /// Makes pin `pin` follow bone `bone` (`None`: free again, staying where it is now).
    pub fn puppet_pin_bind(
        &mut self,
        id: LayerId,
        pin: u16,
        bone: Option<LayerId>,
    ) -> Result<(), String> {
        if let Some(b) = bone
            && self.doc.bone(b).is_none()
        {
            return Err("that layer is not a bone".into());
        }
        let here = self
            .doc
            .puppet(id)
            .and_then(|p| p.pins.iter().position(|q| q.id == pin))
            .and_then(|i| self.doc.pin_targets(id).get(i).copied());
        let bind = bone.map(|b| (b, self.doc.effective_transform(b)));
        let layer_now = self.doc.effective_transform(id);
        self.puppet_edit(id, "Bind pin", |p| {
            if bind.is_some() {
                p.bind_layer = layer_now;
            }
            let q = p.pin_mut(pin).ok_or("there is no such pin")?;
            if bind.is_none()
                && let Some(h) = here
            {
                q.pos = h;
            }
            q.bone = bind;
            Ok(())
        })
    }

    /// Skins the layer's mesh to `bones` with weights from the distance to each bone (`None`
    /// or empty takes the skin off). One undo step.
    pub fn puppet_skin(&mut self, id: LayerId, bones: &[LayerId]) -> Result<(), String> {
        if bones.len() > nvp_core::rig::MAX_SKIN_BONES {
            return Err(format!(
                "a skin follows at most {} bones",
                nvp_core::rig::MAX_SKIN_BONES
            ));
        }
        if let Some(b) = bones.iter().find(|&&b| self.doc.bone(b).is_none()) {
            return Err(format!("layer {} is not a bone", b.0));
        }
        let ends: Vec<([f32; 2], [f32; 2])> = bones
            .iter()
            .map(|&b| {
                let l = self.doc.bone(b).map_or(0.0, |x| x.length);
                let e = self.doc.effective_transform(b);
                let (h, t) = (e.apply((0.0, 0.0)), e.apply((l, 0.0)));
                ([h.0, h.1], [t.0, t.1])
            })
            .collect();
        let binds: Vec<Transform> = bones
            .iter()
            .map(|&b| self.doc.effective_transform(b))
            .collect();
        let layer_now = self.doc.effective_transform(id);
        self.puppet_edit(id, "Skin to bones", |p| {
            if bones.is_empty() {
                p.skin = None;
                return Ok(());
            }
            p.bind_layer = layer_now;
            let weights = p
                .rest
                .iter()
                .map(|&r| {
                    let w = layer_now.apply((r[0], r[1]));
                    auto_weights([w.0, w.1], &ends)
                })
                .collect();
            p.skin = Some(Skin {
                bones: bones.to_vec(),
                bind: binds,
                weights,
            });
            Ok(())
        })
    }

    /// Adds a bone from canvas point `head` to `tip` inside `parent` (a bone or group; `None`
    /// = the top). Selects it; one undo step.
    pub fn bone_add(
        &mut self,
        parent: Option<LayerId>,
        head: [f32; 2],
        tip: [f32; 2],
    ) -> Result<LayerId, String> {
        if !self.has_document {
            return Err("create or open a document first".into());
        }
        if let Some(p) = parent
            && self.doc.layer(p).is_none_or(|l| l.kind != LayerKind::Group)
        {
            return Err("a bone goes inside a bone, a group or at the top".into());
        }
        let world = parent.map_or(Transform::IDENTITY, |p| self.doc.effective_transform(p));
        let inv = world.inverse().ok_or("the parent is flattened")?;
        let (h, t) = (inv.apply((head[0], head[1])), inv.apply((tip[0], tip[1])));
        let len = (t.0 - h.0).hypot(t.1 - h.1);
        if !(len.is_finite() && len >= 1.0) {
            return Err("a bone must be at least one pixel long".into());
        }
        let angle = (t.1 - h.1).atan2(t.0 - h.0).to_degrees();
        let n = self
            .doc
            .layer_slots()
            .iter()
            .flatten()
            .filter(|l| l.bone.is_some())
            .count()
            + 1;
        let mut add = nvp_core::AddLayer::new(parent, format!("Bone {n}"), LayerKind::Group);
        add.apply(&mut self.doc).map_err(err)?;
        let id = add.id().ok_or("the bone could not be made")?;
        let place = Transform::rotate_about(angle, (0.0, 0.0)).then(Transform::translate(h.0, h.1));
        let mut moved = nvp_core::SetTransform::new(id, place);
        let mut set = SetBone::new(id, Some(Bone::new(len)));
        let ok = moved
            .apply(&mut self.doc)
            .and_then(|_| set.apply(&mut self.doc));
        if let Err(e) = ok {
            let _ = add.revert(&mut self.doc);
            return Err(err(e));
        }
        let steps: Vec<Box<dyn Command>> = vec![Box::new(add), Box::new(moved), Box::new(set)];
        self.history
            .record(Box::new(Batch::applied("Add bone", steps)));
        self.select_only(id);
        self.anim_settle_edits();
        Ok(id)
    }

    /// Changes a bone with `f` (one undo step).
    pub fn bone_edit(&mut self, id: LayerId, f: impl FnOnce(&mut Bone)) -> Result<(), String> {
        let mut b = self
            .doc
            .bone(id)
            .cloned()
            .ok_or("that layer is not a bone")?;
        f(&mut b);
        let b = b.cleaned();
        if Some(&b) == self.doc.bone(id) {
            return Ok(());
        }
        self.run_rig(Box::new(SetBone::new(id, Some(b))))
    }

    /// Turns two-bone inverse kinematics on (`target` on the canvas) or off for bone `id`,
    /// whose parent must be a bone.
    pub fn ik_set(
        &mut self,
        id: LayerId,
        target: Option<[f32; 2]>,
        bend: Option<bool>,
        enabled: bool,
    ) -> Result<(), String> {
        let parent = self.doc.layer(id).and_then(|l| l.parent);
        if enabled && parent.and_then(|p| self.doc.bone(p)).is_none() {
            return Err("inverse kinematics needs a bone inside another bone".into());
        }
        let tip = self.bone_tip(id);
        self.bone_edit(id, |b| {
            if !enabled {
                b.ik = None;
                return;
            }
            let mut ik = b.ik.unwrap_or(Ik {
                target: tip.unwrap_or([0.0; 2]),
                bend: true,
                enabled: true,
            });
            if let Some(t) = target {
                ik.target = t;
            }
            if let Some(v) = bend {
                ik.bend = v;
            }
            ik.enabled = true;
            b.ik = Some(ik);
        })
    }

    /// The tip of a bone on the canvas.
    pub fn bone_tip(&self, id: LayerId) -> Option<[f32; 2]> {
        let l = self.doc.bone(id)?.length;
        let p = self.doc.effective_transform(id).apply((l, 0.0));
        Some([p.0, p.1])
    }

    /// Runs a rig command as one undo step and lets the animation key what changed.
    fn run_rig(&mut self, cmd: Box<dyn Command>) -> Result<(), String> {
        if !self.has_document {
            return Err("create or open a document first".into());
        }
        self.liquify_commit();
        self.history.execute(cmd, &mut self.doc).map_err(err)?;
        self.anim_settle_edits();
        Ok(())
    }

    /// The command that sets a rig property (`PinPos`, `IkTarget`, `BoneLength`) to `v`.
    pub(crate) fn rig_value_command(
        &self,
        id: LayerId,
        p: Prop,
        v: Value,
    ) -> Option<Box<dyn Command>> {
        let v = p.clamp(v);
        match p {
            Prop::PinPos(pin) => {
                let mut pp = self.doc.puppet(id)?.clone();
                pp.pin_mut(pin)?.pos = [v[0] as f32, v[1] as f32];
                Some(Box::new(SetPuppet::new(id, Some(pp), "Move pin")))
            }
            Prop::IkTarget | Prop::BoneLength => {
                let mut b = self.doc.bone(id)?.clone();
                if p == Prop::BoneLength {
                    b.length = v[0] as f32;
                } else {
                    b.ik.as_mut()?.target = [v[0] as f32, v[1] as f32];
                }
                Some(Box::new(SetBone::new(id, Some(b))))
            }
            _ => None,
        }
    }

    /// Resolves rigs of a still document after an edit (a pose does it when animated).
    pub fn rig_tick(&mut self) {
        if self.has_document && self.doc.has_rigs() {
            self.doc.resolve_rigs();
        }
    }

    // --- Modifiers --------------------------------------------------------------------------

    /// Adds a modifier of `kind` to the track of `p` on `layer` (a property without a track
    /// gets one with its value now as a key). Returns its place in the list. One undo step.
    pub fn modifier_add(
        &mut self,
        layer: LayerId,
        p: Prop,
        kind: ModKind,
    ) -> Result<usize, String> {
        if !prop::applies(&self.doc, layer, p) {
            return Err(format!("{} cannot be animated on this layer", p.label()));
        }
        let now = self
            .anim_value(layer, p)
            .ok_or("the property has no value")?;
        let mut data = self.anim_editable(layer, p);
        let t = self.anim_local(layer);
        let tr = data
            .track_mut(layer, p)
            .ok_or("the document has as many tracks as it can")?;
        if tr.keys.is_empty() {
            tr.put(nvp_core::anim::Key::new(t, now), false);
        }
        if tr.modifiers.len() >= nvp_core::anim::MAX_MODIFIERS {
            return Err("the track has as many modifiers as it can".into());
        }
        tr.modifiers.push(Modifier::of(kind));
        let at = tr.modifiers.len() - 1;
        self.anim_commit(&format!("Add {} to {}", kind.label(), p.label()), data);
        Ok(at)
    }

    /// Changes modifier `index` of the track of `p` with `f` (one undo step).
    pub fn modifier_edit(
        &mut self,
        layer: LayerId,
        p: Prop,
        index: usize,
        f: impl FnOnce(&mut Modifier),
    ) -> Result<(), String> {
        let mut data: AnimData = (*self.doc.anim_arc()).clone();
        let tr = match data.track(layer, p) {
            Some(_) => data.track_mut(layer, p),
            None => None,
        }
        .ok_or("the property is not animated")?;
        let m = tr
            .modifiers
            .get_mut(index)
            .ok_or("there is no such modifier")?;
        f(m);
        // Cleaned like a file would be (ranges, the cost budget).
        let cleaned = tr.clone().cleaned();
        *tr = cleaned;
        self.anim_commit(&format!("Change modifier of {}", p.label()), data);
        Ok(())
    }

    /// Takes modifier `index` off the track of `p` (one undo step).
    pub fn modifier_remove(&mut self, layer: LayerId, p: Prop, index: usize) -> Result<(), String> {
        let mut data: AnimData = (*self.doc.anim_arc()).clone();
        let tr = match data.track(layer, p) {
            Some(_) => data.track_mut(layer, p),
            None => None,
        }
        .ok_or("the property is not animated")?;
        if index >= tr.modifiers.len() {
            return Err("there is no such modifier".into());
        }
        tr.modifiers.remove(index);
        self.anim_commit(&format!("Remove modifier of {}", p.label()), data);
        Ok(())
    }
}

/// Where the pins of puppet layer `id` show on the screen, with their ids.
fn pin_points(app: &Ui, id: LayerId, xf: Xf) -> Vec<(u16, Pos2, bool)> {
    let Some(p) = app.doc.puppet(id) else {
        return Vec::new();
    };
    let eff = app.doc.effective_transform(id);
    let targets = app.doc.pin_targets(id);
    p.pins
        .iter()
        .zip(targets)
        .map(|(q, t)| {
            (
                q.id,
                xf.to_screen_pos(eff.apply((t[0], t[1]))),
                q.bone.is_some(),
            )
        })
        .collect()
}

/// Mouse handling of the Pin tool.
pub fn pin_input(response: &Response, ui: &egui::Ui, app: &mut Ui, xf: Xf) {
    let pointer = ui.input(|i| i.pointer.interact_pos());
    let down = ui.input(|i| i.pointer.primary_down());
    if let Some(drag) = app.anim.rig.pin_drag.clone() {
        if down {
            if let Some(pos) = pointer {
                let eff = app.doc.effective_transform(drag.layer);
                if let Some(inv) = eff.inverse() {
                    let c = xf.to_doc(pos);
                    let l = inv.apply(c);
                    let v = [l.0 as f64, l.1 as f64, 0.0, 0.0];
                    // Live: written straight into the document, no undo step yet.
                    if prop::write(&mut app.doc, drag.layer, Prop::PinPos(drag.pin), v) {
                        app.doc.resolve_rigs();
                        if let Some(d) = app.anim.rig.pin_drag.as_mut() {
                            d.moved = true;
                        }
                    }
                }
            }
            return;
        }
        // Released: the old puppet back, then the change as one edit (keyed when animated).
        app.anim.rig.pin_drag = None;
        if drag.moved {
            let to = app
                .doc
                .puppet(drag.layer)
                .and_then(|p| p.pin(drag.pin))
                .map(|q| q.pos);
            let _ = app.doc.set_puppet(drag.layer, Some((*drag.before).clone()));
            if let Some(to) = to
                && let Err(e) = app.puppet_pin_move(drag.layer, drag.pin, to)
            {
                app.message = Some(e);
            }
        }
        return;
    }
    if !(response.hovered() && ui.input(|i| i.pointer.primary_pressed())) {
        return;
    }
    let Some(pos) = pointer else { return };
    let Some(id) = app.selected else {
        app.message = Some("Select a layer to pin".into());
        return;
    };
    let alt = ui.input(|i| i.modifiers.alt);
    let near = pin_points(app, id, xf)
        .into_iter()
        .map(|(pin, p, bound)| (pin, p.distance(pos), bound))
        .filter(|(_, d, _)| *d <= GRAB)
        .min_by(|a, b| a.1.total_cmp(&b.1));
    if let Some((pin, _, bound)) = near {
        app.anim.rig.pin = Some((id, pin));
        if alt {
            if let Err(e) = app.puppet_pin_delete(id, pin) {
                app.message = Some(e);
            }
            return;
        }
        if bound {
            app.message =
                Some("This pin follows a bone; unbind it in the Inspector to drag it".into());
            return;
        }
        if let Some(before) = app.doc.layer(id).and_then(|l| l.puppet.clone()) {
            app.anim.rig.pin_drag = Some(PinDrag {
                layer: id,
                pin,
                before,
                moved: false,
            });
        }
        return;
    }
    if alt {
        return;
    }
    let Some(inv) = app.doc.effective_transform(id).inverse() else {
        return;
    };
    let l = inv.apply(xf.to_doc(pos));
    if let Err(e) = app.puppet_pin_add(id, [l.0, l.1]) {
        app.message = Some(e);
    }
}

/// Mouse handling of the Bone tool: drag from the joint to the tip.
pub fn bone_input(response: &Response, ui: &egui::Ui, app: &mut Ui, xf: Xf) {
    let pointer = ui.input(|i| i.pointer.interact_pos());
    if let Some((head, _)) = app.anim.rig.bone_draw {
        if ui.input(|i| i.pointer.primary_down()) {
            if let Some(p) = pointer {
                let c = xf.to_doc(p);
                app.anim.rig.bone_draw = Some((head, [c.0, c.1]));
            }
            return;
        }
        let (_, tip) = app.anim.rig.bone_draw.take().unwrap_or((head, head));
        let parent = app.selected.filter(|&s| app.doc.bone(s).is_some());
        if (tip[0] - head[0]).hypot(tip[1] - head[1]) * xf.zoom < 4.0 {
            return;
        }
        if let Err(e) = app.bone_add(parent, head, tip) {
            app.message = Some(e);
        }
        return;
    }
    if response.hovered()
        && ui.input(|i| i.pointer.primary_pressed())
        && let Some(p) = pointer
    {
        // A press on a bone's joint selects it (the next bone becomes its child).
        let hit = app
            .doc
            .layer_slots()
            .iter()
            .flatten()
            .filter(|l| l.bone.is_some())
            .map(|l| l.id)
            .find(|&b| {
                let h = app.doc.effective_transform(b).apply((0.0, 0.0));
                let tip = app.bone_tip(b).unwrap_or([h.0, h.1]);
                xf.to_screen_pos(h).distance(p) <= GRAB
                    || xf.to_screen_pos((tip[0], tip[1])).distance(p) <= GRAB
            });
        if let Some(b) = hit
            && Some(b) != app.selected
        {
            // A press on another bone's tip starts a child bone there.
            let tip = app.bone_tip(b).unwrap_or([0.0; 2]);
            app.select_only(b);
            app.anim.rig.bone_draw = Some((tip, tip));
            return;
        }
        let c = xf.to_doc(p);
        // From the tip of a selected bone, a child starts where the parent ends.
        let head = match app.selected.and_then(|s| app.bone_tip(s)) {
            Some(t) if xf.to_screen_pos((t[0], t[1])).distance(p) <= GRAB => t,
            _ => [c.0, c.1],
        };
        app.anim.rig.bone_draw = Some((head, [c.0, c.1]));
    }
}

/// Draws bones (Pin and Bone tools), the selected layer's mesh and its pins (Pin tool).
pub fn draw(painter: &egui::Painter, app: &Ui, xf: Xf) {
    if !matches!(app.tool, Tool::Pin | Tool::Bone) {
        return;
    }
    let tok = theme::tokens();
    let dark = Stroke::new(3.0, Color32::from_black_alpha(150));
    for l in app.doc.layer_slots().iter().flatten() {
        let Some(b) = l.bone.as_deref() else { continue };
        let e = app.doc.effective_transform(l.id);
        let h = xf.to_screen_pos(e.apply((0.0, 0.0)));
        let t = xf.to_screen_pos(e.apply((b.length, 0.0)));
        let dir = t - h;
        let n = egui::vec2(-dir.y, dir.x).normalized() * (dir.length() * 0.12).clamp(3.0, 10.0);
        let mid = h + dir * 0.2;
        let sel = app.selected == Some(l.id);
        let col = if sel {
            tok.accent
        } else {
            Color32::from_rgb(240, 200, 90)
        };
        let shape = vec![h, mid + n, t, mid - n];
        painter.add(egui::Shape::closed_line(shape.clone(), dark));
        painter.add(egui::Shape::closed_line(shape, Stroke::new(1.5, col)));
        painter.circle_stroke(h, 3.5, Stroke::new(1.5, col));
        if let Some(ik) = b.ik.filter(|i| i.enabled) {
            let p = xf.to_screen_pos((ik.target[0], ik.target[1]));
            painter.line_segment(
                [p - egui::vec2(6.0, 0.0), p + egui::vec2(6.0, 0.0)],
                Stroke::new(1.5, col),
            );
            painter.line_segment(
                [p - egui::vec2(0.0, 6.0), p + egui::vec2(0.0, 6.0)],
                Stroke::new(1.5, col),
            );
        }
    }
    if let Some((h, t)) = app.anim.rig.bone_draw {
        let (a, b) = (
            xf.to_screen_pos((h[0], h[1])),
            xf.to_screen_pos((t[0], t[1])),
        );
        painter.line_segment([a, b], Stroke::new(2.0, tok.accent));
    }
    if app.tool != Tool::Pin {
        return;
    }
    let Some(id) = app.selected else { return };
    if let Some(w) = app.doc.warp(id)
        && let nvp_core::WarpKind::Triangles { posed, tris, .. } = &w.kind
        && tris.len() <= 6000
    {
        let eff = app.doc.effective_transform(id);
        let faint = Stroke::new(0.6, Color32::from_white_alpha(70));
        for t in tris.iter() {
            let p = t
                .map(|i| xf.to_screen_pos(eff.apply((posed[i as usize][0], posed[i as usize][1]))));
            painter.add(egui::Shape::closed_line(p.to_vec(), faint));
        }
    }
    for (pin, p, bound) in pin_points(app, id, xf) {
        let sel = app.anim.rig.pin == Some((id, pin));
        let fill = if bound {
            Color32::from_rgb(240, 200, 90)
        } else if sel {
            tok.accent
        } else {
            Color32::from_rgb(250, 220, 40)
        };
        painter.circle_filled(p, 5.0, Color32::from_black_alpha(160));
        painter.circle_filled(p, 3.8, fill);
    }
}

/// The "Rig" part of the Inspector (Pro layout): puppet pins of a layer, a bone's length and
/// inverse kinematics, and the modifiers of the layer's tracks.
pub fn rig_section(ui: &mut egui::Ui, app: &mut Ui, id: LayerId) {
    let tok = theme::tokens();
    let caption = |ui: &mut egui::Ui, t: &str| {
        ui.label(egui::RichText::new(t).small().color(tok.text_dim));
    };
    let mut fail: Option<String> = None;
    let Some(layer) = app.doc.layer(id).cloned() else {
        return;
    };
    if layer.kind == LayerKind::Pixel {
        caption(ui, "Puppet pins");
        match app.doc.puppet(id).cloned() {
            None => {
                ui.horizontal(|ui| {
                    let mut cell = if app.anim.rig.cell == 0 {
                        DEFAULT_CELL
                    } else {
                        app.anim.rig.cell
                    };
                    let r = ui.add(
                        egui::DragValue::new(&mut cell)
                            .range(nvp_core::rig::MIN_CELL..=128)
                            .suffix(" px"),
                    );
                    if theme::label_as(r, "Mesh cell size")
                        .on_hover_text("Smaller cells bend more smoothly and cost more")
                        .changed()
                    {
                        app.anim.rig.cell = cell;
                    }
                    let r = ui.button("Add puppet pins");
                    if theme::named(r, "Add puppet pins")
                        .on_hover_text(
                            "Lay a mesh over the layer; then click with the Pin tool to pin it",
                        )
                        .clicked()
                        && let Err(e) = app.puppet_add(id, app.anim.rig.cell)
                    {
                        fail = Some(e);
                    }
                });
            }
            Some(p) => {
                ui.label(format!("{} pins, {} triangles", p.pins.len(), p.tris.len()));
                ui.horizontal_wrapped(|ui| {
                    let r = ui.button("Pin tool");
                    if theme::named(r, "Use the Pin tool").clicked() {
                        app.tool = Tool::Pin;
                    }
                    let bones: Vec<LayerId> = app
                        .doc
                        .layer_slots()
                        .iter()
                        .flatten()
                        .filter(|l| l.bone.is_some())
                        .map(|l| l.id)
                        .take(nvp_core::rig::MAX_SKIN_BONES)
                        .collect();
                    let skinned = p.skin.is_some();
                    let label = if skinned { "Unskin" } else { "Skin to bones" };
                    let r = ui.add_enabled(skinned || !bones.is_empty(), egui::Button::new(label));
                    if theme::named(r, label)
                        .on_hover_text("Let the mesh follow every bone, by how near each is")
                        .clicked()
                    {
                        let list = if skinned { Vec::new() } else { bones };
                        if let Err(e) = app.puppet_skin(id, &list) {
                            fail = Some(e);
                        }
                    }
                    let r = ui.button("Apply");
                    if theme::named(r, "Apply puppet")
                        .on_hover_text("Make the bent picture the layer's pixels")
                        .clicked()
                        && let Err(e) = app.puppet_apply(id)
                    {
                        fail = Some(e);
                    }
                    let r = ui.button("Remove");
                    if theme::named(r, "Remove puppet pins").clicked()
                        && let Err(e) = app.puppet_remove(id)
                    {
                        fail = Some(e);
                    }
                });
                if let Some((l, pin)) = app.anim.rig.pin
                    && l == id
                    && let Some(q) = p.pin(pin).cloned()
                {
                    ui.horizontal(|ui| {
                        ui.label(format!("Pin {}", u32::from(pin) + 1));
                        let mut s = q.stiffness;
                        let r = ui.add(
                            egui::DragValue::new(&mut s)
                                .range(0.05..=20.0)
                                .speed(0.05)
                                .update_while_editing(false),
                        );
                        if theme::label_as(r, "Pin stiffness")
                            .on_hover_text("How strongly the pin holds against the others")
                            .changed()
                            && let Err(e) = app.puppet_edit(id, "Pin stiffness", |p| {
                                if let Some(x) = p.pin_mut(pin) {
                                    x.stiffness = s;
                                }
                                Ok(())
                            })
                        {
                            fail = Some(e);
                        }
                        let mut r0 = q.radius;
                        let r = ui.add(
                            egui::DragValue::new(&mut r0)
                                .range(0.0..=100_000.0)
                                .suffix(" px")
                                .update_while_editing(false),
                        );
                        if theme::label_as(r, "Pin reach")
                            .on_hover_text("How far the pin reaches (0 = the whole picture)")
                            .changed()
                            && let Err(e) = app.puppet_edit(id, "Pin reach", |p| {
                                if let Some(x) = p.pin_mut(pin) {
                                    x.radius = r0;
                                }
                                Ok(())
                            })
                        {
                            fail = Some(e);
                        }
                    });
                    let bones: Vec<(LayerId, String)> = app
                        .doc
                        .layer_slots()
                        .iter()
                        .flatten()
                        .filter(|l| l.bone.is_some())
                        .map(|l| (l.id, l.name.clone()))
                        .collect();
                    let current = q
                        .bone
                        .and_then(|(b, _)| bones.iter().find(|x| x.0 == b))
                        .map_or("No bone".to_string(), |x| x.1.clone());
                    let mut pick: Option<Option<LayerId>> = None;
                    let r = egui::ComboBox::from_id_salt(("pin_bone", id.0, pin))
                        .selected_text(current)
                        .show_ui(ui, |ui| {
                            if ui.selectable_label(q.bone.is_none(), "No bone").clicked() {
                                pick = Some(None);
                            }
                            for (b, n) in &bones {
                                if ui
                                    .selectable_label(q.bone.is_some_and(|x| x.0 == *b), n)
                                    .clicked()
                                {
                                    pick = Some(Some(*b));
                                }
                            }
                        });
                    theme::label_as(r.response, "Pin follows bone");
                    if let Some(b) = pick
                        && let Err(e) = app.puppet_pin_bind(id, pin, b)
                    {
                        fail = Some(e);
                    }
                }
            }
        }
    }
    if let Some(b) = layer.bone.as_deref().cloned() {
        caption(ui, "Bone");
        let parent_is_bone = layer.parent.and_then(|p| app.doc.bone(p)).is_some();
        ui.horizontal_wrapped(|ui| {
            let mut ik = b.ik.is_some_and(|i| i.enabled);
            let r = ui.add_enabled(parent_is_bone, egui::Checkbox::new(&mut ik, "IK"));
            if theme::label_as(r, "Inverse kinematics")
                .on_hover_text("Turn this bone and its parent so the tip reaches the IK target")
                .changed()
                && let Err(e) = app.ik_set(id, None, None, ik)
            {
                fail = Some(e);
            }
            if let Some(i) = b.ik {
                let mut bend = i.bend;
                let r = ui.checkbox(&mut bend, "Bend clockwise");
                if theme::label_as(r, "Bend clockwise").changed()
                    && let Err(e) = app.ik_set(id, None, Some(bend), true)
                {
                    fail = Some(e);
                }
            }
        });
    }
    modifier_rows(ui, app, id, &mut fail);
    if let Some(e) = fail {
        app.message = Some(e);
    }
}

fn modifier_rows(ui: &mut egui::Ui, app: &mut Ui, id: LayerId, fail: &mut Option<String>) {
    let tok = theme::tokens();
    let tracks: Vec<(Prop, Vec<Modifier>)> = app
        .doc
        .anim()
        .layer_tracks(id)
        .map(|t| (t.prop, t.modifiers.clone()))
        .collect();
    ui.label(egui::RichText::new("Modifiers").small().color(tok.text_dim));
    if tracks.is_empty() {
        ui.label(
            egui::RichText::new("Animate a property to give it a wiggle, spring, loop ...")
                .small()
                .color(tok.text_dim),
        );
        return;
    }
    for (p, mods) in tracks {
        ui.horizontal_wrapped(|ui| {
            ui.label(p.label());
            let mut pick: Option<ModKind> = None;
            let r = egui::ComboBox::from_id_salt(("mod_add", id.0, p.id()))
                .selected_text("Add")
                .show_ui(ui, |ui| {
                    for k in nvp_core::anim::MOD_KINDS {
                        if ui.selectable_label(false, k.label()).clicked() {
                            pick = Some(k);
                        }
                    }
                });
            theme::label_as(r.response, &format!("Add modifier to {}", p.label()));
            if let Some(k) = pick
                && let Err(e) = app.modifier_add(id, p, k)
            {
                *fail = Some(e);
            }
        });
        for (i, m) in mods.iter().enumerate() {
            let Some(kind) = m.kind() else { continue };
            ui.horizontal_wrapped(|ui| {
                let mut on = m.enabled;
                let r = ui.checkbox(&mut on, kind.label());
                let name = format!("{} on {}", kind.label(), p.label());
                if theme::label_as(r, &name).changed()
                    && let Err(e) = app.modifier_edit(id, p, i, |m| m.enabled = on)
                {
                    *fail = Some(e);
                }
                for (k, pname) in kind.params().iter().enumerate() {
                    let mut v = m.param(k);
                    let (lo, hi) = kind.range(k);
                    let r = ui.add(
                        egui::DragValue::new(&mut v)
                            .range(lo..=hi)
                            .speed(((hi - lo) / 500.0).clamp(0.01, 1.0))
                            .max_decimals(2)
                            .update_while_editing(false),
                    );
                    if theme::label_as(r, &format!("{name} {pname}"))
                        .on_hover_text(*pname)
                        .changed()
                        && let Err(e) = app.modifier_edit(id, p, i, |m| {
                            while m.params.len() <= k {
                                m.params.push(0.0);
                            }
                            m.params[k] = v;
                        })
                    {
                        *fail = Some(e);
                    }
                }
                let r = ui.small_button("x");
                if theme::named(r, &format!("Remove {name}")).clicked()
                    && let Err(e) = app.modifier_remove(id, p, i)
                {
                    *fail = Some(e);
                }
            });
        }
    }
}
