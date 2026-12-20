//! The Text tool: text layers, the editing window, and the system font list.
//!
//! A text layer is an ordinary pixel layer whose pixels are the rendered text (`nvp-text`), plus
//! the text record that keeps it editable. While the text is being edited the layer is changed
//! directly; one undo step is recorded when editing ends.

use crate::theme::FieldExt as _;
use std::sync::{Arc, OnceLock};

use egui::{Color32, RichText};
use nvp_core::{
    AddTextLayer, LayerId, LayerKind, RemoveLayer, SetText, TextAlign, TextData, TextOutline,
    TextShadow, TiledImage, Transform,
};
use nvp_text::FontLibrary;

use crate::app::Ui;
use crate::canvas::Xf;
use crate::theme::Named;

/// The installed fonts, filled in by a background thread at startup.
pub type Fonts = Arc<OnceLock<FontLibrary>>;

/// What the layer looked like before editing started, so Esc and undo can restore it.
struct Original {
    data: TextData,
    /// Every frame of the chain the text is shown in (just the one for a frame that is alone).
    frames: Vec<OrigFrame>,
}

struct OrigFrame {
    id: LayerId,
    frame: nvp_core::FrameData,
    pixels: TiledImage,
    transform: Transform,
    /// The name changes while typing when it follows the words.
    name: String,
}

/// An editing session: which layer, and the settings being changed.
pub struct TextSession {
    pub layer: LayerId,
    pub data: TextData,
    /// The frame the text sits in.
    pub frame: nvp_core::FrameData,
    is_new: bool,
    original: Option<Original>,
    parent: Option<LayerId>,
    pub(crate) font_search: String,
    error: Option<String>,
    /// The caret or selected range typed text goes to.
    pub sel: nvp_text::Selection,
    /// Earlier states of the text (and where the caret was) for Ctrl+Z, and the ones undone.
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    last_op: LastOp,
    /// The mouse button is held down after a press inside the text: dragging selects.
    pub(crate) dragging: bool,
    /// Features the font offers, for this text and caret (see `feature_key`), and the "Other" box.
    features_seen: Option<(String, Option<Vec<[u8; 4]>>)>,
    custom_features: String,
}

/// Everything an undo step of the editing keeps: the whole text with its look (colour,
/// outline, shadow, paragraphs ...), the frame of the layer being edited and the caret.
#[derive(Clone)]
struct Snapshot {
    data: TextData,
    layer: LayerId,
    frame: nvp_core::FrameData,
    at: usize,
}

/// What the last edit was, so a run of typed letters is one undo step, and a drag or colour
/// pick in the Text window or the options bar too.
#[derive(Clone, Copy, PartialEq, Eq)]
enum LastOp {
    None,
    Typing,
    Deleting,
    /// A control of the Text window or the options bar is still being dragged or picked.
    Look,
}

/// How many undo steps an editing session keeps.
const SESSION_UNDO_STEPS: usize = 200;

impl TextSession {
    fn snapshot(&self, at: usize) -> Snapshot {
        Snapshot {
            data: self.data.clone(),
            layer: self.layer,
            frame: self.frame.clone(),
            at,
        }
    }

