//! Reads the embedded ICC profile (tag 34675) of a TIFF file directly. The `image` crate's
//! decoder does not return profiles stored the way most writers (including its own encoder)
//! store them, so profiles in TIFF files would be silently ignored without this.
//!
//! Classic TIFF only (not BigTIFF), first image only. All reads are bounds-checked.

const TAG_ICC: u16 = 34675;
const TYPE_BYTE: u16 = 1;
const TYPE_UNDEFINED: u16 = 7;

struct Reader<'a> {
    bytes: &'a [u8],
    little: bool,
}

impl Reader<'_> {
    fn u16(&self, at: usize) -> Option<u16> {
        let b = self.bytes.get(at..at.checked_add(2)?)?;
        Some(if self.little {
            u16::from_le_bytes([b[0], b[1]])
        } else {
            u16::from_be_bytes([b[0], b[1]])
        })
    }

    fn u32(&self, at: usize) -> Option<u32> {
        let b = self.bytes.get(at..at.checked_add(4)?)?;
        Some(if self.little {
            u32::from_le_bytes([b[0], b[1], b[2], b[3]])
        } else {
            u32::from_be_bytes([b[0], b[1], b[2], b[3]])
        })
    }
}

/// The ICC profile stored in a TIFF file's first image, if any (from bytes in memory; the
/// program reads files with [`icc_profile_file`], this is the reference its tests compare with).
#[cfg(test)]
pub fn icc_profile(bytes: &[u8]) -> Option<Vec<u8>> {
    let little = match bytes.get(..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let r = Reader { bytes, little };
    if r.u16(2)? != 42 {
        return None; // not classic TIFF
    }
    let ifd = r.u32(4)? as usize;
    let entries = r.u16(ifd)? as usize;
    for i in 0..entries {
        let e = ifd.checked_add(2)?.checked_add(i.checked_mul(12)?)?;
        if r.u16(e)? != TAG_ICC {
            continue;
        }
        let kind = r.u16(e + 2)?;
        let count = r.u32(e + 4)? as usize;
        if kind != TYPE_BYTE && kind != TYPE_UNDEFINED {
            return None;
        }
        // Up to four bytes live in the entry itself, longer data at the given offset.
        let data = if count <= 4 {
            bytes.get(e + 8..e + 8 + count)?
        } else {
            let at = r.u32(e + 8)? as usize;
            bytes.get(at..at.checked_add(count)?)?
        };
        return Some(data.to_vec());
    }
    None
}

/// The ICC profile of a TIFF file on the disk, read with a few small reads (the header, the first
/// directory and the profile itself, at most `MAX_PROFILE_BYTES`), never the whole file: TIFF
/// files can be gigabytes.
pub fn icc_profile_file(path: &std::path::Path) -> Option<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let mut head = [0u8; 8];
    f.read_exact(&mut head).ok()?;
    let r = Reader {
        bytes: &head,
        little: match &head[..2] {
            b"II" => true,
            b"MM" => false,
            _ => return None,
        },
    };
    if r.u16(2)? != 42 {
        return None;
    }
    let ifd = u64::from(r.u32(4)?);
    let little = r.little;
    let mut read_at = |at: u64, n: usize| -> Option<Vec<u8>> {
        if at.checked_add(n as u64)? > len {
            return None;
        }
        f.seek(SeekFrom::Start(at)).ok()?;
        let mut b = vec![0u8; n];
        f.read_exact(&mut b).ok()?;
        Some(b)
    };
    let count = read_at(ifd, 2)?;
    let entries = Reader {
        bytes: &count,
        little,
    }
    .u16(0)? as usize;
    let table = read_at(ifd + 2, entries * 12)?;
    let t = Reader {
        bytes: &table,
        little,
    };
    for i in 0..entries {
        let e = i * 12;
        if t.u16(e)? != TAG_ICC {
            continue;
        }
        let kind = t.u16(e + 2)?;
        let n = t.u32(e + 4)? as usize;
        if kind != TYPE_BYTE && kind != TYPE_UNDEFINED {
            return None;
        }
        if n <= 4 {
            return table.get(e + 8..e + 8 + n).map(<[u8]>::to_vec);
        }
        if n > nvp_core::colour::MAX_PROFILE_BYTES {
            return None;
        }
        return read_at(u64::from(t.u32(e + 8)?), n);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_reader_finds_the_same_profile_without_reading_everything() {
        use image::{ExtendedColorType, ImageEncoder};
        let icc = nvp_color::icc::Profile::AdobeRgb.icc_bytes().unwrap();
        let mut out = std::io::Cursor::new(Vec::new());
        let mut enc = image::codecs::tiff::TiffEncoder::new(&mut out);
        enc.set_icc_profile(icc.clone()).unwrap();
        enc.write_image(&[1, 2, 3, 255], 1, 1, ExtendedColorType::Rgba8)
            .unwrap();
        let good = out.into_inner();
        let path = std::env::temp_dir().join(format!("nvp-tiff-icc-{}.tif", std::process::id()));
        std::fs::write(&path, &good).unwrap();
        assert_eq!(icc_profile_file(&path), Some(icc));
        // Every truncation and a profile claimed bigger than allowed give None, not a panic.
        for n in 0..good.len() {
            std::fs::write(&path, &good[..n]).unwrap();
            let _ = icc_profile_file(&path);
        }
        let mut t = b"MM\x00\x2A\x00\x00\x00\x08".to_vec();
        t.extend_from_slice(&[0, 1]);
        t.extend_from_slice(&TAG_ICC.to_be_bytes());
        t.extend_from_slice(&TYPE_UNDEFINED.to_be_bytes());
        t.extend_from_slice(&u32::MAX.to_be_bytes());
        t.extend_from_slice(&[0, 0, 0, 8]);
        std::fs::write(&path, &t).unwrap();
        assert_eq!(icc_profile_file(&path), None);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn finds_the_profile_in_files_written_by_this_program() {
        use image::{ExtendedColorType, ImageEncoder};
        let icc = nvp_color::icc::Profile::AdobeRgb.icc_bytes().unwrap();
        let mut out = std::io::Cursor::new(Vec::new());
        let mut enc = image::codecs::tiff::TiffEncoder::new(&mut out);
        enc.set_icc_profile(icc.clone()).unwrap();
        enc.write_image(&[1, 2, 3, 255], 1, 1, ExtendedColorType::Rgba8)
            .unwrap();
        assert_eq!(icc_profile(out.get_ref()), Some(icc));
    }

    #[test]
    fn handles_big_endian_inline_values_and_missing_tags() {
        // Minimal big-endian TIFF with one IFD entry: ICC, UNDEFINED, 3 bytes inline.
        let mut t = b"MM\x00\x2A\x00\x00\x00\x08".to_vec();
        t.extend_from_slice(&[0, 1]); // one entry
        t.extend_from_slice(&TAG_ICC.to_be_bytes());
        t.extend_from_slice(&TYPE_UNDEFINED.to_be_bytes());
        t.extend_from_slice(&3u32.to_be_bytes());
        t.extend_from_slice(&[7, 8, 9, 0]);
        assert_eq!(icc_profile(&t), Some(vec![7, 8, 9]));

        // Same file without the tag, wrong magic, BigTIFF, empty.
        let mut other = t.clone();
        other[10] = 0x01; // tag 0x01xx instead of 34675
        assert_eq!(icc_profile(&other), None);
        assert_eq!(icc_profile(b"GIF89a"), None);
        assert_eq!(icc_profile(b"II\x2B\x00\x08\x00\x00\x00"), None);
        assert_eq!(icc_profile(&[]), None);
    }

    #[test]
    fn hostile_offsets_and_truncations_give_none_not_a_panic() {
        let icc = nvp_color::icc::Profile::Srgb.icc_bytes().unwrap();
        let mut out = std::io::Cursor::new(Vec::new());
        {
            use image::{ExtendedColorType, ImageEncoder};
            let mut enc = image::codecs::tiff::TiffEncoder::new(&mut out);
            enc.set_icc_profile(icc).unwrap();
            enc.write_image(&[1, 2, 3, 255], 1, 1, ExtendedColorType::Rgba8)
                .unwrap();
        }
        let good = out.into_inner();
        for n in 0..good.len() {
            let _ = icc_profile(&good[..n]);
        }
        for i in 0..good.len().min(300) {
            let mut copy = good.clone();
            copy[i] = 0xFF;
            let _ = icc_profile(&copy);
        }
        // An IFD offset and a profile offset pointing far outside the file.
        let mut copy = good.clone();
        copy[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(icc_profile(&copy), None);
    }
}
