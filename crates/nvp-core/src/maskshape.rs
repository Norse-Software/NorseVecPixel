//! Animated masks and track mattes.
//!
//! An ANIMATED MASK (`Layer::mask_shape`) is a recipe for the layer's mask: a set of paths (in
//! the layer's own pixel grid), grown or shrunk by `expansion`,
//! softened by `feather`, scaled by `opacity` and optionally inverted. The layer's mask
//! (`Document::mask`) is then derived from it like a text layer's pixels are derived from its
//! words: whoever changes the recipe draws the mask again (the program's painter; this crate
//! has no rasteriser). Feather, expansion and opacity are animatable properties, the paths a
//! shape track (`anim::morph`).
//!
//! A TRACK MATTE (`Layer::matte`) makes the layer show only where the layer directly above it
//! (its next sibling) shows (alpha), or where it is bright (luma), or the inverse. The matte
//! layer is then used up: it is not drawn on its own. `Document::for_render` builds this from
//! groups and the Erase blend mode, so the renderers need nothing special.

use crate::document::{DocError, Document};
use crate::history::Command;
use crate::layer::LayerId;
use crate::mask::LayerMask;
use crate::vector::SubPath;

/// Largest feather radius and expansion, in pixels.
pub const MAX_MASK_RADIUS: f32 = 500.0;

/// The recipe of an animated mask.
#[derive(Clone, Debug, PartialEq)]
pub struct MaskShape {
    /// Closed paths in the layer's pixel grid, filled even-odd (a painted mask is traced into
    /// paths when it is made animatable).
    pub paths: Vec<SubPath>,
    /// Pixels the edge is moved out (positive) or in (negative).
    pub expansion: f32,
    /// Pixels of softening.
    pub feather: f32,
    /// 0..=1: how strongly the mask hides.
    pub opacity: f32,
    pub invert: bool,
}

impl Default for MaskShape {
    fn default() -> Self {
        MaskShape {
            paths: Vec::new(),
            expansion: 0.0,
            feather: 0.0,
            opacity: 1.0,
            invert: false,
        }
    }
}

fn tame(v: f32, lo: f32, hi: f32, or: f32) -> f32 {
    if v.is_finite() { v.clamp(lo, hi) } else { or }
}

impl MaskShape {
    /// The recipe made safe.
    pub fn cleaned(mut self) -> MaskShape {
        self.expansion = tame(self.expansion, -MAX_MASK_RADIUS, MAX_MASK_RADIUS, 0.0);
        self.feather = tame(self.feather, 0.0, MAX_MASK_RADIUS, 0.0);
        self.opacity = tame(self.opacity, 0.0, 1.0, 1.0);
        let mut v = crate::vector::VectorData {
            paths: std::mem::take(&mut self.paths),
            ..Default::default()
        };
        v.sanitize();
        self.paths = v.paths;
        self
    }
}

/// How a track matte is used.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum MatteMode {
    /// Shows where the matte layer has something.
    #[default]
    Alpha,
    /// Shows where the matte layer has nothing.
    AlphaInverted,
    /// Shows where the matte layer is bright.
    Luma,
    /// Shows where the matte layer is dark.
    LumaInverted,
}

impl MatteMode {
    pub const ALL: [MatteMode; 4] = [
        MatteMode::Alpha,
        MatteMode::AlphaInverted,
        MatteMode::Luma,
        MatteMode::LumaInverted,
    ];

