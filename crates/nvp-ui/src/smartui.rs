//! Smart objects in the program (see `nvp_core::smart`): converting layers, editing the contents
//! in a tab of their own, replacing them from a file, exporting them, rasterising.
//!
//! Editing the contents: the embedded document opens in a NEW TAB that remembers which tab and
//! layer it came from (`TabLink`). Saving that tab (Ctrl+S) or Layer > Update Smart Object puts
//! the edited document back into the smart object as one undo step in the parent document; the
//! contents tab then counts as saved, so closing it asks nothing.

use std::path::Path;

use nvp_core::{
    AddSmartLayer, Command, Document, LayerId, LayerKind, RasteriseSmart, RemoveLayer, SetSmart,
    SmartObject, SmartSource, TiledImage,
};

use crate::app::{FileAction, Ui};

/// Which smart object a contents tab belongs to.
#[derive(Clone, Debug, PartialEq)]
pub struct SmartLink {
    /// The tab of the document holding the smart object (`TabLink::uid`).
    pub parent: u64,
    pub layer: LayerId,
    /// The smart object layer's name, for the tab and messages.
    pub name: String,
}

/// Per document: a number that identifies its tab, and the smart object it is the contents of.
#[derive(Clone, Debug, Default)]
pub struct TabLink {
    pub uid: u64,
    pub link: Option<SmartLink>,
}

/// Program-wide smart object state.
#[derive(Debug, Default)]
pub struct SmartState {
    /// The last tab number handed out.
    pub last_uid: u64,
    /// The smart object a file dialog (Replace / Export Contents) was opened for.
    pub file_target: Option<LayerId>,
}

