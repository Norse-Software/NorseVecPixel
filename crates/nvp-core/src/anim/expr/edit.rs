//! Changing expressions in the animation data (the program and agents make one undo step of
//! each change through `SetAnim`).

use crate::anim::curve::Key;
use crate::anim::time::Time;
use crate::anim::{AnimData, Prop, prop, xform};
use crate::document::Document;
use crate::layer::LayerId;

impl AnimData {
    /// Sets (Some) or removes (None or empty text) the expression of a property; returns
    /// false when the property cannot be animated or the document has too many tracks. A
    /// property that had no track gets one: a transform channel keeps its still value in the
    /// layer's base, any other property gets a key at `t` with its value now (the value the
    /// expression starts from).
    pub fn set_expression(
        &mut self,
        doc: &Document,
        layer: LayerId,
        p: Prop,
        text: Option<&str>,
        t: Time,
    ) -> bool {
        if !prop::applies(doc, layer, p) {
            return false;
        }
        let text = text.map(str::trim_end).filter(|s| !s.trim().is_empty());
        let Some(text) = text else {
            let had = self
                .track(layer, p)
                .is_some_and(|tr| tr.expression.is_some());
            if had && let Some(tr) = self.track_mut(layer, p) {
                tr.expression = None;
                tr.expression_on = true;
            }
            // A track that only held the expression goes with it.
            if had && self.track(layer, p).is_some_and(|tr| tr.keys.is_empty()) {
                self.remove_track(layer, p);
            }
            return true;
        };
        let text = if text.len() > crate::anim::MAX_EXPRESSION {
            let mut cut = crate::anim::MAX_EXPRESSION;
            while !text.is_char_boundary(cut) {
                cut -= 1;
            }
            &text[..cut]
        } else {
            text
        };
        if p.is_transform() && !self.has_transform(layer) {
            let anchor = xform::default_anchor(doc, layer);
            if let Some(parts) = xform::current_parts(doc, layer, anchor) {
                self.set_xf_base(layer, parts);
            }
        }
        let start = if self.track(layer, p).is_none() && !p.is_transform() {
            prop::read(doc, layer, p)
        } else {
            None
        };
        let Some(tr) = self.track_mut(layer, p) else {
            return false;
        };
        if tr.keys.is_empty()
            && let Some(v) = start
        {
            tr.put(Key::new(t, v), false);
        }
        tr.expression = Some(text.to_string());
        tr.expression_on = true;
        true
    }

    /// Switches an expression on or off (it is kept); false when there is none.
    pub fn set_expression_on(&mut self, layer: LayerId, p: Prop, on: bool) -> bool {
        if self
            .track(layer, p)
            .is_none_or(|tr| tr.expression.is_none())
        {
            return false;
        }
        if let Some(tr) = self.track_mut(layer, p) {
            tr.expression_on = on;
        }
        true
    }

    /// Every expression: layer, property, text, switched on.
    pub fn expressions(&self) -> impl Iterator<Item = (LayerId, Prop, &str, bool)> {
        self.tracks().filter_map(|t| {
            t.expression
                .as_deref()
                .map(|e| (t.layer, t.prop, e, t.expression_on))
        })
    }
}
