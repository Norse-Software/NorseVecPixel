//! The command palette (Ctrl+K by default): one search box over every menu command, every tool
//! and the panels.
//!
//! The menus are written as egui code, so the palette keeps its own table of
//! `(menu path, what it does)`. `api/menucoverage.rs` scans the menu code for labels; the tests
//! here require every palette entry to name a label that is really in a menu (so a renamed
//! menu item cannot leave a stale entry behind) and count how many menu items the palette
//! reaches (a ratchet that may only go up).

use crate::theme::FieldExt as _;
use std::sync::OnceLock;

use crate::app::{Adjust, AdjustKind, FileAction, NewMask, Request, TransformOp, Ui};
use crate::keymap::Action;
use crate::layout::PanelRequest;
use crate::panels::Tab;
use crate::persona::Tool;
use crate::theme::Named;

/// How many recent commands are kept.
pub const RECENT: usize = 10;

/// What an entry does.
#[derive(Clone, Copy)]
pub enum Run {
    /// Something that has a keyboard action (and so a shortcut hint).
    Act(Action),
    /// A plain `Ui` method or flag.
    Do(fn(&mut Ui)),
    /// Show or hide a panel.
    Panel(Tab),
    /// A pixel filter dialog (`nvp_core::filter::KINDS` name).
    Filter(&'static str),
    /// A new adjustment layer (`nvp_core::adjust::KINDS` name).
    Adjust(&'static str),
    /// A new live filter layer.
    Live(&'static str),
}

/// What must be true before the entry can run.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Need {
    Nothing,
    Document,
    Layer,
    Layers2,
    Selection,
    Text,
    Shape,
    Group,
    Mask,
}

impl Need {
    /// Why the entry cannot run now, or `None` if it can.
    pub fn missing(self, ui: &Ui) -> Option<&'static str> {
        if self != Need::Nothing && !ui.has_document {
            return Some("needs an open document");
        }
        let selected = ui.selected.filter(|id| ui.doc.layer(*id).is_some());
        match self {
            Need::Nothing | Need::Document => None,
            Need::Layer => selected.is_none().then_some("select a layer first"),
            Need::Layers2 => (count_selected(ui) < 2).then_some("select two or more layers"),
            Need::Selection => ui
                .doc
                .selection()
                .is_none()
                .then_some("make a selection first"),
            Need::Text => selected
                .is_none_or(|id| ui.doc.text(id).is_none())
                .then_some("select a text layer"),
            Need::Shape => selected
                .is_none_or(|id| ui.doc.vector(id).is_none())
                .then_some("select a shape layer"),
            Need::Group => selected
                .is_none_or(|id| {
                    ui.doc
                        .layer(id)
                        .is_none_or(|l| l.kind != nvp_core::LayerKind::Group)
                })
                .then_some("select a group"),
            Need::Mask => selected
                .is_none_or(|id| ui.doc.mask(id).is_none())
                .then_some("select a layer with a mask"),
        }
    }
}

fn count_selected(ui: &Ui) -> usize {
    usize::from(ui.selected.is_some()) + ui.extra_selected.len()
}

/// One line of the palette.
#[derive(Clone)]
pub struct Entry {
    /// `Menu > Item`, the text that is searched and shown. Also the id kept in the recent list.
    pub path: String,
    pub run: Run,
    pub need: Need,
}

impl Entry {
    /// The part after the last `>`.
    pub fn leaf(&self) -> &str {
        self.path.rsplit('>').next().unwrap_or(&self.path).trim()
    }

    /// The keyboard action behind the entry, if it has one.
    pub fn action(&self) -> Option<Action> {
        match self.run {
            Run::Act(a) => Some(a),
            _ => None,
        }
    }

    pub fn disabled(&self, ui: &Ui) -> Option<&'static str> {
        self.need.missing(ui)
    }
}

fn e(path: &str, need: Need, run: Run) -> Entry {
    Entry {
        path: path.to_string(),
        run,
        need,
    }
}

/// Every command the palette knows, in menu order.
pub fn entries() -> &'static [Entry] {
    static ALL: OnceLock<Vec<Entry>> = OnceLock::new();
    ALL.get_or_init(build)
}

