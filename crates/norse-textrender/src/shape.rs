//! Text shaping: a string becomes positioned glyphs, with kerning, ligatures,
//! contextual forms, mark positioning, right-to-left text and complex scripts, as HarfBuzz does it
//! (harfrust is HarfBuzz's shaper ported to Rust).
//!
//! 1. Itemise: grapheme clusters (icu_segmenter), a face per cluster (the existing fallback logic,
//!    plus emoji presentation: VS16, ZWJ sequences, flags), the script of each cluster
//!    (unicode-script; Common and Inherited take their neighbour's) and the bidi level
//!    (unicode-bidi, only when the text has right-to-left characters). Runs are maximal stretches
//!    with one face, script and level, reordered visually per paragraph (UAX #9, L2).
//! 2. Shape each run with harfrust (direction, script, language for CJK `locl` forms, ligature
//!    features per style), with a little context on both sides so joining works across runs.
//! 3. Keep the result: a line cache keyed by (text, style, size) with least-recently-used
//!    eviction. A hit hashes the text and compares it; it does not allocate. Measuring and drawing
//!    read the same entry, so they always agree.

// Source: the original engine's `src/text/shape.rs`. Byte offsets from the shaper are checked before slicing.

use crate::config::{self, CjkLocale, Script as FScript};
use crate::face::embolden_px;
use crate::render::Hinting;
use crate::system::{FontSystem, LAYOUT_EM};
use harfrust::{BufferFlags, Direction, Feature, Language, ShapeOptions, ShapePlan, ShaperData, ShaperInstance, Tag, UnicodeBuffer};
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::ops::Range;
use unicode_script::{Script as UScript, UnicodeScript};

/// One positioned glyph of a shaped line, in visual order (left to right).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShapedGlyph {
    pub face: u16,
    /// Glyph id in the face, or [`SKIP`] for a character that draws nothing (controls).
    pub gid: u32,
    /// Where the glyph's origin is, from the start of the line (device px, x right).
    pub x: f32,
    /// Vertical offset from the baseline (device px, y down): marks, superscripts.
    pub y: f32,
    pub advance: f32,
    /// Byte offset in the text of the cluster the glyph belongs to.
    pub cluster: u32,
}

/// A glyph that draws nothing and takes no room (control characters).
pub const SKIP: u32 = u32::MAX;

// ---------------------------------------------------------------------------------------- cache

/// Identity hasher for keys that are already hashes.
#[derive(Default)]
pub(crate) struct IdHash(u64);

impl Hasher for IdHash {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, b: &[u8]) {
        for &x in b {
            self.0 = (self.0 << 8) | x as u64;
        }
    }
    fn write_u64(&mut self, v: u64) {
        self.0 = v;
    }
}

pub(crate) type IdMap<V> = HashMap<u64, V, BuildHasherDefault<IdHash>>;

/// A fast hash of the text and its style and size (FxHash's mixing).
pub(crate) fn key_hash(text: &str, style: u16, px: u32, extra: u32) -> u64 {
    const K: u64 = 0x517c_c1b7_2722_0a95;
    let mut h: u64 = ((style as u64) << 48 ^ (px as u64) << 16 ^ extra as u64).wrapping_mul(K);
    let b = text.as_bytes();
    let (chunks, rem) = b.as_chunks::<8>();
    for c in chunks {
        h = (h.rotate_left(5) ^ u64::from_le_bytes(*c)).wrapping_mul(K);
    }
    let mut last = [0u8; 8];
    last[..rem.len()].copy_from_slice(rem);
    h = (h.rotate_left(5) ^ u64::from_le_bytes(last)).wrapping_mul(K);
    (h.rotate_left(5) ^ b.len() as u64).wrapping_mul(K)
}

pub(crate) struct Line {
    hash: u64,
    text: Box<str>,
    style: u16,
    px: u32,
    pub glyphs: Vec<ShapedGlyph>,
    pub width: f32,
    used: u64,
    live: bool,
}

/// Shaped lines, least recently used out first.
pub(crate) struct LineCache {
    map: IdMap<u32>,
    pub lines: Vec<Line>,
    free: Vec<u32>,
    tick: u64,
    cap: usize,
    scratch: Vec<u64>,
    pub hits: u64,
    pub misses: u64,
}

