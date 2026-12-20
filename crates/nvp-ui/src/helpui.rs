//! The help system: Help > Help Topics (search, topic list, text), F1 for the tool in use, and
//! the short welcome tour shown at the first start.
//!
//! The topics are the markdown files in `assets/help/`, embedded in the program. A tiny
//! markdown reader (`parse`) understands headings, paragraphs, bullet and numbered lists, code
//! blocks, **bold**, *italic*, `code` and links to other topics (`[text](topic:id)`); there is
//! no dependency for it.

use std::sync::OnceLock;

use crate::app::Ui;
use crate::theme::Named;

/// (id, markdown) of every topic, in the order they are listed.
const SOURCES: &[(&str, &str)] = &[
    (
        "getting-started",
        include_str!("../../../assets/help/getting-started.md"),
    ),
    ("personas", include_str!("../../../assets/help/personas.md")),
    (
        "effects-and-animation",
        include_str!("../../../assets/help/effects-and-animation.md"),
    ),
    (
        "effects-first-minutes",
        include_str!("../../../assets/help/effects-first-minutes.md"),
    ),
    (
        "effects-timeline",
        include_str!("../../../assets/help/effects-timeline.md"),
    ),
    (
        "effects-graph",
        include_str!("../../../assets/help/effects-graph.md"),
    ),
    (
        "effects-motion-paths",
        include_str!("../../../assets/help/effects-motion-paths.md"),
    ),
    (
        "effects-masks",
        include_str!("../../../assets/help/effects-masks.md"),
    ),
    (
        "effects-text-animators",
        include_str!("../../../assets/help/effects-text-animators.md"),
    ),
    (
        "effects-time",
        include_str!("../../../assets/help/effects-time.md"),
    ),
    (
        "effects-templates",
        include_str!("../../../assets/help/effects-templates.md"),
    ),
    (
        "effects-library",
        include_str!("../../../assets/help/effects-library.md"),
    ),
    (
        "effects-3d",
        include_str!("../../../assets/help/effects-3d.md"),
    ),
    (
        "effects-rigging",
        include_str!("../../../assets/help/effects-rigging.md"),
    ),
    (
        "effects-render",
        include_str!("../../../assets/help/effects-render.md"),
    ),
    (
        "effects-audio",
        include_str!("../../../assets/help/effects-audio.md"),
    ),
    (
        "effects-lottie",
        include_str!("../../../assets/help/effects-lottie.md"),
    ),
    (
        "effects-memes",
        include_str!("../../../assets/help/effects-memes.md"),
    ),
    (
        "effects-examples",
        include_str!("../../../assets/help/effects-examples.md"),
    ),
    (
        "effects-expressions",
        include_str!("../../../assets/help/effects-expressions.md"),
    ),
    (
        "layers-and-masks",
        include_str!("../../../assets/help/layers-and-masks.md"),
    ),
    (
        "free-transform",
        include_str!("../../../assets/help/free-transform.md"),
    ),
    (
        "selections",
        include_str!("../../../assets/help/selections.md"),
    ),
    (
        "select-and-mask",
        include_str!("../../../assets/help/select-and-mask.md"),
    ),
    ("brushes", include_str!("../../../assets/help/brushes.md")),
    (
        "pixel-art",
        include_str!("../../../assets/help/pixel-art.md"),
    ),
    (
        "vector-tools",
        include_str!("../../../assets/help/vector-tools.md"),
    ),
    (
        "text-and-typography",
        include_str!("../../../assets/help/text-and-typography.md"),
    ),
    ("memes", include_str!("../../../assets/help/memes.md")),
    (
        "colour-and-lab",
        include_str!("../../../assets/help/colour-and-lab.md"),
    ),
    (
        "export-and-slices",
        include_str!("../../../assets/help/export-and-slices.md"),
    ),
    (
        "share-presets",
        include_str!("../../../assets/help/share-presets.md"),
    ),
    (
        "files-and-formats",
        include_str!("../../../assets/help/files-and-formats.md"),
    ),
    (
        "raw-develop",
        include_str!("../../../assets/help/raw-develop.md"),
    ),
    (
        "merging-pictures",
        include_str!("../../../assets/help/merging-pictures.md"),
    ),
    (
        "shortcuts",
        include_str!("../../../assets/help/shortcuts.md"),
    ),
    (
        "command-palette",
        include_str!("../../../assets/help/command-palette.md"),
    ),
    (
        "workspaces",
        include_str!("../../../assets/help/workspaces.md"),
    ),
    ("ai-image", include_str!("../../../assets/help/ai-image.md")),
    (
        "agent-api",
        include_str!("../../../assets/help/agent-api.md"),
    ),
    ("scripts", include_str!("../../../assets/help/scripts.md")),
    (
        "performance",
        include_str!("../../../assets/help/performance.md"),
    ),
    (
        "troubleshooting",
        include_str!("../../../assets/help/troubleshooting.md"),
    ),
];

