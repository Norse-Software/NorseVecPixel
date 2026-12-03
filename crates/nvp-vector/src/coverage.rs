//! Edge coverage of shapes: how much of every pixel an outline covers.
//!
//! The renderer works in two steps: first the COVERAGE of an outline (one 8-bit value per
//! pixel), then its paint laid through that coverage (`paint_through`). Paints (solid colours,
//! gradients with every spread mode and focal/stretched radial gradients, patterns) stay
//! tiny-skia shaders, so they look exactly as before; only the edges changed.
//!
//! Coverage comes from vello_cpu (exact-area sparse-strip rasterisation, about 200 levels on an
//! edge) with every curve flattened beforehand at `FLATTEN_TOLERANCE` (vello_cpu flattens at a
//! fixed 0.25 px, too coarse for small circles). Strokes are outlined by tiny-skia's own stroker
//! (caps, joins, miter limits and dashes unchanged) and the outline is filled non-zero.
//! tiny-skia's 4 x 4 supersampled coverage (`Backend::TinySkia`) is kept as the reference the
//! tests compare with, as the fallback when vello_cpu panics or refuses a path, and for sets of
//! overlapping polygons (see `render.rs::draw_planned`).

use tiny_skia as sk;
use vello_cpu::kurbo::{self, BezPath, PathEl, Point};

/// Curves are flattened to straight lines that stay within this distance of the curve
/// (pixels). The chords lie inside the curve, so a coarse tolerance thins round shapes: at
/// 0.02 px a dot of radius 4.2 had a mean edge error of 2.2 of 255, at 0.005 px 0.6
/// (`tests/edge_quality.rs`). Twice as many segments as at 0.02 px, still cheap.
pub(crate) const FLATTEN_TOLERANCE: f64 = 0.005;

/// Most line segments one outline may become; a hostile or enormous curve gets a coarser
/// tolerance instead of an endless flattening.
const MAX_SEGMENTS: f64 = 2_000_000.0;

/// tiny-skia's stroker approximates offset curves within `1 / (4 x scale)` px; 4 keeps that
/// error well below what the exact coverage shows.
const STROKE_RESOLUTION: f32 = 4.0;

/// Which rasteriser computes the coverage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    /// vello_cpu, exact area (the default).
    Vello,
    /// tiny-skia, 4 x 4 supersampling (the old renderer; reference and fallback).
    TinySkia,
}

/// The coverage of one outline over a picture of `width` x `height`, and the part of the
/// picture where it can be non-zero (`area`; `None` = nothing covered).
pub(crate) struct Coverage {
    pub mask: sk::Mask,
    pub area: Option<sk::IntRect>,
}

impl Coverage {
    /// Multiplies by another coverage (both the same size): only where both cover.
    pub fn intersect(&mut self, other: &Coverage) {
        for (a, b) in self.mask.data_mut().iter_mut().zip(other.mask.data()) {
            *a = mul_255(*a, *b);
        }
        self.area = match (self.area, other.area) {
            (Some(a), Some(b)) => a.intersect(&b),
            _ => None,
        };
    }

    /// The covered part becomes the uncovered part and the other way round.
    pub fn invert(&mut self) {
        self.mask.invert();
        self.area = sk::IntRect::from_xywh(0, 0, self.mask.width(), self.mask.height());
    }
}

fn mul_255(a: u8, b: u8) -> u8 {
    let p = u32::from(a) * u32::from(b) + 128;
    ((p + (p >> 8)) >> 8) as u8
}

/// The coverage of `path` (picture pixels) filled by `rule`.
pub(crate) fn cover(
    path: &sk::Path,
    rule: sk::FillRule,
    width: u32,
    height: u32,
    backend: Backend,
) -> Option<Coverage> {
    if backend == Backend::Vello
        && let Some(c) = vello_cover(path, rule, width, height)
    {
        return Some(c);
    }
    skia_cover(path, rule, width, height)
}

