//! A small picture of a PDF's first page for file dialogs and the recent-files cards: the page
//! read as items (like the import) and drawn with tiny-skia. Simplified on purpose: gradients
//! and patterns are drawn with their middle colour, blend modes as normal; clip masks and
//! opacity are kept.

use std::path::Path;

use resvg::tiny_skia as sk;

use super::{PageChoice, PdfOptions, import};
use crate::IoError;
use crate::svg_shapes::{SvgItem, SvgMask};
use nvp_core::{FillRule, LineCap, LineJoin, Paint, SubPath, VectorData};

/// The first page drawn with its longer side `max_side` pixels, white behind it, and the page
/// size in pixels at 96 per inch.
pub fn first_page(path: &Path, max_side: u32) -> Result<crate::Thumbnail, IoError> {
    let (pw, ph) = super::first_page_size(path, super::DEFAULT_DPI)?;
    let long = pw.max(ph).max(1) as f32;
    let dpi = (super::DEFAULT_DPI * max_side as f32 / long).clamp(super::MIN_DPI, 300.0);
    let d = import(
        path,
        &PdfOptions {
            pages: PageChoice::One(0),
            dpi,
        },
    )?;
    let (w, h) = d.shapes.size;
    let (w, h) = (w.clamp(1, 2048), h.clamp(1, 2048));
    let mut pm = sk::Pixmap::new(w, h).ok_or_else(|| IoError::Corrupt("empty page".into()))?;
    pm.fill(sk::Color::WHITE);
    draw(&mut pm, &d.shapes.items);
    let rgba = pm
        .pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect();
    Ok(crate::Thumbnail {
        width: w,
        height: h,
        rgba,
        original: (pw, ph),
    })
}

fn draw(pm: &mut sk::Pixmap, items: &[SvgItem]) {
    for it in items {
        match it {
            SvgItem::Shape(s) => shape(pm, &s.data, s.opacity),
            SvgItem::Text(t) => draw(pm, &t.outlines),
            SvgItem::Group(g) => {
                if g.opacity >= 0.999 && g.mask.is_none() {
                    draw(pm, &g.children);
                    continue;
                }
                let Some(mut layer) = sk::Pixmap::new(pm.width(), pm.height()) else {
                    continue;
                };
                draw(&mut layer, &g.children);
                if let Some(m) = &g.mask {
                    apply_mask(&mut layer, m);
                }
                let paint = sk::PixmapPaint {
                    opacity: g.opacity.clamp(0.0, 1.0),
                    ..Default::default()
                };
                pm.draw_pixmap(
                    0,
                    0,
                    layer.as_ref(),
                    &paint,
                    sk::Transform::identity(),
                    None,
                );
            }
            SvgItem::Picture(p) => {
                let Some(size) = sk::IntSize::from_wh(p.w, p.h) else {
                    continue;
                };
                let mut px = p.rgba.clone();
                for c in px.as_chunks_mut::<4>().0 {
                    let a = u16::from(c[3]);
                    for v in &mut c[..3] {
                        *v = ((u16::from(*v) * a + 127) / 255) as u8;
                    }
                }
                let Some(img) = sk::Pixmap::from_vec(px, size) else {
                    continue;
                };
                let t = match p.to_page {
                    Some(c) => sk::Transform::from_row(c[0], c[1], c[2], c[3], c[4], c[5]),
                    None => sk::Transform::from_translate(p.x as f32, p.y as f32),
                };
                let paint = sk::PixmapPaint {
                    quality: sk::FilterQuality::Bilinear,
                    ..Default::default()
                };
                pm.draw_pixmap(0, 0, img.as_ref(), &paint, t, None);
            }
            SvgItem::Fill { .. } => {}
            SvgItem::Instance(i) => draw(pm, &i.copies),
        }
    }
}

