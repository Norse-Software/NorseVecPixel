//! The Inspector (the selected layer's animatable properties, each with a stopwatch and a key
//! button) and the Library (templates, media, effects) of the Effects persona.
//!
//! A number dragged in the Inspector changes the field live; when the drag ends (or a typed
//! value is entered) the field goes back and the change is made once as an ordinary command, so
//! the router turns it into a key like any other edit: one gesture, one undo step.

use nvp_core::anim::{Key, NamedEase, Prop, Time, Value, XfParts, prop, xform};
use nvp_core::{Command, LayerId};

use super::{channel, layer_props, set_channel};
use crate::app::Ui;
use crate::theme;

/// The Inspector panel.
pub fn inspector(ui: &mut egui::Ui, app: &mut Ui) {
    ui.heading("Inspector");
    let Some(id) = app.selected.filter(|&id| app.doc.layer(id).is_some()) else {
        ui.label(
            egui::RichText::new("Select a layer to animate it.").color(theme::tokens().text_dim),
        );
        return;
    };
    let name = app
        .doc
        .layer(id)
        .map_or_else(String::new, |l| l.name.clone());
    ui.label(egui::RichText::new(name).strong());
    ui.add_space(theme::SPACE_SM);
    // Both ways: a row wider than the side scrolls instead of widening the side panel, which
    // would move the canvas under the pointer whenever a value got longer.
    egui::ScrollArea::both()
        .id_salt("anim_inspector")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Grid::new("anim_inspector_grid")
                .num_columns(4)
                .spacing([4.0, 4.0])
                .show(ui, |ui| {
                    for p in layer_props(&app.doc, id) {
                        prop_row(ui, app, id, p);
                        ui.end_row();
                    }
                });
            ui.add_space(theme::SPACE_SM);
            super::timeparts::frames_section(ui, app, id);
            super::timeparts::time_section(ui, app, id);
            if app.anim.pro {
                ui.add_space(theme::SPACE_MD);
                pro_section(ui, app, id);
                ui.add_space(theme::SPACE_MD);
                super::space::space_section(ui, app, id);
                ui.add_space(theme::SPACE_MD);
                super::rig::rig_section(ui, app, id);
            }
            ui.add_space(theme::SPACE_MD);
            ui.label(
                egui::RichText::new(if app.anim.autokey {
                    "Auto-key is on: every change at the playhead makes a key."
                } else {
                    "Press a stopwatch to animate a property; then change it at other frames."
                })
                .color(theme::tokens().text_dim)
                .small(),
            );
        });
}

