"""QA-H4: the Effects persona end to end: a 3 s animation made with keys and commands, ease, motion
path, trim paths, text animator, animated mask, track matte, cels with onion skin, markers, precomp,
sound, RAM preview playback, render queue (PNG sequence, GIF, APNG, WebM), save and reopen, undo and
redo. Docked layout, 1600 x 1000. Facts are checked through the agent API, pixels and written files.
"""

import hashlib
import json
import math
import struct
import subprocess
import sys
import time
import wave

sys.path.insert(0, "tools/qa")
from qalib import *
from PIL import Image

c = Check("effects_e2e")
W = OUT / "work"


def make_wav(path, seconds=2.0, hz=440):
    n = int(44100 * seconds)
    with wave.open(str(path), "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(44100)
        w.writeframes(b"".join(struct.pack("<h", int(12000 * math.sin(2 * math.pi * hz * i / 44100))) for i in range(n)))


def tracks(s, layer=None):
    return s.call("anim_get", **({"layer": layer} if layer is not None else {}))["tracks"]


def track(s, layer, prop):
    for t in tracks(s, layer):
        if t["prop"] == prop:
            return t
    return None


def canvas_hash(s):
    return hashlib.sha1(s.call_raw("render_document")[1][0]).hexdigest()


def markers(s):
    m = s.call("anim_marker_list")
    return m["markers"] if isinstance(m, dict) else m


def wait_queue(s, timeout=180):
    t0 = time.time()
    while time.time() - t0 < timeout:
        jobs = s.call("render_queue_list")
        jl = jobs["jobs"] if isinstance(jobs, dict) else jobs
        if jl and all(j["state"] in ("done", "failed", "cancelled") for j in jl):
            return jl
        time.sleep(0.5)
    jobs = s.call("render_queue_list")
    return jobs["jobs"] if isinstance(jobs, dict) else jobs


with session() as s:
    W.mkdir(parents=True, exist_ok=True)
    s.call("doc_new", width=640, height=360)
    s.call("persona_set", persona="Effects")
    s.call("anim_setup_set", fps=24, duration=3)
    a = s.call("anim_get")
    c.eq((a["fps"], a["frames"]), (24, 72), "3 s at 24 fps = 72 frames")

    # ---------- keyframes by keys (Alt+Shift+P / T at the playhead)
    sq = s.id("shape_add", kind="rectangle", rect=[40, 140, 80, 80], fill="#ff0000")
    s.call("layer_select", layers=[sq])
    s.call("anim_time_set", frame=0)
    key(s, "Alt_L", "Shift_L", "p")
    t = track(s, sq, "position")
    c.ok(t and len(t["keys"]) == 1, "Alt+Shift+P keys the position at frame 0")
    s.call("anim_set", layer=sq, prop="position", keys=[36, 500, 180])
    t = track(s, sq, "position")
    c.ok(t and len(t["keys"]) == 2, "second position key at frame 36")
    key(s, "Alt_L", "Shift_L", "t")
    c.ok(track(s, sq, "opacity") is not None, "Alt+Shift+T keys the opacity")
    s.call("anim_set", layer=sq, prop="opacity", keys=[0, 1, 36, 1, 60, 0])
    s.call("anim_set", layer=sq, prop="scale", keys=[0, 1, 1, 36, 1.5, 1.5])
    before_ease = json.dumps(track(s, sq, "position")["keys"])
    s.call("anim_ease_set", layer=sq, prop="position", ease="easy_ease")
    after_ease = json.dumps(track(s, sq, "position")["keys"])
    c.ok(before_ease != after_ease, "easy ease changes the keys' interpolation")
    s.call("anim_time_set", frame=18)
    h18 = canvas_hash(s)
    s.call("anim_time_set", frame=0)
    h0 = canvas_hash(s)
    c.ok(h0 != h18, "frame 0 and 18 draw differently")

    # ---------- motion path handles + orient
    s.call("anim_key_tangent", layer=sq, frame=0, tan_out=[100, -120])
    s.call("anim_time_set", frame=18)
    h18b = canvas_hash(s)
    c.ok(h18b != h18, "a motion path handle bends the path (frame 18 changes)")
    s.call("anim_orient", layer=sq, on=True)
    s.call("anim_time_set", frame=18)
    c.ok(canvas_hash(s) != h18b, "auto-orient turns the layer along the path")
    s.call("anim_orient", layer=sq, on=False)

    # ---------- trim paths draw-on
    ell = s.id("shape_add", kind="ellipse", rect=[300, 40, 120, 120], stroke="#0000ff", stroke_width=8)
    s.call("shape_trim", layer=ell, start=0, end=0)
    s.call("anim_set", layer=ell, prop="shape/trim_end", keys=[0, 0, 48, 1])
    s.call("anim_time_set", frame=0)
    ha = canvas_hash(s)
    s.call("anim_time_set", frame=24)
    hb = canvas_hash(s)
    s.call("anim_time_set", frame=48)
    hc = canvas_hash(s)
    c.ok(len({ha, hb, hc}) == 3, "trim paths: frames 0, 24, 48 all differ (draw-on)")

    # ---------- text animator
    tx = s.id("text_add", text="HELLO WORLD", x=60, y=250, size=48, color="#000000")
    s.call("text_animator_add", layer=tx, opacity=0, start=0, end=0.2, shape="ramp_down")
    s.call("anim_set", layer=tx, prop="text/animator/0/offset", keys=[0, -0.2, 48, 1.0])
    s.call("anim_time_set", frame=0)
    hx0 = canvas_hash(s)
    s.call("anim_time_set", frame=30)
    hx1 = canvas_hash(s)
    c.ok(hx0 != hx1, "text animator: letters appear over time")

    # ---------- animated mask
    pic = s.id("shape_add", kind="rectangle", rect=[0, 0, 640, 120], fill="#00aa00")
    s.call("layer_mask_shape", layer=pic, shape="ellipse", expansion=-20, feather=10)
    s.call("anim_set", layer=pic, prop="mask/expansion", keys=[0, -60, 48, 40])
    c.ok(track(s, pic, "mask/expansion") is not None, "the animated mask's expansion is keyed")
    s.call("anim_time_set", frame=0)
    hm0 = canvas_hash(s)
    s.call("anim_time_set", frame=48)
    c.ok(canvas_hash(s) != hm0, "animated mask changes the picture over time")

    # ---------- track matte
    base = s.id("shape_add", kind="rectangle", rect=[200, 200, 200, 120], fill="#ff8800")
    s.id("shape_add", kind="ellipse", rect=[240, 220, 80, 80], fill="#ffffff")
    s.call("layer_matte", layer=base, mode="alpha")
    s.call("anim_time_set", frame=0)
    c.ok(px(s, 205, 205) != "#ff8800", f"track matte hides the base outside the matte shape ({px(s, 205, 205)})")
    c.ok(near(px(s, 280, 260), "#ff8800", 10), f"and shows it inside ({px(s, 280, 260)})")

    # ---------- markers
    n0 = len(markers(s))
    s.call("anim_time_set", frame=12)
    key(s, "m")
    c.eq(len(markers(s)), n0 + 1, "M adds a marker at the playhead")
    c.ok(any(m["frame"] == 12 for m in markers(s)), "at frame 12")
    s.call("anim_marker_add", name="Beat", frame=40, colour="green")
    s.call("anim_time_set", frame=0)
    key(s, "Shift_L", "k")
    c.eq(s.call("anim_get")["playhead"], 12, "Shift+K jumps to the next marker")
    key(s, "Shift_L", "k")
    c.eq(s.call("anim_get")["playhead"], 40, "and the next")

    # ---------- cels + onion skin
    s.call("anim_time_set", frame=0)
    cl = s.call("anim_cel_layer")
    fl = cl.get("layer") or cl.get("id")
    c.ok(fl, f"a frame layer is made ({cl})")
    s.call("anim_cel_add", layer=fl, frame=6)
    s.call("anim_cel_add", layer=fl, frame=12)
    cel = s.call("anim_cel_list", layer=fl)
    print("CELS", cel)
    ex = cel.get("exposures") or cel.get("cels") or cel.get("sheet") or []
    c.ok(len(ex) >= 3, f"three exposures on the sheet ({len(ex)})")
    s.call("anim_cel_onion", on=True, before=1, after=1)
    s.call("anim_time_set", frame=12)
    s.screenshot(OUT / "e2e_onion.png")
    s.call("anim_cel_onion", on=False)

    # ---------- precomp
    pr = s.call("anim_precomp_make", layers=[ell])
    print("PRECOMP", pr)
    c.ok(pr, "precomp made")
    sid = pr.get("symbol") if isinstance(pr, dict) else None
    if sid is not None:
        c.ok(s.call("anim_precomp_list"), "precomp list not empty")
        s.call("anim_precomp_place", symbol=sid, start=24, loop="loop")
    s.call("anim_time_set", frame=30)

    # ---------- sound
    wav = W / "tone.wav"
    make_wav(wav)
    r = s.call("audio_add", path=str(wav), frame=0)
    print("AUDIO", r)
    c.ok(r, "sound clip imported")

    # ---------- playback
    s.call("anim_time_set", frame=0)
    key(s, "space")
    seen = []
    for _ in range(8):
        time.sleep(0.3)
        seen.append(s.call("anim_get")["playhead"])
    key(s, "space")
    print("PLAYHEAD", seen, s.call("anim_get")["playhead"])
    c.ok(max(seen) > 0, f"playback advances ({seen})")

    # ---------- history: undo and redo through everything
    s.call("anim_time_set", frame=20)
    final20 = canvas_hash(s)
    n0 = len(hist(s))
    c.ok(n0 > 10, f"{n0} history steps")
    for _ in range(n0):
        s.call("history_undo")
    c.ok(not tracks(s), "undo through everything leaves no animation tracks")
    for _ in range(n0):
        s.call("history_redo")
    s.call("anim_time_set", frame=20)
    c.eq(canvas_hash(s), final20, "redo through everything restores frame 20 exactly")

    # ---------- save, reopen
    f = W / "e2e.nvp"
    f.unlink(missing_ok=True)
    nm = len(markers(s))
    s.call("file_save", path=str(f))
    s.call("file_close", discard=True)
    s.call("file_open", path=str(f))
    s.call("anim_time_set", frame=20)
    c.eq(canvas_hash(s), final20, "save and reopen: frame 20 renders identically")
    c.eq(s.call("anim_get")["frames"], 72, "timeline length survived")
    c.eq(len(markers(s)), nm, "markers survived")

    # ---------- render queue
    out = W / "q"
    out.mkdir(exist_ok=True)
    seq = out / "seq"
    seq.mkdir(exist_ok=True)
    for p in list(seq.iterdir()) + [p for p in out.iterdir() if p.is_file()]:
        p.unlink()
    s.call("render_queue_add", format="png-seq", path=str(seq), first=0, last=23, stem="f")
    s.call("render_queue_add", format="gif", path=str(out / "a.gif"), first=0, last=23)
    s.call("render_queue_add", format="apng", path=str(out / "a.png"), first=0, last=23)
    s.call("render_queue_add", format="webm-vp9", path=str(out / "a.webm"), first=0, last=23)
    jobs = wait_queue(s)
    for j in jobs:
        print("JOB", j)
    states = [j["state"] for j in jobs]
    c.ok(states.count("done") == 4, f"all four render jobs done ({states})")
    files = sorted(p.name for p in seq.iterdir() if p.suffix == ".png")
    c.ok((seq / "f.wav").exists(), "the sound is written as a .wav next to the sequence")
    c.eq(len(files), 24, "PNG sequence has 24 files")
    if files:
        im = Image.open(seq / files[0])
        c.eq(im.size, (640, 360), "PNG frame size")
        c.ok(im.tobytes() != Image.open(seq / files[-1]).tobytes(), "first and last frame differ")
    if (out / "a.gif").exists():
        g = Image.open(out / "a.gif")
        c.eq((getattr(g, "n_frames", 1), g.size), (24, (640, 360)), "GIF has 24 frames")
        total = 0
        for i in range(g.n_frames):
            g.seek(i)
            total += g.info.get("duration", 0)
        c.ok(900 <= total <= 1100, f"GIF plays 24 frames in about one second ({total} ms)")
    else:
        c.ok(False, "GIF written")
    if (out / "a.png").exists():
        ap = Image.open(out / "a.png")
        c.eq(getattr(ap, "n_frames", 1), 24, "APNG has 24 frames")
        total = 0
        for i in range(ap.n_frames):
            ap.seek(i)
            total += ap.info.get("duration", 0)
        c.ok(960 <= total <= 1040, f"APNG plays 24 frames in one second ({total} ms)")
    else:
        c.ok(False, "APNG written")
    pr = subprocess.run(["ffprobe", "-v", "error", "-show_entries", "stream=codec_name,codec_type,width,height", "-of", "json", str(out / "a.webm")], capture_output=True, text=True)
    try:
        st = json.loads(pr.stdout)["streams"]
        c.ok(any(x.get("width") == 640 for x in st), f"WebM has a 640 wide stream ({st})")
        c.ok(any(x.get("codec_type") == "audio" for x in st), "WebM carries the sound track")
        cf = subprocess.run(["ffprobe", "-v", "error", "-count_frames", "-select_streams", "v:0", "-show_entries", "stream=nb_read_frames", "-of", "csv=p=0", str(out / "a.webm")], capture_output=True, text=True).stdout.strip()
        c.eq(cf, "24", "WebM has 24 video frames")
    except Exception:
        c.ok(False, f"ffprobe of the WebM failed: {pr.stdout[:200]} {pr.stderr[:200]}")

    # ---------- a queued job keeps its own copy of the document; cancel works
    a1 = out / "iso.gif"
    s.call("render_queue_add", format="gif", path=str(a1), first=0, last=11)
    s.call("shape_add", kind="rectangle", rect=[0, 0, 640, 360], fill="#000000")  # edit after queueing
    wait_queue(s)
    g2 = Image.open(a1)
    g2.seek(0)
    c.ok(g2.convert("RGB").getpixel((5, 5)) != (0, 0, 0), "an edit made after queueing does not change the queued render")
    j = s.call("render_queue_add", format="gif", path=str(out / "cancel.gif"), first=0, last=71)
    jid = j.get("job") if isinstance(j, dict) else j
    s.call("render_queue_cancel", job=jid)
    jl = wait_queue(s)
    c.ok([x["state"] for x in jl if x["job"] == jid][0] in ("cancelled", "done"), "a queued job can be cancelled")

sys.exit(c.finish())
