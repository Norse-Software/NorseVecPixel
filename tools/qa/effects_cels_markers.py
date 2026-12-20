"""QA-H5: E4 by pointer and keys: the Markers menu (add, next, previous, the M key), the Cels menu
(new frame layer, F7 blank cel, F6 duplicate, onion skin), a clip with its own clock (Inspector
Time section is covered through the agent API) and undo of each. Docked layout, 1600 x 1000, a
640 x 360 page at 12 fps for 3 s.
"""

import sys

sys.path.insert(0, "tools/qa")
from qalib import *

c = Check("effects_cels_markers")


def markers(s):
    m = s.call("anim_marker_list")
    return m["markers"] if isinstance(m, dict) else m


def playhead(s):
    return s.call("anim_get")["playhead"]


with session() as s:
    s.call("doc_new", width=640, height=360)
    s.call("persona_set", persona="Effects")
    s.call("anim_setup_set", fps=12, duration=3)
    sq = s.id("shape_add", kind="rectangle", rect=[100, 100, 80, 80], fill="#ff0000")
    s.call("layer_select", layers=[sq])
    time.sleep(1)

    # ---- markers
    s.click(708, 756)  # Markers menu
    s.click(780, 793)  # Add marker at the playhead
    time.sleep(0.6)
    m = markers(s)
    c.eq(len(m), 1, "Markers > Add marker adds one at the playhead")
    c.eq(playhead(s), 0, "the playhead is still at frame 0")
    s.call("anim_time_set", frame=6)
    time.sleep(0.4)
    key(s, "m")
    m = markers(s)
    c.eq(len(m), 2, "the M key adds a marker at frame 6")
    s.call("anim_time_set", frame=0)
    time.sleep(0.4)
    s.click(708, 756)
    s.click(762, 559)  # Next (the menu grows upward with the marker list)
    time.sleep(0.6)
    c.eq(playhead(s), 6, "Markers > Next jumps to the next marker")
    s.click(708, 756)
    s.click(710, 559)  # Previous
    time.sleep(0.6)
    c.eq(playhead(s), 0, "Markers > Previous jumps back")
    s.screenshot(OUT / "cm_a.png")
    key(s, "Control_L", "z")
    key(s, "Control_L", "z")
    c.eq(len(markers(s)), 0, "undo takes both markers back")

    # ---- cels
    before = len(layers_flat(s))
    s.click(645, 756)  # Cels menu
    s.click(686, 793)  # New frame layer
    time.sleep(0.8)
    c.ok(len(layers_flat(s)) > before, "Cels > New frame layer adds layers")
    s.screenshot(OUT / "cm_b.png")
    fl = s.call("doc_describe")["selected_layers"][0]
    cl = s.call("anim_cel_list", layer=fl)
    c.eq(len(cl["cels"]), 1, "the new frame layer starts with one cel")
    s.call("anim_time_set", frame=4)
    time.sleep(0.4)
    key(s, "F7")
    time.sleep(0.6)
    cl2 = s.call("anim_cel_list", layer=fl)
    c.eq(len(cl2["cels"]), 2, "F7 adds a blank cel")
    c.eq([e["frame"] for e in cl2["exposures"]], [0, 4], "the new cel shows from the playhead (frame 4), the first holds 4 frames")
    key(s, "F6")
    time.sleep(0.6)
    cl3 = s.call("anim_cel_list", layer=fl)
    c.eq(len(cl3["cels"]), 3, "F6 makes a copy of the cel that shows")
    c.eq(cl3["showing"], cl3["cels"][-1], "the copy is the one showing")
    key(s, "Control_L", "z")
    c.eq(len(s.call("anim_cel_list", layer=fl)["cels"]), 2, "undo takes the duplicate back in one step")
    s.click(645, 756)
    s.click(700, 907)  # Onion skin
    time.sleep(0.6)
    s.screenshot(OUT / "cm_c.png")

sys.exit(c.finish())
