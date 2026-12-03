//! Writing a PSD file, from the public file format specification.
//!
//! 8-bit and 16-bit RGB. Layers become layer records (RLE-compressed channels), groups become
//! section dividers, masks, clipping, opacity, fill opacity, blend ranges and colour tags are
//! carried over, and the merged image is composited by the CPU reference. Anything a PSD cannot
//! express (text, shapes, picture frames, fills, smart objects, layer effects, live filters
//! on layers, transformed layers ...) is drawn as it looks into an ordinary pixel layer, and
//! the notes say so.

use std::path::Path;

use nvp_core::{BlendIf, BlendMode, Depth, Document, LayerId, LayerKind, LayerMask};

use super::{MAX_LAYERS, MAX_SIDE, Notes, adj};
use crate::IoError;

fn corrupt(why: impl Into<String>) -> IoError {
    IoError::Corrupt(why.into())
}

/// Writes `doc` as a PSD file. Returns what could not be carried over faithfully.
pub fn export(path: &Path, doc: &Document) -> Result<Vec<String>, IoError> {
    let (bytes, notes) = encode(doc)?;
    // Written next to the target, flushed and renamed, so a failure never leaves half a file.
    nvp_core::atomicfile::write_bytes(path, &bytes)?;
    Ok(notes)
}

fn blend_key(mode: BlendMode, notes: &mut Notes) -> [u8; 4] {
    *match mode {
        BlendMode::Normal => b"norm",
        BlendMode::Darken => b"dark",
        BlendMode::Multiply => b"mul ",
        BlendMode::ColorBurn => b"idiv",
        BlendMode::LinearBurn => b"lbrn",
        BlendMode::Lighten => b"lite",
        BlendMode::Screen => b"scrn",
        BlendMode::ColorDodge => b"div ",
        BlendMode::LinearDodge => b"lddg",
        BlendMode::Overlay => b"over",
        BlendMode::SoftLight => b"sLit",
        BlendMode::HardLight => b"hLit",
        BlendMode::VividLight => b"vLit",
        BlendMode::LinearLight => b"lLit",
        BlendMode::PinLight => b"pLit",
        BlendMode::HardMix => b"hMix",
        BlendMode::Difference => b"diff",
        BlendMode::Exclusion => b"smud",
        BlendMode::Subtract => b"fsub",
        BlendMode::Divide => b"fdiv",
        BlendMode::Hue => b"hue ",
        BlendMode::Saturation => b"sat ",
        BlendMode::Color => b"colr",
        BlendMode::Luminosity => b"lum ",
        BlendMode::Erase => {
            notes.add("The Erase blend mode has no PSD counterpart and was written as Normal");
            b"norm"
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Pieces of the file
// ---------------------------------------------------------------------------------------------

struct OutMask {
    rect: (i32, i32, i32, i32),
    default: u8,
    disabled: bool,
    plane: Vec<u8>,
}

struct OutLayer {
    name: String,
    rect: (i32, i32, i32, i32),
    /// Raw big-endian samples at the layer's rectangle: R, G, B, A.
    planes: Vec<Vec<u8>>,
    mask: Option<OutMask>,
    blend: [u8; 4],
    opacity: u8,
    clipped: bool,
    visible: bool,
    fill_opacity: Option<u8>,
    ranges: Option<BlendIf>,
    tag: u8,
    /// Section divider type (1 folder, 3 end marker) and the group's blend key.
    divider: Option<(u32, [u8; 4])>,
    adjustment: Option<([u8; 4], Vec<u8>)>,
}

fn put16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_be_bytes());
}
fn put32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_be_bytes());
}

/// PackBits for one row.
fn packbits(row: &[u8], out: &mut Vec<u8>) {
    let n = row.len();
    let mut i = 0;
    while i < n {
        let mut run = 1;
        while i + run < n && run < 128 && row[i + run] == row[i] {
            run += 1;
        }
        if run >= 3 {
            out.push((257 - run) as u8);
            out.push(row[i]);
            i += run;
            continue;
        }
        let start = i;
        let mut j = i;
        while j < n && j - start < 128 {
            if j + 2 < n && row[j] == row[j + 1] && row[j] == row[j + 2] {
                break;
            }
            j += 1;
        }
        out.push((j - start - 1) as u8);
        out.extend_from_slice(&row[start..j]);
        i = j;
    }
}