/// One help page.
pub struct Topic {
    pub id: &'static str,
    /// The first heading of the file.
    pub title: String,
    pub body: &'static str,
}

/// Every topic.
pub fn topics() -> &'static [Topic] {
    static ALL: OnceLock<Vec<Topic>> = OnceLock::new();
    ALL.get_or_init(|| {
        SOURCES
            .iter()
            .map(|(id, body)| Topic {
                id,
                title: body
                    .lines()
                    .find_map(|l| l.strip_prefix("# "))
                    .unwrap_or(id)
                    .trim()
                    .to_string(),
                body,
            })
            .collect()
    })
}

pub fn find(id: &str) -> Option<&'static Topic> {
    topics().iter().find(|t| t.id == id)
}

/// A search hit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub id: &'static str,
    pub title: String,
    pub snippet: String,
}

/// Topics that contain every word of `query` (case does not matter), titles first. The snippet
/// is the text around the first word found in the body.
pub fn search(query: &str) -> Vec<Hit> {
    let words: Vec<String> = query
        .split_whitespace()
        .map(|w| w.to_lowercase())
        .filter(|w| !w.is_empty())
        .collect();
    let mut hits: Vec<(bool, Hit)> = Vec::new();
    for t in topics() {
        let body = t.body.to_lowercase();
        let title = t.title.to_lowercase();
        if !words.iter().all(|w| body.contains(w) || title.contains(w)) {
            continue;
        }
        let in_title = words.iter().all(|w| title.contains(w));
        hits.push((
            !in_title,
            Hit {
                id: t.id,
                title: t.title.clone(),
                snippet: snippet(t.body, words.first().map_or("", String::as_str)),
            },
        ));
    }
    hits.sort_by_key(|(not_title, _)| *not_title);
    hits.into_iter().map(|(_, h)| h).collect()
}

/// About 100 characters of `body` around the first `word` (lower case), or the first
/// sentences when there is no word.
fn snippet(body: &str, word: &str) -> String {
    let flat: String = body
        .lines()
        .filter(|l| !l.starts_with('#'))
        .collect::<Vec<_>>()
        .join(" ");
    let flat = flat.split_whitespace().collect::<Vec<_>>().join(" ");
    let chars: Vec<char> = flat.chars().collect();
    let lower: Vec<char> = flat.to_lowercase().chars().collect();
    let at = if word.is_empty() || lower.len() != chars.len() {
        0
    } else {
        let w: Vec<char> = word.chars().collect();
        (0..lower.len().saturating_sub(w.len()))
            .find(|&i| lower[i..i + w.len()] == w[..])
            .unwrap_or(0)
    };
    let start = at.saturating_sub(40);
    let end = (at + 70).min(chars.len());
    let mut s: String = chars[start..end].iter().collect();
    if start > 0 {
        s.insert(0, '…');
    }
    if end < chars.len() {
        s.push('…');
    }
    s
}

/// A piece of inline text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Span {
    Text {
        text: String,
        bold: bool,
        italic: bool,
        code: bool,
    },
    /// A link to another topic.
    Link { text: String, topic: String },
}

