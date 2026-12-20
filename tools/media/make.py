"""Makes the README pictures, the GIFs and the example documents.

    python3 tools/media/make.py --binary target/release/norsevecpixel [--only hero,zoom,...]

Run through tools/readme-media.sh. Needs gamescope (headless backend), ffmpeg
and Python 3 with Pillow and python-xlib. Writes docs/media/*.png, docs/media/hero-*.gif and
examples/*.nvp.

Every shot uses the floating layout (tools, options, panels and tabs as cards over a
full-window canvas). The two colour looks shown are Rose and Navy, dark and light.
"""

import argparse
import math
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

import nvp
import scenes

ROOT = Path(__file__).resolve().parents[2]
MEDIA = ROOT / "docs" / "media"
EXAMPLES = ROOT / "examples"
FONT_FILE = ROOT / "assets" / "fonts" / "NotoSans-Medium.ttf"
SCALE = 1.5  # interface scale: the window is 1600 x 1000 points, 2400 x 1500 pixels
SIZE = (2400, 1500)
# The part of the canvas no card covers, in screenshot pixels (between the tool card,
# the options card, the panels card and the document tabs of the floating layout).
FREE = (100, 146, 1866, 1394)
PNG_LIMIT = 700_000


def save_png(img, path, width=1600):
    img = img.convert("RGB")
    if img.width != width:
        img = img.resize((width, round(img.height * width / img.width)), Image.LANCZOS)
    img.save(path, optimize=True)
    if path.stat().st_size > PNG_LIMIT:
        q = img.quantize(256, method=Image.Quantize.LIBIMAGEQUANT, dither=Image.Dither.FLOYDSTEINBERG)
        q.save(path, optimize=True)
    print(f"  {path.relative_to(ROOT)}  {path.stat().st_size // 1024} KB")


def shot(s, name):
    return Image.open(s.screenshot(s.workdir / f"{name}.png", settle=1.2))


def save_doc(s, name):
    path = s.workdir / f"{name}.nvp"
    s.call("file_save", path=str(path), overwrite=True)
    return path


def keep_example(path):
    EXAMPLES.mkdir(exist_ok=True)
    dst = EXAMPLES / path.name
    shutil.copyfile(path, dst)
    print(f"  {dst.relative_to(ROOT)}  {dst.stat().st_size // 1024} KB")


def label(draw, xy, text, size=30, fill=(255, 255, 255), bg=(12, 14, 22, 200)):
    font = ImageFont.truetype(str(FONT_FILE), size)
    x, y = xy
    box = draw.textbbox((x, y), text, font=font)
    pad = size // 3
    draw.rounded_rectangle([box[0] - pad, box[1] - pad, box[2] + pad, box[3] + pad], radius=pad, fill=bg)
    draw.text((x, y), text, font=font, fill=fill)


def gif(frames_dir, out, fps=15, width=1100, colours=160):
    vf = (f"fps={fps},scale={width}:-1:flags=lanczos,split[a][b];"
          f"[a]palettegen=max_colors={colours}:stats_mode=diff[p];"
          "[b][p]paletteuse=dither=bayer:bayer_scale=5:diff_mode=rectangle")
    subprocess.run(["ffmpeg", "-loglevel", "error", "-y", "-framerate", str(fps), "-i",
                    str(frames_dir / "f%04d.png"), "-vf", vf, "-loop", "0", str(out)], check=True)
    print(f"  {out.relative_to(ROOT)}  {out.stat().st_size // 1024} KB")


class Frames:
    def __init__(self, s, name):
        self.s = s
        self.dir = s.workdir / f"frames-{name}"
        shutil.rmtree(self.dir, ignore_errors=True)
        self.dir.mkdir()
        self.n = 0

    def grab(self, settle=0.35, repeat=1):
        p = self.dir / f"f{self.n:04d}.png"
        self.s.screenshot(p, settle=settle)
        for _ in range(repeat - 1):
            self.n += 1
            shutil.copyfile(p, self.dir / f"f{self.n:04d}.png")
        self.n += 1


def session(b, work, look, theme="dark", layout="floating"):
    return nvp.Session(b, work, ui_scale=SCALE, size=SIZE, look=look, theme=theme, layout=layout)


def set_look(s, look=None, theme=None):
    """Switches the colour look and/or the brightness of the running program."""
    args = {}
    if look:
        args["look"] = look
    if theme:
        args["theme"] = theme
    s.call("settings_set", **args)
    time.sleep(0.8)