/// One channel's data: the compression marker (RLE), the row byte counts and the rows.
pub(super) fn rle_channel(plane: &[u8], w: usize, h: usize, bps: usize) -> Vec<u8> {
    let row = w * bps;
    let mut counts = Vec::with_capacity(h * 2);
    let mut data = Vec::new();
    for y in 0..h {
        let before = data.len();
        packbits(&plane[y * row..(y + 1) * row], &mut data);
        counts.extend_from_slice(&((data.len() - before) as u16).to_be_bytes());
    }
    let mut out = Vec::with_capacity(2 + counts.len() + data.len());
    put16(&mut out, 1);
    out.extend_from_slice(&counts);
    out.extend_from_slice(&data);
    out
}

fn pascal(name: &str) -> Vec<u8> {
    let mut s: Vec<u8> = name
        .chars()
        .map(|c| {
            if c.is_ascii() && !c.is_ascii_control() {
                c as u8
            } else {
                b'?'
            }
        })
        .take(255)
        .collect();
    let mut out = vec![s.len() as u8];
    out.append(&mut s);
    while out.len() % 4 != 0 {
        out.push(0);
    }
    out
}

fn tagged(out: &mut Vec<u8>, key: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(b"8BIM");
    out.extend_from_slice(key);
    let padded = data.len().div_ceil(4) * 4;
    put32(out, padded as u32);
    out.extend_from_slice(data);
    out.resize(out.len() + (padded - data.len()), 0);
}

fn layer_extra(l: &OutLayer, n_channels: usize) -> Vec<u8> {
    let mut e = Vec::new();
    // Layer mask data.
    match &l.mask {
        Some(m) => {
            put32(&mut e, 20);
            for v in [m.rect.0, m.rect.1, m.rect.2, m.rect.3] {
                e.extend_from_slice(&v.to_be_bytes());
            }
            e.push(m.default);
            e.push(if m.disabled { 2 } else { 0 });
            e.extend_from_slice(&[0, 0]);
        }
        None => put32(&mut e, 0),
    }
    // Blending ranges.
    match &l.ranges {
        Some(r) => {
            put32(&mut e, 8 + 8 * n_channels as u32);
            let f = |a: [f32; 4]| a.map(|v| v.round().clamp(0.0, 255.0) as u8);
            e.extend_from_slice(&f(r.this));
            e.extend_from_slice(&f(r.under));
            for _ in 0..n_channels {
                e.extend_from_slice(&[0, 0, 255, 255, 0, 0, 255, 255]);
            }
        }
        None => put32(&mut e, 0),
    }
    e.extend_from_slice(&pascal(&l.name));
    // Unicode name.
    let units: Vec<u16> = l.name.encode_utf16().take(1000).collect();
    let mut luni = Vec::new();
    put32(&mut luni, units.len() as u32);
    for u in &units {
        put16(&mut luni, *u);
    }
    tagged(&mut e, b"luni", &luni);
    if let Some((kind, key)) = l.divider {
        let mut d = Vec::new();
        put32(&mut d, kind);
        d.extend_from_slice(b"8BIM");
        d.extend_from_slice(&key);
        tagged(&mut e, b"lsct", &d);
    }
    if let Some(f) = l.fill_opacity {
        tagged(&mut e, b"iOpa", &[f]);
    }
    if l.tag > 0 {
        let mut d = Vec::new();
        put16(&mut d, u16::from(l.tag));
        d.extend_from_slice(&[0; 6]);
        tagged(&mut e, b"lclr", &d);
    }
    if let Some((key, data)) = &l.adjustment {
        tagged(&mut e, key, data);
    }
    e
}

