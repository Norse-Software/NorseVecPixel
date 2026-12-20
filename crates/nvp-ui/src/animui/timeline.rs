//! The timeline: transport, the time ruler with the work area and the playhead, and one row
//! per layer that twirls open to its properties (stopwatch, key diamond, keys on the lane).
//!
//! The row list (`rows`) and the time-to-x mapping (`Lane`) are pure and tested on their own;
//! the drawing only uses them. Only the rows in view are laid out (`show_rows`).

use egui::{Color32, Pos2, Rect, Sense, Stroke, Vec2, pos2, vec2};
use nvp_core::anim::{Prop, Time};
use nvp_core::{Document, LayerId};

use super::{BottomView, layer_props};
use crate::app::Ui;
use crate::theme;

/// Height of the bottom panel when the persona opens.
pub const TIMELINE_DEFAULT_HEIGHT: f32 = 240.0;
/// Height of one row.
pub const ROW_H: f32 = 22.0;
/// Width of the names column.
pub const NAMES_W: f32 = 250.0;
/// Height of the time ruler (with the work-area bar).
pub const RULER_H: f32 = 26.0;

/// One row of the timeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Layer { id: LayerId, depth: u8 },
    Prop { id: LayerId, prop: Prop },
}

/// The rows: every layer top first (children under their group, indented), each open layer
/// followed by its properties (only those in `solo` when set; `solo` with the animated-only
/// marker shows the animated ones).
pub fn rows(
    doc: &Document,
    open: &std::collections::BTreeSet<LayerId>,
    solo: Option<&[Prop]>,
    animated_only: bool,
) -> Vec<Row> {
    fn walk(
        doc: &Document,
        ids: &[LayerId],
        depth: u8,
        open: &std::collections::BTreeSet<LayerId>,
        solo: Option<&[Prop]>,
        animated_only: bool,
        out: &mut Vec<Row>,
    ) {
        for &id in ids.iter().rev() {
            out.push(Row::Layer { id, depth });
            if open.contains(&id) {
                for prop in layer_props(doc, id) {
                    let animated = doc.anim().track(id, prop).is_some();
                    let shown = if animated_only {
                        animated
                    } else {
                        solo.is_none_or(|s| s.contains(&prop))
                    };
                    if shown {
                        out.push(Row::Prop { id, prop });
                    }
                }
            }
            if let Some(l) = doc.layer(id)
                && !l.children.is_empty()
            {
                walk(
                    doc,
                    &l.children,
                    depth.saturating_add(1),
                    open,
                    solo,
                    animated_only,
                    out,
                );
            }
        }
    }
    let mut out = Vec::new();
    walk(doc, doc.roots(), 0, open, solo, animated_only, &mut out);
    out
}

/// Where frames sit along the lanes: frame `f` is drawn at the middle of its cell.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lane {
    pub x0: f32,
    pub width: f32,
    pub frames: i64,
}

impl Lane {
    pub fn cell(&self) -> f32 {
        self.width / self.frames.max(1) as f32
    }

    pub fn x_of(&self, frame: i64) -> f32 {
        self.x0 + (frame as f32 + 0.5) * self.cell()
    }

    /// The frame under `x` (clamped to the timeline).
    pub fn frame_at(&self, x: f32) -> i64 {
        (((x - self.x0) / self.cell()).floor() as i64).clamp(0, self.frames - 1)
    }
}

/// Keys nearer than this (points) share one mark in a crowded lane.
const MIN_KEY_GAP: f32 = 7.0;

/// A key drag in progress: how far (frames) it has gone.
#[derive(Clone, Debug, Default)]
struct KeyDrag {
    by: i64,
}

fn small_button(ui: &mut egui::Ui, text: &str, name: &str) -> egui::Response {
    let r = ui.add(egui::Button::new(text).min_size(vec2(26.0, theme::CONTROL_SM)));
    theme::named(r, name).on_hover_text(name)
}

/// The timeline panel.
pub fn timeline(ui: &mut egui::Ui, app: &mut Ui) {
    if !app.has_document {
        ui.label(nvp_i18n::tr("timeline-empty"));
        return;
    }
    // The transport row stays at the top whatever the document holds; the precomp breadcrumb
    // comes under it.
    transport(ui, app);
    super::timeparts::breadcrumb(ui, app);
    ui.add_space(theme::SPACE_XS);
    if app.anim.pro && app.anim.bottom == BottomView::Graph {
        super::graphui::graph_editor(ui, app);
        return;
    }
    body(ui, app);
}

