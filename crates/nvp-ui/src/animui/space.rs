//! 3D layers, the camera, lights and motion blur in the Effects persona (model in
//! `nvp_core::space3d`). Every change here is one undo step; the values of 3D layers, cameras
//! and lights are ordinary animatable properties (`Prop::Space`), shown in the Inspector.

use nvp_core::anim::Prop;
use nvp_core::space3d::{Camera, LayerSpace, Light, LightKind, MotionBlur, field};
use nvp_core::{Batch, Command, LayerId, LayerKind, Transform};

use crate::app::Ui;
use crate::theme;

impl Ui {
    /// Changes a layer's space settings with `f` (one undo step). A layer switched to plain 2D
    /// loses them.
    pub fn edit_layer_space(
        &mut self,
        id: LayerId,
        f: impl FnOnce(&mut LayerSpace),
    ) -> Result<(), String> {
        let Some(layer) = self.doc.layer(id) else {
            return Err("there is no such layer".into());
        };
        let mut s = layer.space.as_deref().cloned().unwrap_or_default();
        let before = s.cleaned();
        f(&mut s);
        let after = s.cleaned();
        if after == before {
            return Ok(());
        }
        if (after.three_d || after.motion_blur) && layer.kind == LayerKind::Group {
            return Err("a group cannot be a 3D or motion-blurred layer; use its layers".into());
        }
        if (after.camera.is_some() || after.light.is_some()) && layer.kind != LayerKind::Group {
            return Err("only an empty group can be a camera or a light".into());
        }
        self.exec(nvp_core::SetSpace::new(id, Some(after)));
        self.anim_settle_edits();
        Ok(())
    }

    /// Turns a layer's 3D switch on or off.
    pub fn set_layer_3d(&mut self, id: LayerId, on: bool) -> Result<(), String> {
        self.edit_layer_space(id, |s| s.three_d = on)
    }

    /// Turns a layer's motion-blur switch on or off.
    pub fn set_layer_motion_blur(&mut self, id: LayerId, on: bool) -> Result<(), String> {
        self.edit_layer_space(id, |s| s.motion_blur = on)
    }

    /// Sets the comp's motion blur (one undo step).
    pub fn set_motion_blur(&mut self, blur: MotionBlur) {
        let mut data = (*self.doc.anim_arc()).clone();
        data.setup.motion_blur = blur.cleaned();
        self.anim_commit("Motion blur", data);
    }

    /// Adds a camera node (an empty group) at the top: in front of the canvas centre, looking
    /// at it, so the picture does not change until it is moved. Selects it; one undo step.
    pub fn add_camera(&mut self) -> Result<LayerId, String> {
        let (w, h) = self.doc.canvas_size();
        let cam = Camera::for_canvas(w, h);
        let n = self.count_nodes(|s| s.camera.is_some()) + 1;
        let space = LayerSpace {
            z: -cam.zoom,
            camera: Some(cam),
            ..Default::default()
        };
        self.add_node(
            &format!("Camera {n}"),
            (w as f32 / 2.0, h as f32 / 2.0),
            space,
            "Add camera",
        )
    }

    /// Adds a light node of `kind` at the top, in front of the canvas, shining at its centre.
    /// Selects it; one undo step.
    pub fn add_light(&mut self, kind: LightKind) -> Result<LayerId, String> {
        let (w, h) = self.doc.canvas_size();
        let n = self.count_nodes(|s| s.light.is_some()) + 1;
        let centre = [w as f32 / 2.0, h as f32 / 2.0, 0.0];
        let at = (w as f32 * 0.25, h as f32 * 0.25);
        let space = LayerSpace {
            z: -(w.max(h) as f32) * 0.5,
            light: Some(Light::new(kind, centre)),
            ..Default::default()
        };
        self.add_node(
            &format!("{} Light {n}", kind.label()),
            at,
            space,
            "Add light",
        )
    }

    fn count_nodes(&self, f: impl Fn(&LayerSpace) -> bool) -> usize {
        self.doc
            .layer_slots()
            .iter()
            .flatten()
            .filter(|l| l.space.as_deref().is_some_and(&f))
            .count()
    }

    fn add_node(
        &mut self,
        name: &str,
        at: (f32, f32),
        space: LayerSpace,
        label: &str,
    ) -> Result<LayerId, String> {
        if !self.has_document {
            return Err("create or open a document first".into());
        }
        let mut add = nvp_core::AddLayer::new(None, name, LayerKind::Group);
        add.apply(&mut self.doc).map_err(|e| e.to_string())?;
        let id = add.id().ok_or("the layer could not be made")?;
        let mut moved = nvp_core::SetTransform::new(id, Transform::translate(at.0, at.1));
        let mut set = nvp_core::SetSpace::new(id, Some(space));
        let ok = moved
            .apply(&mut self.doc)
            .and_then(|_| set.apply(&mut self.doc));
        if let Err(e) = ok {
            let _ = add.revert(&mut self.doc);
            return Err(e.to_string());
        }
        let steps: Vec<Box<dyn Command>> = vec![Box::new(add), Box::new(moved), Box::new(set)];
        self.history.record(Box::new(Batch::applied(label, steps)));
        self.select_only(id);
        Ok(id)
    }
}

/// Space properties a layer shows in the Inspector, in order.
pub fn space_props(doc: &nvp_core::Document, id: LayerId) -> impl Iterator<Item = Prop> + '_ {
    (0..field::COUNT)
        .map(Prop::Space)
        .filter(move |&p| nvp_core::anim::prop::applies(doc, id, p))
}

