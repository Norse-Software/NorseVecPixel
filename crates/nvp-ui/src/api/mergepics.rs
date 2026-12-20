//! Merging pictures, called by name: HDR merge, focus stack, image stack, panorama and
//! auto-align (see `mergepics.rs`). The work runs in the background; the answer comes when it is
//! done.

use serde_json::json;

use super::value::Finish;
use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;
use crate::mergepics::{Method, Options, run};
use nvp_core::LayerId;
use nvp_raster::merge::focus::FocusMethod;
use nvp_raster::merge::pano::{PanoBlend, Projection};
use nvp_raster::merge::stats::StackMode;

const LAYERS: Param = Param::req(
    "layers",
    Ty::Layers,
    "The pictures, as layers (their own pixels are used: the layer's transform and mask are not \
     applied). At least 2; the order given is kept (exposure_ev follows it).",
);
const ALIGN: Param = Param::opt(
    "align",
    Ty::Bool,
    "Align the pictures to the middle one first (shift, small turn, small scale change).",
);

const REAL_SIZE: Param = Param::opt(
    "real_size",
    Ty::Bool,
    "Keep the result at its real pixel size (default false: a result larger than the page is \
     scaled down to fit). The layer may then reach beyond the canvas.",
);
const GROW_CANVAS: Param = Param::opt(
    "grow_canvas",
    Ty::Bool,
    "With real_size: grow the canvas (right and down) when the result is larger than it \
     (default false).",
);