fn transport(ui: &mut egui::Ui, app: &mut Ui) {
    let setup = app.doc.anim().setup;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        if small_button(ui, "|<", nvp_i18n::tr("timeline-to-start")).clicked() {
            app.anim_set_time(setup.work_start);
        }
        if small_button(ui, "<<", nvp_i18n::tr("timeline-prev-key")).clicked() {
            app.anim_jump_key(false);
        }
        if small_button(ui, "<", nvp_i18n::tr("timeline-prev-frame")).clicked() {
            let f = app.anim_frame();
            app.anim_go_to_frame(f - 1);
        }
        let play = if app.anim.playing {
            nvp_i18n::tr("timeline-pause")
        } else {
            nvp_i18n::tr("timeline-play")
        };
        let r = ui.add(egui::Button::new(play).min_size(vec2(54.0, theme::CONTROL_SM)));
        if theme::named(r, play)
            .on_hover_text(nvp_i18n::tr("timeline-play-tip"))
            .clicked()
        {
            app.anim_toggle_play();
        }
        if small_button(ui, ">", nvp_i18n::tr("timeline-next-frame")).clicked() {
            let f = app.anim_frame();
            app.anim_go_to_frame(f + 1);
        }
        if small_button(ui, ">>", nvp_i18n::tr("timeline-next-key")).clicked() {
            app.anim_jump_key(true);
        }
        if small_button(ui, ">|", nvp_i18n::tr("timeline-to-end")).clicked() {
            app.anim_set_time(Time(setup.work_end.0 - 1));
        }
        ui.separator();
        let mut frame = app.anim_frame();
        let r = ui.add(
            egui::DragValue::new(&mut frame)
                .range(0..=setup.frame_count() - 1)
                .speed(0.25)
                .prefix(nvp_i18n::tr("timeline-frame-prefix")),
        );
        if theme::label_as(r, nvp_i18n::tr("timeline-current-frame")).changed() {
            app.anim_go_to_frame(frame);
        }
        ui.label(
            egui::RichText::new(setup.fps.timecode(app.anim_frame()))
                .monospace()
                .color(theme::tokens().text_dim),
        );
        let mut looping = setup.loop_play;
        let r = ui.checkbox(&mut looping, nvp_i18n::tr("timeline-loop"));
        if theme::label_as(r, nvp_i18n::tr("timeline-loop-name")).changed() {
            let mut s = setup;
            s.loop_play = looping;
            app.anim_set_setup(s);
        }
        ui.separator();
        let mut auto = app.anim.autokey;
        let r = ui.checkbox(&mut auto, nvp_i18n::tr("timeline-autokey"));
        if theme::label_as(r, nvp_i18n::tr("timeline-autokey"))
            .on_hover_text(nvp_i18n::tr_attr("timeline-autokey", "tooltip"))
            .changed()
        {
            app.anim.autokey = auto;
            app.anim_force_pose();
        }
        if small_button(
            ui,
            nvp_i18n::tr("timeline-ease"),
            nvp_i18n::tr("timeline-ease-tip"),
        )
        .clicked()
        {
            app.anim_ease_keys(nvp_core::anim::NamedEase::EasyEase);
        }
        super::timeparts::cels_menu(ui, app);
        super::timeparts::markers_menu(ui, app);
        ui.separator();
        let mut fps = setup.fps.as_f64();
        let r = ui.add(
            egui::DragValue::new(&mut fps)
                .range(1.0..=240.0)
                .speed(0.1)
                .max_decimals(3)
                .suffix(" fps"),
        );
        if theme::label_as(r, nvp_i18n::tr("timeline-fps-name")).changed()
            && let Some(f) = nvp_core::anim::Fps::from_f64(fps)
        {
            let mut s = setup;
            let secs = s.duration.seconds();
            s.fps = f;
            s.duration = Time::from_seconds(secs);
            app.anim_set_setup(s);
        }
        let mut secs = setup.duration.seconds();
        let r = ui.add(
            egui::DragValue::new(&mut secs)
                .range(0.1..=3600.0)
                .speed(0.05)
                .max_decimals(2)
                .suffix(" s"),
        );
        if theme::label_as(r, nvp_i18n::tr("timeline-duration-name")).changed() {
            let mut s = setup;
            s.duration = Time::from_seconds(secs);
            if s.work_end > s.duration || s.work_end == setup.duration {
                s.work_end = s.duration;
            }
            app.anim_set_setup(s);
        }
        if app.anim.playing
            && let Some(real) = app.anim.real_fps()
        {
            ui.label(
                egui::RichText::new(nvp_i18n::tr!(
                    "timeline-real-fps",
                    fps = nvp_i18n::number(f64::from(real), 1)
                ))
                .color(theme::tokens().text_dim),
            );
        }
        // The commands at the end of the row: when the row is too narrow for all of them (a
        // 1280 pt window), the rarer ones go into a "More..." menu instead of being drawn over
        // the length field. Their width is measured while they all show.
        let need_key = egui::Id::new("anim_transport_end_width").with(app.anim.pro);
        let need = ui
            .ctx()
            .data(|d| d.get_temp::<f32>(need_key))
            .unwrap_or(0.0);
        let compact = need > 0.0 && ui.available_width() < need + 8.0;
        ui.with_layout(crate::lang::end_layout(), |ui| {
            if let Some(job) = &app.anim.export {
                let done = job.done.load(std::sync::atomic::Ordering::Relaxed);
                let total = job.total;
                let r = ui.button(nvp_i18n::tr("timeline-stop"));
                if theme::named(r, nvp_i18n::tr("timeline-stop-name")).clicked() {
                    job.stop.store(true, std::sync::atomic::Ordering::Relaxed);
                }
                ui.label(nvp_i18n::tr!(
                    "timeline-writing",
                    done = done,
                    total = total
                ));
            } else {
                let r = ui.button(nvp_i18n::tr("timeline-render"));
                if theme::named(r, nvp_i18n::tr("timeline-render-name"))
                    .on_hover_text(nvp_i18n::tr_attr("timeline-render-name", "tooltip"))
                    .clicked()
                {
                    app.render_queue.open = true;
                }
                if compact {
                    let r = ui.menu_button(nvp_i18n::tr("timeline-more"), |ui| {
                        rare_commands(ui, app);
                    });
                    theme::named(r.response, nvp_i18n::tr("timeline-more-name"))
                        .on_hover_text(nvp_i18n::tr_attr("timeline-more-name", "tooltip"));
                } else {
                    rare_commands(ui, app);
                }
            }
            let label = if app.anim.pro {
                nvp_i18n::tr("timeline-pro")
            } else {
                nvp_i18n::tr("timeline-simple")
            };
            let r = ui.selectable_label(app.anim.pro, label);
            if theme::named(r, nvp_i18n::tr("timeline-layout-name"))
                .on_hover_text(nvp_i18n::tr_attr("timeline-layout-name", "tooltip"))
                .clicked()
            {
                app.anim.pro = !app.anim.pro;
                if !app.anim.pro {
                    app.anim.bottom = BottomView::Timeline;
                }
            }
            if app.anim.pro {
                for (v, name) in [
                    (BottomView::Graph, nvp_i18n::tr("timeline-view-graph")),
                    (BottomView::Timeline, nvp_i18n::tr("timeline-view-keys")),
                ] {
                    let r = ui.selectable_label(app.anim.bottom == v, name);
                    if theme::named(r, name).clicked() {
                        app.anim.bottom = v;
                    }
                }
            }
            if !compact && app.anim.export.is_none() {
                let w = ui.min_rect().width();
                ui.ctx().data_mut(|d| d.insert_temp(need_key, w));
            }
        });
    });
}

