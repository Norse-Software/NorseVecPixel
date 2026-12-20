//! Undo steps for animation: a swap of the whole (shared) animation data. Tracks are shared
//! between versions (`Arc`), so a step keeps only the tracks it changed alive twice.

use std::sync::Arc;

use crate::document::{DocError, Document};
use crate::history::Command;

use super::AnimData;

/// Replaces the document's animation (keys, setup, transform bases). After applying or undoing
/// it the caller poses the document again at its playhead.
pub struct SetAnim {
    label: String,
    new: Option<Arc<AnimData>>,
    old: Option<Arc<AnimData>>,
}

impl SetAnim {
    pub fn new(label: impl Into<String>, data: AnimData) -> Self {
        Self {
            label: label.into(),
            new: Some(Arc::new(data)),
            old: None,
        }
    }
}

impl Command for SetAnim {
    fn label(&self) -> &str {
        &self.label
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let new = self
            .new
            .take()
            .ok_or_else(|| DocError::Invalid("already applied".into()))?;
        self.old = Some(doc.set_anim(new));
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let old = self
            .old
            .take()
            .ok_or_else(|| DocError::Invalid("revert without apply".into()))?;
        self.new = Some(doc.set_anim(old));
        Ok(())
    }
}
