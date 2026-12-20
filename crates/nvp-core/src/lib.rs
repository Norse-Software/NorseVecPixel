//! The core: document model, layer tree, pixel tiles, units, blend modes and undo/redo.
//!
//! Rule: this crate knows nothing about the GPU, the UI, file formats or AI (only the plain
//! atomic file writing of `atomicfile`, shared by every writer).
//! Everything else depends on it, never the other way around.

pub mod adjust;
pub mod anim;
pub mod artboards;
pub mod atomicfile;
pub mod base64;
pub mod blend;
pub mod blendif;
pub mod channels;
pub mod colour;
pub mod colourbook;
pub mod comps;
pub mod datamerge;
pub mod depth;
pub mod develop;
pub mod document;
pub mod edges;
pub mod effects;
pub mod export;
pub mod fields;
pub mod fill;
pub mod filter;
pub mod flare;
pub mod frame;
pub mod frame_commands;
pub mod fxlib;
pub mod gradient_presets;
pub mod guides;
pub mod history;
pub mod imageframe;
pub mod imposition;
pub mod lab;
pub mod layer;
pub mod links;
pub mod livegroup;
pub mod lut3d;
pub mod macros;
pub mod mask;
pub mod maskshape;
pub mod meme;
pub mod overrides;
pub mod paintroom;
pub mod palette;
pub mod particles;
pub mod passthrough;
pub mod pathbrush;
pub mod pathbuilder;
pub mod pixels;
pub mod recolour;
pub mod resampler;
pub mod rig;
pub mod scene;
pub mod selection;
pub mod sharp;
pub mod smart;
pub mod snapshots;
pub mod space3d;
pub mod strokeopts;
pub mod styles;
pub mod symbol_commands;
pub mod symbols;
pub mod table;
pub mod tablecalc;
pub mod tablesort;
pub mod tablesplit;
pub mod tablestyle;
pub mod template;
pub mod text;
pub mod textanim;
pub mod textpath;
pub mod transform;
pub mod typeset;
pub mod units;
pub mod vector;
pub mod warp;
pub mod warppreset;
pub mod wrap;

