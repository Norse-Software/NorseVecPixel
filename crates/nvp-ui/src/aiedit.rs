//! Changing a picture with an AI service: edit a layer by instruction, fill or erase the selected
//! area, make a layer bigger (upscale) and draw on beyond a layer's edges (extend). What is sent
//! is prepared here (and shown in the confirmation window, see `aiui`); the answer comes back
//! as a NEW layer placed over the part that was sent, so nothing is destroyed. Fill and erase
//! also give that layer a mask made from the selection, so only the selected area is replaced.

use nvp_ai::{AiRequest, EditKind, EditRequest};
use nvp_core::{Command, LayerMask, PlaceImage, SetMask, SetTransform, Transform};

use crate::aiui::{Confirm, JobKind, host_of, rgba_of};
use crate::app::Ui;

/// A picture cut from the page: the picture, where it was (x, y, width, height) and a name.
pub(crate) type Crop = (nvp_io::Rgba8Image, (i32, i32, u32, u32), String);

/// Where the answer goes and what it needs.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct EditPlace {
    pub kind: EditKind,
    /// The part of the page the answer covers: top-left corner and size, in canvas pixels.
    pub origin: (f32, f32),
    pub size: (f32, f32),
    /// The selection at the size that was sent (width, height, values), for fill and erase.
    pub selection: Option<(u32, u32, Vec<u8>)>,
}

/// The longest side sent for each kind of edit (the services take no more).
fn max_side(kind: EditKind) -> u32 {
    match kind {
        // The fast upscaler takes at most about one megapixel.
        EditKind::Upscale => 1000,
        _ => 2048,
    }
}

/// The smallest side the services take.
const MIN_SIDE: u32 = 64;

/// The most a picture may be extended on one side (pixels).
pub(crate) const MAX_EXTEND: u32 = 2000;

fn layer_name(kind: EditKind) -> &'static str {
    match kind {
        EditKind::Instruct => "AI edit",
        EditKind::Inpaint => "AI fill",
        EditKind::Erase => "AI erase",
        EditKind::Upscale => "AI upscale",
        EditKind::Outpaint => "AI extended",
    }
}

impl Ui {
    /// Why the edit cannot be started now, or `Ok`.
    pub(crate) fn edit_blocked(&self, kind: EditKind) -> Result<(), String> {
        if !self.has_document {
            return Err("Open a document first".into());
        }
        match kind {
            EditKind::Inpaint | EditKind::Erase => {
                if self.doc.selection().is_none_or(|s| s.bounds().is_none()) {
                    return Err("Select the area first (marquee, lasso or wand)".into());
                }
            }
            _ => {
                if self.selected.and_then(|id| self.doc.layer(id)).is_none() {
                    return Err("Select a layer first".into());
                }
            }
        }
        Ok(())
    }

    /// The selected layer as it looks on the page (transform and effects), cut to its own
    /// bounds. Returns the picture and its place (x, y, width, height) on the canvas.
    pub(crate) fn layer_crop(&self, flatten_on_white: bool) -> Result<Crop, String> {
        let id = self.selected.ok_or("Select a layer first")?;
        let name = self
            .doc
            .layer(id)
            .ok_or("Select a layer first")?
            .name
            .clone();
        let b = self
            .doc
            .canvas_bounds(id)
            .ok_or("The layer has nothing in it")?;
        let (cw, ch) = self.doc.canvas_size();
        let (x0, y0) = (b.x0.floor().max(0.0) as i32, b.y0.floor().max(0.0) as i32);
        let (x1, y1) = (
            (b.x1.ceil() as i64).clamp(0, i64::from(cw)) as i32,
            (b.y1.ceil() as i64).clamp(0, i64::from(ch)) as i32,
        );
        if x1 <= x0 || y1 <= y0 {
            return Err("The layer is outside the page".into());
        }
        let mut shown = self.doc.clone();
        if let Some(l) = shown.layer_mut(id) {
            l.visible = true;
        }
        let alone = nvp_raster::composite_layers(&shown, &[id]);
        let straight: Vec<[f32; 4]> = alone
            .iter()
            .map(|q| {
                if q[3] <= 1e-6 {
                    [0.0; 4]
                } else {
                    [q[0] / q[3], q[1] / q[3], q[2] / q[3], q[3]]
                }
            })
            .collect();
        let rect = (x0, y0, (x1 - x0) as u32, (y1 - y0) as u32);
        let (w, h, mut px) = nvp_raster::crop_scale(&straight, cw, ch, rect, 1.0, 16384)
            .ok_or("The layer could not be read")?;
        if flatten_on_white {
            nvp_raster::flatten_on_in(&mut px, [255, 255, 255], self.doc.blend_space());
        }
        Ok((rgba_of(w, h, &px), rect, name))
    }

