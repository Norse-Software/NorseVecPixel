//! The extra fills and strokes of the Appearance panel.
//!
//! A shape keeps its own `fill` and `stroke` (the first fill and the first stroke); the entries
//! edited here are the `VectorData::extras` drawn over them, last on top. Boolean operations, the
//! Node tool, the look diff of the Shape panel and the Stroke panel all work on the shape's own
//! fill and stroke; extras travel along with a shape that is moved, transformed, copied or edited.
//! A boolean or pathfinder result is built from the new paths and the look of one source shape,
//! and keeps at most the extra entries of that shape (they are never merged from several shapes).

use crate::theme::FieldExt as _;
use nvp_core::{
    Extra, ExtraKind, GradientStop, MAX_EXTRAS, Paint, PatternPaint, Spread, StrokeAlign,
    StrokeStyle, VectorData,
};

use crate::app::Ui;
use crate::theme::Named;
use crate::vectorui::FillKind;

/// One change to the extra entries of a shape. Every variant is a plain setter or a list edit, so
/// applying it again to the result of a live edit is harmless.
#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    AddFill([u8; 4]),
    AddStroke([u8; 4], f32),
    Remove(usize),
    /// Towards the top of the stack (later = drawn later).
    Up(usize),
    Down(usize),
    Visible(usize, bool),
    Opacity(usize, f32),
    /// The colour of a solid fill or stroke (a gradient becomes solid).
    Colour(usize, [u8; 4]),
    Width(usize, f32),
    Align(usize, StrokeAlign),
    /// Changes the paint to another kind (solid, linear, radial, pattern), keeping the colours;
    /// gradients are placed over the shape's box.
    Kind(usize, FillKind),
    /// The colour stops of a gradient entry.
    Stops(usize, Vec<GradientStop>),
    /// The spread (pad, reflect, repeat) of a gradient entry.
    Spread(usize, Spread),
    /// The settings of a pattern entry.
    Pattern(usize, PatternPaint),
    Clear,
}

/// Applies `op` to a copy of the shape. A wrong index changes nothing.
pub fn apply_op(d: &VectorData, op: &Op) -> VectorData {
    let mut d = d.clone();
    let n = d.extras.len();
    match op {
        Op::AddFill(c) => {
            if n < MAX_EXTRAS {
                d.extras.push(Extra::fill(Paint::Solid(*c)));
            }
        }
        Op::AddStroke(c, w) => {
            if n < MAX_EXTRAS {
                d.extras
                    .push(Extra::stroke(StrokeStyle::solid(*c, w.clamp(0.0, 2000.0))));
            }
        }
        Op::Remove(i) if *i < n => {
            d.extras.remove(*i);
        }
        Op::Up(i) if *i + 1 < n => d.extras.swap(*i, *i + 1),
        Op::Down(i) if *i > 0 && *i < n => d.extras.swap(*i, *i - 1),
        Op::Visible(i, v) if *i < n => d.extras[*i].visible = *v,
        Op::Opacity(i, o) if *i < n => d.extras[*i].opacity = o.clamp(0.0, 1.0),
        Op::Colour(i, c) if *i < n => match &mut d.extras[*i].kind {
            ExtraKind::Fill(p) => *p = Paint::Solid(*c),
            ExtraKind::Stroke(s) => s.paint = Paint::Solid(*c),
        },
        Op::Width(i, w) if *i < n => {
            if let ExtraKind::Stroke(s) = &mut d.extras[*i].kind {
                s.width = w.clamp(0.0, 2000.0);
            }
        }
        Op::Align(i, a) if *i < n => {
            if let ExtraKind::Stroke(s) = &mut d.extras[*i].kind {
                s.opts.align = *a;
            }
        }
        Op::Kind(i, k) if *i < n => {
            let b = nvp_vector::bounds(&d).unwrap_or(nvp_core::Rect {
                x0: 0.0,
                y0: 0.0,
                x1: 100.0,
                y1: 100.0,
            });
            if let Some(p) = paint_mut(&mut d.extras[*i]) {
                *p = crate::vectorui::paint_of_kind(p, *k, b);
            }
        }
        Op::Stops(i, new) if *i < n => {
            if let Some(Paint::Linear { stops, .. } | Paint::Radial { stops, .. }) =
                paint_mut(&mut d.extras[*i])
            {
                stops.clone_from(new);
            }
        }
        Op::Spread(i, sp) if *i < n => {
            if let Some(Paint::Linear { spread, .. } | Paint::Radial { spread, .. }) =
                paint_mut(&mut d.extras[*i])
            {
                *spread = *sp;
            }
        }
        Op::Pattern(i, pp) if *i < n => {
            if let Some(p @ Paint::Pattern(_)) = paint_mut(&mut d.extras[*i]) {
                *p = Paint::Pattern(pp.clone());
            }
        }
        Op::Clear => d.extras.clear(),
        _ => {}
    }
    d
}

