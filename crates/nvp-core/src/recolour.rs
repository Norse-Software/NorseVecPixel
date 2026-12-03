//! Recolour Artwork: find the distinct colours a set of shapes uses and map them to other
//! colours (replace one by one, shift hue/saturation/lightness, pick at random from a colour
//! group, or snap to the nearest colour of a group by CIEDE2000). Pure functions on
//! `VectorData`; the window and the API wrap them in one undo step.
//!
//! Solid fills and strokes and the stops of gradients (also in the extra Appearance entries)
//! are recoloured. Pattern paints keep their colours (a picture pattern has no single colour
//! and a built-in one is recoloured in the Shape panel).

use crate::adjust::{hsl_to_rgb, rgb_to_hsl};
use crate::lab::{White, delta_e2000, rgb_to_lab};
use crate::vector::{ExtraKind, GradientStop, Paint, StrokeStyle, VectorData};

/// What to do with the colours.
#[derive(Clone, Debug, PartialEq)]
pub enum RecolourOp {
    /// Change listed colours into others; colours not listed stay.
    Replace(Vec<([u8; 3], [u8; 3])>),
    /// Hue in degrees (-360..360), saturation and lightness added (-1..1).
    Shift {
        hue: f32,
        saturation: f32,
        lightness: f32,
    },
    /// Every distinct colour becomes a random member of the group (the same seed gives the same
    /// result).
    Randomise { group: Vec<[u8; 3]>, seed: u64 },
    /// Every distinct colour becomes the nearest member of the group.
    Map { group: Vec<[u8; 3]> },
}

fn visit_paint(p: &Paint, out: &mut Vec<[u8; 3]>) {
    let mut add = |c: [u8; 4]| {
        let rgb = [c[0], c[1], c[2]];
        if !out.contains(&rgb) {
            out.push(rgb);
        }
    };
    match p {
        Paint::Solid(c) => add(*c),
        Paint::Linear { stops, .. } | Paint::Radial { stops, .. } => {
            for s in stops {
                add(s.color);
            }
        }
        Paint::Pattern(_) => {}
    }
}

/// The distinct colours of `data` in the order they first appear (fill, stroke, extras).
pub fn colours_used(data: &VectorData) -> Vec<[u8; 3]> {
    let mut out = Vec::new();
    if let Some(f) = &data.fill {
        visit_paint(f, &mut out);
    }
    if let Some(s) = &data.stroke {
        visit_paint(&s.paint, &mut out);
    }
    for e in &data.extras {
        match &e.kind {
            ExtraKind::Fill(p) => visit_paint(p, &mut out),
            ExtraKind::Stroke(s) => visit_paint(&s.paint, &mut out),
        }
    }
    out
}

/// The distinct colours of several shapes.
pub fn colours_used_by<'a>(shapes: impl IntoIterator<Item = &'a VectorData>) -> Vec<[u8; 3]> {
    let mut out: Vec<[u8; 3]> = Vec::new();
    for d in shapes {
        for c in colours_used(d) {
            if !out.contains(&c) {
                out.push(c);
            }
        }
    }
    out
}

fn map_paint(p: &Paint, map: &dyn Fn([u8; 3]) -> [u8; 3]) -> Paint {
    let colour = |c: [u8; 4]| {
        let n = map([c[0], c[1], c[2]]);
        [n[0], n[1], n[2], c[3]]
    };
    let stops = |s: &[GradientStop]| -> Vec<GradientStop> {
        s.iter()
            .map(|g| GradientStop {
                pos: g.pos,
                color: colour(g.color),
            })
            .collect()
    };
    match p {
        Paint::Solid(c) => Paint::Solid(colour(*c)),
        Paint::Linear {
            from,
            to,
            stops: s,
            spread,
        } => Paint::Linear {
            from: *from,
            to: *to,
            stops: stops(s),
            spread: *spread,
        },
        Paint::Radial {
            center,
            radius,
            stops: s,
            spread,
            warp,
        } => Paint::Radial {
            center: *center,
            radius: *radius,
            stops: stops(s),
            spread: *spread,
            warp: *warp,
        },
        Paint::Pattern(_) => p.clone(),
    }
}