/// Lines kept. A bar has ~20 texts, a notification centre a few hundred words.
const LINE_CAP: usize = 4096;

impl LineCache {
    pub fn new() -> Self {
        LineCache { map: IdMap::default(), lines: Vec::new(), free: Vec::new(), tick: 0, cap: LINE_CAP, scratch: Vec::new(), hits: 0, misses: 0 }
    }

    pub fn clear(&mut self) {
        self.map.clear();
        for (i, l) in self.lines.iter_mut().enumerate() {
            if l.live {
                l.live = false;
                self.free.push(i as u32);
            }
        }
    }

    pub fn len(&self) -> usize {
        self.lines.len() - self.free.len()
    }

    #[cfg(test)]
    fn set_cap(&mut self, cap: usize) {
        self.cap = cap;
    }

    pub fn find(&mut self, text: &str, style: u16, px: u32) -> Option<u32> {
        let h = key_hash(text, style, px, 0);
        let &i = self.map.get(&h)?;
        let l = &mut self.lines[i as usize];
        if l.style != style || l.px != px || &*l.text != text {
            return None;
        }
        self.tick += 1;
        l.used = self.tick;
        self.hits += 1;
        Some(i)
    }

    /// A glyph vector to fill (one of an evicted line's, when there is one).
    pub fn take_vec(&mut self) -> Vec<ShapedGlyph> {
        match self.free.last() {
            Some(&i) => std::mem::take(&mut self.lines[i as usize].glyphs),
            None => Vec::new(),
        }
    }

    pub fn insert(&mut self, text: &str, style: u16, px: u32, mut glyphs: Vec<ShapedGlyph>, width: f32) -> u32 {
        self.misses += 1;
        if self.len() >= self.cap {
            self.evict();
        }
        let hash = key_hash(text, style, px, 0);
        self.tick += 1;
        glyphs.shrink_to(glyphs.len().max(8));
        let line = Line { hash, text: text.into(), style, px, glyphs, width, used: self.tick, live: true };
        let i = match self.free.pop() {
            Some(i) => {
                self.lines[i as usize] = line;
                i
            }
            None => {
                self.lines.push(line);
                (self.lines.len() - 1) as u32
            }
        };
        // A colliding hash (different text) simply replaces the older entry.
        if let Some(old) = self.map.insert(hash, i) {
            if old != i && self.lines[old as usize].live {
                self.lines[old as usize].live = false;
                self.free.push(old);
            }
        }
        i
    }

    /// Drops the least recently used quarter.
    fn evict(&mut self) {
        self.scratch.clear();
        self.scratch.extend(self.lines.iter().filter(|l| l.live).map(|l| l.used));
        if self.scratch.is_empty() {
            return;
        }
        let k = (self.scratch.len() / 4).max(1) - 1;
        let (_, &mut threshold, _) = self.scratch.select_nth_unstable(k);
        for (i, l) in self.lines.iter_mut().enumerate() {
            if l.live && l.used <= threshold {
                l.live = false;
                if self.map.get(&l.hash) == Some(&(i as u32)) {
                    self.map.remove(&l.hash);
                }
                self.free.push(i as u32);
            }
        }
    }
}

// ---------------------------------------------------------------------------------------- shaper state

/// Per-face shaping tables (made on first use).
pub(crate) struct FaceShaper {
    data: ShaperData,
    instance: Option<ShaperInstance>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct PlanKey {
    face: u16,
    rtl: bool,
    script: u32,
    lang: u8,
    no_liga: bool,
}

/// One itemised run: a byte range with one face, script and bidi level.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Run {
    start: usize,
    end: usize,
    face: u16,
    script: UScript,
    level: u8,
    para: u16,
}

const NO_FACE: u16 = u16::MAX;

/// Everything the shaper keeps between calls (plans, a reusable buffer, scratch vectors).
pub(crate) struct ShapeState {
    pub faces: Vec<Option<FaceShaper>>,
    pub plans: HashMap<PlanKey, ShapePlan>,
    pub buffer: Option<UnicodeBuffer>,
    pub runs: Vec<Run>,
    pub no_liga: Vec<Feature>,
}

impl ShapeState {
    pub fn new() -> Self {
        let off = |t: &[u8; 4]| Feature::new(Tag::new(t), 0, ..);
        ShapeState {
            faces: Vec::new(),
            plans: HashMap::new(),
            buffer: None,
            runs: Vec::new(),
            no_liga: vec![off(b"liga"), off(b"clig"), off(b"dlig"), off(b"calt")],
        }
    }
}

