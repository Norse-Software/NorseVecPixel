//! Time of layers and clips, frame-by-frame cels and markers.
//!
//! TIME MAPS. Every layer can have its own clock (`TimeMap`): it starts later (offset), runs
//! faster or slower (speed = stretch), backwards (reverse), stands still (freeze frame), loops
//! or ping-pongs, or follows a remap curve (keys from document time to the layer's own time,
//! whose easing gives speed ramps). A group's clock is the clock of everything inside it, so a
//! group or a symbol instance is a clip with its own timeline (a "precomp"); clocks nest.
//! A layer's local time = its own map applied to its parent's local time, from the top down
//! (`local_time`). Tracks of a layer are evaluated at its local time.
//!
//! SYMBOLS AS CLIPS. The tracks of a symbol's master layers drive the copies inside every
//! instance, each at the instance's local time (`pose::pose_clips`): one master animation,
//! many instances, each offset, looped, stretched or remapped on its own. A symbol instance
//! inside a master plays that symbol (nesting, at most `MAX_CLIP_DEPTH` deep).
//!
//! CELS. A frame layer is a group whose children are drawings (cels). Its `CelSheet` says from
//! which (local) time which cel shows: exposures with hold times, like an exposure sheet.
//! Posing shows exactly the exposed cel (or none for a blank exposure) and hides the others.
//!
//! MARKERS. Named, coloured points (or spans) on the document's timeline or on a layer, for
//! jumping and for chapter/subtitle lists (`markers_srt`, `markers_chapters`).

use std::sync::Arc;

use crate::document::Document;
use crate::layer::LayerId;

use super::curve::{Key, evaluate};
use super::time::{FLICKS, Fps, MAX_TIME, Time};

/// Slowest and fastest clip speed (fractions of normal speed).
pub const MIN_SPEED: f64 = 0.01;
pub const MAX_SPEED: f64 = 100.0;
/// Most remap keys of one layer.
pub const MAX_REMAP_KEYS: usize = 2000;
/// Most layers with their own clock.
pub const MAX_TIME_MAPS: usize = 4000;
/// Most frame layers, and most exposures of one frame layer.
pub const MAX_FRAME_LAYERS: usize = 2000;
pub const MAX_EXPOSURES: usize = 10_000;
/// Most markers of a document, longest marker name (bytes).
pub const MAX_MARKERS: usize = 2000;
pub const MAX_MARKER_NAME: usize = 200;
/// Deepest nesting of symbol clips (a clip inside a clip ...).
pub const MAX_CLIP_DEPTH: usize = 4;
/// Deepest layer tree walked for a local time.
pub const MAX_TREE_DEPTH: usize = 64;

/// What a clip does outside its length.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LoopMode {
    /// Plays once: holds its first frame before and its last frame after.
    #[default]
    Once,
    /// Starts again at the beginning.
    Loop,
    /// Plays forwards, then backwards, then forwards ...
    PingPong,
}

impl LoopMode {
    pub const WORDS: [&'static str; 3] = ["once", "loop", "pingpong"];

    pub fn word(self) -> &'static str {
        match self {
            LoopMode::Once => "once",
            LoopMode::Loop => "loop",
            LoopMode::PingPong => "pingpong",
        }
    }