/// `data` with every colour passed through `map` (alpha stays). A link to a global colour is
/// dropped when the colour it covers changed.
pub fn map_colours(data: &VectorData, map: &dyn Fn([u8; 3]) -> [u8; 3]) -> VectorData {
    let mut out = data.clone();
    out.fill = data.fill.as_ref().map(|p| map_paint(p, map));
    out.stroke = data.stroke.as_ref().map(|s| StrokeStyle {
        paint: map_paint(&s.paint, map),
        ..s.clone()
    });
    for e in &mut out.extras {
        match &mut e.kind {
            ExtraKind::Fill(p) => *p = map_paint(p, map),
            ExtraKind::Stroke(s) => s.paint = map_paint(&s.paint, map),
        }
    }
    if out.fill != data.fill {
        out.global_fill = None;
    }
    if out.stroke.as_ref().map(|s| &s.paint) != data.stroke.as_ref().map(|s| &s.paint) {
        out.global_stroke = None;
    }
    out
}

/// A colour moved in HSL: `hue` in degrees, `saturation` and `lightness` added.
pub fn shift_hsl(rgb: [u8; 3], hue: f32, saturation: f32, lightness: f32) -> [u8; 3] {
    let (h, s, l) = rgb_to_hsl(rgb.map(|v| f32::from(v) / 255.0));
    let out = hsl_to_rgb(
        h + hue / 360.0,
        (s + saturation).clamp(0.0, 1.0),
        (l + lightness).clamp(0.0, 1.0),
    );
    out.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
}

fn lab_of(rgb: [u8; 3]) -> [f64; 3] {
    rgb_to_lab(rgb.map(|v| f64::from(v) / 255.0), White::D65)
}

/// The member of `group` closest to `rgb` by CIEDE2000 (`rgb` itself when the group is empty).
pub fn nearest(rgb: [u8; 3], group: &[[u8; 3]]) -> [u8; 3] {
    let lab = lab_of(rgb);
    group
        .iter()
        .copied()
        .min_by(|a, b| delta_e2000(lab, lab_of(*a)).total_cmp(&delta_e2000(lab, lab_of(*b))))
        .unwrap_or(rgb)
}

