//! Controls for the extra stroke options: alignment, width profile and arrowheads (see
//! `nvp_core::strokeopts`). Used by the Stroke panel and the Shape panel; they change a
//! `VectorStyle`, which is applied to all selected shapes like any other look change.

use crate::theme::FieldExt as _;
use nvp_core::{
    Arrow, ArrowPlace, ArrowShape, PathBrush, ProfilePreset, StrokeAlign, StrokeOpts, WidthProfile,
};

use crate::theme::Named as _;

/// What changed in the controls.
#[derive(Clone, Copy, Debug, Default)]
pub struct Edited {
    /// Something changed.
    pub changed: bool,
    /// It was a click on a choice (apply as a finished step) rather than a drag.
    pub discrete: bool,
}

fn arrow_row(ui: &mut egui::Ui, label: &str, arrow: &mut Option<Arrow>, out: &mut Edited) {
    ui.horizontal(|ui| {
        ui.label(label);
        let current = arrow.map_or("None", |a| a.shape.label());
        egui::ComboBox::from_id_salt(label)
            .selected_text(current)
            .width(96.0)
            .show_ui(ui, |ui| {
                if ui.selectable_label(arrow.is_none(), "None").clicked() && arrow.is_some() {
                    *arrow = None;
                    *out = Edited {
                        changed: true,
                        discrete: true,
                    };
                }
                for shape in ArrowShape::ALL {
                    let on = arrow.is_some_and(|a| a.shape == shape);
                    if ui.selectable_label(on, shape.label()).clicked() && !on {
                        let mut a = arrow.unwrap_or(Arrow::new(shape));
                        a.shape = shape;
                        *arrow = Some(a);
                        *out = Edited {
                            changed: true,
                            discrete: true,
                        };
                    }
                }
            })
            .response
            .named(&format!("{label} arrowhead"))
            .on_hover_text("An arrowhead at this end of an open path");
        if let Some(a) = arrow {
            let mut scale = a.scale;
            let r = ui
                .add_field(
                    egui::DragValue::new(&mut scale)
                        .range(0.1..=10.0)
                        .speed(0.02)
                        .prefix("x "),
                )
                .named(&format!("{label} arrow size"))
                .on_hover_text("Size, relative to the line width");
            if r.changed() {
                a.scale = scale;
                out.changed = true;
            }
            let mut place = a.place;
            egui::ComboBox::from_id_salt(format!("{label} place"))
                .selected_text(place.label())
                .width(120.0)
                .show_ui(ui, |ui| {
                    for p in ArrowPlace::ALL {
                        ui.selectable_value(&mut place, p, p.label());
                    }
                })
                .response
                .named(&format!("{label} arrow place"))
                .on_hover_text(
                    "Tip on the end: the tip of the head is at the end of the path (the line is \
                     cut back under it). Beyond the end: the head starts at the end and points \
                     beyond it. Centred on the end: the middle of the head sits on the end point \
                     (a dot or a square on the end, as many SVG markers draw it)",
                );
            if place != a.place {
                a.place = place;
                *out = Edited {
                    changed: true,
                    discrete: true,
                };
            }
        }
    });
}

const EDITOR_SIZE: egui::Vec2 = egui::vec2(220.0, 72.0);
const GRAB: f32 = 9.0;
/// The factor shown at the top of the graph.
const TOP: f32 = 4.0;

fn to_screen(rect: egui::Rect, p: (f32, f32)) -> egui::Pos2 {
    egui::pos2(
        rect.left() + p.0 * rect.width(),
        rect.bottom() - (p.1 / TOP) * rect.height(),
    )
}

/// The profile at screen position `pos`: (position along the path, factor).
fn from_screen(rect: egui::Rect, pos: egui::Pos2) -> (f32, f32) {
    (
        ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0),
        (((rect.bottom() - pos.y) / rect.height()) * TOP).clamp(0.0, TOP),
    )
}

