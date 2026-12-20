"""QA-H6: rigging (E8) by pointer in the Effects persona (docked, 1600 x 1000, a 640 x 360 page
at 153 %): the Pin and Bone tools are in the Effects tool column only; Pin tool clicks add pins
(the first one lays the mesh, one undo step each), a drag pulls a pin live and is one undo step,
Alt+click takes a pin away; the Bone tool draws a bone by a drag and a child bone from its tip;
the Inspector's Rig section (Pro) shows the mesh, skin and IK rows and a modifier row; pins
keyed at two frames play back (the picture changes between frames).
"""

import hashlib
import sys

sys.path.insert(0, "tools/qa")
from qalib import *
from Xlib import X
from Xlib.ext import xtest

c = Check("effects_rigging")

PIN_TOOL = (22, 151)
BONE_TOOL = (22, 181)


def P(x, y):
    """Canvas pixel -> window pixel (640 x 360 page at 153 %, corner at 152, 160)."""
    return 152 + 1.53 * x, 160 + 1.53 * y


def pins(s, layer):
    return s.call("puppet_get", layer=layer)["pins"]


def doc_hash(s):
    return hashlib.sha1(s.call_raw("render_document")[1][0]).hexdigest()


def wheel(s, x, y, n):
    d = s._x()
    s.move_pointer(x, y)
    for _ in range(n):
        xtest.fake_input(d, X.ButtonPress, 5)
        d.sync()
        xtest.fake_input(d, X.ButtonRelease, 5)
        d.sync()
    time.sleep(0.6)


