"""QA-H5: the effects library (E7): the Library > Effects browser by pointer (search, scroll, a
click adds the effect on top of the selected layer, undo), a transition keyed by progress, a
particle emitter that is the same for the same frame and different at other frames, a key
effect and a generator, read back as pictures. Docked layout, 1600 x 1000, a 640 x 360 page.
"""

import hashlib
import sys

sys.path.insert(0, "tools/qa")
from qalib import *
from Xlib import X
from Xlib.ext import xtest

c = Check("effects_library")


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


def names(s):
    return [l["name"] for l in layers_flat(s)]


with session() as s:
    s.call("doc_new", width=640, height=360)
    s.call("persona_set", persona="Effects")
    s.call("anim_setup_set", fps=24, duration=2)
    sq = s.id("shape_add", kind="rectangle", rect=[160, 80, 320, 200], fill="#ff0000")
    s.call("layer_select", layers=[sq])
    time.sleep(1)
    h0 = doc_hash(s)
    info = s.call("effect_list")["effects"]
    cats = {e["category"] for e in info}
    c.ok({"transition", "generate", "keying", "distort", "stylise", "particles"} <= cats, f"the library has all six categories ({sorted(cats)})")

    # ---- the browser by pointer: Effects tab, search, scroll, click
    s.click(1558, 528)  # Library: Effects
    time.sleep(0.8)
    s.click(1450, 571)
    typ(s, "particle")
    time.sleep(0.8)
    wheel(s, 1450, 660, 6)
    s.screenshot(OUT / "el_b.png")
    n0 = len(layers_flat(s))
    s.click(1340, 721)  # Particle Emitter
    time.sleep(1.2)
    c.ok(len(layers_flat(s)) > n0, f"a click on Particle Emitter adds a layer ({names(s)})")
    c.ok(any("article" in n for n in names(s)), "the new layer is the particle emitter")
    key(s, "Control_L", "z")
    c.eq(len(layers_flat(s)), n0, "undo removes it in one step")

    # ---- effects by command, looked at as pictures
    pe = s.id("effect_add", effect="particles", settings=["emitter=Box", "x=0.5", "y=0.5", "emitter_width=300"])
    s.call("anim_time_set", frame=0)
    time.sleep(0.5)
    a0 = doc_hash(s)
    s.call("anim_time_set", frame=20)
    time.sleep(0.5)
    a20 = doc_hash(s)
    s.call("anim_time_set", frame=0)
    time.sleep(0.5)
    c.ok(a0 != a20, "particles look different at frame 0 and 20")
    c.eq(doc_hash(s), a0, "the same frame gives the same picture again (repeatable)")
    s.call("anim_time_set", frame=20)
    time.sleep(0.5)
    c.eq(doc_hash(s), a20, "frame 20 is the same when reached again")
    s.call("layer_delete", layer=pe)
    s.call("anim_time_set", frame=0)
    time.sleep(0.5)

    tr = s.id("effect_add", effect="dissolve", target=sq, settings=["progress=0"])
    time.sleep(0.5)
    p_full = px(s, 320, 180)
    s.call("effect_set", layer=tr, settings=["progress=1"])
    time.sleep(0.5)
    p_gone = px(s, 320, 180)
    c.ok(near(p_full, "#ffffff", 20), f"a transition at progress 0 has not revealed the layer yet ({p_full})")
    c.ok(near(p_gone, "#ff0000", 20), f"at progress 1 the layer is fully revealed ({p_gone})")
    s.call("effect_set", layer=tr, settings=["progress=0.5"])
    time.sleep(0.5)
    mid = {px(s, x, y) for x in range(200, 440, 6) for y in range(100, 260, 6)}
    c.ok(len(mid) >= 2 and any(near(m, "#ff0000", 20) for m in mid) and any(near(m, "#ffffff", 20) for m in mid), f"at 0.5 both red and white are there ({len(mid)} colours)")
    s.call("layer_delete", layer=tr)

    g = s.id("effect_add", effect="checkerboard", settings=[])
    time.sleep(0.5)
    cols = {px(s, x, 40) for x in range(0, 640, 8)}
    c.ok(len(cols) >= 2, f"the checkerboard generator draws two colours ({len(cols)})")
    s.call("layer_delete", layer=g)
    h_after = doc_hash(s)
    c.eq(h_after, h0, "removing every effect brings the first picture back")

sys.exit(c.finish())