    pub fn id(self) -> &'static str {
        match self {
            MatteMode::Alpha => "alpha",
            MatteMode::AlphaInverted => "alpha_inverted",
            MatteMode::Luma => "luma",
            MatteMode::LumaInverted => "luma_inverted",
        }
    }

    pub fn parse(s: &str) -> Option<MatteMode> {
        MatteMode::ALL.into_iter().find(|m| m.id() == s.trim())
    }

    pub fn label(self) -> &'static str {
        match self {
            MatteMode::Alpha => "Alpha matte",
            MatteMode::AlphaInverted => "Alpha inverted matte",
            MatteMode::Luma => "Luma matte",
            MatteMode::LumaInverted => "Luma inverted matte",
        }
    }

    pub fn code(self) -> u8 {
        match self {
            MatteMode::Alpha => 0,
            MatteMode::AlphaInverted => 1,
            MatteMode::Luma => 2,
            MatteMode::LumaInverted => 3,
        }
    }

    pub fn from_code(c: u8) -> Option<MatteMode> {
        MatteMode::ALL.get(c as usize).copied()
    }

    fn inverted(self) -> bool {
        matches!(self, MatteMode::AlphaInverted | MatteMode::LumaInverted)
    }

    fn luma(self) -> bool {
        matches!(self, MatteMode::Luma | MatteMode::LumaInverted)
    }
}

impl Document {
    /// The layer used as the track matte of `id`: its sibling directly above it.
    pub fn matte_layer(&self, id: LayerId) -> Option<LayerId> {
        self.layer(id)?.matte?;
        self.layer_above(id)
    }

    /// The sibling drawn directly above `id` (the layer a track matte would use).
    pub fn layer_above(&self, id: LayerId) -> Option<LayerId> {
        let l = self.layer(id)?;
        let siblings = match l.parent {
            None => self.roots(),
            Some(p) => &self.layer(p)?.children,
        };
        let at = siblings.iter().position(|&c| c == id)?;
        siblings.get(at + 1).copied()
    }

    /// For `for_render`: every layer with a track matte becomes a group holding the layer and
    /// a knock-out of its matte; the matte layer leaves its list.
    pub(crate) fn build_mattes(&mut self) {
        let users: Vec<LayerId> = self
            .layers
            .iter()
            .flatten()
            .filter(|l| l.matte.is_some())
            .map(|l| l.id)
            .collect();
        for id in users {
            if let Some(m) = self.matte_layer(id)
                && self.layer(m).is_some_and(|l| l.matte.is_none())
            {
                self.build_matte(id, m);
            }
        }
    }

    fn build_matte(&mut self, id: LayerId, matte: LayerId) {
        use crate::layer::LayerKind;
        let Some(layer) = self.layer(id).cloned() else {
            return;
        };
        let Some(mode) = layer.matte else { return };
        let parent = layer.parent;
        let Ok(group) = self.add_layer(parent, layer.name.clone(), LayerKind::Group) else {
            return;
        };
        self.render_wrap.insert(id, group);
        let siblings = self.siblings_mut(parent);
        siblings.pop();
        if let Some(at) = siblings.iter().position(|&c| c == id) {
            siblings[at] = group;
        }
        siblings.retain(|&c| c != matte);
        if let Some(g) = self.layers[group.0 as usize].as_mut() {
            g.visible = layer.visible;
            g.opacity = layer.opacity;
            g.blend = layer.blend;
            g.clipped = layer.clipped;
            g.blend_if = layer.blend_if;
            g.children = vec![id];
        }
        if let Some(l) = self.layers[id.0 as usize].as_mut() {
            l.parent = Some(group);
            l.visible = true;
            l.opacity = 1.0;
            l.blend = crate::BlendMode::Normal;
            l.clipped = false;
            l.blend_if = None;
            l.matte = None;
        }
        // The matte, as alpha: itself, or its brightness through a luma-to-alpha filter.
        let mut source = matte;
        if let Some(m) = self.layers[matte.0 as usize].as_mut() {
            m.visible = true;
            m.parent = Some(group);
        }
        if mode.luma() {
            let Ok(lg) = self.add_layer(Some(group), "luma", LayerKind::Group) else {
                return;
            };
            if let Some(g) = self.layers[lg.0 as usize].as_mut() {
                g.children = vec![matte];
            }
            if let Some(m) = self.layers[matte.0 as usize].as_mut() {
                m.parent = Some(lg);
            }
            let _ = self.add_filter_layer(Some(lg), "luma to alpha", crate::Filter::LumaToAlpha);
            source = lg;
        }
        // Erase by the matte (inverted), or by its inverse (plain): a full fill with the matte
        // erased out of it.
        let Ok(knock) = self.add_layer(Some(group), "matte", LayerKind::Group) else {
            return;
        };
        if let Some(k) = self.layers[knock.0 as usize].as_mut() {
            k.blend = crate::BlendMode::Erase;
            k.children.clear();
        }
        if mode.inverted() {
            if let Some(k) = self.layers[knock.0 as usize].as_mut() {
                k.children = vec![source];
            }
            if let Some(s) = self.layers[source.0 as usize].as_mut() {
                s.parent = Some(knock);
            }
        } else {
            let fill = crate::fill::FillData::Solid {
                color: [1.0, 1.0, 1.0],
                alpha: 1.0,
            };
            let Ok(f) = self.add_fill_layer(Some(knock), "full", fill) else {
                return;
            };
            let Ok(cut) = self.add_layer(Some(knock), "cut", LayerKind::Group) else {
                return;
            };
            if let Some(c) = self.layers[cut.0 as usize].as_mut() {
                c.blend = crate::BlendMode::Erase;
                c.children = vec![source];
            }
            if let Some(s) = self.layers[source.0 as usize].as_mut() {
                s.parent = Some(cut);
            }
            if let Some(k) = self.layers[knock.0 as usize].as_mut() {
                k.children = vec![f, cut];
            }
        }
        if let Some(g) = self.layers[group.0 as usize].as_mut() {
            g.children = vec![id, knock];
        }
    }
}

