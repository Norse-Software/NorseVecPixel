"""A small MCP client for Norse Vecpixel, used to make the README pictures.

It starts the program with its own private configuration folders (so no
personal settings, recent files or folders can show up in a picture), turns on
the agent API there, and talks to it through `norsevecpixel --mcp-stdio`.

    with Session(binary, workdir) as nvp:
        nvp.call("doc_new", width=800, height=600)
        nvp.screenshot("shot.png")

Only the standard library is used.
"""

import base64
import json
import os
import shutil
import subprocess
import tempfile
import time
from pathlib import Path


class ApiError(RuntimeError):
    pass


def _settings(agent_dir: Path, theme: str, ui_scale: float, look: str, layout: str) -> str:
    # Every group on (read, edit, view, files, ai, settings): see api::Group.
    return "\n".join(
        [
            f"ui_scale={ui_scale}",
            "file_dialog=builtin",
            "agents=1",
            "agents_groups=63",
            f"agents_dir={agent_dir}",
            "tour_done=1",
            "welcome_hidden=1",
            f"theme={theme}",
            f"look={look}",
            f"layout={layout}",
            "rulers_vector=0",
            "rulers_pixel=0",
            "rulers_layout=0",
            "rulers_export=0",
            "",
        ]
    )


class Session:
    """One running program with a window, driven through the agent API."""

    def __init__(self, binary, workdir, theme="dark", ui_scale=1.0, size=(1600, 1000), env=None,
                 look="frost", layout="floating"):
        self.binary = str(Path(binary).resolve())
        self.workdir = Path(workdir).resolve()
        self.workdir.mkdir(parents=True, exist_ok=True)
        self.theme = theme
        self.look = look
        self.layout = layout
        self.ui_scale = ui_scale
        # The window is shown in a nested compositor with no output of its own
        # (gamescope --backend headless), so the pictures only ever hold the
        # program's own pixels and the person's desktop is left alone.
        self.size = size
        self.extra_env = env or {}
        self.home = Path(tempfile.mkdtemp(prefix="nvp-media-"))
        self.proc = None
        self.bridge = None
        self.next_id = 1

    # -- start and stop --------------------------------------------------

    def __enter__(self):
        self.start()
        return self

    def __exit__(self, *exc):
        self.stop()

    def start(self):
        cfg = self.home / "config" / "norsevecpixel"
        cfg.mkdir(parents=True)
        (cfg / "settings.txt").write_text(_settings(self.workdir, self.theme, self.ui_scale, self.look, self.layout))
        env = dict(os.environ)
        env.pop("WAYLAND_DISPLAY", None)
        env.update(
            {
                "XDG_CONFIG_HOME": str(self.home / "config"),
                "XDG_DATA_HOME": str(self.home / "data"),
                "XDG_CACHE_HOME": str(self.home / "cache"),
                "XDG_STATE_HOME": str(self.home / "state"),
                "HOME": str(self.home),
                "NORSEVECPIXEL_FILE_DIALOG": "builtin",
                "NORSEVECPIXEL_BACKEND": "x11",
            }
        )
        env.update(self.extra_env)
        self.env = env
        w, h = self.size
        cmd = ["gamescope", "--backend", "headless", "-w", str(w), "-h", str(h),
               "-W", str(w), "-H", str(h), "--force-windows-fullscreen", "--", self.binary]
        self.proc = subprocess.Popen(cmd, env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        self._connect()

    def _socket_for(self, pid):
        run = Path(self.env.get("XDG_RUNTIME_DIR", "/tmp")) / "norsevecpixel"
        return run / f"agent-{pid}.sock"

    def _find_pid(self):
        """The program's pid: the process below the compositor that runs our binary."""
        kids = {}
        for stat in Path("/proc").glob("[0-9]*/stat"):
            try:
                text = stat.read_text()
                ppid = int(text.rsplit(")", 1)[1].split()[1])
                kids.setdefault(ppid, []).append(int(stat.parent.name))
            except (OSError, ValueError, IndexError):
                continue
        todo = [self.proc.pid]
        while todo:
            p = todo.pop()
            for k in kids.get(p, []):
                try:
                    if os.readlink(f"/proc/{k}/exe") == self.binary:
                        return k
                except OSError:
                    pass
                todo.append(k)
        return None

    def _connect(self):
        deadline = time.time() + 60
        while time.time() < deadline:
            pid = self._find_pid()
            if pid and self._socket_for(pid).exists():
                self.pid = pid
                break
            time.sleep(0.25)
        else:
            raise ApiError("the program did not open its agent socket")
        env = dict(self.env)
        env["NORSEVECPIXEL_AGENT_SOCKET"] = str(self._socket_for(self.pid))
        self.bridge = subprocess.Popen(
            [self.binary, "--mcp-stdio"],
            env=env,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            text=True,
            bufsize=1,
        )
        self._rpc("initialize", {"protocolVersion": "2024-11-05", "capabilities": {},
                                 "clientInfo": {"name": "readme-media", "version": "1"}})
        self.bridge.stdin.write(json.dumps({"jsonrpc": "2.0", "method": "notifications/initialized"}) + "\n")
        self.bridge.stdin.flush()

    def stop(self):
        if self.bridge:
            try:
                self.bridge.stdin.close()
                self.bridge.wait(5)
            except Exception:
                self.bridge.kill()
        if self.proc:
            pid = getattr(self, "pid", None)
            if pid:
                try:
                    os.kill(pid, 15)
                except ProcessLookupError:
                    pass
                time.sleep(0.5)
            self.proc.terminate()
            try:
                self.proc.wait(10)
            except subprocess.TimeoutExpired:
                self.proc.kill()
        shutil.rmtree(self.home, ignore_errors=True)

    # -- calls -------------------------------------------------------------

    def _rpc(self, method, params):
        rid = self.next_id
        self.next_id += 1
        self.bridge.stdin.write(json.dumps({"jsonrpc": "2.0", "id": rid, "method": method, "params": params}) + "\n")
        self.bridge.stdin.flush()
        while True:
            line = self.bridge.stdout.readline()
            if not line:
                raise ApiError("the bridge closed")
            msg = json.loads(line)
            if msg.get("id") == rid:
                if "error" in msg:
                    raise ApiError(f"{method}: {msg['error']}")
                return msg["result"]

    def call_raw(self, _cmd, **args):
        name = _cmd
        r = self._rpc("tools/call", {"name": name, "arguments": args})
        texts = [c["text"] for c in r.get("content", []) if c.get("type") == "text"]
        images = [base64.b64decode(c["data"]) for c in r.get("content", []) if c.get("type") == "image"]
        if r.get("isError"):
            raise ApiError(f"{name}: {' '.join(texts)}")
        value = None
        for t in texts:
            try:
                value = json.loads(t)
                break
            except ValueError:
                continue
        return value, images

    def call(self, _cmd, **args):
        return self.call_raw(_cmd, **args)[0]

    def id(self, _cmd, **args):
        """Calls a command that makes a layer and returns the layer id."""
        name = _cmd
        v = self.call(name, **args)
        for key in ("layer", "id", "group"):
            if isinstance(v, dict) and key in v:
                return v[key]
        raise ApiError(f"{name} returned no id: {v}")

    def screenshot(self, path, max_size=4096, settle=0.4):
        time.sleep(settle)
        _, images = self.call_raw("render_screenshot", max_size=max_size)
        if not images:
            raise ApiError("no picture came back")
        Path(path).write_bytes(images[0])
        return path

    def render(self, path, **args):
        _, images = self.call_raw("render_document", **args)
        Path(path).write_bytes(images[0])
        return path

    # -- pointer and keys inside the nested compositor ---------------------

    def _x(self):
        """The X server of the nested compositor (never the person's own display).

        Some windows (File > Export) have no agent command, so they are opened with
        the pointer. The events go to gamescope's own Xwayland through XTEST (needs
        python-xlib); the program runs there as an X11 client.
        """
        if getattr(self, "_xd", None) is None:
            from Xlib import display as xdisplay
            env = Path(f"/proc/{self.pid}/environ").read_bytes().split(b"\0")
            name = next((e[8:].decode() for e in env if e.startswith(b"DISPLAY=")), None)
            if not name:
                raise ApiError("the program has no DISPLAY inside gamescope")
            self._xd = xdisplay.Display(name)
        return self._xd

    def click(self, x, y, settle=0.6):
        """A left click at window pixel (x, y) (the same pixels as a screenshot)."""
        from Xlib import X
        from Xlib.ext import xtest
        d = self._x()
        xtest.fake_input(d, X.MotionNotify, x=int(x), y=int(y))
        d.sync()
        time.sleep(0.15)
        xtest.fake_input(d, X.ButtonPress, 1)
        d.sync()
        time.sleep(0.08)
        xtest.fake_input(d, X.ButtonRelease, 1)
        d.sync()
        time.sleep(settle)

    def move_pointer(self, x, y, settle=0.3):
        from Xlib import X
        from Xlib.ext import xtest
        d = self._x()
        xtest.fake_input(d, X.MotionNotify, x=int(x), y=int(y))
        d.sync()
        time.sleep(settle)

    def press(self, x, y, settle=0.3):
        """Moves to window pixel (x, y) and holds the left button down (for drags)."""
        from Xlib import X
        from Xlib.ext import xtest
        d = self._x()
        xtest.fake_input(d, X.MotionNotify, x=int(x), y=int(y))
        d.sync()
        time.sleep(0.15)
        xtest.fake_input(d, X.ButtonPress, 1)
        d.sync()
        time.sleep(settle)

    def release(self, settle=0.3):
        from Xlib import X
        from Xlib.ext import xtest
        d = self._x()
        xtest.fake_input(d, X.ButtonRelease, 1)
        d.sync()
        time.sleep(settle)