fn prop_row(ui: &mut egui::Ui, app: &mut Ui, id: LayerId, p: Prop) {
    let animated = app.doc.anim().track(id, p).is_some();
    let r = ui.selectable_label(animated, if animated { "(o)" } else { "( )" });
    if theme::named(r, &format!("Stopwatch of {}", p.label()))
        .on_hover_text("Animate this property (or stop animating it); Alt-click for an expression")
        .clicked()
    {
        if ui.input(|i| i.modifiers.alt) {
            app.expr_open(id, p);
        } else {
            app.anim_toggle_stopwatch(id, p);
        }
    }
    let r = ui.label(p.label());
    super::exprui::drop_target(app, &r, id, p);
    let Some(v) = app.anim_value(id, p) else {
        ui.label("-");
        return;
    };
    // The numbers are one grid cell and the key, expression and pick-whip buttons the next,
    // so the buttons stand in one column whatever the values' widths.
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        let editable = editable(p);
        let mut nv = v;
        let mut response: Option<egui::Response> = None;
        let shown = |p: Prop, x: f64| match p {
            Prop::Scale | Prop::Opacity | Prop::FillOpacity => x * 100.0,
            _ => x,
        };
        let back = |p: Prop, x: f64| match p {
            Prop::Scale | Prop::Opacity | Prop::FillOpacity => x / 100.0,
            _ => x,
        };
        let numbers = if matches!(p, Prop::Space(_)) { 3 } else { 2 };
        let colour = p.dims() == 4 && !matches!(p, Prop::Space(_));
        let shown_numbers = if colour { 0 } else { p.dims().min(numbers) };
        let h = ui.spacing().interact_size.y;
        let gap = ui.spacing().item_spacing.x;
        for i in 0..shown_numbers {
            let mut x = shown(p, v[i]);
            use nvp_core::space3d::field as sf;
            let suffix = match p {
                Prop::Scale | Prop::Opacity | Prop::FillOpacity => "%",
                Prop::Rotation | Prop::Skew => "\u{b0}",
                Prop::Space(sf::X_ROTATION | sf::Y_ROTATION | sf::ORIENTATION | sf::CONE) => {
                    "\u{b0}"
                }
                _ => "",
            };
            let dv = egui::DragValue::new(&mut x)
                .speed(match p {
                    Prop::Rotation | Prop::Skew => 0.5,
                    _ => 1.0,
                })
                .max_decimals(2)
                .update_while_editing(false)
                .suffix(suffix);
            let r = ui
                .add_enabled_ui(editable, |ui| ui.add_sized([NUMBER_W, h], dv))
                .inner;
            let axis = if p.dims() > 1 {
                [" x", " y", " z"][i.min(2)]
            } else {
                ""
            };
            let r = theme::label_as(r, &format!("{}{axis}", p.label()));
            if r.changed() {
                nv[i] = back(p, x);
            }
            response = Some(match response {
                Some(prev) => prev | r,
                None => r,
            });
        }
        if colour {
            ui.add_sized(
                [2.0 * NUMBER_W + gap, h],
                egui::Label::new(super::timeline::value_text(p, &v)),
            );
        }
        if let Some(r) = response {
            live_edit(app, id, p, v, nv, &r);
        }
    });
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        ui.spacing_mut().button_padding = egui::vec2(4.0, 1.0);
        let on_key = app
            .doc
            .anim()
            .track(id, p)
            .is_some_and(|tr| tr.key_at(app.anim.time).is_some());
        let r = ui.selectable_label(on_key, "<>");
        if theme::named(r, &format!("Key {} at the playhead", p.label()))
            .on_hover_text("Add or remove a key at the playhead")
            .clicked()
        {
            app.anim_toggle_key(id, p);
        }
        super::exprui::row_controls(ui, app, id, p);
    });
}

/// Width of one number field of an Inspector row.
pub(crate) const NUMBER_W: f32 = 46.0;

/// Properties the Inspector can change with its numbers (the rest show their value and can be
/// keyed with the diamond).
fn editable(p: Prop) -> bool {
    matches!(
        p,
        Prop::Anchor
            | Prop::Position
            | Prop::Scale
            | Prop::Rotation
            | Prop::Skew
            | Prop::Opacity
            | Prop::FillOpacity
            | Prop::Filter(_)
            | Prop::Adjust(_)
            | Prop::TrimStart
            | Prop::TrimEnd
            | Prop::TrimOffset
            | Prop::DashOffset
            | Prop::RepeatCopies
            | Prop::RepeatOffset
            | Prop::RepeatRotation
            | Prop::RepeatScale
            | Prop::MaskExpansion
            | Prop::MaskFeather
            | Prop::MaskOpacity
            | Prop::TextAnim(..)
            | Prop::Space(_)
            | Prop::PinPos(_)
            | Prop::IkTarget
            | Prop::BoneLength
    )
}

/// The live part of an Inspector edit, then the one command at its end.
fn live_edit(app: &mut Ui, id: LayerId, p: Prop, before: Value, now: Value, r: &egui::Response) {
    let changed = (0..p.dims()).any(|i| (now[i] - before[i]).abs() > 1e-9);
    if changed {
        if app.anim.insp.is_none_or(|(l, q, _)| (l, q) != (id, p)) {
            app.anim.insp = Some((id, p, before));
        }
        write_live(app, id, p, now);
    }
    let ended = r.drag_stopped() || (changed && !r.dragged());
    if ended && let Some((l, q, orig)) = app.anim.insp.take() {
        if (l, q) != (id, p) {
            return;
        }
        let fin = app.anim_value(id, p).unwrap_or(now);
        write_live(app, id, p, orig);
        app.anim_set_value(id, p, fin);
    }
}

