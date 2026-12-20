//! Chains of text frames: linking a frame to the next one, making a new linked frame, and
//! cutting a chain. Each of these is one undo step that also draws every frame of the chains it
//! touches again (a linked frame shows the part of the text that the one before it could not).

use nvp_core::{
    AddTextLayer, Command, LayerId, ReframeStories, SetText, TextData, TiledImage, Transform,
};

use crate::app::Ui;

impl Ui {
    /// Does the story of text layer `id` not fit its frames? For linked frames the whole chain
    /// counts: the text only overflows when it runs out of room in the LAST frame.
    pub fn story_overflows(&self, id: LayerId) -> bool {
        let Some(lib) = self.fonts.get() else {
            return false;
        };
        let Some((_, data)) = self.doc.text_part(id) else {
            return false;
        };
        let (frames, which) = self.doc.chain_frames(id);
        let refs: Vec<&nvp_core::FrameData> = frames.iter().collect();
        nvp_text::render_chain(lib, &self.doc.rendered_text(id, &data), &refs, which)
            .is_ok_and(|r| r.overflow)
    }

    /// The pictures of every frame of the chains that `roots` belong to, as they are in the
    /// document now: (layer, its text, picture, the layer's transform).
    fn render_chains(
        &self,
        roots: &[LayerId],
    ) -> Result<Vec<(LayerId, TextData, TiledImage, Transform)>, String> {
        let Some(lib) = self.fonts.get() else {
            return Err("The fonts are still loading".into());
        };
        let mut seen: Vec<LayerId> = Vec::new();
        let mut out = Vec::new();
        for &root in roots {
            let ids = self.doc.chain_of(root);
            if ids.is_empty() || seen.contains(&ids[0]) {
                continue;
            }
            seen.push(ids[0]);
            let (frames, _) = self.doc.chain_frames(root);
            let refs: Vec<&nvp_core::FrameData> = frames.iter().collect();
            let Some(data) = self.doc.text(root).cloned() else {
                continue;
            };
            let pictures = nvp_text::render_all(lib, &self.doc.rendered_text(root, &data), &refs)
                .map_err(|e| e.to_string())?;
            for (id, r) in ids.into_iter().zip(pictures) {
                let mut img = TiledImage::new(r.width, r.height);
                img.blit_rgba8(0, 0, r.width, r.height, &r.rgba);
                let t = self
                    .doc
                    .layer(id)
                    .map_or(Transform::IDENTITY, |l| l.transform);
                out.push((id, data.clone(), img, t));
            }
        }
        Ok(out)
    }

    /// Runs `structural` (commands that change how frames are chained) together with a fresh
    /// picture for every frame they touch, as one undo step.
    fn exec_reframe(
        &mut self,
        label: &'static str,
        mut structural: Vec<Box<dyn Command>>,
        roots: &[LayerId],
    ) {
        // Try it out to learn what the pictures will be, then put everything back and run it
        // for real.
        let mut applied = 0;
        let mut failure = None;
        for c in structural.iter_mut() {
            match c.apply(&mut self.doc) {
                Ok(()) => applied += 1,
                Err(e) => {
                    failure = Some(e.to_string());
                    break;
                }
            }
        }
        let pictures = if failure.is_none() {
            self.render_chains(roots)
        } else {
            Err(failure.clone().unwrap_or_default())
        };
        for c in structural[..applied].iter_mut().rev() {
            let _ = c.revert(&mut self.doc);
        }
        match pictures {
            Ok(pictures) => {
                for (id, data, img, t) in pictures {
                    structural.push(Box::new(SetText::edit(id, data, img, t)));
                }
                self.exec_batch(label, structural);
            }
            Err(e) => self.message = Some(e),
        }
    }

    /// Makes `target` (an empty fixed frame) the frame the text of `from` flows into next.
    pub fn link_frames(&mut self, from: LayerId, target: LayerId) {
        let Some(from) = self.settle_frame(from) else {
            return;
        };
        let target = self.doc.frame(target).map_or(target, |_| target);
        match ReframeStories::link(&self.doc, target, from) {
            Ok(cmd) => self.exec_reframe("Link text frames", vec![Box::new(cmd)], &[from]),
            Err(e) => self.message = Some(e.to_string()),
        }
    }