pub use adjust::Adjustment;
pub use artboards::{Artboard, MAX_ARTBOARDS};
pub use artboards::{MAX_SECTION_START, NumStyle, PageSection};
pub use blend::BlendMode;
pub use blendif::BlendIf;
pub use channels::{CalcOp, Channel, MAX_CHANNELS, SetChannels, Spot, calculate};
pub use colour::{BlendSpace, ColorMode, ColorSetup, IccData, Intent, SetColour};
pub use colourbook::{ColourBook, ColourGroup, GlobalColour, SetColourBook, SpotInk};
pub use comps::{Comp, CompExtras, CompLayer, MAX_COMPS, SetComps};
pub use datamerge::{DataSource, placeholders, substitute};
pub use depth::ConvertDepth;
pub use develop::DevelopSource;
pub use document::{Clip, Contents, DocError, Document, Page, Removed};
pub use effects::{LayerEffects, OuterGlow, SLOTS as EFFECT_SLOTS, SetEffects};
pub use export::{ExportPreset, ExportSetup, OutFormat, SetExportSetup, Slice, clean_name};
pub use fields::{
    DocInfo, FieldValues, Footnote, Heading, IndexEntry, IndexSettings, MAX_INDEX_TERMS,
    MAX_INFO_CHARS, MAX_NOTE_BYTES, MAX_TOC_LEVEL, MAX_TOC_STYLES, MAX_VARIABLES, SetFacing,
    SetInfo, TocSettings, civil_date, clean_var_name, field_tokens, find_term, page_list,
    paragraph_ranges, superscript,
};
pub use fill::{AddFillLayer, FillData, GradientShape, PatternImage, PatternSource, SetFill, Stop};
pub use filter::Filter;
pub use flare::{FlareElement, FlareKind, LensFlare};
pub use frame::{
    FrameData, MAX_COLUMNS, MAX_FIT_LINES, MAX_FIT_SIZE, MAX_FRAME, MIN_FIT_SIZE, MIN_FRAME,
    TextFit, VAlign,
};
pub use frame_commands::ReframeStories;
pub use fxlib::{Fx, FxKind};
pub use guides::{Guide, MAX_GUIDES};
pub use history::{
    AddAdjustmentLayer, AddFilterLayer, AddLayer, AddTextLayer, AddVectorLayer, ApplyMask,
    BakeTransform, Batch, CombineShapes, Command, CropCanvas, DuplicateLayer, GroupLayers,
    GrowCanvas, History, LayerCrop, MaskStroke, MoveLayer, PaintStroke, PasteLayers, PlaceImage,
    RemoveLayer, RenameLayer, SetAdjustment, SetArtboards, SetBlendIf, SetBlendMode, SetClipped,
    SetFillOpacity, SetFilter, SetGroupMode, SetGuides, SetLocked, SetMask, SetMaskEnabled,
    SetOpacity, SetSelection, SetTag, SetText, SetTransform, SetVector, SetVisible, TextToShape,
    UngroupLayer,
};
pub use imageframe::{
    AddImageFrame, FrameShape, ImageFrameData, MAX_IMAGE_FRAME, MAX_ZOOM, MIN_IMAGE_FRAME,
    MIN_ZOOM, PictureFit, SetImageFrame,
};
pub use imposition::{ImposeKind, Imposition, SheetSide, booklet_sheets, impose};
pub use layer::{Layer, LayerId, LayerKind, TAG_NAMES};
pub use links::{Link, SetLink, clean_link};
pub use livegroup::{GroupMode, MAX_STACK};
pub use lut3d::Lut3d;
pub use macros::{LayerTarget, Macro, MacroStep, ReplaceDocument, ResizeTo};
pub use mask::{LayerMask, MaskRecorder};
pub use maskshape::{MaskShape, MatteMode, SetMaskShape, SetMatte};
pub use meme::{BoxRole, CaptionStyle, MemeBox, MemeManifest, MemeSlot, StyleAlign};
pub use overrides::{InstanceOverride, SetOverrides};
pub use paintroom::ExtendLayer;
pub use palette::{Palette, PaletteError, SetPalette};
pub use passthrough::DrawStep;
pub use pathbrush::{PathBrush, StampShape};
pub use pathbuilder::PathBuilder;
pub use pixels::{
    Depth, StrokeRecorder, TILE_SIZE, Tile, TileKey, TiledImage, decode8, encode8, preview_of,
    srgb_decode, srgb_encode,
};
pub use resampler::Resampler;
pub use rig::{Bone, Ik, Puppet, PuppetPin, SetBone, SetPuppet, Skin};
pub use scene::{
    SceneSetup, SceneView, SetWorkingSpace, ViewSettings, ViewTransform, WorkingSpace,
};
pub use selection::{SelectOp, TiledMask};
pub use smart::{
    AddSmartLayer, MAX_SMART_DEPTH, MAX_SMART_SIDE, RasteriseSmart, SetSmart, SmartObject,
    SmartSource,
};
pub use snapshots::{MAX_SNAPSHOTS, MAX_THUMB, RestoreSnapshot, Snapshot, Thumb};
pub use space3d::{Camera, Homography, LayerSpace, Light, LightKind, MotionBlur, Pose3, SetSpace};
pub use strokeopts::{
    Arrow, ArrowPlace, ArrowShape, ProfilePreset, StrokeAlign, StrokeOpts, Trim, WidthProfile,
};
pub use styles::{CharStyle, MAX_STYLES, ParaStyle, SetStyles, StyleSheet};
pub use symbol_commands::{
    AdoptSymbol, DeleteSymbol, DetachInstance, MakeSymbol, PlaceInstance, RenameSymbol, SyncSymbol,
};
pub use symbols::Symbol;
pub use table::{AddTable, Cell, MAX_TABLE_COLS, MAX_TABLE_ROWS, SetTable, TableData};
pub use tablecalc::CalcError;
pub use tablesort::SortError;
pub use tablestyle::TableStyle;
pub use text::{
    AUTO_NAME_CHARS, DropCap, Feature, ListFormat, ListKind, MAX_FEATURES, MAX_LIST_LEVEL,
    MAX_SPANS, MAX_TABS, MAX_TEXT_CHARS, ParaFormat, SpanStyle, TabKind, TabStop, TabStops,
    TextAlign, TextData, TextOutline, TextShadow, TextSpan, merge_features, text_layer_name,
};
pub use textanim::{SelShape, SelUnits, TextAnimator};
pub use textpath::{PathAlign, PathSide, TextPathSpec, TextShape};
pub use transform::{Rect, Transform};
pub use typeset::{BaselineGrid, HyphenOpts, Lang, LastLine, ParaExtra, ParaRule};
pub use units::Unit;
pub use vector::{
    Extra, ExtraKind, FillRule, GradientStop, LineCap, LineJoin, MAX_EXTRAS, MAX_NODES, MAX_REPEAT,
    MAX_SUBPATHS, Node, Paint, PatternPaint, RadialWarp, Repeater, Spread, StrokeStyle, SubPath,
    VectorData, edge_runs, has_hidden_edges, reverse_nodes,
};
pub use warp::{BakeWarp, MAX_MESH, MAX_WARP_SIDE, MIN_MESH, SetWarp, Shown, Warp, WarpKind};
pub use warppreset::{PRESET_GRID, WarpPreset, WarpSpec};
pub use wrap::{MAX_WRAP_MARGIN, SetWrap, TextWrap};
