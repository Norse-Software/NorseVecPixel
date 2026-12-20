//! Frame-by-frame animation: frame layers (a group whose children are drawings, "cels"),
//! exposures with hold times, new blank and duplicate cels at the playhead, painting into the
//! cel that shows, and onion skin / light table ghosts drawn through the display copy.
//!
//! The model is `nvp_core::anim::clip` (`CelSheet`); posing shows exactly the exposed cel.
//! Every change here is one undo step (a layer command and the new animation together).

use nvp_core::anim::{CelSheet, SetAnim, Time, local_time};
use nvp_core::{AddLayer, Batch, Command, DuplicateLayer, LayerId, LayerKind};

use crate::app::Ui;

/// Most ghosts on either side.
pub const MAX_ONION: u8 = 8;

/// Onion skin and light table settings (a view setting of the session, not saved).
#[derive(Clone, Debug, PartialEq)]
pub struct OnionSkin {
    pub on: bool,
    /// Drawings shown before and after the one at the playhead.
    pub before: u8,
    pub after: u8,
    /// Strength of the nearest ghost (0..1); each further one fades by `falloff`.
    pub opacity: f32,
    pub falloff: f32,
    /// Ghost colours (sRGB) and how strongly the ghosts are tinted (0 = their own colours).
    pub tint_before: [f32; 3],
    pub tint_after: [f32; 3],
    pub tint: f32,
    /// Cels pinned on the light table: shown as faint grey ghosts on every frame.
    pub light_table: Vec<LayerId>,
}

impl Default for OnionSkin {
    fn default() -> Self {
        OnionSkin {
            on: false,
            before: 1,
            after: 1,
            opacity: 0.35,
            falloff: 0.6,
            tint_before: [0.9, 0.2, 0.2],
            tint_after: [0.2, 0.75, 0.3],
            tint: 0.7,
            light_table: Vec::new(),
        }
    }
}

impl OnionSkin {
    /// The settings made safe.
    pub fn cleaned(mut self) -> OnionSkin {
        self.before = self.before.min(MAX_ONION);
        self.after = self.after.min(MAX_ONION);
        let unit = |x: f32| {
            if x.is_finite() {
                x.clamp(0.0, 1.0)
            } else {
                0.0
            }
        };
        self.opacity = unit(self.opacity);
        self.falloff = unit(self.falloff);
        self.tint = unit(self.tint);
        self.tint_before = self.tint_before.map(unit);
        self.tint_after = self.tint_after.map(unit);
        self.light_table.truncate(32);
        self
    }

    /// A number that changes whenever what the ghosts look like changes.
    pub fn signature(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.on.hash(&mut h);
        self.before.hash(&mut h);
        self.after.hash(&mut h);
        for x in [self.opacity, self.falloff, self.tint]
            .iter()
            .chain(self.tint_before.iter())
            .chain(self.tint_after.iter())
        {
            x.to_bits().hash(&mut h);
        }
        self.light_table.hash(&mut h);
        h.finish()
    }
}

impl Ui {
    /// The frame layer of `id`: itself when it is one, else its parent when that is one.
    pub fn frame_layer_of(&self, id: LayerId) -> Option<LayerId> {
        let a = self.doc.anim();
        if a.is_frame_layer(id) {
            return Some(id);
        }
        let p = self.doc.layer(id)?.parent?;
        a.is_frame_layer(p).then_some(p)
    }

    /// The frame layer of the selection.
    pub fn selected_frame_layer(&self) -> Option<LayerId> {
        self.selected.and_then(|s| self.frame_layer_of(s))
    }

    /// The local time of a layer at the playhead (its clocks applied).
    pub fn anim_local(&self, id: LayerId) -> Time {
        local_time(&self.doc, self.doc.anim(), id, self.anim.time)
    }

