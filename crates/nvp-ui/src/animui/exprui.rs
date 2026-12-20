//! Expressions in the Effects persona: the editor window, the pick-whip, the Inspector's
//! expression button and the problems shown in the timeline. Every change is one undo step
//! (`SetAnim` through `anim_commit`); the language is `nvp_core::anim::expr`.

use nvp_core::LayerId;
use nvp_core::anim::Prop;
use nvp_core::anim::expr::{self, Problem};

use crate::app::Ui;
use crate::theme;

/// The payload of a pick-whip drag: the property whose expression gets the link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Whip(pub LayerId, pub Prop);

/// What the expression editor shows.
#[derive(Debug, Default)]
pub struct ExprUi {
    /// The property being edited.
    pub editing: Option<(LayerId, Prop)>,
    /// The text in the editor (applied with Apply).
    pub draft: String,
    /// Problems of the document's expressions for (epoch, generation, frame, revision): the
    /// revision catches a renamed, moved or deleted layer that a link names.
    problems: Option<(ProblemKey, Vec<Problem>)>,
}

/// (epoch, animation generation, frame, document revision) of a problem list.
type ProblemKey = (u64, u64, i64, u64);

impl Ui {
    /// The document's expression problems at the playhead (worked out again when the
    /// animation or the frame changes; while playing the last list is kept).
    pub fn expr_problems(&mut self) -> &[Problem] {
        let frame = self.doc.anim().setup.fps.frame_at(self.anim.time);
        let key = (
            self.epoch,
            self.doc.anim().generation(),
            frame,
            self.doc.revision(),
        );
        let stale = self
            .anim
            .expr
            .problems
            .as_ref()
            .is_none_or(|(k, _)| *k != key);
        if stale && (!self.anim.playing || self.anim.expr.problems.is_none()) {
            let list = if self.doc.anim().has_expressions() {
                expr::diagnose(&self.doc, self.anim.time)
            } else {
                Vec::new()
            };
            self.anim.expr.problems = Some((key, list));
        }
        self.anim
            .expr
            .problems
            .as_ref()
            .map_or(&[][..], |(_, l)| l.as_slice())
    }

    /// The problem of one property's expression, if it has one.
    pub fn expr_problem_of(&mut self, layer: LayerId, p: Prop) -> Option<Problem> {
        self.expr_problems()
            .iter()
            .find(|x| x.layer == layer && x.prop == p)
            .cloned()
    }

    /// Sets or removes (None) a property's expression as one undo step.
    pub fn expr_set(&mut self, layer: LayerId, p: Prop, text: Option<&str>) -> Result<(), String> {
        if !self.has_document {
            return Err("there is no document".into());
        }
        let mut data = (*self.doc.anim_arc()).clone();
        if !data.set_expression(&self.doc, layer, p, text, self.anim.time) {
            return Err(format!(
                "{} of this layer cannot have an expression",
                p.label()
            ));
        }
        let label = if text.is_some_and(|t| !t.trim().is_empty()) {
            "Set expression"
        } else {
            "Remove expression"
        };
        self.anim_commit(label, data);
        Ok(())
    }

    /// Switches an expression on or off (kept) as one undo step.
    pub fn expr_enable(&mut self, layer: LayerId, p: Prop, on: bool) -> Result<(), String> {
        let mut data = (*self.doc.anim_arc()).clone();
        if !data.set_expression_on(layer, p, on) {
            return Err(format!("{} has no expression", p.label()));
        }
        self.anim_commit(
            if on {
                "Switch expression on"
            } else {
                "Switch expression off"
            },
            data,
        );
        Ok(())
    }

    /// Opens the editor on a property (Alt-click on the stopwatch): a property without an
    /// expression gets `value` (it shows its keyed value) as one undo step.
    pub fn expr_open(&mut self, layer: LayerId, p: Prop) {
        let text = self
            .doc
            .anim()
            .track(layer, p)
            .and_then(|t| t.expression.clone());
        let text = match text {
            Some(t) => t,
            None => {
                if let Err(e) = self.expr_set(layer, p, Some("value")) {
                    self.message = Some(e);
                    return;
                }
                "value".to_string()
            }
        };
        self.anim.expr.editing = Some((layer, p));
        self.anim.expr.draft = text;
    }

    /// The pick-whip: the expression of `src` gets a link to property `to` (added to the
    /// editor's text when the editor shows `src`, else it becomes the expression).
    pub fn expr_pick_whip(&mut self, src: Whip, to: (LayerId, Prop)) {
        let Some(name) = self.doc.layer(to.0).map(|l| l.name.clone()) else {
            return;
        };
        let link = expr::pick_whip_text(&name, to.1);
        if self.anim.expr.editing == Some((src.0, src.1)) {
            let d = &mut self.anim.expr.draft;
            if d.trim() == "value" || d.trim().is_empty() {
                *d = link;
            } else {
                if !d.ends_with([' ', '\n', '(', '[', ',']) {
                    d.push(' ');
                }
                d.push_str(&link);
            }
            return;
        }
        if let Err(e) = self.expr_set(src.0, src.1, Some(&link)) {
            self.message = Some(e);
        }
    }
}