    /// Keeps the state before a change as an undo step (the redo steps are dropped).
    fn push_undo(&mut self, at: usize) {
        let snap = self.snapshot(at);
        self.undo.push(snap);
        if self.undo.len() > SESSION_UNDO_STEPS {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    pub(crate) fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    #[cfg(test)]
    pub(crate) fn undo_len(&self) -> usize {
        self.undo.len()
    }

    #[cfg(test)]
    pub(crate) fn error_text(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub(crate) fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Puts a kept state back; returns where the caret goes.
    fn restore(&mut self, snap: Snapshot) -> usize {
        self.data = snap.data;
        // The frame belongs to the layer it was kept for (the caret may have moved on to
        // another frame of a linked story since).
        if snap.layer == self.layer {
            self.frame = snap.frame;
        }
        self.last_op = LastOp::None;
        snap.at
    }
}

/// A change made with the keyboard while typing on the canvas.
#[derive(Clone, Debug, PartialEq)]
pub enum EditOp {
    Insert(String),
    Paste(String),
    Backspace,
    Delete,
    WordBackspace,
    WordDelete,
    Move(nvp_text::Motion, bool),
    SelectAll,
    Undo,
    Redo,
    /// Bold / italic for the selected text (nothing without a selection).
    ToggleBold,
    ToggleItalic,
    ToggleUnderline,
    /// Moves the list items of the selected paragraphs one level in (+1) or out (-1).
    ListLevel(i8),
    Copy,
    Cut,
    Done,
}

/// How many fonts stay at the top of the font list: the ones used most.
pub(crate) const RECENT_FONTS: usize = 10;
/// Room between the edge of a text frame drawn with the Text Frame tool and its letters.
const NEW_FRAME_INSET: f32 = 12.0;

/// Typed or pasted text as it is put in: no carriage returns or control characters (tabs stay).
fn clean_input(t: &str) -> String {
    t.replace("\r\n", "\n")
        .replace('\r', "\n")
        .chars()
        .filter(|c| *c == '\n' || *c == '\t' || !c.is_control())
        .collect()
}

impl Ui {
    /// Starts loading the system fonts on a background thread.
    pub fn start_font_loading(&mut self, ctx: egui::Context) {
        let fonts = self.fonts.clone();
        let dirs = self.settings.font_dirs.clone();
        std::thread::spawn(move || {
            let lib = std::panic::catch_unwind(move || {
                let mut lib = FontLibrary::load_system();
                for d in &dirs {
                    lib.add_font_dir(d);
                }
                lib
            })
            .unwrap_or_else(|_| FontLibrary::empty());
            let _ = fonts.set(lib);
            ctx.request_repaint();
        });
    }

    /// Waits until the font library is loaded, at most `limit`; true when it is there.
    pub fn wait_for_fonts(&self, limit: std::time::Duration) -> bool {
        let end = std::time::Instant::now() + limit;
        while self.fonts.get().is_none() {
            if std::time::Instant::now() >= end {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        true
    }

    /// Opens the files named on the command line, each in a tab of its own (a desktop launcher
    /// passes every selected file). Documents can contain text (SVG `<text>`), so the background
    /// font loading is awaited first (bounded), or the text would arrive as outlines. Files that
    /// fail are named together in the status message; the others still open.
    pub fn open_start_files(&mut self, paths: &[std::path::PathBuf], limit: std::time::Duration) {
        self.wait_for_fonts(limit);
        let mut failed = Vec::new();
        for path in paths {
            if let Err(e) = self.open_any(path) {
                let name = path.file_name().unwrap_or(path.as_os_str());
                failed.push(format!("{}: {e}", name.to_string_lossy()));
            }
        }
        if !failed.is_empty() {
            self.message = Some(failed.join(" | "));
        }
    }

    /// Makes the fonts available at once from `lib` (for tests).
    #[cfg(test)]
    pub fn set_fonts(&mut self, lib: FontLibrary) {
        let fonts: Fonts = Arc::new(OnceLock::new());
        let _ = fonts.set(lib);
        self.fonts = fonts;
    }

    /// The frames the text being edited is shown in, in flow order: their layers, their frame
    /// records (the open one as it is being edited) and the place of the open layer among them.
    fn session_chain(&self) -> Option<(Vec<LayerId>, Vec<nvp_core::FrameData>, usize)> {
        let s = self.text_session.as_ref()?;
        let mut ids = self.doc.chain_of(s.layer);
        if ids.is_empty() {
            ids.push(s.layer);
        }
        let frames: Vec<nvp_core::FrameData> = ids
            .iter()
            .map(|&id| {
                let mut f = if id == s.layer {
                    s.frame.clone()
                } else {
                    self.doc.frame(id).cloned().unwrap_or_default()
                };
                f.obstacles = self.doc.obstacles_for(id);
                f
            })
            .collect();
        let which = ids.iter().position(|&i| i == s.layer).unwrap_or(0);
        Some((ids, frames, which))
    }

    /// What drawing the text being edited needs, gathered on the UI thread so the drawing
    /// itself can run anywhere.
    fn session_render_input(&self, data: &TextData) -> Result<RenderInput, String> {
        let (ids, frames, _) = self.session_chain().ok_or("No text is being edited")?;
        Ok(RenderInput {
            ids,
            frames,
            resolved: data.resolved(self.doc.styles()),
            pad: nvp_text::padding(data),
        })
    }

    /// Draws the text being edited, once for every frame of its chain: (layer, picture, how far
    /// the text is from the picture's top-left corner).
    fn render_session(&self, data: &TextData) -> Result<SessionPictures, String> {
        let Some(lib) = self.fonts.get() else {
            return Err("The fonts are still loading".into());
        };
        render_input(lib, &self.session_render_input(data)?)
    }

    /// The text layer under canvas point `p`, topmost first.
    pub fn text_layer_at(&self, p: (f32, f32)) -> Option<LayerId> {
        self.doc.walk().into_iter().rev().find(|&id| {
            self.doc.text(id).is_some()
                && self.doc.layer(id).is_some_and(|l| l.visible)
                && self.pickable(id)
                && self.in_text_box(id, p)
        })
    }

    /// Whether canvas point `p` lies in the box of text layer `id`. The whole text picture
    /// counts, not just where there are letters, so a click between two words, after the end of
    /// a short line or between two lines still finds the text box.
    pub(crate) fn in_text_box(&self, id: LayerId, p: (f32, f32)) -> bool {
        self.doc.pixels(id).is_some_and(|img| {
            let whole = nvp_core::Rect {
                x0: 0.0,
                y0: 0.0,
                x1: img.width() as f32,
                y1: img.height() as f32,
            };
            let b = whole.transformed_bounds(self.doc.effective_transform(id));
            p.0 >= b.x0 && p.0 <= b.x1 && p.1 >= b.y0 && p.1 <= b.y1
        })
    }

    /// Starts editing text layer `id` with the caret at canvas point `p` (the Move tool's
    /// double-click, the Text tool's press).
    pub fn edit_text_at(&mut self, id: LayerId, p: (f32, f32)) {
        self.begin_text(Some(id), p);
        self.text_window_hidden = true;
        if self.text_session.as_ref().is_some_and(|s| s.layer == id) {
            self.text_place_caret(p, false);
        }
    }

    /// Starts editing the text layer `id`, or (with `None`) new text with its corner at `at`.
    pub fn begin_text(&mut self, existing: Option<LayerId>, at: (f32, f32)) {
        self.begin_text_in(existing, at, nvp_core::FrameData::default());
    }

    /// Like `begin_text`; new text goes into `frame` (an existing layer keeps its own frame).
    pub fn begin_text_in(
        &mut self,
        existing: Option<LayerId>,
        at: (f32, f32),
        frame: nvp_core::FrameData,
    ) {
        self.finish_text(true);
        let session = match existing {
            Some(id) => {
                let (Some((frame, data)), Some(layer)) =
                    (self.doc.text_part(id), self.doc.layer(id))
                else {
                    return;
                };
                let frames: Vec<OrigFrame> = self
                    .doc
                    .chain_of(id)
                    .into_iter()
                    .filter_map(|lid| {
                        Some(OrigFrame {
                            id: lid,
                            frame: self.doc.frame(lid)?.clone(),
                            pixels: self.doc.pixels(lid)?.clone(),
                            transform: self.doc.layer(lid)?.transform,
                            name: self.doc.layer(lid)?.name.clone(),
                        })
                    })
                    .collect();
                self.selected = Some(id);
                TextSession {
                    layer: id,
                    data: data.clone(),
                    frame: frame.clone(),
                    is_new: false,
                    original: Some(Original { data, frames }),
                    parent: layer.parent,
                    font_search: String::new(),
                    error: None,
                    sel: Default::default(),
                    undo: Vec::new(),
                    redo: Vec::new(),
                    last_op: LastOp::None,
                    dragging: false,
                    features_seen: None,
                    custom_features: String::new(),
                }
            }
            None => {
                let mut data = self.text_defaults.clone();
                data.text.clear();
                data.origin = at;
                let [r, g, b] = self.brush.color;
                data.color = [r, g, b, 255];
                let parent = self
                    .selected
                    .and_then(|id| self.doc.layer(id))
                    .filter(|l| l.kind.is_container())
                    .map(|l| l.id);
                let Ok(id) = self.doc.add_layer(parent, "Text", LayerKind::Pixel) else {
                    return;
                };
                // The preview is named after the words as they are typed, like the layer made
                // from it at the end.
                if let Some(l) = self.doc.layer_mut(id) {
                    l.name_from_text = true;
                }
                self.selected = Some(id);
                TextSession {
                    layer: id,
                    data,
                    frame,
                    is_new: true,
                    original: None,
                    parent,
                    font_search: String::new(),
                    error: None,
                    sel: Default::default(),
                    undo: Vec::new(),
                    redo: Vec::new(),
                    last_op: LastOp::None,
                    dragging: false,
                    features_seen: None,
                    custom_features: String::new(),
                }
            }
        };
        self.text_session = Some(session);
        self.text_window_hidden = false;
        self.update_text(true);
        // The caret starts at the end.
        // (Not `text_move`: that would carry the session over to the last frame of a chain, and
        // the click that started it may be in another one.)
        if let Some(lay) = self.edit_layout()
            && let Some(s) = &mut self.text_session
        {
            s.sel = lay.motion(s.sel, nvp_text::Motion::TextEnd, false);
        }
    }

    /// The layout of the text being edited.
    pub(crate) fn edit_layout(&self) -> Option<nvp_text::TextLayout> {
        let s = self.text_session.as_ref()?;
        let mut data = s.data.resolved(self.doc.styles());
        data.sanitize();
        let (_, frames, which) = self.session_chain()?;
        let refs: Vec<&nvp_core::FrameData> = frames.iter().collect();
        nvp_text::text_layout_chain(self.fonts.get()?, &data, &refs, which)
    }

    /// When the caret has moved into another frame of the chain, that frame becomes the one
    /// being edited.
    fn follow_caret_frame(&mut self) {
        let Some(lay) = self.edit_layout() else {
            return;
        };
        let Some((ids, _, which)) = self.session_chain() else {
            return;
        };
        let Some(s) = &self.text_session else { return };
        let to = lay.frame_of(lay.focus_index(s.sel)).min(ids.len() - 1);
        if to == which {
            return;
        }
        let id = ids[to];
        let frame = self.doc.frame(id).cloned().unwrap_or_default();
        if let Some(s) = &mut self.text_session {
            s.layer = id;
            s.frame = frame;
        }
        self.selected = Some(id);
    }

    /// Puts the caret where canvas point `p` is in the text being edited (`extend`: keeps the
    /// anchor, selecting). Returns whether `p` was inside the text.
    pub fn text_place_caret(&mut self, p: (f32, f32), extend: bool) -> bool {
        let Some((x, y)) = self.text_box_point(p) else {
            return false;
        };
        let Some(lay) = self.edit_layout() else {
            return false;
        };
        if let Some(s) = &mut self.text_session {
            s.sel = if extend {
                lay.extend_to(s.sel, x, y)
            } else {
                lay.at_point(x, y)
            };
            s.last_op = LastOp::None;
        }
        true
    }

    /// Canvas point -> point in the text box being edited (the box's corner is (0, 0)).
    fn text_box_point(&self, p: (f32, f32)) -> Option<(f32, f32)> {
        let s = self.text_session.as_ref()?;
        let inv = self.doc.effective_transform(s.layer).inverse()?;
        let q = inv.apply(p);
        let pad = nvp_text::padding(&s.data) as f32;
        let (x, y) = (q.0 - pad, q.1 - pad);
        // Text on a path: the click is projected onto the path, which gives the place in the
        // straight text the letters were shaped in.
        if s.data.path.is_some()
            && let Some(m) = self
                .fonts
                .get()
                .and_then(|lib| nvp_text::path_mapper(lib, &s.data))
        {
            return Some(m.unmap(x, y));
        }
        Some((x, y))
    }

    /// Applies one keyboard change to the text being edited. Returns text for the clipboard
    /// (Copy and Cut).
    pub fn text_edit(&mut self, op: EditOp) -> Option<String> {
        use nvp_text::Motion;
        if op == EditOp::Done {
            self.finish_text(true);
            return None;
        }
        let lay = self.edit_layout()?;
        // Tab in a list item moves it one level in, like typing at the front of a list line.
        let op = match op {
            EditOp::Insert(t) if t == "\t" => {
                let in_list = self.text_session.as_ref().is_some_and(|s| {
                    s.data
                        .para_format(s.data.paragraph_at(lay.focus_index(s.sel)))
                        .list
                        .is_some()
                });
                if in_list {
                    EditOp::ListLevel(1)
                } else {
                    EditOp::Insert(t)
                }
            }
            other => other,
        };
        if let EditOp::ListLevel(delta) = op {
            let range = self
                .text_session
                .as_ref()
                .map(|s| lay.range(s.sel))
                .unwrap_or(0..0);
            self.edit_session(|d| {
                if d.paras.is_empty() {
                    return;
                }
                let (a, b) = (d.paragraph_at(range.start), d.paragraph_at(range.end));
                for p in a..=b.min(d.paras.len() - 1) {
                    if let Some(l) = &mut d.paras[p].list {
                        let level = i32::from(l.level) + i32::from(delta);
                        l.level = level.clamp(0, i32::from(nvp_core::MAX_LIST_LEVEL)) as u8;
                    }
                }
            });
            return None;
        }
        let s = self.text_session.as_mut()?;
        let range = lay.range(s.sel);
        let focus = lay.focus_index(s.sel);
        let text = s.data.text.clone();
        let mut out = None;
        let (mut replace, mut kind): (Option<(std::ops::Range<usize>, String)>, LastOp) =
            (None, LastOp::None);
        let is_move = matches!(op, EditOp::Move(..));
        match op {
            EditOp::Move(m, extend) => {
                s.sel = lay.motion(s.sel, m, extend);
                s.last_op = LastOp::None;
            }
            EditOp::SelectAll => {
                s.sel = lay.all();
                s.last_op = LastOp::None;
            }
            EditOp::Copy => out = text.get(range).map(str::to_string),
            EditOp::Cut => {
                out = text.get(range.clone()).map(str::to_string);
                if !range.is_empty() {
                    replace = Some((range, String::new()));
                    kind = LastOp::None;
                }
            }
            EditOp::Insert(t) | EditOp::Paste(t) => {
                let clean = clean_input(&t);
                if !clean.is_empty() {
                    kind = if clean.chars().count() == 1 {
                        LastOp::Typing
                    } else {
                        LastOp::None
                    };
                    replace = Some((range, clean));
                }
            }
            EditOp::Backspace | EditOp::WordBackspace => {
                let range = if !range.is_empty() {
                    range
                } else {
                    let from = if op == EditOp::WordBackspace {
                        let m = lay.motion(s.sel, Motion::WordLeft, false);
                        lay.focus_index(m).min(focus)
                    } else {
                        lay.previous_boundary(&text, focus)
                    };
                    from..focus
                };
                if !range.is_empty() {
                    replace = Some((range, String::new()));
                    kind = LastOp::Deleting;
                }
            }
            EditOp::Delete | EditOp::WordDelete => {
                let range = if !range.is_empty() {
                    range
                } else {
                    let to = if op == EditOp::WordDelete {
                        let m = lay.motion(s.sel, Motion::WordRight, false);
                        lay.focus_index(m).max(focus)
                    } else {
                        lay.next_boundary(&text, focus)
                    };
                    focus..to
                };
                if !range.is_empty() {
                    replace = Some((range, String::new()));
                    kind = LastOp::Deleting;
                }
            }
            EditOp::ToggleBold | EditOp::ToggleItalic | EditOp::ToggleUnderline => {
                if range.is_empty() {
                    self.message = Some("Select some text first".into());
                    return None;
                }
                let now = s.data.style_at(range.start);
                let change = if op == EditOp::ToggleBold {
                    nvp_core::SpanStyle {
                        bold: Some(!now.bold.unwrap_or(false)),
                        ..Default::default()
                    }
                } else if op == EditOp::ToggleUnderline {
                    nvp_core::SpanStyle {
                        underline: Some(!now.underline.unwrap_or(false)),
                        ..Default::default()
                    }
                } else {
                    nvp_core::SpanStyle {
                        italic: Some(!now.italic.unwrap_or(false)),
                        ..Default::default()
                    }
                };
                s.push_undo(focus);
                s.last_op = LastOp::None;
                s.data.apply_style(range, &change);
                self.update_text(false);
                return None;
            }
            EditOp::Undo => {
                if let Some(snap) = s.undo.pop() {
                    let now = s.snapshot(focus);
                    s.redo.push(now);
                    let at = s.restore(snap);
                    self.after_text_change(at);
                }
                return None;
            }
            EditOp::Redo => {
                if let Some(snap) = s.redo.pop() {
                    let now = s.snapshot(focus);
                    s.undo.push(now);
                    let at = s.restore(snap);
                    self.after_text_change(at);
                }
                return None;
            }
            // Handled above, before the text was looked at.
            EditOp::ListLevel(_) | EditOp::Done => {}
        }
        if let Some((range, with)) = replace {
            // Room left under the length limit.
            let room = nvp_core::MAX_TEXT_CHARS
                .saturating_sub(text.chars().count() - text[range.clone()].chars().count());
            let with: String = with.chars().take(room).collect();
            // A run of typed letters (or of Backspaces) is one undo step.
            if kind == LastOp::None || kind != s.last_op {
                s.push_undo(focus);
            }
            s.redo.clear();
            s.last_op = kind;
            let at = range.start + with.len();
            s.data.replace_range(range, &with);
            self.after_text_change(at);
        }
        if is_move {
            // The caret may have crossed into another frame of the chain.
            self.follow_caret_frame();
        }
        out
    }

    /// The text changed: draw it again and put the caret at byte `at`.
    fn after_text_change(&mut self, at: usize) {
        self.update_text(false);
        if let Some(lay) = self.edit_layout()
            && let Some(s) = &mut self.text_session
        {
            s.sel = lay.at_index(at);
        }
        self.follow_caret_frame();
    }

    /// Changes the text being edited as one undoable step of the editing session.
    pub(crate) fn edit_session(&mut self, f: impl FnOnce(&mut TextData)) {
        let at = self
            .edit_layout()
            .zip(self.text_session.as_ref())
            .map_or(0, |(lay, s)| lay.focus_index(s.sel));
        let Some(s) = &mut self.text_session else {
            return;
        };
        s.push_undo(at);
        s.last_op = LastOp::None;
        f(&mut s.data);
        self.update_text(false);
    }

    /// Re-renders the text being edited into its layer, and into the other frames of its chain
    /// (not an undo step). `first` places a new layer; afterwards the text's own corner stays
    /// where it is even when the picture grows.
    pub fn update_text(&mut self, first: bool) {
        let Some(session) = &self.text_session else {
            return;
        };
        let (id, mut data) = (session.layer, session.data.clone());
        let frame = session.frame.clone();
        data.sanitize();
        // A redraw still running in the background is for an older state.
        self.text_redraw.forget_job();
        let started = std::time::Instant::now();
        let pictures = self.render_session(&data);
        self.text_redraw.note_cost(started.elapsed());
        self.apply_session_pictures(id, frame, data, pictures, first);
    }

    /// Redraws the text being edited after a change made with a control of the Text window or
    /// the options bar. A text that takes long to draw (a big one with an outline and a shadow)
    /// is drawn on a worker thread, so the control being dragged (the marker of the colour
    /// picker, a slider) follows the pointer every frame; the canvas shows the newest state as
    /// soon as it is drawn, and changes made meanwhile are drawn right after.
    pub(crate) fn update_text_live(&mut self) {
        if self.text_session.is_none() {
            return;
        }
        if !self.text_redraw.in_background() || self.fonts.get().is_none() {
            self.update_text(false);
            return;
        }
        if self.text_redraw.job.is_some() {
            self.text_redraw.pending = true;
            return;
        }
        self.start_text_redraw();
    }

    /// Starts drawing the text being edited on a worker thread.
    fn start_text_redraw(&mut self) {
        let Some(session) = &self.text_session else {
            return;
        };
        let (id, mut data) = (session.layer, session.data.clone());
        let frame = session.frame.clone();
        data.sanitize();
        let Ok(input) = self.session_render_input(&data) else {
            self.update_text(false);
            return;
        };
        let fonts = self.fonts.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("text-redraw".into())
            .spawn(move || {
                let started = std::time::Instant::now();
                let out = match fonts.get() {
                    Some(lib) => render_input(lib, &input),
                    None => Err("The fonts are still loading".into()),
                };
                let _ = tx.send((out, started.elapsed()));
            });
        if spawned.is_err() {
            self.update_text(false);
            return;
        }
        self.text_redraw.generation += 1;
        self.text_redraw.pending = false;
        self.text_redraw.job = Some(TextJob {
            rx,
            generation: self.text_redraw.generation,
            layer: id,
            frame,
            data,
        });
    }

    /// Takes the picture of a background redraw when it is ready (called every frame).
    /// Returns whether a redraw is still running.
    pub(crate) fn poll_text_redraw(&mut self) -> bool {
        let Some(job) = &self.text_redraw.job else {
            return false;
        };
        let (pictures, cost) = match job.rx.try_recv() {
            Ok(answer) => answer,
            Err(std::sync::mpsc::TryRecvError::Empty) => return true,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.text_redraw.job = None;
                return false;
            }
        };
        let Some(job) = self.text_redraw.job.take() else {
            return false;
        };
        self.text_redraw.note_cost(cost);
        let current = job.generation == self.text_redraw.generation
            && self
                .text_session
                .as_ref()
                .is_some_and(|s| s.layer == job.layer);
        if current {
            self.apply_session_pictures(job.layer, job.frame, job.data, pictures, false);
        }
        if self.text_redraw.pending && self.text_session.is_some() {
            self.start_text_redraw();
        } else {
            self.text_redraw.pending = false;
        }
        self.text_redraw.job.is_some()
    }

    /// Puts freshly drawn pictures of the text being edited into its layers (not an undo step).
    fn apply_session_pictures(
        &mut self,
        id: LayerId,
        frame: nvp_core::FrameData,
        data: TextData,
        pictures: Result<SessionPictures, String>,
        first: bool,
    ) {
        // How much room the stored picture has around the text (the same for every frame).
        let old_pad = self.doc.text(id).map(nvp_text::padding);
        match pictures {
            Ok(pictures) => {
                let _ = self.doc.put_text_part(id, Some((frame, data.clone())));
                let new_layer = first && session_is_new(&self.text_session);
                let live_name = nvp_core::text_layer_name(&data.text);
                for (lid, img, pad) in pictures {
                    let _ = self.doc.replace_pixels(lid, img);
                    let pad = pad as f32;
                    let before = old_pad.map_or(pad, |p| p as f32);
                    if let Some(layer) = self.doc.layer_mut(lid) {
                        // Not an undo step: the name the commit records is worked out again.
                        if layer.name_from_text && layer.name != live_name {
                            layer.name.clone_from(&live_name);
                        }
                        layer.transform = if new_layer && lid == id {
                            Transform::translate(
                                data.origin.0.round() - pad,
                                data.origin.1.round() - pad,
                            )
                        } else {
                            // Keep the text where it is when the room around it changes.
                            let delta = before - pad;
                            Transform::translate(delta, delta).then(layer.transform)
                        };
                    }
                }
                if let Some(s) = &mut self.text_session {
                    s.error = None;
                }
            }
            Err(e) => {
                if let Some(s) = &mut self.text_session {
                    s.error = Some(e);
                }
            }
        }
    }

    /// Ends editing. With `commit` the change becomes one undo step (empty text removes the
    /// layer); without, everything goes back to how it was.
    pub fn finish_text(&mut self, commit: bool) {
        let Some(open) = &self.text_session else {
            return;
        };
        // A pick of the text colour ends with the editing.
        self.eyedropper.text_pick = false;
        // The pictures are drawn again below; a background redraw is no longer wanted.
        self.text_redraw.forget_job();
        let mut data = open.data.clone();
        data.sanitize();
        let empty = data.text.trim().is_empty();
        let rendered = self.render_session(&data);
        // The frames of the chain as they are now (the open one as it was edited).
        let live: Vec<(LayerId, nvp_core::FrameData, Transform)> = self
            .session_chain()
            .map(|(ids, frames, _)| {
                ids.into_iter()
                    .zip(frames)
                    .filter_map(|(id, mut f)| {
                        // Obstacles are worked out when drawing; they are not part of a frame.
                        f.obstacles.clear();
                        Some((id, f, self.doc.layer(id)?.transform))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let Some(session) = self.text_session.take() else {
            return;
        };
        let id = session.layer;
        let frame = session.frame.clone();
        // The pictures drawn while editing show fields as typed: have them drawn again.
        self.wrap_sigs.remove(&id);
        for (lid, _, _) in &live {
            self.wrap_sigs.remove(lid);
        }
        match (session.is_new, session.original) {
            // New text: the live layer was only a preview.
            (true, _) => {
                let transform = self.doc.layer(id).map(|l| l.transform);
                let _ = self.doc.remove_layer(id);
                self.selected = None;
                if commit
                    && (!empty || !frame.auto_size)
                    && let (Ok(pictures), Some(t)) = (rendered, transform)
                    && let Some((_, img, _)) = pictures.into_iter().next()
                {
                    let before = self.doc.walk();
                    self.exec(
                        AddTextLayer::new("Text", session.parent, data.clone(), img)
                            .named_from_text()
                            .frame(frame.clone())
                            .at(t),
                    );
                    // The new layer is the one that was not there before.
                    self.selected = self.doc.walk().into_iter().find(|i| !before.contains(i));
                    self.remember_text_style(&data);
                }
            }
            (false, Some(original)) => {
                // Put the original back, then record the change on top of it.
                for o in &original.frames {
                    let _ = self.doc.replace_pixels(o.id, o.pixels.clone());
                    let _ = self.doc.set_frame(o.id, o.frame.clone());
                    if let Some(l) = self.doc.layer_mut(o.id) {
                        l.transform = o.transform;
                        l.name.clone_from(&o.name);
                    }
                }
                if let Some(first) = original.frames.first() {
                    let _ = self.doc.put_text_part(
                        first.id,
                        Some((first.frame.clone(), original.data.clone())),
                    );
                }
                let changed = data != original.data
                    || live.iter().any(|(lid, f, _)| {
                        original
                            .frames
                            .iter()
                            .find(|o| o.id == *lid)
                            .is_none_or(|o| o.frame != *f)
                    });
                let alone = original.frames.len() <= 1;
                if commit {
                    // An empty text box is removed; an empty fixed frame stays (it can be linked).
                    if empty && alone && frame.auto_size {
                        self.exec(RemoveLayer::new(id));
                        self.selected = None;
                    } else if changed && let Ok(pictures) = rendered {
                        let mut commands: Vec<Box<dyn nvp_core::Command>> = Vec::new();
                        for (lid, img, _) in pictures {
                            let Some((_, f, t)) = live.iter().find(|(i, _, _)| *i == lid) else {
                                continue;
                            };
                            commands.push(Box::new(SetText::edit_framed(
                                lid,
                                data.clone(),
                                f.clone(),
                                img,
                                *t,
                            )));
                        }
                        if commands.len() == 1 {
                            if let Some(c) = commands.pop() {
                                self.exec_box(c);
                            }
                        } else {
                            self.exec_batch("Edit text", commands);
                        }
                        self.remember_text_style(&data);
                    }
                }
            }
            (false, None) => {}
        }
    }

    /// Ends the editing session (keeping the changes) and says which layer the frame `id` is now:
    /// a frame typed for the first time only becomes a layer when the session ends, under a new id.
    pub(crate) fn settle_frame(&mut self, id: LayerId) -> Option<LayerId> {
        let was_new = self
            .text_session
            .as_ref()
            .is_some_and(|s| s.layer == id && s.is_new);
        self.finish_text(true);
        if was_new {
            self.selected.filter(|&l| self.doc.frame(l).is_some())
        } else {
            self.doc.frame(id).map(|_| id)
        }
    }

    fn remember_text_style(&mut self, data: &TextData) {
        // New text starts plain: an outline or shadow is an effect the user adds each time.
        self.text_defaults = TextData {
            text: String::new(),
            origin: (0.0, 0.0),
            spans: Vec::new(),
            outline: None,
            shadow: None,
            ..data.clone()
        };
        self.count_font_use(&data.family);
    }

    /// Counts one more use of `family`, keeps the most used first (and, among equals, the one
    /// used last), remembers the top ones for the font list and saves the counts.
    pub fn count_font_use(&mut self, family: &str) {
        if let Some(e) = self.font_stats.iter_mut().find(|(f, _)| f == family) {
            e.1 += 1;
        } else {
            self.font_stats.push((family.to_string(), 1));
        }
        // Stable sort: the entry used last goes before the ones it ties with.
        if let Some(at) = self.font_stats.iter().position(|(f, _)| f == family) {
            let used = self.font_stats.remove(at);
            self.font_stats.insert(0, used);
        }
        self.font_stats.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
        self.font_stats.truncate(200);
        self.recent_fonts = self
            .font_stats
            .iter()
            .take(RECENT_FONTS)
            .map(|(f, _)| f.clone())
            .collect();
        // Only the real program keeps them (tests have no settings file).
        if self.settings_file.is_some() {
            crate::fontstats::save(&self.font_stats);
        }
    }

    /// Turns a text layer into plain pixels (one undo step).
    pub fn rasterise_text(&mut self, id: LayerId) -> bool {
        if self.text_session.as_ref().is_some_and(|s| s.layer == id) {
            self.finish_text(true);
        }
        if self.doc.text(id).is_none() {
            return false;
        }
        self.exec(SetText::rasterise(id));
        true
    }

    /// Turns a text layer into an editable shape made of the letters' outlines (one undo step).
    /// The text's outline and shadow are not carried over.
    pub fn text_to_shape(&mut self, id: LayerId) -> bool {
        if self.text_session.as_ref().is_some_and(|s| s.layer == id) {
            self.finish_text(true);
        }
        if self.doc.text(id).is_none() {
            return false;
        }
        match self.text_shape_parts(id) {
            Ok((data, img, t, dropped)) => {
                self.exec(nvp_core::TextToShape::new(id, data, img, t));
                self.message = Some(if dropped {
                    "Converted to a shape; the outline and shadow of the text were dropped".into()
                } else {
                    "Converted to a shape".into()
                });
                true
            }
            Err(e) => {
                self.message = Some(e);
                false
            }
        }
    }

    /// What converting text layer `id` to a shape makes, without doing it: the shape (in the
    /// text picture's own pixel space), its picture, the layer transform that keeps it in place
    /// and whether the text's outline or shadow is dropped.
    pub(crate) fn text_shape_parts(
        &self,
        id: LayerId,
    ) -> Result<
        (
            nvp_core::VectorData,
            nvp_core::TiledImage,
            nvp_core::Transform,
            bool,
        ),
        String,
    > {
        let text = self.doc.text(id).cloned().ok_or("not a text layer")?;
        let lib = self
            .fonts
            .get()
            .ok_or("The fonts are still loading; try again in a moment")?;
        let (chain, which) = self.doc.chain_frames(id);
        let refs: Vec<&nvp_core::FrameData> = chain.iter().collect();
        let paths = nvp_text::outline_paths(lib, &self.doc.rendered_text(id, &text), &refs, which)
            .map_err(|e| format!("Cannot convert the text: {e:?}"))?;
        let nodes: usize = paths.iter().map(|p| p.nodes.len()).sum();
        if paths.is_empty() || paths.len() > nvp_core::MAX_SUBPATHS || nodes > nvp_core::MAX_NODES {
            return Err(if paths.is_empty() {
                "The text has no letters to convert".into()
            } else {
                "The text is too long to convert to a shape".into()
            });
        }
        let data = nvp_core::VectorData {
            paths,
            fill: Some(nvp_core::Paint::Solid(text.color)),
            stroke: None,
            fill_rule: nvp_core::FillRule::NonZero,
            origin: (0, 0),
            extras: Vec::new(),
            global_fill: None,
            global_stroke: None,
            overprint: false,
            repeater: None,
        };
        let (data, img) =
            Self::render_shape(&data, None).map_err(|e| format!("Cannot convert the text: {e}"))?;
        let layer = self.doc.layer(id).ok_or("no such layer")?;
        // The shape lives in the text picture's own pixel space, so the layer keeps its place.
        let t = nvp_core::Transform::translate(data.origin.0 as f32, data.origin.1 as f32)
            .then(layer.transform);
        Ok((
            data,
            img,
            t,
            text.outline.is_some() || text.shadow.is_some(),
        ))
    }

    /// Before an edit that works on pixels: a text layer becomes plain pixels first, with a note.
    pub fn ensure_not_text(&mut self, id: LayerId) {
        if self.doc.smart(id).is_some() && self.rasterise_smart(id) {
            self.message =
                Some("The smart object was turned into pixels so it can be painted on".into());
        }
        if self.doc.text(id).is_some() && self.rasterise_text(id) {
            self.message = Some("The text was turned into pixels so it can be painted on".into());
        }
        if self.doc.table(id).is_some() && self.rasterise_table(id) {
            self.message = Some("The table was turned into pixels so it can be painted on".into());
        }
        if self.doc.imageframe(id).is_some() && self.rasterise_image_frame(id) {
            self.message =
                Some("The picture frame was turned into pixels so it can be painted on".into());
        }
        if self.doc.warp(id).is_some() && self.apply_warp(id) {
            self.message = Some("The warp was applied so the layer can be painted on".into());
        }
        if self.doc.vector(id).is_some() && self.rasterise_vector(id) {
            self.message = Some("The shape was turned into pixels so it can be painted on".into());
        }
    }
}

/// The pictures of the text being edited: (layer, picture, how far the text is from the
/// picture's top-left corner) for every frame of its chain.
type SessionPictures = Vec<(LayerId, TiledImage, u32)>;

/// Everything drawing the text being edited needs (owned, so a worker thread can draw it).
struct RenderInput {
    ids: Vec<LayerId>,
    frames: Vec<nvp_core::FrameData>,
    resolved: TextData,
    pad: u32,
}

fn render_input(lib: &FontLibrary, input: &RenderInput) -> Result<SessionPictures, String> {
    let refs: Vec<&nvp_core::FrameData> = input.frames.iter().collect();
    let all = nvp_text::render_all(lib, &input.resolved, &refs).map_err(|e| e.to_string())?;
    Ok(input
        .ids
        .iter()
        .zip(all)
        .map(|(&id, r)| {
            let mut img = TiledImage::new(r.width, r.height);
            img.blit_rgba8(0, 0, r.width, r.height, &r.rgba);
            (id, img, input.pad)
        })
        .collect())
}

/// What a redraw on the worker thread answers: the pictures and how long they took.
type RedrawAnswer = (Result<SessionPictures, String>, std::time::Duration);

/// A redraw of the text being edited running on a worker thread.
pub(crate) struct TextJob {
    rx: std::sync::mpsc::Receiver<RedrawAnswer>,
    generation: u64,
    layer: LayerId,
    frame: nvp_core::FrameData,
    data: TextData,
}

/// Redraws of the text being edited while a control is dragged or a colour picked. Drawing a
/// big text with an outline and a shadow can take longer than a frame; done on the UI thread
/// it held every frame of the drag, so the colour picker's marker lagged behind the pointer.
#[derive(Default)]
pub(crate) struct TextRedraw {
    /// How long a redraw took, smoothed.
    cost: std::time::Duration,
    /// Counts the states drawn; a background picture is only used for the newest one.
    generation: u64,
    pub(crate) job: Option<TextJob>,
    /// A change came while the worker was drawing: draw again when it is done.
    pub(crate) pending: bool,
    /// Tests: always draw live changes in the background.
    #[cfg(test)]
    pub(crate) always_background: bool,
}

/// A redraw longer than this goes to the worker thread during a drag.
const LIVE_REDRAW_BUDGET: std::time::Duration = std::time::Duration::from_millis(8);

impl TextRedraw {
    fn note_cost(&mut self, took: std::time::Duration) {
        self.cost = if self.cost.is_zero() {
            took
        } else {
            (self.cost * 3 + took) / 4
        };
    }

    fn in_background(&self) -> bool {
        #[cfg(test)]
        if self.always_background {
            return true;
        }
        self.cost > LIVE_REDRAW_BUDGET
    }

    fn forget_job(&mut self) {
        self.generation += 1;
        self.job = None;
        self.pending = false;
    }
}

fn session_is_new(s: &Option<TextSession>) -> bool {
    s.as_ref().is_some_and(|s| s.is_new)
}

/// Mouse handling for the Text tool. Inside the text being edited a press puts the caret, a drag
/// selects, a double-click selects a word and a triple-click a line. A press on another text
/// layer starts editing it with the caret there, so a press and drag selects letters at once. A
/// click on empty canvas starts new text.
pub fn canvas_input(response: &egui::Response, ui: &egui::Ui, app: &mut Ui, xf: Xf) {
    let Some(pos) = ui.input(|i| i.pointer.interact_pos()) else {
        return;
    };
    let p = xf.to_doc(pos);
    let (down, released, shift) = ui.input(|i| {
        (
            i.pointer.primary_down(),
            i.pointer.primary_released(),
            i.modifiers.shift,
        )
    });
    // The press counts only when it lands on the canvas (not on a window above it).
    let pressed = response.hovered() && ui.input(|i| i.pointer.primary_pressed());
    let dragging = app.text_session.as_ref().is_some_and(|s| s.dragging);
    // Another text box drawn above the open one (a note inside a big frame) wins a fresh press:
    // it is edited instead of the caret being put into the frame underneath. A drag that began
    // in the open text keeps going, also when it leaves the box.
    let covered = app
        .text_session
        .as_ref()
        .is_some_and(|s| !s.dragging && app.text_layer_at(p).is_some_and(|top| top != s.layer));
    let inside = dragging
        || (!covered
            && app
                .text_session
                .as_ref()
                .is_some_and(|s| app.in_text_box(s.layer, p)));
    if inside {
        if response.triple_clicked() {
            select_at(app, p, 2);
        } else if response.double_clicked() {
            select_at(app, p, 1);
        } else if pressed {
            app.text_place_caret(p, shift);
            if let Some(s) = &mut app.text_session {
                s.dragging = true;
            }
        } else if dragging && down {
            // Follows the pointer from the first pixel (egui's drag threshold is not waited
            // for, so short drags select too).
            app.text_place_caret(p, true);
        }
        if (released || !down)
            && let Some(s) = &mut app.text_session
        {
            s.dragging = false;
        }
        return;
    }
    if pressed && let Some(id) = app.text_layer_at(p) {
        app.edit_text_at(id, p);
        if let Some(s) = &mut app.text_session {
            s.dragging = true;
        }
        return;
    }
    if !response.clicked_by(egui::PointerButton::Primary) || app.text_layer_at(p).is_some() {
        return;
    }
    // A plain click on the empty ground round the page finishes the text (keeping it) and
    // gives the Move tool back, instead of starting a new text out there.
    let plain = ui.input(|i| i.modifiers.is_none());
    if plain && app.text_click_outside_page(p) {
        return;
    }
    if app.fonts.get().is_none() {
        app.message = Some("The fonts are still loading, try again in a moment".into());
        return;
    }
    app.begin_text(None, p);
    app.text_window_hidden = true;
}

/// Selects the word (`what` = 1) or line (2) at canvas point `p` of the text being edited.
fn select_at(app: &mut Ui, p: (f32, f32), what: u8) {
    let Some((x, y)) = app.text_box_point(p) else {
        return;
    };
    let Some(lay) = app.edit_layout() else { return };
    if let Some(s) = &mut app.text_session {
        s.sel = if what == 1 {
            lay.word_at(x, y)
        } else {
            lay.line_at(x, y)
        };
        s.last_op = LastOp::None;
    }
}

/// Keyboard handling while text is being edited on the canvas. Takes every text and key event
/// (so no shortcut, tool key or panel sees them) except combinations with Ctrl or Alt that
/// editing does not use (Ctrl+S ...). Does nothing while a text field has the keyboard.
pub fn typing(ctx: &egui::Context, app: &mut Ui) {
    if app.text_session.is_none() || ctx.text_edit_focused() {
        return;
    }
    let events: Vec<egui::Event> = ctx.input(|i| i.events.clone());
    if events.is_empty() {
        return;
    }
    let mut keep = Vec::new();
    let mut ops = Vec::new();
    for ev in events {
        match &ev {
            egui::Event::Text(t) => ops.push(EditOp::Insert(t.clone())),
            egui::Event::Paste(t) => ops.push(EditOp::Paste(t.clone())),
            egui::Event::Copy => ops.push(EditOp::Copy),
            egui::Event::Cut => ops.push(EditOp::Cut),
            egui::Event::Key {
                key,
                pressed,
                modifiers,
                ..
            } => {
                // Esc first ends a pick of the text colour; the editing goes on.
                if *pressed && *key == egui::Key::Escape && app.cancel_text_pick() {
                    continue;
                }
                // In a meme, Tab goes to the next caption box (Shift+Tab to the one before).
                if *pressed && *key == egui::Key::Tab && app.meme_tab(modifiers.shift) {
                    continue;
                }
                let mapped = if *pressed {
                    key_op(*key, *modifiers)
                } else {
                    None
                };
                match mapped {
                    Some(op) => ops.push(op),
                    // A plain key is typing (its letter arrives as a Text event): nobody else
                    // gets it. A key with Ctrl or Alt may be a shortcut for someone else.
                    None if modifiers.command || modifiers.alt => keep.push(ev),
                    None => {}
                }
            }
            _ => keep.push(ev),
        }
    }
    ctx.input_mut(|i| i.events = keep);
    for op in ops {
        // Undo and redo go through the program's own, which knows about changes still
        // waiting and goes on to the history when the editing has nothing left to take back.
        match op {
            EditOp::Undo => app.undo(),
            EditOp::Redo => app.redo(),
            op => {
                if let Some(text) = app.text_edit(op) {
                    ctx.copy_text(text);
                }
            }
        }
        if app.text_session.is_none() {
            break;
        }
    }
    ctx.request_repaint();
}

/// The edit a key press stands for, if any.
fn key_op(key: egui::Key, m: egui::Modifiers) -> Option<EditOp> {
    use egui::Key;
    use nvp_text::Motion::*;
    let word = m.command;
    Some(match key {
        Key::Escape => EditOp::Done,
        Key::Enter if m.command => EditOp::Done,
        Key::Enter => EditOp::Insert("\n".into()),
        Key::Tab if m.shift => EditOp::ListLevel(-1),
        Key::Tab => EditOp::Insert("\t".into()),
        Key::Backspace if word => EditOp::WordBackspace,
        Key::Backspace if m.alt => return None,
        Key::Backspace => EditOp::Backspace,
        Key::Delete if word => EditOp::WordDelete,
        Key::Delete => EditOp::Delete,
        Key::ArrowLeft => EditOp::Move(if word { WordLeft } else { Left }, m.shift),
        Key::ArrowRight => EditOp::Move(if word { WordRight } else { Right }, m.shift),
        Key::ArrowUp if !m.command => EditOp::Move(Up, m.shift),
        Key::ArrowDown if !m.command => EditOp::Move(Down, m.shift),
        Key::Home => EditOp::Move(if word { TextStart } else { LineStart }, m.shift),
        Key::End => EditOp::Move(if word { TextEnd } else { LineEnd }, m.shift),
        Key::A if m.command => EditOp::SelectAll,
        Key::B if m.command => EditOp::ToggleBold,
        Key::I if m.command => EditOp::ToggleItalic,
        Key::U if m.command => EditOp::ToggleUnderline,
        Key::Z if m.command && m.shift => EditOp::Redo,
        Key::Z if m.command => EditOp::Undo,
        Key::Y if m.command => EditOp::Redo,
        _ => return None,
    })
}

/// Ends the editing when another tool is picked.
pub fn leave(app: &mut Ui) {
    if app.text_session.is_some() {
        app.finish_text(true);
    }
}

/// An outline around the text being edited.
pub fn draw_frame(painter: &egui::Painter, app: &Ui, xf: Xf) {
    draw_frame_drag(painter, app, xf);
    let Some(s) = &app.text_session else { return };
    let Some(img) = app.doc.pixels(s.layer) else {
        return;
    };
    // The frame of the text box itself, not of the room around it for outline and shadow.
    let pad = nvp_text::padding(&s.data) as f32;
    let eff = app.doc.effective_transform(s.layer);
    let (w, h) = (img.width() as f32, img.height() as f32);
    let pts = [
        (pad, pad),
        (w - pad, pad),
        (w - pad, h - pad),
        (pad, h - pad),
    ]
    .map(|c| {
        let (x, y) = eff.apply(c);
        xf.to_screen(x, y)
    });
    painter.add(egui::Shape::closed_line(
        pts.to_vec(),
        egui::Stroke::new(1.0, Color32::from_rgb(0x4C, 0x9A, 0xFF)),
    ));
    draw_frame_extras(painter, app, xf);
    draw_caret(painter, app, xf);
}

/// The selection and the blinking caret.
fn draw_caret(painter: &egui::Painter, app: &Ui, xf: Xf) {
    let Some(s) = &app.text_session else { return };
    let Some(lay) = app.edit_layout() else { return };
    let pad = nvp_text::padding(&s.data) as f32;
    let eff = app.doc.effective_transform(s.layer);
    // Text on a path: the caret and the selection are bent along it.
    let mapper = s.data.path.as_ref().and_then(|_| {
        app.fonts
            .get()
            .and_then(|lib| nvp_text::path_mapper(lib, &s.data))
    });
    let to_screen = |x: f32, y: f32| {
        let (x, y) = mapper.as_ref().map_or((x, y), |m| m.map(x, y));
        let (cx, cy) = eff.apply((pad + x, pad + y));
        xf.to_screen(cx, cy)
    };
    let quad = |r: nvp_text::Rect| {
        vec![
            to_screen(r.x0, r.y0),
            to_screen(r.x1, r.y0),
            to_screen(r.x1, r.y1),
            to_screen(r.x0, r.y1),
        ]
    };
    let blue = Color32::from_rgba_unmultiplied(0x4C, 0x9A, 0xFF, 120);
    // Text below the bottom of a fixed frame is not shown, so neither are its caret and selection.
    let limit = (!s.frame.auto_size).then(|| s.frame.height - s.frame.insets[3] + 0.01);
    let shown = |r: &nvp_text::Rect| limit.is_none_or(|l| r.y1 <= l);
    for r in lay.selection_rects(s.sel).into_iter().filter(|r| shown(r)) {
        painter.add(egui::Shape::convex_polygon(
            quad(r),
            blue,
            egui::Stroke::NONE,
        ));
    }
    // A caret that blinks while nothing is being typed, and stays solid while keys are used.
    let time = painter.ctx().input(|i| i.time);
    let on = lay.is_caret(s.sel) && (time * 2.0) as i64 % 2 == 0;
    painter
        .ctx()
        .request_repaint_after(std::time::Duration::from_millis(250));
    let width = (1.5 / xf.zoom).max(1.0);
    let caret = lay.caret_rect(s.sel, width);
    let here = app
        .session_chain()
        .is_none_or(|(_, _, which)| lay.frame_of(lay.focus_index(s.sel)) == which);
    if on && here && shown(&caret) {
        painter.add(egui::Shape::convex_polygon(
            quad(caret),
            Color32::from_rgb(0x4C, 0x9A, 0xFF),
            egui::Stroke::NONE,
        ));
    }
}

/// A colour button that opens the full colour picker (wheel, sliders, palettes, hex code).
/// Returns whether the colour changed (live, also while dragging).
pub(crate) fn pick_colour(ui: &mut egui::Ui, c: &mut [u8; 4]) -> bool {
    crate::colorui::colour_popup(ui, "Colour", c, true).changed
}

/// The text colour control: the picker button and the hex field. Returns whether it changed.
pub(crate) fn text_colour(ui: &mut egui::Ui, c: &mut [u8; 4]) -> bool {
    crate::colorui::colour_row(ui, "Text colour", c).changed
}

/// The dropper button beside a text colour: lit while a pick runs (a second press ends it).
/// Returns whether it was pressed.
pub(crate) fn text_pick_button(ui: &mut egui::Ui, picking: bool) -> bool {
    let tokens = crate::theme::tokens();
    let tint = if picking { tokens.accent } else { tokens.text };
    ui.add(
        egui::Button::image(crate::icons::Icon::Eyedropper.image(16.0, tint))
            .selected(picking)
            .min_size(egui::Vec2::splat(crate::theme::CONTROL)),
    )
    .named("Pick the text colour from the picture")
    .on_hover_text("Pick the text colour from the picture (Esc cancels)")
    .clicked()
}

/// An alpha value (0..255) as a whole percentage.
pub(crate) fn opacity_percent(alpha: u8) -> i32 {
    (f32::from(alpha) / 255.0 * 100.0).round() as i32
}

/// A percentage (0..100) as an alpha value.
pub(crate) fn alpha_of_percent(pct: i32) -> u8 {
    (pct.clamp(0, 100) as f32 / 100.0 * 255.0).round() as u8
}

/// Gives the letters in `range` (or all of the text) the opacity `alpha`, each keeping its own
/// red, green and blue: letters coloured by the layer, a style or their own colour alike.
pub(crate) fn set_letter_alpha(
    data: &mut TextData,
    range: Option<std::ops::Range<usize>>,
    alpha: u8,
    sheet: &nvp_core::StyleSheet,
) {
    let whole = range.is_none();
    let range = range.unwrap_or(0..data.text.len());
    if whole {
        data.color[3] = alpha;
    }
    let shown = data.resolved(sheet);
    // The pieces of the range with one colour each: cut where a styled part starts or ends.
    let mut cuts = vec![range.start, range.end];
    for s in &shown.spans {
        for at in [s.start, s.end] {
            if at > range.start && at < range.end {
                cuts.push(at);
            }
        }
    }
    cuts.sort_unstable();
    cuts.dedup();
    for w in cuts.windows(2) {
        let (a, b) = (w[0], w[1]);
        if a >= b {
            continue;
        }
        let c = shown.style_at(a).color.unwrap_or(shown.color);
        if c[3] != alpha {
            data.apply_style(
                a..b,
                &nvp_core::SpanStyle {
                    color: Some([c[0], c[1], c[2], alpha]),
                    ..Default::default()
                },
            );
        }
    }
    data.sanitize();
}

impl Ui {
    /// The selected letters of the text being edited (none when only the caret shows).
    pub(crate) fn session_selection(&self) -> Option<std::ops::Range<usize>> {
        let s = self.text_session.as_ref()?;
        let r = self.edit_layout()?.range(s.sel);
        (!r.is_empty()).then_some(r)
    }

    /// The text colour the Text tool's options bar shows: of the selected letters of the text
    /// being edited (or of all of it), else of the selected text layer.
    pub(crate) fn text_colour_now(&self) -> Option<[u8; 4]> {
        if let Some(s) = &self.text_session {
            let resolved = s.data.resolved(self.doc.styles());
            let at = self.session_selection().map(|r| r.start);
            return Some(Look::of(&resolved, look_at(&resolved, at)).color);
        }
        let id = self.selected?;
        let resolved = self.doc.text(id)?.resolved(self.doc.styles());
        Some(Look::of(&resolved, look_at(&resolved, None)).color)
    }

    /// Gives text the colour `c`: the selected letters of the text being edited (or all of it;
    /// the editing session is one undo step), else the whole selected text layer. Outside a
    /// session the change is live and one undo step per pick: each change takes back the step
    /// made for this pick so far and makes it again, until `end_text_colour`.
    pub(crate) fn set_text_colour(&mut self, c: [u8; 4]) {
        if self.text_session.is_some() {
            let range = self.session_selection();
            let at = self
                .edit_layout()
                .zip(self.text_session.as_ref())
                .map_or(0, |(lay, s)| lay.focus_index(s.sel));
            if let Some(s) = &mut self.text_session {
                // One undo step of the editing per pick.
                if s.last_op != LastOp::Look {
                    s.push_undo(at);
                    s.last_op = LastOp::Look;
                }
                match range {
                    Some(r) => s.data.apply_style(
                        r,
                        &nvp_core::SpanStyle {
                            color: Some(c),
                            ..Default::default()
                        },
                    ),
                    None => colour_everywhere(&mut s.data, c, self.doc.styles()),
                }
            }
            self.update_text_live();
            return;
        }
        let Some(id) = self.selected.filter(|&id| self.doc.text(id).is_some()) else {
            return;
        };
        if self
            .text_colour_step
            .is_some_and(|(lid, len)| lid == id && self.history.len() == len)
        {
            let _ = self.history.undo(&mut self.doc);
        }
        let Some(mut data) = self.doc.text(id).cloned() else {
            return;
        };
        colour_everywhere(&mut data, c, self.doc.styles());
        self.apply_text_data(id, data, "Text colour");
        self.text_colour_step = Some((id, self.history.len()));
    }

    /// Whether canvas point `p` lies on the empty ground round the page: outside the canvas,
    /// with no layer sticking out there.
    pub(crate) fn outside_page_and_empty(&self, p: (f32, f32)) -> bool {
        let (w, h) = self.doc.canvas_size();
        let outside = !(p.0 >= 0.0 && p.1 >= 0.0 && p.0 < w as f32 && p.1 < h as f32);
        outside
            && crate::mover::pick_layer_in(&self.doc, p, self.isolated()).is_none()
            && self.text_layer_at(p).is_none()
    }

    /// A plain click of the Text tool at canvas point `p`. On the empty ground round the page
    /// it finishes the text being edited (its changes are kept, the Text window closes) and
    /// the Move tool comes back; returns whether it did. Drawing tools never come here: a
    /// click or stroke outside the page stays theirs.
    pub(crate) fn text_click_outside_page(&mut self, p: (f32, f32)) -> bool {
        if self.tool != crate::persona::Tool::Text || !self.outside_page_and_empty(p) {
            return false;
        }
        self.finish_text(true);
        self.eyedropper.text_pick = false;
        self.back_to_move();
        true
    }

    /// Ends a text colour pick of the options bar: the next change is a new undo step.
    pub(crate) fn end_text_colour(&mut self) {
        self.text_colour_step = None;
        if let Some(s) = &mut self.text_session
            && s.last_op == LastOp::Look
        {
            s.last_op = LastOp::None;
        }
    }
}

/// Whether no control of the Text window is being used: no button held, no text field being
/// typed in, no popup (colour picker, font list) open. A change made after this is a new undo
/// step of the editing. (A button that was clicked keeps the keyboard focus in egui, so "any
/// focus" would never end the step after a checkbox.)
fn look_idle(ctx: &egui::Context) -> bool {
    !ctx.input(|i| i.pointer.any_down())
        && !ctx.text_edit_focused()
        && !egui::Popup::is_any_open(ctx)
        && !crate::editmenu::is_open(ctx)
}

/// Where the style controls read the look: the start of the selection, else the first letter
/// (what the text shows; the layer's own setting can be hidden by the letters' own colours).
pub(crate) fn look_at(resolved: &TextData, selection: Option<usize>) -> Option<usize> {
    selection.or_else(|| (!resolved.text.is_empty()).then_some(0))
}

/// Gives ALL of the text the colour `c`: the layer's colour, no letter keeps an own colour that
/// would hide it (given earlier to selected letters), and where a paragraph or character style
/// colours letters, the letters get `c` as their own colour so it wins.
pub(crate) fn colour_everywhere(data: &mut TextData, c: [u8; 4], sheet: &nvp_core::StyleSheet) {
    data.color = c;
    for s in &mut data.spans {
        s.style.color = None;
    }
    data.sanitize();
    let shown = data.resolved(sheet);
    if shown
        .spans
        .iter()
        .any(|s| s.style.color.is_some_and(|x| x != c))
    {
        let all = 0..data.text.len();
        data.apply_style(
            all,
            &nvp_core::SpanStyle {
                color: Some(c),
                ..Default::default()
            },
        );
    }
}

/// The text colour in the Text tool's options bar (with or without a text being edited).
pub(crate) fn options_colour(ui: &mut egui::Ui, app: &mut Ui) {
    let Some(mut c) = app.text_colour_now() else {
        app.end_text_colour();
        return;
    };
    ui.label("Colour");
    let picked = crate::colorui::colour_row(ui, "Text colour", &mut c);
    if picked.changed {
        app.set_text_colour(c);
    }
    let picking = app.eyedropper.text_pick;
    if text_pick_button(ui, picking) {
        if picking {
            app.cancel_text_pick();
        } else {
            app.start_text_pick();
        }
    }
    if picked.finished || (!picked.changed && crate::colorui::colour_idle(ui.ctx())) {
        app.end_text_colour();
    }
}

/// The look the style controls show and change: of the selected text, or of the whole layer.
#[derive(Clone, PartialEq)]
pub(crate) struct Look {
    family: String,
    size: f32,
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    color: [u8; 4],
    features: Vec<nvp_core::Feature>,
}

impl Look {
    /// The look as the values a style sets.
    pub(crate) fn to_span(&self) -> nvp_core::SpanStyle {
        nvp_core::SpanStyle {
            bold: Some(self.bold),
            italic: Some(self.italic),
            underline: self.underline.then_some(true),
            strike: self.strike.then_some(true),
            color: Some(self.color),
            size: Some(self.size),
            family: Some(self.family.clone()),
            features: (!self.features.is_empty()).then(|| self.features.clone()),
            style: None,
        }
    }

    /// The look at byte `at`, or the layer's own with `None`.
    pub(crate) fn of(data: &TextData, at: Option<usize>) -> Self {
        match at {
            None => Self {
                family: data.family.clone(),
                size: data.size,
                bold: data.bold,
                italic: data.italic,
                underline: false,
                strike: false,
                color: data.color,
                features: data.features.clone(),
            },
            Some(i) => {
                let s = data.style_at(i);
                Self {
                    family: s.family.unwrap_or_else(|| data.family.clone()),
                    size: s.size.unwrap_or(data.size),
                    bold: s.bold.unwrap_or(data.bold),
                    italic: s.italic.unwrap_or(data.italic),
                    underline: s.underline.unwrap_or(false),
                    strike: s.strike.unwrap_or(false),
                    color: s.color.unwrap_or(data.color),
                    features: s.features.unwrap_or_else(|| data.features.clone()),
                }
            }
        }
    }

    /// Puts what differs from `was` into `data`: onto `range`, or onto the whole layer.
    fn apply(
        &self,
        was: &Look,
        data: &mut TextData,
        range: Option<std::ops::Range<usize>>,
        sheet: &nvp_core::StyleSheet,
    ) {
        let change = nvp_core::SpanStyle {
            style: None,
            family: (self.family != was.family).then(|| self.family.clone()),
            size: (self.size != was.size).then_some(self.size),
            bold: (self.bold != was.bold).then_some(self.bold),
            italic: (self.italic != was.italic).then_some(self.italic),
            underline: (self.underline != was.underline).then_some(self.underline),
            strike: (self.strike != was.strike).then_some(self.strike),
            color: (self.color != was.color).then_some(self.color),
            features: {
                let changed: Vec<nvp_core::Feature> = self
                    .features
                    .iter()
                    .filter(|f| {
                        was.features
                            .iter()
                            .find(|w| w.tag == f.tag)
                            .map(|w| w.value)
                            != Some(f.value)
                    })
                    .copied()
                    .collect();
                (!changed.is_empty()).then_some(changed)
            },
        };
        match range {
            Some(r) => data.apply_style(r, &change),
            None => {
                // All of the text: what the letters set themselves gives way.
                let own = |data: &mut TextData, clear: fn(&mut nvp_core::SpanStyle)| {
                    for s in &mut data.spans {
                        clear(&mut s.style);
                    }
                };
                if let Some(f) = change.family {
                    data.family = f;
                    own(data, |s| s.family = None);
                }
                if let Some(v) = change.size {
                    data.size = v;
                    own(data, |s| s.size = None);
                }
                if let Some(v) = change.bold {
                    data.bold = v;
                    own(data, |s| s.bold = None);
                }
                if let Some(v) = change.italic {
                    data.italic = v;
                    own(data, |s| s.italic = None);
                }
                if let Some(v) = change.color {
                    colour_everywhere(data, v, sheet);
                }
                if let Some(list) = change.features {
                    data.features = nvp_core::merge_features(&data.features, &list);
                }
                // Underline and strike-through have no layer-wide setting: all the text.
                if change.underline.is_some() || change.strike.is_some() {
                    let marks = nvp_core::SpanStyle {
                        underline: change.underline,
                        strike: change.strike,
                        ..Default::default()
                    };
                    data.apply_style(0..data.text.len(), &marks);
                }
                // Parts left with nothing of their own are dropped.
                data.sanitize();
            }
        }
    }
}

/// How the paragraph at the caret (or the first one of the selection) is set, as the window shows
/// it: the paragraph's own settings over the layer's defaults.
#[derive(Clone, PartialEq)]
pub(crate) struct ParaLook {
    align: TextAlign,
    first: f32,
    left: f32,
    right: f32,
    before: f32,
    after: f32,
    line: f32,
    tabs: nvp_core::TabStops,
    cap: Option<nvp_core::DropCap>,
    list: Option<nvp_core::ListFormat>,
    typo: nvp_core::ParaExtra,
}

impl ParaLook {
    /// The settings as the values a paragraph style sets.
    pub(crate) fn to_format(&self) -> nvp_core::ParaFormat {
        nvp_core::ParaFormat {
            align: Some(self.align),
            first_indent: Some(self.first),
            left_indent: Some(self.left),
            right_indent: Some(self.right),
            space_before: Some(self.before),
            space_after: Some(self.after),
            line_spacing: Some(self.line),
            tabs: (!self.tabs.is_empty()).then_some(self.tabs),
            drop_cap: self.cap,
            list: self.list,
            style: None,
            typo: self.typo,
        }
    }

    pub(crate) fn of(data: &TextData, para: usize) -> Self {
        let f = data.para_format(para);
        Self {
            align: f.align.unwrap_or(data.align),
            first: f.first_indent.unwrap_or(0.0),
            left: f.left_indent.unwrap_or(0.0),
            right: f.right_indent.unwrap_or(0.0),
            before: f.space_before.unwrap_or(0.0),
            after: f.space_after.unwrap_or(0.0),
            line: f.line_spacing.unwrap_or(data.line_spacing),
            tabs: f.tabs.unwrap_or_default(),
            cap: f.drop_cap,
            list: f.list,
            typo: f.typo,
        }
    }

    /// Puts what differs from `was` into every paragraph `range` touches.
    fn apply(&self, was: &ParaLook, data: &mut TextData, range: std::ops::Range<usize>) {
        let change = nvp_core::ParaFormat {
            style: None,
            align: (self.align != was.align).then_some(self.align),
            first_indent: (self.first != was.first).then_some(self.first),
            left_indent: (self.left != was.left).then_some(self.left),
            right_indent: (self.right != was.right).then_some(self.right),
            space_before: (self.before != was.before).then_some(self.before),
            space_after: (self.after != was.after).then_some(self.after),
            line_spacing: (self.line != was.line).then_some(self.line),
            tabs: (self.tabs != was.tabs).then_some(self.tabs),
            drop_cap: if self.cap != was.cap {
                // Switching it off is a drop cap of nothing: remove it from the paragraphs.
                self.cap
            } else {
                None
            },
            list: if self.list != was.list {
                self.list
            } else {
                None
            },
            typo: crate::typoui::diff(&was.typo, &self.typo),
        };
        data.apply_para(range.clone(), &change);
        if self.cap.is_none() && was.cap.is_some() {
            data.remove_drop_cap(range.clone());
        }
        if self.list.is_none() && was.list.is_some() {
            data.remove_list(range);
        }
    }
}

/// The paragraph part of the window: alignment, indents, space around and line spacing of the
/// paragraphs the selection touches. True when "Reset paragraph" was pressed.
fn paragraph_panel(ui: &mut egui::Ui, look: &mut ParaLook, lang: nvp_core::Lang) -> bool {
    rows(ui, "para_grid", |ui| {
        fn px(v: &mut f32) -> egui::DragValue<'_> {
            egui::DragValue::new(v)
                .range(0.0..=2000.0)
                .speed(1.0)
                .suffix(" px")
        }
        row_label(ui, "Align");
        segments(
            ui,
            &mut look.align,
            &[
                (TextAlign::Left, "Left"),
                (TextAlign::Center, "Centre"),
                (TextAlign::Right, "Right"),
                (TextAlign::Justify, "Justify"),
            ],
        );
        ui.end_row();
        row_label(ui, "First line indent");
        ui.add_field(
            egui::DragValue::new(&mut look.first)
                .range(-1000.0..=2000.0)
                .speed(1.0)
                .suffix(" px"),
        )
        .named("First line indent")
        .on_hover_text("A negative value hangs the first line out to the left");
        ui.end_row();
        for (label, v) in [
            ("Left indent", &mut look.left),
            ("Right indent", &mut look.right),
            ("Space before", &mut look.before),
            ("Space after", &mut look.after),
        ] {
            row_label(ui, label);
            ui.add_field(px(v)).named(label);
            ui.end_row();
        }
        row_label(ui, "Line spacing");
        ui.add_field(
            egui::DragValue::new(&mut look.line)
                .range(0.5..=4.0)
                .speed(0.01),
        )
        .named("Line spacing");
        ui.end_row();
        row_label(ui, "List");
        list_editor(ui, look);
        ui.end_row();
        row_label(ui, "Drop cap");
        drop_cap_editor(ui, look);
        ui.end_row();
    });
    tab_editor(ui, look);
    egui::CollapsingHeader::new("Typesetting of this paragraph")
        .default_open(false)
        .show(ui, |ui| {
            crate::typoui::para_rows(ui, &mut look.typo, false, lang);
        });
    ui.add_space(crate::theme::SPACE_SM);
    ui.button("Reset paragraph")
        .on_hover_text("Back to the text's own alignment and line spacing, no indents or space")
        .clicked()
}

/// The tab stops of the paragraph: a row per stop (where, which kind, remove) and a button to add.
fn tab_editor(ui: &mut egui::Ui, look: &mut ParaLook) {
    use nvp_core::{TabKind, TabStop, TabStops};
    section(ui, "Tab stops (from the left edge of the text box)");
    let mut stops: Vec<TabStop> = look.tabs.as_slice().to_vec();
    let mut remove = None;
    for (i, s) in stops.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            ui.add_field(
                egui::DragValue::new(&mut s.pos)
                    .range(0.0..=20000.0)
                    .speed(1.0)
                    .suffix(" px"),
            );
            egui::ComboBox::from_id_salt(("tab_kind", i))
                .selected_text(match s.kind {
                    TabKind::Left => "Left",
                    TabKind::Centre => "Centre",
                    TabKind::Right => "Right",
                    TabKind::Decimal => "Decimal",
                })
                .width(80.0)
                .show_ui(ui, |ui| {
                    for (k, n) in [
                        (TabKind::Left, "Left"),
                        (TabKind::Centre, "Centre"),
                        (TabKind::Right, "Right"),
                        (TabKind::Decimal, "Decimal"),
                    ] {
                        ui.selectable_value(&mut s.kind, k, n);
                    }
                });
            if ui
                .button("Remove")
                .on_hover_text("Remove this stop")
                .clicked()
            {
                remove = Some(i);
            }
        });
    }
    if let Some(i) = remove {
        stops.remove(i);
    }
    if stops.len() < nvp_core::MAX_TABS
        && ui
            .button("Add tab stop")
            .on_hover_text("A tab in the text goes to the next stop; without stops, every 2 em")
            .clicked()
    {
        let last = stops.last().map_or(0.0, |s| s.pos);
        stops.push(TabStop {
            pos: last + 100.0,
            kind: TabKind::Left,
        });
    }
    // The list is only rebuilt (sorted) when it really changed, so a drag is not interrupted.
    if stops != look.tabs.as_slice() {
        look.tabs = TabStops::new(&stops);
    }
}

/// Bullets and numbers: the paragraph is an item of a list, at some level.
fn list_editor(ui: &mut egui::Ui, look: &mut ParaLook) {
    ui.horizontal(|ui| {
        let current = look.list.map_or("None", |l| l.kind.label());
        egui::ComboBox::from_id_salt("para_list")
            .selected_text(current)
            .show_ui(ui, |ui| {
                if ui.selectable_label(look.list.is_none(), "None").clicked() {
                    look.list = None;
                }
                for kind in nvp_core::ListKind::ALL {
                    let on = look.list.is_some_and(|l| l.kind == kind);
                    if ui.selectable_label(on, kind.label()).clicked() {
                        let level = look.list.map_or(0, |l| l.level);
                        look.list = Some(nvp_core::ListFormat { kind, level });
                    }
                }
            })
            .response
            .named("List");
        if let Some(l) = &mut look.list {
            ui.label("level");
            let mut lvl = i32::from(l.level);
            ui.add_field(
                egui::DragValue::new(&mut lvl).range(0..=i32::from(nvp_core::MAX_LIST_LEVEL)),
            )
            .named("level");
            l.level = lvl.clamp(0, i32::from(nvp_core::MAX_LIST_LEVEL)) as u8;
        }
    });
}

/// A large first letter sunk into the first lines.
fn drop_cap_editor(ui: &mut egui::Ui, look: &mut ParaLook) {
    ui.horizontal(|ui| {
        let mut on = look.cap.is_some();
        if ui.checkbox(&mut on, "").named("Drop cap").changed() {
            look.cap = on.then_some(nvp_core::DropCap { lines: 3, chars: 1 });
        }
        if let Some(c) = &mut look.cap {
            ui.add_field(
                egui::DragValue::new(&mut c.lines)
                    .range(2..=8)
                    .suffix(" lines"),
            );
            ui.add_field(
                egui::DragValue::new(&mut c.chars)
                    .range(1..=4)
                    .suffix(" letters"),
            );
        }
    });
}

/// The OpenType features offered in the window: tag, name, and whether the font applies it
/// unless told otherwise.
const FEATURES: &[(&str, &str, bool)] = &[
    ("liga", "Standard ligatures", true),
    ("dlig", "Discretionary ligatures", false),
    ("calt", "Contextual alternates", true),
    ("kern", "Kerning", true),
    ("smcp", "Small capitals", false),
    ("c2sc", "Capitals to small capitals", false),
    ("onum", "Old-style figures", false),
    ("lnum", "Lining figures", false),
    ("tnum", "Tabular figures", false),
    ("pnum", "Proportional figures", false),
    ("zero", "Slashed zero", false),
    ("frac", "Fractions", false),
    ("sups", "Superscript", false),
    ("subs", "Subscript", false),
    ("swsh", "Swashes", false),
    ("ss01", "Stylistic set 1", false),
    ("ss02", "Stylistic set 2", false),
    ("ss03", "Stylistic set 3", false),
    ("ss04", "Stylistic set 4", false),
    ("ss05", "Stylistic set 5", false),
];

/// Whether feature `tag` is on in `list` (a tag that is not mentioned has its default).
fn feature_on(list: &[nvp_core::Feature], tag: &str, default_on: bool) -> bool {
    list.iter()
        .find(|f| f.tag_str() == tag)
        .map_or(default_on, |f| f.value > 0)
}

fn set_feature(list: &mut Vec<nvp_core::Feature>, tag: &str, on: bool) {
    if let Some(f) = nvp_core::Feature::new(tag, u16::from(on)) {
        *list = nvp_core::merge_features(list, &[f]);
    }
}

/// The OpenType part of the window: a switch for each common feature (greyed out when the font
/// has none of it) and a box for any other tags (`ss07`, `cv02=3` ...).
fn feature_panel(
    ui: &mut egui::Ui,
    look: &mut Look,
    supported: Option<&[[u8; 4]]>,
    custom: &mut String,
) {
    egui::Grid::new("feature_grid")
        .num_columns(2)
        .spacing([14.0, 4.0])
        .show(ui, |ui| {
            for (i, (tag, name, default_on)) in FEATURES.iter().enumerate() {
                let has = supported.is_none_or(|s| s.iter().any(|t| t == tag.as_bytes()));
                let mut on = feature_on(&look.features, tag, *default_on);
                let r = ui.add_enabled(has, egui::Checkbox::new(&mut on, *name));
                let r = if has {
                    r
                } else {
                    r.on_disabled_hover_text("This font has no such feature")
                };
                if r.changed() {
                    set_feature(&mut look.features, tag, on);
                }
                if i % 2 == 1 {
                    ui.end_row();
                }
            }
        });
    ui.horizontal(|ui| {
        ui.label("Other");
        let r = ui
            .add_field(
                egui::TextEdit::singleline(custom)
                    .desired_width(150.0)
                    .hint_text("ss07 cv02=3"),
            )
            .named("Other OpenType features");
        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            for word in custom.split_whitespace() {
                let (tag, value) = word.split_once('=').unwrap_or((word, "1"));
                if let Ok(v) = value.parse::<u16>()
                    && let Some(f) = nvp_core::Feature::new(tag, v)
                {
                    look.features = nvp_core::merge_features(&look.features, &[f]);
                }
            }
            custom.clear();
        }
        ui.weak("tags, Enter to apply");
    });
}

/// The features the font offers for the text at the selection (or the start), remembered while
/// the text and the caret stay as they are.
fn features_offered(
    session: &mut TextSession,
    fonts: &Fonts,
    selected: Option<&std::ops::Range<usize>>,
    resolved: &TextData,
) -> Option<Vec<[u8; 4]>> {
    let lib = fonts.get()?;
    let at = selected.map_or(0, |r| r.start);
    let key = format!(
        "{}|{}|{}|{}|{}|{:?}",
        resolved.text.len(),
        resolved.family,
        resolved.bold,
        resolved.italic,
        at,
        resolved
            .spans
            .iter()
            .map(|s| (s.start, s.end, &s.style.family, s.style.bold))
            .collect::<Vec<_>>()
    );
    if session
        .features_seen
        .as_ref()
        .is_none_or(|(k, _)| *k != key)
    {
        let mut d = resolved.clone();
        d.sanitize();
        let found = nvp_text::supported_features(lib, &d, at);
        session.features_seen = Some((key, found));
    }
    session.features_seen.as_ref().and_then(|(_, f)| f.clone())
}

/// The width of the Text window's body.
const TEXT_WINDOW_W: f32 = 400.0;
/// The label column of every row of the Text window (and its paragraph part), so the controls
/// of all its groups start at one line.
const TEXT_LABEL_W: f32 = 108.0;
/// Where the Text window first opens: its top below the top of the program (under the bars) and
/// its right edge this far from the program's right edge (left of the panels).
const TEXT_WINDOW_TOP: f32 = 112.0;
const TEXT_WINDOW_RIGHT: f32 = 330.0;
/// The body of the Text window's tabs: its height when there is room, and the least it gets in
/// a low window.
const TEXT_TAB_H: f32 = 250.0;
const TEXT_TAB_MIN: f32 = 110.0;
/// What the Text window holds besides the tab body: title row, hint, the character controls,
/// the tab strip and the footer (measured by `the_text_window_*` tests).
const TEXT_FIXED_PART: f32 = 470.0;

/// The rarer groups of the Text window: one is shown at a time below the character controls.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextTab {
    /// Outline and shadow.
    #[default]
    Effects,
    /// The paragraph at the caret, hyphenation and the baseline grid.
    Paragraph,
    /// Wrap width, frame size, columns, insets, vertical alignment, linked frames.
    Frame,
    /// Page numbers, title, date, footnotes.
    Fields,
    /// OpenType features.
    Features,
}

impl TextTab {
    pub const ALL: [TextTab; 5] = [
        TextTab::Effects,
        TextTab::Paragraph,
        TextTab::Frame,
        TextTab::Fields,
        TextTab::Features,
    ];
    const CHOICES: [(TextTab, &'static str); 5] = [
        (TextTab::Effects, "Effects"),
        (TextTab::Paragraph, "Paragraph"),
        (TextTab::Frame, "Frame"),
        (TextTab::Fields, "Fields"),
        (TextTab::Features, "OpenType"),
    ];
}

/// The height of the tab body for a program window `screen_h` points high.
fn text_tab_height(screen_h: f32) -> f32 {
    (screen_h - TEXT_WINDOW_TOP - TEXT_FIXED_PART).clamp(TEXT_TAB_MIN, TEXT_TAB_H)
}

/// Where the letter spacing track starts and ends (px), and its curve: a power curve puts
/// 0 px at about a third of the track, so small changes are easy and wide spacing for big
/// titles is still on it.
pub(crate) const LETTER_SPACING_TRACK: (f32, f32) = (-20.0, 200.0);
/// The line spacing track: 1.0 sits at about a third, 1.0 to 1.2 in the middle of the left half.
pub(crate) const LINE_SPACING_TRACK: (f32, f32) = (0.7, 3.0);
const SPACING_CURVE: f64 = 2.0;

/// How the spacing sliders map a value to a place on their track.
/// (The same mapping the sliders build; the tests check the scale through it.)
#[cfg(test)]
pub(crate) fn spacing_mapping(track: (f32, f32)) -> crate::slider::Mapping {
    crate::slider::Mapping::new(f64::from(track.0), f64::from(track.1), false, None)
        .with_power(SPACING_CURVE)
}

/// The letter spacing slider of the Text window.
fn letter_spacing_slider(v: &mut f32) -> crate::slider::Slider<'_> {
    crate::slider::Slider::new(v, LETTER_SPACING_TRACK.0..=LETTER_SPACING_TRACK.1)
        .power(SPACING_CURVE)
        .max_decimals(1)
        .suffix(" px")
        .field_width(70.0)
}

/// The line spacing slider of the Text window (the field takes what a text can have).
fn line_spacing_slider(v: &mut f32) -> crate::slider::Slider<'_> {
    crate::slider::Slider::new(v, LINE_SPACING_TRACK.0..=LINE_SPACING_TRACK.1)
        .power(SPACING_CURVE)
        .field_range(0.5..=4.0)
        .fixed_decimals(2)
}

/// Remembered direction of the text shadow, so the dial keeps it while the distance is 0.
fn shadow_angle_id() -> egui::Id {
    egui::Id::new("text_shadow_angle")
}

/// The Effects tab of the Text window: outline and shadow, each with a switch and a colour, and
/// sliders (outline width; shadow direction dial, distance, blur and opacity). True when
/// anything changed. The shadow is stored as an offset; the dial and distance are worked out
/// from it and written back only when they are changed.
fn effect_rows(ui: &mut egui::Ui, data: &mut TextData) -> bool {
    let mut changed = false;
    row_label(ui, "Outline");
    ui.horizontal(|ui| {
        let mut on = data.outline.is_some();
        if ui.checkbox(&mut on, "").named("Outline").changed() {
            data.outline = on.then_some(TextOutline {
                width: (data.size / 12.0).max(2.0).round(),
                color: [255, 255, 255, 255],
            });
            changed = true;
        }
        if let Some(o) = &mut data.outline {
            changed |= pick_colour(ui, &mut o.color);
        }
    });
    ui.end_row();
    if let Some(o) = &mut data.outline {
        row_label(ui, "Width");
        changed |= ui
            .add(
                crate::slider::Slider::new(&mut o.width, 0.5..=50.0)
                    .power(2.0)
                    .field_range(0.5..=200.0)
                    .max_decimals(1)
                    .suffix(" px"),
            )
            .named("Outline width")
            .changed();
        ui.end_row();
    }

    row_label(ui, "Shadow");
    ui.horizontal(|ui| {
        let mut on = data.shadow.is_some();
        if ui.checkbox(&mut on, "").named("Shadow").changed() {
            let d = (data.size / 14.0).max(2.0).round();
            data.shadow = on.then_some(TextShadow {
                dx: d,
                dy: d,
                blur: d,
                color: [0, 0, 0, 170],
            });
            changed = true;
        }
        if let Some(s) = &mut data.shadow {
            changed |= pick_colour(ui, &mut s.color);
        }
    });
    ui.end_row();
    if let Some(s) = &mut data.shadow {
        let keep: f32 = ui.data(|d| d.get_temp(shadow_angle_id())).unwrap_or(45.0);
        let (mut angle, mut dist) = crate::anglewheel::polar(s.dx, s.dy, keep);
        let mut moved = false;
        row_label(ui, "Angle");
        moved |= crate::anglewheel::angle_wheel(ui, &mut angle, "Shadow angle");
        ui.end_row();
        row_label(ui, "Distance");
        moved |= ui
            .add(
                crate::slider::Slider::new(&mut dist, 0.0..=200.0)
                    .power(2.0)
                    .field_range(0.0..=500.0)
                    .max_decimals(1)
                    .suffix(" px"),
            )
            .named("Shadow distance")
            .changed();
        ui.end_row();
        if moved {
            (s.dx, s.dy) = crate::anglewheel::offset(angle, dist);
            ui.data_mut(|d| d.insert_temp(shadow_angle_id(), angle));
            changed = true;
        }
        row_label(ui, "Blur");
        changed |= ui
            .add(
                crate::slider::Slider::new(&mut s.blur, 0.0..=100.0)
                    .power(2.0)
                    .field_range(0.0..=200.0)
                    .max_decimals(1)
                    .suffix(" px"),
            )
            .named("Shadow blur")
            .changed();
        ui.end_row();
        row_label(ui, "Opacity");
        let mut op = f32::from(s.color[3]) / 255.0;
        if ui
            .add(crate::slider::Slider::new(&mut op, 0.0..=1.0).percent())
            .named("Shadow opacity")
            .changed()
        {
            s.color[3] = (op.clamp(0.0, 1.0) * 255.0).round() as u8;
            changed = true;
        }
        ui.end_row();
    }
    changed
}

/// Room above a group of rows and its caption.
fn section(ui: &mut egui::Ui, caption: &str) {
    ui.add_space(crate::theme::SPACE_LG);
    crate::dialogshell::group_caption(ui, caption);
}

/// A group of label + control rows with the window's label column.
fn rows(ui: &mut egui::Ui, id: &str, add: impl FnOnce(&mut egui::Ui)) {
    egui::Grid::new(id)
        .num_columns(2)
        .min_col_width(TEXT_LABEL_W)
        .spacing([crate::theme::SPACE_MD, crate::theme::SPACE_SM])
        .show(ui, add);
}

/// The label at the start of a row (not selectable, so a press on it does nothing odd).
fn row_label(ui: &mut egui::Ui, text: &str) {
    ui.add(egui::Label::new(text).selectable(false));
}

/// A segmented control over `choices`. True when the choice changed.
fn segments<T: Copy + PartialEq>(ui: &mut egui::Ui, value: &mut T, choices: &[(T, &str)]) -> bool {
    let mut changed = false;
    crate::menus::segmented_track(ui, |ui| {
        for &(v, name) in choices {
            let on = *value == v;
            if ui.add(crate::menus::segment(name, on, 0.0)).clicked() && !on {
                *value = v;
                changed = true;
            }
        }
    });
    changed
}

/// The window where the text is typed and styled: a tool window of the dialog shell beside the
/// canvas. It never holds the keyboard: typing, Esc and Ctrl+Enter still go to the text on the
/// canvas (`typing`), and the program's shortcuts stay on.
pub fn editor(ctx: &egui::Context, app: &mut Ui) {
    if app.text_window_hidden {
        return;
    }
    let Some(mut session) = app.text_session.take() else {
        return;
    };
    let mut changed = false;
    let (mut done, mut cancel) = (false, false);
    // Whether another frame follows this one in a chain (and so the frame cannot be auto-size).
    let chain = app.doc.chain_of(session.layer);
    let has_next = chain
        .iter()
        .position(|&i| i == session.layer)
        .is_some_and(|p| p + 1 < chain.len());
    let linked = chain.len() > 1;
    let mut unlink = false;
    let mut field: Option<String> = None;
    // A pick of the text colour from the picture (the dropper button), and a new opacity.
    let picking = app.eyedropper.text_pick;
    let mut start_pick = false;
    let mut opacity: Option<u8> = None;
    let fonts = app.fonts.clone();
    // What the text looks like with its styles spelled out: the controls show that, and what the
    // user changes is put into the text itself.
    let resolved = session.data.resolved(app.doc.styles());
    // The selection and the caret, from one layout of the text.
    let (range, focus) = fonts
        .get()
        .and_then(|lib| {
            let mut d = resolved.clone();
            d.sanitize();
            let lay = nvp_text::text_layout_in(lib, &d, Some(&session.frame))?;
            Some((lay.range(session.sel), lay.focus_index(session.sel)))
        })
        .unwrap_or((0..0, 0));
    // With text selected the style controls change just that text; otherwise all of it.
    let selected = (!range.is_empty()).then(|| range.clone());
    let was = Look::of(
        &resolved,
        look_at(&resolved, selected.as_ref().map(|r| r.start)),
    );
    let mut look = was.clone();
    // The paragraphs the selection (or the caret) touches.
    let para_range = if range.is_empty() {
        focus..focus
    } else {
        range
    };
    // The state before this frame's changes: the undo step of a change made here.
    let before = session.snapshot(focus);
    let para_was = ParaLook::of(&resolved, resolved.paragraph_at(para_range.start));
    let mut para_look = para_was.clone();
    let mut para_reset = false;
    let win_id = egui::Id::new("text_editor");
    let content = ctx.content_rect();
    // First place: at the right, below the bars, beside the text that is typed (not over it).
    let top = content.top() + TEXT_WINDOW_TOP;
    let at = egui::pos2(content.right() - TEXT_WINDOW_RIGHT, top);
    // The body of the tabs has a fixed height, as much as fits below the character controls
    // (less in a low window, so the window never reaches past the bottom).
    let tab_h = text_tab_height(content.height());
    crate::dialogshell::tool_placed(
        ctx,
        win_id,
        egui::Window::new("Text").resizable(false),
        egui::Align2::RIGHT_TOP,
        at,
    )
    .show(ctx, |ui| {
        ui.set_width(TEXT_WINDOW_W);
        // The cross finishes like Done (and like Esc on the canvas).
        if crate::dialogshell::title_row(
            ui,
            "Text",
            Some("Type on the canvas. Esc or Ctrl+Enter finishes."),
            true,
        ) {
            done = true;
        }
        ui.weak(if selected.is_some() {
            "Font, size, style and colour change the SELECTED text"
        } else {
            "Select text to style just a part of it"
        });

        // The character controls are always in view: they never scroll away.
        section(ui, "Character");
        rows(ui, "text_char_rows", |ui| {
            row_label(ui, "Font");
            match fonts.get() {
                None => {
                    ui.weak("Loading fonts...");
                }
                Some(lib) => {
                    changed |= font_picker(
                        ui,
                        lib,
                        &mut look.family,
                        &mut session.font_search,
                        &app.recent_fonts,
                        &mut app.font_previews,
                    );
                }
            }
            ui.end_row();

            row_label(ui, "Size");
            changed |= crate::fontsize::size_control(ui, &mut look.size, "Font size");
            ui.end_row();

            row_label(ui, "Style");
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = crate::theme::SPACE_SM;
                for (on, text, name, tip) in [
                    (&mut look.bold, "B", "Bold", "Bold (Ctrl+B)"),
                    (&mut look.italic, "I", "Italic", "Italic (Ctrl+I)"),
                    (&mut look.underline, "U", "Underline", "Underline (Ctrl+U)"),
                    (&mut look.strike, "S", "Strike-through", "Strike-through"),
                ] {
                    let chip = crate::dialogshell::chip(text, *on).min_size(egui::vec2(
                        crate::theme::CONTROL + 6.0,
                        crate::theme::CONTROL,
                    ));
                    if ui.add(chip).named(name).on_hover_text(tip).clicked() {
                        *on = !*on;
                    }
                }
            });
            ui.end_row();

            row_label(ui, "Colour");
            ui.horizontal(|ui| {
                changed |= text_colour(ui, &mut look.color);
                start_pick |= text_pick_button(ui, picking);
            });
            ui.end_row();

            row_label(ui, "Opacity");
            let mut pct = opacity_percent(look.color[3]);
            if ui
                .add(
                    crate::slider::Slider::new(&mut pct, 0..=100)
                        .suffix(" %")
                        .field_width(70.0),
                )
                .named("Text opacity")
                .on_hover_text(if selected.is_some() {
                    "How see-through the selected letters are"
                } else {
                    "How see-through all of the text is"
                })
                .changed()
            {
                opacity = Some(alpha_of_percent(pct));
            }
            ui.end_row();

            row_label(ui, "Align");
            changed |= segments(
                ui,
                &mut session.data.align,
                &[
                    (TextAlign::Left, "Left"),
                    (TextAlign::Center, "Centre"),
                    (TextAlign::Right, "Right"),
                    (TextAlign::Justify, "Justify"),
                ],
            );
            ui.end_row();

            row_label(ui, "Letter spacing");
            changed |= ui
                .add(letter_spacing_slider(&mut session.data.letter_spacing))
                .named("Letter spacing")
                .changed();
            ui.end_row();

            row_label(ui, "Line spacing");
            changed |= ui
                .add(line_spacing_slider(&mut session.data.line_spacing))
                .named("Line spacing (all)")
                .changed();
            ui.end_row();
        });

        // The rarer settings, one group at a time, in a body of fixed height, so the window
        // keeps its size whichever group is open.
        ui.add_space(crate::theme::SPACE_LG);
        segments(ui, &mut app.text_tab, &TextTab::CHOICES);
        ui.add_space(crate::theme::SPACE_SM);
        let tab = app.text_tab;
        // A body of exactly `tab_h`, however much the open tab holds.
        let body_w = ui.available_width();
        ui.allocate_ui_with_layout(
            egui::vec2(body_w, tab_h),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_min_size(egui::vec2(body_w, tab_h));
                egui::ScrollArea::vertical()
                    .id_salt(("text_window_tab", tab))
                    .max_height(tab_h)
                    .auto_shrink([false, false])
                    .show(ui, |ui| match tab {
                        TextTab::Effects => {
                            rows(ui, "text_fx_rows", |ui| {
                                changed |= effect_rows(ui, &mut session.data);
                            });
                        }
                        TextTab::Paragraph => {
                            ui.weak("For the paragraph at the caret, or those you have selected");
                            para_reset = paragraph_panel(ui, &mut para_look, session.data.lang);
                            section(ui, "Hyphenation and grid");
                            ui.weak("Language and hyphenation options of the whole text");
                            changed |= crate::typoui::text_rows(ui, &mut session.data);
                            ui.separator();
                            changed |=
                                crate::typoui::grid_row(ui, &mut session.frame.baseline_grid);
                        }
                        TextTab::Frame => {
                            rows(ui, "text_frame_rows", |ui| {
                                row_label(ui, "Wrap at");
                                ui.horizontal(|ui| {
                                    let mut wrap = session.data.box_width.is_some();
                                    if ui
                                        .checkbox(&mut wrap, "")
                                        .named("Wrap at a width")
                                        .changed()
                                    {
                                        session.data.box_width = wrap.then_some(600.0);
                                        changed = true;
                                    }
                                    if let Some(w) = &mut session.data.box_width {
                                        changed |= ui
                                            .add_field(
                                                egui::DragValue::new(w)
                                                    .range(10.0..=20000.0)
                                                    .suffix(" px"),
                                            )
                                            .named("Wrap width")
                                            .changed();
                                    }
                                });
                                ui.end_row();

                                row_label(ui, "Size");
                                ui.horizontal(|ui| {
                                    let fr = &mut session.frame;
                                    let mut fixed = !fr.auto_size;
                                    if ui
                                        .add_enabled(
                                            !linked,
                                            egui::Checkbox::new(&mut fixed, "Fixed size"),
                                        )
                                        .changed()
                                    {
                                        fr.auto_size = !fixed;
                                        changed = true;
                                    }
                                    if fixed {
                                        changed |= ui
                                            .add_field(
                                                egui::DragValue::new(&mut fr.width)
                                                    .range(
                                                        nvp_core::MIN_FRAME..=nvp_core::MAX_FRAME,
                                                    )
                                                    .suffix(" w"),
                                            )
                                            .named("Frame width")
                                            .changed();
                                        changed |= ui
                                            .add_field(
                                                egui::DragValue::new(&mut fr.height)
                                                    .range(
                                                        nvp_core::MIN_FRAME..=nvp_core::MAX_FRAME,
                                                    )
                                                    .suffix(" h"),
                                            )
                                            .named("Frame height")
                                            .changed();
                                    }
                                });
                                ui.end_row();

                                row_label(ui, "Columns");
                                ui.horizontal(|ui| {
                                    let fr = &mut session.frame;
                                    ui.add_enabled_ui(!fr.auto_size, |ui| {
                                        let mut n = i32::from(fr.columns);
                                        if ui
                                            .add_field(
                                                egui::DragValue::new(&mut n)
                                                    .range(1..=i32::from(nvp_core::MAX_COLUMNS)),
                                            )
                                            .named("Columns")
                                            .changed()
                                        {
                                            fr.columns =
                                                n.clamp(1, i32::from(nvp_core::MAX_COLUMNS)) as u8;
                                            changed = true;
                                        }
                                        ui.label("gutter");
                                        changed |= ui
                                            .add_field(
                                                egui::DragValue::new(&mut fr.gutter)
                                                    .range(0.0..=500.0),
                                            )
                                            .named("gutter")
                                            .changed();
                                    });
                                });
                                ui.end_row();

                                row_label(ui, "Insets");
                                ui.horizontal(|ui| {
                                    for (i, tip) in
                                        ["left", "top", "right", "bottom"].iter().enumerate()
                                    {
                                        changed |= ui
                                            .add_field(
                                                egui::DragValue::new(&mut session.frame.insets[i])
                                                    .range(0.0..=2000.0),
                                            )
                                            .named(&format!("Inset {tip}"))
                                            .on_hover_text(*tip)
                                            .changed();
                                    }
                                });
                                ui.end_row();

                                row_label(ui, "Vertical");
                                changed |= segments(
                                    ui,
                                    &mut session.frame.v_align,
                                    &[
                                        (nvp_core::VAlign::Top, "Top"),
                                        (nvp_core::VAlign::Centre, "Centre"),
                                        (nvp_core::VAlign::Bottom, "Bottom"),
                                        (nvp_core::VAlign::Justify, "Justify"),
                                    ],
                                );
                                ui.end_row();

                                row_label(ui, "Story");
                                if has_next {
                                    if ui.button("Unlink next frame").clicked() {
                                        unlink = true;
                                    }
                                } else {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(
                                                "Click the square at the frame's corner to link on",
                                            )
                                            .color(crate::theme::tokens().text_dim),
                                        )
                                        .wrap(),
                                    );
                                }
                                ui.end_row();
                            });
                        }
                        TextTab::Fields => {
                            ui.horizontal_wrapped(|ui| {
                                if ui
                            .button("Page number")
                            .on_hover_text(
                                "Inserts {page}: the number of the page the text is on (in a \
                             master, each page shows its own)",
                            )
                            .clicked()
                        {
                            field = Some("{page}".into());
                        }
                                if ui
                                    .button("Page count")
                                    .on_hover_text(
                                        "Inserts {pages}: how many pages the document has",
                                    )
                                    .clicked()
                                {
                                    field = Some("{pages}".into());
                                }
                                for (label, token, tip) in [
                                    (
                                        "Title",
                                        "{title}",
                                        "The document's title (Document > Document Info)",
                                    ),
                                    ("Author", "{author}", "The document's author"),
                                    ("Date", "{date}", "Today's date"),
                                ] {
                                    if ui.button(label).on_hover_text(tip).clicked() {
                                        field = Some(token.into());
                                    }
                                }
                            });
                            rows(ui, "text_field_rows", |ui| {
                                row_label(ui, "Footnote");
                                ui.horizontal(|ui| {
                                    ui.add_field(
                                        egui::TextEdit::singleline(&mut app.note_text)
                                            .desired_width(170.0)
                                            .hint_text("note text"),
                                    )
                                    .named("note text");
                                    if ui
                                .add_enabled(
                                    !app.note_text.trim().is_empty(),
                                    egui::Button::new("Insert"),
                                )
                                .on_hover_text(
                                    "Puts a numbered mark here; the note goes into the footnote \
                                 area of the page (Text > Update Footnotes)",
                                )
                                .clicked()
                            {
                                let note: String = app
                                    .note_text
                                    .chars()
                                    .filter(|c| !matches!(c, '{' | '}') && !c.is_control())
                                    .collect();
                                field = Some(format!("{{fn:{}}}", note.trim()));
                                app.note_text.clear();
                            }
                                });
                                ui.end_row();

                                row_label(ui, "Page of");
                                ui.horizontal(|ui| {
                                    ui.add_field(
                                        egui::TextEdit::singleline(&mut app.field_target)
                                            .desired_width(170.0)
                                            .hint_text("heading or layer"),
                                    )
                                    .named("heading or layer");
                                    if ui
                                        .add_enabled(
                                            !app.field_target.trim().is_empty(),
                                            egui::Button::new("Insert"),
                                        )
                                        .on_hover_text(
                                            "Inserts the number of the page where a paragraph with \
                                 exactly this text (or a layer with this name) is",
                                        )
                                        .clicked()
                                    {
                                        field =
                                            Some(format!("{{page:{}}}", app.field_target.trim()));
                                    }
                                });
                                ui.end_row();
                            });
                        }
                        TextTab::Features => {
                            ui.weak(if selected.is_some() {
                                "For the selected text"
                            } else {
                                "For all of the text"
                            });
                            let supported = features_offered(
                                &mut session,
                                &fonts,
                                selected.as_ref(),
                                &resolved,
                            );
                            feature_panel(
                                ui,
                                &mut look,
                                supported.as_deref(),
                                &mut session.custom_features,
                            );
                        }
                    });
            },
        );
        if let Some(e) = &session.error {
            ui.add_space(crate::theme::SPACE_SM);
            ui.colored_label(crate::theme::tokens().danger, e);
        }
        crate::dialogshell::footer(
            ui,
            |ui| {
                ui.weak("Cancel undoes all changes");
            },
            |ui| {
                done |= ui.add(crate::dialogshell::primary_button("Done")).clicked();
                cancel |= ui
                    .add(crate::dialogshell::secondary_button("Cancel"))
                    .clicked();
            },
        );
    });
    if look != was {
        look.apply(&was, &mut session.data, selected.clone(), app.doc.styles());
        changed = true;
    }
    if let Some(a) = opacity {
        set_letter_alpha(&mut session.data, selected.clone(), a, app.doc.styles());
        changed = true;
    }
    if para_look != para_was {
        para_look.apply(&para_was, &mut session.data, para_range.clone());
        changed = true;
    }
    if para_reset {
        session.data.clear_para(para_range);
        changed = true;
    }
    // One undo step of the editing per drag, colour pick or typed value: the state before it
    // is kept when it starts, and the step ends once the controls are let go.
    if changed {
        if session.last_op != LastOp::Look {
            session.undo.push(before);
            if session.undo.len() > SESSION_UNDO_STEPS {
                session.undo.remove(0);
            }
            session.last_op = LastOp::Look;
        }
        session.redo.clear();
    } else if session.last_op == LastOp::Look && look_idle(ctx) {
        session.last_op = LastOp::None;
    }
    let layer = session.layer;
    app.text_session = Some(session);
    if changed {
        app.update_text_live();
    }
    if unlink {
        app.unlink_next_frame(layer);
        return;
    }
    if let Some(f) = field {
        app.text_edit(EditOp::Insert(f));
    }
    if start_pick {
        if picking {
            app.cancel_text_pick();
        } else {
            app.start_text_pick();
        }
    }
    if cancel {
        app.finish_text(false);
    } else if done {
        app.finish_text(true);
    }
}

