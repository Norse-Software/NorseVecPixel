//! Overrides of symbol instances: one instance can show another fill colour for a shape of the
//! master, or other words for a text layer of the master, and keep them when the symbol is
//! updated from its master.
//!
//! An override names its target by the PATH of child positions from the instance group down
//! (the instance holds copies of the master's layers in the same order, so the path is the same
//! in the master). Only a fill colour (solid, replacing the shape's own fill) and the text
//! content are overridable: everything else (outline, gradient stops, fonts, positions, sizes,
//! effects) comes from the master and is overwritten at the next update.

use crate::document::{DocError, Document};
use crate::history::Command;
use crate::layer::LayerId;

/// Most overrides one document keeps.
pub const MAX_OVERRIDES: usize = 2000;
/// Deepest path of an override.
pub const MAX_PATH: usize = 16;
/// Longest overriding text in characters.
pub const MAX_OVERRIDE_TEXT: usize = 10_000;

#[derive(Clone, Debug, PartialEq)]
pub struct InstanceOverride {
    /// The instance group.
    pub instance: LayerId,
    /// Child positions from the instance group down to the target layer.
    pub path: Vec<u32>,
    /// A shape's fill colour (RGBA) replacing its own fill.
    pub fill: Option<[u8; 4]>,
    /// A text layer's content.
    pub text: Option<String>,
}

impl InstanceOverride {
    pub fn is_empty(&self) -> bool {
        self.fill.is_none() && self.text.is_none()
    }
}

/// Brings a list from a file or a caller into shape: limits, no empty entries, one entry per
/// (instance, path).
pub fn sanitize(list: &[InstanceOverride]) -> Vec<InstanceOverride> {
    let mut out: Vec<InstanceOverride> = Vec::new();
    for o in list.iter().filter(|o| !o.is_empty()) {
        if out.len() >= MAX_OVERRIDES || o.path.len() > MAX_PATH || o.path.is_empty() {
            continue;
        }
        if out
            .iter()
            .any(|p| p.instance == o.instance && p.path == o.path)
        {
            continue;
        }
        let mut o = o.clone();
        if let Some(t) = &mut o.text {
            *t = t.chars().take(MAX_OVERRIDE_TEXT).collect();
        }
        out.push(o);
    }
    out
}

impl Document {
    /// All overrides of symbol instances.
    pub fn overrides(&self) -> &[InstanceOverride] {
        &self.overrides
    }

    /// The overrides of one instance.
    pub fn overrides_of(&self, instance: LayerId) -> Vec<&InstanceOverride> {
        self.overrides
            .iter()
            .filter(|o| o.instance == instance)
            .collect()
    }

    /// Replaces the overrides (sanitised) and returns the old list. Counts as a change.
    pub fn set_overrides(&mut self, list: Vec<InstanceOverride>) -> Vec<InstanceOverride> {
        self.revision += 1;
        std::mem::replace(&mut self.overrides, sanitize(&list))
    }

    /// The layer at `path` below `from` (`None` when the tree does not have it).
    pub fn layer_at_path(&self, from: LayerId, path: &[u32]) -> Option<LayerId> {
        let mut at = from;
        for &i in path {
            at = *self.layer(at)?.children.get(i as usize)?;
        }
        Some(at)
    }

    /// The path of `target` below `from`, if it is below it.
    pub fn path_below(&self, from: LayerId, target: LayerId) -> Option<Vec<u32>> {
        let mut path = Vec::new();
        let mut at = target;
        while at != from {
            let parent = self.layer(at)?.parent?;
            let i = self.layer(parent)?.children.iter().position(|c| *c == at)?;
            path.push(i as u32);
            at = parent;
        }
        path.reverse();
        Some(path)
    }
}

/// Swaps the list of overrides (setting, changing or clearing one is one swap).
pub struct SetOverrides {
    label: String,
    new: Option<Vec<InstanceOverride>>,
    old: Option<Vec<InstanceOverride>>,
}

impl SetOverrides {
    pub fn new(label: impl Into<String>, list: Vec<InstanceOverride>) -> Self {
        Self {
            label: label.into(),
            new: Some(list),
            old: None,
        }
    }
}

impl Command for SetOverrides {
    fn label(&self) -> &str {
        &self.label
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let new = self
            .new
            .take()
            .ok_or_else(|| DocError::Invalid("already applied".into()))?;
        self.old = Some(doc.set_overrides(new));
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let old = self.old.take().expect("revert without apply");
        self.new = Some(doc.set_overrides(old));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layer::LayerKind;

    #[test]
    fn lists_are_cleaned_and_paths_resolve_both_ways() {
        let mut d = Document::new(10, 10, 72.0);
        let g = d.add_layer(None, "g", LayerKind::Group).unwrap();
        let a = d.add_layer(Some(g), "a", LayerKind::Pixel).unwrap();
        let h = d.add_layer(Some(g), "h", LayerKind::Group).unwrap();
        let b = d.add_layer(Some(h), "b", LayerKind::Pixel).unwrap();
        assert_eq!(d.layer_at_path(g, &[0]), Some(a));
        assert_eq!(d.layer_at_path(g, &[1, 0]), Some(b));
        assert_eq!(d.layer_at_path(g, &[2]), None);
        assert_eq!(d.path_below(g, b), Some(vec![1, 0]));
        assert_eq!(d.path_below(h, a), None);
        let ok = InstanceOverride {
            instance: g,
            path: vec![0],
            fill: Some([1, 2, 3, 255]),
            text: None,
        };
        let list = vec![
            ok.clone(),
            ok.clone(),
            InstanceOverride {
                path: vec![1],
                fill: None,
                text: None,
                ..ok.clone()
            },
            InstanceOverride {
                path: vec![0; 40],
                ..ok.clone()
            },
            InstanceOverride {
                path: vec![],
                ..ok.clone()
            },
            InstanceOverride {
                path: vec![2],
                text: Some("x".repeat(50_000)),
                fill: None,
                ..ok.clone()
            },
        ];
        let clean = sanitize(&list);
        assert_eq!(clean.len(), 2);
        assert_eq!(
            clean[1].text.as_ref().unwrap().chars().count(),
            MAX_OVERRIDE_TEXT
        );
    }

    #[test]
    fn the_command_swaps_and_undoes() {
        let mut d = Document::new(10, 10, 72.0);
        let g = d.add_layer(None, "g", LayerKind::Group).unwrap();
        let ov = InstanceOverride {
            instance: g,
            path: vec![0],
            fill: Some([9, 9, 9, 255]),
            text: None,
        };
        let mut c = SetOverrides::new("Override", vec![ov.clone()]);
        c.apply(&mut d).unwrap();
        assert_eq!(d.overrides_of(g), vec![&ov]);
        c.revert(&mut d).unwrap();
        assert!(d.overrides().is_empty());
    }
}
