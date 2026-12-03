//! Layer comps: named snapshots of how the layers are arranged (visibility, opacity, blend mode
//! and position), so one document can hold several variants and switch between them. A comp
//! does not hold pixels; changing the pixels of a layer changes every comp that shows it.

use crate::blend::BlendMode;
use crate::document::{DocError, Document};
use crate::effects::LayerEffects;
use crate::history::Command;
use crate::layer::LayerId;
use crate::transform::Transform;

/// Most comps a document may hold.
pub const MAX_COMPS: usize = 50;

/// The parts of a layer's look that older comps did not store: whether its mask is on, its
/// fill opacity and its layer effects. A comp from an older file has none of this and leaves
/// these things alone when it is shown.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CompExtras {
    pub mask_enabled: bool,
    pub fill_opacity: f32,
    pub effects: Option<LayerEffects>,
}

/// How one layer looks in a comp.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CompLayer {
    pub id: LayerId,
    pub visible: bool,
    pub opacity: f32,
    pub blend: BlendMode,
    pub transform: Transform,
    pub extras: Option<CompExtras>,
}

impl CompLayer {
    /// How `l` looks now.
    pub fn of(l: &crate::layer::Layer) -> Self {
        Self {
            id: l.id,
            visible: l.visible,
            opacity: l.opacity,
            blend: l.blend,
            transform: l.transform,
            extras: Some(CompExtras {
                mask_enabled: l.mask_enabled,
                fill_opacity: l.fill_opacity,
                effects: l.effects,
            }),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Comp {
    /// Never reused within a document.
    pub id: u32,
    pub name: String,
    pub layers: Vec<CompLayer>,
}

impl Comp {
    /// A comp of how every layer of `doc` is now.
    pub fn capture(doc: &Document, id: u32, name: &str) -> Self {
        Self {
            id,
            name: clean_name(name),
            layers: doc
                .walk()
                .into_iter()
                .filter_map(|l| doc.layer(l))
                .map(CompLayer::of)
                .collect(),
        }
    }

    /// Records only which layers are shown. Everything else the comp holds stays; a layer the
    /// comp did not know yet is added the way it looks now.
    pub fn update_visibility(&mut self, doc: &Document) {
        for l in doc.walk().into_iter().filter_map(|l| doc.layer(l)) {
            match self.layers.iter_mut().find(|c| c.id == l.id) {
                Some(c) => c.visible = l.visible,
                None => self.layers.push(CompLayer::of(l)),
            }
        }
        let alive: std::collections::HashSet<LayerId> = doc.walk().into_iter().collect();
        self.layers.retain(|c| alive.contains(&c.id));
    }
}

pub fn clean_name(name: &str) -> String {
    let s: String = name
        .chars()
        .filter(|c| !c.is_control())
        .take(60)
        .collect::<String>()
        .trim()
        .to_string();
    if s.is_empty() { "Comp".into() } else { s }
}

/// Brings a list from a file or a caller into shape: limits, clean names, finite numbers,
/// unique ids.
pub fn sanitize(comps: &[Comp]) -> Vec<Comp> {
    let mut out: Vec<Comp> = Vec::new();
    for c in comps.iter().take(MAX_COMPS) {
        if out.iter().any(|o| o.id == c.id) {
            continue;
        }
        let mut c = c.clone();
        c.name = clean_name(&c.name);
        c.layers.retain(|l| l.opacity.is_finite());
        for l in &mut c.layers {
            l.opacity = l.opacity.clamp(0.0, 1.0);
            if let Some(x) = &mut l.extras {
                x.fill_opacity = if x.fill_opacity.is_finite() {
                    x.fill_opacity.clamp(0.0, 1.0)
                } else {
                    1.0
                };
            }
        }
        out.push(c);
    }
    out
}

impl Document {
    /// The layer comps.
    pub fn comps(&self) -> &[Comp] {
        &self.comps
    }

    /// Replaces the comps and returns the old list (counts as a change of the document).
    pub fn set_comps(&mut self, comps: Vec<Comp>) -> Vec<Comp> {
        self.revision += 1;
        std::mem::replace(&mut self.comps, sanitize(&comps))
    }

    /// An id for a new comp.
    pub fn next_comp_id(&self) -> u32 {
        self.comps.iter().map(|c| c.id).max().map_or(1, |m| m + 1)
    }
}

/// Replaces the list of comps (adding, updating, renaming or deleting one is one swap).
pub struct SetComps {
    label: &'static str,
    new: Option<Vec<Comp>>,
    old: Option<Vec<Comp>>,
}

impl SetComps {
    pub fn new(label: &'static str, comps: Vec<Comp>) -> Self {
        Self {
            label,
            new: Some(comps),
            old: None,
        }
    }
}

impl Command for SetComps {
    fn label(&self) -> &str {
        self.label
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let new = self
            .new
            .take()
            .ok_or_else(|| DocError::Invalid("already applied".into()))?;
        self.old = Some(doc.set_comps(new));
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let old = self.old.take().expect("revert without apply");
        self.new = Some(doc.set_comps(old));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layer::LayerKind;

    #[test]
    fn a_comp_remembers_how_layers_looked() {
        let mut d = Document::new(10, 10, 72.0);
        let a = d.add_layer(None, "a", LayerKind::Pixel).unwrap();
        let c = Comp::capture(&d, 1, "  Day ");
        assert_eq!(c.name, "Day");
        assert_eq!(c.layers.len(), 1);
        d.layer_mut(a).unwrap().visible = false;
        let mut cmd = SetComps::new("Add comp", vec![c.clone()]);
        cmd.apply(&mut d).unwrap();
        assert_eq!(d.comps().len(), 1);
        assert_eq!(d.next_comp_id(), 2);
        cmd.revert(&mut d).unwrap();
        assert!(d.comps().is_empty());
    }

    #[test]
    fn hostile_lists_are_cleaned() {
        let c = |id, name: &str, op| Comp {
            id,
            name: name.into(),
            layers: vec![CompLayer {
                id: LayerId(1),
                visible: true,
                opacity: op,
                blend: BlendMode::Normal,
                transform: Transform::IDENTITY,
                extras: None,
            }],
        };
        let out = sanitize(&[c(1, "\u{0}x", 7.0), c(1, "dup", 0.5), c(2, "", f32::NAN)]);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].name, "x");
        assert_eq!(out[0].layers[0].opacity, 1.0);
        assert_eq!(out[1].name, "Comp");
        assert!(out[1].layers.is_empty());
    }
}
