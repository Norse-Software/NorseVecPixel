//! XCF: files built here by a writer that is separate from the reader (it follows the format's
//! public description), hostile data, and speed.

#![allow(clippy::unwrap_used)]

use nvp_core::{BlendMode, Depth, Document, LayerId};

use super::import_bytes;

// ---------------------------------------------------------------------------------------------
// The writer
// ---------------------------------------------------------------------------------------------

#[derive(Clone)]
struct L {
    w: u32,
    h: u32,
    kind: u32,
    name: String,
    offsets: (i32, i32),
    opacity: u32,
    float_opacity: Option<f32>,
    mode: u32,
    visible: bool,
    group: bool,
    path: Option<Vec<u32>>,
    /// Interleaved bytes of the whole layer, `w * h * bpp`.
    pixels: Vec<u8>,
    /// Interleaved bytes of the mask, `w * h * component size`.
    mask: Option<Vec<u8>>,
    apply_mask: bool,
}

impl L {
    fn new(name: &str, w: u32, h: u32, kind: u32, pixels: Vec<u8>) -> Self {
        Self {
            w,
            h,
            kind,
            name: name.into(),
            offsets: (0, 0),
            opacity: 255,
            float_opacity: None,
            mode: 28,
            visible: true,
            group: false,
            path: None,
            pixels,
            mask: None,
            apply_mask: true,
        }
    }
}

struct X {
    version: u32,
    w: u32,
    h: u32,
    base: u32,
    prec: Option<u32>,
    compression: u8,
    colormap: Vec<[u8; 3]>,
    layers: Vec<L>,
}

fn u32b(out: &mut Vec<u8>, v: u32) {
    out.extend(v.to_be_bytes());
}

fn string(out: &mut Vec<u8>, s: &str) {
    u32b(out, s.len() as u32 + 1);
    out.extend(s.as_bytes());
    out.push(0);
}

fn prop(out: &mut Vec<u8>, kind: u32, payload: &[u8]) {
    u32b(out, kind);
    u32b(out, payload.len() as u32);
    out.extend(payload);
}

/// Run-length encodes one plane: runs of 3 or more become run opcodes, the rest literals.
fn rle(plane: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    let mut lit: Vec<u8> = Vec::new();
    let flush = |out: &mut Vec<u8>, lit: &mut Vec<u8>| {
        let mut p = 0;
        while p < lit.len() {
            let n = (lit.len() - p).min(300);
            if n < 128 {
                out.push((256 - n) as u8);
            } else {
                out.push(128);
                out.extend((n as u16).to_be_bytes());
            }
            out.extend(&lit[p..p + n]);
            p += n;
        }
        lit.clear();
    };
    while i < plane.len() {
        let mut run = 1;
        while i + run < plane.len() && plane[i + run] == plane[i] && run < 60000 {
            run += 1;
        }
        if run >= 3 {
            flush(&mut out, &mut lit);
            if run <= 127 {
                out.push((run - 1) as u8);
            } else {
                out.push(127);
                out.extend((run as u16).to_be_bytes());
            }
            out.push(plane[i]);
            i += run;
        } else {
            lit.push(plane[i]);
            i += 1;
        }
    }
    flush(&mut out, &mut lit);
    out
}

