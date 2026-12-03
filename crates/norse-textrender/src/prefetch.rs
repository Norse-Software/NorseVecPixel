//! Idle glyph prefetch for a [`crate::FontSystem`].
//!
//! Native hinting runs the font's own instructions, so a glyph seen for the first time costs about 19 µs instead of
//! 4 µs (`examples/bench.rs`). The prefetch rasterises ASCII and Latin-1 ahead of time, in idle time, at the sizes
//! and styles the program draws with, so the first opening of a menu or a dialog finds them ready. Never at lower
//! quality: a prefetched glyph is the same bitmap under the same key a draw would make, so no pixel changes, only
//! when the work is done.
//!
//! * **What is queued** ([`Job`]: a resolved style, a size and a subpixel order): what a draw had to rasterise
//!   (`place` notes a run that missed the cache: an integer compare per run), and what the caller seeds for parts not
//!   opened yet ([`crate::FontSystem::prefetch_seed`]).
//! * **How**: [`crate::FontSystem::prefetch_step`] works through the queue until its time budget is spent (each
//!   character at all four quarter-pixel positions, so the hinted outline is made once). A character the style's own
//!   faces do not have is skipped (the last-resort scan stays with real text).
//! * **Health**: the caller steps it only when idle (no frame waiting, no game or power saver running), a
//!   millisecond at a time, and stops once the queue is empty. At most [`MAX_JOBS`] jobs and [`ATLAS_CAP`] bytes of
//!   atlas; counters in [`PrefetchStats`]. A config change empties the queue (the styles are rebuilt); seed again.

// Source: the original engine's `src/text/prefetch.rs`.

use crate::atlas::SUBPIXEL_BINS;
use crate::render::Subpixel;
use crate::system::FontSystem;
use std::collections::{HashSet, VecDeque};
use std::time::{Duration, Instant};

/// What one job rasterises: printable ASCII and Latin-1 (U+00A0 to U+00FF).
pub fn prefetch_chars() -> impl Iterator<Item = char> {
    (0x20u32..=0x7E).chain(0xA0..=0xFF).filter_map(char::from_u32)
}
const CHARS: usize = 95 + 96;

/// At most this many jobs are queued or done per config (a few sizes per part, bold and regular, grey and LCD).
pub const MAX_JOBS: usize = 64;
/// The prefetch stops when the glyph atlases (A8 + LCD) hold this many bytes.
pub const ATLAS_CAP: usize = 12 << 20;

/// One style at one size in one subpixel order.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) struct Job {
    pub style: u16,
    pub size_q: u16,
    pub sub: Subpixel,
}

/// What the prefetch did.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PrefetchStats {
    /// Jobs finished, and jobs waiting.
    pub jobs_done: u64,
    pub queued: u64,
    /// Glyphs rasterised by the prefetch (not counting ones a draw had made already).
    pub glyphs: u64,
    /// Characters the style's faces do not have (left to real text).
    pub skipped: u64,
    /// Time spent rasterising, in µs, and the number of steps it took.
    pub busy_us: u64,
    pub steps: u64,
    /// Stopped because the atlases reached [`ATLAS_CAP`] or the queue [`MAX_JOBS`].
    pub capped: bool,
}

#[derive(Default)]
pub(crate) struct Prefetch {
    queue: VecDeque<Job>,
    /// Queued or done since the last config change.
    known: HashSet<Job>,
    /// The next character of the head job.
    at: usize,
    pub stats: PrefetchStats,
}

impl Prefetch {
    pub(crate) fn add(&mut self, job: Job) {
        if self.known.contains(&job) {
            return;
        }
        if self.known.len() >= MAX_JOBS {
            self.stats.capped = true;
            return;
        }
        self.known.insert(job);
        self.queue.push_back(job);
        self.stats.queued = self.queue.len() as u64;
    }
    /// A config change: the styles are rebuilt, so the jobs mean nothing any more.
    pub(crate) fn reset(&mut self) {
        self.queue.clear();
        self.known.clear();
        self.at = 0;
        self.stats.queued = 0;
        self.stats.capped = false;
    }
}