# Where View > Fit puts the middle of the document (the middle of the free part of the
# canvas), in screenshot pixels; measured from a fitted document.
FIT_CENTRE = (975.0, 771.5)


def canvas_map(s, doc_w, doc_h, percent):
    """Fits the document, sets the zoom (100 % = one window pixel per document pixel) and
    returns (x0, y0, k): the window pixel of the document's top-left corner and the window
    pixels per document pixel."""
    s.call("view_fit")
    s.call("view_zoom", percent=percent)
    k = percent / 100
    return FIT_CENTRE[0] - doc_w / 2 * k, FIT_CENTRE[1] - doc_h / 2 * k, k


# -- the pictures ---------------------------------------------------------


def make_hero(b, work):
    """The poster in all four looks, the layer drag GIF (Rose), the Free Transform GIF
    (Navy) and the Export window (Navy)."""
    with session(b, work, "rose") as s:
        ids = scenes.aurora_poster(s)
        s.render(work / "aurora-picture.png", max_size=620)
        scenes.hero_view(s, ids)
        keep_example(save_doc(s, "Aurora poster"))
        save_png(shot(s, "hero-rose-dark"), MEDIA / "hero-rose-dark.png")
        set_look(s, theme="light")
        save_png(shot(s, "hero-rose-light"), MEDIA / "hero-rose-light.png")
        set_look(s, look="navy")
        save_png(shot(s, "hero-navy-light"), MEDIA / "hero-navy-light.png")
        set_look(s, theme="dark")
        save_png(shot(s, "hero-navy-dark"), MEDIA / "hero-navy-dark.png")

        # Navy: a Free Transform of the title, turned, scaled and slanted step by step. Each
        # step is a live session with its frame on the canvas; history_undo commits it and
        # takes it back again (so a step must change something, or the undo would take the
        # step before it).
        f = Frames(s, "transform")
        f.grab(settle=1.0, repeat=8)
        n = 48
        for i in range(1, n):
            t = i / n
            w = math.sin(math.pi * t)
            s.call("transform_free", layers=[str(ids["title"])], rotate=-12 * math.sin(2 * math.pi * t),
                   scale_x=1 + 0.18 * w, scale_y=1 + 0.18 * w, move_y=-80 * w,
                   skew_x=8 * math.sin(4 * math.pi * t), open=True)
            f.grab(settle=0.2)
            s.call("history_undo")
        f.grab(settle=0.6, repeat=10)
        gif(f.dir, MEDIA / "hero-transform-navy.gif", fps=12, width=960)

        # Rose: the stars and the moon (141 layers) dragged together with the Move tool.
        set_look(s, look="rose")
        s.call("layer_select", layers=[str(i) for i in ids["stars"]] + [str(ids["moon"])])
        x0, y0, k = canvas_map(s, 1920, 1200, 86)
        mx, my = x0 + 1555 * k, y0 + 225 * k
        f = Frames(s, "drag")
        f.grab(settle=0.6, repeat=6)
        s.press(mx, my, settle=0.2)
        n = 44
        for i in range(1, n + 1):
            a = 2 * math.pi * i / n
            dx = (-480 * math.sin(a / 2) ** 2 - 60 * math.sin(a)) * k
            dy = 180 * math.sin(a) * k
            s.move_pointer(mx + dx, my + dy, settle=0.03)
            f.grab(settle=0.08)
        s.release(settle=0.3)
        f.grab(settle=0.5, repeat=6)
        gif(f.dir, MEDIA / "hero-drag-rose.gif", fps=15, width=960)
        s.call("history_undo")

        set_look(s, look="navy")
        s.call("layer_select", layers=[str(ids["title"])])
        scenes.export_window(s)
        save_png(shot(s, "export"), MEDIA / "export-navy.png")


def make_effects(b, work):
    with session(b, work, "rose") as s:
        ids = scenes.effects_board(s)
        scenes.effects_view(s, ids)
        keep_example(save_doc(s, "Layer effects"))
        save_png(shot(s, "effects"), MEDIA / "effects-rose.png")


