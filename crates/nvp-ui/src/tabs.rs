//! Several documents open at once, one tab each.
//!
//! The document being worked on lives in the `Ui` fields as always; the others are parked in
//! `Ui::docs` as a `DocTab`. Switching swaps the two, so none of the code that works on "the
//! document" needs to know about tabs.

use std::path::PathBuf;

use nvp_core::{Document, History, LayerId};

use crate::app::{Request, Ui};
use crate::canvas::View;

/// Everything that belongs to one document and not to the program.
pub struct DocTab {
    pub doc: Document,
    pub history: History,
    pub selected: Option<LayerId>,
    pub extra_selected: Vec<LayerId>,
    pub extra_for: Option<LayerId>,
    pub view: View,
    pub symbol_edit: Option<crate::symbolsui::SymbolEdit>,
    pub symbol_sel: Option<u32>,
    pub artboard_sel: Option<usize>,
    pub current_path: Option<PathBuf>,
    pub saved_revision: u64,
    pub pristine: bool,
    pub view_mask: bool,
    pub edit_mask: bool,
    pub crop: Option<crate::crop::CropBox>,
    pub clone_source: Option<(LayerId, (f32, f32))>,
    pub clone_offset: Option<(f32, f32)>,
    pub node_sel: Option<crate::vectorui::NodeSel>,
    /// The number of this document's recovery copy (0 = none yet).
    pub recovery_id: u32,
    /// Autosave to the document's own file.
    pub doc_autosave: crate::docsave::DocAutosave,
    /// The tab's number and the smart object it holds the contents of.
    pub smart_tab: crate::smartui::TabLink,
    pub isolated_group: Option<LayerId>,
    /// Layers made for paint (`Ui::paint_layers`).
    pub paint_layers: Vec<(LayerId, Option<LayerId>)>,
    /// The playhead and timeline state of the Effects persona (`Ui::anim`).
    pub anim: crate::animui::AnimState,
}

impl DocTab {
    pub fn blank() -> Self {
        Self {
            doc: Document::new(1, 1, 72.0),
            history: History::new(),
            selected: None,
            extra_selected: Vec::new(),
            extra_for: None,
            view: View::default(),
            symbol_edit: None,
            symbol_sel: None,
            artboard_sel: None,
            current_path: None,
            saved_revision: 0,
            pristine: false,
            view_mask: false,
            edit_mask: false,
            crop: None,
            clone_source: None,
            clone_offset: None,
            node_sel: None,
            recovery_id: 0,
            doc_autosave: Default::default(),
            smart_tab: Default::default(),
            isolated_group: None,
            paint_layers: Vec::new(),
            anim: Default::default(),
        }
    }

    fn dirty(&self) -> bool {
        self.doc.revision() != self.saved_revision
    }
}

/// One entry of the tab strip. `saved` is `None` for the document that is open in the `Ui`.
#[derive(Default)]
pub struct TabSlot {
    pub saved: Option<DocTab>,
}

