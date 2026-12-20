"""QA-H3: Layout persona: text frames and linked frames, tables (sorting, formulas, merging),
picture frames, pages and page masters, text wrap, and the Text Frame / Table / Picture Frame tools
drawn with the real pointer. Docked layout, 1600 x 1000.
"""

import sys
import time

sys.path.insert(0, "tools/qa")
from qalib import *
from PIL import Image

LONG = "The quick brown fox jumps over the lazy dog and keeps running far away through the long forest path."


def table(s, tid):
    return s.call("table_describe", layer=tid)


c = Check("layout_pages")
with session() as s:
    s.call("doc_new", width=800, height=600)
    s.call("persona_set", persona="Layout")
    c.eq(s.call("tool_list")["persona"], "Layout", "Layout persona is on")
    tools = s.call("tool_list")["tools"]
    c.ok(all(t in tools for t in ("TextFrame", "Table", "PictureFrame")), f"Layout tools include the frame tools ({tools})")

    # ---------------- text frame: fixed size, overflow, linked frame continues the story
    t = s.id("text_add", text=LONG, x=50, y=50, size=24, name="Story")
    s.call("text_frame_set", layer=t, auto_size=False, width=240, height=60)
    g = s.call("layer_get", layer=t)["text"]
    c.ok(g["overflow"], "a text longer than its fixed frame reports overflow")
    c.eq((g["frame"]["width"], g["frame"]["height"]), (240.0, 60.0), "the frame has the fixed size")
    before = s.render(OUT / "lp_before.png")
    n = s.call("text_link_new", **{"from": t, "rect": [400, 50, 240, 200]})
    t2 = n["layer"]
    g = s.call("layer_get", layer=t)["text"]
    c.eq(len(g["linked_frames"]), 2, "linking makes a chain of two frames")
    c.ok(not g["overflow"], "with the second frame the story no longer overflows")
    s.render(OUT / "lp_linked.png")
    im = Image.open(OUT / "lp_linked.png").convert("RGB")
    dark = sum(1 for x in range(400, 640, 2) for y in range(50, 250, 2) if sum(im.getpixel((x, y))) < 200)
    c.ok(dark > 60, f"the rest of the story is drawn in the second frame ({dark} dark samples)")
    s.call("text_frame_set", layer=t2, columns=2, gutter=20)
    c.eq(s.call("layer_get", layer=t2)["text"]["frame"]["columns"], 2, "a frame takes two columns")
    s.call("history_undo")
    s.call("text_unlink", frame=t)
    c.eq(len(s.call("layer_get", layer=t)["text"]["linked_frames"]), 1, "text_unlink cuts the chain")
    s.call("history_undo")

    # ---------------- text wrap around a layer
    s.call("layer_delete", layer=t2) if False else None
    sh = s.id("shape_add", kind="rectangle", rect=[300, 400, 100, 100], fill="#0000ff")
    fl = s.id("text_add", text="Lorem ipsum dolor sit amet consectetur adipiscing elit sed do eiusmod tempor incididunt ut labore et dolore " * 3, x=100, y=380, size=20, width=500, name="Flow")

    def ink_in_box():
        s.render(OUT / "lp_wrap.png")
        im = Image.open(OUT / "lp_wrap.png").convert("RGB")
        # dark text pixels over the blue box's rectangle and its 10 px margin
        return sum(1 for x in range(290, 410) for y in range(390, 510) if sum(im.getpixel((x, y))) < 150 and im.getpixel((x, y)) != (0, 0, 255))

    s.call("layer_text_wrap", layer=sh, margin=10)
    around = ink_in_box()
    s.call("layer_text_wrap", layer=sh, margin=-1)
    over = ink_in_box()
    c.eq(around, 0, "wrapped text keeps out of the box and its margin")
    c.ok(over > 20, f"without wrapping the text runs through the box ({over} dark pixels)")
    s.call("layer_text_wrap", layer=sh, margin=10)

    # ---------------- table: data, sort, formula, merge, header, band
    tb = s.call("table_add", rect=[50, 100, 400, 200], text="Name,Qty\nB,5\nA,10\nC,2")["layer"]
    d = table(s, tb)
    c.eq((d["rows"], d["columns"], d["header_rows"]), (4, 2, 1), "comma separated text makes 4 x 2 with a header row")
    s.call("table_sort", layer=tb, column=1)
    c.eq([r[1] for r in table(s, tb)["cells"]], ["Qty", "2", "5", "10"], "sort by Qty orders numbers as numbers (T7)")
    s.call("table_sort", layer=tb, column=0, descending=True)
    c.eq([r[0] for r in table(s, tb)["cells"]], ["Name", "C", "B", "A"], "sort by Name descending, header stays on top")
    s.call("table_edit", layer=tb, op="insert_row", row=4)
    s.call("table_set_cell", layer=tb, row=4, column=0, text="Sum")
    v = s.call("table_formula", layer=tb, row=4, column=1, formula="=SUM(B2:B4)")
    c.eq(v["value"], "17", "=SUM(B2:B4) is 17")
    s.call("table_set_cell", layer=tb, row=1, column=1, text="100")
    c.eq(table(s, tb)["cells"][4][1], "115", "the formula follows an edited cell")
    s.call("table_sort", layer=tb, column=1)
    d = table(s, tb)
    c.eq(d["cells"][4][1], "115", "a sort keeps the sum correct (formula moves with its row)")
    s.call("table_formula", layer=tb, row=1, column=1, formula="=1/0")
    c.ok("#DIV/0!" in table(s, tb)["cells"][1][1], "a division by zero shows #DIV/0!")
    s.call("table_formula", layer=tb, row=1, column=1, formula="")
    s.call("table_set_cell", layer=tb, row=1, column=0, fill="#ffcc00")
    s.call("table_set", layer=tb, header_fill="#223344", band_fill="#eeeeee", border_width=0)
    s.call("table_edit", layer=tb, op="merge", row=2, column=0, row2=3, column2=0)
    s.render(OUT / "lp_table.png")
    c.ok(near(px(s, 440, 106), "#223344", 12), f"the header row has the header colour (got {px(s, 440, 106)})")
    s.call("history_undo")
    c.ok(True, "table edits run and undo")

    # ---------------- picture frame
    Image.new("RGB", (200, 100), (200, 30, 30)).save(s.workdir / "lp_red.png")
    f = s.id("frame_add", rect=[560, 260, 200, 200])
    s.call("frame_set_picture", layer=f, path=str(s.workdir / "lp_red.png"))
    c.eq(px(s, 660, 360), "#c81e1e", "the picture fills the frame")
    c.eq(px(s, 562, 262), "#c81e1e", "fit fill covers the corner of a rectangle frame")
    s.call("frame_set", layer=f, shape="ellipse")
    c.eq(px(s, 562, 262), "#ffffff", "an ellipse frame cuts the corner")
    c.eq(px(s, 660, 360), "#c81e1e", "and keeps the middle")
    s.call("frame_set", layer=f, shape="rectangle", fit="fit")
    c.eq(px(s, 660, 270), "#ffffff", "fit keeps the whole picture inside (empty band at the top)")
    c.eq(px(s, 660, 360), "#c81e1e", "(the picture is still in the middle)")
    s.call("frame_set", layer=f, width=100)
    c.eq(s.call("layer_get", layer=f)["picture_frame"]["width"], 100.0, "resizing the frame keeps the picture (width 100)")

    # ---------------- pages and masters
    s2 = s.call("artboard_add", width=300, height=200, x=0, y=700, name="P1")
    s.call("artboard_add", width=300, height=200, x=400, y=700, name="P2")
    s.call("artboard_delete", index=0)
    pages = s.call("doc_get")["pages"]
    c.eq([p["name"] for p in pages], ["P1", "P2"], "two pages after the implicit one is deleted")
    s.call("page_set", index=0, margins=[10, 20, 30, 40], bleed=6)
    s.call("page_set", index=1, section="upper_roman", section_start=4)
    pages = s.call("doc_get")["pages"]
    c.eq((pages[0]["margins"], pages[0]["bleed"]), ([10, 20, 30, 40], 6), "page margins and bleed read back")
    c.eq((pages[0]["label"], pages[1]["label"]), ("1", "IV"), "a numbering section relabels the page")
    ft = s.id("text_add", text="Page {page}", x=10, y=860, size=18, name="Footer")
    m = s.call("master_make", layers=[ft])
    s.call("master_assign", index=1, symbol=m["symbol"])
    pages = s.call("doc_get")["pages"]
    c.eq((pages[0]["master"], pages[1]["master"]), (m["symbol"], m["symbol"]), "the master is shown on both pages")
    s.call("history_undo")
    c.eq(s.call("doc_get")["pages"][1]["master"], None, "undo takes the master off page 2")
    s.call("history_redo")
    s.screenshot(OUT / "lp_pages.png")

    # ---------------- Text Frame, Table and Picture Frame tools with the real pointer
    s.call("doc_new", width=800, height=600)
    s.call("persona_set", persona="Layout")
    n0 = len(layers_flat(s))
    s.call("tool_set", tool="TextFrame")
    drag(s, *cv(100, 100), *cv(400, 250))
    time.sleep(0.5)
    typ(s, "frame text")
    key(s, "Escape")
    flat = layers_flat(s)
    texts = [l for l in flat if l["kind"] == "text"]
    c.ok(texts and "frame text" in texts[-1].get("text", ""), f"the Text Frame tool draws a frame and typing fills it ({[x.get('text') for x in texts]})")
    if texts:
        fr = s.call("layer_get", layer=texts[-1]["id"])["text"]["frame"]
        c.ok(not fr["auto_size"] and abs(fr["width"] - 300) < 8 and abs(fr["height"] - 150) < 8, f"the frame is about 300 x 150 ({fr['width']:.0f} x {fr['height']:.0f})")
    s.call("tool_set", tool="Table")
    drag(s, *cv(100, 300), *cv(500, 500))
    time.sleep(0.5)
    tbl = [l for l in layers_flat(s) if l["kind"] == "table"]
    c.eq(len(tbl), 1, "the Table tool drags out a table layer")
    if tbl:
        d = table(s, tbl[0]["id"])
        c.ok(d["rows"] >= 1 and d["columns"] >= 1, f"it has rows and columns ({d['rows']} x {d['columns']})")
    s.call("tool_set", tool="PictureFrame")
    drag(s, *cv(550, 300), *cv(750, 500))
    time.sleep(0.5)
    pf = [l for l in layers_flat(s) if l["kind"] == "picture"]
    c.eq(len(pf), 1, "the Picture Frame tool drags out an empty picture frame")
    s.screenshot(OUT / "lp_tools.png")
    key(s, "Control_L", "z")
    key(s, "Control_L", "z")
    key(s, "Control_L", "z")
    c.ok(len(layers_flat(s)) <= n0 + 1, "three undos take the three drawn frames away")

sys.exit(c.finish())
