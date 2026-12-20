#!/bin/bash
# Runs every scripted real-window check (QA-H) one after the other inside gamescope's headless
# session. Needs gamescope, python-xlib and Pillow. Usage:
#   NVP_BINARY=target/debug/norsevecpixel bash tools/qa/run_all.sh
# Exit status is non-zero when any check failed. Screenshots go to $NVP_QA_OUT (default target/qa).
cd "$(dirname "$0")/../.." || exit 2
status=0
for f in layers_core layers_effects layers_advanced layers_mask_menu layers_blend_groups canvas_view canvas_guides_artboards docs_files document_modes document_large pixel_paint pixel_select pixel_transform vector_shapes meme_effects layout_pages output_export interface_misc effects_e2e effects_ui meme_e2e merge_pictures effects_3d effects_library effects_cels_markers templates_lottie effects_first5 effects_expressions effects_rigging welcome_tiles meme_window_flow leftover_fixes; do
    echo "=== $f"
    flock /tmp/realwindow.lock python3 tools/qa/$f.py || status=1
done
exit $status
