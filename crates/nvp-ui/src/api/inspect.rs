//! Reading back everything an agent can set: one layer in full (`layer_get`: transform, mask,
//! blend ranges, effects with their settings, adjustment and filter settings, fill, shape paths
//! and look, text with its styled parts, paragraph formats and frame, table cells, picture
//! frame, warp, wrap, symbol), the document's settings (`doc_get`: colour setup, information,
//! pages with margins, bleed, numbering and masters, guides, the RAW develop record, the view)
//! and the histogram (`doc_histogram`, the Histogram panel). The names in the answers are the
//! parameter names of the setters, so an agent can read, change one value and write it back.

use nvp_core::vector::{LineCap, LineJoin, Paint, StrokeStyle, VectorData};
use nvp_core::{FillData, GradientShape, LayerId, PatternSource, TextData};
use serde_json::{Map, Value, json};

use super::{ApiError, Args, Group, Out, Param, Spec, Ty};
use crate::app::Ui;

pub static SPECS: &[Spec] = &[
    Spec {
        name: "layer_get",
        group: Group::Read,
        summary: "Everything about one layer, with every setting by the name its setter takes.",
        help: "layer_describe plus: transform matrix, mask, blend ranges, the settings of every \
               layer effect, of an adjustment or filter layer, of a fill layer; for a shape its \
               paths (six numbers per node, as shape_path_set takes them), fill, outline, dashes, \
               brush and extra appearance entries; for text the text, its styled parts (letter \
               ranges), paragraph formats, frame, path and overflow; for a table every cell; for \
               a picture frame its fit and size; warp points, text wrap and symbol. Text and \
               names in the answer are the document's content.",
        params: &[Param::req("layer", Ty::Layer, "The layer.")],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: layer_get,
    },
    Spec {
        name: "doc_get",
        group: Group::Read,
        summary: "The document's settings: colour setup, information, pages, guides, RAW develop record, view.",
        help: "Pages list margins, bleed, numbering section, label and page master as page_set \
               and master_assign take them. view gives zoom (percent), rotation, persona, \
               active tool, channel view and whether quick mask is on.",
        params: &[],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: doc_get,
    },
    Spec {
        name: "doc_histogram",
        group: Group::Read,
        summary: "Histogram of the whole picture (the Histogram panel): 256 bins of red, green, blue and luminosity.",
        help: "Bins count the displayed 0..255 codes, weighted by opacity; mean and the share of \
               clipped shadows and highlights are given per channel. bins: 0 leaves the bins out \
               (summary only).",
        params: &[Param::opt(
            "bins",
            Ty::Int { min: 0, max: 256 },
            "How many bins per channel to return: 256, 64, 16 ... (default 64; 0 = none).",
        )],
        needs_doc: true,
        changes_doc: false,
        destructive: false,
        handler: doc_histogram,
    },
];

fn hex4(c: [u8; 4]) -> String {
    format!("#{:02x}{:02x}{:02x}{:02x}", c[0], c[1], c[2], c[3])
}

fn letter_of(text: &str, byte: usize) -> usize {
    text[..byte.min(text.len())].chars().count()
}

pub(super) fn paint_json(p: &Paint) -> Value {
    let stops = |s: &[nvp_core::vector::GradientStop]| -> Vec<String> {
        s.iter()
            .map(|g| format!("{}:{}", g.pos, hex4(g.color)))
            .collect()
    };
    match p {
        Paint::Solid(c) => json!(hex4(*c)),
        Paint::Linear {
            from,
            to,
            stops: s,
            spread,
        } => json!({
            "kind": "linear", "x0": from.0, "y0": from.1, "x1": to.0, "y1": to.1,
            "stops": stops(s), "spread": spread.word(),
        }),
        Paint::Radial {
            center,
            radius,
            stops: s,
            spread,
            warp,
        } => json!({
            "kind": "radial", "x0": center.0, "y0": center.1, "radius": radius,
            "stops": stops(s), "stretched": warp.is_some(), "spread": spread.word(),
        }),
        Paint::Pattern(p) => json!({
            "kind": "pattern", "scale": p.scale, "angle": p.angle,
            "offset_x": p.offset.0, "offset_y": p.offset.1, "alpha": p.alpha,
        }),
    }
}