fn skia_cover(path: &sk::Path, rule: sk::FillRule, width: u32, height: u32) -> Option<Coverage> {
    let mut mask = sk::Mask::new(width, height)?;
    mask.fill_path(path, rule, true, sk::Transform::identity());
    let area = sk::IntRect::from_xywh(0, 0, width, height);
    Some(Coverage { mask, area })
}

/// The outline of a stroke: dashed first when it has dashes, then outlined with its width,
/// caps and joins. Fill the result with the non-zero rule.
pub(crate) fn stroke_outline(path: &sk::Path, stroke: &sk::Stroke) -> Option<sk::Path> {
    if !(stroke.width > 0.0 && stroke.width.is_finite()) {
        return None;
    }
    let dashed;
    let path = match &stroke.dash {
        Some(d) => {
            dashed = path.dash(d, STROKE_RESOLUTION)?;
            &dashed
        }
        None => path,
    };
    let plain = sk::Stroke {
        dash: None,
        ..stroke.clone()
    };
    path.stroke(&plain, STROKE_RESOLUTION)
}

/// Lays `paint` onto `pixmap` through the coverage (source over).
pub(crate) fn paint_through(pixmap: &mut sk::Pixmap, paint: &sk::Paint, cov: &Coverage) {
    let Some(area) = cov.area else {
        return;
    };
    pixmap.fill_rect(
        area.to_rect(),
        paint,
        sk::Transform::identity(),
        Some(&cov.mask),
    );
}

/// The path as kurbo elements with every curve flattened to lines. `None` when it has numbers
/// that are not finite.
fn flattened(path: &sk::Path) -> Option<BezPath> {
    let pt = |p: sk::Point| Point::new(f64::from(p.x), f64::from(p.y));
    let mut src = BezPath::new();
    // Estimated number of segments the curves become at the normal tolerance.
    let mut estimate = 0.0f64;
    let mut last = Point::ZERO;
    for seg in path.segments() {
        match seg {
            sk::PathSegment::MoveTo(p) => {
                last = pt(p);
                src.move_to(last);
            }
            sk::PathSegment::LineTo(p) => {
                last = pt(p);
                src.line_to(last);
            }
            sk::PathSegment::QuadTo(a, b) => {
                let (a, b) = (pt(a), pt(b));
                estimate += ((last.distance(a) + a.distance(b)) / FLATTEN_TOLERANCE).sqrt() + 1.0;
                src.quad_to(a, b);
                last = b;
            }
            sk::PathSegment::CubicTo(a, b, c) => {
                let (a, b, c) = (pt(a), pt(b), pt(c));
                let len = last.distance(a) + a.distance(b) + b.distance(c);
                estimate += (len / FLATTEN_TOLERANCE).sqrt() + 1.0;
                src.curve_to(a, b, c);
                last = c;
            }
            sk::PathSegment::Close => src.close_path(),
        }
    }
    if !estimate.is_finite() {
        return None;
    }
    // The number of segments grows with 1 / sqrt(tolerance).
    let tolerance = if estimate > MAX_SEGMENTS {
        FLATTEN_TOLERANCE * (estimate / MAX_SEGMENTS).powi(2)
    } else {
        FLATTEN_TOLERANCE
    };
    let mut out = BezPath::new();
    let mut ok = true;
    kurbo::flatten(src, tolerance, |el| {
        let finite = match el {
            PathEl::MoveTo(p) | PathEl::LineTo(p) => p.is_finite(),
            _ => true,
        };
        ok &= finite;
        out.push(el);
    });
    ok.then_some(out)
}

/// The part of a `width` x `height` picture that `path` can reach (one pixel of room for the
/// soft edge), as `x0, y0, x1, y1`; `None` when it misses the picture.
fn reach(path: &sk::Path, width: u32, height: u32) -> Option<(i64, i64, i64, i64)> {
    let b = path.bounds();
    let x0 = (b.left().floor() as i64 - 1).clamp(0, i64::from(width));
    let y0 = (b.top().floor() as i64 - 1).clamp(0, i64::from(height));
    let x1 = (b.right().ceil() as i64 + 1).clamp(0, i64::from(width));
    let y1 = (b.bottom().ceil() as i64 + 1).clamp(0, i64::from(height));
    (x1 > x0 && y1 > y0).then_some((x0, y0, x1, y1))
}

