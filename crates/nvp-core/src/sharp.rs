//! Sharper pictures of text, table and picture frame layers that are shown larger than their
//! pixels.
//!
//! Such a layer stores its picture at its own size (one pixel per text unit, frame pixel, ...),
//! which is what editing, hit tests and the file work with. When the layer, or a group around
//! it, is scaled up (or turned), showing those pixels enlarges them. So the renderers are given
//! a second picture of the same content, drawn `k` times larger in the layer's own grid, and
//! place it with `scale(1/k)` in front of the layer's transform (`Document::display_transform`).
//! The picture is derived data: it is not saved and not an undo step, it is worked out when it
//! is first asked for and kept while the stored pixels stay the same (their tile versions are
//! the key, so an edit, an undo or a redraw of the layer makes a fresh one).
//!
//! The document itself cannot draw text (it has no fonts), so the program gives it a
//! `SharpPainter`. A document without a painter shows the stored pixels as before.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::{Document, LayerId, TiledImage, Transform};

/// The largest picture made (pixels), and the largest side. Pictures are also never longer than
/// twice the canvas's long side.
pub const MAX_SHARP_PIXELS: f64 = 24_000_000.0;
pub const MAX_SHARP_SIDE: f32 = 16_384.0;
/// The largest factor a picture is drawn larger by.
pub const MAX_SHARP_SCALE: f32 = 16.0;

/// Draws the content of layer `id` (a text, table or picture frame layer of `doc`) `k` times
/// larger in the layer's own grid: layer pixel (x, y) lands on picture pixel (k x, k y). The
/// picture is `ceil(k w) x ceil(k h)` for a layer of `w x h` pixels. `None` when it cannot be
/// drawn (no fonts yet, too big); the stored pixels are shown then.
pub trait SharpPainter: Send + Sync {
    fn paint(&self, doc: &Document, id: LayerId, k: f32) -> Option<TiledImage>;
}

/// A picture made for one layer.
struct Entry {
    key: u64,
    k: f32,
    image: Arc<TiledImage>,
}

/// The painter and the pictures made so far. A copy of a document gets the same painter and an
/// empty store; the copy made by `for_render` shares the store (same layers, same pixels).
#[derive(Default)]
pub struct SharpPictures {
    painter: Option<Arc<dyn SharpPainter>>,
    made: Arc<Mutex<HashMap<LayerId, Entry>>>,
}

impl Clone for SharpPictures {
    fn clone(&self) -> Self {
        Self {
            painter: self.painter.clone(),
            made: Arc::default(),
        }
    }
}

impl std::fmt::Debug for SharpPictures {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SharpPictures")
    }
}

impl SharpPictures {
    pub(crate) fn share(&self) -> Self {
        Self {
            painter: self.painter.clone(),
            made: self.made.clone(),
        }
    }
}

/// The factor a layer whose pixels reach the canvas through `t` should be drawn larger by, for a
/// picture of `w x h` pixels; `None` when the stored pixels are good enough (shown at their size
/// or smaller, upright). Factors go in steps of the square root of two, so a layer that is
/// scaled a little more or less, moved or turned keeps its picture.
pub fn wanted_scale(t: Transform, w: u32, h: u32) -> Option<f32> {
    let (sx, sy) = t.scale();
    let s = sx.abs().max(sy.abs());
    if !s.is_finite() || s <= 0.0 || w == 0 || h == 0 {
        return None;
    }
    let upright = (t.b.abs() < 1e-4 && t.c.abs() < 1e-4) || (t.a.abs() < 1e-4 && t.d.abs() < 1e-4);
    let mut k = if s <= 1.001 {
        // Shown at its size or smaller: only a turned picture gains (it is resampled at an
        // angle), and only while it is not shown much smaller.
        if upright || s < 0.75 {
            return None;
        }
        2.0
    } else {
        2f32.powf((2.0 * s.log2()).ceil() / 2.0)
    };
    let area = f64::from(w) * f64::from(h);
    let by_area = (MAX_SHARP_PIXELS / area).sqrt() as f32;
    let by_side = MAX_SHARP_SIDE / w.max(h) as f32;
    k = k.min(MAX_SHARP_SCALE).min(by_area).min(by_side);
    (k > 1.01).then_some(k)
}

