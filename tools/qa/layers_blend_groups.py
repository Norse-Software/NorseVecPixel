"""QA-H: live group mode combo, Blend Options window (fill opacity slider, blend-if number fields).

Docked layout, 1600 x 1000. Group G holds A (red) under B (blue), both 300 x 300 at 100,100.
"""

import sys
import time

sys.path.insert(0, "tools/qa")
from qalib import *


def rgb(h):
    return tuple(int(h[i:i + 2], 16) for i in (1, 3, 5))


c = Check("layers_blend_groups")
with session() as s:
    s.call("doc_new", width=800, height=600)
    g = s.id("layer_add_group", name="G")
    a = s.id("layer_add_pixel", name="A", parent=g)
    s.call("paint_fill_rect", layer=a, rect=[100, 100, 300, 300], color="#ff0000")
    b = s.id("layer_add_pixel", name="B", parent=g)
    s.call("paint_fill_rect", layer=b, rect=[100, 100, 300, 300], color="#0000ff")

    # --- live group mode: click the group row, choose Mean in the combo
    s.click(1480, 448)
    time.sleep(0.4)
    c.eq(px(s, 200, 200), "#0000ff", "normal group: B (blue) covers A")
    s.click(1451, 432)
    s.click(1437, 503)  # Mean
    time.sleep(0.8)
    gm = str(s.call("layer_get", layer=g).get("group_mode"))
    c.ok(gm.lower() == "mean", f"group mode combo sets Mean ({gm})")
    r, gr, bl = rgb(px(s, 200, 200))
    c.ok(r > 100 and bl > 100 and gr < 30, f"the mean of red and blue shows both ({r},{gr},{bl})")
    s.screenshot(OUT / "lbg_mean.png")
    key(s, "Control_L", "z")
    c.eq(px(s, 200, 200), "#0000ff", "Ctrl+Z back to the normal group")

    # --- Blend Options on B: fill opacity slider then blend-if numbers
    s.call("layer_select", layers=[b])
    s.click(435, 15)
    scroll_menu(s)
    time.sleep(0.3)
    s.click(477, 878)
    time.sleep(0.8)
    s.screenshot(OUT / "lbg_blend_options.png")
    drag(s, 757, 305, 712, 305, steps=6)
    time.sleep(0.8)
    fo = s.call("layer_get", layer=b).get("fill_opacity")
    c.ok(fo is not None and 0.3 < fo < 0.7, f"Blend Options fill-opacity slider drag gives about half ({fo})")
    r, gr, bl = rgb(px(s, 200, 200))
    c.ok(r > 60 and bl > 60, f"half-faded B lets the red A show through ({r},{gr},{bl})")
    key(s, "Control_L", "z")  # undo the slider
    time.sleep(0.5)

    # blend-if: hide the layer's dark pixels (B is dark blue): Dark full 100, Dark start 80
    s.click(800, 475)
    key(s, "Control_L", "a")
    typ(s, "100")
    key(s, "Return")
    s.click(800, 441)
    key(s, "Control_L", "a")
    typ(s, "80")
    key(s, "Return")
    time.sleep(0.8)
    bi = s.call("layer_get", layer=b).get("blend_if")
    s.screenshot(OUT / "lbg_blendif.png")
    c.ok(bi, f"blend-if numbers typed in the window are stored ({bi})")
    c.eq(px(s, 200, 200), "#ff0000", "blend-if hides B's dark pixels so A (red) shows")
    sys.exit(c.finish())
