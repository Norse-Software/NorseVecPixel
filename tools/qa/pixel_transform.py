"""QA-H2: Move, Free Transform, Crop, Liquify, Perspective and Mesh Warp by hand.
"""

import sys
import time

sys.path.insert(0, "tools/qa")
from qalib import *


def bounds(s, layer):
    return s.call("layer_get", layer=layer).get("bounds")


def sig(s):
    """Colours at a grid of canvas points round the square."""
    return tuple(px(s, x, y) for x in range(290, 460, 20) for y in range(170, 320, 20))


c = Check("pixel_transform")
with session() as s:
    s.call("doc_new", width=800, height=600)
    s.call("persona_set", persona="Pixel")
    sq = s.id("layer_add_pixel", name="Square")
    s.call("paint_fill_rect", layer=sq, rect=[300, 200, 100, 100], color="#cc2222")
    s.call("layer_select", layers=[sq])

    # --- Move tool (V): drag the layer by 80,50
    key(s, "v")
    drag(s, *cv(350, 250), *cv(430, 300))
    c.ok(near(px(s, 430, 300), "#cc2222"), "Move drag carries the square (got %s at the new place)" % px(s, 430, 300))
    c.ok(near(px(s, 310, 210), "#ffffff"), "the old corner is empty")
    key(s, "Control_L", "z")
    c.ok(near(px(s, 350, 250), "#cc2222"), "Ctrl+Z moves it back")

    # --- Free Transform (Ctrl+T): drag inside, Enter commits as one step
    n0 = len(hist(s))
    key(s, "Control_L", "t")
    drag(s, *cv(320, 220), *cv(420, 220))
    key(s, "Return")
    c.ok(near(px(s, 450, 250), "#cc2222"), "Free Transform move by 100 px lands (got %s)" % px(s, 450, 250))
    c.ok(near(px(s, 310, 250), "#ffffff"), "left part is empty after the move")
    c.eq(len(hist(s)) - n0, 1, "Free Transform commit is one undo step")
    key(s, "Control_L", "z")
    c.ok(near(px(s, 350, 250), "#cc2222"), "Ctrl+Z undoes the whole transform")

    # --- Free Transform: Esc cancels
    key(s, "Control_L", "t")
    drag(s, *cv(320, 220), *cv(420, 220))
    key(s, "Escape")
    c.ok(near(px(s, 350, 250), "#cc2222"), "Esc in Free Transform restores the layer")

    # --- Free Transform: a drag that starts exactly in the middle moves the layer (the pivot only
    # takes a press there with Ctrl held)
    key(s, "Control_L", "t")
    drag(s, *cv(350, 250), *cv(450, 250))
    key(s, "Return")
    c.ok(near(px(s, 450, 250), "#cc2222") and near(px(s, 310, 250), "#ffffff"), "a drag from the middle of the Free Transform frame moves the layer (got %s)" % px(s, 450, 250))
    key(s, "Control_L", "z")
    c.ok(near(px(s, 350, 250), "#cc2222"), "Ctrl+Z puts it back")

    # --- Free Transform by corner handle: scale the square about the opposite corner
    key(s, "Control_L", "t")
    drag(s, *cv(400, 300), *cv(500, 400), steps=10)
    key(s, "Return")
    b = bounds(s, sq)
    c.ok(px(s, 480, 380) and near(px(s, 450, 350), "#cc2222"), "dragging the corner handle scales the square (got %s)" % px(s, 450, 350))
    key(s, "Control_L", "z")

    # --- Crop (C): drag a box, Enter crops the canvas
    key(s, "c")
    drag(s, *cv(200, 150), *cv(600, 450))
    key(s, "Return")
    d = s.call("doc_describe")["document"]
    size = (d["width"], d["height"])
    c.ok(abs(size[0] - 400) <= 6 and abs(size[1] - 300) <= 6, f"Crop leaves a 400 x 300 canvas (got {size})")
    key(s, "Control_L", "z")
    d = s.call("doc_describe")["document"]
    c.eq((d["width"], d["height"]), (800, 600), "Ctrl+Z restores the canvas size")

    # --- Liquify: push the edge of the square to the right
    s.call("layer_select", layers=[sq])
    s.call("tool_set", tool="Liquify")
    before = px(s, 420, 250)
    stroke(s, [(380, 250), (460, 250)], steps=10)
    time.sleep(0.8)
    s.screenshot(OUT / "pt_liquify.png")
    c.ok(near(px(s, 415, 250), "#cc2222", 40) or not near(px(s, 415, 250), before, 5), "Liquify push drags the edge pixels (before %s, after %s)" % (before, px(s, 415, 250)))
    key(s, "Return")
    key(s, "Control_L", "z")
    c.ok(near(px(s, 420, 250), "#ffffff"), "Ctrl+Z takes the liquify step back (got %s)" % px(s, 420, 250))

    # --- Mesh Warp / Perspective: start, drag a point, apply (one step)
    for tool in ("Perspective", "MeshWarp"):
        s.call("tool_set", tool=tool)
        n1 = len(hist(s))
        before = sig(s)
        s.click(*cv(350, 250))  # the first click starts the warp over the layer
        stroke(s, [(400, 200), (440, 180)], steps=6)
        time.sleep(0.6)
        s.screenshot(OUT / ("pt_" + tool.replace(" ", "").lower() + ".png"))
        key(s, "Return")
        time.sleep(0.4)
        c.ok(len(hist(s)) > n1, f"{tool}: dragging a corner makes an undo step ({len(hist(s)) - n1})")
        after = sig(s)
        c.ok(after != before, f"{tool}: the picture around the square changed")
        key(s, "Control_L", "z")
        c.ok(sig(s) == before, f"{tool}: Ctrl+Z puts the picture back")
    s.screenshot(OUT / "pt_end.png")
sys.exit(c.finish())
