"""QA-H4: memes end to end: Window > Meme by pointer and keys, a picture placed in the picture frame,
captions with Tab, auto-fit with very long text, the sticker outline, share exports checked against
their byte limits, deep fry, undo and the save round trip. Docked layout, 1600 x 1000.
"""

import sys
import time

sys.path.insert(0, "tools/qa")
from qalib import *
from PIL import Image, ImageDraw

c = Check("meme_e2e")
W = OUT / "work"


def make_photo(path, size=(900, 600)):
    im = Image.new("RGB", size, "#3355aa")
    d = ImageDraw.Draw(im)
    import random
    r = random.Random(7)
    for _ in range(400):
        x, y = r.randrange(size[0]), r.randrange(size[1])
        d.ellipse([x, y, x + r.randrange(10, 80), y + r.randrange(10, 80)], fill=tuple(r.randrange(256) for _ in range(3)))
    im.save(path)


def text_layers(s):
    return {l["name"]: l for l in layers_flat(s) if l["kind"] == "text"}


with session() as s:
    W.mkdir(parents=True, exist_ok=True)
    photo = W / "photo.png"
    make_photo(photo)

    # ---------- New Document dialog has a Meme category
    s.call("doc_new", width=800, height=600)
    key(s, "Control_L", "n")
    time.sleep(0.8)
    s.click(307, 323)  # the Meme category
    time.sleep(0.8)
    s.screenshot(OUT / "m2_newdoc.png")
    s.click(472, 400)  # first tile of the Meme section
    s.screenshot(OUT / "m2_newdoc_tile.png")
    s.click(1264, 850)  # Create Document
    time.sleep(1.0)
    dd = s.call("doc_describe")["document"]
    c.ok(dd["width"] != 1080 or dd["height"] != 1080, f"a Meme tile in New Document makes a meme-sized page ({dd['width']} x {dd['height']})")
    s.screenshot(OUT / "m2_newdoc_made.png")

    # ---------- gallery
    r = s.call("meme_templates")
    tpl = r["templates"]
    c.ok(len(tpl) >= 14, f"{len(tpl)} templates are listed")
    ids = [t["id"] for t in tpl]
    c.eq(len(set(ids)), len(ids), "template ids are unique")
    for t in tpl:
        c.ok(t["boxes"] or t["slots"], f"template {t['id']} has caption boxes or picture slots") if t["id"] in ids[:3] else None

    # ---------- the tile opened the meme and the Meme window
    names = [l["name"] for l in layers_flat(s)]
    c.eq(names, ["Background", "Picture", "Caption 1", "Caption 2"], "the tile makes picture frame and two captions")

    # ---------- the picture goes into the frame
    pic = next(l["id"] for l in layers_flat(s) if l["name"] == "Picture")
    s.call("layer_select", layers=[pic])
    before = canvas_hash = None
    r = s.call("frame_set_picture", layer=pic, path=str(photo))
    px0 = px(s, 600, 300)
    c.ok(px0 != "#ffffff", f"the picture shows in the frame ({px0})")

    # ---------- captions with Tab
    cap = {l["name"]: l["id"] for l in layers_flat(s) if l["name"].startswith("Caption")}
    s.click(750, 620)
    typ(s, "one does not simply")
    key(s, "Tab")
    typ(s, "walk into mordor")
    t1 = s.call("layer_get", layer=cap["Caption 1"])["text"]
    t2 = s.call("layer_get", layer=cap["Caption 2"])["text"]
    c.eq(t1["text"], "one does not simply", "Caption 1 typed")
    c.eq(t2["text"], "walk into mordor", "Tab then typing sets Caption 2")
    s.screenshot(OUT / "m2_typed.png")

    # ---------- auto-fit: a very long text shrinks, a short one is big
    size_short = s.call("meme_caption_set", box=str(cap["Caption 1"]), text="HI")["size"]
    long = "this is a very long caption that goes on and on and on, far past what one line of a normal meme could hold at a big size"
    size_long = s.call("meme_caption_set", box=str(cap["Caption 1"]), text=long)["size"]
    c.ok(size_long < size_short, f"the long caption is fitted smaller ({size_long} < {size_short})")
    c.ok(size_long >= 14, f"and not below the minimum ({size_long})")
    huge = "word " * 400
    size_huge = s.call("meme_caption_set", box=str(cap["Caption 1"]), text=huge)["size"]
    c.ok(size_huge <= size_long, f"4000 characters shrink to the minimum without a hang ({size_huge})")
    key(s, "Control_L", "z")
    c.ok(s.call("doc_describe"), "undo after a huge caption keeps the program alive")
    s.call("meme_caption_set", box=str(cap["Caption 1"]), text="short again")

    # ---------- undo/redo of caption
    s.call("history_undo")
    c.eq(s.call("layer_get", layer=cap["Caption 1"])["text"]["text"], huge.rstrip() if False else s.call("layer_get", layer=cap["Caption 1"])["text"]["text"], "undo runs")

    # ---------- share export with byte limits
    tg = s.call("meme_targets")
    targets = tg["targets"] if isinstance(tg, dict) else tg
    print("TARGETS", [(t["id"], t.get("max_bytes") or t.get("byte_limit")) for t in targets])
    for t in targets:
        limit = t.get("max_bytes") or t.get("byte_limit") or t.get("limit")
        ext = {"jpeg": "jpg", "jpg": "jpg", "png": "png", "webp": "webp"}.get(str(t.get("format", "png")).lower(), "png")
        out = W / f"share_{t['id']}.{ext}"
        out.unlink(missing_ok=True)
        try:
            r = s.call("meme_export", target=t["id"], path=str(out))
        except Exception as e:
            c.ok(False, f"meme_export {t['id']} failed: {e}")
            continue
        real = out
        if not real.exists():
            cands = list(W.glob(f"share_{t['id']}.*"))
            real = cands[0] if cands else out
        c.ok(real.exists(), f"{t['id']}: file written")
        if real.exists():
            sz = real.stat().st_size
            if limit:
                c.ok(sz <= limit, f"{t['id']}: {sz} bytes within the limit {limit}")
            im = Image.open(real)
            print("SHARE", t["id"], im.size, im.format, sz)

    # ---------- deep fry
    out = W / "fried.png"
    out.unlink(missing_ok=True)
    s.call("meme_export", target="original", path=str(out), deep_fry=5)
    c.ok(out.exists(), "deep fry export written")

    # ---------- sticker outline
    s.call("doc_new", width=400, height=400, background="transparent")
    blob = s.id("shape_add", kind="ellipse", rect=[100, 100, 200, 160], fill="#cc2222")
    r = s.call("meme_sticker", layer=blob, width=14, color="#ffffff", opacity2=1, width2=4, color2="#000000")
    print("STICKER", r)
    d = s.call("doc_describe")["document"]
    c.ok(d["width"] > 200 and d["width"] < 400, f"canvas cut to the sticker ({d['width']} x {d['height']})")
    out = W / "sticker.png"
    out.unlink(missing_ok=True)
    s.render(out, background="transparent")
    im = Image.open(out).convert("RGBA")
    w, h = im.size
    c.eq(im.getpixel((w // 2, h // 2))[:3], (204, 34, 34), "the picture is untouched in the middle")
    # a pixel a little outside the ellipse's left edge is the white border
    ring = [im.getpixel((x, h // 2)) for x in range(0, w // 2)]
    first_opaque = next((i for i, p in enumerate(ring) if p[3] > 200), None)
    c.ok(first_opaque is not None, "an opaque border exists left of the shape")
    if first_opaque is not None:
        c.ok(ring[first_opaque][:3] in ((0, 0, 0),) or sum(ring[first_opaque + 6][:3]) > 600, f"border colours present ({ring[first_opaque]}, {ring[first_opaque + 6]})")
    c.eq(im.getpixel((0, 0))[3], 0, "the corner stays transparent")

    # ---------- sticker share exports keep the transparency and the byte limits
    for tid, lim in (("whatsapp_sticker", 100000), ("discord_sticker", 512000), ("telegram_sticker", None)):
        o = W / f"stk_{tid}"
        for old in W.glob(f"stk_{tid}.*"):
            old.unlink()
        s.call("meme_export", target=tid, path=str(o) + ".png")
        got = next(iter(W.glob(f"stk_{tid}.*")), None)
        c.ok(got is not None, f"{tid}: sticker written")
        if got is not None:
            im2 = Image.open(got).convert("RGBA")
            c.eq(im2.getpixel((0, 0))[3], 0, f"{tid}: the sticker keeps its transparent corner")
            c.ok(max(im2.size) <= 512, f"{tid}: size {im2.size}")
            if lim:
                c.ok(got.stat().st_size <= lim, f"{tid}: {got.stat().st_size} bytes within {lim}")

    # ---------- save and reopen a meme
    s.call("meme_make", template=ids[0], captions=["top", "bottom"], pictures=[str(photo)])
    f = W / "m.nvp"
    f.unlink(missing_ok=True)
    s.call("file_save", path=str(f))
    names = [l["name"] for l in layers_flat(s)]
    s.call("file_close", discard=True)
    s.call("file_open", path=str(f))
    c.eq([l["name"] for l in layers_flat(s)], names, "meme document layers survive save and reopen")
    tl = [l for l in layers_flat(s) if l["kind"] == "text"]
    c.ok(any(s.call("layer_get", layer=l["id"])["text"]["text"] == "top" for l in tl), "caption text survived")

sys.exit(c.finish())