/// The layer records and channel data of all layers (the body of the layer info).
fn layer_info(layers: &[OutLayer], bps: usize, merged_alpha: bool) -> Vec<u8> {
    let mut records = Vec::new();
    let mut data = Vec::new();
    for l in layers {
        let (top, left, bottom, right) = l.rect;
        let (w, h) = (
            (right - left).max(0) as usize,
            (bottom - top).max(0) as usize,
        );
        let mut channels: Vec<(i16, Vec<u8>)> = Vec::new();
        if l.planes.is_empty() {
            for id in [-1i16, 0, 1, 2] {
                channels.push((id, vec![0, 0]));
            }
        } else {
            let ids = [-1i16, 0, 1, 2];
            let order = [3usize, 0, 1, 2];
            for (id, k) in ids.iter().zip(order) {
                channels.push((*id, rle_channel(&l.planes[k], w, h, bps)));
            }
        }
        if let Some(m) = &l.mask {
            let (mt, ml, mb, mr) = m.rect;
            let (mw, mh) = ((mr - ml).max(0) as usize, (mb - mt).max(0) as usize);
            channels.push((-2, rle_channel(&m.plane, mw, mh, bps)));
        }
        for v in [top, left, bottom, right] {
            records.extend_from_slice(&v.to_be_bytes());
        }
        put16(&mut records, channels.len() as u16);
        for (id, d) in &channels {
            records.extend_from_slice(&id.to_be_bytes());
            put32(&mut records, d.len() as u32);
        }
        records.extend_from_slice(b"8BIM");
        records.extend_from_slice(&l.blend);
        records.push(l.opacity);
        records.push(u8::from(l.clipped));
        records.push(if l.visible { 0 } else { 2 });
        records.push(0);
        let extra = layer_extra(l, 4);
        put32(&mut records, extra.len() as u32);
        records.extend_from_slice(&extra);
        for (_, d) in channels {
            data.extend_from_slice(&d);
        }
    }
    let mut out = Vec::new();
    let count = layers.len() as i16;
    out.extend_from_slice(&(if merged_alpha { -count } else { count }).to_be_bytes());
    out.extend_from_slice(&records);
    out.extend_from_slice(&data);
    out
}

// ---------------------------------------------------------------------------------------------
// Collecting layers
// ---------------------------------------------------------------------------------------------

struct Collector<'a> {
    doc: &'a Document,
    bps: usize,
    canvas: (u32, u32),
    out: Vec<OutLayer>,
    notes: Notes,
    /// A copy of the document used to draw single layers as they look (made on first use).
    scratch: Option<Document>,
    text_like: usize,
    baked_effects: usize,
    baked_other: usize,
    skipped: Vec<String>,
    outside: bool,
}

impl<'a> Collector<'a> {
    fn walk(&mut self, ids: &[LayerId]) {
        for &id in ids {
            self.layer(id);
        }
    }

    fn base(&mut self, id: LayerId) -> OutLayer {
        let l = self.doc.layer(id);
        let (name, blend, opacity, clipped, visible, fill, ranges, tag) = match l {
            Some(l) => (
                l.name.clone(),
                l.blend,
                l.opacity,
                l.clipped,
                l.visible,
                l.fill_opacity,
                l.blend_if,
                l.tag,
            ),
            None => (
                String::new(),
                BlendMode::Normal,
                1.0,
                false,
                true,
                1.0,
                None,
                0,
            ),
        };
        let key = blend_key(blend, &mut self.notes);
        OutLayer {
            name,
            rect: (0, 0, 0, 0),
            planes: Vec::new(),
            mask: None,
            blend: key,
            opacity: (opacity.clamp(0.0, 1.0) * 255.0).round() as u8,
            clipped,
            visible,
            fill_opacity: (fill < 1.0).then(|| (fill.clamp(0.0, 1.0) * 255.0).round() as u8),
            ranges: ranges.filter(|r| !r.is_open()),
            tag,
            divider: None,
            adjustment: None,
        }
    }

