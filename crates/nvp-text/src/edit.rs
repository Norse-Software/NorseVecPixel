//! Editing text where it stands: where the caret is, which part is selected, how the caret moves,
//! and what to paint for it. All positions are byte indices into `TextData::text` (which must
//! hold no tabs: the editor turns them into spaces) and coordinates are in the text box, y down,
//! as the glyphs are placed. The text is laid out paragraph by paragraph (see `layout::lay_out`),
//! so every question is first answered inside one paragraph and then moved into the box.

use std::ops::Range;

use nvp_core::TextData;
use parley::editing::{Cursor, Selection as Inner};
use parley::layout::Affinity;

use crate::fonts::FontLibrary;
use crate::layout::{Laid, Para};

/// A caret or a selected range. Opaque: made and changed only through a `TextLayout`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Selection {
    anchor: usize,
    focus: usize,
    /// Which side of a wrapped line break the focus is on.
    affinity: Affinity,
    /// Where the caret was horizontally when it last moved sideways, kept for Up and Down.
    h_pos: Option<f32>,
}

/// A rectangle in the text box.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

/// Ways to move the caret.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    Left,
    Right,
    WordLeft,
    WordRight,
    Up,
    Down,
    LineStart,
    LineEnd,
    TextStart,
    TextEnd,
}

/// The shaped and wrapped text, ready to answer questions about positions.
pub struct TextLayout {
    laid: Laid,
    len: usize,
    /// The frame of the chain the caller looks at (clicks and selection rectangles are for it).
    which: usize,
}

/// Lays `data` out for editing; `None` when there is no font to do it with.
pub fn text_layout(lib: &FontLibrary, data: &TextData) -> Option<TextLayout> {
    text_layout_in(lib, data, None)
}

/// Like `text_layout`, for text in a frame.
pub fn text_layout_in(
    lib: &FontLibrary,
    data: &TextData,
    frame: Option<&nvp_core::FrameData>,
) -> Option<TextLayout> {
    let frames: Vec<&nvp_core::FrameData> = frame.into_iter().collect();
    text_layout_chain(lib, data, &frames, 0)
}

/// Like `text_layout_in`, for frame number `which` of a chain of frames showing the text.
pub fn text_layout_chain(
    lib: &FontLibrary,
    data: &TextData,
    frames: &[&nvp_core::FrameData],
    which: usize,
) -> Option<TextLayout> {
    // Carets and clicks follow what is drawn: the fitted size when the frame fits its text.
    let fitted = crate::fit::fitted(lib, data, frames);
    let one;
    let (data, frames): (&TextData, &[&nvp_core::FrameData]) = match &fitted {
        Some((d, f)) => {
            one = [f];
            (d, &one)
        }
        None => (data, frames),
    };
    Some(TextLayout {
        laid: crate::layout::lay_out(lib, data, frames)?,
        len: data.text.len(),
        which,
    })
}

/// One line of the whole text, for moving the caret up and down.
struct LineBox {
    piece: usize,
    line: usize,
    y0: f32,
    y1: f32,
}

/// The line of `lay` that holds height `y` (the last one when below all of them).
fn line_index_at(lay: &parley::Layout<[u8; 4]>, y: f32) -> usize {
    let mut last = 0;
    for (i, line) in lay.lines().enumerate() {
        last = i;
        if y < line.metrics().block_max_coord {
            return i;
        }
    }
    last
}

impl Para {
    /// How far the line at local height `y` was moved right when it was broken.
    fn dx_at(&self, y: f32) -> f32 {
        if self.line_dx.is_empty() && self.last_dx == 0.0 && self.hang.is_empty() {
            return 0.0;
        }
        let line = line_index_at(&self.lay, y);
        let own = self.line_dx.get(line).copied().unwrap_or(0.0)
            + self.hang.get(line).copied().unwrap_or(0.0);
        if self.last_dx != 0.0 && line + 1 == self.lay.len() {
            own + self.last_dx
        } else {
            own
        }
    }
}

