//! The windows that change the keyboard shortcuts and the tools each persona shows.

use egui::{Color32, RichText};

use crate::app::Ui;
use crate::keymap::{Action, Shortcut};
use crate::persona::{Persona, Tool};
use crate::theme::Named;

impl Ui {
    /// The tools `persona` shows, in order: the user's own list, else the standard one.
    pub fn persona_tools(&self, persona: Persona) -> Vec<Tool> {
        match &self.settings.toolbars[persona.index()] {
            Some(list) if !list.is_empty() => list.clone(),
            _ => persona.tools().to_vec(),
        }
    }

    /// Whether `tool` can be picked in `persona`: it is in the column, or it belongs to the
    /// persona but is left out of the column (its key, the command palette and the agent API
    /// still pick it there).
    pub fn persona_offers(&self, persona: Persona, tool: Tool) -> bool {
        persona.has_tool(tool) || self.persona_tools(persona).contains(&tool)
    }

    pub(crate) fn set_toolbar(&mut self, persona: Persona, list: Option<Vec<Tool>>) {
        let mut s = self.settings.clone();
        s.toolbars[persona.index()] = list.filter(|l| !l.is_empty());
        self.set_preferences(s);
    }

    /// Writes the shortcut set (only the keys that differ from the standard) to `path`.
    pub fn export_shortcuts(&mut self, path: &std::path::Path) -> Result<String, String> {
        write_text_atomically(path, &self.keymap.to_text())?;
        Ok(format!("Shortcuts written to {}", path.display()))
    }

    /// Replaces the shortcut set with the one in `path`.
    pub fn import_shortcuts(&mut self, path: &std::path::Path) -> Result<String, String> {
        let text = read_small_text(path)?;
        let text = text
            .filter(|t| crate::keymap::Keymap::recognises(t))
            .ok_or("that file is not a shortcut set")?;
        self.keymap = crate::keymap::Keymap::parse(&text);
        self.save_keymap();
        Ok("Shortcuts imported".to_string())
    }

    fn save_keymap(&self) {
        self.keymap.save(self.keymap_file.as_deref());
    }

    /// Gives `action` a new shortcut and tells who lost it.
    fn rebind(&mut self, action: Action, s: Option<Shortcut>) {
        let lost = self.keymap.set(action, s);
        self.save_keymap();
        if let (Some(lost), Some(s)) = (lost, s) {
            self.message = Some(format!(
                "{} now belongs to {}; {} has none",
                s.label(),
                action.label(),
                lost.label()
            ));
        }
    }
}

/// The key and modifiers the user just pressed, if a key went down this frame.
fn pressed_shortcut(ctx: &egui::Context) -> Option<Option<Shortcut>> {
    ctx.input(|i| {
        for e in &i.events {
            if let egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                repeat: false,
                ..
            } = e
            {
                if *key == egui::Key::Escape {
                    return Some(None);
                }
                return Some(Some(Shortcut::new(
                    modifiers.command,
                    modifiers.shift,
                    modifiers.alt,
                    *key,
                )));
            }
        }
        None
    })
}

/// Where in a column of buttons a dragged one would land: the number of buttons whose middle is
/// above `y`.
pub fn insertion_index(centres: &[f32], y: f32) -> usize {
    centres.iter().filter(|c| **c < y).count()
}

/// `list` with `tool` taken out and put so that it sits at slot `to` of the ORIGINAL list (the
/// slot before the button that was there; `list.len()` = the end). A tool not in the list is
/// added.
pub fn moved(list: &[Tool], tool: Tool, to: usize) -> Vec<Tool> {
    let mut out = list.to_vec();
    let from = out.iter().position(|t| *t == tool);
    if let Some(f) = from {
        out.remove(f);
    }
    let at = match from {
        Some(f) if f < to => to - 1,
        _ => to,
    };
    out.insert(at.min(out.len()), tool);
    out
}

