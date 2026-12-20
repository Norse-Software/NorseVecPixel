"""QA-H5: 3D layers, camera, lights and motion blur by pointer: the Inspector Pro section (3D layer
switch, Z position and rotation fields, Takes light, Motion blur, Comp motion blur, Add camera, Add
light), what the agent API reports (scene_get), pixels of a turned layer and of a blurred move, and
undo. Docked layout, 1600 x 1000, a 640 x 360 page at 153 %.
"""

import hashlib
import sys

sys.path.insert(0, "tools/qa")
from qalib import *
from Xlib import X
from Xlib.ext import xtest

c = Check("effects_3d")


def wheel(s, x, y, n, down=True):
    d = s._x()
    s.move_pointer(x, y)
    for _ in range(n):
        xtest.fake_input(d, X.ButtonPress, 5 if down else 4)
        d.sync()
        xtest.fake_input(d, X.ButtonRelease, 5 if down else 4)
        d.sync()
    time.sleep(0.6)


def doc_hash(s):
    return hashlib.sha1(s.call_raw("render_document")[1][0]).hexdigest()


def scene(s):
    return s.call("scene_get")


def type_into(s, x, y, text):
    double_click(s, x, y, settle=0.5)
    key(s, "Control_L", "a")
    typ(s, text)
    key(s, "Return")


with session() as s:
    s.call("doc_new", width=640, height=360)
    s.call("persona_set", persona="Effects")
    s.call("anim_setup_set", fps=30, duration=2)
    sq = s.id("shape_add", kind="rectangle", rect=[200, 100, 120, 120], fill="#ff0000")
    s.call("layer_select", layers=[sq])
    time.sleep(1)
    s.click(1179, 756)  # Pro
    time.sleep(1)
    c.eq(scene(s)["camera"], None, "no camera before any is added")
    h_flat = doc_hash(s)

    # ---- the 3D switch
    wheel(s, 1450, 300, 12)
    s.click(1300, 368)
    time.sleep(0.8)
    L = scene(s)["layers"]
    c.ok(L and L[0]["three_d"], "the 3D layer switch makes the layer 3D")
    s.screenshot(OUT / "e3_a.png")
    c.eq(doc_hash(s), h_flat, "a 3D layer at depth 0 with no turn looks the same")

    # ---- Z position and X rotation fields at the top of the Inspector
    wheel(s, 1450, 300, 12, down=False)
    type_into(s, 1436, 434, "300")
    L = scene(s)["layers"]
    c.ok(L and abs(L[0]["z"] - 300) < 0.5, f"typing 300 into Z Position sets z ({L[0]['z'] if L else None})")
    h_z = doc_hash(s)
    c.ok(h_z != h_flat, "moving the layer away in Z changes the picture")
    type_into(s, 1436, 466, "50")
    L = scene(s)["layers"]
    c.ok(L and abs(L[0]["x_rotation"] - 50) < 0.5, f"X Rotation field turns the layer ({L[0]['x_rotation'] if L else None})")
    h_rot = doc_hash(s)
    c.ok(h_rot != h_z, "turning about X changes the picture again")
    s.screenshot(OUT / "e3_b.png")
    steps = hist(s)
    c.ok(steps.count("Change 3D settings") <= 3, f"typed numbers are one undo step each ({steps[-6:]})")
    key(s, "Control_L", "z")
    key(s, "Control_L", "z")
    L = scene(s)["layers"]
    c.ok(L and abs(L[0]["x_rotation"]) < 0.5 and abs(L[0]["z"]) < 0.5, "two undos take rotation and Z back")
    key(s, "Control_L", "Shift_L", "z")
    key(s, "Control_L", "Shift_L", "z")
    L = scene(s)["layers"]
    c.ok(L and abs(L[0]["x_rotation"] - 50) < 0.5, "two redos bring them again")

    # ---- camera and light buttons (Inspector bottom)
    wheel(s, 1450, 300, 30)
    s.click(1331, 436)  # Add camera
    time.sleep(0.8)
    sc = scene(s)
    c.ok(sc["camera"] is not None, "Add camera makes a camera layer")
    cam = sc["camera"]["layer"]
    c.ok(s.call("layer_get", layer=cam)["name"].startswith("Camera"), "the camera layer is named")
    s.call("layer_select", layers=[sq])
    time.sleep(0.8)
    wheel(s, 1450, 300, 30)
    s.click(1423, 436)  # Add light
    time.sleep(0.8)
    sc = scene(s)
    c.eq(len(sc["lights"]), 1, "Add light makes one light")
    shade = [l for l in sc["layers"] if l["layer"] == sq]
    c.ok(shade and shade[0]["lit"], "the 3D layer takes light from it")
    s.screenshot(OUT / "e3_e.png")
    key(s, "Control_L", "z")
    c.eq(len(scene(s)["lights"]), 0, "undo removes the light in one step")
    key(s, "Control_L", "z")
    c.ok(scene(s)["camera"] is None, "undo removes the camera")

    # ---- motion blur: a second layer moving fast, own switch + comp switch by pointer
    s.call("layer_3d", layer=sq, enabled=False)
    mb = s.id("shape_add", kind="rectangle", rect=[0, 150, 60, 60], fill="#0000ff")
    s.call("anim_set", layer=mb, prop="position", keys=[0, 30, 180, 30, 630, 180])
    s.call("layer_select", layers=[mb])
    s.call("anim_time_set", frame=15)
    time.sleep(0.8)

    def colours_along_row():
        return len({px(s, x, 180) for x in range(0, 640, 2)})

    n_off = colours_along_row()
    wheel(s, 1450, 300, 30)
    s.click(1370, 368)  # Motion blur (this layer)
    time.sleep(0.5)
    s.click(1292, 402)  # Comp motion blur
    time.sleep(0.8)
    sc = scene(s)
    c.ok(sc["motion_blur"]["enabled"], "the Comp motion blur switch is on")
    me = [l for l in sc["layers"] if l["layer"] == mb]
    c.ok(me and me[0]["motion_blur"], "the layer's own Motion blur switch is on")
    c.ok(me and me[0]["samples"] > 1, f"the layer uses several time samples at frame 15 ({me[0]['samples'] if me else None})")
    n_on = colours_along_row()
    c.ok(n_on > n_off, f"the moving square is smeared (colours along its row {n_off} -> {n_on})")
    s.screenshot(OUT / "e3_f.png")
    key(s, "Control_L", "z")
    c.ok(not scene(s)["motion_blur"]["enabled"], "undo takes the comp switch back")

sys.exit(c.finish())
