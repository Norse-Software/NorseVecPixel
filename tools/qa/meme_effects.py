"""QA-H2: the Meme window (Window > Meme) and the Effects persona basics (timeline keys, playhead,
play with Space), by hand in the docked layout, 1600 x 1000.
"""

import sys
import time

sys.path.insert(0, "tools/qa")
from qalib import *


def texts(s):
    return [l for l in layers_flat(s) if l["kind"] == "text"]


c = Check("meme_effects")
with session() as s:
    # ---------------- Effects persona: keys and playhead
    s.call("doc_new", width=800, height=600)
    s.call("persona_set", persona="Effects")
    c.eq(s.call("tool_list")["persona"], "Effects", "persona_set switches to Effects")
    sq = s.id("shape_add", kind="rectangle", rect=[100, 250, 100, 100], fill="#ff0000")
    s.call("layer_select", layers=[sq])
    s.call("anim_setup_set", fps=24, duration=2)
    s.call("anim_set", layer=sq, prop="position", keys=[0, 150, 300, 24, 550, 300], ease="linear")
    tr = s.call("anim_get", layer=sq)
    c.ok(any(t["prop"] == "position" and len(t["keys"]) == 2 for t in tr["tracks"]), "two position keys are on the timeline")
    s.call("anim_time_set", frame=0)
    c.ok(near(px(s, 150, 300), "#ff0000"), "frame 0: the square is at its start")
    s.call("anim_time_set", frame=24)
    c.ok(near(px(s, 550, 300), "#ff0000"), "frame 24: the square is at its end place (got %s)" % px(s, 550, 300))
    c.ok(near(px(s, 150, 300), "#ffffff"), "frame 24: the start place is empty")
    s.call("anim_time_set", frame=12)
    c.ok(near(px(s, 350, 300), "#ff0000", 20), "frame 12: halfway (got %s)" % px(s, 350, 300))
    s.screenshot(OUT / "me_effects.png")
    key(s, "Control_L", "z")
    tr = s.call("anim_get", layer=sq)
    c.ok(not tr["tracks"], "Ctrl+Z takes the keys away")
    key(s, "Control_L", "Shift_L", "z")
    c.ok(s.call("anim_get", layer=sq)["tracks"], "Ctrl+Shift+Z brings them back")

    # Space plays: the playhead moves, Space again stops
    s.call("anim_time_set", frame=0)
    key(s, "space")
    time.sleep(1.2)
    p1 = s.call("anim_get")["playhead"]
    key(s, "space")
    p2 = s.call("anim_get")["playhead"]
    time.sleep(0.6)
    p3 = s.call("anim_get")["playhead"]
    c.ok(p1 > 0, f"Space starts playback (playhead {p1})")
    c.eq(p2, p3, "the second Space stops it")

    # Effects persona keeps its tool column short
    tl = s.call("tool_list")["tools"]
    c.ok("Move" in tl and "Marquee" not in tl and "CloneStamp" not in tl, f"Effects persona keeps a short tool column ({tl})")

    # ---------------- Meme
    s.call("persona_set", persona="Vector")
    r = s.call("meme_templates")
    c.ok(len(r["templates"]) >= 3, "meme_templates lists the shipped templates")
    nm = [t["name"].lower() for t in r["templates"]]
    c.eq(len(set(nm)), len(nm), "every template in the gallery has its own name")
    s.click(528, 15)
    s.click(540, 710)  # Window > Meme...
    time.sleep(0.8)
    s.screenshot(OUT / "me_window.png")
    s.click(702, 321)  # layout "Top and bottom"
    time.sleep(1.0)
    s.screenshot(OUT / "me_made.png")
    names = [l["name"] for l in layers_flat(s)]
    c.eq(names, ["Background", "Picture", "Caption 1", "Caption 2"], "a layout makes picture frame and two caption boxes")
    c.eq((s.call("doc_describe")["document"]["width"], s.call("doc_describe")["document"]["height"]), (1200, 1200), "the meme canvas is 1200 x 1200")
    cap = {l["name"]: l["id"] for l in layers_flat(s)}

    s.click(750, 620)
    typ(s, "hello world")
    t1 = s.call("layer_get", layer=cap["Caption 1"])["text"]
    c.eq(t1["text"], "hello world", "typing in the first caption field sets Caption 1")
    c.ok(t1["size"] > 0, "the caption has a fitted size (%s)" % t1["size"])
    key(s, "Tab")
    typ(s, "second line")
    t2 = s.call("layer_get", layer=cap["Caption 2"])["text"]
    c.eq(t2["text"], "second line", "Tab moves to the next caption and typing sets Caption 2")
    font_before = t1["font"]
    s.click(757, 710)  # style Condensed
    time.sleep(0.6)
    t1b = s.call("layer_get", layer=cap["Caption 1"])["text"]
    c.ok(t1b["font"] != font_before or t1b["size"] != t1["size"], f"style Condensed restyles the captions ({font_before} -> {t1b['font']})")
    c.eq(s.call("layer_get", layer=cap["Caption 2"])["text"]["text"], "second line", "restyling keeps the words")
    s.screenshot(OUT / "me_styled.png")
    s.call("history_undo")
    t1c = s.call("layer_get", layer=cap["Caption 1"])["text"]
    c.eq(t1c["font"], font_before, "undo takes the style back")
    # meme_caption_set (agents) and the share export
    r = s.call("meme_caption_set", box=str(cap["Caption 1"]), text="via the API")
    c.eq(s.call("layer_get", layer=cap["Caption 1"])["text"]["text"], "via the API", "meme_caption_set changes the words")
    out = OUT / "work" / "me_share.png"
    out.unlink(missing_ok=True)
    s.call("meme_export", target="original", path=str(out))
    c.ok(out.exists() and out.stat().st_size > 1000, "meme_export writes a picture")

sys.exit(c.finish())