    fn layer(&mut self, id: LayerId) {
        let Some(l) = self.doc.layer(id) else { return };
        match l.kind {
            LayerKind::Group => self.group(id),
            LayerKind::Adjustment => {
                let mapped = self.doc.adjustment(id).and_then(adj::write);
                match mapped {
                    Some(block) => {
                        let mut o = self.base(id);
                        o.fill_opacity = None;
                        o.adjustment = Some(block);
                        self.attach_mask(id, &mut o);
                        self.out.push(o);
                    }
                    None => self.skipped.push(format!(
                        "{} (an adjustment with no PSD counterpart)",
                        l.name
                    )),
                }
            }
            LayerKind::LiveFilter => self.skipped.push(format!(
                "{} (a live filter layer has no PSD counterpart)",
                l.name
            )),
            LayerKind::Pixel => {
                if self.doc.text(id).is_some()
                    || self.doc.vector(id).is_some()
                    || self.doc.imageframe(id).is_some()
                    || self.doc.table(id).is_some()
                {
                    self.text_like += 1;
                }
                if self.is_native_pixel(id) {
                    self.native_pixel(id);
                } else {
                    self.baked(id, false);
                }
            }
            _ => self.baked(id, false),
        }
    }

    fn has_effects(&self, id: LayerId) -> bool {
        self.doc.effects(id).is_some_and(|e| !e.is_identity())
    }

    fn translation(&self, id: LayerId) -> Option<(i32, i32)> {
        self.doc.effective_transform(id).integer_translation()
    }

    fn is_native_pixel(&self, id: LayerId) -> bool {
        self.doc.warp(id).is_none() && !self.has_effects(id) && self.translation(id).is_some()
    }

    fn group(&mut self, id: LayerId) {
        let Some(l) = self.doc.layer(id) else { return };
        let native = self.doc.warp(id).is_none()
            && !self.has_effects(id)
            && self.translation(id).is_some()
            && l.group_mode == nvp_core::GroupMode::Normal;
        if !native {
            self.baked(id, true);
            return;
        }
        let children = l.children.clone();
        let mut end = self.base(id);
        end.name = "</Layer group>".into();
        end.divider = Some((3, *b"norm"));
        end.mask = None;
        end.fill_opacity = None;
        end.ranges = None;
        end.clipped = false;
        end.tag = 0;
        end.visible = true;
        end.opacity = 255;
        end.blend = *b"norm";
        self.out.push(end);
        self.walk(&children);
        let mut folder = self.base(id);
        folder.divider = Some((1, folder.blend));
        self.attach_mask(id, &mut folder);
        self.out.push(folder);
    }

    /// Adds the layer's mask (shifted like the layer) when it has one.
    fn attach_mask(&mut self, id: LayerId, o: &mut OutLayer) {
        let Some(mask) = self.doc.mask(id) else {
            return;
        };
        let (tx, ty) = self.translation(id).unwrap_or((0, 0));
        let (cw, ch) = self.canvas;
        let (mw, mh) = (mask.width() as i64, mask.height() as i64);
        // The part of the mask on the canvas, in canvas coordinates.
        let x0 = i64::from(tx).max(0);
        let y0 = i64::from(ty).max(0);
        let x1 = (i64::from(tx) + mw).min(i64::from(cw));
        let y1 = (i64::from(ty) + mh).min(i64::from(ch));
        let default = mask.default_value();
        let enabled = self.doc.layer(id).is_none_or(|l| l.mask_enabled);
        let (w, h) = ((x1 - x0).max(0) as usize, (y1 - y0).max(0) as usize);
        let plane = mask_plane(
            mask,
            self.bps,
            (x0 - i64::from(tx), y0 - i64::from(ty)),
            w,
            h,
        );
        o.mask = Some(OutMask {
            rect: (
                y0 as i32,
                x0 as i32,
                (y0 + h as i64) as i32,
                (x0 + w as i64) as i32,
            ),
            default,
            disabled: !enabled,
            plane,
        });
    }