/// Carries a tool being dragged: shows where it would land and, when the mouse is let go over
/// the column of buttons (`rects`, in the order of `list`), puts it there. Used by the tool
/// column itself (`vertical` buttons) and by the toolbar window.
pub fn drag_tools(
    ui: &mut egui::Ui,
    app: &mut Ui,
    persona: Persona,
    list: &[Tool],
    rects: &[egui::Rect],
    in_column: bool,
) {
    let Some(tool) = app.tool_drag else { return };
    let ctx = ui.ctx().clone();
    let (pos, down) = ctx.input(|i| (i.pointer.interact_pos(), i.pointer.primary_down()));
    let Some(pos) = pos else {
        app.tool_drag = None;
        return;
    };
    if !in_column && rects.is_empty() {
        return;
    }
    ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
    // The strip the buttons stand in, with some room on both sides.
    let inside = rects
        .iter()
        .copied()
        .reduce(egui::Rect::union)
        .is_some_and(|all| all.expand2(egui::vec2(24.0, 10.0)).contains(pos));
    let centres: Vec<f32> = rects.iter().map(|r| r.center().y).collect();
    let at = insertion_index(&centres, pos.y);
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::new("tool_drag"),
    ));
    if inside && let (Some(first), Some(last)) = (rects.first(), rects.last()) {
        let y = if at == 0 {
            first.top()
        } else if at >= rects.len() {
            last.bottom()
        } else {
            (rects[at - 1].bottom() + rects[at].top()) / 2.0
        };
        let all = rects
            .iter()
            .copied()
            .reduce(egui::Rect::union)
            .unwrap_or(*first);
        painter.line_segment(
            [egui::pos2(all.left(), y), egui::pos2(all.right(), y)],
            egui::Stroke::new(3.0, crate::theme::tokens().accent),
        );
    }
    // The tool follows the pointer.
    egui::Area::new(egui::Id::new("tool_drag_ghost"))
        .order(egui::Order::Tooltip)
        .fixed_pos(pos + egui::vec2(12.0, 12.0))
        .interactable(false)
        .show(&ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.add(tool.icon().image(22.0, Color32::WHITE));
            });
        });
    if !down {
        app.tool_drag = None;
        if inside {
            let new = moved(list, tool, at);
            if new != list {
                app.set_toolbar(persona, Some(new));
            }
        }
    }
}

/// The text of a file of at most 256 KB; `Ok(None)` if it is not text.
pub(crate) fn read_small_text(path: &std::path::Path) -> Result<Option<String>, String> {
    let meta =
        std::fs::metadata(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if meta.len() > 256 * 1024 {
        return Err("that file is too big to be a shortcut set".into());
    }
    Ok(std::fs::read_to_string(path).ok())
}

/// Writes through a temporary file next to the target, so a failure leaves the old file alone.
pub(crate) fn write_text_atomically(path: &std::path::Path, text: &str) -> Result<(), String> {
    let name = path
        .file_name()
        .ok_or("the path has no file name")?
        .to_string_lossy()
        .into_owned();
    let tmp = path.with_file_name(format!(".part-{name}"));
    std::fs::write(&tmp, text).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("cannot write {}: {e}", path.display())
    })
}

/// The width of a shortcut row right of its name: the key button, Clear, Standard, the gaps and
/// room for the floating scroll bar.
const KEY_COLUMNS: f32 = 130.0 + 48.0 + 70.0 + 3.0 * crate::theme::SPACE_MD + 12.0;

