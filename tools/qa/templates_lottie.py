"""QA-H5: the template gallery by pointer (search, category chip, a tile, the settings form with a
colour code and a length) and Lottie by pointer: File > Export Lottie... then File > Import
Lottie... through the built-in file dialog, with the imported animation compared with the
original at one frame. Docked layout, 1600 x 1000. Coordinates are for the sequence below (a
document first, then the Effects persona, nothing selected so the gallery has room).
"""

import json
import sys

sys.path.insert(0, "tools/qa")
from qalib import *
from PIL import Image, ImageChops
import io

c = Check("templates_lottie")
W = OUT / "work"
W.mkdir(parents=True, exist_ok=True)
LOTTIE = W / "qa5.json"


def open_tpl(s):
    return s.call("template_list").get("open")


def frame_image(s):
    raw = s.call_raw("render_document")
    png = [b for b in raw[1] if b[:4] == b"\x89PNG"][0]
    return Image.open(io.BytesIO(png)).convert("RGB")


def file_dialog_path(s, folder, name):
    s.click(700, 305)
    key(s, "Control_L", "a")
    typ(s, str(folder))
    key(s, "Return")
    time.sleep(0.8)
    s.click(680, 733)
    key(s, "Control_L", "a")
    typ(s, name)
    time.sleep(0.3)


with session() as s:
    s.call("doc_new", width=640, height=360)
    s.call("persona_set", persona="Effects")
    time.sleep(1)
    s.call("layer_deselect")
    time.sleep(0.8)
    all_t = s.call("template_list")["templates"]
    pill = [t for t in all_t if "pill" in t["id"]][0]
    # ---- search + a tile
    s.click(1360, 232)
    typ(s, "pill")
    time.sleep(1.0)
    s.screenshot(OUT / "tl_a.png")
    s.click(1350, 360)
    time.sleep(2.0)
    o = open_tpl(s)
    c.ok(o and o["id"] == pill["id"], f"searching for 'pill' and clicking the first tile makes it ({o and o['id']})")
    s.screenshot(OUT / "tl_b.png")

    # ---- category chip: Transitions (the search "pill" is still there: nothing matches both)
    s.call("doc_new", width=640, height=360)
    s.call("layer_deselect")
    time.sleep(0.8)
    s.click(1540, 266)  # Transitions chip
    time.sleep(0.8)
    s.click(1350, 360)
    time.sleep(1.0)
    c.ok(open_tpl(s) is None, "search words and the category chip both filter: 'pill' in Transitions lists nothing")
    s.click(1360, 232)
    key(s, "Control_L", "a")
    key(s, "BackSpace")
    time.sleep(0.8)
    s.click(1350, 360)
    time.sleep(2.0)
    o = open_tpl(s)
    cat = [t["category"] for t in all_t if o and t["id"] == o["id"]]
    c.eq(cat, ["transitions"], "with the search cleared the Transitions chip lists only transitions (first tile)")
    s.screenshot(OUT / "tl_c.png")

    # ---- settings form: a template with a colour code and a length
    s.call("template_apply", template="logo-pop")
    time.sleep(1.5)
    s.screenshot(OUT / "tl_d.png")
    s.click(1465, 664)  # Ring colour code
    key(s, "Control_L", "a")
    typ(s, "#ff0000")
    key(s, "Return")
    time.sleep(1.0)
    o = open_tpl(s)
    ring = [p for p in o["params"] if p["id"] == "ring" or "ring" in p["id"]]
    print("ring param", ring)
    c.ok(ring and str(ring[0]["value"]).lower().startswith("#ff0000"), f"a colour code typed in the form is the setting ({ring and ring[0]['value']})")
    s.call("anim_time_set", frame=45)
    time.sleep(0.8)
    a = frame_image(s)

    # ---- Lottie export by the File menu
    if LOTTIE.exists():
        LOTTIE.unlink()
    s.click(156, 15)
    s.click(199, 428)  # Export Lottie...
    time.sleep(1.5)
    file_dialog_path(s, W, "qa5.json")
    s.screenshot(OUT / "tl_e.png")
    s.click(1112, 733)  # Save
    time.sleep(2.0)
    c.ok(LOTTIE.exists() and LOTTIE.stat().st_size > 500, f"File > Export Lottie writes the file ({LOTTIE.exists() and LOTTIE.stat().st_size})")
    data = json.loads(LOTTIE.read_text()) if LOTTIE.exists() else {}
    c.ok(len(data.get("layers", [])) >= 3, f"it holds the layers ({len(data.get('layers', []))}) at {data.get('fr')} fps")

    # ---- Lottie import by the File menu
    tabs_before = None
    s.click(156, 15)
    s.click(199, 462)  # Import Lottie...
    time.sleep(1.5)
    s.screenshot(OUT / "tl_f.png")
    file_dialog_path(s, W, "qa5.json")
    s.screenshot(OUT / "tl_g.png")
    s.click(1112, 733)
    time.sleep(3.0)
    L = [l["name"] for l in layers_flat(s)]
    print("layers after import", L)
    s.screenshot(OUT / "tl_h.png")
    an = s.call("anim_get")
    c.ok(an["frames"] > 30, f"the imported document has the timeline ({an['frames']} frames at {an['fps']})")
    s.call("anim_time_set", frame=45)
    time.sleep(0.8)
    b = frame_image(s)
    if a.size == b.size:
        d = ImageChops.difference(a, b)
        mean = sum(sum(px) for px in d.resize((64, 36)).getdata()) / (64 * 36 * 3)
    else:
        mean = 999
    c.ok(mean < 6.0, f"the imported animation looks like the original at frame 45 (mean difference {mean:.2f} levels, sizes {a.size} {b.size})")

sys.exit(c.finish())
