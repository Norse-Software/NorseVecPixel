//! RGBA to YCbCr (BT.709, limited range) with the chroma handling each encoder wants.
//!
//! Inputs are straight-alpha sRGB RGBA8 frames. Gamma is not touched: the pixel values are encoded
//! with the matrix as they stand, like every other tool does for sRGB graphics. Adapted from the
//! video crate of a sibling program by the same author (MIT); the buffers are now reused between
//! frames.

/// Background used when a format has no alpha.
pub type Rgb = [u8; 3];

/// Planar 16-bit samples (values use the low `bits` bits).
#[derive(Clone, Default)]
pub struct Planes16 {
    pub width: usize,
    pub height: usize,
    pub y: Vec<u16>,
    pub cb: Vec<u16>,
    pub cr: Vec<u16>,
    /// Full range 16-bit alpha (255 -> 65535); empty when there is no alpha.
    pub a: Vec<u16>,
    /// Chroma plane width and height (equal to the luma size for 4:4:4, half for 4:2:0).
    pub cw: usize,
    pub ch: usize,
    /// Scratch: the frame over its background as RGB8 (reused between frames).
    pub rgb: Vec<u8>,
}

// BT.709 coefficients (Kr = 0.2126, Kb = 0.0722) in 16.16 fixed point, for 8-bit RGB in and `bits` bit limited range out.
const KR: f64 = 0.2126;
const KB: f64 = 0.0722;
const KG: f64 = 1.0 - KR - KB;

struct Matrix {
    yr: i64,
    yg: i64,
    yb: i64,
    cbr: i64,
    cbg: i64,
    cbb: i64,
    crr: i64,
    crg: i64,
    crb: i64,
    y0: i64,
    c0: i64,
}

fn matrix(bits: u32) -> Matrix {
    let s = f64::from(1u32 << (bits - 8));
    let yscale = 219.0 * s / 255.0;
    let cscale = 224.0 * s / 255.0;
    let f = |v: f64| (v * 65536.0).round() as i64;
    Matrix {
        yr: f(KR * yscale),
        yg: f(KG * yscale),
        yb: f(KB * yscale),
        cbr: f(-KR / (2.0 * (1.0 - KB)) * cscale),
        cbg: f(-KG / (2.0 * (1.0 - KB)) * cscale),
        cbb: f(0.5 * cscale),
        crr: f(0.5 * cscale),
        crg: f(-KG / (2.0 * (1.0 - KR)) * cscale),
        crb: f(-KB / (2.0 * (1.0 - KR)) * cscale),
        y0: 16 * (1 << (bits - 8)),
        c0: 128 * (1 << (bits - 8)),
    }
}

/// Straight RGBA over an opaque background, as 8-bit RGB (`out = c a + bg (1 - a)`).
#[inline]
fn over(p: &[u8], bg: Rgb) -> [u8; 3] {
    let a = u32::from(p[3]);
    if a == 255 {
        return [p[0], p[1], p[2]];
    }
    let ia = 255 - a;
    let m = |c: u8, b: u8| ((u32::from(c) * a + u32::from(b) * ia + 127) / 255).min(255) as u8;
    [m(p[0], bg[0]), m(p[1], bg[1]), m(p[2], bg[2])]
}

fn clamp_to(v: i64, lo: i64, hi: i64) -> u16 {
    v.clamp(lo, hi) as u16
}

fn sized(v: &mut Vec<u16>, n: usize) {
    v.clear();
    v.resize(n, 0);
}

/// 4:4:4 with straight alpha, `bits` per sample (ProRes 4444: 10), from straight sRGB RGBA8 of
/// `w` x `h`, into `o` (its buffers are reused). Fully transparent pixels become black.
pub fn rgba_to_yuva444(
    rgba: &[u8],
    w: usize,
    h: usize,
    bits: u32,
    with_alpha: bool,
    o: &mut Planes16,
) {
    let m = matrix(bits);
    let (lo_y, hi_y) = (16i64 << (bits - 8), 235i64 << (bits - 8));
    let (lo_c, hi_c) = (16i64 << (bits - 8), 240i64 << (bits - 8));
    o.width = w;
    o.height = h;
    o.cw = w;
    o.ch = h;
    sized(&mut o.y, w * h);
    sized(&mut o.cb, w * h);
    sized(&mut o.cr, w * h);
    if with_alpha {
        sized(&mut o.a, w * h);
    } else {
        o.a.clear();
    }
    for (i, p) in rgba.chunks_exact(4).take(w * h).enumerate() {
        let a = p[3];
        let (r, g, b) = if a == 0 {
            (0, 0, 0)
        } else {
            (i64::from(p[0]), i64::from(p[1]), i64::from(p[2]))
        };
        let y = (m.y0 << 16) + m.yr * r + m.yg * g + m.yb * b + 32768;
        let cb = (m.c0 << 16) + m.cbr * r + m.cbg * g + m.cbb * b + 32768;
        let cr = (m.c0 << 16) + m.crr * r + m.crg * g + m.crb * b + 32768;
        o.y[i] = clamp_to(y >> 16, lo_y, hi_y);
        o.cb[i] = clamp_to(cb >> 16, lo_c, hi_c);
        o.cr[i] = clamp_to(cr >> 16, lo_c, hi_c);
        if with_alpha {
            o.a[i] = u16::from(a) * 257;
        }
    }
}

