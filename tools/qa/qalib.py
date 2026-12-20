"""Shared helpers for the scripted real-window checks (QA-H sweep).

Everything runs inside gamescope's headless session through tools/media/nvp.py: pointer and
keyboard events go to gamescope's own Xwayland through XTEST, state is read back through the
agent API. Nothing touches the person's desktop.

    NVP_BINARY=path/to/norsevecpixel python3 tools/qa/<script>.py
"""

import os
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tools" / "media"))
import nvp  # noqa: E402

BINARY = os.environ.get("NVP_BINARY", str(ROOT / "target" / "debug" / "norsevecpixel"))
OUT = Path(os.environ.get("NVP_QA_OUT", str(ROOT / "target" / "qa")))


class Check:
    """Collects pass/fail lines for one script."""

    def __init__(self, name):
        self.name = name
        self.results = []

    def ok(self, cond, what):
        self.results.append((bool(cond), what))
        print(("PASS " if cond else "FAIL ") + what, flush=True)
        return bool(cond)

    def eq(self, got, want, what):
        return self.ok(got == want, f"{what} (got {got!r}, want {want!r})")

    def finish(self):
        bad = [w for ok, w in self.results if not ok]
        print(f"== {self.name}: {len(self.results) - len(bad)}/{len(self.results)} passed")
        return 0 if not bad else 1


def session(layout="docked", size=(1600, 1000), **kw):
    OUT.mkdir(parents=True, exist_ok=True)
    return nvp.Session(BINARY, OUT / "work", size=size, layout=layout, look=kw.pop("look", "frost"), **kw)


def key(s, *names):
    """Presses the keys together (X keysym names, e.g. key(s, 'Control_L', 'z'))."""
    from Xlib import X, XK
    from Xlib.ext import xtest
    d = s._x()
    codes = []
    for n in names:
        code = d.keysym_to_keycode(XK.string_to_keysym(n))
        if not code:
            raise ValueError(n)
        codes.append(code)
    for c in codes:
        xtest.fake_input(d, X.KeyPress, c)
        d.sync()
        time.sleep(0.03)
    for c in reversed(codes):
        xtest.fake_input(d, X.KeyRelease, c)
    d.sync()
    time.sleep(0.5)


def typ(s, text):
    from Xlib import X, XK
    from Xlib.ext import xtest
    d = s._x()
    for ch in text:
        names = {" ": "space", ".": "period", "_": "underscore", "-": "minus", "/": "slash", "~": "asciitilde", "#": "numbersign", ",": "comma", ":": "colon",
                 "(": "parenleft", ")": "parenright", '"': "quotedbl", "+": "plus", "*": "asterisk", "=": "equal",
                 "[": "bracketleft", "]": "bracketright", "\n": "Return", ";": "semicolon", "@": "at"}
        sym = XK.string_to_keysym(names.get(ch, ch))
        code = d.keysym_to_keycode(sym)
        shift = d.keysym_to_keycode(XK.string_to_keysym("Shift_L"))
        need_shift = ch in '_#:()"+*@' or ch.isupper()
        if need_shift:
            xtest.fake_input(d, X.KeyPress, shift)
        xtest.fake_input(d, X.KeyPress, code)
        d.sync()
        xtest.fake_input(d, X.KeyRelease, code)
        if need_shift:
            xtest.fake_input(d, X.KeyRelease, shift)
        d.sync()
        time.sleep(0.06)
    time.sleep(0.3)


def drag(s, x0, y0, x1, y1, steps=14):
    s.press(x0, y0)
    for i in range(1, steps + 1):
        s.move_pointer(x0 + (x1 - x0) * i / steps, y0 + (y1 - y0) * i / steps, settle=0.05)
    s.release()


class hold:
    """`with hold(s, 'Alt_L'):` keeps a key down while the body runs."""

    def __init__(self, s, name):
        self.s, self.name = s, name

    def __enter__(self):
        from Xlib import X, XK
        from Xlib.ext import xtest
        d = self.s._x()
        self.code = d.keysym_to_keycode(XK.string_to_keysym(self.name))
        xtest.fake_input(d, X.KeyPress, self.code)
        d.sync()
        time.sleep(0.2)

    def __exit__(self, *exc):
        from Xlib import X
        from Xlib.ext import xtest
        d = self.s._x()
        xtest.fake_input(d, X.KeyRelease, self.code)
        d.sync()
        time.sleep(0.3)


def px(s, x, y):
    """The composite colour at a canvas pixel as #rrggbb."""
    v = s.call("pixel_sample", x=x, y=y)
    return (v["hex"] if "hex" in v else str(v))[:7].lower()


def layers_flat(s):
    def walk(ls):
        for l in ls:
            yield l
            yield from walk(l.get("children", []))
    return list(walk(s.call("doc_describe")["layers_bottom_first"]))


def double_click(s, x, y, settle=1.0):
    """A fast double click (egui counts two presses within 0.3 s)."""
    from Xlib import X
    from Xlib.ext import xtest
    d = s._x()
    xtest.fake_input(d, X.MotionNotify, x=int(x), y=int(y))
    d.sync()
    time.sleep(0.2)
    for _ in range(2):
        xtest.fake_input(d, X.ButtonPress, 1)
        d.sync()
        time.sleep(0.04)
        xtest.fake_input(d, X.ButtonRelease, 1)
        d.sync()
        time.sleep(0.06)
    time.sleep(settle)


def scroll_menu(s, ticks=8, at=(500, 900)):
    """Scrolls the open menu with the wheel (long menus such as Layer)."""
    from Xlib import X
    from Xlib.ext import xtest
    d = s._x()
    s.move_pointer(*at, settle=0.2)
    for _ in range(ticks):
        xtest.fake_input(d, X.ButtonPress, 5)
        d.sync()
        xtest.fake_input(d, X.ButtonRelease, 5)
        d.sync()
    time.sleep(0.9)


def menu_item(s, title_x, item_x, item_y):
    s.click(title_x, 15)
    s.click(item_x, item_y)


def cv(x, y):
    """Canvas pixel to window pixel for an 800 x 600 document in the docked layout at 1600 x 1000
    (fit zoom 129 %, page corner at 157, 169)."""
    return 157 + 1.2875 * x, 169 + 1.2875 * y


def active_tool(s):
    t = s.call("tool_list")
    return t.get("active") or t.get("active_tool")


def pick_tool(s, k, want, check):
    """Presses the tool key and checks that the named tool became active."""
    key(s, k)
    got = active_tool(s)
    check.eq(str(got).lower().replace(" ", ""), want.lower().replace(" ", ""), f"key {k} picks the {want} tool")



def hist(s):
    h = s.call("history_list")
    return h.get("steps_oldest_first", [])


def rgb(h):
    h = h.lstrip("#")
    return [int(h[i:i + 2], 16) for i in (0, 2, 4)]


def near(h, want, tol=8):
    return all(abs(a - b) <= tol for a, b in zip(rgb(h), rgb(want)))


def stroke(s, pts, steps=10):
    """Drags the real pointer through canvas points (list of (x, y) canvas pixels)."""
    p0 = cv(*pts[0])
    s.press(*p0)
    for a, b in zip(pts, pts[1:]):
        for i in range(1, steps + 1):
            q = cv(a[0] + (b[0] - a[0]) * i / steps, a[1] + (b[1] - a[1]) * i / steps)
            s.move_pointer(*q, settle=0.04)
    s.release()
