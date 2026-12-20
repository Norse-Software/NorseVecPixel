//! Artboards in the interface: the Artboard tool, the Artboards panel, and drawing the pages.
//!
//! Artboards are rectangles on the one shared canvas (see `nvp_core::artboards`). Adding one to
//! the right of the others grows the canvas to hold it; moving an artboard takes the layers that
//! lie inside it along; resizing only changes the frame. Every change is one undo step.

use crate::theme::FieldExt as _;
use egui::{Align2, Color32, FontId, Stroke};
use nvp_core::artboards::canvas_needed;
use nvp_core::{Artboard, GrowCanvas, LayerId, LayerKind, Rect, SetArtboards};

use crate::app::Ui;
use crate::canvas::Xf;
use crate::snap::{TOLERANCE_PX, Targets};
use crate::theme::Named;

/// Space left between a new artboard and the one before it.
pub const GAP: i32 = 100;
/// Sizes offered when adding an artboard.
pub const PRESETS: [(&str, u32, u32); 8] = [
    ("Square 1080 x 1080", 1080, 1080),
    ("Full HD 1920 x 1080", 1920, 1080),
    ("A4 portrait 2480 x 3508", 2480, 3508),
    ("A4 landscape 3508 x 2480", 3508, 2480),
    ("US Letter 2550 x 3300", 2550, 3300),
    ("Phone 1170 x 2532", 1170, 2532),
    ("Banner 1500 x 500", 1500, 500),
    ("Icon 512 x 512", 512, 512),
];
const REACH: f32 = 8.0;
const MIN_DRAG: f32 = 4.0;
const ACCENT: Color32 = Color32::from_rgb(0x4C, 0x9A, 0xFF);

