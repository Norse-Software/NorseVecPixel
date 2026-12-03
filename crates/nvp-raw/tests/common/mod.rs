//! A small DNG writer and lossless-JPEG encoder for tests, written separately from the reader
//! (from the TIFF 6.0 / DNG specifications and ITU-T T.81 annex H), so the tests check the
//! reader against an independent implementation rather than against itself.

#![allow(dead_code)]

#[derive(Clone, Copy, Debug)]
pub enum Comp {
    None,
    /// Lossless JPEG with this predictor, this many interleaved components per JPEG row, a point
    /// transform, and an optional restart interval in JPEG rows.
    Lj92 {
        predictor: u8,
        components: usize,
        pt: u8,
        restart_rows: usize,
    },
}

#[derive(Clone, Debug)]
pub struct Spec {
    pub big_endian: bool,
    pub width: usize,
    pub height: usize,
    pub bits: u32,
    pub comp: Comp,
    /// Tile size; `None` = strips of `rows_per_strip` rows.
    pub tiles: Option<(usize, usize)>,
    pub rows_per_strip: usize,
    /// 2 x 2 colours (0 R, 1 G, 2 B); `None` = linear RGB with three samples per pixel.
    pub cfa: Option<[u8; 4]>,
    /// Override of CFARepeatPatternDim and CFAPattern (for refusal tests).
    pub cfa_raw: Option<(Vec<u16>, Vec<u8>)>,
    /// Stored values, width * height * samples.
    pub values: Vec<u16>,
    pub black_dim: (u16, u16),
    pub black: Vec<u32>,
    pub black_delta_h: Option<Vec<f64>>,
    pub black_delta_v: Option<Vec<f64>>,
    pub white: Vec<u32>,
    pub active_area: Option<[u32; 4]>,
    pub crop: Option<([u32; 2], [u32; 2])>,
    pub orientation: u16,
    pub color_matrix: Vec<[f64; 9]>,
    pub illuminants: Vec<u16>,
    pub forward_matrix: Vec<[f64; 9]>,
    pub as_shot_neutral: Option<[f64; 3]>,
    pub baseline_exposure: Option<f64>,
    pub linearization: Option<Vec<u16>>,
    /// A JPEG put into IFD0 through JPEGInterchangeFormat/Length.
    pub preview_jpeg: Option<Vec<u8>>,
    /// Put the raw image into a sub-IFD (with a small thumbnail directory as IFD0).
    pub sub_ifd: bool,
    pub make: Option<String>,
    pub model: Option<String>,
    pub dng: bool,
    /// Extra entries for the raw directory: tag, type, count, value bytes.
    pub extra: Vec<(u16, u16, u32, Vec<u8>)>,
}

impl Spec {
    pub fn cfa(width: usize, height: usize, bits: u32, pattern: [u8; 4], values: Vec<u16>) -> Spec {
        Spec {
            big_endian: false,
            width,
            height,
            bits,
            comp: Comp::None,
            tiles: None,
            rows_per_strip: height,
            cfa: Some(pattern),
            cfa_raw: None,
            values,
            black_dim: (1, 1),
            black: vec![0],
            black_delta_h: None,
            black_delta_v: None,
            white: vec![((1u64 << bits) - 1) as u32],
            active_area: None,
            crop: None,
            orientation: 1,
            color_matrix: Vec::new(),
            illuminants: Vec::new(),
            forward_matrix: Vec::new(),
            as_shot_neutral: None,
            baseline_exposure: None,
            linearization: None,
            preview_jpeg: None,
            sub_ifd: true,
            make: Some("Testmaker".into()),
            model: Some("Synthetic 1".into()),
            dng: true,
            extra: Vec::new(),
        }
    }

    pub fn samples(&self) -> usize {
        if self.cfa.is_some() || self.cfa_raw.is_some() {
            1
        } else {
            3
        }
    }
}

struct W {
    big: bool,
    buf: Vec<u8>,
}

