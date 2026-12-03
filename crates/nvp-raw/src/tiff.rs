//! A small, defensive TIFF structure reader (TIFF 6.0 section 2, TIFF/EP, DNG).
//!
//! It only knows the container: the header, image file directories (IFDs) and the values of
//! their entries. Every offset and count is checked against the file before it is used, the
//! number of directories and entries is capped, and a directory is never read twice (loops).

use crate::RawError;

/// Byte order of the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    Little,
    Big,
}

/// At most this many directories are read from one file (main chain, sub-IFDs, EXIF).
const MAX_IFDS: usize = 64;
/// At most this many entries per directory.
const MAX_ENTRIES: usize = 1000;
/// Values with more items than this are refused (no tag we need is that long).
pub const MAX_VALUES: usize = 1 << 24;

/// One entry of a directory. `data` is where the value lives in the file.
#[derive(Clone, Debug)]
pub struct Entry {
    pub tag: u16,
    pub typ: u16,
    pub count: u32,
    /// Offset of the value bytes in the file (inline values point into the entry itself).
    pub offset: usize,
}

/// One image file directory.
#[derive(Clone, Debug, Default)]
pub struct Ifd {
    /// Where the directory was found (for loop detection and debugging).
    pub at: usize,
    pub entries: Vec<Entry>,
    /// How it was reached: 0 = main chain, 1 = sub-IFD / EXIF of a main one, ...
    pub depth: u8,
    /// True for the EXIF directory.
    pub exif: bool,
}

/// A parsed TIFF container over the whole file in memory.
pub struct Tiff<'a> {
    pub data: &'a [u8],
    pub order: Order,
    /// The second header word: 42 for TIFF, other values for some camera variants.
    pub magic: u16,
    pub ifds: Vec<Ifd>,
}

/// Size in bytes of one value of a TIFF field type (0 = unknown type).
pub fn type_size(typ: u16) -> usize {
    match typ {
        1 | 2 | 6 | 7 => 1,
        3 | 8 => 2,
        4 | 9 | 11 | 13 => 4,
        5 | 10 | 12 => 8,
        _ => 0,
    }
}