    /// The part of the page around the selection (with some room), as the user sees it, on
    /// white; and the selection over that part. Returns the picture, its place on the canvas
    /// and the selection values for every pixel of it.
    #[allow(clippy::type_complexity)]
    fn selection_crop(
        &self,
    ) -> Result<(nvp_io::Rgba8Image, (i32, i32, u32, u32), Vec<u8>), String> {
        let sel = self.doc.selection().ok_or("Select the area first")?;
        let (bx0, by0, bx1, by1) = sel.bounds().ok_or("The selection is empty")?;
        let (cw, ch) = self.doc.canvas_size();
        let (bw, bh) = (bx1 - bx0, by1 - by0);
        let room = (bw.max(bh) / 4).max(32);
        let grow = |lo: u32, hi: u32, limit: u32| {
            let (mut a, mut b) = (lo.saturating_sub(room), (hi + room).min(limit));
            // At least MIN_SIDE wide, if the canvas allows.
            while b - a < MIN_SIDE && (a > 0 || b < limit) {
                a = a.saturating_sub(1);
                b = (b + 1).min(limit);
            }
            (a, b)
        };
        let (x0, x1) = grow(bx0, bx1, cw);
        let (y0, y1) = grow(by0, by1, ch);
        let (w, h) = (x1 - x0, y1 - y0);
        let page = nvp_raster::composite_document(&self.doc);
        let rect = (x0 as i32, y0 as i32, w, h);
        let (pw, ph, mut px) = nvp_raster::crop_scale(&page, cw, ch, rect, 1.0, 16384)
            .ok_or("The picture could not be read")?;
        nvp_raster::flatten_on_in(&mut px, [255, 255, 255], self.doc.blend_space());
        let mut values = Vec::with_capacity((w * h) as usize);
        for y in y0..y1 {
            for x in x0..x1 {
                values.push(sel.get(x, y));
            }
        }
        Ok((rgba_of(pw, ph, &px), rect, values))
    }

