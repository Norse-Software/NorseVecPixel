"""Demo documents for the README, built through the agent API.

Every scene is made from shapes, gradients, procedural fills, filters and
text in the bundled Noto Sans faces, so it is original and can be made again
on any machine. Each function builds its document in the running program
(see nvp.Session) and returns the ids the shot scripts need.
"""

import math
import time
import random

FONT = "Noto Sans"
# Only the regular face is chosen by name; it is the one shipped in assets/fonts.
FONT_MEDIUM = FONT


def wave_band(x0, x1, y, amp, thick, phase, n=48, freq=1.6, taper=True):
    """Points of a closed, wavy ribbon from x0 to x1 (for an aurora curtain)."""
    top, bottom = [], []
    for i in range(n + 1):
        t = i / n
        x = x0 + (x1 - x0) * t
        w = math.sin(math.pi * t) if taper else 1.0
        yy = y + amp * math.sin(2 * math.pi * freq * t + phase) + 0.35 * amp * math.sin(5.1 * t + phase * 2)
        top.append((x, yy - thick * w * (0.6 + 0.4 * math.sin(3 * t + phase))))
        bottom.append((x, yy + 0.25 * thick * w))
    pts = top + bottom[::-1]
    return [c for p in pts for c in p]


def ridge(x0, x1, base, peaks, seed, rough=18.0, n=60, depth=400):
    """A mountain ridge as a closed polygon from the left edge to the right edge."""
    rnd = random.Random(seed)
    pts = []
    for i in range(n + 1):
        t = i / n
        x = x0 + (x1 - x0) * t
        h = 0.0
        for (px, ph, pw) in peaks:
            h = max(h, ph * max(0.0, 1 - abs(t - px) / pw))
        h += rnd.uniform(-rough, rough) * (0.3 + h / 400)
        pts += [x, base - h]
    pts += [x1, base + depth, x0, base + depth]
    return pts


def stars(nvp, w, h, count, seed, parent, y_max):
    rnd = random.Random(seed)
    ids = []
    for i in range(count):
        x = rnd.uniform(0, w)
        y = rnd.uniform(0, y_max) ** 1.15 / y_max ** 0.15
        r = rnd.choice([0.8, 1.0, 1.2, 1.5, 1.8, 2.4]) if i % 9 else 3.2
        a = rnd.randint(110, 255)
        ids.append(nvp.id("shape_add", kind="ellipse", rect=[x - r, y - r, 2 * r, 2 * r],
                          fill=f"#ffffff{a:02x}", stroke="none", name=f"Star {i + 1}", parent=parent))
    return ids


def text_centre(nvp, text, y, size, w, font=FONT_MEDIUM, color="#ffffff", spacing=0.0, name=None, parent=None):
    args = dict(text=text, x=0, y=y, size=size, font=font, color=color, align="center",
                width=w, letter_spacing=spacing)
    if name:
        args["name"] = name
    if parent:
        args["parent"] = parent
    return nvp.id("text_add", **args)


