//! LZF decompression, written from the algorithm's published description (a byte-oriented
//! Lempel-Ziv scheme): a control byte below 32 starts a literal run of `ctrl + 1` bytes; any
//! other control byte is a back reference of `(ctrl >> 5) + 2` bytes (the length is extended by
//! the next byte when the top three bits are all set) at distance
//! `((ctrl & 31) << 8 | next byte) + 1` behind the output position. Used by KRA tile data.

/// Decompresses `src` into exactly `want` bytes. `None` when the stream is damaged, ends early or
/// would produce more than `want` bytes (the output never grows past `want`).
pub(crate) fn decompress(src: &[u8], want: usize) -> Option<Vec<u8>> {
    let mut out: Vec<u8> = Vec::with_capacity(want);
    let mut i = 0usize;
    while i < src.len() {
        let ctrl = usize::from(src[i]);
        i += 1;
        if ctrl < 32 {
            let n = ctrl + 1;
            let lit = src.get(i..i.checked_add(n)?)?;
            if out.len() + n > want {
                return None;
            }
            out.extend_from_slice(lit);
            i += n;
        } else {
            let mut len = ctrl >> 5;
            if len == 7 {
                len += usize::from(*src.get(i)?);
                i += 1;
            }
            let low = usize::from(*src.get(i)?);
            i += 1;
            let dist = (((ctrl & 31) << 8) | low) + 1;
            let len = len + 2;
            if dist > out.len() || out.len() + len > want {
                return None;
            }
            // The copy may overlap its own output (a run), so it goes byte by byte.
            let start = out.len() - dist;
            for k in 0..len {
                let b = out[start + k];
                out.push(b);
            }
        }
    }
    (out.len() == want).then_some(out)
}

/// A simple compressor for tests: finds repeats of at least 3 bytes with a small hash table.
#[cfg(test)]
pub(crate) fn compress(src: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut lit_start = 0usize;
    let mut table = std::collections::HashMap::<[u8; 3], usize>::new();
    let mut i = 0usize;
    let flush = |out: &mut Vec<u8>, from: usize, to: usize| {
        let mut p = from;
        while p < to {
            let n = (to - p).min(32);
            out.push((n - 1) as u8);
            out.extend_from_slice(&src[p..p + n]);
            p += n;
        }
    };
    while i + 3 <= src.len() {
        let key = [src[i], src[i + 1], src[i + 2]];
        let cand = table.insert(key, i);
        if let Some(c) = cand
            && i - c <= 8192
        {
            let mut len = 3;
            while i + len < src.len() && len < 264 && src[c + len] == src[i + len] {
                len += 1;
            }
            flush(&mut out, lit_start, i);
            let dist = i - c - 1;
            let l = len - 2;
            if l < 7 {
                out.push(((l << 5) | (dist >> 8)) as u8);
            } else {
                out.push(((7 << 5) | (dist >> 8)) as u8);
                out.push((l - 7) as u8);
            }
            out.push((dist & 255) as u8);
            i += len;
            lit_start = i;
            continue;
        }
        i += 1;
    }
    flush(&mut out, lit_start, src.len());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literals_and_runs_round_trip() {
        let mut data = Vec::new();
        for i in 0..5000u32 {
            data.push((i % 7) as u8);
            data.push((i / 40) as u8);
        }
        data.extend(std::iter::repeat_n(9u8, 1000));
        let packed = compress(&data);
        assert!(packed.len() < data.len());
        assert_eq!(decompress(&packed, data.len()).unwrap(), data);
    }

    #[test]
    fn a_known_stream_decodes() {
        // "abc" literal, then a copy of 5 bytes at distance 3 (overlapping): "abcabcab".
        let s = [2, b'a', b'b', b'c', 3 << 5, 2];
        assert_eq!(decompress(&s, 8).unwrap(), b"abcabcab");
    }

    #[test]
    fn damaged_streams_are_refused() {
        // Back reference before the start.
        assert!(decompress(&[1 << 5, 5], 3).is_none());
        // Literal run longer than the data.
        assert!(decompress(&[10, 1, 2], 11).is_none());
        // Output would pass the wanted size.
        assert!(decompress(&[3, 1, 2, 3, 4], 2).is_none());
        // Ends too early.
        assert!(decompress(&[1, 1, 2], 5).is_none());
        // Truncated extended length.
        assert!(decompress(&[0, 1, 7 << 5], 10).is_none());
    }

    #[test]
    fn random_bytes_never_panic_or_overrun() {
        let mut x = 0x1234_5678u32;
        for _ in 0..2000 {
            let mut v = Vec::new();
            for _ in 0..64 {
                x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                v.push((x >> 24) as u8);
            }
            let _ = decompress(&v, 4096);
        }
    }
}
