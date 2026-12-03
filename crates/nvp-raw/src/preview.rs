//! Embedded JPEG previews of TIFF-based RAW files.
//!
//! Cameras store one or more ordinary (baseline or progressive) JPEG pictures next to the sensor
//! data: through JPEGInterchangeFormat/Length (tags 513/514) in some directory, as the single
//! strip of a JPEG-compressed directory, or (Panasonic) in tag 46. The largest one wins.

use crate::tiff::Tiff;

/// An embedded JPEG picture (not decoded here; the program has a JPEG reader).
#[derive(Clone, Debug, PartialEq)]
pub struct Preview {
    pub jpeg: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// The file's orientation 1..8, which applies to the preview as well.
    pub orientation: u8,
}

/// Where a preview lies in the file.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Found {
    pub start: usize,
    pub len: usize,
    pub width: u32,
    pub height: u32,
}

/// The largest embedded preview of a RAW file, if any.
pub fn extract_preview(data: &[u8]) -> Option<Preview> {
    let t = Tiff::parse(data).ok()?;
    let f = find_preview(&t)?;
    let orientation = t
        .uint(&t.ifds[0], 274)
        .filter(|o| (1..=8).contains(o))
        .unwrap_or(1) as u8;
    Some(Preview {
        jpeg: data.get(f.start..f.start + f.len)?.to_vec(),
        width: f.width,
        height: f.height,
        orientation,
    })
}

pub(crate) fn find_preview(t: &Tiff) -> Option<Found> {
    let mut best: Option<Found> = None;
    let mut consider = |start: usize, len: usize| {
        let bytes = t.data.get(start..start.checked_add(len)?)?;
        let (w, h) = jpeg_size(bytes)?;
        let f = Found {
            start,
            len,
            width: w,
            height: h,
        };
        if best
            .is_none_or(|b| u64::from(b.width) * u64::from(b.height) < u64::from(w) * u64::from(h))
        {
            best = Some(f);
        }
        Some(())
    };
    for ifd in &t.ifds {
        if let (Some(o), Some(l)) = (t.uint(ifd, 513), t.uint(ifd, 514)) {
            consider(o as usize, l as usize);
        }
        if matches!(t.uint(ifd, 259), Some(6 | 7))
            && let (Some(o), Some(l)) = (t.uints(ifd, 273), t.uints(ifd, 279))
            && o.len() == 1
            && l.len() == 1
        {
            consider(o[0] as usize, l[0] as usize);
        }
        if let Some(e) = ifd.get(46)
            && e.typ == 7
        {
            consider(e.offset, e.count as usize);
        }
    }
    best
}

/// The size of a baseline, extended or progressive JPEG (lossless and others give `None`).
pub(crate) fn jpeg_size(b: &[u8]) -> Option<(u32, u32)> {
    if b.len() < 4 || b[0] != 0xFF || b[1] != 0xD8 {
        return None;
    }
    let mut p = 2;
    for _ in 0..256 {
        while *b.get(p)? != 0xFF {
            p += 1;
        }
        while *b.get(p)? == 0xFF {
            p += 1;
        }
        let m = *b.get(p)?;
        p += 1;
        if m == 0xD8 || (0xD0..=0xD7).contains(&m) || m == 0x01 {
            continue;
        }
        if m == 0xD9 || m == 0xDA {
            return None;
        }
        let len = usize::from(u16::from_be_bytes([*b.get(p)?, *b.get(p + 1)?]));
        if len < 2 {
            return None;
        }
        if matches!(m, 0xC0..=0xC2) {
            let s = b.get(p + 2..p + 7)?;
            let h = u32::from(u16::from_be_bytes([s[1], s[2]]));
            let w = u32::from(u16::from_be_bytes([s[3], s[4]]));
            return (w > 0 && h > 0).then_some((w, h));
        }
        if (0xC3..=0xCF).contains(&m) && m != 0xC4 && m != 0xC8 && m != 0xCC {
            return None; // lossless or arithmetic: sensor data, not a preview
        }
        p += len;
    }
    None
}