    fn native_pixel(&mut self, id: LayerId) {
        let Some(img) = self.doc.pixels(id) else {
            return;
        };
        let (tx, ty) = self.translation(id).unwrap_or((0, 0));
        let mut o = self.base(id);
        if let Some((x0, y0, x1, y1)) = img.content_bounds() {
            let (cw, ch) = self.canvas;
            // Layer pixels that lie on the canvas.
            let lx0 = (x0 as i64).max(-i64::from(tx));
            let ly0 = (y0 as i64).max(-i64::from(ty));
            let lx1 = (x1 as i64).min(i64::from(cw) - i64::from(tx));
            let ly1 = (y1 as i64).min(i64::from(ch) - i64::from(ty));
            if lx1 < x1 as i64 || ly1 < y1 as i64 || lx0 > x0 as i64 || ly0 > y0 as i64 {
                self.outside = true;
            }
            if lx1 > lx0 && ly1 > ly0 {
                let (w, h) = ((lx1 - lx0) as usize, (ly1 - ly0) as usize);
                let bps = self.bps;
                let mut planes: Vec<Vec<u8>> =
                    (0..4).map(|_| Vec::with_capacity(w * h * bps)).collect();
                for y in 0..h {
                    for x in 0..w {
                        let (px, py) = ((lx0 as usize + x) as u32, (ly0 as usize + y) as u32);
                        match img.depth() {
                            Depth::U8 => {
                                let p = img.pixel(px, py);
                                for (k, plane) in planes.iter_mut().enumerate() {
                                    plane.push(p[k]);
                                }
                            }
                            Depth::U16 => {
                                let p = img.pixel16(px, py);
                                for (k, plane) in planes.iter_mut().enumerate() {
                                    plane.extend_from_slice(&p[k].to_be_bytes());
                                }
                            }
                            Depth::F32 => {
                                let p = img.pixel_f32(px, py);
                                for (k, plane) in planes.iter_mut().enumerate() {
                                    let v = if k == 3 {
                                        p[3]
                                    } else {
                                        nvp_core::srgb_encode(p[k])
                                    };
                                    let q = (v.clamp(0.0, 1.0) * 65535.0).round() as u16;
                                    if bps == 2 {
                                        plane.extend_from_slice(&q.to_be_bytes());
                                    } else {
                                        plane.push((q >> 8) as u8);
                                    }
                                }
                            }
                        }
                    }
                }
                o.planes = planes;
                o.rect = (
                    (ly0 + i64::from(ty)) as i32,
                    (lx0 + i64::from(tx)) as i32,
                    (ly1 + i64::from(ty)) as i32,
                    (lx1 + i64::from(tx)) as i32,
                );
            }
        }
        self.attach_mask(id, &mut o);
        self.out.push(o);
    }

    /// Draws the layer (or group) as it looks into a pixel layer.
    fn baked(&mut self, id: LayerId, group: bool) {
        let mut o = self.base(id);
        if self.has_effects(id) {
            self.baked_effects += 1;
        } else if !group {
            self.baked_other += 1;
        } else {
            self.notes.add(format!(
                "Group \"{}\" was written as one picture (it has a transform, effects or a group mode PSD cannot store)",
                o.name
            ));
        }
        if self.scratch.is_none() {
            self.scratch = Some(self.doc.clone());
        }
        let Some(scratch) = self.scratch.as_mut() else {
            return;
        };
        // Opacity, blend mode and clipping stay on the layer record; the picture is the layer
        // at full strength with its mask, styles and fill opacity worked in.
        if let Some(l) = scratch.layer_mut(id) {
            l.visible = true;
            l.opacity = 1.0;
            l.blend = BlendMode::Normal;
            l.clipped = false;
        }
        let px = nvp_raster::composite_layers(scratch, &[id]);
        let (cw, ch) = self.canvas;
        let mut bounds: Option<(u32, u32, u32, u32)> = None;
        for y in 0..ch {
            for x in 0..cw {
                if px[(y * cw + x) as usize][3] > 0.0 {
                    bounds = Some(match bounds {
                        None => (x, y, x + 1, y + 1),
                        Some((a, b, c, d)) => (a.min(x), b.min(y), c.max(x + 1), d.max(y + 1)),
                    });
                }
            }
        }
        o.fill_opacity = None;
        if let Some((x0, y0, x1, y1)) = bounds {
            let (w, h) = ((x1 - x0) as usize, (y1 - y0) as usize);
            o.planes = planes_of(&px, cw, (x0, y0, x1, y1), self.bps);
            o.rect = (y0 as i32, x0 as i32, y1 as i32, x1 as i32);
            debug_assert_eq!(o.planes[0].len(), w * h * self.bps);
        }
        self.out.push(o);
    }
}

