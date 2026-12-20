"""QA-H5: "the first five minutes in Effects", by pointer and keys only where the window offers it:
open the Effects persona, pick a template from the gallery, change its words in the settings form,
play and pause, animate a new layer with a stopwatch and a typed value, then render a PNG sequence
through the Render Queue window with the built-in folder chooser. Docked layout, 1600 x 1000.
Coordinates were read from screenshots of this exact sequence (the timeline is taller once the
template has four layers).
"""

import sys

sys.path.insert(0, "tools/qa")
from qalib import *
from PIL import Image

c = Check("effects_first5")
W = OUT / "work"
SEQ = W / "first5-frames"


def open_state(s):
    t = s.call("template_list")
    return t.get("open")


with session() as s:
    W.mkdir(parents=True, exist_ok=True)
    s.call("doc_new", width=640, height=360)
    time.sleep(0.8)
    # ---- 1. the persona button
    s.click(240, 51)
    time.sleep(1)
    s.screenshot(OUT / "f5_1.png")
    # ---- 2. a template from the gallery (nothing selected: the gallery has the room)
    s.call("layer_deselect")
    time.sleep(0.8)
    n_tabs_before = None
    s.click(1350, 360)  # Clean title
    time.sleep(2.5)
    o = open_state(s)
    c.ok(o and o["id"] == "clean-title", f"a click on the Clean title tile makes its document ({o and o['id']})")
    names = [l["name"] for l in layers_flat(s)]
    c.ok("Title" in names and "Subtitle" in names, f"the template brings its layers ({names})")
    a = s.call("anim_get")
    c.ok(a["fps"] > 0 and a["frames"] > 10, f"the template has a timeline ({a['fps']} fps, {a['frames']} frames)")
    s.screenshot(OUT / "f5_2.png")

    # ---- 3. change the words in the settings form
    s.click(1420, 596)
    key(s, "Control_L", "a")
    typ(s, "Hello QA")
    key(s, "Return")
    time.sleep(1.2)
    o = open_state(s)
    title = [p for p in o["params"] if p["id"] == "title"][0]["value"]
    c.eq(title, "Hello QA", "typing in the Title field changes the template's title")
    s.screenshot(OUT / "f5_3.png")

    # ---- 4. play and pause with the transport
    s.call("anim_time_set", frame=0)
    time.sleep(0.4)
    s.click(139, 756)  # Play
    time.sleep(1.5)
    p1 = s.call("anim_get")["playhead"]
    c.ok(p1 > 3, f"Play moves the playhead (frame {p1})")
    s.click(139, 756)  # Pause
    time.sleep(0.6)
    p2 = s.call("anim_get")["playhead"]
    time.sleep(0.8)
    p3 = s.call("anim_get")["playhead"]
    c.eq(p2, p3, "the second click stops it")
    s.click(24, 756)  # to start
    time.sleep(0.5)
    c.eq(s.call("anim_get")["playhead"], 0, "|< goes back to frame 0")

    # ---- 5. a new layer, keyed with the stopwatch and a typed value
    sq = s.id("shape_add", kind="rectangle", rect=[20, 20, 40, 40], fill="#ff8800")
    s.call("layer_select", layers=[sq])
    time.sleep(1)
    s.screenshot(OUT / "f5_5a.png")
    s.click(1299, 210)  # stopwatch of Position
    time.sleep(0.5)
    tr = [t for t in s.call("anim_get", layer=sq)["tracks"] if t["prop"] == "position"]
    c.ok(tr and len(tr[0]["keys"]) == 1, "the stopwatch keys the position at frame 0")
    s.call("anim_time_set", frame=30)
    time.sleep(0.6)
    double_click(s, 1436, 210, settle=0.5)
    key(s, "Control_L", "a")
    typ(s, "500")
    key(s, "Return")
    time.sleep(1)
    tr = [t for t in s.call("anim_get", layer=sq)["tracks"] if t["prop"] == "position"]
    c.ok(tr and len(tr[0]["keys"]) == 2, f"a value typed at frame 30 makes the second key ({tr and len(tr[0]['keys'])})")
    s.screenshot(OUT / "f5_5b.png")

    # ---- 6. render a PNG sequence with the Render Queue window
    s.click(1556, 756)  # Render...
    time.sleep(1.2)
    s.click(666, 434)  # Format
    time.sleep(0.6)
    s.click(680, 641)  # PNG sequence
    time.sleep(0.6)
    SEQ.mkdir(parents=True, exist_ok=True)
    import shutil
    shutil.rmtree(SEQ / "Animation", ignore_errors=True)
    s.click(795, 502)  # Choose...
    time.sleep(1.5)
    s.click(700, 305)  # path field
    key(s, "Control_L", "a")
    typ(s, str(SEQ))
    key(s, "Return")
    time.sleep(1.0)
    s.screenshot(OUT / "f5_6b.png")
    s.click(1112, 733)  # Choose
    time.sleep(1.0)
    s.click(983, 591)  # Add to queue
    time.sleep(1.0)
    jobs = None
    t0 = time.time()
    while time.time() - t0 < 120:
        j = s.call("render_queue_list")
        jobs = j["jobs"] if isinstance(j, dict) else j
        if jobs and all(x["state"] in ("done", "failed", "cancelled") for x in jobs):
            break
        time.sleep(0.5)
    s.screenshot(OUT / "f5_6c.png")
    c.ok(jobs and jobs[0]["state"] == "done", f"the queued job finishes ({jobs})")
    files = sorted((SEQ / "Animation").glob("*.png"))
    c.eq(len(files), 120, "one PNG per frame of the 4 s at 30 fps work area")
    if files:
        im = Image.open(files[40]).convert("RGB")
        c.eq(im.size, (1920, 1080), "frames have the template page size")
        # the orange square moves right: its centre at frame 40 is right of its frame-0 place
        xs = [x for x in range(0, 640, 4) if im.getpixel((x, 40))[0] > 200 and im.getpixel((x, 40))[2] < 60]
        c.ok(xs and min(xs) > 100, f"the keyed square is where the animation puts it at frame 40 ({xs[:1]})")

sys.exit(c.finish())