    /// Makes a new empty frame at `corner` (canvas pixels), `size` big, that the text of `from`
    /// flows into.
    pub fn link_new_frame(&mut self, from: LayerId, corner: (f32, f32), size: (f32, f32)) {
        let Some(from) = self.settle_frame(from) else {
            return;
        };
        let (Some((mut frame, story)), Some(layer)) =
            (self.doc.text_part(from), self.doc.layer(from))
        else {
            return;
        };
        let parent = layer.parent;
        let pad = nvp_text::padding(&story) as f32;
        let empty = TextData {
            text: String::new(),
            spans: Vec::new(),
            paras: Vec::new(),
            ..story
        };
        frame.story = 0;
        frame.seq = 0;
        frame.auto_size = false;
        frame.width = size.0;
        frame.height = size.1;
        frame.sanitize();
        let mut add = AddTextLayer::new("Text frame", parent, empty, TiledImage::new(1, 1))
            .frame(frame)
            .at(Transform::translate(
                corner.0.round() - pad,
                corner.1.round() - pad,
            ));
        // Run the addition once to learn the new layer's id, then back out again: the
        // whole thing is applied for real as one step below.
        if let Err(e) = add.apply(&mut self.doc) {
            self.message = Some(e.to_string());
            return;
        }
        let Some(new_id) = add.id() else { return };
        let link = ReframeStories::link(&self.doc, new_id, from);
        let _ = add.revert(&mut self.doc);
        match link {
            Ok(link) => self.exec_reframe(
                "Add linked text frame",
                vec![Box::new(add), Box::new(link)],
                &[from],
            ),
            Err(e) => self.message = Some(e.to_string()),
        }
    }

    /// Cuts the chain after `frame`: the frames that follow keep their place but get an empty
    /// story of their own.
    pub fn unlink_next_frame(&mut self, frame: LayerId) {
        let Some(frame) = self.settle_frame(frame) else {
            return;
        };
        let next = self.doc.chain_of(frame);
        let Some(&first_after) = next.iter().skip_while(|&&i| i != frame).nth(1) else {
            self.message = Some("No frame follows this one".into());
            return;
        };
        match ReframeStories::unlink(&mut self.doc, frame) {
            Ok(cmd) => self.exec_reframe(
                "Unlink text frames",
                vec![Box::new(cmd)],
                &[frame, first_after],
            ),
            Err(e) => self.message = Some(e.to_string()),
        }
    }

    /// Draws text frames again when the layers they wrap around have moved, changed or gone
    /// (also after an undo). The pictures are derived from the story, the frame and the boxes
    /// to go around, so this is not an undo step of its own. A document that was just opened is
    /// taken as it is: its saved pictures were drawn around the same boxes.
    pub fn resync_wrapped_text(&mut self) {
        self.resync_path_text();
        if !self.has_document || self.text_session.is_some() {
            return;
        }
        let key = (self.epoch, self.doc.revision());
        if self.wrap_synced == Some(key) {
            return;
        }
        let fresh = self.wrap_synced.is_none_or(|(e, _)| e != self.epoch);
        if fresh {
            self.wrap_sigs.clear();
        }
        if !self.doc.has_wraps() && !self.doc.has_fields_anywhere() && self.wrap_sigs.is_empty() {
            self.wrap_synced = Some(key);
            return;
        }
        let frames: Vec<LayerId> = self
            .doc
            .walk()
            .into_iter()
            .filter(|&id| self.doc.frame(id).is_some())
            .collect();
        let mut changed: Vec<LayerId> = Vec::new();
        let mut olds: Vec<(LayerId, u64)> = Vec::new();
        for id in frames {
            let sig = obstacle_signature(&self.doc.obstacles_for(id)).wrapping_mul(31)
                ^ self.field_signature(id);
            let old = self
                .wrap_sigs
                .insert(id, sig)
                .unwrap_or(if fresh { sig } else { 0 });
            if old != sig {
                changed.push(id);
                olds.push((id, old));
            }
        }
        self.wrap_sigs.retain(|id, _| self.doc.frame(*id).is_some());
        if !changed.is_empty() {
            match self.render_chains(&changed) {
                Ok(pictures) => {
                    for (id, _, img, _) in pictures {
                        let _ = self.doc.replace_pixels(id, img);
                    }
                }
                // Fonts still loading: try again on the next frame.
                Err(_) => {
                    for (id, old) in olds {
                        self.wrap_sigs.insert(id, old);
                    }
                    return;
                }
            }
        }
        self.wrap_synced = Some((self.epoch, self.doc.revision()));
    }
}

impl Ui {
    /// A number that changes when what the fields of a text show changes (0: no fields).
    fn field_signature(&self, id: LayerId) -> u64 {
        use std::hash::{Hash, Hasher};
        let Some(t) = self.doc.text(id).filter(|t| t.has_any_fields()) else {
            return 0;
        };
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.doc.rendered_text(id, t).text.hash(&mut h);
        h.finish() | 1
    }
}

/// A number that changes when the boxes change (0 for none).
fn obstacle_signature(rects: &[nvp_core::Rect]) -> u64 {
    if rects.is_empty() {
        return 0;
    }
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for r in rects {
        for v in [r.x0, r.y0, r.x1, r.y1] {
            h ^= u64::from(v.to_bits());
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    }
    h | 1
}