impl W {
    fn u16b(&self, v: u16) -> [u8; 2] {
        if self.big {
            v.to_be_bytes()
        } else {
            v.to_le_bytes()
        }
    }
    fn u32b(&self, v: u32) -> [u8; 4] {
        if self.big {
            v.to_be_bytes()
        } else {
            v.to_le_bytes()
        }
    }
    fn blob(&mut self, b: &[u8]) -> u32 {
        if self.buf.len() % 2 == 1 {
            self.buf.push(0);
        }
        let at = self.buf.len() as u32;
        self.buf.extend_from_slice(b);
        at
    }
    fn shorts(&self, v: &[u16]) -> Vec<u8> {
        v.iter().flat_map(|&x| self.u16b(x)).collect()
    }
    fn longs(&self, v: &[u32]) -> Vec<u8> {
        v.iter().flat_map(|&x| self.u32b(x)).collect()
    }
    fn srationals(&self, v: &[f64]) -> Vec<u8> {
        v.iter()
            .flat_map(|&x| {
                let d = 1_000_000i32;
                let n = (x * f64::from(d)).round() as i32;
                let mut b = self.u32b(n as u32).to_vec();
                b.extend_from_slice(&self.u32b(d as u32));
                b
            })
            .collect()
    }
    fn rationals(&self, v: &[f64]) -> Vec<u8> {
        v.iter()
            .flat_map(|&x| {
                let d = 1_000_000u32;
                let n = (x * f64::from(d)).round() as u32;
                let mut b = self.u32b(n).to_vec();
                b.extend_from_slice(&self.u32b(d));
                b
            })
            .collect()
    }
    /// Writes a directory; entries are (tag, type, count, value bytes). Returns its offset.
    fn ifd(&mut self, mut entries: Vec<(u16, u16, u32, Vec<u8>)>, next: u32) -> u32 {
        entries.sort_by_key(|e| e.0);
        let mut fixed = Vec::new();
        for (tag, typ, count, val) in entries {
            let field = if val.len() <= 4 {
                let mut v = val.clone();
                v.resize(4, 0);
                v
            } else {
                let at = self.blob(&val);
                self.u32b(at).to_vec()
            };
            fixed.push((tag, typ, count, field));
        }
        if self.buf.len() % 2 == 1 {
            self.buf.push(0);
        }
        let at = self.buf.len() as u32;
        let n = self.u16b(fixed.len() as u16);
        self.buf.extend_from_slice(&n);
        for (tag, typ, count, field) in fixed {
            let b = [
                self.u16b(tag).to_vec(),
                self.u16b(typ).to_vec(),
                self.u32b(count).to_vec(),
                field,
            ]
            .concat();
            self.buf.extend_from_slice(&b);
        }
        let nx = self.u32b(next);
        self.buf.extend_from_slice(&nx);
        at
    }
}

/// Packs one row of samples: 8 bits as bytes, 16 bits as words in the file's byte order, other
/// sizes as a big-endian bit stream padded to a whole byte.
pub fn pack_row(samples: &[u16], bits: u32, big: bool) -> Vec<u8> {
    match bits {
        8 => samples.iter().map(|&s| s as u8).collect(),
        16 => samples
            .iter()
            .flat_map(|&s| {
                if big {
                    s.to_be_bytes()
                } else {
                    s.to_le_bytes()
                }
            })
            .collect(),
        _ => {
            let mut out = Vec::new();
            let mut acc: u64 = 0;
            let mut n = 0;
            for &s in samples {
                acc = (acc << bits) | u64::from(s);
                n += bits;
                while n >= 8 {
                    out.push((acc >> (n - 8)) as u8);
                    n -= 8;
                }
                acc &= (1 << n) - 1;
            }
            if n > 0 {
                out.push((acc << (8 - n)) as u8);
            }
            out
        }
    }
}

