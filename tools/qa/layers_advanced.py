"""QA-H: Layer comps, fill layers, smart objects, symbols, channels panel, blend options window,
each opened through the real menus and panels.

Docked layout, 1600 x 1000. Layer menu items below "Select All Layers" need the menu scrolled.
"""

import sys
import time

sys.path.insert(0, "tools/qa")
from qalib import *

c = Check("layers_advanced")
with session() as s:
    s.call("doc_new", width=800, height=600)
    a = s.id("layer_add_pixel", name="A")
    s.call("paint_fill_rect", layer=a, rect=[100, 100, 300, 300], color="#ff8000")
    s.click(1480, 452)
    kinds = lambda: [l["kind"] for l in layers_flat(s)]

    # --- fill layer: Layer > New Fill Layer > Solid Colour
    n = len(kinds())
    menu_item(s, 435, 470, 222)
    s.click(673, 222)
    time.sleep(0.8)
    s.screenshot(OUT / "la_fill.png")
    c.ok(len(kinds()) == n + 1 and kinds()[-1] in ("fill", "other"), f"New Fill Layer > Solid Colour adds a fill layer on top ({kinds()})")
    c.ok(px(s, 700, 500) == "#808080", f"the grey fill covers the page ({px(s, 700, 500)})")
    key(s, "Control_L", "z")
    c.eq(len(kinds()), n, "Ctrl+Z removes the fill layer")
    for label, y in (("Gradient", 256), ("Pattern", 290)):
        s.click(1480, 420)
        menu_item(s, 435, 470, 222)
        s.click(670, y)
        time.sleep(0.8)
        c.ok(len(kinds()) == n + 1, f"New Fill Layer > {label} adds a fill layer")
        s.screenshot(OUT / f"la_fill_{label.lower()}.png")
        key(s, "Control_L", "z")
    s.click(1480, 420)

    # --- smart object: convert and rasterise again
    menu_item(s, 435, 468, 472)
    s.click(710, 472)
    time.sleep(0.8)
    k = kinds()
    c.ok("smart" in str(k) or "embedded" in str(k), f"Smart Object > Convert changes the layer kind ({k})")
    s.screenshot(OUT / "la_smart.png")
    key(s, "Control_L", "z")

    # --- symbol: Layer > Create Symbol (selected layer becomes an instance of a new master)
    s.click(1480, 420)
    menu_item(s, 435, 472, 778)
    time.sleep(0.8)
    lay = s.call("layer_get", layer=a)
    sy = [l for l in layers_flat(s)]
    c.ok(len(sy) >= 3, f"Layer > Create Symbol makes a master and an instance group ({[l['name'] for l in sy]})")
    s.screenshot(OUT / "la_symbol.png")
    c.ok(any(l["name"] == "Symbol 1 (symbol)" for l in sy), "the master group is hidden next to the instance")
    inst = next(l["id"] for l in sy if l["name"] == "Symbol 1")
    before = s.call("layer_get", layer=inst).get("symbol_instance")
    menu_item(s, 435, 490, 846)  # Detach from Symbol
    time.sleep(0.6)
    after = s.call("layer_get", layer=inst).get("symbol_instance")
    c.ok(before and not after, f"Layer > Detach from Symbol unlinks the instance ({before} -> {after})")
    s.screenshot(OUT / "la_symbol_detached.png")
    key(s, "Control_L", "z")
    key(s, "Control_L", "z")

    # --- Layer comps window: new comp
    s.click(1480, 420)
    menu_item(s, 252, 266, 484)
    time.sleep(0.6)
    s.click(744, 463)
    typ(s, "one")
    s.click(895, 463)
    time.sleep(0.6)
    comps = s.call("comp_list")
    c.ok(comps and "one" in str(comps), f"Layer Comps > New comp stores a comp ({comps})")
    s.screenshot(OUT / "la_comps.png")
    s.call("layer_set_visible", layer=a, visible=False)
    time.sleep(0.4)
    c.eq(px(s, 200, 200), "#ffffff", "layer A hidden before applying the comp")
    s.click(741, 573)  # Show
    time.sleep(0.6)
    c.eq(px(s, 200, 200), "#ff8000", "the comp's Show button brings A back (one undoable step)")
    s.click(1019, 427)  # close the window
    time.sleep(0.4)

    # --- Channels panel: Red button shows the red channel, RGB back; From selection stores a channel
    s.call("selection_rect", rect=[100, 100, 200, 200])
    s.click(1429, 355)
    time.sleep(0.5)
    s.click(1391, 398)
    time.sleep(0.5)
    c.ok(s.call("doc_get")["view"]["channel_view"] in ("red", 0), f"Channels > Red shows the red channel ({s.call('doc_get')['view']['channel_view']})")
    s.click(1340, 398)
    c.ok(s.call("doc_get")["view"]["channel_view"] in (None, "rgb"), "Channels > RGB shows the picture again")
    s.click(1371, 478)  # From selection
    time.sleep(0.6)
    ch = s.call("channel_list")
    c.eq(len(ch["channels"]), 1, "Channels > From selection stores one channel")
    s.screenshot(OUT / "la_channels.png")

    sys.exit(c.finish())
