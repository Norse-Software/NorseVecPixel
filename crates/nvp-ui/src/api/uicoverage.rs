//! Which tool, panel, window and preference an agent can reach. The menu items are checked in
//! `menucoverage.rs` and the document commands in `coverage.rs`; this file covers the rest of
//! the interface, so that "everything a person can do, an agent can do" stays true:
//!
//! - every `Tool` in `Tool::ALL` needs a line in `TOOL_COMMANDS`,
//! - every panel in `Tab::ALL` a line in `TAB_COMMANDS`,
//! - every window (each function that opens an `egui::Window` or `egui::Modal`, found by scanning
//!   the source) a line in `WINDOW_COMMANDS`,
//! - every field of `Settings`, `ViewAids` and `SnapSettings` a line in `SETTINGS_FIELDS`.
//!
//! Each line is `Bound(commands)` (which must exist in the registry) or `Exempt(reason)`: what
//! stays human-only and why. A new tool, panel, window or preference without a line fails the
//! tests below.

use super::menucoverage::MenuBinding::{self, Bound, Exempt, Gap};
use crate::panels::Tab;
use crate::persona::Tool;

/// How many lines may be gaps (should have a command and do not).
pub const UI_GAP_LIMIT: usize = 0;

pub const TOOL_COMMANDS: &[(Tool, MenuBinding)] = &[
    (
        Tool::Move,
        Bound(&[
            "layer_move_to",
            "layer_transform",
            "layer_select",
            "layer_deselect",
            "layer_arrange",
        ]),
    ),
    (
        Tool::Artboard,
        Bound(&["artboard_add", "artboard_set", "artboard_delete"]),
    ),
    (
        Tool::Node,
        Bound(&["shape_node_set", "shape_path_op", "shape_segment_stroke"]),
    ),
    (Tool::Corner, Bound(&["shape_round_corners"])),
    (
        Tool::ShapeBuilder,
        Bound(&["shape_regions", "shape_builder"]),
    ),
    (
        Tool::TextOnPath,
        Bound(&["text_attach_path", "text_detach_path"]),
    ),
    (Tool::Pen, Bound(&["shape_add", "shape_path_set"])),
    (Tool::Pencil, Bound(&["shape_add"])),
    (Tool::Shape, Bound(&["shape_add"])),
    (
        Tool::Text,
        Bound(&[
            "text_add",
            "text_replace_range",
            "text_set_range_style",
            "text_set_para_format",
        ]),
    ),
    (Tool::Eyedropper, Bound(&["pixel_sample"])),
    (Tool::Crop, Bound(&["doc_crop", "doc_crop_ratio"])),
    (
        Tool::Perspective,
        Bound(&[
            "warp_start",
            "warp_set",
            "warp_apply",
            "warp_reset",
            "transform_free",
        ]),
    ),
    (
        Tool::MeshWarp,
        Bound(&[
            "warp_start",
            "warp_set",
            "warp_apply",
            "warp_reset",
            "transform_free",
        ]),
    ),
    (
        Tool::Marquee,
        Bound(&["selection_rect", "selection_ellipse"]),
    ),
    (Tool::Lasso, Bound(&["selection_lasso"])),
    (Tool::MagicWand, Bound(&["selection_wand"])),
    (Tool::Brush, Bound(&["paint_stroke", "brush_list"])),
    (Tool::Eraser, Bound(&["paint_stroke"])),
    (Tool::CloneStamp, Bound(&["paint_clone"])),
    (Tool::Heal, Bound(&["paint_clone"])),
    (Tool::SpotHeal, Bound(&["paint_spot_heal"])),
    (Tool::Patch, Bound(&["paint_patch"])),
    (Tool::Liquify, Bound(&["paint_liquify"])),
    (Tool::Dodge, Bound(&["paint_retouch"])),
    (Tool::Burn, Bound(&["paint_retouch"])),
    (Tool::Sponge, Bound(&["paint_retouch"])),
    (Tool::Smudge, Bound(&["paint_retouch"])),
    (Tool::BlurBrush, Bound(&["paint_retouch"])),
    (Tool::SharpenBrush, Bound(&["paint_retouch"])),
    (Tool::RedEye, Bound(&["paint_retouch"])),
    (Tool::ColourReplace, Bound(&["paint_retouch"])),
    (Tool::Fill, Bound(&["paint_flood"])),
    (
        Tool::Hand,
        Bound(&["view_fit", "view_zoom_to", "view_zoom"]),
    ),
    (
        Tool::TextFrame,
        Bound(&["text_add", "text_frame_set", "text_link_new", "text_link"]),
    ),
    (
        Tool::Table,
        Bound(&["table_add", "table_set", "table_set_cell", "table_edit"]),
    ),
    (
        Tool::PictureFrame,
        Bound(&["frame_add", "frame_set", "frame_set_picture"]),
    ),
    (
        Tool::Slice,
        Bound(&["export_slice_add", "export_slice_set", "export_remove"]),
    ),
    (Tool::Knife, Bound(&["shape_knife"])),
    (Tool::Scissors, Bound(&["shape_scissors"])),
    (Tool::QuickSelect, Bound(&["selection_quick"])),
];