/// Small pictures of font names drawn in their own fonts, for the font list. Made a few at a time
/// as rows come into view (`None`: the font cannot show its own name, the plain label is used).
#[derive(Default)]
pub struct FontPreviews {
    pictures: std::collections::HashMap<String, Option<egui::TextureHandle>>,
}

/// How many previews are drawn per frame.
pub(crate) const PREVIEWS_PER_FRAME: u32 = 3;
const ROW_HEIGHT: f32 = 26.0;

impl FontPreviews {
    /// Draws the picture of `name` into `rect`, or makes it if there is budget left.
    fn picture(
        &mut self,
        ctx: &egui::Context,
        lib: &FontLibrary,
        name: &str,
        budget: &mut u32,
    ) -> Option<egui::TextureHandle> {
        if let Some(found) = self.pictures.get(name) {
            return found.clone();
        }
        if *budget == 0 {
            ctx.request_repaint();
            return None;
        }
        *budget -= 1;
        let ppp = ctx.pixels_per_point();
        let data = TextData {
            text: name.to_string(),
            family: name.to_string(),
            size: 17.0 * ppp,
            color: [232, 232, 238, 255],
            ..TextData::default()
        };
        let made = nvp_text::render(lib, &data).ok().and_then(|r| {
            // A font without the letters of its own name draws nothing useful.
            let inked = r.rgba.chunks(4).filter(|p| p[3] > 128).count();
            if inked < 12 {
                return None;
            }
            let image = egui::ColorImage::from_rgba_unmultiplied(
                [r.width as usize, r.height as usize],
                &r.rgba,
            );
            Some(ctx.load_texture(
                format!("font_preview:{name}"),
                image,
                egui::TextureOptions::LINEAR,
            ))
        });
        self.pictures.insert(name.to_string(), made.clone());
        made
    }
}

