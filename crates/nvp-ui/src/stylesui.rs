//! Text styles in the program: making, changing and applying the document's paragraph and
//! character styles, and the Text Styles panel.
//!
//! A change of the style sheet and the new pictures of every text layer that follows a style are
//! one undo step (`Ui::commit_styles`). While text is being edited, styles are applied to the
//! text of the session; otherwise to the selected text layer.

use crate::theme::FieldExt as _;
use nvp_core::{
    LayerId, ParaFormat, SetStyles, SetText, SpanStyle, StyleSheet, TextAlign, TextData, TiledImage,
};

use crate::app::Ui;
use crate::textui::{Look, ParaLook};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum StyleKind {
    #[default]
    Para,
    Char,
}

/// What the panel is showing and editing.
#[derive(Default)]
pub struct StylePanel {
    pub kind: StyleKind,
    pub selected: Option<u32>,
    /// The style being edited and the values it had when it was loaded (the draft is only put into
    /// the document with "Apply changes").
    draft: Option<(Draft, Draft)>,
    font_search: String,
}

/// The editable values of one style.
#[derive(Clone, PartialEq)]
struct Draft {
    id: u32,
    name: String,
    based_on: Option<u32>,
    look: SpanStyle,
    format: ParaFormat,
}

impl Draft {
    fn of(sheet: &StyleSheet, id: u32) -> Option<Draft> {
        if let Some(s) = sheet.char_style(id) {
            return Some(Draft {
                id,
                name: s.name.clone(),
                based_on: s.based_on,
                look: s.look.clone(),
                format: ParaFormat::default(),
            });
        }
        let s = sheet.para_style(id)?;
        Some(Draft {
            id,
            name: s.name.clone(),
            based_on: s.based_on,
            look: s.look.clone(),
            format: s.format,
        })
    }

    /// The sheet with this style replaced by the draft.
    fn put_into(&self, sheet: &mut StyleSheet) {
        sheet.set_based_on(self.id, self.based_on);
        sheet.rename(self.id, &self.name);
        if let Some(s) = sheet.chars.iter_mut().find(|s| s.id == self.id) {
            s.look = self.look.clone();
        }
        if let Some(s) = sheet.paras.iter_mut().find(|s| s.id == self.id) {
            s.look = self.look.clone();
            s.format = self.format;
        }
    }
}

impl Ui {
    /// Draws `data` as it looks under `sheet` (a style sheet that is not in the document yet).
    fn render_under(
        &self,
        data: &TextData,
        id: LayerId,
        sheet: &StyleSheet,
    ) -> Result<(TiledImage, u32), String> {
        let Some(lib) = self.fonts.get() else {
            return Err("The fonts are still loading".into());
        };
        let (chain, which) = self.doc.chain_frames(id);
        let refs: Vec<&nvp_core::FrameData> = chain.iter().collect();
        let rendered = nvp_text::render_chain(
            lib,
            &self.doc.rendered_text_with(id, data, sheet),
            &refs,
            which,
        )
        .map_err(|e| e.to_string())?;
        let mut img = TiledImage::new(rendered.width, rendered.height);
        img.blit_rgba8(0, 0, rendered.width, rendered.height, &rendered.rgba);
        Ok((img, nvp_text::padding(data)))
    }

    /// Puts `new` in as the document's style sheet and draws again every text layer that follows
    /// a style, as one undo step.
    pub fn commit_styles(&mut self, new: StyleSheet) {
        self.commit_styles_with(new, |_| {});
    }

    /// Like `commit_styles`, and `fix` is run on the text of every text layer first (to forget a
    /// style that is gone, say).
    fn commit_styles_with(&mut self, new: StyleSheet, fix: impl Fn(&mut TextData)) {
        if &new == self.doc.styles() {
            return;
        }
        let editing = self.text_session.as_ref().map(|s| s.layer);
        let mut commands: Vec<Box<dyn nvp_core::Command>> =
            vec![Box::new(SetStyles::new(new.clone()))];
        for id in self.doc.walk() {
            if Some(id) == editing {
                continue;
            }
            let (Some(old), Some(layer)) = (self.doc.text(id), self.doc.layer(id)) else {
                continue;
            };
            let mut data = old.clone();
            fix(&mut data);
            if !data.uses_styles() && !old.uses_styles() {
                continue;
            }
            if let Ok((img, _)) = self.render_under(&data, id, &new) {
                commands.push(Box::new(SetText::edit(id, data, img, layer.transform)));
            }
        }
        self.exec_batch("Change text styles", commands);
        if self.text_session.is_some() {
            self.update_text(false);
        }
    }