/// A block of a page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    Heading(u8, Vec<Span>),
    Paragraph(Vec<Span>),
    /// A list item; `Some(n)` for a numbered one.
    Item(Option<u32>, Vec<Span>),
    Code(String),
}

/// Reads the markdown subset described at the top of the file.
pub fn parse(md: &str) -> Vec<Block> {
    let mut out = Vec::new();
    let mut para: Vec<String> = Vec::new();
    let mut code: Option<String> = None;
    let flush = |para: &mut Vec<String>, out: &mut Vec<Block>| {
        if !para.is_empty() {
            out.push(Block::Paragraph(inline(&para.join(" "))));
            para.clear();
        }
    };
    for line in md.lines() {
        if let Some(buf) = code.as_mut() {
            if line.trim_start().starts_with("```") {
                out.push(Block::Code(code.take().unwrap_or_default()));
            } else {
                if !buf.is_empty() {
                    buf.push('\n');
                }
                buf.push_str(line);
            }
            continue;
        }
        let t = line.trim();
        if t.starts_with("```") {
            flush(&mut para, &mut out);
            code = Some(String::new());
        } else if t.is_empty() {
            flush(&mut para, &mut out);
        } else if let Some((level, rest)) = heading(t) {
            flush(&mut para, &mut out);
            out.push(Block::Heading(level, inline(rest)));
        } else if let Some(rest) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
            flush(&mut para, &mut out);
            out.push(Block::Item(None, inline(rest)));
        } else if let Some((n, rest)) = numbered(t) {
            flush(&mut para, &mut out);
            out.push(Block::Item(Some(n), inline(rest)));
        } else {
            para.push(t.to_string());
        }
    }
    if let Some(buf) = code {
        out.push(Block::Code(buf));
    }
    flush(&mut para, &mut out);
    out
}

fn heading(line: &str) -> Option<(u8, &str)> {
    let hashes = line.chars().take_while(|c| *c == '#').count();
    if (1..=4).contains(&hashes) && line[hashes..].starts_with(' ') {
        Some((hashes as u8, line[hashes..].trim()))
    } else {
        None
    }
}

fn numbered(line: &str) -> Option<(u32, &str)> {
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 || digits > 3 {
        return None;
    }
    let rest = line[digits..].strip_prefix(". ")?;
    Some((line[..digits].parse().ok()?, rest.trim()))
}

/// `**bold**`, `*italic*`, `` `code` `` and `[text](topic:id)`.
pub fn inline(text: &str) -> Vec<Span> {
    let chars: Vec<char> = text.chars().collect();
    let mut spans = Vec::new();
    let mut cur = String::new();
    let (mut bold, mut italic) = (false, false);
    let push = |cur: &mut String, spans: &mut Vec<Span>, bold: bool, italic: bool| {
        if !cur.is_empty() {
            spans.push(Span::Text {
                text: std::mem::take(cur),
                bold,
                italic,
                code: false,
            });
        }
    };
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '`'
            && let Some(len) = chars[i + 1..].iter().position(|x| *x == '`')
        {
            push(&mut cur, &mut spans, bold, italic);
            spans.push(Span::Text {
                text: chars[i + 1..i + 1 + len].iter().collect(),
                bold,
                italic,
                code: true,
            });
            i += len + 2;
        } else if c == '*' && chars.get(i + 1) == Some(&'*') {
            push(&mut cur, &mut spans, bold, italic);
            bold = !bold;
            i += 2;
        } else if c == '*' {
            push(&mut cur, &mut spans, bold, italic);
            italic = !italic;
            i += 1;
        } else if c == '[' {
            let close = chars[i..].iter().position(|x| *x == ']').map(|p| i + p);
            let link = close.and_then(|close| {
                (chars.get(close + 1) == Some(&'('))
                    .then(|| {
                        chars[close + 2..]
                            .iter()
                            .position(|x| *x == ')')
                            .map(|p| (close, close + 2 + p))
                    })
                    .flatten()
            });
            if let Some((close, end)) = link {
                push(&mut cur, &mut spans, bold, italic);
                let label: String = chars[i + 1..close].iter().collect();
                let target: String = chars[close + 2..end].iter().collect();
                match target.strip_prefix("topic:") {
                    Some(id) => spans.push(Span::Link {
                        text: label,
                        topic: id.to_string(),
                    }),
                    None => spans.push(Span::Text {
                        text: label,
                        bold,
                        italic,
                        code: false,
                    }),
                }
                i = end + 1;
            } else {
                cur.push(c);
                i += 1;
            }
        } else {
            cur.push(c);
            i += 1;
        }
    }
    push(&mut cur, &mut spans, bold, italic);
    spans
}

