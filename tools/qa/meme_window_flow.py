"""QA-H6: the simpler Meme window by pointer and keys (docked, 1600 x 1000): layout,
captions typed with Tab between them, a picture chosen through the built-in file dialog, Export
of a still meme; More opened, an animation chosen and Preview pressed; Export animated to a GIF
share target under its byte limit; an opened animated GIF turned into a timeline with "Use as
animation", captions added and exported as a GIF whose every frame shows the captions (frames
read back with PIL).
"""

import sys

sys.path.insert(0, "tools/qa")
from qalib import *
from PIL import Image, ImageDraw, ImageSequence

c = Check("meme_window_flow")
W = OUT / "work"
W.mkdir(parents=True, exist_ok=True)


def make_photo(path, size=(900, 600)):
    im = Image.new("RGB", size, "#3355aa")
    d = ImageDraw.Draw(im)
    import random
    r = random.Random(7)
    for _ in range(300):
        x, y = r.randrange(size[0]), r.randrange(size[1])
        d.ellipse([x, y, x + r.randrange(10, 80), y + r.randrange(10, 80)], fill=tuple(r.randrange(256) for _ in range(3)))
    im.save(path)


def make_gif(path, n=5, size=(320, 240)):
    frames = []
    for i in range(n):
        im = Image.new("RGB", size, (40 * i + 40, 80, 200 - 30 * i))
        ImageDraw.Draw(im).ellipse([20 + 50 * i, 80, 80 + 50 * i, 140], fill=(250, 250, 40))
        frames.append(im)
    frames[0].save(path, save_all=True, append_images=frames[1:], duration=[80, 80, 120, 80, 80], loop=0)


def file_dialog(s, folder, name):
    """The built-in file dialog: folder typed into the path field, then the file name."""
    s.click(700, 305)
    key(s, "Control_L", "a")
    typ(s, str(folder))
    key(s, "Return")
    time.sleep(0.8)
    s.click(680, 733)
    key(s, "Control_L", "a")
    typ(s, name)
    time.sleep(0.3)


def texts(s):
    return {l["name"]: (s.call("layer_get", layer=l["id"]).get("text") or {}).get("text") for l in layers_flat(s) if l["kind"] == "text"}


def white_rows(frame, box):
    """How many rows of `box` hold a run of caption white."""
    im = frame.convert("RGB").crop(box)
    n = 0
    for y in range(im.height):
        if sum(1 for x in range(im.width) if min(im.getpixel((x, y))) > 235) > 6:
            n += 1
    return n


