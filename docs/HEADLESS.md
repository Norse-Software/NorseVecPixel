# Headless mode

Norse Vecpixel can run without a window: on a server, in CI, in a container, or as an MCP server
that an agent client starts as a subprocess. Headless mode runs **the same command registry** as
the program with a window (every command in [API.md](API.md), the same permission groups, allowed
folders, undo history and transactions); only the commands that need a window are missing. It
needs no display, no GPU and no desktop session: pictures are rendered on the processor with the
reference compositor that the windowed program's exports already use.



## Modes

| Command | What it does |
|---|---|
| `norsevecpixel --mcp` | MCP server on standard input and output (one JSON-RPC message per line). Ends with exit code 0 when standard input ends. This is what agent clients start. |
| `norsevecpixel --mcp-socket DIR` | MCP server on the Unix socket `DIR/agent-<pid>.sock`, with the token in `DIR/agent-<pid>.token` (mode 0600, folder 0700). Several clients may connect; they share one session. Runs until it is stopped (SIGTERM / SIGINT end it at once: stale socket files are cleaned up by the next start, and the private configuration folder `$TMPDIR/norsevecpixel-headless-<pid>` is left behind unless `--config` is used). The existing bridge reaches it: `NORSEVECPIXEL_AGENT_SOCKET=DIR/agent-<pid>.sock norsevecpixel --mcp-stdio`. |
| `norsevecpixel --run FILE.json` | Runs a list of commands and prints one JSON line per result. |
| `norsevecpixel --render IN OUT` | Opens `IN` (any file the program opens: `.nvp`, PSD, OpenRaster `.ora`, `.kra` (flat), SVG/SVGZ, PNG, ...) and writes `OUT` in the format of its extension (PNG, JPEG, WebP, TIFF, SVG, SVGZ, PDF, PSD, ORA, HDR, EXR). |
| `norsevecpixel --help` | The flags. |

**Not the same as `--mcp-stdio`.** `norsevecpixel --mcp-stdio` is a bridge to a program that is
*already running with a window* (Preferences > Agents switched on): the agent then works on the
canvas a person watches. `--mcp` starts a program of its own with no window.

## Options

| Flag | Meaning |
|---|---|
| `--allow-dir DIR` | A folder file commands may read and write (repeatable). Without it agents have **no** file access; there is no fallback to the Pictures folder. `--render` allows the folders of `IN` and `OUT` by itself. |
| `--groups LIST` | Permission groups, comma separated: `read`, `edit`, `view`, `files`, `settings`, `ai`. Default `read,edit,view,files`. `read` is always on. |
| `--allow-ai` | Let agents use AI services without a confirmation window (adds the `ai` group). See "AI" below. |
| `--threads N` | Processor threads for rendering, 0 = all cores but two, at least one (default). |
| `--font-dir DIR` | Also load the fonts in `DIR` (three levels deep, at most 5000 files; repeatable). |
| `--no-system-fonts` | Load only the `--font-dir` fonts and the display fonts that ship with the program (Anton, Oswald, Bebas Neue, Comic Neue), so text renders the same on every machine. |
| `--config DIR` | Use `DIR` the way the desktop uses `XDG_CONFIG_HOME`: settings (`DIR/norsevecpixel/settings.txt`), gradient presets, macros, patterns and plugins live in `DIR/norsevecpixel/`, laid out as in `~/.config/norsevecpixel/` (so a desktop configuration can be copied in). Without it a private folder is used and removed at exit: the desktop settings of the user who runs the program are never read or written. Agent permissions in that `settings.txt` are ignored; the flags decide. |
| `--keep-going` | `--run` only: go on after a failed command (the exit code is still 1). |
| `--job-timeout SECS` | Give up a background job (`file_export` of a picture, `export_run`, `raw_develop`) after `SECS` seconds; `0` = never. Default 14400 (4 hours), or the `NORSEVECPIXEL_JOB_TIMEOUT` environment variable when it is set. The windowed program keeps 600 s unless that variable says otherwise. A job given up this way is also stopped (an export stops at its next layer; a RAW develop runs to its end and its answer is dropped), so a new try of an export never runs beside the old one. |
| `--scale S` | `--render` only: scale the result by `S` (0.01 to 10; the document is flattened and resampled first, as `doc_resize` does). |
| `--artboard N` | `--render` only: export only artboard `N` (1 = the first; the first `artboard_add` turns the canvas into artboard 1). |