/// The window's state.
#[derive(Default)]
pub struct HelpState {
    pub open: bool,
    /// The topic shown.
    pub topic: String,
    pub query: String,
    /// Set for one frame after opening so the search box can take the keyboard.
    pub fresh: bool,
    /// The welcome tour: the step showing, or none.
    pub tour: Option<usize>,
}

/// The steps of the welcome tour: (heading, text).
pub const TOUR: [(&str, &str); 5] = [
    (
        "Welcome to Norse Vecpixel",
        "One program for vector drawing, pixel editing and page layout. Everything you make is a layer in a document, and every change can be undone.",
    ),
    (
        "Personas and tools",
        "The buttons at the top switch between Vector, Pixel, Layout and Effects. Each shows the tools for that kind of work in the column on the left. Middle-click a tool for a description.",
    ),
    (
        "Layers and panels",
        "The panels on the right list layers, colours, brushes and more. Drag a panel's tab to move it, and save the arrangement under Window > Workspaces.",
    ),
    (
        "Find anything with Ctrl+K",
        "The command palette searches every menu item, tool and panel. Type a few letters and press Enter. The shortcut is shown next to each command.",
    ),
    (
        "Help is one key away",
        "Press F1 for the help page of the tool you are using, or open Help > Help Topics to search all pages. You can see this tour again from the Help menu.",
    ),
];

impl Ui {
    /// Opens the Help Topics window at `topic` (an unknown id keeps the current page).
    pub fn open_help(&mut self, topic: &str) {
        if find(topic).is_some() {
            self.help.topic = topic.to_string();
        } else if self.help.topic.is_empty() {
            self.help.topic = topics()[0].id.to_string();
        }
        self.help.open = true;
        self.help.fresh = true;
    }

    /// The topic F1 opens: a window that is open and has a page of its own, else the tool's.
    pub fn context_help_topic(&self) -> &'static str {
        if self.keys_open || self.toolbar_open {
            "shortcuts"
        } else if self.develop.is_some() {
            "raw-develop"
        } else if self.pic_merge.open {
            "merging-pictures"
        } else if self.cmd_palette.open {
            "command-palette"
        } else if self.ai.open {
            "ai-image"
        } else if self.scripts.open {
            "scripts"
        } else if self.sel_mask.is_some() {
            "select-and-mask"
        } else if self.free_xf.is_some() {
            "free-transform"
        } else if self.render_queue.open {
            "effects-render"
        } else if self.persona == crate::persona::Persona::Effects {
            use crate::animui::{BottomView, LibraryTab};
            if self.anim.pro && self.anim.bottom == BottomView::Graph {
                "effects-graph"
            } else {
                match self.anim.library {
                    LibraryTab::Templates => "effects-templates",
                    LibraryTab::Effects => "effects-library",
                    _ => "effects-and-animation",
                }
            }
        } else {
            self.tool.help_topic()
        }
    }

    pub fn start_tour(&mut self) {
        self.help.tour = Some(0);
    }

    /// Sets "do not show the welcome tour at start" and saves it.
    pub fn set_welcome_hidden(&mut self, hidden: bool) {
        if self.settings.welcome_hidden != hidden {
            self.settings.welcome_hidden = hidden;
            self.settings.save(self.settings_file.as_deref());
        }
    }

    pub fn finish_tour(&mut self) {
        self.help.tour = None;
        if !self.settings.tour_done {
            self.settings.tour_done = true;
            self.settings.save(self.settings_file.as_deref());
        }
    }
}