fn build() -> Vec<Entry> {
    use Need::*;
    use Run::{Act, Do};
    let mut v = vec![
        // File
        e("File > New", Nothing, Act(Action::New)),
        e("File > Open…", Nothing, Act(Action::Open)),
        e("File > Close", Document, Act(Action::Close)),
        e("File > Save", Document, Act(Action::Save)),
        e("File > Save As…", Document, Act(Action::SaveAs)),
        e(
            "File > Place Image…",
            Document,
            Do(|u| u.ask_for_path(FileAction::Place)),
        ),
        e(
            "File > Export…",
            Document,
            Do(|u| u.ask_for_path(FileAction::Export)),
        ),
        e(
            "File > Export Artboards…",
            Document,
            Do(|u| {
                if u.has_artboards() {
                    u.ask_for_path(FileAction::ExportArtboards);
                } else {
                    u.message = Some("There are no artboards to export".into());
                }
            }),
        ),
        e(
            "File > Export PDF…",
            Document,
            Do(|u| u.ask_for_path(FileAction::ExportPdf)),
        ),
        e(
            "File > Export Lottie…",
            Document,
            Do(|u| u.ask_for_path(FileAction::ExportLottie)),
        ),
        e(
            "File > Import Lottie…",
            Nothing,
            Do(|u| u.ask_for_path(FileAction::ImportLottie)),
        ),
        e("File > Print…", Document, Act(Action::Print)),
        e(
            "File > Batch Process…",
            Nothing,
            Do(|u| u.macros.batch.open = true),
        ),
        e("File > Preferences…", Nothing, Act(Action::Preferences)),
        e("File > Quit", Nothing, Do(|u| u.request(Request::Quit))),
        // Edit
        e("Edit > Undo", Document, Act(Action::Undo)),
        e("Edit > Redo", Document, Act(Action::Redo)),
        e(
            "Edit > Keyboard Shortcuts…",
            Nothing,
            Do(|u| u.keys_open = true),
        ),
        e(
            "Edit > Customize Toolbar…",
            Nothing,
            Do(|u| u.toolbar_open = true),
        ),
        e("Edit > Select All", Document, Act(Action::SelectAll)),
        e("Edit > Deselect", Document, Act(Action::Deselect)),
        e(
            "Edit > Invert Selection",
            Document,
            Act(Action::InvertSelection),
        ),
        e(
            "Edit > Feather Selection…",
            Selection,
            Do(|u| {
                u.adjust = Some(Adjust {
                    kind: AdjustKind::Feather,
                    amount: 5,
                })
            }),
        ),
        e(
            "Edit > Grow Selection…",
            Selection,
            Do(|u| {
                u.adjust = Some(Adjust {
                    kind: AdjustKind::Grow,
                    amount: 5,
                })
            }),
        ),
        e(
            "Edit > Shrink Selection…",
            Selection,
            Do(|u| {
                u.adjust = Some(Adjust {
                    kind: AdjustKind::Shrink,
                    amount: 5,
                })
            }),
        ),
        e(
            "Edit > Refine Edge…",
            Selection,
            Do(|u| u.select_ui.open_as(crate::selectui::Mode::Refine)),
        ),
        e(
            "Edit > Select and Mask…",
            Selection,
            Act(Action::SelectAndMask),
        ),
        e(
            "Edit > Border Selection…",
            Selection,
            Do(|u| u.select_ui.open_as(crate::selectui::Mode::Border)),
        ),
        e(
            "Edit > Colour Range…",
            Document,
            Do(|u| u.select_ui.open_as(crate::selectui::Mode::ColourRange)),
        ),
        e(
            "Edit > Select by Tone…",
            Document,
            Do(|u| u.select_ui.open_as(crate::selectui::Mode::Tone)),
        ),
        e("Edit > Quick Mask Mode", Document, Act(Action::QuickMask)),
        e(
            "Edit > Fill Selection",
            Document,
            Act(Action::FillSelection),
        ),
        e(
            "Edit > Clear Selection Contents",
            Document,
            Do(|u| u.fill_region(None, true, "Clear selection")),
        ),
        e("Edit > Cut", Layer, Do(|u| u.copy_layers(true))),
        e("Edit > Copy", Layer, Do(|u| u.copy_layers(false))),
        e("Edit > Paste", Document, Do(Ui::paste_from_clipboard)),
        e(
            "Edit > Paste as New Document",
            Nothing,
            Do(Ui::paste_as_new_document),
        ),
        e("Edit > Copy Meme", Document, Do(Ui::copy_meme_notice)),
        // Document
        e(
            "Document > Document Info…",
            Document,
            Do(|u| u.info_dialog = Some(u.doc.info().clone())),
        ),
        e(
            "Document > Data Merge…",
            Document,
            Do(|u| u.merge.open = true),
        ),
        e(
            "Document > Preflight…",
            Document,
            Do(|u| u.flight.preflight_open = true),
        ),
        e(
            "Document > Package…",
            Document,
            Do(|u| u.flight.package_open = true),
        ),
        e(
            "Document > Crop to Selection",
            Selection,
            Do(Ui::crop_to_selection),
        ),
        e(
            "Document > Crop to Aspect Ratio…",
            Document,
            Do(|u| u.ratio_dialog = Some(crate::extraops::RatioDraft::default())),
        ),
        e(
            "Document > Duplicate Artboard",
            Document,
            Do(Ui::duplicate_current_artboard),
        ),
        e(
            "Document > Add Snapshot",
            Document,
            Do(|u| u.take_snapshot("")),
        ),
        e(
            "Document > Resources…",
            Document,
            Do(|u| u.resources.open = true),
        ),
        e(
            "Document > Font Manager…",
            Document,
            Do(|u| u.fontmgr_open = true),
        ),
        e(
            "Document > Snapshots…",
            Document,
            Do(|u| u.snapshots_open = true),
        ),
        e(
            "Document > Layer Comps…",
            Document,
            Do(|u| u.comps_open = true),
        ),
        e("Document > Flatten", Document, Do(Ui::flatten_image)),
        e(
            "Document > Resize Image…",
            Document,
            Do(|u| {
                u.macros.resize_open = true;
                u.macros.resize.how = u.settings.resampling;
            }),
        ),
        e(
            "Document > Colour Mode…",
            Document,
            Do(|u| u.colour_open = true),
        ),
        e(
            "Document > Flip Image Horizontally",
            Document,
            Do(|u| u.flip_image(true)),
        ),
        e(
            "Document > Flip Image Vertically",
            Document,
            Do(|u| u.flip_image(false)),
        ),
        e("Document > Macros…", Nothing, Do(|u| u.macros.open = true)),
        // Text
        e(
            "Text > Insert Table of Contents",
            Document,
            Do(Ui::insert_toc),
        ),
        e("Text > Insert Index", Document, Do(Ui::insert_index)),
        e("Text > Text on Path…", Document, Do(Ui::open_text_path)),
        e(
            "Text > Make Footnote Area",
            Text,
            Do(Ui::toggle_footnote_area),
        ),
        // Pixel
        e(
            "Pixel > New Mask > Add Mask: Reveal All",
            Layer,
            Do(|u| u.add_mask(NewMask::RevealAll)),
        ),
        e(
            "Pixel > New Mask > Add Mask: Hide All",
            Layer,
            Do(|u| u.add_mask(NewMask::HideAll)),
        ),
        e(
            "Pixel > New Mask > Add Mask from Selection",
            Selection,
            Do(|u| {
                if u.selected.is_some() {
                    u.add_mask(NewMask::FromSelection)
                } else {
                    u.message = Some("Select a layer first".into());
                }
            }),
        ),
        e(
            "Pixel > New Mask > Invert Mask",
            Mask,
            Act(Action::InvertMask),
        ),
        e("Pixel > New Mask > Apply Mask", Mask, Do(Ui::apply_mask)),
        e("Pixel > New Mask > Delete Mask", Mask, Do(Ui::delete_mask)),
        // Layer
        e(
            "Layer > New Pixel Layer",
            Document,
            Do(|u| u.add_layer(nvp_core::LayerKind::Pixel)),
        ),
        e(
            "Layer > New Group",
            Document,
            Do(|u| u.add_layer(nvp_core::LayerKind::Group)),
        ),
        e("Layer > AI Image…", Nothing, Do(|u| u.ai.open = true)),
        e(
            "Layer > Duplicate Layer",
            Layer,
            Act(Action::DuplicateLayer),
        ),
        e("Layer > Rename Layer…", Layer, Act(Action::RenameLayer)),
        e(
            "Layer > Arrange > Bring to Front",
            Layer,
            Do(|u| {
                u.arrange_layers(crate::layermenu::Arrange::Front);
            }),
        ),
        e(
            "Layer > Arrange > Bring Forward",
            Layer,
            Do(|u| {
                u.arrange_layers(crate::layermenu::Arrange::Forward);
            }),
        ),
        e(
            "Layer > Arrange > Send Backward",
            Layer,
            Do(|u| {
                u.arrange_layers(crate::layermenu::Arrange::Backward);
            }),
        ),
        e(
            "Layer > Arrange > Send to Back",
            Layer,
            Do(|u| {
                u.arrange_layers(crate::layermenu::Arrange::Back);
            }),
        ),
        e("Layer > Group Selection", Layer, Act(Action::Group)),
        e("Layer > Ungroup", Group, Act(Action::Ungroup)),
        e(
            "Layer > Create Clipping Mask",
            Layer,
            Do(Ui::toggle_clipping),
        ),
        e(
            "Layer > Contour…",
            Shape,
            Do(|u| u.contour_dialog = Some(crate::pathfinderui::ContourDialog::default())),
        ),
        e(
            "Vector > Convert to Curves",
            Text,
            Do(Ui::convert_to_curves_selected),
        ),
        e(
            "Vector > Create Compound",
            Layers2,
            Do(|u| u.combine_shapes(crate::vectorui::CombineOp::Compound)),
        ),
        e(
            "Vector > Release Compound",
            Shape,
            Do(|u| {
                if let Some(id) = u.selected {
                    u.release_compound_message(id);
                }
            }),
        ),
        e(
            "Vector > Expand Stroke",
            Shape,
            Do(Ui::expand_stroke_selected),
        ),
        e(
            "Vector > Expand Appearance",
            Shape,
            Do(Ui::expand_appearance_selected),
        ),
        e(
            "Vector > Simplify > Light",
            Shape,
            Do(|u| u.simplify_preset(nvp_vector::SimplifyPreset::Light)),
        ),
        e(
            "Vector > Simplify > Medium",
            Shape,
            Do(|u| u.simplify_preset(nvp_vector::SimplifyPreset::Medium)),
        ),
        e(
            "Vector > Simplify > Strong",
            Shape,
            Do(|u| u.simplify_preset(nvp_vector::SimplifyPreset::Strong)),
        ),
        e(
            "Vector > Offset Path > Round corners",
            Shape,
            Do(|u| u.offset_with_join(crate::pathopsui::JoinChoice::Round)),
        ),
        e(
            "Vector > Offset Path > Sharp corners",
            Shape,
            Do(|u| u.offset_with_join(crate::pathopsui::JoinChoice::Miter)),
        ),
        e(
            "Vector > Offset Path > Bevelled corners",
            Shape,
            Do(|u| u.offset_with_join(crate::pathopsui::JoinChoice::Bevel)),
        ),
        e(
            "Vector > Offset Path > Copy of Open Path to One Side",
            Shape,
            Do(|u| u.offset_open_one_side(crate::pathopsui::JoinChoice::Round)),
        ),
        e("Vector > Blend…", Layers2, Do(Ui::open_blend_dialog)),
        e(
            "Vector > Repeat > Linear…",
            Shape,
            Do(|u| u.open_repeat_dialog(crate::pathops2ui::RepeatMode::Linear)),
        ),
        e(
            "Vector > Repeat > Radial…",
            Shape,
            Do(|u| u.open_repeat_dialog(crate::pathops2ui::RepeatMode::Radial)),
        ),
        e(
            "Vector > Repeat > Grid…",
            Shape,
            Do(|u| u.open_repeat_dialog(crate::pathops2ui::RepeatMode::Grid)),
        ),
        e(
            "Vector > Repeat > Along Path…",
            Layers2,
            Do(|u| u.open_repeat_dialog(crate::pathops2ui::RepeatMode::AlongPath)),
        ),
        e(
            "Layer > Merge Pictures > HDR Merge…",
            Layers2,
            Do(|u| u.open_merge_dialog(crate::mergepics::Method::Hdr)),
        ),
        e(
            "Layer > Merge Pictures > Focus Stack…",
            Layers2,
            Do(|u| u.open_merge_dialog(crate::mergepics::Method::Focus)),
        ),
        e(
            "Layer > Merge Pictures > Image Stack…",
            Layers2,
            Do(|u| u.open_merge_dialog(crate::mergepics::Method::Stack)),
        ),
        e(
            "Layer > Merge Pictures > Panorama…",
            Layers2,
            Do(|u| u.open_merge_dialog(crate::mergepics::Method::Panorama)),
        ),
        e(
            "Layer > Merge Pictures > Auto-Align Layers…",
            Layers2,
            Do(|u| u.open_merge_dialog(crate::mergepics::Method::Align)),
        ),
        e(
            "Vector > Arrange Along Path…",
            Layers2,
            Do(Ui::open_arrange_dialog),
        ),
        e(
            "Layer > Select Similar Layers > Same Name (without number)",
            Layer,
            Do(|u| {
                u.select_similar(crate::arrangeui::SimilarBy::Name);
            }),
        ),
        e(
            "Layer > Select Similar Layers > Same First Word",
            Layer,
            Do(|u| {
                u.select_similar(crate::arrangeui::SimilarBy::FirstWord);
            }),
        ),
        e(
            "Layer > Select Similar Layers > Same Fill Colour",
            Layer,
            Do(|u| {
                u.select_similar(crate::arrangeui::SimilarBy::Colour);
            }),
        ),
        e(
            "Layer > Select Similar Layers > Same Kind",
            Layer,
            Do(|u| {
                u.select_similar(crate::arrangeui::SimilarBy::Kind);
            }),
        ),
        e(
            "Vector > Average Nodes > Both Axes",
            Shape,
            Do(|u| u.average_selected_nodes(nvp_vector::AverageAxis::Both)),
        ),
        e(
            "Vector > Average Nodes > Horizontal",
            Shape,
            Do(|u| u.average_selected_nodes(nvp_vector::AverageAxis::Horizontal)),
        ),
        e(
            "Vector > Average Nodes > Vertical",
            Shape,
            Do(|u| u.average_selected_nodes(nvp_vector::AverageAxis::Vertical)),
        ),
        e("Layer > Create Symbol", Layer, Do(Ui::create_symbol)),
        e(
            "Layer > Select All Layers",
            Document,
            Do(Ui::select_all_layers),
        ),
        e(
            "Layer > Lock All Layers",
            Document,
            Do(|u| {
                u.lock_all_layers(true);
            }),
        ),
        e(
            "Layer > Unlock All Layers",
            Document,
            Do(|u| {
                u.lock_all_layers(false);
            }),
        ),
        e("Layer > Blend Options…", Layer, Do(Ui::open_blend_options)),
        e("Layer > Layer Effects…", Layer, Do(Ui::open_effects)),
        e("Layer > Fill Layer…", Layer, Do(Ui::open_fill_options)),
        e("Layer > Merge Down", Layer, Act(Action::MergeDown)),
        e(
            "Layer > Merge Selected",
            Layers2,
            Do(|u| {
                u.merge_layers(crate::mergeui::MergeKind::Selected);
            }),
        ),
        e(
            "Layer > Merge Visible",
            Document,
            Do(|u| {
                u.merge_layers(crate::mergeui::MergeKind::Visible);
            }),
        ),
        e("Layer > Stamp Visible", Document, Act(Action::StampVisible)),
        e(
            "Layer > Transform > Free Transform",
            Layer,
            Act(Action::FreeTransform),
        ),
        e(
            "Layer > Transform > Transform Again",
            Layer,
            Act(Action::TransformAgain),
        ),
        e(
            "Layer > Transform > Distort",
            Layer,
            Do(|u| u.start_free_mode(crate::freexf::XfMode::Distort)),
        ),
        e(
            "Layer > Transform > Perspective",
            Layer,
            Do(|u| u.start_free_mode(crate::freexf::XfMode::Perspective)),
        ),
        e(
            "Layer > Transform > Warp",
            Layer,
            Do(|u| u.start_free_mode(crate::freexf::XfMode::Warp)),
        ),
        e(
            "Layer > Transform > Flip Horizontal",
            Layer,
            Do(|u| u.transform_op(TransformOp::FlipHorizontal)),
        ),
        e(
            "Layer > Transform > Flip Vertical",
            Layer,
            Do(|u| u.transform_op(TransformOp::FlipVertical)),
        ),
        e(
            "Layer > Transform > Rotate 90° Clockwise",
            Layer,
            Do(|u| u.transform_op(TransformOp::Rotate(90.0))),
        ),
        e(
            "Layer > Transform > Rotate 180°",
            Layer,
            Do(|u| u.transform_op(TransformOp::Rotate(180.0))),
        ),
        e(
            "Layer > Transform > Reset Transform",
            Layer,
            Do(|u| u.transform_op(TransformOp::Reset)),
        ),
        e(
            "Layer > Transform > Apply Transform",
            Layer,
            Do(Ui::apply_transform),
        ),
        // View
        e("View > Zoom to Fit", Document, Act(Action::FitToWindow)),
        e("View > Actual Size", Document, Act(Action::ActualSize)),
        e("View > Zoom In", Document, Act(Action::ZoomIn)),
        e(
            "View > Zoom to Whole Pixels",
            Document,
            Do(|u| {
                u.zoom_whole_pixels();
            }),
        ),
        e("View > Zoom Out", Document, Act(Action::ZoomOut)),
        e(
            "View > Rotate Clockwise 15°",
            Document,
            Act(Action::RotateRight),
        ),
        e(
            "View > Rotate Counter-clockwise 15°",
            Document,
            Act(Action::RotateLeft),
        ),
        e(
            "View > Reset Rotation",
            Document,
            Act(Action::ResetRotation),
        ),
        e(
            "View > Show or Hide Rulers",
            Document,
            Act(Action::ToggleRulers),
        ),
        e("View > Show Guides", Document, Act(Action::ToggleGuides)),
        e("View > Show Grid", Document, Act(Action::ToggleGrid)),
        e("View > Snapping", Nothing, Act(Action::ToggleSnapping)),
        e(
            "View > Snapping > To equal spacing",
            Nothing,
            Do(|u| {
                let mut aids = u.settings.aids.clone();
                aids.snap.to_spacing = !aids.snap.to_spacing;
                u.apply_aids(aids);
            }),
        ),
        e("View > Toggle UI", Nothing, Act(Action::TogglePanels)),
        e("View > View Mask", Mask, Act(Action::ViewMask)),
        e(
            "View > Outline Mode",
            Document,
            Do(|u| {
                let on = !u.outline_mode;
                u.set_outline_view(on)
            }),
        ),
        e(
            "View > Pixel Preview",
            Document,
            Do(|u| {
                let on = !u.pixel_preview;
                u.set_pixel_preview(on)
            }),
        ),
        e(
            "View > Proof Colours",
            Document,
            Do(crate::modeui::toggle_proof),
        ),
        e(
            "View > Gamut Warning",
            Document,
            Do(crate::modeui::toggle_gamut),
        ),
        // Window
        e("Window > Meme…", Nothing, Do(|u| u.meme.open = true)),
        e(
            "File > Render Queue…",
            Nothing,
            Do(|u| u.render_queue.open = true),
        ),
        e(
            "Window > Plugins…",
            Nothing,
            Do(|u| {
                u.plugins.open = true;
                let dir = u.settings.plugin_dir.clone();
                u.plugins.ensure_loaded(dir.as_deref());
            }),
        ),
        e("Plugins > Scripts…", Nothing, Do(|u| u.scripts.open = true)),
        e(
            "Window > Reset Panel Layout",
            Nothing,
            Do(|u| u.panel_request = Some(PanelRequest::Reset)),
        ),
        e(
            "Window > Workspaces > Reset to Default",
            Nothing,
            Do(Ui::workspace_reset),
        ),
        e(
            "Window > Workspaces > Save Current Layout…",
            Nothing,
            Do(|u| u.workspaces.save_open = true),
        ),
        e(
            "Window > Workspaces > Manage Workspaces…",
            Nothing,
            Do(|u| u.workspaces.open = true),
        ),
        // Help
        e(
            "Help > Help Topics…",
            Nothing,
            Do(|u| u.open_help("getting-started")),
        ),
        e(
            "Help > Help for the Current Tool",
            Nothing,
            Act(Action::Help),
        ),
        e("Help > Welcome Tour…", Nothing, Do(Ui::start_tour)),
        e(
            "Help > Input Monitor…",
            Nothing,
            Do(|u| u.input_monitor_open = true),
        ),
        e(
            "Help > Check for Updates…",
            Nothing,
            Do(|u| u.check_for_updates(None)),
        ),
        e(
            "Help > Report a Problem…",
            Nothing,
            Do(|u| u.open_report(crate::reportui::ReportKind::Problem)),
        ),
        e(
            "Help > Request a Feature…",
            Nothing,
            Do(|u| u.open_report(crate::reportui::ReportKind::Feature)),
        ),
        e(
            "Help > About Norse Vecpixel…",
            Nothing,
            Do(|u| u.about_open = true),
        ),
    ];
    // Window > every panel.
    for tab in Tab::ALL {
        v.push(Entry {
            path: format!("Window > {}", tab.name()),
            run: Run::Panel(tab),
            need: Need::Nothing,
        });
    }
    // Tools.
    for tool in Tool::ALL {
        v.push(Entry {
            path: format!("Tools > {}", tool.label()),
            run: Run::Act(Action::Tool(tool)),
            need: Need::Nothing,
        });
    }
    // Pixel > Filters, New Adjustment Layer, New Live Filter Layer.
    for kind in nvp_core::filter::KINDS {
        let label = nvp_core::Filter::label_of(kind);
        v.push(Entry {
            path: format!("Pixel > Filters > {label}…"),
            run: Run::Filter(kind),
            need: Need::Layer,
        });
        if nvp_core::Filter::default_for(kind).is_some_and(|f| !f.is_cpu_only()) {
            v.push(Entry {
                path: format!("Pixel > New Live Filter Layer > {label}"),
                run: Run::Live(kind),
                need: Need::Document,
            });
        }
    }
    for kind in nvp_core::adjust::KINDS {
        let label = nvp_core::Adjustment::label_of(kind);
        let label = if kind == "lut3d" {
            format!("{label}...")
        } else {
            label.to_string()
        };
        v.push(Entry {
            path: format!("Pixel > New Adjustment Layer > {label}"),
            run: Run::Adjust(kind),
            need: Need::Document,
        });
    }
    v
}