fn tab_name(path: Option<&PathBuf>) -> String {
    path.and_then(|p| p.file_name()).map_or_else(
        || "Untitled".to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// A tab's name; the contents of a smart object without a file of their own say so.
fn tab_title(path: Option<&PathBuf>, smart: &crate::smartui::TabLink) -> String {
    match (&smart.link, path) {
        (Some(link), None) => format!("{} (smart object)", link.name),
        _ => tab_name(path),
    }
}

impl Ui {
    /// Swaps the per-document fields with `tab`.
    fn swap_state(&mut self, tab: &mut DocTab) {
        use std::mem::swap;
        // An open transaction's commands belong to the document that is going away.
        self.api_split_tx();
        swap(&mut self.doc, &mut tab.doc);
        swap(&mut self.history, &mut tab.history);
        swap(&mut self.selected, &mut tab.selected);
        swap(&mut self.extra_selected, &mut tab.extra_selected);
        swap(&mut self.extra_for, &mut tab.extra_for);
        swap(&mut self.view, &mut tab.view);
        swap(&mut self.symbol_edit, &mut tab.symbol_edit);
        swap(&mut self.symbol_sel, &mut tab.symbol_sel);
        swap(&mut self.artboard_sel, &mut tab.artboard_sel);
        swap(&mut self.current_path, &mut tab.current_path);
        swap(&mut self.saved_revision, &mut tab.saved_revision);
        swap(&mut self.pristine, &mut tab.pristine);
        swap(&mut self.view_mask, &mut tab.view_mask);
        swap(&mut self.edit_mask, &mut tab.edit_mask);
        swap(&mut self.crop, &mut tab.crop);
        swap(&mut self.clone_source, &mut tab.clone_source);
        swap(&mut self.clone_offset, &mut tab.clone_offset);
        swap(&mut self.node_sel, &mut tab.node_sel);
        self.node_multi.clear();
        self.node_multi_for = None;
        self.node_band = None;
        swap(&mut self.recovery_id, &mut tab.recovery_id);
        swap(&mut self.doc_autosave, &mut tab.doc_autosave);
        swap(&mut self.smart_tab, &mut tab.smart_tab);
        swap(&mut self.isolated_group, &mut tab.isolated_group);
        swap(&mut self.paint_layers, &mut tab.paint_layers);
        swap(&mut self.anim, &mut tab.anim);
        self.anim.forget_history();
        self.forget_document_caches();
    }

    /// Caches keyed by a document revision mean nothing for another document.
    pub(crate) fn forget_document_caches(&mut self) {
        self.epoch += 1;
        self.placed_pictures.clear();
        self.snap_cache = None;
        self.content_cache = None;
        self.move_snap = None;
        self.outline_cache = (u64::MAX, Vec::new());
        self.navigator = None;
        self.snapshot_textures.clear();
        self.snapshot_thumb_request = None;
        self.histogram = None;
        // The Arrange Along Path window names layers of the old document.
        self.arrange = None;
    }

    /// Ends whatever is half done (a text being typed, a drag) before the document changes.
    pub(crate) fn settle(&mut self) {
        self.liquify_commit();
        // A Free Transform in progress is committed (as in other editors when the work moves
        // on); a failure leaves the layers as they were.
        if self.free_xf.is_some()
            && let Err(e) = self.commit_free_transform()
        {
            self.message = Some(e);
        }
        self.end_quick_mask();
        // Select and Mask only shows a preview: leaving it changes nothing.
        self.sel_mask = None;
        // Arrange Along Path only shows a preview: leaving it changes nothing.
        self.arrange = None;
        self.quick_sel.cancel();
        if self.text_session.is_some() {
            self.finish_text(true);
        }
        // Live changes still waiting are kept as undo steps, not dropped (dropping them left
        // the document changed with nothing in the history to take it back).
        self.commit_live_edits();
        self.sel_move = None;
        self.sel_xf = None;
        self.table_drag = None;
        self.table_cell_edit = None;
        self.commit_table_edit();
        self.image_drag = None;
        self.image_new = None;
        self.commit_image_edit();
        self.stroke = None;
        self.mask_stroke = None;
        if self.flare_drag.is_some() {
            self.finish_flare_drag();
        }
        self.pen = None;
        self.shape_drag = None;
        self.move_drag = None;
        self.marquee_drag = None;
        self.lasso_points.clear();
        self.patch.cancel();
        self.pencil = None;
        self.renaming = None;
        self.guide_drag = None;
        self.artboard_drag = None;
        self.crop_drag = None;
        self.warp_drag = None;
        nvp_raster::set_warp_preview(false);
        self.grad_drag = None;
        self.fill_grad_drag = None;
        self.finish_fill_edit();
        self.rubber = None;
        self.layer_drag = None;
    }

    /// Parks the open document in its slot and starts a fresh tab (the caller fills it).
    pub(crate) fn add_tab(&mut self) {
        self.settle();
        let mut blank = DocTab::blank();
        self.swap_state(&mut blank);
        self.docs[self.active].saved = Some(blank);
        self.docs.push(TabSlot::default());
        self.active = self.docs.len() - 1;
    }

    pub fn switch_to(&mut self, index: usize) {
        if index == self.active || index >= self.docs.len() {
            return;
        }
        let Some(mut tab) = self.docs[index].saved.take() else {
            return;
        };
        self.settle();
        self.swap_state(&mut tab);
        self.docs[self.active].saved = Some(tab);
        self.active = index;
    }

    /// Closes the open document's tab (the caller has dealt with unsaved changes).
    pub(crate) fn close_tab(&mut self) {
        self.drop_recovery_copy(self.recovery_id);
        if self.docs.len() <= 1 {
            self.recovery_id = 0;
            self.start_empty();
            return;
        }
        let closing = self.active;
        let target = if closing + 1 < self.docs.len() {
            closing + 1
        } else {
            closing - 1
        };
        self.switch_to(target);
        self.docs.remove(closing);
        if target > closing {
            self.active = target - 1;
        }
    }

    /// Name and unsaved flag of tab `index`.
    pub fn tab_info(&self, index: usize) -> (String, bool, Option<&PathBuf>) {
        if index == self.active {
            (
                tab_title(self.current_path.as_ref(), &self.smart_tab),
                self.has_document && self.is_dirty(),
                self.current_path.as_ref(),
            )
        } else if let Some(t) = self.docs.get(index).and_then(|s| s.saved.as_ref()) {
            (
                tab_title(t.current_path.as_ref(), &t.smart_tab),
                t.dirty(),
                t.current_path.as_ref(),
            )
        } else {
            ("?".to_string(), false, None)
        }
    }

    /// Whether any open document has unsaved changes.
    pub fn any_dirty(&self) -> bool {
        self.first_dirty_tab().is_some()
    }

    pub(crate) fn first_dirty_tab(&self) -> Option<usize> {
        (0..self.docs.len()).find(|&i| self.tab_info(i).1)
    }

    /// Treats the open document as saved (the user chose to discard its changes).
    pub fn mark_clean(&mut self) {
        self.saved_revision = self.doc.revision();
    }
}

impl Ui {
    /// The zoom of tab `index` in per cent, as the status bar shows it.
    pub fn tab_zoom_percent(&self, index: usize) -> u32 {
        let view = if index == self.active {
            Some(&self.view)
        } else {
            self.docs
                .get(index)
                .and_then(|s| s.saved.as_ref())
                .map(|t| &t.view)
        };
        view.map_or(100, |v| (v.zoom * v.ppp * 100.0).round().max(1.0) as u32)
    }
}

/// What a tab stands for, for screen readers and tooltips: the name, the zoom and a star for
/// unsaved changes.
pub fn tab_label(name: &str, zoom_percent: u32, dirty: bool) -> String {
    format!("{name} @ {zoom_percent}%{}", if dirty { " *" } else { "" })
}

/// Height of the strip of document tabs above the canvas.
pub const STRIP_HEIGHT: f32 = 30.0;
/// Height of a tab: it stands on the canvas, so the open one merges with it.
const TAB_HEIGHT: f32 = 26.0;
const MIN_TAB: f32 = 140.0;
const MAX_TAB: f32 = 260.0;
/// Room in a tab next to its words: the margins, the unsaved dot and the cross.
const TAB_CHROME: f32 = 12.0 + 14.0 + 26.0;

/// How wide a tab is whose words (name and zoom) are `text` points wide: sized to its name,
/// between `MIN_TAB` and `MAX_TAB` (a longer name is cut with an ellipsis; many tabs scroll).
pub fn tab_width(text: f32) -> f32 {
    (text + TAB_CHROME).clamp(MIN_TAB, MAX_TAB)
}

/// The strip of tabs above the canvas: each tab as wide as its name, the open one in the
/// canvas colour with rounded top corners so it merges with the canvas below it, the name, the
/// zoom in a dim colour and a dot for unsaved changes; a cross on the open and the hovered tab,
/// and a "+" right after the last tab.
pub fn bar(ui: &mut egui::Ui, app: &mut Ui) {
    // The floating layout shows the tabs in a card of their own (`card_row`).
    if !app.has_document || app.floating() {
        return;
    }
    let (strip, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), STRIP_HEIGHT),
        egui::Sense::hover(),
    );
    let mut sui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(strip)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    let mut picked = Picked::default();
    egui::ScrollArea::horizontal()
        .id_salt("doc_tabs")
        .auto_shrink([false, true])
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .show(&mut sui, |ui| {
            ui.add_space(STRIP_HEIGHT - TAB_HEIGHT);
            picked = ui.horizontal(|ui| tab_row(ui, app, false)).inner;
        });
    picked.carry_out(app);
}