def aurora_poster(nvp):
    """The hero: a festival poster of the northern lights (1920 x 1200)."""
    W, H = 1920, 1200
    nvp.call("doc_new", width=W, height=H, background="transparent")
    sky = nvp.id("layer_add_fill", kind="gradient", name="Night sky", shape="linear", angle=90,
                 stops=["0:#04061a", "0.45:#0d1240", "0.8:#2a1856", "1:#47205e"])
    star_group = nvp.id("layer_add_group", name="Stars")
    star_ids = stars(nvp, W, H, 140, 7, star_group, 760)

    aur = nvp.id("layer_add_group", name="Aurora")
    bands = [
        (-80, 1400, 360, 70, 260, 0.4, ["0:#36ffb000", "0.35:#36ffb0", "0.8:#1fd6c8", "1:#3a7bff00"]),
        (500, 2050, 300, 60, 220, 2.1, ["0:#7d5cff00", "0.4:#a26bff", "0.85:#38e0ff", "1:#38e0ff00"]),
        (200, 1700, 430, 40, 140, 4.0, ["0:#9dffd000", "0.5:#c7ffe6", "1:#5fffc000"]),
    ]
    ribbons = []
    for i, (x0, x1, y, amp, thick, ph, st) in enumerate(bands):
        rid = nvp.id("shape_add", kind="path", points=wave_band(x0, x1, y, amp, thick, ph), smooth=2.0,
                     fill="#40ffb0", stroke="none", name=f"Curtain {i + 1}", parent=aur)
        nvp.call("shape_set_gradient", layer=str(rid), kind="linear", stops=st[::-1] if i == 2 else st,
                 x0=(x0 + x1) / 2, y0=y - thick, x1=(x0 + x1) / 2, y1=y + thick * 0.4)
        nvp.call("layer_set_blend", layer=str(rid), blend="Screen")
        nvp.call("layer_set_opacity", layer=str(rid), opacity=0.9 if i < 2 else 0.55)
        ribbons.append(rid)
    nvp.call("layer_set_blend", layer=str(aur), blend="Screen")
    nvp.id("filter_add", filter="motion_blur", length=40, angle=90, target=str(aur), name="Rays")
    nvp.id("filter_add", filter="gaussian_blur", radius=11, target=str(aur), name="Soft light")

    moon = nvp.id("shape_add", kind="ellipse", rect=[1480, 150, 150, 150], fill="#fff4d6", stroke="none", name="Moon")
    nvp.call("shape_set_gradient", layer=str(moon), kind="radial", stops=["0:#fffaf0", "0.7:#ffe9b8", "1:#f2c98a"],
             x0=1530, y0=200, radius=110)
    nvp.call("layer_set_effect", layer=str(moon), effect="outer_glow", color="#ffd9a0", opacity=0.75, size=45, spread=0.05)

    far = nvp.id("shape_add", kind="path", points=ridge(-20, W + 20, 930, [(0.15, 260, 0.22), (0.42, 340, 0.25), (0.78, 290, 0.2), (0.97, 200, 0.15)], 3),
                 fill="#1a1d4a", stroke="none", name="Far ridge")
    nvp.call("shape_set_gradient", layer=str(far), kind="linear", stops=["0:#26265a", "1:#090b22"], x0=900, y0=600, x1=900, y1=1000)
    near = nvp.id("shape_add", kind="path", points=ridge(-20, W + 20, 1060, [(0.05, 220, 0.25), (0.33, 150, 0.2), (0.62, 260, 0.22), (0.9, 170, 0.2)], 11, rough=10),
                  fill="#080a1c", stroke="none", name="Near ridge")
    nvp.call("shape_set_gradient", layer=str(near), kind="linear", stops=["0:#14163a", "1:#03040d"], x0=900, y0=800, x1=900, y1=1200)
    nvp.call("layer_set_effect", layer=str(near), effect="drop_shadow", color="#000000", opacity=0.6, size=30, dx=0, dy=-6)

    title_group = nvp.id("layer_add_group", name="Title")
    title = text_centre(nvp, "AURORA", 690, 230, W, spacing=46, name="Title", parent=title_group)
    nvp.call("layer_set_effect", layer=str(title), effect="gradient_overlay", **{"from": "#b9fff0", "to": "#c9a8ff"}, opacity=1, angle=0)
    nvp.call("layer_set_effect", layer=str(title), effect="outer_glow", color="#59ffd2", opacity=0.55, size=28, spread=0.1)
    sub = text_centre(nvp, "A NIGHT OF LIGHT AND SOUND", 960, 38, W, font=FONT, color="#dfe4ff", spacing=14,
                      name="Tagline", parent=title_group)
    date = text_centre(nvp, "12 - 14 MARCH  \u00b7  OPEN AIR  \u00b7  FREE ENTRY", 1030, 26, W, font=FONT_MEDIUM,
                       color="#8fe9ff", spacing=8, name="Dates", parent=title_group)
    line = None
    return {"title": title, "moon": moon, "aurora": aur, "ribbons": ribbons, "near": near, "sub": sub, "date": date, "line": line,
            "stars": star_ids}


def hero_view(nvp, ids):
    """Vector persona, Move tool, the title selected so its frame and styles show."""
    nvp.call("persona_set", persona="Vector")
    nvp.call("tool_set", tool="Move")
    nvp.call("layer_select", layers=[str(ids["title"])])
    nvp.call("view_fit")


def label(nvp, text, x, y, w, size=22, color="#c8d0e6", parent=None):
    args = dict(text=text, x=x, y=y, size=size, font=FONT, color=color, align="center", width=w)
    if parent:
        args["parent"] = parent
    return nvp.id("text_add", **args)