fn paint_mut(e: &mut Extra) -> Option<&mut Paint> {
    Some(match &mut e.kind {
        ExtraKind::Fill(p) => p,
        ExtraKind::Stroke(s) => &mut s.paint,
    })
}

fn paint_ref(k: &ExtraKind) -> &Paint {
    match k {
        ExtraKind::Fill(p) => p,
        ExtraKind::Stroke(s) => &s.paint,
    }
}

fn kind_of(p: &Paint) -> FillKind {
    match p {
        Paint::Solid(_) => FillKind::Solid,
        Paint::Linear { .. } => FillKind::Linear,
        Paint::Radial { .. } => FillKind::Radial,
        Paint::Pattern(_) => FillKind::Pattern,
    }
}

fn first_colour(p: &Paint) -> [u8; 4] {
    match p {
        Paint::Solid(c) => *c,
        Paint::Linear { stops, .. } | Paint::Radial { stops, .. } => {
            stops.first().map_or([0, 0, 0, 255], |s| s.color)
        }
        Paint::Pattern(pp) => crate::vectorui::pattern_colour(pp),
    }
}

/// What the panel did this frame.
#[derive(Default)]
pub struct Edit {
    pub changed: bool,
    /// A click on a button or a choice: finish the undo step now instead of when the pointer is up.
    pub discrete: bool,
}