// ---------------------------------------------------------------------------------------- helpers

/// Whether `text` needs the bidi algorithm (has right-to-left characters or explicit controls).
fn needs_bidi(text: &str) -> bool {
    text.chars().any(|c| matches!(c as u32, 0x0590..=0x08FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF | 0x10800..=0x10FFF | 0x1E800..=0x1EFFF | 0x200F | 0x202B | 0x202E | 0x2067))
}

fn is_ri(c: char) -> bool {
    matches!(c as u32, 0x1F1E6..=0x1F1FF)
}

/// Characters a face does not need to have for a cluster to be drawn with it.
fn ignorable(c: char) -> bool {
    config::zero_width(c) || matches!(c as u32, 0xE0020..=0xE007F)
}

fn is_control(c: char) -> bool {
    matches!(c as u32, 0x00..=0x1F | 0x7F..=0x9F)
}

/// Scripts whose ligatures and contextual alternates are optional (others need them to be legible).
fn simple_script(s: UScript) -> bool {
    matches!(s, UScript::Latin | UScript::Greek | UScript::Cyrillic | UScript::Common | UScript::Inherited | UScript::Unknown)
}

fn real(s: UScript) -> bool {
    !matches!(s, UScript::Common | UScript::Inherited | UScript::Unknown)
}

fn cluster_script(cl: &str) -> UScript {
    cl.chars().map(|c| c.script()).find(|s| real(*s)).unwrap_or(UScript::Common)
}

fn hb_script(s: UScript) -> Option<harfrust::Script> {
    let n = s.short_name().as_bytes();
    if n.len() != 4 {
        return None;
    }
    harfrust::Script::from_iso15924_tag(Tag::new(&[n[0], n[1], n[2], n[3]]))
}

fn lang_code(script: UScript, cjk: Option<CjkLocale>) -> u8 {
    match script {
        UScript::Han | UScript::Hiragana | UScript::Katakana | UScript::Bopomofo => match cjk {
            Some(CjkLocale::Japanese) => 1,
            Some(CjkLocale::SimplifiedChinese) => 2,
            Some(CjkLocale::TraditionalChinese) => 3,
            Some(CjkLocale::HongKong) => 4,
            Some(CjkLocale::Korean) => 5,
            None => 0,
        },
        UScript::Hangul => 5,
        _ => 0,
    }
}

fn language(code: u8) -> Option<Language> {
    let tag = match code {
        1 => "ja",
        2 => "zh-Hans",
        3 => "zh-Hant",
        4 => "zh-HK",
        5 => "ko",
        _ => return None,
    };
    tag.parse().ok()
}

/// Grapheme cluster boundaries of `s` (byte offsets, 0 and `s.len()` included; `[0]` when empty).
pub fn cluster_boundaries(s: &str) -> Vec<usize> {
    if s.is_ascii() {
        // ASCII: every byte is a cluster except CR LF.
        let b = s.as_bytes();
        let mut v = Vec::with_capacity(b.len() + 1);
        v.push(0);
        for i in 1..=b.len() {
            if i < b.len() && b[i - 1] == b'\r' && b[i] == b'\n' {
                continue;
            }
            v.push(i);
        }
        return v;
    }
    let mut v: Vec<usize> = icu_segmenter::GraphemeClusterSegmenter::new().segment_str(s).collect();
    if v.first() != Some(&0) {
        v.insert(0, 0);
    }
    v
}

/// The cluster boundary before byte `i` (for moving a cursor left).
pub fn prev_cluster(s: &str, i: usize) -> usize {
    cluster_boundaries(s).into_iter().rev().find(|&b| b < i).unwrap_or(0)
}

/// The cluster boundary after byte `i` (for moving a cursor right).
pub fn next_cluster(s: &str, i: usize) -> usize {
    cluster_boundaries(s).into_iter().find(|&b| b > i).unwrap_or(s.len())
}

/// Line break opportunities of `s` (UAX #14, and word breaks in Thai, Lao, Khmer and Myanmar text
/// from icu's LSTM models). Byte offsets, 0 excluded, `s.len()` included.
pub fn break_opportunities(s: &str) -> Vec<usize> {
    let seg = icu_segmenter::LineSegmenter::new_auto(Default::default());
    seg.segment_str(s).filter(|&b| b > 0).collect()
}