/// The rarer commands at the end of the transport row (in a "More..." menu when the row is
/// narrow): add a sound, RAM preview, export frames.
fn rare_commands(ui: &mut egui::Ui, app: &mut Ui) {
    let r = ui.button(nvp_i18n::tr("timeline-add-sound"));
    if theme::named(r, nvp_i18n::tr("timeline-add-sound-name"))
        .on_hover_text(nvp_i18n::tr_attr("timeline-add-sound-name", "tooltip"))
        .clicked()
    {
        app.ask_for_path(crate::app::FileAction::ImportAudio);
        ui.close();
    }
    let mut ram = app.ram_preview.enabled;
    let r = ui.checkbox(&mut ram, nvp_i18n::tr("timeline-ram-preview"));
    let tip = if app.ram_preview.is_empty() {
        nvp_i18n::tr("timeline-ram-empty").to_string()
    } else {
        nvp_i18n::tr!("timeline-ram-kept", count = app.ram_preview.len())
    };
    if theme::label_as(r, nvp_i18n::tr("timeline-ram-preview"))
        .on_hover_text(tip)
        .changed()
    {
        app.ram_preview.enabled = ram;
        if !ram {
            app.ram_preview.clear();
        }
    }
    let r = ui.button(nvp_i18n::tr("timeline-export-frames"));
    if theme::named(r, nvp_i18n::tr("timeline-export-frames-name"))
        .on_hover_text(nvp_i18n::tr_attr("timeline-export-frames-name", "tooltip"))
        .clicked()
    {
        app.folder_target = Some(crate::app::FolderTarget::AnimFrames);
        app.ask_for_path(crate::app::FileAction::PickFolder);
        ui.close();
    }
}

