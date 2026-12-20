//! Which `nvp_core::Command` is reachable through the registry. The test at the bottom scans
//! the source for every command type, so a new command without a line here fails. A line is
//! either the registry commands that run it, or a GAP (no command yet): the number of gaps may
//! only go down.

/// (command type, registry commands). An empty list is a gap.
pub const BINDINGS: &[(&str, &[&str])] = &[
    ("AddAdjustmentLayer", &["adjustment_add"]),
    ("AddFillLayer", &["layer_add_fill"]),
    ("AddFilterLayer", &["filter_add"]),
    ("AddImageFrame", &["frame_add"]),
    ("AddSmartLayer", &["smart_convert", "smart_place"]),
    ("AddLayer", &["layer_add_pixel", "layer_add_group"]),
    ("AddTable", &["table_add"]),
    ("AddTextLayer", &["text_add"]),
    ("AddVectorLayer", &["shape_add", "layer_add_svg"]),
    ("ApplyMask", &["mask_apply"]),
    ("BakeTransform", &["layer_apply_transform"]),
    ("BakeWarp", &["warp_apply"]),
    ("Batch", &["tx_begin", "tx_commit"]),
    // Made by brush strokes on a layer whose pixels do not reach where the stroke goes.
    ("ExtendLayer", &["paint_stroke"]),
    ("CombineShapes", &["shape_combine"]),
    ("ConvertDepth", &["doc_set_depth"]),
    ("CropCanvas", &["doc_crop"]),
    ("DeleteSymbol", &["symbol_delete"]),
    ("DetachInstance", &["symbol_detach"]),
    ("DuplicateLayer", &["layer_duplicate"]),
    ("GroupLayers", &["layer_group"]),
    ("GrowCanvas", &["artboard_add"]),
    ("MakeSymbol", &["symbol_create"]),
    // Made by SVG import when `<symbol>` uses become symbol instances.
    ("AdoptSymbol", &["file_open", "layer_add_svg"]),
    ("MaskStroke", &["mask_fill_rect"]),
    ("MoveLayer", &["layer_move"]),
    (
        "PaintStroke",
        &[
            "paint_stroke",
            "paint_flood",
            "paint_retouch",
            "paint_liquify",
            "paint_spot_heal",
            "paint_patch",
        ],
    ),
    ("PasteLayers", &["layer_paste"]),
    ("PlaceImage", &["file_place", "layer_add_picture"]),
    ("PlaceInstance", &["symbol_place"]),
    (
        "ReframeStories",
        &["text_link", "text_link_new", "text_unlink"],
    ),
    ("RemoveLayer", &["layer_delete"]),
    ("RenameLayer", &["layer_rename"]),
    ("RasteriseSmart", &["smart_rasterise"]),
    ("RenameSymbol", &["symbol_rename"]),
    (
        "ReplaceDocument",
        &["doc_flatten", "doc_resize", "doc_flip"],
    ),
    ("RestoreSnapshot", &["snapshot_restore"]),
    ("SetAdjustment", &["adjustment_set"]),
    ("SetArtboards", &["artboard_set", "artboard_delete"]),
    (
        "SetAnim",
        &["anim_set", "anim_key_delete", "anim_setup_set"],
    ),
    ("SetBlendIf", &["layer_set_blend_if"]),
    ("SetBlendMode", &["layer_set_blend"]),
    ("SetClipped", &["layer_set_clipped"]),
    ("SetColour", &["doc_set_colour"]),
    ("SetWorkingSpace", &["doc_set_working_space"]),
    ("SetEffects", &["layer_set_effect"]),
    (
        "SetExportSetup",
        &[
            "export_preset_add",
            "export_slice_add",
            "export_remove",
            "export_use",
        ],
    ),
    ("SetFacing", &["doc_set_facing"]),
    ("SetFill", &["fill_set"]),
    ("SetFillOpacity", &["layer_set_fill_opacity"]),
    ("SetFilter", &["filter_set", "filter_apply"]),
    ("SetGuides", &["guide_add", "guide_clear"]),
    ("SetImageFrame", &["frame_set", "frame_set_picture"]),
    ("SetInfo", &["doc_set_info"]),
    ("SetLocked", &["layer_set_locked"]),
    ("SetMask", &["mask_add", "mask_remove", "mask_invert"]),
    ("SetMaskEnabled", &["mask_set_enabled"]),
    ("SetOpacity", &["layer_set_opacity"]),
    (
        "SetSelection",
        &[
            "selection_all",
            "selection_none",
            "selection_invert",
            "selection_rect",
            "selection_move",
            "selection_transform",
        ],
    ),
    ("SetSmart", &["smart_replace"]),
    ("SetStyles", &["style_add", "style_set_typography"]),
    ("SetTable", &["table_set", "table_set_cell", "table_edit"]),
    ("SetTag", &["layer_set_tag"]),
    (
        "SetPuppet",
        &[
            "puppet_add",
            "puppet_remove",
            "puppet_pin_add",
            "puppet_pin_move",
            "puppet_pin_set",
            "puppet_pin_delete",
            "puppet_skin",
        ],
    ),
    ("SetBone", &["bone_add", "bone_set", "ik_set"]),
    ("SetMaskShape", &["layer_mask_shape"]),
    ("SetMatte", &["layer_matte"]),
    (
        "SetSpace",
        &[
            "layer_3d",
            "camera_add",
            "camera_set",
            "light_add",
            "light_set",
        ],
    ),
    ("SetLink", &["layer_set_link"]),
    (
        "SetPalette",
        &["palette_set", "palette_extract", "palette_quantise"],
    ),
    (
        "SetColourBook",
        &[
            "swatch_set_global",
            "swatch_delete_global",
            "colour_group_add",
            "colour_group_set",
        ],
    ),
    ("SetOverrides", &["symbol_override_set"]),
    ("SetGroupMode", &["layer_set_group_mode"]),
    (
        "SetChannels",
        &[
            "channel_add",
            "channel_load",
            "channel_invert",
            "channel_delete",
            "channel_set",
            "channel_calculate",
        ],
    ),
    (
        "SetComps",
        &["comp_add", "comp_apply", "comp_update", "comp_delete"],
    ),
    (
        "SetText",
        &[
            "text_set",
            "text_set_paragraph",
            "text_set_baseline_grid",
            "text_attach_path",
            "text_detach_path",
            "text_fit_shape",
        ],
    ),
    ("SetTransform", &["layer_transform", "layer_move_to"]),
    (
        "SetVector",
        &["shape_set", "shape_path_op", "shape_segment_stroke"],
    ),
    ("SetVisible", &["layer_set_visible"]),
    ("SetWarp", &["warp_start", "warp_set", "warp_reset"]),
    ("SetWrap", &["layer_text_wrap"]),
    ("SyncSymbol", &["symbol_update"]),
    ("TextToShape", &["layer_text_to_shape"]),
    ("UngroupLayer", &["layer_ungroup"]),
];

