#![allow(clippy::chunks_exact_to_as_chunks)]
//! Share presets for pictures made for chats and social media: a target's size rule, format and
//! byte limit, and the one function that renders a picture for it.
//!
//! The byte limit is met by `exportsize::fit_under`: JPEG quality for the photo targets, the
//! palette size of an indexed PNG for the sticker targets. The figures are DEFAULTS: those marked
//! `confirmed: false` are not taken from a service's own documentation and may be out of date;
//! the others come from the services' published sticker rules and should still be checked
//! before relying on them.
//!
//! WhatsApp wants a lossy WebP of at most 100 KB. The program writes lossless WebP only (no lossy
//! WebP encoder that is permissive and pure Rust is in the tree), so the WhatsApp target is a
//! palette-quantised PNG of the right size and byte limit, and a note says to convert it.

use std::sync::Arc;

use nvp_core::BlendSpace;
use nvp_io::{ExportFormat, ExportOptions};

use crate::exportsize::{self, Request, Source};

/// How a target sizes the picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SizeRule {
    /// The canvas as it is.
    Original,
    /// Shrunk until the longer side is at most this (never enlarged).
    MaxSide(u32),
    /// Scaled (up or down) until the longer side is exactly this.
    LongSide(u32),
    /// Fitted inside an exact square of this side, centred on transparent padding.
    Square(u32),
}

/// What is searched to meet the byte limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Search {
    /// Nothing: the file is what it is.
    Fixed,
    /// JPEG quality, from this value down.
    JpegQuality(u8),
    /// Palette colours of an indexed PNG, from 256 down.
    Colours,
}

/// One share target.
#[derive(Clone, Copy, Debug)]
pub struct ShareTarget {
    pub id: &'static str,
    pub label: &'static str,
    pub format: ExportFormat,
    pub size: SizeRule,
    /// Largest file, in bytes (decimal units).
    pub limit: Option<u64>,
    /// Whether the picture keeps its transparency.
    pub alpha: bool,
    pub search: Search,
    /// True when the figures come from the service's published rules; false for plain defaults.
    pub confirmed: bool,
    pub note: &'static str,
}

/// Every target, in the order they are listed.
pub const TARGETS: &[ShareTarget] = &[
    ShareTarget {
        id: "chat",
        label: "Chat (JPEG, under 1 MB)",
        format: ExportFormat::Jpeg,
        size: SizeRule::MaxSide(2048),
        limit: Some(1_000_000),
        alpha: false,
        search: Search::JpegQuality(92),
        confirmed: false,
        note: "A default for chat apps that recompress big pictures; the 1 MB figure is not from a service's rules.",
    },
    ShareTarget {
        id: "x",
        label: "X post (JPEG, under 5 MB)",
        format: ExportFormat::Jpeg,
        size: SizeRule::MaxSide(4096),
        limit: Some(5_000_000),
        alpha: false,
        search: Search::JpegQuality(95),
        confirmed: false,
        note: "A default; the 5 MB figure is unconfirmed, check the service before relying on it.",
    },
    ShareTarget {
        id: "telegram_sticker",
        label: "Telegram sticker (PNG, 512 px)",
        format: ExportFormat::Png,
        size: SizeRule::LongSide(512),
        limit: None,
        alpha: true,
        search: Search::Fixed,
        confirmed: true,
        note: "One side exactly 512 px, the other at most 512, transparent background.",
    },
    ShareTarget {
        id: "whatsapp_sticker",
        label: "WhatsApp sticker (512 x 512, under 100 KB)",
        format: ExportFormat::Png,
        size: SizeRule::Square(512),
        limit: Some(100_000),
        alpha: true,
        search: Search::Colours,
        confirmed: true,
        note: "WhatsApp wants a lossy WebP of at most 100 KB. No lossy WebP encoder is built in, \
               so this is a palette-quantised PNG of the right size and byte limit: convert it \
               to WebP with another tool.",
    },
    ShareTarget {
        id: "discord_sticker",
        label: "Discord sticker (PNG, 320 x 320, under 512 KB)",
        format: ExportFormat::Png,
        size: SizeRule::Square(320),
        limit: Some(512_000),
        alpha: true,
        search: Search::Colours,
        confirmed: true,
        note: "Exactly 320 x 320 px, at most 512 KB.",
    },
    ShareTarget {
        id: "original",
        label: "Original size (PNG)",
        format: ExportFormat::Png,
        size: SizeRule::Original,
        limit: None,
        alpha: true,
        search: Search::Fixed,
        confirmed: true,
        note: "The whole canvas at its own size.",
    },
];