/// Writes a value straight into the document (no undo step): the live part of a drag.
fn write_live(app: &mut Ui, id: LayerId, p: Prop, v: Value) {
    if p.is_transform() {
        if let Some(t) = transform_with(app, id, p, v)
            && let Some(l) = app.doc.layer_mut(id)
        {
            l.transform = t;
        }
    } else if prop::write(&mut app.doc, id, p, v) {
        if matches!(p, Prop::PinPos(_) | Prop::IkTarget | Prop::BoneLength) {
            app.doc.resolve_rigs();
        }
        // Shapes, text and animated masks are drawn from their settings.
        let paint: &[LayerId] = if p.needs_repaint() { &[id] } else { &[] };
        let mask: &[LayerId] = if p.needs_mask() { &[id] } else { &[] };
        nvp_core::anim::redraw(&mut app.doc, paint, mask);
    }
}

/// The layer transform with one channel set to `v`.
fn transform_with(app: &Ui, id: LayerId, p: Prop, v: Value) -> Option<nvp_core::Transform> {
    let anchor = app
        .doc
        .anim()
        .xf_base(id)
        .map(|b| super::parts_at(app.doc.anim(), id, b, app.anim.time).anchor)
        .unwrap_or_else(|| xform::default_anchor(&app.doc, id));
    let mut parts = xform::current_parts(&app.doc, id, anchor)?;
    if p == Prop::Anchor {
        // Moving the anchor keeps the layer where it is: the position follows.
        let old = parts.compose();
        parts.anchor = [v[0], v[1]];
        let (x, y) = old.apply((v[0] as f32, v[1] as f32));
        parts.position = [x as f64, y as f64];
    } else {
        set_channel(&mut parts, p, v);
    }
    Some(xform::layer_transform(&app.doc, id, parts.compose()))
}

impl Ui {
    /// Sets a property to `v` as one ordinary edit (one undo step); the router turns it into a
    /// key when the property is animated (or auto-key is on). The anchor of an animated layer
    /// is a key of its own (moving it keeps the layer in place).
    pub fn anim_set_value(&mut self, id: LayerId, p: Prop, v: Value) {
        if p == Prop::Anchor {
            let mut data = self.anim_editable(id, p);
            let t = self.anim.time;
            if data.track(id, p).is_some() || self.anim.autokey {
                if let Some(tr) = data.track_mut(id, p) {
                    tr.put(Key::new(t, v), true);
                }
            } else if let Some(mut base) = data.xf_base(id) {
                base.anchor = [v[0], v[1]];
                data.set_xf_base(id, base);
            }
            self.anim_commit("Anchor point", data);
            return;
        }
        let cmd: Option<Box<dyn Command>> = if p.is_transform() {
            transform_with(self, id, p, v)
                .map(|t| Box::new(nvp_core::SetTransform::new(id, t)) as Box<dyn Command>)
        } else {
            match p {
                Prop::Opacity => Some(Box::new(nvp_core::SetOpacity::new(
                    id,
                    v[0].clamp(0.0, 1.0) as f32,
                ))),
                Prop::FillOpacity => Some(Box::new(nvp_core::SetFillOpacity::new(
                    id,
                    v[0].clamp(0.0, 1.0) as f32,
                ))),
                Prop::Filter(n) => self.doc.filter(id).and_then(|f| {
                    let mut ps = f.params();
                    *ps.get_mut(n as usize)? = v[0] as f32;
                    nvp_core::Filter::from_params(f.kind(), &ps)
                        .map(|nf| Box::new(nvp_core::SetFilter::new(id, nf)) as Box<dyn Command>)
                }),
                Prop::Adjust(n) => self.doc.adjustment(id).and_then(|a| {
                    let mut ps = a.params();
                    *ps.get_mut(n as usize)? = v[0] as f32;
                    nvp_core::Adjustment::from_params(a.kind(), &ps).map(|na| {
                        Box::new(nvp_core::SetAdjustment::new(id, na)) as Box<dyn Command>
                    })
                }),
                Prop::Space(f) => self.doc.space(id).map(|s| {
                    let mut s = s.clone();
                    s.set(f, v);
                    Box::new(nvp_core::SetSpace::new(id, Some(s))) as Box<dyn Command>
                }),
                Prop::PinPos(_) | Prop::IkTarget | Prop::BoneLength => {
                    self.rig_value_command(id, p, v)
                }
                _ => None,
            }
        };
        match cmd {
            Some(c) => {
                self.exec_box(c);
                self.anim_settle_edits();
            }
            None => {
                // Looks without a command of their own: written and keyed directly.
                let mut data = self.anim_editable(id, p);
                let t = self.anim.time;
                if let Some(tr) = data.track_mut(id, p) {
                    tr.put(Key::new(t, p.clamp(v)), true);
                }
                self.anim_commit(&format!("Key {}", p.label()), data);
            }
        }
    }

