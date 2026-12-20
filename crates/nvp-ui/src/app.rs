use crate::theme::FieldExt as _;
use std::path::PathBuf;

use eframe::egui_wgpu;
use egui_dock::{DockArea, DockState};
use nvp_core::{
    AddAdjustmentLayer, AddFilterLayer, AddLayer, Adjustment, ApplyMask, Document, DuplicateLayer,
    Filter, History, LayerId, LayerKind, LayerMask, MaskRecorder, MoveLayer, SelectOp, SetMask,
    SetMaskEnabled, SetSelection, StrokeRecorder, TiledMask,
};
use nvp_gpu::{Compositor, Presenter};
use nvp_raster::{Brush, StrokePath};

use crate::canvas::{self, View, ViewCmd};
use crate::filebrowser::{FileBrowser, Mode, Outcome};
use crate::guardio;
use crate::isolate::Picture;
use crate::layout::{self, PanelRequest};
use crate::panels::{PanelViewer, Tab};
use crate::persona::{Persona, Tool};
use crate::recent::Recent;
use crate::swatches::Swatches;
use crate::theme::Named;
use crate::{menus, theme};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum MarqueeShape {
    #[default]
    Rectangle,
    Ellipse,
}

/// A marquee drag in progress, in document pixels.
#[derive(Clone, Copy, Debug)]
pub struct MarqueeDrag {
    pub start: (f32, f32),
    pub current: (f32, f32),
}

/// What a file dialog is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileAction {
    /// Replace the document with an image.
    Open,
    /// Add an image as a new layer.
    Place,
    Export,
    /// Save every artboard as its own picture.
    ExportArtboards,
    /// Write every page as a PDF.
    ExportPdf,
    /// Write the document to a `.nvp` file.
    Save,
    /// Choose an ICC profile file for exporting.
    ProfileFile,
    /// Choose an ICC profile for the monitor, the print profile or the proof (`Ui::profile_for`).
    ColourProfile,
    /// Add the brushes of a `.nvpbrush` file to the library.
    ImportBrushes,
    /// Write brushes to a `.nvpbrush` file.
    ExportBrushes,
    /// Use a picture as the dab shape of the live brush.
    BrushTip,
    /// Use a picture as the second (dual) tip of the live brush.
    DualTip,
    /// Use a picture as the texture of the live brush.
    BrushTexture,
    /// Choose a folder for a setting (see `Ui::folder_target`).
    PickFolder,
    /// Read a palette file (hex list or PNG strip) as the document palette.
    LoadPalette,
    /// Write the document palette to a file.
    SavePalette,
    /// Add a macro file to the library.
    ImportMacro,
    /// Choose a workflow file for an AI service (ComfyUI).
    AiWorkflow,
    /// Add a picture to the pattern library.
    AddPattern,
    /// Write a macro to a file.
    ExportMacro,
    /// Add a picture or `.nvp` file as a smart object.
    PlaceSmart,
    /// Replace the contents of the selected smart object (`Ui::smart`).
    ReplaceSmart,
    /// Write the contents of the selected smart object to a file.
    ExportSmart,
    /// Choose a `.cube` look-up table for a new adjustment layer.
    LoadLut,
    /// Choose a sound file for the timeline.
    ImportAudio,
    /// Open a Lottie JSON animation as a new document.
    ImportLottie,
    /// Write the document as a Lottie JSON animation.
    ExportLottie,
    /// Export the animated meme for a share target (`memeanimshare`).
    MemeAnimated,
    /// Choose the picture of a template setting (`animtemplates::State::picture_for`).
    TemplatePicture,
    /// Save the document as an animation template file.
    SaveTemplate,
    /// Add a template file to the person's templates.
    ImportTemplate,
    /// Read a keyboard shortcut set from a file.
    ImportShortcuts,
    /// Write the keyboard shortcut set to a file.
    ExportShortcuts,
    /// Read a CSV, TSV or JSON file as the data of a data merge.
    LoadData,
}

/// Which setting a chosen folder goes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FolderTarget {
    Open,
    Save,
    /// Adds a folder with brushes.
    Brushes,
    /// Adds a folder with fonts.
    Fonts,
    /// The folder exports are written to (kept in the document's export setup).
    Export,
    /// The same, and then the export of that scope runs (Export Everything without a folder).
    ExportThen(crate::exportui::Scope),
    /// The folder of pictures a batch reads.
    BatchInput,
    /// The folder a batch writes to.
    BatchOutput,
    /// The folder the plugins are in.
    Plugins,
    /// The folder a PNG sequence of the timeline is written to (then the export runs).
    AnimFrames,
    /// The folder the render queue writes new jobs to.
    RenderQueue,
    /// The folder a data merge writes its files to.
    MergeOut,
    /// The folder a package is made in.
    Package,
}

impl FileAction {
    fn title(self) -> &'static str {
        match self {
            FileAction::Open => "Open",
            FileAction::Save => "Save as",
            FileAction::Place => "Place image",
            FileAction::Export => "Export",
            FileAction::ExportArtboards => "Export artboards",
            FileAction::ExportPdf => "Export PDF",
            FileAction::ProfileFile => "Choose colour profile",
            FileAction::ColourProfile => "Choose colour profile",
            FileAction::ImportBrushes => "Import brushes",
            FileAction::ExportBrushes => "Export brushes",
            FileAction::BrushTip => "Choose a picture for the brush shape",
            FileAction::DualTip => "Choose a picture for the second brush shape",
            FileAction::BrushTexture => "Choose a picture for the brush texture",
            FileAction::PickFolder => "Choose a folder",
            FileAction::LoadPalette => "Open palette",
            FileAction::SavePalette => "Save palette",
            FileAction::ImportMacro => "Import macro",
            FileAction::AiWorkflow => "Choose a workflow file",
            FileAction::LoadData => "Choose a data file",
            FileAction::AddPattern => "Choose a picture for the pattern library",
            FileAction::ExportMacro => "Export macro",
            FileAction::PlaceSmart => "Place as smart object",
            FileAction::ReplaceSmart => "Replace contents",
            FileAction::ExportSmart => "Export contents",
            FileAction::LoadLut => "Choose a look-up table",
            FileAction::ImportAudio => "Add sound to the timeline",
            FileAction::ImportLottie => "Import Lottie animation",
            FileAction::ExportLottie => "Export Lottie animation",
            FileAction::MemeAnimated => "Export animated meme",
            FileAction::TemplatePicture => "Choose a picture for the template",
            FileAction::SaveTemplate => "Save as template",
            FileAction::ImportTemplate => "Import template",
            FileAction::ImportShortcuts => "Import shortcuts",
            FileAction::ExportShortcuts => "Export shortcuts",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdjustKind {
    Feather,
    Grow,
    Shrink,
}

impl AdjustKind {
    fn title(self) -> &'static str {
        match self {
            AdjustKind::Feather => "Feather selection",
            AdjustKind::Grow => "Grow selection",
            AdjustKind::Shrink => "Shrink selection",
        }
    }
}

/// The "amount in pixels" prompt for feather / grow / shrink.
pub struct Adjust {
    pub kind: AdjustKind,
    pub amount: i32,
}

/// Something that replaces or closes the document, and so needs the "unsaved changes" check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    New,
    /// Show the Open dialog.
    Open,
    /// Open this file (from the recent list).
    OpenPath(PathBuf),
    /// Close the document and go to the empty workspace.
    Close,
    Quit,
}

/// A brush stroke in progress (painted live, recorded for undo when the mouse is released).
pub struct ActiveStroke {
    pub rec: StrokeRecorder,
    pub path: StrokePath,
}

/// A brush stroke on a layer mask in progress.
pub struct ActiveMaskStroke {
    pub rec: MaskRecorder,
    pub path: StrokePath,
    /// The mask value painted towards (0 hides, 255 reveals).
    pub value: u8,
}

/// Quick operations on the selected layer's transform.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TransformOp {
    FlipHorizontal,
    FlipVertical,
    /// Clockwise, in degrees, around the centre of the content.
    Rotate(f32),
    Reset,
}

/// What a new layer mask starts as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NewMask {
    RevealAll,
    HideAll,
    FromSelection,
}

/// All program state that does not belong in the document.
pub struct Ui {
    pub doc: Document,
    pub history: History,
    pub selected: Option<LayerId>,
    pub persona: Persona,
    /// The playhead, playback and timeline state of the Effects persona (see `animui`).
    pub anim: crate::animui::AnimState,
    pub tool: Tool,
    pub view: View,
    pub show_ui: bool,
    /// The part of the canvas no floating card covers (floating layout; `None` = the whole
    /// canvas). The view fits and centres the page in it and the rulers sit at its edges.
    pub canvas_free: Option<egui::Rect>,
    pub layer_counter: u32,
    pub gpu_label: String,
    /// The graphics adapter for Help > Report a Problem (name, driver, backend).
    pub gpu_report: crate::reportui::GpuInfo,
    /// The program's graphics device, for exports composed on the card (`None` headless).
    pub gpu_share: Option<crate::renderqueue::GpuShare>,
    /// Video and sequence exports of the timeline (see `renderqueue`).
    pub render_queue: crate::renderqueue::RenderQueue,
    /// Decoded sound files of the timeline (see `audioui`).
    pub audio_cache: crate::audioui::AudioCache,
    /// Sound playback following the playhead (see `audioplay`).
    pub audio_player: crate::audioplay::Player,
    /// Frames of the timeline kept on the card for smooth playback (see `ramprev`).
    pub ram_preview: crate::ramprev::RamPreview,
    /// Help > Report a Problem / Request a Feature: the report window.
    pub report: crate::reportui::State,
    /// The longest side of a texture the GPU can make (8192 until it is known), and whether the
    /// canvas is longer than that, and how many layers were left out for the same reason.
    pub gpu_max_side: u32,
    pub gpu_too_big: bool,
    /// How much smaller the picture on the GPU is than the canvas (1 unless the canvas is longer
    /// than a texture can be).
    pub proxy_scale: f32,
    pub gpu_skipped_layers: usize,
    /// What the layer textures hold on the GPU now, and whether the shown layers alone are over
    /// the limit (set after each compose).
    pub gpu_texture_bytes: u64,
    pub gpu_over_budget: bool,
    pub brush: Brush,
    pub stroke: Option<ActiveStroke>,
    /// The number of undo steps before the stroke in progress made steps of its own to get
    /// ready (a new layer to paint on, room on the layer: `canvas::make_paint_room`); the
    /// stroke's step takes those steps in.
    pub paint_room: Option<usize>,
    /// The layer selected before the stroke in progress made a new layer to paint on
    /// (`paintlayer`): selected again when the stroke paints nothing and the layer goes.
    pub paint_made_layer: Option<Option<LayerId>>,
    /// Layers that paint was put on because the selected layer could not take it, with the
    /// layer selected before (`paintlayer`): Undo selects that one again, Redo the new one.
    pub paint_layers: Vec<(LayerId, Option<LayerId>)>,
    /// Pictures placed in this session (File > Place, drops, pastes): the Move tool's Vector
    /// focus picks them by a click even when they fill the whole page.
    pub placed_pictures: std::collections::HashSet<LayerId>,
    pub mask_stroke: Option<ActiveMaskStroke>,
    /// An adjustment being edited with sliders: the layer and its settings before the edit,
    /// so the whole drag becomes one undo step.
    pub adj_edit: Option<(LayerId, Adjustment)>,
    /// The Layer Effects window, and the effects a drag started from (see `effectsui`).
    pub fx_open: bool,
    /// The Text on Path window, a live edit under way, the shapes picked in it, and when the
    /// texts that follow a shape were last brought in step (see `textpathui`).
    pub tp_open: bool,
    pub tp_edit: Option<crate::textpathui::PathEdit>,
    pub tp_pick: Option<LayerId>,
    pub tp_pick_fill: Option<LayerId>,
    pub path_synced: Option<(u64, u64)>,
    /// The Blend Options window and the (fill opacity, blend ranges) a drag started from.
    pub blend_open: bool,
    /// The Develop window for a camera RAW file (see `rawui.rs`).
    pub develop: Option<Box<crate::rawui::DevelopDialog>>,
    /// The Fill Layer window, the fill a drag started from, and the pattern library.
    pub fill_open: bool,
    /// Agent control (MCP): server, requests, transaction, log.
    pub api: crate::api::ApiState,
    pub fill_edit: Option<(LayerId, nvp_core::FillData)>,
    /// A gradient handle being dragged on the canvas: the fill layer and which handle.
    pub fill_grad_drag: Option<(LayerId, usize)>,
    /// A Lens Flare layer whose light is being dragged with the Move tool (`flarehandle`).
    pub flare_drag: Option<LayerId>,
    /// Gradient presets (built-in and the user's own).
    pub gradient_presets: crate::gradientui::GradientLib,
    pub patterns: crate::fillui::PatternLib,
    pub blend_edit: Option<(LayerId, f32, Option<nvp_core::BlendIf>)>,
    pub fx_edit: Option<(LayerId, Option<nvp_core::LayerEffects>)>,
    /// Look of the next vector shape.
    pub vector_style: crate::vectorui::VectorStyle,
    pub shape_kind: crate::vectorui::ShapeKind,
    pub shape_corner: f32,
    pub shape_sides: u32,
    pub star_ratio: f32,
    pub shape_drag: Option<((f32, f32), (f32, f32))>,
    /// A new text frame being dragged out (canvas corners), and the handle of the open frame being dragged.
    pub frame_drag: Option<((f32, f32), (f32, f32))>,
    pub frame_handle: Option<usize>,
    /// The frame whose out-port was clicked: the next click on a frame links to it, a drag makes
    /// a new linked frame.
    pub link_pending: Option<nvp_core::LayerId>,
    /// A text wrap margin being dragged: the layer and its setting before the drag.
    pub wrap_edit: Option<(nvp_core::LayerId, Option<nvp_core::TextWrap>)>,
    /// What the pictures of text frames were last drawn around (see `resync_wrapped_text`).
    /// A picture frame change that is under way, a drag with the Picture Frame tool and a new
    /// frame being dragged out.
    pub image_edit: Option<crate::imageframeui::ImageEdit>,
    pub image_drag: Option<crate::imageframeui::ImageDrag>,
    /// The Table tool: the selected cells, a change under way, a drag, the cell text window and
    /// the size of the next new table (rows, columns).
    pub table_sel: Option<crate::tableui::TableSel>,
    pub table_edit: Option<crate::tableui::TableEdit>,
    pub table_drag: Option<crate::tableui::TableDrag>,
    pub table_cell_edit: Option<(nvp_core::LayerId, usize, usize)>,
    pub new_table: (usize, usize),
    /// The change under way was started by an options bar field.
    pub image_widget_edit: bool,
    pub image_new: Option<((f32, f32), (f32, f32))>,
    pub wrap_sigs: std::collections::HashMap<nvp_core::LayerId, u64>,
    pub wrap_synced: Option<(u64, u64)>,
    /// Draws sharper pictures of text, tables and frames shown larger (`sharpui.rs`).
    pub(crate) sharp_painter: Option<std::sync::Arc<crate::sharpui::FontPainter>>,
    pub pen: Option<crate::vectorui::PenState>,
    pub node_sel: Option<crate::vectorui::NodeSel>,
    pub node_dragging: bool,
    /// More selected nodes of the shape `node_multi_for` ((path, node) pairs; the active node
    /// `node_sel` is one of them). Only valid while that shape is the selected layer.
    pub node_multi: Vec<(usize, usize)>,
    pub node_multi_for: Option<nvp_core::LayerId>,
    /// The rubber band being dragged in the Node tool, in screen points.
    pub node_band: Option<(egui::Pos2, egui::Pos2)>,
    /// The Shape Builder tool's regions and drag.
    pub builder: crate::builderui::BuilderState,
    pub path_tool: crate::pathtool::PathToolState,
    pub contour_dialog: Option<crate::pathfinderui::ContourDialog>,
    /// Knife, Scissors, Blend and Repeat (pathops2ui.rs).
    pub pathops2: crate::pathops2ui::State,
    /// The Merge Pictures window and its running job (mergepics.rs).
    pub pic_merge: crate::mergepics::State,
    /// The Arrange Along Path window and its preview (arrangeui.rs).
    pub arrange: Option<crate::arrangeui::Session>,
    /// The Meme window and the person's meme templates (`memeui.rs`).
    pub meme: crate::memeui::State,
    /// The template gallery and settings form (`animtemplates.rs`).
    pub anim_templates: crate::animtemplates::State,
    /// The Quick Selection tool (quickselui.rs).
    pub quick_sel: crate::quickselui::QuickSelState,
    /// Settings of the Node tool's Simplify and Offset buttons.
    pub node_opts: crate::vectorui::NodeOpts,
    pub grad_drag: Option<(crate::vectorui::GradTarget, crate::vectorui::GradHandle)>,
    /// The symbol being edited (its master shown, its instances hidden).
    pub symbol_edit: Option<crate::symbolsui::SymbolEdit>,
    /// The symbol selected in the Symbols panel.
    pub symbol_sel: Option<u32>,
    /// The Layers panel's find box and colour-tag filter.
    pub layer_filter: String,
    pub layer_filter_tag: Option<u8>,
    /// The selected artboard (an index into `doc.artboards()`).
    pub artboard_sel: Option<usize>,
    /// Margins and bleed being edited in the Pages panel: page, margins, bleed.
    pub page_draft: Option<(usize, [u32; 4], u32)>,
    pub artboard_drag: Option<crate::artboards::ArtboardDrag>,
    /// Size offered for the next artboard added from the panel.
    pub new_artboard: (u32, u32),
    /// Moving an artboard's X/Y in the panel takes its layers along.
    pub artboard_move_content: bool,
    /// While an artboard is being committed: the canvas size shapes are drawn for (the canvas
    /// is about to grow).
    pub(crate) bake_canvas: Option<(u32, u32)>,
    /// An artboard whose own edges must not be snapped to (it is the one being dragged).
    pub(crate) snap_skip_artboard: Option<usize>,
    /// Lines the current drag snapped to (cleared every frame, drawn over the canvas).
    pub snap_hits: crate::snap::Hits,
    pub(crate) snap_cache: Option<(u64, Vec<LayerId>, crate::snap::Targets)>,
    /// A guide being dragged out of a ruler or moved.
    pub guide_drag: Option<crate::rulers::GuideDrag>,
    /// The "Add Guide" dialog: horizontal?, position.
    pub guide_dialog: Option<(bool, f32)>,
    /// Snap lines for the Move tool, made when the drag starts.
    pub move_snap: Option<crate::snap::Targets>,
    /// The box around everything being moved when the drag started (canvas pixels).
    pub move_box: Option<nvp_core::Rect>,
    pub eyedropper: crate::eyedropper::Eyedropper,
    /// The graphics tablet pen (see `tablet.rs`).
    pub stylus: crate::tablet::PenState,
    /// Smooths the pen's positions and pressure while it draws (`pensmooth`).
    pub pen_filter: crate::pensmooth::PenFilter,
    /// What the tablet pad's rings and strips did last (`padmap`).
    pub pad_mapper: crate::padmap::PadMapper,
    /// The fingers on the canvas (`touchgest`), and whether a gesture of several owns it.
    pub touch: crate::touchgest::TouchTracker,
    pub touch_gesture: bool,
    /// Where the last brush, eraser or pencil stroke ended: Shift+click draws a straight line
    /// from there (`shiftline`).
    pub line_from: Option<crate::shiftline::LineFrom>,
    /// The keyboard shortcuts and the action whose new shortcut the editor is waiting for.
    pub keymap: crate::keymap::Keymap,
    pub keymap_file: Option<PathBuf>,
    pub key_record: Option<crate::keymap::Action>,
    pub keys_open: bool,
    pub toolbar_open: bool,
    /// The command palette (Ctrl+K).
    pub cmd_palette: crate::palette::PaletteState,
    /// Help Topics and the welcome tour.
    pub help: crate::helpui::HelpState,
    /// Saved workspaces and their windows.
    pub workspaces: crate::workspaces::WorkspaceState,
    /// The panel layout as of the last frame (CBOR), for saving it in a workspace.
    pub dock_bytes: Option<Vec<u8>>,
    /// A panel layout to put on screen next frame (a workspace being switched to).
    pub dock_restore: Option<Vec<u8>>,
    /// A tool being dragged in the tool column or in the toolbar window.
    pub tool_drag: Option<Tool>,
    /// Pictures of the recent documents (made when the start screen first needs them).
    pub recent_thumbs: Option<crate::thumbs::Thumbs>,
    /// The colour panels: what they edit, how they look, the recent colours and the palette.
    pub color_target: crate::colorui::ColorTarget,
    pub color_mode: crate::colorui::ColorMode,
    pub color_model: crate::colorui::ColorModel,
    pub recent_colours: Vec<[u8; 3]>,
    pub pending_recent: Option<[u8; 3]>,
    /// A text colour being picked in the options bar without a text session: the layer and the
    /// history length right after its live undo step (the step is made again on each change).
    pub(crate) text_colour_step: Option<(LayerId, usize)>,
    /// Redrawing the text being edited while a control is dragged (see `textui::TextRedraw`).
    pub(crate) text_redraw: crate::textui::TextRedraw,
    pub palette: String,
    pub swatch_search: String,
    /// What the pen connection said (for the Input Monitor).
    pub pen_status: String,
    /// The screens the Wayland connection announces, the size of the window's screen and the
    /// desktop, for the pen mapping hint (`penmap`).
    pub pen_outputs: Vec<crate::penmap::Output>,
    pub pen_screen: Option<(f32, f32)>,
    pub pen_desktop: crate::penmap::Desktop,
    /// Selected layers besides `selected` (see `selection.rs`).
    pub extra_selected: Vec<LayerId>,
    pub(crate) extra_for: Option<LayerId>,
    /// The rubber band of the Move tool, in canvas pixels (start, current).
    pub rubber: Option<((f32, f32), (f32, f32))>,
    /// Other layers moving along with the one being dragged, with their transforms at the start.
    pub move_group: Vec<(LayerId, nvp_core::Transform)>,
    /// Freehand points of the Pencil tool while it is drawing (canvas pixels).
    pub pencil: Option<Vec<(f32, f32)>>,
    /// The pen's pressure at each point of `pencil` (1 for a mouse).
    pub pencil_pressure: Vec<f32>,
    /// The Pencil stroke started with Shift+click: its first piece is a straight line.
    pub pencil_line: bool,
    /// Radius of the Corner tool, in canvas pixels.
    pub corner_radius: f32,
    pub vector_edit: Vec<crate::vectorui::VectorEdit>,
    /// A Move tool drag in progress.
    pub move_drag: Option<crate::mover::MoveDrag>,
    /// The turn cursor (and, while turning, the angle) the Move tool or Free Transform shows at
    /// the pointer this frame; cleared at the start of every canvas frame.
    pub rotate_hint: Option<crate::xfbox::RotateHint>,
    /// Turning the view by hand: R or Shift+Space held while dragging (`viewspin`).
    pub view_spin: Option<crate::viewspin::Spin>,
    /// The installed fonts (loaded in the background), the text being edited, the style new text
    /// starts with, and the families used last.
    pub fonts: crate::textui::Fonts,
    pub text_session: Option<crate::textui::TextSession>,
    /// The big Text window stays shut while text is typed on the canvas (a press or drag with
    /// the Text tool, a double-click on text); it opens when asked for (options bar, Text menu).
    pub text_window_hidden: bool,
    pub text_defaults: nvp_core::TextData,
    /// The group of rarer settings open in the Text window (not saved).
    pub text_tab: crate::textui::TextTab,
    pub recent_fonts: Vec<String>,
    /// How often each font was used, most used first (kept in `fonts.txt`).
    pub font_stats: Vec<(String, u32)>,
    /// Font names drawn in their own fonts for the font list.
    pub font_previews: crate::textui::FontPreviews,
    /// The Text Styles panel's state.
    pub style_panel: crate::stylesui::StylePanel,
    /// The tool whose long description is showing (middle-click on its button).
    pub tool_help: Option<Tool>,
    /// What to do once the document has been saved: set when the user answers "Save" to the
    /// unsaved-changes question.
    pub after_save: Option<Request>,
    /// Settings kept between runs (interface scale, which file dialog), and where they are saved.
    pub settings: crate::settings::Settings,
    pub settings_file: Option<PathBuf>,
    /// Use the system's file dialog (through the desktop portal) instead of the built-in one.
    pub use_portal: bool,
    /// The system dialog that is open: what it is for, and where its answer will come.
    pub portal_wait: Option<(
        FileAction,
        std::sync::mpsc::Receiver<crate::portal::Outcome>,
    )>,
    pub egui_ctx: Option<egui::Context>,
    /// How strokes are laid out and shaped (spacing, variation, dab picture); `brush` holds the
    /// rest. Together they are the live brush.
    pub brush_style: nvp_raster::BrushStyle,
    /// Symmetry painting (a view setting of the canvas, not part of the brush); the centre is
    /// the canvas middle until `symmetry_centre_set`.
    pub symmetry: nvp_raster::Symmetry,
    pub symmetry_centre_set: bool,
    /// The symmetry centre is being dragged.
    pub symmetry_drag: bool,
    /// What a mixer brush that is not cleaned carries into the next stroke.
    pub mixer_carry: Option<nvp_raster::MixState>,
    /// What the Palette panel remembers (selected swatch, dither settings).
    pub indexed: crate::indexedui::IndexedUi,
    /// Pixel-perfect strokes for the Brush and Eraser (no L-shaped corners; session setting).
    pub pixel_perfect: bool,
    /// The last dab brush of the stroke in progress (pressure applied), for its release.
    pub last_dab: Option<nvp_raster::Brush>,
    pub brush_lib: crate::brushlib::BrushLibrary,
    /// The library brush the live brush was picked from (None for the startup brush).
    pub brush_origin: Option<crate::brushlib::BrushRef>,
    /// The brushes of the brush tools that do not hold the live brush now (`toolbrush.rs`).
    pub tool_brushes: crate::toolbrush::ToolBrushes,
    pub brush_dialog: Option<crate::brushui::BrushDialog>,
    pub brush_filter: String,
    pub brush_category: Option<String>,
    pub brush_previews: crate::brushui::Previews,
    pub brush_export_scope: crate::brushui::ExportScope,
    /// The New Document dialog while it is open, and the user's saved sizes.
    pub new_dialog: Option<crate::newdoc::NewDocDialog>,
    pub user_presets: crate::newdoc::UserPresets,
    /// A Window menu request for the panel arrangement, and which panels are showing now.
    pub panel_request: Option<PanelRequest>,
    /// The export setup being edited (kept until the pointer and keyboard are free), and the
    /// epoch of the document it belongs to.
    pub export_draft: Option<(u64, nvp_core::ExportSetup)>,
    pub selected_slice: Option<u32>,
    pub slice_drag: Option<crate::exportui::SliceDrag>,
    /// An export waiting for the GPU (made in `VecpixelApp`).
    pub export_request: Option<crate::exportui::Scope>,
    pub open_panels: Vec<Tab>,
    /// Small picture of the composited document for the Navigator, and the revision it shows.
    pub navigator: Option<(u64, egui::TextureHandle, (u32, u32))>,
    pub navigator_seen: Option<std::time::Instant>,
    pub navigator_updated: Option<std::time::Instant>,
    /// Still the empty document the program started with (nothing opened or created yet).
    pub pristine: bool,
    /// Show the selected layer's mask as a grey picture instead of the document.
    pub view_mask: bool,
    /// Viewing aids for shapes: outline mode, pixel preview, the isolated group. Not saved,
    /// not undoable.
    pub outline_mode: bool,
    pub pixel_preview: bool,
    pub isolated_group: Option<LayerId>,
    /// Clone/heal: the layer and point (in the layer's own pixels) to copy from, the offset from
    /// the pointer to it once painting began, and whether it stays between strokes.
    pub clone_source: Option<(LayerId, (f32, f32))>,
    pub clone_offset: Option<(f32, f32)>,
    pub clone_aligned: bool,
    /// Dodge, burn, sponge, smudge, blur and sharpen: the shared settings (the tool comes from
    /// `tool`) and what a smudge stroke carries.
    pub retouch: nvp_raster::Retouch,
    pub retouch_carry: nvp_raster::Carry,
    /// Liquify: the session not yet recorded as an undo step, the brush mode and the density.
    pub liquify: Option<crate::liquifyui::LiquifySession>,
    pub liquify_mode: nvp_raster::LiquifyMode,
    pub liquify_density: f32,
    /// Patch tool: mode, settings and the gesture in progress.
    pub patch: crate::patchui::PatchState,
    /// The Crop tool's rectangle and the drag changing it.
    pub crop: Option<crate::crop::CropBox>,
    pub crop_drag: Option<crate::crop::CropDrag>,
    /// A control point of a warp being dragged (Perspective and Mesh Warp tools).
    pub warp_drag: Option<crate::warpui::WarpDrag>,
    /// Columns and rows of a new mesh warp.
    pub mesh_size: (u32, u32),
    /// The Filter menu dialog: the filter and settings that will be applied to the layer.
    pub filter_dialog: Option<Filter>,
    /// The radius the Layer > Frequency Separation menu item will use, in pixels.
    pub freq_radius: f32,
    /// Histogram of the composited picture and the document revision it was made for.
    pub histogram: Option<(u64, nvp_raster::Histogram)>,
    /// When the Histogram panel was last drawn; the picture is only read back while it is open.
    pub histogram_seen: Option<std::time::Instant>,
    pub histogram_updated: Option<std::time::Instant>,
    /// Channel the Histogram panel plots: 0..=3 = red, green, blue, luminosity; 4 = all colours.
    pub histogram_channel: usize,
    /// Which curve the Curves editor shows: 0 = RGB, 1..=3 = red, green, blue.
    pub curve_channel: usize,
    /// Which tone range the Color Balance sliders edit: 0 = shadows, 1 = midtones, 2 = highlights.
    pub balance_tone: usize,
    /// A transform being typed or dragged in the Transform panel: layer and the value before.
    pub xform_edit: Option<(LayerId, nvp_core::Transform)>,
    /// The Move tool picks the layer under the pointer instead of using the selected one.
    pub auto_select: bool,
    /// What the Move tool picks under the pointer in the Vector persona (the other personas
    /// always pick any layer). Not saved: it starts as `MoveFocus::Vector` each session.
    pub move_focus: crate::mover::MoveFocus,
    /// Esc was pressed this frame and nothing that owns Esc (a text field, a popup, a dialog)
    /// had it: after the tools had their go (`Ui::finish_escape`), the Move tool comes back.
    pub escape_pending: bool,
    /// Content box of a layer for the transform handles, with the revision it was computed at.
    pub content_cache: Option<(u64, LayerId, Option<nvp_core::Rect>)>,
    /// The same for a live filter being edited.
    pub filter_edit: Option<(LayerId, Filter)>,
    /// Painting goes to the selected layer's mask instead of its pixels.
    pub edit_mask: bool,
    /// Layer being renamed in the Layers panel, with the text typed so far.
    pub renaming: Option<(LayerId, String)>,
    pub marquee_shape: MarqueeShape,
    pub marquee_drag: Option<MarqueeDrag>,
    /// A selection outline being dragged, and Transform Selection mode (`selmove.rs`).
    pub sel_move: Option<crate::selmove::SelMove>,
    pub sel_xf: Option<crate::selmove::SelXf>,
    /// Free Transform in progress (`freexf.rs`), the last one committed (Transform Again), and
    /// the box around a multi-layer selection cached per revision.
    pub free_xf: Option<crate::freexf::FreeXf>,
    /// The document was unchanged when the Free Transform session started (so Cancel can
    /// make it unchanged again after the live preview bumped the revision).
    pub free_xf_was_clean: bool,
    pub last_xf: Option<crate::freexf::LastXf>,
    pub(crate) xf_box_cache: Option<(u64, Vec<LayerId>, Option<nvp_core::Rect>)>,
    /// Lasso path in progress, in document pixels.
    pub lasso_points: Vec<(f32, f32)>,
    /// How the loop being drawn combines with the selection: the keys held when it started.
    pub lasso_op: nvp_core::SelectOp,
    pub adjust: Option<Adjust>,
    /// Magic wand / bucket fill: allowed colour difference per channel, and whether only
    /// connected pixels count.
    pub wand_tolerance: u8,
    pub wand_contiguous: bool,
    /// Outline of the selection as image-pixel line segments, with the selection revision it
    /// was computed for.
    pub outline_cache: (u64, Vec<[f32; 4]>),
    /// File the document was last opened from or saved to.
    pub current_path: Option<PathBuf>,
    /// `Document::revision` at the last save or open; differs when there are unsaved changes.
    pub saved_revision: u64,
    /// A destructive request waiting for the user to confirm discarding unsaved changes.
    pub confirm: Option<Request>,
    /// Things an import could not carry over, shown once after opening the file.
    pub import_notes: Vec<String>,
    /// True when `import_notes` came from an export (the dialog then says so).
    pub notes_from_export: bool,
    pub should_close: bool,
    /// The open file dialog, and what it is for.
    pub dialog: Option<(FileAction, FileBrowser)>,
    /// Folder of the last file chosen, where the next dialog starts.
    pub last_dir: Option<PathBuf>,
    /// Choices for exporting; kept for the session.
    pub export_options: nvp_io::ExportOptions,
    /// What the SVG writer does (File > Export to a .svg file asks for these).
    pub svg_options: nvp_io::svg_shapes::SvgOptions,
    /// A path chosen for export, waiting for the user to confirm the options.
    pub export_dialog: Option<PathBuf>,
    /// The state of the export window: size, background, presets, the size estimate.
    pub export_ui: crate::exportdialog::ExportUi,
    /// The PDF options window is open for this file; what it was last set to.
    pub pdf_dialog: Option<PathBuf>,
    /// The Document Info window: the title and author being edited.
    pub info_dialog: Option<nvp_core::DocInfo>,
    /// The table of contents settings window: the layer and the settings being edited.
    pub toc_dialog: Option<(nvp_core::LayerId, nvp_core::TocSettings)>,
    /// What a "page of" field refers to, as typed in the Text window.
    pub field_target: String,
    /// Recovery copies of unsaved work.
    pub autosave: crate::recovery::Autosave,
    pub recovery_id: u32,
    /// Autosave of the open document to its own file (the switch in the menu bar).
    pub doc_autosave: crate::docsave::DocAutosave,
    /// This document's tab number and the smart object it holds the contents of (per document).
    pub smart_tab: crate::smartui::TabLink,
    /// Smart object state that is not per document.
    pub smart: crate::smartui::SmartState,
    /// Documents a crash left behind, offered at start.
    pub recovery_dialog: Option<Vec<crate::recovery::RecoveryItem>>,
    /// Files the last run died while opening (the crash journal of `nvp-guard`), offered at start.
    pub crashed_imports: Option<Vec<crate::guardio::CrashedImport>>,
    /// A file from the lasting problem list that someone is opening: waits for the person's answer.
    pub known_problem: Option<PathBuf>,
    /// The file the person chose to open anyway (the next open of it skips the warning once).
    pub problem_ok: Option<PathBuf>,
    /// A file being read in the background for File > Open (`open_in_background`).
    pub opening: Option<OpenJob>,
    /// The "Import PDF" window (which pages of a PDF with several to take).
    pub pdf_ask: Option<crate::pdfimportui::PdfAsk>,
    /// How the next PDF opened or placed is read (pages, resolution); the agent API and the
    /// Import PDF window set it.
    pub pdf_next: nvp_io::pdf_import::PdfOptions,
    /// Files being placed in the background (`placement.rs`).
    pub placing: Option<crate::placement::PlaceJob>,
    /// Place files in the background (File > Place, drops, pasted files). Set by the window;
    /// tests, headless runs and the agent API place at once.
    pub place_async: bool,
    /// The Preferences window is open.
    pub prefs_open: bool,
    /// What Copy took: the marker text it put on the system clipboard, and the layers.
    pub layer_clip: Option<(String, nvp_core::Clip)>,
    pub clip_serial: u32,
    /// The document state (`epoch`) the layers were copied in, and how many times they have
    /// been pasted back into it.
    pub clip_epoch: u64,
    pub clip_pastes: u32,
    /// The last copy was of pixels inside a selection (Cut then clears them).
    pub selection_clip_made: bool,
    /// The system clipboard's picture tools (none in tests and headless runs), a read in
    /// progress, and the hash of the picture the last Copy put there.
    pub clip_backend: std::sync::Arc<dyn crate::sysclip::ClipBackend>,
    /// Set by the wgpu callbacks when the graphics device (or the window surface, for good) is
    /// lost, or the card runs out of memory (`gpulost.rs`).
    pub gpu_watch: std::sync::Arc<crate::gpulost::GpuWatch>,
    /// Some once a lost device has been handled: no GPU work any more, the window closes.
    pub gpu_lost: Option<crate::gpulost::LostState>,
    /// The end of the run keeps this run's recovery copies (after a lost device or a crash).
    pub keep_recovery: bool,
    /// How the person is told about a lost device (silent in tests and headless runs).
    pub gpu_notifier: crate::gpulost::Notifier,
    pub clip_job: Option<crate::sysclip::ClipJob>,
    pub clip_image_hash: Option<u64>,
    /// The Input Monitor window and what it has seen.
    pub input_monitor_open: bool,
    pub about_open: bool,
    /// Help > Check for Updates: the update job of the About window's card.
    pub update: crate::updateui::UpdateState,
    /// The Colour Mode window.
    pub colour_open: bool,
    /// Which profile the file being chosen is for.
    pub profile_for: Option<crate::modeui::ProfileFor>,
    /// The monitor profile, when one is in use.
    pub monitor_icc: Option<nvp_core::IccData>,
    /// Exposure in stops for looking at a floating-point (HDR) document; not saved.
    pub hdr_ev: f32,
    /// The space the next floating-point file opened or placed is read in (an agent's
    /// `input_space`); `None` = the preference (`Settings::float_input`). Used once.
    pub float_input_once: Option<nvp_core::WorkingSpace>,
    /// Colour Mode window: a new working space converts the pixels (else reinterprets them).
    pub scene_convert: bool,
    pub about_tab: crate::aboutui::AboutTab,
    pub input_log: crate::inputmon::InputLog,
    /// The snapshot that needs its small picture made.
    pub snapshot_thumb_request: Option<u32>,
    /// The pictures of the snapshots as textures (cleared when the document changes).
    pub snapshot_textures: std::collections::HashMap<u32, egui::TextureHandle>,
    /// What the folder being chosen is for.
    pub folder_target: Option<FolderTarget>,
    /// The Font Manager window.
    pub fontmgr_open: bool,
    pub fontmgr_filter: crate::fontmgrui::FontFilter,
    pub fontmgr_search: String,
    pub fontmgr_selected: Option<String>,
    /// The Snapshots window.
    pub snapshots_open: bool,
    /// The Crop to Aspect Ratio window (`extraops::ratio_window`).
    pub ratio_dialog: Option<crate::extraops::RatioDraft>,
    pub comps_open: bool,
    /// Recolour Artwork window.
    pub recolour: crate::colourbookui::RecolourState,
    /// A single colour channel shown as grey (0 red, 1 green, 2 blue); view only.
    pub channel_view: Option<u8>,
    pub channels_ui: crate::channelsui::State,
    /// Quick mask mode (the selection shown as a red overlay and painted with the brush).
    pub quick_mask: Option<crate::selectui::QuickMask>,
    /// The Select and Mask session, while that mode is on (`selmask.rs`).
    pub sel_mask: Option<crate::selmask::Session>,
    /// Quick mask shows the areas that are NOT selected in red ("protected areas").
    pub quick_protect: bool,
    /// A quick mask stroke that ends where it started also fills its inside (`quickloop.rs`).
    pub quick_loop_fill: bool,
    /// The Selection Tools window (refine edge, border, colour range, tone).
    pub select_ui: crate::selectui::State,
    pub comp_name: String,
    /// Macros, the Resize window and batch processing.
    pub macros: crate::macrosui::State,
    /// The Print window.
    pub print: crate::printui::State,
    /// The plugins and their windows.
    pub plugins: crate::pluginsui::State,
    /// Scripts: the Scripts window, the saved scripts and a script being run.
    pub scripts: crate::scriptui::State,
    /// The AI image window, its key store and its network sender.
    pub ai: crate::aiui::State,
    pub ai_services: crate::aiui::Services,
    /// The Resources window.
    pub resources: crate::resourcesui::State,
    pub snapshot_name: String,
    pub snapshot_rename: Option<(u32, String)>,
    /// The graphics adapters of this machine: name and kind (for the Preferences window).
    pub adapters: Vec<(String, String)>,
    /// Which page of the Preferences window shows.
    pub prefs_page: usize,
    /// The page row being dragged in the Pages panel.
    pub page_drag: Option<usize>,
    /// The note typed in the Text window, before it is inserted as a footnote.
    pub note_text: String,
    /// The index settings window: the layer and the settings being edited.
    pub index_dialog: Option<(nvp_core::LayerId, nvp_core::IndexSettings)>,
    pub pdf_options: nvp_pdf::PdfOptions,
    /// The last preflight of the Export PDF window: document revision, the options it was made
    /// for, and what it found (recomputed when either changes).
    pub pdf_check: Option<(u64, nvp_pdf::PdfOptions, Vec<nvp_pdf::Issue>)>,
    /// The data merge: the loaded table and the export settings.
    pub merge: crate::datamergeui::MergeState,
    /// The preflight window and the package window.
    pub flight: crate::flightui::FlightState,
    /// False in the empty workspace shown when the start-up dialog is cancelled: there is no
    /// page, nothing can be drawn or saved, and a document is made with New or by opening or
    /// dropping a file.
    pub has_document: bool,
    /// A press on a row of the Layers panel: a click when released in place, a drag of the
    /// layer once the pointer moved a few points.
    pub layer_drag: Option<crate::panels::LayerPress>,
    /// Layers whose own effects are folded away in the Layers panel (not saved).
    pub fx_collapsed: std::collections::HashSet<LayerId>,
    /// Every open document (the one in the `Ui` fields has `saved: None`) and which it is.
    pub docs: Vec<crate::tabs::TabSlot>,
    pub active: usize,
    /// Bumped whenever another document takes the place of the open one.
    pub epoch: u64,
    /// The unsaved changes were asked about (or there are none) before the New Document dialog
    /// was opened.
    pub new_confirmed: bool,
    /// The open export options dialog is for saving every artboard.
    pub export_all_artboards: bool,
    /// The extension of the format last chosen in the Export window: the next File > Export
    /// suggests a name with it (not always `.png`).
    pub export_ext: Option<&'static str>,
    pub recent: Recent,
    pub swatches: Swatches,
    /// A confirmed file action waiting to be carried out.
    pub pending_file: Option<(FileAction, PathBuf)>,
    /// One-line feedback shown in the status bar. It goes away by itself after a while
    /// (`statusmsg.rs`); code just sets it.
    pub message: Option<String>,
    /// Which message the status bar shows and since when (for letting it expire).
    pub(crate) message_since: Option<crate::statusmsg::Shown>,
}

impl Ui {
    pub(crate) fn new() -> Self {
        let mut doc = Document::new(2480, 3508, 300.0); // A4 @ 300 dpi
        // The start layer is part of the initial state and cannot be undone away.
        let _ = doc.add_layer(None, "Background", LayerKind::Pixel);
        let selected = doc.roots().first().copied();
        Self {
            doc,
            history: History::new(),
            selected,
            persona: Persona::default(),
            anim: Default::default(),
            tool: Tool::Brush,
            view: View::default(),
            show_ui: true,
            canvas_free: None,
            layer_counter: 1,
            gpu_label: String::new(),
            gpu_report: Default::default(),
            gpu_share: None,
            render_queue: Default::default(),
            audio_cache: Default::default(),
            audio_player: Default::default(),
            ram_preview: Default::default(),
            report: Default::default(),
            gpu_max_side: 8192,
            gpu_too_big: false,
            proxy_scale: 1.0,
            gpu_skipped_layers: 0,
            gpu_texture_bytes: 0,
            gpu_over_budget: false,
            brush: Brush::default(),
            stroke: None,
            paint_room: None,
            paint_made_layer: None,
            paint_layers: Vec::new(),
            placed_pictures: std::collections::HashSet::new(),
            mask_stroke: None,
            adj_edit: None,
            fx_open: false,
            tp_open: false,
            tp_edit: None,
            tp_pick: None,
            tp_pick_fill: None,
            path_synced: None,
            blend_open: false,
            develop: None,
            fill_open: false,
            api: Default::default(),
            fill_edit: None,
            fill_grad_drag: None,
            flare_drag: None,
            gradient_presets: Default::default(),
            patterns: Default::default(),
            blend_edit: None,
            fx_edit: None,
            vector_style: Default::default(),
            shape_kind: Default::default(),
            shape_corner: 24.0,
            shape_sides: 5,
            star_ratio: 0.5,
            shape_drag: None,
            frame_drag: None,
            frame_handle: None,
            link_pending: None,
            wrap_edit: None,
            image_edit: None,
            image_drag: None,
            table_sel: None,
            table_edit: None,
            table_drag: None,
            table_cell_edit: None,
            new_table: (4, 3),
            image_widget_edit: false,
            image_new: None,
            wrap_sigs: std::collections::HashMap::new(),
            wrap_synced: None,
            sharp_painter: None,
            pen: None,
            node_sel: None,
            node_dragging: false,
            node_multi: Vec::new(),
            node_multi_for: None,
            node_band: None,
            builder: Default::default(),
            path_tool: Default::default(),
            contour_dialog: None,
            pathops2: Default::default(),
            arrange: None,
            pic_merge: Default::default(),
            meme: Default::default(),
            anim_templates: Default::default(),
            quick_sel: Default::default(),
            node_opts: crate::vectorui::NodeOpts::default(),
            grad_drag: None,
            symbol_edit: None,
            symbol_sel: None,
            layer_filter: String::new(),
            layer_filter_tag: None,
            artboard_sel: None,
            page_draft: None,
            artboard_drag: None,
            new_artboard: (1080, 1080),
            artboard_move_content: true,
            bake_canvas: None,
            snap_skip_artboard: None,
            snap_hits: Default::default(),
            snap_cache: None,
            guide_drag: None,
            guide_dialog: None,
            move_snap: None,
            move_box: None,
            eyedropper: Default::default(),
            stylus: Default::default(),
            pen_filter: Default::default(),
            pad_mapper: Default::default(),
            touch: Default::default(),
            touch_gesture: false,
            line_from: None,
            keymap: Default::default(),
            keymap_file: None,
            key_record: None,
            keys_open: false,
            toolbar_open: false,
            cmd_palette: Default::default(),
            help: Default::default(),
            workspaces: Default::default(),
            dock_bytes: None,
            dock_restore: None,
            tool_drag: None,
            recent_thumbs: None,
            color_target: Default::default(),
            color_mode: Default::default(),
            color_model: Default::default(),
            recent_colours: Vec::new(),
            pending_recent: None,
            text_colour_step: None,
            text_redraw: Default::default(),
            palette: "Colors".into(),
            swatch_search: String::new(),
            pen_status: "not started".into(),
            pen_outputs: Vec::new(),
            pen_screen: None,
            pen_desktop: crate::penmap::Desktop::from_env(),
            extra_selected: Vec::new(),
            extra_for: None,
            rubber: None,
            move_group: Vec::new(),
            pencil: None,
            pencil_pressure: Vec::new(),
            pencil_line: false,
            corner_radius: 24.0,
            vector_edit: Vec::new(),
            move_drag: None,
            rotate_hint: None,
            view_spin: None,
            fonts: std::sync::Arc::new(std::sync::OnceLock::new()),
            text_session: None,
            text_window_hidden: false,
            text_defaults: nvp_core::TextData::default(),
            text_tab: Default::default(),
            recent_fonts: Vec::new(),
            font_stats: Vec::new(),
            font_previews: Default::default(),
            style_panel: Default::default(),
            tool_help: None,
            after_save: None,
            settings: crate::settings::Settings::default(),
            settings_file: None,
            use_portal: false,
            portal_wait: None,
            egui_ctx: None,
            brush_style: nvp_raster::BrushStyle::default(),
            symmetry: nvp_raster::Symmetry::default(),
            symmetry_centre_set: false,
            symmetry_drag: false,
            mixer_carry: None,
            indexed: Default::default(),
            pixel_perfect: false,
            last_dab: None,
            brush_lib: crate::brushlib::BrushLibrary::load(None),
            brush_origin: None,
            tool_brushes: Default::default(),
            brush_dialog: None,
            brush_filter: String::new(),
            brush_category: None,
            brush_previews: crate::brushui::Previews::default(),
            brush_export_scope: crate::brushui::ExportScope::default(),
            new_dialog: None,
            user_presets: crate::newdoc::UserPresets::load(None),
            panel_request: None,
            export_draft: None,
            selected_slice: None,
            slice_drag: None,
            export_request: None,
            open_panels: Vec::new(),
            navigator: None,
            navigator_seen: None,
            navigator_updated: None,
            pristine: true,
            view_mask: false,
            outline_mode: false,
            pixel_preview: false,
            isolated_group: None,
            clone_source: None,
            clone_offset: None,
            clone_aligned: true,
            retouch: nvp_raster::Retouch::default(),
            retouch_carry: nvp_raster::Carry::default(),
            liquify: None,
            liquify_mode: nvp_raster::LiquifyMode::Push,
            liquify_density: 0.5,
            patch: Default::default(),
            crop: None,
            crop_drag: None,
            warp_drag: None,
            mesh_size: (4, 4),
            filter_dialog: None,
            freq_radius: 6.0,
            histogram: None,
            histogram_seen: None,
            histogram_updated: None,
            histogram_channel: 4,
            curve_channel: 0,
            balance_tone: 1,
            xform_edit: None,
            auto_select: true,
            move_focus: crate::mover::MoveFocus::Vector,
            escape_pending: false,
            content_cache: None,
            filter_edit: None,
            edit_mask: false,
            renaming: None,
            marquee_shape: MarqueeShape::default(),
            marquee_drag: None,
            sel_move: None,
            sel_xf: None,
            free_xf: None,
            free_xf_was_clean: false,
            last_xf: None,
            xf_box_cache: None,
            lasso_points: Vec::new(),
            lasso_op: nvp_core::SelectOp::Replace,
            adjust: None,
            wand_tolerance: 32,
            wand_contiguous: true,
            outline_cache: (u64::MAX, Vec::new()),
            current_path: None,
            saved_revision: 0,
            confirm: None,
            import_notes: Vec::new(),
            notes_from_export: false,
            should_close: false,
            dialog: None,
            last_dir: None,
            export_options: nvp_io::ExportOptions::default(),
            svg_options: nvp_io::svg_shapes::SvgOptions::default(),
            export_dialog: None,
            export_ui: Default::default(),
            pdf_dialog: None,
            info_dialog: None,
            toc_dialog: None,
            field_target: String::new(),
            autosave: crate::recovery::Autosave::default(),
            recovery_id: 0,
            doc_autosave: Default::default(),
            smart_tab: Default::default(),
            smart: Default::default(),
            recovery_dialog: None,
            crashed_imports: None,
            known_problem: None,
            problem_ok: None,
            opening: None,
            pdf_ask: None,
            pdf_next: nvp_io::pdf_import::PdfOptions::default(),
            placing: None,
            place_async: false,
            prefs_open: false,
            layer_clip: None,
            clip_serial: 0,
            clip_epoch: u64::MAX,
            clip_pastes: 0,
            selection_clip_made: false,
            clip_backend: std::sync::Arc::new(crate::sysclip::NoClipboard),
            gpu_watch: std::sync::Arc::default(),
            gpu_lost: None,
            keep_recovery: false,
            gpu_notifier: crate::gpulost::silent(),
            clip_job: None,
            clip_image_hash: None,
            input_monitor_open: false,
            about_open: false,
            update: Default::default(),
            colour_open: false,
            profile_for: None,
            monitor_icc: None,
            hdr_ev: 0.0,
            float_input_once: None,
            scene_convert: true,
            about_tab: Default::default(),
            input_log: Default::default(),
            snapshot_thumb_request: None,
            snapshot_textures: std::collections::HashMap::new(),
            folder_target: None,
            fontmgr_open: false,
            fontmgr_filter: Default::default(),
            fontmgr_search: String::new(),
            fontmgr_selected: None,
            snapshots_open: false,
            ratio_dialog: None,
            comps_open: false,
            recolour: Default::default(),
            channel_view: None,
            channels_ui: Default::default(),
            quick_mask: None,
            sel_mask: None,
            quick_protect: false,
            quick_loop_fill: true,
            select_ui: Default::default(),
            comp_name: String::new(),
            macros: Default::default(),
            print: Default::default(),
            plugins: Default::default(),
            scripts: Default::default(),
            ai: Default::default(),
            ai_services: Default::default(),
            resources: Default::default(),
            snapshot_name: String::new(),
            snapshot_rename: None,
            adapters: Vec::new(),
            prefs_page: 0,
            page_drag: None,
            note_text: String::new(),
            index_dialog: None,
            pdf_options: nvp_pdf::PdfOptions::default(),
            pdf_check: None,
            merge: Default::default(),
            flight: Default::default(),
            has_document: true,
            layer_drag: None,
            fx_collapsed: std::collections::HashSet::new(),
            docs: vec![crate::tabs::TabSlot::default()],
            active: 0,
            epoch: 0,
            new_confirmed: false,
            export_all_artboards: false,
            export_ext: None,
            recent: Recent::load(None),
            swatches: Swatches::in_memory(),
            pending_file: None,
            message: None,
            message_since: None,
        }
    }

    /// The selected layer if painting currently goes to its mask (and it can take it).
    pub fn editable_mask_layer(&self) -> Option<LayerId> {
        let id = self.selected?;
        let layer = self.doc.layer(id)?;
        (self.edit_mask && self.doc.mask(id).is_some() && !layer.locked).then_some(id)
    }

    /// Adds a mask to the selected layer (replacing an existing one).
    pub fn add_mask(&mut self, kind: NewMask) {
        let Some(id) = self.selected else { return };
        let Some(layer) = self.doc.layer(id) else {
            return;
        };
        if !matches!(
            layer.kind,
            LayerKind::Pixel
                | LayerKind::Embedded
                | LayerKind::Group
                | LayerKind::Adjustment
                | LayerKind::LiveFilter
                | LayerKind::Fill
        ) {
            self.message = Some(
                "Only pixel layers, smart objects, fill layers, groups, adjustment layers and filter layers can have masks"
                    .into(),
            );
            return;
        }
        let (w, h) = self.doc.canvas_size();
        let (mask, label) = match kind {
            NewMask::RevealAll => (LayerMask::reveal_all(w, h), "Add mask (reveal all)"),
            NewMask::HideAll => (LayerMask::hide_all(w, h), "Add mask (hide all)"),
            NewMask::FromSelection => match self.doc.selection() {
                Some(sel) => (LayerMask::from_selection(sel), "Add mask from selection"),
                None => {
                    self.message = Some("Make a selection first".into());
                    return;
                }
            },
        };
        self.exec(SetMask::new(label, id, Some(mask)));
        self.edit_mask = true;
    }

    pub fn delete_mask(&mut self) {
        if let Some(id) = self.selected.filter(|&id| self.doc.mask(id).is_some()) {
            self.exec(SetMask::new("Delete mask", id, None));
            self.edit_mask = false;
        }
    }

    /// Bakes the selected pixel layer's mask into its pixels.
    pub fn apply_mask(&mut self) {
        let Some(id) = self.selected else { return };
        let is_pixel = self
            .doc
            .layer(id)
            .is_some_and(|l| l.kind == LayerKind::Pixel);
        if !is_pixel || self.doc.mask(id).is_none() {
            self.message = Some("Applying works on a pixel layer that has a mask".into());
            return;
        }
        self.exec(ApplyMask::new(id));
        self.edit_mask = false;
    }

    /// Invert Mask (Ctrl+I): what the selected layer's mask shows it hides and the other way
    /// round. Without a mask nothing happens and the status line says so.
    pub fn invert_mask(&mut self) {
        let Some(id) = self.selected else {
            self.message = Some("Select a layer with a mask to invert it".into());
            return;
        };
        if let Some(mut mask) = self.doc.mask(id).cloned() {
            mask.invert();
            self.exec(SetMask::new("Invert mask", id, Some(mask)));
        } else {
            self.message = Some("The selected layer has no mask to invert".into());
        }
    }

    pub fn toggle_mask_enabled(&mut self) {
        let Some(id) = self.selected else { return };
        if self.doc.mask(id).is_some()
            && let Some(layer) = self.doc.layer(id)
        {
            self.exec(SetMaskEnabled::new(id, !layer.mask_enabled));
        }
    }

    /// The selected layer if it is a visible, unlocked pixel layer (the one tools may edit).
    /// The area a layer's content covers, for drawing transform handles. Cached per document
    /// revision because finding it scans the layer's tiles.
    pub fn content_rect_cached(&mut self, id: LayerId) -> Option<nvp_core::Rect> {
        if let Some(d) = &self.move_drag
            && d.layer == id
        {
            return Some(d.content);
        }
        let rev = self.doc.revision();
        if let Some((r, l, rect)) = self.content_cache
            && r == rev
            && l == id
        {
            return rect;
        }
        let rect = self.doc.content_rect(id);
        self.content_cache = Some((rev, id, rect));
        rect
    }

    /// Applies a quick transform operation to the selected layer as one undo step.
    pub fn transform_op(&mut self, op: TransformOp) {
        use nvp_core::{Transform, transform::edit};
        let Some(id) = self.selected else { return };
        let Some(layer) = self.doc.layer(id) else {
            return;
        };
        if matches!(layer.kind, LayerKind::Adjustment | LayerKind::LiveFilter) {
            self.message = Some("Adjustment and filter layers cannot be transformed".into());
            return;
        }
        if layer.locked {
            self.message = Some("The layer is locked".into());
            return;
        }
        let t = layer.transform;
        let Some(content) = self.content_rect_cached(id) else {
            self.message = Some("The layer has no content to transform".into());
            return;
        };
        let new = match op {
            TransformOp::FlipHorizontal => edit::flipped(t, content, true),
            TransformOp::FlipVertical => edit::flipped(t, content, false),
            TransformOp::Rotate(degrees) => {
                let center = t.apply(content.center());
                t.then(Transform::rotate_about(degrees, center))
            }
            TransformOp::Reset => Transform::IDENTITY,
        };
        if new != t {
            self.exec_transform(id, new);
        }
    }

    /// Bakes the selected pixel layer's transform into its pixels.
    pub fn apply_transform(&mut self) {
        let Some(id) = self.selected else { return };
        let Some(layer) = self.doc.layer(id) else {
            return;
        };
        if layer.kind == LayerKind::Embedded {
            self.message = Some(
                "A smart object keeps its transform: rasterise it (Layer > Smart Object) to apply it"
                    .into(),
            );
            return;
        }
        if layer.kind != LayerKind::Pixel {
            self.message = Some("Only pixel layers can have their transform applied".into());
            return;
        }
        if layer.locked {
            self.message = Some("The layer is locked".into());
            return;
        }
        if layer.transform.is_identity() {
            return;
        }
        if self.bake_own_transform(id) {
            self.message = Some("Transform applied".into());
        }
    }

    /// Resamples a pixel layer's own transform into its pixels (one undo step). Fails, with a
    /// message, when a group around the layer is transformed too: that part cannot be baked.
    fn bake_own_transform(&mut self, id: LayerId) -> bool {
        // A smart object becomes a pixel layer holding its contents first.
        self.rasterise_smart(id);
        if self.doc.warp(id).is_some() {
            self.apply_warp(id);
        }
        if self.doc.text(id).is_some() {
            // Baking changes the picture, so the text could no longer be re-rendered from it.
            self.rasterise_text(id);
        }
        if self.doc.vector(id).is_some() {
            self.rasterise_vector(id);
        }
        if self.doc.imageframe(id).is_some() {
            self.rasterise_image_frame(id);
        }
        if self.doc.table(id).is_some() {
            self.rasterise_table(id);
        }
        let Some(layer) = self.doc.layer(id) else {
            return false;
        };
        let t = layer.transform;
        let parents_plain = layer
            .parent
            .is_none_or(|p| self.doc.effective_transform(p).is_identity());
        if !parents_plain {
            self.message = Some(
                "A group around this layer is moved or scaled: reset the group's transform first"
                    .into(),
            );
            return false;
        }
        let Some(img) = self.doc.pixels(id) else {
            return false;
        };
        let (w, h) = self.doc.canvas_size();
        let pixels = nvp_raster::bake_transform_with_in(
            img,
            t,
            w,
            h,
            self.settings.resampling,
            self.doc.blend_space(),
        );
        let mask = self
            .doc
            .mask(id)
            .map(|m| nvp_raster::bake_mask_transform(m, t, w, h));
        self.exec(nvp_core::BakeTransform::new(id, pixels, mask));
        true
    }

    /// The region the magic wand selects at canvas pixel (`x`, `y`) of `layer`, judged on the
    /// layer as it appears on the canvas: a moved or scaled layer is resampled onto the canvas
    /// grid first (a copy; the layer itself is not changed).
    pub fn wand_at(&self, layer: LayerId, x: u32, y: u32) -> Option<TiledMask> {
        let img = self.doc.picture(layer)?;
        let eff = self.doc.effective_transform(layer);
        let seen;
        let img = if eff.is_identity() {
            img
        } else {
            let (cw, ch) = self.doc.canvas_size();
            seen = nvp_raster::bake_transform_in(img, eff, cw, ch, self.doc.blend_space());
            &seen
        };
        Some(nvp_raster::magic_wand(
            img,
            x,
            y,
            self.wand_tolerance,
            self.wand_contiguous,
        ))
    }

    /// Selections and the bucket fill work on the canvas grid, so a layer that was moved or
    /// scaled is first resampled onto it (its transform applied, one undo step of its own, with
    /// a note in the status bar). Returns whether the layer is now on the canvas grid.
    pub fn ensure_canvas_aligned(&mut self, id: LayerId) -> bool {
        let Some(layer) = self.doc.layer(id) else {
            return false;
        };
        if layer.kind != LayerKind::Pixel || self.doc.effective_transform(id).is_identity() {
            return true;
        }
        if layer.transform.is_identity() {
            // Only a group around it is transformed.
            self.message = Some(
                "A group around this layer is moved or scaled: reset the group's transform first"
                    .into(),
            );
            return false;
        }
        if !self.bake_own_transform(id) {
            return false;
        }
        self.message = Some("The layer's transform was applied so it can be edited here".into());
        true
    }

    /// The layer whose mask the canvas shows as grey, if mask view is on and it has one.
    pub fn viewed_mask(&self) -> Option<LayerId> {
        self.selected
            .filter(|&id| self.view_mask && self.doc.mask(id).is_some())
    }

    pub fn editable_pixel_layer(&self) -> Option<LayerId> {
        self.selected
            .and_then(|id| self.doc.layer(id))
            .filter(|l| l.kind == LayerKind::Pixel && l.visible && !l.locked)
            .map(|l| l.id)
    }

    /// Combines `shape` with the current selection according to `op` and records the change.
    pub fn commit_selection(&mut self, shape: TiledMask, op: SelectOp, label: &'static str) {
        self.end_quick_mask();
        let (w, h) = self.doc.canvas_size();
        let combined = match (self.doc.selection().cloned(), op) {
            (None, SelectOp::Subtract) => {
                let mut all = TiledMask::all(w, h);
                all.combine(&shape, SelectOp::Subtract);
                all
            }
            (Some(mut base), op) => {
                base.combine(&shape, op);
                base
            }
            (None, _) => shape,
        };
        let result = (!combined.is_empty()).then_some(combined);
        self.exec(SetSelection::new(label, result));
    }

    /// Feathers, grows or shrinks the current selection by `amount` pixels.
    pub fn adjust_selection(&mut self, kind: AdjustKind, amount: i32) {
        self.end_quick_mask();
        let Some(mask) = self.doc.selection() else {
            self.message = Some("There is no selection to change".into());
            return;
        };
        let changed = match kind {
            AdjustKind::Feather => nvp_raster::feather(mask, amount.max(0) as u32),
            AdjustKind::Grow => nvp_raster::grow_shrink(mask, amount.max(0)),
            AdjustKind::Shrink => nvp_raster::grow_shrink(mask, -amount.max(0)),
        };
        let result = (!changed.is_empty()).then_some(changed);
        self.exec(SetSelection::new(kind.title(), result));
    }

    pub fn select_all(&mut self) {
        self.end_quick_mask();
        let (w, h) = self.doc.canvas_size();
        self.exec(SetSelection::new("Select all", Some(TiledMask::all(w, h))));
    }

    /// Edit > Deselect (Ctrl+D): drops the pixel selection; when there is none, the selected
    /// layers are deselected instead, so the command always has something to do.
    pub fn deselect(&mut self) {
        self.end_quick_mask();
        if self.doc.selection().is_some() {
            self.exec(SetSelection::new("Deselect", None));
        } else if self.has_document {
            self.deselect_layers();
        }
    }

    /// Esc on the canvas when nothing else wanted it, in two steps: the first Esc ends what
    /// is going on (a pick from the Colour panel, a path being drawn, a crop, text being typed,
    /// any tool but Move) and gives the Move tool back (`finish_escape`, after the tools saw
    /// the key); the next Esc, with the Move tool idle, deselects everything (`deselect_all`).
    /// Returns whether Esc was used up here (then the tools do not see it).
    pub fn escape_on_canvas(&mut self) -> bool {
        use crate::persona::Tool;
        if self.cancel_panel_pick() {
            self.back_to_move();
            return true;
        }
        // A pick of the text colour ends; the Text tool stays.
        if self.cancel_text_pick() {
            return true;
        }
        let idle = self.move_drag.is_none()
            && self.rubber.is_none()
            && self.free_xf.is_none()
            && self.sel_xf.is_none()
            && self.text_session.is_none();
        if self.tool != Tool::Move {
            // The tool sees the key first (ends its path, crop, ...); the Move tool comes
            // back at the end of the frame.
            self.escape_pending = true;
            return false;
        }
        idle && self.has_document && self.deselect_all()
    }

    /// The Move tool, when the current persona offers it (Esc's first step).
    pub fn back_to_move(&mut self) {
        use crate::persona::Tool;
        if self.tool != Tool::Move && self.persona_tools(self.persona).contains(&Tool::Move) {
            self.tool = Tool::Move;
            self.sync_tool_brush();
        }
    }

    /// The end of Esc's first step, once the tools had the key this frame: the Move tool comes
    /// back, unless a session that keeps its own tool is still running (Free Transform,
    /// Transform Selection, Select and Mask).
    pub fn finish_escape(&mut self) {
        if !std::mem::take(&mut self.escape_pending) {
            return;
        }
        if self.free_xf.is_some() || self.sel_xf.is_some() || self.sel_mask.is_some() {
            return;
        }
        self.back_to_move();
    }

    pub fn invert_selection(&mut self) {
        self.end_quick_mask();
        let (w, h) = self.doc.canvas_size();
        let mut mask = self
            .doc
            .selection()
            .cloned()
            .unwrap_or_else(|| TiledMask::new(w, h));
        mask.invert();
        let result = (!mask.is_empty()).then_some(mask);
        self.exec(SetSelection::new("Invert selection", result));
    }

    /// Fills `region` (limited by the selection) on the active pixel layer with the brush
    /// colour, or removes paint there with `erase`. `None` means the whole layer.
    pub fn fill_region(&mut self, region: Option<TiledMask>, erase: bool, label: &'static str) {
        self.end_quick_mask();
        let Some(layer) = self.editable_pixel_layer() else {
            self.message = Some("Select a visible, unlocked pixel layer first".into());
            return;
        };
        self.ensure_not_text(layer);
        if !self.ensure_canvas_aligned(layer) {
            return;
        }
        let (w, h) = self.doc.canvas_size();
        let mut mask = region.unwrap_or_else(|| TiledMask::all(w, h));
        if let Some(sel) = self.doc.selection() {
            mask.combine(sel, SelectOp::Intersect);
        }
        let mut rec = StrokeRecorder::new(layer);
        let (color, opacity) = (self.brush.color, self.brush.opacity);
        if let Some((img, _)) = self.doc.pixels_and_selection(layer) {
            nvp_raster::fill_mask(img, &mut rec, &mask, color, opacity, erase);
        }
        if let Some(cmd) = self.doc.pixels(layer).and_then(|img| rec.finish(img)) {
            self.history.record(Box::new(cmd.labelled(label)));
        }
    }

    /// Applies `filter` to the selected pixel layer for good, limited to the selection. One undo
    /// step.
    pub fn apply_filter_to_layer(&mut self, filter: &Filter) {
        let Some(layer) = self.editable_pixel_layer() else {
            self.message = Some("Select a visible, unlocked pixel layer first".into());
            return;
        };
        if filter.is_identity() {
            self.message = Some("These settings change nothing".into());
            return;
        }
        self.ensure_not_text(layer);
        // The selection is on the canvas grid, so a moved layer is first put on it.
        if self.doc.selection().is_some() && !self.ensure_canvas_aligned(layer) {
            return;
        }
        let selection = if self.doc.effective_transform(layer).is_identity() {
            self.doc.selection().cloned()
        } else {
            None
        };
        let mut rec = StrokeRecorder::new(layer);
        let space = self.doc.blend_space();
        if let Some(img) = self.doc.pixels_mut(layer) {
            nvp_raster::filter::filter_pixels_in(img, &mut rec, filter, selection.as_ref(), space);
        }
        if let Some(cmd) = self.doc.pixels(layer).and_then(|img| rec.finish(img)) {
            let label: &'static str = match filter {
                Filter::GaussianBlur { .. } => "Gaussian blur",
                Filter::MotionBlur { .. } => "Motion blur",
                Filter::UnsharpMask { .. } => "Unsharp mask",
                Filter::AddNoise { .. } => "Add noise",
                Filter::Pixelate { .. } => "Pixelate",
                Filter::Vignette { .. } => "Vignette",
                Filter::Median { .. } => "Median",
                Filter::LensBlur { .. } => "Lens blur",
                Filter::Bloom { .. } => "Bloom",
                Filter::OuterGlow { .. } => "Outer glow",
                Filter::LumaToAlpha => "Luma to alpha",
                Filter::ColourTransform { .. } => "Colour transform",
                Filter::DropShadow { .. } => "Drop shadow",
                Filter::InnerShade { .. } => "Inner shadow",
                Filter::ColorOverlay { .. } => "Colour overlay",
                Filter::Stroke { .. } => "Stroke",
                Filter::GradientOverlay { .. } => "Gradient overlay",
                Filter::PatternOverlay { .. } => "Pattern overlay",
                Filter::Satin { .. } => "Satin",
                Filter::Bevel { .. } => "Bevel",
                Filter::HighPass { .. } => "High pass",
                Filter::Emboss { .. } => "Emboss",
                Filter::Ripple { .. } => "Ripple",
                Filter::Twirl { .. } => "Twirl",
                Filter::Spherize { .. } => "Spherize",
                Filter::DustScratches { .. } => "Dust and scratches",
                Filter::OilPaint { .. } => "Oil paint",
                Filter::LocalContrast { .. } => "Local contrast",
                Filter::Clarity { .. } => "Clarity",
                Filter::Dehaze { .. } => "Dehaze",
                Filter::Cutout { .. } => "Cutout",
                Filter::LensFlare(_) => "Lens flare",
                Filter::StickerOutline(_) => "Sticker outline",
                Filter::Fx(fx) => fx.kind.info().label,
            };
            self.history.record(Box::new(cmd.labelled(label)));
            self.note_applied_filter(layer, filter);
        } else {
            self.message = Some("The filter changed no pixels".into());
        }
    }

    /// Uses an ICC file as the colour profile for exports.
    pub fn choose_export_profile(&mut self, path: &std::path::Path) -> Result<String, String> {
        let profile = nvp_io::CustomProfile::load(path).map_err(|e| e.to_string())?;
        let message = format!("Exporting with the profile \"{}\"", profile.name);
        self.export_options.custom = Some(std::sync::Arc::new(profile));
        Ok(message)
    }

    /// Files dropped on the window from a file manager. Brush files (`.nvpbrush`) are imported.
    /// Documents (`.nvp`, `.psd`) are opened
    /// (asking first when there are unsaved changes); pictures become the document when it is
    /// still the empty one the program started with, otherwise new layers. Anything else is
    /// reported, not guessed at.
    pub fn files_dropped(&mut self, paths: Vec<PathBuf>) {
        let ext = |p: &std::path::Path| {
            p.extension()
                .map(|e| e.to_string_lossy().to_lowercase())
                .unwrap_or_default()
        };
        let (mut documents, mut pictures, mut brush_files, mut skipped) =
            (Vec::new(), Vec::new(), Vec::new(), 0usize);
        let from_plugins = self.plugin_extensions(crate::pluginsui::FormatUse::Import);
        for p in paths {
            match ext(&p).as_str() {
                e if from_plugins.iter().any(|x| x == e) => pictures.push(p),
                e if nvp_raw::is_raw_extension(e) => pictures.push(p),
                "nvp" | "psd" | "ora" | "kra" | "xcf" => documents.push(p),
                "nvpbrush" => brush_files.push(p),
                "png" | "jpg" | "jpeg" | "webp" | "tif" | "tiff" | "hdr" | "exr" | "gif"
                | "jxl" | "svg" | "svgz" | "pdf" | "ai" | "eps" | "epsf" | "ps" | "dxf" => {
                    pictures.push(p)
                }
                _ => skipped += 1,
            }
        }
        let mut notes = Vec::new();
        for p in &brush_files {
            match self.import_brushes(p) {
                Ok(m) => notes.push(m),
                Err(e) => notes.push(format!("{}: {e}", p.display())),
            }
        }
        if let Some(first) = documents.first() {
            // A document replaces everything, so it is the only thing done with this drop.
            let ignored = documents.len() - 1 + pictures.len();
            self.request(Request::OpenPath(first.clone()));
            if ignored > 0 {
                notes.push(format!("{ignored} other dropped file(s) were ignored"));
            }
        } else if pictures.len() == 1 && crate::pdfimportui::is_pdf(&pictures[0]) {
            // One PDF: asks which pages when it has several, then opens or places it.
            let untouched = !self.has_document || (self.pristine && !self.is_dirty());
            let p = pictures[0].clone();
            match self.open_or_ask_pdf(&p, !untouched) {
                Ok(m) => notes.push(m),
                Err(e) => notes.push(format!("{}: {e}", p.display())),
            }
        } else if !pictures.is_empty() {
            // With no document, or only the untouched start-up page, a picture becomes the
            // document; the rest are placed into it, in the order dropped, in the background
            // when the window runs (`placement.rs`, which then says how it went).
            let untouched = !self.has_document || (self.pristine && !self.is_dirty());
            self.message = None;
            self.place_files(pictures, untouched, false);
            if let Some(m) = self.message.take() {
                notes.push(m);
            }
        }
        if skipped > 0 {
            notes.push(format!(
                "{skipped} dropped file(s) are not a supported type"
            ));
        }
        if !notes.is_empty() {
            self.message = Some(notes.join(" · "));
        }
    }

    /// A file action finished. After a successful Save the request that waited for it (closing,
    /// opening another file ...) is carried out; if saving failed, it is dropped.
    pub fn finish_save(&mut self, action: FileAction, ok: bool) {
        if action != FileAction::Save {
            return;
        }
        if let Some(request) = self.after_save.take()
            && ok
        {
            self.perform(request);
        }
    }

    /// Replaces the settings (after the Preferences window changed something) and saves them.
    pub fn set_preferences(&mut self, s: crate::settings::Settings) {
        self.use_portal = !s.builtin_file_dialog
            && std::env::var("NORSEVECPIXEL_FILE_DIALOG")
                .ok()
                .is_none_or(|v| v != "builtin");
        self.settings = s;
        self.settings.save(self.settings_file.as_deref());
    }

    /// Changes the interface scale (snapped to the offered steps) and remembers it.
    pub fn set_ui_scale(&mut self, scale: f32) {
        self.settings.ui_scale = crate::settings::snap_scale(scale);
        self.settings.save(self.settings_file.as_deref());
    }

    /// Chooses between the system's file dialog and ours, and remembers it.
    pub fn set_builtin_file_dialog(&mut self, builtin: bool) {
        self.settings.builtin_file_dialog = builtin;
        self.settings.file_dialog_chosen = true;
        self.use_portal = !builtin;
        self.settings.save(self.settings_file.as_deref());
    }

    pub fn is_dirty(&self) -> bool {
        self.has_document && self.doc.revision() != self.saved_revision
    }

    /// A value that changes with the changes that are no undo steps but are saved with the
    /// document (the snapshots), so undoing back to the saved state does not hide them.
    fn unrecorded_changes(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for s in self.doc.snapshots() {
            (s.id, &s.name).hash(&mut h);
        }
        h.finish()
    }

    /// While the document is unchanged since it was saved (or opened, or made), remembers the
    /// state of the history, so undo and redo back to it make the document unchanged again
    /// (`settle_saved_after_undo`). Called every frame and after saving.
    pub(crate) fn note_saved_state(&mut self) {
        if self.has_document && !self.is_dirty() {
            let extra = self.unrecorded_changes();
            self.history.mark_saved(extra);
        }
    }

    /// After undo or redo: back in the state the document was saved in, it counts as unchanged
    /// (no "*" after undoing every step). Not while a symbol is being edited (the master's
    /// layers are shown by hand then).
    fn settle_saved_after_undo(&mut self) {
        if self.has_document
            && self.symbol_edit.is_none()
            && self.history.at_saved(self.unrecorded_changes())
        {
            self.saved_revision = self.doc.revision();
        }
    }

    /// Carries out a request that replaces or closes the document, asking first if there are
    /// unsaved changes.
    pub fn request(&mut self, request: Request) {
        match request {
            // New and Open add a tab; nothing is lost, so nothing is asked.
            Request::New | Request::Open | Request::OpenPath(_) => self.perform(request),
            Request::Close => {
                if self.is_dirty() {
                    self.confirm = Some(request);
                } else {
                    self.perform(request);
                }
            }
            Request::Quit => {
                if let Some(tab) = self.first_dirty_tab() {
                    self.switch_to(tab);
                    self.confirm = Some(request);
                } else {
                    self.perform(request);
                }
            }
        }
    }

    pub fn perform(&mut self, request: Request) {
        match request {
            // The size and settings are chosen in the New Document dialog.
            Request::New => {
                self.new_confirmed = true;
                // Asking again (after Discard) keeps the dialog that is already open.
                if self.new_dialog.is_none() {
                    self.new_dialog = Some(crate::newdoc::NewDocDialog::default());
                }
            }
            Request::Open => self.ask_for_path(FileAction::Open),
            Request::OpenPath(path) => self.pending_file = Some((FileAction::Open, path)),
            Request::Close => self.close_tab(),
            Request::Quit => self.should_close = true,
        }
    }

    /// A folder was chosen in the folder window: it goes to the setting that asked.
    pub fn folder_picked(&mut self, dir: PathBuf) -> Result<String, String> {
        let Some(target) = self.folder_target.take() else {
            return Err("No setting is waiting for a folder".into());
        };
        let mut s = self.settings.clone();
        match target {
            FolderTarget::Open => s.open_dir = Some(dir.clone()),
            FolderTarget::Save => s.save_dir = Some(dir.clone()),
            FolderTarget::Brushes => {
                if !s.brush_dirs.contains(&dir)
                    && s.brush_dirs.len() < crate::settings::MAX_EXTRA_DIRS
                {
                    s.brush_dirs.push(dir.clone());
                }
            }
            FolderTarget::Export => {
                let mut e = self.export_edit();
                e.folder = dir.display().to_string();
                self.export_set(e, false);
                return Ok(format!("Export folder {}", dir.display()));
            }
            FolderTarget::ExportThen(scope) => {
                let mut e = self.export_edit();
                e.folder = dir.display().to_string();
                self.export_set(e, false);
                self.export_request = Some(scope);
                return Ok(format!("Exporting to {}", dir.display()));
            }
            FolderTarget::BatchInput => {
                self.macros.batch.input = dir.display().to_string();
                return Ok(format!("Pictures from {}", dir.display()));
            }
            FolderTarget::AnimFrames => {
                self.anim_start_export(dir.clone());
                return Ok(format!("Writing frames to {}", dir.display()));
            }
            FolderTarget::RenderQueue => {
                self.render_queue.draft.folder = Some(dir.clone());
                return Ok(format!("New jobs are saved in {}", dir.display()));
            }
            FolderTarget::Plugins => {
                s.plugin_dir = Some(dir.clone());
                self.set_preferences(s);
                self.plugins.load_from(Some(&dir));
                return Ok(format!("Plugins are read from {}", dir.display()));
            }
            FolderTarget::MergeOut => {
                self.merge.export.target = dir.clone();
                return Ok(format!("Merged files go to {}", dir.display()));
            }
            FolderTarget::Package => {
                self.flight.package_dir = Some(dir.clone());
                return Ok(format!("The package goes to {}", dir.display()));
            }
            FolderTarget::BatchOutput => {
                self.macros.batch.output = dir.display().to_string();
                return Ok(format!("Results go to {}", dir.display()));
            }
            FolderTarget::Fonts => {
                if !s.font_dirs.contains(&dir)
                    && s.font_dirs.len() < crate::settings::MAX_EXTRA_DIRS
                {
                    s.font_dirs.push(dir.clone());
                }
            }
        }
        self.set_preferences(s);
        Ok(format!("Folder {}", dir.display()))
    }

    /// Puts the preferences that act continuously into effect (cheap when nothing changed): how
    /// far Undo goes, how many recent files are kept, how long a tooltip waits.
    pub fn apply_preferences(&mut self, ctx: &egui::Context) {
        let s = &self.settings;
        nvp_raster::set_threads(s.cpu_threads as usize);
        nvp_raw::set_threads(s.cpu_threads as usize);
        self.history.set_limit(s.undo_steps as usize);
        self.recent.set_keep(s.recent_count as usize);
        crate::uitext::sync(ctx, s.ui_text);
        crate::lang::sync(&s.language, s.ui_direction);
        let delay = s.tooltip_delay_ms as f32 / 1000.0;
        if (ctx.global_style().interaction.tooltip_delay - delay).abs() > 1e-4 {
            ctx.all_styles_mut(|st| st.interaction.tooltip_delay = delay);
        }
    }

    /// Where a file dialog starts: the folder of the last file used, else of the open document,
    /// else Pictures or the home folder.
    fn start_dir(&self, action: FileAction) -> PathBuf {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let saving = matches!(
            action,
            FileAction::Save
                | FileAction::Export
                | FileAction::ExportArtboards
                | FileAction::ExportPdf
                | FileAction::ExportBrushes
                | FileAction::ExportMacro
                | FileAction::SavePalette
                | FileAction::ExportSmart
                | FileAction::ExportShortcuts
        );
        let preferred = if saving {
            &self.settings.save_dir
        } else {
            &self.settings.open_dir
        };
        self.last_dir
            .clone()
            .or_else(|| preferred.clone().filter(|d| d.is_dir()))
            .or_else(|| {
                self.current_path
                    .as_deref()
                    .and_then(|p| p.parent())
                    .map(PathBuf::from)
            })
            .or_else(|| {
                home.as_ref()
                    .map(|h| h.join("Pictures"))
                    .filter(|p| p.is_dir())
            })
            .or(home)
            .unwrap_or_else(|| PathBuf::from("/"))
    }

    /// Opens the file dialog for `action`.
    pub fn ask_for_path(&mut self, action: FileAction) {
        // One file dialog at a time: never ours on top of the system's, or two of the same.
        if self.portal_wait.is_some() || self.dialog.is_some() {
            return;
        }
        if !self.has_document
            && matches!(
                action,
                FileAction::Save
                    | FileAction::Export
                    | FileAction::ExportArtboards
                    | FileAction::ExportPdf
                    | FileAction::Place
            )
        {
            self.message = Some("Create or open a document first".into());
            return;
        }
        const OPENABLE: &[&str] = &[
            "nvp", "psd", "ora", "kra", "xcf", "svg", "svgz", "png", "jpg", "jpeg", "webp", "tif",
            "tiff", "hdr", "exr", "gif", "jxl", "pdf", "ai", "eps", "epsf", "ps", "dxf",
        ];
        const EXPORTABLE: &[&str] = &[
            "png", "jpg", "jpeg", "webp", "tif", "tiff", "hdr", "exr", "gif", "avif", "jxl", "svg",
            "svgz", "psd", "ora",
        ];
        const PLACEABLE: &[&str] = &[
            "svg", "svgz", "png", "jpg", "jpeg", "webp", "tif", "tiff", "hdr", "exr", "gif", "jxl",
            "ora", "kra", "xcf", "pdf", "ai", "eps", "epsf", "ps", "dxf",
        ];
        let stem = self
            .current_path
            .as_deref()
            .and_then(|p| p.file_stem())
            .map(|s| s.to_string_lossy().into_owned());
        let (mode, title, extensions, default_ext, name): (_, _, &'static [&'static str], _, _) =
            match action {
                FileAction::Open => (Mode::Open, "Open", OPENABLE, None, String::new()),
                FileAction::Place => (Mode::Open, "Place image", PLACEABLE, None, String::new()),
                FileAction::Save => (
                    Mode::Save,
                    "Save as",
                    &["nvp"],
                    Some("nvp"),
                    format!("{}.nvp", stem.as_deref().unwrap_or("untitled")),
                ),
                FileAction::ImportBrushes => (
                    Mode::Open,
                    "Import brushes",
                    &["nvpbrush"],
                    None,
                    String::new(),
                ),
                FileAction::ExportBrushes => (
                    Mode::Save,
                    "Export brushes",
                    &["nvpbrush"],
                    Some("nvpbrush"),
                    "brushes.nvpbrush".to_string(),
                ),
                FileAction::AddPattern => (
                    Mode::Open,
                    "Add a pattern",
                    &["png", "jpg", "jpeg", "webp", "tif", "tiff"],
                    None,
                    String::new(),
                ),
                FileAction::AiWorkflow => (
                    Mode::Open,
                    "Choose a workflow file",
                    &["json"],
                    None,
                    String::new(),
                ),
                FileAction::LoadData => (
                    Mode::Open,
                    "Choose a data file",
                    &["csv", "tsv", "json", "txt"],
                    None,
                    String::new(),
                ),
                FileAction::LoadPalette => (
                    Mode::Open,
                    "Open palette",
                    &["txt", "hex", "png", "gif", "bmp", "webp"],
                    None,
                    String::new(),
                ),
                FileAction::SavePalette => (
                    Mode::Save,
                    "Save palette",
                    &["txt", "hex", "png"],
                    Some("txt"),
                    "palette.txt".to_string(),
                ),
                FileAction::ImportMacro => (
                    Mode::Open,
                    "Import macro",
                    &["nvpmacro"],
                    None,
                    String::new(),
                ),
                FileAction::ExportMacro => (
                    Mode::Save,
                    "Export macro",
                    &["nvpmacro"],
                    Some("nvpmacro"),
                    "macro.nvpmacro".to_string(),
                ),
                FileAction::BrushTip => (
                    Mode::Open,
                    "Choose a picture for the brush shape",
                    PLACEABLE,
                    None,
                    String::new(),
                ),
                FileAction::DualTip => (
                    Mode::Open,
                    "Choose a picture for the second brush shape",
                    PLACEABLE,
                    None,
                    String::new(),
                ),
                FileAction::BrushTexture => (
                    Mode::Open,
                    "Choose a picture for the brush texture",
                    PLACEABLE,
                    None,
                    String::new(),
                ),
                FileAction::PickFolder => {
                    (Mode::Folder, "Choose a folder", &[], None, String::new())
                }
                FileAction::ImportShortcuts => (
                    Mode::Open,
                    "Import shortcuts",
                    &["txt"],
                    None,
                    String::new(),
                ),
                FileAction::ExportShortcuts => (
                    Mode::Save,
                    "Export shortcuts",
                    &["txt"],
                    Some("txt"),
                    "shortcuts.txt".to_string(),
                ),
                FileAction::LoadLut => (
                    Mode::Open,
                    "Choose a look-up table",
                    &["cube"],
                    None,
                    String::new(),
                ),
                FileAction::ImportAudio => (
                    Mode::Open,
                    "Add sound to the timeline",
                    nvp_io::audio::AUDIO_EXTENSIONS,
                    None,
                    String::new(),
                ),
                FileAction::ImportLottie => (
                    Mode::Open,
                    "Import Lottie animation",
                    &["json"],
                    None,
                    String::new(),
                ),
                FileAction::ExportLottie => (
                    Mode::Save,
                    "Export Lottie animation",
                    &["json"],
                    Some("json"),
                    format!("{}.json", stem.as_deref().unwrap_or("animation")),
                ),
                FileAction::MemeAnimated => {
                    let ext = self.meme_anim_extension();
                    (
                        Mode::Save,
                        "Export animated meme",
                        &["gif", "png", "webp", "webm", "mp4"],
                        Some(ext),
                        format!("{}.{ext}", stem.as_deref().unwrap_or("meme")),
                    )
                }
                FileAction::TemplatePicture => (
                    Mode::Open,
                    "Choose a picture for the template",
                    &["png", "jpg", "jpeg", "webp", "tif", "tiff"],
                    None,
                    String::new(),
                ),
                FileAction::SaveTemplate => (
                    Mode::Save,
                    "Save as template",
                    &["nvp"],
                    Some("nvp"),
                    format!("{}.nvp", stem.as_deref().unwrap_or("template")),
                ),
                FileAction::ImportTemplate => {
                    (Mode::Open, "Import template", &["nvp"], None, String::new())
                }
                FileAction::ProfileFile | FileAction::ColourProfile => (
                    Mode::Open,
                    "Choose colour profile",
                    &["icc", "icm"],
                    None,
                    String::new(),
                ),
                FileAction::Export => {
                    let ext = self.export_ext.unwrap_or("png");
                    (
                        Mode::Save,
                        "Export",
                        EXPORTABLE,
                        Some(ext),
                        format!("{}.{ext}", stem.as_deref().unwrap_or("export")),
                    )
                }
                FileAction::ExportPdf => (
                    Mode::Save,
                    "Export PDF",
                    &["pdf"],
                    Some("pdf"),
                    format!("{}.pdf", stem.as_deref().unwrap_or("document")),
                ),
                FileAction::ExportArtboards => (
                    Mode::Save,
                    "Export artboards (the artboard names are added to the file name)",
                    &["png", "jpg", "jpeg", "webp", "tif", "tiff"],
                    Some("png"),
                    format!("{}.png", stem.as_deref().unwrap_or("artboard")),
                ),
                FileAction::PlaceSmart | FileAction::ReplaceSmart => (
                    Mode::Open,
                    action.title(),
                    &[
                        "nvp", "svg", "png", "jpg", "jpeg", "webp", "tif", "tiff", "hdr", "exr",
                    ],
                    None,
                    String::new(),
                ),
                FileAction::ExportSmart => (
                    Mode::Save,
                    "Export contents (.nvp keeps the layers)",
                    &["nvp", "png", "tif", "tiff", "jpg", "jpeg", "webp", "exr"],
                    Some("nvp"),
                    "contents.nvp".to_string(),
                ),
            };
        // File formats of plugins are offered too (reading for Open and Place, writing for Export).
        let mut extensions: Vec<String> = extensions.iter().map(|e| (*e).to_string()).collect();
        match action {
            FileAction::Open | FileAction::Place => {
                extensions.extend(self.plugin_extensions(crate::pluginsui::FormatUse::Import));
                // Camera RAW files (DNG develops; other formats open their preview).
                extensions.extend(nvp_raw::RAW_EXTENSIONS.iter().map(|e| (*e).to_string()));
            }
            FileAction::Export => {
                extensions.extend(self.plugin_extensions(crate::pluginsui::FormatUse::Export));
            }
            _ => {}
        }
        extensions.dedup();
        // The system's own dialog when there is one; ours otherwise.
        if self.use_portal
            && mode != Mode::Folder
            && self.portal_wait.is_none()
            && let Some(ctx) = self.egui_ctx.clone()
        {
            let request = crate::portal::Request {
                save: mode == Mode::Save,
                title: title.to_string(),
                extensions: extensions.iter().map(|e| e.to_lowercase()).collect(),
                default_ext: default_ext.map(str::to_string),
                name,
                folder: self.start_dir(action),
            };
            self.portal_wait = Some((action, crate::portal::spawn(request, ctx)));
            self.message = Some("Waiting for the file dialog...".into());
            return;
        }
        let browser = FileBrowser::new(
            mode,
            title,
            &extensions.iter().map(String::as_str).collect::<Vec<_>>(),
            default_ext,
            self.start_dir(action),
            name,
        );
        self.dialog = Some((action, browser));
    }

    /// Picks up the answer of the system's file dialog, if it has come. When no system dialog can
    /// be used, the built-in one is opened instead (and used from then on).
    pub fn poll_portal(&mut self) {
        use crate::portal::Outcome;
        let Some((action, rx)) = &self.portal_wait else {
            return;
        };
        let action = *action;
        let outcome = match rx.try_recv() {
            Ok(o) => o,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                Outcome::Unavailable("the file dialog stopped".into())
            }
        };
        self.portal_wait = None;
        self.message = None;
        match outcome {
            Outcome::Chosen(path) => self.file_chosen(action, path),
            Outcome::Cancelled => self.after_save = None,
            Outcome::Unavailable(why) => {
                eprintln!("system file dialog not available: {why}");
                self.use_portal = false;
                self.ask_for_path(action);
                self.message =
                    Some("The system file dialog is not available; using the built-in one".into());
            }
        }
    }

    /// Remembers the folder of `path` as where the next file dialog starts, in this session
    /// and in the settings file (so a restart starts there too).
    pub fn remember_last_dir(&mut self, path: &std::path::Path) {
        self.last_dir = path.parent().map(PathBuf::from);
        let keep = self.last_dir.clone().filter(|d| d.is_absolute());
        if keep != self.settings.last_dir {
            self.settings.last_dir = keep;
            self.settings.save(self.settings_file.as_deref());
        }
    }

    /// A file dialog was confirmed. Export first asks for its options; everything else is
    /// carried out right away.
    pub fn file_chosen(&mut self, action: FileAction, path: PathBuf) {
        if action != FileAction::PickFolder {
            self.remember_last_dir(&path);
        }
        if action == FileAction::ExportPdf {
            self.prepare_pdf_options(&path);
            self.pdf_dialog = Some(path);
        } else if matches!(action, FileAction::Export | FileAction::ExportArtboards)
            && !is_psd(&path)
            && !is_ora(&path)
            && (!is_svg(&path) || action == FileAction::Export)
        {
            self.export_all_artboards = action == FileAction::ExportArtboards;
            // A 16-bit document exports 16 bits by default (PNG and TIFF can hold them).
            self.export_options.sixteen_bit = self.doc.is_deep() || self.doc.is_float();
            self.export_options.float32 = self.doc.is_float();
            // Shrinking and backgrounds follow the document's blend space (also the estimate).
            self.export_options.blend = self.doc.blend_space();
            // The picture is exported in the document's colour mode (changeable in the window).
            self.export_options.output = match self.doc.colour() {
                c if c.mode == nvp_core::ColorMode::Gray => nvp_io::Output::Gray,
                c if c.mode == nvp_core::ColorMode::Cmyk && c.cmyk.is_some() => {
                    nvp_io::Output::Cmyk {
                        icc: c.cmyk.as_ref().map(|p| p.bytes.clone()).unwrap_or_default(),
                        intent: c.intent,
                    }
                }
                _ => nvp_io::Output::Rgb,
            };
            self.export_ui = crate::exportdialog::ExportUi::for_canvas(self.doc.canvas_size());
            self.export_dialog = Some(path);
        } else {
            self.pending_file = Some((action, path));
        }
    }

    /// Saves to the current file, or asks for a path if there is none yet.
    pub fn save(&mut self) {
        if !self.has_document {
            self.message = Some("There is no document to save".into());
            return;
        }
        // The contents of a smart object are saved into the smart object.
        if self.is_smart_contents() && self.current_path.is_none() {
            let result = self.update_smart_object();
            let ok = result.is_ok();
            self.message = Some(result.unwrap_or_else(|e| format!("Update failed: {e}")));
            self.finish_save(FileAction::Save, ok);
            return;
        }
        match self.current_path.clone() {
            Some(path) => self.pending_file = Some((FileAction::Save, path)),
            None => self.ask_for_path(FileAction::Save),
        }
    }

    /// Makes `doc` the open document (new history, selection and view).
    /// Makes `doc` (from the New Document dialog) the open document.
    pub fn create_document(&mut self, doc: Document) {
        self.replace_document(doc, None);
    }

    /// Goes to the empty workspace: no document, no page. Used at start-up when no size is
    /// chosen, and by File > Close.
    pub fn start_empty(&mut self) {
        self.docs = vec![crate::tabs::TabSlot::default()];
        self.active = 0;
        self.replace_document_in_place(Document::new(1, 1, 72.0), None);
        self.has_document = false;
        self.selected = None;
        self.pristine = true;
        self.view.pending = None;
    }

    /// Makes `doc` the open document: in a new tab, unless there is nothing worth keeping (no
    /// document, or only the untouched start-up page).
    pub(crate) fn replace_document(&mut self, doc: Document, path: Option<PathBuf>) {
        if self.has_document && !(self.pristine && !self.is_dirty()) {
            self.add_tab();
        }
        self.replace_document_in_place(doc, path);
    }

    /// Opens a recovered document in a tab of its own, with unsaved changes.
    pub(crate) fn restore_document(&mut self, doc: Document, path: Option<PathBuf>) {
        self.replace_document(doc, path);
        // A revision that is never reached: the document counts as changed.
        self.saved_revision = u64::MAX;
    }

    fn replace_document_in_place(&mut self, doc: Document, path: Option<PathBuf>) {
        // An open transaction's commands belong to the document that is going away.
        self.api_split_tx();
        // Whatever was asking for a size (the start-up dialog) is answered by this document.
        self.new_dialog = None;
        self.new_confirmed = false;
        self.notes_from_export = false;
        self.has_document = true;
        self.paint_layers.clear();
        self.symbol_edit = None;
        self.symbol_sel = None;
        self.artboard_sel = None;
        self.pristine = false;
        self.selected = doc.roots().first().copied();
        self.extra_selected.clear();
        self.saved_revision = doc.revision();
        self.doc = doc;
        self.history = History::new();
        self.stroke = None;
        self.renaming = None;
        self.marquee_drag = None;
        self.doc_autosave = self.autosave_for_path(path.as_ref());
        self.current_path = path;
        self.view = View::default();
        self.view.pending = Some(ViewCmd::FitToWindow);
        self.smart_tab = crate::smartui::TabLink {
            uid: self.next_tab_uid(),
            link: None,
        };
        self.anim = Default::default();
        self.forget_document_caches();
    }

    /// Replaces the document with an image.
    pub(crate) fn open_image(&mut self, img: nvp_io::Rgba8Image) {
        let (img, reduced) = img.fit_within(MAX_PICTURE_SIDE);
        let mut doc = Document::new(img.width, img.height, 72.0);
        if let Ok(id) = doc.add_layer(None, "Background", LayerKind::Pixel)
            && let Some(pixels) = doc.pixels_mut(id)
        {
            pixels.blit_rgba8(0, 0, img.width, img.height, &img.data);
        }
        self.replace_document(doc, None);
        if reduced {
            self.import_notes.push(
                reduced_note(true, &img, MAX_PICTURE_SIDE)
                    .trim_start_matches(" · ")
                    .to_string(),
            );
        }
    }

    /// Opens a floating-point picture as a new 32-bit document (one background layer).
    pub(crate) fn open_image32(&mut self, img: nvp_io::Rgba32Image) {
        let mut doc = Document::new(img.width, img.height, 72.0);
        doc.set_depth(nvp_core::Depth::F32);
        // The file's values are linear in the chosen space: it becomes the working space.
        let space = self.take_float_input();
        doc.set_colour(nvp_core::ColorSetup {
            scene: nvp_core::SceneSetup {
                working: space,
                ..Default::default()
            },
            ..doc.colour().clone()
        });
        if let Ok(id) = doc.add_layer(None, "Background", LayerKind::Pixel)
            && let Some(pixels) = doc.pixels_mut(id)
        {
            pixels.blit_rgba32f(0, 0, img.width, img.height, &img.data);
        }
        self.replace_document(doc, None);
    }

    /// Opens a 16-bit picture as a new 16-bit document (one background layer).
    pub(crate) fn open_image16(&mut self, img: nvp_io::Rgba16Image) {
        let mut doc = Document::new(img.width, img.height, 72.0);
        doc.set_deep(true);
        if let Ok(id) = doc.add_layer(None, "Background", LayerKind::Pixel)
            && let Some(pixels) = doc.pixels_mut(id)
        {
            pixels.blit_rgba16(0, 0, img.width, img.height, &img.data);
        }
        self.replace_document(doc, None);
    }

    /// Replaces the document with the layers of an SVG drawing (shapes stay editable; clip paths,
    /// masks, blurs, shadows and patterns become layer masks, effects and fill layers).
    fn open_shapes(&mut self, found: nvp_io::svg_shapes::SvgShapes) {
        let doc = Document::new(found.size.0, found.size.1, 72.0);
        self.replace_document(doc, None);
        let mut notes = Vec::new();
        match self.build_svg(found, None, crate::svgimport::Place::HERE) {
            Ok(built) => {
                notes = built.notes;
                // Never start with a GROUP selected: the Move tool keeps a selected group when a
                // shape inside it is clicked (so a group picked on purpose moves as one), which
                // made the shapes of the topmost imported group impossible to pick with a click.
                self.selected = built.top.last().copied().filter(|&id| {
                    self.doc
                        .layer(id)
                        .is_some_and(|l| l.kind != nvp_core::LayerKind::Group)
                });
            }
            Err(e) => notes.push(format!("The SVG could not be built: {e}")),
        }
        // The layers are the starting point, not undoable edits; the file has no .nvp yet.
        self.history = History::new();
        self.saved_revision = 0;
        self.import_notes = notes;
    }

    /// Opens a `.nvp` document, or an image as a new one.
    pub fn open_any(&mut self, path: &std::path::Path) -> Result<String, String> {
        if self.known_problem_blocks(path) {
            return Err(
                "This file crashed the program before; waiting for your choice in the window"
                    .into(),
            );
        }
        if crate::rawui::is_raw_path(path) {
            return self.open_raw(path);
        }
        if crate::pdfimportui::is_pdf(path) {
            let opts = self.pdf_next;
            return self.open_pdf(path, opts);
        }
        let is_nvp = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("nvp"));
        if is_nvp {
            let doc = guardio::read("import.nvp", path, || nvp_io::nvp::load(path))?;
            self.replace_document(doc, Some(path.to_path_buf()));
            self.recent.push(path);
            return Ok(format!("Opened {}", path.display()));
        }
        if !has_own_reader(path)
            && let Some(read) = self.import_with_plugin(path)
        {
            let img = read?;
            self.open_image(img);
            self.recent.push(path);
            return Ok(format!("Opened {}", path.display()));
        }
        let loaded = load_for_open(path)?;
        self.apply_loaded(path, loaded)
    }

    /// Makes what [`load_for_open`] read the open document (a new tab, see `replace_document`).
    pub(crate) fn apply_loaded(
        &mut self,
        path: &std::path::Path,
        loaded: Loaded,
    ) -> Result<String, String> {
        let mut converted_from = None;
        match loaded {
            Loaded::Shapes(found) => self.open_shapes(found),
            Loaded::Pdf(found) => self.open_pdf_drawing(*found),
            Loaded::SvgPicture(img, why) => {
                self.open_image(img);
                self.import_notes = vec![format!(
                    "The SVG was turned into a picture (pixels): {why}."
                )];
            }
            Loaded::Layered(doc, warnings) => {
                // Not saved yet: it has no .nvp file, so it counts as unsaved work.
                self.replace_document(*doc, None);
                self.saved_revision = 0;
                self.import_notes = warnings;
            }
            // A floating-point picture (Radiance HDR, 32-bit TIFF) opens as a 32-bit document.
            Loaded::Picture(Picture::Float(hdr)) => self.open_image32(hdr),
            // A picture with 16 bits per channel opens as a 16-bit document.
            Loaded::Picture(Picture::Deep(deep)) => {
                converted_from = deep.source_profile.clone();
                self.open_image16(deep);
            }
            Loaded::Picture(Picture::Plain(img)) => {
                converted_from = img.source_profile.clone();
                self.open_image(img);
            }
        }
        // A picture or another program's file becomes a new document: it blends like other
        // programs do (an .nvp file keeps the space it was saved with).
        self.blend_like_other_programs();
        self.recent.push(path);
        Ok(format!(
            "Opened {}{}",
            path.display(),
            converted_note(converted_from.as_deref())
        ))
    }

    /// File > Open, Open Recent and dropped documents in the window: like [`Ui::open_any`], but
    /// with isolation on the file is read on a worker thread (which waits for the child process)
    /// and becomes the document when it is ready ([`Ui::poll_open`]), so a slow file never
    /// freezes the window. `.nvp`, RAW, plugin formats and known problem files take the ordinary
    /// path. The agent API and headless runs call `open_any`, which waits.
    pub fn open_in_background(&mut self, path: &std::path::Path) -> Result<String, String> {
        if crate::pdfimportui::is_pdf(path) && !guardio::is_known_problem(path) {
            return self.open_or_ask_pdf(path, false);
        }
        let nvp = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("nvp"));
        if !crate::isolate::enabled()
            || nvp
            || crate::rawui::is_raw_path(path)
            || guardio::is_known_problem(path)
            || self.problem_ok.is_some()
            || (!has_own_reader(path) && self.has_plugin_reader(path))
        {
            return self.open_any(path);
        }
        if let Some(job) = &self.opening {
            return Err(format!(
                "still opening {}; wait until it is open",
                job.path.display()
            ));
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let p = path.to_path_buf();
        std::thread::Builder::new()
            .name("open".into())
            .spawn(move || {
                let _ = tx.send(load_for_open(&p));
            })
            .map_err(|e| e.to_string())?;
        self.opening = Some(OpenJob {
            path: path.to_path_buf(),
            rx,
        });
        Ok(format!("Opening {}...", path.display()))
    }

    /// Makes a file read in the background the document once it is ready. True while one is
    /// still being read (the caller keeps repainting).
    pub(crate) fn poll_open(&mut self) -> bool {
        let Some(job) = &self.opening else {
            return false;
        };
        let got = match job.rx.try_recv() {
            Ok(r) => r,
            Err(std::sync::mpsc::TryRecvError::Empty) => return true,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                Err("the reading thread ended without an answer".into())
            }
        };
        let path = job.path.clone();
        self.opening = None;
        let result = got.and_then(|loaded| self.apply_loaded(&path, loaded));
        self.message = Some(match result {
            Ok(m) => m,
            Err(e) => format!("Open failed: {e}"),
        });
        false
    }

    /// Waits for a background open to finish (tests and the start-up file).
    #[cfg(test)]
    pub(crate) fn wait_for_open(&mut self) {
        while self.poll_open() {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// Adds an image or SVG as a new layer and waits for it (the agent API, tests, pasted
    /// pictures). A drawing larger than the canvas is scaled down. The window places files with
    /// `place_in_background` (`placement.rs`), which reads them on a worker thread with
    /// [`load_for_place`] and applies them here with [`Ui::apply_placed`]: the same two steps.
    pub fn place_file(&mut self, path: &std::path::Path) -> Result<String, String> {
        if crate::rawui::is_raw_path(path) {
            return self.place_raw(path);
        }
        if !has_own_reader(path) && self.has_plugin_reader(path) {
            let img = self
                .import_with_plugin(path)
                .ok_or("no plugin reads this file")??;
            let note = converted_note(img.source_profile.as_deref());
            let (img, reduced) = img.fit_within(MAX_PICTURE_SIDE);
            let cut = reduced_note(reduced, &img, MAX_PICTURE_SIDE);
            self.place_image(file_layer_name(path), img);
            return Ok(format!("Placed {}{note}{cut}", path.display()));
        }
        let placed = load_for_place(path, self.place_target())?;
        self.apply_placed(path, placed)
    }

    /// What a placed file is read for: the canvas size (an SVG is fitted to it while it is
    /// parsed) and whether a picture frame is selected (then an SVG becomes a picture for it).
    pub(crate) fn place_target(&self) -> PlaceTarget {
        PlaceTarget {
            pdf: self.pdf_next,
            canvas: self.doc.canvas_size(),
            frame: self.selected_image_frame().is_some(),
        }
    }

    /// Puts what [`load_for_place`] read into the document as ONE undo step, at the top of the
    /// root level (a picture goes into the selected picture frame instead, when one is).
    pub(crate) fn apply_placed(
        &mut self,
        path: &std::path::Path,
        placed: Placed,
    ) -> Result<String, String> {
        let name = file_layer_name(path);
        let (img, svg_note) = match placed {
            Placed::Pdf(found) => return self.place_pdf_found(path, &name, *found),
            Placed::Picture(Picture::Float(hdr)) => {
                self.place_image32(name, hdr);
                return Ok(format!("Placed {}", path.display()));
            }
            Placed::Picture(Picture::Deep(deep)) => {
                let note = converted_note(deep.source_profile.as_deref());
                self.place_image16(name, deep);
                return Ok(format!("Placed {}{note}", path.display()));
            }
            Placed::Picture(Picture::Plain(img)) => (img, String::new()),
            // An SVG goes in as editable shapes in one group (like File > Open), scaled down to
            // fit and centred; only a drawing the shape import refuses falls back to a picture.
            Placed::Shapes { found, k, fit } => {
                match self.place_svg_found(path, &name, found, k, fit) {
                    Ok(msg) => return Ok(msg),
                    Err(why) => {
                        let (w, h) = self.doc.canvas_size();
                        let img = guardio::read_svg_picture(path, Some((w, h)))?;
                        (img, format!(" · placed as a picture, not as shapes: {why}"))
                    }
                }
            }
            Placed::Flat(img, why) => (
                img,
                why.map_or_else(String::new, |w| {
                    format!(" · placed as a picture, not as shapes: {w}")
                }),
            ),
        };
        let note = converted_note(img.source_profile.as_deref());
        let (img, reduced) = img.fit_within(MAX_PICTURE_SIDE);
        let cut = reduced_note(reduced, &img, MAX_PICTURE_SIDE);
        self.place_image(name, img);
        Ok(format!("Placed {}{note}{cut}{svg_note}", path.display()))
    }

    /// Where a placed file (File > Place, a drop, pasted files, a picture or RAW develop placed
    /// into the document) goes: always the top of the root level, never into the selected
    /// group. The placed layer is selected afterwards, so placing several files in a row gives
    /// siblings instead of groups nested one in the other.
    fn placed_parent() -> Option<LayerId> {
        None
    }

    /// Places an SVG read as shapes (for a canvas of `fit` pixels at scale `k`) as a group of
    /// editable shapes named after the file, scaled down (never up) to fit the canvas and
    /// centred, as ONE undo step. When the canvas changed size since the file was read (an edit
    /// while it was read in the background), the clip and mask pictures would be drawn at the
    /// wrong scale, so the file is read again for the new size. Nothing changes when this fails.
    fn place_svg_found(
        &mut self,
        path: &std::path::Path,
        name: &str,
        found: nvp_io::svg_shapes::SvgShapes,
        k: f32,
        fit: (u32, u32),
    ) -> Result<String, String> {
        use nvp_core::Command;
        let (cw, ch) = self.doc.canvas_size();
        let (found, k) = if fit == (cw, ch) {
            (found, k)
        } else {
            guardio::read_svg_shapes_fitted(path, (cw, ch)).map_err(String::from)?
        };
        let place = crate::svgimport::Place::centred(found.size, k, (cw, ch));
        let parent = Self::placed_parent();
        let mut group = nvp_core::AddLayer::new(parent, name, LayerKind::Group);
        group.apply(&mut self.doc).map_err(|e| e.to_string())?;
        let gid = group.id().ok_or("no group was made")?;
        let mut done: Vec<Box<dyn nvp_core::Command>> = vec![Box::new(group)];
        match self.build_svg(found, Some(gid), place) {
            Ok(built) => {
                done.extend(built.done);
                self.history
                    .record(Box::new(nvp_core::Batch::applied("Place SVG", done)));
                self.selected = Some(gid);
                if !built.notes.is_empty() {
                    self.import_notes = built.notes;
                }
                Ok(format!("Placed {} as shapes", path.display()))
            }
            Err(e) => {
                for c in done.iter_mut().rev() {
                    let _ = c.revert(&mut self.doc);
                }
                Err(e)
            }
        }
    }

    pub fn save_nvp(&mut self, mut path: PathBuf) -> Result<String, String> {
        if path.extension().is_none() {
            path.set_extension("nvp");
        }
        // A file must never be saved with a master showing and its instances hidden.
        self.finish_symbol_edit();
        let doc = &self.doc;
        guardio::write("export.nvp", &path, || nvp_io::nvp::save(&path, doc))?;
        self.saved_revision = self.doc.revision();
        self.note_saved_state();
        let msg = format!("Saved {}", path.display());
        self.recent.push(&path);
        // Saved under a new name: autosave (if on) follows the document to its new file.
        if self.current_path.as_ref() != Some(&path) && self.doc_autosave.on {
            self.remember_autosave(&path, true);
        }
        self.doc_autosave.last_saved = Some(crate::docsave::clock());
        if !matches!(self.doc_autosave.status, crate::docsave::SaveStatus::Saving) {
            self.doc_autosave.status = crate::docsave::SaveStatus::Idle;
        }
        self.current_path = Some(path);
        Ok(msg)
    }

    /// The window title: file name, a bullet when there are unsaved changes.
    pub fn title(&self) -> String {
        if !self.has_document {
            return "Norse Vecpixel".to_string();
        }
        let name = self
            .current_path
            .as_ref()
            .and_then(|p| p.file_name())
            .map_or_else(
                || "Untitled".to_string(),
                |n| n.to_string_lossy().into_owned(),
            );
        format!(
            "{}{name} — Norse Vecpixel",
            if self.is_dirty() { "● " } else { "" }
        )
    }

    pub(crate) fn place_image(&mut self, name: String, img: nvp_io::Rgba8Image) {
        // With a picture frame selected, the picture goes into the frame; in a meme, into the
        // first empty picture slot.
        if let Some(frame) = self
            .selected_image_frame()
            .or_else(|| self.meme_empty_slot())
        {
            self.fill_image_frame(frame, img);
            return;
        }
        let parent = Self::placed_parent();
        let before = self.doc.walk();
        self.exec(nvp_core::PlaceImage::new(
            name,
            parent,
            (img.width, img.height),
            img.data,
        ));
        if let Some(new) = self.doc.walk().into_iter().find(|id| !before.contains(id)) {
            self.selected = Some(new);
            self.placed_pictures.insert(new);
        }
    }

    /// Like `place_image` for a floating-point picture.
    /// The file's values are linear in the space chosen for floating-point files
    /// (`take_float_input`).
    pub(crate) fn place_image32(&mut self, name: String, img: nvp_io::Rgba32Image) {
        let space = self.take_float_input();
        self.place_image32_from(name, img, space);
    }

    /// Like `place_image32` for linear values of `space` (they are carried into the document's
    /// working space).
    pub(crate) fn place_image32_from(
        &mut self,
        name: String,
        mut img: nvp_io::Rgba32Image,
        space: nvp_core::WorkingSpace,
    ) {
        if let Some(scene) = self.doc.scene()
            && scene.working != space
        {
            let m = nvp_core::scene::convert_matrix(space, scene.working);
            for px in img.data.as_chunks_mut::<4>().0 {
                let c = nvp_core::scene::apply(&m, [px[0], px[1], px[2]]);
                px[..3].copy_from_slice(&c);
            }
        }
        let parent = Self::placed_parent();
        let before = self.doc.walk();
        self.exec(nvp_core::PlaceImage::new32(
            name,
            parent,
            (img.width, img.height),
            img.data,
        ));
        if let Some(new) = self.doc.walk().into_iter().find(|id| !before.contains(id)) {
            self.selected = Some(new);
        }
    }

    /// Like `place_image` for a 16-bit picture (not into a picture frame: those are 8-bit).
    pub(crate) fn place_image16(&mut self, name: String, img: nvp_io::Rgba16Image) {
        let parent = Self::placed_parent();
        let before = self.doc.walk();
        self.exec(nvp_core::PlaceImage::new16(
            name,
            parent,
            (img.width, img.height),
            img.data,
        ));
        if let Some(new) = self.doc.walk().into_iter().find(|id| !before.contains(id)) {
            self.selected = Some(new);
        }
    }

    /// A small document with a few strokes, blend modes and a group, for manual testing
    /// (`norsevecpixel --demo`). Painted with the real brush engine.
    pub(crate) fn demo() -> Self {
        use nvp_core::BlendMode;
        let mut ui = Self::new();
        let doc = &mut ui.doc;
        let bg = doc.roots()[0];
        doc.pixels_mut(bg).expect("background pixels").fill_rect(
            0,
            0,
            2480,
            3508,
            [250, 246, 238, 255],
        );

        let stroke = |doc: &mut Document, layer: LayerId, brush: Brush, pts: &[(f32, f32)]| {
            let mut rec = StrokeRecorder::new(layer);
            let mut path = StrokePath::new();
            if let Some(img) = doc.pixels_mut(layer) {
                for &(x, y) in pts {
                    path.add_point(img, &mut rec, &brush, None, x, y);
                }
            }
        };
        let wave: Vec<(f32, f32)> = (0..=120)
            .map(|i| {
                let t = i as f32 / 120.0;
                (300.0 + t * 1900.0, 900.0 + (t * 9.0).sin() * 300.0)
            })
            .collect();

        let ink = doc.add_layer(None, "Ink", LayerKind::Pixel).expect("layer");
        let brush = Brush {
            radius: 40.0,
            hardness: 0.9,
            color: [20, 20, 30],
            ..Brush::default()
        };
        stroke(doc, ink, brush, &wave);

        let color = doc
            .add_layer(None, "Red (Multiply)", LayerKind::Pixel)
            .expect("layer");
        let brush = Brush {
            radius: 260.0,
            hardness: 0.2,
            color: [230, 60, 50],
            ..Brush::default()
        };
        stroke(
            doc,
            color,
            brush,
            &[(500.0, 700.0), (1400.0, 1100.0), (2000.0, 800.0)],
        );
        if let Some(l) = doc.layer_mut(color) {
            l.blend = BlendMode::Multiply;
            l.opacity = 0.85;
        }

        let group = doc
            .add_layer(None, "Group (Screen 70 %)", LayerKind::Group)
            .expect("group");
        let blue = doc
            .add_layer(Some(group), "Blue", LayerKind::Pixel)
            .expect("layer");
        let brush = Brush {
            radius: 300.0,
            hardness: 0.0,
            color: [40, 90, 255],
            ..Brush::default()
        };
        stroke(doc, blue, brush, &[(900.0, 2300.0), (1500.0, 2600.0)]);
        if let Some(l) = doc.layer_mut(group) {
            l.blend = BlendMode::Screen;
            l.opacity = 0.7;
        }
        let dots = doc
            .add_layer(Some(group), "Dots", LayerKind::Pixel)
            .expect("layer");
        let brush = Brush {
            radius: 90.0,
            hardness: 1.0,
            color: [255, 220, 0],
            ..Brush::default()
        };
        stroke(doc, dots, brush, &[(700.0, 2500.0), (1700.0, 2400.0)]);

        // A colour adjustment on top of everything: shifts hues and adds a little saturation.
        let _ = ui.doc.add_adjustment_layer(
            None,
            "Hue / Saturation",
            Adjustment::HueSaturation {
                hue: 25.0,
                saturation: 0.25,
                lightness: 0.0,
            },
        );
        // A live vignette over everything: darkens towards the corners.
        let _ = ui.doc.add_filter_layer(
            None,
            "Vignette",
            Filter::Vignette {
                amount: -0.7,
                radius: 0.35,
                softness: 0.9,
            },
        );
        // A mask on the red stroke: a vertical fade, so masks are visible in the demo.
        let mut fade = LayerMask::reveal_all(2480, 3508);
        for y in 600..1100u32 {
            for x in 0..2480u32 {
                let v = ((y - 600) * 255 / 500) as u8;
                fade.tile_for_edit((x / 256, y / 256))[((y % 256) * 256 + x % 256) as usize] =
                    255 - v;
            }
        }
        let _ = ui.doc.set_mask(color, Some(fade));
        // An ellipse selection, so the outline can be seen straight away.
        ui.doc.set_selection(Some(TiledMask::ellipse(
            2480, 3508, 400.0, 1500.0, 2000.0, 3000.0,
        )));
        ui.selected = Some(ink);
        ui
    }

    /// Runs a command and logs a failure instead of crashing.
    pub fn exec(&mut self, cmd: impl nvp_core::Command + 'static) {
        self.liquify_commit();
        if !self.has_document {
            self.message = Some("Create or open a document first".into());
            return;
        }
        if let Err(e) = self.history.execute(Box::new(cmd), &mut self.doc) {
            eprintln!("command failed: {e}");
        }
    }

    /// Applies new ruler, guide, grid and snapping settings and remembers them.
    /// Turns snapping on or off (the master switch of View > Snapping and the magnet button).
    pub fn toggle_snapping(&mut self) {
        let mut aids = self.settings.aids.clone();
        aids.snap.on = !aids.snap.on;
        let on = aids.snap.on;
        self.apply_aids(aids);
        self.message = Some(if on { "Snapping on" } else { "Snapping off" }.into());
    }

    pub fn apply_aids(&mut self, aids: crate::settings::ViewAids) {
        self.settings.aids = aids;
        self.snap_cache = None;
        self.settings.save(self.settings_file.as_deref());
    }

    pub fn exec_box(&mut self, cmd: Box<dyn nvp_core::Command>) {
        self.liquify_commit();
        if !self.has_document {
            self.message = Some("Create or open a document first".into());
            return;
        }
        if let Err(e) = self.history.execute(cmd, &mut self.doc) {
            eprintln!("command failed: {e}");
        }
    }

    pub fn undo(&mut self) {
        // During Free Transform Undo just puts the frame back (nothing is recorded yet).
        if self.free_xf.is_some() {
            self.cancel_free_transform();
            return;
        }
        // A stroke or drag on the canvas records its step when it is let go.
        if self.canvas_gesture_running() {
            return;
        }
        // The newest change first: a text being edited takes back its own changes, and live
        // changes still waiting become steps of their own before anything is undone.
        if self.undo_in_text_session() {
            return;
        }
        // Quick mask mode takes back its own strokes, then ends itself (`selectui.rs`).
        if self.undo_in_quick_mask() {
            return;
        }
        self.commit_live_edits();
        self.liquify_commit();
        let painted = self.paint_layers_present();
        match self.history.undo(&mut self.doc) {
            Ok(true) => {
                self.anim_after_history();
                self.settle_saved_after_undo();
                self.follow_paint_layers(&painted, true);
            }
            Ok(false) => {}
            Err(e) => eprintln!("undo failed: {e}"),
        }
    }

    pub fn redo(&mut self) {
        if self.free_xf.is_some() || self.canvas_gesture_running() {
            return;
        }
        if self.redo_in_text_session() || self.redo_in_quick_mask() {
            return;
        }
        // A live change still waiting is newer than anything there is to redo: recorded, it
        // drops the redo steps, as any new change does.
        self.commit_live_edits();
        self.end_quick_mask();
        self.liquify_commit();
        let painted = self.paint_layers_present();
        match self.history.redo(&mut self.doc) {
            Ok(true) => {
                self.anim_after_history();
                self.settle_saved_after_undo();
                self.follow_paint_layers(&painted, false);
            }
            Ok(false) => {}
            Err(e) => eprintln!("redo failed: {e}"),
        }
    }

    /// Moves the selected layer one step up (`delta` > 0) or down (`delta` < 0) among its siblings.
    pub fn move_selected(&mut self, delta: i32) {
        let Some(id) = self.selected else { return };
        let Some(layer) = self.doc.layer(id) else {
            return;
        };
        let parent = layer.parent;
        let siblings: &[LayerId] = match parent {
            Some(p) => self.doc.layer(p).map_or(&[], |l| l.children.as_slice()),
            None => self.doc.roots(),
        };
        let Some(index) = siblings.iter().position(|&c| c == id) else {
            return;
        };
        let target = index as i64 + i64::from(delta);
        if target < 0 || target >= siblings.len() as i64 {
            return;
        }
        self.exec(MoveLayer::new(id, parent, target as usize));
    }

    /// Deletes the selected layer (one undo step).
    pub fn delete_selected_layer(&mut self) {
        // A selected group takes its children with it, so they are not removed separately.
        let all = self.selection();
        let doomed: Vec<LayerId> = all
            .iter()
            .copied()
            .filter(|&id| {
                let mut up = self.doc.layer(id).and_then(|l| l.parent);
                while let Some(p) = up {
                    if all.contains(&p) {
                        return false;
                    }
                    up = self.doc.layer(p).and_then(|l| l.parent);
                }
                true
            })
            .collect();
        if doomed.is_empty() {
            return;
        }
        let doomed = self.with_emptied_groups(doomed);
        let commands = doomed
            .into_iter()
            .map(|id| Box::new(nvp_core::RemoveLayer::new(id)) as Box<dyn nvp_core::Command>)
            .collect();
        self.selected = None;
        self.extra_selected.clear();
        self.edit_mask = false;
        self.exec_batch("Delete layers", commands);
    }

    /// `doomed` plus every group that the removal would leave with nothing but effect layers
    /// (adjustment or live filter layers) or with no children at all, so a deleted object does not
    /// leave an empty ghost group (or a bare effect wrapper) behind. Only groups that lose a
    /// child now are looked at; the result holds the outermost layers to remove, so one
    /// `RemoveLayer` each takes the leftover effect layers along. Symbol masters and instances
    /// are left alone.
    pub(crate) fn with_emptied_groups(&self, doomed: Vec<LayerId>) -> Vec<LayerId> {
        let mut gone: std::collections::HashSet<LayerId> = doomed.iter().copied().collect();
        let mut order = doomed;
        let mut frontier = order.clone();
        while let Some(id) = frontier.pop() {
            let Some(parent) = self.doc.layer(id).and_then(|l| l.parent) else {
                continue;
            };
            if gone.contains(&parent) || self.doc.instance_symbol(parent).is_some() {
                continue;
            }
            let Some(group) = self.doc.layer(parent) else {
                continue;
            };
            let empty = group.children.iter().all(|c| {
                gone.contains(c)
                    || self.doc.layer(*c).is_some_and(|l| {
                        matches!(l.kind, LayerKind::Adjustment | LayerKind::LiveFilter)
                    })
            });
            if empty
                && group.kind == LayerKind::Group
                && !self
                    .doc
                    .symbols()
                    .iter()
                    .any(|s| self.doc.symbol_master(s.id) == Some(parent))
            {
                gone.insert(parent);
                order.push(parent);
                frontier.push(parent);
            }
        }
        // Keep only the outermost: a layer whose ancestor is going takes no command of its own.
        order
            .into_iter()
            .filter(|&id| {
                let mut up = self.doc.layer(id).and_then(|l| l.parent);
                while let Some(p) = up {
                    if gone.contains(&p) {
                        return false;
                    }
                    up = self.doc.layer(p).and_then(|l| l.parent);
                }
                true
            })
            .collect()
    }

    pub fn duplicate_selected(&mut self) {
        let Some(id) = self.selected else { return };
        let before = self.doc.walk();
        self.exec(DuplicateLayer::new(id));
        if let Some(new) = self.doc.walk().into_iter().find(|n| !before.contains(n))
            && let Some(layer) = self.doc.layer(new)
        {
            // The first new id is the copy's root (the walk lists parents before children).
            self.selected = Some(layer.id);
        }
    }

    /// Adds an adjustment layer of the given kind (see `nvp_core::adjust::KINDS`) and selects it.
    /// See `add_effect_layer` for where it goes.
    pub fn add_adjustment(&mut self, kind: &str) {
        let Some(adjustment) = Adjustment::default_for(kind) else {
            return;
        };
        let name = Adjustment::label_of(kind);
        if let Some(new) = self.add_effect_layer("New adjustment layer", |parent| {
            Box::new(AddAdjustmentLayer::new(parent, name, adjustment))
        }) {
            self.note_new_effect_layer(new, true);
        }
    }

    /// Adds a live filter layer of the given kind (see `nvp_core::filter::KINDS`) and selects it.
    pub fn add_filter(&mut self, kind: &str) {
        let Some(filter) = Filter::default_for(kind) else {
            return;
        };
        if filter.is_cpu_only() {
            self.message = Some(format!(
                "{} is not available as a live layer; use Pixel > Filters",
                filter.label()
            ));
            return;
        }
        let name = Filter::label_of(kind);
        if let Some(new) = self.add_effect_layer("New filter layer", |parent| {
            Box::new(AddFilterLayer::new(parent, name, filter))
        }) {
            self.note_new_effect_layer(new, false);
        }
    }

    /// Puts a new adjustment or filter layer (made by `make` for the parent it is given) where it
    /// does what the user means, as one undo step, and selects it:
    /// - nothing selected: on top of everything (it affects all layers below it);
    /// - a group selected: on top inside the group (it affects the group's layers);
    /// - an adjustment or filter selected, or a layer that already has them next to it in a group
    ///   of its own: in that same group, on top;
    /// - one ordinary layer selected: the layer is first put in a group of its own (which takes
    ///   over its blend mode and opacity so nothing changes in the picture) and the new layer goes
    ///   on top inside it, so it affects only that layer.
    pub(crate) fn add_effect_layer(
        &mut self,
        label: &'static str,
        make: impl FnOnce(Option<LayerId>) -> Box<dyn nvp_core::Command>,
    ) -> Option<LayerId> {
        self.add_effect_layer_as(label, make, false, true)
    }

    /// `add_effect_layer`; with `agent` the undo step goes through the agent API (so it joins an
    /// open transaction and is labelled `Agent: ...`). With `use_selection` a pixel selection
    /// becomes the new layer's mask and is dropped, in the same undo step (`effectmask.rs`).
    pub(crate) fn add_effect_layer_as(
        &mut self,
        label: &'static str,
        make: impl FnOnce(Option<LayerId>) -> Box<dyn nvp_core::Command>,
        agent: bool,
        use_selection: bool,
    ) -> Option<LayerId> {
        if !self.has_document {
            self.message = Some("Create or open a document first".into());
            return None;
        }
        if use_selection {
            // What quick mask mode shows is the selection the new layer should take.
            self.end_quick_mask();
        }
        let selected = self.selected.and_then(|id| self.doc.layer(id).cloned());
        let mut done: Vec<Box<dyn nvp_core::Command>> = Vec::new();
        let parent = match &selected {
            None => None,
            Some(l) if l.kind.is_container() => Some(l.id),
            Some(l) if matches!(l.kind, LayerKind::Adjustment | LayerKind::LiveFilter) => l.parent,
            Some(l) => {
                let alone_with_effects = l.parent.is_some_and(|p| {
                    self.doc.layer(p).is_some_and(|g| {
                        g.children.iter().all(|&c| {
                            c == l.id
                                || self.doc.layer(c).is_some_and(|x| {
                                    matches!(x.kind, LayerKind::Adjustment | LayerKind::LiveFilter)
                                })
                        })
                    })
                });
                if alone_with_effects {
                    l.parent
                } else {
                    self.cancel_vector_edit();
                    use nvp_core::Command as _;
                    // On a smart object the filters stay separate, editable layers.
                    let name = if l.kind == LayerKind::Embedded {
                        format!("{} (smart filters)", l.name)
                    } else {
                        l.name.clone()
                    };
                    let mut group = nvp_core::GroupLayers::new(vec![l.id], name);
                    if let Err(e) = group.apply(&mut self.doc) {
                        self.message = Some(format!("Could not group the layer: {e}"));
                        return None;
                    }
                    let g = group.group()?;
                    done.push(Box::new(group));
                    // The group shows the layer's look; the layer inside is plain.
                    let moves: [Box<dyn nvp_core::Command>; 4] = [
                        Box::new(nvp_core::SetBlendMode::new(g, l.blend)),
                        Box::new(nvp_core::SetOpacity::new(g, l.opacity)),
                        Box::new(nvp_core::SetBlendMode::new(
                            l.id,
                            nvp_core::BlendMode::Normal,
                        )),
                        Box::new(nvp_core::SetOpacity::new(l.id, 1.0)),
                    ];
                    for mut m in moves {
                        if m.apply(&mut self.doc).is_ok() {
                            done.push(m);
                        }
                    }
                    Some(g)
                }
            }
        };
        let before = self.doc.walk();
        let mut add = make(parent);
        if let Err(e) = add.apply(&mut self.doc) {
            for c in done.iter_mut().rev() {
                let _ = c.revert(&mut self.doc);
            }
            self.message = Some(format!("Could not add the layer: {e}"));
            return None;
        }
        done.push(add);
        let new = self.doc.walk().into_iter().find(|id| !before.contains(id));
        if use_selection && let Some(new) = new {
            self.selection_to_effect_mask(new, &mut done);
        }
        let batch = Box::new(nvp_core::Batch::applied(label, done));
        if agent {
            self.api_record(batch);
        } else {
            self.history.record(batch);
        }
        let new = new?;
        // Undo of this step selects the layer that was selected before it again.
        self.note_paint_layer(new, selected.as_ref().map(|l| l.id));
        self.selected = Some(new);
        self.extra_selected.clear();
        self.extra_for = self.selected;
        self.edit_mask = false;
        Some(new)
    }

    pub fn add_layer(&mut self, kind: LayerKind) {
        self.layer_counter += 1;
        let name = match kind {
            LayerKind::Group => format!("Group {}", self.layer_counter),
            LayerKind::Vector => format!("Vector layer {}", self.layer_counter),
            _ => format!("Pixel layer {}", self.layer_counter),
        };
        let sel = self.selected.and_then(|id| self.doc.layer(id)).cloned();
        // Into a selected group (on top of it); else right above the selected layer, as in
        // other editors: on top of everything it was out of view in a long, scrolled list
        // (and the list had to jump to its top to show it).
        let (parent, above) = match &sel {
            Some(l) if l.kind.is_container() => (Some(l.id), None),
            Some(l) => (l.parent, Some(l.id)),
            None => (None, None),
        };
        let before = self.doc.walk();
        let Some(above) = above else {
            self.exec(AddLayer::new(parent, name, kind));
            if let Some(new) = self.doc.walk().into_iter().find(|id| !before.contains(id)) {
                self.selected = Some(new);
            }
            return;
        };
        self.liquify_commit();
        if !self.has_document {
            self.message = Some("Create or open a document first".into());
            return;
        }
        use nvp_core::Command as _;
        let mut add = AddLayer::new(parent, name, kind);
        if let Err(e) = add.apply(&mut self.doc) {
            self.message = Some(format!("Could not add the layer: {e}"));
            return;
        }
        let Some(new) = add.id() else {
            return;
        };
        let mut done: Vec<Box<dyn nvp_core::Command>> = vec![Box::new(add)];
        let siblings = match parent {
            Some(p) => self
                .doc
                .layer(p)
                .map(|g| g.children.clone())
                .unwrap_or_default(),
            None => self.doc.roots().to_vec(),
        };
        if let Some(at) = siblings.iter().position(|&c| c == above) {
            let mut mv = nvp_core::MoveLayer::new(new, parent, at + 1);
            if mv.apply(&mut self.doc).is_ok() {
                done.push(Box::new(mv));
            }
        }
        self.history
            .record(Box::new(nvp_core::Batch::applied("New layer", done)));
        self.selected = Some(new);
    }
}

/// GPU objects shared with the paint callback through egui's callback resources.
pub struct GpuCanvas {
    pub compositor: Compositor,
    pub presenter: Presenter,
}

/// How long the window waits for the sharp render after a document change before it shows the
/// plain picture meanwhile (only while such renders are known to be quicker than this).
const DETAIL_WAIT: std::time::Duration = std::time::Duration::from_millis(24);

/// What a detail render was made for: the document (epoch and revision) and the view.
#[derive(Clone, Copy, Debug, PartialEq)]
struct DetailKey {
    epoch: u64,
    revision: u64,
    camera: nvp_core::Transform,
    size: (u32, u32),
    /// Outline mode and the isolated group: the render shows the display copy.
    shown: (bool, Option<LayerId>, u64),
}

impl DetailKey {
    /// The document state part (not the view).
    fn state(self) -> DocState {
        (self.epoch, self.revision, self.shown)
    }
}

/// (epoch, revision, what is shown) of a document.
type DocState = (u64, u64, (bool, Option<LayerId>, u64));

/// A document state, a camera scale and a proxy scale (as bits).
type DetailSupportKey = (DocState, u32, u32);

/// What `update_detail` does this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DetailGate {
    /// Keep the sharp render in step as usual.
    Go,
    /// Leave everything as it is.
    Hold,
    /// The shown sharp render is of an older document state: drop it and make none.
    HoldAndClear,
}

/// Whether a sharp render is made: not while a gesture (`gesture`: a button or the pen is down)
/// changes the document, since each render would walk every layer again. A gesture that leaves
/// the document as it is (a pan, a click, a text selection) keeps the render in step.
fn detail_gate(gesture: bool, made: Option<DocState>, now: DocState) -> DetailGate {
    match made {
        _ if !gesture => DetailGate::Go,
        Some(m) if m == now => DetailGate::Go,
        Some(_) => DetailGate::HoldAndClear,
        None => DetailGate::Hold,
    }
}

/// Whether the canvas picture must be composed again: when what it shows changed (`!same`), or
/// when it is a gesture frame (kept parts, maybe drawn smaller) and the gesture is over, so the
/// release always ends on the full picture even if the document did not change.
fn compose_needed(same: bool, was_gesture_frame: bool, gesture: bool) -> bool {
    !same || (was_gesture_frame && !gesture)
}

/// (epoch, revision, outline mode, isolated group, Select and Mask preview) a display copy was
/// made for.
type DisplayKey = (u64, u64, bool, Option<LayerId>, u64);

pub struct VecpixelApp {
    ui: Ui,
    dock: DockState<Tab>,
    last_accent: Option<(Persona, theme::Look, theme::Mode)>,
    composed_revision: Option<u64>,
    seen_epoch: u64,
    /// The view and document the detail render was made for, and the last one asked of the
    /// worker.
    detail_made: Option<DetailKey>,
    detail_sent: Option<DetailKey>,
    /// Whether the last asked view can and should get a detail render, for the document state,
    /// camera scale and proxy scale it was worked out for (`detail::supported` walks a render
    /// copy of the document, so it is not done again every frame).
    detail_supported: Option<(DetailSupportKey, bool)>,
    /// Draws the pictures of shapes, text, tables and frames in cached tiles on its own thread
    /// (`detailtiles`); started on the first detail render.
    detail_worker: Option<crate::detailtiles::Worker>,
    detail_memo: crate::detailtiles::Memo,
    /// How long the worker takes for a render after a document change (a running average).
    detail_cost: std::time::Duration,
    /// `NVP_DETAIL_LOG` set: every detail render's times are written to stderr.
    detail_log: bool,
    /// A finished render of a moved view, held back until composing it does not slow the
    /// moving view down (see `update_detail`).
    detail_ready: Option<(crate::detailtiles::Done, DetailKey)>,
    /// How long composing a detail render takes on this thread (a running average), and when
    /// the last one was composed.
    detail_compose: std::time::Duration,
    detail_composed_at: std::time::Instant,
    /// What the view table was last made for.
    view_made: Option<crate::modeui::ViewKey>,
    /// The pen connection (Wayland only), started on the first frame.
    tablet: Option<crate::tablet::Tablet>,
    /// The pen's pressure and tilt on X11 (XInput 2, `x11pen`), and what it said so far.
    x11_pen: Option<crate::x11pen::X11Pen>,
    x11_merge: crate::x11pen::PenMerge,
    tablet_tried: bool,
    /// When the pen last reported, to ignore the system pointer while it is in use.
    pen_seen: Option<std::time::Instant>,
    /// The mask the canvas showed when it was last composed (`Ui::viewed_mask`).
    composed_view: Option<LayerId>,
    /// Outline mode, isolation, display copy, and whether sharper pictures could be drawn.
    composed_shown: (bool, Option<LayerId>, u64, bool),
    /// The document as shown in outline mode or isolation (see `viewaids`), with its key.
    display: Option<(DisplayKey, Document)>,
    /// The texture limit (bytes) the picture was last composed under.
    composed_budget: u64,
    /// The picture was last composed as a gesture frame (kept parts, maybe at a reduced size);
    /// a full compose follows when the gesture ends even if nothing else changed.
    composed_interactive: bool,
    /// The tab (`Ui::epoch`) whose gesture the compositor keeps parts for, if any.
    gesture_epoch: Option<u64>,
    last_title: String,
    force_close: bool,
    /// Where the panel arrangement is saved, the text last written, and when it was last compared.
    layout_file: Option<PathBuf>,
    layout_saved: Option<Vec<u8>>,
    layout_checked: std::time::Instant,
}

impl VecpixelApp {
    fn new(
        cc: &eframe::CreationContext<'_>,
        demo: bool,
        gpu_watch: std::sync::Arc<crate::gpulost::GpuWatch>,
    ) -> Self {
        egui_extras::install_image_loaders(&cc.egui_ctx);
        // The interface font (Noto Sans), in from the first frame.
        crate::uifont::install(&cc.egui_ctx);
        let layout_file = layout::default_file();
        let dock = layout::load(layout_file.as_deref()).unwrap_or_else(layout::default_dock);

        if let Some(rs) = &cc.wgpu_render_state {
            // Graphics errors go to the log (wgpu would panic by default); a lost device or an
            // out-of-memory error is noted for the UI thread, which keeps the unsaved work.
            crate::gpulost::watch_device(&rs.device, gpu_watch.clone(), Some(cc.egui_ctx.clone()));
            let canvas = GpuCanvas {
                compositor: Compositor::new(&rs.device),
                presenter: Presenter::new(&rs.device, rs.target_format),
            };
            rs.renderer.write().callback_resources.insert(canvas);
        }

        let mut ui = if demo { Ui::demo() } else { Ui::new() };
        ui.saved_revision = ui.doc.revision();
        ui.autosave.dir = crate::recovery::default_dir();
        ui.gpu_watch = gpu_watch;
        if !demo {
            ui.gpu_notifier = crate::gpulost::system_notice();
        }
        // Started again after a lost device: that run must have ended for its copies to show.
        crate::gpulost::wait_for_previous_run();
        let left_behind = ui
            .autosave
            .dir
            .as_deref()
            .map(|d| crate::recovery::pending(d, std::process::id()))
            .unwrap_or_default();
        if !left_behind.is_empty() && !demo {
            ui.recovery_dialog = Some(left_behind);
        }
        let crashed = crate::guardio::crashed_imports();
        if !crashed.is_empty() && !demo {
            ui.crashed_imports = Some(crashed);
        }
        if !demo {
            // Start by choosing what to make, not with a page nobody asked for. If the choice
            // is cancelled the workspace stays empty: no page, until New, Open or a dropped file.
            ui.start_empty();
            // With work to recover, the recovery window is the first thing to see.
            if ui.recovery_dialog.is_none() && ui.crashed_imports.is_none() {
                ui.new_confirmed = true;
                ui.new_dialog = Some(crate::newdoc::NewDocDialog {
                    startup: true,
                    ..Default::default()
                });
            }
        }
        ui.settings_file = crate::settings::Settings::default_file();
        if let Some(tool) = crate::sysclip::ToolClipboard::detect() {
            ui.clip_backend = std::sync::Arc::new(tool);
        }
        ui.settings = crate::settings::Settings::load(ui.settings_file.as_deref());
        // File dialogs start where the last one was confirmed, also after a restart.
        ui.last_dir = ui.settings.last_dir.clone().filter(|d| d.is_dir());
        ui.keymap_file = crate::keymap::Keymap::default_file();
        ui.keymap = crate::keymap::Keymap::load(ui.keymap_file.as_deref());
        ui.workspaces.dir = crate::workspaces::default_dir();
        if !demo && !ui.settings.tour_done && !ui.settings.welcome_hidden {
            ui.start_tour();
        }
        // Only a person's window may ASK about an update check (never headless runs or tests).
        ui.update.reminder_armed = !demo;
        crate::thumbs::set_threads(ui.settings.thumb_threads as usize);
        ui.load_monitor_profile();
        ui.recent = Recent::load(Recent::default_file());
        ui.recent.set_keep(ui.settings.recent_count as usize);
        ui.font_stats = crate::fontstats::load();
        ui.recent_fonts = ui
            .font_stats
            .iter()
            .take(5)
            .map(|(f, _)| f.clone())
            .collect();
        ui.swatches = Swatches::load(Swatches::default_dir(), Swatches::default_file());
        let chosen = ui.settings.swatch_palette.clone();
        ui.swatches.select_slug(&chosen);
        ui.user_presets =
            crate::newdoc::UserPresets::load(crate::newdoc::UserPresets::default_file());
        ui.egui_ctx = Some(cc.egui_ctx.clone());
        ui.start_font_loading(cc.egui_ctx.clone());
        ui.use_portal = !ui.settings.builtin_file_dialog
            && std::env::var("NORSEVECPIXEL_FILE_DIALOG")
                .ok()
                .is_none_or(|v| v != "builtin");
        ui.brush_lib = crate::brushui::new_library(&ui.settings.brush_dirs);
        ui.select_brush(crate::brushlib::BrushRef::Builtin(0));
        if let Some(rs) = &cc.wgpu_render_state {
            ui.adapters = rs
                .available_adapters
                .iter()
                .map(|a| {
                    let i = a.get_info();
                    (i.name, format!("{:?}", i.device_type))
                })
                .collect();
        }
        if let Some(rs) = &cc.wgpu_render_state {
            ui.gpu_report = crate::reportui::GpuInfo::of(&rs.adapter.get_info());
            ui.gpu_share = Some(crate::renderqueue::share_of(&rs.device, &rs.queue));
        }
        ui.gpu_label = cc
            .wgpu_render_state
            .as_ref()
            .map(|rs| rs.adapter.get_info().name)
            .unwrap_or_else(|| "none".into());
        // The window places files in the background (`placement.rs`).
        ui.place_async = true;
        // Files named on the command line open at once.
        if let Some(paths) = START_FILES.get() {
            ui.open_start_files(paths, std::time::Duration::from_secs(8));
        }
        Self {
            ui,
            dock,
            last_accent: None,
            composed_revision: None,
            seen_epoch: 0,
            detail_made: None,
            detail_sent: None,
            detail_supported: None,
            detail_worker: None,
            detail_memo: Default::default(),
            detail_cost: std::time::Duration::ZERO,
            detail_log: std::env::var_os("NVP_DETAIL_LOG").is_some(),
            detail_ready: None,
            detail_compose: std::time::Duration::ZERO,
            detail_composed_at: std::time::Instant::now(),
            view_made: None,
            tablet: None,
            x11_pen: None,
            x11_merge: Default::default(),
            tablet_tried: false,
            pen_seen: None,
            composed_view: None,
            composed_shown: (false, None, 0, false),
            display: None,
            composed_budget: 0,
            composed_interactive: false,
            gesture_epoch: None,
            last_title: String::new(),
            layout_file,
            layout_saved: None,
            layout_checked: std::time::Instant::now(),
            force_close: false,
        }
    }

    /// Re-composites the canvas on the GPU if the document changed since last time.
    /// Writes the panel arrangement when it has changed, checked about once a second.
    fn save_layout_if_changed(&mut self, ctx: &egui::Context) {
        let every = std::time::Duration::from_secs(1);
        if self.layout_checked.elapsed() < every {
            // Frames only happen when something changes; make sure one comes to do the check.
            ctx.request_repaint_after(every);
            return;
        }
        self.layout_checked = std::time::Instant::now();
        if let Some(bytes) = layout::for_saving(ctx, &self.dock)
            && self.layout_saved.as_ref() != Some(&bytes)
        {
            layout::save(self.layout_file.as_deref(), &bytes);
            self.layout_saved = Some(bytes);
        }
    }

    /// Refreshes the Navigator's small picture from a mip level of at most ~512 pixels. Same
    /// rules as the histogram: only while the panel shows, a few times a second, not mid-stroke.
    fn update_navigator(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        use std::time::{Duration, Instant};
        let ui = &mut self.ui;
        let showing = ui
            .navigator_seen
            .is_some_and(|t| t.elapsed() < Duration::from_millis(600));
        let revision = ui.doc.revision();
        if !showing
            || self.composed_revision != Some(revision)
            || ui.navigator.as_ref().is_some_and(|(r, ..)| *r == revision)
        {
            return;
        }
        let waiting = ui.stroke.is_some()
            || ui.mask_stroke.is_some()
            || ui.move_drag.is_some()
            || ui
                .navigator_updated
                .is_some_and(|t| t.elapsed() < Duration::from_millis(250));
        if waiting {
            ctx.request_repaint_after(Duration::from_millis(250));
            return;
        }
        let Some(rs) = frame.wgpu_render_state() else {
            return;
        };
        let renderer = rs.renderer.read();
        let Some(gpu) = renderer.callback_resources.get::<GpuCanvas>() else {
            return;
        };
        let (w, h) = gpu.compositor.size();
        let level = (w.max(h) / 512).max(1).ilog2();
        let Some(((tw, th), pixels)) = gpu.compositor.read_back_level(&rs.device, &rs.queue, level)
        else {
            return;
        };
        // Transparent areas show as a light grey so the page edge stays visible.
        let rgba: Vec<u8> = pixels
            .iter()
            .flat_map(|p| {
                let over = |c: f32| nvp_color::linear_to_srgb(c * p[3] + 0.8 * (1.0 - p[3]));
                [over(p[0]), over(p[1]), over(p[2])]
                    .map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
            })
            .collect::<Vec<u8>>()
            .chunks(3)
            .flat_map(|c| [c[0], c[1], c[2], 255])
            .collect();
        let image = egui::ColorImage::from_rgba_unmultiplied([tw as usize, th as usize], &rgba);
        let texture = ctx.load_texture("navigator", image, egui::TextureOptions::LINEAR);
        ui.navigator = Some((revision, texture, (w, h)));
        ui.navigator_updated = Some(Instant::now());
    }

    /// While the export window is open: reads the composited picture back for its size
    /// estimate (at most `MAX_SOURCE_SIDE` on the long side: a smaller mip level of bigger
    /// canvases) and a small picture for its preview card. Once per document state.
    fn update_export_source(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let ui = &mut self.ui;
        if ui.export_dialog.is_none() {
            return;
        }
        let key = (ui.epoch, ui.doc.revision());
        if ui.export_ui.source_key == Some(key) || self.composed_revision != Some(key.1) {
            return;
        }
        let Some(rs) = frame.wgpu_render_state() else {
            return;
        };
        let renderer = rs.renderer.read();
        let Some(gpu) = renderer.callback_resources.get::<GpuCanvas>() else {
            return;
        };
        let (w, h) = gpu.compositor.size();
        let level_for = |side: u32| {
            let mut level = 0;
            while (w.max(h) >> level) > side && level < 31 {
                level += 1;
            }
            level
        };
        let Some(((sw, sh), pixels)) = gpu.compositor.read_back_level(
            &rs.device,
            &rs.queue,
            level_for(crate::exportsize::MAX_SOURCE_SIDE),
        ) else {
            return;
        };
        let preview = gpu
            .compositor
            .read_back_level(&rs.device, &rs.queue, level_for(256))
            .map(|((pw, ph), px)| {
                let rgba: Vec<u8> = px
                    .iter()
                    .flat_map(|p| nvp_color::linear_to_rgba8(*p))
                    .collect();
                let image =
                    egui::ColorImage::from_rgba_unmultiplied([pw as usize, ph as usize], &rgba);
                ctx.load_texture("export_preview", image, egui::TextureOptions::LINEAR)
            });
        let canvas = ui.doc.canvas_size();
        ui.set_export_source(
            key,
            crate::exportsize::Source {
                width: sw,
                height: sh,
                pixels,
                canvas,
            },
            preview,
        );
    }

    /// Makes the small picture of a snapshot that was just taken, from the composited picture
    /// (the document has not changed since, so it is the picture of the snapshot).
    fn update_snapshot_thumb(&mut self, frame: &eframe::Frame) {
        let Some(id) = self.ui.snapshot_thumb_request else {
            return;
        };
        if self.composed_revision != Some(self.ui.doc.revision()) {
            return;
        }
        self.ui.snapshot_thumb_request = None;
        if let Some(t) = self.canvas_thumb(frame) {
            self.ui.doc.set_snapshot_thumb(id, t);
            self.ui.snapshot_textures.remove(&id);
        }
    }

    /// A small picture of the composited canvas (at most `MAX_THUMB` per side, on a light grey
    /// page so transparent areas show).
    fn canvas_thumb(&self, frame: &eframe::Frame) -> Option<nvp_core::Thumb> {
        let rs = frame.wgpu_render_state()?;
        let renderer = rs.renderer.read();
        let gpu = renderer.callback_resources.get::<GpuCanvas>()?;
        let (w, h) = gpu.compositor.size();
        let level = w
            .max(h)
            .div_ceil(nvp_core::MAX_THUMB)
            .max(1)
            .next_power_of_two()
            .ilog2();
        let ((tw, th), pixels) = gpu
            .compositor
            .read_back_level(&rs.device, &rs.queue, level)?;
        let rgba: Vec<u8> = pixels
            .iter()
            .flat_map(|p| {
                let over = |c: f32| nvp_color::linear_to_srgb(c * p[3] + 0.8 * (1.0 - p[3]));
                let to8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
                [to8(over(p[0])), to8(over(p[1])), to8(over(p[2])), 255]
            })
            .collect();
        nvp_core::Thumb::new(tw, th, rgba)
    }

    /// Puts a fresh picture of the document into it, to be saved with the file.
    fn refresh_preview(&mut self, frame: &eframe::Frame) {
        self.compose_if_changed(frame);
        if let Some(t) = self.canvas_thumb(frame) {
            self.ui.doc.set_preview(t);
        }
    }

    /// Refreshes the histogram from a small mip level of the composited picture. Only while the
    /// panel is showing, at most about four times a second, and not in the middle of a stroke.
    fn update_histogram(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        use std::time::{Duration, Instant};
        let ui = &mut self.ui;
        let showing = ui
            .histogram_seen
            .is_some_and(|t| t.elapsed() < Duration::from_millis(600));
        let revision = ui.doc.revision();
        if !showing
            || self.composed_revision != Some(revision)
            || ui.viewed_mask().is_some()
            || ui.histogram.as_ref().is_some_and(|(r, _)| *r == revision)
        {
            return;
        }
        let waiting = ui.stroke.is_some()
            || ui.mask_stroke.is_some()
            || ui.move_drag.is_some()
            || ui
                .histogram_updated
                .is_some_and(|t| t.elapsed() < Duration::from_millis(250));
        if waiting {
            ctx.request_repaint_after(Duration::from_millis(250));
            return;
        }
        let Some(rs) = frame.wgpu_render_state() else {
            return;
        };
        let renderer = rs.renderer.read();
        let Some(gpu) = renderer.callback_resources.get::<GpuCanvas>() else {
            return;
        };
        // The smallest level that is still at most 1024 pixels on its long side.
        let (w, h) = gpu.compositor.size();
        let level = (w.max(h) / 1024).max(1).ilog2();
        if let Some((_, pixels)) = gpu.compositor.read_back_level(&rs.device, &rs.queue, level) {
            ui.histogram = Some((revision, nvp_raster::Histogram::of(&pixels)));
            ui.histogram_updated = Some(Instant::now());
        }
    }

    /// Answers a pick of the Eyedropper tool from the composited picture: reads only the pixels
    /// around the pointer from the GPU and averages them in linear light.
    fn run_eyedropper(&mut self, frame: &eframe::Frame) {
        let Some(req) = self.ui.eyedropper.request.take() else {
            return;
        };
        self.compose_if_changed(frame);
        let side = self.ui.eyedropper.size.side();
        // One read covers both the averaged square and the magnifier's cells.
        let reach = if req.want_grid {
            side.max(crate::eyedropper::LOUPE_CELLS)
        } else {
            side
        };
        let sample = (|| {
            let rs = frame.wgpu_render_state()?;
            let renderer = rs.renderer.read();
            let gpu = renderer.callback_resources.get::<GpuCanvas>()?;
            let half = i64::from(reach / 2);
            let (region, pixels) = gpu.compositor.read_region(
                &rs.device,
                &rs.queue,
                i64::from(req.x) - half,
                i64::from(req.y) - half,
                reach,
                reach,
            )?;
            crate::eyedropper::Sample::from_region(
                region,
                &pixels,
                (req.x, req.y),
                side,
                req.want_grid,
                self.ui.doc.blend_space(),
            )
        })();
        self.ui.eyedropper_result(req, sample);
        if let Some(ctx) = &self.ui.egui_ctx {
            ctx.request_repaint();
        }
    }

    /// Makes (or drops) the display copy of the document for outline mode and isolation.
    fn refresh_display(&mut self) {
        if !self.ui.display_differs() {
            self.display = None;
            return;
        }
        let key = (
            self.ui.epoch,
            self.ui.doc.revision(),
            self.ui.outline_mode,
            self.ui.isolated(),
            self.ui.display_gen(),
        );
        if self.display.as_ref().is_some_and(|(k, _)| *k == key) {
            return;
        }
        self.display = self.ui.display_document().map(|d| (key, d));
    }

    /// Composes the full picture when the document or what is shown changed. Used by every
    /// caller that needs the real picture (exports, previews, the eyedropper ...).
    fn compose_if_changed(&mut self, frame: &eframe::Frame) {
        self.compose_with(frame, None, false);
    }

    /// The per-frame compose of the window: while layers are being dragged (`gesture_layers`)
    /// it keeps what lies below and above them and may draw a slow document smaller (see
    /// `nvp_gpu::compositor::interaction`); otherwise, and once the drag ends, the full compose.
    fn compose_frame(&mut self, frame: &eframe::Frame) {
        let gesture = self.ui.gesture_layers();
        self.compose_with(frame, gesture, true);
    }

    /// Lets go of the parts kept for a gesture that has ended (their textures go back to the pool).
    fn end_gesture(&mut self, frame: &eframe::Frame) {
        if self.gesture_epoch.take().is_none() {
            return;
        }
        if let Some(rs) = frame.wgpu_render_state()
            && let Some(gpu) = rs
                .renderer
                .write()
                .callback_resources
                .get_mut::<GpuCanvas>()
        {
            gpu.compositor.end_interaction();
        }
    }

    /// `per_frame`: called by the window's frame, which alone starts and ends gestures; other
    /// callers compose in full and leave the kept parts alone.
    fn compose_with(
        &mut self,
        frame: &eframe::Frame,
        gesture: Option<Vec<LayerId>>,
        per_frame: bool,
    ) {
        // A tab opened this frame draws its sharper pictures too; once the fonts arrive, text
        // shown larger is composed again with them.
        self.ui.ensure_sharp_painter();
        let revision = self.ui.doc.revision();
        let view = self.ui.viewed_mask();
        let budget = u64::from(self.ui.settings.texture_limit_mb) * 1024 * 1024;
        let shown = (
            self.ui.outline_mode,
            self.ui.isolated(),
            self.ui.display_gen(),
            self.ui.fonts.get().is_some(),
        );
        // Mask view and the display copies (outline, isolation, previews) are always composed
        // in full.
        let gesture = gesture.filter(|_| view.is_none() && !self.ui.display_differs());
        let same = self.composed_revision == Some(revision)
            && self.composed_view == view
            && self.composed_budget == budget
            && self.composed_shown == shown;
        if !compose_needed(same, self.composed_interactive, gesture.is_some()) {
            if per_frame && gesture.is_none() {
                self.end_gesture(frame);
            }
            return;
        }
        self.refresh_display();
        let kept = if self.ui.anim.playing && self.display.is_none() && view.is_none() {
            self.ui.ram_preview_frame()
        } else {
            None
        };
        // A kept frame is shown whole: no kept parts of a playback gesture are needed.
        let gesture = if kept.is_some() { None } else { gesture };
        let Some(rs) = frame.wgpu_render_state() else {
            return;
        };
        let mut renderer = rs.renderer.write();
        if let Some(gpu) = renderer.callback_resources.get_mut::<GpuCanvas>() {
            gpu.compositor.set_texture_budget(budget);
            let doc = self.display.as_ref().map_or(&self.ui.doc, |(_, d)| d);
            // Kept parts never outlive a tab switch (layer ids are per document).
            if self.gesture_epoch != Some(self.ui.epoch) {
                gpu.compositor.end_interaction();
            }
            match (view, &gesture) {
                (Some(id), _) => {
                    gpu.compositor.end_interaction();
                    gpu.compositor
                        .compose_mask_view(&rs.device, &rs.queue, doc, id);
                }
                (None, Some(moving)) => {
                    gpu.compositor.begin_interaction(moving);
                    gpu.compositor
                        .compose_interactive(&rs.device, &rs.queue, doc);
                    self.gesture_epoch = Some(self.ui.epoch);
                    // Playback frames composed at full size are kept for the RAM preview
                    // (`encode_frame` refuses reduced ones).
                    if self.ui.anim.playing && self.display.is_none() {
                        self.ui
                            .ram_preview_keep(&rs.device, &rs.queue, &gpu.compositor);
                    }
                }
                (None, None) => {
                    if per_frame {
                        gpu.compositor.end_interaction();
                        self.gesture_epoch = None;
                    }
                    // Playback: a frame kept by the RAM preview is shown as it is; a frame
                    // composed now is kept for the next time round.
                    let shown = kept.is_some_and(|(tex, pipes)| {
                        gpu.compositor
                            .show_frame(&rs.device, &rs.queue, &pipes, &tex)
                    });
                    if !shown {
                        gpu.compositor.compose(&rs.device, &rs.queue, doc);
                        if self.ui.anim.playing && self.display.is_none() {
                            self.ui
                                .ram_preview_keep(&rs.device, &rs.queue, &gpu.compositor);
                        }
                    }
                }
            }
            self.composed_interactive = gesture.is_some();
            self.composed_shown = shown;
            self.composed_revision = Some(revision);
            self.composed_view = view;
            self.composed_budget = budget;
            self.ui.gpu_texture_bytes = gpu.compositor.layer_texture_bytes();
            self.ui.gpu_max_side = gpu.compositor.max_side();
            self.ui.gpu_too_big = gpu.compositor.too_big();
            self.ui.proxy_scale = gpu.compositor.proxy_scale().min(1.0);
            self.ui.gpu_skipped_layers = gpu.compositor.skipped_layers();
            self.ui.gpu_over_budget = gpu.compositor.over_budget();
        }
    }
}

impl VecpixelApp {
    /// Keeps the sharp "detail" picture of the document in step with the view (see `detail.rs`).
    /// Gives the presenter the table that shows the picture as the colour mode, the proof and the
    /// monitor ask for (made again only when one of them changes).
    fn update_view_table(&mut self, frame: &eframe::Frame) {
        let Some(rs) = frame.wgpu_render_state() else {
            return;
        };
        let key = self.ui.view_setup_key();
        if self.view_made == Some(key) {
            return;
        }
        let table = match self.ui.build_view_table() {
            Ok(t) => t,
            Err(why) => {
                self.ui.message = Some(format!("Colour setup not used: {why}"));
                None
            }
        };
        self.view_made = Some(key);
        let mut renderer = rs.renderer.write();
        if let Some(gpu) = renderer.callback_resources.get_mut::<GpuCanvas>() {
            gpu.presenter.set_view_lut(
                &rs.device,
                &rs.queue,
                table.as_ref().map(|t| (t.n, t.data.as_slice())),
                key.gamut,
            );
        }
    }

    fn update_detail(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let Some(rs) = frame.wgpu_render_state() else {
            return;
        };
        self.refresh_display();
        let doc = self.display.as_ref().map_or(&self.ui.doc, |(_, d)| d);
        let shown = (
            self.ui.outline_mode,
            self.ui.isolated(),
            self.ui.display_gen(),
        );
        let state = (self.ui.epoch, doc.revision(), shown);
        let wanted = self
            .ui
            .view
            .detail
            .filter(|_| self.ui.has_document && !self.ui.pixel_preview);
        // While a button or the pen is down and the document changes under it (a drag, a scale,
        // a Free Transform handle, a stroke, a slider), no sharp render is made: each one would
        // walk every layer again and wait for the worker. The plain picture shows meanwhile and
        // one sharp render follows the release.
        if wanted.is_some() {
            // Playback counts as a gesture: one sharp render follows when it stops.
            let gesture =
                ctx.input(|i| i.pointer.any_down()) || self.ui.stylus.down || self.ui.anim.playing;
            match detail_gate(gesture, self.detail_made.map(DetailKey::state), state) {
                DetailGate::Go => {}
                DetailGate::Hold => return,
                DetailGate::HoldAndClear => {
                    self.detail_made = None;
                    self.detail_sent = None;
                    self.detail_ready = None;
                    if let Some(w) = &mut self.detail_worker {
                        w.cancel();
                    }
                    let mut renderer = rs.renderer.write();
                    if let Some(gpu) = renderer.callback_resources.get_mut::<GpuCanvas>() {
                        gpu.compositor.clear_detail();
                    }
                    return;
                }
            }
        }
        let wanted = wanted.filter(|req| {
            let scale = req.camera.a.hypot(req.camera.b);
            let key = (state, scale.to_bits(), self.ui.proxy_scale.to_bits());
            match self.detail_supported {
                Some((k, ok)) if k == key => ok,
                _ => {
                    let ok = crate::detail::supported(doc, scale)
                        && (crate::detail::worth_it(doc) || self.ui.proxy_scale < 1.0);
                    self.detail_supported = Some((key, ok));
                    ok
                }
            }
        });
        let Some(req) = wanted else {
            self.detail_made = None;
            self.detail_sent = None;
            if let Some(w) = &mut self.detail_worker {
                w.cancel();
            }
            let mut renderer = rs.renderer.write();
            if let Some(gpu) = renderer.callback_resources.get_mut::<GpuCanvas>() {
                gpu.compositor.clear_detail();
            }
            return;
        };
        // The camera's parts of a pixel are rounded the way the tiles are drawn.
        let view = crate::detailtiles::quantised(nvp_gpu::DetailView {
            camera: req.camera,
            size: req.size,
            nearest: true,
        });
        let asked = DetailKey {
            epoch: self.ui.epoch,
            revision: doc.revision(),
            camera: view.camera,
            size: view.size,
            shown,
        };
        if self.detail_made == Some(asked) {
            return;
        }
        let started = std::time::Instant::now();
        // A detail render of another document state must not be shown; one of another view is
        // shown (placed by its own camera) until the new one arrives.
        let doc_changed = self.detail_made.is_some_and(|m| {
            m.epoch != asked.epoch || m.revision != asked.revision || m.shown != asked.shown
        });
        let stale = self.detail_made.is_some_and(|m| {
            m.epoch != asked.epoch
                || m.revision != asked.revision
                || m.size != asked.size
                || m.shown != asked.shown
        });
        let worker = self.detail_worker.get_or_insert_with(|| {
            let ctx = ctx.clone();
            crate::detailtiles::Worker::new(
                crate::detailtiles::KEEP_BYTES,
                Some(std::sync::Arc::new(move || ctx.request_repaint())),
            )
        });
        let mut wait = std::time::Duration::ZERO;
        if self.detail_sent != Some(asked) {
            let layers = crate::detailtiles::collect(
                doc,
                view,
                self.ui.fonts.get().is_some(),
                &mut self.detail_memo,
                (asked.epoch, asked.revision, shown.0, shown.1, shown.2),
            );
            worker.request(crate::detailtiles::Request {
                view,
                layers,
                fonts: Some(self.ui.fonts.clone()),
                outline: self.ui.outline_mode,
            });
            self.detail_sent = Some(asked);
            // After an edit (or when there is nothing sharp to show yet) a quick render is
            // waited for, so the edit does not flash the plain picture for a frame; a moved or
            // zoomed view keeps showing the last render meanwhile and never waits.
            if (doc_changed || self.detail_made.is_none()) && self.detail_cost <= DETAIL_WAIT {
                wait = DETAIL_WAIT;
            }
        }
        // The newest answer (always for `detail_sent`: the worker hands out nothing older).
        let arrived = if wait.is_zero() {
            worker.poll()
        } else {
            worker.wait(wait)
        };
        if let (Some(d), Some(key)) = (arrived, self.detail_sent) {
            if self.detail_made.is_none_or(|m| {
                m.epoch != key.epoch || m.revision != key.revision || m.shown != key.shown
            }) {
                self.detail_cost = (self.detail_cost * 3 + d.took) / 4;
            }
            self.detail_ready = Some((d, key));
        } else if !wait.is_zero() {
            // Too slow to wait for: do not wait again until a render shows it is quick.
            self.detail_cost = self.detail_cost.max(DETAIL_WAIT * 2);
        }
        // An answer for another document state than the one shown now is never composed.
        if self.detail_ready.as_ref().is_some_and(|(_, k)| {
            k.epoch != asked.epoch || k.revision != asked.revision || k.shown != asked.shown
        }) {
            self.detail_ready = None;
        }
        let Some((done, key)) = self.detail_ready.take() else {
            if stale {
                self.detail_made = None;
                let mut renderer = rs.renderer.write();
                if let Some(gpu) = renderer.callback_resources.get_mut::<GpuCanvas>() {
                    gpu.compositor.clear_detail();
                }
            }
            return;
        };
        // Composing a big document takes this thread a while; while only the view moves, the
        // older render (placed by its camera) is shown and new ones are composed at most every
        // three compose times, so most frames of a pan or zoom stay quick.
        let gap = self.detail_compose * 3;
        let since = self.detail_composed_at.elapsed();
        if !stale && self.detail_made.is_some() && since < gap {
            self.detail_ready = Some((done, key));
            ctx.request_repaint_after(gap - since);
            return;
        }
        self.compose_if_changed(frame);
        let doc = self.display.as_ref().map_or(&self.ui.doc, |(_, d)| d);
        let composing = std::time::Instant::now();
        let mut renderer = rs.renderer.write();
        let ok = renderer
            .callback_resources
            .get_mut::<GpuCanvas>()
            .is_some_and(|gpu| {
                gpu.compositor
                    .compose_detail(&rs.device, &rs.queue, doc, done.view, done.pictures)
            });
        let took = composing.elapsed();
        self.detail_compose = (self.detail_compose * 3 + took) / 4;
        self.detail_composed_at = std::time::Instant::now();
        if ok {
            // Shown until the next answer; when the view moved on meanwhile, the newer request
            // is still out and its answer comes later.
            self.detail_made = Some(key);
            ctx.request_repaint();
        } else if stale {
            // Could not be made: the old render shows another document state.
            self.detail_made = None;
            if let Some(gpu) = renderer.callback_resources.get_mut::<GpuCanvas>() {
                gpu.compositor.clear_detail();
            }
        }
        if self.detail_log {
            eprintln!(
                "detail: worker {:?} ({} tiles drawn, {} reused, {} MB cached), waited {:?}, \
                 composed in {:?}, ui thread {:?}",
                done.took,
                done.stats.drawn,
                done.stats.reused,
                done.stats.bytes / 1_000_000,
                wait,
                composing.elapsed(),
                started.elapsed()
            );
        }
    }

    /// The picture of canvas area `rect` made `scale` times as big, drawn again at that size so
    /// shapes and text stay sharp; `None` when that cannot be done (then the plain picture is
    /// scaled).
    fn export_sharp(
        &mut self,
        frame: &eframe::Frame,
        rect: (i32, i32, u32, u32),
        scale: f32,
    ) -> Option<(u32, u32, Vec<[f32; 4]>)> {
        let rs = frame.wgpu_render_state()?;
        let doc = &self.ui.doc;
        if scale <= 1.0 || !crate::detail::worth_it(doc) || !crate::detail::supported(doc, scale) {
            return None;
        }
        let mut renderer = rs.renderer.write();
        let gpu = renderer.callback_resources.get_mut::<GpuCanvas>()?;
        let limit = gpu.compositor.max_side().min(8192);
        let (tw, th) = (
            (rect.2 as f32 * scale).round() as u32,
            (rect.3 as f32 * scale).round() as u32,
        );
        if tw == 0 || th == 0 || tw > limit || th > limit {
            return None;
        }
        let camera = nvp_core::Transform::translate(-(rect.0 as f32), -(rect.1 as f32))
            .then(nvp_core::Transform::scale_about(scale, scale, (0.0, 0.0)));
        let view = nvp_gpu::DetailView {
            camera,
            size: (tw, th),
            nearest: false,
        };
        let pictures = crate::detail::pictures(doc, &view, self.ui.fonts.get());
        let ok = gpu
            .compositor
            .compose_detail(&rs.device, &rs.queue, doc, view, pictures);
        let out = ok
            .then(|| gpu.compositor.read_detail(&rs.device, &rs.queue))
            .flatten()
            .map(|((w, h), px)| (w, h, px));
        gpu.compositor.clear_detail();
        self.detail_made = None;
        self.detail_sent = None;
        out
    }

    /// Writes the pictures an export asks for (see `exportui`). Returns what to tell the user.
    fn run_export(
        &mut self,
        frame: &eframe::Frame,
        scope: crate::exportui::Scope,
    ) -> Result<String, String> {
        use crate::exportui::{LayerInfo, PageInfo, Source};
        let setup = self.ui.export_edit();
        if setup.folder.trim().is_empty() {
            return Err("Choose a folder in the Export panel first".into());
        }
        let folder = PathBuf::from(setup.folder.trim());
        std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        let doc_name = self
            .ui
            .current_path
            .as_ref()
            .and_then(|p| p.file_stem())
            .map_or_else(
                || "untitled".to_string(),
                |n| n.to_string_lossy().into_owned(),
            );
        let pages: Vec<PageInfo> = self
            .ui
            .pages()
            .iter()
            .map(|a| PageInfo {
                name: a.name.clone(),
                rect: (a.x, a.y, a.width, a.height),
            })
            .collect();
        let layers: Vec<LayerInfo> = self
            .ui
            .selection()
            .into_iter()
            .filter_map(|id| {
                let name = self.ui.doc.layer(id)?.name.clone();
                let rect = self.ui.doc.canvas_bounds(id).and_then(|b| {
                    let (x0, y0) = (b.x0.floor() as i32, b.y0.floor() as i32);
                    let (w, h) = (
                        (b.x1.ceil() as i32 - x0).max(0) as u32,
                        (b.y1.ceil() as i32 - y0).max(0) as u32,
                    );
                    (w > 0 && h > 0).then_some((x0, y0, w, h))
                });
                Some(LayerInfo { id, name, rect })
            })
            .collect();
        let canvas = self.ui.doc.canvas_size();
        let plan =
            crate::exportui::plan(&setup, &doc_name, &folder, canvas, &pages, &layers, scope);
        if plan.items.is_empty() {
            return Err(if plan.skipped.is_empty() {
                "Nothing to export: tick presets for slices, pages, the whole picture or layers"
                    .into()
            } else {
                format!("Nothing to export ({})", plan.skipped.join("; "))
            });
        }
        // The whole composite, read from the GPU once for every item that needs it.
        let needs_canvas = plan
            .items
            .iter()
            .any(|i| i.preset.format.is_raster() && !matches!(i.source, Source::Layer(_)));
        let canvas_pixels = if needs_canvas {
            self.compose_if_changed(frame);
            let rs = frame.wgpu_render_state().ok_or("no GPU")?;
            let renderer = rs.renderer.read();
            let gpu = renderer
                .callback_resources
                .get::<GpuCanvas>()
                .ok_or("no GPU canvas")?;
            if gpu.compositor.is_proxy() {
                // A canvas longer than the card allows: the exact picture comes from the processor.
                nvp_raster::composite_document(&self.ui.doc)
            } else {
                gpu.compositor
                    .read_back(&rs.device, &rs.queue)
                    .ok_or("could not read the canvas back from the GPU")?
            }
        } else {
            Vec::new()
        };
        let max_side = nvp_core::export::MAX_OUTPUT_SIDE;
        let (mut written, mut failed) = (0usize, Vec::new());
        for item in &plan.items {
            let p = &item.preset;
            let result: Result<(), String> = (|| match p.format {
                nvp_core::OutFormat::Svg => {
                    let (doc, fonts) = (&self.ui.doc, self.ui.fonts.get());
                    let notes = guardio::write_part("export.svg", &item.file, |tmp| {
                        nvp_io::svg_shapes::write_svg_fonts(tmp, doc, &Default::default(), fonts)
                    })?;
                    self.ui.import_notes = notes;
                    self.ui.notes_from_export = true;
                    Ok(())
                }
                nvp_core::OutFormat::Pdf => self.ui.export_pdf(&item.file).map(|_| ()),
                _ => {
                    let mut picture = match item.source {
                        Source::Layer(id) => {
                            // The layer alone on a transparent canvas, shown even if hidden.
                            let mut d = self.ui.doc.clone();
                            if let Some(l) = d.layer_mut(id) {
                                l.visible = true;
                            }
                            let pm = nvp_raster::composite_layers(&d, &[id]);
                            let straight: Vec<[f32; 4]> = pm
                                .iter()
                                .map(|q| {
                                    if q[3] <= 1e-6 {
                                        [0.0; 4]
                                    } else {
                                        [q[0] / q[3], q[1] / q[3], q[2] / q[3], q[3]]
                                    }
                                })
                                .collect();
                            nvp_raster::crop_scale_in(
                                &straight,
                                canvas.0,
                                canvas.1,
                                item.rect,
                                p.scale,
                                max_side,
                                self.ui.doc.blend_space(),
                            )
                        }
                        _ => self.export_sharp(frame, item.rect, p.scale).or_else(|| {
                            nvp_raster::crop_scale_in(
                                &canvas_pixels,
                                canvas.0,
                                canvas.1,
                                item.rect,
                                p.scale,
                                max_side,
                                self.ui.doc.blend_space(),
                            )
                        }),
                    }
                    .ok_or("the area is empty")?;
                    // JPEG has no transparency: white unless a colour was chosen.
                    let bg = p
                        .background
                        .or((p.format == nvp_core::OutFormat::Jpeg).then_some([255, 255, 255]));
                    if let Some(bg) = bg {
                        nvp_raster::flatten_on_in(&mut picture.2, bg, self.ui.doc.blend_space());
                    }
                    let options = nvp_io::ExportOptions {
                        jpeg_quality: p.jpeg_quality,
                        profile: crate::exportui::profile_of(&p.profile),
                        custom: None,
                        sixteen_bit: self.ui.doc.is_deep() || self.ui.doc.is_float(),
                        float32: false,
                        output: nvp_io::Output::Rgb,
                        indexed: None,
                        blend: self.ui.doc.blend_space(),
                        animation: None,
                        display: self.ui.doc.scene_view(),
                    };
                    guardio::write_part("export.image", &item.file, |tmp| {
                        nvp_io::write_image_linear_with(
                            tmp, picture.0, picture.1, &picture.2, &options,
                        )
                    })
                }
            })();
            match result {
                Ok(()) => written += 1,
                Err(e) => failed.push(format!(
                    "{}: {e}",
                    item.file
                        .file_name()
                        .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
                )),
            }
        }
        let mut msg = format!("Exported {written} file(s) to {}", folder.display());
        if !failed.is_empty() {
            msg.push_str(&format!(
                " · {} failed ({})",
                failed.len(),
                failed.join("; ")
            ));
        }
        if !plan.skipped.is_empty() {
            msg.push_str(&format!(" · skipped: {}", plan.skipped.join("; ")));
        }
        if written == 0 { Err(msg) } else { Ok(msg) }
    }

    fn run_pending_file(&mut self, frame: &eframe::Frame) {
        let Some((action, path)) = self.ui.pending_file.take() else {
            return;
        };
        let result: Result<String, String> = match action {
            FileAction::Open => self.ui.open_in_background(&path),
            FileAction::Place => {
                // In the background: the job says how it went when the file is in.
                self.ui.message = None;
                self.ui.place_files(vec![path.clone()], false, false);
                Ok(self
                    .ui
                    .message
                    .take()
                    .unwrap_or_else(|| format!("Placing {}...", path.display())))
            }
            FileAction::Export => self.export_image(frame, &path),
            FileAction::ExportArtboards => self.export_artboards(frame, &path),
            FileAction::ExportPdf => self.ui.export_pdf(&path),
            FileAction::Save => {
                self.refresh_preview(frame);
                self.ui.save_nvp(path)
            }
            FileAction::ProfileFile => self.ui.choose_export_profile(&path),
            FileAction::ColourProfile => self.ui.colour_profile_chosen(&path),
            FileAction::LoadLut => self.ui.add_lut_file(&path),
            FileAction::ImportAudio => self
                .ui
                .audio_import(&path)
                .map(|_| "Added the sound to the timeline".to_string()),
            FileAction::ImportLottie => self.ui.lottie_import(&path),
            FileAction::ExportLottie => self.ui.lottie_export(&path),
            FileAction::MemeAnimated => self.ui.meme_anim_export_to(&path),
            FileAction::TemplatePicture => self.ui.template_picture_chosen(&path),
            FileAction::SaveTemplate => self
                .ui
                .template_save("", Some(&path))
                .map(|p| format!("Saved the template {}", p.display())),
            FileAction::ImportTemplate => self.ui.template_import(&path),
            FileAction::ImportBrushes => self.ui.import_brushes(&path),
            FileAction::ExportBrushes => self.ui.export_brushes(&path),
            FileAction::BrushTip => self.ui.load_brush_tip(&path),
            FileAction::DualTip => self.ui.load_dual_tip(&path),
            FileAction::BrushTexture => self.ui.load_brush_texture(&path),
            FileAction::PickFolder => self.ui.folder_picked(path),
            FileAction::LoadPalette => self.ui.load_palette_file(&path),
            FileAction::SavePalette => self.ui.save_palette_file(&path),
            FileAction::ImportMacro => self.ui.import_macro(&path),
            FileAction::AiWorkflow => self.ui.choose_ai_workflow(&path),
            FileAction::LoadData => self.ui.data_merge_load(&path),
            FileAction::AddPattern => self.ui.add_pattern_file(&path),
            FileAction::ExportMacro => self.ui.export_macro(&path),
            FileAction::ImportShortcuts => self.ui.import_shortcuts(&path),
            FileAction::ExportShortcuts => self.ui.export_shortcuts(&path),
            FileAction::PlaceSmart | FileAction::ReplaceSmart | FileAction::ExportSmart => {
                self.ui.smart_file_chosen(action, &path)
            }
        };
        self.ui.finish_save(action, result.is_ok());
        self.ui.message = Some(match result {
            Ok(m) => m,
            Err(e) => format!("{} failed: {e}", action.title()),
        });
    }

    /// Saves every artboard as its own picture: `<name>_<artboard name>.<extension>`.
    fn export_artboards(
        &mut self,
        frame: &eframe::Frame,
        path: &std::path::Path,
    ) -> Result<String, String> {
        if is_svg(path) || is_psd(path) || is_ora(path) {
            return Err("artboards are saved as PNG, JPEG, WebP or TIFF".into());
        }
        let pages = self.ui.pages();
        if let Some(done) = self.ui.export_with_plugin(path) {
            return done;
        }
        self.compose_if_changed(frame);
        let rs = frame.wgpu_render_state().ok_or("no GPU")?;
        let renderer = rs.renderer.read();
        let gpu = renderer
            .callback_resources
            .get::<GpuCanvas>()
            .ok_or("no GPU canvas")?;
        let proxy = gpu.compositor.is_proxy();
        let (cw, ch) = if proxy {
            self.ui.doc.canvas_size()
        } else {
            gpu.compositor.size()
        };
        let pixels = if proxy {
            nvp_raster::composite_document(&self.ui.doc)
        } else {
            gpu.compositor
                .read_back(&rs.device, &rs.queue)
                .ok_or("could not read the canvas back from the GPU")?
        };
        let names: Vec<&str> = pages.iter().map(|a| a.name.as_str()).collect();
        let files = crate::artboards::export_paths(path, &names);
        let mut options = self.ui.export_options_for(path);
        // Shrinking and the background follow the document's blend space.
        options.blend = self.ui.doc.blend_space();
        // Every artboard is scaled like the canvas in the export window.
        let scale = {
            let (tw, _) = self.ui.export_target();
            f64::from(tw) / f64::from(self.ui.doc.canvas_size().0.max(1))
        };
        let background = self.ui.export_background(path);
        let mut written = 0;
        for (page, file) in pages.iter().zip(&files) {
            let frame = (page.x, page.y, page.width, page.height);
            let Some((w, h, part)) = crate::artboards::crop_pixels(&pixels, cw, ch, frame) else {
                continue; // an artboard entirely off the canvas has nothing to save
            };
            let side = |v: u32| ((f64::from(v) * scale).round() as u32).max(1);
            let (w, h, part) = crate::exportsize::prepare_in(
                part,
                w,
                h,
                (side(w), side(h)),
                background,
                options.blend,
            );
            guardio::write_part("export.image", file, |tmp| {
                nvp_io::write_image_linear_with(tmp, w, h, &part, &options)
            })
            .map_err(|e| format!("{}: {e}", file.display()))?;
            written += 1;
        }
        let dir = path
            .parent()
            .map_or_else(String::new, |p| format!(" in {}", p.display()));
        Ok(format!("Exported {written} artboard(s){dir}"))
    }

    fn export_image(
        &mut self,
        frame: &eframe::Frame,
        path: &std::path::Path,
    ) -> Result<String, String> {
        if is_psd(path) {
            let doc = &self.ui.doc;
            let notes = guardio::write_layered("psd", path, doc)?;
            let layers = self.ui.doc.walk().len();
            self.ui.import_notes = notes;
            self.ui.notes_from_export = true;
            return Ok(format!(
                "Exported {} (PSD file with {layers} layers)",
                path.display()
            ));
        }
        if is_ora(path) {
            let doc = &self.ui.doc;
            let notes = guardio::write_layered("ora", path, doc)?;
            let layers = self.ui.doc.walk().len();
            self.ui.import_notes = notes;
            self.ui.notes_from_export = true;
            return Ok(format!(
                "Exported {} (OpenRaster file with {layers} layers)",
                path.display()
            ));
        }
        if is_svg(path) {
            let (doc, opts, fonts) = (&self.ui.doc, &self.ui.svg_options, self.ui.fonts.get());
            let notes = guardio::write_part("export.svg", path, |tmp| {
                nvp_io::svg_shapes::write_svg_fonts(tmp, doc, opts, fonts)
            })?;
            self.ui.import_notes = notes;
            self.ui.notes_from_export = true;
            return Ok(format!(
                "Exported {} (shapes stay editable shapes)",
                path.display()
            ));
        }
        // Indexed colour: PNG only, with the palette and dither as they are now.
        let mut options = self.ui.export_options_for(path);
        // An animation: the visible top-level layers are the frames (GIF, or PNG as APNG).
        if let Some(anim) = options.animation {
            return self.ui.export_animation(path, &anim);
        }
        // Shrinking and the background follow the document's blend space.
        options.blend = self.ui.doc.blend_space();
        // The size and background chosen in the export window.
        let target = self.ui.export_target();
        let background = self.ui.export_background(path);
        // Floating-point files get the exact values from the processor's compositor (the GPU
        // works in half precision).
        let float_out = matches!(
            nvp_io::ExportFormat::from_path(path),
            Some(nvp_io::ExportFormat::Hdr | nvp_io::ExportFormat::Exr)
        ) || (nvp_io::ExportFormat::from_path(path)
            == Some(nvp_io::ExportFormat::Tiff)
            && options.float32);
        if float_out {
            let (w, h) = self.ui.doc.canvas_size();
            let pixels = nvp_raster::composite_document(&self.ui.doc);
            let (w, h, pixels) =
                crate::exportsize::prepare_in(pixels, w, h, target, background, options.blend);
            guardio::write_part("export.image", path, |tmp| {
                nvp_io::write_image_linear_with(tmp, w, h, &pixels, &options)
            })?;
            return Ok(format!(
                "Exported {} ({w} x {h}, 32-bit floating point)",
                path.display()
            ));
        }
        self.compose_if_changed(frame);
        let rs = frame.wgpu_render_state().ok_or("no GPU")?;
        let renderer = rs.renderer.read();
        let gpu = renderer
            .callback_resources
            .get::<GpuCanvas>()
            .ok_or("no GPU canvas")?;
        let (w, h, pixels) = if gpu.compositor.is_proxy() {
            let (w, h) = self.ui.doc.canvas_size();
            (w, h, nvp_raster::composite_document(&self.ui.doc))
        } else {
            let (w, h) = gpu.compositor.size();
            let pixels = gpu
                .compositor
                .read_back(&rs.device, &rs.queue)
                .ok_or("could not read the canvas back from the GPU")?;
            (w, h, pixels)
        };
        drop(renderer);
        let (w, h, pixels) =
            crate::exportsize::prepare_in(pixels, w, h, target, background, options.blend);
        guardio::write_part("export.image", path, |tmp| {
            nvp_io::write_image_linear_with(tmp, w, h, &pixels, &options)
        })?;
        let size = std::fs::metadata(path)
            .map(|m| format!(", {}", crate::exportsize::human_size(m.len())))
            .unwrap_or_default();
        let profile = if matches!(
            nvp_io::ExportFormat::from_path(path),
            Some(
                nvp_io::ExportFormat::Gif | nvp_io::ExportFormat::Avif | nvp_io::ExportFormat::Jxl
            )
        ) {
            "sRGB colours".to_string()
        } else {
            format!("{} profile embedded", options.profile.label())
        };
        Ok(format!(
            "Exported {} ({w} x {h}{size}, {profile})",
            path.display()
        ))
    }
}

impl Ui {
    /// Writes the visible top-level layers of the document as an animation (`.gif`, or `.png` /
    /// `.apng` as APNG), each layer one frame at the canvas size. Used by File > Export and the
    /// agent API (`file_export` with `animation`).
    pub fn export_animation(
        &mut self,
        path: &std::path::Path,
        anim: &nvp_io::animation::AnimExport,
    ) -> Result<String, String> {
        let doc = &self.doc;
        let frames = guardio::write_part("export.anim", path, |tmp| {
            nvp_io::animation::export(tmp, doc, anim)
        })?;
        let (w, h) = self.doc.canvas_size();
        let size = std::fs::metadata(path)
            .map(|m| format!(", {}", crate::exportsize::human_size(m.len())))
            .unwrap_or_default();
        Ok(format!(
            "Exported {} (animation of {frames} frame{}, {w} x {h}{size})",
            path.display(),
            if frames == 1 { "" } else { "s" }
        ))
    }
}

/// The longest side of a picture that is opened or placed at full size. The graphics card's own
/// limit no longer matters: long canvases are shown as a reduced copy and huge layers by their
/// visible tiles (see `Compositor`).
pub(crate) const MAX_PICTURE_SIDE: u32 = 100_000;

/// What to tell when a picture was made smaller to fit the GPU.
fn reduced_note(reduced: bool, img: &nvp_io::Rgba8Image, max: u32) -> String {
    if reduced {
        format!(
            " · reduced to {} x {} (pictures are limited to {max} pixels per side)",
            img.width, img.height
        )
    } else {
        String::new()
    }
}

/// Shown while files are being dragged over the window.
fn drop_overlay(ctx: &egui::Context, app: &Ui) {
    if ctx.input(|i| i.raw.hovered_files.is_empty()) {
        return;
    }
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::new("drop_overlay"),
    ));
    let rect = ctx.content_rect();
    painter.rect_filled(rect, 0.0, egui::Color32::from_black_alpha(150));
    let what = if !app.has_document || (app.pristine && !app.is_dirty()) {
        "Drop to open"
    } else {
        "Drop to open (.nvp, .psd, .ora, .kra) or add as layers"
    };
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        what,
        egui::FontId::proportional(24.0),
        egui::Color32::WHITE,
    );
}

fn import_notes_dialog(ctx: &egui::Context, app: &mut Ui) {
    if app.import_notes.is_empty() {
        return;
    }
    let mut close = crate::dialogshell::escape_pressed(ctx);
    let from_export = app.notes_from_export;
    let title = if from_export {
        "Export notes"
    } else {
        "Import notes"
    };
    crate::dialogshell::window(ctx, title, "import_notes_window").show(ctx, |ui| {
        close |= crate::dialogshell::title_row(ui, title, None, true);
        ui.label(if from_export {
            "The file was written, but not everything could be kept as it is:"
        } else {
            "The file was opened, but not everything could be carried over:"
        });
        ui.add_space(4.0);
        for note in &app.import_notes {
            ui.label(format!("- {note}"));
        }
        crate::dialogshell::footer(
            ui,
            |_| {},
            |ui| close |= ui.add(crate::dialogshell::primary_button("OK")).clicked(),
        );
    });
    if close {
        app.import_notes.clear();
        app.notes_from_export = false;
    }
}

fn adjust_dialog(ctx: &egui::Context, app: &mut Ui) {
    let Some(adjust) = app.adjust.as_mut() else {
        return;
    };
    let (mut ok, mut cancel) = (false, false);
    let title = adjust.kind.title();
    crate::dialogshell::window(ctx, title, "adjust_selection_window").show(ctx, |ui| {
        cancel |= crate::dialogshell::title_row(ui, title, None, true);
        ui.horizontal(|ui| {
            ui.label("Amount");
            ui.add_field(
                egui::DragValue::new(&mut adjust.amount)
                    .range(1..=500)
                    .suffix(" px"),
            )
            .named("Amount");
        });
        crate::dialogshell::footer(
            ui,
            |_| {},
            |ui| {
                ok = ui.add(crate::dialogshell::primary_button("OK")).clicked();
                cancel |= ui
                    .add(crate::dialogshell::secondary_button("Cancel"))
                    .clicked();
            },
        );
    });
    if crate::dialogshell::escape_pressed(ctx) {
        cancel = true;
    }
    if ok {
        let (kind, amount) = (adjust.kind, adjust.amount);
        app.adjust = None;
        app.adjust_selection(kind, amount);
    } else if cancel {
        app.adjust = None;
    }
}

fn filter_dialog(ctx: &egui::Context, app: &mut Ui) {
    let Some(filter) = app.filter_dialog.as_mut() else {
        return;
    };
    let (mut ok, mut cancel) = (false, false);
    let title = filter.label();
    crate::dialogshell::window(ctx, title, "filter_dialog_window").show(ctx, |ui| {
        cancel |= crate::dialogshell::title_row(ui, title, None, true);
        crate::panels::filter_sliders(ui, filter);
        ui.weak("Changes the pixels of the selected layer (inside the selection).");
        crate::dialogshell::footer(
            ui,
            |_| {},
            |ui| {
                ok = ui
                    .add(crate::dialogshell::primary_button("Apply"))
                    .clicked();
                cancel |= ui
                    .add(crate::dialogshell::secondary_button("Cancel"))
                    .clicked();
            },
        );
    });
    if crate::dialogshell::escape_pressed(ctx) {
        cancel = true;
    }
    if ok {
        if let Some(filter) = app.filter_dialog.take() {
            app.apply_filter_to_layer(&filter);
        }
    } else if cancel {
        app.filter_dialog = None;
    }
}

fn confirm_dialog(ctx: &egui::Context, app: &mut Ui) {
    let Some(request) = app.confirm.clone() else {
        return;
    };
    let mut decision = None;
    let mut save_first = false;
    crate::dialogshell::window(ctx, "Unsaved changes", "unsaved_changes_window").show(ctx, |ui| {
        if crate::dialogshell::title_row(ui, "Unsaved changes", None, true) {
            decision = Some(false);
        }
        ui.label("The document has changes that are not saved.");
        crate::dialogshell::footer(
            ui,
            |_| {},
            |ui| {
                if ui.add(crate::dialogshell::primary_button("Save")).clicked() {
                    save_first = true;
                }
                if ui
                    .add(crate::dialogshell::secondary_button("Discard changes"))
                    .clicked()
                {
                    decision = Some(true);
                }
                if ui
                    .add(crate::dialogshell::secondary_button("Cancel"))
                    .clicked()
                {
                    decision = Some(false);
                }
            },
        );
    });
    if crate::dialogshell::escape_pressed(ctx) {
        decision = Some(false);
    }
    if save_first {
        // Save, then do what was asked once the file is written (or drop it if saving is
        // cancelled or fails).
        app.confirm = None;
        app.after_save = Some(request);
        app.save();
        return;
    }
    match decision {
        Some(true) => {
            app.confirm = None;
            if request == Request::Quit {
                // Discard this document's changes, then look for the next unsaved one.
                app.mark_clean();
                app.request(Request::Quit);
            } else {
                app.perform(request);
            }
        }
        Some(false) => app.confirm = None,
        None => {}
    }
}

/// " (converted from X to sRGB)" for a picture that came in with another colour profile.
fn converted_note(profile: Option<&str>) -> String {
    profile.map_or_else(String::new, |p| {
        format!(" (colours converted from {p} to sRGB)")
    })
}

/// A format the program reads itself, before any plugin is asked: SVG, PSD, OpenRaster, KRA.
pub(crate) fn has_own_reader(path: &std::path::Path) -> bool {
    is_svg_in(path)
        || is_psd(path)
        || is_ora(path)
        || is_kra(path)
        || is_xcf(path)
        || crate::pdfimportui::is_pdf(path)
}

/// What [`load_for_open`] read, before it becomes the open document.
pub(crate) enum Loaded {
    /// An SVG as editable shapes.
    Shapes(nvp_io::svg_shapes::SvgShapes),
    /// An SVG the shape import refused, drawn as a picture, and why.
    SvgPicture(nvp_io::Rgba8Image, String),
    /// A PDF (or PDF-compatible `.ai`) as pages of editable items.
    Pdf(Box<nvp_io::pdf_import::PdfDrawing>),
    /// A PSD, OpenRaster, KRA or XCF document and what it could not carry over.
    Layered(Box<nvp_core::Document>, Vec<String>),
    Picture(Picture),
}

/// A file being read on a worker thread for File > Open ([`Ui::open_in_background`]).
pub struct OpenJob {
    pub(crate) path: PathBuf,
    pub(crate) rx: std::sync::mpsc::Receiver<Result<Loaded, String>>,
}

/// Reads a file for File > Open WITHOUT touching the program, so it can run on any thread: SVG
/// (shapes, else a picture), PSD, OpenRaster, KRA and pictures. `.nvp`, RAW and plugin formats
/// are read by `Ui::open_any` itself. With isolation every reader here runs in a child process.
pub(crate) fn load_for_open(path: &std::path::Path) -> Result<Loaded, String> {
    load_for_open_with(path, &nvp_io::pdf_import::PdfOptions::default())
}

/// [`load_for_open`] with the options a PDF is read with.
pub(crate) fn load_for_open_with(
    path: &std::path::Path,
    pdf: &nvp_io::pdf_import::PdfOptions,
) -> Result<Loaded, String> {
    if crate::pdfimportui::is_pdf(path) {
        return crate::pdfimportui::load_pdf(path, pdf);
    }
    if is_svg_in(path) {
        return match guardio::read_svg_shapes(path) {
            Ok(mut found) => {
                // The shape pictures are drawn here (off the UI thread when opened in the
                // background) for the document of the drawing's size `open_shapes` makes.
                let size = found.size;
                crate::svgimport::predraw_svg(&mut found, crate::svgimport::Place::HERE, size);
                Ok(Loaded::Shapes(found))
            }
            // The picture reader parses the same way: after a time-out it would only wait again.
            Err(why) if why.is_timeout() => Err(why.to_string()),
            Err(why) => {
                let img = guardio::read_svg_picture(path, None)?;
                Ok(Loaded::SvgPicture(img, why.to_string()))
            }
        };
    }
    let kind = if is_psd(path) {
        "psd"
    } else if is_ora(path) {
        "ora"
    } else if is_kra(path) {
        "kra"
    } else if is_xcf(path) {
        "xcf"
    } else if nvp_io::animation::sniff_file(path).is_some() {
        // An animated GIF, PNG or WebP (any GIF): one layer per frame.
        "anim"
    } else {
        return guardio::read_picture(path, MAX_PICTURE_SIDE, true).map(Loaded::Picture);
    };
    let (doc, warnings) = guardio::read_layered(kind, path)?;
    Ok(Loaded::Layered(Box::new(doc), warnings))
}

/// The layer name of a placed file: its name without the extension.
pub(crate) fn file_layer_name(path: &std::path::Path) -> String {
    path.file_stem()
        .map_or_else(|| "Image".to_string(), |s| s.to_string_lossy().into_owned())
}

/// What a placed file is read for (see [`Ui::place_target`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PlaceTarget {
    pub canvas: (u32, u32),
    pub frame: bool,
    /// How a PDF is read (pages, resolution).
    pub pdf: nvp_io::pdf_import::PdfOptions,
}

/// What [`load_for_place`] read, before it goes into the document.
pub(crate) enum Placed {
    /// A PDF as pages of editable items.
    Pdf(Box<nvp_io::pdf_import::PdfDrawing>),
    /// A picture as the readers give it.
    Picture(Picture),
    /// An SVG as editable shapes, read for a canvas of `fit` pixels at scale `k`.
    Shapes {
        found: nvp_io::svg_shapes::SvgShapes,
        k: f32,
        fit: (u32, u32),
    },
    /// A drawing as one picture: an SVG for a picture frame, or one the shape import refused
    /// (and why), or the merged picture of a `.ora` or `.kra` file.
    Flat(nvp_io::Rgba8Image, Option<String>),
}

/// Reads a file for File > Place, a drop or a pasted file WITHOUT touching the program, so it
/// can run on any thread: SVG (fitted shapes parsed once, else a picture), `.ora` and `.kra`
/// (their merged picture) and pictures. RAW and plugin formats are placed by `Ui::place_file`
/// itself. With isolation every reader here runs in a child process.
pub(crate) fn load_for_place(path: &std::path::Path, t: PlaceTarget) -> Result<Placed, String> {
    if crate::pdfimportui::is_pdf(path) {
        return guardio::read_pdf(path, &t.pdf)
            .map(|d| Placed::Pdf(Box::new(d)))
            .map_err(String::from);
    }
    if is_svg_in(path) {
        if !t.frame {
            match guardio::read_svg_shapes_fitted(path, t.canvas) {
                Ok((mut found, k)) => {
                    // The shape pictures are drawn here, on the worker that reads the file, for
                    // the place `Ui::place_svg_found` will put the drawing.
                    let place = crate::svgimport::Place::centred(found.size, k, t.canvas);
                    crate::svgimport::predraw_svg(&mut found, place, t.canvas);
                    return Ok(Placed::Shapes {
                        found,
                        k,
                        fit: t.canvas,
                    });
                }
                // The picture reader parses the same way: after a time-out it would only wait.
                Err(why) if why.is_timeout() => return Err(why.to_string()),
                Err(why) => {
                    let img = guardio::read_svg_picture(path, Some(t.canvas))?;
                    return Ok(Placed::Flat(img, Some(why.to_string())));
                }
            }
        }
        let img = guardio::read_svg_picture(path, Some(t.canvas))?;
        return Ok(Placed::Flat(img, None));
    }
    if is_ora(path) {
        return guardio::read_merged("ora", path).map(|i| Placed::Flat(i, None));
    }
    if is_kra(path) {
        return guardio::read_merged("kra", path).map(|i| Placed::Flat(i, None));
    }
    if is_xcf(path) {
        return guardio::read_merged("xcf", path).map(|i| Placed::Flat(i, None));
    }
    guardio::read_picture(path, MAX_PICTURE_SIDE, true).map(Placed::Picture)
}

fn is_ora(path: &std::path::Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("ora"))
}

fn is_kra(path: &std::path::Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("kra"))
}

fn is_xcf(path: &std::path::Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("xcf"))
}

fn is_psd(path: &std::path::Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("psd"))
}

/// An SVG to write: plain, or gzip-compressed for `.svgz` (nvp-io packs it by the extension).
fn is_svg(path: &std::path::Path) -> bool {
    is_svg_in(path)
}

/// An SVG to read: plain or gzip-compressed (`.svgz`, inflated with a size limit by nvp-io).
fn is_svg_in(path: &std::path::Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("svg") || e.eq_ignore_ascii_case("svgz"))
}

fn file_dialog(ctx: &egui::Context, app: &mut Ui) {
    let Some((action, browser)) = app.dialog.as_mut() else {
        return;
    };
    let action = *action;
    match browser.show(ctx) {
        Outcome::Open => {}
        Outcome::Cancelled => {
            app.dialog = None;
            app.after_save = None;
        }
        Outcome::Chosen(path) => {
            app.dialog = None;
            app.file_chosen(action, path);
        }
    }
}

impl VecpixelApp {
    /// Opens the pen connection once, when the window runs on Wayland.
    fn start_tablet(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        if self.tablet_tried {
            return;
        }
        self.tablet_tried = true;
        use eframe::egui_wgpu::wgpu::rwh::{HasDisplayHandle, RawDisplayHandle};
        let raw = frame.display_handle().map(|h| h.as_raw());
        match raw {
            Ok(RawDisplayHandle::Wayland(h)) => {
                let ctx = ctx.clone();
                self.tablet = Some(crate::tablet::start(h.display.as_ptr(), move || {
                    ctx.request_repaint();
                }));
            }
            Ok(RawDisplayHandle::Xlib(_) | RawDisplayHandle::Xcb(_)) => {
                let ctx = ctx.clone();
                self.x11_pen = Some(crate::x11pen::start(None, move || {
                    ctx.request_repaint();
                }));
            }
            _ => self.ui.pen_status = "no pen protocol on this window system".into(),
        }
    }

    /// Turns the pen's reports into pointer events for egui and keeps its pressure for the
    /// tools. While the pen is in use the system's own pointer events are dropped (some
    /// compositors send both).
    fn pen_input(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        if self.x11_pen.is_some() {
            self.x11_pen_input(ctx, raw);
            return;
        }
        let Some(tablet) = &self.tablet else { return };
        self.ui.pen_status = tablet.status();
        self.ui.pen_outputs = tablet.outputs();
        self.ui.pen_screen = ctx.input(|i| i.viewport().monitor_size.map(|v| (v.x, v.y)));
        self.ui.stylus.trail.clear();
        let samples: Vec<_> = tablet.rx.try_iter().collect();
        let pad: Vec<_> = tablet.pad_rx.try_iter().take(256).collect();
        for e in pad {
            self.ui.take_pad_event(e);
        }
        let recent = self
            .pen_seen
            .is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(120));
        if recent || !samples.is_empty() {
            raw.events.retain(|e| {
                !matches!(
                    e,
                    egui::Event::PointerMoved(_)
                        | egui::Event::PointerButton { .. }
                        | egui::Event::PointerGone
                        | egui::Event::Touch { .. }
                )
            });
        }
        if !samples.is_empty() {
            self.pen_seen = Some(std::time::Instant::now());
        }
        let zoom = ctx.zoom_factor().max(0.01);
        let mods = ctx.input(|i| i.modifiers);
        let ui = &mut self.ui;
        ui.pen_filter.strength = ui.settings.pen_smoothing;
        let events =
            crate::tablet::apply_samples(&mut ui.stylus, &mut ui.pen_filter, &samples, zoom, mods);
        raw.events.extend(events);
        if !self.ui.stylus.trail.is_empty() {
            ctx.request_repaint();
        }
    }

    /// The pen on X11: winit reports where it is, the XInput 2 thread (`x11pen`) its pressure
    /// and tilt. While the pen is near, the frame's pointer events are replaced by pen samples
    /// made from them, so the tools see the same as on Wayland.
    fn x11_pen_input(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        let Some(pen) = &self.x11_pen else { return };
        self.ui.pen_status = pen.status();
        self.ui.stylus.trail.clear();
        let now = std::time::Instant::now();
        for r in pen.rx.try_iter().take(4096) {
            self.x11_merge.take(&r, now);
        }
        let zoom = ctx.zoom_factor().max(0.01);
        let last_pos = ctx.input(|i| i.pointer.latest_pos());
        let Some(samples) = self.x11_merge.samples(&raw.events, zoom, last_pos, now) else {
            return;
        };
        raw.events.retain(|e| {
            !matches!(
                e,
                egui::Event::PointerMoved(_)
                    | egui::Event::PointerButton { .. }
                    | egui::Event::PointerGone
                    | egui::Event::Touch { .. }
            )
        });
        let mods = ctx.input(|i| i.modifiers);
        let ui = &mut self.ui;
        ui.pen_filter.strength = ui.settings.pen_smoothing;
        let events =
            crate::tablet::apply_samples(&mut ui.stylus, &mut ui.pen_filter, &samples, zoom, mods);
        raw.events.extend(events);
        if self.x11_merge.near(now) {
            // Keep looking while the pen is near (it says when it leaves only by going quiet).
            ctx.request_repaint_after(crate::x11pen::ACTIVE_FOR);
        }
    }
}

/// The frame of a bar `height` points high around controls `control` points high: chrome fill
/// and the room above and below the controls split evenly.
pub(crate) fn bar_frame(height: f32, control: f32) -> egui::Frame {
    let y = ((height - control) / 2.0).max(0.0).floor() as i8;
    egui::Frame::new()
        .fill(theme::tokens().chrome)
        .inner_margin(egui::Margin::symmetric(8, y))
}

/// Lays out every region of the window except the canvas: the bars above and below, the tool
/// column and the dock of panels. What is left of `ui` afterwards is the canvas area. Tests call
/// this to check that nothing is cut at any window size (`layout_tests`).
pub(crate) fn chrome_regions(ui: &mut egui::Ui, app: &mut Ui, dock: &mut DockState<Tab>) {
    // Every bar has one fixed height, whatever it holds, so the canvas never jumps when the
    // tool changes (theme.rs has the heights; controls inside are `CONTROL` high).
    let floating = app.floating();
    if floating {
        // One bar for the menus, the personas, the command search and the document state.
        egui::Panel::top("menubar")
            .exact_size(crate::floating::TOP_BAR_HEIGHT)
            .frame(bar_frame(
                crate::floating::TOP_BAR_HEIGHT,
                theme::CONTROL_LG,
            ))
            .show(ui, |ui| crate::floating::top_bar(ui, app));
    } else {
        egui::Panel::top("menubar")
            .exact_size(theme::MENU_BAR_HEIGHT)
            .frame(bar_frame(theme::MENU_BAR_HEIGHT, theme::CONTROL))
            .show(ui, |ui| menus::menu_bar(ui, app));
    }
    if app.show_ui && !floating {
        egui::Panel::top("personas")
            .exact_size(theme::PERSONA_BAR_HEIGHT)
            .frame(bar_frame(theme::PERSONA_BAR_HEIGHT, theme::CONTROL))
            .show(ui, |ui| menus::persona_bar(ui, app));
    }
    if app.show_ui && !floating {
        egui::Panel::top("options")
            .exact_size(theme::OPTIONS_BAR_HEIGHT)
            .frame(bar_frame(theme::OPTIONS_BAR_HEIGHT, theme::CONTROL))
            .show(ui, |ui| menus::options_bar(ui, app));
    }
    egui::Panel::bottom("status")
        .exact_size(theme::STATUS_BAR_HEIGHT)
        .frame(bar_frame(theme::STATUS_BAR_HEIGHT, theme::STATUS_CONTROL))
        .show(ui, |ui| menus::status_bar(ui, app));
    crate::floating::note_layout(ui.ctx(), floating);
    let effects = app.persona == Persona::Effects && app.show_ui;
    if effects && !floating {
        // The Effects persona: the timeline along the bottom, under the canvas.
        egui::Panel::bottom("timeline")
            .resizable(true)
            .default_size(crate::animui::TIMELINE_DEFAULT_HEIGHT)
            .min_size(120.0)
            .max_size((ui.available_height() * 0.6).max(140.0))
            .frame(
                egui::Frame::new()
                    .fill(theme::tokens().panel)
                    .inner_margin(egui::Margin::same(6)),
            )
            .show(ui, |ui| crate::animui::timeline(ui, app));
    }
    if floating {
        // Tools, options, panels and tabs float over the canvas, which fills the rest.
        crate::floating::cards(ui, app, dock);
        return;
    }
    app.canvas_free = None;

    if app.show_ui {
        // The tool column and the panels can each stand on either side; the tools are always
        // outermost.
        let (tools_right, panels_left) =
            (app.settings.tools_on_right(), app.settings.panels_on_left());
        let tools = if tools_right {
            egui::Panel::right("tools")
        } else {
            egui::Panel::left("tools")
        };
        tools
            .resizable(false)
            .exact_size(menus::TOOL_COLUMN_WIDTH)
            .frame(egui::Frame::new().fill(theme::tokens().chrome))
            .show(ui, |ui| menus::tool_column(ui, app));
        // The Effects side (Inspector and Library) keeps a width of its own: its rows are
        // wider than the dock's panels, and sharing one width made the dock wider in the
        // other personas after a visit to Effects.
        let side_id = if effects { "effects_side" } else { "panels" };
        let panels = if panels_left {
            egui::Panel::left(side_id)
        } else {
            egui::Panel::right(side_id)
        };
        // A narrow gutter of chrome between the canvas and the panels, nothing on the other
        // sides (the window edge and the bars above and below are already there).
        let gutter = egui::Margin {
            left: if panels_left { 0 } else { PANEL_GUTTER },
            right: if panels_left { PANEL_GUTTER } else { 0 },
            top: 0,
            bottom: 0,
        };
        let frame = egui::Frame::new()
            .fill(theme::tokens().chrome)
            .inner_margin(gutter);
        panels
            .default_size(if effects {
                crate::animui::SIDE_DEFAULT_WIDTH
            } else {
                300.0
            })
            .min_size(220.0)
            .frame(frame)
            .show(ui, |ui| {
                if effects {
                    crate::animui::side_panels(ui, app);
                    return;
                }
                let style = theme::dock_style(ui.style());
                dock_inside(ui, app, dock, style);
            });
    }
}

/// The dock of panels in `ui`, with the fitting of its groups to the height `ui` has: the
/// docked layout's side panel and the floating layout's card use the same code.
pub(crate) fn dock_inside(
    ui: &mut egui::Ui,
    app: &mut Ui,
    dock: &mut DockState<Tab>,
    mut style: egui_dock::Style,
) {
    layout::style_for_height(ui.ctx(), &mut style, ui.available_height());
    // Each group gets the height its open panel needs and Layers takes the rest,
    // until the person sizes the groups by hand.
    // A low window folds Transform also when the person sized the groups by hand.
    layout::fold_for_low_window(
        ui.ctx(),
        dock,
        ui.available_height(),
        layout::FitStyle::of(&style),
    );
    // A group opened in a dock too low for all: the one used least folds instead (while
    // fitted; the groups' use is followed all the time).
    layout::fold_least_used(
        ui.ctx(),
        dock,
        ui.available_height(),
        layout::FitStyle::of(&style),
        app.settings.dock_fit,
    );
    if !app.settings.dock_fit {
        // Sized by hand: the sizes stay, but no group is crushed below its floor.
        layout::protect_groups(
            ui.ctx(),
            dock,
            ui.available_height(),
            layout::FitStyle::of(&style),
        );
    }
    if app.settings.dock_fit
        && !layout::fit_groups(
            ui.ctx(),
            dock,
            ui.available_height(),
            layout::FitStyle::of(&style),
        )
    {
        let mut s = app.settings.clone();
        s.dock_fit = false;
        app.set_preferences(s);
    }
    // A group body that is too short for its panel shows its scroll bar at rest,
    // so content below the edge never just looks cut off.
    ui.spacing_mut().scroll = theme::dock_scroll_style();
    layout::fit_tab_titles(ui, dock, &style);
    let mut viewer = PanelViewer { ui: app };
    // Groups close from the Window menu or a tab's right-click menu, so the
    // close-all cross no longer crowds the strip next to the group grip.
    DockArea::new(dock)
        .style(style.clone())
        .show_close_buttons(false)
        .show_leaf_close_all_buttons(false)
        .show_inside(ui, &mut viewer);
    layout::separator_grab_zones(ui, dock, &style);
    layout::follow_separator_drag(ui.ctx(), dock, &style);
    layout::unfold_clicked(ui.ctx(), dock);
    layout::tab_underlines(ui.ctx(), ui.painter(), dock, &style);
    layout::group_grips(ui.ctx(), dock);
}

/// Carries out a waiting Window-menu request on the panels (`Ui::panel_request`).
pub(crate) fn apply_panel_request(ctx: &egui::Context, app: &mut Ui, dock: &mut DockState<Tab>) {
    let Some(request) = app.panel_request.take() else {
        return;
    };
    layout::apply(dock, request);
    if request == layout::PanelRequest::Reset {
        layout::forget_fit(ctx);
        layout::reveal_selected_layer(ctx);
    } else {
        // The same dock: which groups were open and used stays known, so a group the request
        // opened makes the one used least fold when the column cannot hold them all.
        layout::forget_sizes(ctx);
    }
    if request == layout::PanelRequest::Reset {
        // The reset arrangement is folded again in a low window.
        layout::forget_low_fold(ctx);
        // Reset also gives the groups their fitted heights again.
        if !app.settings.dock_fit {
            let mut s = app.settings.clone();
            s.dock_fit = true;
            app.set_preferences(s);
        }
    }
}

/// Points of chrome between the canvas and the dock of panels.
const PANEL_GUTTER: i8 = 4;

impl eframe::App for VecpixelApp {
    fn on_exit(&mut self) {
        // A normal end: nothing is left to recover (after a lost device the copies stay).
        self.ui.end_of_run();
        // "Restart Now" after an installed update: start the new AppImage as a new process.
        if let Some(p) = self.ui.update.restart_into.take()
            && let Err(e) = nvp_update::install::restart(&p)
        {
            eprintln!("norsevecpixel: could not start the new version: {e}");
        }
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        self.pen_input(ctx, raw);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.device_lost(&ctx) {
            return;
        }
        crate::gpulost::guarded(self, |a| &mut a.ui, |a| a.frame_ui(ui, frame));
        // Lost during this frame: keep the work now, before the frame goes to the GPU.
        self.device_lost(&ctx);
    }
}

impl VecpixelApp {
    /// Handles a lost graphics device: recovery copies, notice, the window closes without
    /// questions. True while the device is lost (no GPU work may be done).
    fn device_lost(&mut self, ctx: &egui::Context) -> bool {
        if !self.ui.gpu_loss_tick() {
            return false;
        }
        if !self.force_close {
            self.force_close = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            crate::gpulost::exit_watchdog();
        }
        true
    }

    /// One frame of the program.
    fn frame_ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.start_tablet(&ctx, frame);
        // Icons pick their 16 or 24 grid master by the physical pixels they cover.
        crate::icons::set_pixels_per_point(ctx.pixels_per_point());
        let look = self.ui.settings.theme.resolve(
            ctx.input(|i| i.raw.system_theme)
                .or_else(|| ctx.system_theme()),
        );
        let pack = self.ui.settings.look;
        if self.last_accent != Some((self.ui.persona, pack, look)) {
            if theme::apply_look(&ctx, pack, look) {
                self.last_accent = Some((self.ui.persona, pack, look));
            } else {
                ctx.request_repaint();
            }
        }
        if self.seen_epoch != self.ui.epoch {
            self.seen_epoch = self.ui.epoch;
            self.composed_revision = None;
        }
        crate::focusring::begin_frame(&ctx);
        shortcuts(&ctx, &mut self.ui);
        if (ctx.zoom_factor() - self.ui.settings.ui_scale).abs() > 1e-3 {
            ctx.set_zoom_factor(self.ui.settings.ui_scale);
        }
        // Preferences, autosave, agents and finished AI/plugin jobs (the same work the
        // headless host does, see service.rs).
        self.ui.service_tick(&ctx);
        let now = std::time::Instant::now();
        let pointer_down = ctx.input(|i| i.pointer.any_down()) || self.ui.stylus.down;
        if self.ui.doc_autosave_tick(now, pointer_down) {
            self.refresh_preview(frame);
            self.ui.autosave_now();
        }
        if let Some(wait) = self.ui.doc_autosave_wake(now) {
            ctx.request_repaint_after(wait);
        }
        if let Some(bytes) = self.ui.dock_restore.take()
            && let Some(dock) = layout::from_bytes(&bytes)
        {
            self.dock = dock;
            layout::forget_fit(&ctx);
            layout::reveal_selected_layer(&ctx);
        }
        apply_panel_request(&ctx, &mut self.ui, &mut self.dock);
        self.ui.dock_bytes = layout::for_saving(&ctx, &self.dock);
        self.ui.open_panels = Tab::ALL
            .into_iter()
            .filter(|t| layout::is_open(&self.dock, *t))
            .collect();
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        if !dropped.is_empty() {
            self.ui.files_dropped(dropped);
        }

        chrome_regions(ui, &mut self.ui, &mut self.dock);

        // The canvas meets the tool column and the tab strip directly (no frame round it).
        let central = egui::Frame::new().fill(theme::tokens().chrome);
        egui::CentralPanel::default().frame(central).show(ui, |ui| {
            // Panels above may have changed the document; compose before drawing.
            self.compose_frame(frame);
            ui.spacing_mut().item_spacing.y = 0.0;
            crate::tabs::bar(ui, &mut self.ui);
            canvas::show(ui, &mut self.ui);
        });
        file_dialog(&ctx, &mut self.ui);
        crate::exportdialog::dialog(&ctx, &mut self.ui);
        crate::pdfui::dialog(&ctx, &mut self.ui);
        crate::fieldsui::dialogs(&ctx, &mut self.ui);
        crate::datamergewin::window(&ctx, &mut self.ui);
        crate::flightui::windows(&ctx, &mut self.ui);
        crate::recovery::dialog(&ctx, &mut self.ui);
        crate::guardio::window(&ctx, &mut self.ui);
        crate::prefsui::window(&ctx, &mut self.ui);
        crate::inputmon::window(&ctx, &mut self.ui);
        crate::aboutui::window(&ctx, &mut self.ui);
        crate::reportui::window(&ctx, &mut self.ui);
        self.ui.update_reminder_tick(Some(&ctx));
        crate::updateui::reminder_window(&ctx, &mut self.ui);
        crate::placement::progress_window(&ctx, &mut self.ui);
        crate::helpui::window(&ctx, &mut self.ui);
        crate::workspaces::window(&ctx, &mut self.ui);
        crate::pathfinderui::contour_window(&ctx, &mut self.ui);
        crate::pathops2ui::window(&ctx, &mut self.ui);
        crate::arrangeui::window(&ctx, &mut self.ui);
        crate::mergepics::window(&ctx, &mut self.ui);
        crate::memeui::window(&ctx, &mut self.ui);
        crate::modeui::window(&ctx, &mut self.ui);
        crate::keysui::shortcuts_window(&ctx, &mut self.ui);
        crate::keysui::toolbar_window(&ctx, &mut self.ui);
        crate::helpui::tour(&ctx, &mut self.ui);
        crate::palette::window(&ctx, &mut self.ui);
        crate::fontmgrui::window(&ctx, &mut self.ui);
        crate::snapshotsui::window(&ctx, &mut self.ui);
        crate::extraops::ratio_window(&ctx, &mut self.ui);
        crate::pdfimportui::ask_window(&ctx, &mut self.ui);
        crate::compsui::window(&ctx, &mut self.ui);
        crate::colourbookui::recolour_window(&ctx, &mut self.ui);
        crate::channelsui::window(&ctx, &mut self.ui);
        crate::renderqueue::window(&ctx, &mut self.ui);
        self.ui.ram_preview_tick(&ctx);
        crate::selectui::window(&ctx, &mut self.ui);
        crate::selmask::window(&ctx, &mut self.ui);
        crate::macrosui::macros_window(&ctx, &mut self.ui);
        crate::macrosui::resize_window(&ctx, &mut self.ui);
        crate::macrosui::batch_window(&ctx, &mut self.ui);
        crate::printui::window(&ctx, &mut self.ui);
        crate::pluginsui::windows(&ctx, &mut self.ui);
        crate::scriptui::window(&ctx, &mut self.ui);
        crate::effectsui::window(&ctx, &mut self.ui);
        crate::animui::exprui::window(&ctx, &mut self.ui);
        crate::textpathui::window(&ctx, &mut self.ui);
        crate::blendui::window(&ctx, &mut self.ui);
        crate::rawui::window(&ctx, &mut self.ui);
        crate::fillui::window(&ctx, &mut self.ui);
        crate::aiui::window(&ctx, &mut self.ui);
        crate::resourcesui::window(&ctx, &mut self.ui);
        crate::fieldsui::index_dialog(&ctx, &mut self.ui);
        crate::rulers::guide_dialog(&ctx, &mut self.ui);
        self.ui.poll_portal();
        crate::portal::waiting_bar(&ctx, &mut self.ui);
        crate::newdoc::show(&ctx, &mut self.ui);
        crate::brushui::dialog(&ctx, &mut self.ui);
        crate::textui::editor(&ctx, &mut self.ui);
        crate::tableui::cell_window(&ctx, &mut self.ui);
        drop_overlay(&ctx, &self.ui);
        crate::viewaids::isolation_bar(&ctx, &mut self.ui);
        confirm_dialog(&ctx, &mut self.ui);
        adjust_dialog(&ctx, &mut self.ui);
        filter_dialog(&ctx, &mut self.ui);
        import_notes_dialog(&ctx, &mut self.ui);
        // Last of everything drawn: the keyboard's focus ring.
        crate::focusring::paint(&ctx);
        self.run_pending_file(frame);
        if let Some(scope) = self.ui.export_request.take() {
            let result = self.run_export(frame, scope);
            self.ui.message = Some(match result {
                Ok(m) | Err(m) => m,
            });
        }

        // Closing the window with unsaved changes asks first.
        if ctx.input(|i| i.viewport().close_requested()) && self.ui.any_dirty() && !self.force_close
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.ui.request(Request::Quit);
        }
        self.ui.update_restart_tick();
        if self.ui.should_close {
            self.force_close = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        let title = self.ui.title();
        if self.last_title != title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.last_title = title;
        }
        // Text wrapped around a layer follows when that layer moves (or an undo moves it).
        self.ui.resync_wrapped_text();
        // The canvas may have painted; make sure the next frame shows it.
        self.compose_frame(frame);
        self.save_layout_if_changed(&ctx);
        self.update_view_table(frame);
        self.update_detail(&ctx, frame);
        self.update_histogram(&ctx, frame);
        self.update_export_source(&ctx, frame);
        self.run_eyedropper(frame);
        self.update_navigator(&ctx, frame);
        self.update_snapshot_thumb(frame);
        if self.ui.stroke.is_some() {
            ctx.request_repaint();
        }
        // The right-click menu of text fields, after every widget of the frame.
        crate::editmenu::end_frame(&ctx);
    }
}

pub(crate) fn shortcuts(ctx: &egui::Context, ui: &mut Ui) {
    use egui::{Key, KeyboardShortcut, Modifiers};
    // The command palette's search box owns the keyboard while it is open.
    if ui.cmd_palette.open {
        return;
    }
    // A dialog in the middle holds the keyboard: Tab moves between its controls (it used to hide
    // the interface), and a tool key, Delete or a letter typed there must not reach the
    // document (nor text being edited on the canvas).
    if crate::dialogshell::blocks_shortcuts(ctx) {
        return;
    }
    // Esc's first step (see `Ui::escape_on_canvas`): noted before text editing, Select and
    // Mask or Free Transform use the key up, so the tool can come back after them. Not when a
    // text field, a popup or a transform session owns Esc.
    if ctx.input(|i| i.key_pressed(Key::Escape))
        && !ctx.text_edit_focused()
        && !egui::Popup::is_any_open(ctx)
        && ui.free_xf.is_none()
        && ui.sel_xf.is_none()
        && ui.sel_mask.is_none()
        && ui.tool != crate::persona::Tool::Move
    {
        ui.escape_pending = true;
    }
    // Text being typed on the canvas takes its keys first.
    crate::textui::typing(ctx, ui);
    crate::clipboardui::events(ctx, ui);
    crate::tableui::paste(ctx, ui);
    crate::viewaids::isolation_escape(ctx, ui);
    // Select and Mask takes Enter, Esc and P while it is on.
    crate::selmask::keys(ctx, ui);
    // While the shortcut editor waits for a key, the keys belong to it.
    if ui.key_record.is_some() {
        return;
    }
    // The user's shortcuts, the most specific first (Ctrl+Shift+Z before Ctrl+Z). Undo and redo
    // work everywhere; the rest not while a text field has the keyboard. (Only typing in a text
    // field blocks them: `egui_wants_keyboard_input` is true whenever ANY widget has focus, such
    // as a button just clicked in a panel, which made Delete and the others stop working after
    // using the Layers panel.)
    let typing = ctx.text_edit_focused();
    for (action, shortcut) in ui.keymap.bindings() {
        if typing && !action.works_while_typing() {
            continue;
        }
        // With no document there are no panels worth hiding: Tab moves the keyboard through
        // the welcome tiles instead.
        if !ui.has_document && matches!(action, crate::keymap::Action::TogglePanels) {
            continue;
        }
        // Timeline keys work in the Effects persona only, and need exactly their modifiers
        // (Space must not take Shift+Space, which turns the view).
        if let crate::keymap::Action::Anim(_) = action {
            let m = ctx.input(|i| i.modifiers);
            if ui.persona != crate::persona::Persona::Effects
                || m.shift != shortcut.shift
                || m.alt != shortcut.alt
                || m.command != shortcut.ctrl
            {
                continue;
            }
        }
        let short = shortcut.to_egui();
        if ctx.input_mut(|i| i.consume_shortcut(&short)) {
            // R held turns the view (`viewspin`); a short press still does what R is bound to,
            // when the key is let go.
            if crate::viewspin::holds(shortcut)
                && crate::viewspin::begin(ctx, ui, crate::viewspin::SpinKey::R, Some(action))
            {
                continue;
            }
            // Tab (show or hide the panels) must not also move the keyboard focus to the logo
            // and then the File menu, where Enter would open it.
            if matches!(
                short.logical_key,
                Key::Tab | Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight
            ) {
                crate::focusring::cancel_key_move(ctx);
            }
            ui.run_action(action);
        }
    }
    if !typing {
        crate::viewspin::keys(ctx, ui);
    }
    if !typing && !crate::freexf::keys(ctx, ui) {
        crate::selmove::keys(ctx, ui);
        // Esc that nothing above took: cancel a Colour panel pick, or deselect the layers. Not
        // while a popup (a colour popup, a drop-down) is open: Esc closes that first.
        if !egui::Popup::is_any_open(ctx)
            && ctx.input(|i| i.key_pressed(Key::Escape))
            && ui.escape_on_canvas()
        {
            ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        }
        let clear_del = KeyboardShortcut::new(Modifiers::NONE, Key::Delete);
        let clear_bs = KeyboardShortcut::new(Modifiers::NONE, Key::Backspace);
        if ui.persona == crate::persona::Persona::Effects
            && !ui.anim.keys_sel.is_empty()
            && ctx.input_mut(|i| i.consume_shortcut(&clear_del) || i.consume_shortcut(&clear_bs))
        {
            let keys = std::mem::take(&mut ui.anim.keys_sel);
            ui.anim_delete_keys(&keys);
        } else if ui.tool == crate::persona::Tool::Node
            && (ui.node_sel.is_some() || !ui.selected_nodes().is_empty())
            && ctx.input_mut(|i| i.consume_shortcut(&clear_del) || i.consume_shortcut(&clear_bs))
        {
            crate::vectorui::delete_selected_node(ui);
        } else if ui.tool == crate::persona::Tool::Node && !ui.selected_nodes().is_empty() {
            let step = |ctx: &egui::Context, key: Key| {
                if ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, key)) {
                    10.0
                } else if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, key)) {
                    1.0
                } else {
                    0.0
                }
            };
            let dx = step(ctx, Key::ArrowRight) - step(ctx, Key::ArrowLeft);
            let dy = step(ctx, Key::ArrowDown) - step(ctx, Key::ArrowUp);
            if dx != 0.0 || dy != 0.0 {
                ui.nudge_nodes(dx, dy);
            }
        } else if ui.tool == crate::persona::Tool::Slice
            && ui.selected_slice.is_some()
            && ctx.input_mut(|i| i.consume_shortcut(&clear_del) || i.consume_shortcut(&clear_bs))
        {
            if let Some(id) = ui.selected_slice {
                ui.delete_slice(id);
            }
        } else if ui.pen.as_ref().is_some_and(|p| !p.nodes.is_empty())
            && ctx.input(|i| i.key_pressed(Key::Backspace) || i.key_pressed(Key::Delete))
        {
            // The Pen tool handles these keys itself while a path is being drawn.
        } else if crate::curve_editor::owns_delete(ctx)
            && ctx.input(|i| i.key_pressed(Key::Backspace) || i.key_pressed(Key::Delete))
        {
            // A Curves box with the keyboard removes its point with these keys.
        } else if ctx.input_mut(|i| i.consume_shortcut(&clear_del) || i.consume_shortcut(&clear_bs))
        {
            if ui.doc.selection().is_some() {
                ui.fill_region(None, true, "Clear selection");
            } else {
                // Nothing selected: Delete removes the selected layer.
                ui.delete_selected_layer();
            }
        }
    }
}

impl Ui {
    /// Does what a menu item or a shortcut asks for.
    pub fn run_action(&mut self, action: crate::keymap::Action) {
        use crate::keymap::Action as A;
        match action {
            A::Anim(k) => self.anim_run_key(k),
            A::Undo => self.undo(),
            A::Redo => self.redo(),
            A::New => self.request(Request::New),
            A::Open => self.request(Request::Open),
            A::Save => self.save(),
            A::SaveAs => self.ask_for_path(FileAction::Save),
            A::Close => {
                if self.has_document {
                    self.request(Request::Close);
                }
            }
            A::Preferences => self.prefs_open = !self.prefs_open,
            A::SelectAll => self.select_all(),
            A::Deselect => {
                self.deselect_all();
            }
            A::InvertSelection => self.invert_selection(),
            A::FillSelection => self.fill_region(None, false, "Fill selection"),
            A::DuplicateLayer => self.duplicate_selected(),
            A::RenameLayer => {
                if self.has_document {
                    self.begin_rename_selected();
                }
            }
            A::Group => self.group_selection(),
            A::Ungroup => self.ungroup_selection(),
            A::FitToWindow => self.view.pending = Some(ViewCmd::FitToWindow),
            A::ActualSize => self.view.pending = Some(ViewCmd::ActualSize),
            A::ZoomIn => self.view.pending = Some(ViewCmd::ZoomIn),
            A::ZoomOut => self.view.pending = Some(ViewCmd::ZoomOut),
            A::RotateRight => self.view.pending = Some(ViewCmd::RotateBy(15f32.to_radians())),
            A::RotateLeft => self.view.pending = Some(ViewCmd::RotateBy(-15f32.to_radians())),
            A::ResetRotation => self.view.pending = Some(ViewCmd::ResetRotation),
            A::ToggleRulers | A::ToggleGuides | A::ToggleGrid => {
                let mut aids = self.settings.aids.clone();
                match action {
                    A::ToggleRulers => {
                        let at = self.persona.index();
                        aids.rulers[at] = !aids.rulers[at];
                    }
                    A::ToggleGuides => aids.guides = !aids.guides,
                    _ => aids.grid = !aids.grid,
                }
                self.apply_aids(aids);
            }
            A::ToggleSnapping => self.toggle_snapping(),
            A::TogglePanels => self.show_ui = !self.show_ui,
            A::ViewMask => self.view_mask = !self.view_mask,
            A::InvertMask => {
                if self.has_document {
                    self.invert_mask();
                }
            }
            A::QuickMask => {
                if self.has_document {
                    self.toggle_quick_mask();
                }
            }
            A::SelectAndMask => {
                if self.sel_mask.is_some() {
                    self.cancel_select_and_mask();
                } else if self.has_document
                    && let Err(e) = self.begin_select_and_mask()
                {
                    self.message = Some(e);
                }
            }
            A::MergeDown => {
                if self.has_document && self.selected.is_some() {
                    self.merge_layers(crate::mergeui::MergeKind::Down);
                }
            }
            A::StampVisible => {
                if self.has_document {
                    self.merge_layers(crate::mergeui::MergeKind::StampVisible);
                }
            }
            A::Print => self.open_print(),
            A::FreeTransform => {
                if self.has_document {
                    self.toggle_free_transform();
                }
            }
            A::TransformAgain => {
                if self.has_document
                    && let Err(e) = self.transform_again()
                {
                    self.message = Some(e);
                }
            }
            A::CommandPalette => {
                if self.cmd_palette.open {
                    self.close_palette();
                } else {
                    self.open_palette();
                }
            }
            A::Help => {
                let topic = self.context_help_topic();
                self.open_help(topic);
            }
            A::ExportEverything => self.request_export(crate::exportui::Scope::All),
            A::Tool(tool) => {
                // A tool of the current persona: in its column, or left out of the standard
                // column (its key still works). Tools of other personas wait for those.
                if self.persona_offers(self.persona, tool) {
                    self.tool = tool;
                    self.sync_tool_brush();
                }
            }
        }
    }
}

/// `demo`: start with a small pre-painted document.
/// Which windowing system to use on Linux. Native Wayland is the default when there is a Wayland
/// session (sharp on fractionally scaled screens; file drops work through the patched winit, see
/// `third_party/NOTICE.md`). If the window cannot be made there, X11 (XWayland) is tried next.
/// `NORSEVECPIXEL_BACKEND=wayland` or `x11` forces one and disables that fallback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Backend {
    Wayland,
    X11,
}

fn backend_choice(var: &str, wayland: bool, x11: bool) -> (Backend, bool) {
    match var.to_lowercase().as_str() {
        "wayland" => (Backend::Wayland, false),
        "x11" => (Backend::X11, false),
        _ if wayland => (Backend::Wayland, x11),
        _ => (Backend::X11, false),
    }
}

/// How the graphics adapter is chosen: by the name in the preferences, else by the power
/// preference (the best match first; an adapter that cannot draw to the window is never taken).
fn adapter_choice(
    name: String,
    power: crate::settings::PowerPref,
) -> egui_wgpu::NativeAdapterSelectorMethod {
    use egui_wgpu::wgpu::DeviceType;
    std::sync::Arc::new(move |adapters, surface| {
        let usable: Vec<&egui_wgpu::wgpu::Adapter> = adapters
            .iter()
            .filter(|a| surface.is_none_or(|s| a.is_surface_supported(s)))
            .collect();
        if let Some(a) = usable.iter().find(|a| a.get_info().name == name) {
            return Ok((*a).clone());
        }
        let rank = |t: DeviceType| match (power, t) {
            (crate::settings::PowerPref::High, DeviceType::DiscreteGpu)
            | (crate::settings::PowerPref::Low, DeviceType::IntegratedGpu) => 0,
            (_, DeviceType::DiscreteGpu | DeviceType::IntegratedGpu) => 1,
            (_, DeviceType::VirtualGpu) => 2,
            (_, DeviceType::Other) => 3,
            (_, DeviceType::Cpu) => 4,
        };
        usable
            .into_iter()
            .min_by_key(|a| rank(a.get_info().device_type))
            .cloned()
            .ok_or_else(|| "No graphics adapter can draw to the window".to_string())
    })
}

fn run_with(backend: Backend, demo: bool) -> eframe::Result {
    crate::reportui::note_window_system(backend == Backend::Wayland);
    let prefs =
        crate::settings::Settings::load(crate::settings::Settings::default_file().as_deref());
    let mut wgpu_options = egui_wgpu::WgpuConfiguration::default();
    if let egui_wgpu::WgpuSetup::CreateNew(setup) = &mut wgpu_options.wgpu_setup {
        setup.power_preference = match prefs.power {
            crate::settings::PowerPref::High => egui_wgpu::wgpu::PowerPreference::HighPerformance,
            crate::settings::PowerPref::Low => egui_wgpu::wgpu::PowerPreference::LowPower,
        };
        // Naming an adapter, or asking for low power, needs our own choice (the default one
        // goes by the environment variables of wgpu).
        if !prefs.adapter.is_empty() || prefs.power == crate::settings::PowerPref::Low {
            setup.native_adapter_selector =
                Some(adapter_choice(prefs.adapter.clone(), prefs.power));
        }
    }
    // egui-wgpu recreates a lost surface itself; one that is lost again and again counts as a
    // lost device (`gpulost.rs`).
    let gpu_watch = std::sync::Arc::new(crate::gpulost::GpuWatch::default());
    let usual = wgpu_options.on_surface_status.clone();
    let watch = gpu_watch.clone();
    wgpu_options.on_surface_status = std::sync::Arc::new(move |status| {
        if matches!(status, egui_wgpu::wgpu::CurrentSurfaceTexture::Lost) {
            watch.note_surface_lost_at(std::time::Instant::now());
        }
        usual(status)
    });
    let options = eframe::NativeOptions {
        wgpu_options,
        event_loop_builder: (backend == Backend::X11).then(|| {
            Box::new(
                |builder: &mut eframe::EventLoopBuilder<eframe::UserEvent>| {
                    use winit::platform::x11::EventLoopBuilderExtX11;
                    builder.with_x11();
                },
            ) as eframe::EventLoopBuilderHook
        }),
        viewport: egui::ViewportBuilder::default()
            .with_title("Norse Vecpixel")
            .with_inner_size([1500.0, 900.0])
            .with_min_inner_size([900.0, 560.0])
            .with_app_id("no.norsesoftware.norsevecpixel")
            .with_icon(std::sync::Arc::new(
                eframe::icon_data::from_png_bytes(include_bytes!(
                    "../../../assets/icon/norsevecpixel.png"
                ))
                .unwrap_or_default(),
            )),
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    eframe::run_native(
        "Norse Vecpixel",
        options,
        Box::new(move |cc| Ok(Box::new(VecpixelApp::new(cc, demo, gpu_watch)))),
    )
}

/// Files to open when the program has started (set from the command line), one tab each.
static START_FILES: std::sync::OnceLock<Vec<PathBuf>> = std::sync::OnceLock::new();

/// Asks for `paths` to be opened, each in a tab of its own, as soon as the window is up.
pub fn open_at_start(paths: Vec<PathBuf>) {
    let _ = START_FILES.set(paths);
}

pub fn run(demo: bool) -> eframe::Result {
    let set = |name: &str| std::env::var_os(name).is_some_and(|v| !v.is_empty());
    let var = std::env::var("NORSEVECPIXEL_BACKEND")
        .ok()
        .unwrap_or_default();
    let (first, fall_back) = backend_choice(&var, set("WAYLAND_DISPLAY"), set("DISPLAY"));
    match run_with(first, demo) {
        Err(e) if fall_back => {
            eprintln!("Native Wayland failed ({e}); trying X11 (XWayland)");
            run_with(Backend::X11, demo)
        }
        other => other,
    }
}

// Re-exported so canvas.rs can name the callback trait without another import path.
pub use egui_wgpu::CallbackTrait;

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("nvp-ui-test-{}-{name}", std::process::id()))
    }

    fn fresh() -> Ui {
        let mut ui = Ui::new();
        ui.saved_revision = ui.doc.revision();
        ui
    }

    #[test]
    fn a_fresh_document_is_clean_and_editing_makes_it_dirty() {
        let mut ui = fresh();
        assert!(!ui.is_dirty());
        assert!(!ui.title().contains('●'));
        ui.add_layer(LayerKind::Pixel);
        assert!(ui.is_dirty());
        assert!(ui.title().starts_with("● Untitled"));
    }

    #[test]
    fn undoing_every_step_makes_the_document_unchanged_again() {
        let mut ui = fresh();
        // The frame loop remembers the clean state of the history.
        ui.note_saved_state();
        ui.add_layer(LayerKind::Pixel);
        ui.add_layer(LayerKind::Pixel);
        assert!(ui.is_dirty());
        ui.undo();
        assert!(ui.is_dirty(), "one step is still done");
        ui.undo();
        assert!(!ui.is_dirty(), "every step undone: back to the start");
        assert!(!ui.title().contains('●'));
        ui.redo();
        assert!(ui.is_dirty(), "redo changes it again");
        ui.undo();
        assert!(!ui.is_dirty());

        // Saved in the middle: undo past it and redo back to it.
        let path = temp("undo-clean.nvp");
        ui.add_layer(LayerKind::Pixel);
        ui.save_nvp(path.clone()).expect("save");
        ui.add_layer(LayerKind::Pixel);
        ui.undo();
        assert!(!ui.is_dirty(), "back at the saved step");
        ui.undo();
        assert!(ui.is_dirty(), "before the saved step");
        ui.redo();
        assert!(!ui.is_dirty(), "redone to the saved step");
        std::fs::remove_file(&path).ok();

        // A snapshot is no undo step: undoing does not hide it.
        ui.add_layer(LayerKind::Pixel);
        ui.doc.add_snapshot("look");
        ui.undo();
        assert!(ui.is_dirty(), "the snapshot is still a change");

        // A new step after undo makes the old saved state unreachable.
        let mut ui = fresh();
        ui.note_saved_state();
        ui.add_layer(LayerKind::Pixel);
        ui.undo();
        ui.add_layer(LayerKind::Group);
        assert!(ui.is_dirty());
        ui.undo();
        assert!(!ui.is_dirty(), "the other branch undone: the start again");
    }

    #[test]
    fn destructive_requests_ask_first_only_when_there_are_unsaved_changes() {
        let mut ui = fresh();
        ui.request(Request::New);
        assert_eq!(ui.confirm, None, "clean document: no question");

        ui.add_layer(LayerKind::Pixel);
        ui.request(Request::Quit);
        assert_eq!(ui.confirm, Some(Request::Quit));
        assert!(!ui.should_close, "must not close before the user confirms");
        ui.perform(Request::Quit);
        assert!(ui.should_close);
    }

    #[test]
    fn save_then_open_restores_the_document_and_clears_the_dirty_flag() {
        let path = temp("flow.nvp");
        let mut ui = fresh();
        ui.add_layer(LayerKind::Group);
        let n_layers = ui.doc.walk().len();
        ui.doc
            .pixels_mut(ui.doc.roots()[0])
            .expect("pixels")
            .fill_rect(10, 10, 50, 50, [9, 8, 7, 255]);

        ui.save_nvp(path.clone()).expect("save");
        assert!(!ui.is_dirty());
        assert_eq!(ui.current_path.as_deref(), Some(path.as_path()));
        assert!(ui.title().contains("flow.nvp") && !ui.title().contains('●'));

        ui.add_layer(LayerKind::Pixel);
        assert!(ui.is_dirty());

        ui.open_any(&path).expect("open");
        assert!(!ui.is_dirty());
        assert_eq!(ui.doc.walk().len(), n_layers);
        let bg = ui.doc.roots()[0];
        assert_eq!(
            ui.doc.pixels(bg).expect("pixels").pixel(20, 20),
            [9, 8, 7, 255]
        );
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn notes_of_an_export_are_not_shown_as_import_notes_after_opening_something() {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../nvp-io/tests/fixtures/green-1x1-one-group-one-layer-inside.psd");
        let mut ui = fresh();
        ui.import_notes = vec!["x".into()];
        ui.notes_from_export = true;
        ui.open_any(&path).expect("open psd");
        assert!(
            !ui.notes_from_export,
            "an import must not inherit the export wording"
        );
    }

    #[test]
    fn opening_a_psd_file_replaces_the_document_and_collects_notes() {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../nvp-io/tests/fixtures/green-1x1-one-group-one-layer-inside.psd");
        let mut ui = fresh();
        ui.open_any(&path).expect("open psd");
        assert_eq!(ui.doc.canvas_size(), (1, 1));
        assert!(
            !ui.import_notes.is_empty(),
            "limitations are reported to the user"
        );
        assert!(ui.current_path.is_none(), "an import has no .nvp file yet");
        assert!(ui.is_dirty(), "and so counts as unsaved work");
    }

    #[test]
    fn openraster_files_open_drop_and_place() {
        // Written by our own exporter; the reader is tested against hand-made archives in nvp-io.
        let mut src = Document::new(12, 8, 72.0);
        let a = src
            .add_layer(None, "Back", nvp_core::LayerKind::Pixel)
            .unwrap();
        src.pixels_mut(a)
            .unwrap()
            .fill_rect(0, 0, 12, 8, [10, 20, 30, 255]);
        let b = src
            .add_layer(None, "Front", nvp_core::LayerKind::Pixel)
            .unwrap();
        src.pixels_mut(b)
            .unwrap()
            .fill_rect(2, 2, 4, 4, [200, 0, 0, 255]);
        let path = temp("open.ora");
        nvp_io::openraster::export(&path, &src).unwrap();

        let mut ui = fresh();
        ui.open_any(&path).expect("open ora");
        assert_eq!(ui.doc.canvas_size(), (12, 8));
        assert_eq!(ui.doc.walk().len(), 2);
        assert!(ui.current_path.is_none());
        assert!(ui.is_dirty());

        // Dropped, it is a document (a new tab), not a picture layer.
        let mut dropped = fresh();
        dropped.files_dropped(vec![path.clone()]);
        assert!(
            dropped.pending_file.is_some(),
            "queued as a document to open"
        );
        assert!(dropped.message.is_none(), "not counted as unsupported");

        // Placed, it is one layer holding the merged picture.
        let mut placing = fresh();
        let before = placing.doc.walk().len();
        placing.place_file(&path).expect("place ora");
        assert_eq!(placing.doc.walk().len(), before + 1);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn mask_commands_through_the_ui_with_undo() {
        let mut ui = fresh();
        let layer = ui.selected.expect("a layer is selected");

        ui.add_mask(NewMask::FromSelection);
        assert!(
            ui.doc.mask(layer).is_none(),
            "no selection: nothing is added"
        );
        assert!(ui.message.is_some());

        ui.doc
            .set_selection(Some(TiledMask::rect(2480, 3508, 100, 100, 200, 200)));
        ui.add_mask(NewMask::FromSelection);
        let m = ui.doc.mask(layer).expect("mask");
        assert_eq!((m.value(150, 150), m.value(50, 50)), (255, 0));
        assert!(ui.edit_mask, "painting goes to the new mask");
        assert_eq!(ui.editable_mask_layer(), Some(layer));

        ui.invert_mask();
        assert_eq!(ui.doc.mask(layer).expect("mask").value(150, 150), 0);
        ui.toggle_mask_enabled();
        assert!(!ui.doc.layer(layer).expect("layer").mask_enabled);

        ui.undo();
        ui.undo();
        assert_eq!(ui.doc.mask(layer).expect("mask").value(150, 150), 255);
        ui.delete_mask();
        assert!(ui.doc.mask(layer).is_none());
        assert!(!ui.edit_mask);
        ui.undo();
        assert!(
            ui.doc.mask(layer).is_some(),
            "deleting a mask can be undone"
        );

        // Applying bakes the mask into the pixels in one undoable step.
        ui.doc
            .pixels_mut(layer)
            .expect("pixels")
            .fill_rect(120, 120, 20, 20, [1, 2, 3, 255]);
        let steps = ui.history.labels().count();
        ui.apply_mask();
        assert!(ui.doc.mask(layer).is_none());
        assert_eq!(ui.history.labels().count(), steps + 1);
        ui.undo();
        assert!(ui.doc.mask(layer).is_some());
        ui.apply_mask();
        assert!(ui.doc.mask(layer).is_none());
        ui.undo();

        // Vector layers cannot have masks.
        ui.add_layer(LayerKind::Vector);
        let before = ui.history.labels().count();
        ui.add_mask(NewMask::RevealAll);
        assert_eq!(ui.history.labels().count(), before);
    }

    #[test]
    fn dialogs_start_in_the_right_place_with_sensible_names() {
        let dir = temp("dialog-dir");
        std::fs::create_dir_all(&dir).expect("mkdir");
        let mut ui = fresh();
        ui.last_dir = Some(dir.clone());

        ui.ask_for_path(FileAction::Export);
        let (action, _) = ui.dialog.take().expect("dialog");
        assert_eq!(action, FileAction::Export);

        ui.ask_for_path(FileAction::Save);
        assert!(matches!(ui.dialog, Some((FileAction::Save, _))));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn opened_and_saved_files_enter_the_recent_list_and_recent_files_open() {
        let a = temp("recent-a.nvp");
        let b = temp("recent-b.nvp");
        let mut ui = fresh();
        ui.save_nvp(a.clone()).expect("save a");
        ui.add_layer(LayerKind::Pixel);
        ui.save_nvp(b.clone()).expect("save b");
        assert_eq!(ui.recent.paths(), [b.clone(), a.clone()]);

        ui.open_any(&a).expect("open a");
        assert_eq!(ui.recent.paths()[0], a, "opening moves a file to the front");

        // Opening from the list while there are unsaved changes asks nothing: it gets a tab.
        ui.add_layer(LayerKind::Pixel);
        ui.request(Request::OpenPath(b.clone()));
        assert_eq!(ui.confirm, None);
        assert_eq!(ui.pending_file, Some((FileAction::Open, b.clone())));

        // A file that cannot be opened is reported, and the list is not polluted by it.
        let missing = temp("recent-missing.nvp");
        assert!(ui.open_any(&missing).is_err());
        assert!(!ui.recent.paths().contains(&missing));
        std::fs::remove_file(&a).ok();
        std::fs::remove_file(&b).ok();
    }

    #[test]
    fn an_svg_with_stretched_gradients_and_copies_looks_like_the_reference_renderer() {
        // An elliptical, rotated radial gradient with a focus, and two copies (<use>) of a shape
        // that has a transform of its own: both were wrong once (a plain circle; copies far away).
        let text = r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="400" height="200">
          <defs>
            <radialGradient id="g" gradientUnits="userSpaceOnUse" cx="100" cy="60" fx="140" fy="40" r="60"
                gradientTransform="matrix(2.5 1.2 -0.6 1.1 -80 -30)">
              <stop offset="0" stop-color="#ffffff"/><stop offset="1" stop-color="#102040"/>
            </radialGradient>
            <path id="star" d="M0 -10 L3 -3 L10 0 L3 3 L0 10 L-3 3 L-10 0 L-3 -3 Z" transform="scale(2)" fill="#ff0000"/>
          </defs>
          <rect width="400" height="200" fill="url(#g)"/>
          <use xlink:href="#star" transform="translate(300 40)"/>
          <use xlink:href="#star" transform="translate(320 150) rotate(30)"/>
        </svg>"##;
        let path = temp("warp.svg");
        std::fs::write(&path, text).expect("write");
        let mut ui = fresh();
        ui.open_any(&path).expect("open");
        let reference = nvp_io::svg::rasterize(&path, None).expect("reference");
        let (w, h) = ui.doc.canvas_size();
        assert_eq!((w, h), (400, 200));
        let composite = nvp_raster::composite_document(&ui.doc);
        let shown = |p: [f32; 4]| -> [i32; 3] {
            std::array::from_fn(|i| {
                (nvp_color::linear_to_srgb(p[i] * p[3] + (1.0 - p[3])) * 255.0).round() as i32
            })
        };
        let mut worst = 0;
        let mut outliers = std::collections::HashSet::new();
        for y in (3..200).step_by(13) {
            for x in (3..400).step_by(11) {
                let got = shown(composite[(y * 400 + x) as usize]);
                let i = ((y * 400 + x) * 4) as usize;
                let a = f32::from(reference.data[i + 3]) / 255.0;
                let want: [i32; 3] = std::array::from_fn(|c| {
                    (f32::from(reference.data[i + c]) * a + 255.0 * (1.0 - a)).round() as i32
                });
                for c in 0..3 {
                    let d = (got[c] - want[c]).abs();
                    if d > 6 {
                        // Only the anti-aliased edge of a small star may differ.
                        outliers.insert((x, y));
                    }
                    worst = worst.max(d);
                }
            }
        }
        assert!(
            outliers.len() <= 2 && worst <= 80,
            "differs from the reference renderer at {outliers:?} (up to {worst} codes)"
        );
        // The copies landed where the reference put them: red at the first one's centre.
        let at = |x: usize, y: usize| shown(composite[y * 400 + x]);
        assert!(at(300, 40)[0] > 200 && at(300, 40)[1] < 60);
        std::fs::remove_file(path).ok();
    }

    #[test]
    fn svg_files_open_as_editable_shapes_and_place_scaled_to_the_canvas() {
        let path = temp("pic.svg");
        std::fs::write(
            &path,
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="4000" height="2000"><rect width="4000" height="2000" fill="#00ff00"/></svg>"##,
        )
        .expect("write");

        let mut ui = fresh();
        ui.open_any(&path).expect("open svg");
        assert_eq!(ui.doc.canvas_size(), (4000, 2000));
        let id = ui.doc.roots()[0];
        assert_eq!(
            ui.doc.pixels(id).expect("pixels").pixel(10, 10),
            [0, 255, 0, 255]
        );
        assert!(
            ui.doc.vector(id).is_some(),
            "the rectangle is an editable shape"
        );
        assert!(ui.import_notes.is_empty());
        for (x, y) in [(3990, 1990), (3000, 1500), (2500, 100), (100, 1500)] {
            assert_eq!(
                ui.doc.pixels(id).expect("pixels").pixel(x, y),
                [0, 255, 0, 255],
                "the whole canvas is covered, not just the top-left part: {x},{y}"
            );
        }
        assert_eq!(
            ui.history.labels().count(),
            0,
            "opening is not an undoable edit"
        );

        // A drawing with an embedded picture stays a picture, and the user is told.
        let with_pic = temp("withpic.svg");
        std::fs::write(
            &with_pic,
            r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="4" height="4"><image width="4" height="4" xlink:href="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=="/></svg>"##,
        )
        .expect("write");
        let mut other = fresh();
        other.open_any(&with_pic).expect("open svg with picture");
        assert!(other.doc.vector(other.doc.roots()[0]).is_none());
        assert!(
            !other.import_notes.is_empty(),
            "the user is told it became pixels"
        );

        // Placed into a small document, it is scaled down to fit.
        let mut small = fresh();
        small.doc = Document::new(400, 400, 72.0);
        small.selected = None;
        small.place_file(&path).expect("place svg");
        let group = small.doc.roots()[0];
        assert!(
            small.doc.layer(group).unwrap().name.ends_with("pic"),
            "named after the file"
        );
        assert_eq!(
            small.doc.layer(group).unwrap().kind,
            nvp_core::LayerKind::Group,
            "one group named after the file"
        );
        let kids = small.doc.layer(group).unwrap().children.clone();
        assert_eq!(kids.len(), 1);
        assert!(
            small.doc.vector(kids[0]).is_some(),
            "placed as an editable shape, not as pixels"
        );
        let shown = nvp_raster::composite_document(&small.doc);
        let at = |x: usize, y: usize| shown[y * 400 + x];
        assert!(
            at(399, 101)[1] > 0.9 && at(399, 101)[3] > 0.99,
            "scaled to the full width"
        );
        assert!(
            at(200, 99)[3] == 0.0,
            "centred: 400 x 200 leaves 100 px above"
        );
        assert!(
            at(200, 301)[3] == 0.0 && at(200, 299)[3] > 0.99,
            "and 100 px below"
        );
        assert_eq!(small.history.labels().count(), 1, "one undo step");
        small.undo();
        assert_eq!(small.doc.roots().len(), 0, "undone as a whole");

        // A drawing with an embedded picture is refused as shapes and falls back, with a note.
        let mut fallback = fresh();
        fallback.doc = Document::new(400, 400, 72.0);
        fallback.selected = None;
        fallback
            .place_file(&with_pic)
            .expect("place svg with picture");
        assert_eq!(fallback.doc.roots().len(), 1, "something was placed");
        std::fs::remove_file(&with_pic).ok();
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn placed_files_land_at_the_top_level_never_inside_the_selected_group() {
        let svg = temp("toplevel.svg");
        std::fs::write(
            &svg,
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><rect width="40" height="20" fill="#0f0"/></svg>"##,
        )
        .expect("write svg");
        let png = temp("toplevel.png");
        let bytes = nvp_io::encode_png(&nvp_io::Rgba8Image {
            width: 4,
            height: 4,
            data: vec![200; 64],
            source_profile: None,
        })
        .expect("encode png");
        std::fs::write(&png, bytes).expect("write png");

        let mut ui = fresh();
        ui.doc = Document::new(400, 400, 72.0);
        ui.selected = None;
        // A group is selected before the first Place: the file must still go to the root.
        let held = ui.doc.add_layer(None, "Held", LayerKind::Group).unwrap();
        ui.selected = Some(held);
        let steps = ui.history.labels().count();
        let mut groups = Vec::new();
        for _ in 0..5 {
            ui.place_file(&svg).expect("place svg");
            let gid = ui.selected.expect("the placed group is selected");
            assert_eq!(ui.doc.layer(gid).unwrap().kind, LayerKind::Group);
            groups.push(gid);
        }
        let roots = ui.doc.roots().to_vec();
        for g in &groups {
            assert_eq!(
                ui.doc.layer(*g).unwrap().parent,
                None,
                "a sibling at the root"
            );
        }
        assert_eq!(
            &roots[roots.len() - 5..],
            &groups[..],
            "each above the last"
        );
        assert!(ui.doc.layer(held).unwrap().children.is_empty());
        assert_eq!(
            ui.history.labels().count(),
            steps + 5,
            "one undo step per file"
        );

        // A plain picture follows the same rule.
        ui.selected = Some(held);
        ui.place_file(&png).expect("place png");
        let pic = ui.selected.expect("the picture is selected");
        assert_eq!(ui.doc.layer(pic).unwrap().parent, None);
        assert_eq!(*ui.doc.roots().last().unwrap(), pic);
        assert_eq!(ui.history.labels().count(), steps + 6);

        std::fs::remove_file(&svg).ok();
        std::fs::remove_file(&png).ok();
    }

    #[test]
    fn a_sixteen_bit_picture_opens_as_a_sixteen_bit_document_and_converts_with_undo() {
        let path = temp("fine.png");
        let codes: [u16; 4] = [0x7F00, 0x7F20, 0x7F80, 0x7FF0];
        let px: Vec<[f32; 4]> = codes
            .iter()
            .map(|&c| nvp_color::rgba16_to_linear([c, c, c, 65535]))
            .collect();
        let options = nvp_io::ExportOptions {
            sixteen_bit: true,
            ..Default::default()
        };
        nvp_io::write_image_linear_with(&path, 4, 1, &px, &options).expect("write");

        let mut ui = fresh();
        ui.open_any(&path).expect("open");
        assert!(ui.doc.is_deep(), "a 16-bit file opens as a 16-bit document");
        let id = ui.doc.roots()[0];
        for (i, &c) in codes.iter().enumerate() {
            assert!(ui.doc.pixels(id).unwrap().pixel16(i as u32, 0)[0].abs_diff(c) <= 1);
        }
        // Convert down (rounds) and undo (brings every bit back).
        let before = ui.doc.pixels(id).unwrap().pixel16(1, 0);
        ui.exec(nvp_core::ConvertDepth::new(false));
        assert!(!ui.doc.is_deep());
        ui.undo();
        assert!(ui.doc.is_deep());
        assert_eq!(ui.doc.pixels(id).unwrap().pixel16(1, 0), before);
        // Placed into an 8-bit document the picture is rounded to 8 bits.
        let mut eight = fresh();
        eight.place_file(&path).expect("place");
        assert!(!eight.doc.is_deep());
        let layer = eight.selected.unwrap();
        assert_eq!(eight.doc.pixels(layer).unwrap().pixel(0, 0)[0], 0x7F);
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn a_floating_point_picture_opens_as_a_32_bit_document_and_exports_its_bright_values() {
        let path = temp("bright.tif");
        let src = vec![
            [20.0f32, 10.0, 5.0, 1.0],
            [0.5, 0.5, 0.5, 1.0],
            [0.0, 0.0, 0.0, 1.0],
            [1.0, 1.0, 1.0, 1.0],
        ];
        nvp_io::write_tiff_f32(&path, 2, 2, &src).expect("write");
        let mut ui = fresh();
        ui.open_any(&path).expect("open");
        assert!(ui.doc.is_float(), "a float TIFF opens as a 32-bit document");
        let id = ui.doc.roots()[0];
        assert_eq!(ui.doc.pixels(id).unwrap().pixel_f32(0, 0), src[0]);
        // The CPU composite keeps the 20.0 that a screen cannot show.
        assert_eq!(nvp_raster::composite_document(&ui.doc)[0], src[0]);
        // Placed into an 8-bit document the values are clipped to white.
        let mut eight = fresh();
        eight.place_file(&path).expect("place");
        let layer = eight.selected.unwrap();
        assert_eq!(
            eight.doc.pixels(layer).unwrap().pixel(0, 0)[..3],
            [255, 255, 255]
        );
        // Conversion down and undo.
        ui.exec(nvp_core::ConvertDepth::new(false));
        assert_eq!(ui.doc.pixels(id).unwrap().pixel(0, 0)[0], 255);
        ui.undo();
        assert_eq!(ui.doc.pixels(id).unwrap().pixel_f32(0, 0)[0], 20.0);
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn pictures_with_other_profiles_are_converted_and_the_user_is_told() {
        use nvp_color::icc::Profile;
        let path = temp("p3-photo.png");
        // sRGB (200,100,50) stored as Display P3 with its profile embedded.
        let px = [nvp_color::rgba8_to_linear([200, 100, 50, 255]); 4];
        let options = nvp_io::ExportOptions {
            profile: Profile::DisplayP3,
            ..Default::default()
        };
        nvp_io::write_image_linear_with(&path, 2, 2, &px, &options).expect("write");

        let mut ui = fresh();
        let message = ui.open_any(&path).expect("open");
        assert!(
            message.contains("converted from") && message.contains("P3"),
            "{message}"
        );
        let id = ui.doc.roots()[0];
        let p = ui.doc.pixels(id).expect("pixels").pixel(0, 0);
        assert!(
            p[0].abs_diff(200) <= 3 && p[1].abs_diff(100) <= 3 && p[2].abs_diff(50) <= 3,
            "{p:?}"
        );

        let placed = ui.place_file(&path).expect("place");
        assert!(placed.contains("converted from"), "{placed}");
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn export_asks_for_options_first_and_other_actions_do_not() {
        let mut ui = fresh();
        let out = temp("out.jpg");
        ui.file_chosen(FileAction::Export, out.clone());
        assert_eq!(ui.export_dialog.as_deref(), Some(out.as_path()));
        assert!(
            ui.pending_file.is_none(),
            "nothing is written before the options are confirmed"
        );
        assert_eq!(ui.export_options, nvp_io::ExportOptions::default());

        let doc = temp("x.nvp");
        ui.file_chosen(FileAction::Save, doc.clone());
        assert_eq!(ui.pending_file, Some((FileAction::Save, doc.clone())));
        assert_eq!(ui.last_dir.as_deref(), doc.parent());
    }

    #[test]
    fn exporting_to_svg_asks_for_its_options_and_a_psd_does_not() {
        let mut ui = Ui::demo();
        let svg = temp("out.svg");
        ui.file_chosen(FileAction::Export, svg.clone());
        assert_eq!(ui.export_dialog.as_deref(), Some(svg.as_path()));
        assert!(ui.pending_file.is_none());
        ui.export_dialog = None;
        let psd = temp("out.psd");
        ui.file_chosen(FileAction::Export, psd.clone());
        assert!(ui.export_dialog.is_none());
        assert_eq!(ui.pending_file, Some((FileAction::Export, psd)));
        // The options reach the writer: without pictures the pixel layers are left out.
        ui.svg_options.embed_pictures = false;
        let none = nvp_io::svg_shapes::to_svg_with(&ui.doc, &ui.svg_options).0;
        let all = nvp_io::svg_shapes::to_svg_with(&ui.doc, &Default::default()).0;
        assert!(none.len() < all.len());
    }

    #[test]
    fn adjustment_layers_through_the_ui() {
        let mut ui = fresh();
        let before = ui.history.labels().count();
        ui.add_adjustment("exposure");
        let id = ui.selected.expect("selected");
        assert_eq!(ui.doc.layer(id).expect("layer").kind, LayerKind::Adjustment);
        assert_eq!(ui.doc.layer(id).expect("layer").name, "Exposure");
        assert_eq!(ui.history.labels().count(), before + 1);
        assert!(
            ui.editable_pixel_layer().is_none(),
            "tools do not paint on adjustment layers"
        );

        ui.add_adjustment("does_not_exist");
        assert_eq!(
            ui.history.labels().count(),
            before + 1,
            "unknown kinds are ignored"
        );

        // Adjustment layers can have masks.
        ui.add_mask(NewMask::HideAll);
        assert!(ui.doc.mask(id).is_some());
        assert_eq!(ui.editable_mask_layer(), Some(id));

        ui.undo();
        ui.undo();
        assert!(
            ui.doc.layer(id).is_none(),
            "undo removes the adjustment layer again"
        );
    }

    #[test]
    fn transform_operations_and_apply_go_through_undo() {
        let mut ui = fresh();
        ui.add_layer(LayerKind::Pixel);
        let id = ui.selected.expect("selected");
        ui.doc
            .pixels_mut(id)
            .expect("pixels")
            .fill_rect(10, 10, 20, 10, [255, 0, 0, 255]);

        ui.transform_op(TransformOp::FlipHorizontal);
        let flipped = ui.doc.layer(id).expect("layer").transform;
        assert_ne!(flipped, nvp_core::Transform::IDENTITY);
        // The content stays where it is, mirrored around its own centre.
        let r = ui.doc.canvas_bounds(id).expect("bounds");
        assert_eq!((r.x0, r.y0, r.x1, r.y1), (10.0, 10.0, 30.0, 20.0));

        ui.transform_op(TransformOp::Rotate(90.0));
        let r = ui.doc.canvas_bounds(id).expect("bounds");
        assert!((r.width() - 10.0).abs() < 1e-3 && (r.height() - 20.0).abs() < 1e-3);

        let before_apply = ui.history.labels().count();
        ui.apply_transform();
        assert_eq!(ui.history.labels().count(), before_apply + 1);
        let layer = ui.doc.layer(id).expect("layer");
        assert!(layer.transform.is_identity());
        // The pixels now sit where the transformed layer showed them: 10 wide, 20 tall.
        let b = ui
            .doc
            .pixels(id)
            .expect("pixels")
            .content_bounds()
            .expect("some");
        assert_eq!((b.2 - b.0, b.3 - b.1), (10, 20));

        ui.undo();
        assert!(!ui.doc.layer(id).expect("layer").transform.is_identity());
        let r = ui.doc.canvas_bounds(id).expect("bounds");
        assert!(
            (r.width() - 10.0).abs() < 1e-3,
            "undo restores the transform"
        );

        ui.transform_op(TransformOp::Reset);
        assert!(ui.doc.layer(id).expect("layer").transform.is_identity());
    }

    #[test]
    fn adjustment_layers_refuse_transforms() {
        let mut ui = fresh();
        ui.add_adjustment("exposure");
        let before = ui.history.labels().count();
        ui.transform_op(TransformOp::FlipVertical);
        assert_eq!(ui.history.labels().count(), before);
        assert!(ui.message.is_some());
    }

    #[test]
    fn filters_menu_changes_pixels_inside_the_selection_with_undo() {
        let mut ui = fresh();
        ui.add_layer(LayerKind::Pixel);
        let id = ui.selected.expect("selected");
        let (w, h) = ui.doc.canvas_size();
        ui.doc
            .pixels_mut(id)
            .expect("pixels")
            .fill_rect(0, 0, w, h, [255, 255, 255, 255]);
        ui.doc
            .pixels_mut(id)
            .expect("pixels")
            .fill_rect(10, 10, 20, 20, [0, 0, 0, 255]);
        let snapshot = |ui: &Ui| -> Vec<[u8; 4]> {
            (0..60)
                .map(|x| ui.doc.pixels(id).expect("pixels").pixel(x, 20))
                .collect()
        };
        let before = snapshot(&ui);
        ui.doc
            .set_selection(Some(TiledMask::rect(w, h, 0, 0, 20, h)));

        let labels = ui.history.labels().count();
        ui.apply_filter_to_layer(&Filter::GaussianBlur { radius: 4.0 });
        assert_eq!(ui.history.labels().count(), labels + 1, "one undo step");
        let after = snapshot(&ui);
        assert_ne!(after[5..20], before[5..20], "blurred inside the selection");
        assert_eq!(after[20..], before[20..], "untouched outside it");

        ui.undo();
        assert_eq!(snapshot(&ui), before, "undo restores every pixel");
        ui.redo();
        assert_eq!(snapshot(&ui), after);

        // No usable layer, or a filter that does nothing, is reported rather than recorded.
        let labels = ui.history.labels().count();
        ui.apply_filter_to_layer(&Filter::GaussianBlur { radius: 0.0 });
        assert_eq!(ui.history.labels().count(), labels);
        assert!(ui.message.is_some());
        ui.add_adjustment("invert");
        ui.apply_filter_to_layer(&Filter::GaussianBlur { radius: 4.0 });
        assert_eq!(
            ui.history.labels().count(),
            labels + 1,
            "only the adjustment layer was added"
        );
    }

    #[test]
    fn cropping_through_the_ui_survives_save_and_undo() {
        use crate::crop::CropBox;
        let mut ui = fresh();
        ui.add_layer(LayerKind::Pixel);
        let id = ui.selected.expect("selected");
        ui.doc
            .pixels_mut(id)
            .expect("pixels")
            .fill_rect(300, 200, 50, 40, [10, 200, 30, 255]);
        let (w, h) = ui.doc.canvas_size();
        ui.doc
            .set_selection(Some(TiledMask::rect(w, h, 290, 190, 400, 260)));

        ui.crop_to_selection();
        assert_eq!(ui.doc.canvas_size(), (110, 70));
        assert!(ui.doc.selection().is_none(), "the selection is cleared");
        assert_eq!(
            ui.doc.pixels(id).expect("pixels").pixel(10, 10),
            [10, 200, 30, 255]
        );
        let cropped = nvp_raster::composite_document(&ui.doc);

        let path = temp("crop_roundtrip.nvp");
        ui.save_nvp(path.clone()).expect("saved");
        let mut reopened = fresh();
        reopened.open_any(&path).expect("opened");
        std::fs::remove_file(&path).ok();
        assert_eq!(reopened.doc.canvas_size(), (110, 70));
        assert_eq!(nvp_raster::composite_document(&reopened.doc), cropped);

        ui.undo();
        assert_eq!(ui.doc.canvas_size(), (w, h));
        assert!(
            ui.doc.selection().is_some(),
            "undo brings the selection back"
        );

        // Nonsense is refused and changes nothing.
        let labels = ui.history.labels().count();
        ui.crop_canvas(CropBox {
            x0: 5,
            y0: 5,
            x1: 5,
            y1: 50,
        });
        ui.crop_canvas(CropBox {
            x0: 0,
            y0: 0,
            x1: w as i32,
            y1: h as i32,
        });
        assert_eq!(ui.history.labels().count(), labels);
    }

    #[test]
    fn dropped_files_open_or_add_depending_on_the_document() {
        let write_png = |name: &str, w: u32, h: u32, rgba: [u8; 4]| {
            let path = temp(name);
            let px = vec![nvp_color::rgba8_to_linear(rgba); (w * h) as usize];
            nvp_io::write_image_linear(&path, w, h, &px).expect("write png");
            path
        };
        let a = write_png("drop_a.png", 64, 48, [255, 0, 0, 255]);
        let b = write_png("drop_b.png", 20, 20, [0, 0, 255, 255]);
        let note = temp("drop_notes.txt");
        std::fs::write(&note, "hello").expect("write");

        // The empty startup document: the first picture becomes the document, the rest layers.
        let mut ui = fresh();
        assert!(ui.pristine);
        ui.files_dropped(vec![a.clone(), b.clone(), note.clone()]);
        assert_eq!(ui.doc.canvas_size(), (64, 48));
        assert_eq!(
            ui.doc.roots().len(),
            2,
            "picture A as the document, B placed"
        );
        assert!(!ui.pristine);
        assert!(
            ui.message
                .as_deref()
                .is_some_and(|m| m.contains("not a supported type"))
        );

        // Once something has been opened, a dropped picture is added as a layer.
        let layers = ui.doc.roots().len();
        ui.files_dropped(vec![b.clone()]);
        assert_eq!(ui.doc.roots().len(), layers + 1);
        assert_eq!(
            ui.doc.canvas_size(),
            (64, 48),
            "the document was not replaced"
        );

        // A document file opens in a new tab (nothing is asked), and the rest is ignored.
        let nvp = temp("drop_doc.nvp");
        ui.save_nvp(nvp.clone()).expect("saved");
        ui.files_dropped(vec![b.clone()]); // now there are unsaved changes again
        ui.files_dropped(vec![nvp.clone(), a.clone()]);
        assert!(ui.confirm.is_none(), "unsaved work stays in its tab");
        assert!(ui.pending_file.is_some());
        assert!(ui.message.as_deref().is_some_and(|m| m.contains("ignored")));
        // Nothing usable at all: only a note.
        let mut empty = fresh();
        empty.files_dropped(vec![note.clone()]);
        assert!(empty.pristine && empty.doc.roots().len() == 1);

        for p in [a, b, note, nvp] {
            std::fs::remove_file(p).ok();
        }
    }

    #[test]
    fn new_opens_the_dialog_and_creating_replaces_the_document() {
        let mut ui = fresh();
        ui.request(Request::New);
        assert!(ui.new_dialog.is_some(), "File > New opens the dialog");
        assert_eq!(ui.doc.canvas_size(), (2480, 3508), "nothing changes yet");

        let mut dialog = ui.new_dialog.take().expect("dialog");
        dialog
            .settings
            .apply_preset(1280.0, 720.0, nvp_core::Unit::Px, 72.0);
        dialog.settings.transparent = true;
        ui.create_document(dialog.settings.create().expect("document"));
        assert_eq!(ui.doc.canvas_size(), (1280, 720));
        assert!(!ui.pristine);
        let id = ui.doc.roots()[0];
        assert_eq!(ui.doc.pixels(id).expect("pixels").pixel(5, 5)[3], 0);
        assert!(!ui.is_dirty());
        assert_eq!(ui.selected, Some(id));
    }

    #[test]
    fn customising_a_brush_save_as_and_save_follow_the_rules() {
        use crate::brushlib::BrushRef;
        let mut ui = fresh();
        ui.select_brush(BrushRef::Builtin(0));
        assert!(!ui.brush_modified());
        let original = ui
            .brush_lib
            .get(&BrushRef::Builtin(0))
            .cloned()
            .expect("builtin");

        // Change a standard brush: it counts as modified, and plain Save is not allowed.
        ui.brush.radius = 40.0;
        ui.brush_style.spacing = 0.5;
        assert!(ui.brush_modified());
        assert!(
            ui.save_brush("Hard Round").is_err(),
            "built-in brushes are never overwritten"
        );

        // Save As makes a new brush of the user's; the standard one is untouched.
        ui.save_brush_as("Fat marker").expect("save as");
        let Some(BrushRef::User(id)) = ui.brush_origin.clone() else {
            panic!("the new brush should be selected");
        };
        assert!(!ui.brush_modified(), "the live brush equals the new brush");
        assert_eq!(ui.brush_lib.get(&BrushRef::Builtin(0)), Some(&original));
        let saved = ui
            .brush_lib
            .get(&BrushRef::User(id.clone()))
            .expect("saved")
            .clone();
        assert_eq!((saved.settings.size, saved.settings.spacing), (80.0, 0.5));

        // Change the custom brush and Save: the same brush is overwritten, no copy appears.
        ui.brush.hardness = 0.1;
        assert!(ui.brush_modified());
        ui.save_brush("Fat marker").expect("save");
        assert_eq!(ui.brush_lib.user().len(), 1);
        assert_eq!(
            ui.brush_lib
                .get(&BrushRef::User(id.clone()))
                .expect("brush")
                .settings
                .hardness,
            0.1
        );
        assert!(!ui.brush_modified());

        // Picking another brush replaces the live settings but keeps the colour.
        ui.brush.color = [10, 20, 30];
        ui.select_brush(BrushRef::Builtin(2));
        assert_eq!(ui.brush.color, [10, 20, 30]);
        assert_ne!(ui.brush.hardness, 0.1);

        ui.delete_user_brush(&id);
        assert!(ui.brush_lib.user().is_empty());
    }

    #[test]
    fn brush_files_are_imported_by_drop_and_by_name() {
        use crate::brushlib::BrushRef;
        let path = temp("shared.nvpbrush");
        let mut preset = nvp_io::brushes::BrushPreset::new(
            "Shared brush",
            "Inks",
            nvp_io::brushes::BrushSettings {
                size: 12.0,
                ..Default::default()
            },
        );
        preset.author = "Author".into();
        nvp_io::brushes::write_brushes(&path, &[preset]).expect("write");

        let mut ui = fresh();
        ui.files_dropped(vec![path.clone()]);
        assert_eq!(ui.brush_lib.user().len(), 1);
        let got = &ui.brush_lib.user()[0].preset;
        assert_eq!(
            (
                got.name.as_str(),
                got.category.as_str(),
                got.author.as_str()
            ),
            ("Shared brush", "Inks", "Author")
        );
        assert_eq!(ui.brush.radius, 6.0, "the imported brush is selected");
        assert!(matches!(ui.brush_origin, Some(BrushRef::User(_))));
        assert!(
            ui.pristine,
            "importing brushes does not replace the document"
        );

        // Something that is not a brush file gives a message, not a crash.
        let bad = temp("bad.nvpbrush");
        std::fs::write(&bad, b"nope").expect("write");
        ui.files_dropped(vec![bad.clone()]);
        assert_eq!(ui.brush_lib.user().len(), 1);
        assert!(
            ui.message
                .as_deref()
                .is_some_and(|m| m.contains("bad.nvpbrush"))
        );
        for p in [path, bad] {
            std::fs::remove_file(p).ok();
        }
    }

    #[test]
    fn the_system_dialog_answers_are_handled_and_failures_fall_back_to_ours() {
        use crate::portal::Outcome;
        let waiting = |ui: &mut Ui, action, outcome| {
            let (tx, rx) = std::sync::mpsc::channel();
            tx.send(outcome).expect("send");
            ui.portal_wait = Some((action, rx));
            ui.use_portal = true;
        };

        // Chosen: handled like a file picked in our own dialog.
        let mut ui = fresh();
        waiting(
            &mut ui,
            FileAction::Open,
            Outcome::Chosen(PathBuf::from("/tmp/x.png")),
        );
        ui.poll_portal();
        assert_eq!(
            ui.pending_file,
            Some((FileAction::Open, PathBuf::from("/tmp/x.png")))
        );
        assert!(ui.portal_wait.is_none());

        // Cancelled: nothing happens.
        let mut ui = fresh();
        waiting(&mut ui, FileAction::Place, Outcome::Cancelled);
        ui.poll_portal();
        assert!(ui.pending_file.is_none() && ui.dialog.is_none() && ui.portal_wait.is_none());

        // No portal: our own dialog opens for the same purpose, and stays the choice.
        let mut ui = fresh();
        waiting(
            &mut ui,
            FileAction::Save,
            Outcome::Unavailable("no portal".into()),
        );
        ui.poll_portal();
        assert!(matches!(ui.dialog, Some((FileAction::Save, _))));
        assert!(!ui.use_portal);

        // Still waiting: nothing changes. A vanished dialog thread counts as a failure.
        let mut ui = fresh();
        let (tx, rx) = std::sync::mpsc::channel::<Outcome>();
        ui.portal_wait = Some((FileAction::Open, rx));
        ui.poll_portal();
        assert!(ui.portal_wait.is_some() && ui.dialog.is_none());
        drop(tx);
        ui.poll_portal();
        assert!(matches!(ui.dialog, Some((FileAction::Open, _))));
    }

    #[test]
    fn save_in_the_unsaved_changes_question_saves_then_carries_on() {
        let path = temp("quit_after_save.nvp");

        // Save works: the file is written, then the program closes.
        let mut ui = fresh();
        ui.current_path = Some(path.clone());
        ui.add_layer(LayerKind::Pixel);
        ui.request(Request::Quit);
        assert_eq!(ui.confirm, Some(Request::Quit));
        // What the Save button does:
        let request = ui.confirm.take().expect("question");
        ui.after_save = Some(request);
        ui.save();
        let (action, saved_to) = ui.pending_file.take().expect("a save is queued");
        assert_eq!((action, &saved_to), (FileAction::Save, &path));
        let result = ui.save_nvp(saved_to);
        ui.finish_save(action, result.is_ok());
        assert!(path.exists());
        assert!(ui.should_close, "closing went ahead after the save");
        assert!(!ui.is_dirty());

        // Save fails (no such folder): nothing closes, and the wish is forgotten.
        let mut ui = fresh();
        ui.current_path = Some(std::env::temp_dir().join("no-such-folder-for-nvp/x.nvp"));
        ui.add_layer(LayerKind::Pixel);
        ui.request(Request::Quit);
        ui.after_save = ui.confirm.take();
        ui.save();
        let (action, saved_to) = ui.pending_file.take().expect("queued");
        let result = ui.save_nvp(saved_to);
        assert!(result.is_err());
        ui.finish_save(action, result.is_ok());
        assert!(!ui.should_close && ui.after_save.is_none());

        // Another file action finishing does not trigger it.
        ui.after_save = Some(Request::Quit);
        ui.finish_save(FileAction::Export, true);
        assert!(!ui.should_close && ui.after_save.is_some());

        // A document without a file name asks where to save first.
        let mut ui = fresh();
        ui.add_layer(LayerKind::Pixel);
        ui.after_save = Some(Request::Quit);
        ui.save();
        assert!(matches!(ui.dialog, Some((FileAction::Save, _))));
        std::fs::remove_file(path).ok();
    }

    #[test]
    fn a_placed_picture_is_kept_whole_centred_and_fitted() {
        let mut ui = fresh();
        ui.doc = Document::new(400, 300, 72.0);
        // Bigger than the canvas: nothing is cut off, it is scaled down to fit.
        let big = nvp_io::Rgba8Image {
            width: 800,
            height: 400,
            data: [10, 200, 30, 255].repeat(800 * 400),
            source_profile: None,
        };
        ui.place_image("big".into(), big);
        let id = ui.selected.expect("selected");
        let img = ui.doc.pixels(id).expect("pixels");
        assert_eq!(
            (img.width(), img.height()),
            (800, 400),
            "the whole picture is kept"
        );
        assert_eq!(img.pixel(799, 399), [10, 200, 30, 255]);
        let b = ui.doc.canvas_bounds(id).expect("bounds");
        assert_eq!((b.x0, b.x1), (0.0, 400.0), "as wide as the canvas");
        assert_eq!((b.y0, b.y1), (50.0, 250.0), "centred, same proportions");
        let seen = nvp_raster::composite_document(&ui.doc);
        assert!(seen[150 * 400 + 5][3] > 0.99, "the left edge is visible");
        assert!(seen[150 * 400 + 394][3] > 0.99, "and so is the right edge");
        assert!(seen[10 * 400 + 200][3] < 0.01, "above the picture is empty");

        // Smaller than the canvas: centred at its own size.
        let small = nvp_io::Rgba8Image {
            width: 100,
            height: 60,
            data: [255, 0, 0, 255].repeat(100 * 60),
            source_profile: None,
        };
        ui.place_image("small".into(), small);
        let id = ui.selected.expect("selected");
        let b = ui.doc.canvas_bounds(id).expect("bounds");
        assert_eq!((b.x0, b.y0, b.x1, b.y1), (150.0, 120.0, 250.0, 180.0));

        ui.undo();
        ui.undo();
        ui.redo();
        assert!(
            ui.doc
                .layer(ui.doc.roots().last().copied().expect("layer"))
                .is_some()
        );
    }

    #[test]
    fn tools_see_a_moved_layer_where_it_is_now() {
        let mut ui = fresh();
        ui.doc = Document::new(200, 100, 72.0);
        ui.add_layer(LayerKind::Pixel);
        let id = ui.selected.expect("selected");
        ui.doc
            .pixels_mut(id)
            .expect("pixels")
            .fill_rect(10, 10, 20, 20, [255, 0, 0, 255]);
        ui.wand_contiguous = true;
        ui.wand_tolerance = 8;

        // Move the layer 100 pixels to the right (as the Move tool does).
        ui.doc.layer_mut(id).expect("layer").transform = nvp_core::Transform::translate(100.0, 0.0);
        // Where the red square is now, the wand finds it; where it used to be, it finds none.
        let now = ui.wand_at(id, 120, 20).expect("region");
        assert_eq!(now.bounds(), Some((110, 10, 130, 30)));
        let before = ui.wand_at(id, 20, 20).expect("region");
        assert!(
            before
                .bounds()
                .is_none_or(|b| b.0 >= 100 && b.1 == 0 || b.2 - b.0 > 50),
            "the old position is empty space now: {:?}",
            before.bounds()
        );

        // Filling a region (bucket fill, Delete, Fill selection) lands where the layer appears.
        ui.fill_region(Some(now), true, "Clear selection");
        let seen = nvp_raster::composite_document(&ui.doc);
        assert!(
            seen[20 * 200 + 120][3] < 0.01,
            "the square was erased where it is shown"
        );
        assert!(
            ui.doc.layer(id).expect("layer").transform.is_identity(),
            "put on the canvas grid first"
        );
    }

    #[test]
    fn delete_removes_the_selected_layer() {
        let mut ui = fresh();
        ui.add_layer(LayerKind::Pixel);
        let id = ui.selected.expect("selected");
        ui.delete_selected_layer();
        assert!(ui.doc.layer(id).is_none() && ui.selected.is_none());
        ui.undo();
        assert!(ui.doc.layer(id).is_some());
        ui.delete_selected_layer(); // nothing selected: harmless
    }

    fn with_fonts() -> Ui {
        let mut ui = fresh();
        ui.doc = Document::new(600, 400, 72.0);
        ui.history = History::new();
        let mut lib = nvp_text::FontLibrary::empty();
        lib.add_font_data(include_bytes!("../../nvp-text/tests/fonts/DejaVuSans.ttf").to_vec());
        ui.set_fonts(lib);
        ui
    }

    fn type_text(ui: &mut Ui, text: &str) {
        let s = ui.text_session.as_mut().expect("a text session");
        s.data.text = text.into();
        s.data.family = "DejaVu Sans".into();
        s.data.size = 48.0;
        ui.update_text(false);
    }

    #[test]
    fn new_text_becomes_one_layer_and_one_undo_step() {
        let mut ui = with_fonts();
        let steps = ui.history.labels().count();
        ui.begin_text(None, (100.0, 50.0));
        assert!(ui.text_session.is_some());
        type_text(&mut ui, "Hello");
        type_text(&mut ui, "Hello world"); // typing more only changes the live picture
        assert_eq!(
            ui.history.labels().count(),
            steps,
            "nothing recorded while typing"
        );
        ui.finish_text(true);

        assert_eq!(ui.history.labels().count(), steps + 1);
        let id = ui.selected.expect("selected");
        assert_eq!(ui.doc.text(id).expect("text").text, "Hello world");
        assert_eq!(ui.doc.layer(id).expect("layer").name, "Hello world");
        // The top-left of the letters is where the user clicked.
        let pad = nvp_text::padding(ui.doc.text(id).expect("text")) as f32;
        let t = ui.doc.layer(id).expect("layer").transform;
        assert_eq!((t.tx + pad, t.ty + pad), (100.0, 50.0));
        let seen = nvp_raster::composite_document(&ui.doc);
        assert!(
            seen.iter().any(|p| p[3] > 0.9),
            "the text is visible in the composite"
        );

        ui.undo();
        assert!(ui.doc.layer(id).is_none());
        ui.redo();
        assert_eq!(ui.doc.text(id).expect("back").text, "Hello world");
    }

    #[test]
    fn a_text_layer_is_named_after_its_words_while_they_change_until_renamed() {
        let mut ui = with_fonts();
        ui.begin_text(None, (100.0, 50.0));
        type_text(&mut ui, "Summer sale");
        let preview = ui.text_session.as_ref().expect("session").layer;
        assert_eq!(
            ui.doc.layer(preview).expect("preview").name,
            "Summer sale",
            "the name follows the typing at once"
        );
        ui.finish_text(true);
        let id = ui.selected.expect("selected");
        let layer = ui.doc.layer(id).expect("layer");
        assert_eq!(layer.name, "Summer sale");
        assert!(layer.name_from_text);

        // Editing it again: the name follows, and the change is one undo step.
        let steps = ui.history.labels().count();
        ui.begin_text(Some(id), (0.0, 0.0));
        type_text(&mut ui, "Summer sale: everything must go, today only");
        assert_eq!(
            ui.doc.layer(id).expect("layer").name,
            "Summer sale: everything must..."
        );
        ui.finish_text(true);
        assert_eq!(ui.history.labels().count(), steps + 1);
        assert_eq!(
            ui.doc.layer(id).expect("layer").name,
            "Summer sale: everything must..."
        );
        ui.undo();
        assert_eq!(ui.doc.layer(id).expect("layer").name, "Summer sale");
        ui.redo();
        assert_eq!(
            ui.doc.layer(id).expect("layer").name,
            "Summer sale: everything must..."
        );

        // Cancelled editing puts the name back too.
        ui.begin_text(Some(id), (0.0, 0.0));
        type_text(&mut ui, "Something else");
        ui.finish_text(false);
        assert_eq!(
            ui.doc.layer(id).expect("layer").name,
            "Summer sale: everything must..."
        );

        // Renamed by hand: the name stays when the words change; undoing the rename brings the
        // automatic name back.
        ui.exec(nvp_core::RenameLayer::new(id, "Banner"));
        assert!(!ui.doc.layer(id).expect("layer").name_from_text);
        ui.begin_text(Some(id), (0.0, 0.0));
        type_text(&mut ui, "Winter sale");
        ui.finish_text(true);
        assert_eq!(ui.doc.layer(id).expect("layer").name, "Banner");
        ui.undo();
        ui.undo();
        assert!(ui.doc.layer(id).expect("layer").name_from_text);

        // Saved and opened again, the setting stays.
        let path = std::env::temp_dir().join(format!("nvp-autoname-{}.nvp", std::process::id()));
        nvp_io::nvp::save(&path, &ui.doc).expect("save");
        let back = nvp_io::nvp::load(&path).expect("load");
        let _ = std::fs::remove_file(&path);
        assert!(back.layer(id).expect("layer").name_from_text);
    }

    #[test]
    fn a_fixed_frame_keeps_its_size_clips_and_survives_undo_and_save() {
        let mut ui = with_fonts();
        let mut frame = nvp_core::FrameData::fixed(200.0, 100.0);
        frame.v_align = nvp_core::VAlign::Bottom;
        ui.begin_text_in(None, (100.0, 50.0), frame);
        {
            let s = ui.text_session.as_mut().expect("session");
            s.data.family = "DejaVu Sans".into();
            s.data.size = 48.0;
        }
        type_text(&mut ui, "one\ntwo\nthree\nfour");
        assert!(ui.edit_layout().expect("layout").overflow());
        ui.finish_text(true);
        let id = ui.selected.expect("selected");
        let f = ui.doc.frame(id).expect("frame").clone();
        assert!(!f.auto_size && f.width == 200.0 && f.v_align == nvp_core::VAlign::Bottom);
        let pad = nvp_text::padding(ui.doc.text(id).expect("text"));
        assert_eq!(ui.doc.pixels(id).expect("pixels").width(), 200 + 2 * pad);
        // Editing again and finishing keeps the frame; undo restores the old one.
        ui.begin_text(Some(id), (0.0, 0.0));
        ui.text_session.as_mut().expect("session").frame.height = 300.0;
        ui.update_text(false);
        ui.finish_text(true);
        assert_eq!(ui.doc.frame(id).expect("frame").height, 300.0);
        ui.undo();
        assert_eq!(ui.doc.frame(id).expect("frame").height, 100.0);
        ui.redo();
        assert_eq!(ui.doc.frame(id).expect("frame").height, 300.0);
    }

    #[test]
    fn linked_frames_share_the_story_draw_the_rest_and_undo_as_one_step() {
        let mut ui = with_fonts();
        ui.begin_text_in(None, (100.0, 50.0), nvp_core::FrameData::fixed(240.0, 70.0));
        {
            let s = ui.text_session.as_mut().expect("session");
            s.data.family = "DejaVu Sans".into();
            s.data.size = 40.0;
        }
        type_text(&mut ui, "one two three four five six seven eight nine ten");
        assert!(ui.edit_layout().expect("layout").overflow());
        ui.finish_text(true);
        let a = ui.selected.expect("selected");
        let steps = ui.history.labels().count();
        ui.link_new_frame(a, (100.0, 400.0), (400.0, 300.0));
        assert_eq!(ui.history.labels().count(), steps + 1, "one undo step");
        let chain = ui.doc.chain_of(a);
        assert_eq!(chain.len(), 2);
        let b = chain[1];
        assert_eq!(
            ui.doc.text(b).expect("text").text,
            ui.doc.text(a).expect("text").text
        );
        let ink = |ui: &Ui, id| {
            ui.doc.pixels(id).expect("pixels").pixel(150, 40) != [0, 0, 0, 0]
                || (0..100)
                    .any(|y| (0..300).any(|x| ui.doc.pixels(id).expect("p").pixel(x, y)[3] > 0))
        };
        assert!(ink(&ui, b), "the second frame shows the rest of the text");

        // Opening the first frame of a chain stays in that frame (the caret at the end of the
        // text is in the last one).
        ui.begin_text(Some(a), (0.0, 0.0));
        assert_eq!(ui.text_session.as_ref().expect("session").layer, a);
        ui.finish_text(false);
        // Editing from the second frame changes the shared story and both pictures.
        ui.begin_text(Some(b), (0.0, 0.0));
        ui.text_edit(crate::textui::EditOp::Insert("X".into()));
        ui.finish_text(true);
        assert!(ui.doc.text(a).expect("text").text.contains('X'));
        assert_eq!(ui.history.labels().count(), steps + 2);

        // Cut the chain: the second frame is empty again.
        ui.unlink_next_frame(a);
        assert_eq!(ui.doc.chain_of(a), vec![a]);
        assert_eq!(ui.doc.text(b).expect("text").text, "");
        ui.undo();
        assert_eq!(ui.doc.chain_of(a).len(), 2);
        ui.undo();
        ui.undo();
        assert_eq!(ui.doc.chain_of(a), vec![a]);
        assert!(ui.doc.layer(b).is_none());
        ui.redo();
        assert_eq!(ui.doc.chain_of(a).len(), 2);
    }

    #[test]
    fn a_frame_still_being_typed_can_be_linked_on() {
        let mut ui = with_fonts();
        ui.begin_text_in(None, (100.0, 50.0), nvp_core::FrameData::fixed(240.0, 70.0));
        {
            let s = ui.text_session.as_mut().expect("session");
            s.data.family = "DejaVu Sans".into();
            s.data.size = 40.0;
        }
        type_text(&mut ui, "one two three four five six seven eight nine ten");
        let open = ui.text_session.as_ref().expect("session").layer;
        ui.link_new_frame(open, (100.0, 400.0), (400.0, 300.0));
        assert!(ui.text_session.is_none());
        let a = ui.selected.expect("selected");
        assert_eq!(
            ui.doc.chain_of(a).len(),
            2,
            "linked although the first was new"
        );
    }

    #[test]
    fn an_empty_fixed_frame_stays_so_it_can_be_linked() {
        let mut ui = with_fonts();
        ui.begin_text_in(None, (100.0, 50.0), nvp_core::FrameData::fixed(240.0, 70.0));
        ui.finish_text(true);
        let empty = ui.selected.expect("the empty frame is kept");
        assert!(ui.doc.frame(empty).is_some());
        // An empty auto-size text box is still dropped.
        ui.begin_text(None, (100.0, 400.0));
        ui.finish_text(true);
        let frames = ui
            .doc
            .walk()
            .iter()
            .filter(|&&i| ui.doc.frame(i).is_some())
            .count();
        assert_eq!(frames, 1);
    }

    #[test]
    fn text_wraps_around_a_layer_and_follows_it_when_it_moves() {
        let mut ui = with_fonts();
        ui.begin_text_in(
            None,
            (100.0, 100.0),
            nvp_core::FrameData::fixed(600.0, 300.0),
        );
        {
            let s = ui.text_session.as_mut().expect("session");
            s.data.family = "DejaVu Sans".into();
            s.data.size = 40.0;
        }
        type_text(
            &mut ui,
            "one two three four five six seven eight nine ten eleven twelve",
        );
        ui.finish_text(true);
        let frame = ui.selected.expect("frame");
        let pad = ui.doc.text(frame).expect("text").padding();
        // Ink of the frame's picture inside canvas rectangle (x0, y0, x1, y1).
        let ink = |ui: &Ui, r: (u32, u32, u32, u32)| {
            let img = ui.doc.pixels(frame).expect("pixels");
            let t = ui.doc.layer(frame).expect("layer").transform;
            (r.1..r.3).any(|y| {
                (r.0..r.2).any(|x| {
                    let (px, py) = (x as f32 - t.tx, y as f32 - t.ty);
                    px >= 0.0 && py >= 0.0 && img.pixel(px as u32, py as u32)[3] > 128
                })
            })
        };
        let _ = pad;
        assert!(
            ink(&ui, (400, 100, 700, 200)),
            "the corner is used at first"
        );

        ui.resync_wrapped_text(); // (the program does this every frame)
        // A picture over that corner, with wrap on: the text leaves the corner.
        let pic = ui
            .doc
            .add_layer(None, "Picture", LayerKind::Pixel)
            .expect("layer");
        ui.doc
            .pixels_mut(pic)
            .expect("pixels")
            .fill_rect(450, 110, 240, 90, [255, 0, 0, 255]);
        ui.exec(nvp_core::SetWrap::new(
            pic,
            Some(nvp_core::TextWrap { margin: 5.0 }),
        ));
        ui.resync_wrapped_text();
        assert!(
            !ink(&ui, (450, 110, 690, 200)),
            "text keeps out of the picture"
        );
        assert!(
            ink(&ui, (100, 110, 440, 200)),
            "and still fills the free part"
        );

        // Moving the picture away frees the corner again; undo puts it back.
        ui.exec(nvp_core::SetTransform::new(
            pic,
            nvp_core::Transform::translate(0.0, 600.0),
        ));
        ui.resync_wrapped_text();
        assert!(ink(&ui, (450, 110, 690, 200)));
        ui.undo();
        ui.resync_wrapped_text();
        assert!(!ink(&ui, (450, 110, 690, 200)));
        // Switching wrap off (and back by undo) works the same way.
        ui.exec(nvp_core::SetWrap::new(pic, None));
        ui.resync_wrapped_text();
        assert!(ink(&ui, (450, 110, 690, 200)));
        ui.undo();
        ui.resync_wrapped_text();
        assert!(!ink(&ui, (450, 110, 690, 200)));
    }

    #[test]
    fn a_picture_frame_takes_a_picture_and_every_change_is_one_undo_step() {
        let mut ui = with_fonts();
        let steps = ui.history.labels().count();
        ui.add_image_frame((100.0, 80.0), (300.0, 200.0));
        let id = ui
            .selected_image_frame()
            .expect("the new frame is selected");
        assert_eq!(ui.history.labels().count(), steps + 1);
        let t = ui.doc.layer(id).expect("layer").transform;
        assert_eq!((t.tx, t.ty), (100.0, 80.0));
        assert!(
            ui.doc.pixels(id).expect("pixels").pixel(150, 100)[3] > 0,
            "an empty frame can be seen"
        );

        // Placing a picture with the frame selected fills it instead of adding a layer.
        let layers = ui.doc.walk().len();
        let mut data = Vec::new();
        for _ in 0..(40 * 40) {
            data.extend_from_slice(&[10, 120, 240, 255]);
        }
        ui.place_image(
            "pic".into(),
            nvp_io::Rgba8Image {
                width: 40,
                height: 40,
                data,
                source_profile: None,
            },
        );
        assert_eq!(ui.doc.walk().len(), layers, "no new layer");
        let f = ui.doc.imageframe(id).expect("frame");
        assert!(f.picture.is_some());
        assert_eq!(
            ui.doc.pixels(id).expect("pixels").pixel(150, 100),
            [10, 120, 240, 255]
        );

        // A drag (many live steps) is one step; undo restores the old picture and size.
        let before = ui.history.labels().count();
        ui.begin_image_edit(id);
        for k in 1..=5 {
            let mut d = ui.doc.imageframe(id).expect("frame").clone();
            d.width = 300.0 - 20.0 * k as f32;
            ui.live_image_frame(id, d, None);
        }
        ui.commit_image_edit();
        assert_eq!(ui.history.labels().count(), before + 1);
        assert_eq!(ui.doc.imageframe(id).expect("frame").width, 200.0);
        assert_eq!(ui.doc.pixels(id).expect("pixels").width(), 200);
        ui.undo();
        assert_eq!(ui.doc.imageframe(id).expect("frame").width, 300.0);
        assert_eq!(ui.doc.pixels(id).expect("pixels").width(), 300);
        ui.redo();

        // Fit and shape change the pixels; rasterise keeps them and drops the frame.
        ui.set_image_frame(id, |d| d.fit = nvp_core::PictureFit::Fit);
        ui.set_image_frame(id, |d| d.shape = nvp_core::FrameShape::Ellipse);
        assert_eq!(
            ui.doc.pixels(id).expect("pixels").pixel(0, 0)[3],
            0,
            "corner cut away"
        );
        ui.ensure_not_text(id);
        assert!(ui.doc.imageframe(id).is_none());
        ui.undo();
        assert!(ui.doc.imageframe(id).is_some());
    }

    #[test]
    fn a_snapshot_can_be_restored_as_one_undo_step_and_the_selection_survives() {
        let mut ui = with_fonts();
        ui.has_document = true;
        let a = ui
            .doc
            .add_layer(None, "A", nvp_core::LayerKind::Pixel)
            .expect("layer");
        ui.doc
            .pixels_mut(a)
            .expect("pixels")
            .fill_rect(0, 0, 10, 10, [255, 0, 0, 255]);
        ui.take_snapshot("Start");
        assert_eq!(ui.doc.snapshots().len(), 1);
        let b = ui
            .doc
            .add_layer(None, "B", nvp_core::LayerKind::Pixel)
            .expect("layer");
        ui.selected = Some(b);
        let steps = ui.history.labels().count();
        ui.restore_snapshot(ui.doc.snapshots()[0].id);
        assert_eq!(ui.history.labels().count(), steps + 1);
        assert!(ui.doc.layer(b).is_none());
        assert_eq!(
            ui.selected,
            Some(a),
            "the selection moves to a layer that exists"
        );
        ui.undo();
        assert!(ui.doc.layer(b).is_some());
        assert_eq!(ui.doc.snapshots().len(), 1);
        // The title bar counts a new snapshot as a change to save.
        ui.mark_clean();
        ui.take_snapshot("");
        assert!(ui.is_dirty());
    }

    #[test]
    fn the_font_manager_finds_missing_fonts_and_swaps_them_in_one_step() {
        let mut ui = with_fonts();
        ui.has_document = true;
        ui.begin_text_in(None, (50.0, 50.0), nvp_core::FrameData::default());
        type_text(&mut ui, "Hello world");
        {
            let s = ui.text_session.as_mut().expect("session");
            s.data.family = "Gone Sans".into();
            s.data.size = 40.0;
        }
        ui.update_text(false);
        ui.finish_text(true);
        let id = ui.selected.expect("layer");
        assert_eq!(ui.fonts_used().get("Gone Sans"), Some(&1));
        assert_eq!(ui.fonts_missing(), vec!["Gone Sans".to_string()]);
        let steps = ui.history.labels().count();
        ui.replace_font("Gone Sans", "DejaVu Sans");
        assert_eq!(ui.history.labels().count(), steps + 1);
        assert_eq!(ui.doc.text(id).expect("text").family, "DejaVu Sans");
        assert!(ui.fonts_missing().is_empty());
        ui.undo();
        assert_eq!(ui.doc.text(id).expect("text").family, "Gone Sans");
    }

    #[test]
    fn a_chosen_folder_goes_to_the_setting_that_asked_and_a_snapshot_asks_for_its_picture() {
        let mut ui = with_fonts();
        ui.has_document = true;
        assert!(
            ui.folder_picked(PathBuf::from("/x")).is_err(),
            "nothing was waiting"
        );
        ui.folder_target = Some(FolderTarget::Open);
        assert!(ui.folder_picked(PathBuf::from("/data/in")).is_ok());
        assert_eq!(ui.settings.open_dir, Some(PathBuf::from("/data/in")));
        for _ in 0..2 {
            ui.folder_target = Some(FolderTarget::Fonts);
            ui.folder_picked(PathBuf::from("/fonts")).expect("ok");
        }
        assert_eq!(
            ui.settings.font_dirs,
            vec![PathBuf::from("/fonts")],
            "no duplicates"
        );
        ui.folder_target = Some(FolderTarget::Brushes);
        ui.folder_picked(PathBuf::from("/brushes")).expect("ok");
        assert_eq!(ui.settings.brush_dirs.len(), 1);
        ui.take_snapshot("A");
        let id = ui.doc.snapshots()[0].id;
        assert_eq!(ui.snapshot_thumb_request, Some(id));
    }

    #[test]
    fn layers_are_copied_between_layers_and_between_open_documents() {
        let mut ui = with_fonts();
        ui.has_document = true;
        let a = ui
            .doc
            .add_layer(None, "Arrow", nvp_core::LayerKind::Pixel)
            .expect("layer");
        ui.doc
            .pixels_mut(a)
            .expect("pixels")
            .fill_rect(0, 0, 30, 10, [255, 0, 0, 255]);
        ui.selected = Some(a);
        ui.copy_layers(false);
        assert!(ui.layer_clip.is_some());
        // Into the same document: a second layer next to the first, selected.
        ui.paste_layers();
        assert_eq!(ui.doc.roots().len(), 2, "arrow and the pasted arrow");
        let pasted = ui.selected.expect("the pasted layer is selected");
        assert_ne!(pasted, a);
        assert_eq!(
            ui.doc.pixels(pasted).expect("pixels").pixel(5, 5),
            [255, 0, 0, 255]
        );
        ui.undo();
        assert_eq!(ui.doc.roots().len(), 1);
        // Into another document (a new tab).
        ui.replace_document(Document::new(100, 100, 72.0), None);
        ui.has_document = true;
        assert_eq!(ui.doc.canvas_size(), (100, 100));
        ui.paste_layers();
        let top = *ui.doc.roots().last().expect("a layer");
        assert_eq!(ui.doc.layer(top).expect("layer").name, "Arrow");
        assert_eq!(
            ui.doc.pixels(top).expect("pixels").pixel(5, 5),
            [255, 0, 0, 255]
        );
        // Cut removes the layer and Paste brings it back.
        ui.selected = Some(top);
        ui.copy_layers(true);
        assert!(ui.doc.layer(top).is_none());
        ui.paste_layers();
        assert_eq!(
            ui.doc
                .layer(*ui.doc.roots().last().expect("layer"))
                .expect("layer")
                .name,
            "Arrow"
        );
    }

    #[test]
    fn the_most_used_fonts_come_first_and_only_ten_are_kept_on_top() {
        let mut ui = with_fonts();
        for (f, n) in [
            ("A", 3),
            ("B", 1),
            ("C", 4),
            ("D", 2),
            ("E", 2),
            ("F", 1),
            ("G", 5),
            ("H", 1),
            ("I", 1),
            ("J", 1),
            ("K", 1),
            ("L", 1),
        ] {
            for _ in 0..n {
                ui.count_font_use(f);
            }
        }
        assert_eq!(
            ui.recent_fonts,
            ["G", "C", "A", "E", "D", "L", "K", "J", "I", "H"],
            "ties: the last used first; the least used drop off"
        );
        ui.count_font_use("B");
        ui.count_font_use("B");
        assert_eq!(
            ui.recent_fonts[2], "B",
            "B ties A on 3 uses and was used last"
        );
        assert_eq!(ui.recent_fonts.len(), crate::textui::RECENT_FONTS);
        assert_eq!(crate::textui::RECENT_FONTS, 10);
    }

    #[test]
    fn preferences_limit_undo_steps_and_set_where_dialogs_start() {
        let mut ui = with_fonts();
        ui.settings.undo_steps = 10;
        ui.apply_preferences(&egui::Context::default());
        for i in 0..25 {
            ui.exec(nvp_core::SetGuides::new(
                "guide",
                vec![nvp_core::Guide::vertical(i as f32)],
            ));
        }
        assert_eq!(ui.history.labels().count(), 10, "only the newest ten");
        for _ in 0..20 {
            ui.undo();
        }
        assert_eq!(
            ui.doc.guides().len(),
            1,
            "undo stops where the history ends"
        );
        // Dialogs start in the preferred folders (an existing one), saving apart from opening.
        let (a, b) = (temp("pref-open"), temp("pref-save"));
        std::fs::create_dir_all(&a).expect("dir");
        std::fs::create_dir_all(&b).expect("dir");
        ui.last_dir = None;
        ui.current_path = None;
        ui.settings.open_dir = Some(a.clone());
        ui.settings.save_dir = Some(b.clone());
        assert_eq!(ui.start_dir(FileAction::Open), a);
        assert_eq!(ui.start_dir(FileAction::ExportPdf), b);
        ui.last_dir = Some(PathBuf::from("/tmp"));
        assert_eq!(ui.start_dir(FileAction::Open), PathBuf::from("/tmp"));
        std::fs::remove_dir_all(a).ok();
        std::fs::remove_dir_all(b).ok();
    }

    /// The folder of the last confirmed file dialog is kept in the settings file, so the next
    /// start opens the dialogs there (not in the Pictures folder).
    #[test]
    fn the_last_folder_of_a_file_dialog_survives_a_restart() {
        let dir = temp("last-dir");
        let pics = dir.join("pictures");
        std::fs::create_dir_all(&pics).expect("dir");
        let file = dir.join("settings.txt");
        let mut ui = Ui::new();
        ui.settings_file = Some(file.clone());
        ui.remember_last_dir(&pics.join("photo.png"));
        assert_eq!(ui.last_dir.as_deref(), Some(pics.as_path()));
        let again = crate::settings::Settings::load(Some(&file));
        assert_eq!(again.last_dir.as_deref(), Some(pics.as_path()));
        // Nobody picked a dialog, so the built-in one stays the standard after the restart.
        assert!(again.builtin_file_dialog && !again.file_dialog_chosen);
        // A new program with those settings starts its dialogs there.
        let mut next = Ui::new();
        next.settings = again;
        next.last_dir = next.settings.last_dir.clone().filter(|d| d.is_dir());
        assert_eq!(next.start_dir(FileAction::Open), pics);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn unsaved_work_is_copied_for_recovery_and_comes_back_after_a_crash() {
        let dir = temp("recovery");
        let mut ui = with_fonts();
        ui.has_document = true;
        ui.autosave.dir = Some(dir.clone());
        let id = ui
            .doc
            .add_layer(None, "Work", nvp_core::LayerKind::Pixel)
            .expect("layer");
        ui.doc
            .pixels_mut(id)
            .expect("pixels")
            .fill_rect(0, 0, 20, 20, [255, 0, 0, 255]);
        assert!(ui.is_dirty());
        ui.write_recovery_copies(&dir);
        let mine = |d: &std::path::Path| -> usize {
            std::fs::read_dir(d)
                .map(|e| {
                    e.filter_map(Result::ok)
                        .filter(|f| f.path().extension().is_some_and(|x| x == "nvp"))
                        .count()
                })
                .unwrap_or(0)
        };
        assert_eq!(mine(&dir), 1);
        // Saved: the copy goes away at the next pass.
        ui.mark_clean();
        ui.write_recovery_copies(&dir);
        assert_eq!(mine(&dir), 0);
        // Changed again: a copy again; closing the document removes it at once.
        ui.doc
            .pixels_mut(id)
            .expect("pixels")
            .fill_rect(0, 0, 5, 5, [0, 0, 255, 255]);
        ui.write_recovery_copies(&dir);
        assert_eq!(mine(&dir), 1);
        ui.close_tab();
        assert_eq!(mine(&dir), 0);
        // A copy left by a program that is gone is offered and opens as unsaved work.
        let mut crashed = Document::new(40, 30, 72.0);
        let l = crashed
            .add_layer(None, "Left over", nvp_core::LayerKind::Pixel)
            .expect("layer");
        crashed
            .pixels_mut(l)
            .expect("pixels")
            .fill_rect(0, 0, 10, 10, [0, 255, 0, 255]);
        let file = dir.join("4194303-1.nvp");
        nvp_io::nvp::save(&file, &crashed).expect("save");
        std::fs::write(dir.join("4194303-1.txt"), "/work/old.nvp\nold.nvp\n").expect("note");
        let items = crate::recovery::pending(&dir, std::process::id());
        assert_eq!(items.len(), 1);
        let tabs = ui.docs.len();
        ui.restore_recovery(&items);
        assert!(ui.is_dirty(), "recovered work counts as unsaved");
        assert_eq!(
            ui.current_path.as_deref(),
            Some(std::path::Path::new("/work/old.nvp"))
        );
        assert_eq!(ui.doc.canvas_size(), (40, 30));
        assert!(ui.docs.len() >= tabs);
        assert!(!file.exists(), "the copy is removed once it is open");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_table_of_contents_lists_the_headings_with_their_pages_and_updates() {
        let mut ui = with_fonts();
        ui.add_artboard(600, 400); // page 1 is the whole canvas, this is page 2
        let mut sheet = ui.doc.styles().clone();
        let h1 = sheet
            .add_para("Heading 1", Default::default(), Default::default(), None)
            .expect("style");
        let h2 = sheet
            .add_para("Heading 2", Default::default(), Default::default(), None)
            .expect("style");
        ui.exec(nvp_core::SetStyles::new(sheet));
        let make = |ui: &mut Ui, at: (f32, f32), lines: &[(&str, u32)]| {
            ui.begin_text_in(None, at, nvp_core::FrameData::default());
            let s = ui.text_session.as_mut().expect("session");
            s.data.family = "DejaVu Sans".into();
            s.data.size = 30.0;
            s.data.text = lines.iter().map(|l| l.0).collect::<Vec<_>>().join("\n");
            let mut at = 0;
            for (t, style) in lines {
                if *style != 0 {
                    s.data.set_para_style(at..at + t.len(), Some(*style));
                }
                at += t.len() + 1;
            }
            ui.update_text(false);
            ui.finish_text(true);
        };
        make(
            &mut ui,
            (50.0, 50.0),
            &[("Intro", h1), ("some body", 0), ("Details", h2)],
        );
        make(&mut ui, (700.0, 50.0), &[("Chapter two", h1)]);
        ui.insert_toc();
        let toc = ui.selected.expect("the new layer is selected");
        let text = ui.doc.text(toc).expect("text").clone();
        assert_eq!(text.text, "Intro\t1\nDetails\t1\nChapter two\t2");
        assert!(text.toc.is_some());
        assert_eq!(text.paras[1].left_indent, Some(24.0), "level 2 is indented");
        // A new heading: the table is out of date until it is updated, as one undo step.
        make(&mut ui, (50.0, 300.0), &[("Appendix", h1)]);
        assert!(!ui.doc.text(toc).expect("text").text.contains("Appendix"));
        let steps = ui.history.labels().count();
        ui.update_tocs(None, None);
        assert_eq!(ui.history.labels().count(), steps + 1);
        assert!(ui.doc.text(toc).expect("text").text.contains("Appendix\t1"));
        ui.undo();
        assert!(!ui.doc.text(toc).expect("text").text.contains("Appendix"));
        // Settings: no page numbers, only level 1 styles.
        let mut settings = ui.doc.text(toc).expect("text").toc.clone().expect("toc");
        settings.page_numbers = false;
        settings.styles.retain(|(id, _)| *id == h1);
        ui.update_tocs(Some(toc), Some(settings));
        assert_eq!(
            ui.doc.text(toc).expect("text").text,
            "Intro\nAppendix\nChapter two"
        );
    }

    #[test]
    fn page_numbers_follow_the_numbering_sections_in_text_and_in_the_contents() {
        let mut ui = with_fonts();
        ui.add_artboard(600, 400);
        ui.add_artboard(600, 400);
        ui.resync_wrapped_text();
        ui.begin_text_in(None, (50.0, 50.0), nvp_core::FrameData::default());
        type_text(&mut ui, "p{page}/{pages}");
        ui.finish_text(true);
        let id = ui.selected.expect("layer");
        let shown = |ui: &Ui| {
            ui.doc
                .rendered_text(id, ui.doc.text(id).expect("text"))
                .text
        };
        assert_eq!(shown(&ui), "p1/3");
        // The first page starts a roman run: it says i; the count of pages stays 3.
        let steps = ui.history.labels().count();
        ui.set_page_section(
            0,
            Some(nvp_core::PageSection {
                style: nvp_core::NumStyle::LowerRoman,
                start: 1,
            }),
        );
        assert_eq!(ui.history.labels().count(), steps + 1);
        assert_eq!(shown(&ui), "pi/3");
        ui.set_page_section(
            1,
            Some(nvp_core::PageSection {
                style: nvp_core::NumStyle::Arabic,
                start: 5,
            }),
        );
        assert_eq!(ui.doc.page_label(2), "6");
        ui.undo();
        assert_eq!(ui.doc.page_label(2), "iii");
        ui.set_facing_pages(true);
        assert!(ui.doc.is_left_page(1));
        ui.undo();
        assert!(!ui.doc.facing());
    }

    #[test]
    fn an_index_lists_the_pages_of_its_terms_and_grows_with_added_terms() {
        let mut ui = with_fonts();
        ui.add_artboard(600, 400); // page 2
        let plain = |ui: &mut Ui, at: (f32, f32), text: &str| {
            ui.begin_text_in(None, at, nvp_core::FrameData::default());
            type_text(ui, text);
            ui.finish_text(true);
        };
        plain(&mut ui, (50.0, 50.0), "The cat sat. Apple pie.");
        plain(&mut ui, (700.0, 50.0), "A CAT and a dog");
        ui.insert_index();
        let idx = ui.selected.expect("index layer");
        assert!(ui.index_dialog.is_some(), "the settings window opens");
        let mut settings = ui
            .doc
            .text(idx)
            .expect("text")
            .index
            .clone()
            .expect("index");
        settings.terms = vec!["dog".into(), "cat".into(), "apple".into(), "zebra".into()];
        ui.update_indexes(Some(idx), Some(settings));
        let t = ui.doc.text(idx).expect("text").clone();
        assert_eq!(t.text, "A\napple\t1\nC\ncat\t1, 2\nD\ndog\t2");
        assert!(t.paras.len() == 6 && t.spans.len() == 3, "bold letters");
        // The index itself is not searched, and a new term is added with one undo step.
        let steps = ui.history.labels().count();
        ui.add_index_term("pie");
        assert_eq!(ui.history.labels().count(), steps + 1);
        assert!(ui.doc.text(idx).expect("text").text.contains("pie\t1"));
        ui.add_index_term("PIE");
        assert!(ui.message.as_deref().is_some_and(|m| m.contains("already")));
    }

    #[test]
    fn footnotes_are_numbered_in_reading_order_and_collected_on_their_page() {
        let mut ui = with_fonts();
        ui.add_artboard(600, 400); // page 2
        ui.resync_wrapped_text();
        let plain = |ui: &mut Ui, at: (f32, f32), text: &str| -> nvp_core::LayerId {
            ui.begin_text_in(None, at, nvp_core::FrameData::default());
            type_text(ui, text);
            ui.finish_text(true);
            ui.selected.expect("layer")
        };
        // Written out of order on purpose: the later page first.
        let p2 = plain(&mut ui, (700.0, 50.0), "Two{fn:Note C.}");
        let p1 = plain(&mut ui, (50.0, 50.0), "One{fn:Note A.} and{fn:Note B.}");
        let area1 = plain(&mut ui, (50.0, 300.0), "x");
        let area2 = plain(&mut ui, (700.0, 300.0), "x");
        ui.selected = Some(area1);
        ui.toggle_footnote_area();
        ui.selected = Some(area2);
        ui.toggle_footnote_area();
        assert_eq!(
            ui.doc.text(area1).expect("text").text,
            "\u{b9} Note A.\n\u{b2} Note B."
        );
        assert_eq!(ui.doc.text(area2).expect("text").text, "\u{b3} Note C.");
        // The marks are numbers in the picture but stay marks in the text.
        assert!(ui.doc.text(p1).expect("text").text.contains("{fn:Note A.}"));
        assert_eq!(
            ui.doc
                .rendered_text(p1, ui.doc.text(p1).expect("text"))
                .text,
            "One\u{b9} and\u{b2}"
        );
        assert_eq!(
            ui.doc
                .rendered_text(p2, ui.doc.text(p2).expect("text"))
                .text,
            "Two\u{b3}"
        );
        // A note added on page 1 renumbers page 2; Update Footnotes follows.
        ui.begin_text_in(None, (50.0, 150.0), nvp_core::FrameData::default());
        type_text(&mut ui, "More{fn:Note D.}");
        ui.finish_text(true);
        let steps = ui.history.labels().count();
        ui.update_footnotes();
        assert_eq!(ui.history.labels().count(), steps + 1);
        assert_eq!(
            ui.doc.text(area1).expect("text").text,
            "\u{b9} Note A.\n\u{b2} Note B.\n\u{b3} Note D."
        );
        assert_eq!(ui.doc.text(area2).expect("text").text, "\u{2074} Note C.");
        // Off again: plain text.
        ui.selected = Some(area2);
        ui.toggle_footnote_area();
        assert!(!ui.doc.text(area2).expect("text").footnote_area);
    }

    #[test]
    fn fields_show_their_values_in_the_picture_but_stay_fields_in_the_text() {
        let mut ui = with_fonts();
        ui.add_artboard(600, 400);
        // The first look at a document takes its pictures as they are (the program does this on
        // the first frame).
        ui.resync_wrapped_text();
        ui.set_info(nvp_core::DocInfo {
            title: "Book".into(),
            author: "Ann".into(),
            ..Default::default()
        });
        let plain = |ui: &mut Ui, text: &str| -> nvp_core::LayerId {
            ui.begin_text_in(None, (700.0, 50.0), nvp_core::FrameData::default());
            type_text(ui, text);
            ui.finish_text(true);
            ui.selected.expect("layer")
        };
        let with_title = plain(&mut ui, "{title}");
        let literal = plain(&mut ui, "Book");
        assert_eq!(ui.doc.text(with_title).expect("text").text, "{title}");
        ui.resync_wrapped_text();
        let width = |ui: &Ui, id| ui.doc.pixels(id).expect("pixels").width();
        assert_eq!(width(&ui, with_title), width(&ui, literal));
        // Changing the title redraws the picture, and undo takes it back.
        ui.set_info(nvp_core::DocInfo {
            title: "A much longer title".into(),
            author: "Ann".into(),
            ..Default::default()
        });
        ui.resync_wrapped_text();
        assert!(width(&ui, with_title) > width(&ui, literal) * 2);
        ui.undo();
        ui.resync_wrapped_text();
        assert_eq!(width(&ui, with_title), width(&ui, literal));
        // A reference finds the page of a heading by its text, here page 2.
        let page_ref = plain(&mut ui, "{page:Book}");
        ui.resync_wrapped_text();
        assert_eq!(
            ui.doc
                .rendered_text(page_ref, ui.doc.text(page_ref).expect("text"))
                .text,
            "2"
        );
    }

    #[test]
    fn a_page_master_shows_each_pages_own_number_and_follows_changes() {
        let mut ui = with_fonts();
        ui.add_artboard(600, 400); // page 1 is the whole canvas, this is page 2
        ui.begin_text_in(None, (100.0, 100.0), nvp_core::FrameData::default());
        {
            let s = ui.text_session.as_mut().expect("session");
            s.data.family = "DejaVu Sans".into();
            s.data.size = 40.0;
        }
        type_text(&mut ui, "Page {page} of {pages}");
        ui.finish_text(true);
        let header = ui.selected.expect("header");
        ui.make_master_from_selection();
        assert_eq!(ui.page_masters().len(), 1);
        let (master, _) = ui.doc.artboards()[0].master.expect("page 1 has the master");
        // The copy on page 1 shows 1 of 2; the master itself keeps the fields.
        let texts = |ui: &Ui, page: usize| -> Vec<String> {
            let (_, group) = ui.doc.artboards()[page].master.expect("master");
            let mut out = Vec::new();
            let mut stack = vec![group];
            while let Some(id) = stack.pop() {
                if let Some(t) = ui.doc.text(id) {
                    out.push(t.text.clone());
                }
                if let Some(l) = ui.doc.layer(id) {
                    stack.extend(l.children.iter().copied());
                }
            }
            out
        };
        assert_eq!(texts(&ui, 0), vec!["Page 1 of 2".to_string()]);
        let master_group = ui.doc.symbol_master(master).expect("master group");
        assert!(
            ui.doc
                .layer(master_group)
                .expect("group")
                .children
                .iter()
                .any(|&c| ui
                    .doc
                    .text(c)
                    .is_some_and(|t| t.text == "Page {page} of {pages}"))
        );

        // Page 2 takes the master: its copy is moved to the page and shows 2 of 2.
        let steps = ui.history.labels().count();
        ui.assign_master(1, Some(master));
        assert_eq!(ui.history.labels().count(), steps + 1, "one undo step");
        assert_eq!(texts(&ui, 1), vec!["Page 2 of 2".to_string()]);
        // A third page: the counts change everywhere, in one step.
        ui.add_artboard(300, 300);
        ui.assign_master(2, Some(master));
        assert_eq!(texts(&ui, 0), vec!["Page 1 of 3".to_string()]);
        assert_eq!(texts(&ui, 2), vec!["Page 3 of 3".to_string()]);
        // Reordering renumbers; undo puts it back.
        ui.move_page(1, 1);
        assert_eq!(ui.doc.artboards()[1].width, 300);
        assert_eq!(texts(&ui, 1), vec!["Page 2 of 3".to_string()]);
        ui.undo();
        assert_eq!(ui.doc.artboards()[1].width, 600);
        // Take the master off a page: its copies go; undo brings them back.
        ui.assign_master(2, None);
        assert!(ui.doc.artboards()[2].master.is_none());
        ui.undo();
        assert_eq!(texts(&ui, 2), vec!["Page 3 of 3".to_string()]);
        let _ = header;
        // Deleting the master removes it from all pages.
        ui.delete_master(master);
        assert!(ui.doc.artboards().iter().all(|a| a.master.is_none()));
        assert!(ui.page_masters().is_empty());
        ui.undo();
        assert_eq!(ui.page_masters().len(), 1);
        assert_eq!(texts(&ui, 1), vec!["Page 2 of 3".to_string()]);

        // Saving and opening again keeps the masters, their pages and the numbers.
        let path = std::env::temp_dir().join(format!("nvp-master-{}.nvp", std::process::id()));
        nvp_io::nvp::save(&path, &ui.doc).expect("save");
        let back = nvp_io::nvp::load(&path).expect("load");
        std::fs::remove_file(&path).ok();
        assert_eq!(
            back.symbols()
                .iter()
                .filter(|s| s.page_origin.is_some())
                .count(),
            1
        );
        assert_eq!(back.artboards()[1].master, ui.doc.artboards()[1].master);
        let (_, group) = back.artboards()[1].master.expect("master");
        assert_eq!(back.instance_symbol(group), Some(master));
    }

    #[test]
    fn exporting_a_pdf_asks_for_options_and_writes_every_page() {
        let mut ui = with_fonts();
        ui.add_artboard(600, 400);
        ui.begin_text_in(None, (100.0, 100.0), nvp_core::FrameData::default());
        {
            let s = ui.text_session.as_mut().expect("session");
            s.data.family = "DejaVu Sans".into();
            s.data.size = 40.0;
        }
        type_text(&mut ui, "Page {page}");
        ui.finish_text(true);
        let path = std::env::temp_dir().join(format!("nvp-ui-pdf-{}.pdf", std::process::id()));
        // Choosing the file opens the options window (the title is the file's name); nothing is
        // written yet.
        ui.file_chosen(FileAction::ExportPdf, path.clone());
        assert_eq!(ui.pdf_dialog.as_ref(), Some(&path));
        assert!(ui.pdf_options.title.starts_with("nvp-ui-pdf-"));
        assert!(ui.pending_file.is_none() && !path.exists());
        ui.pdf_options.crop_marks = true;
        let msg = ui.export_pdf(&path).expect("export");
        assert!(msg.starts_with("Exported 2 pages"), "{msg}");
        let bytes = std::fs::read(&path).expect("file");
        std::fs::remove_file(&path).ok();
        assert!(bytes.starts_with(b"%PDF-"));
        assert_eq!(
            String::from_utf8_lossy(&bytes).matches("/TrimBox").count(),
            2
        );
    }

    #[test]
    fn tab_moves_a_list_item_one_level_in_and_shift_tab_out() {
        use crate::textui::EditOp::*;
        let mut ui = with_fonts();
        start_typing(&mut ui);
        ui.text_edit(Insert("one\ntwo".into()));
        {
            let s = ui.text_session.as_mut().expect("session");
            let item = nvp_core::ParaFormat {
                list: Some(nvp_core::ListFormat {
                    kind: nvp_core::ListKind::Decimal,
                    level: 0,
                }),
                ..Default::default()
            };
            s.data.paras = vec![item, item];
        }
        ui.update_text(false);
        // The caret is in the second item.
        ui.text_edit(Insert("\t".into()));
        let paras = ui
            .text_session
            .as_ref()
            .expect("session")
            .data
            .paras
            .clone();
        assert_eq!(paras[0].list.expect("list").level, 0);
        assert_eq!(paras[1].list.expect("list").level, 1);
        assert_eq!(
            ui.text_session.as_ref().expect("s").data.text,
            "one\ntwo",
            "no tab typed"
        );
        ui.text_edit(ListLevel(-1));
        assert_eq!(
            ui.text_session.as_ref().expect("s").data.paras[1]
                .list
                .expect("list")
                .level,
            0
        );
        // Undo steps back through the level changes.
        ui.text_edit(Undo);
        assert_eq!(
            ui.text_session.as_ref().expect("s").data.paras[1]
                .list
                .expect("list")
                .level,
            1
        );
        // A plain paragraph still gets a tab.
        ui.text_session.as_mut().expect("s").data.paras.clear();
        ui.update_text(false);
        ui.text_edit(Insert("\t".into()));
        assert!(typed(&mut ui).ends_with('\t'));
    }

    #[test]
    fn tables_are_made_edited_merged_pasted_and_undone() {
        let mut ui = with_fonts();
        ui.new_table = (3, 2);
        let steps = ui.history.labels().count();
        ui.add_table((100.0, 100.0), (400.0, 150.0));
        let id = ui.selected_table().expect("the new table is selected");
        assert_eq!(ui.history.labels().count(), steps + 1);
        let t = ui.doc.table(id).expect("table");
        assert_eq!((t.rows(), t.cols()), (3, 2));
        assert_eq!(t.col_widths, vec![200.0, 200.0]);
        let t0 = ui.doc.layer(id).expect("layer").transform;
        assert_eq!(
            (t0.tx, t0.ty),
            (100.0 - nvp_text::TABLE_PAD, 100.0 - nvp_text::TABLE_PAD)
        );

        // Typing in a cell (the cell window's way): live changes, one undo step.
        ui.open_cell_editor(id, 0, 1);
        let mut d = ui.doc.table(id).expect("t").clone();
        d.cell_mut(0, 1).expect("c").text.text = "Hello".into();
        ui.begin_table_edit(id);
        ui.live_table(id, d);
        let mut d = ui.doc.table(id).expect("t").clone();
        d.cell_mut(0, 1).expect("c").text.text = "Hello world".into();
        ui.live_table(id, d);
        ui.commit_table_edit();
        assert_eq!(ui.history.labels().count(), steps + 2);
        assert_eq!(
            ui.doc
                .table(id)
                .expect("t")
                .cell(0, 1)
                .expect("c")
                .text
                .text,
            "Hello world"
        );
        let ink = |ui: &Ui| {
            ui.doc
                .pixels(id)
                .expect("p")
                .content_bounds()
                .map(|b| (b.2 - b.0, b.3 - b.1))
        };
        assert!(ink(&ui).is_some());

        // Merging and fills through the selection.
        ui.table_sel = Some(crate::tableui::TableSel {
            layer: id,
            anchor: (1, 0),
            focus: (2, 1),
        });
        ui.set_table(id, |t| t.merge(1, 0, 2, 1));
        assert_eq!(
            ui.doc.table(id).expect("t").cell(1, 0).expect("c").row_span,
            2
        );
        ui.edit_selected_cells(|c| c.fill = Some([255, 0, 0, 255]));
        assert_eq!(
            ui.doc.table(id).expect("t").fill_of(2, 1),
            Some([255, 0, 0, 255])
        );
        ui.undo();
        ui.undo();
        assert_eq!(
            ui.doc.table(id).expect("t").cell(1, 0).expect("c").row_span,
            1
        );

        // Pasting text with a table selected fills cells from the selected one.
        ui.table_sel = Some(crate::tableui::TableSel {
            layer: id,
            anchor: (1, 0),
            focus: (1, 0),
        });
        assert!(ui.paste_table_text("a\tb\nc\td"));
        let t = ui.doc.table(id).expect("t");
        assert_eq!(t.cell(1, 1).expect("c").text.text, "b");
        assert_eq!(t.cell(2, 0).expect("c").text.text, "c");
        // With no table selected the text becomes a new table with a header row.
        ui.table_sel = None;
        let layers = ui.doc.walk().len();
        assert!(ui.paste_table_text("x,y,z\n1,2,3\n4,5,6"));
        assert_eq!(ui.doc.walk().len(), layers + 1);
        let new = ui.selected_table().expect("selected");
        let t = ui.doc.table(new).expect("t");
        assert_eq!((t.rows(), t.cols(), t.header_rows), (3, 3, 1));
        assert!(!ui.paste_table_text(""), "nothing to paste");

        // Painting rasterises the table.
        ui.ensure_not_text(new);
        assert!(ui.doc.table(new).is_none());
        ui.undo();
        assert!(ui.doc.table(new).is_some());
    }

    fn typed(ui: &mut Ui) -> String {
        ui.text_session.as_ref().expect("session").data.text.clone()
    }

    fn start_typing(ui: &mut Ui) {
        ui.begin_text(None, (100.0, 50.0));
        let s = ui.text_session.as_mut().expect("session");
        s.data.family = "DejaVu Sans".into();
        s.data.size = 48.0;
        ui.update_text(false);
    }

    #[test]
    fn typing_on_the_canvas_inserts_deletes_moves_and_undoes() {
        use crate::textui::EditOp::*;
        use nvp_text::Motion;
        let mut ui = with_fonts();
        start_typing(&mut ui);
        for c in ["H", "e", "l", "l", "o"] {
            ui.text_edit(Insert(c.into()));
        }
        assert_eq!(typed(&mut ui), "Hello");
        // The picture follows every key.
        let id = ui.text_session.as_ref().expect("session").layer;
        assert_eq!(ui.doc.text(id).expect("text").text, "Hello");

        // Left twice, type in the middle, Delete takes the next letter, Backspace the previous.
        ui.text_edit(Move(Motion::Left, false));
        ui.text_edit(Move(Motion::Left, false));
        ui.text_edit(Insert("XY".into()));
        assert_eq!(typed(&mut ui), "HelXYlo");
        ui.text_edit(Delete);
        assert_eq!(typed(&mut ui), "HelXYo");
        ui.text_edit(Backspace);
        assert_eq!(typed(&mut ui), "HelXo");

        // Enter makes a second line; the caret goes down it with Up/Down and Home/End.
        ui.text_edit(Move(Motion::TextEnd, false));
        ui.text_edit(Insert("\n".into()));
        ui.text_edit(Insert("two".into()));
        assert_eq!(typed(&mut ui), "HelXo\ntwo");
        ui.text_edit(Move(Motion::Up, false));
        ui.text_edit(Move(Motion::LineEnd, false));
        ui.text_edit(Insert("!".into()));
        assert_eq!(typed(&mut ui), "HelXo!\ntwo");

        // Select all, copy, replace by typing, undo brings it back, redo again.
        ui.text_edit(SelectAll);
        assert_eq!(ui.text_edit(Copy).as_deref(), Some("HelXo!\ntwo"));
        ui.text_edit(Insert("z".into()));
        assert_eq!(typed(&mut ui), "z");
        ui.text_edit(Undo);
        assert_eq!(typed(&mut ui), "HelXo!\ntwo");
        ui.text_edit(Redo);
        assert_eq!(typed(&mut ui), "z");

        // Cut and paste; control characters and tabs are cleaned.
        ui.text_edit(SelectAll);
        assert_eq!(ui.text_edit(Cut).as_deref(), Some("z"));
        assert_eq!(typed(&mut ui), "");
        ui.text_edit(Paste("a\tb\r\nc\u{7}".into()));
        assert_eq!(typed(&mut ui), "a\tb\nc");

        // Done records one undo step with the whole text.
        let steps = ui.history.labels().count();
        ui.text_edit(Done);
        assert!(ui.text_session.is_none());
        assert_eq!(ui.history.labels().count(), steps + 1);
        let id = ui.selected.expect("selected");
        assert_eq!(ui.doc.text(id).expect("text").text, "a\tb\nc");
    }

    #[test]
    fn selected_text_gets_its_own_style_that_follows_edits_undo_and_the_file() {
        use crate::textui::EditOp::*;
        use nvp_text::Motion;
        let mut ui = with_fonts();
        start_typing(&mut ui);
        ui.text_edit(Insert("alpha beta gamma".into()));
        // Nothing selected: bold is refused with a hint.
        ui.text_edit(ToggleBold);
        assert!(
            ui.text_session
                .as_ref()
                .expect("session")
                .data
                .spans
                .is_empty()
        );
        assert!(ui.message.is_some());

        // Select "beta" (Home, word right, word right extending) and make it bold + red.
        ui.text_edit(Move(Motion::TextStart, false));
        ui.text_edit(Move(Motion::WordRight, false));
        ui.text_edit(Move(Motion::Right, false));
        ui.text_edit(Move(Motion::WordRight, true));
        let range = {
            let lay = ui.edit_layout().expect("layout");
            lay.range(ui.text_session.as_ref().expect("session").sel)
        };
        assert_eq!(&typed(&mut ui)[range.clone()], "beta");
        ui.text_edit(ToggleBold);
        {
            let s = &mut ui.text_session.as_mut().expect("session").data;
            s.apply_style(
                6..10,
                &nvp_core::SpanStyle {
                    color: Some([255, 0, 0, 255]),
                    ..Default::default()
                },
            );
        }
        let spans = ui
            .text_session
            .as_ref()
            .expect("session")
            .data
            .spans
            .clone();
        assert_eq!(spans.len(), 1);
        assert_eq!((spans[0].start, spans[0].end), (6, 10));
        assert_eq!(spans[0].style.bold, Some(true));

        // Typing inside the word keeps the style; typing after it does not.
        ui.text_edit(Move(Motion::Left, false)); // collapses to the start of the selection
        ui.text_edit(Move(Motion::Right, false));
        ui.text_edit(Insert("X".into()));
        assert_eq!(typed(&mut ui), "alpha bXeta gamma");
        let spans = &ui.text_session.as_ref().expect("session").data.spans;
        assert_eq!((spans[0].start, spans[0].end), (6, 11));
        ui.text_edit(Move(Motion::TextEnd, false));
        ui.text_edit(Insert("!".into()));
        assert_eq!(
            ui.text_session.as_ref().expect("session").data.spans.len(),
            1
        );

        // Undo takes the "!" away and the "X" with its style change; redo brings them back.
        ui.text_edit(Undo);
        assert_eq!(typed(&mut ui), "alpha bXeta gamma");
        ui.text_edit(Undo);
        assert_eq!(typed(&mut ui), "alpha beta gamma");
        assert_eq!(
            ui.text_session.as_ref().expect("session").data.spans[0].end,
            10
        );
        ui.text_edit(Redo);
        ui.text_edit(Redo);
        assert_eq!(typed(&mut ui), "alpha bXeta gamma!");

        // Finished, saved and opened again: the spans are still there and the pixels show red.
        ui.text_edit(Done);
        let id = ui.selected.expect("selected");
        assert_eq!(ui.doc.text(id).expect("text").spans.len(), 1);
        let seen = nvp_raster::composite_document(&ui.doc);
        assert!(
            seen.iter().any(|p| p[3] > 0.9 && p[0] > 0.5 && p[1] < 0.1),
            "red letters in the picture"
        );
        let path = temp("styled-text.nvp");
        ui.save_nvp(path.clone()).expect("save");
        let loaded = nvp_io::nvp::load(&path).expect("load");
        let back = loaded
            .walk()
            .into_iter()
            .find_map(|i| loaded.text(i))
            .expect("text layer");
        assert_eq!(back.spans, ui.doc.text(id).expect("text").spans);
        std::fs::remove_file(path).ok();
    }

    #[test]
    fn paragraphs_keep_their_settings_through_typing_deleting_undo_and_the_file() {
        use crate::textui::EditOp::*;
        use nvp_text::Motion;
        let mut ui = with_fonts();
        start_typing(&mut ui);
        ui.text_edit(Insert("first".into()));
        ui.text_edit(Insert("\n".into()));
        ui.text_edit(Insert("second".into()));
        assert_eq!(
            ui.text_session
                .as_ref()
                .expect("session")
                .data
                .paragraph_count(),
            2
        );
        // Indent the second paragraph (the caret is in it).
        {
            let d = &mut ui.text_session.as_mut().expect("session").data;
            let at = d.text.len();
            d.apply_para(
                at..at,
                &nvp_core::ParaFormat {
                    left_indent: Some(30.0),
                    space_before: Some(12.0),
                    ..Default::default()
                },
            );
            assert_eq!(d.paras.len(), 2);
        }
        // Enter inside "second" splits it; both halves keep the indent.
        ui.text_edit(Move(Motion::Left, false));
        ui.text_edit(Move(Motion::Left, false));
        ui.text_edit(Insert("\n".into()));
        let d = &ui.text_session.as_ref().expect("session").data;
        assert_eq!(d.text, "first\nseco\nnd");
        assert_eq!(
            (0..3)
                .map(|i| d.para_format(i).left_indent)
                .collect::<Vec<_>>(),
            [None, Some(30.0), Some(30.0)]
        );
        // Backspace at the start of the third paragraph joins it to the second again.
        ui.text_edit(Backspace);
        assert_eq!(typed(&mut ui), "firstsecond".replace("first", "first\n"));
        assert_eq!(
            ui.text_session.as_ref().expect("session").data.paras.len(),
            2
        );
        // Undo and redo bring the split back with its settings.
        ui.text_edit(Undo);
        let d = &ui.text_session.as_ref().expect("session").data;
        assert_eq!((d.text.as_str(), d.paras.len()), ("first\nseco\nnd", 3));
        ui.text_edit(Redo);
        assert_eq!(
            ui.text_session.as_ref().expect("session").data.paras.len(),
            2
        );

        // The caret moves between paragraphs with Up and Down.
        ui.text_edit(Move(Motion::TextEnd, false));
        ui.text_edit(Move(Motion::Up, false));
        let at = {
            let lay = ui.edit_layout().expect("layout");
            lay.focus_index(ui.text_session.as_ref().expect("session").sel)
        };
        assert!(at <= 5, "back in the first paragraph: {at}");

        // Finished and saved: the paragraph settings come back from the file.
        ui.text_edit(Done);
        let id = ui.selected.expect("selected");
        assert_eq!(ui.doc.text(id).expect("text").paras.len(), 2);
        let path = temp("para-text.nvp");
        ui.save_nvp(path.clone()).expect("save");
        let loaded = nvp_io::nvp::load(&path).expect("load");
        let back = loaded
            .walk()
            .into_iter()
            .find_map(|i| loaded.text(i))
            .expect("text layer");
        assert_eq!(back.paras, ui.doc.text(id).expect("text").paras);
        std::fs::remove_file(path).ok();
    }

    fn pixels_of(ui: &Ui, id: LayerId) -> Vec<[u8; 4]> {
        let img = ui.doc.pixels(id).expect("pixels");
        let mut out = Vec::new();
        for y in 0..img.height() {
            for x in 0..img.width() {
                out.push(img.pixel(x, y));
            }
        }
        out
    }

    fn reddish(px: &[[u8; 4]]) -> usize {
        px.iter()
            .filter(|p| p[3] > 200 && p[0] > 200 && p[1] < 60)
            .count()
    }

    fn greenish(px: &[[u8; 4]]) -> usize {
        px.iter()
            .filter(|p| p[3] > 200 && p[1] > 200 && p[0] < 60)
            .count()
    }

    #[test]
    fn changing_a_style_draws_every_text_that_follows_it_again_in_one_undo_step() {
        use crate::stylesui::StyleKind;
        use crate::textui::EditOp::*;
        use nvp_text::Motion;
        let mut ui = with_fonts();
        // Two text layers; only the first has a word in a character style.
        start_typing(&mut ui);
        ui.text_edit(Insert("plain strong plain".into()));
        let mut sheet = nvp_core::StyleSheet::default();
        let strong = sheet
            .add_char(
                "Strong",
                nvp_core::SpanStyle {
                    bold: Some(true),
                    color: Some([255, 0, 0, 255]),
                    ..Default::default()
                },
                None,
            )
            .expect("room");
        ui.commit_styles(sheet);
        // Select "strong" and give it the style, as the panel's Apply does.
        ui.text_edit(Move(Motion::TextStart, false));
        ui.text_edit(Move(Motion::WordRight, false));
        ui.text_edit(Move(Motion::Right, false));
        ui.text_edit(Move(Motion::WordRight, true));
        ui.apply_style(strong);
        let first = ui.text_session.as_ref().expect("session").layer;
        ui.text_edit(Done);
        let first = ui.selected.unwrap_or(first);
        assert!(ui.doc.text(first).expect("text").uses_styles());
        let red = pixels_of(&ui, first);
        assert!(reddish(&red) > 50, "the styled word is red");

        ui.begin_text(None, (100.0, 200.0));
        {
            let s = ui.text_session.as_mut().expect("session");
            s.data.family = "DejaVu Sans".into();
            s.data.size = 48.0;
        }
        ui.update_text(false);
        ui.text_edit(Insert("untouched".into()));
        ui.text_edit(Done);
        let second = ui.selected.expect("second");
        assert_ne!(first, second);
        let second_before = pixels_of(&ui, second);
        let steps = ui.history.labels().count();

        // Redefine the style as green: the first layer is drawn again, the second not, and it
        // is one undo step.
        let mut sheet = ui.doc.styles().clone();
        sheet.chars[0].look.color = Some([0, 255, 0, 255]);
        ui.commit_styles(sheet);
        assert_eq!(ui.history.labels().count(), steps + 1);
        let green = pixels_of(&ui, first);
        assert!(greenish(&green) > 50 && reddish(&green) == 0, "now green");
        assert_eq!(
            pixels_of(&ui, second),
            second_before,
            "the other layer is untouched"
        );
        ui.undo();
        assert!(
            reddish(&pixels_of(&ui, first)) > 50,
            "undo brings the red back"
        );
        assert_eq!(ui.doc.styles().chars[0].look.color, Some([255, 0, 0, 255]));
        ui.redo();
        assert!(greenish(&pixels_of(&ui, first)) > 50);

        // A paragraph style from the selected text layer's look, applied to the other layer.
        ui.selected = Some(second);
        {
            let mut d = ui.doc.text(second).expect("text").clone();
            d.apply_para(
                0..0,
                &nvp_core::ParaFormat {
                    left_indent: Some(40.0),
                    ..Default::default()
                },
            );
            ui.doc.replace_text(second, Some(d)).expect("replace");
        }
        let para = ui
            .new_style_from_selection(StyleKind::Para, "Indented")
            .expect("a style");
        assert_eq!(
            ui.doc
                .styles()
                .para_style(para)
                .expect("style")
                .format
                .left_indent,
            Some(40.0)
        );
        ui.selected = Some(first);
        ui.apply_style(para);
        let d = ui.doc.text(first).expect("text");
        assert_eq!(d.para_format(0).style, Some(para));
        assert_eq!(
            d.resolved(ui.doc.styles()).para_format(0).left_indent,
            Some(40.0)
        );

        // Deleting a style frees the text from it; nothing is left pointing at the id.
        ui.delete_style(strong);
        assert!(ui.doc.styles().char_style(strong).is_none());
        let d = ui.doc.text(first).expect("text");
        assert!(d.spans.iter().all(|s| s.style.style.is_none()));
        assert_eq!(
            reddish(&pixels_of(&ui, first)) + greenish(&pixels_of(&ui, first)),
            0
        );
        ui.undo();
        assert!(ui.doc.styles().char_style(strong).is_some());
        assert!(
            greenish(&pixels_of(&ui, first)) > 50,
            "undo brings style and look back"
        );
    }

    #[test]
    fn tabs_underline_and_the_new_paragraph_settings_work_through_the_editor() {
        use crate::textui::EditOp::*;
        use nvp_text::Motion;
        let mut ui = with_fonts();
        start_typing(&mut ui);
        ui.text_edit(Insert("name".into()));
        ui.text_edit(Insert("\t".into()));
        ui.text_edit(Insert("value".into()));
        assert_eq!(typed(&mut ui), "name\tvalue");
        // Ctrl+U on a selection underlines just that part.
        ui.text_edit(Move(Motion::TextStart, false));
        ui.text_edit(Move(Motion::Right, true));
        ui.text_edit(Move(Motion::Right, true));
        ui.text_edit(ToggleUnderline);
        let d = &ui.text_session.as_ref().expect("session").data;
        assert_eq!(d.spans.len(), 1);
        assert_eq!(
            (d.spans[0].start, d.spans[0].end, d.spans[0].style.underline),
            (0, 2, Some(true))
        );
        // The tab is one character: Backspace removes it, Undo brings it back.
        ui.text_edit(Move(Motion::TextEnd, false));
        for _ in 0..5 {
            ui.text_edit(Move(Motion::Left, false));
        }
        ui.text_edit(Backspace);
        assert_eq!(typed(&mut ui), "namevalue");
        ui.text_edit(Undo);
        assert_eq!(typed(&mut ui), "name\tvalue");
        // Paragraph settings with tabs and a drop cap go through `apply_para` and the file.
        {
            let d = &mut ui.text_session.as_mut().expect("session").data;
            d.apply_para(
                0..0,
                &nvp_core::ParaFormat {
                    tabs: Some(nvp_core::TabStops::new(&[nvp_core::TabStop {
                        pos: 300.0,
                        kind: nvp_core::TabKind::Left,
                    }])),
                    drop_cap: Some(nvp_core::DropCap { lines: 2, chars: 1 }),
                    first_indent: Some(-10.0),
                    ..Default::default()
                },
            );
        }
        ui.update_text(false);
        ui.text_edit(Done);
        let id = ui.selected.expect("selected");
        let path = temp("tabs-cap.nvp");
        ui.save_nvp(path.clone()).expect("save");
        let back = nvp_io::nvp::load(&path).expect("load");
        std::fs::remove_file(path).ok();
        let t = back.text(id).expect("text");
        assert_eq!(t, ui.doc.text(id).expect("text"));
        assert_eq!(
            t.paras[0].drop_cap,
            Some(nvp_core::DropCap { lines: 2, chars: 1 })
        );
        assert_eq!(t.paras[0].tabs.expect("tabs").as_slice().len(), 1);
    }

    #[test]
    fn a_run_of_typed_letters_is_one_undo_step_inside_the_editor() {
        use crate::textui::EditOp::*;
        let mut ui = with_fonts();
        start_typing(&mut ui);
        for c in ["a", "b", "c"] {
            ui.text_edit(Insert(c.into()));
        }
        ui.text_edit(Backspace);
        ui.text_edit(Backspace);
        ui.text_edit(Insert("x".into()));
        assert_eq!(typed(&mut ui), "ax");
        ui.text_edit(Undo); // the typed x
        assert_eq!(typed(&mut ui), "a");
        ui.text_edit(Undo); // both Backspaces
        assert_eq!(typed(&mut ui), "abc");
        ui.text_edit(Undo); // the three letters
        assert_eq!(typed(&mut ui), "");
        ui.text_edit(Undo); // nothing left: harmless
        assert_eq!(typed(&mut ui), "");
    }

    #[test]
    fn keys_reach_the_text_through_egui_and_no_shortcut_sees_them() {
        let mut ui = with_fonts();
        start_typing(&mut ui);
        let ctx = egui::Context::default();
        let key = |k: egui::Key, mods: egui::Modifiers| egui::Event::Key {
            key: k,
            physical_key: Some(k),
            pressed: true,
            repeat: false,
            modifiers: mods,
        };
        let raw = egui::RawInput {
            events: vec![
                egui::Event::Text("Hi".into()),
                key(egui::Key::Backspace, egui::Modifiers::NONE),
                egui::Event::Text("o".into()),
                // Not an editing key: Ctrl+S must still reach the shortcuts.
                key(egui::Key::S, egui::Modifiers::COMMAND),
                // Tab would toggle the panels: here it is a tab character.
                key(egui::Key::Tab, egui::Modifiers::NONE),
            ],
            ..Default::default()
        };
        let mut left_over = Vec::new();
        let mut out = ctx.run_ui(raw, |u| {
            crate::textui::typing(u.ctx(), &mut ui);
            left_over = u.ctx().input(|i| i.events.clone());
        });
        out.textures_delta.clear();
        assert_eq!(typed(&mut ui), "Ho\t");
        assert_eq!(left_over.len(), 1, "only Ctrl+S is left: {left_over:?}");
        assert!(ui.show_ui, "Tab did not hide the panels");
    }

    /// One frame of the parts that matter for typing: the shortcuts' text pass, the canvas and
    /// the Text window. Returns the combo box bounds (screen points) when AccessKit saw one.
    fn text_frame(
        ctx: &egui::Context,
        ui: &mut Ui,
        events: Vec<egui::Event>,
    ) -> Option<egui::Rect> {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000.0, 900.0),
            )),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |u| {
            crate::textui::typing(u.ctx(), ui);
            egui::CentralPanel::default().show(u, |u| canvas::show(u, ui));
            crate::textui::editor(u.ctx(), ui);
        });
        out.textures_delta.clear();
        ctx.data(|d| d.get_temp(egui::Id::new("test_font_combo")))
    }

    fn click_at(p: egui::Pos2) -> Vec<egui::Event> {
        let b = egui::PointerButton::Primary;
        let m = egui::Modifiers::NONE;
        vec![
            egui::Event::PointerMoved(p),
            egui::Event::PointerButton {
                pos: p,
                button: b,
                pressed: true,
                modifiers: m,
            },
            egui::Event::PointerButton {
                pos: p,
                button: b,
                pressed: false,
                modifiers: m,
            },
        ]
    }

    #[test]
    fn the_font_search_box_takes_the_typing_and_filters_the_list() {
        let mut ui = with_fonts();
        ui.tool = Tool::Text;
        start_typing(&mut ui);
        let ctx = egui::Context::default();
        let mut combo = None;
        for _ in 0..4 {
            combo = text_frame(&ctx, &mut ui, vec![]).or(combo);
        }
        let combo = combo.expect("the font drop-down is in the Text window");
        // Open the list; the search box must have the keyboard by itself.
        for ev in [click_at(combo.center()), vec![], vec![]] {
            text_frame(&ctx, &mut ui, ev);
        }
        assert!(
            ctx.text_edit_focused(),
            "the search box has focus when the list opens"
        );
        let before = typed(&mut ui);
        text_frame(&ctx, &mut ui, vec![egui::Event::Text("dej".into())]);
        text_frame(&ctx, &mut ui, vec![]);
        assert_eq!(
            typed(&mut ui),
            before,
            "the letters went to the search box, not the text"
        );
        assert_eq!(
            ui.text_session.as_ref().expect("session").font_search,
            "dej"
        );
    }

    #[test]
    fn empty_text_and_cancel_leave_nothing_behind() {
        let mut ui = with_fonts();
        let layers = ui.doc.walk().len();
        ui.begin_text(None, (10.0, 10.0));
        ui.finish_text(true);
        assert_eq!(ui.doc.walk().len(), layers, "no empty text layer");
        assert_eq!(ui.history.labels().count(), 0);

        ui.begin_text(None, (10.0, 10.0));
        type_text(&mut ui, "Never mind");
        ui.finish_text(false);
        assert_eq!(ui.doc.walk().len(), layers);
        assert_eq!(ui.history.labels().count(), 0);
    }

    #[test]
    fn editing_text_changes_it_in_place_with_undo_and_cancel_restores() {
        let mut ui = with_fonts();
        ui.begin_text(None, (100.0, 100.0));
        type_text(&mut ui, "First");
        ui.finish_text(true);
        let id = ui.selected.expect("selected");
        let before_pixels = ui.doc.pixels(id).expect("pixels").clone();
        let steps = ui.history.labels().count();

        // Cancel: back to how it was.
        ui.begin_text(Some(id), (0.0, 0.0));
        type_text(&mut ui, "Changed my mind");
        ui.finish_text(false);
        assert_eq!(ui.doc.text(id).expect("text").text, "First");
        assert_eq!(ui.history.labels().count(), steps);
        let same = (0..before_pixels.width()).step_by(7).all(|x| {
            (0..before_pixels.height()).step_by(5).all(|y| {
                before_pixels.pixel(x, y) == ui.doc.pixels(id).expect("pixels").pixel(x, y)
            })
        });
        assert!(same, "cancel restored the picture");

        // Edit and add an outline: one new undo step, and the letters do not move.
        let pad_before = nvp_text::padding(ui.doc.text(id).expect("text")) as f32;
        let t0 = ui.doc.layer(id).expect("layer").transform;
        ui.begin_text(Some(id), (0.0, 0.0));
        let s = ui.text_session.as_mut().expect("session");
        s.data.text = "Second".into();
        s.data.outline = Some(nvp_core::TextOutline {
            width: 8.0,
            color: [255, 255, 255, 255],
        });
        ui.update_text(false);
        ui.finish_text(true);
        assert_eq!(ui.history.labels().count(), steps + 1);
        assert_eq!(ui.doc.text(id).expect("text").text, "Second");
        let pad_after = nvp_text::padding(ui.doc.text(id).expect("text")) as f32;
        let t1 = ui.doc.layer(id).expect("layer").transform;
        assert!(pad_after > pad_before);
        assert_eq!(
            (t1.tx + pad_after, t1.ty + pad_after),
            (t0.tx + pad_before, t0.ty + pad_before),
            "the text box did not move when the room around it grew"
        );

        ui.undo();
        assert_eq!(ui.doc.text(id).expect("text").text, "First");
        assert_eq!(
            ui.doc.layer(id).expect("layer").transform,
            t0,
            "the position goes back with the text"
        );

        // Emptying the text removes the layer, and undo brings it back.
        ui.begin_text(Some(id), (0.0, 0.0));
        type_text(&mut ui, "   ");
        ui.finish_text(true);
        assert!(ui.doc.layer(id).is_none());
        ui.undo();
        assert_eq!(ui.doc.text(id).expect("text").text, "First");
    }

    #[test]
    fn painting_and_baking_turn_text_into_pixels_first() {
        let mut ui = with_fonts();
        ui.begin_text(None, (50.0, 50.0));
        type_text(&mut ui, "Paint");
        ui.finish_text(true);
        let id = ui.selected.expect("selected");
        assert!(ui.doc.text(id).is_some());

        ui.ensure_not_text(id);
        assert!(ui.doc.text(id).is_none(), "now plain pixels");
        assert!(
            ui.doc
                .pixels(id)
                .expect("pixels")
                .content_bounds()
                .is_some(),
            "the picture stays"
        );
        ui.undo();
        assert!(ui.doc.text(id).is_some(), "undo makes it text again");

        // Applying a transform also rasterises (the baked picture is no longer the text).
        ui.doc.layer_mut(id).expect("layer").transform = nvp_core::Transform::translate(10.5, 3.0);
        ui.apply_transform();
        assert!(ui.doc.text(id).is_none());
        assert!(ui.doc.layer(id).expect("layer").transform.is_identity());
    }

    #[test]
    fn text_survives_save_and_open_and_a_missing_font_still_shows_the_pixels() {
        let mut ui = with_fonts();
        ui.begin_text(None, (40.0, 40.0));
        type_text(&mut ui, "Saved");
        ui.finish_text(true);
        let id = ui.selected.expect("selected");
        let path = temp("text_roundtrip.nvp");
        ui.save_nvp(path.clone()).expect("saved");
        let mut other = fresh();
        other.open_any(&path).expect("opened");
        std::fs::remove_file(&path).ok();
        assert_eq!(other.doc.text(id).expect("text").text, "Saved");
        assert_eq!(
            nvp_raster::composite_document(&other.doc),
            nvp_raster::composite_document(&ui.doc),
            "the same picture, with no fonts needed to show it"
        );
    }

    #[test]
    fn a_text_box_is_found_anywhere_inside_it_and_wrapping_wide_text_is_safe() {
        let mut ui = with_fonts();
        ui.begin_text(None, (100.0, 100.0));
        type_text(&mut ui, "two words");
        ui.finish_text(true);
        let id = ui.selected.expect("selected");
        // On a letter, in the gap between the words, and a little below the baseline.
        assert_eq!(ui.text_layer_at((110.0, 130.0)), Some(id));
        assert_eq!(
            ui.text_layer_at((100.0 + 24.0 * 3.0 + 4.0, 135.0)),
            Some(id)
        );
        // Far away, and on a layer without text, there is none.
        assert_eq!(ui.text_layer_at((500.0, 350.0)), None);
        assert_eq!(ui.text_layer_at((-30.0, -30.0)), None);

        // Wrapping very narrow, then wide again, changes the picture's size every time; the
        // layer keeps working (this used to crash the GPU texture code).
        ui.begin_text(Some(id), (0.0, 0.0));
        for width in [Some(10.0), Some(600.0), None, Some(11.0), Some(20000.0)] {
            let s = ui.text_session.as_mut().expect("session");
            s.data.box_width = width;
            s.data.size = 200.0;
            ui.update_text(false);
            let (w, h) = {
                let img = ui.doc.pixels(id).expect("pixels");
                (img.width(), img.height())
            };
            assert!(u64::from(w) * u64::from(h) <= 24_000_000, "{w} x {h}");
        }
        ui.finish_text(false);
    }

    #[test]
    fn live_filter_layers_through_the_ui() {
        let mut ui = fresh();
        let before = ui.history.labels().count();
        ui.add_filter("gaussian_blur");
        let id = ui.selected.expect("selected");
        assert_eq!(ui.doc.layer(id).expect("layer").kind, LayerKind::LiveFilter);
        assert_eq!(ui.doc.layer(id).expect("layer").name, "Gaussian Blur");
        assert!(matches!(
            ui.doc.filter(id),
            Some(Filter::GaussianBlur { .. })
        ));
        assert_eq!(ui.history.labels().count(), before + 1);
        assert!(ui.editable_pixel_layer().is_none());

        ui.add_filter("nonsense");
        assert_eq!(ui.history.labels().count(), before + 1);

        ui.add_mask(NewMask::RevealAll);
        assert!(ui.doc.mask(id).is_some(), "filter layers can have masks");
        ui.undo();
        ui.undo();
        assert!(ui.doc.layer(id).is_none());
    }

    #[test]
    fn saving_without_an_extension_adds_nvp_and_bad_files_report_errors() {
        let mut ui = fresh();
        let bare = temp("noext");
        ui.save_nvp(bare.clone()).expect("save");
        let with_ext = bare.with_extension("nvp");
        assert!(with_ext.exists());
        std::fs::remove_file(&with_ext).ok();

        let garbage = temp("garbage.nvp");
        std::fs::write(&garbage, b"nope").expect("write");
        let before = ui.doc.walk();
        assert!(ui.open_any(&garbage).is_err());
        assert_eq!(
            ui.doc.walk(),
            before,
            "a failed open leaves the document alone"
        );
        std::fs::remove_file(&garbage).ok();
    }

    fn alpha_at(ui: &Ui, id: LayerId, x: i32, y: i32) -> u8 {
        // Canvas point -> picture pixel through the layer transform (translation only here).
        let t = ui.doc.layer(id).expect("layer").transform;
        let img = ui.doc.pixels(id).expect("pixels");
        let (px, py) = (
            (x as f32 - t.tx).floor() as i32,
            (y as f32 - t.ty).floor() as i32,
        );
        if px < 0 || py < 0 {
            return 0;
        }
        img.pixel(px as u32, py as u32)[3]
    }

    #[test]
    fn a_drawn_shape_is_one_layer_and_one_undo_step_and_can_be_edited_and_moved() {
        use crate::vectorui::{ShapeKind, shape_paths};
        let mut ui = with_fonts();
        let steps = ui.history.labels().count();
        let path = shape_paths(
            ShapeKind::Rectangle,
            (100.0, 100.0),
            (200.0, 160.0),
            false,
            false,
            &ui,
        )
        .expect("path");
        ui.add_shape("Rectangle", vec![path]);
        assert_eq!(ui.history.labels().count(), steps + 1);
        let id = ui.selected.expect("selected");
        assert!(ui.doc.vector(id).is_some());
        assert_eq!(alpha_at(&ui, id, 150, 130), 255);
        assert_eq!(alpha_at(&ui, id, 50, 50), 0);

        // Changing the look: live edits, one undo step.
        let mut style = crate::vectorui::VectorStyle::of(ui.doc.vector(id).expect("shape"));
        let mut before_style = style.clone();
        style.fill = [255, 0, 0, 255];
        ui.restyle_selected(&before_style, &style);
        before_style = style.clone();
        style.fill = [0, 255, 0, 255];
        ui.restyle_selected(&before_style, &style);
        assert_eq!(
            ui.history.labels().count(),
            steps + 1,
            "nothing recorded yet"
        );
        ui.commit_vector_edit("Edit shape");
        assert_eq!(ui.history.labels().count(), steps + 2);
        assert_eq!(
            ui.doc.vector(id).expect("shape").fill,
            Some(nvp_core::Paint::Solid([0, 255, 0, 255]))
        );

        // Moving bakes the move into the paths: the layer stays a shape with an unscaled picture.
        ui.exec_transform(
            id,
            nvp_core::Transform::translate(40.0, 0.0)
                .then(ui.doc.layer(id).expect("layer").transform),
        );
        assert!(ui.doc.vector(id).is_some());
        assert_eq!(alpha_at(&ui, id, 190, 130), 255);
        assert_eq!(alpha_at(&ui, id, 120, 130), 0);
        ui.undo();
        assert_eq!(alpha_at(&ui, id, 120, 130), 255);
        ui.undo();
        assert_eq!(
            ui.doc.vector(id).expect("shape").fill,
            Some(nvp_core::Paint::Solid([0x3A, 0x86, 0xFF, 255]))
        );
    }

    #[test]
    fn scaling_a_shape_keeps_it_sharp_and_painting_turns_it_into_pixels() {
        use crate::vectorui::{ShapeKind, shape_paths};
        let mut ui = with_fonts();
        let path = shape_paths(
            ShapeKind::Ellipse,
            (100.0, 100.0),
            (200.0, 200.0),
            false,
            false,
            &ui,
        )
        .expect("path");
        ui.add_shape("Ellipse", vec![path]);
        let id = ui.selected.expect("selected");
        let t = ui.doc.layer(id).expect("layer").transform;
        let scaled = t.then(nvp_core::Transform::scale_about(2.0, 2.0, (100.0, 100.0)));
        ui.exec_transform(id, scaled);
        let layer = ui.doc.layer(id).expect("layer");
        assert!(
            layer.transform.integer_translation().is_some(),
            "scale was baked into the paths"
        );
        assert_eq!(alpha_at(&ui, id, 250, 250), 255);
        assert_eq!(
            alpha_at(&ui, id, 290, 290),
            0,
            "the corner of the box is outside the ellipse"
        );

        ui.ensure_not_text(id);
        assert!(ui.doc.vector(id).is_none());
        assert_eq!(alpha_at(&ui, id, 250, 250), 255);
    }

    #[test]
    fn nodes_can_be_inserted_without_changing_the_curve_and_deleted() {
        use crate::vectorui::insert_node;
        let mut data = nvp_core::VectorData {
            paths: vec![nvp_vector::ellipse(100.0, 100.0, 50.0, 30.0)],
            ..Default::default()
        };
        let before = nvp_vector::flatten(&data);
        let n = data.paths[0].nodes.len();
        let at = insert_node(&mut data, 0, 0, 0.5).expect("inserted");
        assert_eq!(data.paths[0].nodes.len(), n + 1);
        assert_eq!(at, 1);
        // Same outline: every point of the old curve is still on the new one.
        let after = nvp_vector::flatten(&data);
        for &(x, y) in &before[0].1 {
            let (d, ..) = nvp_vector::distance_to_outline(&data, (x, y)).expect("outline");
            assert!(d < 0.6, "point ({x},{y}) is {d} away");
        }
        assert!(after[0].1.len() >= before[0].1.len());
        assert!(nvp_vector::delete_nodes(&mut data.paths[0], &[at]));
        assert_eq!(data.paths[0].nodes.len(), n);
        assert!(insert_node(&mut data, 0, 99, 0.5).is_none());
    }

    #[test]
    fn the_pen_makes_a_path_and_a_line_gets_a_stroke() {
        let mut ui = with_fonts();
        ui.pen = Some(crate::vectorui::PenState::default());
        if let Some(p) = &mut ui.pen {
            p.nodes.push(nvp_core::Node::corner(10.0, 10.0));
            p.nodes
                .push(nvp_core::Node::smooth(100.0, 10.0, 20.0, 30.0));
            p.nodes.push(nvp_core::Node::corner(200.0, 150.0));
        }
        crate::vectorui::finish_pen(&mut ui, false);
        let id = ui.selected.expect("selected");
        let v = ui.doc.vector(id).expect("shape");
        assert_eq!(v.paths[0].nodes.len(), 3);
        assert!(!v.paths[0].closed);
        assert!(v.fill.is_some(), "an open path takes the bar's fill");
        assert!(v.stroke.is_none(), "the bar's stroke is off");
        assert!(ui.pen.is_none());
        // A two-point line cannot be filled: it gets a stroke.
        ui.pen = Some(crate::vectorui::PenState::default());
        if let Some(p) = &mut ui.pen {
            p.nodes.push(nvp_core::Node::corner(10.0, 10.0));
            p.nodes.push(nvp_core::Node::corner(200.0, 150.0));
        }
        crate::vectorui::finish_pen(&mut ui, false);
        let v = ui
            .doc
            .vector(ui.selected.expect("selected"))
            .expect("shape");
        assert!(v.fill.is_none() && v.stroke.is_some());
    }

    #[test]
    fn cropping_keeps_shapes_editable_and_in_place() {
        use crate::vectorui::{ShapeKind, shape_paths};
        let mut ui = with_fonts();
        let path = shape_paths(
            ShapeKind::Rectangle,
            (100.0, 100.0),
            (200.0, 160.0),
            false,
            false,
            &ui,
        )
        .expect("path");
        ui.add_shape("Rectangle", vec![path]);
        let id = ui.selected.expect("selected");
        ui.crop_canvas(crate::crop::CropBox {
            x0: 50,
            y0: 50,
            x1: 450,
            y1: 350,
        });
        assert!(ui.doc.vector(id).is_some(), "still a shape");
        assert_eq!(
            alpha_at(&ui, id, 60, 60),
            255,
            "was at (110,110) before the crop"
        );
        assert_eq!(alpha_at(&ui, id, 20, 20), 0);
        ui.undo();
        assert_eq!(alpha_at(&ui, id, 150, 130), 255);
    }

    #[test]
    fn wayland_is_the_default_with_x11_as_the_fallback() {
        use Backend::{Wayland, X11};
        assert_eq!(backend_choice("", true, true), (Wayland, true));
        assert_eq!(backend_choice("", true, false), (Wayland, false));
        assert_eq!(backend_choice("", false, true), (X11, false));
        assert_eq!(backend_choice("x11", true, true), (X11, false));
        assert_eq!(backend_choice("WAYLAND", true, true), (Wayland, false));
        assert_eq!(backend_choice("nonsense", true, true), (Wayland, true));
    }

    #[test]
    fn text_becomes_an_editable_shape_in_the_same_place_and_comes_back_on_undo() {
        let mut ui = with_fonts();
        ui.begin_text(None, (100.0, 50.0));
        type_text(&mut ui, "Hi");
        ui.finish_text(true);
        let id = ui.selected.expect("selected");
        let before = ui.doc.pixels(id).expect("pixels").clone();
        let t_before = ui.doc.layer(id).expect("layer").transform;
        let steps = ui.history.labels().count();

        assert!(ui.text_to_shape(id));
        assert_eq!(ui.history.labels().count(), steps + 1, "one undo step");
        assert!(ui.doc.text(id).is_none());
        let shape = ui.doc.vector(id).expect("now a shape");
        assert!(shape.paths.len() >= 2, "H is one path, i has a dot");
        // The ink is where the text's ink was (compare a canvas pixel that is solid in both).
        let canvas_alpha = |ui: &Ui, x: i32, y: i32| alpha_at(ui, id, x, y);
        let mut agree = 0;
        let mut total = 0;
        let (w, h) = (before.width() as i32, before.height() as i32);
        for y in 0..h {
            for x in 0..w {
                let (cx, cy) = (x + t_before.tx as i32, y + t_before.ty as i32);
                let was = before.pixel(x as u32, y as u32)[3];
                if was == 255 {
                    total += 1;
                    if canvas_alpha(&ui, cx, cy) > 200 {
                        agree += 1;
                    }
                }
            }
        }
        assert!(total > 100, "the text has solid ink");
        assert!(
            agree * 100 >= total * 98,
            "{agree} of {total} solid pixels still solid"
        );

        ui.undo();
        assert!(ui.doc.text(id).is_some());
        assert!(ui.doc.vector(id).is_none());
        assert_eq!(ui.doc.layer(id).expect("layer").transform, t_before);
        ui.redo();
        assert!(ui.doc.vector(id).is_some());
        // Not text any more: converting again does nothing.
        assert!(!ui.text_to_shape(id));
    }

    fn two_shapes(ui: &mut Ui) -> (LayerId, LayerId) {
        use crate::vectorui::{ShapeKind, shape_paths};
        let low = shape_paths(
            ShapeKind::Rectangle,
            (100.0, 100.0),
            (250.0, 220.0),
            false,
            false,
            ui,
        )
        .expect("path");
        ui.add_shape("Low", vec![low]);
        let low = ui.selected.expect("selected");
        let top = shape_paths(
            ShapeKind::Ellipse,
            (200.0, 160.0),
            (330.0, 280.0),
            false,
            false,
            ui,
        )
        .expect("path");
        ui.add_shape("Top", vec![top]);
        (low, ui.selected.expect("selected"))
    }

    #[test]
    fn combining_shapes_is_one_undo_step_and_gives_the_right_area() {
        use crate::vectorui::CombineOp;
        use nvp_vector::BoolOp;
        let mut ui = with_fonts();
        let (low, top) = two_shapes(&mut ui);
        assert_eq!(ui.shape_below(top), Some(low));
        assert_eq!(ui.shape_below(low), None);
        let steps = ui.history.labels().count();

        ui.combine_shapes(CombineOp::Bool(BoolOp::Subtract));
        assert_eq!(ui.history.labels().count(), steps + 1);
        assert!(ui.doc.layer(top).is_none(), "the upper layer is gone");
        assert_eq!(ui.selected, Some(low));
        // Rectangle minus ellipse: the part under the ellipse is cut away, the rest stays.
        assert_eq!(alpha_at(&ui, low, 120, 120), 255);
        assert_eq!(alpha_at(&ui, low, 230, 190), 0, "inside both: removed");
        assert_eq!(
            alpha_at(&ui, low, 300, 260),
            0,
            "only in the ellipse: not added"
        );
        assert_eq!(ui.doc.layer(low).expect("layer").name, "Low");

        ui.undo();
        assert!(ui.doc.layer(top).is_some() && ui.doc.vector(top).is_some());
        assert_eq!(alpha_at(&ui, low, 230, 190), 255);
        ui.redo();
        assert!(ui.doc.layer(top).is_none());

        // Union and intersect on a fresh pair.
        for (op, inside_both, only_low, only_top) in [
            (BoolOp::Union, 255, 255, 255),
            (BoolOp::Intersect, 255, 0, 0),
            (BoolOp::Exclude, 0, 255, 255),
        ] {
            let mut ui = with_fonts();
            let (low, _) = two_shapes(&mut ui);
            ui.combine_shapes(CombineOp::Bool(op));
            assert_eq!(alpha_at(&ui, low, 230, 190), inside_both, "{op:?} both");
            assert_eq!(alpha_at(&ui, low, 120, 120), only_low, "{op:?} low");
            assert_eq!(alpha_at(&ui, low, 300, 260), only_top, "{op:?} top");
        }
    }

    #[test]
    fn combining_respects_moved_layers_compound_paths_and_refusals() {
        use crate::vectorui::CombineOp;
        use nvp_vector::BoolOp;
        let mut ui = with_fonts();
        let (low, top) = two_shapes(&mut ui);
        // Move the upper shape far away through the normal transform path.
        let t = ui.doc.layer(top).expect("layer").transform;
        ui.exec_transform(top, nvp_core::Transform::translate(-150.0, -120.0).then(t));
        // Now the ellipse sits over the top-left of the rectangle.
        ui.combine_shapes(CombineOp::Bool(BoolOp::Subtract));
        assert_eq!(alpha_at(&ui, low, 110, 110), 0, "cut by the moved ellipse");
        assert_eq!(alpha_at(&ui, low, 240, 210), 255, "far corner stays");

        // Compound: overlap becomes a hole, nothing else is calculated.
        let mut ui = with_fonts();
        let (low, _) = two_shapes(&mut ui);
        ui.combine_shapes(CombineOp::Compound);
        assert_eq!(ui.doc.vector(low).expect("shape").paths.len(), 2);
        assert_eq!(alpha_at(&ui, low, 230, 190), 0, "overlap is a hole");
        assert_eq!(alpha_at(&ui, low, 120, 120), 255);
        assert_eq!(alpha_at(&ui, low, 300, 260), 255);

        // Refusals: nothing below, an unfilled shape, a non-shape layer.
        let mut ui = with_fonts();
        let (_, top) = two_shapes(&mut ui);
        let before = ui.history.labels().count();
        ui.selected = ui.doc.roots().first().copied();
        ui.combine_shapes(CombineOp::Compound);
        assert!(ui.message.is_some());
        ui.selected = Some(top);
        let mut style = crate::vectorui::VectorStyle::of(ui.doc.vector(top).expect("shape"));
        let old_style = style.clone();
        style.fill_on = false;
        style.stroke_on = true;
        ui.restyle_selected(&old_style, &style);
        ui.commit_vector_edit("Edit shape");
        let steps = ui.history.labels().count();
        assert_eq!(steps, before + 1);
        ui.combine_shapes(CombineOp::Bool(BoolOp::Union));
        assert!(ui.message.as_deref().unwrap_or("").contains("filled"));
        assert_eq!(ui.history.labels().count(), steps, "nothing recorded");
    }

    #[test]
    fn text_shapes_with_many_holes_combine_quickly_and_correctly() {
        use crate::vectorui::CombineOp;
        use nvp_vector::BoolOp;
        let mut ui = with_fonts();
        ui.begin_text(None, (20.0, 20.0));
        type_text(&mut ui, "Boolean Operations 0123");
        ui.finish_text(true);
        let text = ui.selected.expect("selected");
        assert!(ui.text_to_shape(text));
        let before = ui.doc.vector(text).expect("shape").node_count();
        // A bar across the letters, above the text shape.
        let bar = nvp_vector::rectangle(0.0, 55.0, 580.0, 75.0);
        ui.add_shape("Bar", vec![bar]);
        let started = std::time::Instant::now();
        ui.combine_shapes(CombineOp::Bool(BoolOp::Subtract));
        let took = started.elapsed();
        assert!(took.as_secs() < 5, "took {took:?} for {before} nodes");
        let after = ui.doc.vector(text).expect("shape");
        assert!(after.paths.len() > 10, "letters were cut into pieces");
        assert_eq!(alpha_at(&ui, text, 5, 65), 0);
    }

    fn rect_shape(ui: &mut Ui, name: &str, x0: f32, y0: f32, x1: f32, y1: f32) -> LayerId {
        ui.add_shape(name, vec![nvp_vector::rectangle(x0, y0, x1, y1)]);
        ui.selected.expect("selected")
    }

    #[test]
    fn several_layers_can_be_selected_toggled_ranged_and_stale_extras_are_dropped() {
        let mut ui = with_fonts();
        let a = rect_shape(&mut ui, "a", 10.0, 10.0, 50.0, 50.0);
        let b = rect_shape(&mut ui, "b", 60.0, 10.0, 100.0, 50.0);
        let c = rect_shape(&mut ui, "c", 110.0, 10.0, 150.0, 50.0);
        let d = rect_shape(&mut ui, "d", 160.0, 10.0, 200.0, 50.0);

        ui.select_only(b);
        assert_eq!(ui.selection(), vec![b]);
        assert!(!ui.has_multi_selection());
        ui.toggle_selected(d);
        assert_eq!(
            ui.selection(),
            vec![b, d],
            "bottom first, whatever the click order"
        );
        assert_eq!(ui.selected, Some(d), "the last click is the active layer");
        assert!(ui.is_selected(b) && ui.is_selected(d) && !ui.is_selected(c));
        ui.toggle_selected(b);
        assert_eq!(ui.selection(), vec![d]);
        ui.toggle_selected(d); // the last one cannot be deselected
        assert_eq!(ui.selection(), vec![d]);

        ui.select_only(a);
        ui.select_range_to(c);
        assert_eq!(ui.selection(), vec![a, b, c]);
        assert_eq!(ui.selected, Some(c));

        // Code that simply sets `selected` drops the extras instead of leaving stale ones.
        ui.selected = Some(d);
        assert_eq!(ui.selection(), vec![d]);
        assert!(!ui.is_selected(a));

        // A layer that disappears leaves the selection.
        ui.select_layers(&[a, b, c], false);
        ui.exec(nvp_core::RemoveLayer::new(a));
        assert_eq!(ui.selection(), vec![b, c]);

        ui.select_all_layers();
        assert_eq!(ui.selection(), vec![b, c, d]);
    }

    #[test]
    fn deleting_a_selection_is_one_undo_step() {
        let mut ui = with_fonts();
        let a = rect_shape(&mut ui, "a", 10.0, 10.0, 50.0, 50.0);
        let b = rect_shape(&mut ui, "b", 60.0, 10.0, 100.0, 50.0);
        let c = rect_shape(&mut ui, "c", 110.0, 10.0, 150.0, 50.0);
        ui.select_layers(&[a, c], false);
        let steps = ui.history.labels().count();
        ui.delete_selected_layer();
        assert_eq!(ui.history.labels().count(), steps + 1);
        assert!(ui.doc.layer(a).is_none() && ui.doc.layer(c).is_none());
        assert!(ui.doc.layer(b).is_some());
        assert!(ui.selection().is_empty());
        ui.undo();
        assert!(ui.doc.layer(a).is_some() && ui.doc.layer(c).is_some());
        ui.redo();
        assert!(ui.doc.layer(a).is_none());
    }

    #[test]
    fn aligning_and_distributing_move_the_selection_in_one_step() {
        let mut ui = with_fonts();
        let a = rect_shape(&mut ui, "a", 20.0, 30.0, 60.0, 70.0);
        let b = rect_shape(&mut ui, "b", 100.0, 80.0, 180.0, 120.0);
        let c = rect_shape(&mut ui, "c", 400.0, 10.0, 440.0, 90.0);
        ui.select_layers(&[a, b, c], false);
        let steps = ui.history.labels().count();

        ui.align_selection(crate::selection::Align::Left);
        assert_eq!(ui.history.labels().count(), steps + 1);
        for id in [a, b, c] {
            assert_eq!(
                ui.canvas_bounds(id).expect("bounds").x0,
                20.0,
                "left edges line up"
            );
        }
        ui.undo();
        assert_eq!(ui.canvas_bounds(c).expect("bounds").x0, 400.0);
        ui.redo();

        ui.align_selection(crate::selection::Align::VCenter);
        let centres: Vec<f32> = [a, b, c]
            .iter()
            .map(|&id| {
                let r = ui.canvas_bounds(id).expect("bounds");
                (r.y0 + r.y1) / 2.0
            })
            .collect();
        assert!(
            centres.iter().all(|y| (y - centres[0]).abs() <= 0.5),
            "{centres:?}"
        );
        // The shapes are still shapes and still sharp after being moved.
        assert!(ui.doc.vector(a).is_some() && ui.doc.vector(c).is_some());

        // Distribute: put them at 0..40, 50..90, 300..340 and expect equal gaps afterwards.
        let mut ui = with_fonts();
        let a = rect_shape(&mut ui, "a", 0.0, 0.0, 40.0, 40.0);
        let b = rect_shape(&mut ui, "b", 50.0, 0.0, 90.0, 40.0);
        let c = rect_shape(&mut ui, "c", 300.0, 0.0, 340.0, 40.0);
        ui.select_layers(&[a, b, c], false);
        ui.distribute_selection(true);
        let xs: Vec<(f32, f32)> = [a, b, c]
            .iter()
            .map(|&id| {
                let r = ui.canvas_bounds(id).expect("bounds");
                (r.x0, r.x1)
            })
            .collect();
        let gap1 = xs[1].0 - xs[0].1;
        let gap2 = xs[2].0 - xs[1].1;
        assert!((gap1 - gap2).abs() <= 1.0, "{xs:?}");
        assert_eq!((xs[0].0, xs[2].1), (0.0, 340.0), "the outer layers stay");

        // A single layer aligns to the canvas; two layers cannot be distributed.
        ui.select_only(b);
        ui.align_selection(crate::selection::Align::HCenter);
        let r = ui.canvas_bounds(b).expect("bounds");
        assert!(
            ((r.x0 + r.x1) / 2.0 - 300.0).abs() <= 0.5,
            "canvas is 600 wide"
        );
        ui.select_layers(&[a, b], false);
        let before = ui.history.labels().count();
        ui.distribute_selection(false);
        assert_eq!(ui.history.labels().count(), before);
        assert!(ui.message.as_deref().unwrap_or("").contains("three"));
    }

    #[test]
    fn combining_three_selected_shapes_that_are_not_next_to_each_other() {
        use crate::vectorui::CombineOp;
        use nvp_vector::BoolOp;
        let mut ui = with_fonts();
        let low = rect_shape(&mut ui, "low", 100.0, 100.0, 300.0, 200.0);
        let spacer = rect_shape(&mut ui, "spacer", 400.0, 300.0, 450.0, 350.0);
        let mid = rect_shape(&mut ui, "mid", 200.0, 150.0, 260.0, 260.0);
        let top = rect_shape(&mut ui, "top", 120.0, 120.0, 160.0, 180.0);
        ui.select_layers(&[top, low, mid], false);
        assert_eq!(
            ui.shapes_to_combine(),
            vec![low, mid, top],
            "bottom first, spacer left out"
        );
        let steps = ui.history.labels().count();

        ui.combine_shapes(CombineOp::Bool(BoolOp::Subtract));
        assert_eq!(ui.history.labels().count(), steps + 1);
        assert!(ui.doc.layer(mid).is_none() && ui.doc.layer(top).is_none());
        assert!(ui.doc.layer(spacer).is_some(), "not selected: untouched");
        assert_eq!(ui.selection(), vec![low]);
        assert_eq!(alpha_at(&ui, low, 110, 110), 255);
        assert_eq!(alpha_at(&ui, low, 140, 150), 0, "cut by the top shape");
        assert_eq!(alpha_at(&ui, low, 230, 170), 0, "cut by the middle shape");
        assert_eq!(alpha_at(&ui, low, 290, 110), 255);
        ui.undo();
        assert!(ui.doc.layer(mid).is_some() && ui.doc.layer(top).is_some());
        assert_eq!(alpha_at(&ui, low, 140, 150), 255);

        // Union of all three, and the refusals: mixed selection, shapes in different groups.
        ui.select_layers(&[low, mid, top], false);
        ui.combine_shapes(CombineOp::Bool(BoolOp::Union));
        assert_eq!(
            alpha_at(&ui, low, 230, 250),
            255,
            "the middle shape's lower part is added"
        );
        ui.undo();
        let text = {
            ui.begin_text(None, (20.0, 400.0));
            type_text(&mut ui, "x");
            ui.finish_text(true);
            ui.selected.expect("text")
        };
        ui.select_layers(&[low, text], false);
        let before = ui.history.labels().count();
        ui.combine_shapes(CombineOp::Compound);
        assert_eq!(
            ui.history.labels().count(),
            before,
            "a text layer is not a shape"
        );
        assert!(ui.message.is_some());
    }

    #[test]
    fn grouping_a_selection_keeps_the_picture_and_ungrouping_gives_the_layers_back() {
        let mut ui = with_fonts();
        let a = rect_shape(&mut ui, "a", 10.0, 10.0, 50.0, 50.0);
        let _gap = rect_shape(&mut ui, "gap", 300.0, 300.0, 340.0, 340.0);
        let b = rect_shape(&mut ui, "b", 60.0, 10.0, 100.0, 50.0);
        ui.select_layers(&[a, b], false);
        let steps = ui.history.labels().count();

        ui.group_selection();
        assert_eq!(ui.history.labels().count(), steps + 1, "one undo step");
        let g = ui.selected.expect("the group is selected");
        assert_eq!(ui.doc.layer(g).expect("group").kind, LayerKind::Group);
        assert_eq!(ui.doc.layer(g).expect("group").children, vec![a, b]);
        assert_eq!(ui.selection(), vec![g], "only the group is selected now");
        // The shapes look exactly the same inside the group.
        assert_eq!(alpha_at(&ui, a, 20, 20), 255);
        assert_eq!(ui.canvas_bounds(b).expect("bounds").x0, 60.0);

        // Moving the group moves both shapes.
        let gt = ui.doc.layer(g).expect("group").transform;
        ui.exec_transform(g, gt.then(nvp_core::Transform::translate(100.0, 0.0)));
        assert_eq!(ui.canvas_bounds(a).expect("bounds").x0, 110.0);
        assert_eq!(ui.canvas_bounds(b).expect("bounds").x0, 160.0);

        // Ungroup: the layers are back at the top level, still where they are on the canvas.
        ui.ungroup_selection();
        assert!(ui.doc.layer(g).is_none());
        assert_eq!(ui.selection(), vec![a, b], "the layers are selected again");
        assert_eq!(ui.canvas_bounds(a).expect("bounds").x0, 110.0);
        assert_eq!(ui.canvas_bounds(b).expect("bounds").x0, 160.0);
        assert!(ui.doc.vector(a).is_some(), "shapes are still shapes");
        ui.undo();
        assert_eq!(ui.doc.layer(a).expect("a").parent, Some(g));
        ui.undo();
        ui.undo();
        assert_eq!(ui.doc.layer(a).expect("a").parent, None, "grouping undone");
        assert!(ui.doc.layer(g).is_none());
    }

    #[test]
    fn clipping_layers_toggles_in_one_undo_step_and_survives_a_save() {
        let mut ui = with_fonts();
        let a = rect_shape(&mut ui, "a", 10.0, 10.0, 50.0, 50.0);
        let b = rect_shape(&mut ui, "b", 30.0, 30.0, 90.0, 90.0);
        let c = rect_shape(&mut ui, "c", 5.0, 5.0, 20.0, 20.0);
        ui.select_layers(&[b, c], false);
        let steps = ui.history.labels().count();
        ui.toggle_clipping();
        assert_eq!(ui.history.labels().count(), steps + 1, "one undo step");
        assert!(ui.doc.layer(b).is_some_and(|l| l.clipped));
        assert!(ui.doc.layer(c).is_some_and(|l| l.clipped));
        assert!(ui.doc.layer(a).is_some_and(|l| !l.clipped));
        // The saved file keeps the flag.
        let path = std::env::temp_dir().join(format!("nvp-clip-{}.nvp", std::process::id()));
        nvp_io::nvp::save(&path, &ui.doc).expect("saves");
        let back = nvp_io::nvp::load(&path).expect("opens");
        let _ = std::fs::remove_file(&path);
        assert!(back.layer(b).is_some_and(|l| l.clipped));
        // A second press releases both; undo clips them again.
        ui.toggle_clipping();
        assert!(ui.doc.layer(b).is_some_and(|l| !l.clipped));
        ui.undo();
        assert!(ui.doc.layer(b).is_some_and(|l| l.clipped));
    }

    #[test]
    fn grouping_and_ungrouping_refuse_what_would_not_work() {
        let mut ui = with_fonts();
        let a = rect_shape(&mut ui, "a", 10.0, 10.0, 50.0, 50.0);
        ui.select_only(a);
        let steps = ui.history.labels().count();
        ui.group_selection();
        assert_eq!(
            ui.history.labels().count(),
            steps,
            "one layer is not a group"
        );
        assert!(ui.message.is_some());

        // Layers from different groups.
        let b = rect_shape(&mut ui, "b", 60.0, 10.0, 100.0, 50.0);
        ui.select_layers(&[a, b], false);
        ui.group_selection();
        let g = ui.selected.expect("group");
        ui.selected = None; // a new shape would go into the selected group
        let c = rect_shape(&mut ui, "c", 120.0, 10.0, 160.0, 50.0);
        ui.select_layers(&[a, c], false);
        let steps = ui.history.labels().count();
        ui.group_selection();
        assert_eq!(ui.history.labels().count(), steps);

        // A group with its own opacity cannot be dissolved without changing the picture.
        ui.select_only(g);
        ui.exec(nvp_core::SetOpacity::new(g, 0.5));
        let steps = ui.history.labels().count();
        ui.ungroup_selection();
        assert_eq!(ui.history.labels().count(), steps);
        assert!(ui.doc.layer(g).is_some());
        assert!(ui.message.as_deref().unwrap_or("").contains("opacity"));
    }

    #[test]
    fn changing_the_look_of_several_shapes_changes_only_what_you_touched() {
        use nvp_core::Paint;
        let mut ui = with_fonts();
        let a = rect_shape(&mut ui, "a", 10.0, 10.0, 50.0, 50.0);
        let b = rect_shape(&mut ui, "b", 60.0, 10.0, 100.0, 50.0);
        let c = rect_shape(&mut ui, "c", 110.0, 10.0, 150.0, 50.0);
        // Give them different looks first: b gets a red outline of width 9.
        ui.select_only(b);
        let old = crate::vectorui::VectorStyle::of(ui.doc.vector(b).expect("shape"));
        let mut st = old.clone();
        st.stroke_on = true;
        st.stroke = [255, 0, 0, 255];
        st.width = 9.0;
        ui.restyle_selected(&old, &st);
        ui.commit_vector_edit("Edit shape");

        ui.select_layers(&[a, b, c], false);
        let steps = ui.history.labels().count();
        let old = crate::vectorui::VectorStyle::of(
            ui.doc.vector(ui.selected.expect("active")).expect("shape"),
        );
        let mut new = old.clone();
        new.fill = [10, 200, 30, 255]; // only the fill colour changes
        ui.restyle_selected(&old, &new);
        assert_eq!(
            ui.history.labels().count(),
            steps,
            "live: nothing recorded yet"
        );
        ui.commit_vector_edit("Edit shape");
        assert_eq!(
            ui.history.labels().count(),
            steps + 1,
            "one undo step for all three"
        );
        for id in [a, b, c] {
            assert_eq!(
                ui.doc.vector(id).expect("shape").fill,
                Some(Paint::Solid([10, 200, 30, 255])),
                "fill changed on every shape"
            );
        }
        let sb = ui
            .doc
            .vector(b)
            .expect("shape")
            .stroke
            .clone()
            .expect("b keeps its outline");
        assert_eq!(
            (sb.width, sb.paint),
            (9.0, Paint::Solid([255, 0, 0, 255])),
            "b's own outline untouched"
        );
        assert!(
            ui.doc.vector(a).expect("shape").stroke.is_none(),
            "a gained no outline"
        );

        // Turning the outline on affects all, and undo reverts all three at once.
        let old = new.clone();
        new.stroke_on = true;
        ui.restyle_selected(&old, &new);
        ui.commit_vector_edit("Edit shape");
        assert!(ui.doc.vector(a).expect("shape").stroke.is_some());
        ui.undo();
        assert!(ui.doc.vector(a).expect("shape").stroke.is_none());
        ui.undo();
        assert_eq!(
            ui.doc.vector(a).expect("shape").fill,
            Some(Paint::Solid([0x3A, 0x86, 0xFF, 255]))
        );
    }
}

#[cfg(test)]
mod startup_probe {
    use super::*;

    #[test]
    fn probe_new_after_work_in_the_real_startup_state() {
        let mut ui = Ui::new();
        ui.saved_revision = ui.doc.revision();
        assert!(!ui.is_dirty());
        // A brush stroke the way the canvas does it.
        let id = ui.doc.walk()[0];
        ui.doc
            .pixels_mut(id)
            .expect("pixels")
            .set_pixel(5, 5, [1, 2, 3, 255]);
        assert!(ui.is_dirty(), "work makes the document dirty");
        ui.request(Request::New);
        assert!(
            ui.confirm.is_none(),
            "New keeps the old document in its tab: no question"
        );
        assert!(ui.new_dialog.is_some());
    }

    #[test]
    fn only_one_file_dialog_is_ever_open() {
        let mut ui = Ui::new();
        // Our own dialog: asking again changes nothing.
        ui.use_portal = false;
        ui.ask_for_path(FileAction::Open);
        let first = ui.dialog.as_ref().map(|(a, _)| *a);
        assert_eq!(first, Some(FileAction::Open));
        ui.ask_for_path(FileAction::Save);
        assert_eq!(
            ui.dialog.as_ref().map(|(a, _)| *a),
            first,
            "the open one stays"
        );

        // While the system's dialog is up, ours must not appear on top of it.
        let mut ui = Ui::new();
        ui.use_portal = true;
        let (_tx, rx) = std::sync::mpsc::channel();
        ui.portal_wait = Some((FileAction::Open, rx));
        ui.ask_for_path(FileAction::Open);
        ui.ask_for_path(FileAction::Place);
        assert!(ui.dialog.is_none(), "no second dialog next to the system's");
        assert!(matches!(ui.portal_wait, Some((FileAction::Open, _))));

        // A cancelled system dialog leaves nothing open and does not fall back.
        let (tx, rx) = std::sync::mpsc::channel();
        ui.portal_wait = Some((FileAction::Open, rx));
        tx.send(crate::portal::Outcome::Cancelled).expect("send");
        ui.poll_portal();
        assert!(ui.dialog.is_none() && ui.portal_wait.is_none());
        assert!(
            ui.use_portal,
            "the system dialog is still the one to use next time"
        );
        // Only a portal that cannot work at all switches to ours, once.
        let (tx, rx) = std::sync::mpsc::channel();
        ui.portal_wait = Some((FileAction::Open, rx));
        tx.send(crate::portal::Outcome::Unavailable("no portal".into()))
            .expect("send");
        ui.poll_portal();
        assert!(ui.dialog.is_some() && !ui.use_portal);
    }

    /// The built-in dialog is the standard; picking the system dialog in View > File Dialogs is
    /// remembered across a restart, and so is picking the built-in one again.
    #[test]
    fn a_picked_file_dialog_is_remembered_and_the_built_in_one_is_the_standard() {
        let dir = std::env::temp_dir().join(format!(
            "nvp-ui-test-{}-file-dialog-choice",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("dir");
        let file = dir.join("settings.txt");
        let mut ui = Ui::new();
        ui.settings_file = Some(file.clone());
        assert!(
            ui.settings.builtin_file_dialog,
            "the built-in dialog is the standard"
        );
        // A settings file of an older version (it always wrote `system`) is not a choice.
        std::fs::write(&file, "ui_scale=1\nfile_dialog=system\n").expect("write");
        let old = crate::settings::Settings::load(Some(&file));
        assert!(old.builtin_file_dialog && !old.file_dialog_chosen);

        ui.set_builtin_file_dialog(false);
        assert!(ui.use_portal);
        let again = crate::settings::Settings::load(Some(&file));
        assert!(!again.builtin_file_dialog && again.file_dialog_chosen);
        ui.set_builtin_file_dialog(true);
        assert!(!ui.use_portal);
        let again = crate::settings::Settings::load(Some(&file));
        assert!(again.builtin_file_dialog && again.file_dialog_chosen);
        std::fs::remove_dir_all(dir).ok();
    }
}

#[cfg(test)]
mod detail_gate_tests {
    use super::{DetailGate, DocState, detail_gate};

    /// Replays a drag: the press, frames whose document changes under the pointer, the
    /// release. Counts the frames that would make a sharp render.
    #[test]
    fn a_drag_makes_no_sharp_render_until_the_release_and_one_after_it() {
        let state = |rev: u64| -> DocState { (1, rev, (false, None, 0)) };
        // A sharp render of revision 10 is shown.
        let mut made = Some(state(10));
        let mut cleared = 0;
        // Press (the document does not change yet), then 30 frames that each move a layer.
        for (frame, rev) in (10..=40).enumerate() {
            match detail_gate(true, made, state(rev)) {
                DetailGate::Go => {
                    assert_eq!(frame, 0, "only the press frame keeps the render in step");
                    made = Some(state(rev));
                }
                DetailGate::HoldAndClear => {
                    cleared += 1;
                    made = None;
                }
                DetailGate::Hold => {}
            }
        }
        assert_eq!(
            cleared, 1,
            "the old render is dropped once, at the first change"
        );
        // Release: the commit makes one more revision; one render follows.
        let mut renders = 0;
        for rev in [41, 41, 41] {
            if detail_gate(false, made, state(rev)) == DetailGate::Go && made != Some(state(rev)) {
                renders += 1;
                made = Some(state(rev));
            }
        }
        assert_eq!(renders, 1);
    }

    #[test]
    fn a_gesture_that_leaves_the_document_alone_keeps_the_render() {
        let s: DocState = (3, 7, (false, None, 0));
        assert_eq!(detail_gate(true, Some(s), s), DetailGate::Go);
        assert_eq!(detail_gate(false, None, s), DetailGate::Go);
        assert_eq!(detail_gate(true, None, s), DetailGate::Hold);
        let other: DocState = (4, 7, (false, None, 0));
        assert_eq!(detail_gate(true, Some(s), other), DetailGate::HoldAndClear);
    }

    /// A drag composes every frame that changes the document; the release composes the full
    /// picture once even when the last drag frame already had the final revision; at rest
    /// nothing is composed again.
    #[test]
    fn the_release_of_a_drag_always_ends_on_a_full_compose() {
        use super::compose_needed;
        // (same picture as last composed, last compose was a gesture frame, gesture now)
        assert!(compose_needed(false, false, true), "the first drag frame");
        assert!(
            !compose_needed(true, true, true),
            "a still pointer during the drag"
        );
        assert!(
            compose_needed(true, true, false),
            "the release, revision unchanged"
        );
        assert!(
            compose_needed(false, true, false),
            "the release with the commit"
        );
        assert!(!compose_needed(true, false, false), "at rest");
        assert!(
            !compose_needed(true, false, true),
            "a drag frame after a full compose"
        );
    }
}
