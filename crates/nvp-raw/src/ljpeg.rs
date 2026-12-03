//! Lossless JPEG (ITU-T T.81, process 14: SOF3, Huffman coded), as used inside DNG files
//! (Compression = 7) and by many cameras.
//!
//! Written from the T.81 recommendation: Annex C (Huffman table specification), Annex F.2.2.3
//! (the DECODE procedure) and Annex H (lossless predictors and the difference coding).
//! Only what DNG needs: 2..16 bit precision, 1..4 interleaved components with sampling factors
//! of 1, predictors 1..7, a point transform, restart markers at row boundaries.

use crate::RawError;

/// A decoded lossless JPEG: `width * height * components` samples, interleaved by component.
pub struct Decoded {
    pub width: usize,
    pub height: usize,
    pub components: usize,
    pub precision: u8,
    pub samples: Vec<u16>,
}

#[derive(Clone, Default)]
struct Huffman {
    maxcode: [i32; 18],
    valptr: [i32; 17],
    mincode: [i32; 17],
    values: Vec<u8>,
    present: bool,
}

impl Huffman {
    /// Builds the decoder tables from BITS (counts of codes of length 1..16) and HUFFVAL
    /// (T.81 C.2 Generate_size_table / Generate_code_table and F.2.2.3 decoder tables).
    fn new(bits: &[u8; 16], values: Vec<u8>) -> Result<Huffman, RawError> {
        let total: usize = bits.iter().map(|&b| b as usize).sum();
        if total > 256 || total != values.len() {
            return Err(bad("Huffman table counts do not match its values"));
        }
        let mut h = Huffman {
            values,
            present: true,
            ..Default::default()
        };
        let mut code: i32 = 0;
        let mut k: i32 = 0;
        for (l, &count) in bits.iter().enumerate() {
            let n = i32::from(count);
            if n == 0 {
                h.maxcode[l + 1] = -1;
            } else {
                h.valptr[l + 1] = k;
                h.mincode[l + 1] = code;
                code += n;
                k += n;
                h.maxcode[l + 1] = code - 1;
            }
            if code > (1 << (l + 1)) {
                return Err(bad("Huffman table has more codes than fit"));
            }
            code <<= 1;
        }
        h.maxcode[17] = i32::MAX;
        Ok(h)
    }
}

fn bad(why: &str) -> RawError {
    RawError::Damaged(format!("lossless JPEG: {why}"))
}

/// Reads entropy-coded bits, removing stuffed zero bytes after 0xFF and stopping at markers.
struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
    acc: u64,
    count: u32,
    /// A marker was met; afterwards only zero bits are produced (T.81 F.2.2.5).
    marker: Option<u8>,
    /// Zero bits handed out after the end (to stop runaway damaged streams).
    padding: u32,
}

impl<'a> Bits<'a> {
    fn new(data: &'a [u8], pos: usize) -> Self {
        Bits {
            data,
            pos,
            acc: 0,
            count: 0,
            marker: None,
            padding: 0,
        }
    }

    fn fill(&mut self) {
        while self.count <= 56 {
            let mut byte = 0u8;
            if self.marker.is_none() && self.pos < self.data.len() {
                byte = self.data[self.pos];
                if byte == 0xFF {
                    let next = self.data.get(self.pos + 1).copied().unwrap_or(0xD9);
                    if next == 0x00 {
                        self.pos += 2;
                    } else {
                        self.marker = Some(next);
                        byte = 0;
                    }
                } else {
                    self.pos += 1;
                }
            } else {
                self.padding += 8;
            }
            self.acc |= u64::from(byte) << (56 - self.count);
            self.count += 8;
        }
    }

    fn bit(&mut self) -> u32 {
        if self.count == 0 {
            self.fill();
        }
        let b = (self.acc >> 63) as u32;
        self.acc <<= 1;
        self.count -= 1;
        b
    }

    fn take(&mut self, n: u32) -> u32 {
        if n == 0 {
            return 0;
        }
        if self.count < n {
            self.fill();
        }
        let v = (self.acc >> (64 - n)) as u32;
        self.acc <<= n;
        self.count -= n;
        v
    }

    /// Too much padding means the stream is cut short or damaged.
    fn exhausted(&self) -> bool {
        self.padding > 64 * 1024
    }

    /// After a restart interval: drop the partial byte and skip the RSTn marker.
    fn restart(&mut self) -> Result<(), RawError> {
        self.acc = 0;
        self.count = 0;
        self.padding = 0;
        // Find the marker (it may already have been met by `fill`).
        let mut p = self.pos;
        while p + 1 < self.data.len()
            && !(self.data[p] == 0xFF && (0xD0..=0xD7).contains(&self.data[p + 1]))
        {
            p += 1;
        }
        if p + 1 >= self.data.len() {
            return Err(bad("restart marker missing"));
        }
        self.pos = p + 2;
        self.marker = None;
        Ok(())
    }