/// A number that changes when the pixels do (size and tile versions).
fn pixels_key(img: &TiledImage) -> u64 {
    let mut sum = (u64::from(img.width()) << 32) ^ u64::from(img.height());
    for (key, tile) in img.tiles() {
        let h = (u64::from(key.0) << 40) ^ (u64::from(key.1) << 20) ^ tile.version();
        sum = sum.wrapping_add(h.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    }
    sum
}

impl Document {
    /// Gives the document the painter of sharper pictures (`None`: show stored pixels only).
    /// Pictures made by another painter are forgotten.
    pub fn set_sharp_painter(&mut self, painter: Option<Arc<dyn SharpPainter>>) {
        self.sharp = SharpPictures {
            painter,
            made: Arc::default(),
        };
    }

    /// Whether `painter` is the document's painter.
    pub fn has_sharp_painter(&self, painter: &Arc<dyn SharpPainter>) -> bool {
        self.sharp
            .painter
            .as_ref()
            .is_some_and(|p| Arc::ptr_eq(p, painter))
    }

    pub(crate) fn share_sharp(&self) -> SharpPictures {
        self.sharp.share()
    }

    /// Whether layer `id` is drawn by a painter instead of showing its stored pixels when shown
    /// larger: text, tables and picture frames without a mask or a warp (a mask is looked up in
    /// the layer's own pixels, which the sharper picture does not share).
    fn sharp_candidate(&self, id: LayerId) -> bool {
        (self.text(id).is_some() || self.table(id).is_some() || self.imageframe(id).is_some())
            && self.mask(id).is_none()
            && self.warp(id).is_none()
    }

    /// The sharper picture of layer `id` and the factor it is drawn larger by, when there is
    /// one (see the module notes). Worked out on the first call and kept.
    pub fn sharp_picture(&self, id: LayerId) -> Option<(f32, Arc<TiledImage>)> {
        let painter = self.sharp.painter.as_ref()?;
        if !self.sharp_candidate(id) {
            return None;
        }
        let pixels = self.pixels(id)?;
        let k = wanted_scale(
            self.effective_transform(id),
            pixels.width(),
            pixels.height(),
        )?;
        // No larger than twice the canvas: more would only be cut off or shown smaller again.
        let (cw, ch) = self.canvas_size();
        let k = k.min(2.0 * cw.max(ch) as f32 / pixels.width().max(pixels.height()) as f32);
        if k <= 1.01 {
            return None;
        }
        let key = pixels_key(pixels);
        if let Ok(made) = self.sharp.made.lock()
            && let Some(e) = made.get(&id)
            && e.key == key
            && e.k == k
        {
            return Some((k, e.image.clone()));
        }
        let mut image = painter.paint(self, id, k)?;
        if image.depth() != pixels.depth() {
            image.set_depth(pixels.depth());
        }
        let image = Arc::new(image);
        if let Ok(mut made) = self.sharp.made.lock() {
            made.insert(
                id,
                Entry {
                    key,
                    k,
                    image: image.clone(),
                },
            );
            made.retain(|l, _| self.layer(*l).is_some());
        }
        Some((k, image))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_factor_follows_the_scale_in_steps_and_stays_within_limits() {
        let id = Transform::IDENTITY;
        assert_eq!(wanted_scale(id, 100, 100), None);
        assert_eq!(wanted_scale(Transform::translate(3.5, 2.0), 100, 100), None);
        let half = Transform::scale_about(0.5, 0.5, (0.0, 0.0));
        assert_eq!(wanted_scale(half, 100, 100), None);
        let k = wanted_scale(Transform::scale_about(3.0, 3.0, (0.0, 0.0)), 100, 100).unwrap();
        assert_eq!(k, 4.0);
        // A turned picture at its own size is drawn twice as large.
        let turned = Transform::rotate_about(17.0, (0.0, 0.0));
        assert_eq!(wanted_scale(turned, 100, 100), Some(2.0));
        let quarter = Transform::rotate_about(90.0, (0.0, 0.0));
        assert_eq!(wanted_scale(quarter, 100, 100), None);
        // Huge scales and big pictures are capped.
        let huge = Transform::scale_about(1000.0, 1000.0, (0.0, 0.0));
        assert_eq!(wanted_scale(huge, 10, 10), Some(MAX_SHARP_SCALE));
        let k = wanted_scale(huge, 4000, 4000).unwrap();
        assert!(f64::from(k * 4000.0).powi(2) <= MAX_SHARP_PIXELS * 1.001);
        assert_eq!(wanted_scale(huge, 20_000, 20_000), None);
        let nan = Transform::scale_about(f32::NAN, 1.0, (0.0, 0.0));
        assert_eq!(wanted_scale(nan, 10, 10), None);
    }
}