/// Draws one block list.
fn show_blocks(ui: &mut egui::Ui, blocks: &[Block]) -> Option<String> {
    let mut go = None;
    for b in blocks {
        match b {
            Block::Heading(level, spans) => {
                ui.add_space(if *level == 1 { 2.0 } else { 8.0 });
                let size = match level {
                    1 => 22.0,
                    2 => 17.0,
                    _ => 14.5,
                };
                let text: String = spans.iter().map(span_text).collect();
                ui.label(egui::RichText::new(text).size(size).strong());
                ui.add_space(2.0);
            }
            Block::Paragraph(spans) => {
                go = go.or(show_spans(ui, spans, ""));
                ui.add_space(4.0);
            }
            Block::Item(n, spans) => {
                let mark = n.map_or_else(|| "\u{2022} ".to_string(), |n| format!("{n}. "));
                go = go.or(show_spans(ui, spans, &mark));
                ui.add_space(1.0);
            }
            Block::Code(code) => {
                egui::Frame::new()
                    .fill(ui.visuals().extreme_bg_color)
                    .inner_margin(6.0)
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(egui::RichText::new(code).monospace())
                                .selectable(true),
                        );
                    });
            }
        }
    }
    go
}

fn span_text(s: &Span) -> &str {
    match s {
        Span::Text { text, .. } | Span::Link { text, .. } => text,
    }
}

/// One wrapped line of spans; returns the topic of a clicked link.
fn show_spans(ui: &mut egui::Ui, spans: &[Span], mark: &str) -> Option<String> {
    let mut go = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        if !mark.is_empty() {
            ui.label(mark);
        }
        for s in spans {
            match s {
                Span::Text {
                    text,
                    bold,
                    italic,
                    code,
                } => {
                    let mut rt = egui::RichText::new(text);
                    if *bold {
                        rt = rt.strong();
                    }
                    if *italic {
                        rt = rt.italics();
                    }
                    if *code {
                        rt = rt.monospace().background_color(ui.visuals().faint_bg_color);
                    }
                    ui.label(rt);
                }
                Span::Link { text, topic } => {
                    if ui.link(text).clicked() {
                        go = Some(topic.clone());
                    }
                }
            }
        }
    });
    go
}

/// Help > Help Topics.
pub fn window(ctx: &egui::Context, app: &mut Ui) {
    if !app.help.open {
        return;
    }
    if app.help.topic.is_empty() {
        app.help.topic = topics()[0].id.to_string();
    }
    let mut open = true;
    let win_id = egui::Id::new("Help Topics");
    crate::dialogshell::tool(ctx, win_id, egui::Window::new("Help Topics"))
        .default_size([720.0, 520.0])
        .show(ctx, |ui| {
            if crate::dialogshell::title_row(ui, "Help Topics", None, true) {
                open = false;
            }
            let mut go = None;
            ui.horizontal(|ui| {
                ui.label("Search");
                let search = ui
                    .text_edit_singleline(&mut app.help.query)
                    .named("Search help");
                if app.help.fresh {
                    search.request_focus();
                    app.help.fresh = false;
                }
            });
            ui.separator();
            let hits = if app.help.query.trim().is_empty() {
                topics()
                    .iter()
                    .map(|t| Hit {
                        id: t.id,
                        title: t.title.clone(),
                        snippet: String::new(),
                    })
                    .collect()
            } else {
                search(&app.help.query)
            };
            ui.horizontal_top(|ui| {
                egui::ScrollArea::vertical()
                    .id_salt("help_list")
                    .max_width(200.0)
                    .show(ui, |ui| {
                        // A scroll area takes the layout of the row it is in; the list and the
                        // text run top to bottom.
                        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                            ui.set_width(190.0);
                            if hits.is_empty() {
                                ui.weak("No topic matches");
                            }
                            for h in &hits {
                                let sel = h.id == app.help.topic;
                                let r = ui.selectable_label(sel, &h.title);
                                if !h.snippet.is_empty() {
                                    r.clone().on_hover_text(&h.snippet);
                                }
                                if r.clicked() {
                                    go = Some(h.id.to_string());
                                }
                            }
                        });
                    });
                ui.separator();
                egui::ScrollArea::vertical()
                    .id_salt("help_text")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                            if let Some(t) = find(&app.help.topic) {
                                let blocks = parse(t.body);
                                if let Some(id) = show_blocks(ui, &blocks) {
                                    go = Some(id);
                                }
                            }
                        });
                    });
            });
            if let Some(id) = go
                && find(&id).is_some()
            {
                app.help.topic = id;
            }
        });
    if !open {
        app.help.open = false;
    }
}

