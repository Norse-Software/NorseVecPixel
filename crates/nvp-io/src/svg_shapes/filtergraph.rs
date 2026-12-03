//! Reads the primitive graph of an SVG filter symbolically.
//!
//! `plan_filters` knows a few fixed primitive orders. This module follows the inputs and results
//! of ANY chain of blur, offset, flood, composite, blend, merge and colour-matrix primitives
//! and says what the chain comes to: a drop shadow, an outer glow, a colour overlay, a blur of
//! the group or the group itself. Every primitive is given a small value that says what its
//! output is (`V`); a chain that cannot be told apart from those is `V::Other`.
//!
//! When the chain does not reduce, `fallback` decides between the two honest outcomes: filters
//! that move pixels around (turbulence, displacement, morphology, convolution, lighting, tile,
//! image) cannot be dropped without changing the drawing's shape, so the group is drawn as one
//! picture; filters that only change colour or blend things (colour matrix, component transfer,
//! blend, unknown chains of blur/offset/merge) are left out, the shapes stay editable and a
//! note names the filter.

use resvg::usvg;
use usvg::filter::{CompositeOperator as Op, Input, Kind};

use super::{Affine, FilterPlan, SvgShadow};

/// A silhouette of the group (its alpha), possibly coloured, blurred and moved.
#[derive(Clone, Copy)]
struct Sil {
    /// `None` = the shapes' own colours.
    color: Option<[f32; 3]>,
    opacity: f32,
    sx: f32,
    sy: f32,
    dx: f32,
    dy: f32,
}

impl Sil {
    fn alpha_of_source() -> Sil {
        Sil {
            color: Some([0.0; 3]),
            opacity: 1.0,
            sx: 0.0,
            sy: 0.0,
            dx: 0.0,
            dy: 0.0,
        }
    }
}

#[derive(Clone, Copy)]
enum V {
    /// The group itself, unchanged.
    Source,
    Flood {
        color: [f32; 3],
        opacity: f32,
    },
    Sil(Sil),
    /// A silhouette laid UNDER the group.
    Under(Sil),
    Other,
}

fn rgb(c: usvg::Color) -> [f32; 3] {
    [
        f32::from(c.red) / 255.0,
        f32::from(c.green) / 255.0,
        f32::from(c.blue) / 255.0,
    ]
}

