//! Layer effects (layer styles): looks that belong to one layer and follow its shape: outer
//! glow, drop shadow, inner glow, inner shadow, stroke and colour overlay.
//!
//! The effects are stored on the layer (`Layer::effects`). For drawing, `Document::for_render`
//! turns a layer with effects into a group that holds the layer and a live filter layer, so the
//! renderers (CPU and GPU) need no code of their own for effects.

use crate::{Command, DocError, Document, Filter, LayerId, LayerKind};

/// The glow around a layer's shape.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OuterGlow {
    /// The colour as displayed (sRGB, 0..=1 per channel).
    pub color: [f32; 3],
    /// 0..=1
    pub opacity: f32,
    /// How far it spreads: the blur's standard deviation in pixels, 0..=100.
    pub size: f32,
    /// 0..=1: how dense it is close to the edge.
    pub spread: f32,
}

impl OuterGlow {
    /// A starting point with a visible effect.
    pub fn standard() -> Self {
        Self {
            color: [1.0, 0.85, 0.3],
            opacity: 0.85,
            size: 12.0,
            spread: 0.3,
        }
    }

    /// The numbers brought into range (odd files cannot make something the renderers refuse).
    pub fn cleaned(self) -> Self {
        let f = |v: f32, lo: f32, hi: f32, d: f32| if v.is_finite() { v.clamp(lo, hi) } else { d };
        Self {
            color: [
                f(self.color[0], 0.0, 1.0, 1.0),
                f(self.color[1], 0.0, 1.0, 0.85),
                f(self.color[2], 0.0, 1.0, 0.3),
            ],
            opacity: f(self.opacity, 0.0, 1.0, 0.85),
            size: f(self.size, 0.0, crate::filter::MAX_BLUR, 12.0),
            spread: f(self.spread, 0.0, 1.0, 0.3),
        }
    }

    pub fn filter(self) -> Filter {
        Filter::OuterGlow {
            color: self.color,
            opacity: self.opacity,
            size: self.size,
            spread: self.spread,
        }
    }
}

/// The effect slots, in the order they are applied (bottom to top of what the layer shows):
/// the key is what files and the window use, then the filter kind that makes it.
pub const SLOTS: [(&str, &str); 10] = [
    ("color_overlay", "color_overlay"),
    ("gradient_overlay", "gradient_overlay"),
    ("pattern_overlay", "pattern_overlay"),
    ("satin", "satin"),
    ("inner_glow", "inner_shade"),
    ("inner_shadow", "inner_shade"),
    ("bevel", "bevel"),
    ("stroke", "stroke"),
    ("outer_glow", "outer_glow"),
    ("drop_shadow", "drop_shadow"),
];

/// What a layer has on it besides its pixels. Every slot is a live filter of the right kind
/// that acts on the layer's own picture (see `SLOTS`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LayerEffects {
    pub outer_glow: Option<OuterGlow>,
    pub drop_shadow: Option<Filter>,
    pub inner_shadow: Option<Filter>,
    pub inner_glow: Option<Filter>,
    pub stroke: Option<Filter>,
    pub color_overlay: Option<Filter>,
    pub gradient_overlay: Option<Filter>,
    pub pattern_overlay: Option<Filter>,
    pub satin: Option<Filter>,
    pub bevel: Option<Filter>,
}

impl LayerEffects {
    /// A slot's filter (the outer glow too), by its key in `SLOTS`.
    pub fn slot(&self, key: &str) -> Option<Filter> {
        match key {
            "outer_glow" => self.outer_glow.map(OuterGlow::filter),
            "drop_shadow" => self.drop_shadow,
            "inner_shadow" => self.inner_shadow,
            "inner_glow" => self.inner_glow,
            "stroke" => self.stroke,
            "color_overlay" => self.color_overlay,
            "gradient_overlay" => self.gradient_overlay,
            "pattern_overlay" => self.pattern_overlay,
            "satin" => self.satin,
            "bevel" => self.bevel,
            _ => None,
        }
    }

    /// Puts a filter in a slot (`None` empties it). A filter of the wrong kind is refused.
    pub fn set_slot(&mut self, key: &str, filter: Option<Filter>) -> bool {
        let Some(&(_, kind)) = SLOTS.iter().find(|(k, _)| *k == key) else {
            return false;
        };
        if filter.is_some_and(|f| f.kind() != kind) {
            return false;
        }
        match key {
            "outer_glow" => {
                self.outer_glow = filter.and_then(|f| match f {
                    Filter::OuterGlow {
                        color,
                        opacity,
                        size,
                        spread,
                    } => Some(OuterGlow {
                        color,
                        opacity,
                        size,
                        spread,
                    }),
                    _ => None,
                });
            }
            "drop_shadow" => self.drop_shadow = filter,
            "inner_shadow" => self.inner_shadow = filter,
            "inner_glow" => self.inner_glow = filter,
            "stroke" => self.stroke = filter,
            "gradient_overlay" => self.gradient_overlay = filter,
            "pattern_overlay" => self.pattern_overlay = filter,
            "satin" => self.satin = filter,
            "bevel" => self.bevel = filter,
            _ => self.color_overlay = filter,
        }
        true
    }