    /// Runs layer commands and a new animation as ONE undo step; poses afterwards.
    pub(crate) fn anim_step(
        &mut self,
        label: &str,
        mut cmds: Vec<Box<dyn Command>>,
        make: impl FnOnce(&Ui) -> Option<nvp_core::anim::AnimData>,
    ) -> Result<(), String> {
        let mut done: Vec<Box<dyn Command>> = Vec::new();
        for mut c in cmds.drain(..) {
            if let Err(e) = c.apply(&mut self.doc) {
                for mut d in done.into_iter().rev() {
                    let _ = d.revert(&mut self.doc);
                }
                return Err(e.to_string());
            }
            done.push(c);
        }
        if let Some(data) = make(self) {
            let mut s = SetAnim::new(label, data);
            if let Err(e) = s.apply(&mut self.doc) {
                for mut d in done.into_iter().rev() {
                    let _ = d.revert(&mut self.doc);
                }
                return Err(e.to_string());
            }
            done.push(Box::new(s));
        }
        if done.is_empty() {
            return Ok(());
        }
        self.history
            .record(Box::new(Batch::applied(label.to_string(), done)));
        self.anim_after_history();
        Ok(())
    }

    /// Makes a frame layer. A group that is no frame layer yet becomes one: its children become
    /// cels shown one after the other from the playhead, each for `hold` frames. Anything else
    /// (or nothing) gets a new frame layer with one blank cel above it. Returns the frame layer.
    pub fn anim_make_frame_layer(
        &mut self,
        of: Option<LayerId>,
        hold: i64,
    ) -> Result<LayerId, String> {
        if !self.has_document {
            return Err("Create or open a document first".into());
        }
        let hold = hold.clamp(1, 1000);
        let fps = self.doc.anim().setup.fps;
        if let Some(g) = of.filter(|&g| {
            self.doc
                .layer(g)
                .is_some_and(|l| l.kind == LayerKind::Group && !l.children.is_empty())
        }) {
            if self.doc.anim().is_frame_layer(g) {
                return Ok(g);
            }
            if self.doc.instance_symbol(g).is_some() {
                return Err(
                    "A symbol instance cannot be a frame layer: edit its symbol instead".into(),
                );
            }
            let start = fps.frame_at(self.anim_local(g));
            let children = self
                .doc
                .layer(g)
                .map(|l| l.children.clone())
                .unwrap_or_default();
            self.anim_step("Make frame layer", Vec::new(), |ui| {
                let mut data = (*ui.doc.anim_arc()).clone();
                let mut sheet = CelSheet::default();
                // Bottom child first: the drawing order of a stack of frames.
                for (i, &c) in children.iter().enumerate() {
                    sheet.set(fps.frame_time(start + i as i64 * hold), Some(c));
                }
                data.set_cel_sheet(g, Some(sheet));
                Some(data)
            })?;
            return Ok(g);
        }
        // A new frame layer with one blank cel, above the selection.
        let parent = of
            .and_then(|id| self.doc.layer(id))
            .and_then(|l| l.parent)
            .filter(|&p| !self.doc.anim().is_frame_layer(p));
        let n = self.doc.anim().cel_sheets().count() + 1;
        let group = AddLayer::new(parent, format!("Frame layer {n}"), LayerKind::Group);
        let mut group = Box::new(group);
        group.apply(&mut self.doc).map_err(|e| e.to_string())?;
        let Some(g) = group.id() else {
            return Err("The frame layer could not be made".into());
        };
        let mut cel = Box::new(AddLayer::new(Some(g), "Cel 1", LayerKind::Pixel));
        if let Err(e) = cel.apply(&mut self.doc) {
            let _ = group.revert(&mut self.doc);
            return Err(e.to_string());
        }
        let c = cel.id();
        let t = fps.frame_time(fps.frame_at(self.anim.time));
        let cmds: Vec<Box<dyn Command>> = vec![group, cel];
        let mut data = (*self.doc.anim_arc()).clone();
        let mut sheet = CelSheet::default();
        sheet.set(Time::ZERO.max(t), c);
        data.set_cel_sheet(g, Some(sheet));
        let mut set = SetAnim::new("New frame layer", data);
        set.apply(&mut self.doc).map_err(|e| e.to_string())?;
        let mut all = cmds;
        all.push(Box::new(set));
        self.history
            .record(Box::new(Batch::applied("New frame layer", all)));
        self.anim_after_history();
        if let Some(c) = c {
            self.select_only(c);
        }
        Ok(g)
    }