def effects_board(nvp):
    """Four cards: layer styles, blend modes, neon text and a masked live filter."""
    W, H = 1600, 1000
    nvp.call("doc_new", width=W, height=H, background="transparent")
    nvp.id("layer_add_fill", kind="gradient", name="Backdrop", shape="radial", center_x=0.5, center_y=0.35,
           scale=140, stops=["0:#232a3f", "1:#0a0c14"])
    text_centre(nvp, "Every effect stays editable", 70, 52, W, color="#f2f4fb", name="Heading")
    text_centre(nvp, "Layer styles, blend modes and filter layers are settings, not pixels.", 145, 24, W,
                color="#8f9bbb", name="Subheading")
    xs = [70, 450, 830, 1210]
    cards = []
    for i, x in enumerate(xs):
        g = nvp.id("layer_add_group", name=["Bevel and glow", "Blend modes", "Neon type", "Live filter"][i])
        c = nvp.id("shape_add", kind="rounded_rectangle", rect=[x, 230, 320, 560], corner_radius=28,
                   fill="#1c2236", stroke="#ffffff1c", stroke_width=1.5, name="Card", parent=g)
        nvp.call("shape_set_gradient", layer=str(c), kind="linear", stops=["0:#262e48", "1:#151a2a"],
                 x0=x + 160, y0=230, x1=x + 160, y1=790)
        nvp.call("layer_set_effect", layer=str(c), effect="drop_shadow", color="#000000", opacity=0.55, size=36, dy=22)
        cards.append(g)
    # 1: a gold star with bevel, glow and shadow.
    star = nvp.id("shape_add", kind="star", rect=[110, 300, 240, 240], star_points=5, inner_ratio=0.48,
                  fill="#ffc94a", stroke="none", name="Star", parent=cards[0])
    nvp.call("shape_set_gradient", layer=str(star), kind="radial", stops=["0:#fff1b0", "0.6:#ffc23a", "1:#e08a12"],
             x0=220, y0=400, radius=140)
    nvp.call("layer_set_effect", layer=str(star), effect="bevel", highlight="#ffffff", shadow="#7a3d00",
             highlight_opacity=0.8, shadow_opacity=0.7, size=8, depth=2.5, dx=-4, dy=-4)
    nvp.call("layer_set_effect", layer=str(star), effect="outer_glow", color="#ffb02e", opacity=0.6, size=30, spread=0.05)
    nvp.call("layer_set_effect", layer=str(star), effect="drop_shadow", color="#000000", opacity=0.5, size=14, dy=10)
    label(nvp, "Bevel, glow, shadow", 70, 700, 320, parent=cards[0])
    # 2: three light circles in Screen mode.
    for j, (cx, cy, col) in enumerate([(610, 380, "#ff3b5c"), (560, 470, "#2fe07a"), (660, 470, "#3a7bff")]):
        d = nvp.id("shape_add", kind="ellipse", rect=[cx - 85, cy - 85, 170, 170], fill=col, stroke="none",
                   name=["Red", "Green", "Blue"][j], parent=cards[1])
        nvp.call("layer_set_blend", layer=str(d), blend="Screen")
    label(nvp, "Blend modes", 450, 700, 320, parent=cards[1])
    # 3: neon type and a neon ring.
    ring = nvp.id("shape_add", kind="ellipse", rect=[880, 300, 220, 220], fill="none", stroke="#46f2ff",
                  stroke_width=6, name="Ring", parent=cards[2])
    nvp.call("layer_set_effect", layer=str(ring), effect="outer_glow", color="#2fd8ff", opacity=0.9, size=18, spread=0.2)
    neon = nvp.id("text_add", text="NEON", x=830, y=370, width=320, align="center", size=64, font=FONT,
                  color="#ffd6f6", letter_spacing=6, name="Neon", parent=cards[2])
    nvp.call("layer_set_effect", layer=str(neon), effect="outer_glow", color="#ff3fd0", opacity=1, size=16, spread=0.25)
    nvp.call("layer_set_effect", layer=str(neon), effect="stroke", color="#ff5fe0", width=2, position=0, opacity=1)
    label(nvp, "Stroke and glow on live text", 830, 700, 320, parent=cards[2])
    # 4: a noise gradient fill cut by a mask, with a live Cutout filter on top of it.
    noise = nvp.id("layer_add_fill", kind="gradient", name="Noise picture", parent=cards[3], shape="noise", seed=12,
                   roughness=0.45, scale=60, stops=["0:#14213d", "0.3:#2a9d8f", "0.55:#e9c46a", "0.8:#f4a261", "1:#e76f51"])
    nvp.call("mask_add", layer=str(noise), mode="hide_all")
    nvp.call("mask_fill_rect", layer=str(noise), rect=[1240, 260, 260, 400], value=255)
    nvp.id("filter_add", filter="cutout", levels=5, edge_simplicity=4, edge_fidelity=2, target=str(noise),
           name="Cutout")
    label(nvp, "Masked live filter", 1210, 700, 320, parent=cards[3])
    return {"star": star, "neon": neon, "cards": cards}


def effects_view(nvp, ids):
    nvp.call("persona_set", persona="Vector")
    nvp.call("tool_set", tool="Move")
    nvp.call("layer_select", layers=[str(ids["star"])])
    nvp.call("view_fit")


def petal(cx, cy, r0, r1, theta, half_width, n=20):
    """A pointed petal from radius r0 to r1 along angle theta, as polygon points."""
    pts = []
    for i in range(n + 1):
        t = i / n
        r = r0 + (r1 - r0) * t
        w = half_width * math.sin(math.pi * t) ** 0.8
        pts.append((r, w))
    side = pts + [(r, -w) for (r, w) in reversed(pts[1:-1])]
    c, s = math.cos(theta), math.sin(theta)
    out = []
    for (r, w) in side:
        out += [cx + r * c - w * s, cy + r * s + w * c]
    return out