    /// The confirmation for an edit of `kind` with the text in the AI window.
    pub(crate) fn prepare_edit(&mut self, kind: EditKind) -> Option<Confirm> {
        if let Err(e) = self.edit_blocked(kind) {
            self.message = Some(e);
            return None;
        }
        let prompt = self.ai.prompt_text();
        let extend = self.ai.extend;
        match kind {
            EditKind::Instruct | EditKind::Inpaint if prompt.is_empty() => {
                self.message = Some("Write what you want in the text box first".into());
                return None;
            }
            EditKind::Outpaint if extend.iter().all(|v| *v == 0) => {
                self.message = Some("Choose how far to extend (left, right, top, bottom)".into());
                return None;
            }
            _ => {}
        }
        let cap = max_side(kind);
        // The picture, the part of the page it covers, the selection over it, what to say.
        let (picture, rect, selection, what, place) = match kind {
            EditKind::Inpaint | EditKind::Erase => {
                let (pic, rect, values) = match self.selection_crop() {
                    Ok(x) => x,
                    Err(e) => {
                        self.message = Some(e);
                        return None;
                    }
                };
                (
                    pic,
                    rect,
                    Some(values),
                    "the part of the picture around your selection".to_string(),
                    (rect.0 as f32, rect.1 as f32, rect.2 as f32, rect.3 as f32),
                )
            }
            _ => {
                let (pic, rect, name) = match self.layer_crop(false) {
                    Ok(x) => x,
                    Err(e) => {
                        self.message = Some(e);
                        return None;
                    }
                };
                let (x, y, w, h) = (rect.0 as f32, rect.1 as f32, rect.2 as f32, rect.3 as f32);
                let place = if kind == EditKind::Outpaint {
                    let [l, r, u, d] = extend.map(|v| v.min(MAX_EXTEND) as f32);
                    (x - l, y - u, w + l + r, h + u + d)
                } else {
                    (x, y, w, h)
                };
                (pic, rect, None, format!("the layer \"{name}\""), place)
            }
        };
        if picture.width.min(picture.height) < MIN_SIDE {
            self.message = Some(format!(
                "The picture is too small: at least {MIN_SIDE} px on both sides"
            ));
            return None;
        }
        let (pw, ph) = (picture.width, picture.height);
        let (sent, _) = picture.fit_within(cap);
        let png = match nvp_io::encode_png(&sent) {
            Ok(p) => p,
            Err(e) => {
                self.message = Some(format!("The picture could not be prepared: {e}"));
                return None;
            }
        };
        // Masks at the size that was sent: white = change, and the same as transparency.
        let (mask, alpha_mask, sel_sent) = match &selection {
            Some(values) => {
                let grey: Vec<u8> = values.iter().flat_map(|v| [*v, *v, *v, 255]).collect();
                let alpha: Vec<u8> = values.iter().flat_map(|v| [0, 0, 0, 255 - *v]).collect();
                let make = |data: Vec<u8>| nvp_io::Rgba8Image {
                    width: pw,
                    height: ph,
                    data,
                    source_profile: None,
                };
                let (g, _) = make(grey).fit_within(cap);
                let (a, _) = make(alpha).fit_within(cap);
                let (Ok(gp), Ok(ap)) = (nvp_io::encode_png(&g), nvp_io::encode_png(&a)) else {
                    self.message = Some("The mask could not be prepared".into());
                    return None;
                };
                let vals: Vec<u8> = g.data.chunks(4).map(|p| p[0]).collect();
                (Some(gp), Some(ap), Some((g.width, g.height, vals)))
            }
            None => (None, None, None),
        };
        let (small, _) = sent.fit_within(160);
        let preview = egui::ColorImage::from_rgba_unmultiplied(
            [small.width as usize, small.height as usize],
            &small.data,
        );
        let provider_id = self.settings.ai_provider.clone();
        let config = self.ai_config(&provider_id)?;
        let _ = rect;
        Some(Confirm {
            host: host_of(&config.endpoint),
            provider_id,
            config,
            request: AiRequest::Edit(EditRequest {
                kind,
                png,
                mask,
                alpha_mask,
                prompt,
                extend: extend.map(|v| v.min(MAX_EXTEND)),
            }),
            kind: JobKind::Edit(EditPlace {
                kind,
                origin: (place.0, place.1),
                size: (place.2, place.3),
                selection: sel_sent,
            }),
            preview: Some((preview, None)),
            subject: what,
            count: 1,
        })
    }