/// One row of the font list: the name in its own font. True when it was clicked.
pub(crate) fn font_row(
    ui: &mut egui::Ui,
    lib: &FontLibrary,
    previews: &mut FontPreviews,
    name: &str,
    selected: bool,
    budget: &mut u32,
) -> bool {
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), ROW_HEIGHT),
        egui::Sense::click(),
    );
    if !ui.is_rect_visible(rect) {
        return response.clicked();
    }
    let painter = ui.painter().with_clip_rect(rect);
    if selected {
        painter.rect_filled(rect, 3.0, crate::theme::selection());
    } else if response.hovered() {
        painter.rect_filled(rect, 3.0, ui.visuals().widgets.hovered.bg_fill);
    }
    let ink = if selected {
        crate::theme::text_on(crate::theme::selection())
    } else {
        ui.visuals().text_color()
    };
    let ctx = ui.ctx().clone();
    match previews.picture(&ctx, lib, name, budget) {
        Some(tex) => {
            let ppp = ctx.pixels_per_point();
            let mut size = tex.size_vec2() / ppp;
            let room = ROW_HEIGHT - 4.0;
            if size.y > room {
                size *= room / size.y;
            }
            let at = egui::Rect::from_min_size(
                egui::pos2(rect.left() + 6.0, rect.center().y - size.y / 2.0),
                size,
            );
            painter.image(
                tex.id(),
                at,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                if selected { Color32::WHITE } else { ink },
            );
        }
        None => {
            painter.text(
                egui::pos2(rect.left() + 6.0, rect.center().y),
                egui::Align2::LEFT_CENTER,
                name,
                egui::FontId::proportional(14.0),
                ink,
            );
        }
    }
    let enabled = response.enabled();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, name));
    response.on_hover_text(name).clicked()
}