    /// A new cel at the playhead of the selected frame layer: blank, or a copy of the cel that
    /// shows (`duplicate`). It shows from the playhead until the next exposure. Returns it.
    pub fn anim_new_cel(&mut self, duplicate: bool) -> Result<LayerId, String> {
        let Some(f) = self.selected_frame_layer() else {
            return Err("Select a frame layer (or one of its cels) first".into());
        };
        self.anim_new_cel_in(f, duplicate)
    }

    /// `anim_new_cel` for frame layer `f`.
    pub fn anim_new_cel_in(&mut self, f: LayerId, duplicate: bool) -> Result<LayerId, String> {
        let Some(sheet) = self.doc.anim().cel_sheet(f).cloned() else {
            return Err("That layer is no frame layer".into());
        };
        let fps = self.doc.anim().setup.fps;
        let lt = self.anim_local(f);
        let t = fps.frame_time(fps.frame_at(lt));
        let shown = sheet.exposed_at(lt);
        let n = self.doc.layer(f).map_or(0, |l| l.children.len()) + 1;
        let (mut cmd, new): (Box<dyn Command>, Option<LayerId>) = match (duplicate, shown) {
            (true, Some(c)) => {
                let mut d = DuplicateLayer::new(c);
                d.apply(&mut self.doc).map_err(|e| e.to_string())?;
                let id = d.copy();
                (Box::new(d), id)
            }
            _ => {
                let mut a = AddLayer::new(Some(f), format!("Cel {n}"), LayerKind::Pixel);
                a.apply(&mut self.doc).map_err(|e| e.to_string())?;
                let id = a.id();
                (Box::new(a), id)
            }
        };
        let Some(new) = new else {
            let _ = cmd.revert(&mut self.doc);
            return Err("The cel could not be made".into());
        };
        if duplicate && let Some(l) = self.doc.layer_mut(new) {
            l.name = format!("Cel {n}");
        }
        let mut data = (*self.doc.anim_arc()).clone();
        let mut s2 = sheet;
        s2.set(t, Some(new));
        data.set_cel_sheet(f, Some(s2));
        let label = if duplicate {
            "Duplicate cel"
        } else {
            "New blank cel"
        };
        let mut set = SetAnim::new(label, data);
        if let Err(e) = set.apply(&mut self.doc) {
            let _ = cmd.revert(&mut self.doc);
            return Err(e.to_string());
        }
        self.history.record(Box::new(Batch::applied(
            label.to_string(),
            vec![cmd, Box::new(set)],
        )));
        self.anim_after_history();
        self.select_only(new);
        Ok(new)
    }

    /// Changes the exposure sheet of frame layer `f` (one undo step).
    pub fn anim_edit_sheet(
        &mut self,
        f: LayerId,
        label: &str,
        edit: impl FnOnce(&mut CelSheet, Time) -> bool,
    ) -> bool {
        let Some(mut sheet) = self.doc.anim().cel_sheet(f).cloned() else {
            self.message = Some("That layer is no frame layer".into());
            return false;
        };
        let end = self.doc.anim().setup.duration;
        if !edit(&mut sheet, end) {
            return false;
        }
        let mut data = (*self.doc.anim_arc()).clone();
        data.set_cel_sheet(f, Some(sheet));
        self.anim_commit(label, data);
        true
    }

    /// Makes the exposure showing at the playhead hold for `frames` frames (later exposures move).
    pub fn anim_set_hold_here(&mut self, f: LayerId, frames: i64) -> bool {
        let fps = self.doc.anim().setup.fps;
        let lt = self.anim_local(f);
        let len = Time(fps.frame_time(frames.clamp(1, 100_000)).0);
        self.anim_edit_sheet(f, "Change hold", |s, end| {
            s.index_at(lt).is_some_and(|i| s.set_hold(i, len, end))
        })
    }