fn vello_rule(rule: sk::FillRule) -> vello_cpu::peniko::Fill {
    match rule {
        sk::FillRule::Winding => vello_cpu::peniko::Fill::NonZero,
        sk::FillRule::EvenOdd => vello_cpu::peniko::Fill::EvenOdd,
    }
}

/// Fills `path` with a solid colour (straight-alpha sRGB) straight into `pixmap` (source over),
/// with vello_cpu's exact-area edges. The fast way for solid paints: no coverage picture is
/// made. `false` when vello_cpu could not draw it; the caller then goes the coverage way
/// (nothing was drawn, unless vello_cpu panicked while writing the pixels).
pub(crate) fn fill_solid(
    pixmap: &mut sk::Pixmap,
    path: &sk::Path,
    rule: sk::FillRule,
    rgba: [u8; 4],
) -> bool {
    let (width, height) = (pixmap.width(), pixmap.height());
    let Some((x0, y0, x1, y1)) = reach(path, width, height) else {
        return true;
    };
    let (Ok(pw), Ok(ph)) = (u16::try_from(width), u16::try_from(height)) else {
        return false;
    };
    let (Ok(w), Ok(h)) = (u16::try_from(x1 - x0), u16::try_from(y1 - y0)) else {
        return false;
    };
    let Some(flat) = flattened(path) else {
        return false;
    };
    let fill = vello_rule(rule);
    let (ox, oy) = (x0 as f64, y0 as f64);
    // Everything that can fail or panic happens while recording; only the last step writes.
    let ctx = std::panic::catch_unwind(move || {
        let mut ctx = vello_cpu::RenderContext::new(w, h);
        ctx.set_fill_rule(fill);
        ctx.set_transform(kurbo::Affine::translate((-ox, -oy)));
        ctx.set_paint(
            vello_cpu::color::AlphaColor::<vello_cpu::color::Srgb>::from_rgba8(
                rgba[0], rgba[1], rgba[2], rgba[3],
            ),
        );
        ctx.fill_path(&flat);
        ctx.flush();
        ctx
    });
    let Ok(ctx) = ctx else {
        return false;
    };
    let Some(target) = vello_cpu::PixmapMut::new(pw, ph, pixmap.data_mut()) else {
        return false;
    };
    let settings = vello_cpu::RasterizerSettings {
        composite_mode: vello_cpu::CompositeMode::SrcOver,
        offset: (x0 as u16, y0 as u16),
        ..vello_cpu::RasterizerSettings::default()
    };
    // Unwind safety: on a panic the pixels are only partly written, which the caller accepts.
    let job = std::panic::AssertUnwindSafe((ctx, target));
    std::panic::catch_unwind(move || {
        let job = job;
        let (ctx, target) = job.0;
        ctx.render_with(target, &mut vello_cpu::Resources::new(), settings);
    })
    .is_ok()
}