/// Whether `name` is a generic family name (`sans-serif` ...), not a font.
fn is_generic(name: &str) -> bool {
    GENERIC.iter().any(|g| g.eq_ignore_ascii_case(name.trim()))
}

/// Generic family names: not offered in the font list (they are no font of their own).
const GENERIC: [&str; 3] = ["sans-serif", "serif", "monospace"];
/// How many rows of the "Most used" part show at once (it scrolls past that).
pub(crate) const MOST_USED_ROWS: usize = 5;
/// The rows of "All fonts" shown at once: as many as a program window `screen_h` points high
/// leaves below the search box and `most_used` rows, from 10 to 15 (fewer only when even 10 do
/// not fit).
pub(crate) fn all_fonts_rows(screen_h: f32, most_used: usize) -> usize {
    let row = ROW_HEIGHT + 4.0;
    let used = most_used.min(MOST_USED_ROWS) as f32 * row;
    // Search box, two captions, a separator and the popup's margins.
    let fixed = 36.0 + 2.0 * 22.0 + 16.0 + 24.0;
    let room = (screen_h - 260.0).max(0.0) - fixed - used;
    let fit = (room / row).floor().max(4.0) as usize;
    fit.min(15)
}

/// A drop-down with a search box and two lists, each name drawn in its own font: "Most used"
/// (the fonts used most, most used first) and "All fonts" (everything installed, or what
/// matches the search). Returns whether the choice changed.
pub(crate) fn font_picker(
    ui: &mut egui::Ui,
    lib: &FontLibrary,
    family: &mut String,
    search: &mut String,
    recent: &[String],
    previews: &mut FontPreviews,
) -> bool {
    let mut changed = false;
    let row = ROW_HEIGHT + ui.spacing().item_spacing.y;
    let top: Vec<&String> = recent
        .iter()
        .filter(|r| lib.has_family(r) && !is_generic(r))
        .take(RECENT_FONTS)
        .collect();
    let all_rows = all_fonts_rows(ui.ctx().content_rect().height(), top.len());
    let list_height = row * all_rows as f32;
    let used_height = row * top.len().min(MOST_USED_ROWS) as f32;
    let combo = egui::ComboBox::from_id_salt("text_font")
        .selected_text(family.clone())
        // As wide as the room for it (a window's row), at most 300.
        .width(ui.available_width().clamp(160.0, 300.0))
        .height(list_height + used_height + 140.0)
        // Clicking the search box must not close the list; choosing a font does.
        .close_behavior(crate::editmenu::popup_close(
            ui.ctx(),
            egui::PopupCloseBehavior::CloseOnClickOutside,
        ))
        .show_ui(ui, |ui| {
            let edit = ui
                .add_field(egui::TextEdit::singleline(search).hint_text("Search fonts"))
                .named("Search fonts");
            // The box gets the keyboard when the list opens (the canvas would otherwise keep it
            // and the letters would be typed into the text).
            // Not in the list's first, invisible sizing pass: a focus asked for there is lost,
            // because the box is not really shown in that pass.
            if !ui.is_sizing_pass() {
                let seen = egui::Id::new("font_search_seen");
                let now = ui.ctx().cumulative_pass_nr();
                let last: u64 = ui.data(|d| d.get_temp(seen)).unwrap_or(0);
                if now > last + 2 {
                    edit.request_focus();
                }
                ui.data_mut(|d| d.insert_temp(seen, now));
            }
            let (enter, escape) = ui.input(|i| {
                (
                    i.key_pressed(egui::Key::Enter),
                    i.key_pressed(egui::Key::Escape),
                )
            });
            let needle = search.trim().to_lowercase();
            let mut budget = PREVIEWS_PER_FRAME;
            let mut choose = |ui: &mut egui::Ui, name: &str| {
                if font_row(ui, lib, previews, name, name == family, &mut budget) {
                    *family = name.to_string();
                    changed = true;
                    ui.close();
                }
            };
            if needle.is_empty() && !top.is_empty() {
                // The fonts used most, most used first, in a short list of their own.
                ui.weak("Most used");
                egui::ScrollArea::vertical()
                    .id_salt("font_list_most_used")
                    .max_height(used_height)
                    .show(ui, |ui| {
                        for r in &top {
                            choose(ui, r);
                        }
                    });
                ui.separator();
            }
            let matching: Vec<&String> = lib
                .families()
                .iter()
                .filter(|f| !is_generic(f))
                .filter(|f| needle.is_empty() || f.to_lowercase().contains(&needle))
                .collect();
            ui.weak("All fonts");
            egui::ScrollArea::vertical()
                .id_salt("font_list_all")
                .min_scrolled_height(list_height)
                .max_height(list_height)
                .show_rows(
                    ui,
                    ROW_HEIGHT + ui.spacing().item_spacing.y,
                    matching.len(),
                    |ui, rows| {
                        for name in &matching[rows] {
                            choose(ui, name);
                        }
                    },
                );
            if matching.is_empty() {
                ui.weak("No font matches");
            } else if enter && edit.lost_focus() && !needle.is_empty() {
                // Enter takes the first match.
                *family = matching[0].to_string();
                changed = true;
                ui.close();
            }
            if escape {
                ui.close();
            }
        });
    #[cfg(test)]
    ui.data_mut(|d| d.insert_temp(egui::Id::new("test_font_combo"), combo.response.rect));
    let _ = &combo;
    changed
}