/// 4:2:0 over an opaque background, from straight sRGB RGBA8, into `o` (buffers reused); chroma
/// is low-pass filtered and sited like MPEG-2 (see below). Odd sizes repeat the last row/column.
/// With `alpha_plane`, `o.a` gets the alpha as full-range samples of the same depth (the picture
/// of the second stream of an alpha video).
pub fn rgba_to_yuv420(
    rgba: &[u8],
    w: usize,
    h: usize,
    bits: u32,
    bg: Rgb,
    alpha_plane: bool,
    o: &mut Planes16,
) {
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    let m = matrix(bits);
    let (lo_y, hi_y) = (16i64 << (bits - 8), 235i64 << (bits - 8));
    let (lo_c, hi_c) = (16i64 << (bits - 8), 240i64 << (bits - 8));
    o.width = w;
    o.height = h;
    o.cw = cw;
    o.ch = ch;
    sized(&mut o.y, w * h);
    sized(&mut o.cb, cw * ch);
    sized(&mut o.cr, cw * ch);
    o.rgb.clear();
    o.rgb.reserve(w * h * 3);
    if alpha_plane {
        sized(&mut o.a, w * h);
    } else {
        o.a.clear();
    }
    for (i, p) in rgba.chunks_exact(4).take(w * h).enumerate() {
        let [r, g, b] = over(p, bg);
        o.rgb.extend_from_slice(&[r, g, b]);
        let (r, g, b) = (i64::from(r), i64::from(g), i64::from(b));
        let y = (m.y0 << 16) + m.yr * r + m.yg * g + m.yb * b + 32768;
        o.y[i] = clamp_to(y >> 16, lo_y, hi_y);
        if alpha_plane {
            // Full range, scaled to the depth: 255 -> 255 (8 bit) or 1023 (10 bit).
            o.a[i] = ((u32::from(p[3]) * ((1u32 << bits) - 1) + 127) / 255) as u16;
        }
    }
    // Chroma: MPEG-2 ("left") siting, which BT.709 players assume and which
    // `ChromaSamplePosition::Vertical` tags in AV1: sample x is co-sited with luma column 2x,
    // centred vertically between rows 2y and 2y+1. Filter: [1 2 1]/4 horizontally and
    // [1 3 3 1]/8 vertically (a plain 2x2 box leaves the chroma of thin text strokes aliased and
    // off-centre).
    const HW: [(i32, i64); 3] = [(-1, 1), (0, 2), (1, 1)];
    const VW: [(i32, i64); 4] = [(-1, 1), (0, 3), (1, 3), (2, 1)];
    let rgb = &o.rgb;
    let at = |x: i32, y: i32| {
        let i = (y.clamp(0, h as i32 - 1) as usize * w + x.clamp(0, w as i32 - 1) as usize) * 3;
        [rgb[i], rgb[i + 1], rgb[i + 2]]
    };
    for cy in 0..ch {
        for cx in 0..cw {
            let (mut sr, mut sg, mut sb) = (0i64, 0i64, 0i64);
            for (dy, wy) in VW {
                for (dx, wx) in HW {
                    let [r, g, b] = at(cx as i32 * 2 + dx, cy as i32 * 2 + dy);
                    let k = wx * wy;
                    sr += k * i64::from(r);
                    sg += k * i64::from(g);
                    sb += k * i64::from(b);
                }
            }
            // Weights sum to 32 = 2^5.
            let cb = (m.c0 << 21) + m.cbr * sr + m.cbg * sg + m.cbb * sb + (1 << 20);
            let cr = (m.c0 << 21) + m.crr * sr + m.crg * sg + m.crb * sb + (1 << 20);
            o.cb[cy * cw + cx] = clamp_to(cb >> 21, lo_c, hi_c);
            o.cr[cy * cw + cx] = clamp_to(cr >> 21, lo_c, hi_c);
        }
    }
}