fn body(ui: &mut egui::Ui, app: &mut Ui) {
    let setup = app.doc.anim().setup;
    let full = ui.available_rect_before_wrap();
    let lane = Lane {
        x0: full.left() + NAMES_W,
        width: (full.width() - NAMES_W - theme::SPACE_MD).max(40.0),
        frames: setup.frame_count(),
    };
    // The ruler.
    let (ruler_rect, ruler) =
        ui.allocate_exact_size(vec2(full.width(), RULER_H), Sense::click_and_drag());
    let ruler = theme::label_as(ruler, "Time ruler");
    ruler_paint(ui, app, ruler_rect, lane);
    if (ruler.clicked() || ruler.dragged())
        && let Some(p) = ruler.interact_pointer_pos()
        && p.x >= lane.x0
    {
        work_area_or_scrub(ui, app, ruler_rect, lane, p, ruler.drag_started());
    }
    if ruler.drag_stopped() {
        finish_work_drag(ui, app);
    }
    crate::audioui::sound_rows(ui, app, lane);
    let solo = app.anim.solo.clone();
    let animated_only = solo.as_ref().is_some_and(|s| s.is_empty());
    let list = rows(
        &app.doc,
        &app.anim.open,
        solo.as_deref().filter(|s| !s.is_empty()),
        animated_only,
    );
    let playhead_x = lane.x_of(app.anim_frame());
    let top = ui.cursor().top();
    egui::ScrollArea::vertical()
        .id_salt("timeline_rows")
        .auto_shrink([false, false])
        .show_rows(ui, ROW_H, list.len(), |ui, range| {
            for i in range {
                row(ui, app, list[i], lane);
            }
        });
    // The playhead over the rows.
    let bottom = ui.min_rect().bottom().max(top);
    let painter = ui.painter();
    painter.vline(
        playhead_x,
        egui::Rangef::new(ruler_rect.top(), bottom),
        Stroke::new(1.5, theme::tokens().accent),
    );
}

fn ruler_paint(ui: &egui::Ui, app: &Ui, r: Rect, lane: Lane) {
    let t = theme::tokens();
    let p = ui.painter_at(r);
    p.rect_filled(r, 0.0, t.chrome);
    let setup = app.doc.anim().setup;
    // Work area.
    let (w0, w1) = setup.work_frames();
    let wa = Rect::from_min_max(
        pos2(lane.x_of(w0) - lane.cell() / 2.0, r.bottom() - 6.0),
        pos2(lane.x_of(w1) + lane.cell() / 2.0, r.bottom() - 1.0),
    );
    p.rect_filled(wa, 2.0, t.accent.gamma_multiply(0.45));
    // Ticks: one per second, and labels.
    let fps = setup.fps.as_f64().max(1.0);
    let per_label = {
        let px_per_sec = lane.cell() as f64 * fps;
        if px_per_sec > 60.0 {
            1.0
        } else if px_per_sec > 20.0 {
            5.0
        } else {
            10.0
        }
    };
    let total = setup.duration.seconds();
    let mut s = 0.0;
    while s <= total + 1e-9 {
        let f = setup.fps.frame_at(Time::from_seconds(s));
        let x = lane.x_of(f) - lane.cell() / 2.0;
        p.vline(
            x,
            egui::Rangef::new(r.top() + 10.0, r.bottom() - 7.0),
            Stroke::new(1.0, t.hairline),
        );
        p.text(
            pos2(x + 2.0, r.top() + 1.0),
            egui::Align2::LEFT_TOP,
            format!("{}s", s as i64),
            egui::FontId::proportional(theme::TEXT_CAPTION),
            t.text_dim,
        );
        s += per_label;
    }
    super::timeparts::ruler_markers(ui, app, r, lane);
    // Playhead handle.
    let x = lane.x_of(app.anim_frame());
    p.add(egui::Shape::convex_polygon(
        vec![
            pos2(x - 5.0, r.top()),
            pos2(x + 5.0, r.top()),
            pos2(x, r.top() + 8.0),
        ],
        t.accent,
        Stroke::NONE,
    ));
}