    pub fn parse(w: &str) -> Option<LoopMode> {
        Some(match w.trim().to_ascii_lowercase().as_str() {
            "once" | "hold" => LoopMode::Once,
            "loop" | "cycle" => LoopMode::Loop,
            "pingpong" | "ping_pong" | "ping-pong" => LoopMode::PingPong,
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            LoopMode::Once => "Play once",
            LoopMode::Loop => "Loop",
            LoopMode::PingPong => "Ping-pong",
        }
    }
}

/// The clock of a layer or clip (see the module comment).
#[derive(Clone, Debug, PartialEq)]
pub struct TimeMap {
    /// The document time at which the clip's own time zero plays.
    pub offset: Time,
    /// 1 = normal speed, 0.5 = half speed (stretched to twice the length).
    pub speed: f64,
    /// Plays backwards from the end of its length.
    pub reverse: bool,
    pub mode: LoopMode,
    /// Length of the clip's own time (for loops, ping-pong, reverse and "play once"); zero =
    /// the document's duration.
    pub length: Time,
    /// Freeze frame: the clip shows this one moment of its own time all the time.
    pub freeze: Option<Time>,
    /// Time remap: keys from document time (key time) to the clip's own time in seconds (the
    /// key's first number). When present they replace offset, speed and reverse; their easing
    /// makes speed ramps. Loop mode and length still apply.
    pub remap: Vec<Key>,
    /// Posterize time: the clip's own time moves in steps of `1 / posterize` seconds (a lower
    /// frame rate, the "on twos" look of hand animation); 0 = off. At most `MAX_POSTERIZE`.
    pub posterize: f64,
}

/// Highest step rate of posterized time (frames per second).
pub const MAX_POSTERIZE: f64 = 240.0;

impl Default for TimeMap {
    fn default() -> Self {
        TimeMap {
            offset: Time::ZERO,
            speed: 1.0,
            reverse: false,
            mode: LoopMode::Once,
            length: Time::ZERO,
            freeze: None,
            remap: Vec::new(),
            posterize: 0.0,
        }
    }
}

impl TimeMap {
    /// Whether the map changes nothing (a layer that has it may as well have none).
    pub fn is_identity(&self) -> bool {
        self.offset == Time::ZERO
            && self.speed == 1.0
            && !self.reverse
            && self.mode == LoopMode::Once
            && self.length == Time::ZERO
            && self.freeze.is_none()
            && self.remap.is_empty()
            && self.posterize == 0.0
    }

    /// The map made safe: speed in range, times inside the document's range, remap keys
    /// sorted, unique and finite.
    pub fn cleaned(mut self) -> TimeMap {
        self.offset = self.offset.clamped();
        self.speed = if self.speed.is_finite() {
            self.speed.abs().clamp(MIN_SPEED, MAX_SPEED)
        } else {
            1.0
        };
        self.length = Time(self.length.0.clamp(0, MAX_TIME));
        self.freeze = self.freeze.map(Time::clamped);
        self.posterize = if self.posterize.is_finite() && self.posterize >= 0.1 {
            self.posterize.min(MAX_POSTERIZE)
        } else {
            0.0
        };
        self.remap = std::mem::take(&mut self.remap)
            .into_iter()
            .map(Key::cleaned)
            .collect();
        self.remap.sort_by_key(|k| k.t);
        self.remap.dedup_by_key(|k| k.t);
        self.remap.truncate(MAX_REMAP_KEYS);
        for k in &mut self.remap {
            k.v[0] = k.v[0].clamp(-(MAX_TIME / FLICKS) as f64, (MAX_TIME / FLICKS) as f64);
            k.v[1] = 0.0;
            k.v[2] = 0.0;
            k.v[3] = 0.0;
        }
        self
    }

    /// The clip's own time at parent time `t`; `doc_len` = the document's duration (used when
    /// the map has no length of its own). Exact for whole speeds; no allocation.
    pub fn local(&self, t: Time, doc_len: Time) -> Time {
        if let Some(f) = self.freeze {
            return f;
        }
        let len = if self.length.0 > 0 {
            self.length.0
        } else {
            doc_len.0.max(1)
        };
        let u = if !self.remap.is_empty() {
            match evaluate(&self.remap, t, 1, false) {
                Some(v) => Time::from_seconds(v[0]).0,
                None => t.0,
            }
        } else {
            let d = (t.0 as i128 - self.offset.0 as i128)
                .clamp(-(MAX_TIME as i128), MAX_TIME as i128) as i64;
            let mut u = if self.speed == 1.0 {
                d
            } else {
                (d as f64 * self.speed).round() as i64
            };
            if self.reverse {
                u = len - u;
            }
            u
        };
        let u = wrap(u, len, self.mode);
        Time(self.stepped(u))
    }