pub static SPECS: &[Spec] = &[
    Spec {
        name: "merge_hdr",
        group: Group::Edit,
        summary: "Merge exposure brackets into one 32-bit HDR layer.",
        help: "Pictures of one scene at different exposures (same pixel size). The exposure \
               ratios are estimated from the pictures unless exposure_ev gives them in stops \
               (one number per layer, any zero point). The result is linear radiance scaled so \
               the middle exposure keeps its values; pixels are weighted by how well exposed \
               they are and, with three or more pictures, samples that disagree (a moving \
               object) are rejected (ghost_removal 0 = off, 1 = usual, up to 4 = strict). \
               convert_to_float (default true) converts a non-32-bit document to 32 bits per \
               channel in the same undo step, otherwise highlights above white are clipped. The \
               pictures are taken as linear light after the sRGB decode (no camera response \
               curve). Runs in the background and answers when done; the result is a new layer \
               above the top source layer, one undo step, the sources stay. A refusal says why \
               (too few pictures, different sizes, exposures that cannot be estimated ...). \
               Memory use is about 16 bytes per pixel and picture; limits are 100 megapixels per \
               picture and 250 megapixels in all. Returns the layer, the exposures found \
               (exposures_ev), the reference layer and the number of rejected samples. \
               Tone-map afterwards with an exposure or curves adjustment.",
        params: &[
            LAYERS,
            ALIGN,
            REAL_SIZE,
            GROW_CANVAS,
            Param::opt(
                "exposure_ev",
                Ty::Numbers,
                "Exposure of each layer in stops (+1 = twice the light), same order as layers.",
            ),
            Param::opt(
                "ghost_removal",
                Ty::Num { min: 0.0, max: 4.0 },
                "How strictly disagreeing samples are rejected (default 1, 0 = off).",
            ),
            Param::opt(
                "convert_to_float",
                Ty::Bool,
                "Convert the document to 32 bits per channel (default true).",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: merge_hdr,
    },
    Spec {
        name: "merge_focus_stack",
        group: Group::Edit,
        summary: "Merge pictures focused at different depths into one sharp everywhere.",
        help: "Per-pixel sharpness (windowed Laplacian energy) decides how much each picture \
               counts; the pictures are blended band by band (method pyramid, best quality) or \
               averaged by weight (weighted, fast). align (default true) first lines up the \
               pictures (focus breathing and hand shake). With as_layers the aligned pictures \
               come as a group of layers, each with a mask, instead of one blended layer: \
               painting them bottom to top reproduces the result and the masks can be edited. \
               Runs in the background and answers when done; one undo step; the sources stay. \
               Returns the layer (or the group).",
        params: &[
            LAYERS,
            ALIGN,
            REAL_SIZE,
            GROW_CANVAS,
            Param::opt(
                "radius",
                Ty::Int { min: 1, max: 32 },
                "Half the size of the window the sharpness is averaged over (default 4).",
            ),
            Param::opt(
                "selectivity",
                Ty::Num { min: 1.0, max: 8.0 },
                "How strongly the sharpest picture wins (default 3).",
            ),
            Param::opt(
                "method",
                Ty::Enum(&["pyramid", "weighted"]),
                "Blend band by band (default) or by plain weighted average.",
            ),
            Param::opt(
                "as_layers",
                Ty::Bool,
                "Keep the aligned pictures as masked layers in a group.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: merge_focus_stack,
    },
    Spec {
        name: "merge_image_stack",
        group: Group::Edit,
        summary: "Reduce many pictures of one scene to one: sigma-clipped mean, median, max ...",
        help: "mode: sigma_clip (default: the mean without samples further than kappa standard \
               deviations, repeated `iterations` times; removes passers-by, hot pixels and \
               satellite trails while averaging noise down), mean, median, max (star trails), \
               min, range, sum, stddev or tone_blend (the live group statistics, the same code). \
               2 to 32 pictures of the same pixel size. Runs in the background and answers when \
               done; the result is a new layer above the top source layer, one undo step, the \
               sources stay.",
        params: &[
            LAYERS,
            ALIGN,
            REAL_SIZE,
            GROW_CANVAS,
            Param::opt(
                "mode",
                Ty::Enum(&[
                    "sigma_clip",
                    "mean",
                    "median",
                    "max",
                    "min",
                    "range",
                    "sum",
                    "stddev",
                    "tone_blend",
                ]),
                "The statistic (default sigma_clip).",
            ),
            Param::opt(
                "kappa",
                Ty::Num { min: 0.5, max: 5.0 },
                "sigma_clip: how many standard deviations a sample may differ (default 2).",
            ),
            Param::opt(
                "iterations",
                Ty::Int { min: 1, max: 10 },
                "sigma_clip: passes (default 3).",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: merge_image_stack,
    },
    Spec {
        name: "merge_panorama",
        group: Group::Edit,
        summary: "Stitch overlapping pictures into a panorama.",
        help: "Finds matching points between every pair (corners + patch descriptors), fits \
               homographies with RANSAC, places the pictures from a spanning tree around the \
               middle one and blends them. projection: cylindrical (default; the focal length \
               is worked out from the pictures unless focal_px is given) or planar (flat; \
               edges of wide panoramas stretch). blend: multiband (default) or feather. \
               exposure_compensation evens out brightness between pictures. Up to 12 pictures \
               of any size, overlapping by about a third. No bundle adjustment: long chains may \
               drift. The result is reduced if it would exceed max_side or the memory limit. \
               Runs in the background and answers when done; the result is a new layer above \
               the top source, one undo step; the sources stay. Returns the layer, its size, \
               the links found (with inlier counts), the focal length and the gains.",
        params: &[
            LAYERS,
            REAL_SIZE,
            GROW_CANVAS,
            Param::opt(
                "projection",
                Ty::Enum(&["cylindrical", "planar"]),
                "Cylindrical (default) or flat.",
            ),
            Param::opt(
                "blend",
                Ty::Enum(&["multiband", "feather"]),
                "How the pictures are joined (default multiband).",
            ),
            Param::opt(
                "exposure_compensation",
                Ty::Bool,
                "Even out exposure between pictures (default true).",
            ),
            Param::opt(
                "max_side",
                Ty::Int {
                    min: 64,
                    max: 30000,
                },
                "Longest side of the result in pixels (default 12000).",
            ),
            Param::opt(
                "focal_px",
                Ty::Num {
                    min: 10.0,
                    max: 100_000.0,
                },
                "The focal length of the pictures in pixels, when known (cylindrical).",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: merge_panorama,
    },
    Spec {
        name: "layer_auto_align",
        group: Group::Edit,
        summary: "Move, turn and scale layers so they line up with the middle one.",
        help: "Non-destructive: only the layers' transforms change (one undo step); the middle \
               layer of the list is the reference. Same pixel size and the same group for all. \
               Copes with shifts of a good part of the picture, turns up to about 8 degrees and \
               scale changes of a few per cent. Refuses pictures that share too little. \
               Returns, per layer, the shift, turn (degrees), scale and the correlation score. \
               Runs in the background and answers when done.",
        params: &[LAYERS],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: layer_auto_align,
    },
];

fn launch(ui: &mut Ui, ids: Vec<LayerId>, opts: Options) -> Result<Out, ApiError> {
    for (i, id) in ids.iter().enumerate() {
        if ids[..i].contains(id) {
            return Err(ApiError::new("a layer is listed twice"));
        }
    }
    ui.settle();
    let imgs = ui.pic_inputs(&ids, opts.method).map_err(ApiError::new)?;
    Ok(Out::later_watched(move |watch| -> Finish {
        let res = run(imgs, &opts, watch);
        Box::new(move |ui: &mut Ui| {
            let out = res.map_err(|e| ApiError::new(e.to_string()))?;
            let mut applied = None;
            ui.api_run(|ui| match ui.apply_merge(&ids, &opts, out) {
                Ok(a) => applied = Some(a),
                Err(e) => ui.message = Some(e),
            })?;
            let a = applied.ok_or_else(|| ApiError::new("nothing was made"))?;
            let mut v = a.details;
            if let Some(o) = v.as_object_mut() {
                o.insert("message".into(), json!(a.text));
            }
            Ok(Out::json(v))
        })
    }))
}

fn base(ui: &Ui, a: &Args, method: Method) -> Result<(Vec<LayerId>, Options), ApiError> {
    let ids = a.layers(ui, "layers")?;
    let o = Options {
        method,
        real_size: a.flag("real_size").unwrap_or(false),
        grow_canvas: a.flag("grow_canvas").unwrap_or(false),
        ..Options::default()
    };
    Ok((ids, o))
}

fn merge_hdr(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let (ids, mut o) = base(ui, a, Method::Hdr)?;
    o.hdr.align = a.flag("align").unwrap_or(false);
    if let Some(ev) = a.numbers("exposure_ev") {
        o.hdr.exposure_ev = Some(ev.into_iter().map(|v| v as f32).collect());
    }
    if let Some(g) = a.num("ghost_removal") {
        o.hdr.ghost_removal = g as f32;
    }
    o.hdr_float = a.flag("convert_to_float").unwrap_or(true);
    launch(ui, ids, o)
}

fn merge_focus_stack(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let (ids, mut o) = base(ui, a, Method::Focus)?;
    o.focus.align = a.flag("align").unwrap_or(true);
    if let Some(r) = a.int("radius") {
        o.focus.radius = r as usize;
    }
    if let Some(s) = a.num("selectivity") {
        o.focus.selectivity = s as f32;
    }
    o.focus.method = match a.text("method") {
        Some("weighted") => FocusMethod::Weighted,
        _ => FocusMethod::Pyramid,
    };
    o.focus_layers = a.flag("as_layers").unwrap_or(false);
    o.focus.keep_layers = o.focus_layers;
    launch(ui, ids, o)
}

fn merge_image_stack(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let (ids, mut o) = base(ui, a, Method::Stack)?;
    o.stack.align = a.flag("align").unwrap_or(false);
    let code = a.text("mode").unwrap_or("sigma_clip");
    let mut mode =
        StackMode::from_code(code).ok_or_else(|| ApiError::new(format!("unknown mode {code}")))?;
    if let StackMode::SigmaClip { kappa, iterations } = &mut mode {
        if let Some(k) = a.num("kappa") {
            *kappa = k as f32;
        }
        if let Some(i) = a.int("iterations") {
            *iterations = i as u32;
        }
    }
    o.stack.mode = mode;
    launch(ui, ids, o)
}

fn merge_panorama(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let (ids, mut o) = base(ui, a, Method::Panorama)?;
    o.pano.projection = match a.text("projection") {
        Some("planar") => Projection::Planar,
        _ => Projection::Cylindrical,
    };
    o.pano.blend = match a.text("blend") {
        Some("feather") => PanoBlend::Feather,
        _ => PanoBlend::Multiband,
    };
    o.pano.exposure_compensation = a.flag("exposure_compensation").unwrap_or(true);
    if let Some(m) = a.int("max_side") {
        o.pano.max_side = m as usize;
    }
    o.pano.focal_px = a.num("focal_px").map(|f| f as f32);
    launch(ui, ids, o)
}

fn layer_auto_align(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let (ids, o) = base(ui, a, Method::Align)?;
    launch(ui, ids, o)
}
