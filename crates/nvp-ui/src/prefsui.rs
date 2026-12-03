//! The Preferences window (Ctrl+,): what is kept in `settings.txt`, in pages. Most settings act
//! at once; a few (graphics adapter, folders to search, preview threads) are read at startup.

use crate::theme::FieldExt as _;
use std::path::PathBuf;

use crate::app::Ui;
use crate::settings::{
    AUTOSAVE_MINUTES, MAX_EXTRA_DIRS, PowerPref, RECENT_RANGE, SCALES, THUMB_THREADS_RANGE,
    TOOLTIP_DELAY_RANGE, UNDO_STEPS_RANGE,
};
use crate::theme::Named;

/// The size of the Preferences content (every page gets it, so the window does not jump): its
/// width, and the height of the page under the title and the page tabs (a longer page scrolls).
const PREFS_WIDTH: f32 = 560.0;
#[cfg(test)]
const PREFS_PAGE_HEIGHT: f32 = 400.0;

/// The page area's height: the window's room less the title, the page tabs and the frame, kept
/// between a floor that still shows a few rows and a ceiling past which the page would be a
/// tall empty sheet. The same for every page (the window does not jump), but not a fixed number
/// in a tall window.
fn page_height(ctx: &egui::Context) -> f32 {
    (ctx.content_rect().height() - 190.0).clamp(240.0, 560.0)
}

const PAGES: [&str; 6] = [
    "General",
    "Interface",
    "Performance",
    "Recovery",
    "Folders",
    "Agents",
];

/// A path field with a Browse-less text box: the folder or nothing.
/// The width of the label in front of a folder field.
const DIR_LABEL: f32 = 80.0;

fn dir_field(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut Option<PathBuf>,
    browse: &mut bool,
) -> bool {
    let mut text = value
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    let mut changed = false;
    ui.horizontal(|ui| {
        // A label cell of one width, so the fields of the rows start at the same place and
        // are equally wide.
        ui.allocate_ui_with_layout(
            egui::vec2(DIR_LABEL, ui.spacing().interact_size.y),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_min_width(DIR_LABEL);
                ui.label(label);
            },
        );
        let r = ui
            .add_field(
                egui::TextEdit::singleline(&mut text)
                    .desired_width(280.0)
                    .hint_text("/absolute/folder"),
            )
            .named(label);
        if r.lost_focus() {
            let p = PathBuf::from(text.trim());
            let new = (!text.trim().is_empty() && p.is_absolute()).then_some(p);
            if new != *value {
                *value = new;
                changed = true;
            }
        }
        if ui.button("Browse…").clicked() {
            *browse = true;
        }
        if value.as_ref().is_some_and(|p| !p.is_dir()) {
            ui.colored_label(crate::theme::tokens().danger, "not a folder");
        }
    });
    changed
}

/// A list of folders: each with a remove button, and a field to add one.
fn dir_list(ui: &mut egui::Ui, id: &str, list: &mut Vec<PathBuf>, browse: &mut bool) -> bool {
    let mut changed = false;
    let mut remove = None;
    for (i, d) in list.iter().enumerate() {
        ui.horizontal(|ui| {
            ui.label(d.display().to_string());
            if !d.is_dir() {
                ui.colored_label(crate::theme::tokens().danger, "not a folder");
            }
            if ui.small_button("Remove").clicked() {
                remove = Some(i);
            }
        });
    }
    if let Some(i) = remove {
        list.remove(i);
        changed = true;
    }
    if list.len() < MAX_EXTRA_DIRS {
        let key = egui::Id::new(("pref_dir_add", id));
        let mut text: String = ui.data_mut(|d| d.get_temp(key).unwrap_or_default());
        ui.horizontal(|ui| {
            let r = ui
                .add_field(
                    egui::TextEdit::singleline(&mut text)
                        .desired_width(280.0)
                        .hint_text("/absolute/folder to add"),
                )
                .named("Folder to add");
            if ui.button("Browse…").clicked() {
                *browse = true;
            }
            let add = ui.button("Add").clicked()
                || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
            if add {
                let p = PathBuf::from(text.trim());
                if p.is_absolute() && !list.contains(&p) {
                    list.push(p);
                    text.clear();
                    changed = true;
                }
            }
        });
        ui.data_mut(|d| d.insert_temp(key, text));
    }
    changed
}