/// The list of extra entries of the selected shapes, with the buttons that edit it. The entries
/// shown are those of the last selected shape; an edit is made on the same entry of every
/// selected shape.
pub fn extras_editor(ui: &mut egui::Ui, app: &mut Ui) -> Edit {
    let ids = app.selected_shapes();
    let mut out = Edit::default();
    let Some(shown) = ids
        .last()
        .and_then(|id| app.doc.vector(*id))
        .map(|d| d.extras.clone())
    else {
        return out;
    };
    ui.add_space(6.0);
    ui.separator();
    ui.strong("More fills and strokes");
    ui.weak("Drawn over the fill and stroke above, the last one on top.");
    let mut ops: Vec<(Op, bool)> = Vec::new();
    for (i, e) in shown.iter().enumerate().rev() {
        let (is_stroke, colour) = match &e.kind {
            ExtraKind::Fill(p) => (false, first_colour(p)),
            ExtraKind::Stroke(s) => (true, first_colour(&s.paint)),
        };
        let kind = if is_stroke { "Stroke" } else { "Fill" };
        let name = format!("{kind} {}", i + 1);
        ui.horizontal(|ui| {
            let mut visible = e.visible;
            if ui
                .checkbox(&mut visible, "")
                .named(&format!("Show {name}"))
                .on_hover_text("Show or hide")
                .changed()
            {
                ops.push((Op::Visible(i, visible), true));
            }
            if matches!(paint_ref(&e.kind), Paint::Solid(_)) {
                let mut c = colour;
                if crate::colorui::colour_popup(ui, &format!("{name} colour"), &mut c, true).changed
                {
                    ops.push((Op::Colour(i, c), false));
                }
            }
            ui.label(&name);
            let mut pct = e.opacity * 100.0;
            if ui
                .add_field(
                    egui::DragValue::new(&mut pct)
                        .range(0.0..=100.0)
                        .speed(0.5)
                        .suffix(" %"),
                )
                .named(&format!("{name} opacity"))
                .on_hover_text("Opacity of this entry")
                .changed()
            {
                ops.push((Op::Opacity(i, pct / 100.0), false));
            }
            if let ExtraKind::Stroke(s) = &e.kind {
                let mut w = s.width;
                if ui
                    .add_field(
                        egui::DragValue::new(&mut w)
                            .range(0.0..=2000.0)
                            .speed(0.1)
                            .suffix(" px"),
                    )
                    .named(&format!("{name} width"))
                    .on_hover_text("Line width")
                    .changed()
                {
                    ops.push((Op::Width(i, w), false));
                }
            }
        });
        ui.horizontal(|ui| {
            ui.add_space(24.0);
            if let ExtraKind::Stroke(s) = &e.kind {
                egui::ComboBox::from_id_salt(("extra_align", i))
                    .selected_text(s.opts.align.label())
                    .width(80.0)
                    .show_ui(ui, |ui| {
                        for a in StrokeAlign::ALL {
                            if ui.selectable_label(s.opts.align == a, a.label()).clicked()
                                && s.opts.align != a
                            {
                                ops.push((Op::Align(i, a), true));
                            }
                        }
                    })
                    .response
                    .named(&format!("{name} alignment"))
                    .on_hover_text("Where the line lies in relation to the outline");
            }
            if ui
                .add_enabled(i + 1 < shown.len(), egui::Button::new("Up"))
                .named(&format!("Move {name} up"))
                .clicked()
            {
                ops.push((Op::Up(i), true));
            }
            if ui
                .add_enabled(i > 0, egui::Button::new("Down"))
                .named(&format!("Move {name} down"))
                .clicked()
            {
                ops.push((Op::Down(i), true));
            }
            if ui
                .button("Delete")
                .named(&format!("Delete {name}"))
                .clicked()
            {
                ops.push((Op::Remove(i), true));
            }
        });
        // The kind of paint, and the details of a gradient or a pattern.
        let paint = paint_ref(&e.kind);
        let now = kind_of(paint);
        ui.horizontal_wrapped(|ui| {
            ui.add_space(24.0);
            for (k, label) in [
                (FillKind::Solid, "Solid"),
                (FillKind::Linear, "Linear"),
                (FillKind::Radial, "Radial"),
                (FillKind::Pattern, "Pattern"),
            ] {
                if ui
                    .selectable_label(now == k, label)
                    .named(&format!("{name} paint {label}"))
                    .clicked()
                    && now != k
                {
                    ops.push((Op::Kind(i, k), true));
                }
            }
        });
        match paint {
            Paint::Linear { stops, spread, .. } | Paint::Radial { stops, spread, .. } => {
                if let Some(sp) = crate::vectorui::spread_row(ui, *spread) {
                    ops.push((Op::Spread(i, sp), true));
                }
                let mut message = None;
                let edited = crate::vectorui::stop_editor(
                    ui,
                    stops,
                    &mut app.gradient_presets,
                    &mut message,
                );
                if message.is_some() {
                    app.message = message;
                }
                if let Some((new, discrete)) = edited {
                    ops.push((Op::Stops(i, new), discrete));
                }
            }
            Paint::Pattern(pp) => {
                if let Some((new, discrete)) =
                    crate::vectorui::pattern_panel(ui, pp, &mut app.patterns)
                {
                    ops.push((Op::Pattern(i, new), discrete));
                }
            }
            Paint::Solid(_) => {}
        }
    }
    ui.horizontal(|ui| {
        let colour = app.vector_style.fill;
        let line = app.vector_style.stroke;
        if ui
            .add_enabled(shown.len() < MAX_EXTRAS, egui::Button::new("Add Fill"))
            .named("Add another fill")
            .clicked()
        {
            ops.push((Op::AddFill([colour[0], colour[1], colour[2], 255]), true));
        }
        if ui
            .add_enabled(shown.len() < MAX_EXTRAS, egui::Button::new("Add Stroke"))
            .named("Add another stroke")
            .clicked()
        {
            let w = app.vector_style.width.max(1.0);
            ops.push((Op::AddStroke([line[0], line[1], line[2], 255], w), true));
        }
        if ui
            .add_enabled(!shown.is_empty(), egui::Button::new("Clear"))
            .named("Remove all extra fills and strokes")
            .clicked()
        {
            ops.push((Op::Clear, true));
        }
    });
    for (op, discrete) in ops {
        out.changed = true;
        out.discrete |= discrete;
        app.edit_shapes_live(&ids, move |d| apply_op(d, &op));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> VectorData {
        VectorData::default()
    }

    #[test]
    fn entries_are_added_reordered_and_removed() {
        let mut d = apply_op(&base(), &Op::AddFill([255, 0, 0, 255]));
        d = apply_op(&d, &Op::AddStroke([0, 0, 255, 255], 3.0));
        assert_eq!(d.extras.len(), 2);
        d = apply_op(&d, &Op::Up(0));
        assert!(matches!(d.extras[1].kind, ExtraKind::Fill(_)));
        d = apply_op(&d, &Op::Down(1));
        assert!(matches!(d.extras[0].kind, ExtraKind::Fill(_)));
        // Edges and wrong indices change nothing.
        assert_eq!(apply_op(&d, &Op::Up(1)), d);
        assert_eq!(apply_op(&d, &Op::Down(0)), d);
        assert_eq!(apply_op(&d, &Op::Remove(9)), d);
        d = apply_op(&d, &Op::Remove(0));
        assert_eq!(d.extras.len(), 1);
        d = apply_op(&d, &Op::Clear);
        assert!(d.extras.is_empty());
    }

    #[test]
    fn settings_apply_only_where_they_make_sense() {
        let mut d = apply_op(&base(), &Op::AddFill([1, 2, 3, 255]));
        d = apply_op(&d, &Op::AddStroke([4, 5, 6, 255], 2.0));
        d = apply_op(&d, &Op::Width(0, 9.0));
        d = apply_op(&d, &Op::Align(0, StrokeAlign::Inside));
        match &d.extras[0].kind {
            ExtraKind::Fill(p) => assert_eq!(*p, Paint::Solid([1, 2, 3, 255])),
            ExtraKind::Stroke(_) => panic!("order changed"),
        }
        d = apply_op(&d, &Op::Width(1, 9.0));
        d = apply_op(&d, &Op::Align(1, StrokeAlign::Outside));
        d = apply_op(&d, &Op::Opacity(1, 7.0));
        d = apply_op(&d, &Op::Visible(1, false));
        d = apply_op(&d, &Op::Colour(1, [9, 9, 9, 255]));
        let e = &d.extras[1];
        assert_eq!((e.opacity, e.visible), (1.0, false));
        let ExtraKind::Stroke(s) = &e.kind else {
            panic!("stroke")
        };
        assert_eq!(s.width, 9.0);
        assert_eq!(s.opts.align, StrokeAlign::Outside);
        assert_eq!(s.paint, Paint::Solid([9, 9, 9, 255]));
    }

    #[test]
    fn the_list_has_a_limit() {
        let mut d = base();
        for _ in 0..MAX_EXTRAS + 5 {
            d = apply_op(&d, &Op::AddFill([0, 0, 0, 255]));
        }
        assert_eq!(d.extras.len(), MAX_EXTRAS);
    }

    #[test]
    fn a_live_edit_of_the_list_is_one_undo_step_for_all_selected_shapes() {
        let mut ui = crate::app::Ui::demo();
        let mk = |ui: &mut Ui, name: &str| {
            let sq = nvp_core::SubPath {
                nodes: vec![
                    nvp_core::Node::corner(0.0, 0.0),
                    nvp_core::Node::corner(20.0, 0.0),
                    nvp_core::Node::corner(20.0, 20.0),
                    nvp_core::Node::corner(0.0, 20.0),
                ],
                closed: true,
            };
            ui.add_shape(name, vec![sq]);
            ui.selected.expect("selected")
        };
        let a = mk(&mut ui, "A");
        let b = mk(&mut ui, "B");
        ui.commit_vector_edit("settle");
        let before = ui.history.labels().count();
        let ids = vec![a, b];
        ui.edit_shapes_live(&ids, |d| apply_op(d, &Op::AddFill([1, 2, 3, 255])));
        ui.edit_shapes_live(&ids, |d| apply_op(d, &Op::Opacity(0, 0.5)));
        ui.commit_vector_edit("Edit appearance");
        assert_eq!(ui.history.labels().count(), before + 1);
        for id in [a, b] {
            let v = ui.doc.vector(id).expect("shape");
            assert_eq!((v.extras.len(), v.extras[0].opacity), (1, 0.5));
        }
        ui.undo();
        for id in [a, b] {
            assert!(ui.doc.vector(id).expect("shape").extras.is_empty());
        }
    }

    #[test]
    fn an_extra_stroke_can_be_a_gradient_a_pattern_and_back() {
        let sq = nvp_vector::rectangle(10.0, 10.0, 90.0, 50.0);
        let mut d = VectorData {
            paths: vec![sq],
            ..VectorData::default()
        };
        d = apply_op(&d, &Op::AddStroke([1, 2, 3, 255], 6.0));
        d = apply_op(&d, &Op::Kind(0, FillKind::Radial));
        let ExtraKind::Stroke(s) = &d.extras[0].kind else {
            panic!("stroke")
        };
        let Paint::Radial { center, stops, .. } = &s.paint else {
            panic!("radial: {:?}", s.paint)
        };
        assert_eq!(*center, (50.0, 30.0), "placed over the shape's box");
        assert_eq!(stops[0].color, [1, 2, 3, 255], "keeps the colour");
        let new = vec![
            GradientStop {
                pos: 0.0,
                color: [255, 0, 0, 255],
            },
            GradientStop {
                pos: 1.0,
                color: [0, 0, 255, 255],
            },
        ];
        d = apply_op(&d, &Op::Stops(0, new.clone()));
        d = apply_op(&d, &Op::Spread(0, Spread::Reflect));
        let ExtraKind::Stroke(s) = &d.extras[0].kind else {
            panic!()
        };
        assert!(matches!(&s.paint, Paint::Radial { stops, spread, .. }
                if *stops == new && *spread == Spread::Reflect));
        // Stops, spread and pattern settings on the wrong kind change nothing.
        let pp = PatternPaint::builtin(1, [0.0; 3], [1.0; 3], 16.0);
        assert_eq!(apply_op(&d, &Op::Pattern(0, pp.clone())), d);
        d = apply_op(&d, &Op::Kind(0, FillKind::Pattern));
        d = apply_op(&d, &Op::Pattern(0, pp.clone()));
        let ExtraKind::Stroke(s) = &d.extras[0].kind else {
            panic!()
        };
        assert_eq!(s.paint, Paint::Pattern(pp));
        assert_eq!(apply_op(&d, &Op::Stops(0, new)), d);
        d = apply_op(&d, &Op::Kind(0, FillKind::Solid));
        assert!(matches!(
            &d.extras[0].kind,
            ExtraKind::Stroke(StrokeStyle {
                paint: Paint::Solid(_),
                ..
            })
        ));
        assert_eq!(apply_op(&d, &Op::Kind(5, FillKind::Linear)), d);
    }

    #[test]
    fn a_gradient_extra_stroke_renders_saves_and_exports() {
        let mut data = VectorData {
            paths: vec![nvp_vector::rectangle(30.0, 30.0, 170.0, 70.0)],
            ..VectorData::default()
        };
        data.fill = None;
        data = apply_op(&data, &Op::AddStroke([0, 0, 0, 255], 20.0));
        data = apply_op(&data, &Op::Kind(0, FillKind::Linear));
        data = apply_op(
            &data,
            &Op::Stops(
                0,
                vec![
                    GradientStop {
                        pos: 0.0,
                        color: [255, 0, 0, 255],
                    },
                    GradientStop {
                        pos: 1.0,
                        color: [0, 0, 255, 255],
                    },
                ],
            ),
        );
        // Render: the left side of the outline is red, the right side blue.
        let r = nvp_vector::render(&data, None).expect("render");
        let at = |x: f32, y: f32| {
            let px = (x - r.origin.0 as f32).round() as usize;
            let py = (y - r.origin.1 as f32).round() as usize;
            let i = (py * r.width as usize + px) * 4;
            [r.rgba[i], r.rgba[i + 1], r.rgba[i + 2], r.rgba[i + 3]]
        };
        let (left, right) = (at(32.0, 50.0), at(168.0, 50.0));
        assert!(left[0] > 200 && left[2] < 60, "{left:?}");
        assert!(right[2] > 200 && right[0] < 60, "{right:?}");
        // SVG: a gradient definition used by the stroke.
        let mut ui = crate::app::Ui::demo();
        ui.add_shape("G", data.paths.clone());
        let id = ui.selected.expect("selected");
        ui.edit_shapes(&[id], "t", |_| data.clone());
        let (svg, notes) = nvp_io::svg_shapes::to_svg(&ui.doc);
        assert!(svg.contains("<linearGradient"), "{svg}");
        assert!(svg.contains("stroke=\"url(#"), "{svg}");
        assert!(
            !notes.iter().any(|n| n.contains("'G'")),
            "the shape itself is written: {notes:?}"
        );
        // PDF: written without refusing.
        let fonts = nvp_text::FontLibrary::empty();
        let (pdf, _) =
            nvp_pdf::pdf_bytes(&ui.doc, &fonts, &nvp_pdf::PdfOptions::default()).expect("pdf");
        assert!(pdf.starts_with(b"%PDF"));
        assert!(
            pdf.windows(9).any(|w| w == b"/Shading ")
                || pdf.windows(12).any(|w| w == b"/ShadingType"),
            "a native gradient"
        );
        // .nvp: the entry survives a save and load.
        let path = std::env::temp_dir().join(format!("nvp-extra-grad-{}.nvp", std::process::id()));
        nvp_io::nvp::save(&path, &ui.doc).expect("save");
        let back = nvp_io::nvp::load(&path).expect("open");
        std::fs::remove_file(&path).ok();
        assert_eq!(back.vector(id).map(|v| v.extras.clone()), Some(data.extras));
    }
}