pub const TAB_COMMANDS: &[(Tab, MenuBinding)] = &[
    (
        Tab::Layers,
        Bound(&[
            "layer_describe",
            "layer_get",
            "layer_add_pixel",
            "layer_set_visible",
            "layer_set_locked",
            "layer_set_opacity",
            "layer_set_blend",
            "layer_move",
            "layer_find",
            "layer_set_tag",
            "mask_add",
        ]),
    ),
    (Tab::Brushes, Bound(&["brush_list", "paint_stroke"])),
    (
        Tab::Color,
        Bound(&["shape_set", "colour_set_lab", "colour_to_lab"]),
    ),
    (
        Tab::Swatches,
        Exempt(
            "the person's saved palettes (config folder); every command takes its colours \
             directly, and shape_set / colour_set_lab apply them",
        ),
    ),
    (Tab::Stroke, Bound(&["shape_set", "shape_set_stroke_style"])),
    (Tab::Appearance, Bound(&["shape_appearance"])),
    (Tab::Histogram, Bound(&["doc_histogram"])),
    (
        Tab::Channels,
        Bound(&[
            "channel_list",
            "channel_add",
            "channel_load",
            "channel_set",
            "channel_show",
        ]),
    ),
    (
        Tab::Transform,
        Bound(&["layer_transform", "layer_move_to", "layer_text_wrap"]),
    ),
    (
        Tab::Shape,
        Bound(&[
            "shape_set",
            "shape_set_gradient",
            "shape_set_stroke_style",
            "shape_combine",
        ]),
    ),
    (
        Tab::Artboards,
        Bound(&[
            "artboard_list",
            "artboard_add",
            "artboard_set",
            "page_set",
            "page_move",
            "master_make",
            "master_assign",
            "doc_set_facing",
        ]),
    ),
    (
        Tab::Symbols,
        Bound(&[
            "symbol_list",
            "symbol_create",
            "symbol_place",
            "symbol_update",
        ]),
    ),
    (
        Tab::Styles,
        Bound(&["style_list", "style_add", "style_apply", "style_delete"]),
    ),
    (
        Tab::Palette,
        Bound(&[
            "palette_get",
            "palette_set",
            "palette_save",
            "palette_extract",
            "palette_quantise",
            "view_zoom_whole_pixels",
        ]),
    ),
    (
        Tab::Export,
        Bound(&[
            "export_setup_get",
            "export_preset_add",
            "export_preset_set",
            "export_slice_add",
            "export_use",
            "export_run",
        ]),
    ),
    (Tab::Navigator, Bound(&["view_fit", "view_zoom_to"])),
    (
        Tab::History,
        Bound(&[
            "history_list",
            "history_undo",
            "history_redo",
            "snapshot_add",
        ]),
    ),
];

