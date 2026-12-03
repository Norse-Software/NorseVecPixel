//! Linking text frames into a chain (the text of one story flows through them in order) and
//! cutting a chain apart. Both are one swap of frame records and stories, so undo is exact.

use crate::document::{DocError, Document};
use crate::frame::FrameData;
use crate::history::Command;
use crate::layer::LayerId;
use crate::text::TextData;

type Frames = Vec<(LayerId, FrameData)>;
type Stories = Vec<(u32, Option<TextData>)>;

/// Sets frame records and stories to a prepared state (and back).
pub struct ReframeStories {
    label: &'static str,
    before: (Frames, Stories),
    after: (Frames, Stories),
}

impl ReframeStories {
    /// Makes frame `frame` the next frame after `after` in `after`'s chain. `frame` must be an
    /// empty frame that is not linked yet; both must be fixed frames.
    pub fn link(doc: &Document, frame: LayerId, after: LayerId) -> Result<Self, DocError> {
        let bad = |why: &str| Err(DocError::Invalid(why.into()));
        if frame == after {
            return bad("A frame cannot be linked to itself");
        }
        let (Some(fb), Some(fa)) = (doc.frame(frame), doc.frame(after)) else {
            return bad("Both layers must be text frames");
        };
        if fb.auto_size || fa.auto_size {
            return bad("Only fixed-size frames can be linked");
        }
        if doc.chain_of(frame).len() != 1 {
            return bad("The frame is already linked");
        }
        let story_b = doc.story(fb.story).cloned().unwrap_or_default();
        if !story_b.text.trim().is_empty() {
            return bad("The frame already has text; link an empty frame");
        }
        let mut order = doc.chain_of(after);
        let at = order.iter().position(|&i| i == after).map_or(0, |p| p + 1);
        order.insert(at, frame);
        let mut before: Frames = Vec::new();
        let mut after_frames: Frames = Vec::new();
        for (seq, id) in order.iter().enumerate() {
            let Some(cur) = doc.frame(*id) else { continue };
            before.push((*id, cur.clone()));
            let mut next = cur.clone();
            next.story = fa.story;
            next.seq = seq as u32;
            after_frames.push((*id, next));
        }
        Ok(Self {
            label: "Link text frames",
            before: (before, vec![(fb.story, Some(story_b))]),
            after: (after_frames, vec![(fb.story, None)]),
        })
    }

    /// Cuts the chain after `frame`: the frames that follow it get a story of their own (empty,
    /// with the same text settings).
    pub fn unlink(doc: &mut Document, frame: LayerId) -> Result<Self, DocError> {
        let Some(f) = doc.frame(frame) else {
            return Err(DocError::Invalid("Not a text frame".into()));
        };
        let chain = doc.chain_of(frame);
        let at = chain.iter().position(|&i| i == frame).unwrap_or(0);
        let tail: Vec<LayerId> = chain.iter().skip(at + 1).copied().collect();
        if tail.is_empty() {
            return Err(DocError::Invalid("No frame follows this one".into()));
        }
        let story = doc.story(f.story).cloned().unwrap_or_default();
        let new_story = doc.new_story_id();
        let empty = TextData {
            text: String::new(),
            spans: Vec::new(),
            paras: Vec::new(),
            ..story
        };
        let mut before: Frames = Vec::new();
        let mut after: Frames = Vec::new();
        for (seq, id) in tail.iter().enumerate() {
            let Some(cur) = doc.frame(*id) else { continue };
            before.push((*id, cur.clone()));
            let mut next = cur.clone();
            next.story = new_story;
            next.seq = seq as u32;
            after.push((*id, next));
        }
        Ok(Self {
            label: "Unlink text frames",
            before: (before, vec![(new_story, None)]),
            after: (after, vec![(new_story, Some(empty))]),
        })
    }
}

