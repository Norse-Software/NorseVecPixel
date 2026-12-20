//! Document info (title, author) and the table of contents: a text layer whose text is made
//! from the headings of the document (paragraphs in the styles it follows), with page numbers.
//! "Update" makes the text again; between updates it is ordinary text.

use crate::theme::FieldExt as _;
use nvp_core::{
    AddTextLayer, Command, DocInfo, FrameData, Heading, IndexEntry, IndexSettings, LayerId,
    ParaFormat, SetInfo, SetText, TabKind, TabStop, TabStops, TextAlign, TextData, TiledImage,
    TocSettings, Transform,
};

use crate::app::Ui;
use crate::theme::Named;

/// The text shown while the document has no headings.
const NO_HEADINGS: &str = "(no headings yet)";

impl Ui {
    /// The headings `toc` asks for, with the page they are on.
    fn toc_headings(&self, toc: &TocSettings) -> Vec<Heading> {
        let Some(lib) = self.fonts.get() else {
            return self.doc.headings(toc, &|_, _| None);
        };
        self.doc.headings(toc, &|id, at| {
            let data = self.doc.text(id)?.resolved(self.doc.styles());
            let (chain, which) = self.doc.chain_frames(id);
            if chain.len() < 2 {
                return None;
            }
            let refs: Vec<&FrameData> = chain.iter().collect();
            let lay = nvp_text::text_layout_chain(lib, &data, &refs, which)?;
            Some(lay.frame_of(at))
        })
    }