impl<'a> Tiff<'a> {
    /// Reads the header and walks every directory reachable from it.
    pub fn parse(data: &'a [u8]) -> Result<Tiff<'a>, RawError> {
        if data.len() < 8 {
            return Err(RawError::NotTiff);
        }
        let order = match &data[0..2] {
            b"II" => Order::Little,
            b"MM" => Order::Big,
            _ => return Err(RawError::NotTiff),
        };
        let mut t = Tiff {
            data,
            order,
            magic: 0,
            ifds: Vec::new(),
        };
        t.magic = t.u16_at(2).ok_or(RawError::NotTiff)?;
        // 42 = TIFF; 0x4F52 / 0x5352 = Olympus ORF; 0x55 = Panasonic RW2.
        if !matches!(t.magic, 42 | 0x4F52 | 0x5352 | 0x55) {
            return Err(RawError::NotTiff);
        }
        let first = t.u32_at(4).ok_or(RawError::NotTiff)? as usize;
        let mut seen = Vec::new();
        // The main chain.
        let mut next = first;
        let mut main = Vec::new();
        while next != 0 && t.ifds.len() < MAX_IFDS {
            match t.read_ifd(next, 0, false, &mut seen) {
                Some((ifd, n)) => {
                    main.push(t.ifds.len());
                    t.ifds.push(ifd);
                    next = n;
                }
                None => break,
            }
        }
        if t.ifds.is_empty() {
            return Err(RawError::Damaged(
                "the file has no readable image directory".into(),
            ));
        }
        // Sub-IFDs (330) and the EXIF directory (34665), breadth first, two levels deep.
        let mut i = 0;
        while i < t.ifds.len() && t.ifds.len() < MAX_IFDS {
            let depth = t.ifds[i].depth;
            if depth < 2 {
                let mut children = Vec::new();
                if let Some(e) = t.ifds[i].get(330) {
                    // Never more offsets than directories we would follow anyway.
                    children.extend(
                        t.u32s_first(e, MAX_IFDS)
                            .unwrap_or_default()
                            .into_iter()
                            .map(|o| (o, false)),
                    );
                }
                if let Some(e) = t.ifds[i].get(34665) {
                    children.extend(
                        t.u32s(e)
                            .unwrap_or_default()
                            .into_iter()
                            .take(1)
                            .map(|o| (o, true)),
                    );
                }
                for (off, exif) in children {
                    if t.ifds.len() >= MAX_IFDS {
                        break;
                    }
                    if let Some((ifd, _)) = t.read_ifd(off as usize, depth + 1, exif, &mut seen) {
                        t.ifds.push(ifd);
                    }
                }
            }
            i += 1;
        }
        Ok(t)
    }

    fn read_ifd(
        &self,
        at: usize,
        depth: u8,
        exif: bool,
        seen: &mut Vec<usize>,
    ) -> Option<(Ifd, usize)> {
        if seen.contains(&at) {
            return None;
        }
        seen.push(at);
        let n = self.u16_at(at)? as usize;
        if n == 0 || n > MAX_ENTRIES {
            return None;
        }
        let end = at.checked_add(2)?.checked_add(n.checked_mul(12)?)?;
        if end > self.data.len() {
            return None;
        }
        let mut entries = Vec::with_capacity(n);
        for k in 0..n {
            let e = at + 2 + k * 12;
            let tag = self.u16_at(e)?;
            let typ = self.u16_at(e + 2)?;
            let count = self.u32_at(e + 4)?;
            let size = type_size(typ);
            if size == 0 {
                continue; // unknown type: skip the entry
            }
            let len = (count as usize).checked_mul(size)?;
            let offset = if len <= 4 {
                e + 8
            } else {
                self.u32_at(e + 8)? as usize
            };
            if offset.checked_add(len).is_none_or(|x| x > self.data.len()) {
                continue; // value outside the file: ignored, as if absent
            }
            entries.push(Entry {
                tag,
                typ,
                count,
                offset,
            });
        }
        let next = self.u32_at(end).unwrap_or(0) as usize;
        Some((
            Ifd {
                at,
                entries,
                depth,
                exif,
            },
            next,
        ))
    }

    pub fn u16_at(&self, at: usize) -> Option<u16> {
        let b = self.data.get(at..at.checked_add(2)?)?;
        Some(match self.order {
            Order::Little => u16::from_le_bytes([b[0], b[1]]),
            Order::Big => u16::from_be_bytes([b[0], b[1]]),
        })
    }

    pub fn u32_at(&self, at: usize) -> Option<u32> {
        let b = self.data.get(at..at.checked_add(4)?)?;
        Some(match self.order {
            Order::Little => u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            Order::Big => u32::from_be_bytes([b[0], b[1], b[2], b[3]]),
        })
    }

    fn u64_at(&self, at: usize) -> Option<u64> {
        let b = self.data.get(at..at.checked_add(8)?)?;
        let mut a = [0u8; 8];
        a.copy_from_slice(b);
        Some(match self.order {
            Order::Little => u64::from_le_bytes(a),
            Order::Big => u64::from_be_bytes(a),
        })
    }

    /// The raw value bytes of an entry.
    pub fn bytes(&self, e: &Entry) -> &'a [u8] {
        let len = e.count as usize * type_size(e.typ);
        self.data.get(e.offset..e.offset + len).unwrap_or(&[])
    }

    /// Integer values (BYTE, SHORT, LONG, IFD and their signed forms as unsigned bit patterns).
    pub fn u32s(&self, e: &Entry) -> Option<Vec<u32>> {
        let n = e.count as usize;
        if n > MAX_VALUES {
            return None;
        }
        self.u32s_first(e, n)
    }

    /// The first `max` values of `e` (all of them when there are fewer).
    pub fn u32s_first(&self, e: &Entry, max: usize) -> Option<Vec<u32>> {
        let n = (e.count as usize).min(max);
        let mut out = Vec::with_capacity(n.min(4096));
        for i in 0..n {
            let v = match e.typ {
                1 | 6 | 7 => u32::from(*self.data.get(e.offset + i)?),
                3 | 8 => u32::from(self.u16_at(e.offset + 2 * i)?),
                4 | 9 | 13 => self.u32_at(e.offset + 4 * i)?,
                _ => return None,
            };
            out.push(v);
        }
        Some(out)
    }