def make_zoom(b, work):
    with session(b, work, "rose") as s:
        ids = scenes.rosette(s)
        scenes.rosette_view(s, ids)
        keep_example(save_doc(s, "Rosette"))
        s.call("view_zoom", percent=100)
        a = shot(s, "zoom-100").crop(FREE)
        s.call("view_zoom", percent=2000)
        z = shot(s, "zoom-2000").crop(FREE)
        # Side by side, with the part the right half shows marked on the left.
        w, h = a.size
        out = Image.new("RGB", (2 * w + 24, h), (18, 20, 28))
        out.paste(a, (0, 0))
        out.paste(z, (w + 24, 0))
        d = ImageDraw.Draw(out, "RGBA")
        cx, cy = w / 2, h / 2
        bw, bh = w / 20, h / 20
        d.rectangle([cx - bw / 2, cy - bh / 2, cx + bw / 2, cy + bh / 2], outline=(255, 90, 90), width=4)
        label(d, (36, 30), "100 %", size=48)
        label(d, (w + 60, 30), "2000 %", size=48)
        save_png(out, MEDIA / "zoom.png", width=1600)
        # The GIF: in to 3000 % and out again.
        f = Frames(s, "zoom")
        s.call("view_zoom", percent=100)
        f.grab(settle=1.0, repeat=8)
        steps = 26
        for i in range(1, steps + 1):
            s.call("view_zoom", percent=100 * 30 ** (i / steps))
            f.grab(settle=0.3)
        f.grab(settle=0.6, repeat=14)
        for i in range(steps - 1, -1, -3):
            s.call("view_zoom", percent=100 * 30 ** (i / steps))
            f.grab(settle=0.3)
        f.grab(settle=0.6, repeat=8)
        gif(f.dir, MEDIA / "hero-zoom-rose.gif", fps=12, width=760, colours=96)


def make_layout(b, work):
    picture = work / "aurora-picture.png"
    if not picture.exists():
        make_hero(b, work)
    with session(b, work, "rose", theme="light") as s:
        ids = scenes.spread(s, picture)
        scenes.spread_view(s, ids)
        keep_example(save_doc(s, "Magazine page"))
        save_png(shot(s, "layout-rose"), MEDIA / "layout-rose-light.png")
        set_look(s, look="navy")
        save_png(shot(s, "layout-navy"), MEDIA / "layout-navy-light.png")


def make_mask(b, work):
    with session(b, work, "rose") as s:
        ids = scenes.dandelion(s)
        scenes.dandelion_view(s, ids)
        path = save_doc(s, "Seed head")
        x0, y0, k = canvas_map(s, 1600, 1000, 100)
        x0, y0 = round(x0), round(y0)
        after = shot(s, "mask-after")
        s.call("layer_set_visible", layer=str(ids["photo"]), visible=True)
        s.call("layer_set_visible", layer=str(ids["cut"]), visible=False)
        before = shot(s, "mask-before")
        s.call("layer_set_visible", layer=str(ids["photo"]), visible=False)
        s.call("layer_set_visible", layer=str(ids["cut"]), visible=True)
        save_doc(s, "Seed head")
        if path.stat().st_size < 1_000_000:
            keep_example(path)
        else:
            print(f"  Seed head.nvp is {path.stat().st_size // 1024} KB: not kept as an example")
        # The left half of the document shows the photo, the right half the cut-out.
        top, bottom = round(y0), round(y0 + 1000 * k)
        mid = round(x0 + 800 * k)
        out = after.copy()
        out.paste(before.crop((x0, top, mid, bottom)), (x0, top))
        d = ImageDraw.Draw(out, "RGBA")
        d.line([mid, top, mid, bottom], fill=(255, 255, 255, 220), width=3)
        label(d, (x0 + 30, top + 26), "Photo", size=34)
        label(d, (mid + 30, top + 26), "Select and Mask: new layer with mask", size=34)
        save_png(out, MEDIA / "select-and-mask-rose.png")


def make_warp(b, work):
    with session(b, work, "navy") as s:
        ids = scenes.badge_warp(s)
        keep_example(save_doc(s, "Ribbon badge"))
        scenes.badge_view(s, ids)
        save_png(shot(s, "warp"), MEDIA / "warp-navy.png")


def make_hdr(b, work):
    with session(b, work, "navy") as s:
        ids = scenes.sunset(s)
        scenes.sunset_view(s, ids)
        keep_example(save_doc(s, "Sunset HDR"))
        save_png(shot(s, "hdr"), MEDIA / "hdr-navy.png")


