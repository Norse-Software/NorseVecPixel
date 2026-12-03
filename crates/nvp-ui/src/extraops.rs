//! Small document operations that were missing from the menus and the agent API: duplicating
//! an artboard with the layers inside it, locking every layer, zooming to a layer or to the
//! selection, and cropping the canvas to an aspect ratio. Each is a plain `Ui` method; the
//! agent commands that call them are in `api/artboard_ops.rs`.

use crate::theme::FieldExt as _;
use nvp_core::SetLocked;
use nvp_core::artboards::canvas_needed;
use nvp_core::{
    Artboard, Batch, Command, DuplicateLayer, GrowCanvas, LayerId, LayerKind, SetArtboards,
};

use crate::app::Ui;
use crate::crop::CropBox;

/// Where a crop of a fixed ratio sits inside the region it is cut from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Anchor {
    Centre,
    TopLeft,
    Top,
    TopRight,
    Left,
    Right,
    BottomLeft,
    Bottom,
    BottomRight,
}

impl Anchor {
    pub const ALL: [(&'static str, Anchor); 9] = [
        ("center", Anchor::Centre),
        ("top_left", Anchor::TopLeft),
        ("top", Anchor::Top),
        ("top_right", Anchor::TopRight),
        ("left", Anchor::Left),
        ("right", Anchor::Right),
        ("bottom_left", Anchor::BottomLeft),
        ("bottom", Anchor::Bottom),
        ("bottom_right", Anchor::BottomRight),
    ];

    pub fn from_name(name: &str) -> Option<Anchor> {
        Self::ALL.iter().find(|(n, _)| *n == name).map(|(_, a)| *a)
    }

    /// Horizontal and vertical position in 0 (start), 1 (middle), 2 (end).
    fn cell(self) -> (u32, u32) {
        match self {
            Anchor::TopLeft => (0, 0),
            Anchor::Top => (1, 0),
            Anchor::TopRight => (2, 0),
            Anchor::Left => (0, 1),
            Anchor::Centre => (1, 1),
            Anchor::Right => (2, 1),
            Anchor::BottomLeft => (0, 2),
            Anchor::Bottom => (1, 2),
            Anchor::BottomRight => (2, 2),
        }
    }
}

/// Reads an aspect ratio written as `16:9`, `16/9`, `4x3` or a plain number (`1.5` = 3:2).
/// Returns width and height as a positive, finite pair with each side in 1/1000..=1000.
pub fn parse_ratio(text: &str) -> Option<(f64, f64)> {
    let t = text.trim();
    let split = t.find([':', '/', 'x', 'X']);
    let (w, h) = match split {
        Some(i) => (
            t[..i].trim().parse::<f64>().ok()?,
            t[i + 1..].trim().parse::<f64>().ok()?,
        ),
        None => (t.parse::<f64>().ok()?, 1.0),
    };
    let ok = |v: f64| v.is_finite() && (0.001..=1000.0).contains(&v);
    (ok(w) && ok(h) && (0.01..=100.0).contains(&(w / h))).then_some((w, h))
}

/// The largest rectangle of ratio `rw : rh` inside `region` (x, y, width, height), placed by
/// `anchor`. All numbers are whole pixels; the result is at least 1 x 1 and never leaves the
/// region.
pub fn crop_for_ratio(
    region: (i32, i32, u32, u32),
    ratio: (f64, f64),
    anchor: Anchor,
) -> (i32, i32, u32, u32) {
    let (x, y, w, h) = region;
    let (rw, rh) = ratio;
    // Try the full width first, then the full height.
    let mut cw = f64::from(w);
    let mut ch = cw * rh / rw;
    if ch > f64::from(h) {
        ch = f64::from(h);
        cw = ch * rw / rh;
    }
    let cw = (cw.round() as u32).clamp(1, w.max(1));
    let ch = (ch.round() as u32).clamp(1, h.max(1));
    let (ax, ay) = anchor.cell();
    let spare_x = i64::from(w) - i64::from(cw);
    let spare_y = i64::from(h) - i64::from(ch);
    let ox = (spare_x * i64::from(ax) / 2) as i32;
    let oy = (spare_y * i64::from(ay) / 2) as i32;
    (x + ox, y + oy, cw, ch)
}

impl Ui {
    /// Copies artboard `index` (the whole canvas counts as artboard 0 when there are none) to
    /// the right of all the pages, together with the layers inside it, as ONE undo step. The
    /// layers that belong to it are those whose middle lies in the artboard (a group counts with
    /// everything in it). Returns the new artboard's index and the roots of the copies.
    pub fn duplicate_artboard(&mut self, index: usize) -> Result<(usize, Vec<LayerId>), String> {
        let mut list = self.pages();
        let Some(source) = list.get(index).cloned() else {
            return Err(format!("there is no artboard {index}"));
        };
        if list.len() >= nvp_core::MAX_ARTBOARDS {
            return Err("the document has the most artboards it can have".into());
        }
        // Where the copy goes: right of everything, level with the highest page.
        let (right, top) = list.iter().fold((0i64, i32::MAX), |(r, t), a| {
            (r.max(a.far_corner().0), t.min(a.y))
        });
        let x = (right + 100).min(i64::from(nvp_core::artboards::MAX_SIDE)) as i32;
        let y = top.max(0);
        let d = ((x - source.x) as f32, (y - source.y) as f32);
        // The layers to copy: not adjustment or filter layers, and not inside a group that is
        // copied itself.
        let inside: Vec<LayerId> = self
            .doc
            .walk()
            .into_iter()
            .filter(|&id| {
                self.doc.layer(id).is_some_and(|l| {
                    !matches!(l.kind, LayerKind::Adjustment | LayerKind::LiveFilter)
                }) && self
                    .canvas_bounds(id)
                    .is_some_and(|b| source.contains(((b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0)))
            })
            .collect();
        let roots: Vec<LayerId> = inside
            .iter()
            .copied()
            .filter(|&id| {
                let mut up = self.doc.layer(id).and_then(|l| l.parent);
                while let Some(p) = up {
                    if inside.contains(&p) {
                        return false;
                    }
                    up = self.doc.layer(p).and_then(|l| l.parent);
                }
                true
            })
            .collect();
        let mut name = format!("{} copy", source.name);
        let mut n = 2;
        while list.iter().any(|a| a.name == name) {
            name = format!("{} copy {n}", source.name);
            n += 1;
        }
        let mut page = Artboard {
            name,
            x,
            y,
            ..source
        };
        // A copy is a new page, not the start of new numbering.
        page.section = None;
        list.push(page);

        // Run the steps by hand (the copies' ids are needed), keeping them for undo.
        let mut done: Vec<Box<dyn Command>> = Vec::new();
        let mut copies = Vec::new();
        let fail = |this: &mut Ui, done: Vec<Box<dyn Command>>, why: String| {
            for mut c in done.into_iter().rev() {
                let _ = c.revert(&mut this.doc);
            }
            this.bake_canvas = None;
            Err(why)
        };
        let (cw, ch) = self.doc.canvas_size();
        let need = canvas_needed(&list, (cw, ch));
        self.bake_canvas = Some(need);
        if need != (cw, ch) {
            let mut grow: Box<dyn Command> = Box::new(GrowCanvas::new(need));
            if let Err(e) = grow.apply(&mut self.doc) {
                return fail(self, done, e.to_string());
            }
            done.push(grow);
        }
        for id in roots {
            let mut dup = DuplicateLayer::new(id);
            if let Err(e) = dup.apply(&mut self.doc) {
                return fail(self, done, e.to_string());
            }
            let copy = dup.copy();
            done.push(Box::new(dup));
            let Some(copy) = copy else { continue };
            copies.push(copy);
            if let Some(mut shift) = self.shift_command(copy, d)
                && let Err(e) = shift.apply(&mut self.doc)
            {
                return fail(self, done, e.to_string());
            }
            // A layer that cannot be shifted (no command) stays where the copy was made.
        }
        let index_new = list.len() - 1;
        let mut set: Box<dyn Command> = Box::new(SetArtboards::new("Duplicate artboard", list));
        if let Err(e) = set.apply(&mut self.doc) {
            return fail(self, done, e.to_string());
        }
        done.push(set);
        self.bake_canvas = None;
        self.history
            .record(Box::new(Batch::applied("Duplicate artboard", done)));
        self.artboard_sel = Some(index_new);
        Ok((index_new, copies))
    }

    /// Locks (or unlocks) every layer, as one undo step. Returns how many layers changed.
    pub fn lock_all_layers(&mut self, locked: bool) -> usize {
        let commands: Vec<Box<dyn Command>> = self
            .doc
            .walk()
            .into_iter()
            .filter(|&id| self.doc.layer(id).is_some_and(|l| l.locked != locked))
            .map(|id| Box::new(SetLocked::new(id, locked)) as Box<dyn Command>)
            .collect();
        let n = commands.len();
        self.exec_batch(
            if locked {
                "Lock all layers"
            } else {
                "Unlock all layers"
            },
            commands,
        );
        n
    }

    /// Fits the view to the visible part of a layer.
    pub fn zoom_to_layer(&mut self, id: LayerId) -> Result<(), String> {
        let b = self
            .canvas_bounds(id)
            .ok_or("that layer has nothing to zoom to")?;
        self.view.pending = Some(crate::canvas::ViewCmd::FitRect([b.x0, b.y0, b.x1, b.y1]));
        Ok(())
    }

    /// Fits the view to the pixel selection.
    pub fn zoom_to_selection(&mut self) -> Result<(), String> {
        let (x0, y0, x1, y1) = self
            .doc
            .selection()
            .and_then(|m| m.bounds())
            .ok_or("there is no selection")?;
        self.view.pending = Some(crate::canvas::ViewCmd::FitRect([
            x0 as f32, y0 as f32, x1 as f32, y1 as f32,
        ]));
        Ok(())
    }

    /// Crops the canvas to the largest rectangle of the given ratio inside `region` (the whole
    /// canvas when `None`), placed by `anchor`. Returns the crop that was made.
    pub fn crop_to_ratio(
        &mut self,
        ratio: (f64, f64),
        anchor: Anchor,
        region: Option<(i32, i32, u32, u32)>,
    ) -> Result<CropBox, String> {
        let (cw, ch) = self.doc.canvas_size();
        let region = region.unwrap_or((0, 0, cw, ch));
        if region.2 < 1 || region.3 < 1 {
            return Err("the region is empty".into());
        }
        let (x, y, w, h) = crop_for_ratio(region, ratio, anchor);
        let b = CropBox {
            x0: x,
            y0: y,
            x1: x + w as i32,
            y1: y + h as i32,
        };
        self.message = None;
        let before = self.history.len();
        self.crop_canvas(b);
        if self.history.len() == before {
            return Err(self
                .message
                .take()
                .unwrap_or_else(|| "the crop changed nothing".into()));
        }
        Ok(b)
    }
}

/// The ratio presets of the Crop to Aspect Ratio window.
pub const RATIO_PRESETS: [&str; 5] = ["1:1", "4:3", "3:2", "16:9", "9:16"];

/// What is being typed in the Crop to Aspect Ratio window.
#[derive(Clone, Debug, PartialEq)]
pub struct RatioDraft {
    pub ratio: String,
    pub anchor: Anchor,
}

impl Default for RatioDraft {
    fn default() -> Self {
        Self {
            ratio: "16:9".into(),
            anchor: Anchor::Centre,
        }
    }
}

impl Ui {
    /// Duplicates the artboard the selected layer is on (the first one without a selection).
    pub fn duplicate_current_artboard(&mut self) {
        let index = self
            .selected
            .and_then(|id| self.doc.page_of_layer(id))
            .map_or(0, |p| p.saturating_sub(1) as usize);
        if let Err(e) = self.duplicate_artboard(index) {
            self.message = Some(e);
        }
    }
}

/// The Crop to Aspect Ratio window: a ratio field with presets and a nine-point anchor.
pub fn ratio_window(ctx: &egui::Context, app: &mut Ui) {
    use crate::theme::Named;
    let Some(mut draft) = app.ratio_dialog.take() else {
        return;
    };
    let (mut apply, mut cancel) = (false, false);
    crate::dialogshell::window(ctx, "Crop to Aspect Ratio", "Crop to Aspect Ratio").show(
        ctx,
        |ui| {
            if crate::dialogshell::title_row(ui, "Crop to Aspect Ratio", None, true) {
                cancel = true;
            }
            ui.horizontal(|ui| {
                ui.label("Ratio");
                ui.add_field(egui::TextEdit::singleline(&mut draft.ratio).desired_width(80.0))
                    .named("Ratio");
            });
            ui.horizontal(|ui| {
                for p in RATIO_PRESETS {
                    if ui.button(p).clicked() {
                        draft.ratio = p.to_string();
                    }
                }
            });
            ui.label("Keep this part of the picture");
            egui::Grid::new("ratio_anchor").show(ui, |ui| {
                for row in [
                    [Anchor::TopLeft, Anchor::Top, Anchor::TopRight],
                    [Anchor::Left, Anchor::Centre, Anchor::Right],
                    [Anchor::BottomLeft, Anchor::Bottom, Anchor::BottomRight],
                ] {
                    for a in row {
                        let name = Anchor::ALL
                            .iter()
                            .find(|(_, x)| *x == a)
                            .map_or("", |(n, _)| *n)
                            .replace('_', " ");
                        if ui
                            .selectable_label(
                                draft.anchor == a,
                                if draft.anchor == a { "x" } else { "." },
                            )
                            .on_hover_text(name.clone())
                            .named(&format!("Anchor {name}"))
                            .clicked()
                        {
                            draft.anchor = a;
                        }
                    }
                    ui.end_row();
                }
            });
            let valid = parse_ratio(&draft.ratio).is_some();
            if !valid {
                ui.weak("Write a ratio like 16:9, 4/3 or 1.5");
            }
            crate::dialogshell::footer(
                ui,
                |_| {},
                |ui| {
                    apply = ui
                        .add_enabled(valid, crate::dialogshell::primary_button("Crop"))
                        .clicked();
                    cancel |= ui
                        .add(crate::dialogshell::secondary_button("Cancel"))
                        .clicked();
                },
            );
        },
    );
    if apply {
        if let Some(r) = parse_ratio(&draft.ratio)
            && let Err(e) = app.crop_to_ratio(r, draft.anchor, None)
        {
            app.message = Some(e);
        }
    } else if !cancel {
        app.ratio_dialog = Some(draft);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ratios_are_read_in_several_spellings_and_odd_ones_refused() {
        assert_eq!(parse_ratio("16:9"), Some((16.0, 9.0)));
        assert_eq!(parse_ratio(" 4 / 3 "), Some((4.0, 3.0)));
        assert_eq!(parse_ratio("3x2"), Some((3.0, 2.0)));
        assert_eq!(parse_ratio("1.5"), Some((1.5, 1.0)));
        for bad in [
            "", "a:b", "0:1", "-1:1", "16:", ":9", "1:1000", "nan", "inf:1", "1:2:3",
        ] {
            assert_eq!(parse_ratio(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn the_largest_rectangle_of_a_ratio_is_placed_by_the_anchor() {
        // 1000 x 800 canvas, 16:9: full width, 563 high.
        let r = (0, 0, 1000, 800);
        let (x, y, w, h) = crop_for_ratio(r, (16.0, 9.0), Anchor::Centre);
        assert_eq!((x, w, h), (0, 1000, 563));
        assert_eq!(y, (800 - 563) / 2);
        assert_eq!(crop_for_ratio(r, (16.0, 9.0), Anchor::Top).1, 0);
        assert_eq!(crop_for_ratio(r, (16.0, 9.0), Anchor::Bottom).1, 800 - 563);
        // A tall ratio is limited by the height.
        let (x, y, w, h) = crop_for_ratio(r, (1.0, 2.0), Anchor::Left);
        assert_eq!((x, y, w, h), (0, 0, 400, 800));
        let (x, ..) = crop_for_ratio(r, (1.0, 2.0), Anchor::Right);
        assert_eq!(x, 600);
        // A region that does not start at the origin keeps its offset.
        let (x, y, w, h) = crop_for_ratio((100, 50, 200, 200), (2.0, 1.0), Anchor::TopLeft);
        assert_eq!((x, y, w, h), (100, 50, 200, 100));
        // Squeezed to one pixel at worst, never outside.
        let (_, _, w, h) = crop_for_ratio((0, 0, 3, 3), (100.0, 1.0), Anchor::Centre);
        assert!(w <= 3 && h >= 1);
    }
}