const WORK_DRAG: &str = "anim_work_drag";

/// A press on the ruler: on the work-area bar's ends it drags that end; anywhere else it moves
/// the playhead.
fn work_area_or_scrub(ui: &egui::Ui, app: &mut Ui, r: Rect, lane: Lane, p: Pos2, started: bool) {
    let id = egui::Id::new(WORK_DRAG);
    let setup = app.doc.anim().setup;
    let (w0, w1) = setup.work_frames();
    if started && p.y > r.bottom() - 9.0 {
        let near = |f| (lane.x_of(f) - p.x).abs() < (lane.cell() / 2.0).max(6.0);
        let which: Option<u8> = if near(w0) {
            Some(0)
        } else if near(w1) {
            Some(1)
        } else {
            None
        };
        ui.ctx().data_mut(|d| d.insert_temp(id, which));
    }
    let which: Option<u8> = ui.ctx().data(|d| d.get_temp(id)).flatten();
    let f = lane.frame_at(p.x);
    match which {
        Some(end) => {
            let mut s = setup;
            if end == 0 {
                s.work_start = s.fps.frame_time(f.min(w1));
            } else {
                s.work_end = s.fps.frame_time(f.max(w0) + 1);
            }
            ui.ctx().data_mut(|d| {
                d.insert_temp(
                    egui::Id::new("anim_work_draft"),
                    (s.work_start.0, s.work_end.0),
                )
            });
        }
        None => app.anim_go_to_frame(f),
    }
}

fn finish_work_drag(ui: &egui::Ui, app: &mut Ui) {
    let draft: Option<(i64, i64)> = ui
        .ctx()
        .data_mut(|d| d.remove_temp(egui::Id::new("anim_work_draft")));
    ui.ctx()
        .data_mut(|d| d.remove_temp::<Option<u8>>(egui::Id::new(WORK_DRAG)));
    if let Some((a, b)) = draft {
        let mut s = app.doc.anim().setup;
        s.work_start = Time(a);
        s.work_end = Time(b);
        app.anim_set_setup(s);
    }
}

fn layer_name(doc: &Document, id: LayerId) -> String {
    doc.layer(id).map_or_else(|| "?".into(), |l| l.name.clone())
}

