//! Live groups: a group whose children are combined by a statistic instead of being painted one
//! over the other (an "image stack").
//!
//! Rules (both renderers follow them, through `Document::stack_members` and
//! `GroupMode::combine`):
//! - Each STACKED child (a visible pixel layer, group or fill layer) is first drawn alone onto a
//!   transparent canvas, with its own opacity, mask, blend mode and blend ranges, exactly as an
//!   isolated group would draw it. Hidden children take no part.
//! - At most `MAX_STACK` (16) children are stacked: the lowest 16 visible ones. Children above
//!   that are ignored (the GPU binds one texture per child, and 16 is the least every card
//!   offers).
//! - At each pixel the statistic is taken over the children that have something there (alpha
//!   above 0); fully transparent samples are left out. Colour is straight (not premultiplied),
//!   linear light, per channel. The result's alpha is the HIGHEST alpha of the samples: the
//!   stack shows wherever any child shows, as strongly as the strongest one.
//! - Mean, Median, Maximum, Minimum, Range, Sum and Standard deviation treat every sample alike
//!   (a child's opacity only changes its alpha); Tone blend weights each sample by its alpha
//!   (opacity x mask x coverage), so a child at 50 % opacity counts half.
//! - Adjustment and live filter children cannot be stacked: they are applied, in their order,
//!   to the combined picture.
//! - From the outside a live group is an ordinary isolated group: its own mask, opacity, blend
//!   mode, clipping, fill opacity, blend ranges and effects work as for any group.
//!
//! Maximum, Minimum, Mean and Median over a stack of frames are the usual projections (star
//! trails = Maximum, removing passers-by = Median, noise reduction = Mean).

use crate::document::Document;
use crate::layer::{LayerId, LayerKind};

/// The most children a live group combines.
pub const MAX_STACK: usize = 16;

/// How a group combines its children.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GroupMode {
    /// An ordinary group: the children are painted one over the other.
    #[default]
    Normal,
    Mean,
    Median,
    Maximum,
    Minimum,
    /// Maximum minus minimum.
    Range,
    /// The samples added together, clipped to 0..1.
    Sum,
    /// Population standard deviation.
    StdDev,
    /// The mean weighted by each sample's alpha (opacity, mask and coverage).
    ToneBlend,
}

impl GroupMode {
    pub const ALL: [GroupMode; 9] = [
        GroupMode::Normal,
        GroupMode::Mean,
        GroupMode::Median,
        GroupMode::Maximum,
        GroupMode::Minimum,
        GroupMode::Range,
        GroupMode::Sum,
        GroupMode::StdDev,
        GroupMode::ToneBlend,
    ];

    pub fn label(self) -> &'static str {
        match self {
            GroupMode::Normal => "Normal",
            GroupMode::Mean => "Mean",
            GroupMode::Median => "Median",
            GroupMode::Maximum => "Maximum",
            GroupMode::Minimum => "Minimum",
            GroupMode::Range => "Range",
            GroupMode::Sum => "Sum",
            GroupMode::StdDev => "Standard deviation",
            GroupMode::ToneBlend => "Tone blend",
        }
    }

    /// The name used in files and by the agent API.
    pub fn code(self) -> &'static str {
        match self {
            GroupMode::Normal => "normal",
            GroupMode::Mean => "mean",
            GroupMode::Median => "median",
            GroupMode::Maximum => "max",
            GroupMode::Minimum => "min",
            GroupMode::Range => "range",
            GroupMode::Sum => "sum",
            GroupMode::StdDev => "stddev",
            GroupMode::ToneBlend => "tone_blend",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.code() == code)
    }

    /// The number the GPU shader uses (the position in `ALL`).
    pub fn index(self) -> u32 {
        Self::ALL.iter().position(|&m| m == self).unwrap_or(0) as u32
    }

    /// Whether the group combines its children by a statistic (anything but Normal).
    pub fn is_live(self) -> bool {
        self != GroupMode::Normal
    }

    /// Combines one pixel of each stacked child (linear, straight alpha, bottom first). See the
    /// module documentation for the rules. `Normal` paints the samples over each other.
    pub fn combine(self, samples: &[[f32; 4]]) -> [f32; 4] {
        if self == GroupMode::Normal {
            return samples.iter().fold([0.0; 4], |dst, s| over(dst, *s));
        }
        let mut alpha = 0.0f32;
        let mut n = 0usize;
        let mut weight = 0.0f32;
        for s in samples.iter().filter(|s| s[3] > 0.0) {
            alpha = alpha.max(s[3]);
            weight += s[3];
            n += 1;
        }
        if n == 0 {
            return [0.0; 4];
        }
        let present = || samples.iter().filter(|s| s[3] > 0.0);
        let mut out = [0.0, 0.0, 0.0, alpha.min(1.0)];
        for (c, slot) in out.iter_mut().take(3).enumerate() {
            *slot = match self {
                GroupMode::Normal | GroupMode::Mean => {
                    present().map(|s| s[c]).sum::<f32>() / n as f32
                }
                GroupMode::Median => {
                    let mut v = [0.0f32; MAX_STACK];
                    let mut k = 0;
                    for s in present().take(MAX_STACK) {
                        v[k] = s[c];
                        k += 1;
                    }
                    let v = &mut v[..k];
                    insertion_sort(v);
                    if k % 2 == 1 {
                        v[k / 2]
                    } else {
                        (v[k / 2 - 1] + v[k / 2]) * 0.5
                    }
                }
                GroupMode::Maximum => present().map(|s| s[c]).fold(f32::MIN, f32::max),
                GroupMode::Minimum => present().map(|s| s[c]).fold(f32::MAX, f32::min),
                GroupMode::Range => {
                    let hi = present().map(|s| s[c]).fold(f32::MIN, f32::max);
                    let lo = present().map(|s| s[c]).fold(f32::MAX, f32::min);
                    hi - lo
                }
                GroupMode::Sum => present().map(|s| s[c]).sum::<f32>().clamp(0.0, 1.0),
                GroupMode::StdDev => {
                    let mean = present().map(|s| s[c]).sum::<f32>() / n as f32;
                    let var = present()
                        .map(|s| (s[c] - mean) * (s[c] - mean))
                        .sum::<f32>()
                        / n as f32;
                    var.max(0.0).sqrt()
                }
                GroupMode::ToneBlend => {
                    present().map(|s| s[c] * s[3]).sum::<f32>() / weight.max(f32::MIN_POSITIVE)
                }
            };
        }
        out
    }
}