Exit codes: 0 done, 1 a command or the render failed, 2 a usage error (unknown flag, missing
folder, unreadable script).

## Connecting an agent client

```json
{"mcpServers": {"norsevecpixel": {
  "command": "/usr/local/bin/norsevecpixel",
  "args": ["--mcp", "--allow-dir", "/work"]
}}}
```

This works with any client that starts MCP servers as subprocesses (a `.mcp.json` or
`settings.json` with an `mcpServers` entry, ...). The agent should start with `doc_new` or
`file_open`, and look at its work with `render_document` (a PNG made from the document).

## `--run` scripts

A JSON array of commands, each `{"name": "<command>", "args": {...}}` (`"arguments"` is read too;
`args` may be left out). The commands and their parameters are those of [API.md](API.md).

```json
[
  {"name": "doc_new", "args": {"width": 1200, "height": 630}},
  {"name": "shape_add", "args": {"kind": "rectangle", "rect": [0, 0, 1200, 630], "fill": "#10243e"}},
  {"name": "text_add", "args": {"text": "Release 1.0", "x": 80, "y": 260, "font": "DejaVu Sans", "size": 96, "color": "#ffffff"}},
  {"name": "file_export", "args": {"path": "/work/banner.png", "overwrite": true}}
]
```

Output: one line per command on standard output,
`{"step": 0, "name": "doc_new", "ok": true, "result": {...}, "images": 0}` or
`{"step": 3, "name": "file_export", "ok": false, "error": "..."}`. The first failure stops the
script (exit code 1) unless `--keep-going` is given. Pictures that commands return
(`render_document`) are only counted (`images`); write files with `file_export` instead.

## `--render`

```sh
norsevecpixel --render poster.nvp poster.pdf
norsevecpixel --render site.nvp hero@2x.png --artboard 2 --scale 2
```

It runs `file_open`, then `doc_crop` to the artboard (`--artboard`), `doc_resize` (`--scale`) and
`file_export` (with `overwrite`), and prints one JSON line with the output path and size.

## Running in a container or CI

The binary links only `libfontconfig`, `libgcc_s`, `libm` and `libc` at start (Wayland, X11,
xkbcommon and Vulkan are loaded only when a window opens), so the runtime image needs fontconfig,
some fonts and CA certificates (for AI services), nothing graphical:

```sh
tools/podman/build-headless.sh            # builds norsevecpixel-headless:latest
tools/podman/build-headless.sh --dry-run  # prints the podman commands only
podman run --rm -i -v "$PWD/out:/work:Z" norsevecpixel-headless:latest   # MCP on stdin/stdout
podman run --rm -v "$PWD:/work:Z" norsevecpixel-headless:latest --render /work/a.nvp /work/a.png
```

The image (`tools/podman/Containerfile.headless`) builds in the same Ubuntu 22.04 build container
as the AppImage (glibc 2.35) and copies the release binary into a small Ubuntu 22.04 runtime image
with `libfontconfig1`, `fonts-dejavu-core` and `ca-certificates`; it runs as an unprivileged user
with `/work` as its only allowed folder (`ENTRYPOINT norsevecpixel --mcp --allow-dir /work`).
Recommended: `--read-only`, `--memory` and `--cpus` limits, and `--network none` unless AI services
are used. With `--read-only`, give the program a small writable `/tmp`: file readers run in a child
process with a private scratch folder there, and without `--config` the private settings folder is
made there too. Without it the first file open or render fails with "Read-only file system":

```sh
podman run --rm -i --read-only --tmpfs /tmp:rw,noexec,nosuid,size=512m --network none \
  --memory 4g --cpus 2 -v "$PWD/out:/work:Z" norsevecpixel-headless:latest
```

In CI without containers, any Linux runner works: no `DISPLAY`, `WAYLAND_DISPLAY` or
`XDG_RUNTIME_DIR` is needed (the tests run the binary with all three removed).