def rosette(nvp):
    """An ornament of hundreds of fine curves, made to be zoomed into (1600 x 1000)."""
    W, H = 1600, 1000
    cx, cy = 800, 500
    nvp.call("doc_new", width=W, height=H, background="transparent")
    nvp.id("layer_add_fill", kind="gradient", name="Backdrop", shape="radial", center_x=0.5, center_y=0.5, scale=120,
           stops=["0:#123a4a", "1:#06121a"])
    rings = [
        (90, 330, 16, 0.0, 46, ["0:#ffcf6b", "1:#e0563a"]),
        (70, 250, 16, math.pi / 16, 30, ["0:#ffe9a8", "1:#f08c3a"]),
        (40, 170, 24, 0.0, 14, ["0:#bff7ff", "1:#2fb3c9"]),
        (20, 105, 12, math.pi / 12, 12, ["0:#ffffff", "1:#ffd36b"]),
    ]
    groups = []
    for k, (r0, r1, n, off, hw, stops) in enumerate(rings):
        g = nvp.id("layer_add_group", name=f"Ring {k + 1}")
        groups.append(g)
        for i in range(n):
            th = off + 2 * math.pi * i / n
            p = nvp.id("shape_add", kind="path", points=petal(cx, cy, r0, r1, th, hw), smooth=0.05,
                       fill="#ffcf6b", stroke="#2a1606", stroke_width=0.6, name=f"Petal {k + 1}.{i + 1}", parent=g)
            nvp.call("shape_set_gradient", layer=str(p), kind="radial", stops=stops, x0=cx, y0=cy, radius=r1)
    for r, wdt in [(345, 1.2), (360, 0.4), (372, 0.25), (60, 0.3)]:
        nvp.call("shape_add", kind="ellipse", rect=[cx - r, cy - r, 2 * r, 2 * r], fill="none", stroke="#ffe3a0",
                 stroke_width=wdt, name=f"Hairline {r}")
    dots = nvp.id("layer_add_group", name="Beads")
    for i in range(72):
        th = 2 * math.pi * i / 72
        r = 384
        rr = 3.2 if i % 3 == 0 else 1.6
        nvp.call("shape_add", kind="ellipse", rect=[cx + r * math.cos(th) - rr, cy + r * math.sin(th) - rr, 2 * rr, 2 * rr],
                 fill="#ffd98a", stroke="none", name=f"Bead {i + 1}", parent=dots)
    hub = nvp.id("shape_add", kind="ellipse", rect=[cx - 21, cy - 21, 42, 42], fill="#0b2531", stroke="#ffe3a0",
                 stroke_width=0.5, name="Hub")
    ring_path = nvp.id("shape_add", kind="ellipse", rect=[cx - 15.5, cy - 15.5, 31, 31], fill="none", stroke="#ffe3a000",
                       name="Text path")
    tiny = nvp.id("text_add", text="SHARP AT ANY ZOOM \u00b7 PURE VECTOR \u00b7 ", size=2.6, font=FONT,
                  color="#ffe3a0", name="Micro text")
    nvp.call("text_attach_path", layer=str(tiny), shape=str(ring_path), offset=0, spacing=0.3)
    nvp.id("text_add", text="NVP", x=cx - 30, y=cy - 3.2, width=60, align="center", size=4.5, font=FONT,
           color="#ffffff", name="Centre mark")
    return {"hub": hub, "tiny": tiny, "groups": groups}


def rosette_view(nvp, ids):
    nvp.call("persona_set", persona="Vector")
    nvp.call("tool_set", tool="Hand")
    nvp.call("view_fit")


LOREM = (
    "On the coldest nights the sky above the fjord turns into a slow, silent theatre. Curtains of green "
    "light unfold from the north, ripple, fade and return a minute later in violet and pale blue.\n"
    "The light is made by particles from the sun that meet the thin air a hundred kilometres up. Each "
    "colour belongs to a different gas and a different height: green from oxygen low down, red from "
    "oxygen high above it, blue and purple from nitrogen.\n"
    "Watching is simple. Leave the town lights behind, give your eyes twenty minutes to adapt, and look "
    "north. A steady tripod and a wide lens help, but the best pictures are often the ones you only "
    "remember: the hush, the cold, the sky moving like water.\n"
    "Forecasts measure activity on a scale from zero to nine. Even a modest three can fill the sky when "
    "the clouds stay away, and the quiet hours after midnight are usually the best."
)


def spread(nvp, picture_path):
    """A two-column magazine page: picture frame, linked frames, wrap, table, text on a path."""
    W, H = 1600, 1000
    nvp.call("doc_new", width=W, height=H)
    frame = nvp.id("frame_add", rect=[60, 60, 700, 600])
    nvp.call("frame_set_picture", layer=str(frame), path=str(picture_path))
    nvp.call("frame_set", layer=str(frame), fit="fill", shape="rounded", radius=18)
    nvp.call("layer_rename", layer=str(frame), name="Picture frame")
    head = nvp.id("text_add", text="Under the northern sky", x=820, y=56, size=60, font=FONT, color="#14213d",
                  width=720, name="Headline")
    nvp.id("text_add", text="FIELD NOTES  \u00b7  WINTER", x=822, y=150, size=18, font=FONT, color="#e76f51",
           letter_spacing=4, name="Kicker")
    body = nvp.id("text_add", text=LOREM, x=820, y=200, size=19, font=FONT, color="#2b2d42", width=720,
                  line_spacing=1.35, name="Story")
    nvp.call("text_frame_set", layer=str(body), auto_size=False, width=720, height=380, columns=2, gutter=36)
    nvp.call("text_set_paragraph", layer=str(body), align="justify", hyphenate=True, lang="en-us")
    nvp.call("text_link_new", **{"from": str(body)}, rect=[60, 700, 700, 250])
    badge = nvp.id("shape_add", kind="ellipse", rect=[1110, 330, 140, 140], fill="#e76f51", stroke="none", name="Badge")
    path = nvp.id("shape_add", kind="ellipse", rect=[1128, 348, 104, 104], fill="none", stroke="#ffffff00", name="Badge path")
    ring = nvp.id("text_add", text="ISSUE 07 \u00b7 WINTER \u00b7 ISSUE 07 \u00b7 WINTER \u00b7 ", size=12, font=FONT,
                  color="#ffffff", name="Badge text")
    nvp.call("text_attach_path", layer=str(ring), shape=str(path), offset=0, spacing=1.2)
    num = nvp.id("text_add", text="07", x=1110, y=372, width=140, align="center", size=40, font=FONT, color="#ffffff",
                 name="Badge number")
    # The story wraps around the badge; the badge's own words are outlines so they do not.
    nvp.call("layer_text_to_shape", layer=str(ring))
    nvp.call("layer_text_to_shape", layer=str(num))
    nvp.call("layer_text_wrap", layer=str(badge), margin=14)
    table = nvp.id("table_add", rect=[820, 690, 720, 250],
                   text="Night;Clear sky;Activity (Kp);Best hour\nFriday;Mostly;4;23:30\nSaturday;Partly;5;00:15\n"
                        "Sunday;Clear;3;22:45\nMonday;Overcast;2;-")
    nvp.call("table_set", layer=str(table), border_width=1, border_color="#c9ced8", padding=10, header_rows=1,
             header_fill="#14213d", band_fill="#f1f3f7")
    for c in range(4):
        nvp.call("table_set_cell", layer=str(table), row=0, column=c, color="#ffffff", size=17)
        for r in range(1, 5):
            nvp.call("table_set_cell", layer=str(table), row=r, column=c, size=17, color="#2b2d42")
    return {"frame": frame, "body": body, "badge": badge, "table": table, "head": head}