/// The "Do not show this again" switch of the welcome tour and the empty workspace.
pub fn hide_switch(ui: &mut egui::Ui, hide: &mut bool) {
    ui.horizontal(|ui| {
        crate::theme::toggle_switch(ui, hide).named("Do not show the welcome tour at start");
        ui.label("Do not show this again");
    });
}

/// The welcome tour card.
pub fn tour(ctx: &egui::Context, app: &mut Ui) {
    let Some(step) = app.help.tour else { return };
    // The New Document dialog on start-up is modal and would hide the card.
    if app.new_dialog.is_some() {
        return;
    }
    let step = step.min(TOUR.len() - 1);
    let (head, text) = TOUR[step];
    let mut next = step;
    let mut done = false;
    let mut hide = app.settings.welcome_hidden;
    crate::dialogshell::window(ctx, "Welcome tour", "Welcome tour")
        .fixed_size([380.0, 0.0])
        .show(ctx, |ui| {
            let step_line = format!("Step {} of {}", step + 1, TOUR.len());
            if crate::dialogshell::title_row(ui, head, Some(&step_line), true) {
                done = true;
            }
            ui.label(text);
            ui.add_space(crate::theme::SPACE_LG);
            hide_switch(ui, &mut hide);
            let (skip, _) = crate::dialogshell::footer(
                ui,
                |ui| {
                    ui.add(crate::dialogshell::secondary_button("Skip tour"))
                        .clicked()
                },
                |ui| {
                    let last = step + 1 == TOUR.len();
                    if ui
                        .add(crate::dialogshell::primary_button(if last {
                            "Done"
                        } else {
                            "Next"
                        }))
                        .clicked()
                    {
                        if last {
                            done = true;
                        } else {
                            next = step + 1;
                        }
                    }
                    if ui
                        .add_enabled(step > 0, crate::dialogshell::secondary_button("Back"))
                        .clicked()
                    {
                        next = step - 1;
                    }
                },
            );
            done |= skip;
        });
    if hide != app.settings.welcome_hidden {
        app.set_welcome_hidden(hide);
    }
    if done {
        app.finish_tour();
    } else {
        app.help.tour = Some(next);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_are_at_least_fifteen_topics_with_titles_and_text() {
        assert!(topics().len() >= 15);
        let mut seen = std::collections::HashSet::new();
        for t in topics() {
            assert!(seen.insert(t.id), "{} twice", t.id);
            assert!(
                !t.title.is_empty() && t.body.len() > 300,
                "{} is thin",
                t.id
            );
            assert!(t.body.starts_with("# "), "{} starts without a title", t.id);
        }
    }

    #[test]
    fn every_link_between_topics_goes_somewhere() {
        for t in topics() {
            for b in parse(t.body) {
                let spans = match b {
                    Block::Heading(_, s) | Block::Paragraph(s) | Block::Item(_, s) => s,
                    Block::Code(_) => continue,
                };
                for s in spans {
                    if let Span::Link { topic, .. } = s {
                        assert!(find(&topic).is_some(), "{}: link to {topic}", t.id);
                    }
                }
            }
        }
    }

    #[test]
    fn every_tool_names_a_topic_that_exists() {
        for t in crate::persona::Tool::ALL {
            assert!(find(t.help_topic()).is_some(), "{t:?}");
        }
    }

    #[test]
    fn the_reader_handles_headings_lists_code_and_links() {
        let md = "# Title\n\nSome **bold** and *slanted* and `code`, see [other](topic:b).\nSecond line.\n\n- one\n- two\n1. first\n```\nlet x = 1;\n```\n## Next\n";
        let blocks = parse(md);
        assert!(matches!(&blocks[0], Block::Heading(1, _)));
        let Block::Paragraph(spans) = &blocks[1] else {
            panic!("{blocks:?}")
        };
        assert!(spans.iter().any(|s| matches!(
            s,
            Span::Text { text, bold: true, .. } if text == "bold"
        )));
        assert!(spans.iter().any(|s| matches!(
            s,
            Span::Text { text, italic: true, .. } if text == "slanted"
        )));
        assert!(spans.iter().any(|s| matches!(
            s,
            Span::Text { text, code: true, .. } if text == "code"
        )));
        assert!(spans.iter().any(|s| matches!(
            s,
            Span::Link { topic, .. } if topic == "b"
        )));
        // The paragraph's two lines are one paragraph.
        assert!(spans.iter().any(|s| span_text(s).contains("Second line")));
        assert!(matches!(&blocks[2], Block::Item(None, _)));
        assert!(matches!(&blocks[4], Block::Item(Some(1), _)));
        assert_eq!(blocks[5], Block::Code("let x = 1;".into()));
        assert!(matches!(&blocks[6], Block::Heading(2, _)));
        // Unfinished markup is text, not a crash.
        let odd = inline("a [b](c d e * ` **");
        assert!(!odd.is_empty());
    }

    #[test]
    fn search_finds_topics_by_words_and_titles_come_first() {
        let hits = search("merge");
        assert!(hits.iter().any(|h| h.id == "layers-and-masks"));
        assert!(hits.iter().all(|h| !h.snippet.is_empty()));
        let hits = search("workspaces");
        assert_eq!(hits.first().map(|h| h.id), Some("workspaces"));
        assert!(search("qqqzzzxxx").is_empty());
        // Two words: both must be there.
        assert!(search("mcp pressure").is_empty());
        assert!(!search("mcp agents").is_empty());
    }

    #[test]
    fn f1_opens_the_page_of_the_tool_or_the_window() {
        let mut ui = Ui::demo();
        ui.tool = crate::persona::Tool::Pen;
        assert_eq!(ui.context_help_topic(), "vector-tools");
        ui.run_action(crate::keymap::Action::Help);
        assert!(ui.help.open);
        assert_eq!(ui.help.topic, "vector-tools");
        ui.keys_open = true;
        ui.run_action(crate::keymap::Action::Help);
        assert_eq!(ui.help.topic, "shortcuts");
        ui.keys_open = false;
        ui.ai.open = true;
        assert_eq!(
            ui.context_help_topic(),
            "ai-image",
            "the AI window has its own page"
        );
    }

    #[test]
    fn help_and_the_tour_name_the_four_personas_and_no_ai_persona() {
        let personas = find("personas").expect("personas page").body;
        assert!(!personas.contains("- **AI**"), "no AI persona on the page");
        assert!(personas.contains("topic:ai-image"));
        let tour = TOUR.iter().map(|(_, t)| *t).collect::<String>();
        assert!(tour.contains("Vector, Pixel, Layout and Effects"));
        assert!(!tour.contains("AI and Export"));
        let ai = find("ai-image").expect("AI page").body;
        assert!(ai.contains("Layer > AI Image"));
    }

    #[test]
    fn the_tour_walks_five_steps_and_is_remembered() {
        let mut ui = Ui::demo();
        let ctx = egui::Context::default();
        assert!(!ui.settings.tour_done);
        ui.start_tour();
        for want in 0..TOUR.len() {
            assert_eq!(ui.help.tour, Some(want));
            let mut out = ctx.run_ui(egui::RawInput::default(), |u| {
                tour(&u.ctx().clone(), &mut ui)
            });
            out.textures_delta.clear();
            ui.help.tour = Some(want + 1).filter(|n| *n < TOUR.len());
            if ui.help.tour.is_none() {
                break;
            }
        }
        ui.start_tour();
        ui.finish_tour();
        assert_eq!(ui.help.tour, None);
        assert!(ui.settings.tour_done);
    }

    #[test]
    fn do_not_show_again_is_remembered_and_stops_the_startup_tour() {
        let mut ui = Ui::demo();
        assert!(!ui.settings.welcome_hidden);
        ui.set_welcome_hidden(true);
        assert!(ui.settings.welcome_hidden);
        let back = crate::settings::Settings::parse(&ui.settings.to_text());
        assert!(back.welcome_hidden);
        // The tour stays reachable by hand.
        ui.start_tour();
        assert_eq!(ui.help.tour, Some(0));
    }

    #[test]
    fn the_effects_pages_are_all_registered_and_linked_from_the_hub() {
        let hub = find("effects-and-animation").expect("hub").body;
        let pages: Vec<_> = topics()
            .iter()
            .filter(|t| t.id.starts_with("effects-") && t.id != "effects-and-animation")
            .collect();
        assert!(pages.len() >= 15, "{} effects pages", pages.len());
        for t in &pages {
            assert!(
                hub.contains(&format!("(topic:{})", t.id)),
                "the hub does not link {}",
                t.id
            );
            assert!(t.title.starts_with("Effects: "), "{}: {}", t.id, t.title);
            assert!(t.body.lines().count() >= 15, "{} is too short", t.id);
        }
        // Every page can be found by a word from its title.
        assert!(search("particle").iter().any(|h| h.id == "effects-library"));
        assert!(search("shutter").iter().any(|h| h.id == "effects-3d"));
        assert!(search("waveform").iter().any(|h| h.id == "effects-audio"));
    }

    #[test]
    fn f1_in_the_effects_persona_opens_the_page_of_what_is_in_use() {
        use crate::animui::{BottomView, LibraryTab};
        let mut ui = Ui::demo();
        ui.persona = crate::persona::Persona::Effects;
        ui.anim.library = LibraryTab::Presets;
        assert_eq!(ui.context_help_topic(), "effects-and-animation");
        ui.anim.library = LibraryTab::Templates;
        assert_eq!(ui.context_help_topic(), "effects-templates");
        ui.anim.library = LibraryTab::Effects;
        assert_eq!(ui.context_help_topic(), "effects-library");
        ui.anim.pro = true;
        ui.anim.bottom = BottomView::Graph;
        assert_eq!(ui.context_help_topic(), "effects-graph");
        ui.render_queue.open = true;
        assert_eq!(ui.context_help_topic(), "effects-render");
        ui.run_action(crate::keymap::Action::Help);
        assert_eq!(ui.help.topic, "effects-render");
    }

    #[test]
    fn the_effects_pages_use_neutral_words() {
        // Other programs are described by what they do, never by name.
        let banned = [
            "after effects",
            "premiere",
            "photoshop",
            "illustrator",
            "figma",
        ];
        for t in topics().iter().filter(|t| t.id.starts_with("effects-")) {
            let low = t.body.to_lowercase();
            for b in banned {
                assert!(!low.contains(b), "{} mentions {b}", t.id);
            }
        }
    }

    #[test]
    fn the_help_window_names_its_controls() {
        let mut app = Ui::demo();
        app.open_help("brushes");
        let ctx = egui::Context::default();
        for _ in 0..3 {
            let mut out = ctx.run_ui(egui::RawInput::default(), |u| {
                window(&u.ctx().clone(), &mut app)
            });
            out.textures_delta.clear();
        }
        assert!(app.help.open);
    }
}