/// A small graph of the line width over the length of the path. Drag a point to move it, press
/// on the curve to add one, double-click or right-click a point to remove it. Dragging reports
/// `changed` without `discrete` (the caller commits when the pointer is released).
pub fn profile_editor(ui: &mut egui::Ui, profile: &mut WidthProfile) -> Edited {
    let mut out = Edited::default();
    let (rect, response) = ui.allocate_exact_size(EDITOR_SIZE, egui::Sense::click_and_drag());
    let response = response
        .named("Width profile graph")
        .on_hover_text("Line width along the path. Drag a point, press to add one, double-click a point to remove it");
    let key = response.id.with("point");
    let hit = |profile: &WidthProfile, pos: egui::Pos2| -> Option<usize> {
        profile
            .points
            .iter()
            .enumerate()
            .map(|(i, p)| (i, to_screen(rect, *p).distance(pos)))
            .filter(|(_, d)| *d <= GRAB)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    };
    let pointer = response.interact_pointer_pos().or(response.hover_pos());
    if let Some(pos) = pointer {
        if response.drag_started_by(egui::PointerButton::Primary) {
            // Where the button went down (the pointer has already moved past the drag
            // threshold when the drag is reported).
            let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or(pos);
            let picked = hit(profile, origin).or_else(|| {
                let (t, f) = from_screen(rect, origin);
                profile.insert(t).inspect(|&i| {
                    profile.points[i].1 = f;
                    out = Edited {
                        changed: true,
                        discrete: false,
                    };
                })
            });
            ui.data_mut(|d| d.insert_temp(key, picked));
        }
        if response.double_clicked() || response.secondary_clicked() {
            if let Some(i) = hit(profile, pos)
                && profile.remove(i)
            {
                out = Edited {
                    changed: true,
                    discrete: true,
                };
            }
        } else if response.dragged_by(egui::PointerButton::Primary) {
            let picked: Option<Option<usize>> = ui.data(|d| d.get_temp(key));
            if let Some(Some(i)) = picked
                && i < profile.points.len()
            {
                let (t, f) = from_screen(rect, pos);
                let last = profile.points.len() - 1;
                // The end points keep their place; the others stay between their neighbours.
                let t = if i == 0 {
                    0.0
                } else if i == last {
                    1.0
                } else {
                    t.clamp(
                        profile.points[i - 1].0 + 0.005,
                        profile.points[i + 1].0 - 0.005,
                    )
                };
                if profile.points[i] != (t, f) {
                    profile.points[i] = (t, f);
                    out = Edited {
                        changed: true,
                        discrete: false,
                    };
                }
            }
        }
    }
    if response.drag_stopped() {
        ui.data_mut(|d| d.insert_temp::<Option<usize>>(key, None));
    }
    // Drawing.
    let painter = ui.painter_at(rect);
    let weak = ui.visuals().weak_text_color();
    painter.rect_filled(rect, 3.0, ui.visuals().extreme_bg_color);
    let one = to_screen(rect, (0.0, 1.0)).y;
    painter.line_segment(
        [egui::pos2(rect.left(), one), egui::pos2(rect.right(), one)],
        egui::Stroke::new(1.0, weak.gamma_multiply(0.4)),
    );
    let curve: Vec<egui::Pos2> = (0..=64)
        .map(|k| {
            let t = k as f32 / 64.0;
            to_screen(rect, (t, profile.factor(t)))
        })
        .collect();
    let accent = ui.visuals().selection.stroke.color;
    painter.add(egui::Shape::line(curve, egui::Stroke::new(1.5, accent)));
    for p in &profile.points {
        painter.circle(
            to_screen(rect, *p),
            3.5,
            ui.visuals().widgets.active.bg_fill,
            egui::Stroke::new(1.0, accent),
        );
    }
    ui.horizontal(|ui| {
        if ui
            .button("Reverse")
            .named("Reverse width profile")
            .on_hover_text("Run the profile backwards along the path")
            .clicked()
        {
            *profile = profile.reversed();
            out = Edited {
                changed: true,
                discrete: true,
            };
        }
        if ui
            .button("Mirror")
            .named("Mirror width profile")
            .on_hover_text("Copy the first half onto the second so both ends look alike")
            .clicked()
        {
            *profile = profile.mirrored();
            out = Edited {
                changed: true,
                discrete: true,
            };
        }
    });
    out
}

