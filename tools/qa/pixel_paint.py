"""QA-H2: Pixel persona painting by hand: Brush, Eraser, Fill (bucket), Clone, Heal, Spot Heal,
retouch brushes. Docked layout, 1600 x 1000, an 800 x 600 document (canvas pixel -> window: `cv`).

Pointer drags go through gamescope's XTEST; results are read back through the agent API.
"""

import sys

sys.path.insert(0, "tools/qa")
from qalib import *

c = Check("pixel_paint")
with session() as s:
    s.call("doc_new", width=800, height=600)
    s.call("persona_set", persona="Pixel")
    a = s.id("layer_add_pixel", name="Paint")
    s.call("brush_set", size=40, hardness=1.0, opacity=1.0, flow=1.0, color="#ff0000")

    # --- Brush (key B): a horizontal stroke paints the layer red, Ctrl+Z removes it
    pick_tool(s, "b", "Brush", c)
    n0 = len(hist(s))
    stroke(s, [(100, 100), (400, 100)])
    c.ok(near(px(s, 250, 100), "#ff0000"), "brush stroke paints red along the line (got %s)" % px(s, 250, 100))
    c.ok(near(px(s, 250, 140), "#ffffff"), "nothing is painted 40 px off the line")
    c.eq(len(hist(s)) - n0, 1, "one stroke is one undo step")
    key(s, "Control_L", "z")
    c.ok(near(px(s, 250, 100), "#ffffff"), "Ctrl+Z takes the stroke back")
    key(s, "Control_L", "Shift_L", "z")
    c.ok(near(px(s, 250, 100), "#ff0000"), "Ctrl+Shift+Z brings it back")

    # --- Eraser (key E): erases through the stroke
    pick_tool(s, "e", "Eraser", c)
    stroke(s, [(200, 100), (300, 100)])
    c.ok(near(px(s, 250, 100), "#ffffff"), "eraser stroke clears the paint (got %s)" % px(s, 250, 100))
    c.ok(near(px(s, 130, 100), "#ff0000"), "paint left of the eraser stays")
    key(s, "Control_L", "z")
    c.ok(near(px(s, 250, 100), "#ff0000"), "Ctrl+Z puts the erased paint back")

    # --- Brush with a marquee selection: paint stays inside it
    s.call("selection_rect", rect=[100, 200, 100, 100])
    s.call("brush_set", color="#0000ff", size=60)
    pick_tool(s, "b", "Brush", c)
    stroke(s, [(60, 250), (240, 250)])
    c.ok(near(px(s, 150, 250), "#0000ff"), "brush paints blue inside the selection")
    c.ok(near(px(s, 70, 250), "#ffffff"), "brush paints nothing outside the selection")
    c.ok(near(px(s, 230, 250), "#ffffff"), "brush paints nothing right of the selection")
    s.call("selection_none")

    # --- Fill (bucket, key G): click inside a closed shape-ish region
    b = s.id("layer_add_pixel", name="Box")
    s.call("paint_fill_rect", layer=b, rect=[450, 300, 200, 200], color="#00ff00")
    s.call("brush_set", color="#ff00ff")
    pick_tool(s, "g", "Fill", c)
    n1 = len(hist(s))
    s.click(*cv(550, 400))
    c.ok(near(px(s, 550, 400), "#ff00ff"), "bucket fill recolours the green box (got %s)" % px(s, 550, 400))
    c.ok(near(px(s, 700, 400), "#ffffff"), "bucket fill stays inside the box")
    c.ok(len(hist(s)) > n1, "the bucket fill is an undo step")
    key(s, "Control_L", "z")
    c.ok(near(px(s, 550, 400), "#00ff00"), "Ctrl+Z restores the green box")

    # --- Clone stamp (key S): Alt+click sets the source, drag copies it
    s.call("layer_select", layers=[b])
    pick_tool(s, "s", "CloneStamp", c)
    s.call("brush_set", size=30, hardness=1.0)
    with hold(s, "Alt_L"):
        s.click(*cv(550, 400))
    stroke(s, [(430, 320), (440, 320)], steps=4)
    got = px(s, 435, 320)
    c.ok(near(got, "#00ff00"), "clone copies the source colour to the target (got %s)" % got)

    # --- Spot heal / heal / retouch exist as tools and take a stroke
    for t in ("SpotHeal", "Heal"):
        try:
            s.call("tool_set", tool=t)
            c.eq(str(active_tool(s)).lower(), t.lower(), f"tool_set picks {t}")
        except Exception as e:  # noqa
            c.ok(False, f"tool {t}: {e}")
    s.call("paint_fill_rect", layer=b, rect=[100, 400, 100, 100], color="#808080")
    s.call("paint_fill_rect", layer=b, rect=[140, 440, 6, 6], color="#000000")
    s.call("tool_set", tool="SpotHeal")
    s.call("brush_set", size=30)
    s.click(*cv(143, 443))
    c.ok(not near(px(s, 143, 443), "#000000", 40), "spot heal removes the dark speck (got %s)" % px(s, 143, 443))

    s.screenshot(OUT / "pp_end.png")
    s.call("history_undo")
sys.exit(c.finish())
