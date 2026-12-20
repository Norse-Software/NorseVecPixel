//! Which menu item can an agent do. The test scans the menu code for every label and requires
//! each one to be in `MENU_ITEMS`: either bound to registry commands, exempt with a reason, or
//! a GAP (it should have a command and does not). The number of gaps may only go down.

/// What an agent can do about a menu item.
pub enum MenuBinding {
    /// The registry commands that do the same.
    Bound(&'static [&'static str]),
    /// Not meant for agents (the reason is the text).
    Exempt(&'static str),
    /// Should have a command and has none yet.
    #[allow(dead_code)]
    Gap,
}

#[allow(unused_imports)]
use MenuBinding::{Bound, Exempt, Gap};

/// How many items are gaps.
pub const MENU_GAP_LIMIT: usize = 0;

/// (menu label without shortcut hint, binding). Labels as in the menus, `...` written as `…`.
pub const MENU_ITEMS: &[(&str, MenuBinding)] = &[
    (
        "(none)",
        Exempt("placeholder shown when the recent-files list is empty"),
    ),
    ("16 bits", Bound(&["doc_set_depth"])),
    ("32 bits (HDR, floating point)", Bound(&["doc_set_depth"])),
    ("8 bits", Bound(&["doc_set_depth"])),
    (
        "AI Image…",
        Bound(&[
            "ai_generate_image",
            "ai_describe",
            "ai_remove_background",
            "ai_edit",
        ]),
    ),
    (
        "About Norse Vecpixel…",
        Exempt("shows the licence and version window"),
    ),
    (
        "Check for Updates…",
        Exempt(
            "network action for a person, not for agents: asks GitHub for a release and installs only after a click",
        ),
    ),
    ("Actual Size", Bound(&["view_zoom"])),
    (
        "Report a Problem…",
        Exempt(
            "shows a problem report for a person to read, edit and copy into an issue; nothing is sent",
        ),
    ),
    (
        "Request a Feature…",
        Exempt("shows a request for a person to read, edit and copy into an issue"),
    ),
    ("Crop to Aspect Ratio…", Bound(&["doc_crop_ratio"])),
    ("Duplicate Artboard", Bound(&["artboard_duplicate"])),
    ("Lock All Layers", Bound(&["layer_lock_all"])),
    ("Unlock All Layers", Bound(&["layer_lock_all"])),
    ("Zoom to Selection", Bound(&["view_zoom_to"])),
    ("Zoom to Layer", Bound(&["view_zoom_to"])),
    ("Add Guide…", Bound(&["guide_add"])),
    ("Refine Edge…", Bound(&["selection_refine"])),
    ("Select and Mask…", Bound(&["selection_select_and_mask"])),
    (
        "Transform Selection",
        Bound(&["selection_transform", "selection_move"]),
    ),
    ("Save Selection", Bound(&["channel_add"])),
    ("Load Selection", Bound(&["channel_load"])),
    (
        "No saved selections",
        Exempt("a disabled placeholder row of the Load Selection submenu"),
    ),
    ("Border Selection…", Bound(&["selection_border"])),
    ("Colour Range…", Bound(&["selection_colour_range"])),
    ("Select by Tone…", Bound(&["selection_by_tone"])),
    (
        "Selection from",
        Exempt("submenu: its items are listed below"),
    ),
    ("Layer Opacity", Bound(&["selection_from_layer"])),
    ("Layer Mask", Bound(&["selection_from_layer_mask"])),
    ("Shape Outline", Bound(&["selection_from_shape"])),
    (
        "Make Shape from Selection",
        Bound(&["shape_from_selection"]),
    ),
    (
        "Quick Mask Mode",
        Bound(&["quick_mask", "quick_mask_stroke"]),
    ),
    (
        "Quick Mask Shows Protected Areas",
        Bound(&["quick_mask_options"]),
    ),
    ("Add Mask from Selection", Bound(&["mask_add"])),
    ("Add Mask: Hide All", Bound(&["mask_add"])),
    ("Add Mask: Reveal All", Bound(&["mask_add"])),
    ("Add Selection to Index", Bound(&["index_add_term"])),
    ("Add Snapshot", Bound(&["snapshot_add"])),
    ("Align", Bound(&["layer_arrange"])),
    ("Always", Bound(&["settings_set"])),
    ("Apply Mask", Bound(&["mask_apply"])),
    ("Apply Transform", Bound(&["layer_apply_transform"])),
    ("Free Transform", Bound(&["transform_free"])),
    ("Transform Again", Bound(&["transform_again"])),
    ("Distort", Bound(&["transform_free"])),
    ("Perspective", Bound(&["transform_free"])),
    ("Warp", Bound(&["transform_free"])),
    ("Automatic (zoomed in far)", Bound(&["settings_set"])),
    (
        "Batch Process…",
        Exempt(
            "runs a macro over a folder the person picks; agents call file_open and macro_play per file",
        ),
    ),
    ("Bits per Channel", Bound(&["doc_set_depth"])),
    (
        "Blend Options…",
        Bound(&["layer_set_fill_opacity", "layer_set_blend_if"]),
    ),
    (
        "Built-in dialog",
        Exempt("chooses which file dialog the person sees"),
    ),
    ("Clear Guides", Bound(&["guide_clear"])),
    ("Clear Selection Contents", Bound(&["selection_fill"])),
    (
        "Clear list",
        Exempt("empties the person's recent-files list"),
    ),
    ("Close", Bound(&["file_close"])),
    ("Colour Mode…", Bound(&["doc_set_colour"])),
    ("Colour Tag", Bound(&["layer_set_tag"])),
    ("Combine Shapes", Bound(&["shape_combine"])),
    (
        "Pathfinder",
        Exempt("submenu: its items are listed under MENU_LISTS"),
    ),
    ("Release Compound Path", Bound(&["shape_release_compound"])),
    ("Contour…", Bound(&["shape_contour"])),
    ("Convert Text to Shape", Bound(&["layer_text_to_shape"])),
    ("Convert to Curves", Bound(&["layer_text_to_shape"])),
    ("Copy", Bound(&["layer_copy"])),
    ("Create Clipping Mask", Bound(&["layer_set_clipped"])),
    ("Create Compound", Bound(&["shape_combine"])),
    ("Release Compound", Bound(&["shape_release_compound"])),
    ("Expand Appearance", Bound(&["shape_expand_appearance"])),
    ("Simplify", Bound(&["shape_simplify", "shape_path_op"])),
    ("Offset Path", Bound(&["shape_offset", "shape_path_op"])),
    ("Average Nodes", Bound(&["shape_average_nodes"])),
    ("Blend…", Bound(&["shape_blend"])),
    ("Repeat", Bound(&["shape_repeat"])),
    ("Linear…", Bound(&["shape_repeat"])),
    ("Radial…", Bound(&["shape_repeat"])),
    ("Grid…", Bound(&["shape_repeat"])),
    ("Along Path…", Bound(&["shape_repeat"])),
    ("Arrange Along Path…", Bound(&["shape_arrange_along_path"])),
    ("Select Similar Layers", Bound(&["layer_select_similar"])),
    (
        "Same Name (without number)",
        Bound(&["layer_select_similar"]),
    ),
    ("Same First Word", Bound(&["layer_select_similar"])),
    ("Same Fill Colour", Bound(&["layer_select_similar"])),
    ("Same Kind", Bound(&["layer_select_similar"])),
    ("Round corners", Bound(&["shape_offset"])),
    ("Sharp corners", Bound(&["shape_offset"])),
    ("Bevelled corners", Bound(&["shape_offset"])),
    ("Copy of Open Path to One Side", Bound(&["shape_offset"])),
    ("Both Axes", Bound(&["shape_average_nodes"])),
    ("Horizontal", Bound(&["shape_average_nodes"])),
    ("Vertical", Bound(&["shape_average_nodes"])),
    ("Light", Bound(&["shape_simplify"])),
    ("Medium", Bound(&["shape_simplify"])),
    ("Strong", Bound(&["shape_simplify"])),
    ("Create Symbol", Bound(&["symbol_create"])),
    ("Crop to Selection", Bound(&["doc_crop"])),
    (
        "Customize Toolbar…",
        Exempt("the person's tool layout and shortcuts"),
    ),
    ("Cut", Bound(&["layer_copy"])),
    ("Delete Layer", Bound(&["layer_delete"])),
    ("Delete Mask", Bound(&["mask_remove"])),
    ("Deselect", Bound(&["selection_none"])),
    ("Detach from Symbol", Bound(&["symbol_detach"])),
    ("Disable Mask", Bound(&["mask_set_enabled"])),
    ("Distribute Horizontally", Bound(&["layer_arrange"])),
    ("Distribute Vertically", Bound(&["layer_arrange"])),
    (
        "Document",
        Exempt("menu heading; its items are listed on their own"),
    ),
    ("Document Info…", Bound(&["doc_set_info"])),
    (
        "Data Merge…",
        Bound(&["data_merge_load", "data_merge_preview", "data_merge_export"]),
    ),
    ("Preflight…", Bound(&["doc_preflight"])),
    ("Package…", Bound(&["package_create"])),
    ("Re-develop RAW…", Bound(&["raw_develop"])),
    ("Duplicate Layer", Bound(&["layer_duplicate"])),
    (
        "Edit",
        Exempt("menu heading; its items are listed on their own"),
    ),
    (
        "Edit Symbol",
        Exempt(
            "symbol edit mode is interactive; change the master's layers and call symbol_update",
        ),
    ),
    ("Enable Mask", Bound(&["mask_set_enabled"])),
    ("Expand Stroke", Bound(&["shape_path_op"])),
    ("Export Artboards…", Bound(&["file_export_artboards"])),
    ("Export PDF…", Bound(&["file_export"])),
    ("Export Lottie…", Bound(&["lottie_export"])),
    ("Import Lottie…", Bound(&["lottie_import"])),
    ("Export…", Bound(&["file_export"])),
    ("Feather Selection…", Bound(&["selection_modify"])),
    (
        "File",
        Exempt("menu heading; its items are listed on their own"),
    ),
    (
        "File Dialogs",
        Exempt("chooses which file dialog the person sees"),
    ),
    ("Fill Layer…", Bound(&["fill_set"])),
    ("Fill Selection", Bound(&["selection_fill"])),
    ("Filters", Bound(&["filter_apply", "plugin_run"])),
    ("Flatten", Bound(&["doc_flatten"])),
    ("Flip Horizontal", Bound(&["layer_transform_op"])),
    ("Flip Image Horizontally", Bound(&["doc_flip"])),
    ("Flip Image Vertically", Bound(&["doc_flip"])),
    ("Flip Vertical", Bound(&["layer_transform_op"])),
    ("Font Manager…", Bound(&["font_list", "text_replace_font"])),
    ("Footnote Area Off", Bound(&["footnote_area_set"])),
    ("Gamut Warning", Bound(&["doc_set_colour"])),
    ("Outline Mode", Bound(&["view_vector_aids"])),
    ("Pixel Preview", Bound(&["view_vector_aids"])),
    ("Isolate Group", Bound(&["view_vector_aids"])),
    ("Exit Isolation", Bound(&["view_vector_aids"])),
    ("To whole pixels", Bound(&["view_vector_aids"])),
    ("Gradient", Bound(&["layer_add_fill"])),
    ("Grid", Bound(&["settings_set"])),
    ("Group Selection", Bound(&["layer_group"])),
    ("Grow Selection…", Bound(&["selection_modify"])),
    ("Guides and Rulers", Bound(&["settings_set"])),
    (
        "Help",
        Exempt("menu heading; its items are listed on their own"),
    ),
    (
        "Hide Mask View",
        Exempt("view only: shows the mask as grey on the canvas"),
    ),
    ("Index Settings…", Bound(&["index_update"])),
    (
        "Input Monitor…",
        Exempt("diagnostic window for pointer and pen events"),
    ),
    ("Insert Index", Bound(&["index_insert"])),
    ("Insert Table of Contents", Bound(&["toc_insert"])),
    (
        "Interface Scale",
        Exempt("interface layout or look, not the document"),
    ),
    ("Invert Mask", Bound(&["mask_invert"])),
    ("Invert Selection", Bound(&["selection_invert"])),
    ("Keyboard Shortcuts…", Exempt("the person's shortcut map")),
    (
        "Layer",
        Exempt("menu heading; its items are listed on their own"),
    ),
    (
        "Recolour Artwork…",
        Bound(&["recolour", "recolour_colours"]),
    ),
    (
        "Layer Comps…",
        Bound(&["comp_add", "comp_apply", "comp_update", "comp_delete"]),
    ),
    ("Layer Effects…", Bound(&["layer_set_effect"])),
    ("Lock", Bound(&["layer_set_locked"])),
    ("Lock Guides", Bound(&["settings_set"])),
    ("Macros…", Bound(&["macro_list", "macro_play"])),
    ("Make Footnote Area", Bound(&["footnote_area_set"])),
    (
        "Manage Plugins…",
        Exempt(
            "plugin folder and permissions belong to the person; plugin_list shows what is loaded",
        ),
    ),
    (
        "Scripts…",
        Bound(&["script_run", "script_check", "script_list", "script_save"]),
    ),
    ("Group Mode", Bound(&["layer_set_group_mode"])),
    ("Merge Down", Bound(&["layer_merge"])),
    ("Merge Selected", Bound(&["layer_merge"])),
    ("Merge Visible", Bound(&["layer_merge"])),
    (
        "Merge Pictures",
        Bound(&[
            "merge_hdr",
            "merge_focus_stack",
            "merge_image_stack",
            "merge_panorama",
            "layer_auto_align",
        ]),
    ),
    ("HDR Merge…", Bound(&["merge_hdr"])),
    ("Focus Stack…", Bound(&["merge_focus_stack"])),
    ("Image Stack…", Bound(&["merge_image_stack"])),
    ("Panorama…", Bound(&["merge_panorama"])),
    ("Auto-Align Layers…", Bound(&["layer_auto_align"])),
    (
        "Frequency Separation",
        Bound(&["layer_frequency_separation"]),
    ),
    ("Separate", Bound(&["layer_frequency_separation"])),
    ("Never", Bound(&["settings_set"])),
    ("New", Bound(&["doc_new"])),
    ("New Adjustment Layer", Bound(&["adjustment_add"])),
    ("New Fill Layer", Bound(&["layer_add_fill"])),
    ("New Group", Bound(&["layer_add_group"])),
    ("New Live Filter Layer", Bound(&["filter_add"])),
    ("New Mask", Bound(&["mask_add"])),
    ("New Pixel Layer", Bound(&["layer_add_pixel"])),
    ("New Shape…", Bound(&["shape_add"])),
    (
        "No plugin commands",
        Exempt("placeholder shown when no plugin has commands"),
    ),
    (
        "No plugin filters (see Window > Plugins)",
        Exempt("placeholder shown when no plugin has filters"),
    ),
    ("No tag", Bound(&["layer_set_tag"])),
    (
        "Open Example",
        Exempt("the examples are plain files in examples/effects; file_open opens them"),
    ),
    (
        "Open Recent",
        Exempt("the person's recent-files list; file_open opens any allowed file"),
    ),
    ("Open…", Bound(&["file_open"])),
    (
        "Copy vector layers as SVG",
        Exempt("a clipboard preference of the person; agents never use the system clipboard"),
    ),
    (
        "Copy Meme",
        Exempt(
            "writes the user's system clipboard, which agents may not do; meme_export writes a file",
        ),
    ),
    ("Paste", Bound(&["layer_paste"])),
    (
        "Paste as New Document",
        Exempt("reads the user's system clipboard, which agents may not do"),
    ),
    ("Pattern", Bound(&["layer_add_fill"])),
    (
        "Pixel",
        Exempt("menu heading; its items are listed on their own"),
    ),
    ("Pixel Grid", Bound(&["settings_set"])),
    ("Place Image…", Bound(&["file_place"])),
    ("Pour Text into Selected Shape", Bound(&["text_fit_shape"])),
    (
        "Plugins",
        Exempt("menu heading; its items are listed on their own"),
    ),
    (
        "Plugins…",
        Exempt(
            "plugin folder and permissions belong to the person; plugin_list shows what is loaded",
        ),
    ),
    ("Preferences…", Bound(&["settings_set"])),
    (
        "Meme…",
        Bound(&[
            "meme_templates",
            "meme_make",
            "meme_caption_set",
            "meme_style_set",
            "meme_template_save",
        ]),
    ),
    (
        "Print…",
        Exempt("sends paper to the person's printer; agents export a PDF instead"),
    ),
    ("Proof Colours", Bound(&["doc_set_colour"])),
    ("View Transform", Bound(&["view_transform_set"])),
    (
        "Quit",
        Exempt("an agent must not close the program the person is using"),
    ),
    ("Rasterise Picture Frame", Bound(&["layer_rasterise"])),
    ("Rasterise Shape", Bound(&["layer_rasterise"])),
    ("Rasterise Table", Bound(&["layer_rasterise"])),
    ("Rasterise Text", Bound(&["layer_rasterise"])),
    ("Redo", Bound(&["history_redo"])),
    (
        "Render Queue…",
        Bound(&[
            "render_queue_add",
            "render_queue_list",
            "render_queue_cancel",
        ]),
    ),
    ("Release Clipping Mask", Bound(&["layer_set_clipped"])),
    ("Rename Layer…", Bound(&["layer_rename"])),
    ("Arrange", Exempt("submenu: its items are listed below")),
    ("Bring to Front", Bound(&["layer_move"])),
    ("Bring Forward", Bound(&["layer_move"])),
    ("Send Backward", Bound(&["layer_move"])),
    ("Send to Back", Bound(&["layer_move"])),
    (
        "Reset Panel Layout",
        Exempt("interface layout or look, not the document"),
    ),
    ("Reset Rotation", Bound(&["view_rotate"])),
    ("Reset Transform", Bound(&["layer_transform_op"])),
    ("Resize Image…", Bound(&["doc_resize"])),
    (
        "Resources…",
        Exempt("overview window; doc_describe and layer_describe list the same facts"),
    ),
    ("Rotate 180°", Bound(&["layer_transform"])),
    ("Rotate 90° Clockwise", Bound(&["layer_transform"])),
    ("Rotate 90° Counter-clockwise", Bound(&["layer_transform"])),
    ("Rotate Clockwise 15°", Bound(&["view_rotate"])),
    ("Rotate Counter-clockwise 15°", Bound(&["view_rotate"])),
    ("Rulers in", Bound(&["settings_set"])),
    ("Rulers in every persona", Bound(&["settings_set"])),
    ("Save", Bound(&["file_save"])),
    ("Save As…", Bound(&["file_save"])),
    ("Select All", Bound(&["selection_all"])),
    ("Select All Layers", Bound(&["layer_select"])),
    ("Show Baseline Grid", Bound(&["settings_set"])),
    ("Show Grid", Bound(&["settings_set"])),
    ("Show Guides", Bound(&["settings_set"])),
    ("Shrink Selection…", Bound(&["selection_modify"])),
    ("Snapping", Bound(&["settings_set"])),
    (
        "Snapshots…",
        Bound(&[
            "snapshot_list",
            "snapshot_add",
            "snapshot_restore",
            "snapshot_rename",
            "snapshot_delete",
        ]),
    ),
    ("Solid Colour", Bound(&["layer_add_fill"])),
    ("Stamp Visible", Bound(&["layer_merge"])),
    (
        "System dialog",
        Exempt("chooses which file dialog the person sees"),
    ),
    ("Table of Contents Settings…", Bound(&["toc_update"])),
    (
        "Text",
        Exempt("menu heading; its items are listed on their own"),
    ),
    (
        "Text on Path…",
        Bound(&["text_attach_path", "text_detach_path", "text_fit_shape"]),
    ),
    (
        "Run Text Along Selected Shape",
        Bound(&["text_attach_path"]),
    ),
    ("To grid (while it is shown)", Bound(&["settings_set"])),
    ("To guides", Bound(&["settings_set"])),
    ("To other layers", Bound(&["settings_set"])),
    ("To page edges and centre", Bound(&["settings_set"])),
    ("To equal spacing", Bound(&["settings_set"])),
    (
        "Toggle UI",
        Exempt("interface layout or look, not the document"),
    ),
    ("Transform", Bound(&["layer_transform"])),
    ("Undo", Bound(&["history_undo"])),
    ("Ungroup", Bound(&["layer_ungroup"])),
    ("Update Footnotes", Bound(&["footnotes_update"])),
    ("Update Index", Bound(&["index_update"])),
    ("Update Table of Contents", Bound(&["toc_update"])),
    (
        "Vector",
        Exempt("menu heading; its items are listed on their own"),
    ),
    (
        "View",
        Exempt("menu heading; its items are listed on their own"),
    ),
    (
        "Command Palette…",
        Exempt("a search box for people; agents call the registry commands directly"),
    ),
    ("Help Topics…", Bound(&["help_search"])),
    (
        "Welcome Tour…",
        Exempt("a first-start card sequence for people"),
    ),
    ("Workspaces", Exempt("submenu: its items are listed below")),
    ("Save Current Layout…", Bound(&["workspace_save"])),
    (
        "Manage Workspaces…",
        Bound(&["workspace_list", "workspace_delete", "workspace_load"]),
    ),
    ("Reset to Default", Bound(&["workspace_reset"])),
    (
        "View Mask",
        Exempt("view only: shows the mask as grey on the canvas"),
    ),
    (
        "Window",
        Exempt("menu heading; its items are listed on their own"),
    ),
    ("Zoom In", Bound(&["view_zoom"])),
    ("Zoom to Whole Pixels", Bound(&["view_zoom_whole_pixels"])),
    ("Zoom Out", Bound(&["view_zoom"])),
    ("Zoom to Fit", Bound(&["view_fit"])),
];