/// Sorts a few values; the same steps as the GPU shader (so ties and NaN-free input agree).
fn insertion_sort(v: &mut [f32]) {
    for i in 1..v.len() {
        let x = v[i];
        let mut j = i;
        while j > 0 && v[j - 1] > x {
            v[j] = v[j - 1];
            j -= 1;
        }
        v[j] = x;
    }
}

/// Straight-alpha "over".
fn over(dst: [f32; 4], src: [f32; 4]) -> [f32; 4] {
    let a = src[3] + dst[3] * (1.0 - src[3]);
    if a <= 0.0 {
        return [0.0; 4];
    }
    let mut out = [0.0, 0.0, 0.0, a];
    for c in 0..3 {
        out[c] = (src[c] * src[3] + dst[c] * dst[3] * (1.0 - src[3])) / a;
    }
    out
}

impl Document {
    /// The children of live group `group` that are stacked (visible pixel layers, groups and
    /// fill layers, bottom first, at most `MAX_STACK`) and the visible adjustment and filter
    /// layers that are applied to the combined picture afterwards (in their order).
    pub fn stack_members(&self, group: LayerId) -> (Vec<LayerId>, Vec<LayerId>) {
        let (mut stacked, mut after) = (Vec::new(), Vec::new());
        let Some(g) = self.layer(group) else {
            return (stacked, after);
        };
        for &c in &g.children {
            let Some(l) = self.layer(c) else { continue };
            if !l.visible {
                continue;
            }
            match l.kind {
                LayerKind::Pixel | LayerKind::Group | LayerKind::Fill => {
                    if stacked.len() < MAX_STACK {
                        stacked.push(c);
                    }
                }
                LayerKind::Adjustment | LayerKind::LiveFilter => after.push(c),
                _ => {}
            }
        }
        (stacked, after)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::{Command, SetGroupMode};

    fn near(a: [f32; 4], b: [f32; 4]) -> bool {
        a.iter().zip(&b).all(|(x, y)| (x - y).abs() < 1e-6)
    }

    const A: [f32; 4] = [0.1, 0.8, 0.4, 1.0];
    const B: [f32; 4] = [0.5, 0.2, 0.4, 1.0];
    const C: [f32; 4] = [0.3, 0.5, 1.0, 0.5];

    #[test]
    fn codes_round_trip_and_unknown_codes_are_refused() {
        for m in GroupMode::ALL {
            assert_eq!(GroupMode::from_code(m.code()), Some(m));
            assert_eq!(GroupMode::ALL[m.index() as usize], m);
        }
        assert_eq!(GroupMode::from_code("Median"), None);
        assert_eq!(GroupMode::from_code(""), None);
        assert!(!GroupMode::Normal.is_live() && GroupMode::Sum.is_live());
    }

    #[test]
    fn every_mode_gives_the_hand_computed_answer() {
        let s = [A, B, C];
        let m = |mode: GroupMode| mode.combine(&s);
        assert!(near(m(GroupMode::Mean), [0.3, 0.5, 0.6, 1.0]));
        assert!(near(m(GroupMode::Median), [0.3, 0.5, 0.4, 1.0]));
        assert!(near(m(GroupMode::Maximum), [0.5, 0.8, 1.0, 1.0]));
        assert!(near(m(GroupMode::Minimum), [0.1, 0.2, 0.4, 1.0]));
        assert!(near(m(GroupMode::Range), [0.4, 0.6, 0.6, 1.0]));
        assert!(near(m(GroupMode::Sum), [0.9, 1.0, 1.0, 1.0]));
        // Red: 0.1, 0.5, 0.3 -> mean 0.3, deviations -0.2, 0.2, 0 -> sqrt(0.08 / 3).
        let sd = m(GroupMode::StdDev);
        assert!((sd[0] - (0.08f32 / 3.0).sqrt()).abs() < 1e-6);
        // Blue: 0.4, 0.4, 1.0 -> mean 0.6 -> sqrt(0.24 / 3).
        assert!((sd[2] - (0.24f32 / 3.0).sqrt()).abs() < 1e-6);
        // Weights 1, 1, 0.5: red (0.1 + 0.5 + 0.15) / 2.5.
        let tb = m(GroupMode::ToneBlend);
        assert!((tb[0] - 0.75 / 2.5).abs() < 1e-6);
        assert!((tb[2] - (0.4 + 0.4 + 0.5) / 2.5).abs() < 1e-6);
        // An even count takes the mean of the two middle values.
        let med = GroupMode::Median.combine(&[A, B]);
        assert!(near(med, [0.3, 0.5, 0.4, 1.0]));
    }

    #[test]
    fn transparent_samples_are_left_out_and_alpha_is_the_highest() {
        let clear = [0.9, 0.9, 0.9, 0.0];
        assert!(near(GroupMode::Mean.combine(&[clear, C]), C));
        assert!(near(GroupMode::Minimum.combine(&[C, clear]), C));
        let half = [0.2, 0.2, 0.2, 0.25];
        let r = GroupMode::Mean.combine(&[half, C]);
        assert!((r[3] - 0.5).abs() < 1e-6 && (r[0] - 0.25).abs() < 1e-6);
        assert_eq!(GroupMode::Median.combine(&[clear, clear]), [0.0; 4]);
        assert_eq!(GroupMode::Sum.combine(&[]), [0.0; 4]);
    }

    #[test]
    fn a_single_child_comes_through_unchanged_where_the_mode_allows() {
        for m in [
            GroupMode::Normal,
            GroupMode::Mean,
            GroupMode::Median,
            GroupMode::Maximum,
            GroupMode::Minimum,
            GroupMode::Sum,
            GroupMode::ToneBlend,
        ] {
            assert!(near(m.combine(&[C]), C), "{m:?}");
        }
        // Spread statistics of one sample are zero (black, with the sample's alpha).
        assert!(near(GroupMode::Range.combine(&[C]), [0.0, 0.0, 0.0, 0.5]));
        assert!(near(GroupMode::StdDev.combine(&[C]), [0.0, 0.0, 0.0, 0.5]));
    }

    #[test]
    fn hidden_and_effect_children_are_not_stacked_and_the_stack_is_capped() {
        let mut doc = Document::new(4, 4, 72.0);
        let g = doc.add_layer(None, "g", LayerKind::Group).unwrap();
        let mut pixels = Vec::new();
        for i in 0..20 {
            pixels.push(
                doc.add_layer(Some(g), format!("p{i}"), LayerKind::Pixel)
                    .unwrap(),
            );
        }
        doc.layer_mut(pixels[0]).unwrap().visible = false;
        let adj = doc
            .add_adjustment_layer(Some(g), "a", crate::Adjustment::Invert)
            .unwrap();
        let (stacked, after) = doc.stack_members(g);
        assert_eq!(stacked.len(), MAX_STACK);
        assert_eq!(stacked[0], pixels[1]);
        assert_eq!(after, vec![adj]);
        let empty = doc.add_layer(None, "e", LayerKind::Group).unwrap();
        assert_eq!(doc.stack_members(empty), (vec![], vec![]));
    }

    #[test]
    fn setting_the_mode_is_undoable() {
        let mut doc = Document::new(4, 4, 72.0);
        let g = doc.add_layer(None, "g", LayerKind::Group).unwrap();
        let mut cmd = SetGroupMode::new(g, GroupMode::Median);
        cmd.apply(&mut doc).unwrap();
        assert_eq!(doc.layer(g).unwrap().group_mode, GroupMode::Median);
        cmd.revert(&mut doc).unwrap();
        assert_eq!(doc.layer(g).unwrap().group_mode, GroupMode::Normal);
    }
}
