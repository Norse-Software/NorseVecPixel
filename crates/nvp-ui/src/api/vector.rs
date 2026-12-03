//! Vector shapes: the simple shapes, paths from points, SVG drawings, and changing the look of
//! a shape.

use nvp_core::vector::{LineCap, LineJoin, Node, Paint, StrokeStyle, SubPath, VectorData};
use nvp_core::{AddLayer, Batch, Command, LayerId, LayerKind, SetVector};
use serde_json::json;

use super::value::parse_color;
use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;

const KINDS: &[&str] = &[
    "rectangle",
    "rounded_rectangle",
    "ellipse",
    "polygon",
    "star",
    "line",
    "path",
];

const ARROWS: &[&str] = &[
    "none", "triangle", "open", "circle", "square", "diamond", "bar",
];

pub(super) const LOOK: [Param; 13] = [
    Param::opt(
        "fill",
        Ty::Str,
        "A colour (#rrggbb or #rrggbbaa) or \"none\".",
    ),
    Param::opt("stroke", Ty::Str, "The outline colour, or \"none\"."),
    Param::opt(
        "stroke_width",
        Ty::Num {
            min: 0.1,
            max: 2000.0,
        },
        "Outline width in pixels.",
    ),
    Param::opt(
        "cap",
        Ty::Enum(&["butt", "round", "square"]),
        "How an open line ends.",
    ),
    Param::opt(
        "join",
        Ty::Enum(&["miter", "round", "bevel"]),
        "How corners of the outline look.",
    ),
    Param::opt(
        "even_odd",
        Ty::Bool,
        "Fill rule: true leaves holes where paths overlap an even number of times.",
    ),
    Param::opt(
        "stroke_align",
        Ty::Enum(&["centre", "inside", "outside"]),
        "Where the outline lies in relation to the shape's edge (default centre).",
    ),
    Param::opt(
        "arrow_start",
        Ty::Enum(ARROWS),
        "An arrowhead at the start of open paths, or none.",
    ),
    Param::opt(
        "arrow_end",
        Ty::Enum(ARROWS),
        "An arrowhead at the end of open paths, or none.",
    ),
    Param::opt(
        "arrow_scale",
        Ty::Num {
            min: 0.1,
            max: 10.0,
        },
        "Size of the arrowheads given in this call, relative to the line width (default 1).",
    ),
    Param::opt(
        "arrow_place",
        Ty::Enum(&["tip", "base", "centre"]),
        "tip: the tip of the head is at the end of the path (default). base: the head starts at \
         the end and points beyond it. centre: the middle of the head is on the end (a dot on \
         the end point).",
    ),
    Param::opt(
        "width_profile",
        Ty::Enum(&[
            "none",
            "taper_both",
            "taper_start",
            "taper_end",
            "bulge",
            "pressure",
            "wave",
        ]),
        "The line gets thinner or thicker along the path (a closed path wraps round). none = an \
         even line. A width profile replaces a path brush.",
    ),
    Param::opt(
        "width_profile_points",
        Ty::Numbers,
        "A custom width profile as position, factor pairs: [0, 0.2, 0.5, 1.5, 1, 0.2]. Position \
         0..1 along the path, factor 0..4 times the stroke width; 2 to 16 points, smoothly \
         joined. Wins over width_profile.",
    ),
];

