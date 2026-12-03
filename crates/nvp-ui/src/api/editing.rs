//! What a person does with the mouse or keyboard inside a tool, as commands with explicit
//! numbers: typing into a text (replace a range), paragraph formats (indents, spacing, tabs,
//! drop caps, lists, OpenType features), the text frame (size, insets, columns), moving nodes
//! and handles (Node tool), whole paths with curves (Pen tool), rounding corners (Corner tool),
//! gradient handles of a shape, dashes and path brushes (Stroke panel), and the clone stamp and
//! healing brush with a source point (Alt+click).

use nvp_core::text::{DropCap, Feature, ListFormat, ListKind, TabKind, TabStop, TabStops};
use nvp_core::vector::{GradientStop, Node, Paint, SubPath, VectorData};
use nvp_core::{FrameData, LayerId, ParaFormat, SetText, SetVector, SpanStyle, StrokeRecorder};
use serde_json::json;

use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;

const LAYER: Param = Param::req("layer", Ty::Layer, "The layer.");
const START: Param = Param::opt(
    "start",
    Ty::Int {
        min: 0,
        max: 20_000,
    },
    "First letter of the range, counted from 0 (default 0).",
);
const END: Param = Param::opt(
    "end",
    Ty::Int {
        min: 0,
        max: 20_000,
    },
    "Letter after the range (default the end of the text).",
);
const fn px(name: &'static str, doc: &'static str) -> Param {
    Param::opt(
        name,
        Ty::Num {
            min: -1_000_000.0,
            max: 1_000_000.0,
        },
        doc,
    )
}
const fn amount(name: &'static str, max: f64, doc: &'static str) -> Param {
    Param::opt(name, Ty::Num { min: 0.0, max }, doc)
}

const LIST_KINDS: &[&str] = &[
    "none",
    "bullet",
    "decimal",
    "lower_alpha",
    "upper_alpha",
    "lower_roman",
    "upper_roman",
];

const STAMPS: &[&str] = &[
    "circle", "square", "diamond", "triangle", "star", "arrow", "leaf", "heart",
];