impl Para {
    /// How far the text at layout position `x` of the line at local height `y` is moved right
    /// by the extra width of the spaces before it (lines justified by hand).
    fn stretch_at(&self, y: f32, x: f32) -> f32 {
        if self.just.gaps.is_empty() {
            return 0.0;
        }
        let li = line_index_at(&self.lay, y);
        let gap = self.just.gaps.get(li).copied().unwrap_or(0.0);
        match self.lay.get(li) {
            Some(line) if gap != 0.0 => {
                crate::layout::stretch_before(&crate::layout::space_ends(&line), gap, x)
            }
            _ => 0.0,
        }
    }

    /// The layout position that is drawn at `x` on the line at local height `y` (the inverse of
    /// `stretch_at`).
    fn unstretch_at(&self, y: f32, x: f32) -> f32 {
        if self.just.gaps.is_empty() {
            return x;
        }
        let li = line_index_at(&self.lay, y);
        let gap = self.just.gaps.get(li).copied().unwrap_or(0.0);
        let Some(line) = self.lay.get(li).filter(|_| gap != 0.0) else {
            return x;
        };
        let mut n = 0.0;
        for e in crate::layout::space_ends(&line) {
            if e + gap * (n + 1.0) <= x + 0.01 {
                n += 1.0;
            } else {
                break;
            }
        }
        x - gap * n
    }
}

impl TextLayout {
    /// Some text does not fit into the frame (and is not shown).
    pub fn overflow(&self) -> bool {
        self.laid.overflow
    }

    /// How many lines the text is broken into (all frames).
    pub fn line_count(&self) -> usize {
        self.laid.paras.iter().map(|p| p.lay.len()).sum()
    }

    /// The frame of the chain that shows byte `index`.
    pub fn frame_of(&self, index: usize) -> usize {
        self.laid.paras[self.para_of(index.min(self.len))].frame
    }

    /// The frame that the end of the text is in (the last one that has text).
    pub fn last_frame(&self) -> usize {
        self.laid.paras.last().map_or(0, |p| p.frame)
    }

    /// The paragraph that holds `index` (the line break at its end counts as its end).
    fn para_of(&self, index: usize) -> usize {
        // The last piece that starts at or before the index: at the seam of a drop cap the caret
        // belongs to the text after the big letters.
        self.laid
            .paras
            .iter()
            .rposition(|p| p.range.start <= index)
            .unwrap_or(0)
    }

    /// The whole paragraph (all its pieces) that piece `p` belongs to, as a byte range.
    fn paragraph_range(&self, p: usize) -> Range<usize> {
        let paras = &self.laid.paras;
        let mut a = p;
        while a > 0 && (paras[a].joined || paras[a].cont) {
            a -= 1;
        }
        let mut b = p;
        while b + 1 < paras.len() && (paras[b + 1].joined || paras[b + 1].cont) {
            b += 1;
        }
        paras[a].range.start..paras[b].range.end
    }

    fn cursor_in(para: &Para, index: usize, affinity: Affinity) -> Cursor {
        Cursor::from_byte_index(
            &para.lay,
            para.fwd(index.saturating_sub(para.range.start)),
            affinity,
        )
    }

    /// The selection with a collapsed caret at the cursor of paragraph `p`.
    fn caret_at(&self, p: usize, cursor: &Cursor) -> Selection {
        let para = &self.laid.paras[p];
        let index = (para.range.start + para.back(cursor.index())).min(self.len);
        Selection {
            anchor: index,
            focus: index,
            affinity: cursor.affinity(),
            h_pos: None,
        }
    }

    /// A collapsed selection at byte `index` (moved down to a character boundary).
    pub fn at_index(&self, index: usize) -> Selection {
        let index = index.min(self.len);
        let p = self.para_of(index);
        let para = &self.laid.paras[p];
        let c = Self::cursor_in(para, index, Affinity::Downstream);
        self.caret_at(p, &c)
    }