## Security model

- **The operator decides, agents never widen their rights.** Groups, allowed folders, AI and
  threads come only from the command line. `settings_set` keeps its whitelist; agents cannot change
  groups, folders, keys or AI endpoints.
- **Files:** only inside `--allow-dir` folders. Paths must be absolute, `..` is refused, links are
  resolved and the result must still be inside an allowed folder. Overwriting needs
  `overwrite: true`.
- **stdio:** whoever holds standard input and output is trusted (as with every stdio MCP server);
  there is no token. **Socket:** 0700 folder, 0600 socket and token file, token handshake.
- **AI:** off by default. With `--allow-ai` the operator stands in for the person who would
  otherwise press Send in the confirmation window: prepared requests (`ai_generate_image`,
  `ai_describe`, `ai_remove_background`, `ai_edit`) are sent at once. Keys come from environment
  variables `NORSEVECPIXEL_KEY_<SERVICE>` (the service id in capitals, other characters as `_`:
  `NORSEVECPIXEL_KEY_OPENAI`, `NORSEVECPIXEL_KEY_STABILITY`, `NORSEVECPIXEL_KEY_GEMINI`,
  `NORSEVECPIXEL_KEY_ANTHROPIC`; Ollama and ComfyUI need none) and are kept in memory only; the
  system keyring is never contacted. The service, endpoint and model come from `settings.txt` in
  `--config`
  (`ai_provider=`, `ai_endpoint_<id>=`, `ai_model_<id>=`), never from an agent.
- **Plugins** (WebAssembly, no system access) are loaded from the `norsevecpixel/plugins` folder
  under the configuration folder (or `plugin_dir=` in its `settings.txt`) the first time a plugin
  is needed; without `--config` that folder is the private, empty one, so no plugin runs.
- **Hostile input:** the file readers are fuzzed (`nvp-io/tests/hostile.rs`) and every command is
  called with random schema-shaped arguments (`api::tests`). A panic in a command becomes an error
  answer, never a crash.
- Run as a non-root user with a read-only root file system and the work folder as the only
  writable volume.

## Limits

- One process is one session (one set of open documents, one undo history). For parallel work
  start several processes.
- Calls are handled one after the other. Long work (`file_export` of pictures, `export_run`,
  `raw_develop`) runs on a worker thread; its answer comes when it is done (at most the
  `--job-timeout`, 4 hours by default). A failed job says why: the time limit (with the limit),
  an internal error (with its text), or the work's own error (a file that cannot be written ...).
  While a job runs longer than 10 s, a line such as
  `norsevecpixel: file_export: 350 of 1400 layers drawn (25 %), 40 s` is written to standard
  error every 10 s (standard output keeps only the results or the MCP conversation).
  A transaction left open for more than 60 s, or by a client that went away, is undone.
- Existing size limits apply: canvases up to 200 000 px per side, pictures up to 100 000 px, plugin
  fuel and memory limits. Use container memory limits for the rest.
- Rendering uses the processor only (`--threads`); there is no GPU path.

## What does not work headless

| Command or feature | Headless |
|---|---|
| `render_screenshot` | refused (no window); use `render_document` or `render_layer` |
| `workspace_*`, `shortcuts_import`, `shortcuts_export` | refused (a person's interface); not listed in tools/list |
| View commands (`view_zoom`, `view_fit`, `view_rotate`, `persona_set`, `tool_set`, ...) | accepted, but nobody sees the view; `doc_get` reports it |
| AI commands | only with `--allow-ai` and keys in the environment |
| Printing, the file dialogs, the tablet, screen readers, the Navigator and Histogram panels | do not exist; `file_export` (PDF), `doc_histogram` and `render_document` give the same information |
| Sharp re-drawing of shapes and text at export scales above 1 | not done headless or by agents in the window (the picture is resampled) |
| Snapshot thumbnails | not made (the snapshots themselves work) |
| Crash recovery and autosave | off; nothing is saved unless `file_save` / `file_export` is called |
| `--batch` (one script over a folder of files) | not built yet; loop over files in the shell with `--run` |
