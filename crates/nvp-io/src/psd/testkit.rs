//! A small PSD builder for the tests: writes exactly the structures of the public file format
//! specification, with the compression, bit depth and colour mode chosen by the test. It is
//! written separately from the reader (and the exporter) so the tests are not circular.

use super::write::rle_channel;

pub fn be16(v: &mut Vec<u8>, x: u16) {
    v.extend_from_slice(&x.to_be_bytes());
}
pub fn be32(v: &mut Vec<u8>, x: u32) {
    v.extend_from_slice(&x.to_be_bytes());
}

/// Encodes one plane of `w` x `h` samples of `bps` bytes with the given compression
/// (0 raw, 1 RLE, 2 ZIP, 3 ZIP with prediction), marker included.
pub fn encode_plane(plane: &[u8], w: usize, h: usize, bps: usize, compression: u16) -> Vec<u8> {
    match compression {
        0 => {
            let mut out = vec![0, 0];
            out.extend_from_slice(plane);
            out
        }
        1 => rle_channel(plane, w, h, bps),
        2 => {
            let mut out = vec![0, 2];
            out.extend(miniz_oxide::deflate::compress_to_vec_zlib(plane, 6));
            out
        }
        _ => {
            let row = w * bps;
            let mut data = plane.to_vec();
            for r in data.chunks_exact_mut(row.max(1)) {
                match bps {
                    1 => {
                        for i in (1..r.len()).rev() {
                            r[i] = r[i].wrapping_sub(r[i - 1]);
                        }
                    }
                    2 => {
                        let v: Vec<u16> = r
                            .as_chunks::<2>()
                            .0
                            .iter()
                            .map(|p| u16::from_be_bytes(*p))
                            .collect();
                        for (i, p) in r.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                            let d = if i == 0 {
                                v[0]
                            } else {
                                v[i].wrapping_sub(v[i - 1])
                            };
                            p.copy_from_slice(&d.to_be_bytes());
                        }
                    }
                    _ => {
                        let copy = r.to_vec();
                        for x in 0..w {
                            for k in 0..4 {
                                r[k * w + x] = copy[x * 4 + k];
                            }
                        }
                        for i in (1..r.len()).rev() {
                            r[i] = r[i].wrapping_sub(r[i - 1]);
                        }
                    }
                }
            }
            let mut out = vec![0, 3];
            out.extend(miniz_oxide::deflate::compress_to_vec_zlib(&data, 6));
            out
        }
    }
}

pub struct Mask {
    pub rect: (i32, i32, i32, i32),
    pub default: u8,
    pub flags: u8,
    /// 8-bit values (converted to the document depth when written).
    pub values: Vec<u8>,
    /// Density parameter (sets flag bit 4 and parameter bit 0).
    pub density: Option<u8>,
}

pub struct Layer {
    pub name: String,
    pub rect: (i32, i32, i32, i32), // top, left, bottom, right
    /// Channel id and one plane of raw big-endian samples.
    pub channels: Vec<(i16, Vec<u8>)>,
    pub compression: u16,
    pub blend: [u8; 4],
    pub opacity: u8,
    pub clipping: u8,
    pub flags: u8,
    pub mask: Option<Mask>,
    pub blocks: Vec<([u8; 4], Vec<u8>)>,
    pub ranges: Vec<u8>,
}

impl Layer {
    pub fn empty(name: &str) -> Self {
        Self {
            name: name.into(),
            rect: (0, 0, 0, 0),
            channels: Vec::new(),
            compression: 1,
            blend: *b"norm",
            opacity: 255,
            clipping: 0,
            flags: 0,
            mask: None,
            blocks: Vec::new(),
            ranges: Vec::new(),
        }
    }

