//! The panel parts of frame-by-frame animation, layer time and markers: the Inspector's Time
//! and Frames sections, the timeline's Cels and Markers menus, the precomp breadcrumb, cel
//! strips and clip bars on the layer rows, and marker flags on the ruler.
//!
//! Everything here only draws and calls `Ui` methods (`frames.rs`, `clocks.rs`); one gesture is
//! one undo step.

use egui::{Color32, Pos2, Rect, Sense, Stroke, pos2, vec2};
use nvp_core::LayerId;
use nvp_core::anim::{LoopMode, MARKER_COLOURS, Time, parent_time};

use super::timeline::Lane;
use crate::app::Ui;
use crate::theme;

fn caption(ui: &mut egui::Ui, t: &str) {
    ui.label(
        egui::RichText::new(t)
            .small()
            .color(theme::tokens().text_dim),
    );
}

/// The Inspector's Time section: the layer's own clock (start, speed, reverse, loop, freeze,
/// time remap, speed ramp). Folded until opened.
pub fn time_section(ui: &mut egui::Ui, app: &mut Ui, id: LayerId) {
    let setup = app.doc.anim().setup;
    let fps = setup.fps;
    let map = app.anim_time_map(id);
    let badge = app.anim_clock_badge(id);
    let title = match &badge {
        Some(b) if !b.is_empty() => format!("Time ({b})"),
        _ => "Time".to_string(),
    };
    egui::CollapsingHeader::new(title)
        .id_salt(("anim_time_section", id))
        .default_open(badge.is_some())
        .show(ui, |ui| {
            let mut m = map.clone();
            let mut changed = false;
            let mut start = fps.frame_at(m.offset);
            ui.horizontal(|ui| {
                ui.label("Starts at frame");
                let r = ui.add(egui::DragValue::new(&mut start).range(-100_000..=100_000).speed(0.25));
                if theme::label_as(r, "Starts at frame").changed() {
                    m.offset = fps.frame_time(start);
                    changed = true;
                }
            });
            let mut pct = m.speed * 100.0;
            ui.horizontal(|ui| {
                ui.label("Speed");
                let r = ui.add(
                    egui::DragValue::new(&mut pct)
                        .range(1.0..=10_000.0)
                        .speed(1.0)
                        .max_decimals(1)
                        .suffix(" %"),
                );
                if theme::label_as(r, "Speed in percent")
                    .on_hover_text("100 % = normal; 50 % plays at half speed (twice as long)")
                    .changed()
                {
                    m.speed = pct / 100.0;
                    changed = true;
                }
            });
            ui.horizontal(|ui| {
                let r = ui.checkbox(&mut m.reverse, "Reverse");
                if theme::label_as(r, "Play backwards").changed() {
                    changed = true;
                }
                let mut frozen = m.freeze.is_some();
                let r = ui.checkbox(&mut frozen, "Freeze frame");
                if theme::label_as(r, "Freeze frame")
                    .on_hover_text("Hold the moment that shows at the playhead")
                    .changed()
                {
                    app.anim_toggle_freeze(id);
                }
            });
            ui.horizontal(|ui| {
                ui.label("After its length");
                let r = egui::ComboBox::from_id_salt(("anim_loop_mode", id))
                    .selected_text(m.mode.label())
                    .show_ui(ui, |ui| {
                        for mode in [LoopMode::Once, LoopMode::Loop, LoopMode::PingPong] {
                            if ui.selectable_value(&mut m.mode, mode, mode.label()).changed() {
                                changed = true;
                            }
                        }
                    });
                theme::label_as(r.response, "Loop mode");
            });
            let mut len = if m.length.0 > 0 {
                fps.frame_at(m.length)
            } else {
                0
            };
            ui.horizontal(|ui| {
                ui.label("Length");
                let r = ui.add(
                    egui::DragValue::new(&mut len)
                        .range(0..=1_000_000)
                        .speed(0.25)
                        .suffix(" frames"),
                );
                if theme::label_as(r, "Clip length in frames")
                    .on_hover_text("0 = the whole timeline")
                    .changed()
                {
                    m.length = fps.frame_time(len);
                    changed = true;
                }
            });
            if changed {
                app.anim_set_time_map(id, Some(m.clone()));
            }
            ui.horizontal(|ui| {
                let label = if map.remap.is_empty() {
                    "Time remap"
                } else {
                    "Remove time remap"
                };
                let r = ui.button(label);
                if theme::named(r, label)
                    .on_hover_text("Keys from timeline time to the layer's own time; ease them for speed ramps")
                    .clicked()
                {
                    app.anim_toggle_remap(id);
                }
                let r = ui.button("Slow down here");
                if theme::named(r, "Speed ramp at the playhead")
                    .on_hover_text("Eases the layer from normal speed to a quarter over one second from the playhead")
                    .clicked()
                {
                    let f = app.anim_frame();
                    let one = fps.as_f64().round() as i64;
                    app.anim_speed_ramp(id, f, f + one.max(1), 1.0, 0.25);
                }
                if badge.is_some() {
                    let r = ui.button("Reset");
                    if theme::named(r, "Reset the layer's time").clicked() {
                        app.anim_set_time_map(id, None);
                    }
                }
            });
        });
}

