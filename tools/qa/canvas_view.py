"""QA-H: canvas view by hand: Ctrl+scroll zoom, zoom slider and magnifier, middle-button pan,
view rotation keys, pixel grid, Navigator and Histogram panels.

Docked layout, 1600 x 1000 window, 800 x 600 document with an orange square 100,100 300 x 300.
"""

import io
import sys
import time

sys.path.insert(0, "tools/qa")
from qalib import *
from PIL import Image
from Xlib import X, XK
from Xlib.ext import xtest


def wheel(s, x, y, ticks, up=True, ctrl=False):
    d = s._x()
    s.move_pointer(x, y, settle=0.2)
    if ctrl:
        kc = d.keysym_to_keycode(XK.string_to_keysym("Control_L"))
        xtest.fake_input(d, X.KeyPress, kc)
        d.sync()
    for _ in range(ticks):
        xtest.fake_input(d, X.ButtonPress, 4 if up else 5)
        d.sync()
        xtest.fake_input(d, X.ButtonRelease, 4 if up else 5)
        d.sync()
        time.sleep(0.08)
    if ctrl:
        xtest.fake_input(d, X.KeyRelease, kc)
        d.sync()
    time.sleep(0.6)


def middle_drag(s, x0, y0, x1, y1, steps=10):
    d = s._x()
    s.move_pointer(x0, y0, settle=0.2)
    xtest.fake_input(d, X.ButtonPress, 2)
    d.sync()
    for i in range(1, steps + 1):
        s.move_pointer(x0 + (x1 - x0) * i / steps, y0 + (y1 - y0) * i / steps, settle=0.05)
    xtest.fake_input(d, X.ButtonRelease, 2)
    d.sync()
    time.sleep(0.6)


def shot(s, name):
    s.screenshot(OUT / name, settle=0.5)
    return Image.open(OUT / name).convert("RGB")


def orange_bbox(im, region=(44, 135, 1300, 970)):
    x0, y0, x1, y1 = region
    px = im.load()
    xs, ys = [], []
    for y in range(y0, y1, 2):
        for x in range(x0, x1, 2):
            r, g, b = px[x, y]
            if r > 240 and 100 < g < 150 and b < 30:
                xs.append(x)
                ys.append(y)
    if not xs:
        return None
    return min(xs), min(ys), max(xs), max(ys)


def zoom(s):
    return s.call("doc_get")["view"]["zoom_percent"]


c = Check("canvas_view")
with session() as s:
    s.call("doc_new", width=800, height=600)
    a = s.id("layer_add_pixel", name="A")
    s.call("paint_fill_rect", layer=a, rect=[100, 100, 300, 300], color="#ff8000")
    s.click(1480, 452)
    z0 = zoom(s)
    c.ok(abs(z0 - 128.8) < 1, f"fit zoom at start ({z0})")

    # --- Ctrl+scroll zoom in and out
    wheel(s, 480, 490, 3, up=True, ctrl=True)
    z1 = zoom(s)
    c.ok(z1 > z0 * 1.2, f"Ctrl+scroll up zooms in ({z0:.0f} -> {z1:.0f} %)")
    wheel(s, 480, 490, 3, up=False, ctrl=True)
    z2 = zoom(s)
    c.ok(z2 < z1 * 0.9, f"Ctrl+scroll down zooms out ({z1:.0f} -> {z2:.0f} %)")

    # --- zoom slider in the status bar, then the magnifier button back to 100 %
    drag(s, 1267, 988, 1325, 988, steps=8)
    z3 = zoom(s)
    c.ok(z3 > 300, f"dragging the status-bar zoom slider to the right zooms in a lot ({z3:.0f} %)")
    s.click(1185, 988)
    z4 = zoom(s)
    c.ok(abs(z4 - 100) < 0.5, f"the magnifier button goes back to 100 % ({z4:.1f})")

    # --- view rotation by keys
    key(s, "Control_L", "Right")
    r1 = s.call("doc_get")["view"]["rotation"]
    c.ok(abs(abs(r1) - 15) < 0.5, f"Ctrl+Right turns the view by 15 degrees ({r1})")
    key(s, "Control_L", "Up")
    r2 = s.call("doc_get")["view"]["rotation"]
    c.ok(abs(r2) < 0.5, f"Ctrl+Up resets the rotation ({r2})")

    # --- fit again (Ctrl+0), then middle-button pan moves the square on screen
    key(s, "Control_L", "0")
    c.ok(abs(zoom(s) - z0) < 1, f"Ctrl+0 fits the page again ({zoom(s):.1f})")
    im0 = shot(s, "cv_before_pan.png")
    b0 = orange_bbox(im0)
    middle_drag(s, 700, 500, 800, 450)
    im1 = shot(s, "cv_after_pan.png")
    b1 = orange_bbox(im1)
    c.ok(b0 and b1 and abs((b1[0] - b0[0]) - 100) <= 15 and abs((b1[1] - b0[1]) + 50) <= 15,
         f"middle-button drag by (+100, -50) moves the square by about the same (drag slop eats a few pixels) ({b0} -> {b1})")
    key(s, "Control_L", "0")

    # --- pixel grid: View > Pixel Grid > Always, then zoom far in on the square's corner
    s.click(477, 15)
    s.click(502, 770)
    s.click(773, 804)
    key(s, "Escape")
    wheel(s, 290, 300, 10, up=True, ctrl=True)
    zz = zoom(s)
    im = shot(s, "cv_pixel_grid.png")
    px = im.load()
    # a row of screen pixels across the square: grid lines make some of them differ from the orange fill
    row = [px[x, 500] for x in range(400, 800)]
    odd = sum(1 for p in row if not (p[0] > 240 and 100 < p[1] < 150 and p[2] < 30))
    c.ok(zz > 800 and odd >= 5, f"Pixel Grid > Always draws lines between pixels at {zz:.0f} % ({odd} off-colour pixels in the row)")
    key(s, "Control_L", "0")

    # --- Navigator panel: Window > Navigator, click in the thumbnail moves the view
    s.click(523, 15)
    s.click(544, 562)
    time.sleep(0.5)
    s.click(1185, 988)  # 100 %
    imn = shot(s, "cv_navigator.png")
    bn0 = orange_bbox(imn)
    s.click(1530, 600)
    imn2 = shot(s, "cv_navigator_click.png")
    bn1 = orange_bbox(imn2)
    c.ok(bn0 != bn1, f"a click in the Navigator thumbnail pans the view ({bn0} -> {bn1})")

    # --- Histogram panel: Window > Histogram draws bars
    s.click(523, 15)
    s.click(546, 290)
    time.sleep(1.2)
    imh = shot(s, "cv_histogram.png")
    ph = imh.load()
    bright = sum(1 for x in range(1320, 1585, 2) for y in range(190, 296, 2) if max(ph[x, y]) > 60)
    c.ok(bright > 10, f"the Histogram panel plots the picture ({bright} lit samples)")
    sys.exit(c.finish())