fn stroke_json(s: &StrokeStyle) -> Value {
    use nvp_core::pathbrush::PathBrush;
    let brush = match s.brush {
        None => json!("none"),
        Some(PathBrush::Tapered { start, end }) => {
            json!({"brush": "tapered", "taper_start": start, "taper_end": end})
        }
        Some(PathBrush::Stamp {
            shape,
            spacing,
            follow,
            size_jitter,
            offset_jitter,
            seed,
        }) => json!({
            "brush": super::editing::stamp_word(shape), "spacing": spacing, "follow": follow,
            "size_jitter": size_jitter, "offset_jitter": offset_jitter, "seed": seed,
        }),
    };
    let arrow = |a: &Option<nvp_core::Arrow>| match a {
        None => json!("none"),
        Some(a) => json!({
            "shape": a.shape.id(), "scale": a.scale,
            "place": a.place.id(),
        }),
    };
    json!({
        "paint": paint_json(&s.paint),
        "width": s.width,
        "cap": match s.cap { LineCap::Butt => "butt", LineCap::Round => "round", LineCap::Square => "square" },
        "join": match s.join { LineJoin::Miter => "miter", LineJoin::Round => "round", LineJoin::Bevel => "bevel" },
        "miter_limit": s.miter_limit,
        "dash": s.dash,
        "dash_offset": s.opts.dash_offset,
        "brush": brush,
        "stroke_align": match s.opts.align {
            nvp_core::StrokeAlign::Inside => "inside",
            nvp_core::StrokeAlign::Outside => "outside",
            _ => "centre",
        },
        "arrow_start": arrow(&s.opts.arrow_start),
        "arrow_end": arrow(&s.opts.arrow_end),
        "width_profile_points": s.opts.profile.as_ref().map(|p| p.points.iter().flat_map(|(a, b)| [*a, *b]).collect::<Vec<_>>()),
    })
}

pub(super) fn vector_json(v: &VectorData) -> Value {
    let paths: Vec<Value> = v
        .paths
        .iter()
        .map(|p| {
            let nodes: Vec<f32> = p
                .nodes
                .iter()
                .flat_map(|n| {
                    let i = n.h_in.unwrap_or((n.x, n.y));
                    let o = n.h_out.unwrap_or((n.x, n.y));
                    [n.x, n.y, i.0, i.1, o.0, o.1]
                })
                .collect();
            let hidden: Vec<usize> = (0..p.segment_count())
                .filter(|&s| p.edge_hidden(s))
                .collect();
            if hidden.is_empty() {
                json!({"closed": p.closed, "nodes": nodes})
            } else {
                json!({"closed": p.closed, "nodes": nodes, "hidden_segments": hidden})
            }
        })
        .collect();
    let extras: Vec<Value> = v
        .extras
        .iter()
        .map(|e| {
            let what = match &e.kind {
                nvp_core::vector::ExtraKind::Fill(p) => json!({"fill": paint_json(p)}),
                nvp_core::vector::ExtraKind::Stroke(s) => json!({"stroke": stroke_json(s)}),
            };
            json!({"entry": what, "opacity": e.opacity, "visible": e.visible})
        })
        .collect();
    json!({
        "paths": paths,
        "fill": v.fill.as_ref().map_or(json!("none"), paint_json),
        "stroke": v.stroke.as_ref().map_or(json!("none"), stroke_json),
        "even_odd": v.fill_rule == nvp_core::vector::FillRule::EvenOdd,
        "overprint": v.overprint,
        "appearance_extras": extras,
    })
}