/// The dash offset of a dashed outline: how far into the dash pattern the line starts. Live
/// while dragging; the owner of the look commits it as one undo step.
pub fn dash_offset_row(ui: &mut egui::Ui, opts: &mut StrokeOpts) -> Edited {
    let mut out = Edited::default();
    ui.horizontal(|ui| {
        ui.label("Dash offset");
        let r = ui
            .add_field(
                egui::DragValue::new(&mut opts.dash_offset)
                    .range(-1.0e6..=1.0e6)
                    .speed(0.5)
                    .suffix(" px"),
            )
            .on_hover_text("Where in the dash pattern the line starts")
            .named("Dash offset");
        out.changed = r.changed();
    });
    out
}

/// Most numbers in a dash pattern the editor offers (three dash and gap pairs).
pub const MAX_DASH_NUMBERS: usize = 6;

/// A preset dash pattern for a line of `width` px (what the preset buttons fill the list with).
pub fn dash_preset(name: &str, width: f32) -> Vec<f32> {
    let w = width.max(1.0);
    match name {
        "Dashed" => vec![w * 2.0, w * 2.0],
        "Dotted" => vec![0.01, w * 2.0],
        _ => Vec::new(),
    }
}

/// What the dash editor changed.
#[derive(Clone, Debug, PartialEq)]
pub struct DashEdit {
    /// The new alternating dash and gap lengths (empty = a solid line).
    pub dash: Vec<f32>,
    /// A click (preset, add, remove) rather than a drag of a number.
    pub discrete: bool,
    /// The Dotted preset was chosen: the caller also makes the line caps round.
    pub dotted: bool,
}

/// Editable dash pattern: preset buttons (Solid, Dashed, Dotted) that fill a list of up to six
/// lengths (dash, gap, dash, gap ...), one drag value each, and buttons to add or remove a pair.
/// Returns the change, if any; the caller applies it to every selected shape.
pub fn dash_editor(ui: &mut egui::Ui, dash: &[f32], width: f32) -> Option<DashEdit> {
    let mut out = None;
    ui.horizontal_wrapped(|ui| {
        ui.label("Dash pattern");
        for name in ["Solid", "Dashed", "Dotted"] {
            if ui
                .button(name)
                .on_hover_text("Fill the dash list with this preset")
                .clicked()
            {
                out = Some(DashEdit {
                    dash: dash_preset(name, width),
                    discrete: true,
                    dotted: name == "Dotted",
                });
            }
        }
    });
    if dash.is_empty() {
        return out;
    }
    let mut edited = dash.to_vec();
    let mut dragged = false;
    ui.horizontal_wrapped(|ui| {
        for (i, v) in edited.iter_mut().enumerate() {
            let name = if i % 2 == 0 {
                format!("Dash {}", i / 2 + 1)
            } else {
                format!("Gap {}", i / 2 + 1)
            };
            let r = ui
                .add_field(
                    egui::DragValue::new(v)
                        .range(0.0..=10_000.0)
                        .speed(0.25)
                        .suffix(" px"),
                )
                .on_hover_text(name.clone())
                .named(&name);
            dragged |= r.changed();
        }
    });
    if dragged {
        out = Some(DashEdit {
            dash: edited.clone(),
            discrete: false,
            dotted: false,
        });
    }
    ui.horizontal(|ui| {
        let can_add = dash.len() + 2 <= MAX_DASH_NUMBERS;
        let mut longer = dash.to_vec();
        if ui
            .add_enabled(can_add, egui::Button::new("Add dash and gap"))
            .on_hover_text("Add one more dash and gap (up to three of each)")
            .clicked()
        {
            let w = width.max(1.0);
            longer.extend([w * 2.0, w * 2.0]);
            out = Some(DashEdit {
                dash: longer,
                discrete: true,
                dotted: false,
            });
        }
        let can_remove = dash.len() > 2;
        if ui
            .add_enabled(can_remove, egui::Button::new("Remove last pair"))
            .clicked()
        {
            out = Some(DashEdit {
                dash: dash[..dash.len() - 2].to_vec(),
                discrete: true,
                dotted: false,
            });
        }
    });
    out
}

