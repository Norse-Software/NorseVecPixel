//! Annex B to MP4 sample conversion and the `avcC` / `hvcC` / `av1C` records for NVENC output.

use super::Codec;

pub enum Config {
    Avc(Vec<u8>),
    Hevc(Vec<u8>),
    Av1(Vec<u8>),
}

/// Splits an Annex B stream (00 00 01 / 00 00 00 01 start codes) into NAL units without the start codes.
pub fn split_annexb(d: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= d.len() {
        if d[i] == 0 && d[i + 1] == 0 && d[i + 2] == 1 {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut out = Vec::new();
    for (k, &s) in starts.iter().enumerate() {
        let mut e = starts.get(k + 1).map_or(d.len(), |n| n - 3);
        while e > s && d[e - 1] == 0 {
            e -= 1; // trailing zero bytes belong to the next start code (4-byte form) or padding
        }
        if e > s {
            out.push(&d[s..e]);
        }
    }
    out
}

fn leb128(d: &[u8]) -> Option<(usize, usize)> {
    let mut v = 0usize;
    for (i, b) in d.iter().take(8).enumerate() {
        v |= usize::from(b & 0x7f) << (7 * i);
        if b & 0x80 == 0 {
            return Some((v, i + 1));
        }
    }
    None
}

/// Splits a low-overhead AV1 stream (OBUs with size fields) into (type, whole OBU bytes).
pub fn split_obus(d: &[u8]) -> Vec<(u8, &[u8])> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < d.len() {
        let h = d[i];
        let kind = (h >> 3) & 15;
        let ext = (h >> 2) & 1;
        let has_size = (h >> 1) & 1;
        let hl = 1 + usize::from(ext);
        if has_size == 0 {
            out.push((kind, &d[i..]));
            break;
        }
        let Some((sz, n)) = d.get(i + hl..).and_then(leb128) else {
            break;
        };
        let end = i + hl + n + sz;
        if end > d.len() {
            break;
        }
        out.push((kind, &d[i..end]));
        i = end;
    }
    out
}

/// One encoded frame from NVENC to an MP4 sample: length-prefixed NAL units without parameter sets and delimiters (H.264/HEVC),
/// or OBUs without temporal delimiters (AV1).
pub fn to_sample(codec: Codec, data: &[u8]) -> Vec<u8> {
    match codec {
        Codec::Av1 => strip_temporal_delimiters(data),
        Codec::H264 | Codec::Hevc => {
            let mut out = Vec::with_capacity(data.len());
            for nal in split_annexb(data) {
                let kind = match codec {
                    Codec::H264 => nal[0] & 0x1f,
                    _ => (nal[0] >> 1) & 0x3f,
                };
                let skip = match codec {
                    Codec::H264 => matches!(kind, 7..=9),
                    _ => matches!(kind, 32..=35),
                };
                if !skip {
                    out.extend_from_slice(&(nal.len() as u32).to_be_bytes());
                    out.extend_from_slice(nal);
                }
            }
            out
        }
    }
}

/// AV1 in MP4 leaves the temporal delimiters out (ISO/IEC 14496-12 AV1 binding); the rest of the OBUs stay as they are.
pub fn strip_temporal_delimiters(data: &[u8]) -> Vec<u8> {
    let obus = split_obus(data);
    if obus.is_empty() {
        return data.to_vec();
    }
    let mut out = Vec::with_capacity(data.len());
    for (kind, bytes) in obus {
        if kind != 2 {
            out.extend_from_slice(bytes);
        }
    }
    out
}

fn unescape(d: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(d.len());
    let mut zeros = 0;
    for &b in d {
        if zeros >= 2 && b == 3 {
            zeros = 0;
            continue;
        }
        zeros = if b == 0 { zeros + 1 } else { 0 };
        out.push(b);
    }
    out
}

/// The configuration record for the codec from NVENC's sequence parameter payload.
pub fn config(codec: Codec, headers: &[u8], bit_depth: u8) -> Result<Config, String> {
    match codec {
        Codec::H264 => {
            let nals = split_annexb(headers);
            let sps = nals
                .iter()
                .find(|n| n[0] & 0x1f == 7)
                .ok_or("NVENC gave no H.264 SPS")?;
            let pps = nals
                .iter()
                .find(|n| n[0] & 0x1f == 8)
                .ok_or("NVENC gave no H.264 PPS")?;
            if sps.len() < 4 {
                return Err("H.264 SPS too short".into());
            }
            let mut v = vec![1, sps[1], sps[2], sps[3], 0xff, 0xe1];
            v.extend_from_slice(&(sps.len() as u16).to_be_bytes());
            v.extend_from_slice(sps);
            v.push(1);
            v.extend_from_slice(&(pps.len() as u16).to_be_bytes());
            v.extend_from_slice(pps);
            Ok(Config::Avc(v))
        }
        Codec::Hevc => {
            let nals = split_annexb(headers);
            let find = |t: u8| nals.iter().find(|n| (n[0] >> 1) & 0x3f == t).copied();
            let (vps, sps, pps) = (
                find(32).ok_or("no HEVC VPS")?,
                find(33).ok_or("no HEVC SPS")?,
                find(34).ok_or("no HEVC PPS")?,
            );
            let rbsp = unescape(sps.get(2..).unwrap_or(&[]));
            if rbsp.len() < 13 {
                return Err("HEVC SPS too short".into());
            }
            // rbsp[0]: vps id, max sub layers, nesting flag; then profile_tier_level: 1 + 4 + 6 + 1 bytes.
            let ptl = &rbsp[1..13];
            let nested = (rbsp[0] & 1) << 2;
            let mut v = vec![1];
            v.extend_from_slice(&ptl[..11]); // space/tier/profile, 4 bytes of compatibility flags, 6 bytes of constraint flags
            v.push(ptl[11]); // level
            v.extend_from_slice(&[0xf0, 0x00]); // min spatial segmentation
            v.push(0xfc); // parallelism type
            v.push(0xfd); // chroma format 4:2:0
            v.push(0xf8 | (bit_depth - 8));
            v.push(0xf8 | (bit_depth - 8));
            v.extend_from_slice(&[0, 0]); // average frame rate
            v.push((1 << 3) | nested | 3); // one temporal layer, length size 4
            v.push(3);
            for (t, n) in [(32u8, vps), (33, sps), (34, pps)] {
                v.push(0x80 | t);
                v.extend_from_slice(&1u16.to_be_bytes());
                v.extend_from_slice(&(n.len() as u16).to_be_bytes());
                v.extend_from_slice(n);
            }
            Ok(Config::Hevc(v))
        }
        Codec::Av1 => {
            let obus = split_obus(headers);
            let seq = obus
                .iter()
                .find(|(k, _)| *k == 1)
                .map(|(_, b)| *b)
                .ok_or("NVENC gave no AV1 sequence header")?;
            let hl = 1 + usize::from((seq[0] >> 2) & 1);
            let (_, n) = leb128(&seq[hl..]).ok_or("bad AV1 sequence header")?;
            let payload = &seq[hl + n..];
            let (profile, level, tier) = parse_seq_header(payload);
            let high = u8::from(bit_depth > 8);
            let mut v = vec![
                0x81,
                (profile << 5) | level,
                (tier << 7) | (high << 6) | (1 << 3) | (1 << 2),
            ];
            v.push(0);
            v.extend_from_slice(seq);
            Ok(Config::Av1(v))
        }
    }
}

/// (seq_profile, seq_level_idx_0, seq_tier_0) from a sequence header OBU payload without timing info; sane defaults otherwise.
fn parse_seq_header(p: &[u8]) -> (u8, u8, u8) {
    let mut bits = BitReader { d: p, pos: 0 };
    let profile = bits.read(3) as u8;
    let _still = bits.read(1);
    let reduced = bits.read(1);
    if reduced == 1 {
        let level = bits.read(5) as u8;
        return (profile, level, 0);
    }
    let timing = bits.read(1);
    if timing == 1 {
        return (profile, 13, 0);
    }
    let _initial_display_delay_present = bits.read(1);
    let _cnt = bits.read(5);
    let _idc = bits.read(12);
    let level = bits.read(5) as u8;
    let tier = if level > 7 { bits.read(1) as u8 } else { 0 };
    (profile, level, tier)
}

struct BitReader<'a> {
    d: &'a [u8],
    pos: usize,
}