/// The Inspector's expression button and pick-whip handle for one property (drawn after the
/// key button). Returns nothing; changes go through the `Ui` methods.
pub fn row_controls(ui: &mut egui::Ui, app: &mut Ui, id: LayerId, p: Prop) {
    let track = app.doc.anim().track(id, p);
    let has = track.is_some_and(|t| t.expression.is_some());
    let on = track.is_some_and(|t| t.has_active_expression());
    let problem = if has {
        app.expr_problem_of(id, p)
    } else {
        None
    };
    let t = theme::tokens();
    let text = egui::RichText::new("=").color(if problem.is_some() {
        t.danger
    } else if on {
        t.accent
    } else {
        t.text_dim
    });
    let r = ui.selectable_label(on, text);
    let tip = match &problem {
        Some(pr) => format!("The expression is off: {}", pr.error),
        None if has => "Edit the expression (Alt-click the stopwatch too)".to_string(),
        None => "Give this property an expression".to_string(),
    };
    if theme::named(r, &format!("Expression of {}", p.label()))
        .on_hover_text(tip)
        .clicked()
    {
        app.expr_open(id, p);
    }
    // The pick-whip: drag it onto another property to link to it.
    let whip_id = egui::Id::new(("expr_whip", id, p));
    let r = ui
        .dnd_drag_source(whip_id, Whip(id, p), |ui| {
            ui.label(egui::RichText::new("@").color(t.text_dim));
        })
        .response;
    theme::named(r, &format!("Pick-whip of {}", p.label()))
        .on_hover_text("Drag onto another property to make this one follow it");
}

/// A row of the Inspector as a drop target of the pick-whip.
pub fn drop_target(app: &mut Ui, r: &egui::Response, id: LayerId, p: Prop) {
    if let Some(src) = r.dnd_hover_payload::<Whip>()
        && (src.0, src.1) != (id, p)
    {
        r.ctx.debug_painter().rect_stroke(
            r.rect.expand(2.0),
            theme::RADIUS,
            egui::Stroke::new(1.5, theme::tokens().accent),
            egui::StrokeKind::Outside,
        );
    }
    if let Some(src) = r.dnd_release_payload::<Whip>()
        && (src.0, src.1) != (id, p)
    {
        app.expr_pick_whip(*src, (id, p));
    }
}

/// The expression editor (a tool window that stays open beside the work, so another layer can
/// be selected and its properties pick-whipped).
pub fn window(ctx: &egui::Context, app: &mut Ui) {
    let Some((layer, p)) = app.anim.expr.editing else {
        return;
    };
    if app.doc.layer(layer).is_none() {
        app.anim.expr.editing = None;
        return;
    }
    let mut open = true;
    let win_id = egui::Id::new("Expression editor");
    let layer_name = app
        .doc
        .layer(layer)
        .map_or_else(String::new, |l| l.name.clone());
    let subtitle = format!("{} of {layer_name}", p.label());
    crate::dialogshell::tool(ctx, win_id, egui::Window::new("Expression"))
        .default_size([460.0, 320.0])
        .show(ctx, |ui| {
            if crate::dialogshell::title_row(ui, "Expression", Some(&subtitle), true) {
                open = false;
            }
            let r = ui.add(
                egui::TextEdit::multiline(&mut app.anim.expr.draft)
                    .code_editor()
                    .desired_rows(6)
                    .desired_width(f32::INFINITY),
            );
            theme::label_as(r, "Expression text");
            let t = theme::tokens();
            match expr::check(&app.anim.expr.draft, p) {
                Ok(info) => {
                    let mut s = String::from("No mistakes");
                    if !info.layers.is_empty() {
                        s.push_str(&format!("; reads {}", info.layers.join(", ")));
                    }
                    if !info.uses_time {
                        s.push_str("; does not change with time");
                    }
                    ui.label(egui::RichText::new(s).color(t.text_dim).small());
                }
                Err(e) => {
                    ui.label(egui::RichText::new(e.to_string()).color(t.danger));
                }
            }
            if let Some(pr) = app.expr_problem_of(layer, p) {
                ui.label(egui::RichText::new(format!("Now off: {}", pr.error)).color(t.danger));
            }
            ui.horizontal(|ui| {
                let r = ui
                    .dnd_drag_source(
                        egui::Id::new(("expr_whip_editor", layer, p)),
                        Whip(layer, p),
                        |ui| {
                            ui.label("@ Pick-whip");
                        },
                    )
                    .response;
                theme::named(r, "Pick-whip")
                    .on_hover_text("Drag onto a property in the Inspector to add a link to it");
                ui.label(
                    egui::RichText::new(
                        "value, time, wiggle(f, a), loopOut(), layer(\"Name\").position",
                    )
                    .color(t.text_dim)
                    .small(),
                );
            });
            let on = app
                .doc
                .anim()
                .track(layer, p)
                .is_some_and(|tr| tr.expression_on);
            let mut on2 = on;
            ui.horizontal(|ui| {
                let r = theme::toggle_switch(ui, &mut on2);
                theme::label_as(r, "Expression on");
                ui.label("On");
            });
            if on2 != on
                && let Err(e) = app.expr_enable(layer, p, on2)
            {
                app.message = Some(e);
            }
            let (remove, apply) = crate::dialogshell::footer(
                ui,
                |ui| {
                    ui.add(crate::dialogshell::secondary_button("Remove"))
                        .on_hover_text("Take the expression away (the keys stay)")
                        .clicked()
                },
                |ui| {
                    ui.add(crate::dialogshell::primary_button("Apply"))
                        .clicked()
                },
            );
            if apply {
                let text = app.anim.expr.draft.clone();
                if let Err(e) = app.expr_set(layer, p, Some(&text)) {
                    app.message = Some(e);
                }
            }
            if remove {
                if let Err(e) = app.expr_set(layer, p, None) {
                    app.message = Some(e);
                }
                open = false;
            }
        });
    if !open {
        app.anim.expr.editing = None;
    }
}