    /// Posterize time: `u` (flicks) cut down to the step it falls in.
    fn stepped(&self, u: i64) -> i64 {
        if self.posterize <= 0.0 || !self.posterize.is_finite() {
            return u;
        }
        let step = (FLICKS as f64 / self.posterize.min(MAX_POSTERIZE)).round() as i64;
        if step <= 1 {
            return u;
        }
        u.div_euclid(step) * step
    }

    /// The parent time span `[a, b)` this clip covers when it plays once at its speed (for the
    /// clip bar of the timeline); `None` for remapped or frozen clips.
    pub fn span(&self, doc_len: Time) -> Option<(Time, Time)> {
        if self.freeze.is_some() || !self.remap.is_empty() {
            return None;
        }
        let len = if self.length.0 > 0 {
            self.length.0
        } else {
            doc_len.0
        };
        let dur = (len as f64 / self.speed).round() as i64;
        Some((
            self.offset,
            Time((self.offset.0 as i128 + dur as i128).clamp(0, MAX_TIME as i128) as i64),
        ))
    }

    /// Remap keys for a speed ramp: the clip runs at `from` times normal speed at `start` and
    /// at `to` at `end` (eased), keeping its time at `start` where it is now. Before `start` and
    /// after `end` the speeds stay constant; returns the keys (document time -> clip seconds).
    pub fn speed_ramp(
        &self,
        start: Time,
        end: Time,
        from: f64,
        to: f64,
        doc_len: Time,
    ) -> Vec<Key> {
        let (start, end) = if end > start {
            (start, end)
        } else {
            (end, start)
        };
        let from = from.clamp(MIN_SPEED, MAX_SPEED);
        let to = to.clamp(MIN_SPEED, MAX_SPEED);
        let at_start = self.local(start, doc_len).seconds();
        let span = (end.0 - start.0) as f64 / FLICKS as f64;
        // The clip time covered while the speed changes: the mean speed times the span.
        let at_end = at_start + span * (from + to) / 2.0;
        let mut a = Key::new(start, [at_start, 0.0, 0.0, 0.0]);
        let mut b = Key::new(end, [at_end, 0.0, 0.0, 0.0]);
        // Constant speed outside: two more keys a second away keep the slope.
        let mut out = Vec::with_capacity(4);
        if start.0 > 0 {
            let s0 = Time((start.0 - FLICKS).max(0));
            let back = (start.0 - s0.0) as f64 / FLICKS as f64 * from;
            out.push(Key::new(s0, [at_start - back, 0.0, 0.0, 0.0]));
        }
        // The curve leaves `a` at the old speed and arrives at `b` at the new one (the ease
        // speeds are in clip seconds per second), easing between them.
        a.out = super::curve::Interp::Bezier;
        a.ease_out = super::curve::Ease {
            speed: from,
            influence: 0.5,
        };
        b.inn = super::curve::Interp::Bezier;
        b.ease_in = super::curve::Ease {
            speed: to,
            influence: 0.5,
        };
        out.push(a);
        out.push(b);
        out.push(Key::new(
            Time((end.0 + FLICKS).min(MAX_TIME)),
            [at_end + to, 0.0, 0.0, 0.0],
        ));
        out
    }
}

/// Folds clip time `u` into `0..len` by the loop mode.
fn wrap(u: i64, len: i64, mode: LoopMode) -> i64 {
    let len = len.max(1);
    match mode {
        LoopMode::Once => u.clamp(0, len),
        LoopMode::Loop => u.rem_euclid(len),
        LoopMode::PingPong => {
            let p = u.rem_euclid(2 * len);
            if p <= len { p } else { 2 * len - p }
        }
    }
}

/// One exposure of a frame layer: from `t` (the layer's own time) on, `cel` shows (`None` =
/// a blank frame) until the next exposure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Exposure {
    pub t: Time,
    pub cel: Option<LayerId>,
}

/// The exposure sheet of a frame layer (a group whose children are the cels).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CelSheet {
    /// Sorted by time, never two at the same time.
    pub exposures: Vec<Exposure>,
}

impl CelSheet {
    /// The cel showing at `t` (none before the first exposure).
    pub fn exposed_at(&self, t: Time) -> Option<LayerId> {
        let i = self.exposures.partition_point(|e| e.t <= t);
        if i == 0 {
            return None;
        }
        self.exposures[i - 1].cel
    }