    /// A ready-made animation for the selected layer (one undo step).
    pub fn anim_apply_template(&mut self, template: Template) {
        let Some(id) = self
            .selected
            .filter(|&id| prop::applies(&self.doc, id, Prop::Position))
        else {
            self.message = Some("Select a layer to animate first".into());
            return;
        };
        let s = self.doc.anim().setup;
        let fps = s.fps;
        let start = self.anim.time;
        let len = fps.frame_time(fps.frame_at(start) + (fps.as_f64() * 0.8).round() as i64);
        let end = Time(len.0.min(s.duration.0 - fps.frame_len()));
        let mut data = (*self.doc.anim_arc()).clone();
        if !data.has_transform(id) {
            let anchor = xform::default_anchor(&self.doc, id);
            if let Some(parts) = xform::current_parts(&self.doc, id, anchor) {
                data.set_xf_base(id, parts);
            }
        }
        let base: XfParts = data.xf_base(id).unwrap_or_default();
        let here = super::parts_at(&data, id, base, start);
        let opacity = prop::read(&self.doc, id, Prop::Opacity).map_or(1.0, |v| v[0]);
        let key = |data: &mut nvp_core::anim::AnimData, p: Prop, t: Time, v: Value| {
            if let Some(tr) = data.track_mut(id, p) {
                let mut k = Key::new(t, v);
                NamedEase::EasyEase.apply(&mut k);
                tr.put(k, false);
            }
        };
        let pos = channel(&here, Prop::Position);
        let (w, _) = self.doc.canvas_size();
        match template {
            Template::GlideIn => {
                let from = [pos[0] - w as f64 * 0.25, pos[1], 0.0, 0.0];
                key(&mut data, Prop::Position, start, from);
                key(&mut data, Prop::Position, end, pos);
                key(&mut data, Prop::Opacity, start, [0.0; 4]);
                key(&mut data, Prop::Opacity, end, [opacity, 0.0, 0.0, 0.0]);
            }
            Template::PopIn => {
                let sc = channel(&here, Prop::Scale);
                key(&mut data, Prop::Scale, start, [0.0001, 0.0001, 0.0, 0.0]);
                let mid = Time((start.0 + end.0) / 2);
                key(
                    &mut data,
                    Prop::Scale,
                    fps.snap(mid),
                    [sc[0] * 1.12, sc[1] * 1.12, 0.0, 0.0],
                );
                key(&mut data, Prop::Scale, end, sc);
            }
            Template::FadeOut => {
                key(&mut data, Prop::Opacity, start, [opacity, 0.0, 0.0, 0.0]);
                key(&mut data, Prop::Opacity, end, [0.0; 4]);
            }
        }
        self.anim_commit(template.label(), data);
    }
}

/// The built-in animations of the Library.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Template {
    GlideIn,
    PopIn,
    FadeOut,
}

impl Template {
    pub const ALL: [Template; 3] = [Template::GlideIn, Template::PopIn, Template::FadeOut];

