//! Animated pictures as memes: an opened GIF, APNG or animated WebP arrives as one layer per
//! frame (named `Frame N (D ms)`). "Use as animation" turns those layers into a frame layer
//! (a group of cels with an exposure sheet that keeps every frame's delay) and sets the timeline
//! to match, so the Meme window's captions stay on every frame and the animated export plays
//! the picture at its original speed. `meme_add_captions` puts caption boxes on any open
//! document (a top and a bottom one) and makes it a meme, which is how a plain picture or an
//! animation gets its words.

use nvp_core::anim::{AnimSetup, CelSheet, Fps, Time};
use nvp_core::meme::{BoxRole, CaptionStyle, MemeBox, MemeManifest};
use nvp_core::{
    AddTextLayer, Batch, Command, Document, GroupLayers, LayerId, LayerKind, Transform,
};

use crate::app::Ui;

/// Longest timeline a frame animation may make, in frames.
const MAX_FRAMES: i64 = 20_000;

/// What `Ui::meme_use_as_animation` made.
#[derive(Clone, Debug, PartialEq)]
pub struct Clip {
    pub group: LayerId,
    pub frames: usize,
    pub fps: f64,
    pub seconds: f64,
}

/// The frame layers of an opened animated picture, bottom first, with their delays in
/// milliseconds: top-level pixel layers whose name carries a delay.
pub fn frame_layers(doc: &Document) -> Vec<(LayerId, u32)> {
    doc.roots()
        .iter()
        .filter_map(|&id| {
            let l = doc.layer(id)?;
            if l.kind != LayerKind::Pixel {
                return None;
            }
            let d = nvp_io::animation::delay_in_name(&l.name)?;
            Some((id, d))
        })
        .collect()
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// The timeline of frames shown for `delays` (milliseconds): the frame rate (the coarsest one
/// that gives every delay a whole number of frames, at most 100 per second), the frame each
/// picture starts on and the total number of frames. A delay of 0 counts as 100 ms, as viewers
/// show it.
pub fn plan_timeline(delays: &[u32]) -> (Fps, Vec<i64>, i64) {
    let ds: Vec<u32> = delays
        .iter()
        .map(|&d| if d == 0 { 100 } else { d })
        .collect();
    let g = ds.iter().fold(0, |a, &d| gcd(a, d)).clamp(10, 10_000);
    let d = gcd(1000, g);
    let fps = Fps {
        num: 1000 / d,
        den: g / d,
    };
    let mut starts = Vec::with_capacity(ds.len());
    let (mut cum, mut prev) = (0u64, -1i64);
    for &delay in &ds {
        let idx = ((cum as f64 * fps.as_f64() / 1000.0).round() as i64).max(prev + 1);
        starts.push(idx);
        prev = idx;
        cum += u64::from(delay);
    }
    let total = ((cum as f64 * fps.as_f64() / 1000.0).round() as i64).max(prev + 1);
    (fps, starts, total)
}

impl Ui {
    /// True when the open document is an opened animated picture that has no timeline yet.
    pub fn meme_frames_waiting(&self) -> bool {
        self.has_document
            && self.doc.anim().cel_sheets().next().is_none()
            && frame_layers(&self.doc).len() >= 2
    }

    /// Turns the frame layers of an opened GIF/APNG/WebP into a frame layer with an exposure
    /// sheet and sets the timeline (frame rate, length, loop) to play them at their own delays.
    /// One undo step.
    pub fn meme_use_as_animation(&mut self) -> Result<Clip, String> {
        if !self.has_document {
            return Err("there is no document".into());
        }
        if self.doc.anim().cel_sheets().next().is_some() {
            return Err("the document already has a frame layer: its timeline is set".into());
        }
        let frames = frame_layers(&self.doc);
        if frames.len() < 2 {
            return Err(
                "the open document has no frame layers: open an animated GIF, APNG or WebP first"
                    .into(),
            );
        }
        let delays: Vec<u32> = frames.iter().map(|f| f.1).collect();
        let (fps, starts, total) = plan_timeline(&delays);
        if total > MAX_FRAMES {
            return Err(format!(
                "the animation is {total} frames long, more than the {MAX_FRAMES} a timeline takes"
            ));
        }
        self.finish_text(true);
        let ids: Vec<LayerId> = frames.iter().map(|f| f.0).collect();
        let before = self.doc.walk();
        let cmd: Vec<Box<dyn Command>> = vec![Box::new(GroupLayers::new(ids.clone(), "Animation"))];
        let mut group = None;
        self.anim_step("Use as animation", cmd, |ui| {
            let g = ui.doc.walk().into_iter().find(|i| !before.contains(i))?;
            group = Some(g);
            let mut data = (*ui.doc.anim_arc()).clone();
            let mut sheet = CelSheet::default();
            for (id, start) in ids.iter().zip(&starts) {
                sheet.set(fps.frame_time(*start), Some(*id));
            }
            data.set_cel_sheet(g, Some(sheet));
            let end = fps.frame_time(total);
            data.setup = AnimSetup {
                fps,
                duration: end,
                work_start: Time::ZERO,
                work_end: end,
                loop_play: true,
                ..data.setup
            }
            .cleaned();
            Some(data)
        })?;
        let group = group.ok_or("the animation could not be made")?;
        self.anim.time = Time::ZERO;
        self.anim_force_pose();
        self.select_only(group);
        let seconds = fps.frame_time(total).seconds();
        Ok(Clip {
            group,
            frames: frames.len(),
            fps: fps.as_f64(),
            seconds,
        })
    }

    /// Adds caption boxes to the open document (any picture or animation) and makes it a meme:
    /// one caption goes on top, two go on top and bottom, in `style`. Returns the boxes' ids.
    /// One undo step. A document that already has caption boxes is refused (use
    /// `meme_set_caption`).
    pub fn meme_add_captions(
        &mut self,
        texts: &[String],
        style: &str,
    ) -> Result<Vec<String>, String> {
        if !self.has_document {
            return Err("there is no document".into());
        }
        if !self.doc.meme_boxes().is_empty() {
            return Err(
                "the document already has caption boxes: set their words with meme_caption_set"
                    .into(),
            );
        }
        if texts.len() > 2 {
            return Err("give one or two captions (top, bottom)".into());
        }
        let st = CaptionStyle::by_id(style).ok_or_else(|| {
            let ids: Vec<&str> = CaptionStyle::ALL.iter().map(|s| s.id).collect();
            format!(
                "no caption style '{style}': the styles are {}",
                ids.join(", ")
            )
        })?;
        if self.fonts.get().is_none() {
            return Err("the fonts are still loading: try again in a moment".into());
        }
        self.finish_text(true);
        let (w, h) = self.doc.canvas_size();
        let (wf, hf) = (w as f32, h as f32);
        let places = [
            ("top", 0.02f32, "TOP TEXT"),
            ("bottom", 0.76f32, "BOTTOM TEXT"),
        ];
        let lib = self.fonts.get();
        let mut done: Vec<Box<dyn Command>> = Vec::new();
        let mut boxes = Vec::new();
        for (order, (id, top, placeholder)) in places.iter().enumerate() {
            let (x, y) = ((0.03 * wf).round(), (top * hf).round());
            let (fw, fh) = ((0.94 * wf).round().max(8.0), (0.22 * hf).round().max(8.0));
            let (mut data, frame) = crate::memeui::styled_caption(lib, st, fw, fh);
            if let Some(t) = texts.get(order) {
                data.text = nvp_core::meme::clean_text(t, nvp_core::MAX_TEXT_CHARS);
            }
            let pad = nvp_text::padding(&data) as f32;
            let img = crate::memeui::caption_picture(lib, None, None, &data, &frame);
            let mut c = AddTextLayer::new(format!("Caption {}", order + 1), None, data, img)
                .frame(frame)
                .at(Transform::translate(x - pad, y - pad));
            if let Err(e) = c.apply(&mut self.doc) {
                for mut d in done.into_iter().rev() {
                    let _ = d.revert(&mut self.doc);
                }
                return Err(e.to_string());
            }
            if let Some(layer) = c.id() {
                boxes.push(MemeBox {
                    id: (*id).into(),
                    layer,
                    role: BoxRole::Caption,
                    order: order as u32,
                    placeholder: (*placeholder).into(),
                });
            }
            done.push(Box::new(c));
        }
        self.history
            .record(Box::new(Batch::applied("Add captions", done)));
        let first = boxes.first().map(|b| b.layer);
        let ids: Vec<String> = boxes.iter().map(|b| b.id.clone()).collect();
        let mut m = MemeManifest {
            id: "captions".into(),
            name: "Captions".into(),
            tags: Vec::new(),
            size: (w, h),
            style: st.id.into(),
            boxes,
            slots: Vec::new(),
        };
        m.sanitize();
        self.doc.set_meme(Some(m));
        if let Some(l) = first {
            self.select_only(l);
        }
        Ok(ids)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_timeline_gives_every_delay_a_whole_number_of_frames() {
        let (fps, starts, total) = plan_timeline(&[40, 40, 80, 120, 40]);
        assert_eq!(fps.as_f64(), 25.0);
        assert_eq!(starts, [0, 1, 2, 4, 7]);
        assert_eq!(total, 8);
        // A zero delay shows as 100 ms; odd delays pick a finer rate.
        let (fps, starts, total) = plan_timeline(&[0, 30, 20]);
        assert_eq!(fps.as_f64(), 100.0);
        assert_eq!(starts, [0, 10, 13]);
        assert_eq!(total, 15);
        // Tiny delays never put two pictures on the same frame.
        let (_, starts, _) = plan_timeline(&[1, 1, 1]);
        assert!(starts.windows(2).all(|w| w[0] < w[1]));
    }
}