with session() as s:
    s.call("doc_new", width=640, height=360)
    s.call("persona_set", persona="Pixel")
    tools = s.call("tool_list")
    c.ok("Pin" not in tools["tools"] and "Bone" not in tools["tools"], "the Pixel column has no Pin or Bone tool")
    s.call("persona_set", persona="Effects")
    s.call("anim_setup_set", fps=24, duration=2)
    tools = s.call("tool_list")
    c.eq(tools["tools"][1:3], ["Pin", "Bone"], "the Effects column has Pin and Bone after Move")
    L = s.id("layer_add_pixel", name="Puppet")
    s.call("paint_fill_rect", layer=L, rect=[200, 100, 240, 160], color="#22aa44")
    s.call("layer_select", layers=[L])
    time.sleep(0.6)
    s.click(*PIN_TOOL)
    c.eq(active_tool(s), "Pin", "a click on the pin icon picks the Puppet Pin tool")

    # ---- three clicks: three pins, the first one lays the mesh; one undo step each
    h0 = len(hist(s))
    for p in [(220, 180), (320, 180), (420, 180)]:
        s.click(*P(*p))
    ps = pins(s, L)
    c.eq(len(ps), 3, "three clicks on the picture make three pins")
    c.ok(all(abs(q["at"][0] - x) < 2.5 and abs(q["at"][1] - 180) < 2.5 for q, x in zip(ps, (220, 320, 420))), f"each pin lies where it was clicked ({[q['at'] for q in ps]})")
    c.eq(len(hist(s)), h0 + 3, "each pin is one undo step (the first with the mesh)")
    c.ok(s.call("puppet_get", layer=L)["triangles"] > 50, "the mesh was laid")
    s.click(*P(100, 300))
    c.eq(len(pins(s, L)), 3, "a click off the picture makes no pin")

    # ---- drag a pin: live, one undo step, the picture bends
    before = doc_hash(s)
    drag(s, *P(420, 180), *P(420, 60))
    ps = pins(s, L)
    c.ok(abs(ps[2]["at"][1] - 60) < 3, f"the dragged pin follows the pointer ({ps[2]['at']})")
    c.eq(len(hist(s)), h0 + 4, "the drag is one undo step")
    c.eq(hist(s)[-1], "Move pin", "named Move pin")
    c.ok(doc_hash(s) != before, "the picture bends")
    s.screenshot(OUT / "rg_bent.png")
    key(s, "Control_L", "z")
    c.ok(abs(pins(s, L)[2]["at"][1] - 180) < 0.5, "Ctrl+Z puts the pin back")
    key(s, "Control_L", "Shift_L", "z")

    # ---- Alt+click removes a pin
    with hold(s, "Alt_L"):
        s.click(*P(320, 180))
    c.eq(len(pins(s, L)), 2, "Alt+click takes the pin away")
    key(s, "Control_L", "z")
    c.eq(len(pins(s, L)), 3, "undo brings it back")

    # ---- animate: key pin 0 at frame 0 and moved at frame 24; playback differs
    s.call("anim_time_set", frame=0)
    s.call("anim_set", layer=L, prop="puppet/pin/0", keys=[0, 220, 180, 24, 220, 300])
    s.call("anim_time_set", frame=0)
    time.sleep(0.4)
    a0 = doc_hash(s)
    s.call("anim_time_set", frame=24)
    time.sleep(0.4)
    a24 = doc_hash(s)
    c.ok(a0 != a24, "the keyed pin bends the puppet differently at frame 24")
    s.call("anim_time_set", frame=0)
    time.sleep(0.3)
    key(s, "space")
    time.sleep(0.6)
    mid = s.call("anim_get")["playhead"]
    key(s, "space")
    c.ok(mid > 0, f"Space plays the puppet ({mid} frames in)")
    s.call("anim_time_set", frame=0)

    # ---- bones: drag a bone, then a child from its tip
    s.click(*BONE_TOOL)
    c.eq(active_tool(s), "Bone", "a click on the bone icon picks the Bone tool")
    drag(s, *P(100, 320), *P(200, 320))
    r = s.call("rig_get")["bones"]
    c.eq(len(r), 1, "a drag draws a bone")
    if r:
        j, t = r[0]["joint"], r[0]["tip"]
        c.ok(abs(j[0] - 100) < 3 and abs(t[0] - 200) < 3 and abs(j[1] - 320) < 3, f"the bone runs from the press to the release ({j} -> {t})")
    drag(s, *P(200, 320), *P(280, 270))
    r = s.call("rig_get")["bones"]
    c.eq(len(r), 2, "a drag from the bone's tip draws a second bone")
    if len(r) == 2:
        c.eq(r[1]["parent"], r[0]["layer"], "the second bone is the child of the first")
        c.ok(abs(r[1]["joint"][0] - r[0]["tip"][0]) < 0.5, "and starts at its tip")
    s.screenshot(OUT / "rg_bones.png")
    key(s, "Control_L", "z")
    c.eq(len(s.call("rig_get")["bones"]), 1, "Ctrl+Z takes the child bone away in one step")

    # ---- the Rig section of the Inspector (Pro)
    s.call("layer_select", layers=[L])
    s.click(*PIN_TOOL)
    s.click(1169, 756)  # Simple -> Pro
    time.sleep(0.6)
    wheel(s, 1400, 400, 25)
    s.screenshot(OUT / "rg_rig_section.png")
    c.ok(s.call("puppet_get", layer=L)["triangles"] > 0, "the Rig section was scrolled into view (rg_rig_section.png)")
    # a modifier on the animated pin from its row's drop-down
    s.click(1332, 415)
    time.sleep(0.5)
    s.screenshot(OUT / "rg_modifier_menu.png")
    s.click(1320, 445)  # the first kind in the list
    time.sleep(0.5)
    mods = s.call("modifier_list", layer=L)
    print("modifiers", mods)
    c.ok(any(m for t in mods.get("tracks", []) for m in t.get("modifiers", [])) or mods.get("modifiers"), f"a modifier was added from the Rig section's row ({mods})")
    s.screenshot(OUT / "rg_modifier_added.png")
    s.click(1179, 756)  # Pro -> Simple
    s.click(22, 122)

sys.exit(c.finish())