/// The ids, for a schema (same order as `TARGETS`).
pub const IDS: &[&str] = &[
    "chat",
    "x",
    "telegram_sticker",
    "whatsapp_sticker",
    "discord_sticker",
    "original",
];

/// The target with this id.
pub fn target(id: &str) -> Option<&'static ShareTarget> {
    TARGETS.iter().find(|t| t.id == id)
}

/// A picture rendered for a target.
#[derive(Debug)]
pub struct Shared {
    pub bytes: Vec<u8>,
    pub ext: &'static str,
    pub width: u32,
    pub height: u32,
    /// What the search chose, in words ("quality 71", "64 colours"), empty for fixed targets.
    pub setting: String,
    /// False when the file is over the target's byte limit even at the lowest setting.
    pub fits: bool,
    pub notes: Vec<String>,
}

fn scaled(w: u32, h: u32, long: u32) -> (u32, u32) {
    let big = f64::from(w.max(h).max(1));
    let k = f64::from(long) / big;
    (
        ((f64::from(w) * k).round() as u32).max(1),
        ((f64::from(h) * k).round() as u32).max(1),
    )
}

/// The picture size after the target's rule: the resized size and the final canvas.
pub fn sizes(rule: SizeRule, w: u32, h: u32) -> ((u32, u32), (u32, u32)) {
    match rule {
        SizeRule::Original => ((w, h), (w, h)),
        SizeRule::MaxSide(m) => {
            let s = if w.max(h) > m {
                scaled(w, h, m)
            } else {
                (w, h)
            };
            (s, s)
        }
        SizeRule::LongSide(n) => {
            let s = scaled(w, h, n);
            (s, s)
        }
        SizeRule::Square(n) => (scaled(w, h, n), (n, n)),
    }
}

fn write_bytes(
    scratch: &std::path::Path,
    t: &ShareTarget,
    size: (u32, u32),
    px: &[[f32; 4]],
    options: &ExportOptions,
) -> Result<Vec<u8>, String> {
    let path = scratch.join(format!("meme.{}", exportsize::extension(t.format)));
    nvp_io::write_image_linear_with(&path, size.0, size.1, px, options)
        .map_err(|e| e.to_string())?;
    let bytes = std::fs::read(&path).map_err(|e| e.to_string());
    std::fs::remove_file(&path).ok();
    bytes
}

fn apply(t: &ShareTarget, options: &mut ExportOptions, v: u16) {
    match t.search {
        Search::JpegQuality(_) => options.jpeg_quality = v as u8,
        Search::Colours => {
            options.indexed = Some(nvp_io::IndexedExport {
                colours: usize::from(v),
                ..Default::default()
            });
        }
        Search::Fixed => {}
    }
}