fn row(ui: &mut egui::Ui, app: &mut Ui, row: Row, lane: Lane) {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
    let t = theme::tokens();
    let painter = ui.painter_at(rect);
    match row {
        Row::Layer { id, depth } => {
            let selected = app.selected == Some(id);
            if selected {
                painter.rect_filled(rect, 0.0, t.selection);
            }
            let x = rect.left() + 4.0 + f32::from(depth) * 12.0;
            // Twirl.
            let open = app.anim.open.contains(&id);
            let tw = Rect::from_min_size(pos2(x, rect.top() + 3.0), vec2(16.0, 16.0));
            let name = layer_name(&app.doc, id);
            let tr = ui.interact(tw, egui::Id::new(("anim_twirl", id)), Sense::click());
            let tr = theme::named(tr, &format!("Show properties of {name}"));
            let tri = if open {
                vec![
                    pos2(tw.left() + 3.0, tw.top() + 5.0),
                    pos2(tw.right() - 3.0, tw.top() + 5.0),
                    pos2(tw.center().x, tw.bottom() - 4.0),
                ]
            } else {
                vec![
                    pos2(tw.left() + 5.0, tw.top() + 3.0),
                    pos2(tw.left() + 5.0, tw.bottom() - 3.0),
                    pos2(tw.right() - 4.0, tw.center().y),
                ]
            };
            painter.add(egui::Shape::convex_polygon(tri, t.text_dim, Stroke::NONE));
            if tr.clicked() {
                if open {
                    app.anim.open.remove(&id);
                } else {
                    app.anim.open.insert(id);
                }
            }
            let animated = app.doc.anim().is_animated(id);
            painter.text(
                pos2(x + 20.0, rect.center().y),
                egui::Align2::LEFT_CENTER,
                name,
                egui::FontId::proportional(theme::TEXT_LABEL),
                if animated { t.text } else { t.text_dim },
            );
            // Summary keys of the layer (all its tracks), where they play.
            let times = app.doc.anim().key_times(Some(&[id]));
            let mut last_x = f32::NEG_INFINITY;
            for k in times {
                let kx = lane.x_of(super::timeparts::shown_frame(app, id, k));
                // Keys closer than a few pixels draw as one mark.
                if kx - last_x < MIN_KEY_GAP
                    || kx < lane.x0 - 8.0
                    || kx > lane.x0 + lane.width + 8.0
                {
                    continue;
                }
                last_x = kx;
                diamond(
                    &painter,
                    pos2(kx, rect.center().y),
                    4.0,
                    t.text_dim,
                    Stroke::NONE,
                );
            }
            super::timeparts::clock_bar(ui, app, rect, lane, id);
            super::timeparts::layer_markers(ui, app, rect, lane, id);
            if app.doc.anim().is_frame_layer(id) {
                super::timeparts::cel_strip(ui, app, rect, lane, id);
            }
            let resp = theme::label_as(resp, &format!("Layer row {}", layer_name(&app.doc, id)));
            if resp.clicked() {
                if let Some(p) = resp.interact_pointer_pos()
                    && p.x >= lane.x0
                {
                    app.anim_go_to_frame(lane.frame_at(p.x));
                }
                app.select_only(id);
            }
        }
        Row::Prop { id, prop } => {
            let x = rect.left() + 24.0;
            let track = app.doc.anim().track_arc(id, prop);
            let layer = layer_name(&app.doc, id);
            // A library effect's settings have names of their own.
            let name = match prop {
                Prop::Filter(n) => app
                    .doc
                    .filter(id)
                    .and_then(|f| f.param_label(n as usize))
                    .unwrap_or_else(|| prop.label()),
                _ => prop.label(),
            };
            // Stopwatch.
            let sw = Rect::from_min_size(pos2(x, rect.top() + 3.0), vec2(16.0, 16.0));
            let r = ui.interact(
                sw,
                egui::Id::new(("anim_stopwatch", id, prop)),
                Sense::click(),
            );
            let r = theme::named(r, &format!("Animate {} of {layer}", name));
            stopwatch(&painter, sw, track.is_some(), r.hovered());
            if r.clicked() {
                app.anim_toggle_stopwatch(id, prop);
            }
            // Key diamond at the playhead.
            let kd = Rect::from_min_size(pos2(x + 20.0, rect.top() + 3.0), vec2(16.0, 16.0));
            let on_key = track
                .as_ref()
                .is_some_and(|tr| tr.key_at(app.anim.time).is_some());
            let r = ui.interact(kd, egui::Id::new(("anim_keybtn", id, prop)), Sense::click());
            let r = theme::named(
                r,
                &format!("Add or remove a key of {} at the playhead", name),
            );
            diamond(
                &painter,
                kd.center(),
                5.0,
                if on_key {
                    t.accent
                } else {
                    Color32::TRANSPARENT
                },
                Stroke::new(1.0, if r.hovered() { t.text } else { t.text_dim }),
            );
            if r.clicked() {
                app.anim_toggle_key(id, prop);
            }
            painter.text(
                pos2(x + 42.0, rect.center().y),
                egui::Align2::LEFT_CENTER,
                &name,
                egui::FontId::proportional(theme::TEXT_SMALL),
                t.text_dim,
            );
            // The value at the playhead, right-aligned before the lane.
            let value = app.anim_value(id, prop).map(|v| value_text(prop, &v));
            let value_w = value.as_ref().map_or(0.0, |v| {
                painter
                    .layout_no_wrap(
                        v.clone(),
                        egui::FontId::monospace(theme::TEXT_CAPTION),
                        t.text_dim,
                    )
                    .size()
                    .x
            });
            if let Some(v) = &value {
                painter.text(
                    pos2(lane.x0 - VALUE_RIGHT_GAP, rect.center().y),
                    egui::Align2::RIGHT_CENTER,
                    v,
                    egui::FontId::monospace(theme::TEXT_CAPTION),
                    t.text_dim,
                );
            }
            // An expression: "=" just before the value (never over it), red with a marker when
            // it is off by a mistake (the reason shows on hover), dim when switched off.
            if track.as_ref().is_some_and(|tr| tr.expression.is_some()) {
                let problem = app.expr_problem_of(id, prop);
                let switched_on = track.as_ref().is_some_and(|tr| tr.expression_on);
                let at = pos2(expr_mark_x(lane.x0, value_w), rect.center().y);
                let mark = Rect::from_center_size(at, vec2(14.0, 14.0));
                let colour = if problem.is_some() {
                    t.danger
                } else if switched_on {
                    t.accent
                } else {
                    t.text_dim
                };
                if problem.is_some() {
                    painter.circle_filled(at, 6.0, colour.gamma_multiply(0.25));
                }
                painter.text(
                    at,
                    egui::Align2::CENTER_CENTER,
                    "=",
                    egui::FontId::monospace(theme::TEXT_SMALL),
                    colour,
                );
                let r = ui.interact(
                    mark,
                    egui::Id::new(("anim_expr_mark", id, prop)),
                    Sense::click(),
                );
                let r = theme::named(r, &format!("Expression of {name} of {layer}"));
                let r = match &problem {
                    Some(pr) => r.on_hover_text(format!("The expression is off: {}", pr.error)),
                    None if !switched_on => {
                        r.on_hover_text("The expression is switched off (click to edit)")
                    }
                    None => r.on_hover_text("This property has an expression (click to edit)"),
                };
                if r.clicked() {
                    app.expr_open(id, prop);
                }
            }
            if let Some(tr) = track {
                keys_lane(ui, app, rect, lane, id, prop, &tr);
            }
        }
    }
}

