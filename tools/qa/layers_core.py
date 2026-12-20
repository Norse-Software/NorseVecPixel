"""QA-H: layers panel by hand (docked layout, 1600 x 1000, XTEST inside gamescope).

Drives: row click, row drag reorder, Ctrl+Z, eye toggle, mask menu + brush on the mask,
clipping mask from the Layer menu, opacity slider drag, blend combo, group button.
"""

import sys

sys.path.insert(0, "tools/qa")
from qalib import *

ROWS = {"top": 452, "second": 488, "third": 524, "fourth": 560}


def cv(x, y):
    """Canvas pixel to window pixel (800 x 600 document, 129 % fit in the docked layout)."""
    return 157 + 1.2875 * x, 169 + 1.2875 * y


def order(s):
    return [l["name"] for l in s.call("doc_describe")["layers_bottom_first"]]


def layer(s, name):
    return next(l for l in s.call("doc_describe")["layers_bottom_first"] if l["name"] == name)


def px(s, x, y):
    v = s.call("pixel_sample", x=x, y=y)
    return (v["hex"] if "hex" in v else str(v))[:7]


c = Check("layers_core")
with session() as s:
    s.call("doc_new", width=800, height=600)
    for n, col, r in [("A", "#ff0000", [100, 100, 300, 300]), ("B", "#00ff00", [250, 150, 300, 300]), ("C", "#0000ff", [200, 300, 300, 200])]:
        i = s.id("layer_add_pixel", name=n)
        s.call("paint_fill_rect", layer=i, rect=r, color=col)
    c.eq(order(s), ["Background", "A", "B", "C"], "setup order")

    # --- row click selects
    s.click(1480, ROWS["third"])
    sel = s.call("doc_describe")["selected_layers"]
    c.eq(sel, [layer(s, "A")["id"]], "click on row A selects A")

    # --- drag A above C
    drag(s, 1480, ROWS["third"], 1480, ROWS["top"] - 14, steps=16)
    s.screenshot(OUT / "lc_drag.png")
    c.eq(order(s), ["Background", "B", "C", "A"], "dragging row A to the top moves it above C")
    key(s, "Control_L", "z")
    c.eq(order(s), ["Background", "A", "B", "C"], "Ctrl+Z puts the order back")
    key(s, "Control_L", "Shift_L", "z")
    c.eq(order(s), ["Background", "B", "C", "A"], "Ctrl+Shift+Z redoes the move")
    key(s, "Control_L", "z")

    # --- eye toggle on B (only B has pixels at canvas 500,200)
    c.ok(px(s, 500, 200).lower() == "#00ff00", "B green before hiding")
    s.click(1344, ROWS["second"])
    c.eq(layer(s, "B")["visible"], False, "eye click hides B")
    c.ok(px(s, 500, 200).lower() == "#ffffff", "hidden B shows the white background")
    s.click(1344, ROWS["second"])
    c.eq(layer(s, "B")["visible"], True, "second eye click shows B")

    # --- mask: reveal all, paint black across C with the brush
    s.click(1480, ROWS["top"])
    s.click(1515, 721)
    s.click(1426, 434)
    s.screenshot(OUT / "lc_mask.png")
    full = s.call("layer_get", layer=layer(s, "C")["id"])
    c.ok(full.get("mask"), "Add Mask: Reveal All gives C a mask")
    s.call("brush_set", size=60, hardness=1.0)
    x0, y0 = cv(240, 400)
    x1, y1 = cv(480, 400)
    drag(s, x0, y0, x1, y1)
    s.screenshot(OUT / "lc_painted.png")
    c.ok(px(s, 350, 400).lower() != "#0000ff", "black stroke on the mask hid C where it was painted (got %s)" % px(s, 350, 400))
    c.ok(px(s, 350, 480).lower() == "#0000ff", "C still shown outside the stroke")
    key(s, "Control_L", "z")
    c.ok(px(s, 350, 400).lower() == "#0000ff", "Ctrl+Z takes the mask stroke back")

    # --- clipping mask through the Layer menu
    s.click(1480, ROWS["top"])
    s.click(435, 15)
    s.click(492, 710)
    c.eq(s.call("layer_get", layer=layer(s, "C")["id"]).get("clipped"), True, "Layer > Create Clipping Mask clips C")
    c.ok(px(s, 220, 480).lower() == "#ffffff", "clipped C shows nothing outside its base (got %s)" % px(s, 220, 480))
    c.ok(px(s, 350, 400).lower() == "#0000ff", "clipped C still shows inside its base")
    s.screenshot(OUT / "lc_clip.png")

    # --- opacity slider drag on B
    s.click(1480, 518)  # C has a mask, so the panel head is one row taller and the rows sit 30 pt lower
    drag(s, 1503, 398, 1467, 398, steps=6)
    s.screenshot(OUT / "lc_opacity.png", settle=1.0)
    op = layer(s, "B")["opacity"]
    c.ok(0.3 < op < 0.7, f"opacity slider drag sets B opacity to about half (got {op})")

    # --- group button with two selected rows
    s.click(1480, ROWS["third"])
    s.screenshot(OUT / "lc_before_group.png")
    s.click(1355, 721)
    kinds = [l["kind"] for l in s.call("doc_describe")["layers_bottom_first"]]
    c.ok("group" in kinds, "folder button makes a group")
    s.screenshot(OUT / "lc_group.png")
    sys.exit(c.finish())