/// Canvas positions of the eight handles of the open fixed frame (corners and edge middles,
/// clockwise from the top left), in layer pixels.
fn frame_handles(pad: f32, w: f32, h: f32) -> [(f32, f32); 8] {
    let (x0, y0, x1, y1) = (pad, pad, pad + w, pad + h);
    let (mx, my) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    [
        (x0, y0),
        (mx, y0),
        (x1, y0),
        (x1, my),
        (x1, y1),
        (mx, y1),
        (x0, y1),
        (x0, my),
    ]
}

/// Where the out-port of a fixed frame sits (layer pixels): just outside its bottom-right corner.
fn port_point(pad: f32, w: f32, h: f32) -> (f32, f32) {
    (pad + w + 10.0, pad + h + 10.0)
}

/// The Text Frame tool: drag on empty canvas to make a fixed frame and type into it; with a
/// fixed frame open, its handles resize it; otherwise it works like the Text tool.
pub fn frame_input(response: &egui::Response, ui: &egui::Ui, app: &mut Ui, xf: Xf) {
    let Some(pos) = ui.input(|i| i.pointer.interact_pos()) else {
        return;
    };
    let p = xf.to_doc(pos);
    // Whether the pointer is on the out-port of the open frame (the one that can be linked on).
    let on_port = app.text_session.as_ref().is_some_and(|s| {
        let Some((ids, _, which)) = app.session_chain() else {
            return false;
        };
        if s.frame.auto_size || which + 1 != ids.len() {
            return false;
        }
        let pad = nvp_text::padding(&s.data) as f32;
        let (x, y) = app.doc.effective_transform(s.layer).apply(port_point(
            pad,
            s.frame.width,
            s.frame.height,
        ));
        xf.to_screen(x, y).distance(pos) <= 10.0
    });
    if on_port && response.clicked_by(egui::PointerButton::Primary) {
        if let Some(layer) = app.text_session.as_ref().map(|s| s.layer) {
            app.link_pending = if app.link_pending == Some(layer) {
                None
            } else {
                app.message = Some(
                    "Click an empty frame to link it, or drag out a new frame (Esc cancels)".into(),
                );
                Some(layer)
            };
        }
        return;
    }
    // After the out-port was clicked: a click on a frame links it, a click elsewhere cancels.
    if let Some(src) = app.link_pending
        && app.frame_drag.is_none()
        && !on_port
    {
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            app.link_pending = None;
        } else if response.clicked_by(egui::PointerButton::Primary) {
            app.link_pending = None;
            match app.text_layer_at(p) {
                Some(target) if target != src => app.link_frames(src, target),
                _ => {}
            }
            return;
        }
    }
    // The out-port and the handles of the open fixed frame.
    if let Some(s) = &app.text_session
        && !s.frame.auto_size
    {
        let pad = nvp_text::padding(&s.data) as f32;
        let eff = app.doc.effective_transform(s.layer);
        let pressed = response.hovered() && ui.input(|i| i.pointer.primary_pressed());
        let s = app.text_session.as_ref().expect("session");
        if pressed {
            let hit = frame_handles(pad, s.frame.width, s.frame.height)
                .iter()
                .position(|&c| {
                    let (x, y) = eff.apply(c);
                    xf.to_screen(x, y).distance(pos) <= 7.0
                });
            app.frame_handle = hit;
        }
        if let Some(h) = app.frame_handle {
            if ui.input(|i| i.pointer.primary_down()) {
                if let Some(inv) = eff.inverse() {
                    let (lx, ly) = inv.apply(p);
                    resize_frame(app, h, (lx, ly));
                }
            } else {
                app.frame_handle = None;
            }
            return;
        }
    }
    // Dragging out a new frame.
    if app.frame_drag.is_none()
        && response.drag_started_by(egui::PointerButton::Primary)
        && app.text_session.as_ref().is_none_or(|s| {
            !app.doc
                .canvas_bounds(s.layer)
                .is_some_and(|b| p.0 >= b.x0 && p.0 <= b.x1 && p.1 >= b.y0 && p.1 <= b.y1)
        })
        && app.text_layer_at(p).is_none()
    {
        // Where the button went down (the pointer may already have moved when egui reports the drag).
        let start = ui
            .input(|i| i.pointer.press_origin())
            .map_or(p, |o| xf.to_doc(o));
        app.frame_drag = Some((start, p));
    }
    if let Some((a, _)) = app.frame_drag {
        app.frame_drag = Some((a, p));
        if ui.input(|i| i.pointer.primary_released()) {
            app.frame_drag = None;
            let (w, h) = ((p.0 - a.0).abs(), (p.1 - a.1).abs());
            if w >= nvp_core::MIN_FRAME && h >= nvp_core::MIN_FRAME {
                if app.fonts.get().is_none() {
                    app.message = Some("The fonts are still loading, try again in a moment".into());
                    return;
                }
                let corner = (a.0.min(p.0), a.1.min(p.1));
                if let Some(src) = app.link_pending.take() {
                    app.link_new_frame(src, corner, (w, h));
                } else {
                    // A little room between the frame's edge and the letters.
                    let mut frame = nvp_core::FrameData::fixed(w, h);
                    frame.insets = [NEW_FRAME_INSET; 4];
                    app.begin_text_in(None, corner, frame);
                    app.text_window_hidden = true;
                }
            }
        }
        return;
    }
    canvas_input(response, ui, app, xf);
}