def spread_view(nvp, ids):
    nvp.call("persona_set", persona="Layout")
    nvp.call("tool_set", tool="Move")
    nvp.call("layer_select", layers=[str(ids["body"])])
    nvp.call("view_fit")


def dandelion(nvp):
    """A seed head with hundreds of fine strands on a soft gradient, flattened into a 'photo'."""
    W, H = 1600, 1000
    cx, cy = 800, 430
    rnd = random.Random(5)
    nvp.call("doc_new", width=W, height=H, background="transparent")
    nvp.id("layer_add_fill", kind="gradient", name="Meadow", shape="linear", angle=90,
           stops=["0:#16302f", "0.6:#2c4a2a", "1:#4a5e22"])
    bokeh = nvp.id("layer_add_group", name="Bokeh")
    for i in range(26):
        r = rnd.uniform(25, 90)
        x, y = rnd.uniform(0, W), rnd.uniform(0, H)
        while math.hypot(x - cx, y - cy) < 380 or abs(x - cx - 40) < 160:
            x, y = rnd.uniform(0, W), rnd.uniform(0, H)
        col = rnd.choice(["#d8f0a0", "#9fd6c8", "#f2d28a"])
        nvp.call("shape_add", kind="ellipse", rect=[x - r, y - r, 2 * r, 2 * r], fill=col + f"{rnd.randint(30, 80):02x}",
                 stroke="none", name=f"Light {i + 1}", parent=bokeh)
    nvp.id("filter_add", filter="gaussian_blur", radius=14, target=str(bokeh), name="Out of focus")
    nvp.call("shape_add", kind="path", points=[cx - 4, cy + 40, cx + 30, cy + 300, cx + 60, H + 10, cx + 74, H + 10,
                                               cx + 44, cy + 300, cx + 6, cy + 40],
             smooth=3, fill="#4f7a34", stroke="none", name="Stem")
    for i in range(700):
        th = rnd.uniform(0, 2 * math.pi)
        r = rnd.uniform(150, 235)
        bend = rnd.uniform(-0.15, 0.15)
        pts = []
        for k in range(7):
            t = k / 6
            a = th + bend * t * t
            pts += [cx + 22 * math.cos(th) + (r * t) * math.cos(a), cy + 22 * math.sin(th) + (r * t) * math.sin(a)]
        nvp.call("shape_add", kind="path", points=pts, closed=False, smooth=0.3, fill="none",
                 stroke=f"#fffaf0{rnd.randint(150, 240):02x}", stroke_width=rnd.uniform(0.6, 1.4), cap="round",
                 name=f"Strand {i + 1}")
    nvp.call("shape_add", kind="ellipse", rect=[cx - 30, cy - 30, 60, 60], fill="#8a6b3a", stroke="none", name="Core")
    photo = nvp.id("layer_merge", how="visible")
    nvp.call("layer_rename", layer=str(photo), name="Photo")
    nvp.call("selection_ellipse", rect=[cx - 150, cy - 150, 300, 300])
    nvp.call("selection_lasso", mode="add", points=[cx - 14, cy + 30, cx + 16, cy + 30, cx + 50, cy + 300, cx + 80, H,
                                                    cx + 55, H, cx + 22, cy + 300])
    cut = nvp.id("selection_select_and_mask", radius=110, quality="high", output="new_layer_with_mask",
                 decontaminate=True, layer=str(photo))
    nvp.call("selection_none")
    nvp.call("layer_set_visible", layer=str(photo), visible=False)
    bg = nvp.id("layer_add_fill", kind="gradient", name="New backdrop", shape="radial", center_x=0.5, center_y=0.45,
                scale=110, stops=["0:#3b1f4f", "1:#120a1c"])
    nvp.call("layer_move", layer=str(bg), parent="root", index=0)
    nvp.call("layer_rename", layer=str(cut), name="Seed head (cut out)")
    return {"photo": photo, "cut": cut}