    /// The standard setting for a slot: something visible.
    pub fn standard(key: &str) -> Option<Filter> {
        match key {
            "outer_glow" => Some(OuterGlow::standard().filter()),
            "inner_glow" => Some(Filter::InnerShade {
                color: [1.0, 0.9, 0.4],
                opacity: 0.8,
                size: 8.0,
                choke: 0.0,
                dx: 0.0,
                dy: 0.0,
            }),
            _ => SLOTS
                .iter()
                .find(|(k, _)| *k == key)
                .and_then(|(_, kind)| Filter::default_for(kind)),
        }
    }

    /// The filters to apply, in order, with a name for each.
    pub fn filters(&self) -> Vec<(&'static str, Filter)> {
        SLOTS
            .iter()
            .filter_map(|&(key, _)| self.slot(key).map(|f| (key, f)))
            .collect()
    }

    pub fn cleaned(self) -> Self {
        let mut out = Self {
            outer_glow: self.outer_glow.map(OuterGlow::cleaned),
            ..Self::default()
        };
        for &(key, kind) in &SLOTS {
            if key == "outer_glow" {
                continue;
            }
            // Through `from_params` so every number is brought into range.
            let clean = self
                .slot(key)
                .filter(|f| f.kind() == kind)
                .and_then(|f| Filter::from_params(kind, &f.params()));
            out.set_slot(key, clean);
        }
        out
    }

    /// Nothing visible would be drawn.
    pub fn is_identity(&self) -> bool {
        self.filters().iter().all(|(_, f)| f.is_identity())
    }
}

impl Document {
    /// The layer's effects, if it has any.
    pub fn effects(&self, id: LayerId) -> Option<&LayerEffects> {
        self.layer(id)?.effects.as_ref()
    }

    /// Whether any layer has an effect that shows.
    pub fn has_effects(&self) -> bool {
        self.walk()
            .into_iter()
            .any(|id| self.effects(id).is_some_and(|e| !e.is_identity()))
    }

    /// Sets the effects of a layer (`None` = none); returns the old ones. Not for adjustment and
    /// filter layers.
    pub fn set_effects(
        &mut self,
        id: LayerId,
        effects: Option<LayerEffects>,
    ) -> Result<Option<LayerEffects>, DocError> {
        let kind = self.layer(id).ok_or(DocError::NoSuchLayer(id))?.kind;
        if matches!(kind, LayerKind::Adjustment | LayerKind::LiveFilter) {
            return Err(DocError::Invalid(
                "adjustment and filter layers have no effects".into(),
            ));
        }
        let effects = effects
            .map(LayerEffects::cleaned)
            .filter(|e| *e != LayerEffects::default());
        let layer = self.layer_mut(id).ok_or(DocError::NoSuchLayer(id))?;
        Ok(std::mem::replace(&mut layer.effects, effects))
    }
}

/// Changes the effects of a layer (one undo step).
pub struct SetEffects {
    id: LayerId,
    new: Option<LayerEffects>,
    old: Option<Option<LayerEffects>>,
}

impl SetEffects {
    pub fn new(id: LayerId, effects: Option<LayerEffects>) -> Self {
        Self {
            id,
            new: effects,
            old: None,
        }
    }
}