/// Alignment, width profile and arrowheads. `brush` is the stroke's path brush: alignment does
/// not apply to stamp strokes and a width profile replaces a tapered brush's own taper.
pub fn controls(ui: &mut egui::Ui, opts: &mut StrokeOpts, brush: &Option<PathBrush>) -> Edited {
    let mut out = Edited::default();
    let stamp = matches!(brush, Some(PathBrush::Stamp { .. }));
    if !stamp {
        ui.horizontal(|ui| {
            ui.label("Align");
            for a in StrokeAlign::ALL {
                if ui
                    .selectable_label(opts.align == a, a.label())
                    .on_hover_text(match a {
                        StrokeAlign::Centre => "The line is centred on the outline",
                        StrokeAlign::Inside => "The whole line lies inside the outline",
                        StrokeAlign::Outside => "The whole line lies outside the outline",
                    })
                    .clicked()
                    && opts.align != a
                {
                    opts.align = a;
                    out = Edited {
                        changed: true,
                        discrete: true,
                    };
                }
            }
        });
    }
    if brush.is_none() {
        ui.horizontal_wrapped(|ui| {
            ui.label("Width");
            if ui
                .selectable_label(opts.profile.is_none(), "Even")
                .on_hover_text("The line has the same width all along")
                .clicked()
                && opts.profile.is_some()
            {
                opts.profile = None;
                out = Edited {
                    changed: true,
                    discrete: true,
                };
            }
            for preset in ProfilePreset::ALL {
                let on = opts.profile.as_ref() == Some(&WidthProfile::preset(preset));
                if ui.selectable_label(on, preset.label()).clicked() && !on {
                    opts.profile = Some(WidthProfile::preset(preset));
                    out = Edited {
                        changed: true,
                        discrete: true,
                    };
                }
            }
            if opts.profile.is_some()
                && !ProfilePreset::ALL
                    .iter()
                    .any(|p| opts.profile.as_ref() == Some(&WidthProfile::preset(*p)))
            {
                ui.weak("Custom");
            }
        });
        if let Some(profile) = &mut opts.profile {
            let e = profile_editor(ui, profile);
            if e.changed {
                out = e;
            }
        }
    }
    arrow_row(ui, "Start", &mut opts.arrow_start, &mut out);
    arrow_row(ui, "End", &mut opts.arrow_end, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dragging_in_the_profile_graph_moves_and_adds_points() {
        let ctx = egui::Context::default();
        let mut profile = WidthProfile::preset(ProfilePreset::TaperBoth);
        let frame = |ctx: &egui::Context, profile: &mut WidthProfile, events: Vec<egui::Event>| {
            let mut edited = Edited::default();
            let mut rect = egui::Rect::NOTHING;
            let mut out = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    let before = ui.cursor().min;
                    edited = profile_editor(ui, profile);
                    rect = egui::Rect::from_min_size(before, EDITOR_SIZE);
                },
            );
            out.textures_delta.clear();
            (edited, rect)
        };
        let (_, rect) = frame(&ctx, &mut profile, vec![]);
        let middle = to_screen(rect, (0.5, 1.0));
        let up = to_screen(rect, (0.5, 3.0));
        let btn = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(&ctx, &mut profile, vec![egui::Event::PointerMoved(middle)]);
        frame(&ctx, &mut profile, vec![btn(middle, true)]);
        frame(&ctx, &mut profile, vec![egui::Event::PointerMoved(up)]);
        let (e, _) = frame(&ctx, &mut profile, vec![egui::Event::PointerMoved(up)]);
        frame(&ctx, &mut profile, vec![btn(up, false)]);
        assert!(profile.points[1].1 > 2.5, "{:?}", profile.points);
        assert!(!e.discrete, "a drag is committed on release");
        assert_eq!(profile.points.len(), 3);
        // Reverse and mirror keep a valid profile.
        let mut p2 = profile.clone();
        assert!(p2.reversed().points.len() == 3 && p2.sanitize());
    }

    #[test]
    fn the_controls_draw_and_report_no_change_when_nothing_is_clicked() {
        let ctx = egui::Context::default();
        let mut opts = StrokeOpts {
            arrow_end: Some(Arrow::new(ArrowShape::Circle)),
            profile: Some(WidthProfile::preset(ProfilePreset::Bulge)),
            ..StrokeOpts::default()
        };
        let before = opts.clone();
        let mut edited = Edited::default();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            edited = controls(ui, &mut opts, &None);
            controls(
                ui,
                &mut opts,
                &Some(PathBrush::stamp(nvp_core::StampShape::Star)),
            );
        });
        out.textures_delta.clear();
        assert!(!edited.changed);
        assert_eq!(opts, before);
    }
}