    /// The index of the exposure showing at `t`.
    pub fn index_at(&self, t: Time) -> Option<usize> {
        let i = self.exposures.partition_point(|e| e.t <= t);
        (i > 0).then(|| i - 1)
    }

    /// How long exposure `i` holds (the last one holds until `end`).
    pub fn hold(&self, i: usize, end: Time) -> Time {
        let Some(e) = self.exposures.get(i) else {
            return Time::ZERO;
        };
        let next = self.exposures.get(i + 1).map_or(end, |n| n.t);
        Time((next.0 - e.t.0).max(0))
    }

    /// Shows `cel` from `t` on (replacing an exposure at exactly `t`).
    pub fn set(&mut self, t: Time, cel: Option<LayerId>) {
        let t = t.clamped();
        match self.exposures.binary_search_by_key(&t, |e| e.t) {
            Ok(i) => self.exposures[i].cel = cel,
            Err(i) => {
                if self.exposures.len() < MAX_EXPOSURES {
                    self.exposures.insert(i, Exposure { t, cel });
                }
            }
        }
    }

    /// Makes exposure `i` hold for `len`, moving every later exposure by the difference (an
    /// exposure sheet's ripple). Refused for a length of zero.
    pub fn set_hold(&mut self, i: usize, len: Time, end: Time) -> bool {
        if len.0 <= 0 || i >= self.exposures.len() {
            return false;
        }
        let old = self.hold(i, end);
        let d = len.0 - old.0;
        if d == 0 {
            return true;
        }
        if i + 1 == self.exposures.len() {
            // The last one: nothing to move; a later blank shows where it should stop.
            let stop = Time(self.exposures[i].t.0 + len.0);
            if d < 0 {
                self.set(stop, None);
            }
            return true;
        }
        for e in &mut self.exposures[i + 1..] {
            e.t = Time((e.t.0 + d).clamp(0, MAX_TIME));
        }
        true
    }

    /// Removes the exposure at exactly `t`; with `ripple` the later ones move up by its hold.
    pub fn remove(&mut self, t: Time, ripple: bool, end: Time) -> bool {
        let Ok(i) = self.exposures.binary_search_by_key(&t, |e| e.t) else {
            return false;
        };
        let hold = self.hold(i, end);
        self.exposures.remove(i);
        if ripple {
            for e in &mut self.exposures[i..] {
                e.t = Time((e.t.0 - hold.0).max(0));
            }
        }
        true
    }

    /// Times of the exposures that show a different drawing from the one before (the drawings
    /// onion skin steps over), around `t`: up to `before` earlier and `after` later ones,
    /// nearest first, written into `out` (cleared; no allocation once it has room).
    pub fn neighbours(&self, t: Time, before: usize, after: usize, out: &mut Vec<(i32, LayerId)>) {
        out.clear();
        let Some(cur) = self.index_at(t) else {
            // Before the first exposure: only later ones.
            let mut n = 0;
            for e in &self.exposures {
                if n >= after {
                    break;
                }
                if let Some(c) = e.cel {
                    n += 1;
                    out.push((n as i32, c));
                }
            }
            return;
        };
        let here = self.exposures[cur].cel;
        let mut last = here;
        let mut n = 0;
        for e in self.exposures[..cur].iter().rev() {
            if n >= before {
                break;
            }
            if e.cel != last {
                last = e.cel;
                if let Some(c) = e.cel {
                    n += 1;
                    out.push((-(n as i32), c));
                }
            }
        }
        let mut last = here;
        let mut n = 0;
        for e in &self.exposures[cur + 1..] {
            if n >= after {
                break;
            }
            if e.cel != last {
                last = e.cel;
                if let Some(c) = e.cel {
                    n += 1;
                    out.push((n as i32, c));
                }
            }
        }
    }