    /// Puts the answer in the document as a new layer over the part it covers (one undo step).
    pub(crate) fn apply_edit_result(&mut self, place: &EditPlace, answer: &nvp_io::Rgba8Image) {
        let (rw, rh) = (answer.width, answer.height);
        if rw == 0 || rh == 0 {
            self.message = Some("The answer was empty".into());
            return;
        }
        let mut cmds: Vec<Box<dyn Command>> = Vec::new();
        let mut put = PlaceImage::new(layer_name(place.kind), None, (rw, rh), answer.data.clone());
        if let Err(e) = put.apply(&mut self.doc) {
            self.message = Some(format!("The result could not be placed: {e}"));
            return;
        }
        let Some(id) = put.id() else { return };
        cmds.push(Box::new(put));
        // The layer's own pixels cover the part of the page that was sent.
        let t = Transform::scale_about(
            place.size.0 / rw as f32,
            place.size.1 / rh as f32,
            (0.0, 0.0),
        )
        .then(Transform::translate(place.origin.0, place.origin.1));
        let mut set = SetTransform::new(id, t);
        if set.apply(&mut self.doc).is_ok() {
            cmds.push(Box::new(set));
        }
        if let Some((sw, sh, values)) = &place.selection {
            let mut mask = LayerMask::hide_all(rw, rh);
            let t = nvp_core::TILE_SIZE;
            for y in 0..rh {
                let sy = (((y as f32 + 0.5) * *sh as f32 / rh as f32) as u32).min(sh - 1);
                for x in 0..rw {
                    let sx = (((x as f32 + 0.5) * *sw as f32 / rw as f32) as u32).min(sw - 1);
                    let v = values[(sy * sw + sx) as usize];
                    if v > 0 {
                        mask.tile_for_edit((x / t, y / t))[((y % t) * t + x % t) as usize] = v;
                    }
                }
            }
            let mut set = SetMask::new("Mask from selection", id, Some(mask));
            if set.apply(&mut self.doc).is_ok() {
                cmds.push(Box::new(set));
            }
        }
        self.history
            .record(Box::new(nvp_core::Batch::applied("AI edit", cmds)));
        self.select_only(id);
        self.edit_mask = false;
        self.message = Some(format!("\"{}\" is a new layer", layer_name(place.kind)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aiui::Services;
    use nvp_ai::{AiError, Transport};
    use std::sync::Arc;

    /// A service that answers every edit with a 128 x 128 picture and notes where it was asked.
    struct Editor(std::sync::Mutex<Vec<String>>);

    impl Transport for Editor {
        fn send(&self, r: &nvp_ai::HttpRequest) -> Result<nvp_ai::HttpResponse, AiError> {
            self.0.lock().unwrap().push(r.url.clone());
            let png = nvp_io::encode_png(&nvp_io::Rgba8Image {
                width: 128,
                height: 128,
                data: vec![180; 128 * 128 * 4],
                source_profile: None,
            })
            .unwrap();
            Ok(nvp_ai::HttpResponse {
                status: 200,
                body: png,
            })
        }
    }

    fn setup() -> (Ui, Arc<Editor>, nvp_core::LayerId) {
        let mut ui = Ui::demo();
        let editor = Arc::new(Editor(Default::default()));
        ui.ai_services = Services {
            keys: Arc::new(nvp_ai::MemoryKeys::default()),
            net: editor.clone(),
        };
        ui.settings.ai_provider = "stability".into();
        ui.ai_services.keys.set("stability", "k").unwrap();
        let id = ui
            .doc
            .add_layer(None, "Logo", nvp_core::LayerKind::Pixel)
            .unwrap();
        ui.doc
            .pixels_mut(id)
            .unwrap()
            .fill_rect(400, 300, 200, 100, [200, 30, 30, 255]);
        ui.select_only(id);
        (ui, editor, id)
    }

    fn run(ui: &mut Ui, confirm: Confirm) {
        ui.ai_send(confirm);
        for _ in 0..400 {
            if !ui.ai_poll() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    fn upscale_and_extend_cover_the_layers_part_of_the_page_with_a_new_layer() {
        let (mut ui, editor, logo) = setup();
        let layers = ui.doc.walk().len();
        let before = ui.doc.canvas_bounds(logo).unwrap();
        // Upscale: a new layer over exactly the same part of the page.
        let c = ui.prepare_edit(EditKind::Upscale).expect("a confirmation");
        assert!(ui.ai.job.is_none(), "nothing is sent before Send");
        run(&mut ui, c);
        assert_eq!(ui.doc.walk().len(), layers + 1, "{:?}", ui.message);
        let new = ui.selected.unwrap();
        let b = ui.doc.canvas_bounds(new).unwrap();
        for (a, e) in [
            (b.x0, before.x0),
            (b.y0, before.y0),
            (b.x1, before.x1),
            (b.y1, before.y1),
        ] {
            assert!((a - e).abs() < 1.0, "{b:?} vs {before:?}");
        }
        assert!(editor.0.lock().unwrap()[0].ends_with("/upscale/fast"));
        ui.undo();
        assert_eq!(ui.doc.walk().len(), layers);
        // Extend: the new layer reaches beyond the old edges by the chosen amounts.
        ui.select_only(logo);
        ui.ai.extend = [50, 10, 30, 0];
        let c = ui.prepare_edit(EditKind::Outpaint).expect("a confirmation");
        run(&mut ui, c);
        let b = ui.doc.canvas_bounds(ui.selected.unwrap()).unwrap();
        assert!(
            (b.x0 - (before.x0 - 50.0)).abs() < 1.0 && (b.x1 - (before.x1 + 10.0)).abs() < 1.0,
            "{b:?}"
        );
        assert!(
            (b.y0 - (before.y0 - 30.0)).abs() < 1.0 && (b.y1 - before.y1).abs() < 1.0,
            "{b:?}"
        );
        // No extension chosen: refused with a reason.
        ui.select_only(logo);
        ui.ai.extend = [0; 4];
        assert!(ui.prepare_edit(EditKind::Outpaint).is_none());
        assert!(ui.message.clone().unwrap_or_default().contains("extend"));
    }

    #[test]
    fn filling_the_selection_makes_a_masked_layer_over_the_part_around_it() {
        let (mut ui, editor, _) = setup();
        // Nothing selected (the demo has a selection of its own): refused.
        ui.doc.set_selection(None);
        ui.ai.prompt = "a door".into();
        assert!(ui.edit_blocked(EditKind::Inpaint).is_err());
        let (cw, ch) = ui.doc.canvas_size();
        ui.doc
            .set_selection(Some(nvp_core::TiledMask::rect(cw, ch, 500, 300, 700, 420)));
        assert!(ui.edit_blocked(EditKind::Inpaint).is_ok());
        let layers = ui.doc.walk().len();
        let c = ui.prepare_edit(EditKind::Inpaint).expect("a confirmation");
        match &c.request {
            AiRequest::Edit(e) => {
                assert!(e.mask.is_some() && e.alpha_mask.is_some() && e.prompt == "a door");
                let sent = nvp_io::decode_image_bytes(&e.png, 100_000_000).unwrap();
                let mask =
                    nvp_io::decode_image_bytes(e.mask.as_ref().unwrap(), 100_000_000).unwrap();
                assert_eq!(
                    (sent.width, sent.height),
                    (mask.width, mask.height),
                    "the same size"
                );
                assert!(sent.width >= 64 && sent.data.chunks(4).all(|p| p[3] == 255));
                // The mask is white inside the selection and black outside it.
                let centre = ((mask.height / 2) * mask.width + mask.width / 2) as usize * 4;
                assert_eq!(mask.data[centre], 255);
                assert_eq!(mask.data[0], 0);
            }
            other => panic!("{other:?}"),
        }
        run(&mut ui, c);
        assert_eq!(ui.doc.walk().len(), layers + 1, "{:?}", ui.message);
        let new = ui.selected.unwrap();
        let mask = ui
            .doc
            .mask(new)
            .expect("the selection became the layer's mask");
        assert_eq!((mask.width(), mask.height()), (128, 128));
        assert_eq!(mask.value(64, 64), 255);
        assert_eq!(mask.value(1, 1), 0);
        assert!(editor.0.lock().unwrap()[0].ends_with("/edit/inpaint"));
        // The page itself is untouched: the fill is a layer. One Undo removes it with its mask.
        ui.undo();
        assert_eq!(ui.doc.walk().len(), layers);
    }
}
