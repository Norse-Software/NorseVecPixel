# Plugins

A plugin is a folder in the plugin folder (Window > Plugins shows where it is; the default is
`~/.config/norsevecpixel/plugins/`). It holds `manifest.json` and a WebAssembly module. After adding
or changing one, press **Reload plugins**.

A plugin runs in a sandbox. It can import nothing (no files, no network, no clock), it gets only the
pixels and numbers of the action the user starts, and every call has a limit of work and memory:
a plugin that loops forever or asks for too much is stopped and the user is told. This is
interface version 2: everything of version 1 (pixel filters, menu commands, file formats and AI
services; version 1 plugins load unchanged) plus, for menu commands, reading pixels, the selection
and layer contents, and answering with the program's own registry commands (see
[Interface version 2](#interface-version-2)). Without compiling anything, the same registry
commands can also be automated with [scripts](#scripts).

## manifest.json

```json
{
  "format": "norsevecpixel-plugin",
  "manifest_version": 1,
  "id": "warm-tint",
  "name": "Warm Tint",
  "version": "1.0.0",
  "description": "Adds a warm tone.",
  "author": "Author",
  "wasm": "warm.wasm",
  "filters": [
    {
      "id": "warm",
      "name": "Warm",
      "description": "Shifts the colours towards orange.",
      "params": [
        {"id": "amount", "label": "Amount", "type": "float", "min": 0, "max": 2, "default": 0.5},
        {"id": "steps", "label": "Steps", "type": "int", "min": 1, "max": 9, "default": 3},
        {"id": "keep_alpha", "label": "Keep alpha", "type": "bool", "default": 1},
        {"id": "mode", "label": "Mode", "type": "choice", "options": ["soft", "hard"], "default": 0}
      ]
    }
  ]
}
```

- Ids use `a-z`, `0-9`, `-` and `_` (up to 40). `wasm` is a plain file name ending in `.wasm`
  in the same folder. At most 32 filters with at most 16 settings each.
- Setting types: `float`, `int`, `bool`, `choice` (the plugin gets the position of the choice).
  Every setting reaches the plugin as an `f32`, in the order of the manifest, already inside its range.

## The module

It must export:

| name | signature | meaning |
|---|---|---|
| `memory` | memory | the plugin's linear memory |
| `nvp_abi_version` | `() -> i32` | must return `1` |
| `nvp_alloc` | `(len: i32) -> i32` | room for `len` bytes; return `0` when there is none |
| `nvp_filter` | `(index, ptr, width, height, params_ptr, param_count: i32) -> i32` | filter number `index` (the position in the manifest) changes the `width * height` RGBA8 pixels at `ptr` in place; the `param_count` settings are `f32` (little endian) at `params_ptr`; return `0` when it worked, anything else is an error |

Pixels are 8-bit, sRGB, straight (not premultiplied) alpha, row by row, 4 bytes per pixel.
The program sends the part of the layer that has content, and mixes the answer back through the
selection (soft edges included).

## Menu commands

A plugin can add commands to the **Plugins** menu (one submenu per plugin). In the manifest:

```json
"commands": [
  {"id": "tidy", "name": "Tidy layer names", "description": "Names layers after their kind.",
   "params": [{"id": "prefix", "label": "Prefix length", "type": "int", "min": 0, "max": 9, "default": 3}]}
]
```

(`params` are written like those of a filter. A command without settings runs at once; one with
settings first shows a window.) The module must export
`nvp_command(index: i32, in_ptr: i32, in_len: i32) -> i64`: `index` is the position of the command in
the manifest, `in_ptr`/`in_len` is a JSON text in the plugin's memory, and the result is the
address and length of a JSON text the plugin has written in its own memory, packed as
`(len << 32) | ptr` (`0` = nothing to do).

**Input:**

```json
{"abi": 1, "command": "tidy", "params": {"prefix": 3},
 "document": {"name": "Poster", "width": 800, "height": 600, "dpi": 72,
   "selected": [3], "selection": [x, y, w, h],
   "layers": [{"id": 3, "name": "Logo", "kind": "pixel", "visible": true, "locked": false,
               "opacity": 1.0, "blend": "Normal", "parent": null, "bounds": [x, y, w, h]}]}}
```

Layers are listed bottom first; `kind` is one of `pixel`, `group`, `text`, `vector`, `table`,
`picture`, `adjustment`, `filter`; `selection` is the bounds of the pixel selection or `null`.

**Output:** `{"message": "Done", "ops": [ ... ]}` or `{"error": "why it did not work"}`. A layer is
named by its number, or by the name given with `"as"` to a layer made earlier in the same answer.
Operations (at most 500):

| op | fields |
|---|---|
| `add_layer` | `name`, `kind` (`pixel` or `group`), `parent` (optional), `as` (optional) |
| `rename` | `layer`, `name` |
| `set_visible`, `set_locked` | `layer`, `visible` / `locked` |
| `set_opacity` | `layer`, `opacity` (0 to 1) |
| `set_blend` | `layer`, `blend` (a blend mode name such as `Multiply`) |
| `move` | `layer`, `dx`, `dy` (page pixels) |
| `delete` | `layer` |
| `duplicate` | `layer`, `as` (optional) |
| `group` | `layers` (same parent), `name`, `as` (optional) |
| `fill_rect` | `layer` (plain pixel layer), `x`, `y`, `w`, `h`, `color` [r, g, b, a] |
| `select` | `layers` |

The program checks the whole answer first and carries it out as ONE undo step. If anything is
wrong (an unknown operation or layer, a locked layer, a number out of range) nothing at all is
changed and the user is told which operation failed. A plugin cannot change a locked layer;
it can only unlock it with an explicit `set_locked` operation first. If the document changes
while the plugin is thinking, the answer is dropped.

## Interface version 2

A module whose `nvp_abi_version` returns `2` speaks version 2 (a module that returns `1` keeps
working exactly as before). Version 2 changes nothing in the exports; it adds three things to the
JSON of menu commands, declared in a manifest with `"manifest_version": 2`:

```json
{"format": "norsevecpixel-plugin", "manifest_version": 2, "id": "star-ring", ...,
 "permissions": ["edit"],
 "commands": [{"id": "ring", "name": "Ring of stars", "reads": ["pixels", "selection", "contents"]}]}
```

A manifest that uses `permissions` or `reads` needs a version 2 module, or the plugin is not
loaded.

**Reads (copied in, bounded).** A command lists what it wants besides the document summary; the
input then has `"abi": 2` and:

| read | what the input holds |
|---|---|
| `pixels` | `{"layer", "x", "y", "width", "height", "aligned", "rgba"}`: the selected pixel layer's own pixels cut to the selection's bounds (or to its content), RGBA8 sRGB straight alpha as base64. `aligned` is true when the layer is not moved, scaled or turned (its pixels are canvas pixels). At most 4 million pixels, else the command is not run and the user is told to select a smaller part. |
| `selection` | `{"x", "y", "width", "height", "mask"}` (one byte per pixel, base64) or `null` without a selection; at most 16 million pixels. |
| `contents` | a list with what `layer_get` answers for each selected layer (at most 50): text and its styling, shape paths and paints, effects, masks, keys ... (see `docs/API.md`). |

**Calls.** The answer may hold, next to `ops`, a list of registry calls (at most 2000):

```json
{"message": "Made 12 stars", "ops": [{"op": "add_layer", "name": "Star ring", "kind": "group"}],
 "calls": [{"name": "shape_add", "args": {"kind": "star", "rect": [10, 10, 40, 40], "parent": "Star ring"}},
           {"name": "layer_set_opacity", "args": {"layer": "Star ring", "opacity": 0.8}}]}
```

They are the SAME commands agents use (`docs/API.md`): masks, adjustment and filter settings,
layer effects, animation keys, text, shapes, everything the registry offers. They run after the
operations, in order, and the operations and all calls are ONE undo step; if one call fails,
everything (operations included) is taken back and the user is told which call failed and why.
Layers are named in calls by id, by exact name or `"selected"`, so a call can name a layer an
operation just made by its name.

**Permissions.** `permissions` lists the command groups the plugin's calls need, out of `edit`
(change the document), `view` (zoom, which document and layers are selected) and `files` (open,
save, export inside the folders the user allows agents). Looking (`read`) is always allowed. AI
services and preferences are never given to a plugin. Nothing is granted by installing: in
Window > Plugins the user ticks, per plugin, which declared groups its commands may use (saved as
`plugin_perms_<id>` in settings.txt; untick to take it back). A call of a group that is not
ticked fails the whole answer. Calls can never steer the undo history or transactions, start
scripts or plugins, or take pictures of the window (`tx_*`, `history_*`, `script_run`,
`plugin_run`, `render_screenshot`).

`plugin_list` (agents) shows each plugin's `interface`, `permissions` and `granted` groups.

## Scripts

Scripts automate the registry without compiling anything: Plugins > Scripts (an editor with
Check, Run, Stop, the output, and a folder of saved scripts, `~/.config/norsevecpixel/scripts/`,
one `<name>.json` each), `script_run` for agents, and `norsevecpixel --run file.json` headless
(a plain list of `{"name", "args"}` objects is a script too, so older `--run` files work as
before). The language is interpreted by the program itself (`crates/nvp-ui/src/script/`); it has
no I/O of its own: everything goes through registry commands, checked like an agent's calls.

A script is a JSON list of statements, or `{"name", "description", "vars": {...}, "script": [...]}`.
Statements:

| statement | meaning |
|---|---|
| `{"name": "cmd", "args": {...}, "as": "x", "try": true}` | run a registry command; `as` keeps its answer; with `try` a failure does not stop the script and `x` becomes `{"ok": false, "error": "..."}` |
| `{"let": {"x": value, ...}}` | set variables (one scope for the whole script; at most 1000) |
| `{"if": cond, "then": [...], "else": [...]}` | |
| `{"for": "i", "from": a, "to": b, "step": s, "do": [...]}` | both ends included, step 1 by default, never 0 |
| `{"for": "x", "in": list, "do": [...]}` | over a list, or over the keys of an object |
| `{"while": cond, "do": [...]}` | |
| `{"break": true}`, `{"continue": true}` | innermost loop (only allowed inside one) |
| `{"print": value}` | a line of output |
| `{"fail": value}` | stop with this reason |

Keys starting with `#` are comments. Values: in `args` and `let` a text starting with `=` is an
expression, `${expr}` inside any other text is replaced by its value (`==` at the start is a plain
`=`, `$${` a plain `${`); in `if`, `while`, `from`, `to`, `step` and `in` a text is always an
expression. Expressions: numbers, `'text'` or `"text"`, `true`, `false`, `null`, variables,
`[a, b]`, `a.field`, `a[i]` (negative counts from the end), `+` (numbers, texts, lists),
`- * / %`, `== != < <= > >=`, `&& || !` (or `and or not`), and the functions `len abs floor ceil
round(x, digits) sqrt sin cos atan2 pi min max str num int range(n | a, b[, step]) keys contains
join split append get(obj, key, default) hex(r, g, b[, a]) rand(seed[, n]) upper lower`. Whole
numbers are passed to commands as integers.

Limits (all stop the run with a reason, never the program): 1 MB of script text, 20 000
statements, blocks 32 deep, expressions 4000 characters and 64 deep, values 64 deep, texts 1 MB,
lists 100 000 items, 64 MB of variables, 5 million steps (statements plus expression nodes),
100 000 command calls, and a time limit (60 s for `script_run`, ten minutes in the window, the job
time limit headless). Stop (window) ends a run between two steps. Deterministic: no clock, no
real randomness (`rand` is a hash of its arguments), no file or network access of its own.

Undo: a run from the window or `script_run` is ONE undo step (inside an agent's open transaction
if there is one); when it fails or is stopped, what it did is undone unless the person (window)
or agent (`keep`) says otherwise. A command that opens or switches documents closes off what was
done to the old document as its own step, so nothing is ever undone on the wrong document.
Permissions: scripts in the window use the groups ticked there (look, change, view by default;
files and AI only when ticked); `script_run` uses the agent's own groups; `--run` the `--groups`
of the headless program.

## File formats

A plugin can read and/or write a picture file format. In the manifest:

```json
"formats": [
  {"id": "xyz", "name": "XYZ picture", "description": "...", "extensions": ["xyz", "xy"],
   "import": true, "export": true,
   "params": [{"id": "quality", "label": "Quality", "type": "int", "min": 1, "max": 100, "default": 90}]}
]
```

The extensions are added to the Open, Place and Export file dialogs (and dropped files of that
type are opened). The program's own formats (png, jpg, webp, tif, svg, nvp, psd, pdf) cannot be
taken over. One file = one picture.

- Reading: the module exports `nvp_import(index: i32, in_ptr: i32, in_len: i32) -> i64`. The file's bytes
  are at `in_ptr` (at most 256 MB). The plugin writes `width` and `height` (two little-endian `u32`)
  followed by `width * height * 4` bytes of RGBA8 (sRGB, straight alpha) in its memory and returns
  `(len << 32) | ptr`, `len = 8 + width * height * 4`. Return `0` when the file cannot be read. A
  picture may be at most 16384 x 16384 and 100 million pixels.
- Writing: `nvp_export(index: i32, ptr: i32, width: i32, height: i32, params_ptr: i32, param_count: i32) -> i64`
  gets the picture as RGBA8 (the document as it looks, straight alpha) and the format's settings
  (`f32`, little endian), and returns `(len << 32) | ptr` of the file it wrote (at most 256 MB), or
  `0` when it cannot. The settings are not asked for yet: the plugin gets their defaults.

Reading may use up to 1.5 GB of memory and about 500 million units of work plus 20 000 per byte
of the file.

## AI services

A plugin can offer AI services that appear next to the built-in ones (Layer > AI Image, the edit
and describe windows). The plugin has no network: it only describes the request and reads the
answer, the program sends it.

Manifest, per service in `ai_providers`: `id`, `name`, `description`, `actions` (`text_to_image`,
`remove_background`, `describe_image`, `edit_image`, `inpaint`, `erase_object`, `upscale`,
`outpaint`), `needs_key`, `default_endpoint`, `default_model`, `default_vision_model` and `hosts`
(1 to 8 server names the plugin contacts, for example `api.example.com`). The module exports
`nvp_ai_build(index: i32, ptr: i32, len: i32) -> i64` and `nvp_ai_parse(index, ptr, len) -> i64`
(`index` = the service's place in `ai_providers`; the answer is `(len << 32) | ptr`, like commands).
Both read and write JSON; pictures are base64 text.

- `nvp_ai_build` gets `{action, prompt, width, height, png, mask, alpha_mask, extend: [l,r,t,b],
  endpoint, model, vision_model, key}` and answers `{method: "GET"|"POST", url, headers: [[name,
  value]], json: "<body text>"}` or `{..., multipart: [{name, filename, content_type, text | data}]}`,
  or `{error: "why not"}`.
- `nvp_ai_parse` gets `{status, body}` (base64) and answers exactly one of `{image}` (base64 PNG,
  JPEG or WebP), `{image_url}` (https; fetched without the key) or `{text}`, or `{error}`.

Permissions: nothing is allowed by default. In Plugins the user ticks, per plugin, which of the
declared `hosts` it may contact (saved as `plugin_hosts_<id>` in settings.txt; untick to revoke).
Until one is ticked nothing is built and the key is not handed to the plugin. Then the program
checks every request the plugin builds: the address must be https (or localhost), its server must be
one that is ticked (a sub-domain of it is fine; `user@` tricks are refused), the method GET or POST, at most
20 headers (no Host, Content-Length, Content-Type, Transfer-Encoding or Connection), at most 20 form
fields; a picture address in an answer is held to the same rule. Server names are read strictly
(backslashes, spaces, junk after `]` or a port that is not a number are refused). A request the
plugin builds is sent without following redirects (a 3xx answer goes back to the plugin as it is),
so headers and the key never move to another server. Only the key-less picture fetch of an
`{image_url}` answer follows redirects, at most 3, each one https and to a ticked server. The usual
confirmation window shows the service, its model (the looking model for descriptions), every
server the plugin may reach and the exact text before anything is sent. The key goes to the plugin
only to be put in a header or body; it can only travel to a ticked server. Debug output of the
plugin's request and answer types never shows the key or header values.

## Limits

Per call: about `50 000 000 + 3 000 x pixels` units of work (about one per instruction) and
`max(64 MB, 8 x the picture)` of memory (never more than 1.5 GB). The module is also started once
when it is loaded to check it, with small limits.

## Writing one (Rust SDK)

Any language that makes a WebAssembly module without imports will do. For Rust there is an SDK in
`sdk/` (a workspace of its own, so it does not build with the program):

- `sdk/nvp-plugin-sdk`: implement the `Plugin` trait (only the parts your manifest lists: `filter`,
  `command`, `import`, `export`, `ai_build`, `ai_parse`) and write `export_plugin!(MyPlugin);` once.
  The macro writes the exported functions of this document. It brings typed input and answers for
  commands (`CommandInput`, `Reply`, `Op`), `Image` and `Picture` for filters and file formats, and
  the AI types. The SDK speaks version 2: `CommandInput::{pixels, selection, contents}` hold the
  reads, `Reply::call(name, args)` adds a registry call.
- `sdk/examples/warm-tint`: a pixel filter. `sdk/examples/number-layers`: a menu command.
  `sdk/examples/star-ring`: a version 2 command that draws editable stars with `shape_add` calls
  (it asks for the `edit` permission). Each has a `manifest.json` next to its source.
- `sdk/build-examples.sh` builds them for `wasm32-unknown-unknown` and puts ready folders in
  `dist/plugins/`; copy them into the plugin folder and press Reload plugins. A new plugin: copy an
  example folder, add it to `sdk/Cargo.toml`, change the manifest and the code. Keep the `wasm`
  file name in the manifest equal to the crate name with `_` instead of `-`.

The logic of a plugin can be tested on a normal computer (`cargo test` in `sdk/`): the SDK's plumbing
takes plain addresses, and the examples test both their logic and the exported entry points.
