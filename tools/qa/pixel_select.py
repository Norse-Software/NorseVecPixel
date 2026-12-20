"""QA-H2: selections by hand: Marquee (rect, ellipse), Lasso, Magic Wand, Quick Selection,
Select and Mask, moving a selection, Select All / Deselect / Invert, undo.
"""

import sys

sys.path.insert(0, "tools/qa")
from qalib import *


def sel(s):
    return s.call("doc_describe").get("pixel_selection")


def sel_bounds(s):
    v = sel(s)
    if not v:
        return None
    if isinstance(v, dict):
        b = v.get("bounds") or v.get("rect") or v
        if isinstance(b, dict):
            return [b.get("x"), b.get("y"), b.get("width"), b.get("height")]
        return list(b)
    return v


def close(got, want, tol=6):
    return got is not None and all(abs(a - b) <= tol for a, b in zip(got, want))


c = Check("pixel_select")
with session() as s:
    s.call("doc_new", width=800, height=600)
    s.call("persona_set", persona="Pixel")
    box = s.id("layer_add_pixel", name="Shapes")
    s.call("paint_fill_rect", layer=box, rect=[100, 100, 200, 150], color="#cc2222")
    s.call("paint_fill_rect", layer=box, rect=[450, 250, 150, 150], color="#2222cc")

    # --- Marquee (M): drag a rectangle
    pick_tool(s, "m", "Marquee", c)
    n0 = len(hist(s))
    drag(s, *cv(50, 50), *cv(250, 200))
    b = sel_bounds(s)
    c.ok(close(b, [50, 50, 200, 150], 8), f"marquee drag selects 200 x 150 at 50,50 (got {b})")
    c.eq(len(hist(s)) - n0, 1, "the selection is one undo step")
    key(s, "Control_L", "z")
    c.ok(not sel(s), "Ctrl+Z removes the selection")
    key(s, "Control_L", "Shift_L", "z")
    c.ok(sel(s), "Ctrl+Shift+Z brings it back")

    # --- Ctrl+D deselects, Ctrl+A selects all, Ctrl+Shift+I inverts
    key(s, "Control_L", "d")
    c.ok(not sel(s), "Ctrl+D deselects")
    key(s, "Control_L", "a")
    b = sel_bounds(s)
    c.ok(close(b, [0, 0, 800, 600], 2), f"Ctrl+A selects the whole canvas (got {b})")
    key(s, "Control_L", "d")

    # --- Shift adds a second rectangle
    drag(s, *cv(50, 50), *cv(150, 120))
    with hold(s, "Shift_L"):
        drag(s, *cv(300, 300), *cv(380, 380))
    px_in = s.call("selection_fill", layer=box, color="#00ff00")
    c.ok(near(px(s, 60, 60), "#00ff00"), "first part of the added selection fills")
    c.ok(near(px(s, 330, 330), "#00ff00"), "second part (Shift) fills too")
    c.ok(near(px(s, 200, 200), "#ffffff") or not near(px(s, 200, 200), "#00ff00"), "between the parts is not filled")
    key(s, "Control_L", "z")
    key(s, "Control_L", "d")

    
    # --- Lasso (L): polygon-ish drag
    pick_tool(s, "l", "Lasso", c)
    stroke(s, [(500, 50), (600, 50), (600, 150), (500, 150), (500, 52)], steps=6)
    b = sel_bounds(s)
    c.ok(close(b, [500, 50, 100, 100], 10), f"lasso loop selects its box (got {b})")
    key(s, "Control_L", "d")

    # --- Magic wand (W): click on the red box
    pick_tool(s, "w", "MagicWand", c)
    s.click(*cv(200, 170))
    b = sel_bounds(s)
    c.ok(close(b, [100, 100, 200, 150], 4), f"wand click selects the red box exactly (got {b})")
    key(s, "Control_L", "Shift_L", "i")
    b = sel_bounds(s)
    c.ok(close(b, [0, 0, 800, 600], 4), f"Invert selection covers the canvas bounds (got {b})")
    s.call("selection_fill", layer=box, color="#ffff00")
    c.ok(near(px(s, 200, 170), "#cc2222"), "inverted selection leaves the red box alone")
    c.ok(near(px(s, 700, 500), "#ffff00"), "inverted selection fills the rest")
    key(s, "Control_L", "z")
    key(s, "Control_L", "d")

    # --- Move the selection with the marquee tool (drag inside)
    key(s, "m")
    drag(s, *cv(450, 250), *cv(600, 400))
    drag(s, *cv(520, 320), *cv(560, 360))
    b = sel_bounds(s)
    c.ok(close(b, [490, 290, 150, 150], 8), f"dragging inside moves the selection by 40,40 (got {b})")
    key(s, "Control_L", "d")

    # --- Quick Selection (R) on the blue box
    pick_tool(s, "r", "QuickSelect", c)
    stroke(s, [(480, 280), (570, 370)], steps=8)
    s.screenshot(OUT / "ps_quick.png")
    import time
    time.sleep(2)
    b = sel_bounds(s)
    c.ok(close(b, [450, 250, 150, 150], 20), f"quick selection grows to the blue box (got {b})")
    key(s, "Control_L", "d")

    # --- Select and Mask (Ctrl+Alt+R): needs a selection; Enter applies
    s.call("selection_rect", rect=[100, 100, 200, 150])
    key(s, "Control_L", "Alt_L", "r")
    s.screenshot(OUT / "ps_selmask.png")
    key(s, "Return")
    time.sleep(1.5)
    b = sel_bounds(s)
    c.ok(close(b, [100, 100, 200, 150], 12), f"Select and Mask + Enter keeps the selection (got {b})")
    key(s, "Control_L", "d")

    s.screenshot(OUT / "ps_end.png")
sys.exit(c.finish())