fn to_srgb(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

/// The shadow (or glow) for a silhouette, in page pixels. `None` when the blur is uneven or
/// large, or the offset is out of what a layer effect can do.
fn shadow_of(s: &Sil, color: [f32; 3], t: &Affine) -> Option<SvgShadow> {
    let (kx, ky) = (t.sx.hypot(t.ky), t.kx.hypot(t.sy));
    let (sx, sy) = (s.sx * kx, s.sy * ky);
    if (sx - sy).abs() > 0.05 * sx.max(sy).max(0.01) || sx > 100.0 {
        return None;
    }
    let (px, py) = (t.sx * s.dx + t.kx * s.dy, t.ky * s.dx + t.sy * s.dy);
    if px.abs() > 200.0 || py.abs() > 200.0 {
        return None;
    }
    Some(SvgShadow {
        color,
        opacity: s.opacity.clamp(0.0, 1.0),
        size: (sx + sy) * 0.5,
        dx: px,
        dy: py,
    })
}

/// Follows the primitives of one filter. `None` when it comes to nothing we can name.
pub(super) fn reduce(f: &usvg::filter::Filter, t: &Affine) -> Option<FilterPlan> {
    let mut results: Vec<(&str, V)> = Vec::new();
    let mut last = V::Source;
    for p in f.primitives() {
        let get = |i: &Input, results: &[(&str, V)]| match i {
            Input::SourceGraphic => V::Source,
            Input::SourceAlpha => V::Sil(Sil::alpha_of_source()),
            Input::Reference(r) => results
                .iter()
                .rev()
                .find(|(n, _)| n == r)
                .map_or(V::Other, |(_, v)| *v),
        };
        let v = match p.kind() {
            Kind::Flood(fl) => V::Flood {
                color: rgb(fl.color()),
                opacity: fl.opacity().get(),
            },
            Kind::GaussianBlur(b) => {
                let (bx, by) = (b.std_dev_x().get(), b.std_dev_y().get());
                match get(b.input(), &results) {
                    V::Source => V::Sil(Sil {
                        color: None,
                        opacity: 1.0,
                        sx: bx,
                        sy: by,
                        dx: 0.0,
                        dy: 0.0,
                    }),
                    V::Sil(s) => V::Sil(Sil {
                        sx: s.sx.hypot(bx),
                        sy: s.sy.hypot(by),
                        ..s
                    }),
                    _ => V::Other,
                }
            }
            Kind::Offset(o) => match get(o.input(), &results) {
                V::Source => V::Sil(Sil {
                    color: None,
                    dx: o.dx(),
                    dy: o.dy(),
                    ..Sil::alpha_of_source()
                }),
                V::Sil(s) => V::Sil(Sil {
                    dx: s.dx + o.dx(),
                    dy: s.dy + o.dy(),
                    ..s
                }),
                _ => V::Other,
            },
            Kind::Composite(c) => {
                let (a, b) = (get(c.input1(), &results), get(c.input2(), &results));
                match (c.operator(), a, b) {
                    (Op::In, V::Flood { color, opacity }, V::Sil(s)) => V::Sil(Sil {
                        color: Some(color),
                        opacity: opacity * s.opacity,
                        ..s
                    }),
                    (Op::In, V::Flood { color, opacity }, V::Source) => V::Sil(Sil {
                        color: Some(color),
                        opacity,
                        ..Sil::alpha_of_source()
                    }),
                    (Op::Over, V::Source, V::Sil(s)) => V::Under(s),
                    _ => V::Other,
                }
            }
            Kind::Blend(b) if b.mode() == usvg::BlendMode::Normal => {
                match (get(b.input1(), &results), get(b.input2(), &results)) {
                    (V::Source, V::Sil(s)) => V::Under(s),
                    _ => V::Other,
                }
            }
            Kind::ColorMatrix(cm) => match (cm.kind(), get(cm.input(), &results)) {
                (usvg::filter::ColorMatrixKind::Matrix(m), V::Sil(s)) => {
                    // Colour from the constants, alpha from alpha only.
                    let zero = |i: &[usize]| i.iter().all(|&k| m[k].abs() < 1e-6);
                    if zero(&[0, 1, 2, 3, 5, 6, 7, 8, 10, 11, 12, 13, 15, 16, 17, 19]) {
                        let lin =
                            p.color_interpolation() == usvg::filter::ColorInterpolation::LinearRGB;
                        let c = [m[4], m[9], m[14]]
                            .map(|v| if lin { to_srgb(v) } else { v.clamp(0.0, 1.0) });
                        V::Sil(Sil {
                            color: Some(c),
                            opacity: s.opacity * m[18].clamp(0.0, 1.0),
                            ..s
                        })
                    } else {
                        V::Other
                    }
                }
                _ => V::Other,
            },
            Kind::Merge(m) => {
                let ins: Vec<V> = m.inputs().iter().map(|i| get(i, &results)).collect();
                match ins.as_slice() {
                    [v] => *v,
                    [V::Sil(s), V::Source] => V::Under(*s),
                    _ => V::Other,
                }
            }
            Kind::DropShadow(d) if matches!(get(d.input(), &results), V::Source) => V::Under(Sil {
                color: Some(rgb(d.color())),
                opacity: d.opacity().get(),
                sx: d.std_dev_x().get(),
                sy: d.std_dev_y().get(),
                dx: d.dx(),
                dy: d.dy(),
            }),
            _ => V::Other,
        };
        results.push((p.result(), v));
        last = v;
    }
    match last {
        V::Source => Some(FilterPlan::None),
        V::Under(s) => match s.color {
            Some(c) => shadow_of(&s, c, t).map(FilterPlan::Shadow),
            // The shapes' own colours (resolved later, when the children are known).
            None if (s.opacity - 1.0).abs() < 1e-3 => {
                shadow_of(&s, [0.0; 3], t).map(FilterPlan::OwnShadow)
            }
            None => None,
        },
        V::Sil(s) if s.dx == 0.0 && s.dy == 0.0 => match s.color {
            Some(c) if s.sx == 0.0 && s.sy == 0.0 && s.opacity > 0.999 => {
                Some(FilterPlan::Overlay(c))
            }
            None if s.opacity > 0.999 && s.sx > 0.0 => {
                let sh = shadow_of(&s, [0.0; 3], t)?;
                Some(FilterPlan::Blur(sh.size))
            }
            _ => None,
        },
        _ => None,
    }
}

fn kind_name(k: &Kind) -> &'static str {
    match k {
        Kind::Blend(_) => "feBlend",
        Kind::ColorMatrix(_) => "feColorMatrix",
        Kind::ComponentTransfer(_) => "feComponentTransfer",
        Kind::Composite(_) => "feComposite",
        Kind::ConvolveMatrix(_) => "feConvolveMatrix",
        Kind::DiffuseLighting(_) => "feDiffuseLighting",
        Kind::DisplacementMap(_) => "feDisplacementMap",
        Kind::DropShadow(_) => "feDropShadow",
        Kind::Flood(_) => "feFlood",
        Kind::GaussianBlur(_) => "feGaussianBlur",
        Kind::Image(_) => "feImage",
        Kind::Merge(_) => "feMerge",
        Kind::Morphology(_) => "feMorphology",
        Kind::Offset(_) => "feOffset",
        Kind::SpecularLighting(_) => "feSpecularLighting",
        Kind::Tile(_) => "feTile",
        Kind::Turbulence(_) => "feTurbulence",
    }
}

/// Filters that decide a pixel from other pixels or from generated noise: leaving them out
/// changes the shape of the drawing, so the group has to be drawn as a picture.
fn moves_pixels(k: &Kind) -> bool {
    matches!(
        k,
        Kind::ConvolveMatrix(_)
            | Kind::DiffuseLighting(_)
            | Kind::DisplacementMap(_)
            | Kind::Image(_)
            | Kind::Morphology(_)
            | Kind::SpecularLighting(_)
            | Kind::Tile(_)
            | Kind::Turbulence(_)
    )
}

/// What to do with filters that do not reduce to a live layer or effect.
pub(super) fn fallback(g: &usvg::Group) -> FilterPlan {
    let mut names: Vec<&'static str> = Vec::new();
    for f in g.filters() {
        for p in f.primitives() {
            if moves_pixels(p.kind()) {
                return FilterPlan::Unsupported(
                    "a filter that moves or generates pixels (turbulence, displacement, \
                     morphology, convolution, lighting, tile or image)",
                );
            }
            let n = kind_name(p.kind());
            if !names.contains(&n) {
                names.push(n);
            }
        }
    }
    FilterPlan::Dropped(names.join(", "))
}
