# Process-isolated file readers and writers

Norse Vecpixel opens files that other people made. The crash guard (`crates/nvp-guard`, see
`crates/nvp-ui/src/guardio.rs`) turns a panic or a stack overflow inside a reader into an error
message, but it runs the reader in the program's own process: an out-of-memory kill, an abort or an
endless loop still took the whole program (and every open document) down, or froze the window.
The risky readers, and the PSD and OpenRaster writers, run in a CHILD PROCESS.

## How it works

```
 window / headless program                         child: norsevecpixel --isolated <job> <in> <out> [<target>]
 ─────────────────────────                         ──────────────────────────────────────────────────────────
 guardio::read_picture(path)  ─ spawn (prlimit) ─▶  runs ONE reader (nvp_guard::isolate: 64 MB stack,
   isolate::run(job, path)                           panic -> error text), writes the answer to <out>
   nvp_guard::child::run: every 20 ms                 exits 0 (also for the reader's own error)
     · VmRSS > memory limit  -> kill, "out of memory"
     · wall clock > time     -> kill, "out of time"
     · signal / abort        -> "crashed (abort: ...)"
   reads <out> (bounds-checked) ◀──────────────────  answer file in a private 0700 scratch folder
```

* **The seam** is `crates/nvp-ui/src/guardio.rs`: `read_picture`, `read_svg_picture`,
  `read_svg_shapes`, `read_svg_shapes_fitted`, `read_layered` (PSD, OpenRaster, KRA), `read_merged` (flat ORA/KRA),
  `read_raw_preview` and `write_layered` (PSD, ORA). Each one runs the child when isolation is on
  and is the old guarded in-process read otherwise.
* **The child** is the same program, `norsevecpixel --isolated ...`, handled first thing in
  `crates/nvp-app/src/main.rs`. It starts no crash guard (that would use up the marks of the
  person's last run), no window, GPU, settings or fonts. Jobs and the child entry are in
  `crates/nvp-ui/src/isolate.rs`; the process runner (limits, kill, sorting the way it ended) is
  `crates/nvp-guard/src/child.rs` (std only, no `libc`, no `unsafe`).
* **Limits**: 60 s of wall-clock time and half the machine's memory (at least 2 GB, at most
  12 GB) of RESIDENT memory. `NORSEVECPIXEL_ISOLATE_SECONDS` and `NORSEVECPIXEL_ISOLATE_MB`
  change them; `NORSEVECPIXEL_ISOLATE=0` turns isolation off. When `prlimit` (util-linux) is on
  the search path the child also gets `--core=0` (no core file after an abort) and
  `--cpu=<time + 30 s>` (a child whose parent died ends by itself). `RLIMIT_AS` is NOT used: a
  Rust program with many threads reserves far more address space than it uses, so a limit safe
  for real files would stop nothing the RSS check does not stop already.
* **Environment**: cleared except `HOME`, `LANG`, `LC_*`, `TMPDIR`, `NVP_THREADS`,
  `XDG_CACHE_HOME`, so no display, session bus or desktop variable reaches the child.
* **Error text**: the child's stderr goes to a file in the scratch folder; only its last part is
  read back (the runner seeks to the end and reads at most that many bytes), so a child that
  writes gigabytes to stderr costs the program no memory.

## Transport

The child writes its answer to a FILE in a private scratch folder (removed afterwards), not to a
pipe: answers are pictures of up to gigabytes, and a file needs no reader thread while the parent
polls. The format (`NVPISO1\n`, a status byte, a kind tag, little-endian sizes) is described at
the top of `isolate.rs`; every size is checked against what is left of the file, so a damaged
answer is an error, never a wrong picture. Layered documents travel as an `.nvp` (the program's
own lossless format) next to the answer, so no new serialisation was needed.

The SVG SHAPE import has no result that can travel (shapes, texts, symbols ...). For it the child
is a PROBE: it runs the same import and throws the result away; only when that ended normally
does the program import the file itself. The readers are deterministic, so a file the child read
within its limits does not stop the program; the price is reading the SVG twice (a large
drawing with about a thousand shapes: a few tens of milliseconds more).