#[allow(clippy::too_many_arguments)]
/// Lossless JPEG encoder (T.81 annex H): `rows` of `cols` sample groups of `nc` components.
pub fn lj92_encode(
    samples: &[u16],
    cols: usize,
    rows: usize,
    nc: usize,
    precision: u8,
    predictor: u8,
    pt: u8,
    restart_rows: usize,
) -> Vec<u8> {
    // Code lengths of the difference categories 0..16 (a valid prefix code, no all-ones code).
    let lengths: [u8; 17] = [3, 2, 3, 3, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
    let mut bits_count = [0u8; 16];
    for &l in &lengths {
        bits_count[l as usize - 1] += 1;
    }
    // HUFFVAL in order of length, then symbol.
    let mut huffval: Vec<u8> = (0..17u8).collect();
    huffval.sort_by_key(|&s| (lengths[s as usize], s));
    // Canonical codes.
    let mut codes = [(0u32, 0u8); 17];
    let mut code = 0u32;
    let mut k = 0;
    for len in 1..=16u8 {
        for _ in 0..bits_count[len as usize - 1] {
            let sym = huffval[k] as usize;
            codes[sym] = (code, len);
            code += 1;
            k += 1;
        }
        code <<= 1;
    }
    let mut out = vec![0xFF, 0xD8];
    // DHT
    let mut dht = vec![0x00];
    dht.extend_from_slice(&bits_count);
    dht.extend_from_slice(&huffval);
    out.extend_from_slice(&[0xFF, 0xC4]);
    out.extend_from_slice(&((dht.len() + 2) as u16).to_be_bytes());
    out.extend_from_slice(&dht);
    // SOF3
    let mut sof = vec![precision];
    sof.extend_from_slice(&(rows as u16).to_be_bytes());
    sof.extend_from_slice(&(cols as u16).to_be_bytes());
    sof.push(nc as u8);
    for c in 0..nc {
        sof.extend_from_slice(&[c as u8 + 1, 0x11, 0]);
    }
    out.extend_from_slice(&[0xFF, 0xC3]);
    out.extend_from_slice(&((sof.len() + 2) as u16).to_be_bytes());
    out.extend_from_slice(&sof);
    if restart_rows > 0 {
        out.extend_from_slice(&[0xFF, 0xDD, 0, 4]);
        out.extend_from_slice(&((restart_rows * cols) as u16).to_be_bytes());
    }
    // SOS
    let mut sos = vec![nc as u8];
    for c in 0..nc {
        sos.extend_from_slice(&[c as u8 + 1, 0x00]);
    }
    sos.extend_from_slice(&[predictor, 0, pt]);
    out.extend_from_slice(&[0xFF, 0xDA]);
    out.extend_from_slice(&((sos.len() + 2) as u16).to_be_bytes());
    out.extend_from_slice(&sos);
    // Entropy-coded data.
    let mut bw = BitWriter::default();
    let v =
        |x: usize, y: usize, c: usize| -> i32 { i32::from(samples[(y * cols + x) * nc + c] >> pt) };
    let mut rst = 0u8;
    for y in 0..rows {
        let restart_here = restart_rows > 0 && y > 0 && y % restart_rows == 0;
        if restart_here {
            bw.flush_ones();
            out.extend_from_slice(&std::mem::take(&mut bw.bytes));
            out.extend_from_slice(&[0xFF, 0xD0 + (rst % 8)]);
            rst += 1;
        }
        let first_row = y == 0 || (restart_rows > 0 && y % restart_rows == 0);
        for x in 0..cols {
            for c in 0..nc {
                let pred = if first_row && x == 0 {
                    1 << (precision - pt - 1)
                } else if first_row {
                    v(x - 1, y, c)
                } else if x == 0 {
                    v(x, y - 1, c)
                } else {
                    let (a, b, cc) = (v(x - 1, y, c), v(x, y - 1, c), v(x - 1, y - 1, c));
                    match predictor {
                        1 => a,
                        2 => b,
                        3 => cc,
                        4 => a + b - cc,
                        5 => a + ((b - cc) >> 1),
                        6 => b + ((a - cc) >> 1),
                        _ => (a + b) >> 1,
                    }
                };
                let mut d = (v(x, y, c) - pred).rem_euclid(65536);
                if d >= 32768 {
                    d -= 65536;
                }
                let (cat, extra, nbits) = if d == -32768 {
                    (16usize, 0u32, 0u32)
                } else {
                    let m = d.unsigned_abs();
                    let s = 32 - m.leading_zeros();
                    let e = if d >= 0 {
                        d as u32
                    } else {
                        (d - 1) as u32 & ((1 << s) - 1)
                    };
                    (s as usize, e, s)
                };
                let (code, len) = codes[cat];
                bw.put(code, u32::from(len));
                bw.put(extra, nbits);
            }
        }
    }
    bw.flush_ones();
    out.extend_from_slice(&bw.bytes);
    out.extend_from_slice(&[0xFF, 0xD9]);
    out
}

#[derive(Default)]
struct BitWriter {
    bytes: Vec<u8>,
    acc: u64,
    n: u32,
}

impl BitWriter {
    fn put(&mut self, v: u32, bits: u32) {
        if bits == 0 {
            return;
        }
        self.acc = (self.acc << bits) | (u64::from(v) & ((1u64 << bits) - 1));
        self.n += bits;
        while self.n >= 8 {
            let b = (self.acc >> (self.n - 8)) as u8;
            self.bytes.push(b);
            if b == 0xFF {
                self.bytes.push(0x00);
            }
            self.n -= 8;
        }
        self.acc &= (1u64 << self.n) - 1;
    }
    fn flush_ones(&mut self) {
        if self.n > 0 {
            let pad = 8 - self.n;
            self.put((1 << pad) - 1, pad);
        }
    }
}

/// A tiny "JPEG" that only has the markers the preview finder reads (not decodable).
pub fn fake_jpeg(width: u16, height: u16) -> Vec<u8> {
    let mut j = vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 4, 0, 0, 0xFF, 0xC0, 0, 11, 8];
    j.extend_from_slice(&height.to_be_bytes());
    j.extend_from_slice(&width.to_be_bytes());
    j.extend_from_slice(&[1, 1, 0x11, 0, 0xFF, 0xD9]);
    j
}