/// Sets or removes a layer's animated mask together with the mask drawn from it (one undo
/// step; the mask before comes back on undo).
pub struct SetMaskShape {
    id: LayerId,
    shape: Option<MaskShape>,
    mask: Option<LayerMask>,
    done: bool,
}

impl SetMaskShape {
    pub fn new(id: LayerId, shape: Option<MaskShape>, mask: Option<LayerMask>) -> Self {
        SetMaskShape {
            id,
            shape: shape.map(MaskShape::cleaned),
            mask,
            done: false,
        }
    }

    fn swap(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let mask = doc.set_mask(self.id, self.mask.take())?;
        let l = doc
            .layer_mut(self.id)
            .ok_or(DocError::NoSuchLayer(self.id))?;
        let shape = std::mem::replace(&mut l.mask_shape, self.shape.take().map(Box::new));
        self.shape = shape.map(|b| *b);
        self.mask = mask;
        Ok(())
    }
}

impl Command for SetMaskShape {
    fn label(&self) -> &str {
        "Animated mask"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        self.swap(doc)?;
        self.done = true;
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        if !self.done {
            return Err(DocError::Invalid("revert without apply".into()));
        }
        self.swap(doc)?;
        self.done = false;
        Ok(())
    }
}

/// Sets or removes a layer's track matte.
pub struct SetMatte {
    id: LayerId,
    new: Option<MatteMode>,
    old: Option<Option<MatteMode>>,
}

impl SetMatte {
    pub fn new(id: LayerId, mode: Option<MatteMode>) -> Self {
        SetMatte {
            id,
            new: mode,
            old: None,
        }
    }
}

impl Command for SetMatte {
    fn label(&self) -> &str {
        "Track matte"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let l = doc
            .layer_mut(self.id)
            .ok_or(DocError::NoSuchLayer(self.id))?;
        self.old = Some(std::mem::replace(&mut l.matte, self.new));
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let old = self
            .old
            .take()
            .ok_or_else(|| DocError::Invalid("revert without apply".into()))?;
        let l = doc
            .layer_mut(self.id)
            .ok_or(DocError::NoSuchLayer(self.id))?;
        self.new = std::mem::replace(&mut l.matte, old);
        Ok(())
    }
}