/// What a smart object made of a file holds: a `.nvp` file gives a document, anything else a
/// picture at full depth.
pub fn smart_from_file(path: &Path) -> Result<SmartObject, String> {
    let name = path.file_name().map_or_else(
        || "Contents".to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if ext == "nvp" {
        let doc = crate::guardio::read("import.nvp", path, || nvp_io::nvp::load(path))?;
        return nvp_raster::smart_object(name, doc).map_err(|e| e.to_string());
    }
    let side = nvp_core::MAX_SMART_SIDE;
    let picture = if ext == "svg" || ext == "svgz" {
        let img = crate::guardio::read_svg_picture(path, None)?;
        let mut t = TiledImage::new(img.width, img.height);
        t.blit_rgba8(0, 0, img.width, img.height, &img.data);
        t
    } else {
        use crate::isolate::Picture;
        match crate::guardio::read_picture(path, side, true)? {
            Picture::Float(f) => {
                let mut t = TiledImage::new_float(f.width, f.height);
                t.blit_rgba32f(0, 0, f.width, f.height, &f.data);
                t
            }
            Picture::Deep(d) => {
                let mut t = TiledImage::new_deep(d.width, d.height);
                t.blit_rgba16(0, 0, d.width, d.height, &d.data);
                t
            }
            Picture::Plain(img) => {
                let mut t = TiledImage::new(img.width, img.height);
                t.blit_rgba8(0, 0, img.width, img.height, &img.data);
                t
            }
        }
    };
    SmartObject::from_picture(name, picture).map_err(|e| e.to_string())
}

/// A document holding a smart object's contents: the embedded document, or for a picture a
/// document of the picture's size with the picture as its one layer.
pub fn contents_document(obj: &SmartObject, dpi: f64) -> Document {
    match obj.source() {
        SmartSource::Document(d) => (**d).clone(),
        SmartSource::Picture(p) => {
            let mut doc = Document::new(p.width(), p.height(), dpi);
            doc.set_depth(p.depth());
            if let Ok(id) = doc.add_layer(None, obj.name.clone(), LayerKind::Pixel)
                && let Some(px) = doc.pixels_mut(id)
            {
                *px = (**p).clone();
            }
            doc
        }
    }
}

/// A smart object's picture as linear straight-alpha pixels (for writing it to a file).
fn linear_pixels(img: &TiledImage) -> Vec<[f32; 4]> {
    let (w, h) = (img.width(), img.height());
    let mut out = Vec::with_capacity((w as usize) * (h as usize));
    let deep = img.is_deep() || img.is_float();
    for y in 0..h {
        for x in 0..w {
            out.push(if deep {
                img.pixel_f32(x, y)
            } else {
                nvp_color::rgba8_to_linear(img.pixel(x, y))
            });
        }
    }
    out
}

impl Ui {
    /// The selected layer when it is a smart object.
    pub fn selected_smart(&self) -> Option<LayerId> {
        self.selected.filter(|&id| self.doc.smart(id).is_some())
    }

    /// Makes the selected layers one smart object (one undo step). A single plain pixel layer
    /// becomes a picture smart object that keeps its place, transform, look and mask; anything
    /// else becomes an embedded document of the canvas's size holding copies of the layers.
    pub fn convert_to_smart(&mut self) -> Option<LayerId> {
        let ids = self.top_level_selection();
        self.convert_layers_to_smart(&ids, None)
    }

    /// `convert_to_smart` for the given layers; `name` names the new layer.
    pub fn convert_layers_to_smart(
        &mut self,
        ids: &[LayerId],
        name: Option<&str>,
    ) -> Option<LayerId> {
        if ids.is_empty() {
            self.message = Some("Select the layers to make a smart object of".into());
            return None;
        }
        if let Some(l) = ids
            .iter()
            .filter_map(|&i| self.doc.layer(i))
            .find(|l| l.locked)
        {
            self.message = Some(format!("\"{}\" is locked", l.name));
            return None;
        }
        self.settle();
        let order = self.doc.walk();
        let top = *ids
            .iter()
            .max_by_key(|id| order.iter().position(|o| o == *id))?;
        let top_layer = self.doc.layer(top)?.clone();
        let parent = top_layer.parent;
        let siblings: Vec<LayerId> = match parent {
            Some(p) => self.doc.layer(p).map(|l| l.children.clone())?,
            None => self.doc.roots().to_vec(),
        };
        let index = siblings.iter().position(|&s| s == top)? + 1;
        let single_plain = ids.len() == 1
            && top_layer.kind == LayerKind::Pixel
            && self.doc.text(top).is_none()
            && self.doc.vector(top).is_none()
            && self.doc.table(top).is_none()
            && self.doc.imageframe(top).is_none();
        let name = match name {
            Some(n) => n.to_string(),
            None if ids.len() == 1 => top_layer.name.clone(),
            None => "Smart Object".to_string(),
        };
        let made = if single_plain {
            let pixels = self.doc.pixels(top)?.clone();
            SmartObject::from_picture(top_layer.name.clone(), pixels).map(|o| {
                AddSmartLayer::new(parent, name.clone(), o)
                    .at(index)
                    .like(top_layer.clone(), self.doc.mask(top).cloned())
            })
        } else {
            // The embedded canvas is cut to what the layers cover and the new layer is moved
            // by the same amount, so nothing changes place. (Not inside a moved group: the
            // layers' places are worked out on the canvas.)
            let plain_parent = parent
                .is_none_or(|p| self.doc.effective_transform(p) == nvp_core::Transform::IDENTITY);
            if plain_parent {
                nvp_raster::smart_from_layers_trimmed(&self.doc, ids, name.clone()).map(
                    |(o, (x, y))| {
                        AddSmartLayer::new(parent, name, o)
                            .at(index)
                            .with_transform(nvp_core::Transform::translate(x as f32, y as f32))
                    },
                )
            } else {
                nvp_raster::smart_from_layers(&self.doc, ids, name.clone())
                    .map(|o| AddSmartLayer::new(parent, name, o).at(index))
            }
        };
        let add = match made {
            Ok(a) => a,
            Err(e) => {
                self.message = Some(format!("Cannot make a smart object: {e}"));
                return None;
            }
        };
        let mut done: Vec<Box<dyn Command>> = Vec::new();
        let mut add = Box::new(add);
        if let Err(e) = add.apply(&mut self.doc) {
            self.message = Some(format!("Cannot make a smart object: {e}"));
            return None;
        }
        let new = add.result()?;
        done.push(add);
        for &id in ids {
            let mut r: Box<dyn Command> = Box::new(RemoveLayer::new(id));
            match r.apply(&mut self.doc) {
                Ok(()) => done.push(r),
                Err(e) => {
                    for c in done.iter_mut().rev() {
                        let _ = c.revert(&mut self.doc);
                    }
                    self.message = Some(format!("Cannot make a smart object: {e}"));
                    return None;
                }
            }
        }
        self.history.record(Box::new(nvp_core::Batch::applied(
            "Convert to smart object",
            done,
        )));
        self.select_only(new);
        Some(new)
    }

    /// Opens the contents of the selected smart object in a tab of their own.
    pub fn edit_smart_contents(&mut self) {
        let Some(id) = self.selected_smart() else {
            self.message = Some("Select a smart object first".into());
            return;
        };
        self.edit_smart_contents_of(id);
    }

    /// Opens the contents of smart object `id` in a tab of their own (or goes to the tab that
    /// already shows them).
    pub fn edit_smart_contents_of(&mut self, id: LayerId) {
        let Some(obj) = self.doc.smart(id).cloned() else {
            self.message = Some("That layer is not a smart object".into());
            return;
        };
        let parent = self.smart_tab.uid;
        let name = self
            .doc
            .layer(id)
            .map_or_else(|| obj.name.clone(), |l| l.name.clone());
        let link = SmartLink {
            parent,
            layer: id,
            name: name.clone(),
        };
        if let Some(tab) =
            (0..self.docs.len()).find(|&i| self.tab_link(i).link.as_ref() == Some(&link))
        {
            self.switch_to(tab);
            return;
        }
        let doc = contents_document(&obj, self.doc.dpi);
        // Never replace the document that holds the smart object: always a new tab.
        self.pristine = false;
        self.replace_document(doc, None);
        self.smart_tab.link = Some(link);
        self.message = Some(format!(
            "Editing the contents of \"{name}\": Save (Ctrl+S) or Layer > Update Smart Object puts \
             them back"
        ));
    }

    /// The tab link of tab `index`.
    pub(crate) fn tab_link(&self, index: usize) -> TabLink {
        if index == self.active {
            self.smart_tab.clone()
        } else {
            self.docs
                .get(index)
                .and_then(|s| s.saved.as_ref())
                .map(|t| t.smart_tab.clone())
                .unwrap_or_default()
        }
    }

    /// Whether the open tab holds the contents of a smart object.
    pub fn is_smart_contents(&self) -> bool {
        self.smart_tab.link.is_some()
    }

    /// Puts the document of this contents tab back into its smart object (one undo step in the
    /// parent document). The contents tab stays open and counts as saved.
    pub fn update_smart_object(&mut self) -> Result<String, String> {
        let link = self
            .smart_tab
            .link
            .clone()
            .ok_or("This tab is not the contents of a smart object")?;
        self.settle();
        let parent = (0..self.docs.len())
            .find(|&i| i != self.active && self.tab_link(i).uid == link.parent)
            .ok_or("The document that holds this smart object is closed")?;
        let obj = nvp_raster::smart_object(link.name.clone(), self.doc.clone())
            .map_err(|e| e.to_string())?;
        let here = self.active;
        self.switch_to(parent);
        let result = if self.doc.smart(link.layer).is_some() {
            self.history
                .execute(Box::new(SetSmart::new(link.layer, obj)), &mut self.doc)
                .map_err(|e| e.to_string())
        } else {
            Err(format!("\"{}\" is no longer a smart object", link.name))
        };
        self.switch_to(here);
        result?;
        self.mark_clean();
        Ok(format!("Updated the smart object \"{}\"", link.name))
    }

    /// Replaces the contents of smart object `id` with a picture or `.nvp` file (one undo step).
    pub fn replace_smart_contents(&mut self, id: LayerId, path: &Path) -> Result<String, String> {
        if self.doc.smart(id).is_none() {
            return Err("that layer is not a smart object".into());
        }
        let obj = self.smart_from_path(path)?;
        self.history
            .execute(Box::new(SetSmart::new(id, obj)), &mut self.doc)
            .map_err(|e| e.to_string())?;
        Ok(format!("Replaced the contents with {}", path.display()))
    }

    /// Adds a picture or `.nvp` file as a new smart object, centred on the canvas and scaled
    /// down to fit when it is larger (one undo step).
    pub fn place_smart_file(&mut self, path: &Path) -> Result<LayerId, String> {
        let obj = self.smart_from_path(path)?;
        let (w, h) = obj.native_size();
        let (cw, ch) = self.doc.canvas_size();
        let scale = (cw as f32 / w as f32).min(ch as f32 / h as f32).min(1.0);
        let tx = ((cw as f32 - w as f32 * scale) / 2.0).round();
        let ty = ((ch as f32 - h as f32 * scale) / 2.0).round();
        let t = nvp_core::Transform::scale_about(scale, scale, (0.0, 0.0))
            .then(nvp_core::Transform::translate(tx, ty));
        let parent = self
            .selected
            .and_then(|id| self.doc.layer(id))
            .filter(|l| l.kind.is_container())
            .map(|l| l.id);
        let name = path.file_stem().map_or_else(
            || "Smart Object".into(),
            |s| s.to_string_lossy().into_owned(),
        );
        let mut add = AddSmartLayer::new(parent, name, obj).with_transform(t);
        add.apply(&mut self.doc).map_err(|e| e.to_string())?;
        let id = add.result().ok_or("the layer was not made")?;
        self.history.record(Box::new(add));
        self.select_only(id);
        Ok(id)
    }

    /// What a smart object made of `path` holds (`smart_from_file`), except that an SVG drawing
    /// becomes an embedded document of its shapes at the drawing's own size, so the smart object
    /// draws it again sharp when it is enlarged (`Ui::transform_command`). A drawing that
    /// cannot be read as shapes falls back to a picture.
    pub fn smart_from_path(&mut self, path: &Path) -> Result<SmartObject, String> {
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if (ext == "svg" || ext == "svgz")
            && let Some(obj) = self.smart_svg_document(path)
        {
            return Ok(obj);
        }
        smart_from_file(path)
    }

    /// An SVG drawing as a smart object holding a document of its layers (`None` when it cannot
    /// be read as shapes or holds nothing).
    fn smart_svg_document(&mut self, path: &Path) -> Option<SmartObject> {
        let found = crate::guardio::read_svg_shapes(path).ok()?;
        let (w, h) = found.size;
        if w == 0 || h == 0 || w > nvp_core::MAX_SMART_SIDE || h > nvp_core::MAX_SMART_SIDE {
            return None;
        }
        let mut inner = Document::new(w, h, self.doc.dpi);
        // The drawing is built by the ordinary SVG import, into the new document.
        std::mem::swap(&mut self.doc, &mut inner);
        let built = self.build_svg(found, None, crate::svgimport::Place::HERE);
        std::mem::swap(&mut self.doc, &mut inner);
        let built = built.ok()?;
        if built.top.is_empty() {
            return None;
        }
        let name = path.file_name().map_or_else(
            || "Contents".to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        nvp_raster::smart_object(name, inner).ok()
    }

    /// Writes the contents of smart object `id` to a file: a `.nvp` file gets the embedded
    /// document (a picture becomes a one-layer document), any picture format the picture.
    pub fn export_smart_contents(&mut self, id: LayerId, path: &Path) -> Result<String, String> {
        let obj = self
            .doc
            .smart(id)
            .cloned()
            .ok_or("that layer is not a smart object")?;
        let is_nvp = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("nvp"));
        if is_nvp {
            nvp_io::nvp::save(path, &contents_document(&obj, self.doc.dpi))
                .map_err(|e| e.to_string())?;
        } else {
            let pic = obj.picture();
            let options = nvp_io::ExportOptions {
                sixteen_bit: pic.is_deep() || pic.is_float(),
                float32: pic.is_float(),
                blend: self.doc.blend_space(),
                ..nvp_io::ExportOptions::default()
            };
            // Written next to the target and renamed over it, like every other export: a half
            // file never replaces the old one, and a link at the target is replaced, not followed.
            let pixels = linear_pixels(pic);
            let (w, h) = (pic.width(), pic.height());
            crate::guardio::write_part("export.image", path, |tmp| {
                nvp_io::write_image_linear_with(tmp, w, h, &pixels, &options)
            })?;
        }
        Ok(format!("Exported the contents to {}", path.display()))
    }

    /// Turns smart object `id` into a plain pixel layer that still holds the contents at their
    /// own size (the layer keeps its transform). Used before painting on it.
    pub fn rasterise_smart(&mut self, id: LayerId) -> bool {
        if self.doc.smart(id).is_none() {
            return false;
        }
        self.history
            .execute(Box::new(RasteriseSmart::new(id)), &mut self.doc)
            .is_ok()
    }

    /// Layer > Rasterise Smart Object: a plain pixel layer at the size it is shown (its own
    /// transform baked in when nothing stands in the way), as one undo step.
    pub fn rasterise_smart_object(&mut self, id: LayerId) -> bool {
        let Some(obj) = self.doc.smart(id).cloned() else {
            self.message = Some("Select a smart object first".into());
            return false;
        };
        let Some(layer) = self.doc.layer(id).cloned() else {
            return false;
        };
        let mut cmds: Vec<Box<dyn Command>> = vec![Box::new(RasteriseSmart::new(id))];
        let parents_plain = layer
            .parent
            .is_none_or(|p| self.doc.effective_transform(p).is_identity());
        if !layer.transform.is_identity() && layer.warp.is_none() && parents_plain {
            let (w, h) = self.doc.canvas_size();
            let t = layer.transform;
            let mut pic = (**obj.picture()).clone();
            pic.set_depth(self.doc.depth());
            let pixels = nvp_raster::bake_transform_with_in(
                &pic,
                t,
                w,
                h,
                self.settings.resampling,
                self.doc.blend_space(),
            );
            let mask = self
                .doc
                .mask(id)
                .map(|m| nvp_raster::bake_mask_transform(m, t, w, h));
            cmds.push(Box::new(nvp_core::BakeTransform::new(id, pixels, mask)));
        }
        let before = self.history.len();
        self.exec_batch("Rasterise smart object", cmds);
        self.history.len() > before
    }

    /// Asks for a file for Replace Contents / Export Contents of the selected smart object.
    pub fn ask_smart_file(&mut self, action: FileAction) {
        let Some(id) = self.selected_smart() else {
            self.message = Some("Select a smart object first".into());
            return;
        };
        self.smart.file_target = Some(id);
        self.ask_for_path(action);
    }

    /// A file was chosen for a smart object action.
    pub fn smart_file_chosen(&mut self, action: FileAction, path: &Path) -> Result<String, String> {
        match action {
            FileAction::PlaceSmart => self
                .place_smart_file(path)
                .map(|_| format!("Placed {} as a smart object", path.display())),
            FileAction::ReplaceSmart | FileAction::ExportSmart => {
                let id = self
                    .smart
                    .file_target
                    .take()
                    .filter(|&id| self.doc.smart(id).is_some())
                    .ok_or("the smart object is gone")?;
                if action == FileAction::ReplaceSmart {
                    self.replace_smart_contents(id, path)
                } else {
                    self.export_smart_contents(id, path)
                }
            }
            _ => Err("not a smart object action".into()),
        }
    }

    /// A number for a new tab.
    pub(crate) fn next_tab_uid(&mut self) -> u64 {
        self.smart.last_uid += 1;
        self.smart.last_uid
    }
}

/// Layer > Smart Object.
pub fn layer_menu(ui: &mut egui::Ui, app: &mut Ui) {
    use egui::Button;
    ui.menu_button("Smart Object", |ui| {
        let has_doc = app.has_document;
        let can_convert = has_doc && !app.top_level_selection().is_empty();
        let smart = app.selected_smart();
        if ui
            .add_enabled(can_convert, Button::new("Convert to Smart Object"))
            .on_hover_text(
                "The selected layers become one smart object: scale and filter it without \
                 losing anything",
            )
            .clicked()
        {
            app.convert_to_smart();
            ui.close();
        }
        if ui
            .add_enabled(has_doc, Button::new("Place as Smart Object..."))
            .on_hover_text("Adds a picture or a .nvp document as a smart object")
            .clicked()
        {
            app.ask_for_path(FileAction::PlaceSmart);
            ui.close();
        }
        ui.separator();
        if ui
            .add_enabled(smart.is_some(), Button::new("Edit Contents"))
            .on_hover_text("Opens the contents in a tab of their own")
            .clicked()
        {
            app.edit_smart_contents();
            ui.close();
        }
        if ui
            .add_enabled(app.is_smart_contents(), Button::new("Update Smart Object"))
            .on_hover_text("Puts the contents of this tab back into their smart object (Ctrl+S)")
            .clicked()
        {
            let r = app.update_smart_object();
            app.message = Some(r.unwrap_or_else(|e| format!("Update failed: {e}")));
            ui.close();
        }
        if ui
            .add_enabled(smart.is_some(), Button::new("Replace Contents..."))
            .on_hover_text("Takes the contents from a picture or a .nvp document")
            .clicked()
        {
            app.ask_smart_file(FileAction::ReplaceSmart);
            ui.close();
        }
        if ui
            .add_enabled(smart.is_some(), Button::new("Export Contents..."))
            .on_hover_text("Writes the contents to a .nvp document or a picture")
            .clicked()
        {
            app.ask_smart_file(FileAction::ExportSmart);
            ui.close();
        }
        if ui
            .add_enabled(smart.is_some(), Button::new("Rasterise Smart Object"))
            .on_hover_text("Turns it into ordinary pixels at the size it is shown")
            .clicked()
            && let Some(id) = smart
        {
            app.rasterise_smart_object(id);
            ui.close();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_core::Transform;

    fn scratch(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("nvp-smartui-{}-{name}", std::process::id()))
    }

    fn doc_with_two_layers() -> (Ui, LayerId, LayerId) {
        let mut ui = Ui::new();
        let mut doc = Document::new(120, 80, 72.0);
        let a = doc.add_layer(None, "a", LayerKind::Pixel).unwrap();
        doc.pixels_mut(a)
            .unwrap()
            .fill_rect(10, 10, 40, 30, [200, 0, 0, 255]);
        let b = doc.add_layer(None, "b", LayerKind::Pixel).unwrap();
        doc.pixels_mut(b)
            .unwrap()
            .fill_rect(30, 20, 40, 30, [0, 0, 200, 255]);
        ui.create_document(doc);
        (ui, a, b)
    }

    #[test]
    fn converting_layers_makes_one_smart_object_and_undoes_in_one_step() {
        let (mut ui, a, b) = doc_with_two_layers();
        let before = nvp_raster::composite_document(&ui.doc);
        ui.select_layers(&[a, b], false);
        let s = ui.convert_to_smart().unwrap();
        assert_eq!(ui.doc.roots(), &[s]);
        assert_eq!(ui.doc.smart(s).unwrap().kind_name(), "document");
        let after = nvp_raster::composite_document(&ui.doc);
        assert_eq!(before, after);
        ui.undo();
        assert_eq!(ui.doc.roots(), &[a, b]);
        ui.redo();
        assert_eq!(ui.doc.roots(), &[s]);
    }

    #[test]
    fn converting_several_layers_cuts_the_embedded_canvas_to_the_content() {
        let (mut ui, a, b) = doc_with_two_layers();
        let before = nvp_raster::composite_document(&ui.doc);
        ui.select_layers(&[a, b], false);
        let s = ui.convert_to_smart().unwrap();
        // The layers cover (10,10)..(70,50): a 60 x 40 canvas, and the layer sits at (10, 10).
        assert_eq!(ui.doc.smart(s).unwrap().native_size(), (60, 40));
        assert_eq!(
            ui.doc.layer(s).unwrap().transform,
            Transform::translate(10.0, 10.0)
        );
        assert_eq!(
            nvp_raster::composite_document(&ui.doc),
            before,
            "nothing moved"
        );
        // Layers with an adjustment keep the whole canvas (it acts on all of it).
        ui.undo();
        ui.select_only(a);
        ui.add_adjustment("exposure");
        let adj = ui.selected.unwrap();
        let ids = [a, adj];
        assert!(nvp_raster::smart_content_rect(&ui.doc, &ids).is_none());
    }

    #[test]
    fn smart_objects_can_be_warped_and_the_warp_cannot_be_applied_on_them() {
        let (mut ui, a, _) = doc_with_two_layers();
        ui.select_only(a);
        let s = ui.convert_to_smart().unwrap();
        assert_eq!(ui.warp_layer(true), Some(s));
        ui.start_warp(s, false);
        assert!(ui.doc.warp(s).is_some(), "{:?}", ui.message);
        let flat = nvp_raster::composite_document(&ui.doc);
        let mut w = ui.doc.warp(s).cloned().unwrap();
        w.set_handle(0, [20.0, 14.0]);
        ui.exec(nvp_core::SetWarp::new(s, Some(w)));
        assert_ne!(
            nvp_raster::composite_document(&ui.doc),
            flat,
            "the picture is warped"
        );
        assert_eq!(ui.doc.layer(s).unwrap().kind, LayerKind::Embedded);
        assert!(!ui.apply_warp(s));
        assert!(
            ui.message
                .as_deref()
                .is_some_and(|m| m.contains("Rasterise"))
        );
        ui.reset_warp(s);
        assert_eq!(nvp_raster::composite_document(&ui.doc), flat);
    }

    #[test]
    fn a_single_pixel_layer_becomes_a_picture_and_keeps_its_place() {
        let (mut ui, a, _) = doc_with_two_layers();
        ui.doc.layer_mut(a).unwrap().transform = Transform::translate(5.0, 3.0);
        ui.doc.layer_mut(a).unwrap().opacity = 0.5;
        ui.select_only(a);
        let s = ui.convert_to_smart().unwrap();
        assert_eq!(ui.doc.smart(s).unwrap().kind_name(), "picture");
        let l = ui.doc.layer(s).unwrap();
        assert_eq!(l.transform, Transform::translate(5.0, 3.0));
        assert_eq!(l.opacity, 0.5);
        assert_eq!(l.name, "a");
        assert_eq!(ui.doc.walk().first(), Some(&s), "it stays below b");
    }

    #[test]
    fn editing_the_contents_in_a_tab_updates_the_parent_in_one_step() {
        let (mut ui, a, b) = doc_with_two_layers();
        ui.select_layers(&[a, b], false);
        let s = ui.convert_to_smart().unwrap();
        let parent_tab = ui.active;
        let steps = ui.history.len();
        ui.edit_smart_contents();
        assert_ne!(ui.active, parent_tab);
        assert!(ui.is_smart_contents());
        assert_eq!(ui.doc.walk().len(), 2);
        // Change the contents: hide one layer.
        let inner = ui.doc.walk()[1];
        ui.exec(nvp_core::SetVisible::new(inner, false));
        assert!(ui.is_dirty());
        // Saving the contents tab puts them back instead of asking for a file.
        ui.save();
        assert!(!ui.is_dirty(), "{:?}", ui.message);
        assert!(ui.is_smart_contents());
        ui.switch_to(parent_tab);
        assert_eq!(ui.history.len(), steps + 1);
        let pic = ui.doc.smart(s).unwrap().picture();
        assert_eq!(pic.pixel(50, 30)[3], 0, "the blue layer is hidden now");
        assert_eq!(pic.pixel(5, 5), [200, 0, 0, 255]);
        ui.undo();
        assert_eq!(ui.doc.smart(s).unwrap().picture().pixel(50, 30)[3], 255);
        // Asking again goes to the open contents tab.
        let tabs = ui.docs.len();
        ui.select_only(s);
        ui.edit_smart_contents();
        assert_eq!(ui.docs.len(), tabs);
        assert!(ui.is_smart_contents());
        // Closing with unsaved changes and choosing Save updates the parent, then closes.
        let inner = ui.doc.walk()[0];
        ui.exec(nvp_core::SetVisible::new(inner, false));
        ui.request(crate::app::Request::Close);
        assert_eq!(ui.confirm, Some(crate::app::Request::Close));
        ui.confirm = None;
        ui.after_save = Some(crate::app::Request::Close);
        ui.save();
        assert_eq!(ui.docs.len(), tabs - 1);
        assert!(!ui.is_smart_contents());
        assert_eq!(ui.doc.smart(s).unwrap().picture().pixel(5, 5)[3], 0);
    }

    #[test]
    fn replacing_exporting_placing_and_rasterising() {
        let (mut ui, a, _) = doc_with_two_layers();
        ui.select_only(a);
        let s = ui.convert_to_smart().unwrap();
        // A picture file replaces the contents.
        let png = scratch("pic.png");
        nvp_io::write_image_linear(&png, 16, 8, &[[0.0, 1.0, 0.0, 1.0]; 16 * 8]).unwrap();
        ui.replace_smart_contents(s, &png).unwrap();
        assert_eq!(ui.doc.smart(s).unwrap().native_size(), (16, 8));
        ui.undo();
        assert_eq!(ui.doc.smart(s).unwrap().native_size(), (120, 80));
        // Exported as a document and as a picture.
        let nvp = scratch("contents.nvp");
        ui.export_smart_contents(s, &nvp).unwrap();
        let back = nvp_io::nvp::load(&nvp).unwrap();
        assert_eq!(back.canvas_size(), (120, 80));
        let out = scratch("contents.png");
        ui.export_smart_contents(s, &out).unwrap();
        assert_eq!(nvp_io::read_image(&out).unwrap().width, 120);
        // A document file placed as a smart object.
        let placed = ui.place_smart_file(&nvp).unwrap();
        assert_eq!(ui.doc.smart(placed).unwrap().kind_name(), "document");
        // Rasterised at the size shown.
        ui.doc.layer_mut(s).unwrap().transform = Transform::scale_about(0.5, 0.5, (0.0, 0.0));
        assert!(ui.rasterise_smart_object(s));
        assert_eq!(ui.doc.layer(s).unwrap().kind, LayerKind::Pixel);
        assert!(ui.doc.layer(s).unwrap().transform.is_identity());
        assert_eq!(ui.doc.pixels(s).unwrap().pixel(8, 8), [200, 0, 0, 255]);
        ui.undo();
        assert_eq!(ui.doc.layer(s).unwrap().kind, LayerKind::Embedded);
        for p in [png, nvp, out] {
            let _ = std::fs::remove_file(p);
        }
    }

    #[test]
    fn a_filter_on_a_smart_object_stays_a_separate_editable_layer() {
        let (mut ui, a, _) = doc_with_two_layers();
        ui.select_only(a);
        let s = ui.convert_to_smart().unwrap();
        ui.select_only(s);
        ui.add_filter("gaussian_blur");
        let f = ui.selected.unwrap();
        assert_eq!(ui.doc.layer(f).unwrap().kind, LayerKind::LiveFilter);
        let group = ui.doc.layer(f).unwrap().parent.unwrap();
        assert_eq!(ui.doc.layer(group).unwrap().children, vec![s, f]);
        assert!(ui.doc.layer(group).unwrap().name.contains("smart filters"));
        assert!(ui.doc.smart(s).is_some(), "the smart object is untouched");
    }
}
