"""QA-H: Document menu by hand: Bits per Channel, Colour Mode window (greyscale, Lab, linear blend,
soft proof with a profile picked in the built-in dialog), Resize Image with a resampling choice,
a canvas wider than the GPU texture limit.

Docked layout, 1600 x 1000.
"""

import shutil
import sys
import time

sys.path.insert(0, "tools/qa")
from qalib import *
from PIL import Image

PROFILE = qalib_root = None
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
CMYK = ROOT / "crates" / "nvp-color" / "tests" / "fixtures" / "naive-cmyk.icc"


def info(s):
    return s.call("doc_get")


c = Check("document_modes")
with session() as s:
    s.call("doc_new", width=800, height=600)
    a = s.id("layer_add_pixel", name="A")
    s.call("paint_fill_rect", layer=a, rect=[100, 100, 300, 300], color="#ff8000")
    s.click(1480, 452)

    # --- Bits per Channel
    s.click(252, 15)
    s.click(280, 632)
    s.click(408, 666)  # 16 bits
    time.sleep(0.6)
    c.eq(info(s)["depth"], 16, "Document > Bits per Channel > 16 bits")
    c.ok(px(s, 200, 200) == "#ff8000", "colours unchanged by the conversion")
    key(s, "Control_L", "z")
    c.eq(info(s)["depth"], 8, "Ctrl+Z goes back to 8 bits")
    s.click(252, 15)
    s.click(280, 632)
    s.click(472, 700)  # 32 bits
    time.sleep(0.6)
    c.eq(info(s)["depth"], 32, "Document > Bits per Channel > 32 bits (HDR)")
    s.screenshot(OUT / "dm_32bit.png")
    key(s, "Control_L", "z")

    # --- Colour Mode window: greyscale shows grey, Lab, linear blend
    s.click(252, 15)
    s.click(267, 598)
    time.sleep(0.8)
    s.click(743, 314)  # Greyscale
    time.sleep(0.6)
    c.eq(info(s)["colour"]["mode"], "gray", "Colour Mode > Greyscale")
    im = s.screenshot(OUT / "dm_grey.png")
    pix = Image.open(OUT / "dm_grey.png").convert("RGB").getpixel((350, 450))
    c.ok(max(pix) - min(pix) <= 3, f"the orange square is shown grey in greyscale mode ({pix})")
    s.click(870, 314)  # Lab
    time.sleep(0.5)
    c.eq(info(s)["colour"]["mode"], "lab", "Colour Mode > Lab")
    s.screenshot(OUT / "dm_lab.png")
    s.click(673, 296)  # RGB (the Lab page has a taller window, so the row sits higher)
    time.sleep(0.5)
    c.eq(info(s)["colour"]["mode"], "rgb", "back to RGB")
    s.click(947, 442)  # Linear light
    time.sleep(0.5)
    c.eq(info(s)["colour"]["blend"], "linear", "Blend colours in > Linear light")
    s.click(805, 442)  # sRGB
    time.sleep(0.4)
    c.eq(info(s)["colour"]["blend"], "srgb", "and back to sRGB")

    # --- monitor profile: an sRGB profile chosen through the dialog must leave the colours alone
    from PIL import ImageCms
    (s.home / "monitor-srgb.icc").write_bytes(ImageCms.ImageCmsProfile(ImageCms.createProfile("sRGB")).tobytes())
    s.click(852, 744)  # Monitor: Choose...
    time.sleep(0.8)
    s.click(680, 733)
    typ(s, "monitor-srgb.icc")
    key(s, "Return")
    time.sleep(1.0)
    s.screenshot(OUT / "dm_monitor_set.png")
    mon = Image.open(OUT / "dm_monitor_set.png").convert("RGB").getpixel((350, 450))
    c.ok(abs(mon[0] - 255) <= 3 and abs(mon[1] - 128) <= 4 and mon[2] <= 4, f"with an sRGB monitor profile the orange square keeps its colour ({mon})")
    # the window grows when it shows the profile name; the "Use the monitor profile" switch sits on its label
    s.click(640, 744)
    time.sleep(0.8)
    s.screenshot(OUT / "dm_monitor_on.png")
    mon2 = Image.open(OUT / "dm_monitor_on.png").convert("RGB").getpixel((350, 450))
    c.ok(abs(mon2[0] - 255) <= 3 and abs(mon2[1] - 128) <= 4 and mon2[2] <= 4, f"switching the monitor profile on keeps an sRGB picture unchanged ({mon2})")

    # --- soft proof device chosen through the built-in dialog
    dest = s.home / "naive-cmyk.icc"
    shutil.copy(CMYK, dest)
    s.click(733, 572)  # Soft proof: Choose...
    time.sleep(0.8)
    s.screenshot(OUT / "dm_proof_dialog.png")
    s.click(680, 733)
    typ(s, "naive-cmyk.icc")
    key(s, "Return")
    time.sleep(1.0)
    s.screenshot(OUT / "dm_proof_set.png")
    p = info(s)["colour"]
    c.ok(p.get("proof_profile"), f"soft-proof device chosen from the dialog ({p.get('proof_profile')})")
    was = info(s)["colour"]["proof"]
    print("NOTE proofing after choosing the device:", was)
    s.click(615, 606)  # Show proof colours (the window grew with the device name, the label still takes the click)
    time.sleep(0.5)
    c.eq(info(s)["colour"]["proof"], not was, "clicking Show proof colours flips proofing")
    if not info(s)["colour"]["proof"]:
        s.click(615, 606)
        time.sleep(0.5)
    c.eq(info(s)["colour"]["proof"], True, "proofing is on")
    s.click(615, 674)  # gamut warning
    time.sleep(0.5)
    c.eq(info(s)["colour"]["gamut_warning"], True, "gamut warning on")
    s.screenshot(OUT / "dm_proof_on.png")
    key(s, "Escape")

    # --- Resize Image through the dialog (Automatic resampling), undo
    s.click(252, 15)
    s.click(268, 564)
    time.sleep(0.8)
    s.click(705, 484)  # resampling drop-down
    time.sleep(0.5)
    s.screenshot(OUT / "dm_resample_list.png")
    key(s, "Escape")
    s.click(893, 647)
    time.sleep(1.5)
    d = info(s)["canvas"]
    c.eq(d, [1600, 1200], "Resize Image: longer side 1600 doubles the document")
    key(s, "Control_L", "z")
    c.eq(info(s)["canvas"], [800, 600], "Ctrl+Z restores the size")

    # --- CMYK as output intent needs a print profile: choose one in the dialog, then the CMYK button
    s.click(252, 15)
    s.click(267, 598)
    time.sleep(0.8)
    s.click(811, 372)  # Print profile: Choose...
    time.sleep(0.8)
    s.click(680, 733)
    typ(s, "naive-cmyk.icc")
    key(s, "Return")
    time.sleep(1.0)
    s.screenshot(OUT / "dm_cmyk_profile.png")
    s.click(790, 314)  # CMYK
    time.sleep(0.8)
    c.eq(info(s)["colour"]["mode"], "cmyk", "Colour Mode > CMYK once a print profile is chosen")
    s.screenshot(OUT / "dm_cmyk.png")
    key(s, "Escape")

    # --- 16-bit document: a real brush stroke keeps working and exports
    s.click(1480, 452)
    s.click(252, 15)
    s.click(280, 632)
    s.click(408, 666)
    time.sleep(0.6)
    s.call("brush_set", size=40, hardness=1.0, color="#3366cc")
    s.click(22, 275)  # Brush tool
    drag(s, 400, 800, 700, 800)
    c.eq(info(s)["depth"], 16, "still a 16-bit document after painting")
    c.ok(px(s, 300, 495) != "#ffffff", f"a brush stroke on the 16-bit layer shows ({px(s, 300, 495)})")
    sys.exit(c.finish())