/// Room between a row's value text and the start of the key lane.
const VALUE_RIGHT_GAP: f32 = 8.0;

/// Centre of a row's expression mark: just left of the value text (`value_w` wide, ending
/// `VALUE_RIGHT_GAP` before the lane), so the two never overlap.
pub(crate) fn expr_mark_x(lane_x0: f32, value_w: f32) -> f32 {
    lane_x0 - VALUE_RIGHT_GAP - value_w - 4.0 - 7.0
}

/// A short text of a value as people read it.
pub fn value_text(prop: Prop, v: &nvp_core::anim::Value) -> String {
    match prop {
        Prop::Position | Prop::Anchor => format!("{:.1}, {:.1}", v[0], v[1]),
        Prop::Scale => format!("{:.1}%, {:.1}%", v[0] * 100.0, v[1] * 100.0),
        Prop::Rotation | Prop::Skew => format!("{:.1}\u{b0}", v[0]),
        Prop::Opacity | Prop::FillOpacity => format!("{:.0}%", v[0] * 100.0),
        Prop::Visible => if v[0] >= 0.5 { "on" } else { "off" }.into(),
        Prop::ShapeFill | Prop::ShapeStroke | Prop::TextColour => format!(
            "#{:02x}{:02x}{:02x}",
            (v[0] * 255.0).round() as u8,
            (v[1] * 255.0).round() as u8,
            (v[2] * 255.0).round() as u8
        ),
        _ => format!("{:.2}", v[0]),
    }
}