/// The Inspector's Frames section: make a frame layer, add cels, hold, onion skin.
pub fn frames_section(ui: &mut egui::Ui, app: &mut Ui, id: LayerId) {
    let frame = app.frame_layer_of(id);
    egui::CollapsingHeader::new("Frames")
        .id_salt(("anim_frames_section", id))
        .default_open(frame.is_some())
        .show(ui, |ui| {
            let mut err = None;
            match frame {
                None => {
                    let is_group = app.doc.layer(id).is_some_and(|l| {
                        l.kind == nvp_core::LayerKind::Group && !l.children.is_empty()
                    });
                    let label = if is_group {
                        "Make frame layer of this group"
                    } else {
                        "New frame layer"
                    };
                    let r = ui.button(label);
                    if theme::named(r, label)
                        .on_hover_text(
                            "Draw frame by frame: each child of a frame layer is one drawing (cel)",
                        )
                        .clicked()
                        && let Err(e) = app.anim_make_frame_layer(Some(id), 1)
                    {
                        err = Some(e);
                    }
                }
                Some(f) => {
                    ui.horizontal(|ui| {
                        let r = ui.button("New cel");
                        if theme::named(r, "New blank cel at the playhead (F7)").clicked()
                            && let Err(e) = app.anim_new_cel_in(f, false)
                        {
                            err = Some(e);
                        }
                        let r = ui.button("Duplicate cel");
                        if theme::named(r, "Duplicate the cel at the playhead (F6)").clicked()
                            && let Err(e) = app.anim_new_cel_in(f, true)
                        {
                            err = Some(e);
                        }
                    });
                    let lt = app.anim_local(f);
                    let end = app.doc.anim().setup.duration;
                    let fps = app.doc.anim().setup.fps;
                    let hold = app
                        .doc
                        .anim()
                        .cel_sheet(f)
                        .and_then(|s| s.index_at(lt).map(|i| s.hold(i, end)));
                    if let Some(h) = hold {
                        let mut frames = fps.frame_at(Time(h.0 + fps.frame_len() / 2)).max(1);
                        ui.horizontal(|ui| {
                            ui.label("Hold");
                            let r = ui.add(
                                egui::DragValue::new(&mut frames)
                                    .range(1..=10_000)
                                    .speed(0.1)
                                    .suffix(" frames"),
                            );
                            if theme::label_as(r, "Hold of the cel at the playhead")
                                .on_hover_text(
                                    "How many frames the drawing stays; later drawings move",
                                )
                                .changed()
                            {
                                app.anim_set_hold_here(f, frames);
                            }
                        });
                    }
                    onion_controls(ui, app, f);
                }
            }
            if let Some(e) = err {
                app.message = Some(e);
            }
        });
}

