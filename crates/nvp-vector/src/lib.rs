//! Vector graphics: shapes made of Bezier paths, drawn to pixels with exact-area
//! edges (vello_cpu) and `tiny-skia` paints.
//!
//! The record that describes a shape (`nvp_core::VectorData`) lives in the core; this crate
//! makes shapes (rectangle, ellipse, polygon, star ...), measures them, draws them, finds what
//! is under a point, and writes their outline as SVG path data.

mod arrange;
mod blend;
mod boolean;
mod builder;
mod coverage;
mod distort;
mod edit;
mod geometry;
mod knife;
mod maskraster;
mod nodeops;
mod pathfinder;
mod render;
mod repeat;
mod shapes;

pub use arrange::{
    AlongOptions, ArrangeError, FillArea, FillEdge, FillOptions, FillResult,
    Layout as ArrangeLayout, MAX_SLOTS as MAX_ARRANGE_SLOTS, Polyline, Rng as SeededRng, Slot,
    Spacing, along as arrange_along, along_sized as arrange_along_sized, fill as arrange_fill,
    shuffled,
};
pub use blend::{BlendError, MAX_STEPS as MAX_BLEND_STEPS, Pairing, blend_shapes, lerp_paint};
pub use boolean::{BoolError, BoolOp, combine};
pub use builder::{Region, arrangement, build as build_regions, region_at, union_regions};
pub use coverage::Backend as RasterBackend;
pub use distort::{DistortOpts, distort_data, distort_paths, local_affine};
pub use edit::{
    fit_curve, round_all_corners, round_corner, smooth_points, smooth_polyline,
    variable_width_outline,
};
pub use geometry::{Flat, bounds, contains, distance_to_outline, flatten, path_data};
pub use knife::{
    CutError, cut_path_by_line, cut_shape, line_crossings, point_on, scissor_shape, split_islands,
    split_path_at,
};
pub use maskraster::mask_of_shape;
pub use nodeops::{
    Align, AverageAxis, NodeKind, NodeRef, OffsetJoin, PathOp, SimplifyPreset, align_nodes,
    apply_op, average_nodes, break_at, delete_nodes, distribute_nodes, expand_stroke, join_paths,
    move_nodes, offset_open_side, offset_path, reverse_path, selected_segments, set_edges_hidden,
    set_node_kind, simplify_path, simplify_path_with, smooth_handles,
};
pub use nvp_core::PathBuilder;
pub use pathfinder::{Pathfinder, Piece, contour, pathfinder};
pub use render::{Rendered, VectorError, pixel_bounds, render, render_with};
pub use repeat::{
    MAX_COPIES as MAX_REPEAT_COPIES, Repeat, RepeatError, transforms as repeat_transforms,
};
pub use shapes::{ellipse, line, polygon, rectangle, rounded_rectangle, star};
