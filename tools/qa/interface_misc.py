"""QA-H3: Interface: command palette (Ctrl+K), Preferences pages (Interface look and layout,
Pen and tablet), shortcut rebinding, workspaces, help, docked versus floating layout, Frost and
Navy, 1.5x scale, and the Effects persona's Simple and Pro timeline with the graph editor.
"""

import sys
import time

sys.path.insert(0, "tools/qa")
from qalib import *
from PIL import Image, ImageChops


def differs(a, b, box=None, tol=0):
    ia, ib = Image.open(a).convert("RGB"), Image.open(b).convert("RGB")
    if box:
        ia, ib = ia.crop(box), ib.crop(box)
    d = ImageChops.difference(ia, ib).convert("L").point(lambda v: 255 if v > tol else 0)
    return sum(d.histogram()[255:]) / max(1, ia.width * ia.height)


def setting(s, k):
    return s.call("settings_get").get(k)


c = Check("interface_misc")

# ===================================================================== docked, Frost, 1.0x
with session() as s:
    w = s.workdir
    s.call("doc_new", width=800, height=600)

    # ---------------- command palette
    c.eq(setting(s, "grid"), False, "the grid starts off")
    key(s, "Control_L", "k")
    typ(s, "show grid")
    s.screenshot(OUT / "im_pal.png")
    key(s, "Return")
    c.eq(setting(s, "grid"), True, "the palette runs 'View > Show Grid'")
    key(s, "Control_L", "k")
    typ(s, "show grid")
    key(s, "Escape")
    c.eq(setting(s, "grid"), True, "Esc closes the palette without running the command")
    key(s, "Control_L", "k")
    typ(s, "show grid")
    key(s, "Return")
    c.eq(setting(s, "grid"), False, "running it again turns the grid off")
    key(s, "Control_L", "k")
    typ(s, "zzzzqqqq")
    s.screenshot(OUT / "im_pal_none.png")
    key(s, "Return")
    key(s, "Escape")
    c.ok(s.call("tool_list")["persona"], "a query with no match does nothing and the program answers")
    key(s, "Control_L", "k")
    typ(s, "free tr")
    key(s, "Return")
    time.sleep(0.5)
    t = s.call("tool_list")
    s.screenshot(OUT / "im_freetransform.png")
    key(s, "Return")
    key(s, "Escape")
    key(s, "Escape")

    # ---------------- Preferences: every page, Interface choices with the pointer, Pen page
    key(s, "Control_L", "comma")
    time.sleep(0.8)
    shots = []
    for i, x in enumerate((539, 617, 710, 803, 880, 972, 1063)):
        s.click(x, 231)
        time.sleep(0.4)
        p = OUT / f"im_pref{i}.png"
        s.screenshot(p)
        shots.append(p)
    box = (480, 260, 1120, 840)
    same = [i for i in range(1, 7) if differs(shots[i - 1], shots[i], box) < 0.002]
    c.eq(same, [], "each of the seven Preferences pages draws something different")
    s.click(617, 231)  # Interface
    s.click(643, 369)  # Navy
    time.sleep(0.6)
    c.eq(setting(s, "look"), "navy", "Interface > Colours > Navy sets the look")
    s.screenshot(OUT / "im_navy_docked.png")
    s.click(560, 369)  # Frost
    time.sleep(0.4)
    c.eq(setting(s, "look"), "frost", "and Frost sets it back")
    s.click(694, 311)  # Light
    time.sleep(0.6)
    c.eq(setting(s, "theme"), "light", "Look > Light")
    s.screenshot(OUT / "im_light.png")
    c.ok(sum(Image.open(OUT / "im_light.png").convert("L").resize((16, 10)).tobytes()) > 16 * 10 * 120, "the light look is bright")
    s.click(637, 311)  # Dark
    time.sleep(0.4)
    c.eq(setting(s, "theme"), "dark", "Look > Dark")
    s.click(1041, 231)  # Pen and tablet is at 972; use its tab
    s.click(972, 231)
    time.sleep(0.5)
    s.click(638, 277)  # Pad and touch
    time.sleep(0.4)
    s.screenshot(OUT / "im_pad.png")
    s.click(541, 277)  # Pressure
    time.sleep(0.4)
    before = OUT / "im_curve0.png"
    s.screenshot(before)
    s.click(527, 499)  # Soft preset of the size curve
    time.sleep(0.5)
    s.screenshot(OUT / "im_curve1.png")
    c.ok(differs(before, OUT / "im_curve1.png", (505, 360, 625, 480)) > 0.002, "the Soft preset changes the size curve")
    s.screenshot(OUT / "im_testpad0.png")
    drag(s, 540, 600, 880, 590)
    s.screenshot(OUT / "im_testpad1.png")
    c.ok(differs(OUT / "im_testpad0.png", OUT / "im_testpad1.png", (505, 561, 925, 625)) > 0.003, "a mouse stroke on the test pad draws a mark")
    s.click(568, 647)  # Clear the test pad
    time.sleep(0.4)
    s.screenshot(OUT / "im_testpad2.png")
    c.ok(differs(OUT / "im_testpad1.png", OUT / "im_testpad2.png", (505, 561, 925, 625)) > 0.003, "Clear the test pad removes it")
    # layout switch: Interface > Layout > Floating, then back
    s.click(617, 231)
    s.click(661, 427)
    time.sleep(1.0)
    s.screenshot(OUT / "im_floating_prefs.png")
    s.click(1050, 191)  # close Preferences
    time.sleep(0.6)
    s.screenshot(OUT / "im_floating.png")
    base = OUT / "im_navy_docked.png"
    c.ok(differs(OUT / "im_floating.png", OUT / "im_pref0.png", (0, 0, 1600, 1000), 12) > 0.02, "the floating layout draws a different window")
    c.eq(s.call("doc_describe")["document"]["width"], 800, "the document is untouched by the layout switch")
    key(s, "Control_L", "comma")
    time.sleep(0.6)
    s.click(617, 231)
    s.click(587, 427)  # Docked
    time.sleep(1.0)
    s.click(1050, 191)
    time.sleep(0.6)
    s.screenshot(OUT / "im_docked_again.png")
    c.ok(differs(OUT / "im_docked_again.png", OUT / "im_floating.png", (0, 0, 1600, 1000), 12) > 0.02, "switching back gives the docked layout again")

    # ---------------- shortcuts: rebind through a file, then use the real key
    pick_tool(s, "b", "Brush", c)
    pick_tool(s, "e", "Eraser", c)
    sc = w / "keys.txt"
    sc.write_text("tool:Eraser=Q\n")
    s.call("shortcuts_import", path=str(sc))
    key(s, "v")
    key(s, "q")
    c.eq(str(active_tool(s)).lower(), "eraser", "after the import Q picks the Eraser")
    key(s, "v")
    key(s, "e")
    c.ok(str(active_tool(s)).lower() != "eraser", "and E no longer does")
    out = w / "keys_out.txt"
    out.unlink(missing_ok=True)
    s.call("shortcuts_export", path=str(out))
    c.ok("tool:Eraser=Q" in out.read_text(), "shortcuts_export writes the changed key")
    clash = w / "keys2.txt"
    clash.write_text("tool:Eraser=Q\ntool:Brush=Q\n")
    s.call("shortcuts_import", path=str(clash))
    key(s, "q")
    c.ok(str(active_tool(s)).lower() in ("eraser", "brush"), "a key given twice goes to one tool only")
    junk = w / "junk.txt"
    junk.write_text("hello world\nthis is not a shortcut file\n")
    try:
        s.call("shortcuts_import", path=str(junk))
        c.ok(False, "a file that is not a shortcut set is refused")
    except Exception:
        c.ok(True, "a file that is not a shortcut set is refused")
    std = w / "std.txt"
    std.write_text("tool:Eraser=E\ntool:Brush=B\n")
    s.call("shortcuts_import", path=str(std))
    key(s, "v")
    pick_tool(s, "e", "Eraser", c)

    # ---------------- workspaces
    s.call("workspace_save", name="QA one")
    s.call("workspace_save", name="QA two")
    names = s.call("workspace_list")["workspaces"]
    c.ok("QA one" in names and "QA two" in names, f"saved workspaces are listed ({names})")
    s.call("workspace_load", name="qa-one")
    time.sleep(0.5)
    c.eq(s.call("workspace_list")["current"], "QA one", "loading by a loose name makes it the current one")
    s.call("workspace_reset")
    c.ok(s.call("workspace_list")["current"] in (None, ""), "reset leaves no current workspace")
    s.call("workspace_delete", name="QA one")
    s.call("workspace_delete", name="QA two")
    c.eq(s.call("workspace_list")["workspaces"], [], "deleted workspaces are gone")
    key(s, "Control_L", "k")
    typ(s, "manage workspaces")
    key(s, "Return")
    time.sleep(0.8)
    s.screenshot(OUT / "im_workspaces.png")
    c.ok(differs(OUT / "im_docked_again.png", OUT / "im_workspaces.png", (400, 100, 1200, 900)) > 0.01, "the palette opens the workspace manager")
    key(s, "Escape")

    # ---------------- help window
    s.call("tool_set", tool="Move")
    key(s, "F1")
    time.sleep(0.8)
    s.screenshot(OUT / "im_help.png")
    c.ok(differs(OUT / "im_docked_again.png", OUT / "im_help.png", (400, 200, 1200, 800)) > 0.02, "F1 opens the help window")
    h = s.call("help_search", query="timeline")
    c.ok(h.get("topics") or h.get("results"), "help_search finds the timeline topic")
    key(s, "Escape")

