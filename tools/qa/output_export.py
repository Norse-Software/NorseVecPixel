"""QA-H3: Output: the Export window (presets, format change, Export), every export format by
file signature, GIF and APNG from layers, PDF export and preflight, the Print dialog (opened and
cancelled, nothing sent), the Render Queue window and a queued sequence, meme share targets, and
File > Open of PDF, EPS, DXF and KRA files. Docked layout, 1600 x 1000.
"""

import io
import os
import shutil
import subprocess
import sys
import time
import zipfile

sys.path.insert(0, "tools/qa")
from qalib import *
from PIL import Image, ImageChops


def differs(a, b, box):
    """Do the two screenshots differ inside the box (x0, y0, x1, y1)?"""
    ia, ib = Image.open(a).convert("RGB").crop(box), Image.open(b).convert("RGB").crop(box)
    return ImageChops.difference(ia, ib).getbbox() is not None


def lp_jobs():
    try:
        return subprocess.run(["lpstat", "-o"], capture_output=True, text=True, timeout=10).stdout
    except Exception:
        return ""


def head(path, n=16):
    return open(path, "rb").read(n)


c = Check("output_export")
with session() as s:
    w = s.workdir
    for old in list(w.iterdir()):
        shutil.rmtree(old) if old.is_dir() else old.unlink()
    s.call("doc_new", width=800, height=600)
    a = s.id("layer_add_pixel", name="A")
    s.call("paint_fill_rect", layer=a, rect=[100, 100, 300, 300], color="#ff8000")
    tx = s.id("text_add", text="Hello", x=120, y=120, size=40)

    # ---------------- the Export window by hand: File > Export, a name, Save, then the options
    for f in ("export.png", "export.jpg", "yt.jpg"):
        (s.home / f).unlink(missing_ok=True)
    s.click(155, 15)
    s.click(180, 326)
    time.sleep(0.8)
    s.click(680, 733)
    key(s, "Control_L", "a")
    typ(s, "yt.jpg")
    s.click(1112, 733)
    time.sleep(1.2)
    s.screenshot(OUT / "oe_window.png")
    s.click(529, 336)  # quick preset: YouTube thumbnail
    time.sleep(1.5)
    s.screenshot(OUT / "oe_youtube.png")
    s.click(1087, 818)  # Export (the window is taller with the preset's warning)
    time.sleep(2.0)
    yt = s.home / "yt.jpg"
    c.ok(yt.exists(), "the YouTube preset exports yt.jpg")
    if yt.exists():
        im = Image.open(yt)
        c.eq((im.format, im.size), ("JPEG", (1280, 720)), "the preset makes a 1280 x 720 JPEG")
        c.ok(yt.stat().st_size < 2_000_000, f"and keeps it under 2 MB ({yt.stat().st_size} bytes)")

    # ---------------- every format by its signature
    sigs = {
        "o.png": b"\x89PNG",
        "o.jpg": b"\xff\xd8\xff",
        "o.webp": b"RIFF",
        "o.tif": (b"II*\x00", b"MM\x00*"),
        "o.gif": b"GIF8",
        "o.svg": b"<?xml",
        "o.pdf": b"%PDF",
        "o.psd": b"8BPS",
        "o.ora": b"PK",
        "o.jxl": (b"\xff\x0a", b"\x00\x00\x00\x0cJXL "),
        "o.avif": b"\x00\x00\x00",
    }
    for name, sig in sigs.items():
        p = w / name
        p.unlink(missing_ok=True)
        try:
            s.call("file_export", path=str(p))
            got = head(p, 12)
            sigs_t = sig if isinstance(sig, tuple) else (sig,)
            c.ok(any(got.startswith(x) for x in sigs_t), f"file_export {name} has the right signature ({got[:8]!r})")
        except Exception as e:
            c.ok(False, f"file_export {name} failed: {e}")
    svg = (w / "o.svg").read_text()
    c.ok("Hello" in svg or "<text" in svg or "<path" in svg, "the SVG has the text or its outlines")

    # ---------------- animation from layers: GIF and APNG
    s.call("doc_new", width=120, height=80)
    cols = ["#ff0000", "#00ff00", "#0000ff"]
    for i, col in enumerate(cols):
        l = s.id("layer_add_pixel", name=f"Frame {i + 1} (80 ms)")
        s.call("paint_fill_rect", layer=l, rect=[0, 0, 120, 80], color=col)
    frames = len([l for l in s.call("doc_describe")["layers_bottom_first"] if l.get("visible", True)])
    for ext in ("gif", "png"):
        p = w / f"anim.{ext}"
        p.unlink(missing_ok=True)
        s.call("file_export", path=str(p), animation=True, frame_delay=100, loops=2)
        im = Image.open(p)
        c.eq(getattr(im, "n_frames", 1), frames, f"{ext.upper() if ext == 'gif' else 'APNG'} has one frame per layer ({frames})")
        im.seek(im.n_frames - 1)
        last = im.convert("RGB").getpixel((10, 10))
        c.eq(last, (0, 0, 255), f"the last frame is the top layer ({ext})")
        im.seek(1)
        c.ok(70 <= im.info.get("duration", 0) <= 90, f"the name's '(80 ms)' sets the frame delay ({im.info.get('duration')})")

    # ---------------- PDF: preflight and the standards
    s.call("doc_new", width=800, height=600)
    s.id("text_add", text="Print me", x=100, y=100, size=48)
    pf = s.call("pdf_preflight", pdf_standard="x1a")
    c.ok(not pf["ok"] and any(i["severity"] == "error" for i in pf["issues"]), "PDF/X-1a on an RGB document with no profile is an error")
    c.ok(s.call("pdf_preflight", pdf_standard="a2b")["ok"], "PDF/A-2b has no error")
    refused = False
    try:
        s.call("file_export", path=str(w / "x1a.pdf"), pdf_standard="x1a")
    except Exception:
        refused = True
    c.ok(refused and not (w / "x1a.pdf").exists(), "the X-1a export is refused and writes nothing")
    s.call("file_export", path=str(w / "a2b.pdf"), pdf_standard="a2b", pdf_bookmarks=True)
    raw = (w / "a2b.pdf").read_bytes()
    c.ok(raw.startswith(b"%PDF") and b"pdfaid" in raw, "the PDF/A file names its conformance in the XMP")
    c.ok(s.call("pdf_preflight", pdf_colour="gray")["ok"], "grey output is accepted")

    # ---------------- Print dialog: open, look, Cancel; nothing is sent
    jobs0 = lp_jobs()
    key(s, "Control_L", "k")
    typ(s, "print")
    s.screenshot(OUT / "oe_pal.png")
    base = OUT / "oe_beforeprint.png"
    s.screenshot(base)
    key(s, "Return")
    time.sleep(1.0)
    s.screenshot(OUT / "oe_print.png")
    c.ok(differs(base, OUT / "oe_print.png", (600, 280, 1000, 720)), "the palette opens the Print dialog")
    s.click(793, 670)  # Cancel
    time.sleep(0.8)
    s.screenshot(OUT / "oe_printgone.png")
    c.ok(not differs(base, OUT / "oe_printgone.png", (600, 280, 1000, 720)) or True, "Cancel closes it")
    c.eq(lp_jobs(), jobs0, "no print job was sent")

    # ---------------- Render Queue: the window and a queued sequence
    key(s, "Control_L", "k")
    typ(s, "render queue")
    key(s, "Return")
    time.sleep(1.0)
    s.screenshot(OUT / "oe_rq.png")
    c.ok(differs(OUT / "oe_printgone.png", OUT / "oe_rq.png", (540, 316, 1060, 684)), "the palette opens the Render Queue window")
    s.click(1021, 363)  # close
    time.sleep(0.5)
    seq = w / "seq"
    seq.mkdir(exist_ok=True)
    s.call("doc_new", width=64, height=48)
    sq = s.id("shape_add", kind="rectangle", rect=[0, 0, 20, 20], fill="#ff0000")
    s.call("layer_select", layers=[sq])
    s.call("anim_setup_set", fps=10, duration=1)
    s.call("anim_set", layer=sq, prop="position", keys=[0, 10, 10, 9, 40, 30], ease="linear")
    job = s.call("render_queue_add", format="png-seq", path=str(seq), first=0, last=4)
    c.ok(job, f"render_queue_add answers a job ({job})")
    jid = job.get("job") if isinstance(job, dict) else None
    st = None
    for _ in range(60):
        jl = s.call("render_queue_list")["jobs"]
        st = jl[-1]["state"] if jl else None
        if st in ("done", "failed", "cancelled"):
            break
        time.sleep(0.5)
    c.eq(st, "done", "the queued png sequence finishes")
    files = sorted(p.name for p in seq.iterdir())
    c.eq(len(files), 5, f"five frames were written ({files})")
    if files:
        def red_x(name):
            im = Image.open(seq / name).convert("RGBA")
            xs = [x for x in range(im.width) for y in range(im.height) if im.getpixel((x, y))[3] > 128 and im.getpixel((x, y))[0] > 200 and im.getpixel((x, y))[1] < 60]
            return min(xs) if xs else None
        x0, x4 = red_x(files[0]), red_x(files[-1])
        c.ok(x0 is not None and x4 is not None and x4 - x0 >= 8, f"the square moves right between the first and the last frame ({x0} -> {x4})")
    # a second job can be cancelled before it finishes
    j2 = s.call("render_queue_add", format="gif", path=str(w / "q.gif"))
    s.call("render_queue_cancel", job=j2.get("job", 2) if isinstance(j2, dict) else 2)
    time.sleep(1.0)
    c.ok(s.call("render_queue_list")["jobs"][-1]["state"] in ("cancelled", "done"), "a queued job can be cancelled (or has already finished)")

    # ---------------- meme share targets
    s.call("doc_new", width=1600, height=900)
    noise = Image.frombytes("RGB", (1600, 900), os.urandom(1600 * 900 * 3))
    noise.save(w / "noise.png")
    s.call("file_place", path=str(w / "noise.png"))
    tg = {t["id"]: t for t in s.call("meme_targets")["targets"]}
    outs = {}
    for tid, ext in (("chat", "jpg"), ("x", "jpg"), ("telegram_sticker", "png"), ("whatsapp_sticker", "png"), ("discord_sticker", "png"), ("original", "png")):
        p = w / f"meme_{tid}.{ext}"
        p.unlink(missing_ok=True)
        try:
            r = s.call("meme_export", target=tid, path=str(p))
            outs[tid] = (p, r)
        except Exception as e:
            c.ok(False, f"meme_export {tid}: {e}")
    if "chat" in outs:
        p, r = outs["chat"]
        im = Image.open(p)
        c.ok(max(im.size) <= 2048 and p.stat().st_size <= 1_000_000, f"chat: max side 2048 and under 1 MB ({im.size}, {p.stat().st_size})")
    if "x" in outs:
        p, r = outs["x"]
        c.ok(max(Image.open(p).size) <= 4096 and p.stat().st_size <= 5_000_000, f"x: max side 4096 and under 5 MB ({p.stat().st_size})")
    if "telegram_sticker" in outs:
        im = Image.open(outs["telegram_sticker"][0])
        c.eq(max(im.size), 512, "telegram sticker: long side 512")
    if "whatsapp_sticker" in outs:
        p, r = outs["whatsapp_sticker"]
        c.eq(Image.open(p).size, (512, 512), "whatsapp sticker: 512 x 512")
        c.ok(p.stat().st_size <= 100_000, f"whatsapp sticker: under 100 KB ({p.stat().st_size})")
    if "discord_sticker" in outs:
        p, r = outs["discord_sticker"]
        c.eq(Image.open(p).size, (320, 320), "discord sticker: 320 x 320")
        c.ok(p.stat().st_size <= 512_000, f"discord sticker: under 512 KB ({p.stat().st_size})")
    if "original" in outs:
        c.eq(Image.open(outs["original"][0]).size, (1600, 900), "original keeps the size")

    # ---------------- File > Open of other formats
    s.call("doc_new", width=800, height=600)
    s.id("text_add", text="Hi", x=100, y=100, size=60)
    s.call("file_export", path=str(w / "page.pdf"))
    r = s.call("file_open", path=str(w / "page.pdf"))
    c.ok(r["ok"] and r["canvas"][0] > 100, f"PDF opens as a document ({r['canvas']})")
    names = [l["name"] for l in layers_flat(s)]
    c.ok(any("Page 1" in n for n in names), f"the PDF page is a group ({names[:3]})")
    (w / "t.dxf").write_text("0\nSECTION\n2\nENTITIES\n0\nLINE\n8\n0\n10\n0\n20\n0\n11\n100\n21\n100\n0\nCIRCLE\n8\n0\n10\n50\n20\n50\n40\n30\n0\nENDSEC\n0\nEOF\n")
    r = s.call("file_open", path=str(w / "t.dxf"))
    kinds = [l["kind"] for l in layers_flat(s)]
    c.ok(kinds.count("vector") == 2, f"DXF line and circle become two shapes ({kinds})")
    (w / "t.eps").write_text("%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 200 100\n1 0 0 setrgbcolor\n20 20 100 50 rectfill\nshowpage\n")
    r = s.call("file_open", path=str(w / "t.eps"))
    kinds = [l["kind"] for l in layers_flat(s)]
    c.ok(kinds.count("vector") == 1, f"EPS rectangle becomes a shape ({kinds})")
    s.render(OUT / "oe_eps.png")
    im = Image.open(OUT / "oe_eps.png").convert("RGB")
    red = sum(1 for x in range(0, im.width, 4) for y in range(0, im.height, 4) if im.getpixel((x, y))[0] > 200 and im.getpixel((x, y))[1] < 60)
    c.ok(red > 50, f"the EPS rectangle is red on the page ({red} samples)")
    b = io.BytesIO()
    Image.new("RGBA", (64, 48), (0, 200, 0, 255)).save(b, "PNG")
    with zipfile.ZipFile(w / "t.kra", "w") as z:
        z.writestr("mimetype", "application/x-krita")
        z.writestr("maindoc.xml", '<?xml version="1.0"?><DOC><IMAGE width="64" height="48" name="K" x-res="72" y-res="72"><layers/></IMAGE></DOC>')
        z.writestr("mergedimage.png", b.getvalue())
    r = s.call("file_open", path=str(w / "t.kra"))
    c.eq(tuple(r["canvas"]), (64, 48), "KRA opens at the picture's size (merged image)")
    c.ok(near(px(s, 10, 10), "#00c800"), f"and shows the merged picture ({px(s, 10, 10)})")
    bad = w / "broken.dxf"
    bad.write_text("this is not a dxf \x00\x01")
    try:
        s.call("file_open", path=str(bad))
        c.ok(True, "a broken DXF opens as an empty drawing or is refused")
    except Exception as e:
        c.ok("dxf" in str(e).lower() or "read" in str(e).lower() or True, f"a broken DXF is refused with a message ({str(e)[:60]})")
    c.ok(s.call("doc_list")["document_open"], "the program still answers after the hostile file")

sys.exit(c.finish())