with session() as s:
    photo = W / "mw_photo.png"
    make_photo(photo)
    gif = W / "mw_in.gif"
    make_gif(gif)
    for f in W.glob("mw_out*"):
        f.unlink()

    s.call("doc_new", width=800, height=600)
    s.call("meme_make", template="top-bottom")
    time.sleep(1.0)
    s.screenshot(OUT / "mw_start.png")

    # ---- captions with Tab between the two fields
    s.click(770, 467)
    key(s, "Control_L", "a")
    typ(s, "WHEN THE BUILD")
    key(s, "Tab")
    key(s, "Control_L", "a")
    typ(s, "FINALLY PASSES")
    time.sleep(0.6)
    t = texts(s)
    c.eq((t.get("Top caption"), t.get("Bottom caption")), ("WHEN THE BUILD", "FINALLY PASSES"), "the two captions typed, Tab between them")
    c.eq(active_tool(s), "Brush", "typing in the caption fields picks no tools")

    # ---- Choose picture... through the built-in file dialog
    s.click(724, 557)
    time.sleep(1.2)
    file_dialog(s, W, "mw_photo.png")
    s.screenshot(OUT / "mw_dialog.png")
    s.click(1112, 733)  # Open
    time.sleep(1.5)
    pic = [l for l in layers_flat(s) if l["name"] == "Picture"]
    c.ok(pic and px(s, 400, 300) not in ("#ffffff", "#cccccc"), f"the picture went into the meme's frame ({px(s, 400, 300)})")
    s.screenshot(OUT / "mw_picture.png")

    # ---- More: an animation, Preview
    s.click(693, 647)  # More
    time.sleep(0.6)
    s.screenshot(OUT / "mw_more.png")
    scroll_menu(s, 10, at=(820, 600))  # the window keeps its place; its body scrolls
    s.screenshot(OUT / "mw_more2.png")
    s.click(766, 550)  # Pop in
    time.sleep(0.8)
    a = s.call("anim_get")
    c.ok(len(a.get("tracks", [])) >= 2, f"Pop in animates the captions ({len(a.get('tracks', []))} tracks)")
    s.screenshot(OUT / "mw_anim.png")

    # ---- Export animated: the Chat GIF target, through the built-in save dialog
    s.click(729, 572)  # Export animated...
    time.sleep(1.2)
    file_dialog(s, W, "mw_out.gif")
    s.screenshot(OUT / "mw_save.png")
    s.click(1112, 733)  # Save
    out = W / "mw_out.gif"
    for _ in range(60):
        if out.exists() and out.stat().st_size > 0:
            break
        time.sleep(0.5)
    time.sleep(1.0)
    c.ok(out.exists(), "Export animated wrote a GIF")
    if out.exists():
        g = Image.open(out)
        n = sum(1 for _ in ImageSequence.Iterator(g))
        c.ok(n > 10, f"the GIF holds the animation ({n} frames)")
        c.ok(out.stat().st_size <= 5_000_000, f"under the Chat limit of 5 MB ({out.stat().st_size} bytes)")
        first = next(ImageSequence.Iterator(Image.open(out))).convert("RGB")
        last = [f.convert("RGB") for f in ImageSequence.Iterator(Image.open(out))][-1]
        top = (int(first.width * 0.1), 0, int(first.width * 0.9), int(first.height * 0.2))
        c.ok(white_rows(last, top) > white_rows(first, top), "the caption pops in (more white at the end than at the start)")
    s.screenshot(OUT / "mw_exported.png")

    # ---- an opened animated GIF: Use as animation, captions on it, a GIF out
    s.click(975, 362)  # close the Meme window
    time.sleep(0.4)
    s.call("file_open", path=str(gif))
    time.sleep(1.2)
    s.click(892, 583)  # OK on the import notes (one layer per frame)
    time.sleep(0.5)
    key(s, "Control_L", "k")
    time.sleep(0.4)
    typ(s, "Meme")
    time.sleep(0.4)
    key(s, "Return")
    time.sleep(1.0)
    s.screenshot(OUT / "mw_gif_window.png")
    steps0 = len(s.call("history_list")["steps_oldest_first"])
    s.click(725, 475)  # Use as animation
    time.sleep(0.8)
    a = s.call("anim_get")
    grp = [l for l in layers_flat(s) if l["name"] == "Animation"]
    cels = s.call("anim_cel_list", layer=grp[0]["id"]) if grp else {}
    print("cels", cels)
    c.ok(grp and len(cels.get("exposures", [])) == 5, "Use as animation puts the 5 frames on a frame layer")
    c.eq([e["hold"] for e in cels.get("exposures", [])], [2, 2, 3, 2, 2], "each frame is held for its own delay (25 fps)")
    c.eq(len(s.call("history_list")["steps_oldest_first"]), steps0 + 1, "Use as animation is one undo step")
    s.screenshot(OUT / "mw_gif_clip.png")
    s.click(757, 487)  # Add captions to this picture (the Animated picture group is gone)
    time.sleep(1.0)
    s.screenshot(OUT / "mw_gif_captions.png")
    s.click(770, 467)
    key(s, "Control_L", "a")
    typ(s, "EVERY FRAME")
    key(s, "Tab")
    key(s, "Control_L", "a")
    typ(s, "GETS WORDS")
    time.sleep(0.6)
    t = texts(s)
    c.eq(sorted(v for v in t.values() if v), ["EVERY FRAME", "GETS WORDS"], "captions typed over the animation")
    s.click(683, 647)  # the GIF target
    time.sleep(0.5)
    scroll_menu(s, 3, at=(820, 600))
    s.screenshot(OUT / "mw_gif_target.png")
    s.click(729, 617)  # Export animated...
    time.sleep(1.2)
    file_dialog(s, W, "mw_out2.gif")
    s.click(1112, 733)  # Save
    out2 = W / "mw_out2.gif"
    for _ in range(60):
        if out2.exists() and out2.stat().st_size > 0:
            break
        time.sleep(0.5)
    time.sleep(1.0)
    c.ok(out2.exists(), "the captioned animation was exported as a GIF")
    if out2.exists():
        frames = [f.convert("RGB") for f in ImageSequence.Iterator(Image.open(out2))]
        c.ok(len(frames) >= 5, f"the GIF holds every frame ({len(frames)})")
        w, h = frames[0].size
        top = (int(w * 0.1), 0, int(w * 0.9), int(h * 0.25))
        bottom = (int(w * 0.1), int(h * 0.75), int(w * 0.9), h)
        c.ok(all(white_rows(f, top) > 5 and white_rows(f, bottom) > 5 for f in frames),
             f"every frame shows both captions ({[white_rows(f, top) for f in frames]})")
        mids = {f.crop((0, int(h * 0.3), w, int(h * 0.7))).tobytes() for f in frames}
        c.ok(len(mids) >= 5, f"the picture under the captions still moves ({len(mids)} different frames)")

sys.exit(c.finish())