fn keys_lane(
    ui: &mut egui::Ui,
    app: &mut Ui,
    rect: Rect,
    lane: Lane,
    id: LayerId,
    prop: Prop,
    tr: &nvp_core::anim::Track,
) {
    let t = theme::tokens();
    let fps = app.doc.anim().setup.fps;
    let drag_id = egui::Id::new("anim_key_drag");
    let drag: Option<KeyDrag> = ui
        .ctx()
        .data(|d| d.get_temp::<Option<KeyDrag>>(drag_id))
        .flatten();
    let _ = fps;
    let mut last_x = f32::NEG_INFINITY;
    let none_selected = app.anim.keys_sel.is_empty();
    for k in &tr.keys {
        let f = super::timeparts::shown_frame(app, id, k.t);
        let kx = lane.x_of(f);
        let selected = !none_selected && app.anim.keys_sel.contains(&(id, prop, k.t));
        // Only the keys that can be seen and told apart get a mark and a hit area; a dense
        // stretch (thousands of keys under a few pixels) is drawn as ticks and costs no widgets.
        if !selected && (kx < lane.x0 - 8.0 || kx > lane.x0 + lane.width + 8.0) {
            continue;
        }
        if !selected && kx - last_x < MIN_KEY_GAP {
            if kx - last_x >= 1.0 {
                last_x = kx;
                ui.painter().vline(
                    kx,
                    egui::Rangef::new(rect.center().y - 4.0, rect.center().y + 4.0),
                    Stroke::new(1.0, t.text_dim),
                );
            }
            continue;
        }
        last_x = kx;
        let shown_f = if selected {
            f + drag.as_ref().map_or(0, |d| d.by)
        } else {
            f
        };
        let c = pos2(lane.x_of(shown_f), rect.center().y);
        let hit = Rect::from_center_size(c, Vec2::splat(12.0));
        let r = ui.interact(
            hit,
            egui::Id::new(("anim_key", id, prop, k.t.0)),
            Sense::click_and_drag(),
        );
        let r = theme::named(r, &format!("Key of {} at frame {f}", prop.label()));
        let fill = if selected { t.accent } else { t.text };
        match k.out {
            nvp_core::anim::Interp::Hold => {
                ui.painter()
                    .rect_filled(Rect::from_center_size(c, Vec2::splat(8.0)), 1.0, fill);
            }
            nvp_core::anim::Interp::Bezier => {
                ui.painter().circle_filled(c, 4.5, fill);
            }
            nvp_core::anim::Interp::Linear => diamond(ui.painter(), c, 5.0, fill, Stroke::NONE),
        }
        if r.clicked() || r.drag_started() {
            let shift = ui.input(|i| i.modifiers.shift);
            let me = (id, prop, k.t);
            if shift {
                if let Some(i) = app.anim.keys_sel.iter().position(|x| *x == me) {
                    app.anim.keys_sel.remove(i);
                } else {
                    app.anim.keys_sel.push(me);
                }
            } else if !app.anim.keys_sel.contains(&me) {
                app.anim.keys_sel = vec![me];
            }
        }
        if r.drag_started() {
            ui.ctx()
                .data_mut(|d| d.insert_temp(drag_id, Some(KeyDrag { by: 0 })));
        }
        if r.dragged()
            && let Some(p) = r.interact_pointer_pos()
        {
            let by = lane.frame_at(p.x) - f;
            ui.ctx()
                .data_mut(|d| d.insert_temp(drag_id, Some(KeyDrag { by })));
        }
        if r.drag_stopped() {
            let d: Option<KeyDrag> = ui
                .ctx()
                .data_mut(|d| d.remove_temp::<Option<KeyDrag>>(drag_id))
                .flatten();
            if let Some(d) = d
                && d.by != 0
            {
                let sel = app.anim.keys_sel.clone();
                app.anim_move_keys(&sel, d.by);
            }
        }
        if r.double_clicked() {
            app.anim_set_time(k.t);
        }
    }
}

fn diamond(p: &egui::Painter, c: Pos2, r: f32, fill: Color32, stroke: Stroke) {
    p.add(egui::Shape::convex_polygon(
        vec![
            pos2(c.x, c.y - r),
            pos2(c.x + r, c.y),
            pos2(c.x, c.y + r),
            pos2(c.x - r, c.y),
        ],
        fill,
        stroke,
    ));
}

/// The stopwatch: a dial, filled with the accent while the property is animated.
fn stopwatch(p: &egui::Painter, r: Rect, on: bool, hover: bool) {
    let t = theme::tokens();
    let c = r.center() + vec2(0.0, 1.0);
    let ink = if hover { t.text } else { t.text_dim };
    if on {
        p.circle_filled(c, 6.0, t.accent);
    }
    p.circle_stroke(c, 6.0, Stroke::new(1.2, if on { t.accent } else { ink }));
    p.line_segment(
        [c, c + vec2(2.5, -3.5)],
        Stroke::new(1.2, if on { t.on_accent } else { ink }),
    );
    p.line_segment(
        [
            pos2(c.x - 2.0, r.top() + 1.0),
            pos2(c.x + 2.0, r.top() + 1.0),
        ],
        Stroke::new(1.2, ink),
    );
}