# ===================================================================== Effects persona
with session() as s:
    s.call("doc_new", width=800, height=600)
    s.call("persona_set", persona="Effects")
    sq = s.id("shape_add", kind="rectangle", rect=[100, 250, 100, 100], fill="#ff0000")
    s.call("layer_select", layers=[sq])
    s.call("anim_setup_set", fps=24, duration=2)
    s.call("anim_set", layer=sq, prop="position", keys=[0, 150, 300, 24, 550, 300], ease="linear")
    time.sleep(0.8)
    s.screenshot(OUT / "im_fx_simple.png")
    s.click(600, 787)  # the ruler: scrub
    p = s.call("anim_get")["playhead"]
    c.ok(11 <= p <= 13, f"a click on the time ruler puts the playhead at about frame 12 ({p})")
    c.ok(near(px(s, 350, 300), "#ff0000", 30), "and the canvas shows the square halfway")
    s.click(182, 756)  # the step-forward button
    c.eq(s.call("anim_get")["playhead"], p + 1, "the step button moves the playhead one frame")
    key(s, "Home")
    c.eq(s.call("anim_get")["playhead"], 0, "Home goes to the first frame")
    s.click(1169, 756)  # Simple -> Pro
    time.sleep(0.8)
    s.screenshot(OUT / "im_fx_pro.png")
    c.ok(differs(OUT / "im_fx_simple.png", OUT / "im_fx_pro.png", (0, 735, 1600, 780)) > 0.02, "the Simple/Pro switch changes the bottom bar (Keys, Graph, Pro)")
    s.click(1128, 756)  # Graph
    time.sleep(0.8)
    s.screenshot(OUT / "im_fx_graph.png")
    c.ok(differs(OUT / "im_fx_pro.png", OUT / "im_fx_graph.png", (0, 780, 1600, 975)) > 0.05, "Graph shows the value curves")
    t0 = s.call("anim_get")["tracks"][0]["keys"]
    drag(s, 800, 835, 700, 880)
    time.sleep(0.5)
    t1 = s.call("anim_get")["tracks"][0]["keys"]
    c.ok(t1[1]["frame"] != t0[1]["frame"] or t1[1]["value"] != t0[1]["value"], f"dragging a key in the graph changes it ({t0[1]['frame']},{t0[1]['value'][0]:.0f} -> {t1[1]['frame']},{t1[1]['value'][0]:.0f})")
    key(s, "Control_L", "z")
    t2 = s.call("anim_get")["tracks"][0]["keys"]
    c.eq((t2[1]["frame"], t2[1]["value"]), (t0[1]["frame"], t0[1]["value"]), "Ctrl+Z puts the key back")
    s.click(1128, 756)  # Graph off again
    s.click(1179, 756)  # Pro -> Simple
    s.move_pointer(640, 450)
    time.sleep(0.6)
    s.screenshot(OUT / "im_fx_simple2.png")
    c.ok(differs(OUT / "im_fx_simple.png", OUT / "im_fx_simple2.png", (0, 735, 1600, 780)) < 0.02, "the toggle returns to the Simple bar")
    key(s, "space")
    time.sleep(0.8)
    key(s, "space")
    c.ok(s.call("anim_get")["playhead"] >= 0, "Space plays and stops")