/// Moves handle `h` of the open frame to layer point `at`; the edges on the other side stay.
fn resize_frame(app: &mut Ui, h: usize, at: (f32, f32)) {
    let Some(s) = &mut app.text_session else {
        return;
    };
    let pad = nvp_text::padding(&s.data) as f32;
    let (mut x0, mut y0) = (pad, pad);
    let (mut x1, mut y1) = (pad + s.frame.width, pad + s.frame.height);
    let (left, right) = (matches!(h, 0 | 6 | 7), matches!(h, 2..=4));
    let (top, bottom) = (matches!(h, 0..=2), matches!(h, 4..=6));
    if left {
        x0 = at.0.min(x1 - nvp_core::MIN_FRAME);
    }
    if right {
        x1 = at.0.max(x0 + nvp_core::MIN_FRAME);
    }
    if top {
        y0 = at.1.min(y1 - nvp_core::MIN_FRAME);
    }
    if bottom {
        y1 = at.1.max(y0 + nvp_core::MIN_FRAME);
    }
    let (dx, dy) = (x0 - pad, y0 - pad);
    s.frame.width = (x1 - x0).clamp(nvp_core::MIN_FRAME, nvp_core::MAX_FRAME);
    s.frame.height = (y1 - y0).clamp(nvp_core::MIN_FRAME, nvp_core::MAX_FRAME);
    let id = s.layer;
    app.update_text(false);
    if (dx != 0.0 || dy != 0.0)
        && let Some(l) = app.doc.layer_mut(id)
    {
        l.transform = Transform::translate(dx, dy).then(l.transform);
    }
}