def dandelion_view(nvp, ids):
    nvp.call("persona_set", persona="Pixel")
    nvp.call("tool_set", tool="QuickSelect")
    nvp.call("layer_select", layers=[str(ids["cut"])])
    nvp.call("view_fit")


def badge_warp(nvp):
    """A ribbon badge bent with a warp preset; the Free Transform grid is left on screen."""
    W, H = 1600, 1000
    nvp.call("doc_new", width=W, height=H, background="transparent")
    nvp.id("layer_add_fill", kind="gradient", name="Backdrop", shape="linear", angle=90,
           stops=["0:#fbe9d0", "1:#f2c49b"])
    dots = nvp.id("layer_add_fill", kind="pattern", name="Dots", pattern="dots", scale=28,
                  color_a="#e9b88a", color_b="#f6d9b8")
    nvp.call("layer_set_opacity", layer=str(dots), opacity=0.5)
    g = nvp.id("layer_add_group", name="Ribbon")
    nvp.call("shape_add", kind="path", points=[300, 420, 380, 420, 380, 620, 300, 620, 340, 520], fill="#8f2d1f",
             stroke="none", name="Left tail", parent=g)
    nvp.call("shape_add", kind="path", points=[1300, 420, 1220, 420, 1220, 620, 1300, 620, 1260, 520], fill="#8f2d1f",
             stroke="none", name="Right tail", parent=g)
    band = nvp.id("shape_add", kind="rectangle", rect=[360, 380, 880, 200], fill="#d8452f", stroke="#ffe7c2",
                  stroke_width=4, stroke_align="inside", name="Band", parent=g)
    nvp.call("shape_set_gradient", layer=str(band), kind="linear", stops=["0:#ef6a45", "1:#c23422"],
             x0=800, y0=380, x1=800, y1=580)
    t = nvp.id("text_add", text="FRESH FROM THE OVEN", x=360, y=440, width=880, align="center", size=64, font=FONT,
               color="#fff3dd", letter_spacing=6, name="Words", parent=g)
    nvp.call("layer_text_to_shape", layer=str(t))
    nvp.call("layer_transform", layer=str(g), scale_x=1.3, pivot_x=800, pivot_y=500)
    return {"group": g}


def badge_view(nvp, ids):
    nvp.call("persona_set", persona="Vector")
    nvp.call("view_fit")
    nvp.call("transform_free", layers=[str(ids["group"])], mode="warp", preset="flag", bend=45, open=True)
    time.sleep(1.0)


def sunset(nvp):
    """A 32-bit floating point sunset with a live lens flare, a curves layer and a vignette."""
    W, H = 1600, 1000
    sx, sy = 1080, 520
    rnd = random.Random(9)
    nvp.call("doc_new", width=W, height=H, background="transparent")
    nvp.call("doc_set_depth", bits=32)
    nvp.id("layer_add_fill", kind="gradient", name="Sky", shape="linear", angle=90,
           stops=["0:#1a1446", "0.35:#5b2a6e", "0.6:#e0604a", "0.72:#ffb35c", "0.73:#3b2a4a", "1:#120c22"])
    sun = nvp.id("shape_add", kind="ellipse", rect=[sx - 60, sy - 60, 120, 120], fill="#fff1c9", stroke="none", name="Sun")
    nvp.call("layer_set_effect", layer=str(sun), effect="outer_glow", color="#ffb347", opacity=0.9, size=80, spread=0.1)
    sea = nvp.id("layer_add_group", name="Sea")
    for i in range(40):
        y = 735 + i * 6.5 + i * i * 0.12
        w = rnd.uniform(40, 220) * (1 - i / 60)
        x = sx + rnd.uniform(-1, 1) * (30 + i * 5)
        nvp.call("shape_add", kind="rounded_rectangle", rect=[x - w / 2, y, w, 2.2 + i * 0.08], corner_radius=1.5,
                 fill=f"#ffd08a{max(40, 230 - i * 5):02x}", stroke="none", name=f"Glint {i + 1}", parent=sea)
    nvp.call("shape_add", kind="path", points=ridge(-20, W + 20, 735, [(0.1, 120, 0.2), (0.35, 70, 0.2), (0.88, 140, 0.2)], 4,
                                                    rough=5, depth=2),
             fill="#2a1838", stroke="none", name="Headland")
    nvp.call("shape_add", kind="path", points=[-20, 1010, -20, 640, 120, 600, 260, 650, 380, 720, 520, 860, 640, 1010],
             smooth=4, fill="#0c0714", stroke="none", name="Cliff")
    flare = nvp.id("filter_add", filter="lens_flare", style=0, center_x=sx / W, center_y=sy / H, intensity=1.3, size=1.2,
                   ghosts=7, name="Lens flare")
    curves = nvp.id("adjustment_add", kind="curves", name="Curves",
                    curve_master=["0,0", "0.25,0.2", "0.6,0.66", "1,1"])
    nvp.id("filter_add", filter="vignette", radius=0.9, amount=-0.35, softness=0.8, name="Vignette")
    return {"curves": curves, "sun": sun, "flare": flare}