const PATTERN: [Param; 10] = [
    Param::opt(
        "fill_pattern",
        Ty::Str,
        "Fill with a repeating pattern: stripes, checks, dots or grid (two colours), \
         \"library:<name>\" for a picture of the pattern library, or \"none\" to go back to a \
         solid colour.",
    ),
    Param::opt(
        "stroke_pattern",
        Ty::Str,
        "The same for the outline (needs an outline).",
    ),
    Param::opt(
        "pattern_target",
        Ty::Enum(&["fill", "stroke", "both"]),
        "Which pattern the pattern_* settings change (default fill).",
    ),
    Param::opt(
        "pattern_color_a",
        Ty::Color,
        "Built-in pattern: the first colour (default black).",
    ),
    Param::opt(
        "pattern_color_b",
        Ty::Color,
        "Built-in pattern: the second colour (default white).",
    ),
    Param::opt(
        "pattern_scale",
        Ty::Num {
            min: 0.05,
            max: 1000.0,
        },
        "Built-in: the length of one repeat (2 to 1000). Picture: the enlargement (0.05 to 16).",
    ),
    Param::opt(
        "pattern_angle",
        Ty::Num {
            min: -360.0,
            max: 360.0,
        },
        "Degrees.",
    ),
    Param::opt(
        "pattern_offset_x",
        Ty::Num {
            min: -1e6,
            max: 1e6,
        },
        "Moves the pattern (shape units).",
    ),
    Param::opt(
        "pattern_offset_y",
        Ty::Num {
            min: -1e6,
            max: 1e6,
        },
        "Moves the pattern (shape units).",
    ),
    Param::opt(
        "pattern_opacity",
        Ty::Num { min: 0.0, max: 1.0 },
        "How strongly the pattern shows, 0 to 1.",
    ),
];

const OVERPRINT: Param = Param::opt(
    "overprint",
    Ty::Bool,
    "Print the shape's inks over what is below instead of knocking them out (PDF overprint; \
     only a CMYK or spot-colour PDF shows it).",
);

macro_rules! cat {
    ($first:expr $(, $rest:expr)*) => {{
        const FIRST: &[Param] = &$first;
        const N: usize = FIRST.len() $(+ $rest.len())*;
        const OUT: [Param; N] = {
            let mut out = [FIRST[0]; N];
            let mut i = 0;
            let mut k = 0;
            while k < FIRST.len() {
                out[i] = FIRST[k];
                i += 1;
                k += 1;
            }
            $(
                let mut k = 0;
                while k < $rest.len() {
                    out[i] = $rest[k];
                    i += 1;
                    k += 1;
                }
            )*
            out
        };
        &OUT as &[Param]
    }};
}

const SHAPE_ADD: &[Param] = cat!(
    [
        Param::req(
            "kind",
            Ty::Enum(KINDS),
            "The shape. path = a polygon or polyline through the points."
        ),
        Param::opt(
            "rect",
            Ty::Rect,
            "The box the shape fills (not for line and path)."
        ),
        Param::opt(
            "points",
            Ty::Numbers,
            "line: x0, y0, x1, y1. path: x, y pairs (at most 2000 points)."
        ),
        Param::opt(
            "closed",
            Ty::Bool,
            "path: join the last point to the first (default true)."
        ),
        Param::opt(
            "opacity",
            Ty::Num { min: 0.0, max: 1.0 },
            "Opacity of the whole shape layer, 0 to 1 (default 1). Layer opacity, so fill and \
             outline fade together; the colours' own alpha is separate."
        ),
        Param::opt(
            "nodes",
            Ty::Numbers,
            "path with curves (the Pen tool): six numbers per node, x, y, in_x, in_y, out_x, \
             out_y; a handle equal to its node is no handle. Used instead of points."
        ),
        Param::opt(
            "smooth",
            Ty::Num {
                min: 0.01,
                max: 1000.0
            },
            "path: fit smooth curves through the points within this many pixels (the Pencil \
             tool) instead of straight segments."
        ),
        Param::opt(
            "corner_radius",
            Ty::Num {
                min: 0.0,
                max: 100_000.0
            },
            "rounded_rectangle: default a fifth of the shorter side."
        ),
        Param::opt("sides", Ty::Int { min: 3, max: 100 }, "polygon: default 6."),
        Param::opt(
            "star_points",
            Ty::Int { min: 3, max: 100 },
            "star: default 5."
        ),
        Param::opt(
            "inner_ratio",
            Ty::Num {
                min: 0.05,
                max: 0.95
            },
            "star: inner radius as a fraction of the outer one, default 0.45."
        ),
        Param::opt(
            "rotation",
            Ty::Num {
                min: -360.0,
                max: 360.0
            },
            "polygon and star: degrees."
        ),
        Param::opt("name", Ty::Str, "Layer name."),
        Param::opt("parent", Ty::Layer, "A group to put it in.")
    ],
    LOOK,
    PATTERN,
    [OVERPRINT]
);
const SHAPE_SET: &[Param] = cat!(
    [Param::req("layer", Ty::Layer, "A shape layer.")],
    LOOK,
    PATTERN,
    [OVERPRINT]
);