    /// The piece a point belongs to: the one it is in; beside a drop cap, the text rather than
    /// the letters when the point is to the right of them; below everything, the last.
    fn para_at(&self, x: f32, y: f32) -> usize {
        let paras = &self.laid.paras;
        let mine = |p: &Para| p.frame == self.which;
        // Only the pieces in the frame that was clicked (all of them when it has none).
        let any_here = paras.iter().any(mine);
        let in_frame = |p: &Para| !any_here || mine(p);
        let hit = |p: &Para| in_frame(p) && y >= p.y && y < p.y + p.height;
        let candidates: Vec<usize> = (0..paras.len()).filter(|&i| hit(&paras[i])).collect();
        match candidates.as_slice() {
            [] => (0..paras.len())
                .filter(|&i| in_frame(&paras[i]))
                .find(|&i| y < paras[i].y + paras[i].height)
                .or_else(|| (0..paras.len()).rev().find(|&i| in_frame(&paras[i])))
                .unwrap_or(paras.len() - 1),
            [one] => *one,
            many => many
                .iter()
                .copied()
                .find(|&i| x >= paras[i].x && x < paras[i].x + paras[i].width)
                .unwrap_or(many[many.len() - 1]),
        }
    }

    /// The caret that a click at (`x`, `y`) puts.
    pub fn at_point(&self, x: f32, y: f32) -> Selection {
        let p = self.para_at(x, y);
        let para = &self.laid.paras[p];
        let lx = para.unstretch_at(y - para.y, x - para.x - para.dx_at(y - para.y));
        let c = Cursor::from_point(&para.lay, lx, y - para.y);
        self.caret_at(p, &c)
    }

    fn range_in(&self, p: usize, sel: &Inner) -> Selection {
        let para = &self.laid.paras[p];
        let start = para.range.start;
        let r = sel.text_range();
        Selection {
            anchor: start + para.back(r.start),
            focus: start + para.back(r.end),
            affinity: Affinity::Upstream,
            h_pos: None,
        }
    }

    /// The word under (`x`, `y`), as a double-click selects it.
    pub fn word_at(&self, x: f32, y: f32) -> Selection {
        let p = self.para_at(x, y);
        let para = &self.laid.paras[p];
        let lx = para.unstretch_at(y - para.y, x - para.x - para.dx_at(y - para.y));
        let s = Inner::word_from_point(&para.lay, lx, y - para.y);
        self.range_in(p, &s)
    }

    /// The whole line under (`x`, `y`) up to the next line break, as a triple-click selects it.
    pub fn line_at(&self, x: f32, y: f32) -> Selection {
        let p = self.para_at(x, y);
        let r = self.paragraph_range(p);
        Selection {
            anchor: r.start,
            focus: r.end,
            affinity: Affinity::Upstream,
            h_pos: None,
        }
    }

    /// Everything.
    pub fn all(&self) -> Selection {
        Selection {
            anchor: 0,
            focus: self.len,
            affinity: Affinity::Upstream,
            h_pos: None,
        }
    }

    /// The selection with its far end dragged to (`x`, `y`).
    pub fn extend_to(&self, sel: Selection, x: f32, y: f32) -> Selection {
        let to = self.at_point(x, y);
        Selection {
            anchor: sel.anchor,
            focus: to.focus,
            affinity: to.affinity,
            h_pos: None,
        }
    }

    fn moved(&self, sel: Selection, to: Selection, extend: bool) -> Selection {
        Selection {
            anchor: if extend { sel.anchor } else { to.focus },
            focus: to.focus,
            affinity: to.affinity,
            h_pos: to.h_pos,
        }
    }

    /// Every line of the text in reading order, in box coordinates, with the piece and the line
    /// number inside it. The big letters of a drop cap are not lines of their own: the first line
    /// of the text beside them stands for them.
    fn lines(&self) -> Vec<LineBox> {
        let mut out = Vec::new();
        for (pi, p) in self.laid.paras.iter().enumerate() {
            if self.laid.paras.get(pi + 1).is_some_and(|n| n.joined) {
                continue;
            }
            for (li, line) in p.lay.lines().enumerate() {
                let m = line.metrics();
                out.push(LineBox {
                    piece: pi,
                    line: li,
                    y0: p.y + m.block_min_coord,
                    y1: p.y + m.block_max_coord,
                });
            }
        }
        out
    }