pub fn shortcuts_window(ctx: &egui::Context, app: &mut Ui) {
    if !app.keys_open {
        app.key_record = None;
        return;
    }
    // A key press while the editor waits becomes the new shortcut (Esc gives up).
    if let Some(action) = app.key_record
        && let Some(pressed) = pressed_shortcut(ctx)
    {
        if let Some(s) = pressed {
            app.rebind(action, Some(s));
        }
        app.key_record = None;
    }
    let mut open = true;
    crate::dialogshell::floating(ctx, "Keyboard Shortcuts", "Keyboard Shortcuts")
        .default_width(460.0)
        .default_height(520.0)
        .show(ctx, |ui| {
            if crate::dialogshell::title_row(ui, "Keyboard Shortcuts", None, true) {
                open = false;
            }
            let search_id = egui::Id::new("shortcut_search");
            let mut query: String = ui.data_mut(|d| d.get_temp(search_id).unwrap_or_default());
            ui.horizontal(|ui| {
                ui.label("Search");
                ui.text_edit_singleline(&mut query).named("Search");
                if ui.button("Reset all").clicked() {
                    app.keymap = Default::default();
                    app.save_keymap();
                }
                if ui
                    .button("Export set")
                    .on_hover_text("Write the keys that differ from the standard to a file")
                    .clicked()
                {
                    app.ask_for_path(crate::app::FileAction::ExportShortcuts);
                }
                if ui
                    .button("Import set")
                    .on_hover_text("Replace all shortcuts with the ones in a file")
                    .clicked()
                {
                    app.ask_for_path(crate::app::FileAction::ImportShortcuts);
                }
            });
            ui.data_mut(|d| d.insert_temp(search_id, query.clone()));
            ui.weak("Click a shortcut, then press the new keys (Esc cancels). A key belongs to one action. Copy, Cut, Paste and Delete keep their keys.");
            ui.separator();
            let q = query.to_lowercase();
            // The list fills the window, so it and its scroll bar follow a resize.
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                // The name column takes what the key button and the two small buttons leave.
                let name_width = (ui.available_width() - KEY_COLUMNS).max(160.0);
                let mut group = "";
                for action in Action::all() {
                    let label = action.label();
                    let shown = app.keymap.get(action).map_or_else(String::new, |s| s.label());
                    if !q.is_empty()
                        && !label.to_lowercase().contains(&q)
                        && !shown.to_lowercase().contains(&q)
                    {
                        continue;
                    }
                    if action.group() != group {
                        group = action.group();
                        ui.add_space(4.0);
                        ui.strong(group);
                    }
                    ui.horizontal(|ui| {
                        ui.allocate_ui(egui::vec2(name_width, 20.0), |ui| {
                            ui.set_min_width(name_width);
                            ui.add(egui::Label::new(label).truncate());
                        });
                        let waiting = app.key_record == Some(action);
                        let text = if waiting {
                            "press a key…".to_string()
                        } else if shown.is_empty() {
                            "none".to_string()
                        } else {
                            shown
                        };
                        let b = egui::Button::new(text).min_size(egui::vec2(130.0, 0.0)).selected(waiting);
                        if ui.add(b).clicked() {
                            app.key_record = if waiting { None } else { Some(action) };
                        }
                        if ui.small_button("Clear").clicked() {
                            app.rebind(action, None);
                        }
                        let is_default = app.keymap.is_default(action);
                        if ui
                            .add_enabled(!is_default, egui::Button::new("Standard").small())
                            .clicked()
                        {
                            let lost = app.keymap.reset(action);
                            app.save_keymap();
                            if let Some(l) = lost {
                                app.message = Some(format!("{} lost its shortcut to {}", l.label(), action.label()));
                            }
                        }
                    });
                }
                });
        });
    if !open {
        app.keys_open = false;
        app.key_record = None;
    }
}