/// The tabs as the floating layout's card shows them: the same tabs and "+" button in one row,
/// the open one a raised tile (no strip joining the canvas).
pub fn card_row(ui: &mut egui::Ui, app: &mut Ui) {
    if !app.has_document {
        return;
    }
    let picked = ui.horizontal(|ui| tab_row(ui, app, true)).inner;
    picked.carry_out(app);
}

/// The width `card_row` needs (points).
pub fn card_row_width(ui: &egui::Ui, app: &Ui) -> f32 {
    let font = egui::FontId::proportional(crate::theme::TEXT_BODY);
    let size = |s: String| {
        ui.painter()
            .layout_no_wrap(s, font.clone(), egui::Color32::PLACEHOLDER)
            .size()
            .x
    };
    let mut w = 4.0;
    for i in 0..app.docs.len() {
        let (name, _, _) = app.tab_info(i);
        let zoom = format!("{}%", app.tab_zoom_percent(i));
        w += tab_width(size(name) + 8.0 + size(zoom)) + TAB_SPACING;
    }
    w + TAB_HEIGHT
}

/// Height of one tab.
pub const TAB_ROW_HEIGHT: f32 = TAB_HEIGHT;

/// Room between two tabs.
const TAB_SPACING: f32 = 2.0;

/// What a click in the tab row asked for.
#[derive(Default)]
struct Picked {
    switch: Option<usize>,
    close: Option<usize>,
    new: bool,
}