/// Does what the entry says. Returns the reason when it cannot run now.
pub fn run(ui: &mut Ui, entry: &Entry) -> Result<(), &'static str> {
    if let Some(why) = entry.disabled(ui) {
        return Err(why);
    }
    match entry.run {
        Run::Act(a) => ui.run_action(a),
        Run::Do(f) => f(ui),
        Run::Panel(tab) => ui.panel_request = Some(PanelRequest::Toggle(tab)),
        Run::Filter(kind) => ui.filter_dialog = nvp_core::Filter::default_for(kind),
        Run::Adjust(kind) => {
            if kind == "lut3d" {
                ui.ask_for_path(FileAction::LoadLut);
            } else {
                ui.add_adjustment(kind);
            }
        }
        Run::Live(kind) => ui.add_filter(kind),
    }
    Ok(())
}

/// How well `query` matches `path`: `None` for no match. Every word of the query must match,
/// as a part of a word (best), a part of the path, or letters in order (weakest); the last
/// part of the path counts for more.
pub fn score(query: &str, path: &str) -> Option<i32> {
    let q = query.to_lowercase();
    let words: Vec<&str> = q
        .split(|c: char| c.is_whitespace() || c == '>')
        .filter(|w| !w.is_empty())
        .collect();
    if words.is_empty() {
        return Some(0);
    }
    let lower = path.to_lowercase();
    let leaf = lower
        .rsplit('>')
        .next()
        .unwrap_or(&lower)
        .trim()
        .to_string();
    let mut total = 0;
    for w in &words {
        let mut best = 0;
        if let Some(at) = leaf.find(w) {
            let starts_word = at == 0
                || !leaf[..at]
                    .chars()
                    .next_back()
                    .is_some_and(char::is_alphanumeric);
            best = if at == 0 {
                160
            } else if starts_word {
                140
            } else {
                110
            };
        } else if let Some(at) = lower.find(w) {
            let starts_word = at == 0
                || !lower[..at]
                    .chars()
                    .next_back()
                    .is_some_and(char::is_alphanumeric);
            best = if starts_word { 90 } else { 60 };
        } else if let Some(gap) = subsequence_gap(w, &leaf) {
            best = (50 - gap as i32).max(8);
        } else if let Some(gap) = subsequence_gap(w, &lower) {
            best = (25 - gap as i32).max(4);
        }
        if best == 0 {
            return None;
        }
        total += best;
    }
    if leaf == q.trim() {
        total += 100;
    }
    // Shorter paths first among equals.
    Some(total * 4 - (lower.len() as i32).min(3))
}