pub fn toolbar_window(ctx: &egui::Context, app: &mut Ui) {
    if !app.toolbar_open {
        return;
    }
    let mut open = true;
    crate::dialogshell::floating(ctx, "Customize Toolbar", "Customize Toolbar")
        .default_width(380.0)
        .show(ctx, |ui| {
            if crate::dialogshell::title_row(ui, "Customize Toolbar", None, true) {
                open = false;
            }
            ui.weak("Drag a tool in the tool column (or by its :: grip below) to move it.");
            ui.horizontal(|ui| {
                let (mut tr, mut pl) = (app.settings.tools_right, app.settings.panels_left);
                ui.label("Tool column on the");
                ui.selectable_value(&mut tr, false, "left");
                ui.selectable_value(&mut tr, true, "right");
                ui.label("Panels on the");
                ui.selectable_value(&mut pl, false, "right");
                ui.selectable_value(&mut pl, true, "left");
                if (tr, pl) != (app.settings.tools_right, app.settings.panels_left) {
                    let mut s = app.settings.clone();
                    s.tools_right = tr;
                    s.panels_left = pl;
                    app.set_preferences(s);
                }
            });
            ui.separator();
            let id = egui::Id::new("toolbar_persona");
            let mut which: usize = ui.data_mut(|d| d.get_temp(id).unwrap_or(app.persona.index()));
            ui.horizontal(|ui| {
                for p in Persona::ALL {
                    ui.selectable_value(&mut which, p.index(), p.label());
                }
            });
            ui.data_mut(|d| d.insert_temp(id, which));
            let persona = Persona::ALL[which.min(Persona::ALL.len() - 1)];
            let mut list = app.persona_tools(persona);
            let before = list.clone();
            let mut remove = None;
            let mut up = None;
            let mut down = None;
            let mut rects: Vec<egui::Rect> = Vec::new();
            for (i, tool) in list.iter().enumerate() {
                let row = ui.horizontal(|ui| {
                    // The handle: drag a row by it to a new place.
                    let grip = ui
                        .add(
                            egui::Label::new(RichText::new("::").monospace())
                                .sense(egui::Sense::drag()),
                        )
                        .on_hover_cursor(egui::CursorIcon::Grab);
                    if grip.drag_started() {
                        app.tool_drag = Some(*tool);
                    }
                    ui.add(tool.icon().image(18.0, crate::theme::tokens().text_dim));
                    let name = RichText::new(tool.label());
                    ui.allocate_ui(egui::vec2(170.0, 20.0), |ui| {
                        ui.set_min_width(170.0);
                        ui.add(egui::Label::new(name));
                    });
                    if ui
                        .add_enabled(i > 0, egui::Button::new("Up").small())
                        .clicked()
                    {
                        up = Some(i);
                    }
                    if ui
                        .add_enabled(i + 1 < list.len(), egui::Button::new("Down").small())
                        .clicked()
                    {
                        down = Some(i);
                    }
                    if ui
                        .add_enabled(list.len() > 1, egui::Button::new("Hide").small())
                        .clicked()
                    {
                        remove = Some(i);
                    }
                });
                rects.push(row.response.rect);
            }
            drag_tools(ui, app, persona, &list, &rects, false);
            if let Some(i) = up {
                list.swap(i, i - 1);
            }
            if let Some(i) = down {
                list.swap(i, i + 1);
            }
            if let Some(i) = remove {
                list.remove(i);
            }
            // The persona's own tools first (those left out of its standard column), then
            // the tools of the other personas.
            let mut hidden: Vec<Tool> = Tool::ALL
                .into_iter()
                .filter(|t| !list.contains(t))
                .collect();
            hidden.sort_by_key(|t| !persona.has_tool(*t));
            if !hidden.is_empty() {
                ui.separator();
                ui.label("Add a tool");
                ui.weak("Click to add at the end, or drag one into the list.");
                ui.horizontal_wrapped(|ui| {
                    for t in hidden {
                        let chip = ui
                            .add(egui::Button::new(t.label()).sense(egui::Sense::click_and_drag()));
                        if chip.drag_started() {
                            app.tool_drag = Some(t);
                        }
                        if chip.clicked() {
                            list.push(t);
                        }
                    }
                });
            }
            ui.separator();
            let custom = app.settings.toolbars[persona.index()].is_some();
            if ui
                .add_enabled(custom, egui::Button::new("Standard tools for this persona"))
                .clicked()
            {
                app.set_toolbar(persona, None);
            } else if list != before {
                app.set_toolbar(persona, Some(list));
            }
        });
    if !open {
        app.toolbar_open = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_persona_shows_its_own_list_when_the_user_made_one() {
        let mut app = Ui::demo();
        assert_eq!(
            app.persona_tools(Persona::Pixel),
            Persona::Pixel.tools().to_vec()
        );
        let mut s = app.settings.clone();
        s.toolbars[Persona::Pixel.index()] = Some(vec![Tool::Brush, Tool::Move]);
        app.settings = s;
        assert_eq!(
            app.persona_tools(Persona::Pixel),
            vec![Tool::Brush, Tool::Move]
        );
        assert_eq!(
            app.persona_tools(Persona::Vector),
            Persona::Vector.tools().to_vec()
        );
        app.settings.toolbars[Persona::Pixel.index()] = Some(Vec::new());
        assert_eq!(
            app.persona_tools(Persona::Pixel),
            Persona::Pixel.tools().to_vec()
        );
    }

    #[test]
    fn a_tool_key_picks_the_tool_only_where_it_is_shown() {
        let mut app = Ui::demo();
        app.persona = Persona::Pixel;
        app.run_action(Action::Tool(Tool::Brush));
        assert_eq!(app.tool, Tool::Brush);
        app.run_action(Action::Tool(Tool::Pen)); // a Vector tool
        assert_eq!(app.tool, Tool::Brush);
        // A Pixel tool left out of the standard column still answers to its key.
        assert!(!Persona::Pixel.tools().contains(&Tool::MagicWand));
        app.run_action(Action::Tool(Tool::MagicWand));
        assert_eq!(app.tool, Tool::MagicWand);
        app.run_action(Action::Tool(Tool::Eyedropper));
        assert_eq!(app.tool, Tool::Eyedropper, "I picks the colour picker");
        app.run_action(Action::Tool(Tool::Brush));
        let mut s = app.settings.clone();
        s.toolbars[Persona::Pixel.index()] = Some(vec![Tool::Move, Tool::Pen]);
        app.settings = s;
        app.run_action(Action::Tool(Tool::Pen));
        assert_eq!(
            app.tool,
            Tool::Pen,
            "added to the persona, so its key works there"
        );
    }

    #[test]
    fn toolbar_choices_are_saved_in_the_settings_file() {
        let mut s = crate::settings::Settings::default();
        s.toolbars[Persona::Layout.index()] = Some(vec![Tool::Table, Tool::Move, Tool::Table]);
        let text = s.to_text();
        assert!(text.contains("tools_layout=Table,Move,Table"));
        let back = crate::settings::Settings::parse(&text);
        assert_eq!(
            back.toolbars[Persona::Layout.index()],
            Some(vec![Tool::Table, Tool::Move])
        );
        let junk =
            crate::settings::Settings::parse("tools_pixel=Nonsense,Alsonot\ntools_vector=\n");
        assert_eq!(
            junk.toolbars,
            <[Option<Vec<Tool>>; crate::persona::Persona::COUNT]>::default()
        );
    }

    #[test]
    fn performing_actions_does_what_the_menus_do() {
        let mut app = Ui::demo();
        let before = app.show_ui;
        app.run_action(Action::TogglePanels);
        assert_ne!(app.show_ui, before);
        app.run_action(Action::FitToWindow);
        assert!(app.view.pending.is_some());
        app.run_action(Action::SelectAll);
        assert!(app.doc.selection().is_some());
        app.run_action(Action::Deselect);
        assert!(app.doc.selection().is_none());
    }

    #[test]
    fn a_dragged_tool_lands_between_the_buttons_it_was_dropped_on() {
        assert_eq!(insertion_index(&[10.0, 50.0, 90.0], 0.0), 0);
        assert_eq!(insertion_index(&[10.0, 50.0, 90.0], 60.0), 2);
        assert_eq!(insertion_index(&[10.0, 50.0, 90.0], 500.0), 3);
        let l = [Tool::Move, Tool::Crop, Tool::Brush, Tool::Hand];
        // To the top, to the very end, one place down (a no-op), and a new tool into the middle.
        assert_eq!(
            moved(&l, Tool::Brush, 0),
            [Tool::Brush, Tool::Move, Tool::Crop, Tool::Hand]
        );
        assert_eq!(
            moved(&l, Tool::Move, 4),
            [Tool::Crop, Tool::Brush, Tool::Hand, Tool::Move]
        );
        assert_eq!(moved(&l, Tool::Crop, 2), l);
        assert_eq!(moved(&l, Tool::Crop, 1), l);
        assert_eq!(
            moved(&l, Tool::Slice, 2),
            [Tool::Move, Tool::Crop, Tool::Slice, Tool::Brush, Tool::Hand]
        );
    }
}