    /// Shows `cel` (or a blank frame) from frame `frame` of frame layer `f` on.
    pub fn anim_expose(&mut self, f: LayerId, frame: i64, cel: Option<LayerId>) -> bool {
        if let Some(c) = cel
            && self.doc.layer(c).and_then(|l| l.parent) != Some(f)
        {
            self.message = Some("That cel is not in the frame layer".into());
            return false;
        }
        let t = self.doc.anim().setup.fps.frame_time(frame.max(0));
        self.anim_edit_sheet(f, "Expose cel", |s, _| {
            s.set(t, cel);
            true
        })
    }

    /// Before painting with the Brush, Eraser or Fill: when the selection is a frame layer or one
    /// of its cels, the paint goes into the cel showing at the playhead (it is selected); on a
    /// blank frame a new blank cel is made there first. Nothing happens for other layers.
    pub fn anim_cel_paint_redirect(&mut self) {
        let Some(f) = self.selected_frame_layer() else {
            return;
        };
        let Some(sheet) = self.doc.anim().cel_sheet(f) else {
            return;
        };
        match sheet.exposed_at(self.anim_local(f)) {
            Some(c) if self.doc.layer(c).is_some() => {
                if self.selected != Some(c) {
                    self.select_only(c);
                }
            }
            _ => {
                if let Err(e) = self.anim_new_cel_in(f, false) {
                    self.message = Some(e);
                }
            }
        }
    }

    /// Whether onion skin ghosts change what the canvas shows now.
    pub fn onion_shows(&self) -> bool {
        self.has_document
            && !self.anim.playing
            && (self.anim.onion.on || !self.anim.onion.light_table.is_empty())
            && self.doc.anim().cel_sheets().next().is_some()
    }

    /// Adds the onion skin and light table ghosts to the display copy: copies of the neighbouring
    /// drawings of the frame layer in use (the selection's, else every frame layer), below the
    /// cel that shows, faded and tinted. Pixel tiles are shared, so a ghost costs no memory.
    pub(crate) fn onion_overlay(&self, d: &mut nvp_core::Document) {
        if !self.onion_shows() {
            return;
        }
        let o = &self.anim.onion;
        let frames: Vec<LayerId> = match self.selected_frame_layer() {
            Some(f) => vec![f],
            None => self.doc.anim().cel_sheets().map(|(f, _)| f).collect(),
        };
        let mut near = Vec::new();
        for f in frames {
            let Some(sheet) = self.doc.anim().cel_sheet(f) else {
                continue;
            };
            if o.on {
                sheet.neighbours(
                    self.anim_local(f),
                    o.before as usize,
                    o.after as usize,
                    &mut near,
                );
            } else {
                near.clear();
            }
            let mut ghosts: Vec<(LayerId, f32, [f32; 3], f32)> = near
                .iter()
                .map(|&(k, c)| {
                    let strength = o.opacity * o.falloff.powi(k.unsigned_abs() as i32 - 1);
                    let tint = if k < 0 { o.tint_before } else { o.tint_after };
                    (c, strength, tint, o.tint)
                })
                .collect();
            for &c in &o.light_table {
                if d.layer(c).and_then(|l| l.parent) == Some(f) {
                    ghosts.push((c, 0.3, [0.5, 0.5, 0.5], 0.85));
                }
            }
            // Furthest first, so the nearest ends up on top of the other ghosts.
            for (c, strength, tint, amount) in ghosts.into_iter().rev() {
                let Ok(g) = d.duplicate_layer(c) else {
                    continue;
                };
                let _ = d.move_layer(g, Some(f), 0);
                if let Some(l) = d.layer_mut(g) {
                    l.visible = true;
                    l.opacity = strength.clamp(0.0, 1.0);
                    l.name = "Onion skin".into();
                    if amount > 0.0 {
                        let mut fx = l.effects.unwrap_or_default();
                        fx.color_overlay = Some(nvp_core::Filter::ColorOverlay {
                            color: tint,
                            opacity: amount,
                        });
                        l.effects = Some(fx);
                    }
                }
            }
        }
    }
}