/// Loose matching of `needle` as letters in order, kept strict so short queries do not match
/// unrelated long paths. Two shapes count: a COMPACT run that starts at the beginning of a
/// word and holds the letters within `needle.len() + 1` extra characters ("blr" in "Blur", "mrgd" in
/// "Merge Down"), or
/// INITIALS, where every letter starts a word ("fs" in "File > Save"). Returns the extra
/// length of the run (0 for initials of adjacent words is not special: initials count their
/// real span, capped), `None` when neither shape fits.
fn subsequence_gap(needle: &str, hay: &str) -> Option<usize> {
    let h: Vec<char> = hay.chars().collect();
    let n: Vec<char> = needle.chars().collect();
    if n.is_empty() {
        return None;
    }
    let word_start = |i: usize| i == 0 || !h[i - 1].is_alphanumeric();
    let mut best: Option<usize> = None;
    // Compact run from a word start.
    for start in 0..h.len() {
        if h[start] != n[0] || !word_start(start) {
            continue;
        }
        let mut at = start;
        let mut ok = true;
        for c in &n[1..] {
            match h[at + 1..].iter().position(|x| x == c) {
                Some(p) => at += p + 1,
                None => {
                    ok = false;
                    break;
                }
            }
        }
        if ok {
            let gap = at + 1 - start - n.len();
            if gap <= n.len() + 1 {
                best = Some(best.map_or(gap, |b| b.min(gap)));
            }
        }
    }
    // Initials: every letter at the start of a later word.
    let mut at = 0;
    let mut all = true;
    for c in &n {
        match (at..h.len()).find(|&i| h[i] == *c && word_start(i)) {
            Some(i) => at = i + 1,
            None => {
                all = false;
                break;
            }
        }
    }
    if all && n.len() >= 2 {
        // Initials are a weaker kind of match than a compact run.
        best = Some(best.map_or(6, |b| b.min(6)));
    }
    best
}