/// A rectangle as (x, y, width, height) in whole canvas pixels.
pub type Frame = (i32, i32, u32, u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragKind {
    Create,
    Move,
    /// `hx`/`hy`: -1 = the left/top edge moves, 1 = the right/bottom edge, 0 = this axis stays.
    Resize {
        hx: i8,
        hy: i8,
    },
}

/// An artboard being drawn, moved or resized: the frame is only shown until the mouse is let go.
#[derive(Clone, Debug)]
pub struct ArtboardDrag {
    pub kind: DragKind,
    pub index: Option<usize>,
    pub start: Frame,
    pub grab: (f32, f32),
    pub now: Frame,
    targets: Targets,
}

fn frame_of(a: &Artboard) -> Frame {
    (a.x, a.y, a.width, a.height)
}

fn rect_of(f: Frame) -> Rect {
    Rect {
        x0: f.0 as f32,
        y0: f.1 as f32,
        x1: f.0 as f32 + f.2 as f32,
        y1: f.1 as f32 + f.3 as f32,
    }
}

/// A frame from two corners (any order), at least 1 x 1, not left of or above the canvas.
fn frame_between(a: (f32, f32), b: (f32, f32)) -> Frame {
    let (x0, y0) = (a.0.min(b.0).round().max(0.0), a.1.min(b.1).round().max(0.0));
    let (x1, y1) = (a.0.max(b.0).round().max(0.0), a.1.max(b.1).round().max(0.0));
    (
        x0 as i32,
        y0 as i32,
        ((x1 - x0) as u32).max(1),
        ((y1 - y0) as u32).max(1),
    )
}

impl Ui {
    /// The pages as the user sees them: the artboards, or the whole canvas as one page.
    pub fn pages(&self) -> Vec<Artboard> {
        if self.doc.artboards().is_empty() {
            let (w, h) = self.doc.canvas_size();
            vec![Artboard::new("Artboard 1", 0, 0, w, h)]
        } else {
            self.doc.artboards().to_vec()
        }
    }

    pub fn has_artboards(&self) -> bool {
        !self.doc.artboards().is_empty()
    }

    /// The artboard under a canvas point (the later one when they overlap).
    pub fn artboard_at(&self, p: (f32, f32)) -> Option<usize> {
        self.doc.artboards().iter().rposition(|a| a.contains(p))
    }

    /// The artboard a layer belongs to: the one its middle lies in.
    pub fn artboard_of_layer(&self, id: LayerId) -> Option<usize> {
        let b = self.canvas_bounds(id)?;
        self.artboard_at(((b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0))
    }

    /// The layers that move with an artboard: content layers whose middle is inside it, that
    /// are not locked.
    pub fn layers_in_artboard(&self, a: &Artboard) -> Vec<LayerId> {
        self.doc
            .walk()
            .into_iter()
            .filter(|&id| {
                let Some(l) = self.doc.layer(id) else {
                    return false;
                };
                !l.locked
                    && !matches!(
                        l.kind,
                        LayerKind::Group | LayerKind::Adjustment | LayerKind::LiveFilter
                    )
                    && self
                        .canvas_bounds(id)
                        .is_some_and(|b| a.contains(((b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0)))
            })
            .collect()
    }

    /// Stores a new list of artboards as one undo step: the canvas grows to hold them, and the
    /// layers in `moved` are shifted by the given canvas distance.
    pub fn commit_artboards(
        &mut self,
        label: &'static str,
        list: Vec<Artboard>,
        moved: &[(LayerId, (f32, f32))],
    ) {
        let (cw, ch) = self.doc.canvas_size();
        let need = canvas_needed(&list, (cw, ch));
        let mut commands: Vec<Box<dyn nvp_core::Command>> = Vec::new();
        if need != (cw, ch) {
            commands.push(Box::new(GrowCanvas::new(need)));
        }
        commands.push(Box::new(SetArtboards::new(label, list)));
        // Shapes moved into the new part of the canvas must not be cut off at the old edge.
        self.bake_canvas = Some(need);
        for &(id, d) in moved {
            if let Some(c) = self.shift_command(id, d) {
                commands.push(c);
            }
        }
        self.bake_canvas = None;
        self.exec_with_fields(label, commands, &[]);
    }

    fn unique_name(&self, list: &[Artboard]) -> String {
        let mut n = list.len() + 1;
        loop {
            let name = format!("Artboard {n}");
            if !list.iter().any(|a| a.name == name) {
                return name;
            }
            n += 1;
        }
    }

    /// Adds an artboard of this size to the right of the others (the first one added turns the
    /// whole canvas into "Artboard 1" first).
    pub fn add_artboard(&mut self, w: u32, h: u32) {
        let mut list = self.pages();
        let (right, top) = list.iter().fold((0i64, i32::MAX), |(r, t), a| {
            (r.max(a.far_corner().0), t.min(a.y))
        });
        let x = (right + i64::from(GAP)).min(i64::from(nvp_core::artboards::MAX_SIDE)) as i32;
        let name = self.unique_name(&list);
        let mut page = Artboard::new(name, x, top.max(0), w, h);
        // A new page starts with the margins and bleed of the last one.
        if let Some(last) = list.last() {
            page.margins = last.margins;
            page.bleed = last.bleed;
        }
        list.push(page);
        self.finish_add(list);
    }

    /// Adds an artboard at an exact place (drawn with the tool).
    pub fn add_artboard_at(&mut self, frame: Frame) {
        let mut list = self.pages();
        let name = self.unique_name(&list);
        list.push(Artboard::new(name, frame.0, frame.1, frame.2, frame.3));
        self.finish_add(list);
    }

    fn finish_add(&mut self, list: Vec<Artboard>) {
        let index = list.len() - 1;
        let before = self.doc.artboards().len();
        self.commit_artboards("Add artboard", list, &[]);
        if self.doc.artboards().len() > before.min(index) {
            self.artboard_sel = Some(index);
        }
    }

    pub fn delete_artboard(&mut self, index: usize) {
        let mut list = self.doc.artboards().to_vec();
        if index >= list.len() {
            return;
        }
        list.remove(index);
        self.artboard_sel = None;
        self.commit_artboards("Delete artboard", list, &[]);
    }

    /// Sets a page's margins (left, top, right, bottom) and bleed, as one undo step.
    pub fn set_page_setup(&mut self, index: usize, margins: [u32; 4], bleed: u32) {
        let mut list = self.doc.artboards().to_vec();
        if let Some(a) = list.get_mut(index)
            && (a.margins != margins || a.bleed != bleed)
        {
            a.margins = margins;
            a.bleed = bleed;
            self.commit_artboards("Page margins", list, &[]);
        }
    }

    /// Starts new numbering at a page (`Some`), or makes it count on from the page before.
    pub fn set_page_section(&mut self, index: usize, section: Option<nvp_core::PageSection>) {
        let mut list = self.doc.artboards().to_vec();
        if let Some(a) = list.get_mut(index)
            && a.section != section
        {
            a.section = section;
            self.commit_artboards("Page numbering", list, &[]);
        }
    }

    /// Turns facing pages on or off, as one undo step.
    pub fn set_facing_pages(&mut self, on: bool) {
        if on != self.doc.facing() {
            self.exec(nvp_core::SetFacing::new(on));
        }
    }

    /// Changes the page's place in the numbering (the pages stay where they are on the canvas).
    pub fn move_page(&mut self, index: usize, by: isize) {
        let mut list = self.doc.artboards().to_vec();
        let to = index as isize + by;
        if index >= list.len() || to < 0 || to as usize >= list.len() {
            return;
        }
        let moved = list.remove(index);
        list.insert(to as usize, moved);
        self.artboard_sel = Some(to as usize);
        self.commit_artboards("Move page", list, &[]);
    }

    pub fn rename_artboard(&mut self, index: usize, name: &str) {
        let mut list = self.doc.artboards().to_vec();
        if let Some(a) = list.get_mut(index)
            && a.name != name
        {
            a.name = name.to_string();
            self.commit_artboards("Rename artboard", list, &[]);
        }
    }

    /// Gives artboard `index` a new frame. With `with_content`, the layers inside it move by the
    /// same distance as its corner.
    pub fn set_artboard_frame(&mut self, index: usize, frame: Frame, with_content: bool) {
        let mut list = self.doc.artboards().to_vec();
        let Some(a) = list.get(index).cloned() else {
            return;
        };
        if frame_of(&a) == frame {
            return;
        }
        let d = ((frame.0 - a.x) as f32, (frame.1 - a.y) as f32);
        let moved: Vec<(LayerId, (f32, f32))> = if with_content && d != (0.0, 0.0) {
            self.layers_in_artboard(&a)
                .into_iter()
                .map(|id| (id, d))
                .collect()
        } else {
            Vec::new()
        };
        list[index] = Artboard {
            x: frame.0,
            y: frame.1,
            width: frame.2,
            height: frame.3,
            ..a
        };
        let label = if with_content && d != (0.0, 0.0) {
            "Move artboard"
        } else {
            "Resize artboard"
        };
        self.commit_artboards(label, list, &moved);
    }

    /// Cuts the canvas down to the artboards (the smallest canvas that holds them all).
    pub fn fit_canvas_to_artboards(&mut self) {
        let list = self.doc.artboards();
        let Some(first) = list.first() else {
            self.message = Some("There are no artboards".into());
            return;
        };
        let (mut x0, mut y0, mut x1, mut y1) = (first.x, first.y, 0i64, 0i64);
        for a in list {
            x0 = x0.min(a.x);
            y0 = y0.min(a.y);
            x1 = x1.max(a.far_corner().0);
            y1 = y1.max(a.far_corner().1);
        }
        self.crop_canvas(crate::crop::CropBox {
            x0,
            y0,
            x1: x1 as i32,
            y1: y1 as i32,
        });
    }

    /// Fits the view to artboard `index`.
    pub fn zoom_to_artboard(&mut self, index: usize) {
        if let Some(a) = self.pages().get(index) {
            let r = a.rect();
            self.view.pending = Some(crate::canvas::ViewCmd::FitRect([r.x0, r.y0, r.x1, r.y1]));
        }
    }
}

fn handle_points(f: Frame) -> [(i8, i8, (f32, f32)); 8] {
    let r = rect_of(f);
    let (mx, my) = ((r.x0 + r.x1) / 2.0, (r.y0 + r.y1) / 2.0);
    [
        (-1, -1, (r.x0, r.y0)),
        (0, -1, (mx, r.y0)),
        (1, -1, (r.x1, r.y0)),
        (1, 0, (r.x1, my)),
        (1, 1, (r.x1, r.y1)),
        (0, 1, (mx, r.y1)),
        (-1, 1, (r.x0, r.y1)),
        (-1, 0, (r.x0, my)),
    ]
}

/// The frame after dragging to canvas point `at`, snapped to `targets`.
fn dragged_frame(d: &ArtboardDrag, at: (f32, f32), tol: f32) -> Frame {
    match d.kind {
        DragKind::Create => {
            let (grab, _) = d.targets.snap_point(d.grab, tol);
            let (end, _) = d.targets.snap_point(at, tol);
            frame_between(grab, end)
        }
        DragKind::Move => {
            let r = rect_of(d.start);
            let (dx, dy) = (at.0 - d.grab.0, at.1 - d.grab.1);
            let moved = Rect {
                x0: r.x0 + dx,
                y0: r.y0 + dy,
                x1: r.x1 + dx,
                y1: r.y1 + dy,
            };
            let ((ox, oy), _) = d.targets.snap_box(moved, tol);
            (
                (d.start.0 as f32 + dx + ox).round().max(0.0) as i32,
                (d.start.1 as f32 + dy + oy).round().max(0.0) as i32,
                d.start.2,
                d.start.3,
            )
        }
        DragKind::Resize { hx, hy } => {
            let r = rect_of(d.start);
            let (mut x0, mut y0, mut x1, mut y1) = (r.x0, r.y0, r.x1, r.y1);
            let (sx, sy) = d.targets.snap_point(at, tol).0;
            match hx {
                -1 => x0 = sx.min(x1 - 1.0),
                1 => x1 = sx.max(x0 + 1.0),
                _ => {}
            }
            match hy {
                -1 => y0 = sy.min(y1 - 1.0),
                1 => y1 = sy.max(y0 + 1.0),
                _ => {}
            }
            frame_between((x0, y0), (x1, y1))
        }
    }
}

/// The Artboard tool: drag on empty canvas to make an artboard, click one to select it, drag it
/// to move it (its layers go along), drag a handle of the selected one to resize it.
pub fn input(response: &egui::Response, ui: &egui::Ui, app: &mut Ui, xf: Xf) {
    use egui::PointerButton::Primary;
    ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
    let boards = app.doc.artboards().to_vec();
    if app.artboard_sel.is_some_and(|i| i >= boards.len()) {
        app.artboard_sel = None;
    }
    let tol = TOLERANCE_PX / xf.zoom.max(1e-3);
    let alt = ui.input(|i| i.modifiers.alt);

    if response.drag_started_by(Primary)
        && let Some(pos) = ui.input(|i| i.pointer.press_origin())
    {
        let p = xf.to_doc(pos);
        let mut start: Option<(DragKind, Option<usize>, Frame)> = None;
        if let Some(i) = app.artboard_sel {
            for (hx, hy, pt) in handle_points(frame_of(&boards[i])) {
                if xf.to_screen(pt.0, pt.1).distance(pos) <= REACH {
                    start = Some((DragKind::Resize { hx, hy }, Some(i), frame_of(&boards[i])));
                    break;
                }
            }
        }
        if start.is_none() {
            start = match app.artboard_at(p) {
                Some(i) => {
                    app.artboard_sel = Some(i);
                    Some((DragKind::Move, Some(i), frame_of(&boards[i])))
                }
                None => Some((
                    DragKind::Create,
                    None,
                    (p.0.max(0.0) as i32, p.1.max(0.0) as i32, 1, 1),
                )),
            };
        }
        if let Some((kind, index, frame)) = start {
            app.snap_skip_artboard = if kind == DragKind::Create {
                None
            } else {
                index
            };
            let targets = if alt {
                Targets::default()
            } else {
                app.build_snap_targets(&[])
            };
            app.snap_skip_artboard = None;
            app.artboard_drag = Some(ArtboardDrag {
                kind,
                index,
                start: frame,
                grab: p,
                now: frame,
                targets,
            });
        }
    } else if response.clicked_by(Primary)
        && let Some(pos) = ui.input(|i| i.pointer.interact_pos())
    {
        app.artboard_sel = app.artboard_at(xf.to_doc(pos));
    }

    if let Some(mut d) = app.artboard_drag.take() {
        if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
            d.now = dragged_frame(&d, xf.to_doc(pos), tol);
        }
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            return;
        }
        if ui.input(|i| i.pointer.primary_down()) {
            app.artboard_drag = Some(d);
            ui.ctx().request_repaint();
            return;
        }
        let big_enough = d.kind != DragKind::Create
            || (d.now.2 as f32 * xf.zoom >= MIN_DRAG && d.now.3 as f32 * xf.zoom >= MIN_DRAG);
        match (d.kind, d.index) {
            (DragKind::Create, _) if big_enough => app.add_artboard_at(d.now),
            (DragKind::Move, Some(i)) => app.set_artboard_frame(i, d.now, true),
            (DragKind::Resize { .. }, Some(i)) => app.set_artboard_frame(i, d.now, false),
            _ => {}
        }
    }
}

/// The pages on the canvas: what lies outside every artboard is dimmed, each artboard gets a
/// frame and its name. The Artboard tool also shows handles and the frame being dragged.
pub fn draw(painter: &egui::Painter, ui: &egui::Ui, app: &Ui, xf: Xf) {
    let boards = app.doc.artboards();
    if boards.is_empty() {
        return;
    }
    let (cw, ch) = (xf.doc_size.0, xf.doc_size.1);
    if boards.len() <= 24 {
        let mut xs = vec![0.0, cw];
        let mut ys = vec![0.0, ch];
        for a in boards {
            let r = a.rect();
            xs.extend([r.x0.clamp(0.0, cw), r.x1.clamp(0.0, cw)]);
            ys.extend([r.y0.clamp(0.0, ch), r.y1.clamp(0.0, ch)]);
        }
        for v in [&mut xs, &mut ys] {
            v.sort_by(f32::total_cmp);
            v.dedup();
        }
        for wx in xs.windows(2) {
            for wy in ys.windows(2) {
                let mid = ((wx[0] + wx[1]) / 2.0, (wy[0] + wy[1]) / 2.0);
                if boards.iter().any(|a| a.contains(mid)) {
                    continue;
                }
                painter.add(egui::Shape::convex_polygon(
                    vec![
                        xf.to_screen(wx[0], wy[0]),
                        xf.to_screen(wx[1], wy[0]),
                        xf.to_screen(wx[1], wy[1]),
                        xf.to_screen(wx[0], wy[1]),
                    ],
                    Color32::from_black_alpha(120),
                    Stroke::NONE,
                ));
            }
        }
    }
    let tool = app.tool == crate::persona::Tool::Artboard;
    for (i, a) in boards.iter().enumerate() {
        let selected = tool && app.artboard_sel == Some(i);
        frame_outline(painter, xf, frame_of(a), selected, false);
        if app.settings.aids.guides {
            draw_page_marks(painter, xf, a, app.doc.is_left_page(i));
        }
        painter.text(
            xf.to_screen(a.x as f32, a.y as f32) + egui::vec2(2.0, -4.0),
            Align2::LEFT_BOTTOM,
            &a.name,
            FontId::proportional(12.0),
            if selected {
                ACCENT
            } else {
                crate::theme::tokens().text_dim
            },
        );
        if selected && app.artboard_drag.is_none() {
            for (_, _, pt) in handle_points(frame_of(a)) {
                let s = xf.to_screen(pt.0, pt.1);
                let r = egui::Rect::from_center_size(s, egui::vec2(9.0, 9.0));
                painter.rect_filled(r, 1.0, Color32::WHITE);
                painter.rect_stroke(r, 1.0, Stroke::new(1.0, ACCENT), egui::StrokeKind::Middle);
            }
        }
    }
    if let Some(d) = &app.artboard_drag {
        frame_outline(painter, xf, d.now, true, true);
        if let Some(p) = ui.input(|i| i.pointer.hover_pos()) {
            painter.text(
                p + egui::vec2(14.0, 14.0),
                Align2::LEFT_TOP,
                format!("{} x {}  at {}, {}", d.now.2, d.now.3, d.now.0, d.now.1),
                FontId::monospace(11.0),
                Color32::WHITE,
            );
        }
    }
}

/// A page's margins (magenta, inside) and bleed (red, outside), when it has them.
fn draw_page_marks(painter: &egui::Painter, xf: Xf, a: &Artboard, left: bool) {
    let line = |r: Rect, stroke: Stroke| {
        painter.add(egui::Shape::closed_line(
            vec![
                xf.to_screen(r.x0, r.y0),
                xf.to_screen(r.x1, r.y0),
                xf.to_screen(r.x1, r.y1),
                xf.to_screen(r.x0, r.y1),
            ],
            stroke,
        ));
    };
    if a.margins != [0; 4] {
        line(
            a.live_area_for(left),
            Stroke::new(1.0, Color32::from_rgb(0xE0, 0x40, 0xC0)),
        );
    }
    if a.bleed > 0 {
        let r = a.rect();
        let b = a.bleed as f32;
        line(
            Rect {
                x0: r.x0 - b,
                y0: r.y0 - b,
                x1: r.x1 + b,
                y1: r.y1 + b,
            },
            Stroke::new(1.0, Color32::from_rgb(0xE0, 0x40, 0x40)),
        );
    }
}

fn frame_outline(painter: &egui::Painter, xf: Xf, f: Frame, strong: bool, dashed: bool) {
    let r = rect_of(f);
    let pts = [
        xf.to_screen(r.x0, r.y0),
        xf.to_screen(r.x1, r.y0),
        xf.to_screen(r.x1, r.y1),
        xf.to_screen(r.x0, r.y1),
    ];
    let stroke = Stroke::new(
        if strong { 2.0 } else { 1.0 },
        if strong {
            ACCENT
        } else {
            crate::theme::tokens().text_disabled
        },
    );
    if dashed {
        painter.add(egui::Shape::dashed_line(
            &[pts[0], pts[1], pts[2], pts[3], pts[0]],
            stroke,
            6.0,
            4.0,
        ));
    } else {
        painter.add(egui::Shape::closed_line(pts.to_vec(), stroke));
    }
}

/// The part of a full-canvas picture (`canvas_w` x `canvas_h` pixels, row by row) that lies in
/// `frame`, clipped to the canvas. `None` when none of the frame is on the canvas.
pub fn crop_pixels(
    pixels: &[[f32; 4]],
    canvas_w: u32,
    canvas_h: u32,
    frame: Frame,
) -> Option<(u32, u32, Vec<[f32; 4]>)> {
    let x0 = i64::from(frame.0).clamp(0, i64::from(canvas_w)) as u32;
    let y0 = i64::from(frame.1).clamp(0, i64::from(canvas_h)) as u32;
    let x1 = (i64::from(frame.0) + i64::from(frame.2)).clamp(0, i64::from(canvas_w)) as u32;
    let y1 = (i64::from(frame.1) + i64::from(frame.3)).clamp(0, i64::from(canvas_h)) as u32;
    if x1 <= x0 || y1 <= y0 || pixels.len() < canvas_w as usize * canvas_h as usize {
        return None;
    }
    let mut out = Vec::with_capacity((x1 - x0) as usize * (y1 - y0) as usize);
    for y in y0..y1 {
        let row = y as usize * canvas_w as usize;
        out.extend_from_slice(&pixels[row + x0 as usize..row + x1 as usize]);
    }
    Some((x1 - x0, y1 - y0, out))
}

/// A name safe to put in a file name: letters, digits, `-` and `_` are kept, spaces become `_`,
/// everything else is dropped. Never empty.
fn file_part(name: &str) -> String {
    let s: String = name
        .chars()
        .filter_map(|c| match c {
            c if c.is_alphanumeric() || c == '-' || c == '_' => Some(c),
            ' ' => Some('_'),
            _ => None,
        })
        .take(60)
        .collect();
    if s.is_empty() { "artboard".into() } else { s }
}

/// The file for each artboard: the chosen file name with the artboard's name added before the
/// extension (`poster.png` + "Front page" -> `poster_Front_page.png`). Two artboards with the
/// same name get a number.
pub fn export_paths(base: &std::path::Path, names: &[&str]) -> Vec<std::path::PathBuf> {
    let stem = base.file_stem().map_or_else(
        || "artboard".to_string(),
        |s| s.to_string_lossy().into_owned(),
    );
    let ext = base.extension().map(|e| e.to_string_lossy().into_owned());
    let mut used: Vec<String> = Vec::new();
    names
        .iter()
        .map(|n| {
            let mut name = format!("{stem}_{}", file_part(n));
            let mut k = 2;
            while used.contains(&name) {
                name = format!("{stem}_{}_{k}", file_part(n));
                k += 1;
            }
            used.push(name.clone());
            let file = match &ext {
                Some(e) => format!("{name}.{e}"),
                None => name,
            };
            base.with_file_name(file)
        })
        .collect()
}

/// The Artboards panel.
pub fn panel(ui: &mut egui::Ui, app: &mut Ui) {
    let boards = app.doc.artboards().to_vec();
    if app.artboard_sel.is_some_and(|i| i >= boards.len()) {
        app.artboard_sel = None;
    }
    ui.horizontal(|ui| {
        egui::ComboBox::from_id_salt("artboard_preset")
            .selected_text(format!("{} x {}", app.new_artboard.0, app.new_artboard.1))
            .show_ui(ui, |ui| {
                for (name, w, h) in PRESETS {
                    if ui
                        .selectable_label(app.new_artboard == (w, h), name)
                        .clicked()
                    {
                        app.new_artboard = (w, h);
                    }
                }
            })
            .named("Artboard size preset");
        if ui
            .button("Add")
            .on_hover_text("Add an artboard of this size to the right of the others")
            .clicked()
        {
            let (w, h) = app.new_artboard;
            app.add_artboard(w, h);
        }
    });
    ui.horizontal(|ui| {
        ui.label("Size");
        ui.add_field(
            egui::DragValue::new(&mut app.new_artboard.0)
                .range(1..=nvp_core::artboards::MAX_SIDE)
                .suffix(" px"),
        )
        .named("New artboard width");
        ui.label("x");
        ui.add_field(
            egui::DragValue::new(&mut app.new_artboard.1)
                .range(1..=nvp_core::artboards::MAX_SIDE)
                .suffix(" px"),
        )
        .named("New artboard height");
    });
    ui.separator();
    if boards.is_empty() {
        ui.weak("The whole canvas is one page. Add an artboard to get several pages in one document, or use the Artboard tool and drag on the canvas.");
        return;
    }
    // The pages: a thumbnail (cut out of the navigator picture), the number and the name. Drag
    // a row to another place to move the page in the numbering.
    app.navigator_seen = Some(std::time::Instant::now());
    let mut rows: Vec<egui::Rect> = Vec::new();
    for (i, a) in boards.iter().enumerate() {
        let selected = app.artboard_sel == Some(i);
        let side = if !app.doc.facing() {
            ""
        } else if app.doc.is_left_page(i) {
            "  (left)"
        } else {
            "  (right)"
        };
        let label = format!(
            "{}.  {}\n{} x {}{side}",
            app.doc.page_label(i),
            a.name,
            a.width,
            a.height
        );
        let (rect, r) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), 52.0),
            egui::Sense::click_and_drag(),
        );
        rows.push(rect);
        let bg = if selected {
            crate::theme::selection()
        } else if r.hovered() {
            ui.visuals().widgets.hovered.weak_bg_fill
        } else {
            egui::Color32::TRANSPARENT
        };
        ui.painter().rect_filled(rect, 3.0, bg);
        // Thumbnail, as big as fits in a 44 px square, in the page's proportions.
        let k = 44.0 / a.width.max(a.height) as f32;
        let thumb = egui::Rect::from_min_size(
            rect.min + egui::vec2(4.0, 4.0),
            egui::vec2(a.width as f32 * k, a.height as f32 * k),
        );
        match &app.navigator {
            Some((_, tex, (cw, ch))) if *cw > 0 && *ch > 0 => {
                let (cw, ch) = (*cw as f32, *ch as f32);
                let uv = egui::Rect::from_min_max(
                    egui::pos2(a.x as f32 / cw, a.y as f32 / ch),
                    egui::pos2(
                        (a.x as f32 + a.width as f32) / cw,
                        (a.y as f32 + a.height as f32) / ch,
                    ),
                );
                ui.painter()
                    .image(tex.id(), thumb, uv, egui::Color32::WHITE);
            }
            _ => {
                ui.painter()
                    .rect_filled(thumb, 0.0, crate::theme::tokens().raised);
            }
        }
        ui.painter().rect_stroke(
            thumb,
            0.0,
            egui::Stroke::new(1.0, crate::theme::tokens().hairline),
            egui::StrokeKind::Outside,
        );
        ui.painter().text(
            egui::pos2(thumb.max.x.max(rect.min.x + 52.0) + 8.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            label,
            egui::FontId::proportional(12.0),
            crate::theme::text_on(bg_or_panel(ui, selected)),
        );
        if r.clicked() {
            app.artboard_sel = Some(i);
        }
        if r.double_clicked() {
            app.zoom_to_artboard(i);
        }
        if r.drag_started() {
            app.page_drag = Some(i);
            app.artboard_sel = Some(i);
        }
    }
    if let Some(from) = app.page_drag {
        let pointer = ui.input(|i| i.pointer.hover_pos());
        let over = pointer.and_then(|p| rows.iter().position(|r| r.contains(p)));
        if let Some(o) = over.filter(|&o| o != from) {
            let r = rows[o];
            let y = if o > from { r.max.y } else { r.min.y };
            ui.painter().line_segment(
                [egui::pos2(r.min.x, y), egui::pos2(r.max.x, y)],
                egui::Stroke::new(2.0, crate::theme::selection()),
            );
        }
        if ui.input(|i| i.pointer.any_released()) {
            app.page_drag = None;
            if let Some(o) = over.filter(|&o| o != from) {
                app.move_page(from, o as isize - from as isize);
            }
        }
    }
    let mut facing = app.doc.facing();
    if ui
        .checkbox(&mut facing, "Facing pages")
        .on_hover_text("The first page is a right-hand page, then pages pair up as spreads; margins become inside and outside")
        .changed()
    {
        app.set_facing_pages(facing);
    }
    // (A click on Add earlier in this frame can have selected a page that `boards`, read at the
    // top, does not have yet: it shows from the next frame on.)
    let Some(i) = selected_page(app.artboard_sel, boards.len()) else {
        ui.weak("Select an artboard to change it. Double-click one to zoom to it.");
        masters_section(ui, app);
        ui.separator();
        fit_button(ui, app);
        return;
    };
    let a = boards[i].clone();
    ui.separator();
    let mut name = a.name.clone();
    ui.horizontal(|ui| {
        ui.label("Name");
        let edit = ui.text_edit_singleline(&mut name);
        if edit.lost_focus() && name.trim() != a.name {
            app.rename_artboard(i, name.trim());
        }
    });
    let mut f = frame_of(&a);
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label("X");
        changed |= ui
            .add_field(egui::DragValue::new(&mut f.0).range(0..=1_000_000))
            .named("Page X")
            .changed();
        ui.label("Y");
        changed |= ui
            .add_field(egui::DragValue::new(&mut f.1).range(0..=1_000_000))
            .named("Page Y")
            .changed();
    });
    ui.horizontal(|ui| {
        ui.label("W");
        changed |= ui
            .add_field(egui::DragValue::new(&mut f.2).range(1..=nvp_core::artboards::MAX_SIDE))
            .named("Page width")
            .changed();
        ui.label("H");
        changed |= ui
            .add_field(egui::DragValue::new(&mut f.3).range(1..=nvp_core::artboards::MAX_SIDE))
            .named("Page height")
            .changed();
    });
    // Margins and bleed.
    let (mut margins, mut bleed) = app
        .page_draft
        .filter(|d| d.0 == i)
        .map_or((a.margins, a.bleed), |d| (d.1, d.2));
    let mut page_changed = false;
    let mut page_active = false;
    ui.label("Margins");
    ui.horizontal(|ui| {
        let tips = if app.doc.facing() {
            ["inside", "top", "outside", "bottom"]
        } else {
            ["left", "top", "right", "bottom"]
        };
        for (k, tip) in tips.iter().enumerate() {
            let r = ui
                .add_field(
                    egui::DragValue::new(&mut margins[k]).range(0..=nvp_core::artboards::MAX_SIDE),
                )
                .named(&format!("Margin {tip}"))
                .on_hover_text(*tip);
            page_changed |= r.changed();
            page_active |= r.dragged() || r.has_focus();
        }
    });
    ui.horizontal(|ui| {
        ui.label("Bleed");
        let r = ui
            .add_field(
                egui::DragValue::new(&mut bleed)
                    .range(0..=nvp_core::artboards::MAX_BLEED)
                    .suffix(" px"),
            )
            .named("Bleed");
        page_changed |= r.changed();
        page_active |= r.dragged() || r.has_focus();
    });
    if page_changed {
        app.page_draft = Some((i, margins, bleed));
    }
    if !page_active && let Some((di, m, b)) = app.page_draft.take() {
        app.set_page_setup(di, m, b);
    }
    // Where the numbering starts anew.
    let mut section = a.section;
    let mut restart = section.is_some();
    ui.horizontal(|ui| {
        if ui
            .checkbox(&mut restart, "New numbering here")
            .on_hover_text("This page starts a new run of numbers (front matter in roman numerals, say); the pages after it count on from it")
            .changed()
        {
            section = restart.then_some(nvp_core::PageSection {
                style: nvp_core::NumStyle::Arabic,
                start: 1,
            });
        }
    });
    if let Some(s) = &mut section {
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("page_num_style")
                .selected_text(s.style.label())
                .show_ui(ui, |ui| {
                    for k in nvp_core::NumStyle::ALL {
                        ui.selectable_value(&mut s.style, k, k.label());
                    }
                })
                .named("Numbering style");
            ui.label("from");
            ui.add_field(egui::DragValue::new(&mut s.start).range(1..=nvp_core::MAX_SECTION_START))
                .named("Numbering starts at");
        });
    }
    if section != a.section {
        app.set_page_section(i, section);
    }
    // The page's master.
    let masters = app.page_masters();
    let current = a
        .master
        .and_then(|(sym, _)| masters.iter().find(|m| m.0 == sym))
        .map_or_else(|| "None".to_string(), |m| m.1.clone());
    ui.horizontal(|ui| {
        ui.label("Master");
        egui::ComboBox::from_id_salt("page_master")
            .selected_text(current)
            .show_ui(ui, |ui| {
                if ui.selectable_label(a.master.is_none(), "None").clicked() {
                    app.assign_master(i, None);
                }
                for (id, name) in &masters {
                    let on = a.master.map(|m| m.0) == Some(*id);
                    if ui.selectable_label(on, name).clicked() {
                        app.assign_master(i, Some(*id));
                    }
                }
            })
            .named("Page master");
    });
    ui.checkbox(&mut app.artboard_move_content, "Move its layers along")
        .on_hover_text("When X or Y changes, the layers inside the artboard move with it");
    if changed {
        let moves = f.0 != a.x || f.1 != a.y;
        app.set_artboard_frame(i, f, moves && app.artboard_move_content);
    }
    ui.horizontal(|ui| {
        if ui
            .add_enabled(i > 0, egui::Button::new("Earlier"))
            .on_hover_text("Move the page one place earlier in the numbering")
            .clicked()
        {
            app.move_page(i, -1);
        }
        if ui
            .add_enabled(i + 1 < boards.len(), egui::Button::new("Later"))
            .on_hover_text("Move the page one place later in the numbering")
            .clicked()
        {
            app.move_page(i, 1);
        }
    });
    ui.horizontal(|ui| {
        if ui.button("Zoom to").clicked() {
            app.zoom_to_artboard(i);
        }
        if ui
            .button("Delete")
            .on_hover_text("Removes the artboard but keeps its layers")
            .clicked()
        {
            app.delete_artboard(i);
        }
    });
    masters_section(ui, app);
    ui.separator();
    fit_button(ui, app);
}