def sunset_view(nvp, ids):
    nvp.call("persona_set", persona="Pixel")
    nvp.call("tool_set", tool="Move")
    nvp.call("layer_select", layers=[str(ids["curves"])])
    nvp.call("view_fit")
    # The Histogram panel is closed by default and has no agent command: Palette is closed
    # (so the strip has room for a third title), the Color tab clicked (so its group takes
    # the new panel), then Window > Histogram.
    # Window pixels of the 2400 x 1500 shot of the floating layout at interface scale 1.5.
    nvp.click(793, 28)  # Window
    nvp.click(800, 290)  # Palette (closes it)
    nvp.click(1955, 105)  # Colour tab
    nvp.click(793, 28)  # Window
    nvp.click(818, 443, settle=1.5)  # Histogram


def export_window(nvp):
    """File > Export over the saved poster, with JPEG chosen: presets, size, quality and the
    estimated file size. The window has no agent command, so it is opened with the pointer
    (window pixels of the 2400 x 1500 shot of the floating layout at interface scale 1.5;
    see Session.click)."""
    nvp.click(234, 28)  # File
    nvp.click(270, 497)  # Export...
    nvp.click(1804, 1080, settle=1.2)  # Save in the file dialog (name and folder as given)
    nvp.click(964, 572, settle=2.5)  # JPEG; the estimate is worked out in the background