/// A match for the list.
#[derive(Clone)]
pub struct Found {
    pub entry: Entry,
    pub why_not: Option<&'static str>,
}

/// The palette's list for `query`: best match first, or with an empty field the recent
/// commands (newest first) followed by the rest in menu order.
pub fn results(ui: &Ui, query: &str) -> Vec<Found> {
    let all = entries();
    let mut scored: Vec<(i32, usize, &Entry)> = Vec::new();
    for (i, entry) in all.iter().enumerate() {
        let recent_at = ui
            .settings
            .recent_commands
            .iter()
            .position(|r| *r == entry.path);
        if query.trim().is_empty() {
            let rank = recent_at.map_or(0, |p| 1_000_000 - p as i32);
            scored.push((rank, i, entry));
        } else if let Some(s) = score(query, &entry.path) {
            // Recent commands win ties.
            let bonus = recent_at.map_or(0, |p| (RECENT - p.min(RECENT)) as i32);
            scored.push((s + bonus, i, entry));
        }
    }
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored
        .into_iter()
        .map(|(_, _, entry)| Found {
            why_not: entry.disabled(ui),
            entry: entry.clone(),
        })
        .collect()
}

/// The state of the palette window.
#[derive(Default)]
pub struct PaletteState {
    pub open: bool,
    pub query: String,
    pub selected: usize,
    /// True for the first frame: text events that arrived with the opening key are dropped.
    pub fresh: bool,
    /// The selection moved by key this frame, so the list scrolls to it.
    pub moved: bool,
}