/// A hierarchy for `data` (`w * h * bpp` interleaved bytes); returns its offset.
fn hierarchy(out: &mut Vec<u8>, x: &X, w: u32, h: u32, bpp: usize, data: &[u8]) -> usize {
    let wide = x.version >= 11;
    let ptr = |out: &mut Vec<u8>, v: usize| {
        if wide {
            out.extend((v as u64).to_be_bytes());
        } else {
            u32b(out, v as u32);
        }
    };
    let tiles_x = w.div_ceil(64);
    let tiles_y = h.div_ceil(64);
    let n = (tiles_x * tiles_y) as usize;
    let hier_at = out.len();
    u32b(out, w);
    u32b(out, h);
    u32b(out, bpp as u32);
    let level_ptr_at = out.len();
    ptr(out, 0);
    ptr(out, 0);
    let level_at = out.len();
    u32b(out, w);
    u32b(out, h);
    let list_at = out.len();
    for _ in 0..=n {
        ptr(out, 0);
    }
    let wsz = if wide { 8 } else { 4 };
    let patch = |out: &mut Vec<u8>, at: usize, v: usize| {
        if wide {
            out[at..at + 8].copy_from_slice(&(v as u64).to_be_bytes());
        } else {
            out[at..at + 4].copy_from_slice(&(v as u32).to_be_bytes());
        }
    };
    patch(out, level_ptr_at, level_at);
    for t in 0..n {
        let (tx, ty) = (t as u32 % tiles_x, t as u32 / tiles_x);
        let (tw, th) = ((w - tx * 64).min(64), (h - ty * 64).min(64));
        let mut tile = Vec::new();
        for row in 0..th {
            let s = (((ty * 64 + row) * w + tx * 64) as usize) * bpp;
            tile.extend(&data[s..s + tw as usize * bpp]);
        }
        let enc = match x.compression {
            0 => tile,
            1 => {
                let npx = (tw * th) as usize;
                let mut o = Vec::new();
                for plane in 0..bpp {
                    let p: Vec<u8> = (0..npx).map(|k| tile[k * bpp + plane]).collect();
                    o.extend(rle(&p));
                }
                o
            }
            _ => miniz_oxide::deflate::compress_to_vec_zlib(&tile, 6),
        };
        let at = out.len();
        out.extend(enc);
        patch(out, list_at + t * wsz, at);
    }
    hier_at
}

fn build(x: &X) -> Vec<u8> {
    let wide = x.version >= 11;
    let ptr = |out: &mut Vec<u8>, v: usize| {
        if wide {
            out.extend((v as u64).to_be_bytes());
        } else {
            u32b(out, v as u32);
        }
    };
    let comp_size = match x.prec {
        None | Some(100 | 150 | 0) => 1,
        Some(200 | 250 | 400 | 450 | 1 | 3) => 2,
        Some(300 | 350 | 500 | 550 | 2 | 4) => 4,
        _ => 8,
    };
    let mut out = Vec::new();
    out.extend(super::XCF_MAGIC);
    if x.version == 0 {
        out.extend(b"file");
    } else {
        out.extend(format!("v{:03}", x.version).as_bytes());
    }
    out.push(0);
    u32b(&mut out, x.w);
    u32b(&mut out, x.h);
    u32b(&mut out, x.base);
    if x.version >= 4 {
        u32b(&mut out, x.prec.unwrap_or(150));
    }
    prop(&mut out, 17, &[x.compression]);
    prop(&mut out, 19, &[0x43, 0x16, 0, 0, 0x43, 0x16, 0, 0]); // 150 dpi
    if !x.colormap.is_empty() {
        let mut p = Vec::new();
        u32b(&mut p, x.colormap.len() as u32);
        for c in &x.colormap {
            p.extend(c);
        }
        prop(&mut out, 1, &p);
    }
    u32b(&mut out, 0);
    u32b(&mut out, 0); // END of the image properties
    let list_at = out.len();
    for _ in 0..=x.layers.len() {
        ptr(&mut out, 0);
    }
    ptr(&mut out, 0); // no channels
    let wsz = if wide { 8 } else { 4 };
    for (i, l) in x.layers.iter().enumerate() {
        let hier = if l.group || l.pixels.is_empty() {
            None
        } else {
            let bpp = l.pixels.len() / (l.w as usize * l.h as usize);
            Some(hierarchy(&mut out, x, l.w, l.h, bpp, &l.pixels))
        };
        let mask_hier = l
            .mask
            .as_ref()
            .map(|m| hierarchy(&mut out, x, l.w, l.h, comp_size, m));
        let mask_at = mask_hier.map(|mh| {
            let at = out.len();
            u32b(&mut out, l.w);
            u32b(&mut out, l.h);
            string(&mut out, "mask");
            u32b(&mut out, 0);
            u32b(&mut out, 0);
            ptr(&mut out, mh);
            at
        });
        let at = out.len();
        u32b(&mut out, l.w);
        u32b(&mut out, l.h);
        u32b(&mut out, l.kind);
        string(&mut out, &l.name);
        prop(&mut out, 6, &l.opacity.to_be_bytes());
        if let Some(f) = l.float_opacity {
            prop(&mut out, 33, &f.to_be_bytes());
        }
        prop(&mut out, 7, &l.mode.to_be_bytes());
        prop(&mut out, 8, &u32::from(l.visible).to_be_bytes());
        prop(&mut out, 11, &u32::from(l.apply_mask).to_be_bytes());
        let mut off = Vec::new();
        off.extend(l.offsets.0.to_be_bytes());
        off.extend(l.offsets.1.to_be_bytes());
        prop(&mut out, 15, &off);
        if l.group {
            prop(&mut out, 29, &[]);
        }
        if let Some(p) = &l.path {
            let mut b = Vec::new();
            for v in p {
                b.extend(v.to_be_bytes());
            }
            prop(&mut out, 30, &b);
        }
        u32b(&mut out, 0);
        u32b(&mut out, 0);
        ptr(&mut out, hier.unwrap_or(0));
        ptr(&mut out, mask_at.unwrap_or(0));
        let p = list_at + i * wsz;
        if wide {
            out[p..p + 8].copy_from_slice(&(at as u64).to_be_bytes());
        } else {
            out[p..p + 4].copy_from_slice(&(at as u32).to_be_bytes());
        }
    }
    out
}

