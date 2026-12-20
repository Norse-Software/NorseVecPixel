"""QA-H: the Layers panel mask menu by hand: from selection, Ctrl+I, disable, Apply Mask.

Docked layout, 1600 x 1000.
"""

import sys
import time

sys.path.insert(0, "tools/qa")
from qalib import *

c = Check("layers_mask_menu")
with session() as s:
    s.call("doc_new", width=800, height=600)
    m = s.id("layer_add_pixel", name="M")
    s.call("paint_fill_rect", layer=m, rect=[100, 100, 300, 300], color="#0000ff")
    s.call("layer_select", layers=[m])
    s.call("selection_rect", rect=[100, 100, 150, 300])
    s.click(1515, 721)
    s.click(1440, 502)  # Add Mask from Selection
    time.sleep(0.6)
    c.ok(s.call("layer_get", layer=m).get("mask"), "mask menu: Add Mask from Selection gives the layer a mask")
    c.eq(px(s, 150, 200), "#0000ff", "inside the selection the layer shows")
    c.eq(px(s, 350, 200), "#ffffff", "outside the selection the layer is hidden")
    s.call("selection_none")
    key(s, "Control_L", "i")
    c.eq(px(s, 150, 200), "#ffffff", "Ctrl+I inverts the mask (shown part now hidden)")
    c.eq(px(s, 350, 200), "#0000ff", "and the hidden part shows")
    s.click(1515, 721)
    s.click(1404, 582)  # Disable Mask
    time.sleep(0.5)
    c.eq(px(s, 150, 200), "#0000ff", "Disable Mask shows the whole layer again")
    s.click(1515, 721)
    s.click(1404, 582)  # Enable Mask
    time.sleep(0.5)
    s.click(1515, 721)
    s.click(1399, 616)  # Apply Mask
    time.sleep(0.6)
    lm = s.call("layer_get", layer=m).get("mask")
    c.ok(not lm, f"Apply Mask removes the mask ({lm})")
    c.eq(px(s, 350, 200), "#0000ff", "Apply Mask keeps the inverted result: right half of the square stays")
    c.eq(px(s, 150, 200), "#ffffff", "and the left half is gone from the pixels")
    s.screenshot(OUT / "la_mask_menu.png")
    sys.exit(c.finish())