impl Ui {
    pub fn open_palette(&mut self) {
        self.cmd_palette.open = true;
        self.cmd_palette.fresh = true;
        self.cmd_palette.query.clear();
        self.cmd_palette.selected = 0;
        self.cmd_palette.moved = true;
    }

    pub fn close_palette(&mut self) {
        self.cmd_palette.open = false;
        self.cmd_palette.query.clear();
    }

    /// Runs a palette entry by its path and remembers it as recent. Used by the window and by
    /// tests; the palette is closed first so a window the command opens is not covered.
    pub fn run_palette_entry(&mut self, path: &str) -> Result<(), String> {
        let entry = entries()
            .iter()
            .find(|e| e.path == path)
            .ok_or_else(|| format!("no palette command {path}"))?
            .clone();
        self.close_palette();
        match run(self, &entry) {
            Ok(()) => {
                self.remember_command(&entry.path);
                Ok(())
            }
            Err(why) => {
                self.message = Some(format!("{}: {why}", entry.leaf()));
                Err(why.to_string())
            }
        }
    }

    fn remember_command(&mut self, path: &str) {
        let list = &mut self.settings.recent_commands;
        list.retain(|p| p != path);
        list.insert(0, path.to_string());
        list.truncate(RECENT);
        self.settings.save(self.settings_file.as_deref());
    }
}