    pub fn label(self) -> &'static str {
        match self {
            Template::GlideIn => "Glide in and fade in",
            Template::PopIn => "Pop in",
            Template::FadeOut => "Fade out",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Template::GlideIn => "glide_in",
            Template::PopIn => "pop_in",
            Template::FadeOut => "fade_out",
        }
    }

    pub fn parse(id: &str) -> Option<Template> {
        Template::ALL.into_iter().find(|t| t.id() == id)
    }
}

/// Which part of the Library shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LibraryTab {
    #[default]
    Templates,
    Presets,
    Media,
    Effects,
}

/// Live filters offered in the Library (added on top of the selected layer).
const LIBRARY_EFFECTS: [&str; 5] = [
    "gaussian_blur",
    "outer_glow",
    "drop_shadow",
    "lens_flare",
    "vignette",
];

/// The Library panel.
pub fn library(ui: &mut egui::Ui, app: &mut Ui) {
    ui.horizontal(|ui| {
        for (tab, name) in [
            (LibraryTab::Templates, "Templates"),
            (LibraryTab::Presets, "Presets"),
            (LibraryTab::Media, "Media"),
            (LibraryTab::Effects, "Effects"),
        ] {
            let r = ui.selectable_label(app.anim.library == tab, name);
            if theme::named(r, &format!("Library: {name}")).clicked() {
                app.anim.library = tab;
            }
        }
    });
    ui.separator();
    if app.anim.library == LibraryTab::Templates {
        crate::animtemplates::gallery(ui, app);
        return;
    }
    // The other tabs scroll as one: beside a long Inspector the Library is only a few rows high.
    egui::ScrollArea::vertical()
        .id_salt("library_body")
        .auto_shrink([false, false])
        .show(ui, |ui| library_body(ui, app));
}

fn library_body(ui: &mut egui::Ui, app: &mut Ui) {
    match app.anim.library {
        LibraryTab::Templates => {}
        LibraryTab::Presets => {
            ui.label(
                egui::RichText::new("Animate the selected layer from the playhead:")
                    .color(theme::tokens().text_dim)
                    .small(),
            );
            for p in super::AnimPreset::ALL {
                let r = ui.button(p.label());
                if theme::named(r, p.label()).clicked() {
                    let layers = app.selection();
                    if let Err(e) = app.anim_apply_preset(&layers, p, 0.8) {
                        app.message = Some(e);
                    }
                }
            }
        }
        LibraryTab::Media => {
            let r = ui.button("Place a picture...");
            if theme::named(r, "Place a picture").clicked() {
                app.ask_for_path(crate::app::FileAction::Place);
            }
            ui.label(
                egui::RichText::new("Video and sound come in a later version.")
                    .color(theme::tokens().text_dim)
                    .small(),
            );
        }
        LibraryTab::Effects => effects_browser(ui, app),
    }
}