/// Keyed by `file::function` of the function that opens the window.
pub const WINDOW_COMMANDS: &[(&str, MenuBinding)] = &[
    (
        "colourbookui.rs::recolour_window",
        Bound(&["recolour", "recolour_colours"]),
    ),
    (
        "helpui.rs::tour",
        Exempt("first-run card sequence; help_search returns the same topics as text"),
    ),
    ("helpui.rs::window", Bound(&["help_search"])),
    (
        "updateui.rs::reminder_window",
        Exempt("asks a person for consent to one network request; agents have no update commands"),
    ),
    (
        "workspaces.rs::window",
        Bound(&[
            "workspace_list",
            "workspace_save",
            "workspace_load",
            "workspace_delete",
            "workspace_reset",
        ]),
    ),
    (
        "aboutui.rs::window",
        Exempt("version and licence texts; api_status gives the version"),
    ),
    (
        "aiui.rs::window",
        Bound(&[
            "ai_services",
            "ai_generate_image",
            "ai_describe",
            "ai_edit",
            "ai_remove_background",
        ]),
    ),
    ("aiui.rs::description_window", Bound(&["ai_status"])),
    (
        "aiui.rs::confirm_window",
        Exempt(
            "the person's consent before anything is sent to an AI service with their key: \
             agents can only prepare a request, never press Send",
        ),
    ),
    (
        "app.rs::import_notes_dialog",
        Exempt("shows notes about an import or export; the commands return the same notes"),
    ),
    (
        "app.rs::adjust_dialog",
        Bound(&["adjustment_add", "adjustment_set"]),
    ),
    ("app.rs::filter_dialog", Bound(&["filter_apply"])),
    (
        "app.rs::confirm_dialog",
        Exempt("the unsaved-changes question; agents decide with file_save or file_close discard"),
    ),
    (
        "blendui.rs::window",
        Bound(&["layer_set_blend_if", "layer_set_fill_opacity"]),
    ),
    (
        "brushui.rs::dialog",
        Exempt(
            "edits and saves brushes in the person's brush library (config folder); agents \
             paint with library brushes through paint_stroke brush",
        ),
    ),
    ("channelsui.rs::window", Bound(&["channel_calculate"])),
    (
        "compsui.rs::window",
        Bound(&[
            "comp_list",
            "comp_add",
            "comp_apply",
            "comp_update",
            "comp_delete",
        ]),
    ),
    ("effectsui.rs::window", Bound(&["layer_set_effect"])),
    ("extraops.rs::ratio_window", Bound(&["doc_crop_ratio"])),
    (
        "fieldsui.rs::dialogs",
        Bound(&["doc_set_info", "toc_insert", "toc_update"]),
    ),
    (
        "fieldsui.rs::index_dialog",
        Bound(&["index_insert", "index_update"]),
    ),
    (
        "filebrowser.rs::show",
        Bound(&["file_list", "file_open", "file_save", "file_export"]),
    ),
    (
        "fillui.rs::window",
        Bound(&["layer_add_fill", "fill_set", "pattern_list"]),
    ),
    (
        "fontmgrui.rs::window",
        Bound(&["font_list", "text_replace_font"]),
    ),
    (
        "inputmon.rs::window",
        Exempt("diagnostic window for the person's pointer and pen events"),
    ),
    (
        "reportui.rs::window",
        Exempt(
            "a report for the person to read, edit and copy into a GitHub issue; nothing is sent",
        ),
    ),
    (
        "keysui.rs::shortcuts_window",
        Exempt("the person's keyboard shortcuts; agents call commands, not keys"),
    ),
    (
        "keysui.rs::toolbar_window",
        Exempt("the person's tool column layout; tool_set picks any tool"),
    ),
    (
        "macrosui.rs::macros_window",
        Bound(&["macro_list", "macro_play"]),
    ),
    ("macrosui.rs::resize_window", Bound(&["doc_resize"])),
    (
        "macrosui.rs::batch_window",
        Exempt(
            "runs a macro over a folder the person picks; agents loop file_open, macro_play and \
             file_export",
        ),
    ),
    ("modeui.rs::window", Bound(&["doc_set_colour", "doc_get"])),
    ("newdoc.rs::show", Bound(&["doc_new"])),
    ("pathfinderui.rs::contour_window", Bound(&["shape_contour"])),
    (
        "arrangeui.rs::window",
        Bound(&["shape_arrange_along_path", "layer_select_similar"]),
    ),
    (
        "pathops2ui.rs::window",
        Bound(&["shape_blend", "shape_repeat"]),
    ),
    ("pdfui.rs::dialog", Bound(&["file_export"])),
    ("exportdialog.rs::dialog", Bound(&["file_export"])),
    (
        "dialogshell.rs::window_beside",
        Exempt("the shared dialog frame; each dialog that uses it has its own line"),
    ),
    (
        "dialogshell.rs::floating",
        Exempt("the shared dialog frame; each dialog that uses it has its own line"),
    ),
    (
        "dialogshell.rs::modal",
        Exempt("the shared dialog frame; each dialog that uses it has its own line"),
    ),
    ("pluginsui.rs::list_window", Bound(&["plugin_list"])),
    (
        "pluginsui.rs::dialog_window",
        Bound(&["plugin_run", "plugin_status"]),
    ),
    (
        "prefsui.rs::window",
        Bound(&["settings_get", "settings_set"]),
    ),
    (
        "printui.rs::window",
        Exempt("sends paper to the person's printer; agents export a PDF instead"),
    ),
    ("rawui.rs::window", Bound(&["raw_info", "raw_develop"])),
    (
        "guardio.rs::window",
        Exempt("the start-up question about a file that stopped the program last time"),
    ),
    (
        "guardio.rs::warning",
        Exempt("the person's answer about opening a file that crashed the program before"),
    ),
    (
        "recovery.rs::dialog",
        Exempt("the start-up question about crash copies of the person's own work"),
    ),
    (
        "resourcesui.rs::window",
        Bound(&[
            "doc_describe",
            "layer_get",
            "font_list",
            "frame_set_picture",
        ]),
    ),
    ("rulers.rs::guide_dialog", Bound(&["guide_add"])),
    (
        "selectui.rs::window",
        Bound(&[
            "selection_refine",
            "selection_border",
            "selection_colour_range",
            "selection_by_tone",
        ]),
    ),
    ("selmask.rs::window", Bound(&["selection_select_and_mask"])),
    (
        "snapshotsui.rs::window",
        Bound(&[
            "snapshot_list",
            "snapshot_add",
            "snapshot_restore",
            "snapshot_rename",
            "snapshot_delete",
        ]),
    ),
    ("tableui.rs::cell_window", Bound(&["table_set_cell"])),
    (
        "textpathui.rs::window",
        Bound(&["text_attach_path", "text_detach_path", "text_fit_shape"]),
    ),
    (
        "textui.rs::editor",
        Bound(&[
            "text_set",
            "text_replace_range",
            "text_set_range_style",
            "text_set_para_format",
            "text_set_paragraph",
            "text_frame_set",
        ]),
    ),
];