fn rgba_pattern(w: u32, h: u32) -> Vec<u8> {
    let mut v = Vec::new();
    for y in 0..h {
        for x in 0..w {
            v.extend([
                (x * 3 % 256) as u8,
                (y * 5 % 256) as u8,
                ((x + y) % 256) as u8,
                255,
            ]);
        }
    }
    v
}

fn basic(layers: Vec<L>) -> X {
    X {
        version: 8,
        w: 100,
        h: 90,
        base: 0,
        prec: Some(150),
        compression: 1,
        colormap: Vec::new(),
        layers,
    }
}

fn named(doc: &Document, name: &str) -> LayerId {
    doc.walk()
        .into_iter()
        .find(|id| doc.layer(*id).is_some_and(|l| l.name == name))
        .unwrap_or_else(|| panic!("no layer {name}"))
}

fn has_note(w: &[String], what: &str) -> bool {
    w.iter().any(|n| n.contains(what))
}

// ---------------------------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------------------------

#[test]
fn every_compression_gives_the_same_pixels_across_tile_borders() {
    let pat = rgba_pattern(150, 140);
    for compression in [0u8, 1, 2] {
        let mut l = L::new("P", 150, 140, 1, pat.clone());
        l.offsets = (-20, 10);
        let mut x = basic(vec![l]);
        x.compression = compression;
        let imp = import_bytes(&build(&x)).unwrap();
        let px = imp.doc.pixels(named(&imp.doc, "P")).unwrap();
        for (cx, cy) in [
            (0u32, 10u32),
            (5, 50),
            (63, 63),
            (64, 64),
            (99, 89),
            (70, 11),
        ] {
            let (lx, ly) = ((cx as i32 + 20) as usize, (cy as i32 - 10) as usize);
            let o = (ly * 150 + lx) * 4;
            assert_eq!(
                px.pixel(cx, cy),
                [pat[o], pat[o + 1], pat[o + 2], pat[o + 3]],
                "{compression} {cx},{cy}"
            );
        }
        assert_eq!(px.pixel(5, 5)[3], 0, "above the layer");
        assert!(has_note(&imp.warnings, "outside the canvas"));
        assert!((imp.doc.dpi - 150.0).abs() < 1e-3);
    }
}

#[test]
fn grey_and_indexed_images_with_and_without_alpha() {
    // Grey + alpha.
    let mut x = basic(vec![L::new("G", 4, 4, 3, [100, 200].repeat(16))]);
    x.base = 1;
    let imp = import_bytes(&build(&x)).unwrap();
    assert_eq!(
        imp.doc.pixels(named(&imp.doc, "G")).unwrap().pixel(1, 1),
        [100, 100, 100, 200]
    );
    // Indexed without alpha.
    let mut x = basic(vec![L::new("I", 4, 4, 4, vec![2u8; 16])]);
    x.base = 2;
    x.colormap = vec![[0, 0, 0], [1, 1, 1], [9, 8, 7]];
    let imp = import_bytes(&build(&x)).unwrap();
    assert_eq!(
        imp.doc.pixels(named(&imp.doc, "I")).unwrap().pixel(3, 3),
        [9, 8, 7, 255]
    );
}