/// Renders `pixels` (the canvas, linear light, straight alpha, `w` x `h`) for `t`. `fry` 1..=10
/// deep-fries the picture first (0 = off).
pub fn render(
    t: &ShareTarget,
    pixels: Vec<[f32; 4]>,
    w: u32,
    h: u32,
    blend: BlendSpace,
    fry: u32,
) -> Result<Shared, String> {
    if w == 0 || h == 0 || pixels.len() != w as usize * h as usize {
        return Err("there is no picture to export".into());
    }
    let mut notes = Vec::new();
    let background = (!t.alpha).then_some([255, 255, 255]);
    let ((rw, rh), (fw, fh)) = sizes(t.size, w, h);
    let (_, _, mut px) = exportsize::prepare_in(pixels, w, h, (rw, rh), background, blend);
    if fry > 0 {
        let mut bytes: Vec<u8> = px
            .iter()
            .flat_map(|p| nvp_color::linear_to_rgba8(*p))
            .collect();
        nvp_io::crunch::deep_fry(&mut bytes, rw, rh, fry).map_err(|e| e.to_string())?;
        px = bytes
            .chunks_exact(4)
            .map(|c| nvp_color::rgba8_to_linear([c[0], c[1], c[2], c[3]]))
            .collect();
        notes.push(format!("Deep fried at strength {}.", fry.min(10)));
    }
    if (rw, rh) != (fw, fh) {
        let mut padded = vec![[0.0f32; 4]; fw as usize * fh as usize];
        let (ox, oy) = ((fw - rw) / 2, (fh - rh) / 2);
        for y in 0..rh {
            let from = (y * rw) as usize;
            let to = ((oy + y) * fw + ox) as usize;
            padded[to..to + rw as usize].copy_from_slice(&px[from..from + rw as usize]);
        }
        px = padded;
    }
    if t.search == Search::Colours && t.id == "whatsapp_sticker" {
        notes.push(t.note.to_string());
    }
    let scratch =
        nvp_guard::child::Scratch::new("norsevecpixel-share").map_err(|e| e.to_string())?;
    let source = Arc::new(Source {
        width: fw,
        height: fh,
        pixels: px,
        canvas: (fw, fh),
    });
    let mut options = ExportOptions {
        blend,
        ..Default::default()
    };
    let (lowest, start): (u16, u16) = match t.search {
        Search::Fixed => (0, 0),
        Search::JpegQuality(q) => (u16::from(exportsize::FIT_LOWEST_QUALITY), u16::from(q)),
        Search::Colours => (exportsize::FIT_LOWEST_COLOURS, 256),
    };
    let mut value = (t.search != Search::Fixed).then_some(start);
    let mut fits = true;
    if let (Some(limit), Some(_)) = (t.limit, value) {
        let req = Request {
            source: source.clone(),
            format: t.format,
            options: options.clone(),
            target: (fw, fh),
            background,
        };
        let mut probe = |v: u16| {
            let mut r = req.clone();
            apply(t, &mut r.options, v);
            exportsize::estimate(&r, scratch.path(), &|| false)
        };
        let found = exportsize::fit_under(limit, lowest, start, &mut probe)
            .ok_or("the export was stopped")??;
        value = Some(found.value);
        fits = found.fits;
    }
    if let Some(v) = value {
        apply(t, &mut options, v);
    }
    let mut bytes = write_bytes(scratch.path(), t, (fw, fh), &source.pixels, &options)?;
    // The estimate of a big picture is sampled, so the real file decides: step down until it
    // is really under the limit.
    if let (Some(limit), Some(mut v)) = (t.limit, value) {
        let mut tries = 0;
        while bytes.len() as u64 > limit && v > lowest && tries < 12 {
            let step = if t.search == Search::Colours { 8 } else { 2 };
            v = v.saturating_sub(step).max(lowest);
            apply(t, &mut options, v);
            bytes = write_bytes(scratch.path(), t, (fw, fh), &source.pixels, &options)?;
            tries += 1;
        }
        value = Some(v);
        fits = bytes.len() as u64 <= limit;
    }
    let setting = match (t.search, value) {
        (Search::JpegQuality(_), Some(v)) => format!("quality {v}"),
        (Search::Colours, Some(v)) => format!("{v} colours"),
        _ => String::new(),
    };
    if !fits {
        notes.push(format!(
            "Even at the lowest setting the file is {} bytes, over the limit of {}.",
            bytes.len(),
            t.limit.unwrap_or(0)
        ));
    }
    Ok(Shared {
        bytes,
        ext: exportsize::extension(t.format),
        width: fw,
        height: fh,
        setting,
        fits,
        notes,
    })
}

impl crate::app::Ui {
    /// Copy Meme: the whole canvas, optionally deep fried, goes to the system clipboard as PNG.
    /// Returns the message to show. Fails when no clipboard tool (`wl-copy`, `xclip`) is there.
    pub fn copy_meme(&mut self, fry: u32) -> Result<String, String> {
        if !self.clip_backend.available() {
            return Err(
                "the system clipboard cannot be reached: install wl-clipboard (Wayland) or xclip (X11)"
                    .into(),
            );
        }
        self.finish_pending_edits();
        let (w, h) = self.doc.canvas_size();
        if u64::from(w) * u64::from(h) > 100_000_000 {
            return Err("the picture is too big to copy: export it to a file instead".into());
        }
        let pixels = nvp_raster::composite_document(&self.doc);
        let mut data: Vec<u8> = pixels
            .iter()
            .flat_map(|p| nvp_color::linear_to_rgba8(*p))
            .collect();
        if fry > 0 {
            nvp_io::crunch::deep_fry(&mut data, w, h, fry).map_err(|e| e.to_string())?;
        }
        let img = nvp_io::Rgba8Image {
            width: w,
            height: h,
            data,
            source_profile: None,
        };
        if self.offer_picture(Some(img)) {
            Ok(format!("Copied the meme ({w} x {h}) to the clipboard"))
        } else {
            Err("the clipboard did not accept the picture".into())
        }
    }