def constellation(nvp):
    """A star path and forty small shapes waiting to be arranged along it or inside it."""
    W, H = 1600, 1000
    rnd = random.Random(21)
    nvp.call("doc_new", width=W, height=H, background="transparent")
    nvp.id("layer_add_fill", kind="gradient", name="Backdrop", shape="radial", center_x=0.5, center_y=0.5, scale=130,
           stops=["0:#1d2246", "1:#0a0b1a"])
    path = nvp.id("shape_add", kind="star", rect=[460, 160, 680, 680], star_points=5, inner_ratio=0.5,
                  fill="#ffffff08", stroke="#ffffff40", stroke_width=2, name="Star path")
    objects = []
    g = nvp.id("layer_add_group", name="Objects")
    for i in range(40):
        hue = i / 40
        r, gg, bb = [int(255 * v) for v in __import__("colorsys").hsv_to_rgb(hue, 0.65, 1.0)]
        col = f"#{r:02x}{gg:02x}{bb:02x}"
        size = rnd.uniform(26, 44)
        x = 60 + (i % 4) * 60
        y = 120 + (i // 4) * 78
        kind = ["ellipse", "star", "polygon", "rounded_rectangle"][i % 4]
        args = dict(kind=kind, rect=[x, y, size, size], fill=col, stroke="none", name=f"Object {i + 1}", parent=g)
        if kind == "star":
            args["star_points"] = 5
        if kind == "polygon":
            args["sides"] = 6
        o = nvp.id("shape_add", **args)
        nvp.call("layer_set_effect", layer=str(o), effect="outer_glow", color=col, opacity=0.6, size=10, spread=0.1)
        objects.append(o)
    rnd.shuffle(objects)
    return {"path": path, "objects": objects, "group": g}


def constellation_view(nvp, ids):
    nvp.call("persona_set", persona="Vector")
    nvp.call("tool_set", tool="Move")
    nvp.call("layer_select", layers=[str(ids["path"])])
    nvp.call("view_fit")


def motion_title(nvp):
    """A short motion graphics piece (1920 x 1080, 24 fps, 3 seconds): a title that springs in,
    a ring that grows and three dots that pop in one after the other."""
    W, H = 1920, 1080
    nvp.call("doc_new", width=W, height=H, background="transparent")
    nvp.call("anim_setup_set", fps=24, duration=3.0, work_start=0, work_end=71, loop=True)
    nvp.id("layer_add_fill", kind="gradient", name="Backdrop", shape="linear", angle=90,
           stops=["0:#101a3a", "1:#2a1750"])
    ring = nvp.id("shape_add", kind="ellipse", rect=[W / 2 - 260, H / 2 - 260, 520, 520], fill="#00000000",
                  stroke="#59ffd2", stroke_width=10, name="Ring")
    nvp.call("layer_set_effect", layer=str(ring), effect="outer_glow", color="#59ffd2", opacity=0.6, size=22, spread=0.1)
    title = text_centre(nvp, "MOTION", H / 2 - 110, 200, W, spacing=24, name="Title")
    nvp.call("layer_set_effect", layer=str(title), effect="gradient_overlay", **{"from": "#b9fff0", "to": "#c9a8ff"},
             opacity=1, angle=0)
    sub = text_centre(nvp, "KEYS, EASES AND A TIMELINE", H / 2 + 120, 44, W, color="#dfe4ff", spacing=10, name="Subtitle")
    dots = []
    for i, c in enumerate(["#ff8fb3", "#ffd36b", "#7be0ff"]):
        d = nvp.id("shape_add", kind="ellipse", rect=[W / 2 - 80 + i * 80 - 18, H / 2 + 230, 36, 36], fill=c,
                   stroke="none", name=f"Dot {i + 1}")
        dots.append(d)
    # The ring grows and fades in.
    nvp.call("anim_set", layer=str(ring), prop="scale", keys=[0, 0.2, 0.2, 24, 1, 1], ease="easy_ease")
    nvp.call("anim_set", layer=str(ring), prop="opacity", keys=[0, 0, 12, 1], ease="easy_ease")
    nvp.call("anim_apply", preset="spring_pop", layers=[str(title)], seconds=1.2)
    nvp.call("anim_apply", preset="glide_in", layers=[str(sub)], seconds=1.0)
    for i, d in enumerate(dots):
        start = 30 + i * 6
        nvp.call("anim_set", layer=str(d), prop="opacity", keys=[0, 0, start, 0, start + 8, 1], ease="easy_ease")
    return {"title": title, "ring": ring, "sub": sub, "dots": dots}


def motion_view(nvp, ids, frame=40):
    nvp.call("persona_set", persona="Effects")
    nvp.call("layer_select", layers=[str(ids["title"])])
    nvp.call("view_fit")
    nvp.call("anim_time_set", frame=frame)
    time.sleep(1.0)


def meme_sample(nvp, template="top-bottom", captions=("WHEN THE LAYOUT FITS", "ON THE FIRST TRY"), style="classic",
                close_window=True):
    """A meme from a built-in template (placeholder art, captions that shrink to fit)."""
    nvp.call("meme_make", template=template, captions=list(captions), style=style)
    nvp.call("persona_set", persona="Layout")
    nvp.call("layer_deselect")
    nvp.call("view_fit")
    # The Meme window opens by itself; its close cross (window pixels of the 2400 x 1500
    # shot at interface scale 1.5).
    if close_window:
        nvp.click(1412, 231, settle=1.0)
    else:
        time.sleep(1.0)


def empty_workspace(nvp):
    """Leaves the start dialog and closes every document so the start screen with its
    quick-start tiles shows (Cancel of the New Document dialog, window pixels of the
    2400 x 1500 shot at interface scale 1.5)."""
    time.sleep(1.0)
    nvp.click(1722, 1275, settle=1.0)
    for _ in range(4):
        try:
            nvp.call("file_close", discard=True)
        except Exception:
            break
    time.sleep(1.0)


def cards_3d(nvp):
    """Five cards turned in 3D space and an orbiting camera (Effects persona)."""
    W, H = 1920, 1080
    nvp.call("doc_new", width=W, height=H, background="transparent")
    nvp.call("anim_setup_set", fps=24, duration=3.0, work_start=0, work_end=71, loop=True)
    nvp.id("layer_add_fill", kind="gradient", name="Backdrop", shape="linear", angle=90,
           stops=["0:#0d1b3d", "1:#3a1c5a"])
    cols = ["#59ffd2", "#7be0ff", "#c9a8ff", "#ff8fb3", "#ffd36b"]
    cards = []
    for i, c in enumerate(cols):
        x = 180 + i * 330
        card = nvp.id("shape_add", kind="rounded_rectangle", rect=[x, 330, 300, 420], corner_radius=30,
                      fill=c, stroke="none", name=f"Card {i + 1}")
        nvp.call("layer_3d", layer=str(card), enabled=True, z=(i - 2) * 160, y_rotation=-28 + i * 14)
        cards.append(card)
    title = text_centre(nvp, "3D LAYERS", 120, 110, W, spacing=16, name="Title")
    cam = nvp.call("camera_add", x=W / 2, y=H / 2, z=-1500)["camera"]["layer"]
    nvp.call("anim_set", layer=str(cam), prop="position", keys=[0, 560, 540, 36, 1360, 540, 71, 560, 540],
             ease="easy_ease")
    return {"cards": cards, "cam": cam, "title": title}


def cards_view(nvp, ids, frame=20):
    nvp.call("persona_set", persona="Effects")
    nvp.call("layer_select", layers=[str(ids["cards"][2])])
    nvp.call("view_fit")
    nvp.call("anim_time_set", frame=frame)
    time.sleep(1.0)


def library_scene(nvp):
    """Library effects on one piece: clouds, wave warp, particles and scan lines."""
    W, H = 1920, 1080
    nvp.call("doc_new", width=W, height=H, background="transparent")
    nvp.call("anim_setup_set", fps=24, duration=3.0, work_start=0, work_end=71, loop=True)
    base = nvp.id("layer_add_fill", kind="gradient", name="Backdrop", shape="linear", angle=90,
                  stops=["0:#06122b", "1:#2b1250"])
    nvp.id("effect_add", effect="fractal_noise", name="Clouds", settings=["opacity=0.35"])
    title = text_centre(nvp, "EFFECTS LIBRARY", H / 2 - 90, 150, W, spacing=14, name="Title")
    nvp.id("effect_add", effect="wave_warp", target=str(title), name="Wave")
    nvp.id("effect_add", effect="particles", name="Sparks")
    nvp.id("effect_add", effect="scanlines", name="Old screen")
    return {"title": title, "base": base}


def library_view(nvp, ids, frame=30):
    nvp.call("persona_set", persona="Effects")
    nvp.call("layer_select", layers=[str(ids["title"])])
    nvp.call("view_fit")
    nvp.call("anim_time_set", frame=frame)
    time.sleep(1.0)


def template_scene(nvp):
    """A document made from a built-in animation template; the Library shows the gallery."""
    nvp.call("template_apply", template="clean-title", values=["title=Norse Vecpixel"])
    nvp.call("persona_set", persona="Effects")
    nvp.call("view_fit")
    nvp.call("anim_time_set", frame=36)
    time.sleep(1.2)