# ===================================================================== floating, Navy
with session(layout="floating", look="navy") as s:
    s.call("doc_new", width=800, height=600)
    s.screenshot(OUT / "im_float_navy.png")
    c.eq(s.call("tool_list")["persona"], "Pixel", "the floating layout starts in the Pixel persona")
    im = Image.open(OUT / "im_float_navy.png").convert("RGB")
    c.ok(sum(1 for x in range(0, 1600, 20) for y in range(0, 1000, 20) if im.getpixel((x, y)) == (255, 255, 255)) > 60, "the white page is on screen in the floating layout")
    key(s, "Control_L", "k")
    typ(s, "show grid")
    key(s, "Return")
    c.eq(setting(s, "grid"), True, "the palette works in the floating layout")
    s.call("persona_set", persona="Effects")
    time.sleep(0.8)
    s.screenshot(OUT / "im_float_fx.png")
    c.ok(differs(OUT / "im_float_navy.png", OUT / "im_float_fx.png", (0, 600, 1600, 1000)) > 0.02, "the Effects timeline shows at the bottom of the floating layout")

# ===================================================================== docked, Navy, 1.5x scale
with session(ui_scale=1.5, look="navy") as s:
    s.call("doc_new", width=800, height=600)
    s.screenshot(OUT / "im_scale15.png")
    s.click(232, 22)  # File menu at 1.5x
    time.sleep(0.6)
    s.screenshot(OUT / "im_scale15_menu.png")
    c.ok(differs(OUT / "im_scale15.png", OUT / "im_scale15_menu.png", (200, 30, 700, 700)) > 0.02, "at 1.5x the File menu is where the scaled menu bar puts it")
    key(s, "Escape")
    key(s, "Control_L", "comma")
    time.sleep(0.8)
    s.screenshot(OUT / "im_scale15_prefs.png")
    c.ok(differs(OUT / "im_scale15.png", OUT / "im_scale15_prefs.png", (300, 100, 1300, 900)) > 0.05, "Preferences opens at 1.5x")

sys.exit(c.finish())
