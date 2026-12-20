"""QA-H: documents by hand: Save As dialog, Ctrl+S, Export dialog to PNG, the "+" tab and the New
Document dialog, tab switching, Open dialog, undo history survives a tab switch.

Docked layout, 1600 x 1000, private HOME (the built-in file dialog starts there).
"""

import sys
import time

sys.path.insert(0, "tools/qa")
from qalib import *
from PIL import Image


def docs(s):
    v = s.call("doc_list")
    return v["documents"] if isinstance(v, dict) and "documents" in v else v


c = Check("docs_files")
with session() as s:
    s.call("doc_new", width=800, height=600)
    a = s.id("layer_add_pixel", name="A")
    s.call("paint_fill_rect", layer=a, rect=[100, 100, 300, 300], color="#ff8000")

    # --- Save As through Ctrl+S: type a name in the built-in dialog
    key(s, "Control_L", "s")
    time.sleep(0.6)
    s.click(680, 733)
    key(s, "Control_L", "a")
    typ(s, "qa_one.nvp")
    s.click(1112, 733)
    time.sleep(1.0)
    f = s.home / "qa_one.nvp"
    c.ok(f.exists() and f.stat().st_size > 100, f"Ctrl+S, name, Save writes {f.name} ({f.stat().st_size if f.exists() else 0} bytes)")
    d0 = docs(s)
    c.ok("qa_one" in str(d0), f"the tab is named after the file ({d0})")
    s.screenshot(OUT / "df_saved.png")

    # --- change + Ctrl+S saves again without a dialog
    m0 = f.stat().st_mtime_ns
    s.call("paint_fill_rect", layer=a, rect=[400, 100, 50, 50], color="#00aa00")
    time.sleep(1.1)
    key(s, "Control_L", "s")
    time.sleep(0.8)
    c.ok(f.stat().st_mtime_ns > m0, "Ctrl+S on a saved document rewrites the file silently")

    # --- export a PNG through File > Export
    s.click(155, 15)
    s.click(180, 326)
    time.sleep(0.8)
    s.click(680, 733)
    key(s, "Control_L", "a")
    typ(s, "qa_export.png")
    key(s, "Return")
    time.sleep(0.8)
    s.click(1087, 743)
    time.sleep(1.5)
    d_after = docs(s)
    print("NOTE after export:", d_after, s.call("history_list"))
    e = s.home / "qa_export.png"
    ok = e.exists()
    c.ok(ok, "File > Export wrote qa_export.png")
    if ok:
        im = Image.open(e).convert("RGB")
        c.eq(im.size, (800, 600), "exported PNG size")
        c.eq(im.getpixel((200, 200)), (255, 128, 0), "exported pixel inside the square is orange")
        c.eq(im.getpixel((420, 120)), (0, 170, 0), "the later green patch is in the export")
        c.eq(im.getpixel((20, 20)), (255, 255, 255), "background white")

    # --- "+" opens the New Document dialog; Create Document makes tab 2
    s.click(230, 123)
    time.sleep(0.8)
    s.click(1264, 850)
    time.sleep(1.0)
    d1 = docs(s)
    c.eq(len(d1), 2, "plus tab + Create Document gives two documents")
    s.screenshot(OUT / "df_two_tabs.png")
    active = lambda: next(d["index"] for d in docs(s) if d["active"])
    c.eq(active(), 1, "the new document is the active tab")

    # --- a real brush stroke in tab 2 (black on white), switch tabs, undo still there
    s.call("brush_set", size=40, hardness=1.0)
    drag(s, 500, 500, 800, 500)
    c.ok(px(s, 500, 463) == "#000000", f"brush stroke painted in tab 2 (got {px(s, 500, 463)})")
    painted = px(s, 500, 463)
    s.click(95, 123)
    c.eq(active(), 0, "click on tab 1 switches to it")
    c.eq(s.call("doc_describe")["document"]["name"], "qa_one.nvp", "doc_describe follows the tab")
    s.click(300, 123)
    c.eq(active(), 1, "click on tab 2 switches back")
    c.eq(px(s, 500, 463), painted, "the stroke is still there after switching tabs")
    key(s, "Control_L", "z")
    c.eq(px(s, 500, 463), "#ffffff", "Ctrl+Z in tab 2 undoes the stroke (history kept per tab)")
    key(s, "Control_L", "Shift_L", "z")
    c.eq(px(s, 500, 463), painted, "redo brings it back")
    s.click(339, 123)  # close tab 2 (dirty)
    time.sleep(0.6)
    s.screenshot(OUT / "df_close_dirty.png")
    s.click(802, 542)  # Discard changes
    time.sleep(0.6)
    c.eq(len(docs(s)), 1, "closing the dirty tab and choosing Discard leaves one document")
    c.eq(s.call("doc_describe")["document"]["name"], "qa_one.nvp", "the first document is the active one again")

    # --- File > Open through the built-in dialog: pick the saved file by its tile
    key(s, "Control_L", "o")
    time.sleep(0.8)
    s.screenshot(OUT / "df_open.png")
    double_click(s, 1003, 390, settle=1.5)
    c.eq(len(docs(s)), 2, "double-click on the file tile in Open opens it in a new tab")
    s.screenshot(OUT / "df_reopened.png")
    names = [l["name"] for l in layers_flat(s)]
    c.eq(names, ["Background", "A"], "the reopened document has its layers")
    c.eq(px(s, 200, 200), "#ff8000", "and its pixels (square is orange)")
    c.eq(px(s, 420, 120), "#00aa00", "(the green patch saved by Ctrl+S is there)")
    sys.exit(c.finish())