/// Onion skin and light table settings.
fn onion_controls(ui: &mut egui::Ui, app: &mut Ui, f: LayerId) {
    caption(ui, "Onion skin");
    let mut o = app.anim.onion.clone();
    ui.horizontal(|ui| {
        let r = ui.checkbox(&mut o.on, "Show");
        theme::label_as(r, "Onion skin").on_hover_text(
            "Faint drawings before (red) and after (green) the one that shows (Alt+O)",
        );
        ui.label("Before");
        let r = ui.add(egui::DragValue::new(&mut o.before).range(0..=super::MAX_ONION));
        theme::label_as(r, "Drawings before");
        ui.label("After");
        let r = ui.add(egui::DragValue::new(&mut o.after).range(0..=super::MAX_ONION));
        theme::label_as(r, "Drawings after");
    });
    ui.add(crate::slider::Slider::new(&mut o.opacity, 0.0..=1.0).text("Opacity"));
    ui.add(crate::slider::Slider::new(&mut o.falloff, 0.0..=1.0).text("Falloff"));
    ui.add(crate::slider::Slider::new(&mut o.tint, 0.0..=1.0).text("Tint"));
    let shown = app
        .doc
        .anim()
        .cel_sheet(f)
        .and_then(|s| s.exposed_at(app.anim_local(f)));
    if let Some(c) = shown {
        let pinned = o.light_table.contains(&c);
        let label = if pinned {
            "Take off the light table"
        } else {
            "Pin to the light table"
        };
        let r = ui.button(label);
        if theme::named(r, label)
            .on_hover_text("A pinned drawing shows faintly on every frame, for tracing")
            .clicked()
        {
            if pinned {
                o.light_table.retain(|&x| x != c);
            } else {
                o.light_table.push(c);
            }
        }
    }
    if !o.light_table.is_empty() {
        let r = ui.button("Clear the light table");
        if theme::named(r, "Clear the light table").clicked() {
            o.light_table.clear();
        }
    }
    let o = o.cleaned();
    if o != app.anim.onion {
        app.anim.onion = o;
    }
}

/// The transport's Cels menu.
pub fn cels_menu(ui: &mut egui::Ui, app: &mut Ui) {
    let r = ui.menu_button("Cels", |ui| {
        let mut err = None;
        let frame = app.selected_frame_layer();
        if ui.button("New frame layer").clicked() {
            if let Err(e) = app.anim_make_frame_layer(app.selected, 1) {
                err = Some(e);
            }
            ui.close();
        }
        if ui
            .add_enabled(frame.is_some(), egui::Button::new("New blank cel (F7)"))
            .clicked()
        {
            if let Err(e) = app.anim_new_cel(false) {
                err = Some(e);
            }
            ui.close();
        }
        if ui
            .add_enabled(frame.is_some(), egui::Button::new("Duplicate cel (F6)"))
            .clicked()
        {
            if let Err(e) = app.anim_new_cel(true) {
                err = Some(e);
            }
            ui.close();
        }
        ui.separator();
        let mut on = app.anim.onion.on;
        if ui.checkbox(&mut on, "Onion skin (Alt+O)").changed() {
            app.anim.onion.on = on;
        }
        if let Some(e) = err {
            app.message = Some(e);
        }
    });
    theme::named(r.response, "Cels menu")
        .on_hover_text("Frame-by-frame drawing: frame layers, cels, onion skin");
}

/// The largest height of the marker list inside the Markers menu; longer lists scroll.
const MARKER_MENU_HEIGHT: f32 = 220.0;