/// Menu items made from a list in code (so the scan cannot see their labels), and what they do.
pub const MENU_LISTS: &[(&str, MenuBinding)] = &[
    (
        "Align: Left, Centre, Right, Top, Middle, Bottom",
        Bound(&["layer_arrange"]),
    ),
    (
        "Combine Shapes: Union, Subtract, Intersect, Exclude, Compound path",
        Bound(&["shape_combine"]),
    ),
    (
        "Pathfinder: Divide, Trim, Merge, Crop, Outline, Minus Back",
        Bound(&["shape_pathfinder", "shape_regions", "shape_builder"]),
    ),
    (
        "New Adjustment Layer: one item per adjustment kind",
        Bound(&["adjustment_kinds", "adjustment_add"]),
    ),
    (
        "New Live Filter Layer and Pixel > Filters: one item per filter kind",
        Bound(&["filter_kinds", "filter_add", "filter_apply"]),
    ),
    ("Colour Tag: one item per colour", Bound(&["layer_set_tag"])),
    (
        "Pixel > Filters: plugin filters",
        Bound(&["plugin_list", "plugin_run"]),
    ),
    (
        "Plugins > <plugin> > <command>",
        Bound(&["plugin_list", "plugin_run"]),
    ),
    (
        "Open Recent > <file>",
        Exempt("the person's recent-files list; file_open opens any allowed file"),
    ),
    (
        "Window > <panel>",
        Exempt("shows or hides a panel of the interface"),
    ),
    (
        "Interface Scale > <percent>",
        Exempt("interface size, not the document"),
    ),
    (
        "Rulers in every persona > <persona>",
        Exempt("display aid kept in the person's preferences"),
    ),
];

