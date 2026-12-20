//! Pixel algorithms working on the tiled images of `nvp-core`: the brush engine and the
//! CPU reference compositor. The CPU compositor is the ground truth that the GPU path
//! in `nvp-gpu` is verified against.

pub mod brush;
pub mod brushfx;
pub mod clone;
pub mod composite;
/// The full-canvas compositor, kept as the answer key of `composite` (tests, timing).
#[doc(hidden)]
pub mod composite_reference;
pub mod cutout;
pub mod dehaze;
pub mod fill;
pub mod filter;
pub mod flare;
pub mod fxlib;
pub mod graphcut;
pub mod guided;
pub mod histogram;
pub mod imageframe;
pub mod liquify;
pub mod local_tone;
pub mod matting;
pub mod merge;
pub mod mixer;
pub mod par;
pub mod patch;
pub mod pattern;
pub mod pixelperfect;
pub mod priority;
pub mod puppet;
pub mod quantise;
pub mod quickselect;
pub mod resample;
pub mod retouch;
pub mod select;
pub mod selecttools;
pub mod smart;
pub mod space;
pub mod spotheal;
pub mod stabilise;
pub mod stack;
pub mod sticker;
pub mod stroke;
pub mod symmetry;
pub mod warp;

pub use brush::{
    Brush, BrushStyle, MAX_TIP_SIDE, Tip, stamp, stamp_mask, stamp_mask_with, stamp_with,
};
pub use brushfx::{
    BrushTexture, DualBrush, DualMode, MAX_TEXTURE_SIDE, StrokeBuffer, TextureMode, TexturePattern,
};
pub use clone::{CloneMode, clone_dab};
pub use liquify::{DisplacementMap, LiquifyMode};
pub use mixer::{MixState, Mixer};
pub use patch::{PatchParams, patch_fill, patch_selection};
pub use retouch::{Carry, Range as RetouchRange, Retouch, RetouchTool, retouch_dab};
pub use spotheal::{best_offset, spot_heal_dab};
pub use stabilise::{StabMode, Stabiliser};
pub use stroke::{Dab, StrokePath};
pub use symmetry::{SymMode, Symmetry};
pub mod fill_layer;
pub use composite::{
    Watch, bake_mask_transform, bake_transform, bake_transform_in, bake_transform_with,
    bake_transform_with_in, composite_document, composite_document_watched, composite_layers,
};
pub use fill::fill_mask;
pub use fill_layer::fill_pixels;
pub use filter::{apply_filter, apply_filter_hdr, filter_pixels};
pub use histogram::Histogram;
pub use imageframe::{ViewFrame, render_image_frame, render_image_frame_in_view};
pub use par::{default_threads, set_threads};
pub use pixelperfect::PixelPerfect;
pub use priority::lower_this_thread as lower_thread_priority;
pub use quantise::{Dither, median_cut, quantise_image, quantise_pixels};
pub use resample::{
    crop_resize, crop_resize_in, crop_resize_with, crop_scale, crop_scale_in, flatten_on,
    flatten_on_in,
};
pub use select::{feather, grow_shrink, lasso, magic_wand, outline};
pub use selecttools::warp_mask;
pub use selecttools::{
    HueBand, RangeTarget, RefineParams, Tone, alpha_mask, border, colour_range, mask_from_fn,
    refine_selection, select_by_tone, selection_matrix, simplify_loop, trace_outline,
    transform_mask,
};
pub use smart::{
    content_rect as smart_content_rect, document_of_layers, smart_from_layers,
    smart_from_layers_trimmed, smart_object, smart_picture,
};
pub use stack::stack_combine;
pub use warp::{
    Display, display_image, render_warp, render_warp_masked, set_preview as set_warp_preview,
};