fn span_json(s: &nvp_core::SpanStyle) -> Value {
    let mut m = Map::new();
    if let Some(v) = s.bold {
        m.insert("bold".into(), json!(v));
    }
    if let Some(v) = s.italic {
        m.insert("italic".into(), json!(v));
    }
    if let Some(v) = s.underline {
        m.insert("underline".into(), json!(v));
    }
    if let Some(v) = s.strike {
        m.insert("strike".into(), json!(v));
    }
    if let Some(v) = s.color {
        m.insert("color".into(), json!(hex4(v)));
    }
    if let Some(v) = s.size {
        m.insert("size".into(), json!(v));
    }
    if let Some(v) = &s.family {
        m.insert("font".into(), json!(v));
    }
    if let Some(v) = s.style {
        m.insert("char_style".into(), json!(v));
    }
    if let Some(f) = &s.features {
        m.insert(
            "features".into(),
            json!(
                f.iter()
                    .map(|f| format!("{}={}", f.tag_str(), f.value))
                    .collect::<Vec<_>>()
            ),
        );
    }
    Value::Object(m)
}

fn para_json(p: &nvp_core::ParaFormat) -> Value {
    let mut m = Map::new();
    let mut num = |k: &str, v: Option<f32>| {
        if let Some(v) = v {
            m.insert(k.into(), json!(v));
        }
    };
    num("first_indent", p.first_indent);
    num("left_indent", p.left_indent);
    num("right_indent", p.right_indent);
    num("space_before", p.space_before);
    num("space_after", p.space_after);
    num("line_spacing", p.line_spacing);
    if let Some(a) = p.align {
        m.insert("align".into(), json!(align_word(a)));
    }
    if let Some(t) = p.tabs {
        m.insert(
            "tabs".into(),
            json!(
                t.as_slice()
                    .iter()
                    .map(|s| format!("{}:{}", s.pos, super::editing::tab_word(s.kind)))
                    .collect::<Vec<_>>()
            ),
        );
    }
    if let Some(d) = p.drop_cap {
        m.insert("drop_cap_lines".into(), json!(d.lines));
        m.insert("drop_cap_chars".into(), json!(d.chars));
    }
    if let Some(l) = p.list {
        m.insert("list".into(), json!(super::editing::list_word(l.kind)));
        m.insert("list_level".into(), json!(l.level));
    }
    if let Some(s) = p.style {
        m.insert("para_style".into(), json!(s));
    }
    let t = &p.typo;
    if let Some(v) = t.hyphenate {
        m.insert("hyphenate".into(), json!(v));
    }
    if let Some(v) = t.widows {
        m.insert("widows".into(), json!(v));
    }
    if let Some(v) = t.orphans {
        m.insert("orphans".into(), json!(v));
    }
    if let Some(v) = t.keep_together {
        m.insert("keep_together".into(), json!(v));
    }
    if let Some(v) = t.keep_with_next {
        m.insert("keep_with_next".into(), json!(v));
    }
    if let Some(v) = t.snap_to_grid {
        m.insert("snap_to_grid".into(), json!(v));
    }
    if let Some(v) = t.word_spacing {
        m.insert("word_spacing".into(), json!(v));
    }
    if let Some(v) = t.letter_spacing {
        m.insert("letter_spacing".into(), json!(v));
    }
    Value::Object(m)
}

fn align_word(a: nvp_core::TextAlign) -> &'static str {
    match a {
        nvp_core::TextAlign::Center => "center",
        nvp_core::TextAlign::Right => "right",
        nvp_core::TextAlign::Justify => "justify",
        _ => "left",
    }
}