/// The "3D and motion blur" part of the Inspector (Pro layout): the layer's switches, the
/// comp's motion blur, and buttons that add a camera or a light.
pub fn space_section(ui: &mut egui::Ui, app: &mut Ui, id: LayerId) {
    let tok = theme::tokens();
    ui.label(
        egui::RichText::new("3D and motion blur")
            .small()
            .color(tok.text_dim),
    );
    let mut err: Option<String> = None;
    let layer = app.doc.layer(id).cloned();
    let space = layer
        .as_ref()
        .and_then(|l| l.space.as_deref().cloned())
        .unwrap_or_default();
    let is_group = layer.as_ref().is_some_and(|l| l.kind == LayerKind::Group);
    if !is_group {
        ui.horizontal_wrapped(|ui| {
            let mut on = space.three_d;
            let r = ui.checkbox(&mut on, "3D layer");
            if theme::label_as(r, "3D layer")
                .on_hover_text(
                    "Place the layer in 3D space: Z position, X and Y rotation, seen through \
                     the camera",
                )
                .changed()
                && let Err(e) = app.set_layer_3d(id, on)
            {
                err = Some(e);
            }
            let mut mb = space.motion_blur;
            let r = ui.checkbox(&mut mb, "Motion blur");
            if theme::label_as(r, "Layer motion blur")
                .on_hover_text("Blur the layer along its motion while the comp's motion blur is on")
                .changed()
                && let Err(e) = app.set_layer_motion_blur(id, mb)
            {
                err = Some(e);
            }
            if space.three_d {
                let mut lit = space.lit;
                let r = ui.checkbox(&mut lit, "Takes light");
                if theme::label_as(r, "Takes light")
                    .on_hover_text("Lights in the scene shade this layer")
                    .changed()
                    && let Err(e) = app.edit_layer_space(id, |s| s.lit = lit)
                {
                    err = Some(e);
                }
            }
        });
    }
    if let Some(c) = space.camera {
        ui.horizontal_wrapped(|ui| {
            let mut dof = c.dof;
            let r = ui.checkbox(&mut dof, "Depth of field");
            if theme::label_as(r, "Depth of field")
                .on_hover_text("Blur 3D layers by how far they are from the focus distance")
                .changed()
                && let Err(e) = app.edit_layer_space(id, |s| {
                    if let Some(cam) = s.camera.as_mut() {
                        cam.dof = dof;
                    }
                })
            {
                err = Some(e);
            }
            let mut two = c.target.is_some();
            let r = ui.checkbox(&mut two, "Point of interest");
            if theme::label_as(r, "Camera point of interest")
                .on_hover_text("Off: a one-node camera turned by its orientation and rotations")
                .changed()
            {
                let (w, h) = app.doc.canvas_size();
                if let Err(e) = app.edit_layer_space(id, |s| {
                    if let Some(cam) = s.camera.as_mut() {
                        cam.target = two.then_some([w as f32 / 2.0, h as f32 / 2.0, 0.0]);
                    }
                }) {
                    err = Some(e);
                }
            }
        });
    }
    if let Some(l) = space.light {
        let mut kind = l.kind;
        let combo = egui::ComboBox::from_id_salt("anim_light_kind")
            .selected_text(kind.label())
            .show_ui(ui, |ui| {
                for k in LightKind::ALL {
                    let r = ui.selectable_value(&mut kind, k, k.label());
                    theme::named(r, k.label());
                }
            });
        theme::label_as(combo.response, "Light kind");
        if kind != l.kind
            && let Err(e) = app.edit_layer_space(id, |s| {
                if let Some(li) = s.light.as_mut() {
                    li.kind = kind;
                }
            })
        {
            err = Some(e);
        }
    }
    // The comp's motion blur.
    let blur = app.doc.anim().setup.motion_blur;
    ui.horizontal_wrapped(|ui| {
        let mut b = blur;
        let r = ui.checkbox(&mut b.on, "Comp motion blur");
        theme::label_as(r, "Comp motion blur")
            .on_hover_text("Switch motion blur on for every layer whose own switch is on");
        let r = ui.add(
            egui::DragValue::new(&mut b.angle)
                .range(0.0..=720.0)
                .speed(5.0)
                .suffix("\u{b0}"),
        );
        theme::label_as(r, "Shutter angle")
            .on_hover_text("How long the shutter is open (360 = a whole frame)");
        let r = ui.add(
            egui::DragValue::new(&mut b.phase)
                .range(-360.0..=360.0)
                .speed(5.0)
                .suffix("\u{b0}"),
        );
        theme::label_as(r, "Shutter phase").on_hover_text("When the shutter opens");
        let r = ui.add(egui::DragValue::new(&mut b.samples).range(2..=16));
        theme::label_as(r, "Motion blur samples")
            .on_hover_text("Most samples per frame (fewer are used where things move little)");
        if b != blur {
            app.set_motion_blur(b);
        }
    });
    ui.horizontal_wrapped(|ui| {
        let r = ui.button("Add camera");
        if theme::named(r, "Add a camera")
            .on_hover_text("A camera that sees the 3D layers; move, turn and zoom it")
            .clicked()
            && let Err(e) = app.add_camera()
        {
            err = Some(e);
        }
        let r = ui.button("Add light");
        if theme::named(r, "Add a point light")
            .on_hover_text("A light that shades 3D layers that take light")
            .clicked()
            && let Err(e) = app.add_light(LightKind::Point)
        {
            err = Some(e);
        }
    });
    if let Some(e) = err {
        app.message = Some(e);
    }
}
