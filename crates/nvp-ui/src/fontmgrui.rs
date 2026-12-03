//! Font manager: the installed fonts, which of them the document uses, and the fonts it asks
//! for that are not installed (with a way to swap them for another font).

use crate::theme::FieldExt as _;
use std::collections::BTreeMap;

use nvp_core::{Command, SetStyles, SetText, TextData, TiledImage};

use crate::app::Ui;
use crate::textui::{PREVIEWS_PER_FRAME, font_row};
use crate::theme::Named;

/// What the list shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FontFilter {
    #[default]
    All,
    Used,
    Missing,
}

fn with_family(data: &mut TextData, from: &str, to: &str) -> bool {
    let mut changed = false;
    if data.family == from {
        data.family = to.to_string();
        changed = true;
    }
    for s in &mut data.spans {
        if s.style.family.as_deref() == Some(from) {
            s.style.family = Some(to.to_string());
            changed = true;
        }
    }
    changed
}

impl Ui {
    /// The font families the document asks for and how many text frames use each (through the
    /// layer, a span or a style).
    pub fn fonts_used(&self) -> BTreeMap<String, usize> {
        let mut out: BTreeMap<String, usize> = BTreeMap::new();
        let sheet = self.doc.styles();
        for id in self.doc.walk() {
            let Some(t) = self.doc.text(id) else { continue };
            let mut names: Vec<String> = vec![t.family.clone()];
            names.extend(t.spans.iter().filter_map(|s| s.style.family.clone()));
            for p in &t.paras {
                if let Some(f) = p
                    .style
                    .and_then(|s| sheet.para_style(s))
                    .and_then(|s| s.look.family.clone())
                {
                    names.push(f);
                }
            }
            for s in t.spans.iter().filter_map(|s| s.style.style) {
                if let Some(f) = sheet.char_style(s).and_then(|c| c.look.family.clone()) {
                    names.push(f);
                }
            }
            names.sort();
            names.dedup();
            for n in names {
                *out.entry(n).or_insert(0) += 1;
            }
        }
        // Styles nobody uses yet still name a font.
        for p in &sheet.paras {
            if let Some(f) = &p.look.family {
                out.entry(f.clone()).or_insert(0);
            }
        }
        for c in &sheet.chars {
            if let Some(f) = &c.look.family {
                out.entry(f.clone()).or_insert(0);
            }
        }
        out
    }

    /// The families the document uses that are not installed. (Generic names like
    /// "sans-serif" are always there.)
    pub fn fonts_missing(&self) -> Vec<String> {
        let Some(lib) = self.fonts.get() else {
            return Vec::new();
        };
        self.fonts_used()
            .into_keys()
            .filter(|f| !lib.has_family(f) && !is_generic(f))
            .collect()
    }

    /// Uses `to` wherever the document asks for `from` (layers, spans and styles), as one undo
    /// step with every picture drawn again.
    pub fn replace_font(&mut self, from: &str, to: &str) {
        if from == to {
            return;
        }
        if self.text_session.is_some() {
            self.finish_text(true);
        }
        let Some(lib) = self.fonts.get() else {
            self.message = Some("The fonts are still loading; try again in a moment".into());
            return;
        };
        // The style sheet with the new family.
        let mut sheet = self.doc.styles().clone();
        let mut sheet_changed = false;
        for p in &mut sheet.paras {
            if p.look.family.as_deref() == Some(from) {
                p.look.family = Some(to.to_string());
                sheet_changed = true;
            }
        }
        for c in &mut sheet.chars {
            if c.look.family.as_deref() == Some(from) {
                c.look.family = Some(to.to_string());
                sheet_changed = true;
            }
        }
        let mut commands: Vec<Box<dyn Command>> = Vec::new();
        if sheet_changed {
            commands.push(Box::new(SetStyles::new(sheet.clone())));
        }
        let mut done: Vec<nvp_core::LayerId> = Vec::new();
        for id in self.doc.walk() {
            let chain = self.doc.chain_of(id);
            if chain.first() != Some(&id) || done.contains(&id) {
                continue;
            }
            let Some(old) = self.doc.text(id) else {
                continue;
            };
            // A text follows the style sheet change even if its own data does not change.
            let follows = sheet_changed && old.uses_styles();
            let mut data = old.clone();
            if !with_family(&mut data, from, to) && !follows {
                continue;
            }
            done.push(id);
            let (frames, _) = self.doc.chain_frames(id);
            let refs: Vec<&nvp_core::FrameData> = frames.iter().collect();
            let shown = self.doc.rendered_text_with(id, &data, &sheet);
            let Ok(pictures) = nvp_text::render_all(lib, &shown, &refs) else {
                continue;
            };
            for (frame_layer, r) in chain.iter().zip(pictures) {
                let mut img = TiledImage::new(r.width, r.height);
                img.blit_rgba8(0, 0, r.width, r.height, &r.rgba);
                let t = self
                    .doc
                    .layer(*frame_layer)
                    .map_or(nvp_core::Transform::IDENTITY, |l| l.transform);
                commands.push(Box::new(SetText::edit(*frame_layer, data.clone(), img, t)));
            }
        }
        if commands.is_empty() {
            self.message = Some(format!("Nothing uses \"{from}\""));
        } else {
            self.exec_batch("Replace font", commands);
        }
    }
}