impl Command for ReframeStories {
    fn label(&self) -> &str {
        self.label
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        doc.set_frames_and_stories(&self.after.0, &self.after.1);
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        doc.set_frames_and_stories(&self.before.0, &self.before.1);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::{AddTextLayer, History};
    use crate::{LayerKind, TiledImage};

    fn frame_layer(doc: &mut Document, h: &mut History, text: &str) -> LayerId {
        let data = TextData {
            text: text.into(),
            ..TextData::default()
        };
        let mut cmd = AddTextLayer::new("t", None, data, TiledImage::new(4, 4))
            .frame(FrameData::fixed(100.0, 50.0));
        cmd.apply(doc).unwrap();
        let id = cmd.id().unwrap();
        h.record(Box::new(cmd));
        id
    }

    #[test]
    fn linking_makes_one_story_and_unlinking_cuts_it() {
        let mut doc = Document::new(200, 200, 72.0);
        let mut h = History::new();
        let a = frame_layer(&mut doc, &mut h, "the story");
        let b = frame_layer(&mut doc, &mut h, "");
        let c = frame_layer(&mut doc, &mut h, "");
        h.execute(
            Box::new(ReframeStories::link(&doc, b, a).unwrap()),
            &mut doc,
        )
        .unwrap();
        h.execute(
            Box::new(ReframeStories::link(&doc, c, b).unwrap()),
            &mut doc,
        )
        .unwrap();
        assert_eq!(doc.chain_of(c), vec![a, b, c]);
        assert_eq!(doc.text(c).unwrap().text, "the story");
        // A frame with text, or a linked one, cannot be linked again.
        assert!(ReframeStories::link(&doc, c, a).is_err());
        let d = frame_layer(&mut doc, &mut h, "own text");
        assert!(ReframeStories::link(&doc, d, c).is_err());

        let cut = ReframeStories::unlink(&mut doc, a).unwrap();
        h.execute(Box::new(cut), &mut doc).unwrap();
        assert_eq!(doc.chain_of(a), vec![a]);
        assert_eq!(doc.chain_of(b), vec![b, c]);
        assert_eq!(doc.text(b).unwrap().text, "");
        h.undo(&mut doc).unwrap();
        assert_eq!(doc.chain_of(a), vec![a, b, c]);
        assert_eq!(doc.text(c).unwrap().text, "the story");
        h.undo(&mut doc).unwrap(); // the extra frame
        h.undo(&mut doc).unwrap(); // link c
        h.undo(&mut doc).unwrap(); // link b
        assert_eq!(doc.chain_of(b), vec![b]);
        assert_eq!(doc.text(b).unwrap().text, "");
        h.redo(&mut doc).unwrap();
        assert_eq!(doc.chain_of(a), vec![a, b]);
        assert!(doc.layer(a).is_some_and(|l| l.kind == LayerKind::Pixel));
    }

    #[test]
    fn removing_a_frame_of_a_chain_keeps_the_story_and_undo_puts_it_back() {
        let mut doc = Document::new(200, 200, 72.0);
        let mut h = History::new();
        let a = frame_layer(&mut doc, &mut h, "flow");
        let b = frame_layer(&mut doc, &mut h, "");
        h.execute(
            Box::new(ReframeStories::link(&doc, b, a).unwrap()),
            &mut doc,
        )
        .unwrap();
        h.execute(Box::new(crate::history::RemoveLayer::new(a)), &mut doc)
            .unwrap();
        assert_eq!(doc.text(b).unwrap().text, "flow");
        h.undo(&mut doc).unwrap();
        assert_eq!(doc.chain_of(b), vec![a, b]);
        h.execute(Box::new(crate::history::RemoveLayer::new(b)), &mut doc)
            .unwrap();
        h.execute(Box::new(crate::history::RemoveLayer::new(a)), &mut doc)
            .unwrap();
        assert!(doc.text(a).is_none());
        h.undo(&mut doc).unwrap();
        h.undo(&mut doc).unwrap();
        assert_eq!(doc.chain_of(a), vec![a, b]);
        assert_eq!(doc.text(a).unwrap().text, "flow");
    }
}