/// The palette window. Runs every frame; draws nothing while closed.
pub fn window(ctx: &egui::Context, app: &mut Ui) {
    if !app.cmd_palette.open {
        return;
    }
    if app.cmd_palette.fresh {
        // The key that opened the palette may have a letter attached: it is not for the box.
        ctx.input_mut(|i| i.events.retain(|e| !matches!(e, egui::Event::Text(_))));
    }
    let toggle = app.keymap.get(Action::CommandPalette).map(|s| s.to_egui());
    let (up, down, enter, esc, toggled) = ctx.input_mut(|i| {
        (
            i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
            i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
            i.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
            i.consume_key(egui::Modifiers::NONE, egui::Key::Escape),
            toggle.is_some_and(|s| i.consume_shortcut(&s)),
        )
    });
    if esc || (toggled && !app.cmd_palette.fresh) {
        app.close_palette();
        return;
    }
    let found = results(app, &app.cmd_palette.query);
    let count = found.len();
    if count > 0 {
        if down {
            app.cmd_palette.selected = (app.cmd_palette.selected + 1) % count;
            app.cmd_palette.moved = true;
        }
        if up {
            app.cmd_palette.selected = (app.cmd_palette.selected + count - 1) % count;
            app.cmd_palette.moved = true;
        }
    }
    app.cmd_palette.selected = app.cmd_palette.selected.min(count.saturating_sub(1));
    let mut chosen: Option<String> = None;
    if enter && let Some(f) = found.get(app.cmd_palette.selected) {
        if let Some(why) = f.why_not {
            app.message = Some(format!("{}: {why}", f.entry.leaf()));
        } else {
            chosen = Some(f.entry.path.clone());
        }
    }
    let area = egui::Area::new(egui::Id::new("command_palette"))
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::CENTER_TOP, [0.0, 70.0])
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_width(540.0);
                let before = app.cmd_palette.query.clone();
                let field = ui
                    .add_field(
                        egui::TextEdit::singleline(&mut app.cmd_palette.query)
                            .hint_text("Type a command, tool or panel")
                            .desired_width(f32::INFINITY),
                    )
                    .named("Command search");
                // The box keeps the keyboard for as long as the palette is open.
                field.request_focus();
                if app.cmd_palette.query != before {
                    app.cmd_palette.selected = 0;
                    app.cmd_palette.moved = true;
                }
                ui.add_space(4.0);
                egui::ScrollArea::vertical()
                    .max_height(360.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        if found.is_empty() {
                            ui.weak("No command matches");
                        }
                        for (i, f) in found.iter().enumerate() {
                            let hint = f
                                .entry
                                .action()
                                .and_then(|a| app.keymap.get(a))
                                .map(|s| s.label())
                                .unwrap_or_default();
                            let mut text = f.entry.path.clone();
                            if let Some(why) = f.why_not {
                                text.push_str(&format!("   ({why})"));
                            }
                            let selected = i == app.cmd_palette.selected;
                            let button = egui::Button::selectable(selected, text)
                                .shortcut_text(hint)
                                .min_size(egui::vec2(ui.available_width(), 0.0));
                            let r = ui.add_enabled(f.why_not.is_none(), button);
                            if selected && app.cmd_palette.moved {
                                r.scroll_to_me(None);
                            }
                            if r.clicked() {
                                chosen = Some(f.entry.path.clone());
                            }
                        }
                    });
            });
        });
    app.cmd_palette.moved = false;
    app.cmd_palette.fresh = false;
    // A click outside closes it.
    let clicked_outside = ctx.input(|i| {
        i.pointer.any_pressed()
            && i.pointer
                .interact_pos()
                .is_some_and(|p| !area.response.rect.contains(p))
    });
    if clicked_outside && chosen.is_none() {
        app.close_palette();
    }
    if let Some(path) = chosen {
        let _ = app.run_palette_entry(&path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn rank(ui: &Ui, q: &str) -> Vec<String> {
        results(ui, q).into_iter().map(|f| f.entry.path).collect()
    }

    #[test]
    fn exact_words_beat_loose_letters_and_leaves_beat_menus() {
        let ui = Ui::demo();
        let r = rank(&ui, "merge down");
        assert_eq!(r[0], "Layer > Merge Down");
        let r = rank(&ui, "mrgd");
        assert!(
            r.iter().take(3).any(|p| p == "Layer > Merge Down"),
            "{:?}",
            &r[..r.len().min(5)]
        );
        // The path words count too: "layer merge" finds the Layer menu's merge items first.
        let r = rank(&ui, "layer merge");
        assert!(r[0].starts_with("Layer > Merge"), "{}", r[0]);
        // No match.
        assert!(rank(&ui, "qqqzzz").is_empty());
        // A tool by name.
        assert_eq!(rank(&ui, "brush")[0], "Tools > Brush");
    }

    #[test]
    fn scoring_is_case_blind_and_needs_every_word() {
        assert!(score("SAVE", "File > Save").is_some());
        assert!(score("save as", "File > Save As…").is_some());
        assert!(score("save zzz", "File > Save As…").is_none());
        assert!(score("", "anything") == Some(0));
        assert!(score("file save", "File > Save").unwrap() > 0);
        assert!(score("sv", "File > Save").is_some(), "letters in order");
        assert!(score("fs", "File > Save").is_some());
        assert!(score("xs", "File > Save").is_none());
        // Letters in order must stay close together or be word initials.
        assert!(
            score("blr", "Pixel > Filters > Gaussian Blur").is_some(),
            "compact"
        );
        assert!(score("blr", "Document > Colour Mode > Bleed settings for Layers").is_none());
        assert!(score("blr", "Layer > New Adjustment Layer > Black and White").is_none());
        assert!(
            score("blr", "Window > Brushes > Library").is_none(),
            "scattered letters"
        );
        assert!(
            score("gb", "Pixel > Filters > Gaussian Blur").is_some(),
            "initials"
        );
        // Word start beats the middle of a word.
        assert!(score("lay", "Layer > New").unwrap() > score("ayer", "Layer > New").unwrap());
    }

    #[test]
    fn an_empty_field_lists_recent_commands_first() {
        let mut ui = Ui::demo();
        ui.settings.recent_commands = vec!["View > Zoom In".into(), "File > Save".into()];
        let r = rank(&ui, "");
        assert_eq!(&r[0], "View > Zoom In");
        assert_eq!(&r[1], "File > Save");
        assert_eq!(r.len(), entries().len());
    }

    #[test]
    fn disabled_entries_say_why() {
        let mut ui = Ui::demo();
        ui.selected = None;
        ui.deselect();
        let found = results(&ui, "merge selected");
        let f = found
            .iter()
            .find(|f| f.entry.path == "Layer > Merge Selected")
            .unwrap();
        assert_eq!(f.why_not, Some("select two or more layers"));
        let f = results(&ui, "feather selection")
            .into_iter()
            .next()
            .unwrap();
        assert_eq!(f.why_not, Some("make a selection first"));
        assert_eq!(
            run(&mut ui, &f.entry),
            Err("make a selection first"),
            "a disabled entry does nothing"
        );
        // Without a document everything but the file and help items is off.
        let mut empty = Ui::demo();
        empty.has_document = false;
        let f = results(&empty, "merge down").into_iter().next().unwrap();
        assert_eq!(f.why_not, Some("needs an open document"));
        let f = results(&empty, "preferences").into_iter().next().unwrap();
        assert_eq!(f.why_not, None);
    }

    #[test]
    fn running_an_entry_does_what_the_menu_does_and_is_remembered() {
        let mut ui = Ui::demo();
        ui.run_palette_entry("Tools > Eraser").unwrap();
        assert_eq!(ui.tool, Tool::Eraser);
        ui.run_palette_entry("Help > Input Monitor…").unwrap();
        assert!(ui.input_monitor_open);
        ui.run_palette_entry("Edit > Keyboard Shortcuts…").unwrap();
        assert!(ui.keys_open);
        let layers = ui.doc.walk().len();
        ui.run_palette_entry("Layer > New Pixel Layer").unwrap();
        assert_eq!(ui.doc.walk().len(), layers + 1);
        ui.run_palette_entry("Edit > Undo").unwrap();
        assert_eq!(ui.doc.walk().len(), layers);
        assert_eq!(ui.settings.recent_commands[0], "Edit > Undo");
        assert_eq!(ui.settings.recent_commands[1], "Layer > New Pixel Layer");
        // The same command again moves to the front without a duplicate.
        ui.run_palette_entry("Tools > Eraser").unwrap();
        assert_eq!(ui.settings.recent_commands[0], "Tools > Eraser");
        assert_eq!(
            ui.settings
                .recent_commands
                .iter()
                .filter(|p| *p == "Tools > Eraser")
                .count(),
            1
        );
        // Ten at most.
        for i in 0..15 {
            ui.remember_command(&format!("x{i}"));
        }
        assert_eq!(ui.settings.recent_commands.len(), RECENT);
        // Unknown and disabled commands are errors, not panics.
        assert!(ui.run_palette_entry("Nope > Nothing").is_err());
        assert!(
            ui.run_palette_entry("Pixel > New Mask > Delete Mask")
                .is_err()
        );
        // Filters and adjustments.
        ui.run_palette_entry("Pixel > New Adjustment Layer > Invert")
            .unwrap();
        ui.select_only(ui.doc.roots()[0]);
        ui.run_palette_entry("Pixel > Filters > Gaussian Blur…")
            .unwrap();
        assert!(ui.filter_dialog.is_some());
    }

    #[test]
    fn the_palette_opens_with_its_key_and_closes_with_escape() {
        let mut ui = Ui::demo();
        ui.run_action(Action::CommandPalette);
        assert!(ui.cmd_palette.open && ui.cmd_palette.fresh);
        ui.run_action(Action::CommandPalette);
        assert!(!ui.cmd_palette.open, "the key toggles");
        assert_eq!(
            ui.keymap.get(Action::CommandPalette),
            Some(crate::keymap::Shortcut::ctrl(egui::Key::K))
        );
    }

    fn pass(ctx: &egui::Context, ui: &mut Ui, events: Vec<egui::Event>) {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 700.0),
            )),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |u| {
            let c = u.ctx().clone();
            crate::app::shortcuts(&c, ui);
            window(&c, ui);
        });
        out.textures_delta.clear();
    }

    fn key(k: egui::Key) -> Vec<egui::Event> {
        vec![egui::Event::Key {
            key: k,
            physical_key: Some(k),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]
    }

    #[test]
    fn typing_goes_to_the_box_not_to_the_text_being_edited() {
        let mut ui = Ui::demo();
        ui.tool = Tool::Text;
        ui.begin_text(None, (10.0, 10.0));
        let before = ui.text_session.as_ref().map(|s| s.data.text.clone());
        let ctx = egui::Context::default();
        ui.open_palette();
        for _ in 0..3 {
            pass(&ctx, &mut ui, vec![]);
        }
        assert!(ctx.text_edit_focused(), "the box has the keyboard");
        pass(&ctx, &mut ui, vec![egui::Event::Text("merge".into())]);
        pass(&ctx, &mut ui, vec![]);
        assert_eq!(ui.cmd_palette.query, "merge");
        assert_eq!(
            ui.text_session.as_ref().map(|s| s.data.text.clone()),
            before,
            "nothing leaked into the text"
        );
        // Down moves, Esc closes.
        pass(&ctx, &mut ui, key(egui::Key::ArrowDown));
        assert_eq!(ui.cmd_palette.selected, 1);
        pass(&ctx, &mut ui, key(egui::Key::Escape));
        assert!(!ui.cmd_palette.open);
        assert!(ui.text_session.is_some(), "the text session survives");
    }

    #[test]
    fn enter_runs_the_selected_entry() {
        let mut ui = Ui::demo();
        let ctx = egui::Context::default();
        ui.open_palette();
        for _ in 0..2 {
            pass(&ctx, &mut ui, vec![]);
        }
        pass(&ctx, &mut ui, vec![egui::Event::Text("eraser".into())]);
        pass(&ctx, &mut ui, vec![]);
        pass(&ctx, &mut ui, key(egui::Key::Enter));
        assert!(!ui.cmd_palette.open);
        assert_eq!(ui.tool, Tool::Eraser);
        assert_eq!(ui.settings.recent_commands[0], "Tools > Eraser");
    }

    #[test]
    fn the_opening_letter_is_not_typed_into_the_box() {
        let mut ui = Ui::demo();
        let ctx = egui::Context::default();
        ui.open_palette();
        pass(&ctx, &mut ui, vec![egui::Event::Text("k".into())]);
        assert!(ui.cmd_palette.query.is_empty());
    }

    #[test]
    fn the_palette_names_its_controls() {
        let mut app = Ui::demo();
        app.open_palette();
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut missing = Vec::new();
        for _ in 0..3 {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(900.0, 900.0),
                    )),
                    ..Default::default()
                },
                |u| window(&u.ctx().clone(), &mut app),
            );
            out.textures_delta.clear();
            if let Some(update) = out.platform_output.accesskit_update {
                missing.clear();
                for (_, node) in &update.nodes {
                    if matches!(
                        node.role(),
                        egui::accesskit::Role::Button
                            | egui::accesskit::Role::TextInput
                            | egui::accesskit::Role::MultilineTextInput
                    ) && node.label().is_none_or(|l| l.trim().is_empty())
                        && node.value().is_none_or(|v| v.is_empty())
                    {
                        missing.push(format!("{:?}", node.role()));
                    }
                }
            }
        }
        assert!(missing.is_empty(), "unnamed: {missing:?}");
    }

    #[test]
    fn paths_are_unique_and_every_leaf_is_a_label_in_a_menu() {
        let mut seen = BTreeSet::new();
        for e in entries() {
            assert!(seen.insert(e.path.clone()), "{} twice", e.path);
            assert!(e.path.contains(" > "), "{}: no menu path", e.path);
        }
        let labels = crate::api::menucoverage::all_menu_labels();
        let mut stale = Vec::new();
        for e in entries() {
            let top = e.path.split(" > ").next().unwrap_or("");
            // Tools and the panel list come from enums, not from literals in the menus.
            if top == "Tools" || matches!(e.run, Run::Panel(_)) {
                continue;
            }
            let leaf = e.leaf().replace("...", "…");
            if !labels.contains(&leaf) {
                stale.push(e.path.clone());
            }
        }
        // These are written with a conditional or built from lists; they are checked by hand.
        let exempt = [
            "Help > Help for the Current Tool",
            "Pixel > New Adjustment Layer > ",
            "View > Show or Hide Rulers",
            "Pixel > Filters > ",
            "Pixel > New Live Filter Layer > ",
        ];
        stale.retain(|p| {
            !exempt
                .iter()
                .any(|x| p.starts_with(x) && x.ends_with(' ') || p == x)
        });
        assert!(
            stale.is_empty(),
            "palette entries without a menu item: {stale:?}"
        );
    }

    /// How many menu items of `menucoverage::MENU_ITEMS` the palette reaches. It may only go
    /// up: a new menu item should be added to `build()` (or be a submenu / a dialog row).
    #[test]
    fn the_palette_reaches_most_menu_items() {
        let reached: BTreeSet<String> = entries()
            .iter()
            .map(|e| e.leaf().replace("...", "…"))
            .collect();
        let total = crate::api::menucoverage::menu_item_labels().len();
        let hit = crate::api::menucoverage::menu_item_labels()
            .iter()
            .filter(|l| reached.contains(&l.replace("...", "…")))
            .count();
        assert!(
            hit >= 100,
            "the palette reaches {hit} of {total} menu items; add the new ones to palette::build"
        );
    }

    #[test]
    fn the_palette_and_help_have_keys_that_can_be_changed() {
        let mut k = crate::keymap::Keymap::default();
        assert!(k.get(Action::Help).is_some());
        k.set(
            Action::CommandPalette,
            Some(crate::keymap::Shortcut::ctrl_shift(egui::Key::P)),
        );
        let back = crate::keymap::Keymap::parse(&k.to_text());
        assert_eq!(back, k);
    }
}