    /// The sheet made safe: sorted, unique times, capped.
    pub fn cleaned(mut self) -> CelSheet {
        for e in &mut self.exposures {
            e.t = Time(e.t.0.clamp(0, MAX_TIME));
        }
        self.exposures.sort_by_key(|e| e.t);
        self.exposures.dedup_by_key(|e| e.t);
        self.exposures.truncate(MAX_EXPOSURES);
        self
    }
}

/// Colours a marker can have (names for the panels and the API).
pub const MARKER_COLOURS: [(&str, [u8; 3]); 8] = [
    ("red", [220, 70, 70]),
    ("orange", [235, 150, 50]),
    ("yellow", [225, 205, 60]),
    ("green", [80, 185, 95]),
    ("cyan", [70, 190, 210]),
    ("blue", [80, 130, 230]),
    ("violet", [160, 100, 220]),
    ("grey", [150, 150, 150]),
];

/// A marker: a named point (or span) on the document's timeline, or on a layer.
#[derive(Clone, Debug, PartialEq)]
pub struct Marker {
    pub id: u32,
    pub t: Time,
    /// Zero for a point; a span otherwise (a chapter or subtitle length).
    pub duration: Time,
    pub name: String,
    /// Index into `MARKER_COLOURS`.
    pub colour: u8,
    /// A layer marker (`None` = a marker of the whole timeline).
    pub layer: Option<LayerId>,
}

impl Marker {
    pub fn new(t: Time, name: &str) -> Marker {
        Marker {
            id: 0,
            t,
            duration: Time::ZERO,
            name: clean_name(name),
            colour: 0,
            layer: None,
        }
    }

    pub fn rgb(&self) -> [u8; 3] {
        MARKER_COLOURS[(self.colour as usize).min(MARKER_COLOURS.len() - 1)].1
    }

    pub fn cleaned(mut self) -> Marker {
        self.t = Time(self.t.0.clamp(0, MAX_TIME));
        self.duration = Time(self.duration.0.clamp(0, MAX_TIME));
        self.name = clean_name(&self.name);
        self.colour = self.colour.min(MARKER_COLOURS.len() as u8 - 1);
        self
    }
}

/// A marker name: control characters dropped, white space collapsed, at most
/// `MAX_MARKER_NAME` bytes.
pub fn clean_name(s: &str) -> String {
    let mut out = String::new();
    for w in s.split_whitespace() {
        let w: String = w.chars().filter(|c| !c.is_control()).collect();
        if w.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&w);
    }
    if out.len() > MAX_MARKER_NAME {
        let mut cut = MAX_MARKER_NAME;
        while !out.is_char_boundary(cut) {
            cut -= 1;
        }
        out.truncate(cut);
    }
    out
}

/// A colour index from a name or a number.
pub fn marker_colour(word: &str) -> Option<u8> {
    let w = word.trim().to_ascii_lowercase();
    if let Some(i) = MARKER_COLOURS.iter().position(|(n, _)| *n == w) {
        return Some(i as u8);
    }
    w.parse::<u8>()
        .ok()
        .filter(|&i| (i as usize) < MARKER_COLOURS.len())
}

/// `HH:MM:SS,mmm` (SRT) or `HH:MM:SS.mmm` of a time.
fn clock(t: Time, comma: bool) -> String {
    let ms = (t.0.max(0) as i128 * 1000 / FLICKS as i128) as i64;
    let (h, m, s, f) = (
        ms / 3_600_000,
        (ms / 60_000) % 60,
        (ms / 1000) % 60,
        ms % 1000,
    );
    let sep = if comma { ',' } else { '.' };
    format!("{h:02}:{m:02}:{s:02}{sep}{f:03}")
}

/// The timeline markers as a SubRip subtitle file: each marker is a subtitle from its time to
/// its end (its span, else the next marker, else two seconds later, never past `end`).
pub fn markers_srt(markers: &[Marker], end: Time) -> String {
    let list: Vec<&Marker> = markers.iter().filter(|m| m.layer.is_none()).collect();
    let mut out = String::new();
    for (i, m) in list.iter().enumerate() {
        let stop = if m.duration.0 > 0 {
            Time(m.t.0 + m.duration.0)
        } else {
            list.get(i + 1)
                .map(|n| n.t)
                .filter(|n| *n > m.t)
                .unwrap_or(Time(m.t.0 + 2 * FLICKS))
        };
        let stop = Time(stop.0.min(end.0.max(m.t.0 + 1)));
        let text = if m.name.is_empty() { "Marker" } else { &m.name };
        out.push_str(&format!(
            "{}\n{} --> {}\n{}\n\n",
            i + 1,
            clock(m.t, true),
            clock(stop, true),
            text
        ));
    }
    out
}