fn hash(seed: u64, rgb: [u8; 3]) -> u64 {
    let mut x = seed
        ^ (u64::from(rgb[0]) << 32 | u64::from(rgb[1]) << 16 | u64::from(rgb[2]))
            .wrapping_mul(0x9E37_79B9_7F4A_7C15);
    x ^= x >> 30;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

impl RecolourOp {
    /// What each of `used` becomes. Colours that stay are left out.
    pub fn mapping(&self, used: &[[u8; 3]]) -> Vec<([u8; 3], [u8; 3])> {
        let mut out = Vec::new();
        for &c in used {
            let n = match self {
                RecolourOp::Replace(pairs) => pairs
                    .iter()
                    .find(|(from, _)| *from == c)
                    .map_or(c, |(_, to)| *to),
                RecolourOp::Shift {
                    hue,
                    saturation,
                    lightness,
                } => shift_hsl(c, *hue, *saturation, *lightness),
                RecolourOp::Randomise { group, seed } => {
                    if group.is_empty() {
                        c
                    } else {
                        group[(hash(*seed, c) % group.len() as u64) as usize]
                    }
                }
                RecolourOp::Map { group } => nearest(c, group),
            };
            if n != c {
                out.push((c, n));
            }
        }
        out
    }

    /// `data` recoloured, given the mapping for all the shapes taking part.
    pub fn apply_mapping(data: &VectorData, mapping: &[([u8; 3], [u8; 3])]) -> VectorData {
        map_colours(data, &|c| {
            mapping
                .iter()
                .find(|(from, _)| *from == c)
                .map_or(c, |(_, to)| *to)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vector::{Extra, SubPath};

    fn shape() -> VectorData {
        VectorData {
            paths: vec![SubPath {
                nodes: vec![],
                closed: true,
            }],
            fill: Some(Paint::Solid([255, 0, 0, 128])),
            stroke: Some(StrokeStyle::solid([0, 0, 255, 255], 2.0)),
            extras: vec![Extra::fill(Paint::Linear {
                from: (0.0, 0.0),
                to: (1.0, 0.0),
                stops: vec![
                    GradientStop {
                        pos: 0.0,
                        color: [255, 0, 0, 255],
                    },
                    GradientStop {
                        pos: 1.0,
                        color: [0, 255, 0, 40],
                    },
                ],
                spread: Default::default(),
            })],
            ..VectorData::default()
        }
    }

    #[test]
    fn distinct_colours_are_found_in_order_including_gradient_stops() {
        assert_eq!(
            colours_used(&shape()),
            vec![[255, 0, 0], [0, 0, 255], [0, 255, 0]]
        );
    }

    #[test]
    fn replacing_keeps_alpha_and_other_colours_and_drops_stale_links() {
        let mut d = shape();
        d.global_fill = Some(4);
        d.global_stroke = Some(5);
        let op = RecolourOp::Replace(vec![([255, 0, 0], [1, 2, 3])]);
        let m = op.mapping(&colours_used(&d));
        let out = RecolourOp::apply_mapping(&d, &m);
        assert_eq!(out.fill, Some(Paint::Solid([1, 2, 3, 128])));
        assert_eq!(out.stroke, d.stroke);
        assert_eq!(out.global_fill, None);
        assert_eq!(out.global_stroke, Some(5));
        match &out.extras[0].kind {
            ExtraKind::Fill(Paint::Linear { stops, .. }) => {
                assert_eq!(stops[0].color, [1, 2, 3, 255]);
                assert_eq!(stops[1].color, [0, 255, 0, 40]);
            }
            _ => panic!(),
        }
    }

    #[test]
    fn hue_shift_by_a_third_turns_red_into_green_and_grey_stays_grey() {
        let g = shift_hsl([255, 0, 0], 120.0, 0.0, 0.0);
        assert_eq!(g, [0, 255, 0]);
        assert_eq!(shift_hsl([128, 128, 128], 200.0, 0.0, 0.0), [128, 128, 128]);
        assert_eq!(shift_hsl([255, 0, 0], 0.0, 0.0, 0.0), [255, 0, 0]);
        // Lightness up makes white and clamps.
        assert_eq!(shift_hsl([200, 200, 200], 0.0, 0.0, 1.0), [255, 255, 255]);
    }

    #[test]
    fn mapping_to_a_group_picks_the_perceptually_nearest_colour() {
        let group = [[250, 10, 10], [10, 10, 250], [240, 240, 240]];
        assert_eq!(nearest([200, 30, 30], &group), [250, 10, 10]);
        assert_eq!(nearest([30, 30, 200], &group), [10, 10, 250]);
        assert_eq!(nearest([255, 255, 255], &group), [240, 240, 240]);
        assert_eq!(nearest([1, 2, 3], &[]), [1, 2, 3]);
    }

    #[test]
    fn random_picks_are_repeatable_and_stay_in_the_group() {
        let group = vec![[1, 1, 1], [2, 2, 2], [3, 3, 3]];
        let used = colours_used(&shape());
        let op = RecolourOp::Randomise {
            group: group.clone(),
            seed: 7,
        };
        let a = op.mapping(&used);
        assert_eq!(a, op.mapping(&used));
        assert!(a.iter().all(|(_, to)| group.contains(to)));
        let other = RecolourOp::Randomise { group, seed: 8 }.mapping(&used);
        assert_ne!(a, other);
    }
}