    /// The look and paragraph settings at the caret / selection start of the text being edited, or
    /// of the start of the selected text layer, with styles spelled out.
    fn current_look(&self) -> Option<(Look, ParaLook)> {
        if let Some(s) = &self.text_session {
            let resolved = s.data.resolved(self.doc.styles());
            let lay = self.edit_layout()?;
            let at = lay.range(s.sel).start.min(lay.focus_index(s.sel));
            let at = if lay.is_caret(s.sel) {
                lay.focus_index(s.sel)
            } else {
                at
            };
            return Some((
                Look::of(&resolved, Some(at)),
                ParaLook::of(&resolved, resolved.paragraph_at(at)),
            ));
        }
        let id = self.selected?;
        let data = self.doc.text(id)?.resolved(self.doc.styles());
        Some((Look::of(&data, Some(0)), ParaLook::of(&data, 0)))
    }

    /// Makes a style from what the text at the caret looks like.
    pub fn new_style_from_selection(&mut self, kind: StyleKind, name: &str) -> Option<u32> {
        let (look, para) = self.current_look()?;
        let mut sheet = self.doc.styles().clone();
        let id = match kind {
            StyleKind::Char => sheet.add_char(name, look.to_span(), None)?,
            StyleKind::Para => sheet.add_para(name, para.to_format(), look.to_span(), None)?,
        };
        self.commit_styles(sheet);
        Some(id)
    }

    /// Makes style `id` look like the text at the caret.
    pub fn redefine_style(&mut self, id: u32) {
        let Some((look, para)) = self.current_look() else {
            self.message = Some("Select text (or a text layer) to take the look from".into());
            return;
        };
        let mut sheet = self.doc.styles().clone();
        if let Some(s) = sheet.chars.iter_mut().find(|s| s.id == id) {
            s.look = look.to_span();
        } else if let Some(s) = sheet.paras.iter_mut().find(|s| s.id == id) {
            s.look = look.to_span();
            s.format = para.to_format();
        }
        self.commit_styles(sheet);
    }

    pub fn delete_style(&mut self, id: u32) {
        let mut sheet = self.doc.styles().clone();
        sheet.remove(id);
        // Text that followed it is set free of it (and the id is never left dangling).
        self.commit_styles_with(sheet, |d| d.drop_style(id));
        if let Some(s) = &mut self.text_session {
            s.data.drop_style(id);
        }
        if self.style_panel.selected == Some(id) {
            self.style_panel.selected = None;
        }
    }

    /// Changes the text of the layer under edit or, without editing, of the selected text layer.
    fn restyle_text(&mut self, kind: StyleKind, style: Option<u32>) {
        if self.text_session.is_some() {
            let Some(lay) = self.edit_layout() else {
                return;
            };
            let sel = self
                .text_session
                .as_ref()
                .map(|s| s.sel)
                .unwrap_or_default();
            let r = lay.range(sel);
            let at = lay.focus_index(sel);
            match kind {
                StyleKind::Char => {
                    if r.is_empty() {
                        self.message = Some("Select some text to give it a character style".into());
                        return;
                    }
                    self.edit_session(|d| d.set_char_style(r, style));
                }
                StyleKind::Para => {
                    let range = if r.is_empty() { at..at } else { r };
                    self.edit_session(|d| d.set_para_style(range, style));
                }
            }
            return;
        }
        let Some(id) = self.selected.filter(|i| self.doc.text(*i).is_some()) else {
            self.message = Some("Select a text layer (or edit text) first".into());
            return;
        };
        self.restyle_layer(id, |d| {
            let all = 0..d.text.len();
            match kind {
                StyleKind::Char => d.set_char_style(all, style),
                StyleKind::Para => d.set_para_style(all, style),
            }
        });
    }

    fn restyle_layer(&mut self, id: LayerId, f: impl FnOnce(&mut TextData)) {
        let (Some(mut data), Some(layer)) = (self.doc.text(id).cloned(), self.doc.layer(id)) else {
            return;
        };
        let transform = layer.transform;
        f(&mut data);
        data.sanitize();
        if let Ok((img, _)) = self.render_under(&data, id, &self.doc.styles().clone()) {
            self.exec(SetText::edit(id, data, img, transform));
        }
    }

    pub fn apply_style(&mut self, id: u32) {
        let kind = if self.doc.styles().char_style(id).is_some() {
            StyleKind::Char
        } else {
            StyleKind::Para
        };
        self.restyle_text(kind, Some(id));
    }

    /// Takes the style of `kind` off the text at the caret / selection (or the selected layer).
    pub fn clear_style(&mut self, kind: StyleKind) {
        self.restyle_text(kind, None);
    }
}