fn agents_page(ui: &mut egui::Ui, app: &mut Ui, s: &mut crate::settings::Settings) {
    use crate::api::Group;
    let mut on = s.agents_enabled;
    ui.horizontal(|ui| {
        if crate::theme::toggle_switch(ui, &mut on)
            .named("Let agents control this program")
            .changed()
        {
            s.agents_enabled = on;
        }
        ui.label("Let agents control this program");
    });
    ui.weak(
        "An agent (an AI program that speaks MCP) can then look at your documents and \
         change them, and you see it happen. Every change is an undo step marked \"Agent:\". \
         It works only on this computer, for you only, and only while this switch is on.",
    );
    if let Some(e) = &app.api.error {
        ui.colored_label(crate::theme::tokens().danger, e);
    }
    if app.api.running() {
        ui.add_space(4.0);
        ui.label(format!(
            "Listening. Agents connected: {}",
            app.api.connected()
        ));
        if ui.button("Stop all agents").clicked() {
            app.api_stop_agents();
        }
        ui.add_space(6.0);
        crate::theme::section_head(ui, "Connect an agent");
        ui.weak("Put this in the agent's list of MCP servers:");
        let exe = std::env::var("APPIMAGE")
            .ok()
            .or_else(|| {
                std::env::current_exe()
                    .ok()
                    .map(|p| p.display().to_string())
            })
            .unwrap_or_else(|| "norsevecpixel".into());
        let snippet = format!(
            "{{\"mcpServers\": {{\"norsevecpixel\": {{\"command\": \"{exe}\", \"args\": [\"--mcp-stdio\"]}}}}}}"
        );
        let shown = ui.add_field(
            egui::TextEdit::multiline(&mut snippet.as_str())
                .desired_rows(3)
                .desired_width(420.0),
        );
        crate::editmenu::read_only(&shown);
        if ui.button("Copy").clicked() {
            ui.ctx().copy_text(snippet);
        }
    }
    ui.add_space(6.0);
    egui::CollapsingHeader::new("Advanced")
        .default_open(false)
        .show(ui, |ui| {
            ui.label("What agents may do:");
            for g in Group::ALL {
                let mut v = s.agents_groups & g.bit() != 0 || g == Group::Read;
                let r = ui.add_enabled(g != Group::Read, egui::Checkbox::new(&mut v, g.label()));
                if r.changed() {
                    if v {
                        s.agents_groups |= g.bit();
                    } else {
                        s.agents_groups &= !g.bit();
                    }
                }
            }
            ui.add_space(6.0);
            ui.label("Folders agents may open from and save to (empty = your Pictures folder):");
            let mut b = false;
            dir_list(ui, "agents", &mut s.agents_dirs, &mut b);
            ui.weak(format!(
                "Now: {}",
                crate::api::allowed_dirs(s)
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        });
    if !app.api.log.is_empty() {
        egui::CollapsingHeader::new("Recent commands").show(ui, |ui| {
            egui::ScrollArea::vertical()
                .max_height(160.0)
                .show(ui, |ui| {
                    for e in app.api.log.iter().rev().take(60) {
                        let text = if e.ok {
                            e.command.clone()
                        } else {
                            format!("{} - {}", e.command, e.note)
                        };
                        ui.label(text);
                    }
                });
        });
    }
}

pub fn window(ctx: &egui::Context, app: &mut Ui) {
    if !app.prefs_open {
        return;
    }
    let mut open = true;
    let mut s = app.settings.clone();
    let mut browse: Option<crate::app::FolderTarget> = None;
    let shown = crate::dialogshell::window(ctx, "Preferences", "Preferences").show(ctx, |ui| {
            // One size for every page, so the page tabs stay under the pointer when switching:
            // the window is centred, so a page of another height moved the whole window.
            ui.set_width(PREFS_WIDTH);
            if crate::dialogshell::title_row(ui, "Preferences", None, true) {
                open = false;
            }
            ui.horizontal(|ui| {
                for (i, name) in PAGES.iter().enumerate() {
                    ui.selectable_value(&mut app.prefs_page, i, *name);
                }
            });
            ui.separator();
            egui::ScrollArea::vertical()
                .id_salt(("prefs_page", app.prefs_page))
                .auto_shrink([false, false])
                .min_scrolled_height(page_height(ctx))
                .max_height(page_height(ctx))
                .show(ui, |ui| {
            #[cfg(test)]
            let top = ui.min_rect().top();
            match app.prefs_page {
                0 => {
                    ui.label("Where the Open and Place windows start the first time, and Save and Export:");
                    let (mut b1, mut b2) = (false, false);
                    dir_field(ui, "Open from", &mut s.open_dir, &mut b1);
                    dir_field(ui, "Save to", &mut s.save_dir, &mut b2);
                    if b1 {
                        browse = Some(crate::app::FolderTarget::Open);
                    }
                    if b2 {
                        browse = Some(crate::app::FolderTarget::Save);
                    }
                    ui.weak("After that they start where you last were.");
                    ui.add_space(6.0);
                    egui::Grid::new("prefs_general").num_columns(2).show(ui, |ui| {
                        ui.label("Undo steps");
                        ui.add_field(egui::DragValue::new(&mut s.undo_steps).range(UNDO_STEPS_RANGE)).named("Undo steps")
                            .on_hover_text("How many steps Undo can go back in each document").named("Undo steps");
                        ui.end_row();
                        ui.label("Recent files");
                        ui.add_field(egui::DragValue::new(&mut s.recent_count).range(RECENT_RANGE)).named("Recent files");
                        ui.end_row();
                    });
                    let mut show_tour = !s.welcome_hidden;
                    ui.checkbox(&mut show_tour, "Show the welcome tour at start")
                        .named("Show the welcome tour at start");
                    s.welcome_hidden = !show_tour;
                    ui.checkbox(&mut s.link_brush_size, "Link brush size across tools")
                        .on_hover_text("Brush, Eraser, Clone, Heal and the retouch tools use one size. Off: each tool keeps its own size, like the rest of its brush.")
                        .named("Link brush size across tools");
                    ui.checkbox(&mut s.update_reminder, crate::updateui::REMINDER_SETTING)
                        .on_hover_text("Only asks: nothing is sent until you press Check now. The check is one request to GitHub (api.github.com) without any data about you, your computer or this version.")
                        .named(crate::updateui::REMINDER_SETTING);
                    ui.horizontal(|ui| {
                        ui.label("Resampling");
                        egui::ComboBox::from_id_salt("pref_resampling")
                            .selected_text(s.resampling.label())
                            .show_ui(ui, |ui| {
                                for r in nvp_core::Resampler::ALL {
                                    ui.selectable_value(&mut s.resampling, r, r.label());
                                }
                            })
                            .named("Resampling");
                    })
                    .response
                    .on_hover_text("How pixels are mixed when a transform is applied for good and when a picture is resized");
                    let mut builtin = s.builtin_file_dialog;
                    if ui
                        .checkbox(&mut builtin, "Use the program's own file windows")
                        .on_hover_text("Instead of the system's file chooser")
                        .changed()
                    {
                        s.builtin_file_dialog = builtin;
                    }
                }
                1 => {
                    ui.horizontal(|ui| {
                        ui.label("Interface scale");
                        for scale in SCALES {
                            let on = (s.ui_scale - scale).abs() < 1e-3;
                            if ui
                                .selectable_label(on, format!("{:.0} %", scale * 100.0))
                                .clicked()
                            {
                                s.ui_scale = scale;
                            }
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Look");
                        for t in crate::theme::ThemeChoice::ALL {
                            ui.selectable_value(&mut s.theme, t, t.label());
                        }
                    });
                    ui.weak("System follows the desktop's light or dark setting.");
                    ui.horizontal(|ui| {
                        ui.label("Colours");
                        for l in crate::theme::Look::ALL {
                            ui.selectable_value(&mut s.look, l, l.label())
                                .on_hover_text(l.description());
                        }
                    });
                    ui.weak("High contrast has one set of colours of its own.");
                    ui.horizontal(|ui| {
                        ui.label("Layout");
                        for l in crate::floating::UiLayout::ALL {
                            ui.selectable_value(&mut s.layout, l, l.label())
                                .on_hover_text(l.description());
                        }
                    });
                    ui.weak(
                        "Floating suits the Navy and Rose colours best and works with Frost \
                         too; high contrast keeps the docked layout.",
                    );
                    ui.horizontal(|ui| {
                        ui.label("Text rendering");
                        egui::ComboBox::from_id_salt("pref_ui_text")
                            .selected_text(s.ui_text.label())
                            .show_ui(ui, |ui| {
                                for u in crate::uitext::UiText::ALL {
                                    ui.selectable_value(&mut s.ui_text, u, u.label())
                                        .on_hover_text(u.description());
                                }
                            })
                            .named("Text rendering");
                    })
                    .response
                    .on_hover_text("How the letters of menus, panels and buttons are drawn (documents are not affected)");
                    if crate::uitext::effective(s.ui_text) != s.ui_text {
                        ui.weak(format!(
                            "{} is set, so {} is used.",
                            crate::uitext::ENV,
                            crate::uitext::effective(s.ui_text).label()
                        ));
                    }
                    ui.horizontal(|ui| {
                        ui.label("Tooltip delay");
                        ui.add_field(
                            egui::DragValue::new(&mut s.tooltip_delay_ms)
                                .range(TOOLTIP_DELAY_RANGE)
                                .suffix(" ms"),
                        ).named("Tooltip delay");
                    });
                    ui.weak("Rulers, grid and snapping are in the View menu.");
                }
                2 => {
                    ui.weak(format!("Using: {}", app.gpu_label));
                    ui.label("Graphics adapter (takes effect after a restart):");
                    egui::ComboBox::from_id_salt("pref_adapter")
                        .selected_text(if s.adapter.is_empty() {
                            "Automatic (by power preference)".to_string()
                        } else {
                            s.adapter.clone()
                        })
                        .show_ui(ui, |ui| {
                            if ui
                                .selectable_label(s.adapter.is_empty(), "Automatic")
                                .clicked()
                            {
                                s.adapter.clear();
                            }
                            for (name, kind) in &app.adapters {
                                if ui
                                    .selectable_label(
                                        s.adapter == *name,
                                        format!("{name}  ({kind})"),
                                    )
                                    .clicked()
                                {
                                    s.adapter = name.clone();
                                }
                            }
                        });
                    ui.horizontal(|ui| {
                        ui.label("Power");
                        ui.selectable_value(&mut s.power, PowerPref::High, "Fastest");
                        ui.selectable_value(&mut s.power, PowerPref::Low, "Saves power");
                    });
                    ui.horizontal(|ui| {
                        ui.label("Layer texture memory");
                        ui.add_field(
                            egui::DragValue::new(&mut s.texture_limit_mb)
                                .range(0..=crate::settings::TEXTURE_LIMIT_MAX_MB)
                                .speed(16.0)
                                .custom_formatter(|v, _| {
                                    if v < 1.0 {
                                        "no limit".to_string()
                                    } else {
                                        format!("{v:.0} MB")
                                    }
                                })
                                .custom_parser(|t| {
                                    let t = t.trim().trim_end_matches("MB").trim();
                                    if t.eq_ignore_ascii_case("no limit") {
                                        Some(0.0)
                                    } else {
                                        t.parse::<f64>().ok()
                                    }
                                }),
                        ).named("Layer texture memory")
                        .on_hover_text("Over this limit the program lets go of the GPU copies of hidden layers (they come back when shown). Layers that are shown are never dropped.");
                    });
                    ui.weak(format!(
                        "Layer textures now: {:.0} MB{}",
                        app.gpu_texture_bytes as f64 / 1_048_576.0,
                        if app.gpu_over_budget {
                            " - over the limit: hide layers or merge them"
                        } else {
                            ""
                        }
                    ));
                    ui.horizontal(|ui| {
                        ui.label("Preview threads");
                        ui.add_field(egui::DragValue::new(&mut s.thumb_threads).range(THUMB_THREADS_RANGE))
                            .named("Preview threads")
                            .on_hover_text("Threads that make the small pictures in the file windows (after a restart)");
                    });
                    ui.horizontal(|ui| {
                        ui.label("Processor threads");
                        ui.add_field(
                            egui::DragValue::new(&mut s.cpu_threads)
                                .range(0..=64)
                                .custom_formatter(|v, _| {
                                    if v == 0.0 { "all cores".to_string() } else { format!("{v}") }
                                }),
                        )
                        .named("Processor threads")
                        .on_hover_text("Cores used for work done on the processor: export, flattening, filters on a layer. 0 = all");
                    });
                }
                3 => {
                    ui.label("Keep a recovery copy of unsaved work:");
                    ui.horizontal(|ui| {
                        for m in AUTOSAVE_MINUTES {
                            let name = if m == 0 {
                                "Never".to_string()
                            } else {
                                format!("every {m} min")
                            };
                            ui.selectable_value(&mut s.autosave_minutes, m, name);
                        }
                    });
                    ui.weak("After a crash the program offers the copies when it starts again. They are removed when you save, close the document or quit normally.");
                }
                4 => {
                    ui.label("More folders with brushes (.nvpbrush files), after a restart:");
                    let mut b = false;
                    dir_list(ui, "brushes", &mut s.brush_dirs, &mut b);
                    if b {
                        browse = Some(crate::app::FolderTarget::Brushes);
                    }
                    ui.add_space(6.0);
                    ui.label("More folders with fonts (.ttf, .otf), after a restart:");
                    let mut b = false;
                    dir_list(ui, "fonts", &mut s.font_dirs, &mut b);
                    if b {
                        browse = Some(crate::app::FolderTarget::Fonts);
                    }
                }
                _ => agents_page(ui, app, &mut s),
            }
            #[cfg(test)]
            ui.ctx().data_mut(|d| {
                d.insert_temp(egui::Id::new("test_prefs_page_height"), ui.min_rect().bottom() - top)
            });
                });
        });
    #[cfg(test)]
    if let Some(r) = &shown {
        ctx.data_mut(|d| d.insert_temp(egui::Id::new("test_prefs_rect"), r.response.rect));
    }
    #[cfg(not(test))]
    let _ = shown;
    if s != app.settings {
        app.set_preferences(s);
    }
    if let Some(t) = browse {
        app.folder_target = Some(t);
        app.ask_for_path(crate::app::FileAction::PickFolder);
    }
    app.prefs_open = open;
}

#[cfg(test)]
mod tests {
    use crate::colourfield_tests::Rig;

    /// Every page of Preferences gives the window the same place and size, so the page tabs stay
    /// under the pointer when switching (the window is centred: a taller page moved it), and
    /// every page fits its fixed height without scrolling.
    #[test]
    fn every_page_keeps_the_window_where_it_is() {
        let mut app = crate::app::Ui::new();
        app.prefs_open = true;
        let mut rig = Rig::new();
        let mut first: Option<egui::Rect> = None;
        for page in 0..super::PAGES.len() {
            app.prefs_page = page;
            let mut draw = |u: &mut egui::Ui| super::window(u.ctx(), &mut app);
            for _ in 0..3 {
                rig.frame(vec![], &mut draw);
            }
            drop(draw);
            let rect: egui::Rect = rig
                .ctx
                .data(|d| d.get_temp(egui::Id::new("test_prefs_rect")))
                .expect("drawn");
            let used: f32 = rig
                .ctx
                .data(|d| d.get_temp(egui::Id::new("test_prefs_page_height")))
                .expect("drawn");
            assert!(
                used <= super::page_height(&rig.ctx).max(super::PREFS_PAGE_HEIGHT) + 0.5,
                "{}: the page needs {used}",
                super::PAGES[page]
            );
            match first {
                None => first = Some(rect),
                Some(f) => assert!(
                    (f.min - rect.min).length() < 0.5 && (f.size() - rect.size()).length() < 0.5,
                    "{}: {rect:?}, General {f:?}",
                    super::PAGES[page]
                ),
            }
        }
    }

    /// Preferences > Interface names its three colour packs, and a click on one changes the
    /// setting (Frost is the standard).
    #[test]
    fn the_interface_page_offers_frost_navy_and_rose_by_name_and_a_click_chooses() {
        let mut app = crate::app::Ui::new();
        assert_eq!(app.settings.look, crate::theme::Look::Frost);
        app.prefs_open = true;
        app.prefs_page = 1;
        let mut rig = Rig::new();
        let mut draw = |u: &mut egui::Ui| super::window(u.ctx(), &mut app);
        rig.frame(vec![], &mut draw);
        rig.frame(vec![], &mut draw);
        for name in [
            "Frost",
            "Navy",
            "Rose",
            "System",
            "Dark",
            "Light",
            "High contrast",
        ] {
            assert!(!rig.all(name).is_empty(), "{name}: {:?}", rig.names());
        }
        let navy = rig.find("Navy");
        rig.click(navy.center(), &mut draw);
        let rose = rig.find("Rose");
        rig.click(rose.center(), &mut draw);
        drop(draw);
        assert_eq!(app.settings.look, crate::theme::Look::Rose);
        // The brightness choice is untouched by the pack.
        assert_eq!(app.settings.theme, crate::theme::ThemeChoice::Dark);
    }

    /// Preferences > Interface offers the two layouts by name next to the colours; a click on
    /// Floating chooses it without touching the colour pack.
    #[test]
    fn the_interface_page_offers_the_floating_layout() {
        let mut app = crate::app::Ui::new();
        assert_eq!(app.settings.layout, crate::floating::UiLayout::Docked);
        app.prefs_open = true;
        app.prefs_page = 1;
        let mut rig = Rig::new();
        let mut draw = |u: &mut egui::Ui| super::window(u.ctx(), &mut app);
        rig.frame(vec![], &mut draw);
        rig.frame(vec![], &mut draw);
        for name in ["Docked", "Floating"] {
            assert!(!rig.all(name).is_empty(), "{name}: {:?}", rig.names());
        }
        let floating = rig.find("Floating");
        rig.click(floating.center(), &mut draw);
        drop(draw);
        assert_eq!(app.settings.layout, crate::floating::UiLayout::Floating);
        assert_eq!(app.settings.look, crate::theme::Look::Frost);
    }
}