// ---------------------------------------------------------------------------------------- shaping

impl FontSystem {
    /// The cache slot of `text` shaped in style `s` at effective layout size `px`.
    pub(crate) fn shaped(&mut self, text: &str, px: f32, s: u16) -> u32 {
        let pxb = px.to_bits();
        if let Some(i) = self.shaped_lines.find(text, s, pxb) {
            return i;
        }
        let mut out = self.shaped_lines.take_vec();
        out.clear();
        let width = self.shape_into(text, px, s, &mut out);
        self.shaped_lines.insert(text, s, pxb, out, width)
    }

    fn shape_into(&mut self, text: &str, px: f32, s: u16, out: &mut Vec<ShapedGlyph>) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        let mut runs = std::mem::take(&mut self.shape.runs);
        runs.clear();
        self.itemise(text, s, &mut runs);
        let controls = text.chars().any(is_control);
        let mut pen = 0.0;
        for r in &runs {
            pen = self.shape_run(text, r, px, s, pen, controls, out);
        }
        self.shape.runs = runs;
        pen
    }

    /// The face a whole cluster is drawn with; `None` for clusters that take no room.
    fn cluster_face(&mut self, cl: &str, s: u16) -> Option<u16> {
        let mut it = cl.chars();
        let base = it.next()?;
        if it.next().is_none() {
            return self.lookup(base, s).map(|x| x.0);
        }
        let vs15 = cl.contains('\u{FE0E}');
        let emoji = !vs15
            && (cl.contains('\u{FE0F}') || is_ri(base) || FScript::of(base) == FScript::Emoji || cl.contains('\u{20E3}') && cl.contains('\u{FE0F}'));
        let e = self.styles.get(s as usize)?;
        let (weight, slant, chain) = (e.weight, e.slant, e.chain.clone());
        let mut order: Vec<u16> = Vec::with_capacity(chain.len() + 8);
        if emoji {
            order.extend(self.script_chain(FScript::Emoji, weight, slant));
            order.extend(chain.iter().copied());
        } else {
            let script = FScript::of(base);
            let scripted = self.script_chain(script, weight, slant);
            order = crate::system::fallback_order(script, &chain, &scripted);
            if vs15 {
                // Text presentation: plain faces first, colour ones last.
                order.extend(self.script_chain(FScript::Symbols, weight, slant));
                order.sort_by_key(|&f| self.faces[f as usize].is_color());
            }
        }
        for f in order {
            let face = &self.faces[f as usize];
            if cl.chars().all(|c| ignorable(c) || face.glyph_id(c).is_some()) {
                return Some(f);
            }
        }
        if config::zero_width(base) {
            return cl.chars().find(|c| !ignorable(*c)).and_then(|c| self.lookup(c, s)).map(|x| x.0);
        }
        self.lookup(base, s).map(|x| x.0)
    }

    /// Splits `text` into runs (visual order).
    fn itemise(&mut self, text: &str, s: u16, runs: &mut Vec<Run>) {
        let ascii = text.is_ascii();
        let bidi = (!ascii && needs_bidi(text)).then(|| unicode_bidi::BidiInfo::new(text, None));
        let paras: Vec<(Range<usize>, Option<Vec<unicode_bidi::Level>>)> = match &bidi {
            Some(info) => info.paragraphs.iter().map(|p| (p.range.clone(), Some(info.reordered_levels(p, p.range.clone())))).collect(),
            None => vec![(0..text.len(), None)],
        };
        let first_run = runs.len();
        for (pi, (range, levels)) in paras.iter().enumerate() {
            let para_start = runs.len();
            let bounds = if ascii { None } else { Some(cluster_boundaries(&text[range.clone()])) };
            let n = bounds.as_ref().map_or(range.len(), |b| b.len().saturating_sub(1));
            for k in 0..n {
                let (cs, ce) = match &bounds {
                    Some(b) => (range.start + b[k], range.start + b[k + 1]),
                    None => (range.start + k, range.start + k + 1),
                };
                let cl = &text[cs..ce];
                let script = if ascii {
                    if cl.as_bytes().first().is_some_and(|b| b.is_ascii_alphabetic()) {
                        UScript::Latin
                    } else {
                        UScript::Common
                    }
                } else {
                    cluster_script(cl)
                };
                let level = levels.as_ref().and_then(|l| l.get(cs)).map_or(0, |l| l.number());
                let mut face = self.cluster_face(cl, s).unwrap_or(NO_FACE);
                // Spaces, digits and punctuation stay in the run before them when its face has them
                // (one run instead of three; Arabic and Hebrew keep their own spaces).
                if !real(script) {
                    if let Some(last) = runs
                        .last()
                        .filter(|r| r.para == pi as u16 && r.level == level && r.face != NO_FACE && r.face != face && runs.len() > para_start)
                    {
                        let f = &self.faces[last.face as usize];
                        if !f.is_color() && cl.chars().all(|c| ignorable(c) || f.glyph_id(c).is_some()) {
                            face = last.face;
                        }
                    }
                }
                if let Some(last) = runs.last_mut().filter(|r| r.para == pi as u16 && r.level == level) {
                    let face_ok = face == NO_FACE || last.face == NO_FACE || face == last.face;
                    let script_ok = !real(script) || !real(last.script) || script == last.script;
                    if face_ok && script_ok && runs_len_ok(last) {
                        last.end = ce;
                        if last.face == NO_FACE {
                            last.face = face;
                        }
                        if !real(last.script) && real(script) {
                            last.script = script;
                        }
                        continue;
                    }
                }
                runs.push(Run { start: cs, end: ce, face, script, level, para: pi as u16 });
            }
        }
        // Runs that are only spaces or controls take their neighbour's face and script.
        let Some(primary) = self.primary(s) else {
            runs.truncate(first_run);
            return;
        };
        for i in first_run..runs.len() {
            if runs[i].face == NO_FACE {
                let near = (first_run..i).rev().chain(i + 1..runs.len()).map(|j| runs[j].face).find(|f| *f != NO_FACE);
                runs[i].face = near.unwrap_or(primary);
            }
            if !real(runs[i].script) {
                let near = (first_run..i).rev().chain(i + 1..runs.len()).map(|j| runs[j].script).find(|s| real(*s));
                runs[i].script = near.unwrap_or(UScript::Latin);
            }
        }
        // Visual order (UAX #9 L2): per paragraph, reverse every maximal sequence at each level
        // from the highest down to the lowest odd one.
        if bidi.is_some() {
            let mut a = first_run;
            while a < runs.len() {
                let p = runs[a].para;
                let b = (a..runs.len()).find(|&j| runs[j].para != p).unwrap_or(runs.len());
                let seg = &mut runs[a..b];
                let max = seg.iter().map(|r| r.level).max().unwrap_or(0);
                let min_odd = seg.iter().map(|r| r.level).filter(|l| l % 2 == 1).min().unwrap_or(max + 1);
                let mut lvl = max;
                while lvl >= min_odd && lvl > 0 {
                    let mut i = 0;
                    while i < seg.len() {
                        if seg[i].level >= lvl {
                            let j = (i..seg.len()).find(|&j| seg[j].level < lvl).unwrap_or(seg.len());
                            seg[i..j].reverse();
                            i = j;
                        } else {
                            i += 1;
                        }
                    }
                    lvl -= 1;
                }
                a = b;
            }
        }
    }

    /// Shapes one run, appends its glyphs at `pen` and returns the pen after it.
    #[allow(clippy::too_many_arguments)]
    fn shape_run(&mut self, text: &str, r: &Run, px: f32, s: u16, pen: f32, controls: bool, out: &mut Vec<ShapedGlyph>) -> f32 {
        let fi = r.face as usize;
        if fi >= self.faces.len() {
            return pen;
        }
        if self.shape.faces.len() < self.faces.len() {
            self.shape.faces.resize_with(self.faces.len(), || None);
        }
        let first = out.len();
        let rtl = r.level % 2 == 1;
        let script = hb_script(r.script);
        let code = lang_code(r.script, self.cjk);
        let no_liga = self.styles.get(s as usize).is_some_and(|e| !e.ligatures) && simple_script(r.script);
        let em = px * LAYOUT_EM;
        let upem;
        {
            let face = &self.faces[fi];
            let Ok(font) = harfrust::FontRef::from_index(face.blob.bytes(), face.index) else {
                return self.unshaped_run(text, r, px, pen, out);
            };
            let Some(slot) = self.shape.faces.get_mut(fi) else { return pen };
            let fs = slot.get_or_insert_with(|| {
                let data = ShaperData::new(&font);
                let instance = (!face.coords.is_empty())
                    .then(|| ShaperInstance::from_coords(&font, face.coords.iter().map(|c| harfrust::NormalizedCoord::from_bits(c.to_bits()))));
                FaceShaper { data, instance }
            });
            let shaper = fs.data.shaper(&font).instance(fs.instance.as_ref()).build();
            upem = shaper.units_per_em().max(1) as f32;
            let dir = if rtl { Direction::RightToLeft } else { Direction::LeftToRight };
            let feats: &[Feature] = if no_liga { &self.shape.no_liga } else { &[] };
            let key = PlanKey { face: r.face, rtl, script: script.map_or(0, |s| u32::from_be_bytes(s.tag().to_be_bytes())), lang: code, no_liga };
            let lang = language(code);
            let plan = self.shape.plans.entry(key).or_insert_with(|| ShapePlan::new(&shaper, dir, script, lang.as_ref(), feats));
            let mut buf = self.shape.buffer.take().unwrap_or_default();
            buf.clear();
            for (i, c) in text[r.start..r.end].char_indices() {
                buf.add(c, (r.start + i) as u32);
            }
            // A few characters of context on each side (joining across a font change).
            let pre = text[..r.start].char_indices().rev().nth(4).map_or(0, |(i, _)| i);
            let post = text[r.end..].char_indices().nth(5).map_or(text.len(), |(i, _)| r.end + i);
            buf.set_pre_context(&text[pre..r.start]);
            buf.set_post_context(&text[r.end..post]);
            buf.set_direction(dir);
            if let Some(sc) = script {
                buf.set_script(sc);
            }
            if let Some(l) = lang {
                buf.set_language(l);
            }
            // No dotted circles in an interface: a stray mark or selector draws as itself (or nothing).
            let mut flags = BufferFlags::DO_NOT_INSERT_DOTTED_CIRCLE;
            if r.start == 0 || text[..r.start].ends_with('\n') {
                flags |= BufferFlags::BEGINNING_OF_TEXT;
            }
            if r.end == text.len() || text[r.end..].starts_with('\n') {
                flags |= BufferFlags::END_OF_TEXT;
            }
            buf.set_flags(flags);
            let gb = shaper.shape(buf, ShapeOptions::new().plan(Some(plan)).features(feats));
            for (info, pos) in gb.glyph_infos().iter().zip(gb.glyph_positions()) {
                // Font units for now; scaled below, once the shaper's borrows are gone.
                out.push(ShapedGlyph {
                    face: r.face,
                    gid: info.glyph_id,
                    x: pos.x_offset as f32,
                    y: pos.y_offset as f32,
                    advance: pos.x_advance as f32,
                    cluster: info.cluster,
                });
            }
            self.shape.buffer = Some(gb.clear());
        }
        let k = em / upem;
        let strong = matches!(self.render.hinting, Hinting::Medium | Hinting::Full) && !self.legacy();
        let (synth_bold, color_bitmaps) = (self.faces[fi].synth_bold, self.faces[fi].color_bitmaps);
        let bold_px = if synth_bold { embolden_px(em) as f32 } else { 0.0 };
        let mut pen = pen;
        for o in out[first..].iter_mut() {
            let g = *o;
            let gid = skrifa::GlyphId::new(g.gid);
            let mut adv = g.advance * k;
            if g.advance != 0.0 {
                if strong {
                    // Strong hinting fits advances to whole pixels; kerning moves on top of that.
                    let nominal = self.faces[fi].advance_units(gid);
                    let hinted = self.glyph_gid(r.face, g.gid, px, 0).advance;
                    adv = hinted + (g.advance - nominal) * k;
                } else {
                    adv += bold_px;
                }
            } else if color_bitmaps && self.faces[fi].advance_units(gid) == 0.0 {
                adv = self.faces[fi].advance_em(gid, em);
            }
            let mut gid_out = g.gid;
            if controls && text.get(g.cluster as usize..).and_then(|t| t.chars().next()).is_some_and(is_control) {
                gid_out = SKIP;
                adv = 0.0;
            }
            *o = ShapedGlyph { face: r.face, gid: gid_out, x: pen + g.x * k, y: -g.y * k, advance: adv, cluster: g.cluster };
            pen += adv;
        }
        pen
    }

    /// A run in a face the shaper cannot read: one glyph per character, as before shaping.
    fn unshaped_run(&mut self, text: &str, r: &Run, px: f32, mut pen: f32, out: &mut Vec<ShapedGlyph>) -> f32 {
        for (i, c) in text[r.start..r.end].char_indices() {
            let (gid, adv) = match self.faces[r.face as usize].glyph_id(c) {
                Some(g) if !config::zero_width(c) => (g.to_u32(), self.glyph_gid(r.face, g.to_u32(), px, 0).advance),
                _ => (SKIP, 0.0),
            };
            out.push(ShapedGlyph { face: r.face, gid, x: pen, y: 0.0, advance: adv, cluster: (r.start + i) as u32 });
            pen += adv;
        }
        pen
    }

    /// Width of the text before each byte offset, in logical order: `p[i]` is the room the
    /// clusters starting before `i` take. Exact at cluster boundaries.
    pub(crate) fn logical_prefix(&self, slot: u32, len: usize) -> Vec<f32> {
        let mut p = vec![0f32; len + 1];
        let glyphs = self.shaped_lines.lines.get(slot as usize).map_or(&[][..], |l| &l.glyphs[..]);
        for g in glyphs {
            p[(g.cluster as usize).min(len) + 1] += g.advance;
        }
        for i in 1..p.len() {
            p[i] += p[i - 1];
        }
        p
    }
}