const FOLDERS: &str = "a folder of the person's files; agents only reach the folders the person \
                       allows (Preferences > Agents)";
const LAYOUT: &str = "the person's interface layout or look on their screen, not the document";
const MACHINE: &str = "machine resources (GPU choice, threads, memory limits) the person sets \
                       for their computer";
const AGENTS: &str = "agent permissions: an agent must never widen its own rights";
const AI: &str = "AI services spend the person's account and send data out of the program";
const UPDATES: &str = "consent to a network request for a person: an agent must never turn on \
                       traffic to the internet or answer the update question";
const PEN: &str = "the person's graphics tablet response; agents give exact points";

/// Fields of `Settings` (plain), `ViewAids` (`aids.`) and `SnapSettings` (`snap.`).
pub const SETTINGS_FIELDS: &[(&str, MenuBinding)] = &[
    (
        "recent_commands",
        Exempt("the person's command palette history; not part of any document or agent task"),
    ),
    (
        "welcome_hidden",
        Exempt("whether the person asked not to see the welcome tour at start"),
    ),
    (
        "link_brush_size",
        Exempt("how the person likes their brush tools to share a size; agents set sizes directly"),
    ),
    (
        "tour_done",
        Exempt("whether the person has seen the welcome tour"),
    ),
    ("update_reminder", Exempt(UPDATES)),
    ("update_asked_day", Exempt(UPDATES)),
    ("update_checked_day", Exempt(UPDATES)),
    ("aids", Bound(&["settings_set"])),
    ("ui_scale", Exempt(LAYOUT)),
    ("builtin_file_dialog", Exempt(LAYOUT)),
    ("open_dir", Exempt(FOLDERS)),
    ("save_dir", Exempt(FOLDERS)),
    ("last_dir", Exempt(FOLDERS)),
    ("undo_steps", Bound(&["settings_set"])),
    ("recent_count", Exempt(LAYOUT)),
    ("tooltip_delay_ms", Exempt(LAYOUT)),
    ("resampling", Bound(&["settings_set"])),
    ("pen_size", Exempt(PEN)),
    ("pen_flow", Exempt(PEN)),
    ("pen_tilt", Exempt(PEN)),
    ("pen_curve", Exempt(PEN)),
    ("pen_smoothing", Exempt(PEN)),
    (
        "pen_map_hint_hidden",
        Exempt("whether the person dismissed the pen mapping hint"),
    ),
    (
        "pencil_smooth",
        Exempt("how the Pencil evens out a hand-drawn line; agents give exact paths"),
    ),
    ("tools_right", Exempt(LAYOUT)),
    ("panels_left", Exempt(LAYOUT)),
    ("dock_fit", Exempt(LAYOUT)),
    ("panels_card_width", Exempt(LAYOUT)),
    ("toolbars", Exempt(LAYOUT)),
    ("adapter", Exempt(MACHINE)),
    ("power", Exempt(MACHINE)),
    ("thumb_threads", Exempt(MACHINE)),
    ("cpu_threads", Exempt(MACHINE)),
    ("texture_limit_mb", Exempt(MACHINE)),
    ("theme", Bound(&["settings_set"])),
    ("look", Bound(&["settings_set"])),
    ("layout", Exempt(LAYOUT)),
    (
        "ui_text",
        Exempt(
            "how the person's screen draws the interface letters; documents and renders are unchanged",
        ),
    ),
    ("autosave_minutes", Bound(&["settings_set"])),
    ("autosave_paths", Bound(&["autosave_set", "autosave_get"])),
    ("brush_dirs", Exempt(FOLDERS)),
    ("font_dirs", Exempt(FOLDERS)),
    ("agents_enabled", Exempt(AGENTS)),
    ("agents_groups", Exempt(AGENTS)),
    ("agents_dirs", Exempt(AGENTS)),
    ("ai_provider", Exempt(AI)),
    ("ai_endpoints", Exempt(AI)),
    ("ai_models", Exempt(AI)),
    ("ai_vision_models", Exempt(AI)),
    ("plugin_dir", Exempt(FOLDERS)),
    (
        "monitor_profile",
        Exempt("describes the person's screen hardware, not the document"),
    ),
    (
        "use_monitor_profile",
        Exempt("describes the person's screen hardware, not the document"),
    ),
    (
        "plugin_hosts",
        Exempt("network permissions of plugins: only the person grants them"),
    ),
    ("ai_workflows", Exempt(AI)),
    ("ai_size", Exempt(AI)),
    ("aids.rulers", Bound(&["settings_set"])),
    ("aids.guides", Bound(&["settings_set"])),
    ("aids.guides_locked", Bound(&["settings_set"])),
    ("aids.grid", Bound(&["settings_set"])),
    ("aids.baseline_grid", Bound(&["settings_set"])),
    ("aids.pixel_grid", Bound(&["settings_set"])),
    ("aids.grid_size", Bound(&["settings_set"])),
    ("aids.grid_subdiv", Bound(&["settings_set"])),
    ("aids.snap", Bound(&["settings_set"])),
    ("snap.on", Bound(&["settings_set"])),
    ("snap.to_guides", Bound(&["settings_set"])),
    ("snap.to_grid", Bound(&["settings_set"])),
    ("snap.to_layers", Bound(&["settings_set"])),
    ("snap.to_canvas", Bound(&["settings_set"])),
    ("snap.pixels", Bound(&["view_vector_aids"])),
];

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use super::*;

    fn src_dir() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
    }

    fn check_bindings<K: std::fmt::Debug>(what: &str, lines: &[(K, MenuBinding)]) -> usize {
        let names: BTreeSet<&str> = super::super::registry().iter().map(|s| s.name).collect();
        let mut gaps = 0;
        for (k, b) in lines {
            match b {
                Bound(cmds) => {
                    assert!(!cmds.is_empty(), "{what} {k:?}: Bound needs a command");
                    for c in *cmds {
                        assert!(
                            names.contains(c),
                            "{what} {k:?}: registry has no command {c}"
                        );
                    }
                }
                Exempt(why) => assert!(why.len() >= 8, "{what} {k:?}: give a real reason"),
                Gap => gaps += 1,
            }
        }
        gaps
    }

    #[test]
    fn every_tool_has_a_command() {
        let mut seen = BTreeMap::new();
        for (t, _) in TOOL_COMMANDS {
            assert!(seen.insert(t.id(), ()).is_none(), "{t:?} is listed twice");
        }
        let missing: Vec<String> = Tool::ALL
            .iter()
            .filter(|t| !seen.contains_key(&t.id()))
            .map(|t| format!("    (Tool::{t:?}, Gap),"))
            .collect();
        assert!(
            missing.is_empty(),
            "tools with no line in api/uicoverage.rs TOOL_COMMANDS:\n{}",
            missing.join("\n")
        );
        assert_eq!(TOOL_COMMANDS.len(), Tool::ALL.len());
        let gaps = check_bindings("tool", TOOL_COMMANDS);
        assert!(gaps < UI_GAP_LIMIT + 1, "{gaps} tool gaps");
    }

    #[test]
    fn every_panel_has_a_command() {
        let mut seen = BTreeSet::new();
        for (t, _) in TAB_COMMANDS {
            assert!(seen.insert(t.name()), "{t:?} is listed twice");
        }
        for t in Tab::ALL {
            assert!(
                seen.contains(t.name()),
                "panel {t:?} has no line in api/uicoverage.rs TAB_COMMANDS"
            );
        }
        let gaps = check_bindings("panel", TAB_COMMANDS);
        assert!(gaps < UI_GAP_LIMIT + 1, "{gaps} panel gaps");
    }

    /// `file::function` of every function that opens an `egui::Window` or `egui::Modal`.
    fn windows_in_source() -> BTreeSet<String> {
        let mut found = BTreeSet::new();
        let mut stack = vec![src_dir()];
        while let Some(dir) = stack.pop() {
            for e in std::fs::read_dir(&dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    if p.file_name().is_some_and(|n| n != "api") {
                        stack.push(p);
                    }
                    continue;
                }
                if p.extension().is_none_or(|x| x != "rs") {
                    continue;
                }
                let text = std::fs::read_to_string(&p).unwrap();
                let rel = p
                    .strip_prefix(src_dir())
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                // Dialogs in the shared shell open their window through `dialogshell`.
                let shell: &[&str] = if rel == "dialogshell.rs" {
                    &[]
                } else {
                    &[
                        "dialogshell::window(",
                        "dialogshell::window_beside(",
                        "dialogshell::floating(",
                        "dialogshell::modal(",
                    ]
                };
                for pat in ["egui::Window::new(", "egui::Modal::new("]
                    .iter()
                    .chain(shell)
                {
                    let mut from = 0;
                    while let Some(i) = text[from..].find(pat) {
                        let at = from + i;
                        let before = &text[..at];
                        let func = before
                            .rmatch_indices("fn ")
                            .find_map(|(j, _)| {
                                let ok_before = j == 0
                                    || !before.as_bytes()[j - 1].is_ascii_alphanumeric()
                                        && before.as_bytes()[j - 1] != b'_';
                                let name: String = before[j + 3..]
                                    .chars()
                                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                                    .collect();
                                (ok_before && !name.is_empty()).then_some(name)
                            })
                            .unwrap_or_else(|| "?".into());
                        found.insert(format!("{rel}::{func}"));
                        from = at + pat.len();
                    }
                }
            }
        }
        found
    }

    #[test]
    fn every_window_has_a_command() {
        let found = windows_in_source();
        assert!(found.len() >= 40, "the scan found only {found:?}");
        let mut table = BTreeSet::new();
        for (k, _) in WINDOW_COMMANDS {
            assert!(table.insert(*k), "{k} is listed twice");
        }
        let missing: Vec<String> = found
            .iter()
            .filter(|k| !table.contains(k.as_str()))
            .map(|k| format!("    (\"{k}\", Gap),"))
            .collect();
        assert!(
            missing.is_empty(),
            "windows with no line in api/uicoverage.rs WINDOW_COMMANDS:\n{}",
            missing.join("\n")
        );
        let stale: Vec<_> = table.iter().filter(|k| !found.contains(**k)).collect();
        assert!(
            stale.is_empty(),
            "lines for windows that are gone: {stale:?}"
        );
        let gaps = check_bindings("window", WINDOW_COMMANDS);
        assert!(gaps < UI_GAP_LIMIT + 1, "{gaps} window gaps");
    }

    /// Field names of `pub struct <name> {` in settings.rs.
    fn fields_of(text: &str, name: &str) -> Vec<String> {
        let start = text
            .find(&format!("pub struct {name} {{"))
            .unwrap_or_else(|| panic!("no struct {name}"));
        let body = &text[start..];
        let end = body.find("\n}").unwrap();
        body[..end]
            .lines()
            .filter_map(|l| {
                let l = l.trim();
                let rest = l.strip_prefix("pub ")?;
                let (n, _) = rest.split_once(':')?;
                Some(n.trim().to_string())
            })
            .collect()
    }

    #[test]
    fn every_preference_is_settable_by_agents_or_human_only_for_a_reason() {
        let text = std::fs::read_to_string(src_dir().join("settings.rs")).unwrap();
        let mut want: BTreeSet<String> = fields_of(&text, "Settings").into_iter().collect();
        want.extend(
            fields_of(&text, "ViewAids")
                .into_iter()
                .map(|f| format!("aids.{f}")),
        );
        want.extend(
            fields_of(&text, "SnapSettings")
                .into_iter()
                .map(|f| format!("snap.{f}")),
        );
        let mut table = BTreeSet::new();
        for (k, _) in SETTINGS_FIELDS {
            assert!(table.insert(k.to_string()), "{k} is listed twice");
        }
        let missing: Vec<_> = want.difference(&table).collect();
        assert!(
            missing.is_empty(),
            "preferences with no line in api/uicoverage.rs SETTINGS_FIELDS: {missing:?}"
        );
        let stale: Vec<_> = table.difference(&want).collect();
        assert!(
            stale.is_empty(),
            "lines for preferences that are gone: {stale:?}"
        );
        let gaps = check_bindings("preference", SETTINGS_FIELDS);
        assert!(gaps < UI_GAP_LIMIT + 1, "{gaps} preference gaps");
    }
}