    /// The text of a table of contents: one paragraph per heading, indented by level, with the
    /// page number after a right-aligned tab.
    fn toc_data(&self, base: &TextData, toc: &TocSettings, heads: &[Heading]) -> TextData {
        let mut d = base.clone();
        d.spans.clear();
        d.toc = Some(toc.clone());
        d.box_width = Some(toc.number_at);
        d.align = TextAlign::Left;
        if heads.is_empty() {
            d.text = NO_HEADINGS.into();
            d.paras = Vec::new();
            d.sanitize();
            return d;
        }
        let tabs = toc.page_numbers.then(|| {
            TabStops::new(&[TabStop {
                pos: toc.number_at,
                kind: TabKind::Right,
            }])
        });
        d.text = heads
            .iter()
            .map(|h| {
                let title: String = h.text.chars().filter(|c| *c != '\t').collect();
                if toc.page_numbers {
                    format!("{title}\t{}", self.doc.page_label_of(h.page))
                } else {
                    title
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        d.paras = heads
            .iter()
            .map(|h| ParaFormat {
                left_indent: Some(f32::from(h.level.saturating_sub(1)) * toc.indent),
                tabs,
                ..ParaFormat::default()
            })
            .collect();
        d.sanitize();
        d
    }

    /// Settings for a new table of contents: the paragraph styles called "Heading 1", "Heading
    /// 2" ... if there are any, else every paragraph style in order.
    fn default_toc(&self) -> TocSettings {
        let paras = &self.doc.styles().paras;
        let mut styles: Vec<(u32, u8)> = paras
            .iter()
            .filter_map(|p| {
                let lower = p.name.to_lowercase();
                let n: u8 = lower.strip_prefix("heading")?.trim().parse().ok()?;
                (1..=nvp_core::MAX_TOC_LEVEL)
                    .contains(&n)
                    .then_some((p.id, n))
            })
            .collect();
        if styles.is_empty() {
            styles = paras
                .iter()
                .take(3)
                .enumerate()
                .map(|(i, p)| (p.id, i as u8 + 1))
                .collect();
        }
        TocSettings {
            styles,
            ..TocSettings::default()
        }
    }

    /// Makes a table of contents on the page of the selected layer (or the first page).
    pub fn insert_toc(&mut self) {
        if self.doc.styles().paras.is_empty() {
            self.message = Some(
                "Make paragraph styles for the headings first (Text Styles panel), then insert the table of contents"
                    .into(),
            );
            return;
        }
        let Some(lib) = self.fonts.get() else {
            self.message = Some("The fonts are still loading; try again in a moment".into());
            return;
        };
        let toc = self.default_toc();
        let heads = self.toc_headings(&toc);
        let base = TextData {
            size: 28.0,
            ..self.text_defaults.clone()
        };
        let data = self.toc_data(&base, &toc, &heads);
        let frame = FrameData::default();
        let Ok(r) = nvp_text::render_in(lib, &data.resolved(self.doc.styles()), Some(&frame))
        else {
            self.message = Some("Cannot draw the table of contents".into());
            return;
        };
        let mut img = TiledImage::new(r.width, r.height);
        img.blit_rgba8(0, 0, r.width, r.height, &r.rgba);
        let pages = self.pages();
        let page = self
            .selected
            .and_then(|id| self.doc.page_of_layer(id))
            .map_or(0, |p| p as usize - 1)
            .min(pages.len() - 1);
        let (x, y) = (pages[page].x as f32 + 60.0, pages[page].y as f32 + 60.0);
        let pad = nvp_text::padding(&data) as f32;
        let before = self.doc.walk();
        self.exec(
            AddTextLayer::new("Table of Contents", None, data, img)
                .frame(frame)
                .at(Transform::translate(x - pad, y - pad)),
        );
        self.selected = self.doc.walk().into_iter().find(|i| !before.contains(i));
    }

    /// The tables of contents in the document.
    pub fn toc_layers(&self) -> Vec<LayerId> {
        self.doc
            .walk()
            .into_iter()
            .filter(|&id| self.doc.text(id).is_some_and(|t| t.toc.is_some()))
            .collect()
    }

    /// The text a generated layer should have now (`None`: it is not one).
    fn generated_data(
        &self,
        id: LayerId,
        toc: Option<&TocSettings>,
        idx: Option<&IndexSettings>,
    ) -> Option<TextData> {
        let old = self.doc.text(id)?;
        if old.footnote_area {
            return Some(self.footnote_data(id, old));
        }
        if let Some(i) = idx.or(old.index.as_ref()).filter(|_| old.toc.is_none()) {
            let entries = self.index_entries(i);
            return Some(self.index_data(old, i, &entries));
        }
        let toc = toc.or(old.toc.as_ref())?;
        let heads = self.toc_headings(toc);
        Some(self.toc_data(old, toc, &heads))
    }

    /// Makes the text of the generated layers `ids` again from the document, as one undo step.
    /// `toc` / `idx` replace the settings of the layer.
    fn update_generated(
        &mut self,
        ids: Vec<LayerId>,
        toc: Option<TocSettings>,
        idx: Option<IndexSettings>,
        what: &str,
    ) {
        if self.text_session.is_some() {
            self.finish_text(true);
        }
        let Some(lib) = self.fonts.get() else {
            self.message = Some("The fonts are still loading; try again in a moment".into());
            return;
        };
        let mut commands: Vec<Box<dyn Command>> = Vec::new();
        for id in ids {
            let (Some(old), Some(layer)) = (self.doc.text(id), self.doc.layer(id)) else {
                continue;
            };
            let Some(data) = self.generated_data(id, toc.as_ref(), idx.as_ref()) else {
                continue;
            };
            if data == *old {
                continue;
            }
            let (chain, which) = self.doc.chain_frames(id);
            let refs: Vec<&FrameData> = chain.iter().collect();
            let Ok(r) =
                nvp_text::render_chain(lib, &self.doc.rendered_text(id, &data), &refs, which)
            else {
                continue;
            };
            let mut img = TiledImage::new(r.width, r.height);
            img.blit_rgba8(0, 0, r.width, r.height, &r.rgba);
            commands.push(Box::new(SetText::edit(id, data, img, layer.transform)));
        }
        if commands.is_empty() {
            self.message = Some(format!("The {what} is up to date"));
        } else {
            self.exec_batch("Update generated text", commands);
        }
    }

    /// Makes the text of the tables of contents again (`only` one, or all), as one undo step.
    /// `settings` replaces the settings of `only`.
    pub fn update_tocs(&mut self, only: Option<LayerId>, settings: Option<TocSettings>) {
        let ids = only.map_or_else(|| self.toc_layers(), |id| vec![id]);
        self.update_generated(ids, settings, None, "table of contents");
    }

    /// The same for indexes.
    pub fn update_indexes(&mut self, only: Option<LayerId>, settings: Option<IndexSettings>) {
        let ids = only.map_or_else(|| self.index_layers(), |id| vec![id]);
        self.update_generated(ids, None, settings, "index");
    }

    /// The footnote areas in the document.
    pub fn footnote_areas(&self) -> Vec<LayerId> {
        self.doc
            .walk()
            .into_iter()
            .filter(|&id| self.doc.text(id).is_some_and(|t| t.footnote_area))
            .collect()
    }

    /// The footnotes of the document in order (the number of each is its place + 1), with the
    /// page of the frame each mark is in.
    fn all_footnotes(&self) -> Vec<nvp_core::Footnote> {
        let Some(lib) = self.fonts.get() else {
            return self.doc.footnotes(&|_, _| None);
        };
        self.doc.footnotes(&|id, at| {
            let data = self.doc.text(id)?.resolved(self.doc.styles());
            let (chain, which) = self.doc.chain_frames(id);
            if chain.len() < 2 {
                return None;
            }
            let refs: Vec<&FrameData> = chain.iter().collect();
            Some(nvp_text::text_layout_chain(lib, &data, &refs, which)?.frame_of(at))
        })
    }

    /// The text of a footnote area: the notes whose marks are on the area's page, each after its
    /// number.
    fn footnote_data(&self, id: LayerId, base: &TextData) -> TextData {
        let page = self.doc.page_of_layer(id).unwrap_or(1);
        let mut d = base.clone();
        d.spans.clear();
        d.toc = None;
        d.index = None;
        d.footnote_area = true;
        let lines: Vec<String> = self
            .all_footnotes()
            .iter()
            .enumerate()
            .filter(|(_, n)| n.page == page)
            .map(|(i, n)| format!("{} {}", nvp_core::superscript(i as u32 + 1), n.text))
            .collect();
        d.text = if lines.is_empty() {
            " ".into()
        } else {
            lines.join("\n")
        };
        d.paras = if lines.len() > 1 {
            lines
                .iter()
                .map(|_| ParaFormat {
                    space_before: Some(4.0),
                    ..ParaFormat::default()
                })
                .collect()
        } else {
            Vec::new()
        };
        d.sanitize();
        d
    }

    /// Makes the selected text layer a footnote area (or, when it is one, a plain text again).
    pub fn toggle_footnote_area(&mut self) {
        let Some(id) = self.selected else { return };
        let Some(old) = self.doc.text(id).cloned() else {
            self.message = Some("Select a text frame at the bottom of a page first".into());
            return;
        };
        if old.toc.is_some() || old.index.is_some() {
            self.message = Some("A table of contents or an index cannot hold footnotes".into());
            return;
        }
        if old.footnote_area {
            let mut d = old;
            d.footnote_area = false;
            self.apply_text_data(id, d, "Footnote area off");
            return;
        }
        let mut d = old;
        d.footnote_area = true;
        let d = self.footnote_data(id, &d);
        self.apply_text_data(id, d, "Make footnote area");
    }

    /// Replaces the text data of a layer and draws it, as one undo step.
    pub(crate) fn apply_text_data(&mut self, id: LayerId, data: TextData, label: &'static str) {
        if self.text_session.is_some() {
            self.finish_text(true);
        }
        let (Some(lib), Some(layer)) = (self.fonts.get(), self.doc.layer(id)) else {
            return;
        };
        let (chain, which) = self.doc.chain_frames(id);
        let refs: Vec<&FrameData> = chain.iter().collect();
        let ids = self.doc.chain_of(id);
        // The room round the text (outline, shadow, text animators) can change with `data`:
        // the layer moves by the difference so the text itself stays where it is.
        let room = self
            .doc
            .text(id)
            .map_or(0.0, |t| t.padding() as f32 - data.padding() as f32);
        let keep = |t: nvp_core::Transform| nvp_core::Transform::translate(room, room).then(t);
        if ids.len() > 1 && ids.len() == refs.len() {
            // Linked frames share the story: every frame shows another part, so all of them
            // are drawn again in the same step.
            let Ok(pictures) = nvp_text::render_all(lib, &self.doc.rendered_text(id, &data), &refs)
            else {
                return;
            };
            let mut cmds: Vec<Box<dyn nvp_core::Command>> = Vec::new();
            for (fid, r) in ids.into_iter().zip(pictures) {
                let mut img = TiledImage::new(r.width, r.height);
                img.blit_rgba8(0, 0, r.width, r.height, &r.rgba);
                let t = self
                    .doc
                    .layer(fid)
                    .map_or(nvp_core::Transform::IDENTITY, |l| l.transform);
                cmds.push(Box::new(SetText::edit(fid, data.clone(), img, keep(t))));
            }
            self.exec_batch(label, cmds);
            return;
        }
        let Ok(r) = nvp_text::render_chain(lib, &self.doc.rendered_text(id, &data), &refs, which)
        else {
            return;
        };
        let mut img = TiledImage::new(r.width, r.height);
        img.blit_rgba8(0, 0, r.width, r.height, &r.rgba);
        let cmd = SetText::edit(id, data, img, keep(layer.transform));
        self.exec_batch(label, vec![Box::new(cmd)]);
    }

    /// Makes the text of the footnote areas again.
    pub fn update_footnotes(&mut self) {
        let ids = self.footnote_areas();
        self.update_generated(ids, None, None, "footnotes");
    }

    /// The indexes in the document.
    pub fn index_layers(&self) -> Vec<LayerId> {
        self.doc
            .walk()
            .into_iter()
            .filter(|&id| self.doc.text(id).is_some_and(|t| t.index.is_some()))
            .collect()
    }

    /// Where the terms of an index are used.
    fn index_entries(&self, idx: &IndexSettings) -> Vec<IndexEntry> {
        let Some(lib) = self.fonts.get() else {
            return self.doc.index_entries(idx, &|_, _| None);
        };
        self.doc.index_entries(idx, &|id, at| {
            let data = self.doc.text(id)?.resolved(self.doc.styles());
            let (chain, which) = self.doc.chain_frames(id);
            if chain.len() < 2 {
                return None;
            }
            let refs: Vec<&FrameData> = chain.iter().collect();
            Some(nvp_text::text_layout_chain(lib, &data, &refs, which)?.frame_of(at))
        })
    }

    /// The text of an index: `term<TAB>pages` per entry, with a bold letter above each group.
    fn index_data(&self, base: &TextData, idx: &IndexSettings, entries: &[IndexEntry]) -> TextData {
        let mut d = base.clone();
        d.spans.clear();
        d.toc = None;
        d.index = Some(idx.clone());
        d.box_width = Some(idx.number_at);
        d.align = TextAlign::Left;
        d.paras = Vec::new();
        if entries.is_empty() {
            d.text = "(no index terms are used yet)".into();
            d.sanitize();
            return d;
        }
        let tab = ParaFormat {
            tabs: Some(TabStops::new(&[TabStop {
                pos: idx.number_at,
                kind: TabKind::Right,
            }])),
            ..ParaFormat::default()
        };
        let mut text = String::new();
        let mut paras = Vec::new();
        let mut bold: Vec<std::ops::Range<usize>> = Vec::new();
        let mut group: Option<char> = None;
        for e in entries {
            if idx.letter_groups {
                let first = e.term.chars().next().map_or('#', |c| {
                    if c.is_alphabetic() {
                        c.to_uppercase().next().unwrap_or(c)
                    } else {
                        '#'
                    }
                });
                if group != Some(first) {
                    group = Some(first);
                    if !text.is_empty() {
                        text.push('\n');
                    }
                    let at = text.len();
                    text.push(first);
                    bold.push(at..text.len());
                    paras.push(ParaFormat {
                        space_before: Some(if at == 0 { 0.0 } else { 10.0 }),
                        ..ParaFormat::default()
                    });
                }
            }
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&e.term.replace('\t', " "));
            text.push('\t');
            text.push_str(&nvp_core::page_list(&e.pages, &|p| {
                self.doc.page_label_of(p)
            }));
            paras.push(tab);
        }
        d.text = text;
        d.paras = paras;
        for r in bold {
            d.apply_style(
                r,
                &nvp_core::SpanStyle {
                    bold: Some(true),
                    ..Default::default()
                },
            );
        }
        d.sanitize();
        d
    }

    /// Makes an index on the page of the selected layer (or the first page). The terms start
    /// out as the words of the selection, if any text is selected.
    pub fn insert_index(&mut self) {
        let Some(lib) = self.fonts.get() else {
            self.message = Some("The fonts are still loading; try again in a moment".into());
            return;
        };
        let idx = IndexSettings::default();
        let base = TextData {
            size: 28.0,
            ..self.text_defaults.clone()
        };
        let data = self.index_data(&base, &idx, &[]);
        let frame = FrameData::default();
        let Ok(r) = nvp_text::render_in(lib, &data.resolved(self.doc.styles()), Some(&frame))
        else {
            self.message = Some("Cannot draw the index".into());
            return;
        };
        let mut img = TiledImage::new(r.width, r.height);
        img.blit_rgba8(0, 0, r.width, r.height, &r.rgba);
        let pages = self.pages();
        let page = self
            .selected
            .and_then(|id| self.doc.page_of_layer(id))
            .map_or(0, |p| p as usize - 1)
            .min(pages.len() - 1);
        let (x, y) = (pages[page].x as f32 + 60.0, pages[page].y as f32 + 60.0);
        let pad = nvp_text::padding(&data) as f32;
        let before = self.doc.walk();
        self.exec(
            AddTextLayer::new("Index", None, data, img)
                .frame(frame)
                .at(Transform::translate(x - pad, y - pad)),
        );
        self.selected = self.doc.walk().into_iter().find(|i| !before.contains(i));
        if let Some(id) = self.selected {
            self.index_dialog = Some((id, IndexSettings::default()));
        }
    }

    /// Adds `term` to the terms of an index (the selected one, else the first) and updates it.
    pub fn add_index_term(&mut self, term: &str) {
        let term = term.trim().to_string();
        if term.is_empty() {
            return;
        }
        let target = self
            .selected
            .filter(|id| self.doc.text(*id).is_some_and(|t| t.index.is_some()))
            .or_else(|| self.index_layers().first().copied());
        let Some(id) = target else {
            self.message = Some("Make an index first (Text > Insert Index)".into());
            return;
        };
        let Some(mut settings) = self.doc.text(id).and_then(|t| t.index.clone()) else {
            return;
        };
        if settings
            .terms
            .iter()
            .any(|t| t.to_lowercase() == term.to_lowercase())
        {
            self.message = Some(format!("\"{term}\" is already an index term"));
            return;
        }
        settings.terms.push(term);
        settings.sanitize();
        self.update_indexes(Some(id), Some(settings));
    }

    /// Changes the title and author.
    pub fn set_info(&mut self, info: DocInfo) {
        if info != *self.doc.info() {
            self.exec(SetInfo::new(info));
        }
    }
}

/// The windows of this module: Document Info, and the table of contents settings.
pub fn dialogs(ctx: &egui::Context, app: &mut Ui) {
    if let Some(mut draft) = app.info_dialog.take() {
        let (mut ok, mut cancel) = (false, false);
        crate::dialogshell::window(ctx, "Document Info", "Document Info").show(ctx, |ui| {
            if crate::dialogshell::title_row(ui, "Document Info", None, true) {
                cancel = true;
            }
            egui::Grid::new("doc_info").num_columns(2).show(ui, |ui| {
                ui.label("Title");
                ui.text_edit_singleline(&mut draft.title).named("Title");
                ui.end_row();
                ui.label("Author");
                ui.text_edit_singleline(&mut draft.author).named("Author");
                ui.end_row();
            });
            ui.weak("Text can show them with {title} and {author}; the PDF export uses them too.");
            ui.separator();
            ui.label("Variables");
            ui.weak("Text shows a variable with {var:Name}, like {page}.");
            let mut remove: Option<String> = None;
            for (k, v) in draft.vars.iter_mut() {
                ui.horizontal(|ui| {
                    ui.label(k.as_str());
                    ui.add_field(egui::TextEdit::singleline(v).desired_width(220.0))
                        .named(&format!("Variable {k}"));
                    if ui
                        .button("Remove")
                        .named(&format!("Remove variable {k}"))
                        .clicked()
                    {
                        remove = Some(k.clone());
                    }
                });
            }
            if let Some(k) = remove {
                draft.vars.remove(&k);
            }
            let new_id = egui::Id::new("new_variable_name");
            let mut new_name: String = ui.data_mut(|d| d.get_temp(new_id).unwrap_or_default());
            ui.horizontal(|ui| {
                ui.add_field(egui::TextEdit::singleline(&mut new_name).desired_width(140.0))
                    .named("New variable name");
                let name = nvp_core::clean_var_name(&new_name);
                let can = !name.is_empty()
                    && !draft.vars.contains_key(&name)
                    && draft.vars.len() < nvp_core::MAX_VARIABLES;
                if ui
                    .add_enabled(can, egui::Button::new("Add variable"))
                    .named("Add variable")
                    .clicked()
                {
                    draft.vars.insert(name, String::new());
                    new_name.clear();
                }
            });
            ui.data_mut(|d| d.insert_temp(new_id, new_name));
            crate::dialogshell::footer(
                ui,
                |_| {},
                |ui| {
                    ok = ui.add(crate::dialogshell::primary_button("OK")).clicked();
                    cancel |= ui
                        .add(crate::dialogshell::secondary_button("Cancel"))
                        .clicked();
                },
            );
        });
        if ok {
            app.set_info(draft);
        } else if !cancel {
            app.info_dialog = Some(draft);
        }
    }
    if let Some((id, mut toc)) = app.toc_dialog.take() {
        let (mut apply, mut close) = (false, false);
        crate::dialogshell::window(ctx, "Table of Contents", "Table of Contents").show(ctx, |ui| {
            if crate::dialogshell::title_row(ui, "Table of Contents", None, true) {
                close = true;
            }
            ui.label("Paragraph styles that make an entry, and their level:");
            let paras: Vec<(u32, String)> = app
                .doc
                .styles()
                .paras
                .iter()
                .map(|p| (p.id, p.name.clone()))
                .collect();
            if paras.is_empty() {
                ui.weak("There are no paragraph styles yet (Text Styles panel).");
            }
            egui::ScrollArea::vertical()
                .max_height(220.0)
                .show(ui, |ui| {
                    for (sid, name) in &paras {
                        let at = toc.styles.iter().position(|(i, _)| i == sid);
                        ui.horizontal(|ui| {
                            let mut on = at.is_some();
                            if ui.checkbox(&mut on, name).changed() {
                                match (on, at) {
                                    (true, None) if toc.styles.len() < nvp_core::MAX_TOC_STYLES => {
                                        toc.styles.push((*sid, 1));
                                    }
                                    (false, Some(i)) => {
                                        toc.styles.remove(i);
                                    }
                                    _ => {}
                                }
                            }
                            if let Some(i) = toc.styles.iter().position(|(i, _)| i == sid) {
                                let mut level = i32::from(toc.styles[i].1);
                                if ui
                                    .add_field(
                                        egui::DragValue::new(&mut level)
                                            .range(1..=i32::from(nvp_core::MAX_TOC_LEVEL))
                                            .prefix("level "),
                                    )
                                    .changed()
                                {
                                    toc.styles[i].1 = level as u8;
                                }
                            }
                        });
                    }
                });
            ui.checkbox(&mut toc.page_numbers, "Page numbers");
            ui.horizontal(|ui| {
                ui.label("Indent per level");
                ui.add_field(egui::DragValue::new(&mut toc.indent).range(0.0..=400.0))
                    .named("Indent per level");
                ui.label("Width");
                ui.add_field(egui::DragValue::new(&mut toc.number_at).range(50.0..=20_000.0))
                    .named("Width");
            });
            crate::dialogshell::footer(
                ui,
                |_| {},
                |ui| {
                    apply = ui
                        .add(crate::dialogshell::primary_button("Apply and update"))
                        .clicked();
                    close |= ui
                        .add(crate::dialogshell::secondary_button("Close"))
                        .clicked();
                },
            );
        });
        if apply {
            app.update_tocs(Some(id), Some(toc.clone()));
        }
        if !close {
            app.toc_dialog = Some((id, toc));
        }
    }
}

/// The index settings window: the terms (one per line) and the look.
pub fn index_dialog(ctx: &egui::Context, app: &mut Ui) {
    let Some((id, mut idx)) = app.index_dialog.take() else {
        return;
    };
    let (mut apply, mut close) = (false, false);
    crate::dialogshell::window(ctx, "Index", "Index")
        .show(ctx, |ui| {
            if crate::dialogshell::title_row(ui, "Index", None, true) {
                close = true;
            }
            ui.label("Words and phrases to list, one per line:");
            // The text as typed is kept apart from the terms: made from the terms every frame,
            // it would lose the line break that has just been typed.
            let key = egui::Id::new(("index_terms", id.0));
            let mut text: String = ui
                .data_mut(|d| d.get_temp(key))
                .unwrap_or_else(|| idx.terms.join("\n"));
            if ui
                .add_field(
                    egui::TextEdit::multiline(&mut text)
                        .desired_rows(10)
                        .desired_width(300.0),
                ).named("Index terms")
                .changed()
            {
                idx.terms = text.lines().map(str::to_string).collect();
            }
            ui.data_mut(|d| d.insert_temp(key, text));
            ui.weak("Whole words, any case. Select a word in text and use Text > Add Selection to Index to add it.");
            ui.checkbox(&mut idx.letter_groups, "Letter above each group");
            ui.horizontal(|ui| {
                ui.label("Width");
                ui.add_field(egui::DragValue::new(&mut idx.number_at).range(50.0..=20_000.0)).named("Width");
            });
            crate::dialogshell::footer(
                ui,
                |_| {},
                |ui| {
                    apply = ui
                        .add(crate::dialogshell::primary_button("Apply and update"))
                        .clicked();
                    close |= ui
                        .add(crate::dialogshell::secondary_button("Close"))
                        .clicked();
                },
            );
        });
    if apply {
        // Empty lines while typing are kept in the draft but not in the settings.
        let mut clean = idx.clone();
        clean.sanitize();
        app.update_indexes(Some(id), Some(clean));
    }
    if close {
        ctx.data_mut(|d| d.remove::<String>(egui::Id::new(("index_terms", id.0))));
    } else {
        app.index_dialog = Some((id, idx));
    }
}
