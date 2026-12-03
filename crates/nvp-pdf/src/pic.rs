//! Pictures in the file: samples in the file's colour space (RGB, grey or CMYK; Flate or JPEG)
//! with a soft mask for transparency.

use pdf_writer::{Filter, Finish, Ref};

use crate::Ctx;

/// A picture: RGBA8, straight alpha, sRGB.
pub(crate) struct Rgba {
    pub w: u32,
    pub h: u32,
    pub data: Vec<u8>,
}

pub(crate) fn deflate(data: &[u8]) -> Vec<u8> {
    miniz_oxide::deflate::compress_to_vec_zlib(data, 6)
}

fn jpeg(samples: &[u8], w: u32, h: u32, n: usize, quality: u8) -> Option<Vec<u8>> {
    // The JPEG encoder here has no CMYK; such pictures stay lossless.
    let kind = match n {
        1 => image::ExtendedColorType::L8,
        3 => image::ExtendedColorType::Rgb8,
        _ => return None,
    };
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality.clamp(1, 100))
        .encode(samples, w, h, kind)
        .ok()?;
    Some(out)
}

/// Writes the picture as an image object (with a soft mask when it has transparency) and says
/// where it is.
pub(crate) fn write_image(ctx: &mut Ctx, img: &Rgba) -> Ref {
    let (w, h) = (img.w as i32, img.h as i32);
    let px = img.data.as_chunks::<4>().0;
    let mut rgb = Vec::with_capacity(px.len() * 3);
    let mut alpha = Vec::with_capacity(px.len());
    let mut opaque = true;
    for p in px {
        rgb.extend_from_slice(&p[..3]);
        alpha.push(p[3]);
        opaque &= p[3] == 255;
    }
    if !opaque && !ctx.transparency_allowed() {
        // PDF/X-1a: no soft masks. The page planning flattens see-through pictures, so this is
        // a safety net: the picture is laid onto white and the slip is reported.
        ctx.dropped_transparency = true;
        for (i, p) in px.iter().enumerate() {
            let a = u32::from(p[3]);
            for c in 0..3 {
                rgb[i * 3 + c] = ((u32::from(p[c]) * a + 255 * (255 - a) + 127) / 255) as u8;
            }
        }
        opaque = true;
    }
    let samples = ctx.space.image(&rgb);
    let n = ctx.space.n();
    let mask = (!opaque).then(|| {
        let id = ctx.refs.next();
        let data = deflate(&alpha);
        let mut m = ctx.pdf.image_xobject(id, &data);
        m.filter(Filter::FlateDecode);
        m.width(w);
        m.height(h);
        m.color_space().device_gray();
        m.bits_per_component(8);
        m.finish();
        id
    });
    let id = ctx.refs.next();
    let (data, filter) = match ctx
        .opts
        .jpeg_quality
        .and_then(|q| jpeg(&samples, img.w, img.h, n, q))
    {
        Some(j) => (j, Filter::DctDecode),
        None => (deflate(&samples), Filter::FlateDecode),
    };
    let mut x = ctx.pdf.image_xobject(id, &data);
    x.filter(filter);
    x.width(w);
    x.height(h);
    match n {
        1 => x.color_space().device_gray(),
        4 => x.color_space().device_cmyk(),
        _ => x.color_space().device_rgb(),
    }
    x.bits_per_component(8);
    // PDF/A forbids /Interpolate true; the standards get none.
    if ctx.opts.standard == crate::PdfStandard::None {
        x.interpolate(true);
    }
    if let Some(m) = mask {
        x.s_mask(m);
    }
    x.finish();
    id
}
