//! Fitting text to its frame (`nvp_core::TextFit`): the largest size between the fit's smallest
//! and largest size at which the text is shown whole, takes at most the allowed number of lines
//! and breaks no word inside (unless the smallest size cannot avoid it). Found by a binary
//! search over the size, each step a full layout; the answer is kept per text, frame and font
//! set, so a caption is fitted once per change, not once per frame drawn.

use crate::FontLibrary;
use nvp_core::{FrameData, TextData, TextFit};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Mutex;

/// The search stops when the size range is narrower than this (pixels).
const STEP: f32 = 0.25;
/// Most layouts one fit may take (a range of 2..2000 px needs 13).
const MAX_STEPS: u32 = 16;
/// Remembered answers; the whole cache is dropped when it grows past this.
const CACHE_ENTRIES: usize = 1024;

static CACHE: Mutex<Option<HashMap<u64, f32>>> = Mutex::new(None);

/// Whether `data` in `frames` is fitted (a single fixed frame with a fit, text not on a path).
pub(crate) fn applies(data: &TextData, frames: &[&FrameData]) -> Option<TextFit> {
    match frames {
        [f] if !f.auto_size && data.path.is_none() => f.fit.map(TextFit::tamed),
        _ => None,
    }
}

/// `data` drawn at `size` (parts with their own size keep their ratio; the outline follows the
/// fit's ratio, never wider than the stored outline so the picture's padding still holds it).
fn scaled(data: &TextData, size: f32, fit: &TextFit) -> TextData {
    let mut d = data.clone();
    let k = size / data.size.max(1e-3);
    d.size = size;
    for sp in &mut d.spans {
        if let Some(s) = &mut sp.style.size {
            *s = (*s * k).clamp(nvp_core::MIN_FIT_SIZE, nvp_core::MAX_FIT_SIZE);
        }
    }
    d.letter_spacing *= k;
    if let (Some(o), Some(stored)) = (&mut d.outline, &data.outline) {
        o.width = match fit.outline_ratio {
            Some(r) => (r * size).min(stored.width),
            None => stored.width,
        };
    }
    d
}

/// Whether the text fits at `size`.
fn fits(lib: &FontLibrary, data: &TextData, frame: &FrameData, size: f32, fit: &TextFit) -> bool {
    let d = scaled(data, size, fit);
    let Some(laid) = crate::layout::lay_out(lib, &d, &[frame]) else {
        return true;
    };
    if laid.overflow {
        return false;
    }
    let lines: usize = laid.paras.iter().map(|p| p.lay.len()).sum();
    if fit.max_lines > 0 && lines > fit.max_lines as usize {
        return false;
    }
    !breaks_a_word(&laid)
}

/// Whether a line ends inside a word (the engine breaks a word that is wider than the box).
fn breaks_a_word(laid: &crate::layout::Laid) -> bool {
    let word = |c: Option<char>| c.is_some_and(|c| !c.is_whitespace() && c != '-' && c != '\u{ad}');
    for p in &laid.paras {
        let n = p.lay.len();
        for (i, line) in p.lay.lines().enumerate() {
            if i + 1 == n {
                break;
            }
            let end = line.text_range().end;
            let local = p.back(end);
            if p.shy.contains(&local) {
                continue;
            }
            let at = p.range.start + local;
            if at >= p.range.end {
                continue;
            }
            let before = laid.text[..at].chars().next_back();
            let after = laid.text[at..].chars().next();
            if word(before) && word(after) {
                return true;
            }
        }
    }
    false
}

fn key(lib: &FontLibrary, data: &TextData, frame: &FrameData, fit: &TextFit) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    lib.generation().hash(&mut h);
    format!("{data:?}").hash(&mut h);
    // The frame without its fit (in the key below) and its place in a chain.
    format!(
        "{:?}{:?}{:?}{:?}{}{}{:?}{:?}",
        frame.width,
        frame.height,
        frame.insets,
        frame.v_align,
        frame.columns,
        frame.gutter,
        frame.obstacles,
        frame.shape
    )
    .hash(&mut h);
    format!("{fit:?}").hash(&mut h);
    h.finish()
}

/// The size the text is drawn at (the search itself, no cache).
pub(crate) fn search(lib: &FontLibrary, data: &TextData, frame: &FrameData, fit: &TextFit) -> f32 {
    let (lo, hi) = (fit.min_size, fit.max_size);
    if fits(lib, data, frame, hi, fit) {
        return hi;
    }
    if !fits(lib, data, frame, lo, fit) {
        return lo;
    }
    // `lo` always fits, `hi` never does.
    let (mut lo, mut hi) = (lo, hi);
    let mut steps = 0;
    while hi - lo > STEP && steps < MAX_STEPS {
        let mid = 0.5 * (lo + hi);
        if fits(lib, data, frame, mid, fit) {
            lo = mid;
        } else {
            hi = mid;
        }
        steps += 1;
    }
    lo
}

/// The size `data` is drawn at in `frame` under `fit` (cached).
pub fn fitted_size(lib: &FontLibrary, data: &TextData, frame: &FrameData) -> Option<f32> {
    let fit = applies(data, &[frame])?;
    if lib.is_empty() {
        return None;
    }
    let k = key(lib, data, frame, &fit);
    if let Some(v) = CACHE
        .lock()
        .ok()
        .and_then(|c| c.as_ref().and_then(|m| m.get(&k).copied()))
    {
        return Some(v);
    }
    let size = search(lib, data, frame, &fit);
    if let Ok(mut c) = CACHE.lock() {
        let m = c.get_or_insert_with(HashMap::new);
        if m.len() >= CACHE_ENTRIES {
            m.clear();
        }
        m.insert(k, size);
    }
    Some(size)
}

/// `data` and `frames` as they are drawn: when the frame fits its text, the text at the fitted
/// size and the frame without the fit (so it is not fitted twice); `None` when nothing changes.
pub fn fitted(
    lib: &FontLibrary,
    data: &TextData,
    frames: &[&FrameData],
) -> Option<(TextData, FrameData)> {
    let fit = applies(data, frames)?;
    let size = fitted_size(lib, data, frames[0])?;
    let mut frame = frames[0].clone();
    frame.fit = None;
    Some((scaled(data, size, &fit), frame))
}

/// Drops every remembered fit (tests and measurements).
pub fn clear_fit_cache() {
    if let Ok(mut c) = CACHE.lock() {
        *c = None;
    }
}