/// The mask values for a `w` x `h` window starting at `origin` of the mask, as samples.
fn mask_plane(mask: &LayerMask, bps: usize, origin: (i64, i64), w: usize, h: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(w * h * bps);
    for y in 0..h {
        for x in 0..w {
            let v = mask.value((origin.0 + x as i64) as u32, (origin.1 + y as i64) as u32);
            if bps == 2 {
                out.extend_from_slice(&(u16::from(v) * 257).to_be_bytes());
            } else {
                out.push(v);
            }
        }
    }
    out
}

/// R, G, B, A planes of a region of linear straight-alpha pixels.
fn planes_of(
    px: &[[f32; 4]],
    width: u32,
    region: (u32, u32, u32, u32),
    bps: usize,
) -> Vec<Vec<u8>> {
    let (x0, y0, x1, y1) = region;
    let n = ((x1 - x0) * (y1 - y0)) as usize;
    let mut planes: Vec<Vec<u8>> = (0..4).map(|_| Vec::with_capacity(n * bps)).collect();
    for y in y0..y1 {
        for x in x0..x1 {
            let p = px[(y * width + x) as usize];
            if bps == 2 {
                let q = nvp_color::linear_to_rgba16(p);
                for (k, plane) in planes.iter_mut().enumerate() {
                    plane.extend_from_slice(&q[k].to_be_bytes());
                }
            } else {
                let q = nvp_color::linear_to_rgba8(p);
                for (k, plane) in planes.iter_mut().enumerate() {
                    plane.push(q[k]);
                }
            }
        }
    }
    planes
}

// ---------------------------------------------------------------------------------------------
// The whole file
// ---------------------------------------------------------------------------------------------