/// The page masters of the document: make one from the selected layers, edit, delete.
fn masters_section(ui: &mut egui::Ui, app: &mut Ui) {
    ui.separator();
    ui.label("Masters");
    let masters = app.page_masters();
    if masters.is_empty() {
        ui.weak("A master holds what is the same on many pages (a header, a page number {page}). Select such layers on a page and make them a master.");
    }
    for (id, name) in &masters {
        ui.horizontal(|ui| {
            let editing = app.symbol_edit.as_ref().is_some_and(|e| e.symbol == *id);
            ui.label(name);
            if editing {
                if ui.button("Done").clicked() {
                    app.finish_symbol_edit();
                }
            } else if ui.button("Edit").clicked() {
                app.edit_symbol(*id);
            }
            if ui.button("Delete").clicked() {
                app.delete_master(*id);
            }
        });
    }
    if ui
        .button("Make master from selection")
        .on_hover_text("The selected layers become a master and stay on their page")
        .clicked()
    {
        app.make_master_from_selection();
    }
}

fn fit_button(ui: &mut egui::Ui, app: &mut Ui) {
    if ui
        .add_enabled(
            app.has_artboards(),
            egui::Button::new("Fit canvas to artboards"),
        )
        .on_hover_text("Cuts away canvas that no artboard covers")
        .clicked()
    {
        app.fit_canvas_to_artboards();
    }
}