/// Every menu label found in the menu code (for the command palette's tests).
#[cfg(test)]
pub(crate) fn all_menu_labels() -> std::collections::BTreeSet<String> {
    tests::collect_labels()
}

/// The labels listed in `MENU_ITEMS`.
#[cfg(test)]
pub(crate) fn menu_item_labels() -> Vec<&'static str> {
    MENU_ITEMS.iter().map(|(l, _)| *l).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn collect_labels() -> BTreeSet<String> {
        let mut found = BTreeSet::new();
        for s in menu_sources() {
            found.extend(labels_in(&s));
        }
        found
    }

    use std::collections::{BTreeMap, BTreeSet};

    /// Cuts a menu label down to what identifies it: no `{}` placeholders, no shortcut hint
    /// (four spaces), `...` as `…`.
    fn clean(label: &str) -> String {
        let l = label.replace("...", "…");
        let l = l.split('{').next().unwrap_or("");
        let l = l.split("    ").next().unwrap_or("");
        l.trim().to_string()
    }

    /// The string literals inside the balanced parentheses that start at byte `open` (the
    /// `(`); with `first_only` just the first one.
    fn literals(src: &str, open: usize, first_only: bool) -> Vec<String> {
        let b = src.as_bytes();
        let mut depth = 0usize;
        let mut i = open;
        let mut out = Vec::new();
        while i < b.len() {
            match b[i] {
                b'(' => depth += 1,
                b')' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return out;
                    }
                }
                b'"' => {
                    let start = i + 1;
                    let mut j = start;
                    while j < b.len() && b[j] != b'"' {
                        if b[j] == b'\\' {
                            j += 1;
                        }
                        j += 1;
                    }
                    let end = j.min(b.len());
                    out.push(String::from_utf8_lossy(&b[start..end]).replace("\\\"", "\""));
                    if first_only {
                        return out;
                    }
                    i = j;
                }
                _ => {}
            }
            i += 1;
        }
        out
    }

    /// Every menu label in a piece of source.
    fn labels_in(src: &str) -> BTreeSet<String> {
        let mut found = BTreeSet::new();
        let markers: &[(&str, bool)] = &[
            ("Button::new(", false),
            ("item(", false),
            ("Button::selectable(", false),
            (".button(", false),
            (".checkbox(", false),
            (".selectable_label(", false),
            (".radio_value(", false),
            (".radio(", false),
            ("menu_button(", true),
            ("top_menu(", true),
        ];
        for (m, first_only) in markers {
            let mut from = 0;
            while let Some(p) = src[from..].find(m) {
                let open = from + p + m.len() - 1;
                for l in literals(src, open, *first_only) {
                    let c = clean(&l);
                    if !c.is_empty() {
                        found.insert(c);
                    }
                }
                from = open + 1;
            }
        }
        // Items listed as tuples: `("Label", ..)`, `(format!("Label{}", ..), ..)` and
        // `(Depth::U8, "Label", ..)`. A `(` right behind a name is a call, not a tuple.
        let b = src.as_bytes();
        for (i, &c) in b.iter().enumerate() {
            if c != b'(' {
                continue;
            }
            let before = if i == 0 { b' ' } else { b[i - 1] };
            if before.is_ascii_alphanumeric() || before == b'_' || before == b'!' || before == b':'
            {
                continue;
            }
            let trimmed = src[i + 1..].trim_start();
            let at = src.len() - trimmed.len();
            let label = if trimmed.starts_with('"') {
                literals(src, at - 1, true).into_iter().next()
            } else if let Some(args) = trimmed.strip_prefix("format!(")
                && args.trim_start().starts_with('"')
            {
                // Also when rustfmt put the format string on a line of its own.
                literals(src, at + "format!".len(), true).into_iter().next()
            } else if let Some(path_end) = trimmed.find(", \"") {
                let path = &trimmed[..path_end];
                if path.len() < 40 && path.contains("::") && !path.contains(['(', '"', ' ']) {
                    literals(src, at + path_end + 1, true).into_iter().next()
                } else {
                    None
                }
            } else {
                None
            };
            if let Some(l) = label {
                let c = clean(&l);
                if !c.is_empty() {
                    found.insert(c);
                }
            }
        }
        found
    }

    fn read(rel: &str) -> String {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src")
            .join(rel);
        std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
    }

    /// The text of the files and functions that build menu items.
    fn menu_sources() -> Vec<String> {
        let menus = read("menus.rs");
        let end = menus.find("pub fn persona_bar").unwrap();
        let plugins = read("pluginsui.rs");
        let start = plugins.find("pub fn filter_menu").unwrap();
        let from_plugins = &plugins[start..];
        let end2 = from_plugins
            .find("pub fn plugins_menu")
            .and_then(|p| from_plugins[p..].find("\n}\n").map(|e| p + e))
            .unwrap();
        vec![menus[..end].to_string(), from_plugins[..end2].to_string()]
    }

    #[test]
    fn the_scan_finds_labels_written_the_usual_ways() {
        let src = r#"
            ui.add_enabled(x, Button::new(format!("Save{}", hint))).clicked();
            ui.menu_button("Edit", |ui| { ui.button("Undo    Ctrl+Z"); ui.weak("not a label"); });
            for (label, kind) in [
                ("Feather Selection...", K::A),
                (format!("Zoom In{}", h), V::In),
            ] {}
            ui.add(Button::new(if on { "Footnote Area Off" } else { "Make Footnote Area" }));
            for (d, label) in [(nvp_core::Depth::U8, "8 bits")] {}
            ui.checkbox(&mut a.grid, format!("Show Grid{}", h));
            ui.label("Spacing");
        "#;
        let found = labels_in(src);
        for want in [
            "Save",
            "Edit",
            "Undo",
            "Feather Selection…",
            "Zoom In",
            "Footnote Area Off",
            "Make Footnote Area",
            "8 bits",
            "Show Grid",
        ] {
            assert!(found.contains(want), "{want} not found in {found:?}");
        }
        assert!(!found.contains("not a label") && !found.contains("Spacing"));
    }

    /// A menu shows only what works: no row that is greyed out for good ("not built"). Rows
    /// that are greyed out only for a moment (an empty list, nothing selected) are fine.
    #[test]
    fn no_menu_row_is_a_placeholder_for_a_feature_that_is_not_built() {
        let src = menu_sources().join("\n");
        assert!(
            !src.contains("fn stubs("),
            "menus.rs still has a stubs() helper"
        );
        for (l, b) in MENU_ITEMS {
            if let Exempt(why) = b {
                assert!(
                    !why.contains("not built"),
                    "{l}: a menu line for a feature that is not built"
                );
            }
        }
        for gone in [
            "Setup",
            "Image Trace…",
            "Pixel Selection",
            "Rasterize",
            "Inpaint",
            "Benchmark",
            "Geometry",
        ] {
            assert!(
                !collect_labels().contains(gone),
                "{gone} is still a menu row"
            );
        }
    }

    /// No panel or bar promises later work in a string the person sees.
    #[test]
    fn no_interface_text_says_a_feature_is_not_there_yet() {
        let needles = [
            concat!("not available ", "yet"),
            concat!("not built ", "yet"),
            concat!("Coming ", "soon"),
        ];
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut stack = vec![dir];
        let mut found = Vec::new();
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).expect("src folder").flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    let text = std::fs::read_to_string(&p).expect("source");
                    for (i, line) in text.lines().enumerate() {
                        if needles.iter().any(|n| line.contains(n)) {
                            found.push(format!("{}:{}", p.display(), i + 1));
                        }
                    }
                }
            }
        }
        assert!(found.is_empty(), "unfinished-feature text: {found:#?}");
    }

    #[test]
    fn every_menu_item_is_bound_exempt_or_a_known_gap() {
        let mut found = BTreeSet::new();
        for s in menu_sources() {
            found.extend(labels_in(&s));
        }
        let mut table: BTreeMap<&str, &MenuBinding> = BTreeMap::new();
        for (l, b) in MENU_ITEMS {
            assert!(table.insert(l, b).is_none(), "{l} is listed twice");
        }
        let missing: Vec<_> = found
            .iter()
            .filter(|l| !table.contains_key(l.as_str()))
            .collect();
        assert!(
            missing.is_empty(),
            "menu items with no line in api/menucoverage.rs:\n{}",
            missing
                .iter()
                .map(|l| format!("    (\"{l}\", Gap),"))
                .collect::<Vec<_>>()
                .join("\n")
        );
        // A line may also name an item whose label the scan misses (it is chosen with `if`);
        // it must at least still be written in the menu code.
        let all_text = menu_sources().join("\n").replace("...", "…");
        let stale: Vec<_> = table
            .keys()
            .filter(|l| !found.contains(**l) && !all_text.contains(**l))
            .collect();
        assert!(
            stale.is_empty(),
            "lines for menu items that are gone: {stale:?}"
        );
        let names: BTreeSet<&str> = super::super::registry().iter().map(|s| s.name).collect();
        for (l, b) in MENU_ITEMS {
            match b {
                Bound(cmds) => {
                    assert!(!cmds.is_empty(), "{l}: Bound needs a command");
                    for c in *cmds {
                        assert!(names.contains(c), "{l}: registry has no command {c}");
                    }
                }
                Exempt(why) => assert!(why.len() >= 8, "{l}: give a real reason"),
                Gap => {}
            }
        }
        for (l, b) in MENU_LISTS {
            if let Bound(cmds) = b {
                for c in *cmds {
                    assert!(names.contains(c), "{l}: registry has no command {c}");
                }
            }
        }
        let gaps = MENU_ITEMS.iter().filter(|(_, b)| matches!(b, Gap)).count();
        assert!(
            gaps < MENU_GAP_LIMIT + 1,
            "{gaps} menu gaps, at most {MENU_GAP_LIMIT} allowed: bind or exempt the new item"
        );
    }
}