impl FontSystem {
    /// `place` rasterised something for this run: the rest of the style's ASCII and Latin-1 at this size is worth
    /// having (queued, done in idle time).
    pub(crate) fn prefetch_saw(&mut self, style: u16, px: f32, sub: Subpixel) {
        let size_q = (px * 4.0).round().clamp(1.0, 65535.0) as u16;
        self.prefetch.add(Job { style, size_q, sub });
    }

    /// Queue ASCII and Latin-1 for text that will be drawn in part `part` (`None`: no part) at `px` device pixels,
    /// greyscale and, when `lcd` is an LCD order, also in that order (LCD text falls back to greyscale inside
    /// layers, so both are drawn). The scope and part in force are kept.
    pub fn prefetch_seed(&mut self, part: Option<&str>, px: f32, bold: bool, lcd: Subpixel) {
        if px <= 0.0 || !px.is_finite() {
            return;
        }
        let saved = (self.part.clone(), self.scope.clone(), self.cur);
        self.set_part(part);
        let st = self.cur_style(bold);
        let px = px * self.factor(st);
        (self.part, self.scope, self.cur) = saved;
        if !self.render.antialias {
            return;
        }
        self.prefetch_saw(st, px, Subpixel::None);
        let sub = if self.render.subpixel == Subpixel::Auto { lcd } else { self.render.subpixel };
        if sub.is_lcd() {
            self.prefetch_saw(st, px, sub);
        }
    }

    /// Work is waiting.
    pub fn prefetch_pending(&self) -> bool {
        !self.prefetch.queue.is_empty()
    }

    pub fn prefetch_stats(&self) -> PrefetchStats {
        self.prefetch.stats
    }

    /// Rasterise queued glyphs until `budget` is spent. Returns whether work is left. Changes no pixel: every glyph
    /// is the one a draw would make under the same key.
    pub fn prefetch_step(&mut self, budget: Duration) -> bool {
        let t = Instant::now();
        let bins = if self.positioned() { SUBPIXEL_BINS as u8 } else { 1 };
        self.prefetch.stats.steps += 1;
        'jobs: while let Some(&job) = self.prefetch.queue.front() {
            let px = job.size_q as f32 / 4.0;
            while self.prefetch.at < CHARS {
                if self.cache.mask.data.len() + self.cache.lcd.data.len() >= ATLAS_CAP || self.cache.is_full() {
                    self.prefetch.stats.capped = true;
                    self.prefetch.queue.clear();
                    self.prefetch.at = 0;
                    break 'jobs;
                }
                let c = prefetch_chars().nth(self.prefetch.at).unwrap_or(' ');
                self.prefetch.at += 1;
                match self.lookup_in(c, job.style, false) {
                    Some(Some((face, gid))) => {
                        let before = self.cache.rasterised;
                        for sub in 0..bins {
                            self.glyph_gid_as(face, gid, px, sub, job.sub);
                        }
                        self.prefetch.stats.glyphs += self.cache.rasterised - before;
                    }
                    Some(None) => {}
                    None => self.prefetch.stats.skipped += 1,
                }
                if t.elapsed() >= budget {
                    break 'jobs;
                }
            }
            self.prefetch.queue.pop_front();
            self.prefetch.at = 0;
            self.prefetch.stats.jobs_done += 1;
        }
        self.prefetch.stats.queued = self.prefetch.queue.len() as u64;
        self.prefetch.stats.busy_us += t.elapsed().as_micros() as u64;
        self.prefetch_pending()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_set_is_ascii_and_latin1() {
        assert_eq!(prefetch_chars().count(), CHARS);
        assert!(prefetch_chars().any(|c| c == 'å') && prefetch_chars().any(|c| c == '~') && !prefetch_chars().any(|c| c == '\u{7F}'));
    }

    #[test]
    fn jobs_are_queued_once_and_capped() {
        let mut p = Prefetch::default();
        let j = Job { style: 0, size_q: 52, sub: Subpixel::None };
        p.add(j);
        p.add(j);
        assert_eq!(p.queue.len(), 1);
        for i in 0..(MAX_JOBS as u16 + 4) {
            p.add(Job { style: 1, size_q: i + 1, sub: Subpixel::None });
        }
        assert_eq!(p.known.len(), MAX_JOBS);
        assert!(p.stats.capped);
        p.reset();
        assert!(p.queue.is_empty() && p.known.is_empty() && !p.stats.capped);
    }
}
