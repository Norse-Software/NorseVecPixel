//! Layer comps: named arrangements of the layers (what is shown, how strongly, how blended and
//! where), to keep several variants of a design in one document.

use crate::theme::FieldExt as _;
use nvp_core::{
    Batch, Command, Comp, MAX_COMPS, SetBlendMode, SetComps, SetEffects, SetFillOpacity,
    SetMaskEnabled, SetOpacity, SetTransform, SetVisible,
};

use crate::app::Ui;
use crate::theme::Named;

impl Ui {
    /// Makes a comp of how the layers are now. Returns its id.
    pub fn add_comp(&mut self, name: &str) -> Option<u32> {
        if !self.has_document {
            return None;
        }
        self.settle();
        if self.doc.comps().len() >= MAX_COMPS {
            self.message = Some(format!("A document keeps at most {MAX_COMPS} comps"));
            return None;
        }
        let id = self.doc.next_comp_id();
        let name = if name.trim().is_empty() {
            format!("Comp {id}")
        } else {
            name.to_string()
        };
        let mut list = self.doc.comps().to_vec();
        list.push(Comp::capture(&self.doc, id, &name));
        self.exec(SetComps::new("Add layer comp", list));
        Some(id)
    }

    /// Records the layers as they are now into comp `id`.
    pub fn update_comp(&mut self, id: u32) {
        self.settle();
        let mut list = self.doc.comps().to_vec();
        let Some(slot) = list.iter_mut().find(|c| c.id == id) else {
            return;
        };
        *slot = Comp::capture(&self.doc, id, &slot.name.clone());
        self.exec(SetComps::new("Update layer comp", list));
    }

    /// Records only which layers are shown into comp `id` (everything else it holds stays).
    pub fn update_comp_visibility(&mut self, id: u32) {
        self.settle();
        let mut list = self.doc.comps().to_vec();
        let Some(slot) = list.iter_mut().find(|c| c.id == id) else {
            return;
        };
        slot.update_visibility(&self.doc);
        self.exec(SetComps::new("Update layer comp visibility", list));
    }

    pub fn rename_comp(&mut self, id: u32, name: &str) {
        let mut list = self.doc.comps().to_vec();
        if let Some(c) = list.iter_mut().find(|c| c.id == id)
            && c.name != name.trim()
        {
            c.name = nvp_core::comps::clean_name(name);
            self.exec(SetComps::new("Rename layer comp", list));
        }
    }

    pub fn delete_comp(&mut self, id: u32) {
        let mut list = self.doc.comps().to_vec();
        list.retain(|c| c.id != id);
        if list.len() != self.doc.comps().len() {
            self.exec(SetComps::new("Delete layer comp", list));
        }
    }

    /// Shows the layers the way comp `id` has them, as one undo step. Layers that were made
    /// after the comp keep their state; layers that are gone are skipped. Returns how many
    /// layers changed.
    pub fn apply_comp(&mut self, id: u32) -> Option<usize> {
        self.settle();
        let comp = self.doc.comps().iter().find(|c| c.id == id)?.clone();
        let mut cmds: Vec<Box<dyn Command>> = Vec::new();
        let mut changed = std::collections::BTreeSet::new();
        for cl in &comp.layers {
            let Some(l) = self.doc.layer(cl.id) else {
                continue;
            };
            if l.visible != cl.visible {
                cmds.push(Box::new(SetVisible::new(cl.id, cl.visible)));
                changed.insert(cl.id);
            }
            if l.opacity != cl.opacity {
                cmds.push(Box::new(SetOpacity::new(cl.id, cl.opacity)));
                changed.insert(cl.id);
            }
            if l.blend != cl.blend {
                cmds.push(Box::new(SetBlendMode::new(cl.id, cl.blend)));
                changed.insert(cl.id);
            }
            if l.transform != cl.transform {
                cmds.push(Box::new(SetTransform::new(cl.id, cl.transform)));
                changed.insert(cl.id);
            }
            if let Some(x) = cl.extras {
                if self.doc.mask(cl.id).is_some() && l.mask_enabled != x.mask_enabled {
                    cmds.push(Box::new(SetMaskEnabled::new(cl.id, x.mask_enabled)));
                    changed.insert(cl.id);
                }
                if l.fill_opacity != x.fill_opacity {
                    cmds.push(Box::new(SetFillOpacity::new(cl.id, x.fill_opacity)));
                    changed.insert(cl.id);
                }
                if l.effects != x.effects
                    && !matches!(
                        l.kind,
                        nvp_core::LayerKind::Adjustment | nvp_core::LayerKind::LiveFilter
                    )
                {
                    cmds.push(Box::new(SetEffects::new(cl.id, x.effects)));
                    changed.insert(cl.id);
                }
            }
        }
        if cmds.is_empty() {
            return Some(0);
        }
        let label = format!("Layer comp \"{}\"", comp.name);
        self.exec(Batch::new(label, cmds));
        Some(changed.len())
    }
}