fn vello_cover(path: &sk::Path, rule: sk::FillRule, width: u32, height: u32) -> Option<Coverage> {
    let mut mask = sk::Mask::new(width, height)?;
    let Some((x0, y0, x1, y1)) = reach(path, width, height) else {
        return Some(Coverage { mask, area: None });
    };
    let (w, h) = (u16::try_from(x1 - x0).ok()?, u16::try_from(y1 - y0).ok()?);
    let flat = flattened(path)?;
    let fill = vello_rule(rule);
    let (ox, oy) = (x0 as f64, y0 as f64);
    // vello_cpu is young; a panic inside it must not take the program down (the caller then
    // uses tiny-skia's coverage).
    let picture = std::panic::catch_unwind(move || {
        let mut ctx = vello_cpu::RenderContext::new(w, h);
        ctx.set_fill_rule(fill);
        ctx.set_transform(kurbo::Affine::translate((-ox, -oy)));
        ctx.set_paint(vello_cpu::color::palette::css::WHITE);
        ctx.fill_path(&flat);
        ctx.flush();
        let mut target = vello_cpu::Pixmap::new(w, h);
        ctx.render(&mut target, &mut vello_cpu::Resources::new());
        target
    })
    .ok()?;
    let data = picture.data();
    let full = width as usize;
    let dst = mask.data_mut();
    for row in 0..usize::from(h) {
        let src = &data[row * usize::from(w)..(row + 1) * usize::from(w)];
        let start = (y0 as usize + row) * full + x0 as usize;
        for (d, s) in dst[start..start + usize::from(w)].iter_mut().zip(src) {
            *d = s.a;
        }
    }
    let area = sk::IntRect::from_xywh(x0 as i32, y0 as i32, u32::from(w), u32::from(h));
    Some(Coverage { mask, area })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(x0: f32, y0: f32, x1: f32, y1: f32) -> sk::Path {
        let mut pb = sk::PathBuilder::new();
        pb.move_to(x0, y0);
        pb.line_to(x1, y0);
        pb.line_to(x1, y1);
        pb.line_to(x0, y1);
        pb.close();
        pb.finish().expect("path")
    }

    #[test]
    fn both_backends_cover_a_square_and_vello_is_exact_on_half_pixels() {
        let p = square(2.5, 2.0, 7.0, 6.0);
        for backend in [Backend::Vello, Backend::TinySkia] {
            let c = cover(&p, sk::FillRule::Winding, 10, 8, backend).expect("covered");
            let at = |x: usize, y: usize| c.mask.data()[y * 10 + x];
            assert_eq!(at(4, 4), 255, "{backend:?}");
            assert_eq!(at(8, 4), 0, "{backend:?}");
            assert!((120..=135).contains(&at(2, 4)), "{backend:?} {}", at(2, 4));
        }
        let c = cover(&p, sk::FillRule::Winding, 10, 8, Backend::Vello).expect("covered");
        assert!((127..=128).contains(&c.mask.data()[4 * 10 + 2]));
    }

    #[test]
    fn a_shape_outside_the_picture_covers_nothing_and_hostile_paths_fall_back() {
        let far = square(100.0, 100.0, 120.0, 120.0);
        let c = cover(&far, sk::FillRule::Winding, 10, 10, Backend::Vello).expect("made");
        assert!(c.area.is_none());
        assert!(c.mask.data().iter().all(|v| *v == 0));
        // An enormous curve is flattened coarser instead of forever.
        let mut pb = sk::PathBuilder::new();
        pb.move_to(0.0, 0.0);
        pb.cubic_to(1.0e15, 0.0, -1.0e15, 1.0e15, 5.0, 5.0);
        pb.close();
        let huge = pb.finish().expect("path");
        let t = std::time::Instant::now();
        assert!(cover(&huge, sk::FillRule::Winding, 64, 64, Backend::Vello).is_some());
        assert!(t.elapsed().as_secs() < 5);
    }

    #[test]
    fn coverage_multiplies_and_inverts() {
        let a = square(0.0, 0.0, 6.0, 4.0);
        let b = square(3.0, 0.0, 10.0, 4.0);
        let mut ca = cover(&a, sk::FillRule::Winding, 10, 4, Backend::Vello).expect("a");
        let cb = cover(&b, sk::FillRule::Winding, 10, 4, Backend::Vello).expect("b");
        ca.intersect(&cb);
        let row: Vec<u8> = ca.mask.data()[10..20].to_vec();
        assert_eq!(row, vec![0, 0, 0, 255, 255, 255, 0, 0, 0, 0]);
        ca.invert();
        assert_eq!(ca.mask.data()[10], 255);
        assert_eq!(ca.mask.data()[14], 0);
        assert_eq!(mul_255(255, 255), 255);
        assert_eq!(mul_255(128, 255), 128);
        assert_eq!(mul_255(0, 200), 0);
    }
}