impl Picked {
    fn carry_out(self, app: &mut Ui) {
        if let Some(i) = self.switch {
            app.switch_to(i);
        }
        if let Some(i) = self.close {
            app.switch_to(i);
            app.request(Request::Close);
        }
        if self.new {
            app.request(Request::New);
        }
    }
}

/// The tabs and the "+" button in a row. `floating`: the open tab is a raised tile with all its
/// corners round (in the docked strip it is the top of the canvas ground, joining it).
fn tab_row(ui: &mut egui::Ui, app: &mut Ui, floating: bool) -> Picked {
    let mut switch = None;
    let mut close = None;
    let mut new = false;
    let n = app.docs.len();
    let t = crate::theme::tokens();
    let font = egui::FontId::proportional(crate::theme::TEXT_BODY);
    let top = if floating {
        egui::CornerRadius::same(crate::theme::RADIUS)
    } else {
        egui::CornerRadius {
            nw: crate::theme::RADIUS_TAB,
            ne: crate::theme::RADIUS_TAB,
            sw: 0,
            se: 0,
        }
    };
    ui.spacing_mut().item_spacing.x = TAB_SPACING;
    ui.add_space(4.0);
    for i in 0..n {
        let (name, dirty, path) = app.tab_info(i);
        let zoom = format!("{}%", app.tab_zoom_percent(i));
        let label = tab_label(&name, app.tab_zoom_percent(i), dirty);
        let active = i == app.active;
        let zoom_galley = ui
            .painter()
            .layout_no_wrap(zoom, font.clone(), t.text_faint);
        let full_name =
            ui.painter()
                .layout_no_wrap(name.clone(), font.clone(), egui::Color32::PLACEHOLDER);
        let text_w = full_name.size().x + 8.0 + zoom_galley.size().x;
        let width = tab_width(text_w);
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(width, TAB_HEIGHT), egui::Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, active, &label)
        });
        let fill = if active {
            // Docked: the top of the canvas ground right below, so the tab joins it. In the
            // floating card: a raised tile.
            if floating { t.raised } else { t.canvas_top }
        } else if response.hovered() {
            t.hover
        } else {
            egui::Color32::TRANSPARENT
        };
        ui.painter().rect_filled(rect, top, fill);
        let name_colour = if active || response.hovered() {
            t.text
        } else {
            t.text_dim
        };
        let show_cross = active || response.hovered();
        // The cross sits at the right end; the words get what is left.
        let cross = egui::Rect::from_center_size(
            egui::pos2(rect.right() - 14.0, rect.center().y),
            egui::vec2(18.0, 18.0),
        );
        let room = (rect.width() - TAB_CHROME - 8.0 - zoom_galley.size().x).max(10.0);
        let mut job = egui::text::LayoutJob::simple_singleline(name, font.clone(), name_colour);
        job.wrap = egui::text::TextWrapping {
            max_width: room,
            max_rows: 1,
            break_anywhere: true,
            overflow_character: Some('\u{2026}'),
        };
        let galley = ui.painter().layout_job(job);
        let y = rect.center().y - galley.size().y / 2.0;
        let mut x = rect.left() + 12.0;
        let name_w = galley.size().x;
        ui.painter().galley(egui::pos2(x, y), galley, name_colour);
        x += name_w + 8.0;
        ui.painter()
            .galley(egui::pos2(x, y), zoom_galley.clone(), t.text_faint);
        x += zoom_galley.size().x;
        if dirty {
            ui.painter()
                .circle_filled(egui::pos2(x + 8.0, rect.center().y), 3.0, t.text_dim);
        }
        let on_cross = ui
            .input(|inp| inp.pointer.hover_pos())
            .is_some_and(|p| cross.contains(p));
        if on_cross {
            ui.painter().rect_filled(cross, 4.0, t.hover);
        }
        // The cross shows on the open and the hovered tab (it works on every tab).
        if show_cross {
            let c = cross.center();
            let stroke = egui::Stroke::new(1.2, name_colour);
            ui.painter().line_segment(
                [c + egui::vec2(-3.5, -3.5), c + egui::vec2(3.5, 3.5)],
                stroke,
            );
            ui.painter().line_segment(
                [c + egui::vec2(-3.5, 3.5), c + egui::vec2(3.5, -3.5)],
                stroke,
            );
        }
        let response = match path {
            Some(p) => response.on_hover_text(p.display().to_string()),
            None => response,
        };
        if response.clicked() {
            if on_cross {
                close = Some(i);
            } else {
                switch = Some(i);
            }
        }
        if response.middle_clicked() {
            close = Some(i);
        }
    }
    let plus = ui.add_sized(
        [TAB_HEIGHT, TAB_HEIGHT],
        egui::Button::image(crate::icons::Icon::Plus.image(14.0, t.text_dim))
            .frame_when_inactive(false),
    );
    if crate::theme::named(plus, "New document")
        .on_hover_text("New document in a new tab")
        .clicked()
    {
        new = true;
    }

    Picked { switch, close, new }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_core::LayerKind;

    fn two_tabs() -> Ui {
        let mut ui = Ui::new();
        ui.create_document(Document::new(100, 50, 72.0));
        ui.create_document(Document::new(200, 80, 72.0));
        ui
    }

    #[test]
    fn closing_a_tab_shows_a_neighbour_and_the_last_one_leaves_an_empty_workspace() {
        let mut ui = two_tabs();
        let n = ui.docs.len();
        assert!(n >= 2);
        ui.mark_clean();
        ui.request(Request::Close);
        assert_eq!(ui.docs.len(), n - 1);
        assert!(ui.has_document);
        for _ in 0..n {
            ui.perform(Request::Close);
        }
        assert!(!ui.has_document);
        assert_eq!(ui.docs.len(), 1);
        assert!(!ui.is_dirty());
    }

    #[test]
    fn closing_a_tab_with_unsaved_changes_asks_and_only_that_tab_is_affected() {
        let mut ui = two_tabs();
        let n = ui.docs.len();
        ui.mark_clean();
        ui.add_layer(LayerKind::Pixel);
        assert!(ui.is_dirty());
        ui.request(Request::Close);
        assert_eq!(ui.confirm, Some(Request::Close));
        assert_eq!(ui.docs.len(), n, "nothing closed yet");
        ui.confirm = None;
        ui.perform(Request::Close);
        assert_eq!(ui.docs.len(), n - 1);
    }

    #[test]
    fn quitting_visits_every_tab_with_unsaved_changes() {
        let mut ui = two_tabs();
        ui.add_layer(LayerKind::Pixel); // the last tab is dirty
        ui.switch_to(0);
        ui.mark_clean();
        assert!(ui.any_dirty());
        assert!(!ui.is_dirty(), "the open tab is clean");
        ui.request(Request::Quit);
        assert_eq!(ui.confirm, Some(Request::Quit));
        assert!(
            ui.is_dirty(),
            "the question is about the dirty tab, which is now open"
        );
        assert!(!ui.should_close);
        // Discard it: nothing else is unsaved, so the program may close.
        ui.confirm = None;
        ui.mark_clean();
        ui.request(Request::Quit);
        assert!(ui.should_close);
    }

    #[test]
    fn selection_view_and_path_belong_to_their_own_tab() {
        let mut ui = two_tabs();
        let last = ui.docs.len() - 1;
        ui.current_path = Some(PathBuf::from("/tmp/one.nvp"));
        ui.view.zoom = 3.0;
        ui.switch_to(0);
        assert!(ui.current_path.is_none());
        assert_ne!(ui.view.zoom, 3.0);
        ui.switch_to(last);
        assert_eq!(ui.tab_info(last).0, "one.nvp");
        assert_eq!(ui.view.zoom, 3.0);
        assert_eq!(ui.doc.canvas_size(), (200, 80));
    }

    #[test]
    fn tabs_are_sized_to_their_names_and_say_name_zoom_and_unsaved() {
        assert_eq!(tab_width(100.0), 100.0 + TAB_CHROME);
        assert_eq!(
            tab_width(10.0),
            MIN_TAB,
            "never too narrow: the strip scrolls"
        );
        assert_eq!(tab_width(900.0), MAX_TAB, "a long name is cut");
        assert_eq!(tab_label("Logo.nvp", 175, false), "Logo.nvp @ 175%");
        assert_eq!(tab_label("Untitled", 75, true), "Untitled @ 75% *");
        let mut ui = two_tabs();
        ui.view.zoom = 2.0;
        ui.view.ppp = 1.0;
        assert_eq!(ui.tab_zoom_percent(ui.active), 200);
    }

    /// The strip is one fixed height and the open tab stands on its bottom edge, where the
    /// canvas starts.
    #[test]
    fn the_strip_has_a_fixed_height_and_the_open_tab_touches_the_canvas() {
        let mut app = two_tabs();
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut strip = egui::Rect::NOTHING;
        let mut tab = None;
        for _ in 0..2 {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let top = ui.cursor().top();
                bar(ui, &mut app);
                strip = egui::Rect::from_min_max(
                    egui::pos2(0.0, top),
                    egui::pos2(100.0, ui.cursor().top()),
                );
            });
            out.textures_delta.clear();
            if let Some(update) = out.platform_output.accesskit_update {
                for (_, node) in &update.nodes {
                    // egui reports a selected label as toggled on.
                    if node.toggled() == Some(egui::accesskit::Toggled::True)
                        && let Some(b) = node.bounds()
                    {
                        tab = Some(b);
                    }
                }
            }
        }
        assert!((strip.height() - STRIP_HEIGHT).abs() < 0.01, "{strip:?}");
        let tab = tab.expect("the open tab is reported as selected");
        assert!(
            (tab.y1 as f32 - strip.bottom()).abs() < 0.6,
            "{tab:?} against {strip:?}"
        );
        assert!((tab.height() as f32 - TAB_HEIGHT).abs() < 0.6);
    }
}