def make_arrange(b, work):
    with session(b, work, "navy") as s:
        ids = scenes.constellation(s)
        scenes.constellation_view(s, ids)
        keep_example(save_doc(s, "Arrange along a path"))
        f = Frames(s, "arrange")
        f.grab(settle=1.0, repeat=10)
        base = dict(path=str(ids["path"]), objects=[str(o) for o in ids["objects"]], order="colour")
        first = True
        for i in range(0, 31):
            if not first:
                s.call("history_undo")
            first = False
            s.call("shape_arrange_along_path", **base, start=i * 100 / 30 / 3, scale=60 + i * 1.4)
            f.grab(settle=0.15, repeat=2 if i in (0, 30) else 1)
        f.grab(settle=0.4, repeat=10)
        s.call("history_undo")
        for i, mx in enumerate([100, 140, 180, 220]):
            if i:
                s.call("history_undo")
            s.call("shape_arrange_along_path", **base, mode="fill", by_size=True, no_overlap=True, seed=3,
                   random_scale_min=60, random_scale_max=mx)
            f.grab(settle=0.3, repeat=8)
        f.grab(settle=0.4, repeat=12)
        gif(f.dir, MEDIA / "hero-arrange-navy.gif", fps=15, width=960)


def make_motion(b, work):
    """The Effects persona: the timeline with keys, and a short playback GIF."""
    with session(b, work, "navy") as s:
        ids = scenes.motion_title(s)
        scenes.motion_view(s, ids, frame=40)
        keep_example(save_doc(s, "Motion title"))
        save_png(shot(s, "effects-persona"), MEDIA / "effects-timeline-navy.png")
        f = Frames(s, "motion")
        s.call("anim_time_set", frame=0)
        f.grab(settle=0.8, repeat=2)
        for fr in range(2, 72, 3):
            s.call("anim_time_set", frame=fr)
            f.grab(settle=0.15)
        f.grab(settle=0.3, repeat=8)
        gif(f.dir, MEDIA / "hero-motion-navy.gif", fps=12, width=860, colours=128)


def make_meme(b, work):
    """A meme made from a built-in template, in the Layout persona."""
    with session(b, work, "rose") as s:
        scenes.meme_sample(s)
        save_png(shot(s, "meme"), MEDIA / "meme-rose.png")


def make_effects3d(b, work):
    """3D layers and a moving camera."""
    with session(b, work, "navy") as s:
        ids = scenes.cards_3d(s)
        scenes.cards_view(s, ids)
        save_png(shot(s, "cards3d"), MEDIA / "effects-3d-navy.png")


def make_library(b, work):
    """Effects from the library on one piece."""
    with session(b, work, "rose") as s:
        ids = scenes.library_scene(s)
        scenes.library_view(s, ids)
        save_png(shot(s, "library"), MEDIA / "effects-library-rose.png")


def make_templates(b, work):
    """A built-in animation template in the Effects persona."""
    with session(b, work, "navy") as s:
        scenes.template_scene(s)
        save_png(shot(s, "template"), MEDIA / "effects-templates-navy.png")


def make_memewin(b, work):
    """The Meme window beside a meme (docked layout, Navy look)."""
    with session(b, work, "navy", layout="docked") as s:
        scenes.meme_sample(s, template="top-bottom", captions=("ONE WINDOW", "EVERY CAPTION FITS"),
                           style="bar", close_window=False)
        save_png(shot(s, "memewin"), MEDIA / "meme-window-navy.png")


def make_welcome(b, work):
    """The start screen with its quick-start tiles (docked layout, Navy look)."""
    with session(b, work, "navy", layout="docked") as s:
        scenes.empty_workspace(s)
        save_png(shot(s, "welcome"), MEDIA / "welcome-navy.png")


STEPS = {
    "hero": make_hero,
    "effects": make_effects,
    "zoom": make_zoom,
    "layout": make_layout,
    "mask": make_mask,
    "warp": make_warp,
    "hdr": make_hdr,
    "arrange": make_arrange,
    "motion": make_motion,
    "meme": make_meme,
    "effects3d": make_effects3d,
    "library": make_library,
    "templates": make_templates,
    "memewin": make_memewin,
    "welcome": make_welcome,
}


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--binary", required=True)
    ap.add_argument("--only", default=",".join(STEPS))
    ap.add_argument("--work", default=None, help="folder for intermediate files (default: a temporary one)")
    a = ap.parse_args()
    MEDIA.mkdir(parents=True, exist_ok=True)
    work = Path(a.work) if a.work else Path(tempfile.mkdtemp(prefix="nvp-media-work-"))
    work.mkdir(parents=True, exist_ok=True)
    for name in a.only.split(","):
        t = time.time()
        print(f"{name} ...")
        STEPS[name](a.binary, work)
        print(f"  done in {time.time() - t:.0f} s")
    if not a.work:
        shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