    /// A rectangle of one RGBA colour (8 bits are scaled to the depth).
    pub fn solid(name: &str, rect: (i32, i32, i32, i32), rgba: [u8; 4], bps: usize) -> Self {
        let mut l = Self::empty(name);
        l.rect = rect;
        let n = ((rect.2 - rect.0).max(0) * (rect.3 - rect.1).max(0)) as usize;
        for (id, v) in [(0i16, rgba[0]), (1, rgba[1]), (2, rgba[2]), (-1, rgba[3])] {
            let mut plane = Vec::new();
            for _ in 0..n {
                match bps {
                    1 => plane.push(v),
                    2 => plane.extend_from_slice(&(u16::from(v) * 257).to_be_bytes()),
                    _ => plane.extend_from_slice(&(f32::from(v) / 255.0).to_be_bytes()),
                }
            }
            l.channels.push((id, plane));
        }
        l
    }

    pub fn block(mut self, key: &[u8; 4], data: Vec<u8>) -> Self {
        self.blocks.push((*key, data));
        self
    }

    /// A section divider block: 1 folder, 3 end marker.
    pub fn section(self, kind: u32) -> Self {
        let mut d = Vec::new();
        be32(&mut d, kind);
        self.block(b"lsct", d)
    }
}

pub struct Psd {
    pub width: u32,
    pub height: u32,
    pub depth: u16,
    pub mode: u16,
    pub merged_channels: u16,
    pub colour_data: Vec<u8>,
    pub resources: Vec<u8>,
    pub layers: Vec<Layer>,
    /// Raw planes of the merged image, one per channel, `None` = grey filler.
    pub merged: Option<Vec<Vec<u8>>>,
    pub merged_compression: u16,
    /// Put the layers in an `Lr16`/`Lr32` block instead of the main layer info.
    pub in_lr_block: bool,
    pub negative_count: bool,
}

impl Psd {
    pub fn new(width: u32, height: u32, depth: u16) -> Self {
        Self {
            width,
            height,
            depth,
            mode: 3,
            merged_channels: 3,
            colour_data: Vec::new(),
            resources: Vec::new(),
            layers: Vec::new(),
            merged: None,
            merged_compression: 0,
            in_lr_block: false,
            negative_count: false,
        }
    }

    pub fn bps(&self) -> usize {
        match self.depth {
            16 => 2,
            32 => 4,
            _ => 1,
        }
    }

    pub fn resource(&mut self, id: u16, data: &[u8]) {
        self.resources.extend_from_slice(b"8BIM");
        be16(&mut self.resources, id);
        self.resources.extend_from_slice(&[0, 0]);
        be32(&mut self.resources, data.len() as u32);
        self.resources.extend_from_slice(data);
        if data.len() % 2 == 1 {
            self.resources.push(0);
        }
    }

    fn layer_info(&self) -> Vec<u8> {
        let bps = self.bps();
        let mut records = Vec::new();
        let mut data = Vec::new();
        for l in &self.layers {
            let (t, le, b, r) = l.rect;
            let (w, h) = ((r - le).max(0) as usize, (b - t).max(0) as usize);
            let mut chans: Vec<(i16, Vec<u8>)> = l
                .channels
                .iter()
                .map(|(id, p)| (*id, encode_plane(p, w, h, bps, l.compression)))
                .collect();
            if let Some(m) = &l.mask {
                let (mt, ml, mb, mr) = m.rect;
                let (mw, mh) = ((mr - ml).max(0) as usize, (mb - mt).max(0) as usize);
                let mut plane = Vec::new();
                for v in &m.values {
                    match bps {
                        1 => plane.push(*v),
                        2 => plane.extend_from_slice(&(u16::from(*v) * 257).to_be_bytes()),
                        _ => plane.extend_from_slice(&(f32::from(*v) / 255.0).to_be_bytes()),
                    }
                }
                chans.push((-2, encode_plane(&plane, mw, mh, bps, l.compression)));
            }
            for v in [t, le, b, r] {
                records.extend_from_slice(&v.to_be_bytes());
            }
            be16(&mut records, chans.len() as u16);
            for (id, d) in &chans {
                records.extend_from_slice(&id.to_be_bytes());
                be32(&mut records, d.len() as u32);
            }
            records.extend_from_slice(b"8BIM");
            records.extend_from_slice(&l.blend);
            records.extend_from_slice(&[l.opacity, l.clipping, l.flags, 0]);
            let mut extra = Vec::new();
            match &l.mask {
                Some(m) => {
                    let mut md = Vec::new();
                    for v in [m.rect.0, m.rect.1, m.rect.2, m.rect.3] {
                        md.extend_from_slice(&v.to_be_bytes());
                    }
                    md.push(m.default);
                    let mut flags = m.flags;
                    if m.density.is_some() {
                        flags |= 0x10;
                    }
                    md.push(flags);
                    if let Some(d) = m.density {
                        md.push(1);
                        md.push(d);
                    }
                    if md.len() < 20 {
                        md.resize(20, 0);
                    }
                    be32(&mut extra, md.len() as u32);
                    extra.extend_from_slice(&md);
                }
                None => be32(&mut extra, 0),
            }
            be32(&mut extra, l.ranges.len() as u32);
            extra.extend_from_slice(&l.ranges);
            let mut name = vec![l.name.len() as u8];
            name.extend_from_slice(l.name.as_bytes());
            while name.len() % 4 != 0 {
                name.push(0);
            }
            extra.extend_from_slice(&name);
            for (key, d) in &l.blocks {
                extra.extend_from_slice(b"8BIM");
                extra.extend_from_slice(key);
                let padded = d.len().div_ceil(2) * 2;
                be32(&mut extra, padded as u32);
                extra.extend_from_slice(d);
                extra.resize(extra.len() + padded - d.len(), 0);
            }
            be32(&mut records, extra.len() as u32);
            records.extend_from_slice(&extra);
            for (_, d) in chans {
                data.extend_from_slice(&d);
            }
        }
        let mut info = Vec::new();
        let count = self.layers.len() as i16;
        info.extend_from_slice(&(if self.negative_count { -count } else { count }).to_be_bytes());
        info.extend_from_slice(&records);
        info.extend_from_slice(&data);
        if info.len() % 2 == 1 {
            info.push(0);
        }
        info
    }