    /// Edit > Copy Meme: copies, and tells the person in the status line.
    pub fn copy_meme_notice(&mut self) {
        self.message = Some(match self.copy_meme(0) {
            Ok(m) | Err(m) => m,
        });
    }

    /// Deep-fries the selected pixel layer for good (one undo step).
    pub fn deep_fry_layer(&mut self, strength: u32) -> Result<(), String> {
        let layer = self
            .editable_pixel_layer()
            .ok_or("Select a visible, unlocked pixel layer first")?;
        self.ensure_not_text(layer);
        let (w, h) = {
            let img = self.doc.pixels(layer).ok_or("the layer has no pixels")?;
            (img.width(), img.height())
        };
        let mut data = Vec::with_capacity(w as usize * h as usize * 4);
        if let Some(img) = self.doc.pixels(layer) {
            for y in 0..h {
                for x in 0..w {
                    data.extend_from_slice(&img.pixel(x, y));
                }
            }
        }
        nvp_io::crunch::deep_fry(&mut data, w, h, strength).map_err(|e| e.to_string())?;
        let mut rec = nvp_core::StrokeRecorder::new(layer);
        if let Some(img) = self.doc.pixels_mut(layer) {
            for y in 0..h {
                for x in 0..w {
                    let i = (y as usize * w as usize + x as usize) * 4;
                    let new = [data[i], data[i + 1], data[i + 2], data[i + 3]];
                    let old = img.pixel(x, y);
                    if new == old || old[3] == 0 {
                        continue;
                    }
                    rec.touch(img, (x / nvp_core::TILE_SIZE, y / nvp_core::TILE_SIZE));
                    img.set_pixel(x, y, new);
                }
            }
        }
        match self.doc.pixels(layer).and_then(|img| rec.finish(img)) {
            Some(cmd) => {
                self.history.record(Box::new(cmd.labelled("Deep fry")));
                Ok(())
            }
            None => Err("Deep frying changed no pixels".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn photo(w: u32, h: u32) -> Vec<[f32; 4]> {
        let mut s = 12345u32;
        (0..w * h)
            .map(|i| {
                s = s.wrapping_mul(1664525).wrapping_add(1013904223);
                let n = (s >> 24) as f32 / 255.0;
                let (x, y) = ((i % w) as f32 / w as f32, (i / w) as f32 / h as f32);
                [x * 0.7 + n * 0.2, y * 0.6 + n * 0.1, 0.3 + n * 0.3, 1.0]
            })
            .collect()
    }

    fn dims(bytes: &[u8]) -> (u32, u32) {
        let r = nvp_io::decode_image_bytes(bytes, 100_000_000).unwrap();
        (r.width, r.height)
    }

    #[test]
    fn size_rules_follow_each_targets_spec() {
        assert_eq!(
            sizes(SizeRule::Original, 300, 200),
            ((300, 200), (300, 200))
        );
        assert_eq!(
            sizes(SizeRule::MaxSide(100), 400, 200),
            ((100, 50), (100, 50))
        );
        assert_eq!(
            sizes(SizeRule::MaxSide(1000), 400, 200),
            ((400, 200), (400, 200))
        );
        assert_eq!(
            sizes(SizeRule::LongSide(512), 100, 50),
            ((512, 256), (512, 256))
        );
        assert_eq!(
            sizes(SizeRule::LongSide(512), 2000, 4000),
            ((256, 512), (256, 512))
        );
        assert_eq!(
            sizes(SizeRule::Square(320), 640, 160),
            ((320, 80), (320, 320))
        );
        assert_eq!(sizes(SizeRule::Square(512), 1, 1), ((512, 512), (512, 512)));
        assert_eq!(
            sizes(SizeRule::LongSide(512), 5000, 1),
            ((512, 1), (512, 1))
        );
    }

    #[test]
    fn every_target_id_is_listed_and_found() {
        assert_eq!(IDS.len(), TARGETS.len());
        for (id, t) in IDS.iter().zip(TARGETS) {
            assert_eq!(*id, t.id);
            assert!(target(id).is_some());
        }
        assert!(target("nope").is_none());
    }

    #[test]
    fn the_sticker_targets_meet_their_size_and_byte_limits() {
        let (w, h) = (900, 600);
        let px = photo(w, h);
        let tg = render(
            target("telegram_sticker").unwrap(),
            px.clone(),
            w,
            h,
            BlendSpace::Srgb,
            0,
        )
        .unwrap();
        assert_eq!(dims(&tg.bytes), (512, 341));
        let wa = render(
            target("whatsapp_sticker").unwrap(),
            px.clone(),
            w,
            h,
            BlendSpace::Srgb,
            0,
        )
        .unwrap();
        assert_eq!(dims(&wa.bytes), (512, 512));
        assert!(
            wa.fits && wa.bytes.len() <= 100_000,
            "{} {}",
            wa.bytes.len(),
            wa.setting
        );
        assert!(wa.notes.iter().any(|n| n.contains("WebP")));
        let dc = render(
            target("discord_sticker").unwrap(),
            px,
            w,
            h,
            BlendSpace::Srgb,
            0,
        )
        .unwrap();
        assert_eq!(dims(&dc.bytes), (320, 320));
        assert!(dc.bytes.len() <= 512_000 && dc.fits);
    }

    #[test]
    fn the_photo_targets_search_the_quality_under_their_limit() {
        let (w, h) = (1600, 1200);
        let px = photo(w, h);
        let t = ShareTarget {
            limit: Some(300_000),
            ..*target("chat").unwrap()
        };
        let r = render(&t, px.clone(), w, h, BlendSpace::Srgb, 0).unwrap();
        assert!(
            r.fits && r.bytes.len() <= 300_000,
            "{} {}",
            r.bytes.len(),
            r.setting
        );
        assert_eq!(r.ext, "jpg");
        // An impossible limit says so instead of pretending.
        let hard = ShareTarget {
            limit: Some(100),
            ..t
        };
        let r = render(&hard, px, w, h, BlendSpace::Srgb, 0).unwrap();
        assert!(!r.fits && r.notes.iter().any(|n| n.contains("over the limit")));
    }

    #[test]
    fn deep_frying_changes_the_picture_and_is_repeatable() {
        let (w, h) = (200, 120);
        let px = photo(w, h);
        let t = target("original").unwrap();
        let plain = render(t, px.clone(), w, h, BlendSpace::Srgb, 0).unwrap();
        let a = render(t, px.clone(), w, h, BlendSpace::Srgb, 6).unwrap();
        let b = render(t, px, w, h, BlendSpace::Srgb, 6).unwrap();
        assert_eq!(a.bytes, b.bytes);
        assert_ne!(a.bytes, plain.bytes);
    }

    #[test]
    fn copy_meme_puts_the_whole_canvas_on_the_clipboard_as_png() {
        let fake = crate::sysclip::tests::Fake::with("text/plain", Vec::new());
        let mut ui = crate::app::Ui::demo();
        ui.clip_backend = fake.clone();
        let (w, h) = ui.doc.canvas_size();
        let m = ui.copy_meme(0).unwrap();
        assert!(m.contains("clipboard"), "{m}");
        let held = fake.held.lock().unwrap().clone();
        assert_eq!(held[0].0, "image/png");
        assert_eq!(dims(&held[0].1), (w, h));
        // Deep fried copies differ from plain ones and are repeatable.
        ui.copy_meme(5).unwrap();
        let fried = fake.held.lock().unwrap()[0].1.clone();
        assert_ne!(fried, held[0].1);
        // Nothing to copy with: a clear message.
        ui.clip_backend = std::sync::Arc::new(crate::sysclip::NoClipboard);
        assert!(ui.copy_meme(0).unwrap_err().contains("clipboard"));
        ui.copy_meme_notice();
        assert!(ui.message.as_deref().unwrap().contains("clipboard"));
    }

    #[test]
    fn the_hostile_pictures_are_refused() {
        let t = target("original").unwrap();
        assert!(render(t, Vec::new(), 0, 0, BlendSpace::Srgb, 0).is_err());
        assert!(render(t, vec![[0.0; 4]; 3], 2, 2, BlendSpace::Srgb, 0).is_err());
    }
}
