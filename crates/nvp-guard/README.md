# nvp-guard: a trimmed copy of Norse RustGuard

This crate is a trimmed copy of **Norse RustGuard**, a crash-guard library by Norse Software (the
same publisher as Norse Vecpixel): panic isolation for guarded calls, a crash journal that survives
aborts and stack overflows, and a redacted, bounded crash log. It has no dependencies and is cut
down to what the program needs.

## Origin and licence

* Licence: `MIT OR Apache-2.0`, Copyright (c) 2026 Norse Software. It is used here under **MIT**; its
  licence text is `LICENSE-MIT` in this folder and is reproduced in the program's third-party notices
  (`tools/licenses.py`, `DATA_NOTICES`) and in Help > About.
* The program credits it in Help > About ("Powered by Norse RustGuard", with its wordmark,
  `assets/branding/norse-rustguard-logo*.svg`), which also has a "Copy crash report" button.

## What was kept (and how it changed)

| File | From Norse RustGuard | Changes |
|---|---|---|
| `src/json.rs` | `json.rs` | none |
| `src/recorder/redact.rs` | `recorder/redact.rs` | doctest crate name only |
| `src/recorder/file.rs` | `recorder/file.rs` | `open_rw` removed (only `forgive` used it) |
| `src/recorder/rotate.rs` | `recorder/rotate.rs` | module comment |
| `src/recorder/time.rs` | `recorder/time.rs` | none |
| `src/recorder/read.rs` | `recorder/read.rs` | module comment |
| `src/recorder/mod.rs` | `recorder/mod.rs` | `Record`, `Level`, `Category` kept; levels HOLD/RESCUE folded into WARN; contract mapping, `LogConfig`, writer thread removed; a `CRASH` category added |
| `src/journal.rs` | `journal.rs` | slots per CALL (ids are any text, a free slot is reused), a NOTE per slot (`<pid>.<slot>.note`, e.g. the file path), old marker format and `forgive` removed, `/proc` read directly |
| `src/panic.rs` | `panic.rs` | the thread-local stack holds names; the hook writes through the process-wide guard |
| `src/problems.rs` | new | `ProblemList`: a bounded (50), lasting text list of files that crashed a guarded call (`problem-files.txt` in the state folder), matched by `file_key` so an edited file no longer matches |
| `src/lib.rs` | new | `Guard`, `GuardBuilder`, `Call`, `Feature` + `Policy`, `isolate`, `set_global`, bug report, `file_key`, synced-folder check |

`Guard::run` / `isolate` replace the original `Feature::run` + `enter_native`: every guarded call runs
on a worker thread with a 64 MB stack (`DEFAULT_STACK`) under `catch_unwind`, and when it has a key it
is marked in the crash journal while it runs. `Policy::PerCall` (only that call fails) is new and is
what file readers use; `Policy::OffAfterPanic` keeps the original rule (a feature stays off after a
panic, and starts off once after it crashed the process).

## What was removed, and why

* Budgets, the sampler thread, `/proc`/PSI/cgroup readers, quality ladders, `reserve()`: an image
  editor legitimately uses many GB, the readers already have deterministic size caps, and a 1 Hz
  sampler reacts after the fact. `reserve()` was not kept even behind a feature (nothing would use it
  yet); write it again if a shared "pixels in flight" budget is wanted.
* Watched threads (`spawn`, `spawn_watched`, `StallGuard`), breakers, profiles, `doctor()`,
  `describe()`, verdicts/holds: not needed; Norse Vecpixel workers report through their own channels.
* Environment facts and the environment switch of the original library: not needed here.
* The background log writer and queue: crash records are rare and written synchronously.
* The test kit (fake `/proc`, manual clock) and the conformance fixtures: only used by the removed
  parts. The tests that still apply were adapted (`src/tests.rs`, `tests/`).

## Child processes (new here)

`src/child.rs` is an addition made for this program: it runs a command as a child process with a wall-clock time
limit and a resident-memory limit (polled from `/proc`), through `prlimit --core=0 --cpu=...` when
`prlimit` exists, and sorts how it ended (finished, out of time, out of memory, crashed). The
program uses it to run risky file readers out of process (`crates/nvp-ui/src/isolate.rs`,
`docs/ISOLATION.md`).

## Removing it

The program uses it in a few places only: `crates/nvp-app/src/main.rs` (start, panic hook),
`crates/nvp-ui/src/guardio.rs` (the reader wrapper and the start-up check), the call sites of
`guardio::read` in `app.rs`, `smartui.rs`, `rawui.rs`, the crash-import window in `app.rs`, and the
About tab (`aboutui.rs`). Delete this folder, the workspace entries and those call sites (make
`guardio::read` call the closure directly).