fn text_json(ui: &Ui, id: LayerId, d: &TextData) -> Value {
    let spans: Vec<Value> = d
        .spans
        .iter()
        .map(|s| {
            json!({
                "start": letter_of(&d.text, s.start), "end": letter_of(&d.text, s.end),
                "style": span_json(&s.style),
            })
        })
        .collect();
    let mut paragraphs = Vec::new();
    let mut start = 0usize;
    for (i, part) in d.text.split('\n').enumerate() {
        let f = d.para_format(i);
        if !f.is_default() {
            paragraphs.push(json!({
                "index": i, "start": letter_of(&d.text, start), "format": para_json(&f),
            }));
        }
        start += part.len() + 1;
    }
    let frame = ui.doc.frame(id).map(|f| {
        json!({
            "auto_size": f.auto_size, "width": f.width, "height": f.height,
            "insets": f.insets,
            "v_align": match f.v_align {
                nvp_core::VAlign::Centre => "centre",
                nvp_core::VAlign::Bottom => "bottom",
                nvp_core::VAlign::Justify => "justify",
                _ => "top",
            },
            "columns": f.columns, "gutter": f.gutter,
            "baseline_grid": f.baseline_grid.map(|g| json!({"first": g.first, "step": g.step})),
        })
    });
    let overflow = ui.doc.text_part(id).is_some_and(|(f, t)| {
        ui.fonts.get().is_some_and(|lib| {
            nvp_text::render_in(lib, &t.resolved(ui.doc.styles()), Some(&f))
                .is_ok_and(|r| r.overflow)
        })
    });
    json!({
        "text": d.text,
        "letters": d.text.chars().count(),
        "font": d.family, "size": d.size, "color": hex4(d.color),
        "bold": d.bold, "italic": d.italic, "align": align_word(d.align),
        "line_spacing": d.line_spacing, "letter_spacing": d.letter_spacing,
        "width": d.box_width,
        "features": d.features.iter().map(|f| format!("{}={}", f.tag_str(), f.value)).collect::<Vec<_>>(),
        "spans": spans,
        "paragraphs": paragraphs,
        "frame": frame,
        "linked_frames": ui.doc.chain_of(id).iter().map(|l| l.0).collect::<Vec<_>>(),
        "on_path": d.path.as_ref().map(|p| json!({"shape": p.layer.map(|l| l.0), "offset": p.start, "spacing": p.spacing, "flip": p.flip})),
        "toc": d.toc.is_some(), "index": d.index.is_some(), "footnote_area": d.footnote_area,
        "overflow": overflow,
    })
}

fn fill_json(f: &FillData) -> Value {
    let rgb = |c: [f32; 3]| {
        let e = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        format!("#{:02x}{:02x}{:02x}", e(c[0]), e(c[1]), e(c[2]))
    };
    match f {
        FillData::Solid { color, alpha } => {
            json!({"kind": "solid", "color": rgb(*color), "alpha": alpha})
        }
        FillData::Gradient {
            shape,
            angle,
            scale,
            center,
            reverse,
            stops,
            seed,
            roughness,
        } => json!({
            "kind": "gradient",
            "shape": GradientShape::label(*shape).to_lowercase(),
            "angle": angle, "scale": scale, "center_x": center[0], "center_y": center[1],
            "reverse": reverse, "seed": seed, "roughness": roughness,
            "stops": stops.iter().map(super::content::stop_text).collect::<Vec<_>>(),
        }),
        FillData::Pattern {
            source,
            scale,
            angle,
            offset,
        } => {
            let mut m = Map::new();
            m.insert("kind".into(), json!("pattern"));
            match source {
                PatternSource::Builtin { kind, a, b } => {
                    let names = ["stripes", "checks", "dots", "grid"];
                    m.insert(
                        "pattern".into(),
                        json!(names.get(*kind as usize).copied().unwrap_or("stripes")),
                    );
                    m.insert("color_a".into(), json!(rgb(*a)));
                    m.insert("color_b".into(), json!(rgb(*b)));
                }
                PatternSource::Image(img) => {
                    m.insert("pattern".into(), json!(img.name));
                    m.insert("picture_size".into(), json!([img.width, img.height]));
                }
            }
            m.insert("scale".into(), json!(scale));
            m.insert("angle".into(), json!(angle));
            m.insert("offset_x".into(), json!(offset[0]));
            m.insert("offset_y".into(), json!(offset[1]));
            Value::Object(m)
        }
    }
}