    /// T.81 F.2.2.3 DECODE.
    fn decode(&mut self, h: &Huffman) -> Result<u8, RawError> {
        let mut code = self.bit() as i32;
        let mut l = 1;
        while code > h.maxcode[l] {
            code = (code << 1) | self.bit() as i32;
            l += 1;
            if l > 16 {
                return Err(bad("bad Huffman code"));
            }
        }
        let j = h.valptr[l] + code - h.mincode[l];
        h.values
            .get(j as usize)
            .copied()
            .ok_or_else(|| bad("bad Huffman code"))
    }

    /// One difference: category, then the extra bits (T.81 H.1.2.2, F.2.2.1 EXTEND).
    fn diff(&mut self, h: &Huffman) -> Result<i32, RawError> {
        let s = u32::from(self.decode(h)?);
        match s {
            0 => Ok(0),
            16 => Ok(32768),
            1..=15 => {
                let v = self.take(s) as i32;
                Ok(if v < (1 << (s - 1)) {
                    v - (1 << s) + 1
                } else {
                    v
                })
            }
            _ => Err(bad("difference category above 16")),
        }
    }
}

struct Component {
    id: u8,
    table: usize,
}

/// Decodes a lossless JPEG stream. `max_samples` caps `width * height * components`.
pub fn decode(data: &[u8], max_samples: usize) -> Result<Decoded, RawError> {
    if data.len() < 4 || data[0] != 0xFF || data[1] != 0xD8 {
        return Err(bad("no start-of-image marker"));
    }
    let mut pos = 2;
    let mut tables: [Huffman; 4] = Default::default();
    let mut frame: Option<(usize, usize, u8, Vec<u8>)> = None; // width, height, precision, component ids
    let mut restart = 0usize;
    loop {
        // Skip fill bytes up to the next marker.
        while pos < data.len() && data[pos] != 0xFF {
            pos += 1;
        }
        while pos < data.len() && data[pos] == 0xFF {
            pos += 1;
        }
        let Some(&marker) = data.get(pos) else {
            return Err(bad("the stream ends before the scan"));
        };
        pos += 1;
        if marker == 0xD8 || (0xD0..=0xD7).contains(&marker) || marker == 0x01 {
            continue;
        }
        if marker == 0xD9 {
            return Err(bad("the stream ends before the scan"));
        }
        let len = usize::from(u16::from_be_bytes([
            *data.get(pos).ok_or_else(|| bad("cut short"))?,
            *data.get(pos + 1).ok_or_else(|| bad("cut short"))?,
        ]));
        if len < 2 || pos + len > data.len() {
            return Err(bad("segment runs past the end"));
        }
        let seg = &data[pos + 2..pos + len];
        pos += len;
        match marker {
            0xC4 => {
                // DHT: one or more tables.
                let mut p = 0;
                while p < seg.len() {
                    let tc_th = seg[p];
                    let th = usize::from(tc_th & 0x0F);
                    if th > 3 || p + 17 > seg.len() {
                        return Err(bad("bad Huffman table segment"));
                    }
                    let mut bits = [0u8; 16];
                    bits.copy_from_slice(&seg[p + 1..p + 17]);
                    let n: usize = bits.iter().map(|&b| b as usize).sum();
                    if p + 17 + n > seg.len() {
                        return Err(bad("bad Huffman table segment"));
                    }
                    let values = seg[p + 17..p + 17 + n].to_vec();
                    // Tables for AC (class 1) are meaningless in lossless mode; keep DC ones.
                    if tc_th >> 4 == 0 {
                        tables[th] = Huffman::new(&bits, values)?;
                    }
                    p += 17 + n;
                }
            }
            0xC3 => {
                if seg.len() < 6 {
                    return Err(bad("bad frame header"));
                }
                let precision = seg[0];
                let height = usize::from(u16::from_be_bytes([seg[1], seg[2]]));
                let width = usize::from(u16::from_be_bytes([seg[3], seg[4]]));
                let nc = usize::from(seg[5]);
                if !(2..=16).contains(&precision)
                    || !(1..=4).contains(&nc)
                    || seg.len() < 6 + 3 * nc
                {
                    return Err(bad("unsupported frame header"));
                }
                if width == 0 || height == 0 {
                    return Err(bad("zero-sized frame"));
                }
                let mut ids = Vec::new();
                for c in 0..nc {
                    let sampling = seg[6 + 3 * c + 1];
                    if sampling != 0x11 {
                        return Err(RawError::Unsupported(
                            "lossless JPEG with subsampled components".into(),
                        ));
                    }
                    ids.push(seg[6 + 3 * c]);
                }
                frame = Some((width, height, precision, ids));
            }
            0xC0..=0xCF if marker != 0xC4 && marker != 0xC8 && marker != 0xCC => {
                return Err(RawError::Unsupported(
                    "a JPEG that is not lossless (only SOF3 is decoded)".into(),
                ));
            }
            0xDD => {
                if seg.len() < 2 {
                    return Err(bad("bad restart interval"));
                }
                restart = usize::from(u16::from_be_bytes([seg[0], seg[1]]));
            }
            0xDA => {
                let (width, height, precision, ids) = frame
                    .take()
                    .ok_or_else(|| bad("scan before frame header"))?;
                let ns = usize::from(*seg.first().ok_or_else(|| bad("bad scan header"))?);
                if ns != ids.len() || seg.len() < 1 + 2 * ns + 3 {
                    return Err(RawError::Unsupported(
                        "lossless JPEG with components in separate scans".into(),
                    ));
                }
                let mut comps = Vec::new();
                for c in 0..ns {
                    let id = seg[1 + 2 * c];
                    let table = usize::from(seg[2 + 2 * c] >> 4);
                    if table > 3 || !tables[table].present {
                        return Err(bad("scan uses a missing Huffman table"));
                    }
                    comps.push(Component { id, table });
                }
                // Order components as in the frame (they normally already are).
                if comps.iter().zip(&ids).any(|(c, id)| c.id != *id) {
                    return Err(RawError::Unsupported(
                        "lossless JPEG scan with reordered components".into(),
                    ));
                }
                let predictor = seg[1 + 2 * ns];
                let pt = seg[3 + 2 * ns] & 0x0F;
                if !(1..=7).contains(&predictor) || pt >= precision {
                    return Err(bad("bad predictor or point transform"));
                }
                let total = width
                    .checked_mul(height)
                    .and_then(|v| v.checked_mul(ns))
                    .filter(|&v| v <= max_samples)
                    .ok_or_else(|| RawError::TooBig("lossless JPEG larger than its tile".into()))?;
                let samples = scan(
                    data, pos, width, height, &comps, &tables, precision, predictor, pt, restart,
                    total,
                )?;
                return Ok(Decoded {
                    width,
                    height,
                    components: ns,
                    precision,
                    samples,
                });
            }
            _ => {} // APPn, COM, DNL...: skipped
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn scan(
    data: &[u8],
    pos: usize,
    width: usize,
    height: usize,
    comps: &[Component],
    tables: &[Huffman; 4],
    precision: u8,
    predictor: u8,
    pt: u8,
    restart: usize,
    total: usize,
) -> Result<Vec<u16>, RawError> {
    let nc = comps.len();
    let row_len = width * nc;
    if restart != 0 && !restart.is_multiple_of(width) {
        return Err(RawError::Unsupported(
            "lossless JPEG with restart intervals inside a row".into(),
        ));
    }
    let rows_per_restart = if restart == 0 {
        usize::MAX
    } else {
        restart / width
    };
    let mut out = vec![0u16; total];
    let mut bits = Bits::new(data, pos);
    let initial = 1i32 << (precision - pt - 1);
    let mask = 0xFFFFi32;
    let mut first_line = true;
    for y in 0..height {
        if y > 0 && rows_per_restart != usize::MAX && y % rows_per_restart == 0 {
            bits.restart()?;
            first_line = true;
        }
        let (above, here) = if y == 0 {
            (&[][..], &mut out[0..row_len])
        } else {
            let (a, b) = out.split_at_mut(y * row_len);
            (&a[(y - 1) * row_len..], &mut b[..row_len])
        };
        for x in 0..width {
            for (c, comp) in comps.iter().enumerate() {
                let i = x * nc + c;
                let pred = if first_line {
                    if x == 0 {
                        initial
                    } else {
                        i32::from(here[i - nc])
                    }
                } else if x == 0 {
                    i32::from(above[i])
                } else {
                    let ra = i32::from(here[i - nc]);
                    let rb = i32::from(above[i]);
                    let rc = i32::from(above[i - nc]);
                    match predictor {
                        1 => ra,
                        2 => rb,
                        3 => rc,
                        4 => ra + rb - rc,
                        5 => ra + ((rb - rc) >> 1),
                        6 => rb + ((ra - rc) >> 1),
                        _ => (ra + rb) >> 1,
                    }
                };
                let d = bits.diff(&tables[comp.table])?;
                here[i] = ((pred + d) & mask) as u16;
            }
        }
        first_line = false;
        if bits.exhausted() {
            return Err(bad("the compressed data is cut short"));
        }
    }
    if pt > 0 {
        for v in &mut out {
            *v = v.checked_shl(u32::from(pt)).unwrap_or(0);
        }
    }
    Ok(out)
}
