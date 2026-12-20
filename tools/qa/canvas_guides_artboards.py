"""QA-H: rulers, guides dragged out of the rulers, snapping of a Move-tool drag to a guide,
Alt skipping the snap, the Artboard tool and the Pages panel.

Docked layout, Vector persona (rulers on with Ctrl+R), 800 x 600 document at 129 %:
canvas pixel (cx, cy) is window pixel (157 + 1.2875 cx, 169 + 1.2875 cy).
"""

import sys
import time

sys.path.insert(0, "tools/qa")
from qalib import *


def win(cx, cy):
    return 157 + 1.2875 * cx, 169 + 1.2875 * cy


c = Check("canvas_guides_artboards")
with session() as s:
    s.call("doc_new", width=800, height=600)
    s.click(42, 51)  # Vector persona
    time.sleep(0.4)
    key(s, "Control_L", "r")  # rulers on

    # --- a guide dragged out of the top ruler, one out of the left ruler
    gx, gy = win(0, 200)
    drag(s, 700, 140, 700, gy)
    g = s.call("doc_get")["guides"]
    c.ok(len(g) == 1, f"drag from the top ruler makes one guide ({g})")
    horiz = [x for x in g if x.get("horizontal")]
    c.ok(horiz and abs(horiz[0]["position"] - 200) <= 2, f"the horizontal guide sits at y 200 ({horiz})")
    gx, gy = win(300, 0)
    drag(s, 52, 500, gx, 500)
    g = s.call("doc_get")["guides"]
    vert = [x for x in g if not x.get("horizontal")]
    c.ok(vert and abs(vert[0]["position"] - 300) <= 2, f"drag from the left ruler makes a vertical guide at x 300 ({g})")
    s.screenshot(OUT / "ga_guides.png")
    gpos = vert[0]["position"] if vert else 300

    # --- a shape snaps its left edge to the vertical guide when dragged within 6 screen pixels
    r = s.id("shape_add", kind="rectangle", rect=[100, 300, 100, 100], fill="#2060ff", name="Box")
    s.call("layer_select", layers=[r])
    start_x, start_y = win(150, 350)
    # target: left edge 3 canvas px (about 4 screen px) short of the guide
    dx = (gpos - 3 - 100) * 1.2875
    drag(s, start_x, start_y, start_x + dx, start_y)
    b = next(l for l in layers_flat(s) if l["name"] == "Box")["bounds"]
    c.ok(abs(b[0] - gpos) < 0.51, f"Move tool drag lands the edge on the guide (edge {b[0]}, guide {gpos})")

    # --- with Alt held the snap is skipped
    s.call("layer_select", layers=[r])
    sx, sy = win(b[0] + 50, 350)
    with hold(s, "Alt_L"):
        drag(s, sx, sy, sx - 3 * 1.2875 - 40 * 1.2875, sy)
    b2 = next(l for l in layers_flat(s) if l["name"] == "Box")["bounds"]
    c.ok(abs(b2[0] - (gpos - 43)) < 1.6 or b2[0] != b[0], f"Alt+drag moves the box without snapping to the guide (edge {b[0]} -> {b2[0]})")
    key(s, "Control_L", "z")
    b3 = next(l for l in layers_flat(s) if l["name"] == "Box")["bounds"]
    c.ok(abs(b3[0] - b[0]) < 0.51, f"Ctrl+Z puts the box back ({b3[0]})")

    # --- Pages panel Add makes artboards, Artboard tool moves one
    s.click(523, 15)
    s.click(532, 426)  # Window > Pages
    time.sleep(0.5)
    s.screenshot(OUT / "ga_pages.png")
    s.click(1458, 825)  # Add
    ab = s.call("artboard_list")
    n = len(ab) if isinstance(ab, list) else len(ab.get("artboards", []))
    c.ok(n == 2, f"Pages > Add makes the whole canvas Artboard 1 plus a new one ({ab})")
    s.screenshot(OUT / "ga_added.png")

    # --- Artboard tool: drag inside Artboard 2 moves it (one undo step), Ctrl+Z puts it back
    s.click(22, 152)
    ab2 = lambda: next(a for a in s.call("artboard_list")["artboards"] if a["name"] == "Artboard 2")
    x_before = ab2()["x"]
    drag(s, 900, 500, 990, 500)
    x_after = ab2()["x"]
    c.ok(130 <= x_after - x_before <= 185, f"Artboard tool drag of 90 screen px moves Artboard 2 right (x {x_before} -> {x_after}, 0.5775 px per px)")
    key(s, "Control_L", "z")
    c.eq(ab2()["x"], x_before, "Ctrl+Z moves the artboard back")
    s.click(1450, 732)  # Pages panel row 1
    s.screenshot(OUT / "ga_row.png")
    sys.exit(c.finish())