/// The handles and the red + that says text does not fit, around the open fixed frame.
fn draw_frame_extras(painter: &egui::Painter, app: &Ui, xf: Xf) {
    let Some(s) = &app.text_session else { return };
    if s.frame.auto_size {
        return;
    }
    let pad = nvp_text::padding(&s.data) as f32;
    let eff = app.doc.effective_transform(s.layer);
    let blue = Color32::from_rgb(0x4C, 0x9A, 0xFF);
    let at = |c: (f32, f32)| {
        let (x, y) = eff.apply(c);
        xf.to_screen(x, y)
    };
    for c in frame_handles(pad, s.frame.width, s.frame.height) {
        let r = egui::Rect::from_center_size(at(c), egui::vec2(8.0, 8.0));
        painter.rect_filled(r, 1.0, Color32::WHITE);
        painter.rect_stroke(
            r,
            1.0,
            egui::Stroke::new(1.0, blue),
            egui::StrokeKind::Inside,
        );
    }
    let Some((ids, _, which)) = app.session_chain() else {
        return;
    };
    // The other frames of the chain.
    for (k, &other) in ids.iter().enumerate() {
        if k == which {
            continue;
        }
        let (Some(img), Some(l)) = (app.doc.pixels(other), app.doc.layer(other)) else {
            continue;
        };
        let opad = pad;
        let m = app.doc.effective_transform(other);
        let _ = l;
        let (w, h) = (img.width() as f32, img.height() as f32);
        let pts = [
            (opad, opad),
            (w - opad, opad),
            (w - opad, h - opad),
            (opad, h - opad),
        ]
        .map(|c| {
            let (x, y) = m.apply(c);
            xf.to_screen(x, y)
        });
        painter.add(egui::Shape::closed_line(
            pts.to_vec(),
            egui::Stroke::new(1.0, Color32::from_rgba_unmultiplied(0x4C, 0x9A, 0xFF, 140)),
        ));
    }
    // The out-port: the end of the story (red + while text does not fit), or a dot when the
    // story goes on in another frame.
    let c = at(port_point(pad, s.frame.width, s.frame.height));
    if which + 1 < ids.len() {
        painter.circle_filled(c, 4.0, blue);
    } else {
        let overflow = app.edit_layout().is_some_and(|l| l.overflow());
        let r = egui::Rect::from_center_size(c, egui::vec2(14.0, 14.0));
        let armed = app.link_pending == Some(s.layer);
        let fill = if overflow {
            Color32::from_rgb(0xD9, 0x30, 0x30)
        } else if armed {
            blue
        } else {
            Color32::WHITE
        };
        painter.rect_filled(r, 2.0, fill);
        painter.rect_stroke(
            r,
            2.0,
            egui::Stroke::new(1.0, if overflow { Color32::WHITE } else { blue }),
            egui::StrokeKind::Inside,
        );
        if overflow {
            painter.text(
                c,
                egui::Align2::CENTER_CENTER,
                "+",
                egui::FontId::proportional(12.0),
                Color32::WHITE,
            );
        }
    }
}

/// The preview of a frame being dragged out.
pub fn draw_frame_drag(painter: &egui::Painter, app: &Ui, xf: Xf) {
    let Some((a, b)) = app.frame_drag else { return };
    let pts = [(a.0, a.1), (b.0, a.1), (b.0, b.1), (a.0, b.1)].map(|(x, y)| xf.to_screen(x, y));
    painter.add(egui::Shape::closed_line(
        pts.to_vec(),
        egui::Stroke::new(1.0, Color32::from_rgb(0x4C, 0x9A, 0xFF)),
    ));
}