/// The timeline markers as a chapter list: one `HH:MM:SS.mmm Name` line per marker, sorted. A
/// list that does not start at zero gets an "Intro" chapter first (video sites want one there).
pub fn markers_chapters(markers: &[Marker]) -> String {
    let mut out = String::new();
    let mut list: Vec<&Marker> = markers.iter().filter(|m| m.layer.is_none()).collect();
    list.sort_by_key(|m| m.t);
    if list.first().is_some_and(|m| m.t.0 > 0) {
        out.push_str("00:00:00.000 Intro\n");
    }
    for m in list {
        let text = if m.name.is_empty() {
            "Chapter"
        } else {
            &m.name
        };
        out.push_str(&format!("{} {}\n", clock(m.t, false), text));
    }
    out
}

impl super::AnimData {
    /// The clock of a layer (`None` = it runs on its parent's clock).
    pub fn time_map(&self, layer: LayerId) -> Option<&TimeMap> {
        self.maps.get(&layer).map(|m| m.as_ref())
    }

    /// Whether any layer has its own clock.
    pub fn has_time_maps(&self) -> bool {
        !self.maps.is_empty()
    }

    /// The layers with their own clock.
    pub fn time_mapped_layers(&self) -> impl Iterator<Item = (LayerId, &TimeMap)> {
        self.maps.iter().map(|(&k, v)| (k, v.as_ref()))
    }

    /// Sets (or with an identity map / `None` removes) the clock of a layer.
    pub fn set_time_map(&mut self, layer: LayerId, map: Option<TimeMap>) {
        match map.map(TimeMap::cleaned).filter(|m| !m.is_identity()) {
            Some(m) => {
                if self.maps.len() >= MAX_TIME_MAPS && !self.maps.contains_key(&layer) {
                    return;
                }
                self.maps.insert(layer, Arc::new(m));
            }
            None => {
                self.maps.remove(&layer);
            }
        }
        self.touch();
    }

    /// The exposure sheet of a frame layer.
    pub fn cel_sheet(&self, layer: LayerId) -> Option<&CelSheet> {
        self.cels.get(&layer).map(|c| c.as_ref())
    }

    /// Whether `layer` is a frame layer.
    pub fn is_frame_layer(&self, layer: LayerId) -> bool {
        self.cels.contains_key(&layer)
    }

    /// The frame layers and their sheets.
    pub fn cel_sheets(&self) -> impl Iterator<Item = (LayerId, &CelSheet)> {
        self.cels.iter().map(|(&k, v)| (k, v.as_ref()))
    }

    /// Sets (or with `None` removes) the exposure sheet of a frame layer.
    pub fn set_cel_sheet(&mut self, layer: LayerId, sheet: Option<CelSheet>) {
        match sheet {
            Some(s) => {
                if self.cels.len() >= MAX_FRAME_LAYERS && !self.cels.contains_key(&layer) {
                    return;
                }
                self.cels.insert(layer, Arc::new(s.cleaned()));
            }
            None => {
                self.cels.remove(&layer);
            }
        }
        self.touch();
    }

    /// The markers, sorted by time.
    pub fn markers(&self) -> &[Marker] {
        &self.markers
    }

    pub fn marker(&self, id: u32) -> Option<&Marker> {
        self.markers.iter().find(|m| m.id == id)
    }

    /// Adds a marker; returns its id (`None` past the cap).
    pub fn add_marker(&mut self, marker: Marker) -> Option<u32> {
        if self.markers.len() >= MAX_MARKERS {
            return None;
        }
        let id = self.markers.iter().map(|m| m.id).max().unwrap_or(0) + 1;
        let mut m = marker.cleaned();
        m.id = id;
        self.markers.push(m);
        self.markers.sort_by_key(|m| (m.t, m.id));
        self.touch();
        Some(id)
    }