pub static SPECS: &[Spec] = &[
    Spec {
        name: "shape_add",
        group: Group::Edit,
        summary: "Draw a vector shape (rectangle, ellipse, polygon, star, line or a path through points).",
        help: "A shape stays editable and razor sharp at any zoom. Without fill and stroke given \
               it is a solid blue shape; a line always gets a stroke. Returns its id.",
        params: SHAPE_ADD,
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: shape_add,
    },
    Spec {
        name: "shape_set",
        group: Group::Edit,
        summary: "Change the fill and outline of a shape layer.",
        help: "Only the settings you give change.",
        params: SHAPE_SET,
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: shape_set,
    },
    Spec {
        name: "layer_add_svg",
        group: Group::Edit,
        summary: "Draw an SVG image as editable shape layers (in a new group).",
        help: "Give the whole SVG text. Shapes, gradients, groups and text become layers. A \
               clip path or mask becomes a layer mask on a group, group opacity and blend mode \
               stay on the layer, plain groups stay groups, a Gaussian blur becomes a live blur \
               layer, a drop shadow or the usual glow a layer effect, a pattern fill a masked fill layer. Elements that cannot be kept \
               editable (other filters, pattern strokes, pictures) are drawn as a picture layer \
               each; the answer's notes say what. The drawing starts at its own 0,0 unless x \
               and y are given; scale resizes it. At most 5000 layers. Returns the group's id \
               and counts (shapes, masks, blurs, shadows, pattern_fills, pictures).",
        params: &[
            Param::req("svg", Ty::Str, "The SVG file's text."),
            Param::opt(
                "x",
                Ty::Num {
                    min: -1e6,
                    max: 1e6,
                },
                "Canvas x of the drawing's top-left corner, default 0.",
            ),
            Param::opt(
                "y",
                Ty::Num {
                    min: -1e6,
                    max: 1e6,
                },
                "Canvas y, default 0.",
            ),
            Param::opt(
                "scale",
                Ty::Num {
                    min: 0.01,
                    max: 100.0,
                },
                "Size factor, default 1.",
            ),
            Param::opt("name", Ty::Str, "Group name, default \"SVG\"."),
            Param::opt("parent", Ty::Layer, "A group to put it in."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: layer_add_svg,
    },
];

/// "none", or a colour.
fn paint_arg(a: &Args, name: &str) -> Result<Option<Option<[u8; 4]>>, ApiError> {
    match a.text(name) {
        None => Ok(None),
        Some(t) if t.trim().eq_ignore_ascii_case("none") => Ok(Some(None)),
        Some(t) => parse_color(t).map(|c| Some(Some(c))).ok_or_else(|| {
            ApiError::new(format!(
                "\"{name}\" must be a colour like #ff8800 or \"none\""
            ))
        }),
    }
}

pub(super) fn parent_arg(ui: &Ui, a: &Args) -> Result<Option<LayerId>, ApiError> {
    if !a.has("parent") {
        return Ok(None);
    }
    let g = a.layer(ui, "parent")?;
    if ui.doc.layer(g).is_some_and(|l| l.kind.is_container()) {
        Ok(Some(g))
    } else {
        Err(ApiError::new(format!("layer {} is not a group", g.0)))
    }
}

pub(super) fn pair_points(pts: &[f64]) -> Result<Vec<(f32, f32)>, ApiError> {
    if pts.len() < 4 || !pts.len().is_multiple_of(2) || pts.len() > 4000 {
        return Err(ApiError::new("\"points\" is x, y pairs: 2 to 2000 points"));
    }
    Ok(pts.chunks(2).map(|p| (p[0] as f32, p[1] as f32)).collect())
}

fn cap_of(s: &str) -> LineCap {
    match s {
        "round" => LineCap::Round,
        "square" => LineCap::Square,
        _ => LineCap::Butt,
    }
}

fn join_of(s: &str) -> LineJoin {
    match s {
        "round" => LineJoin::Round,
        "bevel" => LineJoin::Bevel,
        _ => LineJoin::Miter,
    }
}

/// Puts the look settings that were given onto `data`.
pub(super) fn apply_look(data: &mut VectorData, a: &Args) -> Result<(), ApiError> {
    if let Some(f) = paint_arg(a, "fill")? {
        data.fill = f.map(Paint::Solid);
    }
    let stroke = paint_arg(a, "stroke")?;
    let width = a.num("stroke_width").map(|w| w as f32);
    match stroke {
        Some(None) => data.stroke = None,
        Some(Some(c)) => {
            let w = width
                .or(data.stroke.as_ref().map(|s| s.width))
                .unwrap_or(4.0);
            let s = data.stroke.get_or_insert_with(|| StrokeStyle::solid(c, w));
            s.paint = Paint::Solid(c);
            s.width = w;
        }
        None => {
            if let (Some(w), Some(s)) = (width, data.stroke.as_mut()) {
                s.width = w;
            } else if width.is_some() {
                return Err(ApiError::new(
                    "the shape has no outline: give a stroke colour too",
                ));
            }
        }
    }
    if let Some(s) = data.stroke.as_mut() {
        if let Some(c) = a.text("cap") {
            s.cap = cap_of(c);
        }
        if let Some(j) = a.text("join") {
            s.join = join_of(j);
        }
    } else if a.has("cap") || a.has("join") {
        return Err(ApiError::new(
            "the shape has no outline: give a stroke colour too",
        ));
    }
    apply_stroke_options(data, a)?;
    if let Some(eo) = a.flag("even_odd") {
        data.fill_rule = if eo {
            nvp_core::vector::FillRule::EvenOdd
        } else {
            nvp_core::vector::FillRule::NonZero
        };
    }
    Ok(())
}

/// A pattern paint from the `*_pattern` setting, keeping the settings of `old` when it already is
/// a pattern of the same kind.
fn pattern_from(
    ui: &mut Ui,
    spec: &str,
    old: Option<&Paint>,
    stand_in: [u8; 4],
) -> Result<Paint, ApiError> {
    use nvp_core::fill::PatternSource;
    let spec = spec.trim();
    let colour = |c: [u8; 4]| [0, 1, 2].map(|i| f32::from(c[i]) / 255.0);
    let mut pp = match old {
        Some(Paint::Pattern(p)) => p.clone(),
        _ => nvp_core::PatternPaint::builtin(0, colour(stand_in), [1.0; 3], 16.0),
    };
    if let Some(name) = spec.strip_prefix("library:") {
        ui.patterns.ensure_loaded();
        let found = ui
            .patterns
            .items
            .iter()
            .find(|i| i.image.name.eq_ignore_ascii_case(name.trim()))
            .ok_or_else(|| {
                let names: Vec<&str> = ui.patterns.items.iter().map(|i| &*i.image.name).collect();
                ApiError::new(format!(
                    "no library pattern called \"{}\"; there are: {}",
                    name.trim(),
                    names.join(", ")
                ))
            })?;
        pp.source = PatternSource::Image(found.image.clone());
        pp.scale = 1.0;
    } else {
        let kind = match spec.to_ascii_lowercase().as_str() {
            "stripes" => 0,
            "checks" => 1,
            "dots" => 2,
            "grid" => 3,
            _ => {
                return Err(ApiError::new(
                    "a pattern is stripes, checks, dots, grid, library:<name> or none",
                ));
            }
        };
        match &mut pp.source {
            PatternSource::Builtin { kind: k, .. } => *k = kind,
            PatternSource::Image(_) => {
                pp.source = PatternSource::Builtin {
                    kind,
                    a: colour(stand_in),
                    b: [1.0; 3],
                };
                pp.scale = 16.0;
            }
        }
    }
    Ok(Paint::Pattern(pp))
}

/// The pattern settings that were given: choosing a pattern for the fill or the outline, then
/// the `pattern_*` numbers and colours for the targeted pattern(s).
fn apply_pattern(ui: &mut Ui, data: &mut VectorData, a: &Args) -> Result<(), ApiError> {
    if !PATTERN.iter().any(|p| a.has(p.name)) {
        return Ok(());
    }
    let stand_in = |p: &Option<Paint>| match p {
        Some(Paint::Solid(c)) => *c,
        _ => [0, 0, 0, 255],
    };
    if let Some(spec) = a.text("fill_pattern") {
        if spec.trim().eq_ignore_ascii_case("none") {
            if matches!(data.fill, Some(Paint::Pattern(_))) {
                data.fill = Some(Paint::Solid([128, 128, 128, 255]));
            }
        } else if data.fill.is_none() && !a.has("fill") {
            return Err(ApiError::new(
                "the shape has no fill: give a fill colour too (any colour, the pattern replaces it)",
            ));
        } else {
            let old = data.fill.clone();
            data.fill = Some(pattern_from(ui, spec, old.as_ref(), stand_in(&old))?);
            data.global_fill = None;
        }
    }
    if let Some(spec) = a.text("stroke_pattern") {
        let Some(s) = data.stroke.as_mut() else {
            return Err(ApiError::new(
                "the shape has no outline: give a stroke colour too",
            ));
        };
        if spec.trim().eq_ignore_ascii_case("none") {
            if matches!(s.paint, Paint::Pattern(_)) {
                s.paint = Paint::Solid([128, 128, 128, 255]);
            }
        } else {
            let old = Some(s.paint.clone());
            let p = pattern_from(ui, spec, old.as_ref(), stand_in(&old))?;
            if let Some(s) = data.stroke.as_mut() {
                s.paint = p;
            }
            data.global_stroke = None;
        }
    }
    let target = a.text("pattern_target").unwrap_or("fill");
    let mut patterns: Vec<&mut nvp_core::PatternPaint> = Vec::new();
    if matches!(target, "fill" | "both")
        && let Some(Paint::Pattern(p)) = data.fill.as_mut()
    {
        patterns.push(p);
    }
    if matches!(target, "stroke" | "both")
        && let Some(Paint::Pattern(p)) = data.stroke.as_mut().map(|s| &mut s.paint)
    {
        patterns.push(p);
    }
    let numbers = [
        "pattern_color_a",
        "pattern_color_b",
        "pattern_scale",
        "pattern_angle",
        "pattern_offset_x",
        "pattern_offset_y",
        "pattern_opacity",
    ];
    if patterns.is_empty() && numbers.iter().any(|k| a.has(k)) {
        return Err(ApiError::new(
            "the targeted fill or outline is not a pattern: set fill_pattern or stroke_pattern first",
        ));
    }
    let rgb = |c: [u8; 4]| [0, 1, 2].map(|i| f32::from(c[i]) / 255.0);
    for p in patterns {
        if let nvp_core::fill::PatternSource::Builtin { a: ca, b: cb, .. } = &mut p.source {
            if let Some(c) = a.color("pattern_color_a") {
                *ca = rgb(c);
            }
            if let Some(c) = a.color("pattern_color_b") {
                *cb = rgb(c);
            }
        } else if a.has("pattern_color_a") || a.has("pattern_color_b") {
            return Err(ApiError::new(
                "pattern colours only apply to the built-in patterns, not to library pictures",
            ));
        }
        if let Some(v) = a.num("pattern_scale") {
            p.scale = v as f32;
        }
        if let Some(v) = a.num("pattern_angle") {
            p.angle = v as f32;
        }
        if let Some(v) = a.num("pattern_offset_x") {
            p.offset.0 = v as f32;
        }
        if let Some(v) = a.num("pattern_offset_y") {
            p.offset.1 = v as f32;
        }
        if let Some(v) = a.num("pattern_opacity") {
            p.alpha = v as f32;
        }
        p.sanitize();
    }
    Ok(())
}

/// Alignment, arrowheads and the width profile.
fn apply_stroke_options(data: &mut VectorData, a: &Args) -> Result<(), ApiError> {
    let given = [
        "stroke_align",
        "arrow_start",
        "arrow_end",
        "arrow_scale",
        "arrow_place",
        "width_profile",
        "width_profile_points",
    ]
    .iter()
    .any(|k| a.has(k));
    if !given {
        return Ok(());
    }
    let Some(s) = data.stroke.as_mut() else {
        return Err(ApiError::new(
            "the shape has no outline: give a stroke colour too",
        ));
    };
    if let Some(al) = a.text("stroke_align") {
        s.opts.align = match al {
            "inside" => nvp_core::StrokeAlign::Inside,
            "outside" => nvp_core::StrokeAlign::Outside,
            _ => nvp_core::StrokeAlign::Centre,
        };
    }
    let scale = a.num("arrow_scale").map(|v| v as f32);
    let base = a
        .text("arrow_place")
        .map(|p| nvp_core::ArrowPlace::from_id(p).unwrap_or_default());
    for (key, slot) in [
        ("arrow_start", &mut s.opts.arrow_start),
        ("arrow_end", &mut s.opts.arrow_end),
    ] {
        match a.text(key) {
            Some("none") => *slot = None,
            Some(id) => {
                let shape = nvp_core::ArrowShape::from_id(id)
                    .ok_or_else(|| ApiError::new(format!("unknown arrow {id}")))?;
                let mut arrow = slot.unwrap_or(nvp_core::Arrow::new(shape));
                arrow.shape = shape;
                *slot = Some(arrow);
            }
            None => {}
        }
        if let Some(arrow) = slot.as_mut() {
            if let Some(sc) = scale {
                arrow.scale = sc;
            }
            if let Some(p) = base {
                arrow.place = p;
            }
        }
    }
    if let Some(w) = a.text("width_profile") {
        s.opts.profile = nvp_core::ProfilePreset::from_id(w).map(nvp_core::WidthProfile::preset);
    }
    if let Some(n) = a.numbers("width_profile_points") {
        if n.len() % 2 != 0 || n.len() < 4 || n.len() > 2 * nvp_core::strokeopts::MAX_PROFILE_POINTS
        {
            return Err(ApiError::new(
                "\"width_profile_points\" needs 2 to 16 position, factor pairs",
            ));
        }
        let mut p = nvp_core::WidthProfile {
            points: n.chunks(2).map(|c| (c[0] as f32, c[1] as f32)).collect(),
        };
        if !p.sanitize() {
            return Err(ApiError::new("the width profile needs at least two points"));
        }
        s.opts.profile = Some(p);
    }
    if s.opts.profile.is_some() {
        s.brush = None;
    }
    Ok(())
}

fn paths_of(a: &Args, kind: &str) -> Result<Vec<SubPath>, ApiError> {
    let boxed = || -> Result<[f32; 4], ApiError> {
        let r = a.rect("rect").ok_or_else(|| {
            ApiError::new(format!("a {kind} needs \"rect\": [x, y, width, height]"))
        })?;
        if r[2] <= 0.0 || r[3] <= 0.0 {
            return Err(ApiError::new(
                "the width and height of \"rect\" must be above 0",
            ));
        }
        Ok([r[0] as f32, r[1] as f32, r[2] as f32, r[3] as f32])
    };
    Ok(match kind {
        "rectangle" => {
            let [x, y, w, h] = boxed()?;
            vec![nvp_vector::rectangle(x, y, x + w, y + h)]
        }
        "rounded_rectangle" => {
            let [x, y, w, h] = boxed()?;
            let r = a.num("corner_radius").map_or(w.min(h) / 5.0, |v| v as f32);
            vec![nvp_vector::rounded_rectangle(x, y, x + w, y + h, r)]
        }
        "ellipse" => {
            let [x, y, w, h] = boxed()?;
            vec![nvp_vector::ellipse(
                x + w / 2.0,
                y + h / 2.0,
                w / 2.0,
                h / 2.0,
            )]
        }
        "polygon" => {
            let [x, y, w, h] = boxed()?;
            vec![nvp_vector::polygon(
                x + w / 2.0,
                y + h / 2.0,
                w.min(h) / 2.0,
                a.int("sides").unwrap_or(6) as u32,
                a.num("rotation").unwrap_or(0.0) as f32,
            )]
        }
        "star" => {
            let [x, y, w, h] = boxed()?;
            let outer = w.min(h) / 2.0;
            vec![nvp_vector::star(
                x + w / 2.0,
                y + h / 2.0,
                outer,
                outer * a.num("inner_ratio").unwrap_or(0.45) as f32,
                a.int("star_points").unwrap_or(5) as u32,
                a.num("rotation").unwrap_or(0.0) as f32,
            )]
        }
        "line" => {
            let p = a.numbers("points").unwrap_or_default();
            if p.len() != 4 {
                return Err(ApiError::new("a line needs \"points\": [x0, y0, x1, y1]"));
            }
            vec![nvp_vector::line(
                p[0] as f32,
                p[1] as f32,
                p[2] as f32,
                p[3] as f32,
            )]
        }
        _ => {
            let closed = a.flag("closed").unwrap_or(true);
            if let Some(n) = a.numbers("nodes") {
                let nodes = super::editing::nodes_from(&n)?;
                if nodes.len() < 2 {
                    return Err(ApiError::new("a path needs at least two nodes"));
                }
                return Ok(vec![SubPath { nodes, closed }]);
            }
            let pts = pair_points(
                &a.numbers("points")
                    .ok_or_else(|| ApiError::new("a path needs \"points\" or \"nodes\""))?,
            )?;
            let nodes = match a.num("smooth") {
                // The Pencil tool: a curve fitted through the points.
                Some(tol) => nvp_vector::fit_curve(&pts, tol as f32),
                None => pts.into_iter().map(|(x, y)| Node::corner(x, y)).collect(),
            };
            if nodes.len() < 2 {
                return Err(ApiError::new("the points make no line"));
            }
            vec![SubPath { nodes, closed }]
        }
    })
}

fn shape_add(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let kind = a.text("kind").unwrap_or("rectangle");
    let paths = paths_of(a, kind)?;
    let open = paths.iter().all(|p| !p.closed);
    let mut data = VectorData {
        paths,
        fill: (!open).then_some(Paint::Solid([0x3A, 0x86, 0xFF, 255])),
        stroke: None,
        ..VectorData::default()
    };
    apply_look(&mut data, a)?;
    apply_pattern(ui, &mut data, a)?;
    if let Some(o) = a.flag("overprint") {
        data.overprint = o;
    }
    if data.fill.is_none() && data.stroke.is_none() {
        // Nothing would show: a line gets a stroke, a shape with both switched off is an error.
        if open {
            data.stroke = Some(StrokeStyle::solid([0, 0, 0, 255], 4.0));
        } else {
            return Err(ApiError::new(
                "fill and stroke are both \"none\": the shape would be invisible",
            ));
        }
    }
    let parent = parent_arg(ui, a)?;
    let name = a.text("name").unwrap_or(kind).replace('_', " ");
    let (cmd, id) = ui
        .api_new_shape(&name, parent, data)
        .map_err(ApiError::new)?;
    ui.api_record(Box::new(cmd));
    if let Some(o) = a.num("opacity").filter(|o| *o < 1.0) {
        ui.api_apply(Box::new(nvp_core::SetOpacity::new(id, o as f32)))?;
    }
    ui.select_only(id);
    Ok(Out::json(
        json!({"ok": true, "layer": id.0, "bounds": ui.doc.canvas_bounds(id).map(|b| json!([b.x0.round(), b.y0.round(), (b.x1 - b.x0).round(), (b.y1 - b.y0).round()]))}),
    ))
}

fn shape_set(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let mut data = ui
        .doc
        .vector(id)
        .cloned()
        .ok_or_else(|| ApiError::new(format!("layer {} is not a shape layer", id.0)))?;
    if ui.doc.layer(id).is_some_and(|l| l.locked) {
        return Err(ApiError::new(format!(
            "layer {} is locked: unlock it first",
            id.0
        )));
    }
    apply_look(&mut data, a)?;
    apply_pattern(ui, &mut data, a)?;
    if let Some(o) = a.flag("overprint") {
        data.overprint = o;
    }
    if data.fill.is_none() && data.stroke.is_none() {
        return Err(ApiError::new(
            "fill and stroke are both \"none\": the shape would be invisible",
        ));
    }
    let (data, img, t) = ui.prepare_shape(id, &data).map_err(ApiError::new)?;
    ui.api_apply(Box::new(SetVector::edit(id, "Edit shape", data, img, t)))?;
    Ok(Out::ok("changed"))
}

fn layer_add_svg(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let text = a.text("svg").unwrap_or("");
    let k = a.num("scale").unwrap_or(1.0) as f32;
    // Reading runs on the guarded worker (large stack, panics become errors), as File > Open does.
    let found = crate::guardio::read_data("import.svg.data", || {
        nvp_io::svg_shapes::import_shapes_from_bytes_at(text.as_bytes(), k)
    })
    .map_err(|e| ApiError::new(format!("the SVG cannot be used as shapes: {e}")))?;
    let parent = parent_arg(ui, a)?;
    let (ox, oy) = (
        a.num("x").unwrap_or(0.0) as f32,
        a.num("y").unwrap_or(0.0) as f32,
    );
    let stats = found.stats();
    let place = crate::svgimport::Place { dx: ox, dy: oy, k };
    let mut done: Vec<Box<dyn Command>> = Vec::new();
    let mut group = AddLayer::new(parent, a.text("name").unwrap_or("SVG"), LayerKind::Group);
    group
        .apply(&mut ui.doc)
        .map_err(|e| ApiError::new(e.to_string()))?;
    let gid = group
        .id()
        .ok_or_else(|| ApiError::new("no group was made"))?;
    done.push(Box::new(group));
    let built = match ui.build_svg(found, Some(gid), place) {
        Ok(b) => b,
        Err(e) => {
            for c in done.iter_mut().rev() {
                let _ = c.revert(&mut ui.doc);
            }
            return Err(ApiError::new(format!("the SVG could not be built: {e}")));
        }
    };
    let layers = built.done.len();
    done.extend(built.done);
    ui.api_record(Box::new(Batch::applied("Add SVG", done)));
    ui.select_only(gid);
    Ok(Out::json(json!({
        "ok": true, "group": gid.0, "shapes": stats.shapes, "layers": layers,
        "groups": stats.groups, "masks": stats.masks, "blurs": stats.blurs,
        "shadows": stats.shadows, "pattern_fills": stats.fills, "pictures": stats.pictures,
        "notes": built.notes,
    })))
}