fn table_json(t: &nvp_core::TableData) -> Value {
    let opt = |c: Option<[u8; 4]>| c.map_or(json!("none"), |c| json!(hex4(c)));
    let cells: Vec<Vec<Value>> = (0..t.rows())
        .map(|r| {
            (0..t.cols())
                .map(|c| match t.cell(r, c) {
                    Some(x) => json!({
                        "text": x.text.text, "fill": opt(x.fill),
                        "size": x.text.size, "bold": x.text.bold, "italic": x.text.italic,
                        "color": hex4(x.text.color),
                        "valign": match x.valign {
                            nvp_core::VAlign::Centre => "centre",
                            nvp_core::VAlign::Bottom => "bottom",
                            _ => "top",
                        },
                        "row_span": x.row_span, "col_span": x.col_span,
                        "merged_into": x.merged_into.map(|(r, c)| [r, c]),
                    }),
                    None => Value::Null,
                })
                .collect()
        })
        .collect();
    json!({
        "rows": t.rows(), "columns": t.cols(),
        "col_widths": t.col_widths, "row_heights": t.row_heights,
        "header_rows": t.header_rows, "header_fill": opt(t.header_fill), "band_fill": opt(t.band_fill),
        "border_width": t.border_width, "border_color": hex4(t.border_color), "padding": t.padding,
        "cells": cells,
    })
}

fn layer_get(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let id = a.layer(ui, "layer")?;
    let Value::Object(mut o) = super::commands::layer_description(ui, id) else {
        return Err(ApiError::new(format!("there is no layer {}", id.0)));
    };
    let Some(l) = ui.doc.layer(id) else {
        return Err(ApiError::new(format!("there is no layer {}", id.0)));
    };
    o.insert("transform".into(), json!(l.transform.params()));
    o.insert("fill_opacity".into(), json!(l.fill_opacity));
    o.insert("parent".into(), json!(l.parent.map(|p| p.0.to_string())));
    if let Some(link) = &l.link {
        o.insert("link".into(), json!(link));
    }
    if let Some(m) = ui.doc.mask(id) {
        o.insert(
            "mask".into(),
            json!({"enabled": l.mask_enabled, "default": m.default_value()}),
        );
    }
    if let Some(b) = l.blend_if {
        o.insert(
            "blend_if".into(),
            json!({"this_layer": b.this, "layer_below": b.under}),
        );
    }
    if let Some(e) = ui.doc.effects(id) {
        o.insert("effects".into(), super::styling::effects_json(e));
    }
    if let Some(adj) = ui.doc.adjustment(id) {
        o.insert("adjustment".into(), super::styling::adjustment_json(adj));
    }
    if let Some(f) = ui.doc.filter(id) {
        o.insert("filter".into(), super::styling::filter_json(f));
    }
    if let Some(f) = ui.doc.fill(id) {
        o.insert("fill".into(), fill_json(f));
    }
    if let Some(v) = ui.doc.vector(id) {
        o.insert("shape".into(), vector_json(v));
    }
    if let Some(t) = ui.doc.text(id) {
        o.insert("text".into(), text_json(ui, id, t));
    }
    if let Some(t) = ui.doc.table(id) {
        o.insert("table".into(), table_json(t));
    }
    if let Some(f) = ui.doc.imageframe(id) {
        o.insert(
            "picture_frame".into(),
            json!({
                "width": f.width, "height": f.height,
                "fit": format!("{:?}", f.fit).to_lowercase(),
                "zoom": f.zoom, "offset_x": f.offset.0, "offset_y": f.offset.1,
                "shape": match f.shape {
                    nvp_core::FrameShape::Rectangle => json!("rectangle"),
                    nvp_core::FrameShape::Ellipse => json!("ellipse"),
                    nvp_core::FrameShape::Rounded(r) => json!({"rounded": r}),
                },
                "picture": f.picture.as_ref().map(|p| [p.width(), p.height()]),
            }),
        );
    }
    if let Some(w) = ui.doc.warp(id) {
        let kind = match &w.kind {
            nvp_core::WarpKind::Perspective { .. } => json!("perspective"),
            nvp_core::WarpKind::Mesh { cols, rows, .. } => {
                json!({"mesh": [cols, rows]})
            }
        };
        o.insert(
            "warp".into(),
            json!({"kind": kind, "src": w.src, "points": super::misc::warp_points(w)}),
        );
    }
    if let Some(w) = ui.doc.wrap(id) {
        o.insert("text_wrap".into(), json!({"margin": w.margin}));
    }
    if let Some(s) = ui.doc.instance_symbol(id) {
        o.insert("symbol_instance".into(), json!(s));
    }
    Ok(Out::json(Value::Object(o)))
}