    pub fn build(&self) -> Vec<u8> {
        let mut out = b"8BPS".to_vec();
        be16(&mut out, 1);
        out.extend_from_slice(&[0; 6]);
        be16(&mut out, self.merged_channels);
        be32(&mut out, self.height);
        be32(&mut out, self.width);
        be16(&mut out, self.depth);
        be16(&mut out, self.mode);
        be32(&mut out, self.colour_data.len() as u32);
        out.extend_from_slice(&self.colour_data);
        be32(&mut out, self.resources.len() as u32);
        out.extend_from_slice(&self.resources);

        let mut section = Vec::new();
        if self.layers.is_empty() {
            be32(&mut section, 0);
            be32(&mut section, 0);
        } else if self.in_lr_block {
            be32(&mut section, 0);
            be32(&mut section, 0);
            let info = self.layer_info();
            section.extend_from_slice(b"8BIM");
            section.extend_from_slice(if self.depth == 32 { b"Lr32" } else { b"Lr16" });
            be32(&mut section, info.len() as u32);
            section.extend_from_slice(&info);
        } else {
            let info = self.layer_info();
            be32(&mut section, info.len() as u32);
            section.extend_from_slice(&info);
            be32(&mut section, 0);
        }
        be32(&mut out, section.len() as u32);
        out.extend_from_slice(&section);

        // Merged image.
        let bps = self.bps();
        let (w, h) = (self.width as usize, self.height as usize);
        let planes: Vec<Vec<u8>> = match &self.merged {
            Some(p) => p.clone(),
            None => (0..self.merged_channels)
                .map(|_| vec![128u8; w * h * bps])
                .collect(),
        };
        let compression = self.merged_compression;
        be16(&mut out, compression);
        match compression {
            0 => {
                for p in &planes {
                    out.extend_from_slice(p);
                }
            }
            _ => {
                // RLE only: the counts of all channels first, then the rows.
                let mut counts = Vec::new();
                let mut body = Vec::new();
                for p in &planes {
                    let enc = rle_channel(p, w, h, bps);
                    // `rle_channel` writes marker, counts and rows for one plane.
                    counts.extend_from_slice(&enc[2..2 + h * 2]);
                    body.extend_from_slice(&enc[2 + h * 2..]);
                }
                out.extend_from_slice(&counts);
                out.extend_from_slice(&body);
            }
        }
        out
    }
}
