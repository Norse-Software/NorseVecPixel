"""QA-H6: the welcome tiles of the empty workspace (docked, 1600 x 1000): Tab reaches the New
document tile (and keeps the panels), Enter on it opens New Document; Make a meme opens New
Document on the Meme category with the layout's size beside it and Create makes a meme; Open
example opens an example in the Effects persona; the meme layout cards make memes.
"""

import sys

sys.path.insert(0, "tools/qa")
from qalib import *
from PIL import Image

c = Check("welcome_tiles")

TILES = {"new": (431, 500), "meme": (591, 500), "open": (751, 500), "example": (911, 500)}


def green_in(path, box):
    """Pixels of the primary green in a part of a screenshot."""
    im = Image.open(path).convert("RGB").crop(box)
    return sum(1 for r, g, b in im.getdata() if g > 150 and r < 120 and b < 140)


def bright_in(path, box):
    im = Image.open(path).convert("RGB").crop(box)
    return sum(1 for p in im.getdata() if max(p) > 180)


def lit(path, xy):
    """Brightness of a pixel of a screenshot (focus or hover lights a tile)."""
    p = Image.open(path).convert("RGB").getpixel(xy)
    return sum(p)


with session() as s:
    time.sleep(1)
    key(s, "Escape")  # the start-up New Document dialog: Cancel leaves the empty workspace
    time.sleep(0.6)
    s.move_pointer(1000, 800)
    s.screenshot(OUT / "wt_empty.png")
    base = lit(OUT / "wt_empty.png", (380, 520))
    # ---- keyboard: Tab reaches the first tile, Enter uses it
    key(s, "Tab")
    s.screenshot(OUT / "wt_tab.png")
    c.ok(bright_in(OUT / "wt_tab.png", (1330, 110, 1530, 135)) > 30,
         "Tab keeps the panels (the Colour tab is still drawn)")
    c.ok(lit(OUT / "wt_tab.png", (380, 520)) > base, "Tab lights the New document tile (keyboard focus)")
    key(s, "Return")
    time.sleep(0.8)
    s.screenshot(OUT / "wt_enter.png")
    c.ok(green_in(OUT / "wt_enter.png", (1205, 836, 1325, 864)) > 400,
         "Enter on the tile opens New Document (its green Create button)")
    key(s, "Escape")
    time.sleep(0.5)

    # ---- Make a meme: New Document on the Meme category, with the layout's size
    s.click(*TILES["meme"])
    time.sleep(0.8)
    s.screenshot(OUT / "wt_meme_dialog.png")
    s.click(1264, 850)  # Create Document
    time.sleep(1.2)
    d = s.call("doc_describe")["document"]
    c.eq((d["width"], d["height"]), (1200, 1200), "Make a meme > Create makes the Top and bottom meme")
    names = [l["name"] for l in layers_flat(s)]
    c.ok("Caption 1" in names and "Caption 2" in names and "Picture" in names, f"with its caption boxes ({names})")
    s.call("file_close", discard=True)
    time.sleep(0.6)

    # ---- the meme layout cards
    s.click(554, 557)  # the Top and bottom card
    time.sleep(1.0)
    names = [l["name"] for l in layers_flat(s)]
    c.ok("Caption 1" in names and "Caption 2" in names, f"the Top and bottom card makes a meme straight away ({names})")
    s.screenshot(OUT / "wt_card_meme.png")
    s.call("file_close", discard=True)
    time.sleep(0.6)
    s.click(921, 362)  # close the Meme window that came with the meme
    time.sleep(0.5)

    # ---- Open example: a menu, the example opens in Effects
    s.click(*TILES["example"])
    time.sleep(0.6)
    s.screenshot(OUT / "wt_examples.png")
    s.click(893, 556)  # Title animation
    time.sleep(2.0)
    c.eq(s.call("tool_list")["persona"], "Effects", "an example opens in the Effects persona")
    a = s.call("anim_get")
    c.ok(len(a.get("tracks", [])) > 0, f"and it is animated ({len(a.get('tracks', []))} tracks)")
    s.screenshot(OUT / "wt_example_open.png")

sys.exit(c.finish())