#[test]
fn groups_opacity_modes_visibility_and_masks() {
    let mut top = L::new("Top", 10, 10, 1, [10, 20, 30, 255].repeat(100));
    top.mode = 30; // multiply
    top.opacity = 128;
    top.visible = false;
    top.path = Some(vec![0, 0]);
    let mut grp = L::new("Grp", 0, 0, 1, Vec::new());
    grp.group = true;
    grp.path = Some(vec![0]);
    grp.float_opacity = Some(0.25);
    grp.mode = 61; // pass through
    let mut base = L::new("Base", 10, 10, 1, [1, 2, 3, 255].repeat(100));
    base.path = Some(vec![1]);
    let mut mask = vec![0u8; 100];
    mask[11] = 200;
    base.mask = Some(mask);
    base.apply_mask = false;
    base.mode = 22; // colour erase: no counterpart
    let imp = import_bytes(&build(&basic(vec![grp, top, base]))).unwrap();
    let d = &imp.doc;
    let (g, t, b) = (named(d, "Grp"), named(d, "Top"), named(d, "Base"));
    assert_eq!(d.roots(), &[b, g]);
    assert_eq!(d.layer(t).unwrap().parent, Some(g));
    assert!((d.layer(g).unwrap().opacity - 0.25).abs() < 1e-6);
    let tl = d.layer(t).unwrap();
    assert_eq!(tl.blend, BlendMode::Multiply);
    assert!(!tl.visible);
    assert!((tl.opacity - 128.0 / 255.0).abs() < 1e-6);
    let m = d.mask(b).unwrap();
    assert_eq!(m.value(1, 1), 200);
    assert_eq!(m.value(0, 0), 0);
    assert!(!d.layer(b).unwrap().mask_enabled);
    assert!(has_note(&imp.warnings, "Pass-through"));
    assert!(has_note(&imp.warnings, "Color erase"));
}

#[test]
fn sixteen_bit_float_and_linear_data() {
    // 16-bit gamma: exact.
    let mut px = Vec::new();
    for _ in 0..16 {
        for v in [60000u16, 1234, 40000, 65535] {
            px.extend(v.to_be_bytes());
        }
    }
    let mut x = basic(vec![L::new("D", 4, 4, 1, px)]);
    x.prec = Some(250);
    x.compression = 2;
    let imp = import_bytes(&build(&x)).unwrap();
    assert_eq!(imp.doc.depth(), Depth::U16);
    assert_eq!(
        imp.doc.pixels(named(&imp.doc, "D")).unwrap().pixel16(2, 2),
        [60000, 1234, 40000, 65535]
    );
    // 32-bit float, linear: 0.5 linear is 0.7354 encoded.
    let mut px = Vec::new();
    for _ in 0..16 {
        for v in [0.5f32, 0.0, 1.0, 1.0] {
            px.extend(v.to_be_bytes());
        }
    }
    let mut x = basic(vec![L::new("F", 4, 4, 1, px)]);
    x.prec = Some(500);
    let imp = import_bytes(&build(&x)).unwrap();
    let p = imp.doc.pixels(named(&imp.doc, "F")).unwrap().pixel16(0, 0);
    assert!(
        (i32::from(p[0]) - (0.7354 * 65535.0) as i32).abs() < 40,
        "{p:?}"
    );
    assert_eq!(p[1], 0);
    assert_eq!(p[2], 65535);
    // Half float, gamma: 0x3800 = 0.5.
    let mut px = Vec::new();
    for _ in 0..16 {
        for v in [0x3800u16, 0, 0x3c00, 0x3c00] {
            px.extend(v.to_be_bytes());
        }
    }
    let mut x = basic(vec![L::new("H", 4, 4, 1, px)]);
    x.prec = Some(450);
    let imp = import_bytes(&build(&x)).unwrap();
    let p = imp.doc.pixels(named(&imp.doc, "H")).unwrap().pixel16(0, 0);
    assert!((i32::from(p[0]) - 32768).abs() < 2);
    assert_eq!(p[2], 65535);
    // 8-bit linear: 128 -> 188.
    let mut x = basic(vec![L::new("U", 4, 4, 1, [128, 128, 128, 255].repeat(16))]);
    x.prec = Some(100);
    let imp = import_bytes(&build(&x)).unwrap();
    assert_eq!(imp.doc.depth(), Depth::U8);
    assert_eq!(
        imp.doc.pixels(named(&imp.doc, "U")).unwrap().pixel(1, 1),
        [188, 188, 188, 255]
    );
}