/// The selected page, if it is one of `len` pages.
fn selected_page(selected: Option<usize>, len: usize) -> Option<usize> {
    selected.filter(|&i| i < len)
}

/// The colour the page rows' text sits on (the selection colour, else the panel).
fn bg_or_panel(ui: &egui::Ui, selected: bool) -> egui::Color32 {
    if selected {
        crate::theme::selection()
    } else {
        ui.visuals().panel_fill
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_margins_and_bleed_are_one_undo_step_and_new_pages_inherit_them() {
        let mut ui = Ui::new();
        // The first page added turns the whole canvas into page 1; ours is page 2.
        ui.add_artboard(600, 400);
        ui.set_page_setup(1, [40, 30, 20, 10], 12);
        let a = ui.doc.artboards()[1].clone();
        assert_eq!((a.margins, a.bleed), ([40, 30, 20, 10], 12));
        let live = a.live_area();
        let (x, y) = (a.x as f32, a.y as f32);
        assert_eq!(
            (live.x0, live.y0, live.x1, live.y1),
            (x + 40.0, y + 30.0, x + 580.0, y + 390.0)
        );
        // Silly margins are cut down to leave room.
        ui.set_page_setup(1, [9000, 0, 9000, 0], 99_999);
        let a = ui.doc.artboards()[1].clone();
        assert!(a.margins[0] + a.margins[2] < a.width);
        assert_eq!(a.bleed, nvp_core::artboards::MAX_BLEED);
        ui.undo();
        assert_eq!(ui.doc.artboards()[1].margins, [40, 30, 20, 10]);
        ui.redo();

        ui.set_page_setup(1, [40, 30, 20, 10], 12);
        ui.add_artboard(300, 300);
        let b = ui.doc.artboards()[2].clone();
        assert_eq!((b.margins, b.bleed), ([40, 30, 20, 10], 12), "inherited");
        // The margins are snap targets.
        ui.settings.aids.snap.on = true;
        ui.settings.aids.snap.to_canvas = true;
        let t = ui.build_snap_targets(&[]);
        assert!(t.xs.contains(&(x + 40.0)) && t.xs.contains(&(x + 580.0)));
        // Reordering changes the numbering only.
        ui.move_page(2, -1);
        assert_eq!(ui.doc.artboards()[1].width, 300);
        assert_eq!(ui.doc.artboards()[2].width, 600);
    }

    #[test]
    fn a_selection_beyond_the_pages_read_at_the_top_of_the_panel_is_not_used() {
        // A click on Add selects the new page in the middle of the frame, before the list of
        // pages read at the top has it: indexing with it crashed the program.
        assert_eq!(selected_page(Some(2), 2), None);
        assert_eq!(selected_page(Some(1), 2), Some(1));
        assert_eq!(selected_page(None, 2), None);
    }

    #[test]
    fn a_page_can_be_moved_over_several_others_in_one_step() {
        let mut ui = ui_600x400();
        ui.add_artboard(100, 100);
        ui.add_artboard(100, 100);
        ui.add_artboard(100, 100);
        let names = |ui: &Ui| {
            ui.doc
                .artboards()
                .iter()
                .map(|a| a.name.clone())
                .collect::<Vec<_>>()
        };
        let before = names(&ui);
        let steps = ui.history.labels().count();
        ui.move_page(0, 2);
        assert_eq!(ui.history.labels().count(), steps + 1);
        assert_eq!(
            names(&ui),
            [
                before[1].clone(),
                before[2].clone(),
                before[0].clone(),
                before[3].clone()
            ]
        );
        ui.undo();
        assert_eq!(names(&ui), before);
    }

    #[test]
    fn artboard_file_names_are_safe_and_unique() {
        let base = std::path::Path::new("/tmp/out/poster.png");
        let files = export_paths(
            base,
            &["Front page", "Back/side:1", "Front page", "", "æøå"],
        );
        let names: Vec<String> = files
            .iter()
            .map(|f| f.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            names,
            [
                "poster_Front_page.png",
                "poster_Backside1.png",
                "poster_Front_page_2.png",
                "poster_artboard.png",
                "poster_æøå.png"
            ]
        );
        assert!(
            files.iter().all(|f| f.parent() == base.parent()),
            "same folder"
        );
        // No extension, and a name with dots, stay sensible.
        let f = export_paths(std::path::Path::new("/x/y"), &["a.b"]);
        assert_eq!(f[0], std::path::Path::new("/x/y_ab"));
    }

    #[test]
    fn a_region_is_cut_out_of_the_full_picture_and_clipped_to_the_canvas() {
        // A 6 x 4 picture whose pixel value is x + 10 y.
        let px: Vec<[f32; 4]> = (0..4u32)
            .flat_map(|y| (0..6u32).map(move |x| [(x + 10 * y) as f32, 0.0, 0.0, 1.0]))
            .collect();
        let (w, h, part) = crop_pixels(&px, 6, 4, (2, 1, 3, 2)).expect("inside");
        assert_eq!((w, h), (3, 2));
        let reds: Vec<f32> = part.iter().map(|p| p[0]).collect();
        assert_eq!(reds, vec![12.0, 13.0, 14.0, 22.0, 23.0, 24.0]);
        // Hanging over the edges: only the part on the canvas.
        let (w, h, part) = crop_pixels(&px, 6, 4, (4, 3, 10, 10)).expect("clipped");
        assert_eq!((w, h, part.len()), (2, 1, 2));
        assert_eq!(part[0][0], 34.0);
        let (w, h, _) = crop_pixels(&px, 6, 4, (-3, -3, 5, 5)).expect("clipped");
        assert_eq!((w, h), (2, 2));
        // Entirely outside, and a picture that is too short for the stated size.
        assert!(crop_pixels(&px, 6, 4, (6, 0, 3, 3)).is_none());
        assert!(crop_pixels(&px, 6, 4, (0, 9, 3, 3)).is_none());
        assert!(crop_pixels(&px[..10], 6, 4, (0, 0, 3, 3)).is_none());
    }

    fn ui_600x400() -> Ui {
        let mut ui = Ui::new();
        ui.doc = nvp_core::Document::new(600, 400, 72.0);
        ui.history = nvp_core::History::new();
        ui
    }

    fn rect_shape(ui: &mut Ui, x0: f32, y0: f32, x1: f32, y1: f32) -> LayerId {
        ui.selected = None;
        ui.add_shape("s", vec![nvp_vector::rectangle(x0, y0, x1, y1)]);
        ui.selected.expect("shape")
    }

    #[test]
    fn the_first_artboard_added_turns_the_canvas_into_a_page_and_the_canvas_grows() {
        let mut ui = ui_600x400();
        assert!(!ui.has_artboards());
        assert_eq!(ui.pages().len(), 1, "the whole canvas counts as one page");
        let steps = ui.history.labels().count();
        ui.add_artboard(300, 200);
        assert_eq!(
            ui.history.labels().count(),
            steps + 1,
            "growing and adding is one undo step"
        );
        let boards = ui.doc.artboards();
        assert_eq!(boards.len(), 2);
        assert_eq!(
            (boards[0].name.as_str(), boards[0].width, boards[0].height),
            ("Artboard 1", 600, 400)
        );
        assert_eq!(
            (boards[1].name.as_str(), boards[1].x, boards[1].y),
            ("Artboard 2", 600 + GAP, 0)
        );
        assert_eq!(
            ui.doc.canvas_size(),
            (600 + GAP as u32 + 300, 400),
            "room for the new one"
        );
        assert_eq!(ui.artboard_sel, Some(1));

        ui.add_artboard(100, 900);
        assert_eq!(ui.doc.canvas_size().1, 900, "also taller when needed");
        assert_eq!(ui.doc.artboards()[2].x, 1000 + GAP);
        ui.undo();
        ui.undo();
        assert!(ui.doc.artboards().is_empty());
        assert_eq!(ui.doc.canvas_size(), (600, 400), "back to the old canvas");
        ui.redo();
        assert_eq!(ui.doc.artboards().len(), 2);
        assert_eq!(ui.doc.canvas_size().0, 1000);
    }

    #[test]
    fn moving_an_artboard_takes_its_layers_along_but_resizing_does_not() {
        let mut ui = ui_600x400();
        let inside = rect_shape(&mut ui, 50.0, 50.0, 150.0, 120.0);
        ui.add_artboard(300, 400);
        let outside = rect_shape(&mut ui, 750.0, 60.0, 850.0, 160.0); // in Artboard 2 (x 700..)
        assert_eq!(ui.artboard_of_layer(inside), Some(0));
        assert_eq!(ui.artboard_of_layer(outside), Some(1));

        // Move artboard 2 down-right by (200, 80): its shape goes along, the other stays.
        let steps = ui.history.labels().count();
        ui.set_artboard_frame(1, (900, 80, 300, 400), true);
        assert_eq!(ui.history.labels().count(), steps + 1);
        assert_eq!(ui.canvas_bounds(outside).expect("bounds").x0, 950.0);
        assert_eq!(ui.canvas_bounds(outside).expect("bounds").y0, 140.0);
        assert_eq!(ui.canvas_bounds(inside).expect("bounds").x0, 50.0);
        assert!(ui.doc.vector(outside).is_some(), "still a shape");
        assert_eq!(
            ui.doc.canvas_size().0,
            1200,
            "the canvas grew to hold the moved artboard"
        );
        ui.undo();
        assert_eq!(ui.canvas_bounds(outside).expect("bounds").x0, 750.0);
        assert_eq!(
            (ui.doc.artboards()[1].x, ui.doc.canvas_size().0),
            (700, 1000)
        );
        ui.redo();

        // Resizing the frame leaves the layers where they are.
        ui.set_artboard_frame(0, (0, 0, 400, 300), false);
        assert_eq!(ui.canvas_bounds(inside).expect("bounds").x0, 50.0);
        assert_eq!(
            (ui.doc.artboards()[0].width, ui.doc.artboards()[0].height),
            (400, 300)
        );
        // An unchanged frame records nothing.
        let steps = ui.history.labels().count();
        ui.set_artboard_frame(0, (0, 0, 400, 300), true);
        assert_eq!(ui.history.labels().count(), steps);
    }

    #[test]
    fn locked_layers_and_adjustments_stay_when_an_artboard_moves() {
        let mut ui = ui_600x400();
        let a = rect_shape(&mut ui, 50.0, 50.0, 150.0, 120.0);
        let b = rect_shape(&mut ui, 200.0, 50.0, 300.0, 120.0);
        ui.exec(nvp_core::SetLocked::new(b, true));
        ui.add_adjustment("Invert");
        ui.add_artboard(300, 400);
        ui.set_artboard_frame(0, (0, 100, 600, 400), true);
        assert_eq!(ui.canvas_bounds(a).expect("a").y0, 150.0, "moved");
        assert_eq!(ui.canvas_bounds(b).expect("b").y0, 50.0, "locked: stays");
        let page = ui.doc.artboards()[0].clone();
        let carried = ui.layers_in_artboard(&page);
        assert!(carried.contains(&a) && !carried.contains(&b));
        assert!(
            carried.iter().all(|&id| ui
                .doc
                .layer(id)
                .is_some_and(|l| l.kind != LayerKind::Adjustment)),
            "adjustment layers apply to everything and never move"
        );
    }

    #[test]
    fn deleting_and_renaming_artboards_and_fitting_the_canvas() {
        let mut ui = ui_600x400();
        ui.add_artboard(300, 200);
        ui.rename_artboard(1, "  Banner  ");
        assert_eq!(ui.doc.artboards()[1].name, "Banner");
        ui.rename_artboard(1, "Banner");
        let steps = ui.history.labels().count();
        ui.rename_artboard(1, "Banner");
        assert_eq!(
            ui.history.labels().count(),
            steps,
            "same name: nothing recorded"
        );

        ui.delete_artboard(0);
        assert_eq!(ui.doc.artboards().len(), 1);
        assert_eq!(ui.artboard_sel, None);
        assert_eq!(ui.doc.canvas_size().0, 1000, "the canvas stays as it was");
        // Cutting the canvas down to the one artboard left moves everything to the corner.
        ui.fit_canvas_to_artboards();
        assert_eq!(ui.doc.canvas_size(), (300, 200));
        assert_eq!((ui.doc.artboards()[0].x, ui.doc.artboards()[0].y), (0, 0));
        ui.undo();
        assert_eq!(ui.doc.canvas_size().0, 1000);
        assert_eq!(ui.doc.artboards()[0].x, 700);
        // No artboards: nothing to fit to.
        let mut plain = ui_600x400();
        plain.fit_canvas_to_artboards();
        assert!(
            plain
                .message
                .as_deref()
                .unwrap_or("")
                .contains("no artboards")
        );
    }

    #[test]
    fn dragging_creates_moves_and_resizes_with_snapping_and_stays_on_the_canvas() {
        let mk = |kind, start: Frame, grab| ArtboardDrag {
            kind,
            index: Some(0),
            start,
            grab,
            now: start,
            targets: Targets {
                xs: vec![500.0],
                ys: vec![300.0],
                grid: None,
                spacing: None,
            },
        };
        // Drawing a new one from (100,100): the far corner snaps to the guide lines.
        let d = mk(DragKind::Create, (0, 0, 1, 1), (100.0, 100.0));
        assert_eq!(dragged_frame(&d, (497.0, 303.0), 6.0), (100, 100, 400, 200));
        assert_eq!(
            dragged_frame(&d, (50.0, 40.0), 6.0),
            (50, 40, 50, 60),
            "dragged up and left"
        );
        assert_eq!(
            dragged_frame(&d, (-30.0, -30.0), 6.0),
            (0, 0, 100, 100),
            "never left of the canvas"
        );
        // Moving: the right edge of 100..300 lands on 500 when it is close.
        let d = mk(DragKind::Move, (100, 100, 400, 100), (200.0, 150.0));
        assert_eq!(
            dragged_frame(&d, (203.0, 150.0), 6.0),
            (103, 100, 400, 100).into_snapped(500)
        );
        assert_eq!(
            dragged_frame(&d, (-900.0, -900.0), 6.0).0,
            0,
            "clamped to the canvas"
        );
        // Resizing by the right-bottom handle, and by the left one (the right edge stays).
        let d = mk(
            DragKind::Resize { hx: 1, hy: 1 },
            (100, 100, 200, 100),
            (300.0, 200.0),
        );
        assert_eq!(dragged_frame(&d, (498.0, 299.0), 6.0), (100, 100, 400, 200));
        let d = mk(
            DragKind::Resize { hx: -1, hy: 0 },
            (100, 100, 200, 100),
            (100.0, 150.0),
        );
        let f = dragged_frame(&d, (150.0, 999.0), 6.0);
        assert_eq!((f.0, f.1, f.2, f.3), (150, 100, 150, 100));
        // It cannot be turned inside out: the edge stops one pixel before the other.
        let f = dragged_frame(&d, (900.0, 150.0), 6.0);
        assert_eq!((f.2, f.3), (1, 100));
    }

    trait Snapped {
        fn into_snapped(self, right_edge: i32) -> Frame;
    }
    impl Snapped for Frame {
        /// The frame moved so its right edge sits on `right_edge`.
        fn into_snapped(self, right_edge: i32) -> Frame {
            (right_edge - self.2 as i32, self.1, self.2, self.3)
        }
    }

    #[test]
    fn artboard_edges_are_snap_targets_and_a_single_layer_aligns_to_its_artboard() {
        let mut ui = ui_600x400();
        ui.add_artboard(300, 400);
        let t = ui.build_snap_targets(&[]);
        for x in [0.0, 300.0, 600.0, 700.0, 850.0, 1000.0] {
            assert!(t.xs.contains(&x), "x {x} in {:?}", t.xs);
        }
        // The artboard being dragged does not snap to itself.
        ui.snap_skip_artboard = Some(1);
        let t = ui.build_snap_targets(&[]);
        assert!(!t.xs.contains(&850.0) && !t.xs.contains(&1000.0));
        assert!(t.xs.contains(&300.0), "the other artboard still does");
        ui.snap_skip_artboard = None;

        // A layer in the second artboard aligns to that one, not to the whole canvas.
        let id = rect_shape(&mut ui, 720.0, 100.0, 780.0, 160.0);
        ui.select_only(id);
        ui.align_selection(crate::selection::Align::Right);
        assert_eq!(ui.canvas_bounds(id).expect("bounds").x1, 1000.0);
        ui.align_selection(crate::selection::Align::Left);
        assert_eq!(ui.canvas_bounds(id).expect("bounds").x0, 700.0);
    }

    #[test]
    fn the_pages_and_the_panel_draw_a_frame_without_trouble() {
        let mut ui = ui_600x400();
        ui.add_artboard(300, 200);
        ui.artboard_sel = Some(0);
        ui.tool = crate::persona::Tool::Artboard;
        ui.artboard_drag = Some(ArtboardDrag {
            kind: DragKind::Create,
            index: None,
            start: (0, 0, 1, 1),
            grab: (0.0, 0.0),
            now: (10, 10, 200, 100),
            targets: Targets::default(),
        });
        let ctx = egui::Context::default();
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 600.0));
        let raw = egui::RawInput {
            screen_rect: Some(rect),
            ..Default::default()
        };
        let (w, h) = ui.doc.canvas_size();
        let xf = Xf {
            center: rect.center(),
            zoom: 0.5,
            rotation: 0.3,
            doc_size: (w as f32, h as f32),
        };
        let mut out = ctx.run_ui(raw.clone(), |ui_| {
            let painter = ui_.painter().clone();
            draw(&painter, ui_, &ui, xf);
        });
        out.textures_delta.clear();
        assert!(
            out.shapes.len() > 4,
            "dimmed cells, frames, labels, handles"
        );
        let mut out = ctx.run_ui(raw, |ui_| panel(ui_, &mut ui));
        out.textures_delta.clear();
        assert!(!out.shapes.is_empty());
    }
}