/// The transport's Markers menu.
pub fn markers_menu(ui: &mut egui::Ui, app: &mut Ui) {
    let r = ui.menu_button("Markers", |ui| {
        if ui.button("Add marker at the playhead (M)").clicked() {
            let layer = app.selected.filter(|_| app.anim.layer_markers);
            app.anim_add_marker("", layer, None);
            ui.close();
        }
        let r = ui.checkbox(
            &mut app.anim.layer_markers,
            "New markers on the selected layer",
        );
        theme::label_as(r, "New markers on the selected layer");
        ui.horizontal(|ui| {
            if ui.button("Previous").clicked() {
                app.anim_jump_marker(false);
            }
            if ui.button("Next").clicked() {
                app.anim_jump_marker(true);
            }
        });
        ui.separator();
        if ui.button("Copy as subtitles (SRT)").clicked() {
            let t = app.anim_marker_text(super::MarkerFormat::Srt);
            ui.ctx().copy_text(t);
            app.message = Some("Markers copied as subtitles".into());
            ui.close();
        }
        if ui.button("Copy as chapter list").clicked() {
            let t = app.anim_marker_text(super::MarkerFormat::Chapters);
            ui.ctx().copy_text(t);
            app.message = Some("Markers copied as a chapter list".into());
            ui.close();
        }
        let markers = app.doc.anim().markers().to_vec();
        if !markers.is_empty() {
            ui.separator();
        }
        let fps = app.doc.anim().setup.fps;
        // A long list scrolls inside a menu of fixed largest height, so the menu never grows
        // past the window (or upwards over the timeline).
        egui::ScrollArea::vertical()
            .id_salt("markers_list")
            .max_height(MARKER_MENU_HEIGHT)
            .auto_shrink([true, true])
            .show(ui, |ui| {
                for m in markers {
                    ui.horizontal(|ui| {
                        let (r, p) = ui.allocate_painter(vec2(10.0, 10.0), Sense::hover());
                        let c = m.rgb();
                        p.rect_filled(r.rect, 2.0, Color32::from_rgb(c[0], c[1], c[2]));
                        let mut name = m.name.clone();
                        let r = ui.add(egui::TextEdit::singleline(&mut name).desired_width(120.0));
                        if theme::label_as(r, &format!("Name of marker {}", m.id)).lost_focus()
                            && name != m.name
                        {
                            let mut m2 = m.clone();
                            m2.name = name;
                            app.anim_set_marker(m2);
                        }
                        let mut col = m.colour;
                        let r = egui::ComboBox::from_id_salt(("marker_colour", m.id))
                            .width(70.0)
                            .selected_text(MARKER_COLOURS[col as usize].0)
                            .show_ui(ui, |ui| {
                                for (i, (n, _)) in MARKER_COLOURS.iter().enumerate() {
                                    ui.selectable_value(&mut col, i as u8, *n);
                                }
                            });
                        theme::label_as(r.response, &format!("Colour of marker {}", m.id));
                        if col != m.colour {
                            let mut m2 = m.clone();
                            m2.colour = col;
                            app.anim_set_marker(m2);
                        }
                        let r = ui.small_button(format!("{}", fps.frame_at(m.t)));
                        if theme::named(r, &format!("Go to marker {}", m.id)).clicked() {
                            app.anim_set_time(m.t);
                        }
                        let r = ui.small_button("x");
                        if theme::named(r, &format!("Delete marker {}", m.id)).clicked() {
                            app.anim_delete_marker(m.id);
                        }
                    });
                }
            });
    });
    theme::named(r.response, "Markers menu")
        .on_hover_text("Named points on the timeline; jump with Shift+J / Shift+K");
}

/// The breadcrumb above the timeline while a precomp (symbol) is edited in place.
pub fn breadcrumb(ui: &mut egui::Ui, app: &mut Ui) {
    let crumbs = app.anim_breadcrumb();
    if crumbs.len() < 2 {
        return;
    }
    ui.horizontal(|ui| {
        let r = ui.link(crumbs[0].as_str());
        if theme::named(r, "Back to the main timeline").clicked() {
            app.finish_symbol_edit();
        }
        for c in &crumbs[1..] {
            ui.label(">");
            ui.label(egui::RichText::new(c).strong());
        }
        let r = ui.button("Done");
        if theme::named(r, "Done editing the precomp").clicked() {
            app.finish_symbol_edit();
        }
    });
}