    /// The selection after `motion`; with `extend` the anchor stays, otherwise it collapses.
    pub fn motion(&self, sel: Selection, motion: Motion, extend: bool) -> Selection {
        let (lo, hi) = (sel.anchor.min(sel.focus), sel.anchor.max(sel.focus));
        let p = self.para_of(sel.focus);
        let para = &self.laid.paras[p];
        let here = Self::cursor_in(para, sel.focus, sel.affinity);
        let local = Inner::from(here);
        let at_start = sel.focus == para.range.start;
        let at_end = sel.focus == para.range.end;
        match motion {
            Motion::Left | Motion::Right if !extend && lo != hi => {
                let to = if motion == Motion::Left { lo } else { hi };
                self.at_index(to)
            }
            Motion::Left | Motion::WordLeft => {
                if at_start && p > 0 && (para.joined || para.cont) {
                    // From the text beside a drop cap back to the last big letter.
                    let prev = &self.laid.paras[p - 1];
                    let end = Self::cursor_in(prev, prev.range.end, Affinity::Upstream);
                    let s = Inner::from(end).previous_visual(&prev.lay, false);
                    self.moved(sel, self.caret_at(p - 1, &s.focus()), extend)
                } else if at_start && p > 0 {
                    let prev = &self.laid.paras[p - 1];
                    self.moved(sel, self.at_index(prev.range.end), extend)
                } else {
                    let mut s = if motion == Motion::Left {
                        local.previous_visual(&para.lay, false)
                    } else {
                        local.previous_visual_word(&para.lay, false)
                    };
                    // A soft hyphen is a stop of the caret in the shaped copy but not in the text.
                    if self.caret_at(p, &s.focus()).focus == sel.focus && !para.shy.is_empty() {
                        s = s.previous_visual(&para.lay, false);
                    }
                    self.moved(sel, self.caret_at(p, &s.focus()), extend)
                }
            }
            Motion::Right | Motion::WordRight => {
                if at_end && p + 1 < self.laid.paras.len() {
                    let next = &self.laid.paras[p + 1];
                    self.moved(sel, self.at_index(next.range.start), extend)
                } else {
                    let mut s = if motion == Motion::Right {
                        local.next_visual(&para.lay, false)
                    } else {
                        local.next_visual_word(&para.lay, false)
                    };
                    if self.caret_at(p, &s.focus()).focus == sel.focus && !para.shy.is_empty() {
                        s = s.next_visual(&para.lay, false);
                    }
                    self.moved(sel, self.caret_at(p, &s.focus()), extend)
                }
            }
            Motion::Up | Motion::Down => {
                let caret = self.caret_rect(sel, 0.0);
                let x = sel.h_pos.unwrap_or(caret.x0);
                let lines = self.lines();
                // The line the caret is on (a drop cap's letters count as the first line beside).
                let here_piece = if self.laid.paras.get(p + 1).is_some_and(|n| n.joined) {
                    p + 1
                } else {
                    p
                };
                let here_line = if here_piece == p {
                    line_index_at(&para.lay, caret.y0 + 1.0 - para.y)
                } else {
                    0
                };
                let now = lines
                    .iter()
                    .position(|l| l.piece == here_piece && l.line == here_line)
                    .or_else(|| lines.len().checked_sub(1));
                let target = now.and_then(|i| {
                    if motion == Motion::Up {
                        i.checked_sub(1)
                    } else {
                        (i + 1 < lines.len()).then_some(i + 1)
                    }
                });
                match target {
                    Some(t) => {
                        let ty = (lines[t].y0 + lines[t].y1) / 2.0;
                        let mut to = self.at_point(x, ty);
                        to.h_pos = Some(x);
                        self.moved(sel, to, extend)
                    }
                    // Above the first line: the start; below the last: the end.
                    None if motion == Motion::Up => self.motion(sel, Motion::TextStart, extend),
                    None => self.motion(sel, Motion::TextEnd, extend),
                }
            }
            Motion::LineStart => {
                let s = local.line_start(&para.lay, false);
                self.moved(sel, self.caret_at(p, &s.focus()), extend)
            }
            Motion::LineEnd => {
                let s = local.line_end(&para.lay, false);
                self.moved(sel, self.caret_at(p, &s.focus()), extend)
            }
            Motion::TextStart => self.moved(sel, self.at_index(0), extend),
            Motion::TextEnd => {
                let mut end = self.at_index(self.len);
                end.affinity = Affinity::Upstream;
                self.moved(sel, end, extend)
            }
        }
    }