#[test]
fn old_and_new_versions_and_wide_pointers() {
    for v in [0u32, 1, 3, 4, 7, 10, 11] {
        let mut x = basic(vec![L::new("P", 70, 70, 1, rgba_pattern(70, 70))]);
        x.version = v;
        x.prec = Some(if v >= 7 { 150 } else { 0 });
        let imp = import_bytes(&build(&x)).unwrap();
        let px = imp.doc.pixels(named(&imp.doc, "P")).unwrap();
        assert_eq!(
            px.pixel(65, 66),
            [(65 * 3) as u8, (66 * 5 % 256) as u8, 131u8, 255],
            "v{v}"
        );
    }
    let mut x = basic(vec![]);
    x.version = 12;
    assert!(import_bytes(&build(&x)).is_err());
}

#[test]
fn unreadable_things_are_refused_or_noted() {
    let mut x = basic(vec![L::new("P", 8, 8, 1, rgba_pattern(8, 8))]);
    x.compression = 3; // fractal
    assert!(import_bytes(&build(&x)).is_err());
    assert!(import_bytes(b"not an xcf file at all").is_err());
    assert!(import_bytes(&[super::XCF_MAGIC, b"v008\0"].concat()).is_err());
}

fn sample() -> Vec<u8> {
    let mut a = L::new("A", 70, 70, 1, rgba_pattern(70, 70));
    a.mask = Some(vec![180u8; 70 * 70]);
    let mut g = L::new("G", 0, 0, 1, Vec::new());
    g.group = true;
    g.path = Some(vec![0]);
    let mut c = L::new("C", 20, 20, 3, [5, 255].repeat(400));
    c.path = Some(vec![0, 0]);
    let mut b = L::new("B", 10, 10, 1, rgba_pattern(10, 10));
    b.path = Some(vec![1]);
    let mut x = basic(vec![g, c, b, a]);
    x.layers[3].path = Some(vec![2]);
    x.base = 0;
    // The grey layer is not valid in an RGB image: use RGB-alpha bytes there too.
    x.layers[1].kind = 1;
    x.layers[1].pixels = rgba_pattern(20, 20);
    build(&x)
}

#[test]
fn damaged_files_never_panic() {
    let good = sample();
    assert!(import_bytes(&good).is_ok());
    let mut s = 0x2545_f491u32;
    let mut rnd = move || {
        s ^= s << 13;
        s ^= s >> 17;
        s ^= s << 5;
        s
    };
    for _ in 0..600 {
        let mut b = good.clone();
        for _ in 0..1 + rnd() % 4 {
            let i = (rnd() as usize) % b.len();
            b[i] ^= 1 << (rnd() % 8);
        }
        let _ = import_bytes(&b);
    }
    // Damage the structure itself (the first 300 bytes hold the headers and pointers).
    for i in 0..300 {
        for v in [0u8, 0xff, 0x7f] {
            let mut b = good.clone();
            b[i] = v;
            let _ = import_bytes(&b);
        }
    }
    for cut in (0..good.len()).step_by(61) {
        let _ = import_bytes(&good[..cut]);
    }
    for c in [0u8, 1, 2] {
        let mut x = basic(vec![L::new("P", 70, 70, 1, rgba_pattern(70, 70))]);
        x.compression = c;
        let good = build(&x);
        for _ in 0..300 {
            let mut b = good.clone();
            let i = (rnd() as usize) % b.len();
            b[i] ^= 1 << (rnd() % 8);
            let _ = import_bytes(&b);
        }
    }
}

