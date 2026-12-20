"""QA-H2: Vector persona by hand: Shape tool, Pen, Node tool, Pencil, Knife, boolean and pathfinder
commands, stroke options, gradient fill, Text on Path.
"""

import sys
import time

sys.path.insert(0, "tools/qa")
from qalib import *


def shapes(s):
    return [l for l in layers_flat(s) if l["kind"] in ("shape", "vector")]


def nshapes(s):
    return len(shapes(s))


c = Check("vector_shapes")
with session() as s:
    s.call("doc_new", width=800, height=600)
    s.call("persona_set", persona="Vector")

    # --- Shape tool (U): drag a rectangle, one layer, one step, Ctrl+Z removes it
    pick_tool(s, "u", "Shape", c)
    n0 = len(hist(s))
    k0 = nshapes(s)
    drag(s, *cv(100, 100), *cv(300, 250))
    c.eq(nshapes(s) - k0, 1, "dragging with the Shape tool makes one shape layer")
    c.eq(len(hist(s)) - n0, 1, "the new shape is one undo step")
    got = px(s, 200, 175)
    c.ok(not near(got, "#ffffff", 20), "the shape is filled inside (got %s)" % got)
    c.ok(near(px(s, 60, 60), "#ffffff"), "outside the shape stays white")
    s.screenshot(OUT / "vs_shape.png")
    key(s, "Control_L", "z")
    c.eq(nshapes(s), k0, "Ctrl+Z removes the shape")
    key(s, "Control_L", "Shift_L", "z")
    c.eq(nshapes(s) - k0, 1, "Ctrl+Shift+Z brings it back")

    # --- Pen (P): clicks, click on the first point closes a triangle
    s.call("shape_set", layer="selected", fill="#00aa00")
    pick_tool(s, "p", "Pen", c)
    k1 = nshapes(s)
    for pt in [(450, 100), (600, 100), (525, 220), (450, 100)]:
        s.click(*cv(*pt), settle=0.3)
    time.sleep(0.4)
    if nshapes(s) == k1:
        key(s, "Return")
    c.eq(nshapes(s) - k1, 1, "Pen clicks make one closed path layer")
    s.call("shape_set", layer="selected", fill="#00aa00")
    c.ok(near(px(s, 525, 130), "#00aa00"), "the triangle is filled green (got %s)" % px(s, 525, 130))
    c.ok(near(px(s, 460, 200), "#ffffff"), "outside the triangle stays white")

    # --- Node tool (A): drag a corner node of the triangle down
    key(s, "Escape")
    pick_tool(s, "a", "Node", c)
    s.click(*cv(525, 150))
    n2 = len(hist(s))
    drag(s, *cv(525, 220), *cv(525, 300))
    c.ok(len(hist(s)) > n2, "Node drag is an undo step")
    c.ok(near(px(s, 525, 270), "#00aa00"), "the dragged corner pulled the triangle down (got %s)" % px(s, 525, 270))
    key(s, "Control_L", "z")
    c.ok(near(px(s, 525, 270), "#ffffff"), "Ctrl+Z restores the corner")

    # --- Pencil (N): freehand stroke makes a path layer
    pick_tool(s, "n", "Pencil", c)
    k2 = nshapes(s)
    stroke(s, [(100, 400), (200, 350), (300, 450), (400, 380)], steps=12)
    time.sleep(0.4)
    c.eq(nshapes(s) - k2, 1, "Pencil stroke makes one path layer")
    key(s, "Control_L", "z")
    c.eq(nshapes(s), k2, "Ctrl+Z removes the pencil path")

    # --- Knife (X): cut the rectangle in two with a straight drag
    rect = shapes(s)[0]["id"]
    s.call("layer_select", layers=[rect])
    k3 = nshapes(s)
    key(s, "x")
    drag(s, *cv(200, 70), *cv(200, 280), steps=10)
    time.sleep(0.4)
    c.eq(nshapes(s) - k3, 1, "Knife cut turns the rectangle into two shapes")
    key(s, "Control_L", "z")
    c.eq(nshapes(s), k3, "Ctrl+Z joins them again")

    # --- Boolean + pathfinder by command, checked by pixels
    a = s.id("shape_add", kind="rectangle", rect=[100, 450, 120, 100], fill="#ff0000")
    b = s.id("shape_add", kind="ellipse", rect=[160, 470, 120, 100], fill="#0000ff")
    s.call("shape_combine", layers=[a, b], op="subtract")
    c.ok(near(px(s, 120, 500), "#ff0000"), "subtract keeps the part of the red shape outside the blue one")
    c.ok(near(px(s, 200, 520), "#ffffff"), "subtract cuts the overlap away (got %s)" % px(s, 200, 520))
    key(s, "Control_L", "z")
    c.ok(near(px(s, 200, 520), "#0000ff"), "Ctrl+Z restores the overlap (blue on top)")
    r = s.call("shape_pathfinder", layers=[a, b], op="divide")
    c.ok(len(str(r)) > 10, "pathfinder divide answers with its new pieces (%s)" % str(r)[:80])
    key(s, "Control_L", "z")

    # --- Blend: steps between two shapes
    k5 = nshapes(s)
    s.call("shape_blend", **{"from": a, "to": b, "steps": 4})
    c.ok(nshapes(s) >= k5 + 4, f"blend adds the in-between shapes ({nshapes(s) - k5} new)")
    key(s, "Control_L", "z")
    c.eq(nshapes(s), k5, "Ctrl+Z removes the blend steps")

    # --- Stroke and gradient
    g = s.id("shape_add", kind="rectangle", rect=[500, 400, 200, 100], fill="#ffffff")
    s.call("shape_set_gradient", layer=g, kind="linear", stops=["0:#ff0000", "1:#0000ff"], x0=500, y0=450, x1=700, y1=450)
    left, right = px(s, 510, 450), px(s, 690, 450)
    c.ok(rgb(left)[0] > 200 and rgb(right)[2] > 200, f"linear gradient runs red to blue ({left} .. {right})")
    s.call("shape_set", layer=g, stroke="#00ff00", stroke_width=12, stroke_align="inside")
    c.ok(near(px(s, 600, 404), "#00ff00", 20), "inside stroke is drawn at the top edge (got %s)" % px(s, 600, 404))
    c.ok(near(px(s, 600, 396), "#ffffff"), "inside stroke leaves the outside alone")
    key(s, "Control_L", "z")
    c.ok(not near(px(s, 600, 404), "#00ff00", 30), "Ctrl+Z removes the stroke")

    # --- Text on Path
    arc = s.id("shape_add", kind="path", points=[100, 330, 300, 280, 500, 330], closed=False, fill="none", stroke="#888888", stroke_width=2)
    t = s.id("text_add", text="On a path", x=100, y=300, size=32, color="#000000")
    plain = str(s.call("layer_get", layer=t)["text"]["on_path"])
    s.call("text_attach_path", layer=t, shape=arc)
    on_path = str(s.call("layer_get", layer=t)["text"]["on_path"])
    c.ok(on_path != plain, "text_attach_path changes the text layer (it follows the path now)")
    key(s, "Control_L", "z")
    c.eq(str(s.call("layer_get", layer=t)["text"]["on_path"]), plain, "Ctrl+Z puts the text back off the path")

    # --- Text on Path tool (Y): click the line, type, Esc
    n_text = len([l for l in layers_flat(s) if l["kind"] == "text"])
    pick_tool(s, "y", "TextOnPath", c)
    s.click(*cv(200, 305))
    typ(s, "Hi")
    key(s, "Escape")
    texts = [l for l in layers_flat(s) if l["kind"] == "text"]
    c.eq(len(texts), n_text + 1, "Text on Path tool: a click on the line and typing makes a text layer")
    if len(texts) > n_text:
        d = s.call("layer_get", layer=texts[-1]["id"])["text"]
        c.eq(d["text"], "Hi", "the typed words are the text")
        c.ok(d["on_path"] is not None, "the new text runs along the line")

    s.screenshot(OUT / "vs_end.png")
sys.exit(c.finish())