pub static SPECS: &[Spec] = &[
    Spec {
        name: "text_replace_range",
        group: Group::Edit,
        summary: "Type into a text: replace letters start..end with new text (insert when equal).",
        help: "What typing, Backspace, Delete and Paste do in a text being edited. Letters are \
               counted from 0 (Unicode characters, not bytes). The new text takes the look of \
               the letter before it, so styled parts and paragraph formats around the range \
               stay; a line break (\\n) starts a new paragraph with the same format. Works on \
               linked text frames too (the story is shared). Returns the new letter count.",
        params: &[
            LAYER,
            Param::req(
                "start",
                Ty::Int {
                    min: 0,
                    max: 20_000,
                },
                "First letter to replace.",
            ),
            Param::opt(
                "end",
                Ty::Int {
                    min: 0,
                    max: 20_000,
                },
                "Letter after the last one to replace (default = start: insert).",
            ),
            Param::req("text", Ty::Str, "The new text (may be empty to delete)."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: text_replace_range,
    },
    Spec {
        name: "text_set_para_format",
        group: Group::Edit,
        summary: "Indents, spacing, line spacing, tab stops, drop cap, list and OpenType features of paragraphs.",
        help: "Works on the paragraphs the range start..end touches (letters from 0; default the \
               whole text), like the Paragraph section of the Text window. Only what you give \
               changes. tabs replaces the tab stops (empty list = default stops only). \
               drop_cap_lines 0 removes a drop cap; list none removes the list. features are \
               OpenType settings applied to the letters of the range (\"smcp=1\", \"liga=0\"). \
               Hyphenation, justification and rules are text_set_paragraph.",
        params: &[
            LAYER,
            START,
            END,
            px(
                "first_indent",
                "First-line indent in pixels (negative hangs).",
            ),
            amount("left_indent", 10_000.0, "Left indent in pixels."),
            amount("right_indent", 10_000.0, "Right indent in pixels."),
            amount(
                "space_before",
                10_000.0,
                "Space before the paragraph in pixels.",
            ),
            amount(
                "space_after",
                10_000.0,
                "Space after the paragraph in pixels.",
            ),
            Param::opt(
                "line_spacing",
                Ty::Num {
                    min: 0.3,
                    max: 10.0,
                },
                "Line height multiplier.",
            ),
            Param::opt(
                "tabs",
                Ty::Strings,
                "Tab stops as \"position:kind\" texts, kind left|centre|right|decimal, e.g. \
                 [\"120:left\", \"300:decimal\"]; at most 8.",
            ),
            Param::opt(
                "drop_cap_lines",
                Ty::Int { min: 0, max: 8 },
                "Drop cap height in lines (2-8), 0 = no drop cap.",
            ),
            Param::opt(
                "drop_cap_chars",
                Ty::Int { min: 1, max: 4 },
                "Letters set large (default 1).",
            ),
            Param::opt("list", Ty::Enum(LIST_KINDS), "List marker, or none."),
            Param::opt(
                "list_level",
                Ty::Int { min: 0, max: 5 },
                "List level, 0 = outermost.",
            ),
            Param::opt(
                "features",
                Ty::Strings,
                "OpenType features for the letters of the range as \"tag=value\" texts.",
            ),
            Param::opt(
                "clear",
                Ty::Bool,
                "First remove the paragraphs' own formats (they follow the layer and the style).",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: text_set_para_format,
    },
    Spec {
        name: "text_frame_set",
        group: Group::Edit,
        summary: "Size, insets, vertical alignment and columns of a text frame.",
        help: "auto_size true makes the frame grow with the text (no fixed box); a fixed frame \
               (auto_size false) needs width and height and hides text that does not fit \
               (layer_get reports overflow). What the Text Frame tool's handles and the Frame \
               rows of the Text window do.",
        params: &[
            LAYER,
            Param::opt("auto_size", Ty::Bool, "Grow with the text."),
            amount("width", 30_000.0, "Fixed frame width in pixels."),
            amount("height", 30_000.0, "Fixed frame height in pixels."),
            Param::opt(
                "insets",
                Ty::Numbers,
                "Space inside the frame: [left, top, right, bottom] in pixels.",
            ),
            Param::opt(
                "v_align",
                Ty::Enum(&["top", "centre", "bottom", "justify"]),
                "Where the text sits vertically in a fixed frame.",
            ),
            Param::opt("columns", Ty::Int { min: 1, max: 8 }, "Number of columns."),
            amount("gutter", 2000.0, "Space between columns in pixels."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: text_frame_set,
    },
    Spec {
        name: "shape_node_set",
        group: Group::Edit,
        summary: "Move a node of a shape and/or its handles (the Node tool's drag).",
        help: "Coordinates are in the shape's own space, which is canvas pixels for shapes the \
               program made and moved (moves are baked into the paths); layer_get lists the \
               paths. Moving the node (x, y) takes its handles along unless handles are given. \
               corner true removes both handles. Node numbers start at 0.",
        params: &[
            LAYER,
            Param::opt(
                "path",
                Ty::Int { min: 0, max: 4095 },
                "Path index (default 0).",
            ),
            Param::req(
                "node",
                Ty::Int {
                    min: 0,
                    max: 19_999,
                },
                "Node index in the path.",
            ),
            px("x", "New x of the node."),
            px("y", "New y of the node."),
            px("in_x", "x of the handle the curve arrives along."),
            px("in_y", "y of the incoming handle."),
            px("out_x", "x of the handle the curve leaves along."),
            px("out_y", "y of the outgoing handle."),
            Param::opt("corner", Ty::Bool, "Remove both handles (a sharp corner)."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: shape_node_set,
    },
    Spec {
        name: "shape_path_set",
        group: Group::Edit,
        summary: "Replace, add or remove one whole path of a shape, with Bezier curves (the Pen tool).",
        help: "nodes has six numbers per node: x, y, in_x, in_y, out_x, out_y (a handle equal to \
               its node = no handle, a sharp corner). path = the number of paths appends a new \
               one; an empty nodes list removes the path (a shape keeps at least one). Same \
               coordinate space as shape_node_set. A replaced path draws its whole stroke again \
               (hide segments with shape_segment_stroke).",
        params: &[
            LAYER,
            Param::req("path", Ty::Int { min: 0, max: 4095 }, "Path index."),
            Param::req("nodes", Ty::Numbers, "Six numbers per node."),
            Param::opt("closed", Ty::Bool, "Close the path (default true)."),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: shape_path_set,
    },
    Spec {
        name: "shape_round_corners",
        group: Group::Edit,
        summary: "Round sharp corners of a shape (the Corner tool).",
        help: "Each corner becomes a circular arc of the radius (limited to half of each \
               neighbouring edge). Without nodes every sharp corner of every path is rounded. \
               Returns how many corners changed.",
        params: &[
            LAYER,
            Param::req(
                "radius",
                Ty::Num {
                    min: 0.1,
                    max: 100_000.0,
                },
                "Radius in pixels.",
            ),
            Param::opt(
                "nodes",
                Ty::Numbers,
                "Pairs of path index and node index (path, node, ...).",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: shape_round_corners,
    },
    Spec {
        name: "shape_set_gradient",
        group: Group::Edit,
        summary: "Give a shape's fill or outline a linear or radial gradient, with its handles.",
        help: "The on-canvas gradient handles as numbers. linear runs from (x0, y0) to (x1, y1); \
               radial from the centre (x0, y0) out to radius. Defaults: across the shape's box \
               from left to right, or from its middle to its far edge. kind solid makes the \
               paint the first stop's colour.",
        params: &[
            LAYER,
            Param::opt(
                "target",
                Ty::Enum(&["fill", "stroke"]),
                "Which paint (default fill).",
            ),
            Param::req(
                "kind",
                Ty::Enum(&["linear", "radial", "solid"]),
                "Gradient kind.",
            ),
            Param::opt(
                "stops",
                Ty::Strings,
                "Colour stops as \"position:#rrggbb\" or \"position:#rrggbbaa\", 2 to 16 \
                 (default the paint's colour to transparent).",
            ),
            px("x0", "linear: start x; radial: centre x."),
            px("y0", "linear: start y; radial: centre y."),
            px("x1", "linear: end x."),
            px("y1", "linear: end y."),
            amount("radius", 100_000.0, "radial: radius in pixels."),
            Param::opt(
                "spread",
                Ty::Enum(&["pad", "reflect", "repeat"]),
                "What the gradient does beyond its ends (SVG spreadMethod; default: keep the \
                 paint's, pad for a new gradient).",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: shape_set_gradient,
    },
    Spec {
        name: "shape_set_stroke_style",
        group: Group::Edit,
        summary: "Dashes, miter limit and path brush (tapered or stamped stroke) of a shape's outline.",
        help: "The Stroke panel's settings that shape_set does not cover. dash is alternating \
               dash and gap lengths in pixels (empty = solid). brush none = an even line, \
               tapered = thin ends (taper_start/taper_end 0..0.5 of the length), or a stamp \
               shape repeated along the path. A brush replaces a width profile.",
        params: &[
            LAYER,
            Param::opt("dash", Ty::Numbers, "Dash and gap lengths, at most 16."),
            Param::opt(
                "dash_offset",
                Ty::Num {
                    min: -1_000_000.0,
                    max: 1_000_000.0,
                },
                "Where the dash pattern starts, in pixels (SVG stroke-dashoffset).",
            ),
            Param::opt(
                "miter_limit",
                Ty::Num {
                    min: 1.0,
                    max: 100.0,
                },
                "Longest miter point, in line widths.",
            ),
            Param::opt(
                "brush",
                Ty::Enum(&[
                    "none", "tapered", "circle", "square", "diamond", "triangle", "star", "arrow",
                    "leaf", "heart",
                ]),
                "The path brush.",
            ),
            amount(
                "taper_start",
                0.5,
                "tapered: part of the length that swells.",
            ),
            amount(
                "taper_end",
                0.5,
                "tapered: part of the length that shrinks.",
            ),
            Param::opt(
                "spacing",
                Ty::Num {
                    min: 0.05,
                    max: 20.0,
                },
                "stamps: distance between stamps in line widths.",
            ),
            Param::opt("follow", Ty::Bool, "stamps: turn with the path."),
            amount("size_jitter", 1.0, "stamps: size variation 0..1."),
            amount("offset_jitter", 1.0, "stamps: sideways scatter 0..1."),
            Param::opt(
                "seed",
                Ty::Int {
                    min: 0,
                    max: 1_000_000,
                },
                "stamps: scatter seed.",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: shape_set_stroke_style,
    },
    Spec {
        name: "paint_clone",
        group: Group::Edit,
        summary: "Clone stamp or healing brush along points, copying from a source point.",
        help: "What Alt+click (source) and then painting do with the Clone and Heal tools. The \
               source point is where the first point copies from; the rest keep the same offset \
               (aligned). heal true keeps the source's texture but the destination's tone. \
               Limited to the pixel selection; the layer must be a plain, unlocked pixel layer \
               that has not been moved or rotated. One undo step.",
        params: &[
            LAYER,
            Param::req("points", Ty::Numbers, "x, y pairs in canvas pixels."),
            px("source_x", "Canvas x the first point copies from."),
            px("source_y", "Canvas y the first point copies from."),
            Param::opt(
                "size",
                Ty::Num {
                    min: 0.5,
                    max: 2000.0,
                },
                "Brush diameter in pixels, default 24.",
            ),
            Param::opt(
                "hardness",
                Ty::Num { min: 0.0, max: 1.0 },
                "0 soft edge, 1 hard; default 0.5.",
            ),
            Param::opt(
                "opacity",
                Ty::Num { min: 0.0, max: 1.0 },
                "Opacity, default 1.",
            ),
            Param::opt(
                "heal",
                Ty::Bool,
                "Healing brush instead of clone (default false).",
            ),
        ],
        needs_doc: true,
        changes_doc: true,
        destructive: false,
        handler: paint_clone,
    },
];

/// Byte offset of letter `n` (the end of the text for a number past it).
fn byte_of(text: &str, n: usize) -> usize {
    text.char_indices().nth(n).map_or(text.len(), |(i, _)| i)
}

fn unlocked(ui: &Ui, id: LayerId) -> Result<(), ApiError> {
    if ui.doc.layer(id).is_some_and(|l| l.locked) {
        return Err(ApiError::new(format!(
            "layer {} is locked: unlock it first",
            id.0
        )));
    }
    Ok(())
}

fn text_of(ui: &Ui, id: LayerId) -> Result<nvp_core::TextData, ApiError> {
    unlocked(ui, id)?;
    ui.doc
        .text(id)
        .cloned()
        .ok_or_else(|| ApiError::new(format!("layer {} is not a text layer", id.0)))
}

fn text_replace_range(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let mut data = text_of(ui, id)?;
    let letters = data.text.chars().count() as i64;
    let start = a.int("start").unwrap_or(0);
    let end = a.int("end").unwrap_or(start);
    if start > end || end > letters {
        return Err(ApiError::new(format!(
            "the range must satisfy 0 <= start <= end <= {letters} (the text has {letters} letters)"
        )));
    }
    let with = a.text("text").unwrap_or("");
    if letters - (end - start) + with.chars().count() as i64 > nvp_core::text::MAX_TEXT_CHARS as i64
    {
        return Err(ApiError::new(format!(
            "the text would be longer than {} characters",
            nvp_core::text::MAX_TEXT_CHARS
        )));
    }
    if start == end && with.is_empty() {
        return Err(ApiError::new(
            "nothing to do: give text to insert, or an end to delete up to",
        ));
    }
    let range = byte_of(&data.text, start as usize)..byte_of(&data.text, end as usize);
    data.replace_range(range, with);
    data.sanitize();
    let count = data.text.chars().count();
    ui.api_run(|ui| ui.apply_text_data(id, data, "Type text"))?;
    Ok(Out::json(json!({"ok": true, "letters": count})))
}

fn tab_kind(s: &str) -> Option<TabKind> {
    Some(match s {
        "left" => TabKind::Left,
        "centre" | "center" => TabKind::Centre,
        "right" => TabKind::Right,
        "decimal" => TabKind::Decimal,
        _ => return None,
    })
}

pub(super) fn tab_word(k: TabKind) -> &'static str {
    match k {
        TabKind::Left => "left",
        TabKind::Centre => "centre",
        TabKind::Right => "right",
        TabKind::Decimal => "decimal",
    }
}

pub(super) fn list_word(k: ListKind) -> &'static str {
    match k {
        ListKind::Bullet => "bullet",
        ListKind::Decimal => "decimal",
        ListKind::LowerAlpha => "lower_alpha",
        ListKind::UpperAlpha => "upper_alpha",
        ListKind::LowerRoman => "lower_roman",
        ListKind::UpperRoman => "upper_roman",
    }
}

fn parse_features(texts: &[&str]) -> Result<Vec<Feature>, ApiError> {
    texts
        .iter()
        .map(|t| {
            let (tag, v) = t.split_once('=').unwrap_or((t, "1"));
            let value: u16 = v.trim().parse().map_err(|_| {
                ApiError::new(format!("\"{t}\": the value after = must be a whole number"))
            })?;
            Feature::new(tag.trim(), value).ok_or_else(|| {
                ApiError::new(format!(
                    "\"{t}\": a feature tag is four letters or digits, like smcp or ss01"
                ))
            })
        })
        .collect()
}

fn text_set_para_format(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let mut data = text_of(ui, id)?;
    let letters = data.text.chars().count() as i64;
    let start = a.int("start").unwrap_or(0);
    let end = a.int("end").unwrap_or(letters);
    if start > end || end > letters {
        return Err(ApiError::new(format!(
            "the range must satisfy 0 <= start <= end <= {letters} (the text has {letters} letters)"
        )));
    }
    let range = byte_of(&data.text, start as usize)..byte_of(&data.text, end as usize);
    let mut any = false;
    if a.flag("clear") == Some(true) {
        data.clear_para(range.clone());
        any = true;
    }
    let f = |n: &str| a.num(n).map(|v| v as f32);
    let mut change = ParaFormat {
        first_indent: f("first_indent"),
        left_indent: f("left_indent"),
        right_indent: f("right_indent"),
        space_before: f("space_before"),
        space_after: f("space_after"),
        line_spacing: f("line_spacing"),
        ..ParaFormat::default()
    };
    if let Some(list) = a.strings("tabs") {
        let mut stops = Vec::new();
        for t in &list {
            let (pos, kind) = t.split_once(':').unwrap_or((t, "left"));
            let pos: f32 = pos.trim().parse().map_err(|_| {
                ApiError::new(format!(
                    "\"{t}\" is not a tab stop: write \"position:kind\""
                ))
            })?;
            let kind = tab_kind(kind.trim()).ok_or_else(|| {
                ApiError::new(format!(
                    "\"{t}\": the kind is left, centre, right or decimal"
                ))
            })?;
            stops.push(TabStop { pos, kind });
        }
        if stops.len() > nvp_core::text::MAX_TABS {
            return Err(ApiError::new("at most 8 tab stops"));
        }
        change.tabs = Some(TabStops::new(&stops));
    }
    match a.int("drop_cap_lines") {
        Some(0) => {
            data.remove_drop_cap(range.clone());
            any = true;
        }
        Some(lines) => {
            change.drop_cap = Some(DropCap {
                lines: lines.clamp(2, 8) as u8,
                chars: a.int("drop_cap_chars").unwrap_or(1).clamp(1, 4) as u8,
            });
        }
        None => {}
    }
    match a.text("list") {
        Some("none") => {
            data.remove_list(range.clone());
            any = true;
        }
        Some(k) => {
            let kind = ListKind::ALL
                .into_iter()
                .find(|l| list_word(*l) == k)
                .unwrap_or_default();
            change.list = Some(ListFormat {
                kind,
                level: a.int("list_level").unwrap_or(0).clamp(0, 5) as u8,
            });
        }
        None => {
            if let Some(level) = a.int("list_level") {
                // Only the level: keep each paragraph's kind (bullets when it had none).
                let first = data.paragraph_at(range.start);
                let kind = data
                    .para_format(first)
                    .list
                    .map_or(ListKind::Bullet, |l| l.kind);
                change.list = Some(ListFormat {
                    kind,
                    level: level.clamp(0, 5) as u8,
                });
            }
        }
    }
    if !change.is_default() {
        data.apply_para(range.clone(), &change);
        any = true;
    }
    if let Some(list) = a.strings("features") {
        if range.is_empty() {
            return Err(ApiError::new(
                "features need a range of letters (start < end)",
            ));
        }
        let features = parse_features(&list)?;
        data.apply_style(
            range,
            &SpanStyle {
                features: Some(features),
                ..SpanStyle::default()
            },
        );
        any = true;
    }
    if !any {
        return Err(ApiError::new(
            "give at least one setting (left_indent, space_after, tabs, drop_cap_lines, list, features ...)",
        ));
    }
    data.sanitize();
    ui.api_run(|ui| ui.apply_text_data(id, data, "Paragraph format"))?;
    Ok(Out::ok("set"))
}

fn text_frame_set(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    unlocked(ui, id)?;
    let (mut frame, data) = ui
        .doc
        .text_part(id)
        .ok_or_else(|| ApiError::new(format!("layer {} is not a text layer", id.0)))?;
    let before = frame.clone();
    if let Some(v) = a.flag("auto_size") {
        frame.auto_size = v;
    }
    if let Some(w) = a.num("width") {
        frame.width = w as f32;
        frame.auto_size = a.flag("auto_size").unwrap_or(false);
    }
    if let Some(h) = a.num("height") {
        frame.height = h as f32;
        frame.auto_size = a.flag("auto_size").unwrap_or(false);
    }
    if let Some(i) = a.numbers("insets") {
        if i.len() != 4 {
            return Err(ApiError::new(
                "insets are four numbers: left, top, right, bottom",
            ));
        }
        frame.insets = [i[0] as f32, i[1] as f32, i[2] as f32, i[3] as f32];
    }
    if let Some(v) = a.text("v_align") {
        frame.v_align = match v {
            "centre" => nvp_core::VAlign::Centre,
            "bottom" => nvp_core::VAlign::Bottom,
            "justify" => nvp_core::VAlign::Justify,
            _ => nvp_core::VAlign::Top,
        };
    }
    if let Some(c) = a.int("columns") {
        frame.columns = c.clamp(1, 8) as u8;
    }
    if let Some(g) = a.num("gutter") {
        frame.gutter = g as f32;
    }
    if !frame.auto_size && (frame.width < 1.0 || frame.height < 1.0) {
        return Err(ApiError::new(
            "a fixed frame needs a width and a height above 0",
        ));
    }
    frame.sanitize();
    if frame == before {
        return Err(ApiError::new(
            "nothing changes: give auto_size, width, height, insets, v_align, columns or gutter",
        ));
    }
    if ui.doc.chain_of(id).len() > 1 && frame.auto_size {
        return Err(ApiError::new(
            "linked frames must keep a fixed size: unlink them first (text_unlink)",
        ));
    }
    let mut failed = None;
    ui.api_run(|ui| {
        if let Err(e) = ui.reframe_text(id, frame, data) {
            failed = Some(e);
        }
    })?;
    if let Some(e) = failed {
        return Err(ApiError::new(e));
    }
    let overflow = ui.doc.text_part(id).is_some_and(|(f, d)| {
        ui.fonts.get().is_some_and(|lib| {
            nvp_text::render_in(lib, &d.resolved(ui.doc.styles()), Some(&f))
                .is_ok_and(|r| r.overflow)
        })
    });
    Ok(Out::json(json!({"ok": true, "overflow": overflow})))
}

impl Ui {
    /// Puts a new frame (size, insets, columns ...) on a text layer and draws it again, as one
    /// undo step.
    pub(crate) fn reframe_text(
        &mut self,
        id: LayerId,
        frame: FrameData,
        data: nvp_core::TextData,
    ) -> Result<(), String> {
        if self.text_session.is_some() {
            self.finish_text(true);
        }
        let lib = self.fonts.get().ok_or("the fonts are still loading")?;
        let layer = self.doc.layer(id).ok_or("no such layer")?;
        let (mut chain, which) = self.doc.chain_frames(id);
        if let Some(f) = chain.get_mut(which) {
            let obstacles = std::mem::take(&mut f.obstacles);
            *f = frame.clone();
            f.obstacles = obstacles;
        }
        let refs: Vec<&FrameData> = chain.iter().collect();
        let r = nvp_text::render_chain(lib, &self.doc.rendered_text(id, &data), &refs, which)
            .map_err(|e| e.to_string())?;
        let mut img = nvp_core::TiledImage::new(r.width, r.height);
        img.blit_rgba8(0, 0, r.width, r.height, &r.rgba);
        let cmd = SetText::edit_framed(id, data, frame, img, layer.transform);
        self.exec_batch("Text frame", vec![Box::new(cmd)]);
        Ok(())
    }
}

/// The shape's data, refusing locked layers.
pub(super) fn shape_of(ui: &Ui, id: LayerId) -> Result<VectorData, ApiError> {
    unlocked(ui, id)?;
    ui.doc
        .vector(id)
        .cloned()
        .ok_or_else(|| ApiError::new(format!("layer {} is not a shape layer", id.0)))
}

/// Draws the shape again and records it as one step.
pub(super) fn commit_shape(
    ui: &mut Ui,
    id: LayerId,
    data: &VectorData,
    label: &'static str,
) -> Result<(), ApiError> {
    let (data, img, t) = ui.prepare_shape(id, data).map_err(ApiError::new)?;
    ui.api_apply(Box::new(SetVector::edit(id, label, data, img, t)))
}

fn finite(v: f64, what: &str) -> Result<f32, ApiError> {
    if v.is_finite() && v.abs() <= 1.0e6 {
        Ok(v as f32)
    } else {
        Err(ApiError::new(format!("{what} is out of range")))
    }
}

fn shape_node_set(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let mut data = shape_of(ui, id)?;
    let p = a.int("path").unwrap_or(0).max(0) as usize;
    let n = a.int("node").unwrap_or(0).max(0) as usize;
    let paths = data.paths.len();
    let node = data
        .paths
        .get_mut(p)
        .ok_or_else(|| ApiError::new(format!("the shape has {paths} paths (0..{paths})")))
        .and_then(|sp| {
            let count = sp.nodes.len();
            sp.nodes
                .get_mut(n)
                .ok_or_else(|| ApiError::new(format!("path {p} has {count} nodes (0..{count})")))
        })?;
    let mut changed = false;
    if a.has("x") || a.has("y") {
        let x = a.num("x").map_or(Ok(node.x), |v| finite(v, "x"))?;
        let y = a.num("y").map_or(Ok(node.y), |v| finite(v, "y"))?;
        let (dx, dy) = (x - node.x, y - node.y);
        node.x = x;
        node.y = y;
        node.h_in = node.h_in.map(|(hx, hy)| (hx + dx, hy + dy));
        node.h_out = node.h_out.map(|(hx, hy)| (hx + dx, hy + dy));
        changed = true;
    }
    if a.flag("corner") == Some(true) {
        node.h_in = None;
        node.h_out = None;
        changed = true;
    }
    for (kx, ky, slot) in [
        ("in_x", "in_y", &mut node.h_in),
        ("out_x", "out_y", &mut node.h_out),
    ] {
        if a.has(kx) || a.has(ky) {
            let (ox, oy) = slot.unwrap_or((node.x, node.y));
            let hx = a.num(kx).map_or(Ok(ox), |v| finite(v, kx))?;
            let hy = a.num(ky).map_or(Ok(oy), |v| finite(v, ky))?;
            *slot = if (hx - node.x).abs() < 1e-4 && (hy - node.y).abs() < 1e-4 {
                None
            } else {
                Some((hx, hy))
            };
            changed = true;
        }
    }
    if !changed {
        return Err(ApiError::new(
            "give x/y to move the node, handle positions, or corner: true",
        ));
    }
    commit_shape(ui, id, &data, "Move node")?;
    Ok(Out::ok("moved"))
}

/// Nodes from six numbers each.
pub(super) fn nodes_from(v: &[f64]) -> Result<Vec<Node>, ApiError> {
    if !v.len().is_multiple_of(6) || v.len() / 6 > nvp_core::vector::MAX_NODES {
        return Err(ApiError::new(
            "nodes has six numbers per node: x, y, in_x, in_y, out_x, out_y",
        ));
    }
    v.chunks(6)
        .map(|c| {
            let mut f = [0f32; 6];
            for (i, x) in c.iter().enumerate() {
                f[i] = finite(*x, "a node coordinate")?;
            }
            let handle = |hx: f32, hy: f32| {
                ((hx - f[0]).abs() > 1e-4 || (hy - f[1]).abs() > 1e-4).then_some((hx, hy))
            };
            Ok(Node {
                x: f[0],
                y: f[1],
                h_in: handle(f[2], f[3]),
                h_out: handle(f[4], f[5]),
                hide_edge: false,
            })
        })
        .collect()
}

fn shape_path_set(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let mut data = shape_of(ui, id)?;
    let p = a.int("path").unwrap_or(0).max(0) as usize;
    let nodes = nodes_from(&a.numbers("nodes").unwrap_or_default())?;
    let count = data.paths.len();
    if p > count {
        return Err(ApiError::new(format!(
            "the shape has {count} paths: use 0..{count} ({count} appends)"
        )));
    }
    if nodes.is_empty() {
        if p == count {
            return Err(ApiError::new("there is no path to remove there"));
        }
        if count == 1 {
            return Err(ApiError::new(
                "a shape keeps at least one path: delete the layer instead",
            ));
        }
        data.paths.remove(p);
    } else {
        if nodes.len() < 2 {
            return Err(ApiError::new("a path needs at least two nodes"));
        }
        let sp = SubPath {
            nodes,
            closed: a.flag("closed").unwrap_or(true),
        };
        if p == count {
            if count >= nvp_core::vector::MAX_SUBPATHS {
                return Err(ApiError::new("the shape has the most paths it can hold"));
            }
            data.paths.push(sp);
        } else {
            data.paths[p] = sp;
        }
    }
    commit_shape(ui, id, &data, "Edit path")?;
    Ok(Out::json(json!({"ok": true, "paths": data.paths.len()})))
}

fn shape_round_corners(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let mut data = shape_of(ui, id)?;
    let r = a.num("radius").unwrap_or(10.0) as f32;
    let mut done = 0usize;
    match a.numbers("nodes") {
        Some(list) if !list.is_empty() => {
            if !list.len().is_multiple_of(2) {
                return Err(ApiError::new("nodes are pairs: path, node, path, node ..."));
            }
            // Highest node first, so earlier indices stay valid when a corner gains a node.
            let mut pairs: Vec<(usize, usize)> = list
                .chunks(2)
                .map(|c| (c[0].max(0.0) as usize, c[1].max(0.0) as usize))
                .collect();
            pairs.sort_unstable_by(|x, y| y.cmp(x));
            pairs.dedup();
            for (p, n) in pairs {
                let sp = data
                    .paths
                    .get_mut(p)
                    .ok_or_else(|| ApiError::new(format!("there is no path {p}")))?;
                if nvp_vector::round_corner(sp, n, r) {
                    done += 1;
                }
            }
        }
        _ => {
            for sp in &mut data.paths {
                done += nvp_vector::round_all_corners(sp, r);
            }
        }
    }
    if done == 0 {
        return Err(ApiError::new(
            "no corner was rounded (only sharp corners between straight edges can be, not the ends of an open path)",
        ));
    }
    commit_shape(ui, id, &data, "Round corners")?;
    Ok(Out::json(json!({"ok": true, "rounded": done})))
}

fn parse_stops(texts: &[&str]) -> Result<Vec<GradientStop>, ApiError> {
    if texts.len() < 2 || texts.len() > 16 {
        return Err(ApiError::new("give 2 to 16 stops"));
    }
    texts
        .iter()
        .map(|t| {
            let (pos, col) = t.split_once(':').ok_or_else(|| {
                ApiError::new(format!("\"{t}\" is not a stop: write \"position:#rrggbb\""))
            })?;
            let pos: f32 = pos
                .trim()
                .parse()
                .map_err(|_| ApiError::new(format!("\"{t}\": the position is a number 0..1")))?;
            let color = super::value::parse_color(col.trim())
                .ok_or_else(|| ApiError::new(format!("\"{t}\": the colour is #rrggbb")))?;
            Ok(GradientStop {
                pos: pos.clamp(0.0, 1.0),
                color,
            })
        })
        .collect()
}

fn first_colour(p: &Paint) -> [u8; 4] {
    match p {
        Paint::Solid(c) => *c,
        Paint::Linear { stops, .. } | Paint::Radial { stops, .. } => {
            stops.first().map_or([0, 0, 0, 255], |s| s.color)
        }
        Paint::Pattern(_) => [0, 0, 0, 255],
    }
}

fn shape_set_gradient(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let mut data = shape_of(ui, id)?;
    let stroke = a.text("target") == Some("stroke");
    let old = if stroke {
        data.stroke
            .as_ref()
            .map(|s| s.paint.clone())
            .ok_or_else(|| {
                ApiError::new("the shape has no outline: shape_set it a stroke colour first")
            })?
    } else {
        data.fill
            .clone()
            .unwrap_or(Paint::Solid([0x3A, 0x86, 0xFF, 255]))
    };
    let base = first_colour(&old);
    let stops = match a.strings("stops") {
        Some(t) => parse_stops(&t)?,
        None => match &old {
            Paint::Linear { stops, .. } | Paint::Radial { stops, .. } => stops.clone(),
            Paint::Solid(c) => vec![
                GradientStop {
                    pos: 0.0,
                    color: *c,
                },
                GradientStop {
                    pos: 1.0,
                    color: [c[0], c[1], c[2], 0],
                },
            ],
            Paint::Pattern(_) => vec![
                GradientStop {
                    pos: 0.0,
                    color: base,
                },
                GradientStop {
                    pos: 1.0,
                    color: [base[0], base[1], base[2], 0],
                },
            ],
        },
    };
    let b = nvp_vector::bounds(&data).unwrap_or(nvp_core::Rect {
        x0: 0.0,
        y0: 0.0,
        x1: 100.0,
        y1: 100.0,
    });
    let num = |k: &str, d: f32| a.num(k).map_or(d, |v| v as f32);
    let (mx, my) = ((b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0);
    let spread = match a.text("spread") {
        Some(w) => nvp_core::Spread::from_word(w),
        None => match &old {
            Paint::Linear { spread, .. } | Paint::Radial { spread, .. } => *spread,
            _ => nvp_core::Spread::Pad,
        },
    };
    let paint = match a.text("kind").unwrap_or("linear") {
        "solid" => Paint::Solid(stops.first().map_or(base, |s| s.color)),
        "radial" => Paint::Radial {
            center: (num("x0", mx), num("y0", my)),
            radius: num("radius", ((b.x1 - b.x0).max(b.y1 - b.y0) / 2.0).max(1.0)),
            stops,
            spread,
            warp: None,
        },
        _ => Paint::Linear {
            from: (num("x0", b.x0), num("y0", my)),
            to: (num("x1", b.x1), num("y1", my)),
            stops,
            spread,
        },
    };
    if stroke {
        if let Some(s) = data.stroke.as_mut() {
            s.paint = paint;
        }
    } else {
        data.fill = Some(paint);
    }
    commit_shape(ui, id, &data, "Gradient")?;
    Ok(Out::ok("set"))
}

fn shape_set_stroke_style(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    use nvp_core::pathbrush::{PathBrush, StampShape};
    let id = a.layer(ui, "layer")?;
    let mut data = shape_of(ui, id)?;
    let Some(s) = data.stroke.as_mut() else {
        return Err(ApiError::new(
            "the shape has no outline: shape_set it a stroke colour first",
        ));
    };
    let mut changed = false;
    if let Some(d) = a.numbers("dash") {
        if d.len() > 16 || d.iter().any(|v| !v.is_finite() || *v < 0.0) {
            return Err(ApiError::new("dash is at most 16 lengths, none below 0"));
        }
        s.dash = d.iter().map(|v| *v as f32).collect();
        changed = true;
    }
    if let Some(o) = a.num("dash_offset") {
        s.opts.dash_offset = o as f32;
        changed = true;
    }
    if let Some(m) = a.num("miter_limit") {
        s.miter_limit = m as f32;
        changed = true;
    }
    if let Some(b) = a.text("brush") {
        s.brush = match b {
            "none" => None,
            "tapered" => Some(PathBrush::tapered()),
            other => {
                let shape = StampShape::ALL
                    .into_iter()
                    .zip(STAMPS)
                    .find(|(_, n)| **n == other)
                    .map(|(s, _)| s)
                    .ok_or_else(|| ApiError::new(format!("unknown brush {other}")))?;
                match s.brush {
                    Some(PathBrush::Stamp {
                        spacing,
                        follow,
                        size_jitter,
                        offset_jitter,
                        seed,
                        ..
                    }) => Some(PathBrush::Stamp {
                        shape,
                        spacing,
                        follow,
                        size_jitter,
                        offset_jitter,
                        seed,
                    }),
                    _ => Some(PathBrush::Stamp {
                        shape,
                        spacing: 1.5,
                        follow: true,
                        size_jitter: 0.0,
                        offset_jitter: 0.0,
                        seed: 1,
                    }),
                }
            }
        };
        if s.brush.is_some() {
            s.opts.profile = None;
        }
        changed = true;
    }
    match &mut s.brush {
        Some(PathBrush::Tapered { start, end }) => {
            if let Some(v) = a.num("taper_start") {
                *start = v as f32;
                changed = true;
            }
            if let Some(v) = a.num("taper_end") {
                *end = v as f32;
                changed = true;
            }
        }
        Some(PathBrush::Stamp {
            spacing,
            follow,
            size_jitter,
            offset_jitter,
            seed,
            ..
        }) => {
            if let Some(v) = a.num("spacing") {
                *spacing = v as f32;
                changed = true;
            }
            if let Some(v) = a.flag("follow") {
                *follow = v;
                changed = true;
            }
            if let Some(v) = a.num("size_jitter") {
                *size_jitter = v as f32;
                changed = true;
            }
            if let Some(v) = a.num("offset_jitter") {
                *offset_jitter = v as f32;
                changed = true;
            }
            if let Some(v) = a.int("seed") {
                *seed = v as u32;
                changed = true;
            }
        }
        None => {}
    }
    if !changed {
        return Err(ApiError::new(
            "give dash, dash_offset, miter_limit, brush or a setting of the shape's brush",
        ));
    }
    if let Some(b) = &mut s.brush {
        b.sanitize();
    }
    commit_shape(ui, id, &data, "Stroke style")?;
    Ok(Out::ok("set"))
}

pub(super) fn stamp_word(s: nvp_core::pathbrush::StampShape) -> &'static str {
    nvp_core::pathbrush::StampShape::ALL
        .into_iter()
        .zip(STAMPS)
        .find(|(x, _)| *x == s)
        .map_or("circle", |(_, n)| n)
}

fn paint_clone(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    super::content::plain_pixel_layer(ui, id)?;
    let pts = a.numbers("points").unwrap_or_default();
    if pts.len() < 2 || !pts.len().is_multiple_of(2) || pts.len() > 4000 {
        return Err(ApiError::new("\"points\" is x, y pairs: 1 to 2000 points"));
    }
    let (Some(sx), Some(sy)) = (a.num("source_x"), a.num("source_y")) else {
        return Err(ApiError::new(
            "give source_x and source_y: where the first point copies from",
        ));
    };
    let offset = ((sx - pts[0]).round() as i32, (sy - pts[1]).round() as i32);
    if offset == (0, 0) {
        return Err(ApiError::new(
            "the source is the first point itself: nothing would change",
        ));
    }
    let mode = if a.flag("heal").unwrap_or(false) {
        nvp_raster::CloneMode::Heal
    } else {
        nvp_raster::CloneMode::Clone
    };
    let brush = nvp_raster::Brush {
        radius: (a.num("size").unwrap_or(24.0) as f32 / 2.0).max(0.25),
        hardness: a.num("hardness").unwrap_or(0.5) as f32,
        opacity: a.num("opacity").unwrap_or(1.0) as f32,
        ..nvp_raster::Brush::default()
    };
    let mut rec = StrokeRecorder::new(id);
    let mut path = nvp_raster::StrokePath::new();
    if let Some((img, sel)) = ui.doc.pixels_and_selection(id) {
        for p in pts.chunks(2) {
            path.walk(&brush, p[0] as f32, p[1] as f32, |x, y| {
                nvp_raster::clone_dab(img, &mut rec, &brush, sel, mode, offset, x, y);
            });
        }
    }
    match ui.doc.pixels(id).and_then(|img| rec.finish(img)) {
        Some(cmd) => ui.api_record(Box::new(cmd.labelled(
            if mode == nvp_raster::CloneMode::Heal {
                "Heal"
            } else {
                "Clone"
            },
        ))),
        None => {
            return Err(ApiError::new(
                "the stroke changed nothing (outside the layer or the selection, or the source is empty?)",
            ));
        }
    }
    Ok(Out::ok("painted"))
}