    /// Numbers of any numeric type as f64 (rationals divided out; a zero denominator gives 0).
    pub fn f64s(&self, e: &Entry) -> Option<Vec<f64>> {
        let n = e.count as usize;
        if n > MAX_VALUES {
            return None;
        }
        let mut out = Vec::with_capacity(n.min(4096));
        for i in 0..n {
            let v = match e.typ {
                1 | 7 => f64::from(*self.data.get(e.offset + i)?),
                6 => f64::from(*self.data.get(e.offset + i)? as i8),
                3 => f64::from(self.u16_at(e.offset + 2 * i)?),
                8 => f64::from(self.u16_at(e.offset + 2 * i)? as i16),
                4 | 13 => f64::from(self.u32_at(e.offset + 4 * i)?),
                9 => f64::from(self.u32_at(e.offset + 4 * i)? as i32),
                5 => {
                    let a = f64::from(self.u32_at(e.offset + 8 * i)?);
                    let b = f64::from(self.u32_at(e.offset + 8 * i + 4)?);
                    if b == 0.0 { 0.0 } else { a / b }
                }
                10 => {
                    let a = f64::from(self.u32_at(e.offset + 8 * i)? as i32);
                    let b = f64::from(self.u32_at(e.offset + 8 * i + 4)? as i32);
                    if b == 0.0 { 0.0 } else { a / b }
                }
                11 => f64::from(f32::from_bits(self.u32_at(e.offset + 4 * i)?)),
                12 => f64::from_bits(self.u64_at(e.offset + 8 * i)?),
                _ => return None,
            };
            out.push(if v.is_finite() { v } else { 0.0 });
        }
        Some(out)
    }

    /// An ASCII value without the trailing NULs, at most 256 characters, control characters dropped.
    pub fn ascii(&self, e: &Entry) -> Option<String> {
        if e.typ != 2 && e.typ != 1 && e.typ != 7 {
            return None;
        }
        let b = self.bytes(e);
        let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
        let s: String = String::from_utf8_lossy(&b[..end.min(256)])
            .chars()
            .filter(|c| !c.is_control())
            .collect();
        let s = s.trim().to_string();
        if s.is_empty() { None } else { Some(s) }
    }
}

impl Ifd {
    pub fn get(&self, tag: u16) -> Option<&Entry> {
        self.entries.iter().find(|e| e.tag == tag)
    }
}

impl Tiff<'_> {
    /// The first integer of a tag in a directory.
    pub fn uint(&self, ifd: &Ifd, tag: u16) -> Option<u32> {
        let e = ifd.get(tag)?;
        if e.count == 0 {
            return None;
        }
        self.u32s(&Entry {
            count: 1,
            ..e.clone()
        })?
        .first()
        .copied()
    }

    /// All numbers of a tag in a directory.
    pub fn nums(&self, ifd: &Ifd, tag: u16) -> Option<Vec<f64>> {
        self.f64s(ifd.get(tag)?)
    }

    /// All integers of a tag in a directory.
    pub fn uints(&self, ifd: &Ifd, tag: u16) -> Option<Vec<u32>> {
        self.u32s(ifd.get(tag)?)
    }

    /// A text tag in a directory.
    pub fn text(&self, ifd: &Ifd, tag: u16) -> Option<String> {
        self.ascii(ifd.get(tag)?)
    }

    /// The first value of `tag` found in any directory (main ones first).
    pub fn find_uint(&self, tag: u16) -> Option<u32> {
        self.ifds.iter().find_map(|i| self.uint(i, tag))
    }

    pub fn find_nums(&self, tag: u16) -> Option<Vec<f64>> {
        self.ifds.iter().find_map(|i| self.nums(i, tag))
    }

    pub fn find_text(&self, tag: u16) -> Option<String> {
        self.ifds.iter().find_map(|i| self.text(i, tag))
    }
}