/// The frame of a layer's local time `t` on the timeline (keys of clocked layers are shown
/// where they play, when that can be worked out).
pub fn shown_frame(app: &Ui, id: LayerId, t: Time) -> i64 {
    let fps = app.doc.anim().setup.fps;
    fps.frame_at(parent_time(&app.doc, app.doc.anim(), id, t).unwrap_or(t))
}

/// The cel strip of a frame layer on its row: one block per exposure with the cel's number;
/// click a block to go there and select the cel, drag its right edge to change its hold.
pub fn cel_strip(ui: &mut egui::Ui, app: &mut Ui, rect: Rect, lane: Lane, f: LayerId) {
    let Some(sheet) = app.doc.anim().cel_sheet(f).cloned() else {
        return;
    };
    let tok = theme::tokens();
    let setup = app.doc.anim().setup;
    let fps = setup.fps;
    let children = app
        .doc
        .layer(f)
        .map(|l| l.children.clone())
        .unwrap_or_default();
    let last = setup.frame_count();
    let drag = app.anim.hold_drag.filter(|d| d.0 == f);
    let mut shift = 0i64;
    for (i, e) in sheet.exposures.iter().enumerate() {
        let f0 = shown_frame(app, f, e.t) + shift;
        let mut f1 = sheet
            .exposures
            .get(i + 1)
            .map_or(last, |n| shown_frame(app, f, n.t))
            + shift;
        if let Some((_, di, len)) = drag
            && di == i
        {
            let nf1 = f0 + len;
            shift += nf1 - f1;
            f1 = nf1;
        }
        if f1 <= f0 {
            continue;
        }
        let x0 = lane.x_of(f0) - lane.cell() / 2.0;
        let x1 = lane.x_of(f1) - lane.cell() / 2.0;
        let r = Rect::from_min_max(
            pos2(x0 + 1.0, rect.top() + 3.0),
            pos2(x1 - 1.0, rect.bottom() - 3.0),
        );
        if r.width() < 1.0 {
            continue;
        }
        let number = e
            .cel
            .and_then(|c| children.iter().position(|&x| x == c))
            .map(|n| n + 1);
        let painter = ui.painter_at(rect);
        match number {
            Some(n) => {
                let fill = if n % 2 == 0 {
                    tok.accent.gamma_multiply(0.35)
                } else {
                    tok.accent.gamma_multiply(0.55)
                };
                painter.rect_filled(r, 3.0, fill);
                if r.width() > 12.0 {
                    painter.text(
                        pos2(r.left() + 3.0, r.center().y),
                        egui::Align2::LEFT_CENTER,
                        n.to_string(),
                        egui::FontId::proportional(theme::TEXT_CAPTION),
                        tok.text,
                    );
                }
            }
            None => {
                painter.rect_stroke(
                    r,
                    3.0,
                    Stroke::new(1.0, tok.hairline),
                    egui::StrokeKind::Inside,
                );
            }
        }
        let name = match number {
            Some(n) => format!("Cel {n} from frame {f0}"),
            None => format!("Blank frame from frame {f0}"),
        };
        let body = ui.interact(r, egui::Id::new(("anim_cel", f, i)), Sense::click());
        if theme::named(body, &name).clicked() {
            app.anim_go_to_frame(f0);
            match e.cel {
                Some(c) => app.select_only(c),
                None => app.select_only(f),
            }
        }
        let edge = Rect::from_center_size(pos2(r.right(), r.center().y), vec2(6.0, r.height()));
        let h = ui.interact(edge, egui::Id::new(("anim_cel_hold", f, i)), Sense::drag());
        let h = theme::named(h, &format!("Hold of {}", name.to_lowercase()));
        if h.hovered() || h.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
        if h.dragged()
            && let Some(p) = h.interact_pointer_pos()
        {
            let len = (lane.frame_at(p.x) - f0 + 1).max(1);
            app.anim.hold_drag = Some((f, i, len));
        }
        if h.drag_stopped()
            && let Some((_, di, len)) = app.anim.hold_drag.take()
            && di == i
        {
            let lenf = fps.frame_time(len);
            app.anim_edit_sheet(f, "Change hold", |s, end| s.set_hold(i, lenf, end));
        }
    }
}