pub fn window(ctx: &egui::Context, app: &mut Ui) {
    if !app.comps_open {
        return;
    }
    let mut open = true;
    let (mut add, mut apply, mut update, mut delete, mut rename) = (false, None, None, None, None);
    let mut update_vis = None;
    let win_id = egui::Id::new("Layer Comps");
    crate::dialogshell::tool(ctx, win_id, egui::Window::new("Layer Comps"))
        .default_width(360.0)
        .show(ctx, |ui| {
            if crate::dialogshell::title_row(ui, "Layer Comps", None, true) {
                open = false;
            }
            ui.horizontal(|ui| {
                let r = ui
                    .add_field(
                        egui::TextEdit::singleline(&mut app.comp_name)
                            .desired_width(200.0)
                            .hint_text("name (optional)"),
                    )
                    .named("Comp name");
                add = ui.button("New comp").clicked()
                    || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
            });
            ui.weak(
                "A comp remembers which layers are shown, their opacity, fill opacity, blend mode, \
                 place, mask on or off and layer effects. Applying one is a step you can undo.",
            );
            ui.separator();
            if app.doc.comps().is_empty() {
                ui.weak("No comps yet.");
            }
            for c in app.doc.comps() {
                ui.horizontal(|ui| {
                    let mut name = c.name.clone();
                    if ui
                        .add_field(egui::TextEdit::singleline(&mut name).desired_width(140.0))
                        .named("Comp name")
                        .lost_focus()
                        && name != c.name
                    {
                        rename = Some((c.id, name.clone()));
                    }
                    if ui.button("Show").clicked() {
                        apply = Some(c.id);
                    }
                    if ui
                        .button("Update")
                        .on_hover_text("Record the layers as they are now")
                        .clicked()
                    {
                        update = Some(c.id);
                    }
                    if ui
                        .button("Update visibility")
                        .on_hover_text("Record only which layers are shown")
                        .clicked()
                    {
                        update_vis = Some(c.id);
                    }
                    if ui.button("Delete").clicked() {
                        delete = Some(c.id);
                    }
                });
            }
        });
    if add {
        let name = std::mem::take(&mut app.comp_name);
        app.add_comp(&name);
    }
    if let Some(id) = apply {
        match app.apply_comp(id) {
            Some(0) => app.message = Some("The layers already look like that".into()),
            Some(n) => app.message = Some(format!("Showing the comp ({n} layer(s) changed)")),
            None => {}
        }
    }
    if let Some(id) = update {
        app.update_comp(id);
    }
    if let Some(id) = update_vis {
        app.update_comp_visibility(id);
    }
    if let Some(id) = delete {
        app.delete_comp(id);
    }
    if let Some((id, name)) = rename {
        app.rename_comp(id, &name);
    }
    app.comps_open = open;
}
