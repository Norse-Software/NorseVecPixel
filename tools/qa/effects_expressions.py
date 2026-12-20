"""QA-H6: expressions (E9) by pointer and keys in the Effects persona (docked, Frost, 1600 x 1000,
a 640 x 360 page): Alt-click on an Inspector stopwatch and the `=` button open the editor, a
wiggle typed into it, a syntax mistake shown inline with its line and column, the On switch,
Remove, the pick-whip dragged from the editor and from an Inspector row's `@` onto another
property, the `=` mark in the timeline (accent when on, dim when switched off), scrubbing read
back through the agent API, undo steps; then the dashed expression curve in the graph editor and
the dashed motion path, compared with the expression off as pictures.
"""

import sys

sys.path.insert(0, "tools/qa")
from qalib import *
from PIL import Image, ImageChops

c = Check("effects_expressions")

# Inspector rows (docked 1600 x 1000, Effects persona, a shape layer selected).
ROW = {"anchor": 178, "position": 210, "scale": 242, "rotation": 274, "skew": 306, "opacity": 338}
STOPWATCH_X = 1258
LABEL_X = 1315
EQ_X = 1530      # the `=` button column (one column for every row)
WHIP_X = 1546    # the `@` pick-whip column
# The button column follows the widest numbers of the shown layer: Lead's numbers are short.
EQ_LEAD, WHIP_LEAD = 1514, 1530
EDITOR_TEXT = (800, 455)
EDITOR_APPLY = (952, 630)
EDITOR_REMOVE = (638, 630)
EDITOR_SWITCH = (611, 575)
EDITOR_WHIP = (630, 541)


def expr(s, layer, prop):
    return s.call("expression_get", layer=layer, prop=prop)


def diff_pixels(a, b, box):
    d = ImageChops.difference(Image.open(a).convert("RGB").crop(box), Image.open(b).convert("RGB").crop(box))
    return sum(1 for p in d.getdata() if max(p) > 40)