/// The 4:2:0 picture of an alpha plane (`p.a`): luma = alpha, chroma neutral. Used for the
/// second stream of an AV1 video with alpha.
pub fn alpha_picture(p: &Planes16, bits: u32, o: &mut Planes16) {
    o.width = p.width;
    o.height = p.height;
    o.cw = p.cw;
    o.ch = p.ch;
    o.y.clear();
    o.y.extend_from_slice(&p.a);
    let mid = 1u16 << (bits - 1);
    o.cb.clear();
    o.cb.resize(p.cw * p.ch, mid);
    o.cr.clear();
    o.cr.resize(p.cw * p.ch, mid);
    o.a.clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(r: u8, g: u8, b: u8, a: u8) -> Vec<u8> {
        [r, g, b, a].repeat(16)
    }

    fn p444(px: &[u8], bits: u32, alpha: bool) -> Planes16 {
        let mut o = Planes16::default();
        rgba_to_yuva444(px, 4, 4, bits, alpha, &mut o);
        o
    }

    fn p420(px: &[u8], bits: u32, bg: Rgb) -> Planes16 {
        let mut o = Planes16::default();
        rgba_to_yuv420(px, 4, 4, bits, bg, true, &mut o);
        o
    }

    #[test]
    fn black_and_white_levels() {
        let k = p444(&solid(0, 0, 0, 255), 10, true);
        assert_eq!((k.y[0], k.cb[0], k.cr[0], k.a[0]), (64, 512, 512, 65535));
        let w = p444(&solid(255, 255, 255, 255), 10, true);
        assert_eq!((w.y[0], w.cb[0], w.cr[0]), (940, 512, 512));
    }

    #[test]
    fn transparent_is_black_with_zero_alpha() {
        let t = p444(&solid(255, 0, 0, 0), 10, true);
        assert_eq!((t.y[0], t.a[0]), (64, 0));
    }

    #[test]
    fn red_matches_bt709() {
        let r = p444(&solid(255, 0, 0, 255), 8, false);
        assert_eq!((r.y[0], r.cb[0], r.cr[0]), (63, 102, 240));
    }

    #[test]
    fn chroma_filter_keeps_flat_colour_and_neutral_grey_exact() {
        let r444 = p444(&solid(200, 40, 40, 255), 8, false);
        let r420 = p420(&solid(200, 40, 40, 255), 8, [0, 0, 0]);
        assert_eq!((r420.cb[0], r420.cr[0]), (r444.cb[0], r444.cr[0]));
        let mut px = solid(255, 255, 255, 255);
        for (i, p) in px.chunks_exact_mut(4).enumerate() {
            if i % 4 < 2 {
                p.copy_from_slice(&[0, 0, 0, 255]);
            }
        }
        let g = p420(&px, 8, [0, 0, 0]);
        assert!(
            g.cb.iter().chain(&g.cr).all(|v| *v == 128),
            "{:?} {:?}",
            g.cb,
            g.cr
        );
    }

    #[test]
    fn yuv420_over_background_and_alpha_plane() {
        let v = p420(&solid(0, 0, 0, 0), 8, [255, 255, 255]);
        assert_eq!((v.y[0], v.cb[0], v.cr[0], v.a[0]), (235, 128, 128, 0));
        assert_eq!((v.cw, v.ch), (2, 2));
        let o = p420(&solid(10, 20, 30, 255), 10, [0, 0, 0]);
        assert_eq!(o.a[0], 1023);
        let mut a = Planes16::default();
        alpha_picture(&o, 10, &mut a);
        assert_eq!((a.y[0], a.cb[0]), (1023, 512));
    }

    #[test]
    fn buffers_are_reused_between_frames() {
        let mut o = Planes16::default();
        rgba_to_yuv420(&solid(1, 2, 3, 255), 4, 4, 8, [0, 0, 0], false, &mut o);
        let (py, prgb) = (o.y.as_ptr(), o.rgb.as_ptr());
        rgba_to_yuv420(&solid(9, 8, 7, 128), 4, 4, 8, [0, 0, 0], false, &mut o);
        assert_eq!((py, prgb), (o.y.as_ptr(), o.rgb.as_ptr()));
    }
}