/// The Effects part of the Library: a search box, the categories, and one button per effect
/// that adds it as a live filter layer on top of the selected layer (its settings and their
/// reset are in the layer's settings under the Layers panel; every number can be keyed).
fn effects_browser(ui: &mut egui::Ui, app: &mut Ui) {
    use nvp_core::fxlib::{Category, LIBRARY};
    let tok = theme::tokens();
    let r = ui.add(
        egui::TextEdit::singleline(&mut app.anim.fx_search)
            .hint_text("Search effects")
            .desired_width(f32::INFINITY),
    );
    theme::label_as(r, "Search effects");
    ui.horizontal_wrapped(|ui| {
        let r = ui.selectable_label(app.anim.fx_category.is_none(), "All");
        if theme::named(r, "Effect category: All").clicked() {
            app.anim.fx_category = None;
        }
        for c in Category::ALL {
            let r = ui.selectable_label(app.anim.fx_category == Some(c), c.label());
            if theme::named(r, &format!("Effect category: {}", c.label())).clicked() {
                app.anim.fx_category = Some(c);
            }
        }
    });
    ui.separator();
    let words: Vec<String> = app
        .anim
        .fx_search
        .split_whitespace()
        .map(str::to_lowercase)
        .collect();
    let hits = |label: &str, extra: &str| {
        let hay = format!("{label} {extra}").to_lowercase();
        words.iter().all(|w| hay.contains(w.as_str()))
    };
    let mut add: Option<&'static str> = None;
    if app.anim.fx_category.is_none() {
        // The classic live filters most used in motion work.
        for kind in LIBRARY_EFFECTS {
            let label = nvp_core::Filter::label_of(kind);
            if hits(label, kind) {
                let r = ui.button(label);
                if theme::named(r, &format!("Add effect {label}")).clicked() {
                    add = Some(kind);
                }
            }
        }
    }
    for c in Category::ALL {
        if app.anim.fx_category.is_some_and(|x| x != c) {
            continue;
        }
        let shown: Vec<_> = LIBRARY
            .iter()
            .filter(|i| i.category == c && hits(i.label, i.help))
            .collect();
        if shown.is_empty() {
            continue;
        }
        ui.label(egui::RichText::new(c.label()).small().color(tok.text_dim));
        ui.horizontal_wrapped(|ui| {
            for i in shown {
                let r = ui.button(i.label).on_hover_text(i.help);
                if theme::named(r, &format!("Add effect {}", i.label)).clicked() {
                    add = Some(i.id);
                }
            }
        });
    }
    if let Some(kind) = add {
        app.add_filter(kind);
    }
}

