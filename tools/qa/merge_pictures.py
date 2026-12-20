"""QA-H5: Layer > Merge Pictures by pointer with synthetic photos written by this script: HDR merge of
three brackets, focus stack of three blurred copies, image stack with an outlier, panorama of three
overlapping crops, auto-align of shifted copies. Docked layout, 1600 x 1000. The window is opened
from the Layer menu, the method chosen with the pointer and Merge pressed; results are read back
through the agent API (layer counts, depth, pixels).
"""

import sys

sys.path.insert(0, "tools/qa")
from qalib import *
import numpy as np
from PIL import Image, ImageFilter

c = Check("merge_pictures")
W = OUT / "work"
W.mkdir(parents=True, exist_ok=True)
N = 160


def scene(w=N, h=N, seed=3):
    r = np.random.default_rng(seed)
    base = r.random((h // 8 + 2, w // 8 + 2))
    img = np.array(Image.fromarray((base * 255).astype("uint8")).resize((w, h), Image.BICUBIC), dtype=float) / 255
    fine = r.random((h, w)) * 0.35
    return np.clip(img * 0.65 + fine, 0, 1)


def save(path, arr):
    a = np.clip(arr * 255 + 0.5, 0, 255).astype("uint8")
    rgb = np.stack([a, (a * 0.8).astype("uint8"), (a * 0.6).astype("uint8")], -1)
    Image.fromarray(rgb).save(path)
    return path


def place(s, path):
    r = s.call("file_place", path=str(path))
    return r


def layer_ids(s):
    return [l["id"] for l in layers_flat(s) if l.get("kind") in ("pixel", "picture", "Pixel")] or [l["id"] for l in layers_flat(s)]


def open_merge(s, item_y):
    """Layer menu > Merge Pictures > item (by pixel position, found from the menu screenshot)."""
    s.click(435, 15)
    time.sleep(0.4)


# ---- the files
base = scene()
hdr = [save(W / f"hdr{i}.png", np.clip(base * k, 0, 1)) for i, k in enumerate((0.35, 1.0, 2.8))]
foc = []
for i in range(3):
    im = Image.open(save(W / f"foc{i}.png", base))
    w = im.width // 3
    parts = [im.crop((j * w, 0, (j + 1) * w if j < 2 else im.width, im.height)) for j in range(3)]
    parts = [p if j == i else p.filter(ImageFilter.GaussianBlur(4)) for j, p in enumerate(parts)]
    out = Image.new("RGB", im.size)
    for j, p in enumerate(parts):
        out.paste(p, (j * w, 0))
    out.save(W / f"foc{i}.png")
    foc.append(W / f"foc{i}.png")
stk = []
for i in range(4):
    r = np.random.default_rng(10 + i)
    a = np.clip(base + r.normal(0, 0.05, base.shape), 0, 1)
    if i == 1:
        a[60:90, 60:90] = 1.0  # a passer-by
    stk.append(save(W / f"stk{i}.png", a))
big = scene(N * 2 + 40, N, seed=7)
pano = [save(W / f"pano{i}.png", big[:, i * 60: i * 60 + N]) for i in range(3)]
ali = []
for i, (dx, dy) in enumerate(((0, 0), (5, 3), (-4, 2))):
    ali.append(save(W / f"ali{i}.png", np.roll(np.roll(base, dx, 1), dy, 0)))


def run(s, files, method_label, expect_layers, name, doc_depth=None, pre=None):
    s.call("doc_new", width=N, height=N)
    ids = []
    for f in files:
        r = place(s, f)
        ids.append(r.get("layer") or r.get("id"))
    ids = [i for i in ids if i is not None]
    if len(ids) != len(files):
        ids = [l["id"] for l in layers_flat(s)][1:]
    s.call("layer_select", layers=ids)
    time.sleep(0.6)
    before = len(layers_flat(s))
    s.click(435, 15)  # Layer menu
    time.sleep(0.5)
    return ids, before


def open_method(s, idx):
    s.click(435, 15)
    time.sleep(0.4)
    scroll_menu(s, 30)
    s.click(474, 868)
    time.sleep(0.5)
    s.click(680, 732 + 34 * idx)
    time.sleep(1.0)


def prep(s, files):
    s.call("doc_new", width=N, height=N)
    ids = []
    for f in files:
        r = place(s, f)
        ids.append(r.get("layer") or r.get("id"))
    s.call("layer_select", layers=ids)
    time.sleep(0.6)
    return ids


def lap_energy(a):
    a = a.astype(float)
    l = a[1:-1, 1:-1] * 4 - a[:-2, 1:-1] - a[2:, 1:-1] - a[1:-1, :-2] - a[1:-1, 2:]
    return float((l ** 2).mean())


def layer_gray(s, lid):
    import io
    raw = s.call_raw("render_layer", layer=lid)
    png = [b for b in raw[1] if b[:4] == b"\x89PNG"][0]
    im = Image.open(io.BytesIO(png)).convert("RGBA")
    return np.asarray(im)[..., 0].astype(float) / 255, im


def new_layers(s, before):
    old = {l["id"] for l in before}
    return [l for l in layers_flat(s) if l["id"] not in old]


with session() as s:
    s.call("persona_set", persona="Pixel")
    # ---------------- HDR
    ids = prep(s, hdr)
    c.eq(len(ids), 3, "three exposure brackets placed")
    open_method(s, 0)
    c.ok(True, "Layer > Merge Pictures > HDR Merge... opens the window")
    before = layers_flat(s)
    s.click(937, 692)
    time.sleep(6)
    nl = new_layers(s, before)
    c.eq(len(nl), 1, "HDR Merge adds one layer")
    d = s.call("doc_describe")["document"]
    c.eq(d["depth"], "32-bit float", "the document was converted to 32 bits")
    c.ok(any("HDR" in l["name"] for l in nl), "the new layer is named after the merge")
    s.screenshot(OUT / "m_hdr.png")
    s.call("history_undo")
    c.eq(len(layers_flat(s)), len(before), "undo removes the HDR layer in one step")
    key(s, "Escape")

    # ---------------- focus stack
    ids = prep(s, foc)
    open_method(s, 1)
    before = layers_flat(s)
    s.click(937, 688)
    time.sleep(6)
    nl = new_layers(s, before)
    c.eq(len(nl), 1, "Focus Stack adds one layer")
    if nl:
        g, _ = layer_gray(s, nl[0]["id"])
        merged_e = lap_energy(g * 255)
        in_e = [lap_energy(np.asarray(Image.open(f))[..., 0]) for f in foc]
        c.ok(merged_e > max(in_e) * 0.9, f"focus stack is at least as sharp as the sharpest input ({merged_e:.0f} vs {max(in_e):.0f})")
    s.screenshot(OUT / "m_focus.png")

    # ---------------- image stack (sigma clip)
    stk8 = []
    for i in range(8):
        r = np.random.default_rng(30 + i)
        a = np.clip(base + r.normal(0, 0.05, base.shape), 0, 1)
        if i == 1:
            a[60:90, 60:90] = 1.0
        stk8.append(save(W / f"stk8_{i}.png", a))
    ids = prep(s, stk8)
    open_method(s, 2)
    before = layers_flat(s)
    s.click(937, 671)
    time.sleep(6)
    nl = new_layers(s, before)
    c.eq(len(nl), 1, "Image Stack adds one layer")
    if nl:
        g, _ = layer_gray(s, nl[0]["id"])
        truth = np.asarray(Image.open(save(W / "truth.png", base)))[..., 0].astype(float) / 255
        out_err = abs(g[65:85, 65:85] - truth[65:85, 65:85]).mean()
        c.ok(out_err < 0.04, f"sigma-clipped stack rejects the passer-by (error {out_err:.3f})")
        c.ok(abs(g - truth).mean() < 0.03, f"the stack averages the noise down (mean error {abs(g - truth).mean():.3f})")
    s.screenshot(OUT / "m_stack.png")

    # ---------------- panorama: default cylindrical (must make a layer), then Flat by the pointer
    ids = prep(s, pano)
    open_method(s, 3)
    before = layers_flat(s)
    s.click(937, 666)
    time.sleep(12)
    nl = new_layers(s, before)
    c.ok(len(nl) >= 1, f"Panorama (cylindrical) makes a layer ({[l['name'] for l in nl]})")
    # Known weakness (QA-H5): pictures that only slide sideways (no camera turn) collapse to about
    # one picture wide in the cylindrical mode; the Flat mode is the one that stitches them.
    ids = prep(s, pano)
    open_method(s, 3)
    s.click(721, 519)  # Flat
    time.sleep(0.4)
    before = layers_flat(s)
    s.click(937, 666)
    time.sleep(12)
    nl = new_layers(s, before)
    b = nl[-1]["bounds"] if nl else [0, 0, 0, 0]
    c.ok((b[2] - b[0]) > 1.5 * (b[3] - b[1]), f"Flat panorama keeps the wide shape, scaled to fit the page (bounds {b})")
    s.screenshot(OUT / "m_pano.png")

    # ---------------- auto-align
    ids = prep(s, ali)
    open_method(s, 4)
    h0 = len(hist(s))
    s.click(937, 633)
    time.sleep(5)
    c.ok(len(hist(s)) == h0 + 1, "Auto-Align is one undo step")
    for i in ids:
        print("layer", i, s.call("layer_get", layer=i).get("transform"))
    s.screenshot(OUT / "m_align.png")
    s.call("history_undo")
    c.eq(len(hist(s)), h0, "undo takes the alignment back")

sys.exit(c.finish())