Placing an SVG uses the job `svg-shapes-fit:<w>x<h>` (`guardio::read_svg_shapes_fitted`): the
probe and the program's own import both parse the file ONCE with
`nvp_io::svg_shapes::import_shapes_fitted`, which takes the placement scale from the drawing's
size right after parsing and draws clip and mask pictures at it in the same pass (it used to be
probe + import at 1x + import again at the placement scale = three parses). Without isolation it
is one parse.

## When isolation is used

* On in every window and headless run of the real program (`isolate::use_current_exe` in `main`).
  Unit tests have no child program and read in-process as before.
* No in-process fast path for small files: a tiny file can be a decompression bomb or a
  `<use>` bomb, and starting the child costs a few milliseconds only.
* File > Open, Open Recent and dropped documents in the WINDOW read on a worker thread
  (`Ui::open_in_background`, polled by `Ui::poll_open` from `service_tick`), so a slow file shows
  "Opening ..." and the window keeps drawing; a second open while one runs is refused with a
  message. The agent API, headless runs and `open_any` wait for the answer (they block, as
  before). `.nvp`, RAW (the Develop window), plugin formats and known problem files take the
  ordinary path.
* A child that was stopped is NOT put on the lasting problem list (`problem-files.txt`): the
  program did not die, and the message says what happened. That list and its warning still work
  for crashes of the program itself.

## Limits of the readers that run in-process

`.nvp` files and the readers listed under "Not done" run inside the program, so they carry their
own limits instead of a child's memory cap:

* `.nvp` (`nvp_io::nvp`): one memory `Budget` per load (half the RAM, clamped to 2..16 GB) pays
  for every entry and every unpacked tile, mask, float plane, picture, channel and LUT BEFORE it
  is unpacked, and for snapshots and nested smart-object documents (they share the budget of the
  file they sit in). A small archive of empty LZ4 tiles that would unpack to gigabytes is refused
  with "would need more than N MB of memory". Also capped: 1 000 000 zip entries, 100 000 layer
  records, 10 000 pages, a 128 MB document record.
* Pictures (`read_image`, `read_image16`): the size in the header is checked (100 MP) before
  decoding; the ICC profile of a TIFF is read by seeking, never by reading the whole file.
* PSD: at most 2 GB read, sizes multiplied without overflow, masks paid from the same budget as
  the channels, a channel id given twice is read once.
* SVG: elements nested deeper than 1100 levels (also through `<use>` links) are refused before
  any recursive walk; an element with two different links (`href` and `xlink:href`) is refused;
  an embedded picture (`data:` link) must state at most 16 384 px a side and 64 MP in its header,
  and an embedded SVG must pass the same pre-checks as the file around it.
* DNG: strips or tiles that share bytes are refused; sub-IFD lists are capped like the IFD chain.

Temporary files: atomic writers (`nvp_core::atomicfile`) write `.part-<name>` next to the target,
`fsync` it, rename it and `fsync` the folder, and remove the temporary file when anything fails.
The print job, the headless settings folder and isolated reads use fresh private 0700 folders
(`nvp_guard::child::Scratch`), never a predictable name in `/tmp`. The agent socket folder
(`$XDG_RUNTIME_DIR/norsevecpixel`, else `/tmp/norsevecpixel-<uid>`: another user who makes that
first can only stop the agent server from starting, never read its token) must be a real folder owned by the
user with no group/other access; a link or someone else's folder is refused, the token file is
made new with mode 0600 and compared in constant time.

## Not done

* Writers other than PSD and OpenRaster (SVG, PDF, the picture formats, `.nvp` saves) still run
  in-process (guarded): the SVG and PDF writers need the font library, which the child would
  have to rebuild exactly as the program has it.
* Thumbnails, plugin formats (they already run in a WebAssembly sandbox with fuel and memory
  limits), RAW sensor decoding for the Develop window, smart-object `.nvp` contents, the agent's
  SVG text (`layer_add_svg`) and the re-read of an SVG whose canvas changed size while it was
  read in the background are in-process.
* File > Place, dropped files and pasted file lists are read on a worker thread
  (`crates/nvp-ui/src/placement.rs`) that waits for the child; a pasted clipboard PICTURE and the
  agent API's `file_place` still wait on the UI thread. Cancel does not kill a child that is
  reading; it ends by itself or at its time limit.
* No network namespace: the readers never open the network (SVG links to other files or the web
  are not followed), but the child is not prevented from it.
* Linux only (`/proc`); a stopped child shows its reason, but there is no "Stop" button for a
  slow read in the window.