    /// The selected bytes (empty for a plain caret).
    pub fn range(&self, sel: Selection) -> Range<usize> {
        sel.anchor.min(sel.focus).min(self.len)..sel.anchor.max(sel.focus).min(self.len)
    }

    /// Where the moving end of the selection is.
    pub fn focus_index(&self, sel: Selection) -> usize {
        sel.focus.min(self.len)
    }

    /// The start of the character before byte `index` of `text` (the one Backspace removes); at
    /// the start of a paragraph that is the line break before it.
    pub fn previous_boundary(&self, text: &str, index: usize) -> usize {
        if index == 0 {
            return 0;
        }
        let index = index.min(text.len());
        if text.as_bytes()[index - 1] == b'\n' {
            return index - 1;
        }
        let mut i = index - 1;
        while i > 0 && !text.is_char_boundary(i) {
            i -= 1;
        }
        let p = self.para_of(i);
        let para = &self.laid.paras[p];
        parley::layout::Cluster::from_byte_index(&para.lay, para.fwd(i - para.range.start))
            .map_or(i, |c| para.range.start + para.back(c.text_range().start))
    }

    /// The end of the character at byte `index` (the one Delete removes); at the end of a
    /// paragraph that is the line break after it.
    pub fn next_boundary(&self, text: &str, index: usize) -> usize {
        if index >= text.len() {
            return text.len();
        }
        if text.as_bytes()[index] == b'\n' {
            return index + 1;
        }
        let p = self.para_of(index);
        let para = &self.laid.paras[p];
        parley::layout::Cluster::from_byte_index(&para.lay, para.fwd(index - para.range.start))
            .map_or_else(
                || {
                    let mut i = index + 1;
                    while i < text.len() && !text.is_char_boundary(i) {
                        i += 1;
                    }
                    i
                },
                |c| para.range.start + para.back(c.text_range().end),
            )
    }

    /// The caret as a thin rectangle `width` wide.
    pub fn caret_rect(&self, sel: Selection, width: f32) -> Rect {
        let p = self.para_of(sel.focus);
        let para = &self.laid.paras[p];
        let b = Self::cursor_in(para, sel.focus, sel.affinity).geometry(&para.lay, width);
        let dx = para.dx_at(b.y0 as f32 + 1.0);
        let (sx0, sx1) = (
            para.stretch_at(b.y0 as f32 + 1.0, b.x0 as f32),
            para.stretch_at(b.y0 as f32 + 1.0, b.x1 as f32),
        );
        Rect {
            x0: para.x + dx + b.x0 as f32 + sx0,
            y0: para.y + b.y0 as f32,
            x1: para.x + dx + b.x1 as f32 + sx1,
            y1: para.y + b.y1 as f32,
        }
    }

    /// The rectangles to paint behind the selected text (none for a plain caret).
    pub fn selection_rects(&self, sel: Selection) -> Vec<Rect> {
        let r = self.range(sel);
        let mut out = Vec::new();
        if r.is_empty() {
            return out;
        }
        for para in self.laid.paras.iter().filter(|p| p.frame == self.which) {
            let (a, b) = (r.start.max(para.range.start), r.end.min(para.range.end));
            if b <= a {
                continue;
            }
            let from = Cursor::from_byte_index(
                &para.lay,
                para.fwd(a - para.range.start),
                Affinity::Downstream,
            );
            let to = Cursor::from_byte_index(
                &para.lay,
                para.fwd(b - para.range.start),
                Affinity::Upstream,
            );
            for (bx, _) in Inner::new(from, to).geometry(&para.lay) {
                let dx = para.dx_at(bx.y0 as f32 + 1.0);
                let (sx0, sx1) = (
                    para.stretch_at(bx.y0 as f32 + 1.0, bx.x0 as f32),
                    para.stretch_at(bx.y0 as f32 + 1.0, bx.x1 as f32),
                );
                out.push(Rect {
                    x0: para.x + dx + bx.x0 as f32 + sx0,
                    y0: para.y + bx.y0 as f32,
                    x1: para.x + dx + bx.x1 as f32 + sx1,
                    y1: para.y + bx.y1 as f32,
                });
            }
        }
        out
    }

    /// Whether the selection covers nothing.
    pub fn is_caret(&self, sel: Selection) -> bool {
        sel.anchor == sel.focus
    }
}