fn opt_row<T: Clone>(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut Option<T>,
    default: T,
    edit: impl FnOnce(&mut egui::Ui, &mut T),
) {
    ui.horizontal(|ui| {
        let mut on = value.is_some();
        if ui
            .checkbox(&mut on, "")
            .on_hover_text("Off: the value comes from the style this one is based on, or the text")
            .changed()
        {
            *value = on.then(|| default.clone());
        }
        ui.label(label);
        if let Some(v) = value {
            edit(ui, v);
        }
    });
}

/// The Text Styles panel.
pub fn panel(ui: &mut egui::Ui, app: &mut Ui) {
    if !app.has_document {
        ui.add_space(8.0);
        ui.weak("No document");
        return;
    }
    let sheet = app.doc.styles().clone();
    let editing = app.text_session.is_some();
    let layer_is_text = app.selected.is_some_and(|i| app.doc.text(i).is_some());
    ui.horizontal(|ui| {
        ui.selectable_value(&mut app.style_panel.kind, StyleKind::Para, "Paragraph");
        ui.selectable_value(&mut app.style_panel.kind, StyleKind::Char, "Character");
    });
    ui.weak(if editing {
        "Applies to the selected text (paragraph styles: the paragraph at the caret)"
    } else if layer_is_text {
        "Applies to the whole selected text layer"
    } else {
        "Select a text layer, or edit text, to apply a style"
    });
    let kind = app.style_panel.kind;
    let rows: Vec<(u32, String)> = match kind {
        StyleKind::Para => sheet.paras.iter().map(|s| (s.id, s.name.clone())).collect(),
        StyleKind::Char => sheet.chars.iter().map(|s| (s.id, s.name.clone())).collect(),
    };
    if app
        .style_panel
        .selected
        .is_some_and(|id| !rows.iter().any(|r| r.0 == id))
    {
        app.style_panel.selected = None;
    }
    egui::ScrollArea::vertical()
        .id_salt("style_list")
        .max_height(140.0)
        .show(ui, |ui| {
            if rows.is_empty() {
                ui.weak("No styles yet: format some text, then use \"New from selection\"");
            }
            for (id, name) in &rows {
                let r = ui.selectable_label(app.style_panel.selected == Some(*id), name);
                if r.clicked() {
                    app.style_panel.selected = Some(*id);
                }
                if r.double_clicked() {
                    app.apply_style(*id);
                }
            }
        });
    let selected = app.style_panel.selected;
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(selected.is_some(), egui::Button::new("Apply"))
            .clicked()
            && let Some(id) = selected
        {
            app.apply_style(id);
        }
        if ui.button("New from selection").clicked() {
            let name = if kind == StyleKind::Para {
                "Paragraph style"
            } else {
                "Character style"
            };
            if let Some(id) = app.new_style_from_selection(kind, name) {
                app.style_panel.selected = Some(id);
            } else {
                app.message =
                    Some("Select a text layer (or edit text) to take the look from".into());
            }
        }
        if ui
            .add_enabled(selected.is_some(), egui::Button::new("Redefine"))
            .on_hover_text("Make the style look like the selected text")
            .clicked()
            && let Some(id) = selected
        {
            app.redefine_style(id);
        }
        if ui
            .add_enabled(selected.is_some(), egui::Button::new("Delete"))
            .clicked()
            && let Some(id) = selected
        {
            app.delete_style(id);
        }
        if ui
            .button("No style")
            .on_hover_text("Take the style off the selected text")
            .clicked()
        {
            app.clear_style(kind);
        }
    });
    ui.separator();

    // The draft of the selected style.
    let Some(id) = app.style_panel.selected else {
        app.style_panel.draft = None;
        return;
    };
    let stored = Draft::of(&sheet, id);
    match (&app.style_panel.draft, &stored) {
        (Some((d, _)), _) if d.id != id => {
            app.style_panel.draft = stored.clone().map(|s| (s.clone(), s))
        }
        (None, Some(s)) => app.style_panel.draft = Some((s.clone(), s.clone())),
        // The style changed behind our back (undo, redefine): reload unless being edited.
        (Some((d, base)), Some(s)) if base != s && d == base => {
            app.style_panel.draft = Some((s.clone(), s.clone()));
        }
        _ => {}
    }
    let Some((mut draft, base)) = app.style_panel.draft.clone() else {
        return;
    };
    egui::ScrollArea::vertical()
        .id_salt("style_edit")
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label("Name");
                ui.text_edit_singleline(&mut draft.name);
            });
            let parents: Vec<(u32, String)> = rows
                .iter()
                .filter(|(i, _)| *i != id && !sheet.would_loop(id, *i))
                .cloned()
                .collect();
            ui.horizontal(|ui| {
                ui.label("Based on");
                let shown = draft
                    .based_on
                    .and_then(|b| rows.iter().find(|r| r.0 == b))
                    .map_or("(nothing)", |r| r.1.as_str())
                    .to_string();
                egui::ComboBox::from_id_salt("style_based_on")
                    .selected_text(shown)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut draft.based_on, None, "(nothing)");
                        for (pid, pname) in &parents {
                            ui.selectable_value(&mut draft.based_on, Some(*pid), pname);
                        }
                    });
            });
            ui.separator();
            let fonts = app.fonts.clone();
            opt_row(
                ui,
                "Font",
                &mut draft.look.family,
                "sans-serif".to_string(),
                |ui, f| {
                    if let Some(lib) = fonts.get() {
                        crate::textui::font_picker(
                            ui,
                            lib,
                            f,
                            &mut app.style_panel.font_search,
                            &app.recent_fonts,
                            &mut app.font_previews,
                        );
                    }
                },
            );
            opt_row(ui, "Size", &mut draft.look.size, 24.0, |ui, v| {
                ui.add_field(egui::DragValue::new(v).range(4.0..=2000.0).suffix(" px"));
            });
            opt_row(ui, "Bold", &mut draft.look.bold, true, |ui, v| {
                ui.checkbox(v, "");
            });
            opt_row(ui, "Italic", &mut draft.look.italic, true, |ui, v| {
                ui.checkbox(v, "");
            });
            opt_row(ui, "Underline", &mut draft.look.underline, true, |ui, v| {
                ui.checkbox(v, "");
            });
            opt_row(
                ui,
                "Strike-through",
                &mut draft.look.strike,
                true,
                |ui, v| {
                    ui.checkbox(v, "");
                },
            );
            opt_row(
                ui,
                "Colour",
                &mut draft.look.color,
                [0, 0, 0, 255],
                |ui, v| {
                    crate::textui::text_colour(ui, v);
                },
            );
            if draft.look.features.is_some() {
                ui.horizontal(|ui| {
                    ui.label(format!(
                        "OpenType: {} setting(s) kept from the text",
                        draft.look.features.as_ref().map_or(0, Vec::len)
                    ));
                    if ui.small_button("Clear").clicked() {
                        draft.look.features = None;
                    }
                });
            }
            if kind == StyleKind::Para {
                ui.separator();
                opt_row(
                    ui,
                    "Align",
                    &mut draft.format.align,
                    TextAlign::Left,
                    |ui, a| {
                        for (v, n) in [
                            (TextAlign::Left, "Left"),
                            (TextAlign::Center, "Centre"),
                            (TextAlign::Right, "Right"),
                            (TextAlign::Justify, "Justify"),
                        ] {
                            ui.selectable_value(a, v, n);
                        }
                    },
                );
                let px = |ui: &mut egui::Ui, v: &mut f32| {
                    ui.add_field(
                        egui::DragValue::new(v)
                            .range(0.0..=2000.0)
                            .speed(1.0)
                            .suffix(" px"),
                    );
                };
                opt_row(
                    ui,
                    "First line indent",
                    &mut draft.format.first_indent,
                    0.0,
                    px,
                );
                opt_row(ui, "Left indent", &mut draft.format.left_indent, 0.0, px);
                opt_row(ui, "Right indent", &mut draft.format.right_indent, 0.0, px);
                opt_row(ui, "Space before", &mut draft.format.space_before, 0.0, px);
                opt_row(ui, "Space after", &mut draft.format.space_after, 0.0, px);
                opt_row(
                    ui,
                    "Line spacing",
                    &mut draft.format.line_spacing,
                    1.0,
                    |ui, v| {
                        ui.add_field(egui::DragValue::new(v).range(0.5..=4.0).speed(0.01));
                    },
                );
                ui.separator();
                ui.label("Typesetting");
                crate::typoui::para_rows(ui, &mut draft.format.typo, true, nvp_core::Lang::EnUs);
            }
            ui.separator();
            let dirty = draft != base;
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(dirty, egui::Button::new("Apply changes"))
                    .clicked()
                {
                    let mut new = sheet.clone();
                    draft.put_into(&mut new);
                    app.commit_styles(new);
                    app.style_panel.draft = None;
                } else {
                    app.style_panel.draft = Some((draft.clone(), base.clone()));
                }
                if ui.add_enabled(dirty, egui::Button::new("Revert")).clicked() {
                    app.style_panel.draft = Some((base.clone(), base.clone()));
                }
                if dirty {
                    ui.colored_label(crate::theme::tokens().warning, "not applied yet");
                }
            });
        });
}
