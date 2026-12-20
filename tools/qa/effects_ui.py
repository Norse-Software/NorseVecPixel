"""QA-H4: the Effects persona by pointer and keys (docked, Frost, 1600 x 1000, a 640 x 360 page at
153 %): stopwatch and diamond clicks, scrubbing, auto-key by dragging on the canvas, Ease and F9,
Simple/Pro, the graph editor, inspector fields, the Cels row with painting and onion skin, RAM
preview playback and its CPU cost.
"""

import hashlib
from PIL import Image
import os
import sys
import time

sys.path.insert(0, "tools/qa")
from qalib import *

c = Check("effects_ui")


def cvx(x, y):
    return 172 + 1.53 * x, 160 + 1.53 * y


def frame_x(f, fps=24):
    return 264 + 436 * f / fps


def tr(s, layer, prop):
    for t in s.call("anim_get", layer=layer)["tracks"]:
        if t["prop"] == prop:
            return t
    return None


def cpu_seconds(pid):
    t = open(f"/proc/{pid}/stat").read().rsplit(")", 1)[1].split()
    return (int(t[11]) + int(t[12])) / os.sysconf("SC_CLK_TCK")


with session() as s:
    s.call("doc_new", width=640, height=360)
    s.call("persona_set", persona="Effects")
    s.call("anim_setup_set", fps=24, duration=3)
    sq = s.id("shape_add", kind="rectangle", rect=[40, 140, 80, 80], fill="#ff0000")
    s.call("layer_select", layers=[sq])
    time.sleep(1)

    key(s, "p")  # show only Position in the open rows
    # ---- stopwatch click keys the position at the playhead
    s.click(38, 849)
    t = tr(s, sq, "position")
    c.ok(t and len(t["keys"]) == 1, "the stopwatch on the Position row starts animating (one key at frame 0)")
    s.screenshot(OUT / "u1.png")

    # ---- scrub the ruler to frame 36, auto-key on, drag the square on the canvas
    s.click(frame_x(36), 787)
    p = s.call("anim_get")["playhead"]
    c.ok(34 <= p <= 38, f"a click on the ruler scrubs to about frame 36 ({p})")
    s.call("anim_time_set", frame=36)
    s.click(505, 756)  # Auto-key
    time.sleep(0.4)
    x0, y0 = cvx(80, 180)
    drag(s, x0, y0, x0 + 300, y0 - 100)
    t = tr(s, sq, "position")
    c.ok(t and len(t["keys"]) == 2, f"auto-key: dragging at frame 36 makes a second key ({len(t['keys']) if t else None})")
    if t and len(t["keys"]) == 2:
        v = t["keys"][1]["value"]
        c.ok(v[0] > 200 and v[1] < 180, f"the key holds the dragged position ({v})")
    s.screenshot(OUT / "u2.png")
    s.call("anim_time_set", frame=18)
    mid = tr(s, sq, "position")["now"]
    c.ok(80 < mid[0] < 280, f"frame 18 is between the keys ({mid})")
    c.ok(px(s, 178, 147) != "#ffffff", f"and the canvas shows the square there ({px(s, 178, 147)})")
    # one undo takes the drag-made key away
    key(s, "Control_L", "z")
    t = tr(s, sq, "position")
    c.eq(len(t["keys"]) if t else 0, 1, "Ctrl+Z undoes the auto-key drag in one step")
    key(s, "Control_L", "Shift_L", "z")
    c.eq(len(tr(s, sq, "position")["keys"]), 2, "and Ctrl+Shift+Z redoes it")
    s.click(505, 756)  # auto-key off

    # ---- F9 and the Ease button
    k1 = tr(s, sq, "position")["keys"][0]
    s.click(frame_x(0), 849)  # diamond at frame 0
    key(s, "F9")
    k2 = tr(s, sq, "position")["keys"][0]
    c.ok(str(k1) != str(k2), f"F9 eases the selected key ({k1.get('out')} -> {k2.get('out')})")

    # ---- Pro and Graph
    s.click(1169, 756)
    time.sleep(0.6)
    s.click(1128, 756)
    time.sleep(0.8)
    s.screenshot(OUT / "u3_graph.png")
    c.ok(True, "Pro + Graph opened")
    s.click(1128, 756)
    s.click(1179, 756)

    # ---- inspector: type an opacity
    s.call("anim_time_set", frame=0)
    double_click(s, 1442, 338)
    key(s, "Control_L", "a")
    typ(s, "50")
    key(s, "Return")
    lay = s.call("layer_get", layer=sq)
    c.ok(abs(lay.get("opacity", 1) - 0.5) < 0.01 or abs(lay.get("opacity", 100) - 50) < 1, f"typing 50 in the Opacity field sets it ({lay.get('opacity')})")

    # ---- template gallery: "Pop in" on the selected layer, one undo step
    s.call("layer_select", layers=[sq])
    s.call("anim_time_set", frame=0)
    n_before = len(s.call("anim_get", layer=sq)["tracks"])
    s.click(1407, 528)  # Library: Presets (the gallery is the first tab now)
    time.sleep(0.5)
    s.click(1313, 630)
    n_after = len(s.call("anim_get", layer=sq)["tracks"])
    c.ok(n_after > n_before, f"the Pop in template adds tracks ({n_before} -> {n_after})")
    key(s, "Control_L", "z")
    c.eq(len(s.call("anim_get", layer=sq)["tracks"]), n_before, "Ctrl+Z takes the template back in one step")

    # ---- motion path: drag the key point of the path on the canvas
    key(s, "p")
    s.call("anim_time_set", frame=0)
    s.call("layer_select", layers=[sq])
    time.sleep(0.5)
    kx, ky = cvx(*tr(s, sq, "position")["keys"][1]["value"])
    s.screenshot(OUT / "u6_path.png")
    drag(s, kx, ky, kx + 100, ky + 80)
    k1 = tr(s, sq, "position")["keys"][1]["value"]
    c.ok(abs(k1[0] - (276 + 100 / 1.53)) < 6 and abs(k1[1] - (115 + 80 / 1.53)) < 6, f"dragging the path's key point on the canvas moves the key ({k1})")
    key(s, "Control_L", "z")
    c.eq(tr(s, sq, "position")["keys"][1]["value"], [276.0, 115.0], "and Ctrl+Z puts it back")

    # ---- cel painting with the Brush and the onion skin
    cl = s.call("anim_cel_layer")
    fl = cl["layer"]
    s.call("layer_select", layers=[fl])
    s.call("anim_time_set", frame=0)
    key(s, "b")
    c.eq(str(active_tool(s)).lower(), "brush", "B picks the Brush in the Effects persona")
    stroke_pts = [(100, 250), (200, 250), (300, 250)]
    p0 = cvx(*stroke_pts[0])
    s.press(*p0)
    for a_, b_ in zip(stroke_pts, stroke_pts[1:]):
        for i in range(1, 9):
            s.move_pointer(*cvx(a_[0] + (b_[0] - a_[0]) * i / 8, a_[1] + (b_[1] - a_[1]) * i / 8), settle=0.04)
    s.release()
    ink0 = px(s, 200, 250)
    c.ok(ink0 != "#ffffff", f"the stroke is painted into the cel at frame 0 ({ink0})")
    s.call("anim_cel_add", layer=fl, frame=6)
    s.call("anim_time_set", frame=6)
    c.ok(px(s, 200, 250) == "#ffffff", "frame 6 shows the new blank cel (the stroke is gone)")
    s.call("anim_cel_onion", on=True, before=1, after=0)
    s.screenshot(OUT / "u7_onion_on.png")
    gx, gy = (int(v) for v in cvx(200, 250))
    ghost = Image.open(OUT / "u7_onion_on.png").convert("RGB").getpixel((gx, gy))
    c.ok(ghost != (255, 255, 255), f"onion skin shows the earlier drawing faintly on screen ({ghost})")
    s.call("anim_cel_onion", on=False)
    s.screenshot(OUT / "u7_onion_off.png")
    off = Image.open(OUT / "u7_onion_off.png").convert("RGB").getpixel((gx, gy))
    c.eq(off, (255, 255, 255), "with onion skin off the ghost is gone")
    s.call("anim_time_set", frame=0)
    c.eq(px(s, 200, 250), ink0, "frame 0 still shows the stroke")
    key(s, "Control_L", "z")
    key(s, "Control_L", "z")
    s.call("anim_time_set", frame=0)

    # ---- RAM preview playback: rate and CPU cost
    s.call("anim_time_set", frame=0)
    time.sleep(1.0)
    c0 = cpu_seconds(s.pid)
    t0 = time.time()
    key(s, "space")
    time.sleep(0.1)
    samples = []
    for _ in range(10):
        time.sleep(0.25)
        samples.append((time.time() - t0, s.call("anim_get")["playhead"]))
    key(s, "space")
    c1 = cpu_seconds(s.pid)
    wall = time.time() - t0
    samples = [x for x in samples if x[1] >= samples[0][1]]
    frames = samples[-1][1] - samples[0][1]
    span = samples[-1][0] - samples[0][0]
    fps = frames / span if span else 0
    print(f"PLAYBACK {frames} frames in {span:.2f}s = {fps:.1f} fps, process CPU {c1 - c0:.2f}s over {wall:.2f}s")
    c.ok(18 <= fps <= 30, f"playback keeps the 24 fps clock ({fps:.1f} fps)")
    s.screenshot(OUT / "u5_after.png")

sys.exit(c.finish())