fn runs_len_ok(r: &Run) -> bool {
    // Very long runs are fine for the shaper; this only guards u32 clusters.
    r.end - r.start < (u32::MAX / 2) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_cache_hits_and_evicts_least_recent() {
        let mut c = LineCache::new();
        c.set_cap(8);
        for i in 0..8 {
            let t = format!("text {i}");
            assert!(c.find(&t, 0, 1).is_none());
            c.insert(&t, 0, 1, vec![], i as f32);
        }
        // Use 4..8 again: 0..4 are the oldest.
        for i in 4..8 {
            assert!(c.find(&format!("text {i}"), 0, 1).is_some());
        }
        c.insert("new", 0, 1, vec![], 0.0);
        assert!(c.len() <= 8);
        assert!(c.find("text 0", 0, 1).is_none(), "the least recently used line went first");
        assert!(c.find("text 7", 0, 1).is_some());
        assert!(c.find("new", 0, 1).is_some());
        // Style and size are part of the key.
        assert!(c.find("new", 1, 1).is_none() && c.find("new", 0, 2).is_none());
    }

    #[test]
    fn clusters_keep_sequences_together() {
        assert_eq!(cluster_boundaries("ab\r\nc"), vec![0, 1, 2, 4, 5]);
        let flag = "🇳🇴";
        assert_eq!(cluster_boundaries(flag), vec![0, flag.len()]);
        let family = "👨\u{200D}👩\u{200D}👧";
        assert_eq!(cluster_boundaries(family), vec![0, family.len()]);
        let e = "e\u{301}x";
        assert_eq!(cluster_boundaries(e), vec![0, 3, 4]);
        assert_eq!(next_cluster(e, 0), 3);
        assert_eq!(prev_cluster(e, 4), 3);
        assert_eq!(prev_cluster(e, 3), 0);
    }

    #[test]
    fn thai_has_breaks_inside_a_phrase() {
        // "Hello, how are you" in Thai, no spaces: the LSTM finds word breaks.
        let t = "สวัสดีคุณสบายดีไหม";
        let b = break_opportunities(t);
        assert!(b.len() >= 3, "{b:?}");
        assert_eq!(*b.last().unwrap(), t.len());
        assert!(b.iter().all(|&i| t.is_char_boundary(i)));
        assert_eq!(break_opportunities("one two"), vec![4, 7]);
    }

    #[test]
    fn hash_differs_by_style_size_and_text() {
        let a = key_hash("hello", 0, 1, 0);
        assert_ne!(a, key_hash("hello", 1, 1, 0));
        assert_ne!(a, key_hash("hello", 0, 2, 0));
        assert_ne!(a, key_hash("hellp", 0, 1, 0));
        assert_ne!(key_hash("12345678", 0, 1, 0), key_hash("12345678\0", 0, 1, 0));
    }
}