with session() as s:
    s.call("doc_new", width=640, height=360)
    s.call("persona_set", persona="Effects")
    s.call("anim_setup_set", fps=24, duration=3)
    lead = s.id("shape_add", kind="rectangle", rect=[40, 140, 80, 80], fill="#ff0000", name="Lead")
    fol = s.id("shape_add", kind="ellipse", rect=[300, 140, 80, 80], fill="#0000ff", name="Follow")
    s.call("layer_select", layers=[fol])
    time.sleep(1)
    key(s, "p")
    s.screenshot(OUT / "ex_start.png")

    # ---- Alt-click on the Position stopwatch opens the editor, `value` = one undo step
    h0 = len(hist(s))
    with hold(s, "Alt_L"):
        s.click(STOPWATCH_X, ROW["position"])
    time.sleep(0.6)
    e = expr(s, fol, "position")
    c.eq(e.get("expression"), "value", "Alt-click on the stopwatch gives Position the expression `value`")
    c.eq(len(hist(s)), h0 + 1, "opening the editor on a new property is one undo step")
    s.screenshot(OUT / "ex_editor.png")

    # ---- a mistake shows inline with line and column; Apply refuses it
    s.click(*EDITOR_TEXT)
    key(s, "Control_L", "a")
    typ(s, "wiggle(2, 30")
    time.sleep(0.5)
    s.screenshot(OUT / "ex_mistake.png")
    im = Image.open(OUT / "ex_mistake.png").convert("RGB")
    red = sum(1 for x in range(595, 1000) for y in range(505, 522) if (lambda p: p[0] > 180 and p[1] < 120)(im.getpixel((x, y))))
    c.ok(red > 30, f"the mistake is shown in red under the text ({red} red pixels)")
    c.eq(active_tool(s), "Move", "typing in the editor does not pick tools (w, i, g, l, e)")
    s.click(*EDITOR_APPLY)
    e = expr(s, fol, "position")
    c.ok(e.get("problem") and e["problem"].get("line") == 1 and e["problem"].get("column") == 13,
         f"Apply keeps the text but the expression is off with its mistake ({e.get('problem')})")
    c.eq([round(v) for v in e["value"]], [340, 180], "while it is off the keyed value shows")

    # ---- a wiggle applied; scrubbing changes the value, the same frame gives the same value
    s.click(*EDITOR_TEXT)
    key(s, "End")
    typ(s, ")")
    s.click(EDITOR_APPLY[0], EDITOR_APPLY[1] + 22)  # the "Now off" line moved the footer down
    time.sleep(0.4)
    c.eq(expr(s, fol, "position").get("expression"), "wiggle(2, 30)", "Apply sets the typed wiggle")
    vals = []
    for f in (0, 12, 30, 12):
        s.call("anim_time_set", frame=f)
        vals.append(tuple(round(v, 3) for v in expr(s, fol, "position")["value"]))
    c.ok(len(set(vals[:3])) == 3, f"the wiggle moves the layer while scrubbing ({vals[:3]})")
    c.eq(vals[3], vals[1], "the same frame gives the same wiggle again")
    c.ok(all(abs(v[0] - 340) <= 30.5 and abs(v[1] - 180) <= 30.5 for v in vals), "the wiggle stays within its amount")
    s.call("anim_time_set", frame=0)

    # ---- the `=` mark of the timeline (accent green, left of the value)
    s.screenshot(OUT / "ex_timeline_on.png")
    im = Image.open(OUT / "ex_timeline_on.png").convert("RGB")
    green = [x for x in range(120, 262) for y in range(842, 857) if (lambda p: p[1] > 150 and p[0] < 120 and p[2] < 150)(im.getpixel((x, y)))]
    c.ok(green, "the timeline row shows the green = mark")
    c.ok(green and max(green) < 172, f"the mark sits left of the value text (ends at x {max(green) if green else None})")

    # ---- the On switch: off = keyed value, dim mark; on again
    s.click(*EDITOR_SWITCH)
    time.sleep(0.4)
    e = expr(s, fol, "position")
    c.eq(e.get("on"), False, "the On switch turns the expression off")
    c.eq([round(v) for v in e["value"]], [340, 180], "switched off, the keyed value shows")
    s.screenshot(OUT / "ex_timeline_off.png")
    im = Image.open(OUT / "ex_timeline_off.png").convert("RGB")
    green_off = [x for x in range(120, 262) for y in range(842, 857) if (lambda p: p[1] > 150 and p[0] < 120 and p[2] < 150)(im.getpixel((x, y)))]
    c.ok(not green_off, "switched off, the timeline mark is no longer green")
    s.click(*EDITOR_SWITCH)
    c.eq(expr(s, fol, "position").get("on"), True, "and on again")

    # ---- pick-whip from the editor onto the Lead layer's Position label
    s.click(*EDITOR_TEXT)
    key(s, "Control_L", "a")
    typ(s, "value")
    s.click(44, 877)  # the Lead row of the timeline selects it; the editor stays
    time.sleep(0.6)
    drag(s, *EDITOR_WHIP, LABEL_X, ROW["position"], steps=20)
    time.sleep(0.4)
    s.screenshot(OUT / "ex_whip_editor.png")
    s.click(*EDITOR_APPLY)
    time.sleep(0.4)
    e = expr(s, fol, "position")
    c.eq(e.get("expression"), 'layer("Lead").position', "the editor's pick-whip dropped on Lead's Position links to it")
    c.eq([round(v) for v in e["value"]], [80, 180], "Follow now stands where Lead is")

    # ---- a broken link (Lead renamed) turns the expression off by itself: the mark is red
    s.call("layer_rename", layer=lead, name="Leader")
    time.sleep(0.6)
    e = expr(s, fol, "position")
    c.ok(e.get("problem"), f"renaming Lead breaks the link and is reported ({e.get('problem')})")
    s.screenshot(OUT / "ex_timeline_problem.png")
    im = Image.open(OUT / "ex_timeline_problem.png").convert("RGB")
    redm = [x for x in range(120, 262) for y in range(842, 857) if (lambda p: p[0] > 170 and p[1] < 110 and p[2] < 110)(im.getpixel((x, y)))]
    c.ok(redm, "the timeline mark turns red")
    s.call("layer_rename", layer=lead, name="Lead")
    time.sleep(0.4)
    c.ok(not expr(s, fol, "position").get("problem"), "the old name brings the link back")

    # ---- pick-whip from an Inspector row's `@` (Lead's Rotation) onto its Skew label
    drag(s, WHIP_LEAD, ROW["rotation"], LABEL_X, ROW["skew"], steps=20)
    time.sleep(0.4)
    c.eq(expr(s, lead, "rotation").get("expression"), 'layer("Lead").skew', "the row's @ dropped on Skew writes layer(\"Lead\").skew")

    # ---- the `=` button of a row opens the editor on that property
    s.click(EQ_LEAD, ROW["opacity"])
    time.sleep(0.6)
    s.screenshot(OUT / "ex_eq_button.png")
    c.eq(expr(s, lead, "opacity").get("expression"), "value", "the = button gives Opacity an expression and opens the editor")

    # ---- Remove takes it away and closes the editor; undo brings it back
    h1 = len(hist(s))
    s.click(*EDITOR_REMOVE)
    time.sleep(0.4)
    c.ok(expr(s, lead, "opacity").get("expression") in (None, ""), "Remove takes the expression away")
    c.eq(len(hist(s)), h1 + 1, "Remove is one undo step")
    s.call("history_undo")
    c.eq(expr(s, lead, "opacity").get("expression"), "value", "undo brings it back")

    # ---- dashed curves: graph editor and motion path differ with the expression on
    s.call("layer_select", layers=[lead])
    s.call("anim_set", layer=lead, prop="position", keys=[0, 80, 180, 48, 500, 180])
    s.call("expression_set", layer=lead, prop="position", expression="value")
    s.call("anim_time_set", frame=0)
    time.sleep(0.5)
    s.click(1169, 756)  # Simple -> Pro
    time.sleep(0.4)
    s.click(1128, 756)  # Graph
    time.sleep(0.8)
    s.screenshot(OUT / "ex_graph_plain.png")
    s.call("expression_set", layer=lead, prop="position", expression="value + [0, wiggle(3, 60)[1] - value[1]]")
    time.sleep(0.8)
    s.screenshot(OUT / "ex_graph_expr.png")
    n = diff_pixels(OUT / "ex_graph_plain.png", OUT / "ex_graph_expr.png", (10, 815, 1590, 970))
    c.ok(n > 200, f"the graph editor shows the expression's dashed curve ({n} pixels differ)")
    s.click(1128, 756)  # back to keys
    time.sleep(0.4)
    s.call("expression_set", layer=lead, prop="position", expression="value")
    time.sleep(0.6)
    s.screenshot(OUT / "ex_path_plain.png")
    s.call("expression_set", layer=lead, prop="position", expression="value + [0, wiggle(3, 60)[1] - value[1]]")
    time.sleep(0.8)
    s.screenshot(OUT / "ex_path_expr.png")
    n = diff_pixels(OUT / "ex_path_plain.png", OUT / "ex_path_expr.png", (150, 160, 1120, 710))
    c.ok(n > 300, f"the canvas shows the expression's dashed motion path ({n} pixels differ)")
    s.click(1179, 756)  # Pro -> Simple

sys.exit(c.finish())