/// A clip bar under a clocked layer's row: where it plays once, and a badge of its clock.
pub fn clock_bar(ui: &egui::Ui, app: &Ui, rect: Rect, lane: Lane, id: LayerId) {
    let Some(m) = app.doc.anim().time_map(id) else {
        return;
    };
    let tok = theme::tokens();
    let painter = ui.painter_at(rect);
    let setup = app.doc.anim().setup;
    if let Some((a, b)) = m.span(setup.duration) {
        let f0 = setup.fps.frame_at(a);
        let f1 = setup.fps.frame_at(b);
        let x0 = lane.x_of(f0) - lane.cell() / 2.0;
        let x1 = (lane.x_of(f1) - lane.cell() / 2.0).min(lane.x0 + lane.width);
        if x1 > x0 {
            painter.rect_filled(
                Rect::from_min_max(pos2(x0, rect.bottom() - 4.0), pos2(x1, rect.bottom() - 1.0)),
                1.0,
                tok.accent_2.gamma_multiply(0.6),
            );
        }
    }
    if let Some(b) = app.anim_clock_badge(id) {
        painter.text(
            pos2(lane.x0 - 8.0, rect.center().y),
            egui::Align2::RIGHT_CENTER,
            b,
            egui::FontId::proportional(theme::TEXT_CAPTION),
            tok.text_dim,
        );
    }
}

fn flag(p: &egui::Painter, at: Pos2, c: [u8; 3], h: f32) {
    let col = Color32::from_rgb(c[0], c[1], c[2]);
    p.add(egui::Shape::convex_polygon(
        vec![
            at,
            pos2(at.x + 7.0, at.y + h * 0.3),
            pos2(at.x, at.y + h * 0.6),
        ],
        col,
        Stroke::NONE,
    ));
    p.vline(
        at.x,
        egui::Rangef::new(at.y, at.y + h),
        Stroke::new(1.0, col),
    );
}

/// The timeline markers on the ruler (and their spans).
pub fn ruler_markers(ui: &egui::Ui, app: &Ui, r: Rect, lane: Lane) {
    let p = ui.painter_at(r);
    let fps = app.doc.anim().setup.fps;
    for m in app
        .doc
        .anim()
        .markers()
        .iter()
        .filter(|m| m.layer.is_none())
    {
        let x = lane.x_of(fps.frame_at(m.t));
        if m.duration.0 > 0 {
            let x1 = lane.x_of(fps.frame_at(Time(m.t.0 + m.duration.0)));
            let c = m.rgb();
            p.rect_filled(
                Rect::from_min_max(pos2(x, r.bottom() - 9.0), pos2(x1, r.bottom() - 7.0)),
                0.0,
                Color32::from_rgba_unmultiplied(c[0], c[1], c[2], 140),
            );
        }
        flag(&p, pos2(x, r.top() + 9.0), m.rgb(), r.height() - 10.0);
    }
}

/// The markers of one layer on its row.
pub fn layer_markers(ui: &egui::Ui, app: &Ui, rect: Rect, lane: Lane, id: LayerId) {
    let p = ui.painter_at(rect);
    let fps = app.doc.anim().setup.fps;
    for m in app
        .doc
        .anim()
        .markers()
        .iter()
        .filter(|m| m.layer == Some(id))
    {
        let x = lane.x_of(fps.frame_at(m.t));
        flag(&p, pos2(x, rect.top() + 2.0), m.rgb(), rect.height() - 4.0);
    }
}
