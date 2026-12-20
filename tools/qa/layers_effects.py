"""QA-H: adjustment layers, live filter layers, single-layer effects, blend combo, Layer Effects window.

Docked layout, 1600 x 1000. Panel buttons: adjustment (1465,721), filter (1490,721).
"""

import sys
import time

sys.path.insert(0, "tools/qa")
from qalib import *


def desc(s):
    return s.call("doc_describe")


def flat(layers):
    for l in layers:
        yield l
        yield from flat(l.get("children", []))


def kinds(s):
    return [l["kind"] for l in flat(desc(s)["layers_bottom_first"])]


def px(s, x, y):
    v = s.call("pixel_sample", x=x, y=y)
    h = v["hex"] if "hex" in v else str(v)
    return h[:7].lower()


def near(h, want, tol=6):
    a = [int(h[i:i + 2], 16) for i in (1, 3, 5)]
    b = [int(want[i:i + 2], 16) for i in (1, 3, 5)]
    return all(abs(x - y) <= tol for x, y in zip(a, b))


c = Check("layers_effects")
with session() as s:
    s.call("doc_new", width=800, height=600)
    a = s.id("layer_add_pixel", name="A")
    s.call("paint_fill_rect", layer=a, rect=[100, 100, 300, 300], color="#ff8000")
    s.click(1480, 452)

    # --- blend combo: Multiply, then undo
    s.click(1368, 398)
    s.click(1360, 503)
    c.eq(s.call("layer_get", layer=a)["blend"], "Multiply", "blend combo sets Multiply")
    key(s, "Control_L", "z")
    c.eq(s.call("layer_get", layer=a)["blend"], "Normal", "Ctrl+Z takes the blend mode back")

    # --- adjustment layer on one layer: auto-group, one undo step
    n0 = len(kinds(s))
    steps0 = desc(s)["undo_steps"]
    s.click(1465, 721)
    s.click(1344, 276)  # Invert
    k = kinds(s)
    c.ok("group" in k and "adjustment" in k, f"Invert adds an adjustment layer inside a group made for A ({k})")
    c.ok(near(px(s, 200, 200), "#0080ff"), f"inverted orange is blue (got {px(s, 200, 200)})")
    c.ok(px(s, 50, 50) != "#000000", "the white background is not inverted (it is outside A's group)")
    c.eq(desc(s)["undo_steps"], steps0 + 1, "adding the adjustment is one undo step")
    s.screenshot(OUT / "le_adj.png")
    key(s, "Control_L", "z")
    c.eq(len(kinds(s)), n0, "Ctrl+Z removes the adjustment and the group again")
    c.ok(near(px(s, 200, 200), "#ff8000"), "orange is back")

    # --- live filter layer: Gaussian blur softens the edge
    s.click(1480, 420)  # after Undo nothing is selected: no panel head, rows sit 28 pt higher
    s.click(1490, 721)
    s.click(1514, 25)
    k = kinds(s)
    c.ok("filter" in k, f"Gaussian Blur adds a live filter layer ({k})")
    edge = px(s, 100, 200)
    c.ok(edge not in ("#ff8000", "#ffffff"), f"the blurred edge is neither solid orange nor white (got {edge})")
    s.screenshot(OUT / "le_blur.png")
    key(s, "Control_L", "z")
    c.eq(px(s, 100, 200), "#ff8000", "undo makes the edge sharp again")

    # --- outer glow filter layer lights the area outside A
    s.click(1480, 420)  # after Undo nothing is selected: no panel head, rows sit 28 pt higher
    s.click(1490, 721)
    s.click(1507, 331)
    out = px(s, 92, 200)
    c.ok(out != "#ffffff", f"Outer Glow lights the pixels just outside A (got {out})")
    s.screenshot(OUT / "le_glow.png")
    key(s, "Control_L", "z")
    print("NOTE selection after undo:", desc(s)["selected_layers"])

    # --- Layer > Layer Effects window opens
    s.click(1480, 420)
    s.click(435, 15)
    s.move_pointer(500, 900)
    from Xlib import X
    from Xlib.ext import xtest
    d = s._x()
    for _ in range(8):
        xtest.fake_input(d, X.ButtonPress, 5)
        d.sync()
        xtest.fake_input(d, X.ButtonRelease, 5)
        d.sync()
    time.sleep(0.8)
    s.click(475, 912)
    s.screenshot(OUT / "le_fx_window.png")
    s.move_pointer(800, 700)
    s.click(612, 365)  # Stroke
    fx = s.call("layer_get", layer=a).get("effects")
    c.ok(fx and "stroke" in str(fx).lower(), f"Layer Effects window: Stroke ticked ({fx})")
    c.ok(px(s, 98, 200) == "#000000", f"the black stroke shows just outside A's edge (got {px(s, 98, 200)})")
    s.screenshot(OUT / "le_fx_on.png")
    sys.exit(c.finish())