/// How many commands have no registry command yet.
pub const GAP_LIMIT: usize = 0;

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn walk(dir: &std::path::Path, out: &mut BTreeSet<String>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                let text = std::fs::read_to_string(&p).unwrap();
                for line in text.lines() {
                    let t = line.trim();
                    if let Some(rest) = t.strip_prefix("property_command!(") {
                        if let Some(n) = rest.split(',').next().filter(|n| !n.is_empty()) {
                            out.insert(n.trim().to_string());
                        }
                    } else if t.starts_with("impl") && t.contains(" Command for ") {
                        let n = t.rsplit(" Command for ").next().unwrap();
                        let n: String = n
                            .chars()
                            .take_while(|c| c.is_alphanumeric() || *c == '_')
                            .collect();
                        out.insert(n);
                    }
                }
            }
        }
    }

    #[test]
    fn every_command_is_bound_or_listed_as_a_gap() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../nvp-core/src");
        let mut found = BTreeSet::new();
        walk(&root, &mut found);
        // property_command! lines whose name is on the next line.
        let hist = std::fs::read_to_string(root.join("history.rs")).unwrap();
        for (i, l) in hist.lines().enumerate() {
            if l.trim() == "property_command!(" {
                found.insert(
                    hist.lines()
                        .nth(i + 1)
                        .unwrap()
                        .trim()
                        .trim_end_matches(',')
                        .to_string(),
                );
            }
        }
        found.remove("$name");
        found.remove("");
        let listed: BTreeSet<String> = BINDINGS.iter().map(|(n, _)| n.to_string()).collect();
        let missing: Vec<_> = found.difference(&listed).collect();
        assert!(
            missing.is_empty(),
            "commands with no line in api/coverage.rs (bind them or list them as a gap): {missing:?}"
        );
        let stale: Vec<_> = listed.difference(&found).collect();
        assert!(
            stale.is_empty(),
            "lines for commands that no longer exist: {stale:?}"
        );
        let names: BTreeSet<&str> = super::super::registry().iter().map(|s| s.name).collect();
        for (c, cmds) in BINDINGS {
            for n in *cmds {
                assert!(names.contains(n), "{c}: registry has no command {n}");
            }
        }
        let gaps = BINDINGS.iter().filter(|(_, c)| c.is_empty()).count();
        assert!(
            gaps < GAP_LIMIT + 1,
            "{gaps} gaps, at most {GAP_LIMIT} allowed: bind the new command"
        );
    }
}