fn is_generic(name: &str) -> bool {
    matches!(
        name.to_lowercase().as_str(),
        "sans-serif" | "serif" | "monospace" | "cursive" | "fantasy" | "system-ui"
    )
}

pub fn window(ctx: &egui::Context, app: &mut Ui) {
    if !app.fontmgr_open {
        return;
    }
    let mut open = true;
    let mut replace: Option<(String, String)> = None;
    let fonts = app.fonts.clone();
    let win_id = egui::Id::new("Font Manager");
    crate::dialogshell::tool(ctx, win_id, egui::Window::new("Font Manager"))
        .default_size([460.0, 520.0])
        .show(ctx, |ui| {
            if crate::dialogshell::title_row(ui, "Font Manager", None, true) {
                open = false;
            }
            let Some(lib) = fonts.get() else {
                ui.label("The fonts are still loading…");
                return;
            };
            let used = app.fonts_used();
            let missing = app.fonts_missing();
            ui.horizontal(|ui| {
                ui.selectable_value(&mut app.fontmgr_filter, FontFilter::All, "All");
                ui.selectable_value(&mut app.fontmgr_filter, FontFilter::Used, "Used here");
                ui.selectable_value(
                    &mut app.fontmgr_filter,
                    FontFilter::Missing,
                    format!("Missing ({})", missing.len()),
                );
                ui.add_field(
                    egui::TextEdit::singleline(&mut app.fontmgr_search)
                        .desired_width(150.0)
                        .hint_text("Search"),
                )
                .named("Search");
            });
            ui.weak(format!(
                "{} fonts installed. More folders: Edit > Preferences > Folders.",
                lib.families().len()
            ));
            ui.separator();
            if app.fontmgr_filter == FontFilter::Missing {
                if missing.is_empty() {
                    ui.label("Every font the document asks for is installed.");
                }
                for m in &missing {
                    ui.horizontal(|ui| {
                        ui.colored_label(egui::Color32::from_rgb(0xD0, 0x50, 0x40), m);
                        ui.weak(format!("({} text)", used.get(m).copied().unwrap_or(0)));
                        let target = app.fontmgr_selected.clone();
                        if ui
                            .add_enabled(
                                target.as_ref().is_some_and(|t| lib.has_family(t)),
                                egui::Button::new("Replace with the selected font"),
                            )
                            .clicked()
                            && let Some(t) = target
                        {
                            replace = Some((m.clone(), t));
                        }
                    });
                }
                ui.separator();
                ui.weak("Select a font in the list below to replace with.");
            }
            let needle = app.fontmgr_search.trim().to_lowercase();
            let names: Vec<&String> = lib
                .families()
                .iter()
                .filter(|f| needle.is_empty() || f.to_lowercase().contains(&needle))
                .filter(|f| app.fontmgr_filter != FontFilter::Used || used.contains_key(*f))
                .collect();
            let mut budget = PREVIEWS_PER_FRAME;
            egui::ScrollArea::vertical()
                .max_height(340.0)
                .auto_shrink([false, false])
                .show_rows(ui, 26.0, names.len(), |ui, rows| {
                    for name in &names[rows] {
                        let selected = app.fontmgr_selected.as_deref() == Some(name.as_str());
                        if font_row(ui, lib, &mut app.font_previews, name, selected, &mut budget) {
                            app.fontmgr_selected = Some((*name).clone());
                        }
                    }
                });
            ui.separator();
            if let Some(sel) = app.fontmgr_selected.clone() {
                ui.label(sel.clone());
                let n = used.get(&sel).copied().unwrap_or(0);
                ui.weak(if n == 0 {
                    "Not used in this document".to_string()
                } else {
                    format!("Used by {n} text{}", if n == 1 { "" } else { "s" })
                });
            }
        });
    if let Some((from, to)) = replace {
        app.replace_font(&from, &to);
    }
    app.fontmgr_open = open;
}