fn apply_mask(layer: &mut sk::Pixmap, m: &SvgMask) {
    let (w, h) = (layer.width() as i64, layer.height() as i64);
    let pixels = layer.pixels_mut();
    for y in 0..h {
        for x in 0..w {
            let (mx, my) = (x - i64::from(m.x), y - i64::from(m.y));
            let v = if mx >= 0 && my >= 0 && mx < i64::from(m.w) && my < i64::from(m.h) {
                m.data[(my * i64::from(m.w) + mx) as usize]
            } else {
                0
            };
            let p = &mut pixels[(y * w + x) as usize];
            if v < 255 {
                let k = |c: u8| ((u16::from(c) * u16::from(v) + 127) / 255) as u8;
                *p = sk::PremultipliedColorU8::from_rgba(
                    k(p.red()),
                    k(p.green()),
                    k(p.blue()),
                    k(p.alpha()),
                )
                .unwrap_or(sk::PremultipliedColorU8::TRANSPARENT);
            }
        }
    }
}

fn colour_of(p: &Paint, opacity: f32) -> sk::Color {
    let c = match p {
        Paint::Solid(c) => *c,
        Paint::Linear { stops, .. } | Paint::Radial { stops, .. } => stops
            .get(stops.len() / 2)
            .map_or([128, 128, 128, 255], |s| s.color),
        Paint::Pattern(_) => [128, 128, 128, 255],
    };
    let a = (f32::from(c[3]) * opacity.clamp(0.0, 1.0)) as u8;
    sk::Color::from_rgba8(c[0], c[1], c[2], a)
}

fn path_of(paths: &[SubPath]) -> Option<sk::Path> {
    let mut pb = sk::PathBuilder::new();
    for sp in paths {
        let Some(first) = sp.nodes.first() else {
            continue;
        };
        pb.move_to(first.x, first.y);
        let n = sp.nodes.len();
        let segs = if sp.closed { n } else { n - 1 };
        for i in 0..segs {
            let a = &sp.nodes[i];
            let b = &sp.nodes[(i + 1) % n];
            if a.h_out.is_none() && b.h_in.is_none() {
                pb.line_to(b.x, b.y);
            } else {
                let c1 = a.h_out.unwrap_or((a.x, a.y));
                let c2 = b.h_in.unwrap_or((b.x, b.y));
                pb.cubic_to(c1.0, c1.1, c2.0, c2.1, b.x, b.y);
            }
        }
        if sp.closed {
            pb.close();
        }
    }
    pb.finish()
}

fn shape(pm: &mut sk::Pixmap, d: &VectorData, opacity: f32) {
    let Some(path) = path_of(&d.paths) else {
        return;
    };
    let mut paint = sk::Paint {
        anti_alias: true,
        ..Default::default()
    };
    if let Some(f) = &d.fill {
        paint.set_color(colour_of(f, opacity));
        let rule = match d.fill_rule {
            FillRule::EvenOdd => sk::FillRule::EvenOdd,
            FillRule::NonZero => sk::FillRule::Winding,
        };
        pm.fill_path(&path, &paint, rule, sk::Transform::identity(), None);
    }
    if let Some(s) = &d.stroke {
        paint.set_color(colour_of(&s.paint, opacity));
        let st = sk::Stroke {
            width: s.width.max(0.1),
            miter_limit: s.miter_limit,
            line_cap: match s.cap {
                LineCap::Butt => sk::LineCap::Butt,
                LineCap::Round => sk::LineCap::Round,
                LineCap::Square => sk::LineCap::Square,
            },
            line_join: match s.join {
                LineJoin::Miter => sk::LineJoin::Miter,
                LineJoin::Round => sk::LineJoin::Round,
                LineJoin::Bevel => sk::LineJoin::Bevel,
            },
            dash: (s.dash.len() >= 2)
                .then(|| sk::StrokeDash::new(s.dash.clone(), s.opts.dash_offset))
                .flatten(),
        };
        pm.stroke_path(&path, &paint, &st, sk::Transform::identity(), None);
    }
}