impl Command for SetEffects {
    fn label(&self) -> &str {
        "Layer effects"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        self.old = Some(doc.set_effects(self.id, self.new)?);
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let old = self
            .old
            .take()
            .ok_or_else(|| DocError::Invalid("not applied".into()))?;
        doc.set_effects(self.id, old)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::History;

    #[test]
    fn slots_hold_the_right_kind_and_are_cleaned_and_ordered() {
        let mut e = LayerEffects::default();
        for (key, _) in SLOTS {
            assert!(e.set_slot(key, LayerEffects::standard(key)), "{key}");
            assert!(e.slot(key).is_some(), "{key}");
        }
        // The wrong kind for a slot, and an unknown slot, are refused.
        assert!(!e.set_slot("stroke", Filter::default_for("bloom")));
        assert!(!e.set_slot("nonsense", None));
        // The order they are applied in.
        let keys: Vec<&str> = e.filters().iter().map(|(k, _)| *k).collect();
        assert_eq!(
            keys,
            [
                "color_overlay",
                "gradient_overlay",
                "pattern_overlay",
                "satin",
                "inner_glow",
                "inner_shadow",
                "bevel",
                "stroke",
                "outer_glow",
                "drop_shadow"
            ]
        );
        // Hostile numbers are brought into range.
        e.drop_shadow = Some(Filter::DropShadow {
            color: [9.0, f32::NAN, -1.0],
            opacity: 5.0,
            size: 1e9,
            spread: 2.0,
            dx: 1e9,
            dy: f32::INFINITY,
        });
        let c = e.cleaned();
        if let Some(Filter::DropShadow {
            opacity, size, dx, ..
        }) = c.drop_shadow
        {
            assert!(opacity <= 1.0 && size <= crate::filter::MAX_BLUR);
            assert!(dx <= crate::filter::MAX_OFFSET);
        } else {
            panic!("the shadow went missing");
        }
        // Emptying every slot is the identity.
        for (key, _) in SLOTS {
            e.set_slot(key, None);
        }
        assert!(e.is_identity() && e == LayerEffects::default());
    }

    #[test]
    fn effects_are_set_cleaned_and_undone() {
        let mut doc = Document::new(40, 40, 72.0);
        let id = doc.add_layer(None, "Logo", LayerKind::Pixel).unwrap();
        let wild = OuterGlow {
            color: [2.0, f32::NAN, -1.0],
            opacity: 7.0,
            size: 1e9,
            spread: 0.5,
        };
        let mut h = History::new();
        h.execute(
            Box::new(SetEffects::new(
                id,
                Some(LayerEffects {
                    outer_glow: Some(wild),
                    ..Default::default()
                }),
            )),
            &mut doc,
        )
        .unwrap();
        let g = doc.effects(id).unwrap().outer_glow.unwrap();
        assert_eq!(g.color[0], 1.0);
        assert_eq!(g.color[2], 0.0);
        assert_eq!((g.opacity, g.size), (1.0, crate::filter::MAX_BLUR));
        assert!(doc.has_effects());
        h.undo(&mut doc).unwrap();
        assert!(doc.effects(id).is_none() && !doc.has_effects());
        h.redo(&mut doc).unwrap();
        assert!(doc.effects(id).is_some());
        // An empty set of effects is stored as none; adjustment layers refuse effects.
        doc.set_effects(id, Some(LayerEffects::default())).unwrap();
        assert!(doc.effects(id).is_none());
        let adj = doc
            .add_adjustment_layer(None, "a", crate::Adjustment::Invert)
            .unwrap();
        assert!(
            doc.set_effects(
                adj,
                Some(LayerEffects {
                    outer_glow: Some(OuterGlow::standard()),
                    ..Default::default()
                })
            )
            .is_err()
        );
    }

    #[test]
    fn a_layer_with_a_glow_is_drawn_as_a_group_of_the_layer_and_a_glow_filter() {
        let mut doc = Document::new(40, 40, 72.0);
        let below = doc.add_layer(None, "below", LayerKind::Pixel).unwrap();
        let logo = doc.add_layer(None, "Logo", LayerKind::Pixel).unwrap();
        let above = doc.add_layer(None, "above", LayerKind::Pixel).unwrap();
        {
            let l = doc.layer_mut(logo).unwrap();
            l.opacity = 0.5;
            l.blend = crate::BlendMode::Multiply;
        }
        assert!(matches!(doc.for_render(), std::borrow::Cow::Borrowed(_)));
        doc.set_effects(
            logo,
            Some(LayerEffects {
                outer_glow: Some(OuterGlow::standard()),
                ..Default::default()
            }),
        )
        .unwrap();
        let shown = doc.for_render();
        assert!(matches!(shown, std::borrow::Cow::Owned(_)));
        assert_eq!(
            shown.revision(),
            doc.revision(),
            "caches keyed by revision still fit"
        );
        let roots = shown.roots().to_vec();
        assert_eq!(roots.len(), 3);
        assert_eq!((roots[0], roots[2]), (below, above));
        let group = shown.layer(roots[1]).unwrap();
        assert_eq!(group.kind, LayerKind::Group);
        assert_eq!(
            (group.opacity, group.blend),
            (0.5, crate::BlendMode::Multiply)
        );
        assert_eq!(group.children.len(), 2);
        assert_eq!(group.children[0], logo);
        let inner = shown.layer(logo).unwrap();
        assert_eq!(
            (inner.opacity, inner.blend),
            (1.0, crate::BlendMode::Normal)
        );
        let fx = shown.layer(group.children[1]).unwrap();
        assert_eq!(fx.kind, LayerKind::LiveFilter);
        assert!(matches!(
            shown.filter(fx.id),
            Some(Filter::OuterGlow { .. })
        ));
        // The document itself is untouched.
        assert_eq!(doc.roots().len(), 3);
        assert_eq!(doc.layer(logo).unwrap().opacity, 0.5);
    }
}