fn doc_get(ui: &mut Ui, _: &Args) -> Result<Out, ApiError> {
    let c = ui.doc.colour();
    let pages: Vec<Value> = ui
        .doc
        .artboards()
        .iter()
        .enumerate()
        .map(|(i, p)| {
            json!({
                "index": i, "name": p.name, "rect": [p.x, p.y, p.width, p.height],
                "margins": p.margins, "bleed": p.bleed,
                "section": p.section.map(|s| json!({"style": format!("{:?}", s.style), "start": s.start})),
                "label": ui.doc.page_label(i),
                "master": p.master.map(|m| m.0),
                "left_page": ui.doc.facing() && ui.doc.is_left_page(i),
            })
        })
        .collect();
    let (w, h) = ui.doc.canvas_size();
    let develop = ui.doc.develop_source().map(|d| {
        json!({"path": d.path, "settings": d.settings.iter().map(|(k, v)| (k.clone(), json!(v))).collect::<Map<_, _>>()})
    });
    Ok(Out::json(json!({
        "canvas": [w, h],
        "dpi": ui.doc.dpi,
        "depth": match ui.doc.depth() {
            nvp_core::Depth::U8 => 8,
            nvp_core::Depth::U16 => 16,
            nvp_core::Depth::F32 => 32,
        },
        "info": {"title": ui.doc.info().title, "author": ui.doc.info().author},
        "colour": {
            "mode": format!("{:?}", c.mode).to_lowercase(),
            "cmyk_profile": c.cmyk.as_ref().map(|p| p.name.clone()),
            "proof_profile": c.proof.as_ref().map(|p| p.name.clone()),
            "proof": c.proof_on,
            "gamut_warning": c.gamut_warning,
            "intent": format!("{:?}", c.intent).to_lowercase(),
            // The space layers are mixed in (a 32-bit float document always uses linear).
            "blend": ui.doc.blend_space().code(),
        },
        "facing": ui.doc.facing(),
        "pages": pages,
        "page_masters": ui.page_masters().into_iter().map(|(id, n)| json!({"symbol": id, "name": n})).collect::<Vec<_>>(),
        "guides": ui.doc.guides().iter().map(|g| json!({"horizontal": g.horizontal, "position": g.pos})).collect::<Vec<_>>(),
        "develop": develop,
        "view": {
            "zoom_percent": ui.view.zoom * ui.view.ppp * 100.0,
            "rotation": ui.view.rotation.to_degrees(),
            "persona": ui.persona.label(),
            "tool": ui.tool.id(),
            "channel_view": ui.channel_view,
            "quick_mask": ui.quick_mask.is_some(),
        },
    })))
}

fn doc_histogram(ui: &mut Ui, a: &Args) -> Result<Out, ApiError> {
    let (pixels, _) = ui.api_composite();
    let h = nvp_raster::histogram::Histogram::of(&pixels);
    let want = a.int("bins").unwrap_or(64).clamp(0, 256) as usize;
    let names = ["red", "green", "blue", "luminosity"];
    let mut out = Map::new();
    for (c, name) in names.iter().enumerate() {
        let mut ch = Map::new();
        ch.insert("mean".into(), json!(h.mean(c)));
        ch.insert("shadows_clipped".into(), json!(h.share_below(c, 1)));
        ch.insert("highlights_clipped".into(), json!(h.share_above(c, 1)));
        if want > 0 {
            let per = 256usize.div_ceil(want);
            let bins: Vec<f32> = h.bins[c].chunks(per).map(|b| b.iter().sum()).collect();
            ch.insert("bins".into(), json!(bins));
        }
        out.insert((*name).to_string(), Value::Object(ch));
    }
    out.insert("weight".into(), json!(h.weight));
    Ok(Out::json(Value::Object(out)))
}