impl BitReader<'_> {
    fn read(&mut self, n: usize) -> u32 {
        let mut v = 0;
        for _ in 0..n {
            let byte = self.d.get(self.pos / 8).copied().unwrap_or(0);
            v = (v << 1) | u32::from((byte >> (7 - self.pos % 8)) & 1);
            self.pos += 1;
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn annexb_to_sample() {
        let d = [
            0, 0, 0, 1, 0x67, 1, 2, 0, 0, 1, 0x68, 3, 0, 0, 0, 1, 0x65, 9, 9, 9,
        ];
        assert_eq!(split_annexb(&d).len(), 3);
        let s = to_sample(Codec::H264, &d);
        assert_eq!(s, vec![0, 0, 0, 4, 0x65, 9, 9, 9]);
    }

    #[test]
    fn temporal_delimiter_is_removed() {
        // TD (type 2, has_size, size 0), then a padding-like OBU type 15 with 2 bytes of payload
        let d = [0x12, 0x00, 0x7a, 0x02, 0xaa, 0xbb];
        assert_eq!(strip_temporal_delimiters(&d), vec![0x7a, 0x02, 0xaa, 0xbb]);
    }

    #[test]
    fn av1_config_from_rav1e_style_header() {
        // profile 0, not still, not reduced, no timing, no display delay, 1 op: idc 0, level 8, tier 0 ...
        let mut p = BitWriter::default();
        p.w(0, 3);
        p.w(0, 1);
        p.w(0, 1);
        p.w(0, 1);
        p.w(0, 1);
        p.w(0, 5);
        p.w(0, 12);
        p.w(8, 5);
        p.w(0, 1);
        assert_eq!(parse_seq_header(&p.0), (0, 8, 0));
    }

    #[derive(Default)]
    struct BitWriter(Vec<u8>, usize);
    impl BitWriter {
        fn w(&mut self, v: u32, n: usize) {
            for i in (0..n).rev() {
                if self.1.is_multiple_of(8) {
                    self.0.push(0);
                }
                let last = self.0.len() - 1;
                self.0[last] |= (((v >> i) & 1) as u8) << (7 - self.1 % 8);
                self.1 += 1;
            }
        }
    }
}
