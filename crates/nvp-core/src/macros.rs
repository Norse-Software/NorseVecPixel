//! Macros: a list of steps that can be played back on another document.
//!
//! A step is a whole-picture operation (no layer ids): layers are found by role when the macro
//! runs, so a macro recorded on one document works on any other.

use crate::{Command, DocError, Document};

/// Which layer a step works on.
#[derive(Clone, Debug, PartialEq)]
pub enum LayerTarget {
    /// The topmost visible, unlocked pixel layer.
    Top,
    /// The first layer with this name.
    Named(String),
}

/// How a resize step decides the new size. The proportions are kept except for `Exact`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ResizeTo {
    /// The longer side becomes this many pixels.
    LongSide(u32),
    Width(u32),
    Height(u32),
    /// A percentage of the present size (1..=1000).
    Percent(f32),
    Exact(u32, u32),
}

/// The biggest side a resize may make.
pub const MAX_RESIZE_SIDE: u32 = 16_384;

impl ResizeTo {
    /// The size this gives a `w` x `h` picture, each side kept within 1..=`MAX_RESIZE_SIDE`.
    pub fn size_for(self, w: u32, h: u32) -> (u32, u32) {
        let (w, h) = (w.max(1), h.max(1));
        let by = |k: f64| {
            // Never so big that the longer side passes the limit (that would bend proportions).
            let k = k.min(f64::from(MAX_RESIZE_SIDE) / f64::from(w.max(h)));
            (
                ((f64::from(w) * k).round() as u32).clamp(1, MAX_RESIZE_SIDE),
                ((f64::from(h) * k).round() as u32).clamp(1, MAX_RESIZE_SIDE),
            )
        };
        match self {
            ResizeTo::LongSide(n) => by(f64::from(n.max(1)) / f64::from(w.max(h))),
            ResizeTo::Width(n) => by(f64::from(n.max(1)) / f64::from(w)),
            ResizeTo::Height(n) => by(f64::from(n.max(1)) / f64::from(h)),
            ResizeTo::Percent(p) => by(f64::from(p.clamp(1.0, 1000.0)) / 100.0),
            ResizeTo::Exact(a, b) => (a.clamp(1, MAX_RESIZE_SIDE), b.clamp(1, MAX_RESIZE_SIDE)),
        }
    }

    pub fn describe(self) -> String {
        match self {
            ResizeTo::LongSide(n) => format!("longer side {n} px"),
            ResizeTo::Width(n) => format!("width {n} px"),
            ResizeTo::Height(n) => format!("height {n} px"),
            ResizeTo::Percent(p) => format!("{p:.0} %"),
            ResizeTo::Exact(a, b) => format!("{a} x {b} px"),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum MacroStep {
    /// A new adjustment layer on top (`Adjustment::from_params`).
    Adjust { kind: String, params: Vec<f32> },
    /// A new live filter layer on top (`Filter::from_params`).
    LiveFilter { kind: String, params: Vec<f32> },
    /// A filter applied to the pixels of one layer for good.
    ApplyFilter {
        target: LayerTarget,
        kind: String,
        params: Vec<f32>,
    },
    /// All visible layers become one pixel layer.
    Flatten,
    /// The picture (all layers flattened first) gets a new size, resampled with the filter.
    Resize(ResizeTo, crate::Resampler),
    /// Every layer is mirrored about the middle of the canvas.
    Flip { horizontal: bool },
}

impl MacroStep {
    /// A short description for lists.
    pub fn describe(&self) -> String {
        match self {
            MacroStep::Adjust { kind, .. } => {
                format!("Adjustment: {}", crate::Adjustment::label_of(kind))
            }
            MacroStep::LiveFilter { kind, .. } => {
                format!("Live filter: {}", crate::Filter::label_of(kind))
            }
            MacroStep::ApplyFilter { target, kind, .. } => {
                let on = match target {
                    LayerTarget::Top => "top layer".to_string(),
                    LayerTarget::Named(n) => format!("layer \"{n}\""),
                };
                format!("Filter: {} on the {on}", crate::Filter::label_of(kind))
            }
            MacroStep::Flatten => "Flatten".into(),
            MacroStep::Resize(to, how) if *how == crate::Resampler::Auto => {
                format!("Resize: {}", to.describe())
            }
            MacroStep::Resize(to, how) => {
                format!("Resize: {} ({})", to.describe(), how.label())
            }
            MacroStep::Flip { horizontal: true } => "Flip horizontally".into(),
            MacroStep::Flip { horizontal: false } => "Flip vertically".into(),
        }
    }
}

/// A named list of steps.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Macro {
    pub name: String,
    pub steps: Vec<MacroStep>,
}

/// The most steps a macro may have.
pub const MAX_STEPS: usize = 500;

/// Gives the document new contents (a flattened or resized picture). The list of snapshots stays.
/// One undo step: undoing gives back exactly what the document was before.
pub struct ReplaceDocument {
    label: &'static str,
    new: Option<Box<Document>>,
    old: Option<Box<Document>>,
}

impl ReplaceDocument {
    pub fn new(label: &'static str, new: Document) -> Self {
        Self {
            label,
            new: Some(Box::new(new)),
            old: None,
        }
    }
}

impl Command for ReplaceDocument {
    fn label(&self) -> &str {
        self.label
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let mut new = self
            .new
            .take()
            .ok_or_else(|| DocError::Invalid("already applied".into()))?;
        new.snapshots = doc.snapshots.clone();
        // Caches are keyed by the revision, so it must keep growing.
        new.revision = doc.revision + 1;
        self.old = Some(Box::new(std::mem::replace(doc, *new)));
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let mut old = self
            .old
            .take()
            .ok_or_else(|| DocError::Invalid("not applied".into()))?;
        old.snapshots = std::mem::take(&mut doc.snapshots);
        old.revision = doc.revision + 1;
        self.new = Some(Box::new(std::mem::replace(doc, *old)));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::History;

    #[test]
    fn resizing_keeps_proportions_and_stays_within_limits() {
        assert_eq!(ResizeTo::LongSide(500).size_for(2000, 1000), (500, 250));
        assert_eq!(ResizeTo::LongSide(500).size_for(1000, 2000), (250, 500));
        assert_eq!(ResizeTo::Width(100).size_for(400, 300), (100, 75));
        assert_eq!(ResizeTo::Height(150).size_for(400, 300), (200, 150));
        assert_eq!(ResizeTo::Percent(50.0).size_for(401, 300), (201, 150));
        assert_eq!(ResizeTo::Exact(10, 20).size_for(5, 5), (10, 20));
        assert_eq!(
            ResizeTo::LongSide(1_000_000).size_for(100, 50),
            (MAX_RESIZE_SIDE, MAX_RESIZE_SIDE / 2)
        );
        assert_eq!(ResizeTo::Percent(0.0).size_for(1000, 1000), (10, 10));
    }

    #[test]
    fn replacing_the_document_can_be_undone_and_redone() {
        let mut doc = Document::new(100, 80, 72.0);
        let mut h = History::new();
        h.execute(
            Box::new(ReplaceDocument::new("Resize", Document::new(10, 8, 72.0))),
            &mut doc,
        )
        .unwrap();
        assert_eq!(doc.canvas_size(), (10, 8));
        let rev = doc.revision();
        h.undo(&mut doc).unwrap();
        assert_eq!(doc.canvas_size(), (100, 80));
        assert!(doc.revision() > rev);
        h.redo(&mut doc).unwrap();
        assert_eq!(doc.canvas_size(), (10, 8));
    }
}