/// Writes the DNG described by `s`.
pub fn write(s: &Spec) -> Vec<u8> {
    let mut w = W {
        big: s.big_endian,
        buf: if s.big_endian {
            b"MM\0*\0\0\0\0".to_vec()
        } else {
            b"II*\0\0\0\0\0".to_vec()
        },
    };
    let spp = s.samples();
    let row_len = s.width * spp;
    // Strip or tile pieces.
    let (pw, ph) = s.tiles.unwrap_or((s.width, s.rows_per_strip.max(1)));
    let across = s.width.div_ceil(pw);
    let down = s.height.div_ceil(ph);
    let mut offsets = Vec::new();
    let mut counts = Vec::new();
    for ty in 0..down {
        for tx in 0..across {
            // The piece's samples; tiles are padded to full size with the edge value 0.
            let rows = if s.tiles.is_some() {
                ph
            } else {
                ph.min(s.height - ty * ph)
            };
            let mut piece = Vec::with_capacity(pw * rows * spp);
            for ry in 0..rows {
                for rx in 0..pw {
                    for c in 0..spp {
                        let (x, y) = (tx * pw + rx, ty * ph + ry);
                        piece.push(if x < s.width && y < s.height {
                            s.values[y * row_len + x * spp + c]
                        } else {
                            0
                        });
                    }
                }
            }
            let bytes = match s.comp {
                Comp::None => piece
                    .chunks(pw * spp)
                    .flat_map(|r| pack_row(r, s.bits, s.big_endian))
                    .collect::<Vec<u8>>(),
                Comp::Lj92 {
                    predictor,
                    components,
                    pt,
                    restart_rows,
                } => {
                    let per_row = pw * spp;
                    assert_eq!(per_row % components, 0);
                    let cols = per_row / components;
                    lj92_encode(
                        &piece,
                        cols,
                        rows,
                        components,
                        s.bits.max(2) as u8,
                        predictor,
                        pt,
                        restart_rows,
                    )
                }
            };
            offsets.push(w.blob(&bytes));
            counts.push(bytes.len() as u32);
        }
    }
    let mut raw: Vec<(u16, u16, u32, Vec<u8>)> = vec![
        (254, 4, 1, w.longs(&[0])),
        (256, 4, 1, w.longs(&[s.width as u32])),
        (257, 4, 1, w.longs(&[s.height as u32])),
        (258, 3, spp as u32, w.shorts(&vec![s.bits as u16; spp])),
        (
            259,
            3,
            1,
            w.shorts(&[match s.comp {
                Comp::None => 1,
                Comp::Lj92 { .. } => 7,
            }]),
        ),
        (262, 3, 1, w.shorts(&[if spp == 1 { 32803 } else { 34892 }])),
        (277, 3, 1, w.shorts(&[spp as u16])),
        (284, 3, 1, w.shorts(&[1])),
    ];
    if s.tiles.is_some() {
        raw.push((322, 4, 1, w.longs(&[pw as u32])));
        raw.push((323, 4, 1, w.longs(&[ph as u32])));
        raw.push((324, 4, offsets.len() as u32, w.longs(&offsets)));
        raw.push((325, 4, counts.len() as u32, w.longs(&counts)));
    } else {
        raw.push((273, 4, offsets.len() as u32, w.longs(&offsets)));
        raw.push((278, 4, 1, w.longs(&[ph as u32])));
        raw.push((279, 4, counts.len() as u32, w.longs(&counts)));
    }
    if let Some((dim, pat)) = &s.cfa_raw {
        raw.push((33421, 3, 2, w.shorts(dim)));
        raw.push((33422, 1, pat.len() as u32, pat.clone()));
    } else if let Some(p) = s.cfa {
        raw.push((33421, 3, 2, w.shorts(&[2, 2])));
        raw.push((33422, 1, 4, p.to_vec()));
        raw.push((50710, 1, 3, vec![0, 1, 2]));
        raw.push((50711, 3, 1, w.shorts(&[1])));
    }
    raw.push((50713, 3, 2, w.shorts(&[s.black_dim.0, s.black_dim.1])));
    raw.push((50714, 4, s.black.len() as u32, w.longs(&s.black)));
    if let Some(d) = &s.black_delta_h {
        raw.push((50715, 10, d.len() as u32, w.srationals(d)));
    }
    if let Some(d) = &s.black_delta_v {
        raw.push((50716, 10, d.len() as u32, w.srationals(d)));
    }
    raw.push((50717, 4, s.white.len() as u32, w.longs(&s.white)));
    if let Some(a) = s.active_area {
        raw.push((50829, 4, 4, w.longs(&a)));
    }
    if let Some((o, z)) = s.crop {
        raw.push((50719, 4, 2, w.longs(&o)));
        raw.push((50720, 4, 2, w.longs(&z)));
    }
    if let Some(t) = &s.linearization {
        raw.push((50712, 3, t.len() as u32, w.shorts(t)));
    }
    // Extra entries replace an entry with the same tag or are added.
    for e in &s.extra {
        if let Some(slot) = raw.iter_mut().find(|r| r.0 == e.0) {
            *slot = e.clone();
        } else {
            raw.push(e.clone());
        }
    }

    // IFD0: camera-level tags.
    let mut ifd0: Vec<(u16, u16, u32, Vec<u8>)> = Vec::new();
    let text = |t: &str| {
        let mut b = t.as_bytes().to_vec();
        b.push(0);
        b
    };
    if let Some(m) = &s.make {
        ifd0.push((271, 2, (m.len() + 1) as u32, text(m)));
    }
    if let Some(m) = &s.model {
        ifd0.push((272, 2, (m.len() + 1) as u32, text(m)));
    }
    ifd0.push((274, 3, 1, w.shorts(&[s.orientation])));
    if s.dng {
        ifd0.push((50706, 1, 4, vec![1, 4, 0, 0]));
    }
    for (k, m) in s.color_matrix.iter().enumerate() {
        ifd0.push((50721 + k as u16, 10, 9, w.srationals(m)));
    }
    for (k, m) in s.forward_matrix.iter().enumerate() {
        ifd0.push((50964 + k as u16, 10, 9, w.srationals(m)));
    }
    for (k, &i) in s.illuminants.iter().enumerate() {
        ifd0.push((50778 + k as u16, 3, 1, w.shorts(&[i])));
    }
    if let Some(n) = s.as_shot_neutral {
        ifd0.push((50728, 5, 3, w.rationals(&n)));
    }
    if let Some(b) = s.baseline_exposure {
        ifd0.push((50730, 10, 1, w.srationals(&[b])));
    }
    if let Some(j) = &s.preview_jpeg {
        let at = w.blob(j);
        ifd0.push((513, 4, 1, w.longs(&[at])));
        ifd0.push((514, 4, 1, w.longs(&[j.len() as u32])));
    }
    let first = if s.sub_ifd {
        let raw_at = w.ifd(raw, 0);
        ifd0.push((254, 4, 1, w.longs(&[1])));
        ifd0.push((256, 4, 1, w.longs(&[8])));
        ifd0.push((257, 4, 1, w.longs(&[8])));
        ifd0.push((262, 3, 1, w.shorts(&[2])));
        ifd0.push((330, 4, 1, w.longs(&[raw_at])));
        w.ifd(ifd0, 0)
    } else {
        // Camera tags and the raw image in one directory.
        let mut all = raw;
        all.extend(ifd0);
        w.ifd(all, 0)
    };
    let f = w.u32b(first);
    w.buf[4..8].copy_from_slice(&f);
    w.buf
}

/// A deterministic pseudo-random generator (LCG), for test data.
pub struct Lcg(pub u64);

impl Lcg {
    pub fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 >> 33
    }
    pub fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
}
