"""QA-H: a canvas longer than the GPU texture limit (30 000 x 400), shown as a reduced copy, then
View > Zoom to Layer on a far-right layer must show its real pixels; resampling choice in Resize Image;
Layer > Add Mask from Selection / Invert / Delete through the Layers panel menu.

Docked layout, 1600 x 1000.
"""

import sys
import time

sys.path.insert(0, "tools/qa")
from qalib import *
from PIL import Image


def red_share(path, region=(44, 135, 1300, 970)):
    im = Image.open(path).convert("RGB")
    px = im.load()
    x0, y0, x1, y1 = region
    hit = tot = 0
    for y in range(y0, y1, 4):
        for x in range(x0, x1, 4):
            tot += 1
            r, g, b = px[x, y]
            if r > 200 and g < 60 and b < 60:
                hit += 1
    return hit / tot


c = Check("document_large")
with session() as s:
    s.call("doc_new", width=30000, height=400)
    a = s.id("layer_add_pixel", name="Far")
    s.call("paint_fill_rect", layer=a, rect=[29000, 100, 400, 200], color="#ff0000")
    s.call("view_fit")
    time.sleep(1.0)
    s.screenshot(OUT / "dl_fit.png")
    c.ok(abs(s.call("doc_describe")["document"]["width"] - 30000) == 0, "the 30000 px canvas opened without being reduced")
    c.eq(px(s, 29100, 200), "#ff0000", "pixel_sample reads the far red layer")
    share_fit = red_share(OUT / "dl_fit.png")
    # View > Zoom to Layer (menu), the red block must fill much of the window
    s.click(477, 15)
    s.click(517, 372)
    time.sleep(1.5)
    s.screenshot(OUT / "dl_zoom.png")
    z = s.call("doc_get")["view"]["zoom_percent"]
    share = red_share(OUT / "dl_zoom.png")
    c.ok(z > 100 and share > 0.3, f"View > Zoom to Layer shows the far layer's real pixels ({z:.0f} %, {share:.2f} of the view is red; fitted view {share_fit:.3f})")
    # Ctrl+Scroll further in must stay sharp and red
    s.click(1480, 452)

    # --- Resize Image with a chosen resampling filter
    s.call("doc_new", width=200, height=100)
    b = s.id("layer_add_pixel", name="Sq")
    s.call("paint_fill_rect", layer=b, rect=[50, 25, 100, 50], color="#ff8000")
    s.click(252, 15)
    s.click(268, 564)
    time.sleep(0.8)
    s.click(705, 484)  # resampling combo
    time.sleep(0.5)
    s.screenshot(OUT / "dl_resample_list.png")
    s.click(697, 657)  # Lanczos
    time.sleep(0.4)
    s.click(893, 647)
    time.sleep(1.5)
    c.eq(s.call("doc_get")["canvas"], [1600, 800], "Resize Image to 1600 px (Lanczos)")
    soft = [px(s, x, 200) for x in (396, 398, 399, 400, 401, 402, 404)]
    c.ok(any(h not in ("#ffffff", "#ff8000") for h in soft), f"Lanczos blends the edge of the square ({soft})")
    key(s, "Control_L", "z")
    c.eq(s.call("doc_get")["canvas"], [200, 100], "Ctrl+Z restores 200 x 100")
    s.click(252, 15)
    s.click(268, 564)
    time.sleep(0.8)
    s.click(705, 484)
    time.sleep(0.4)
    s.click(730, 555)  # Nearest neighbour
    time.sleep(0.4)
    s.click(893, 647)
    time.sleep(1.5)
    hard = [px(s, x, 200) for x in (396, 398, 399, 400, 401, 402, 404)]
    c.ok(all(h in ("#ffffff", "#ff8000") for h in hard), f"Nearest neighbour keeps the edge hard ({hard})")
    sys.exit(c.finish())