/// Builds the bytes of a PSD file for `doc`, and the notes about what was changed.
pub fn encode(doc: &Document) -> Result<(Vec<u8>, Vec<String>), IoError> {
    let (w, h) = doc.canvas_size();
    if w > MAX_SIDE || h > MAX_SIDE {
        return Err(corrupt(format!(
            "PSD files are limited to {MAX_SIDE} pixels per side; this picture is {w} x {h}"
        )));
    }
    if u64::from(w) * u64::from(h) > super::MAX_PIXELS {
        return Err(corrupt(format!(
            "this picture ({w} x {h}) is too large to write as a PSD file"
        )));
    }
    let sixteen = doc.depth() != Depth::U8;
    let bps = if sixteen { 2 } else { 1 };
    let mut notes = Notes::default();
    if doc.is_float() {
        notes.add("The 32-bit floating-point picture was written with 16 bits per channel; values above white were clipped");
    }
    let mut c = Collector {
        doc,
        bps,
        canvas: (w, h),
        out: Vec::new(),
        notes,
        scratch: None,
        text_like: 0,
        baked_effects: 0,
        baked_other: 0,
        skipped: Vec::new(),
        outside: false,
    };
    c.walk(doc.roots());
    if c.out.len() > MAX_LAYERS {
        return Err(corrupt(format!(
            "the picture has {} layers and groups; at most {MAX_LAYERS} can be written",
            c.out.len()
        )));
    }

    // The merged image.
    let composite = nvp_raster::composite_document(doc);
    let merged_alpha = composite.iter().any(|p| p[3] < 1.0 - 1e-6);
    let merged_channels = if merged_alpha { 4 } else { 3 };
    let planes = planes_of(&composite, w, (0, 0, w, h), bps);
    drop(composite);

    let mut notes = std::mem::take(&mut c.notes);
    if c.text_like > 0 {
        notes.add(format!(
            "{} text, shape, picture frame or table layer(s) were written as pictures",
            c.text_like
        ));
    }
    if c.baked_effects > 0 {
        notes.add(format!(
            "{} layer(s) with layer effects were written with the effects drawn into the picture",
            c.baked_effects
        ));
    }
    if c.baked_other > 0 {
        notes.add(format!(
            "{} layer(s) that PSD cannot store as such (fills, smart objects, warped or transformed layers) were written as pictures",
            c.baked_other
        ));
    }
    for s in &c.skipped {
        notes.add(format!(
            "Layer \"{s}\" was not written; the merged picture still shows its effect"
        ));
    }
    if c.outside {
        notes.add("Pixels outside the canvas were not written");
    }
    let layers = std::mem::take(&mut c.out);

    let mut out = Vec::new();
    out.extend_from_slice(b"8BPS");
    put16(&mut out, 1);
    out.extend_from_slice(&[0; 6]);
    put16(&mut out, merged_channels);
    put32(&mut out, h);
    put32(&mut out, w);
    put16(&mut out, if sixteen { 16 } else { 8 });
    put16(&mut out, 3);
    put32(&mut out, 0); // colour mode data

    // Image resources: resolution and the sRGB profile.
    let mut res = Vec::new();
    {
        let mut r = Vec::new();
        let fixed = (doc.dpi.clamp(1.0, 10_000.0) * 65536.0).round() as u32;
        put32(&mut r, fixed);
        put16(&mut r, 1); // pixels per inch
        put16(&mut r, 1); // width unit: inches
        put32(&mut r, fixed);
        put16(&mut r, 1);
        put16(&mut r, 1);
        resource(&mut res, 1005, &r);
    }
    if let Ok(icc) = nvp_color::icc::Profile::Srgb.icc_bytes() {
        resource(&mut res, 1039, &icc);
    }
    put32(&mut out, res.len() as u32);
    out.extend_from_slice(&res);

    // Layer and mask information.
    let mut info = layer_info(&layers, bps, merged_alpha);
    let mut section = Vec::new();
    if sixteen {
        // Sixteen-bit files keep their layers in an "Lr16" block after the (empty) layer info.
        put32(&mut section, 0);
        put32(&mut section, 0); // global layer mask info
        tagged(&mut section, b"Lr16", &info);
    } else {
        if info.len() % 2 == 1 {
            info.push(0);
        }
        put32(&mut section, info.len() as u32);
        section.extend_from_slice(&info);
        put32(&mut section, 0); // global layer mask info
    }
    put32(&mut out, section.len() as u32);
    out.extend_from_slice(&section);

    // The merged image, RLE-compressed.
    put16(&mut out, 1);
    let (wu, hu) = (w as usize, h as usize);
    let row = wu * bps;
    let mut counts = Vec::new();
    let mut body = Vec::new();
    for plane in planes.iter().take(merged_channels as usize) {
        for y in 0..hu {
            let before = body.len();
            packbits(&plane[y * row..(y + 1) * row], &mut body);
            put16(&mut counts, (body.len() - before) as u16);
        }
    }
    out.extend_from_slice(&counts);
    out.extend_from_slice(&body);
    Ok((out, notes.into_vec()))
}

fn resource(out: &mut Vec<u8>, id: u16, data: &[u8]) {
    out.extend_from_slice(b"8BIM");
    put16(out, id);
    out.extend_from_slice(&[0, 0]); // empty name, padded
    put32(out, data.len() as u32);
    out.extend_from_slice(data);
    if data.len() % 2 == 1 {
        out.push(0);
    }
}