/// The Pro settings of the selected layer: motion path, shape keys, trim and repeater, the
/// animated mask, the track matte and text animators. Each change is one undo step.
fn pro_section(ui: &mut egui::Ui, app: &mut Ui, id: LayerId) {
    use nvp_core::anim::ShapeTarget;
    let tok = theme::tokens();
    let caption = |ui: &mut egui::Ui, t: &str| {
        ui.label(egui::RichText::new(t).small().color(tok.text_dim));
    };
    let mut err: Option<String> = None;
    if app.doc.anim().track(id, Prop::Position).is_some() {
        caption(ui, "Motion path");
        let mut orient = app.doc.anim().orients(id);
        let r = ui.checkbox(&mut orient, "Orient along path");
        if theme::label_as(r, "Orient along path")
            .on_hover_text("The layer turns to follow the direction it moves in")
            .changed()
            && let Err(e) = app.anim_set_orient(id, orient)
        {
            err = Some(e);
        }
        let mut show = !app.anim.hide_paths;
        let r = ui.checkbox(&mut show, "Show motion path");
        if theme::label_as(r, "Show motion path")
            .on_hover_text("Draw the path on the canvas with the Move tool; drag keys and handles")
            .changed()
        {
            app.anim.hide_paths = !show;
        }
    }
    if let Some(v) = app.doc.vector(id) {
        let has_rep = v.repeater.is_some();
        caption(ui, "Shape");
        ui.horizontal(|ui| {
            let r = ui.button("Key outline");
            if theme::named(r, "Key the outline")
                .on_hover_text("A shape key at the playhead: the outline morphs between its keys")
                .clicked()
                && let Err(e) = app.anim_shape_key(id, ShapeTarget::Path)
            {
                err = Some(e);
            }
            let mut rep = has_rep;
            let r = ui.checkbox(&mut rep, "Repeater");
            if theme::label_as(r, "Repeater")
                .on_hover_text(
                    "Copies of the shape, each moved, turned and scaled from the one before",
                )
                .changed()
                && let Err(e) = app.set_repeater(id, rep.then(nvp_core::Repeater::default))
            {
                err = Some(e);
            }
        });
    }
    caption(ui, "Mask and matte");
    ui.horizontal_wrapped(|ui| {
        let has = app.doc.layer(id).is_some_and(|l| l.mask_shape.is_some());
        if has {
            let r = ui.button("Key mask shape");
            if theme::named(r, "Key the mask shape").clicked()
                && let Err(e) = app.anim_shape_key(id, ShapeTarget::Mask)
            {
                err = Some(e);
            }
            let mut inv = app
                .doc
                .layer(id)
                .and_then(|l| l.mask_shape.as_ref())
                .is_some_and(|m| m.invert);
            let r = ui.checkbox(&mut inv, "Inverted");
            if theme::label_as(r, "Invert the animated mask").changed()
                && let Some(mut m) = app
                    .doc
                    .layer(id)
                    .and_then(|l| l.mask_shape.as_deref().cloned())
            {
                m.invert = inv;
                if let Err(e) = app.set_mask_shape(id, Some(m)) {
                    err = Some(e);
                }
            }
            let r = ui.button("Remove mask");
            if theme::named(r, "Remove the animated mask").clicked()
                && let Err(e) = app.set_mask_shape(id, None)
            {
                err = Some(e);
            }
        } else {
            for (ellipse, name) in [(false, "Rectangle mask"), (true, "Ellipse mask")] {
                let r = ui.button(name);
                if theme::named(r, &format!("Add an animated {}", name.to_lowercase()))
                    .on_hover_text("An animated mask over the layer: key its shape, feather, expansion and opacity")
                    .clicked()
                    && let Err(e) = app.add_mask_shape(id, ellipse)
                {
                    err = Some(e);
                }
            }
        }
    });
    let matte = app.doc.layer(id).and_then(|l| l.matte);
    let mut pick = matte;
    let combo = egui::ComboBox::from_id_salt("anim_matte")
        .selected_text(pick.map_or("No track matte", |m| m.label()))
        .show_ui(ui, |ui| {
            let r = ui.selectable_value(&mut pick, None, "No track matte");
            theme::named(r, "No track matte");
            for m in nvp_core::MatteMode::ALL {
                let r = ui.selectable_value(&mut pick, Some(m), m.label());
                theme::named(r, m.label());
            }
        });
    theme::label_as(combo.response, "Track matte").on_hover_text(
        "Show this layer only where the layer directly above it shows (or is bright)",
    );
    if pick != matte
        && let Err(e) = app.set_matte(id, pick)
    {
        err = Some(e);
    }
    if let Some(t) = app.doc.text(id) {
        let list = t.animators.clone();
        caption(ui, "Text animators");
        for (i, a) in list.iter().enumerate() {
            ui.horizontal(|ui| {
                let mut a2 = *a;
                let c = egui::ComboBox::from_id_salt(("anim_sel_shape", i))
                    .selected_text(a.shape.label())
                    .width(90.0)
                    .show_ui(ui, |ui| {
                        for s in nvp_core::SelShape::ALL {
                            let r = ui.selectable_value(&mut a2.shape, s, s.label());
                            theme::named(r, s.label());
                        }
                    });
                theme::label_as(c.response, &format!("Animator {} range shape", i + 1));
                let c = egui::ComboBox::from_id_salt(("anim_sel_units", i))
                    .selected_text(a.units.label())
                    .width(90.0)
                    .show_ui(ui, |ui| {
                        for u in nvp_core::SelUnits::ALL {
                            let r = ui.selectable_value(&mut a2.units, u, u.label());
                            theme::named(r, u.label());
                        }
                    });
                theme::label_as(c.response, &format!("Animator {} based on", i + 1));
                let r = ui.button("Remove");
                let remove = theme::named(r, &format!("Remove animator {}", i + 1)).clicked();
                if remove || a2 != *a {
                    let mut next = list.clone();
                    if remove {
                        next.remove(i);
                    } else {
                        next[i] = a2;
                    }
                    if let Err(e) = app.set_text_animators(id, next) {
                        err = Some(e);
                    }
                }
            });
        }
        let r = ui.button("Add animator");
        if theme::named(r, "Add a text animator")
            .on_hover_text("Move, scale, turn, fade, tint, space or blur letters picked by a range")
            .clicked()
        {
            let a = nvp_core::TextAnimator {
                opacity: 0.0,
                ..Default::default()
            };
            if let Err(e) = app.add_text_animator(id, a) {
                err = Some(e);
            }
        }
    }
    if let Some(e) = err {
        app.message = Some(e);
    }
}
