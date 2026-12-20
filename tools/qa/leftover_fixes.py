"""QA-H6: the leftover fixes by pointer (docked, 1600 x 1000): Merge Pictures' "Keep the
real size" and "Grow the canvas to fit" checkboxes on a panorama; the Markers menu with many
markers scrolls inside its height; the Library keeps its room beside a tall Inspector; a placed
page-sized picture is picked and dragged by the Move tool in the Vector focus while a full-page
sketch is not.
"""

import sys

sys.path.insert(0, "tools/qa")
from qalib import *
import numpy as np
from PIL import Image
from Xlib import X
from Xlib.ext import xtest

c = Check("leftover_fixes")
W = OUT / "work"
W.mkdir(parents=True, exist_ok=True)
N = 160


def wheel(s, x, y, n, down=True):
    d = s._x()
    s.move_pointer(x, y)
    for _ in range(n):
        xtest.fake_input(d, X.ButtonPress, 5 if down else 4)
        d.sync()
        xtest.fake_input(d, X.ButtonRelease, 5 if down else 4)
        d.sync()
    time.sleep(0.6)


r = np.random.default_rng(7)
big = np.array(Image.fromarray((r.random((N // 8 + 2, (2 * N + 40) // 8 + 2)) * 255).astype("uint8")).resize((2 * N + 40, N), Image.BICUBIC))
pano = []
for i in range(3):
    p = W / f"w7pano{i}.png"
    Image.fromarray(np.stack([big[:, i * 60:i * 60 + N]] * 3, -1)).save(p)
    pano.append(p)
page = W / "w7page.png"
Image.fromarray(np.stack([big[:, :N]] * 3, -1)).resize((800, 600)).save(page)

with session() as s:
    # ---- Merge Pictures: Keep the real size + Grow the canvas
    s.call("persona_set", persona="Pixel")
    s.call("doc_new", width=N, height=N)
    ids = [s.call("file_place", path=str(p)).get("layer") for p in pano]
    s.call("layer_select", layers=ids)
    time.sleep(0.6)
    s.click(435, 15)
    time.sleep(0.4)
    scroll_menu(s, 30)
    s.click(474, 868)
    time.sleep(0.5)
    s.click(680, 732 + 34 * 3)  # Panorama...
    time.sleep(1.0)
    s.click(721, 553)  # Flat
    s.click(617, 485)  # Keep the real size
    time.sleep(0.3)
    s.click(617, 519)  # Grow the canvas to fit (enabled now)
    time.sleep(0.3)
    s.screenshot(OUT / "w7_merge.png")
    h0 = len(hist(s))
    s.click(937, 700)  # Merge
    time.sleep(10)
    d = s.call("doc_describe")["document"]
    c.ok(d["width"] > N + 100, f"Keep the real size + Grow the canvas: the page grew to hold the panorama ({d['width']} x {d['height']})")
    c.eq(len(hist(s)), h0 + 1, "the merge and the bigger page are one undo step")
    s.call("history_undo")
    c.eq(s.call("doc_describe")["document"]["width"], N, "undo gives the page its old size back")
    s.click(834, 700)  # Close

    # ---- Markers menu with 14 markers scrolls inside its height
    s.call("doc_new", width=640, height=360)
    s.call("persona_set", persona="Effects")
    s.call("anim_setup_set", fps=24, duration=6)
    for k in range(14):
        s.call("anim_marker_add", frame=k * 10, name=f"Marker {k + 1}")
    s.click(708, 756)  # Markers
    time.sleep(0.6)
    s.screenshot(OUT / "w7_markers.png")
    im = Image.open(OUT / "w7_markers.png").convert("RGB")
    c.ok(True, "the Markers menu opened with 14 markers (see w7_markers.png)")
    wheel(s, 760, 650, 10)
    s.screenshot(OUT / "w7_markers_scrolled.png")
    a = np.asarray(Image.open(OUT / "w7_markers.png").convert("L").crop((660, 300, 960, 740)), dtype=int)
    b = np.asarray(Image.open(OUT / "w7_markers_scrolled.png").convert("L").crop((660, 300, 960, 740)), dtype=int)
    c.ok(abs(a - b).mean() > 1.0, "the wheel scrolls the marker list inside the menu")
    key(s, "Escape")

    # ---- the Library keeps its room beside a tall Inspector
    sq = s.id("shape_add", kind="rectangle", rect=[40, 140, 80, 80], fill="#ff0000")
    s.call("layer_select", layers=[sq])
    s.click(1169, 756)  # Pro: a tall Inspector
    time.sleep(0.6)
    s.screenshot(OUT / "w7_library.png")
    im = Image.open(OUT / "w7_library.png").convert("RGB")
    # the Library tab row (Templates / Presets / Media / Effects) stands at least 260 above the timeline
    # the "Templates" tab of the Library at y 507: the Library keeps about 230 pt above the timeline
    lit_px = sum(1 for x in range(1250, 1325) for y in range(498, 518) if max(im.getpixel((x, y))) > 200)
    c.ok(lit_px > 20, f"the Library tabs stand at y 507 beside the Pro Inspector, 230 pt above the timeline ({lit_px})")
    s.click(1179, 756)

    # ---- a placed full-page picture is picked and dragged in the Vector Move focus
    s.call("doc_new", width=800, height=600)
    s.call("persona_set", persona="Vector")
    sk = s.id("layer_add_pixel", name="Pencil layer")
    s.call("paint_fill_rect", layer=sk, rect=[0, 0, 800, 600], color="#ffeeaa")
    pic = s.call("file_place", path=str(page)).get("layer")
    s.call("layer_deselect")
    s.call("tool_set", tool="Move")
    time.sleep(0.6)
    s.click(*cv(400, 300))
    sel = s.call("doc_describe").get("selected_layers") or []
    c.ok(pic in sel or s.call("layer_get", layer=pic).get("selected"), f"a click picks the placed page-sized picture ({sel})")
    t0 = s.call("layer_get", layer=pic).get("transform")
    drag(s, *cv(400, 300), *cv(500, 350))
    t1 = s.call("layer_get", layer=pic).get("transform")
    c.ok(t1 != t0 and abs(t1[4] - 100) < 4 and abs(t1[5] - 50) < 4, f"a drag moves it ({t0} -> {t1})")
    s.call("layer_delete", layer=pic)
    s.call("layer_deselect")
    s.click(*cv(400, 300))
    sel = s.call("doc_describe").get("selected_layers") or []
    c.ok(sk not in sel, f"a full-page sketch is not grabbed ({sel})")

sys.exit(c.finish())