    /// Replaces the marker with the same id.
    pub fn set_marker(&mut self, marker: Marker) -> bool {
        let m = marker.cleaned();
        let Some(slot) = self.markers.iter_mut().find(|x| x.id == m.id) else {
            return false;
        };
        *slot = m;
        self.markers.sort_by_key(|m| (m.t, m.id));
        self.touch();
        true
    }

    pub fn remove_marker(&mut self, id: u32) -> Option<Marker> {
        let i = self.markers.iter().position(|m| m.id == id)?;
        self.touch();
        Some(self.markers.remove(i))
    }

    /// Installs markers read from a file (ids kept when unique, made safe, capped).
    pub fn load_markers(&mut self, list: Vec<Marker>) {
        self.markers.clear();
        for m in list.into_iter().take(MAX_MARKERS) {
            let mut m = m.cleaned();
            if m.id == 0 || self.markers.iter().any(|x| x.id == m.id) {
                m.id = self.markers.iter().map(|x| x.id).max().unwrap_or(0) + 1;
            }
            self.markers.push(m);
        }
        self.markers.sort_by_key(|m| (m.t, m.id));
        self.touch();
    }

    /// The next (or previous) marker time after (before) `t`, for jumping; layer markers count
    /// only for the layers in `layers`.
    pub fn marker_after(&self, t: Time, forward: bool, layers: &[LayerId]) -> Option<Time> {
        let ok = |m: &&Marker| m.layer.is_none_or(|l| layers.contains(&l));
        if forward {
            self.markers.iter().filter(ok).map(|m| m.t).find(|&m| m > t)
        } else {
            self.markers
                .iter()
                .filter(ok)
                .map(|m| m.t)
                .rev()
                .find(|&m| m < t)
        }
    }
}

/// The local time of `layer` at document time `t`: the clocks of its ancestors and its own,
/// from the top down. No allocation; `t` itself when no layer has a clock.
pub fn local_time(doc: &Document, data: &super::AnimData, layer: LayerId, t: Time) -> Time {
    if data.maps.is_empty() {
        return t;
    }
    let mut chain = [LayerId(0); MAX_TREE_DEPTH];
    let mut n = 0;
    let mut cur = Some(layer);
    while let Some(c) = cur {
        if n == MAX_TREE_DEPTH {
            break;
        }
        chain[n] = c;
        n += 1;
        cur = doc.layer(c).and_then(|l| l.parent);
    }
    let len = data.setup.duration;
    let mut tt = t;
    for &id in chain[..n].iter().rev() {
        if let Some(m) = data.maps.get(&id) {
            tt = m.local(tt, len);
        }
    }
    tt
}

/// The document time at which `layer` shows local time `local` when its clocks are a plain
/// offset/speed chain (no remap, freeze, reverse or loop in the way): for placing keys of a
/// clocked layer on the document's timeline. `None` when the clocks cannot be turned around.
pub fn parent_time(
    doc: &Document,
    data: &super::AnimData,
    layer: LayerId,
    local: Time,
) -> Option<Time> {
    if data.maps.is_empty() {
        return Some(local);
    }
    let mut tt = local;
    let mut cur = Some(layer);
    let mut depth = 0;
    while let Some(c) = cur {
        depth += 1;
        if depth > MAX_TREE_DEPTH {
            return None;
        }
        if let Some(m) = data.maps.get(&c) {
            if m.freeze.is_some() || !m.remap.is_empty() || m.reverse || m.mode != LoopMode::Once {
                return None;
            }
            tt = Time(m.offset.0 + (tt.0 as f64 / m.speed).round() as i64);
        }
        cur = doc.layer(c).and_then(|l| l.parent);
    }
    Some(tt)
}

/// The frame at which a clip's local time `local` shows in document frame terms (helper for
/// labels): the frame number of `local` at `fps`.
pub fn local_frame(fps: Fps, local: Time) -> i64 {
    fps.frame_at(local)
}