#[test]
fn absurd_sizes_and_pointers_are_refused_fast() {
    let t = std::time::Instant::now();
    // A huge picture.
    let mut x = basic(vec![]);
    x.w = 200_000;
    assert!(import_bytes(&build(&x)).is_err());
    // A layer that claims a huge size but has no data behind it.
    let b = build(&basic(vec![L::new("P", 8, 8, 1, rgba_pattern(8, 8))]));
    // The writer cannot tile that, so write a header-only layer by hand: patch the sizes.
    let mut small = build(&basic(vec![L::new("P", 8, 8, 1, rgba_pattern(8, 8))]));
    for i in 0..small.len() - 8 {
        if small[i..i + 8] == [0, 0, 0, 8, 0, 0, 0, 8] {
            small[i..i + 8].copy_from_slice(&[0, 3, 255, 255, 0, 3, 255, 255]);
        }
    }
    let _ = import_bytes(&small);
    let _ = import_bytes(&b[..b.len() / 2]);
    // A group that is its own parent and layers pointing at groups that are not there.
    let mut g = L::new("G", 0, 0, 1, Vec::new());
    g.group = true;
    g.path = Some(vec![0, 0]);
    let mut h = L::new("H", 8, 8, 1, rgba_pattern(8, 8));
    h.path = Some(vec![5, 3, 1]);
    let imp = import_bytes(&build(&basic(vec![g, h]))).unwrap();
    assert!(has_note(&imp.warnings, "does not exist"));
    assert!(t.elapsed().as_secs() < 5);
}

#[test]
fn run_length_streams_are_checked() {
    let mut out = [0u8; 10];
    let mut p = 0;
    // 9-fold run, then a literal of one byte.
    assert!(super::rle_plane(&[8, 7, 255, 9], &mut p, &mut out).is_some());
    assert_eq!(out, [7, 7, 7, 7, 7, 7, 7, 7, 7, 9]);
    // A run that passes the end.
    let mut p = 0;
    assert!(super::rle_plane(&[20, 1], &mut p, &mut out).is_none());
    // A literal that runs out of data.
    let mut p = 0;
    assert!(super::rle_plane(&[250, 1, 2], &mut p, &mut out).is_none());
    // Long run and long literal.
    let mut big = vec![0u8; 400];
    let mut p = 0;
    let mut s = vec![127, 0, 0x90, 5];
    s.extend([128, 0, 0x90]);
    s.extend(std::iter::repeat_n(3u8, 0x90));
    assert!(super::rle_plane(&s, &mut p, &mut big[..0x120]).is_some());
    assert!(big[..0x90].iter().all(|v| *v == 5));
    assert!(big[0x90..0x120].iter().all(|v| *v == 3));
}

#[test]
fn half_floats_decode() {
    assert_eq!(super::f16_to_f32(0x3c00), 1.0);
    assert_eq!(super::f16_to_f32(0x3800), 0.5);
    assert_eq!(super::f16_to_f32(0xc000), -2.0);
    assert_eq!(super::f16_to_f32(0), 0.0);
    assert!(super::f16_to_f32(0x7e00).is_nan());
    assert!(super::f16_to_f32(0x7c00).is_infinite());
    assert!((super::f16_to_f32(1) - 5.96e-8).abs() < 1e-9);
}

/// Speed on a large layered file: 4000 x 3000, three 8-bit layers, RLE and zlib.
#[test]
#[ignore = "timing"]
fn timing_of_a_large_file() {
    let (w, h) = (4000u32, 3000u32);
    let pat = rgba_pattern(w, h);
    for c in [1u8, 2] {
        let mut x = basic(vec![
            L::new("A", w, h, 1, pat.clone()),
            L::new("B", w, h, 1, pat.clone()),
            L::new("C", w, h, 1, pat.clone()),
        ]);
        x.w = w;
        x.h = h;
        x.compression = c;
        let bytes = build(&x);
        let t = std::time::Instant::now();
        let imp = import_bytes(&bytes).unwrap();
        eprintln!(
            "xcf {w}x{h} x3 layers, compression {c}: {:?}, file {} MB",
            t.elapsed(),
            bytes.len() >> 20
        );
        assert_eq!(imp.doc.walk().len(), 3);
    }
}
