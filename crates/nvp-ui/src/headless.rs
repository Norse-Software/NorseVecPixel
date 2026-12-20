//! Headless mode: the program without a window, for servers, CI and containers.
//!
//! `norsevecpixel --mcp` speaks MCP on standard input and output, `--mcp-socket DIR` on a Unix
//! socket, `--run script.json` runs a list of commands and `--render in out` converts one
//! file. All of them build an ordinary `Ui` (`Ui::headless`) and run agents' calls through the
//! SAME registry, permission groups, allowed folders, undo history and transactions as the
//! windowed program; the only difference is who drives the frame loop. Here it is `Host`: an
//! `egui::Context` that never draws, woken by a condition variable when a call arrives (the
//! context's repaint callback) instead of by a window's repaint. Pictures come from the
//! processor (`nvp_raster::composite_document`), as every agent render already does.
//!
//! `--mcp-stdio` is something else: a bridge from an agent to a program that is ALREADY
//! RUNNING with a window (see `nvp_mcp::bridge`). It is handled in `nvp-app`'s `main` and kept.
//!
//! User documentation: `docs/HEADLESS.md`.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::api::Group;
use crate::app::Ui;

/// The text of `norsevecpixel --help`.
pub const HELP: &str = "\
Norse Vecpixel - a graphics editor.

WINDOW
  norsevecpixel                 start the program
  norsevecpixel FILE            start the program and open FILE
  norsevecpixel --demo          start with a demonstration document
  norsevecpixel --mcp-stdio     bridge for agents to a program that is ALREADY RUNNING with a
                                window (Preferences > Agents must be on)

HEADLESS (no window, no display needed; see docs/HEADLESS.md)
  norsevecpixel --mcp           MCP server on standard input/output; ends when input ends
  norsevecpixel --mcp-socket DIR
                                MCP server on DIR/agent-<pid>.sock (token in .token next to
                                it); runs until stopped
  norsevecpixel --run FILE.json run a JSON list of {\"name\": ..., \"args\": {...}} commands,
                                one JSON line per result on standard output
  norsevecpixel --render IN OUT render IN (any file the program opens) to OUT (PNG, JPEG,
                                WebP, TIFF, SVG, PDF, PSD, OpenRaster, HDR or EXR by its extension)
  norsevecpixel --render-queue FILE.json
                                render the timeline exports listed in FILE (a JSON list of
                                {\"document\": ..., \"format\": ..., \"path\": ...} jobs with
                                the settings of video_export), one JSON line per job; the
                                folders of the documents and outputs are allowed

HEADLESS OPTIONS
  --allow-dir DIR      a folder file commands may use (repeatable; none = no file access;
                       --render allows the folders of IN and OUT itself)
  --groups LIST        permission groups, comma separated: read, edit, view, files, settings,
                       ai (default read,edit,view,files; read is always on)
  --allow-ai           let agents use AI services without a confirmation (adds the ai group);
                       keys come from NORSEVECPIXEL_KEY_<SERVICE> environment variables
  --threads N          processor threads for rendering (0 = all but two, the default)
  --font-dir DIR       also load fonts from DIR (repeatable)
  --no-system-fonts    load only the --font-dir fonts and the fonts that ship
                       with the program (reproducible output)
  --config DIR         use DIR like XDG_CONFIG_HOME: settings, presets, macros and plugins in
                       DIR/norsevecpixel/ (default: a private folder removed at exit; the
                       desktop settings are never read)
  --keep-going         --run: go on after a command fails (the exit code is still 1)
  --job-timeout SECS   give up a background job (a big export, a RAW develop) after SECS
                       seconds, 0 = never (default 14400 = 4 hours, or the
                       NORSEVECPIXEL_JOB_TIMEOUT environment variable)
  --scale S            --render: scale the picture by S (0.01..10)
  --artboard N         --render: only artboard N (1 = the first)
  --range A-B          --render: frames A to B of the timeline (0 = the first) as numbered
                       PNG files OUT_00000.png ... next to OUT (A alone = one frame)

OTHER
  --gpu-info           list the graphics adapters
  --version            print the version
  -h, --help           this text
";

/// What a headless start does.
#[derive(Clone, Debug, PartialEq)]
pub enum Mode {
    /// MCP on standard input and output.
    Stdio,
    /// MCP on a Unix socket in this folder.
    Socket(PathBuf),
    /// Run the commands in a JSON file.
    Run(PathBuf),
    /// Render the timeline exports listed in a JSON file.
    RenderQueue(PathBuf),
    /// Convert one file.
    Render {
        input: PathBuf,
        output: PathBuf,
        scale: Option<f64>,
        artboard: Option<usize>,
        /// Frames of the timeline (first, last) written as a PNG sequence.
        range: Option<(i64, i64)>,
    },
    Help,
}

/// The operator's choices for a headless start (the command line).
#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    pub mode: Mode,
    pub allow_dirs: Vec<PathBuf>,
    /// Permission groups as bits (`Group::bit`); read is always added.
    pub groups: u32,
    pub allow_ai: bool,
    pub threads: Option<u32>,
    pub font_dirs: Vec<PathBuf>,
    pub system_fonts: bool,
    pub config: Option<PathBuf>,
    pub keep_going: bool,
    /// `--job-timeout`: the time limit for background jobs (inner `None` = no limit). Not
    /// given: `NORSEVECPIXEL_JOB_TIMEOUT`, else `HEADLESS_JOB_TIMEOUT`.
    pub job_timeout: Option<Option<Duration>>,
}

/// The groups a headless program has unless told otherwise: looking, changing the document,
/// the (invisible) view state and files in the allowed folders. AI and settings only by flag.
pub const HEADLESS_GROUPS: u32 =
    Group::Read.bit() | Group::Edit.bit() | Group::View.bit() | Group::Files.bit();

impl Options {
    /// Options for a mode with the defaults (tests, and the base of `parse`).
    pub fn new(mode: Mode) -> Self {
        Self {
            mode,
            allow_dirs: Vec::new(),
            groups: HEADLESS_GROUPS,
            allow_ai: false,
            threads: None,
            font_dirs: Vec::new(),
            system_fonts: true,
            config: None,
            keep_going: false,
            job_timeout: None,
        }
    }
}

/// Whether the first argument asks for a headless start (or the help text).
pub fn is_headless_flag(arg: &str) -> bool {
    matches!(
        arg,
        "--mcp" | "--mcp-socket" | "--run" | "--render" | "--render-queue" | "--help" | "-h"
    )
}

/// `A-B` or `A` (frames from 0).
fn parse_range(v: &str) -> Option<(i64, i64)> {
    let (a, b) = v.split_once('-').unwrap_or((v, v));
    let a: i64 = a.trim().parse().ok()?;
    let b: i64 = b.trim().parse().ok()?;
    (0 <= a && a <= b && b <= 10_000_000).then_some((a, b))
}

fn parse_groups(list: &str) -> Result<u32, String> {
    let mut bits = Group::Read.bit();
    for word in list.split(',').map(str::trim).filter(|w| !w.is_empty()) {
        let g = Group::ALL
            .into_iter()
            .find(|g| g.key() == word)
            .ok_or_else(|| {
                format!(
                    "unknown group {word:?} in --groups (known: {})",
                    Group::ALL.map(Group::key).join(", ")
                )
            })?;
        bits |= g.bit();
    }
    Ok(bits)
}

/// An existing folder, made absolute.
fn folder(flag: &str, raw: &str) -> Result<PathBuf, String> {
    let p = Path::new(raw);
    let real = p.canonicalize().map_err(|e| format!("{flag} {raw}: {e}"))?;
    if !real.is_dir() {
        return Err(format!("{flag} {raw}: not a folder"));
    }
    Ok(real)
}

/// Reads the command line (without the program name). Exactly one mode flag is needed.
pub fn parse(args: &[String]) -> Result<Options, String> {
    let mut mode: Option<Mode> = None;
    let mut o = Options::new(Mode::Help);
    let mut groups: Option<String> = None;
    let mut scale = None;
    let mut artboard = None;
    let mut range = None;
    let mut it = args.iter();
    let set_mode = |m: Mode, mode: &mut Option<Mode>| -> Result<(), String> {
        if mode.is_some() {
            return Err("give only one of --mcp, --mcp-socket, --run, --render".into());
        }
        *mode = Some(m);
        Ok(())
    };
    while let Some(a) = it.next() {
        let mut value = |what: &str| -> Result<String, String> {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{a} needs {what}"))
        };
        match a.as_str() {
            "-h" | "--help" => return Ok(Options::new(Mode::Help)),
            "--mcp" => set_mode(Mode::Stdio, &mut mode)?,
            "--mcp-socket" => {
                let d = value("a folder")?;
                std::fs::create_dir_all(&d).map_err(|e| format!("--mcp-socket {d}: {e}"))?;
                set_mode(Mode::Socket(folder("--mcp-socket", &d)?), &mut mode)?;
            }
            "--run" => set_mode(Mode::Run(PathBuf::from(value("a JSON file")?)), &mut mode)?,
            "--render-queue" => set_mode(
                Mode::RenderQueue(PathBuf::from(value("a JSON file")?)),
                &mut mode,
            )?,
            "--render" => {
                let input = PathBuf::from(value("an input file and an output file")?);
                let output = PathBuf::from(value("an output file")?);
                set_mode(
                    Mode::Render {
                        input,
                        output,
                        scale: None,
                        artboard: None,
                        range: None,
                    },
                    &mut mode,
                )?;
            }
            "--allow-dir" => {
                let d = value("a folder")?;
                o.allow_dirs.push(folder("--allow-dir", &d)?);
            }
            "--groups" => groups = Some(value("a list such as read,edit,files")?),
            "--allow-ai" => o.allow_ai = true,
            "--threads" => {
                let v = value("a number")?;
                let n: u32 = v
                    .parse()
                    .ok()
                    .filter(|n| *n <= 1024)
                    .ok_or_else(|| format!("--threads {v}: give a number 0..1024"))?;
                o.threads = Some(n);
            }
            "--font-dir" => {
                let d = value("a folder")?;
                o.font_dirs.push(folder("--font-dir", &d)?);
            }
            "--no-system-fonts" => o.system_fonts = false,
            "--config" => {
                let d = value("a folder")?;
                std::fs::create_dir_all(&d).map_err(|e| format!("--config {d}: {e}"))?;
                o.config = Some(folder("--config", &d)?);
            }
            "--keep-going" => o.keep_going = true,
            "--job-timeout" => {
                let v = value("a number of seconds")?;
                let limit = crate::api::parse_job_timeout(&v)
                    .map_err(|e| format!("--job-timeout {v}: {e}"))?;
                o.job_timeout = Some(limit);
            }
            "--scale" => {
                let v = value("a number")?;
                let s: f64 = v
                    .parse()
                    .ok()
                    .filter(|s: &f64| (0.01..=10.0).contains(s))
                    .ok_or_else(|| format!("--scale {v}: give a number from 0.01 to 10"))?;
                scale = Some(s);
            }
            "--artboard" => {
                let v = value("a number")?;
                let n: usize = v
                    .parse()
                    .ok()
                    .filter(|n| *n >= 1)
                    .ok_or_else(|| format!("--artboard {v}: give 1 for the first artboard"))?;
                artboard = Some(n);
            }
            "--range" => {
                let v = value("frames such as 0-47")?;
                range = Some(parse_range(&v).ok_or_else(|| {
                    format!("--range {v}: give the first and last frame such as 0-47")
                })?);
            }
            other => return Err(format!("unknown flag {other} (see --help)")),
        }
    }
    let mut mode = mode
        .ok_or("give one of --mcp, --mcp-socket, --run, --render, --render-queue (see --help)")?;
    match &mut mode {
        Mode::Render {
            scale: s,
            artboard: b,
            range: r,
            ..
        } => {
            if range.is_some() && (scale.is_some() || artboard.is_some()) {
                return Err("--range writes whole frames: leave out --scale and --artboard".into());
            }
            *s = scale;
            *b = artboard;
            *r = range;
        }
        _ if scale.is_some() || artboard.is_some() || range.is_some() => {
            return Err("--scale, --artboard and --range belong to --render".into());
        }
        _ => {}
    }
    if o.keep_going && !matches!(mode, Mode::Run(_)) {
        return Err("--keep-going belongs to --run".into());
    }
    if let Some(list) = groups {
        o.groups = parse_groups(&list)?;
        if o.groups & Group::Ai.bit() != 0 && !o.allow_ai {
            return Err(
                "the ai group sends data to AI services: the operator must also give --allow-ai"
                    .into(),
            );
        }
    }
    if o.allow_ai {
        o.groups |= Group::Ai.bit();
    }
    o.mode = mode;
    Ok(o)
}

/// The keys of AI services, from `NORSEVECPIXEL_KEY_<SERVICE>` (service id in capitals, other
/// characters as `_`), kept in memory only. Never the keyring: there is no person to unlock it.
fn keys_from_env(read: bool) -> Arc<dyn nvp_ai::KeyStore> {
    let keys = nvp_ai::MemoryKeys::default();
    if read {
        for p in nvp_ai::providers() {
            let id = p.info().id;
            if let Ok(k) = std::env::var(key_variable(id)) {
                let _ = nvp_ai::KeyStore::set(&keys, id, &k);
            }
        }
    }
    Arc::new(keys)
}

/// The environment variable that holds the key of a service.
pub fn key_variable(id: &str) -> String {
    let name: String = id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect();
    format!("NORSEVECPIXEL_KEY_{name}")
}

/// The font files in `dirs` (three levels deep, at most 5000).
fn font_files(dirs: &[PathBuf]) -> Vec<PathBuf> {
    fn walk(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
        let Ok(read) = std::fs::read_dir(dir) else {
            return;
        };
        let mut entries: Vec<_> = read.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            if out.len() >= 5000 {
                return;
            }
            let path = e.path();
            let Ok(kind) = e.file_type() else { continue };
            if kind.is_dir() && depth < 3 {
                walk(&path, depth + 1, out);
            } else if kind.is_file()
                && path.extension().and_then(|x| x.to_str()).is_some_and(|x| {
                    ["ttf", "otf", "ttc", "otc"].contains(&x.to_ascii_lowercase().as_str())
                })
            {
                out.push(path);
            }
        }
    }
    let mut out = Vec::new();
    for d in dirs {
        walk(d, 0, &mut out);
    }
    out
}

fn build_fonts(system: bool, dirs: &[PathBuf]) -> nvp_text::FontLibrary {
    if system {
        let mut lib = nvp_text::FontLibrary::load_system();
        for d in dirs {
            lib.add_font_dir(d);
        }
        lib
    } else {
        // Only the given fonts: they also answer for the generic families.
        let mut lib = nvp_text::FontLibrary::empty();
        for f in font_files(dirs) {
            if let Ok(bytes) = std::fs::read(&f) {
                lib.add_font_data(bytes);
            }
        }
        // The display fonts of the program are always there (templates name them).
        lib.add_display_fonts();
        lib
    }
}

impl Ui {
    /// A `Ui` for headless use: no document (the empty workspace), agents on with the
    /// operator's groups and folders, no recovery or autosave, AI keys from the environment
    /// only, the desktop settings never read (settings only from `--config`). Fonts load on a
    /// thread; the first agent call waits for them.
    pub fn headless(opts: &Options) -> Ui {
        let mut ui = Ui::new();
        ui.start_empty();
        ui.saved_revision = ui.doc.revision();
        if let Some(dir) = &opts.config {
            // `--config DIR` stands for XDG_CONFIG_HOME: the files are in DIR/norsevecpixel/,
            // laid out as in ~/.config, so a desktop configuration can be copied in.
            let own = dir.join("norsevecpixel");
            let file = own.join("settings.txt");
            ui.settings = crate::settings::Settings::load(Some(&file));
            ui.settings_file = Some(file);
            ui.gradient_presets.dir_override = Some(own);
        }
        // The operator decides these, never a settings file.
        ui.settings.agents_enabled = true;
        ui.settings.agents_groups = opts.groups | Group::Read.bit();
        ui.settings.agents_dirs = opts.allow_dirs.clone();
        ui.settings.autosave_minutes = 0;
        ui.settings.font_dirs = opts.font_dirs.clone();
        if let Some(n) = opts.threads {
            ui.settings.cpu_threads = n;
        }
        nvp_raster::set_threads(ui.settings.cpu_threads as usize);
        ui.autosave.dir = None;
        ui.use_portal = false;
        ui.api.headless = true;
        ui.api.ai_auto_send = opts.allow_ai;
        ui.ai_services = crate::aiui::Services {
            keys: keys_from_env(opts.allow_ai),
            net: Arc::new(nvp_ai::Network::new()),
        };
        let fonts = ui.fonts.clone();
        let (system, dirs) = (opts.system_fonts, opts.font_dirs.clone());
        let spawned = std::thread::Builder::new()
            .name("fonts".into())
            .spawn(move || {
                let lib = std::panic::catch_unwind(move || build_fonts(system, &dirs))
                    .unwrap_or_else(|_| nvp_text::FontLibrary::empty());
                let _ = fonts.set(lib);
            });
        if spawned.is_err() {
            let _ = ui
                .fonts
                .set(build_fonts(opts.system_fonts, &opts.font_dirs));
        }
        ui
    }
}

/// Wakes the headless loop: set by the context's repaint callback (an agent's call arrived,
/// or the program asked to look again after a delay).
#[derive(Default)]
struct Waker {
    /// When the loop should run next (`None` = nothing asked).
    due: Mutex<Option<Instant>>,
    cv: Condvar,
}

impl Waker {
    fn wake_after(&self, delay: Duration) {
        let when = Instant::now() + delay;
        if let Ok(mut due) = self.due.lock() {
            *due = Some(due.map_or(when, |d| d.min(when)));
            self.cv.notify_all();
        }
    }

    /// Sleeps until asked (or at most `idle`), then forgets the request.
    fn wait(&self, idle: Duration) {
        let Ok(mut due) = self.due.lock() else {
            return;
        };
        let limit = Instant::now() + idle;
        loop {
            let now = Instant::now();
            let until = due.map_or(limit, |d| d.min(limit));
            if now >= until {
                break;
            }
            match self.cv.wait_timeout(due, until - now) {
                Ok((g, _)) => due = g,
                Err(_) => return,
            }
        }
        *due = None;
    }
}

/// The headless frame loop around a `Ui`.
pub struct Host {
    pub ui: Ui,
    pub ctx: egui::Context,
    waker: Arc<Waker>,
}

impl Host {
    pub fn new(ui: Ui) -> Self {
        let ctx = egui::Context::default();
        let waker = Arc::new(Waker::default());
        let w = waker.clone();
        ctx.set_request_repaint_callback(move |info| w.wake_after(info.delay));
        Self { ui, ctx, waker }
    }

    /// One pass: what a window frame would do, without drawing anything. True while background
    /// work goes on.
    pub fn tick(&mut self) -> bool {
        self.ctx.begin_pass(egui::RawInput::default());
        let busy = self.ui.service_tick(&self.ctx);
        let mut out = self.ctx.end_pass();
        out.textures_delta.clear();
        busy
    }

    /// Runs passes until `stop` says so, sleeping between them until a call arrives.
    pub fn run_until(&mut self, stop: impl Fn() -> bool) {
        loop {
            let busy = self.tick();
            if stop() {
                // One more pass so a transaction the agent left open is undone.
                self.tick();
                return;
            }
            self.waker.wait(if busy {
                Duration::from_millis(50)
            } else {
                Duration::from_secs(1)
            });
        }
    }

    /// Runs passes until the background work started by the last command is done (AI requests
    /// and plugins answer through the tick, not through the command).
    fn settle(&mut self) {
        let started = Instant::now();
        let limit = crate::api::job_timeout();
        while self.tick() && limit.is_none_or(|l| started.elapsed() < l) {
            self.waker.wait(Duration::from_millis(20));
        }
    }
}

/// The result of one command of a script, as a JSON line.
fn step_line(index: usize, name: &str, r: &Result<crate::api::Out, crate::api::ApiError>) -> Value {
    match r {
        Ok(out) => json!({
            "step": index,
            "name": name,
            "ok": true,
            "result": out.value,
            "images": out.images.len(),
        }),
        Err(e) => json!({"step": index, "name": name, "ok": false, "error": e.0}),
    }
}

/// Runs a script (a JSON array of `{"name", "args"}`; `"arguments"` is read too) through the
/// registry, one JSON line per command on `out`. Returns the exit code: 0, or 1 when a command
/// failed (the first failure stops the script unless `keep_going`).
///
/// The file may also use the script language (`crate::script`): variables, `for`, `while`,
/// `if`, expressions in arguments, `print` (written as `{"print": ...}` lines). Calls go through
/// the same agent dispatch as before (the `--groups` decide), each its own step.
pub fn run_script(host: &mut Host, script: &Value, keep_going: bool, out: &mut dyn Write) -> i32 {
    let parsed = match crate::script::Script::from_value(script) {
        Ok(s) => s,
        Err(e) => {
            let _ = writeln!(out, "{}", json!({"ok": false, "error": e}));
            return 1;
        }
    };
    struct RunHost<'a> {
        host: &'a mut Host,
        out: &'a mut dyn Write,
        index: usize,
    }
    impl crate::script::Host for RunHost<'_> {
        fn call(&mut self, name: &str, args: Value) -> Result<Value, String> {
            let r = self.host.ui.api_dispatch_wait(name, args);
            self.host.settle();
            let _ = writeln!(self.out, "{}", step_line(self.index, name, &r));
            let _ = self.out.flush();
            self.index += 1;
            r.map(|o| o.value).map_err(|e| e.0)
        }
        fn print(&mut self, line: &str) {
            let _ = writeln!(self.out, "{}", json!({"print": line}));
        }
    }
    let limits = crate::script::Limits {
        // A headless run is the operator's own batch job: the job time limit applies, not
        // the window's minute.
        time: crate::api::job_timeout().unwrap_or(Duration::from_secs(u64::from(u32::MAX))),
        ..crate::script::Limits::default()
    };
    let mut rh = RunHost {
        host,
        out,
        index: 0,
    };
    let mut run = crate::script::Run::new(&parsed, limits);
    run.keep_going = keep_going;
    match run.resume(&mut rh, None).cloned() {
        Some(crate::script::Outcome::Done) | None => 0,
        Some(crate::script::Outcome::Failed(e)) => {
            // A failure of the script itself; a failed call has written its own line.
            if !run.failed_by_call && run.failed_calls == 0 {
                let _ = writeln!(rh.out, "{}", json!({"ok": false, "error": e}));
            }
            1
        }
        Some(crate::script::Outcome::Stopped) => 1,
    }
}

/// The folders `--render-queue` jobs read from and write to (made absolute; missing ones are
/// left out, the job then fails with its own message).
fn queue_dirs(jobs: &[Value]) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for j in jobs {
        for (key, is_dir) in [("document", false), ("path", false)] {
            let Some(p) = j.get(key).and_then(Value::as_str) else {
                continue;
            };
            let p = Path::new(p);
            let seq = key == "path"
                && j.get("format")
                    .and_then(Value::as_str)
                    .and_then(nvp_video::VideoFormat::parse)
                    .is_some_and(nvp_video::VideoFormat::is_sequence);
            let dir = if seq || is_dir { Some(p) } else { p.parent() };
            if let Some(d) = dir.and_then(|d| d.canonicalize().ok())
                && !dirs.contains(&d)
            {
                dirs.push(d);
            }
        }
    }
    dirs
}

/// `--render-queue`: for every job, `file_open` of its document (when given) and
/// `video_export` with the job's other fields. One JSON line per job; exit code 1 when one
/// failed (the others still run).
pub fn render_queue(host: &mut Host, jobs: &[Value], out: &mut dyn Write) -> i32 {
    let mut code = 0;
    for (i, job) in jobs.iter().enumerate() {
        let r = (|| -> Result<Value, String> {
            let mut args = job
                .as_object()
                .cloned()
                .ok_or("a job must be a JSON object")?;
            if let Some(doc) = args.remove("document") {
                let p = doc.as_str().ok_or("\"document\" must be a path")?;
                let p = Path::new(p)
                    .canonicalize()
                    .map_err(|e| format!("{p}: {e}"))?;
                host.ui
                    .api_dispatch_wait("file_open", json!({"path": p.to_string_lossy()}))
                    .map_err(|e| format!("file_open: {e}"))?;
            }
            if let Some(p) = args.get("path").and_then(Value::as_str) {
                let pp = Path::new(p);
                let abs = match (pp.parent(), pp.file_name()) {
                    (Some(d), Some(n)) if !d.as_os_str().is_empty() && !pp.is_dir() => {
                        d.canonicalize().map(|d| d.join(n))
                    }
                    _ => pp.canonicalize(),
                }
                .map_err(|e| format!("{p}: {e}"))?;
                args.insert("path".into(), json!(abs.to_string_lossy()));
            }
            host.ui
                .api_dispatch_wait("video_export", Value::Object(args))
                .map(|o| o.value)
                .map_err(|e| format!("video_export: {e}"))
        })();
        host.settle();
        let line = match r {
            Ok(v) => json!({"job": i, "ok": true, "result": v}),
            Err(e) => {
                code = 1;
                json!({"job": i, "ok": false, "error": e})
            }
        };
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    }
    code
}

/// `--render`: open, optionally cut to an artboard and scale, export. Every step is a registry
/// command, as an agent would call it.
fn render(
    host: &mut Host,
    input: &Path,
    output: &Path,
    scale: Option<f64>,
    artboard: Option<usize>,
) -> Result<Value, String> {
    let call = |host: &mut Host, name: &str, args: Value| -> Result<Value, String> {
        host.ui
            .api_dispatch_wait(name, args)
            .map(|o| o.value)
            .map_err(|e| format!("{name}: {e}"))
    };
    let input = input
        .canonicalize()
        .map_err(|e| format!("{}: {e}", input.display()))?;
    call(host, "file_open", json!({"path": input.to_string_lossy()}))?;
    if let Some(n) = artboard {
        let doc = call(host, "doc_get", json!({}))?;
        let pages = doc["pages"].as_array().cloned().unwrap_or_default();
        let page = pages.get(n - 1).ok_or_else(|| {
            format!(
                "--artboard {n}: the document has {} artboard(s)",
                pages.len()
            )
        })?;
        call(host, "doc_crop", json!({"rect": page["rect"]}))?;
    }
    if let Some(s) = scale.filter(|s| (s - 1.0).abs() > 1e-9) {
        call(host, "doc_resize", json!({"percent": s * 100.0}))?;
    }
    let out = call(
        host,
        "file_export",
        json!({"path": output.to_string_lossy(), "overwrite": true}),
    )?;
    let size = call(host, "doc_get", json!({}))?["canvas"].clone();
    Ok(
        json!({"ok": true, "output": output.to_string_lossy(), "size": size, "notes": out.get("notes")}),
    )
}

/// `--render IN OUT --range A-B`: open, then write frames A..B as `OUT-stem_NNNNN.png` next
/// to OUT through the same command an agent calls.
fn render_frames(
    host: &mut Host,
    input: &Path,
    output: &Path,
    (first, last): (i64, i64),
) -> Result<Value, String> {
    let input = input
        .canonicalize()
        .map_err(|e| format!("{}: {e}", input.display()))?;
    let call = |host: &mut Host, name: &str, args: Value| -> Result<Value, String> {
        host.ui
            .api_dispatch_wait(name, args)
            .map(|o| o.value)
            .map_err(|e| format!("{name}: {e}"))
    };
    call(host, "file_open", json!({"path": input.to_string_lossy()}))?;
    let dir = output.parent().unwrap_or(Path::new("."));
    let stem = output
        .file_stem()
        .map_or_else(|| "frame".into(), |s| s.to_string_lossy().into_owned());
    call(
        host,
        "anim_export_frames",
        json!({
            "folder": dir.to_string_lossy(),
            "stem": stem,
            "first": first,
            "last": last,
        }),
    )
}

/// The private configuration folder of a run without `--config`: a NEW folder of mode 0700
/// (never one somebody else made first at a guessable name, which could hold their settings or
/// plugins), removed with everything in it when the run ends.
fn session_config() -> std::io::Result<nvp_guard::child::Scratch> {
    nvp_guard::child::Scratch::new("norsevecpixel-headless")
}

/// Points the program's configuration folder (presets, macros, patterns, plugins: everything
/// that reads `XDG_CONFIG_HOME`) at `dir`, so a headless run never reads or writes the desktop
/// settings of the user who started it.
#[allow(unsafe_code)]
fn use_config_dir(dir: &Path) {
    // SAFETY: called first thing in `main`, before any thread of this program exists, so no
    // other thread can read the environment while it changes (the reason set_var is unsafe).
    unsafe {
        std::env::set_var("XDG_CONFIG_HOME", dir);
    }
}

/// Entry point of every headless mode (`args` without the program name). Returns the exit
/// code: 0 done, 1 a command or render failed, 2 a usage error.
pub fn main(args: &[String]) -> i32 {
    let opts = match parse(args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("norsevecpixel: {e}");
            return 2;
        }
    };
    if opts.mode == Mode::Help {
        print!("{HELP}");
        return 0;
    }
    let private = match opts.config.is_none().then(session_config).transpose() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("norsevecpixel: cannot make a private settings folder: {e}");
            return 1;
        }
    };
    let config = opts
        .config
        .clone()
        .or_else(|| private.as_ref().map(|s| s.path().to_path_buf()));
    if let Some(dir) = &config {
        let _ = std::fs::create_dir_all(dir);
        use_config_dir(dir);
    }
    // The private folder is removed when `private` is dropped, after the run.
    let code = run(opts);
    drop(private);
    code
}

/// The time limit for background jobs of a headless program: `--job-timeout`, else the
/// environment variable, else `HEADLESS_JOB_TIMEOUT`.
pub fn job_limit(opts: &Options, env: Option<&str>) -> Option<Duration> {
    if let Some(l) = opts.job_timeout {
        return l;
    }
    match env.map(crate::api::parse_job_timeout) {
        Some(Ok(l)) => l,
        Some(Err(e)) => {
            eprintln!("norsevecpixel: {}: {e}", crate::api::JOB_TIMEOUT_VAR);
            Some(crate::api::HEADLESS_JOB_TIMEOUT)
        }
        None => Some(crate::api::HEADLESS_JOB_TIMEOUT),
    }
}

fn run(mut opts: Options) -> i32 {
    let env = std::env::var(crate::api::JOB_TIMEOUT_VAR).ok();
    crate::api::set_job_timeout(job_limit(&opts, env.as_deref()));
    match opts.mode.clone() {
        Mode::Help => 0,
        Mode::Stdio => {
            let mut host = Host::new(Ui::headless(&opts));
            let ended = host.ui.api_attach_stream(
                &host.ctx.clone(),
                std::io::BufReader::new(std::io::stdin()),
                std::io::stdout(),
            );
            host.run_until(|| ended.load(Ordering::Relaxed));
            0
        }
        Mode::Socket(dir) => {
            let mut host = Host::new(Ui::headless(&opts));
            host.ui.api.socket_dir = Some(dir);
            host.tick();
            match host.ui.api.socket() {
                Some(s) => eprintln!("norsevecpixel: listening on {}", s.display()),
                None => {
                    eprintln!(
                        "norsevecpixel: {}",
                        host.ui.api.error.clone().unwrap_or_default()
                    );
                    return 1;
                }
            }
            host.run_until(|| false);
            0
        }
        Mode::Run(path) => {
            let script = match std::fs::read_to_string(&path)
                .map_err(|e| e.to_string())
                .and_then(|t| serde_json::from_str::<Value>(&t).map_err(|e| e.to_string()))
            {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("norsevecpixel --run {}: {e}", path.display());
                    return 2;
                }
            };
            let mut host = Host::new(Ui::headless(&opts));
            let stdout = std::io::stdout();
            let mut lock = stdout.lock();
            run_script(&mut host, &script, opts.keep_going, &mut lock)
        }
        Mode::RenderQueue(path) => {
            let jobs = match std::fs::read_to_string(&path)
                .map_err(|e| e.to_string())
                .and_then(|t| serde_json::from_str::<Value>(&t).map_err(|e| e.to_string()))
            {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("norsevecpixel --render-queue {}: {e}", path.display());
                    return 2;
                }
            };
            let jobs = jobs.get("jobs").cloned().unwrap_or(jobs);
            let Some(list) = jobs.as_array() else {
                eprintln!("norsevecpixel --render-queue: the file must hold a JSON list of jobs");
                return 2;
            };
            opts.allow_dirs.extend(queue_dirs(list));
            opts.groups |= Group::Read.bit() | Group::Edit.bit() | Group::Files.bit();
            let mut host = Host::new(Ui::headless(&opts));
            let stdout = std::io::stdout();
            let mut lock = stdout.lock();
            render_queue(&mut host, list, &mut lock)
        }
        Mode::Render {
            input,
            output,
            scale,
            artboard,
            range,
        } => {
            // The folders of the two files are allowed, nothing else is needed.
            let mut dirs = Vec::new();
            for f in [&input, &output] {
                let dir = f
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or(Path::new("."));
                match dir.canonicalize() {
                    Ok(d) => dirs.push(d),
                    Err(e) => {
                        eprintln!("norsevecpixel --render: {}: {e}", dir.display());
                        return 2;
                    }
                }
            }
            let output = match output.file_name() {
                Some(name) => dirs[1].join(name),
                None => {
                    eprintln!("norsevecpixel --render: the output needs a file name");
                    return 2;
                }
            };
            opts.allow_dirs.extend(dirs);
            opts.groups = Group::Read.bit() | Group::Edit.bit() | Group::Files.bit();
            let mut host = Host::new(Ui::headless(&opts));
            let done = match range {
                Some(r) => render_frames(&mut host, &input, &output, r),
                None => render(&mut host, &input, &output, scale, artboard),
            };
            match done {
                Ok(v) => {
                    println!("{v}");
                    0
                }
                Err(e) => {
                    eprintln!("norsevecpixel --render: {e}");
                    1
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn the_private_settings_folder_is_new_private_and_never_one_made_before() {
        use std::os::unix::fs::PermissionsExt;
        // Someone made the old, guessable folder first and put settings in it.
        let planted =
            std::env::temp_dir().join(format!("norsevecpixel-headless-{}", std::process::id()));
        std::fs::create_dir_all(planted.join("norsevecpixel")).unwrap();
        std::fs::write(planted.join("norsevecpixel/settings.txt"), "agents=1").unwrap();
        let s = session_config().unwrap();
        assert_ne!(s.path(), planted.as_path());
        let mode = std::fs::metadata(s.path()).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
        assert_eq!(std::fs::read_dir(s.path()).unwrap().count(), 0, "empty");
        let path = s.path().to_path_buf();
        drop(s);
        assert!(!path.exists(), "removed after the run");
        let _ = std::fs::remove_dir_all(&planted);
    }

    #[test]
    fn the_command_line_is_read_and_mistakes_are_explained() {
        let tmp = std::env::temp_dir();
        let t = tmp.to_string_lossy();
        let o = parse(&args(&format!("--mcp --allow-dir {t} --threads 2"))).unwrap();
        assert_eq!(o.mode, Mode::Stdio);
        assert_eq!(o.allow_dirs, vec![tmp.canonicalize().unwrap()]);
        assert_eq!(o.threads, Some(2));
        assert_eq!(o.groups, HEADLESS_GROUPS, "default groups");
        let o = parse(&args("--run x.json --groups read --keep-going")).unwrap();
        assert_eq!(o.mode, Mode::Run(PathBuf::from("x.json")));
        assert_eq!(o.groups, Group::Read.bit());
        assert!(o.keep_going);
        let o = parse(&args("--mcp --allow-ai")).unwrap();
        assert!(o.groups & Group::Ai.bit() != 0);
        let o = parse(&args("--render a.nvp b.png --scale 2 --artboard 3")).unwrap();
        assert_eq!(
            o.mode,
            Mode::Render {
                input: "a.nvp".into(),
                output: "b.png".into(),
                scale: Some(2.0),
                artboard: Some(3),
                range: None,
            }
        );
        let o = parse(&args("--render a.nvp out/f.png --range 3-9")).unwrap();
        assert!(matches!(
            o.mode,
            Mode::Render {
                range: Some((3, 9)),
                ..
            }
        ));
        let o = parse(&args("--render a.nvp f.png --range 4")).unwrap();
        assert!(matches!(
            o.mode,
            Mode::Render {
                range: Some((4, 4)),
                ..
            }
        ));
        assert_eq!(parse(&args("--help")).unwrap().mode, Mode::Help);
        for (bad, says) in [
            ("", "give one of"),
            ("--mcp --run x", "only one"),
            ("--mcp --groups read,ai", "--allow-ai"),
            ("--mcp --groups paint", "unknown group"),
            ("--mcp --allow-dir /no/such/folder/here", "--allow-dir"),
            ("--mcp --threads lots", "--threads"),
            ("--mcp --scale 2", "--render"),
            ("--mcp --keep-going", "--run"),
            ("--render a.nvp", "output"),
            ("--render a b --scale 99", "0.01"),
            ("--render a b --range 9-3", "--range"),
            ("--render a b --range 1-2 --scale 2", "whole frames"),
            ("--mcp --range 1-2", "--render"),
            ("--mcp --frobnicate", "unknown flag"),
        ] {
            let e = parse(&args(bad)).unwrap_err();
            assert!(e.contains(says), "{bad}: {e}");
        }
        assert!(HELP.contains("--mcp-stdio") && HELP.contains("--allow-dir"));
        assert_eq!(key_variable("openai"), "NORSEVECPIXEL_KEY_OPENAI");
        assert_eq!(key_variable("plugin.x-y"), "NORSEVECPIXEL_KEY_PLUGIN_X_Y");
    }

    #[test]
    fn the_job_time_limit_comes_from_the_flag_then_the_environment_then_the_default() {
        let o = parse(&args("--run x.json --job-timeout 9000")).unwrap();
        assert_eq!(o.job_timeout, Some(Some(Duration::from_secs(9000))));
        assert_eq!(job_limit(&o, Some("60")), Some(Duration::from_secs(9000)));
        let o = parse(&args("--mcp --job-timeout 0")).unwrap();
        assert_eq!(job_limit(&o, None), None, "0 = no limit");
        let o = parse(&args("--mcp")).unwrap();
        assert_eq!(o.job_timeout, None);
        assert_eq!(job_limit(&o, Some("120")), Some(Duration::from_secs(120)));
        assert_eq!(job_limit(&o, None), Some(crate::api::HEADLESS_JOB_TIMEOUT));
        assert_eq!(
            job_limit(&o, Some("soon")),
            Some(crate::api::HEADLESS_JOB_TIMEOUT),
            "a bad variable keeps the default"
        );
        assert!(crate::api::HEADLESS_JOB_TIMEOUT > crate::api::JOB_TIMEOUT);
        let e = parse(&args("--run x.json --job-timeout an-hour")).unwrap_err();
        assert!(e.contains("--job-timeout") && e.contains("seconds"), "{e}");
        assert!(HELP.contains("--job-timeout"));
    }

    fn test_fonts() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../nvp-text/tests/fonts")
    }

    fn headless_ui(dir: &Path) -> Ui {
        let mut o = Options::new(Mode::Stdio);
        o.allow_dirs = vec![dir.canonicalize().unwrap()];
        o.system_fonts = false;
        o.font_dirs = vec![test_fonts()];
        Ui::headless(&o)
    }

    #[test]
    fn a_script_runs_through_the_registry_and_stops_at_the_first_error() {
        let dir = std::env::temp_dir().join(format!("nvp-headless-run-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let png = dir.join("out.png");
        let mut host = Host::new(headless_ui(&dir));
        let script = json!([
            {"name": "doc_new", "args": {"width": 40, "height": 30}},
            {"name": "shape_add", "args": {"kind": "ellipse", "rect": [5, 5, 30, 20], "fill": "#ff0000"}},
            {"name": "text_add", "arguments": {"text": "Hi", "x": 2, "y": 2, "font": "DejaVu Sans", "size": 10}},
            {"name": "file_export", "args": {"path": png.to_string_lossy()}},
            {"name": "render_screenshot", "args": {}},
            {"name": "layer_add_pixel", "args": {}},
        ]);
        let mut out = Vec::new();
        let code = run_script(&mut host, &script, false, &mut out);
        let lines: Vec<Value> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(code, 1);
        assert_eq!(lines.len(), 5, "stops at the screenshot: {lines:?}");
        assert!(lines[..4].iter().all(|l| l["ok"] == true), "{lines:?}");
        assert!(png.exists());
        assert!(
            lines[4]["error"]
                .as_str()
                .unwrap()
                .contains("render_document")
        );
        // With --keep-going the rest runs too.
        let mut out = Vec::new();
        let code = run_script(&mut host, &script, true, &mut out);
        assert_eq!(code, 1);
        assert_eq!(String::from_utf8(out).unwrap().lines().count(), 6);
        // A script that is not a list.
        let mut out = Vec::new();
        assert_eq!(
            run_script(&mut host, &json!({"name": "x"}), false, &mut out),
            1
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn render_converts_a_saved_document_and_cuts_an_artboard() {
        let dir = std::env::temp_dir().join(format!("nvp-headless-render-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let nvp = dir.join("in.nvp");
        let mut host = Host::new(headless_ui(&dir));
        let script = json!([
            {"name": "doc_new", "args": {"width": 100, "height": 80}},
            {"name": "artboard_add", "args": {"width": 50, "height": 40}},
            {"name": "artboard_add", "args": {"width": 30, "height": 20}},
            {"name": "file_save", "args": {"path": nvp.to_string_lossy()}},
        ]);
        let mut sink = Vec::new();
        assert_eq!(
            run_script(&mut host, &script, false, &mut sink),
            0,
            "{}",
            String::from_utf8_lossy(&sink)
        );
        let mut host = Host::new(headless_ui(&dir));
        let out = dir.join("page2.png");
        let v = render(&mut host, &nvp, &out, Some(2.0), Some(2)).unwrap();
        // The first artboard_add makes the canvas artboard 1, so artboard 2 is the 50 x 40 one.
        assert_eq!(v["size"], json!([100, 80]), "{v}");
        let img = nvp_io::read_image(&out).unwrap();
        assert_eq!((img.width, img.height), (100, 80));
        let e = render(&mut host, &nvp, &out, None, Some(9)).unwrap_err();
        assert!(e.contains("artboard"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `--render IN OUT --range A-B`: an animation saved by one run is written as frames by
    /// another, the same bytes as the window's frame export makes.
    #[test]
    fn a_render_queue_file_exports_every_job_with_its_sound_and_reports_each() {
        let dir = std::env::temp_dir().join(format!("nvp-headless-queue-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("seq")).unwrap();
        let dir = dir.canonicalize().unwrap();
        let nvp = dir.join("clip.nvp");
        let wav = dir.join("tone.wav");
        let tone: Vec<f32> = (0..9600)
            .map(|i| ((i / 2) as f32 * 0.06).sin() * 0.4)
            .collect();
        std::fs::write(&wav, nvp_io::audio::encode_wav16(&tone, 2, 48_000)).unwrap();
        let mut host = Host::new(headless_ui(&dir));
        let script = json!([
            {"name": "doc_new", "args": {"width": 64, "height": 32, "background": "white"}},
            {"name": "layer_add_pixel", "args": {"name": "Dot"}},
            {"name": "paint_fill_rect", "args": {"layer": "Dot", "rect": [2, 2, 8, 8], "color": "#ff0000"}},
            {"name": "anim_setup_set", "args": {"fps": 10, "duration": 0.6}},
            {"name": "anim_set", "args": {"layer": "Dot", "prop": "position", "keys": [0, 0, 0, 5, 40, 10]}},
            {"name": "audio_add", "args": {"path": wav.to_string_lossy(), "frame": 1, "gain_db": -3}},
            {"name": "video_export", "args": {"format": "gif", "path": dir.join("by-name.gif").to_string_lossy()}},
            {"name": "file_save", "args": {"path": nvp.to_string_lossy()}},
        ]);
        let mut sink = Vec::new();
        assert_eq!(
            run_script(&mut host, &script, false, &mut sink),
            0,
            "{}",
            String::from_utf8_lossy(&sink)
        );
        assert!(dir.join("by-name.gif").is_file());
        let jobs = json!([
            {"document": nvp.to_string_lossy(), "format": "mkv-av1", "path": dir.join("clip.mkv").to_string_lossy()},
            {"document": nvp.to_string_lossy(), "format": "png-seq", "path": dir.join("seq").to_string_lossy(), "first": 1, "last": 3},
            {"document": nvp.to_string_lossy(), "format": "gif", "path": "/no/such/folder/x.gif"},
        ]);
        let list = jobs.as_array().unwrap().clone();
        let mut opts = Options::new(Mode::RenderQueue(dir.join("jobs.json")));
        opts.allow_dirs = queue_dirs(&list);
        assert!(opts.allow_dirs.contains(&dir) && opts.allow_dirs.contains(&dir.join("seq")));
        let mut host = Host::new(Ui::headless(&opts));
        let mut out = Vec::new();
        assert_eq!(
            render_queue(&mut host, &list, &mut out),
            1,
            "the third job fails"
        );
        let lines: Vec<Value> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0]["ok"], true, "{}", lines[0]);
        assert_eq!(lines[0]["result"]["frames"], 6);
        assert_eq!(lines[1]["ok"], true, "{}", lines[1]);
        assert_eq!(lines[2]["ok"], false);
        // Matroska holds the sound; a sequence gets it as a .wav beside the frames.
        let mkv = std::fs::read(dir.join("clip.mkv")).unwrap();
        assert!(mkv.windows(13).any(|w| w == b"A_PCM/INT/LIT"));
        let mut names: Vec<String> = std::fs::read_dir(dir.join("seq"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names.len(), 4, "{names:?}");
        assert!(names.iter().any(|n| n.ends_with(".wav")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn render_writes_a_range_of_frames_of_a_saved_animation() {
        let dir = std::env::temp_dir().join(format!("nvp-headless-range-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dir = dir.canonicalize().unwrap();
        let nvp = dir.join("glide.nvp");
        let mut host = Host::new(headless_ui(&dir));
        let script = json!([
            {"name": "doc_new", "args": {"width": 40, "height": 20, "background": "transparent"}},
            {"name": "layer_add_pixel", "args": {"name": "Logo"}},
            {"name": "paint_fill_rect", "args": {"layer": "Logo", "rect": [2, 2, 6, 6], "color": "#ff0000"}},
            {"name": "anim_setup_set", "args": {"fps": 10, "duration": 1}},
            {"name": "anim_set", "args": {"layer": "Logo", "prop": "position", "keys": [0, 5, 5, 4, 33, 13], "ease": "easy_ease"}},
            {"name": "anim_set", "args": {"layer": "Logo", "prop": "opacity", "keys": [0, 0, 4, 1]}},
            {"name": "file_save", "args": {"path": nvp.to_string_lossy()}},
        ]);
        let mut sink = Vec::new();
        assert_eq!(
            run_script(&mut host, &script, false, &mut sink),
            0,
            "{}",
            String::from_utf8_lossy(&sink)
        );
        let mut host = Host::new(headless_ui(&dir));
        let v = render_frames(&mut host, &nvp, &dir.join("glide.png"), (1, 4)).unwrap();
        assert_eq!(v["count"], 4, "{v}");
        let again = dir.join("again");
        std::fs::create_dir_all(&again).unwrap();
        let doc = nvp_io::nvp::load(&nvp).unwrap();
        crate::animui::export_png_sequence(
            &doc,
            &again,
            "glide",
            crate::animui::ExportRange { first: 1, last: 4 },
            &|| false,
            &|_, _| {},
        )
        .unwrap();
        for f in 1..=4 {
            let name = crate::animui::frame_file_name("glide", f);
            assert_eq!(
                std::fs::read(dir.join(&name)).unwrap(),
                std::fs::read(again.join(&name)).unwrap(),
                "{name}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_waker_sleeps_until_asked() {
        let w = Arc::new(Waker::default());
        let t = Instant::now();
        w.wait(Duration::from_millis(30));
        assert!(t.elapsed() >= Duration::from_millis(25), "idle wait");
        let w2 = w.clone();
        let h = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            w2.wake_after(Duration::ZERO);
        });
        let t = Instant::now();
        w.wait(Duration::from_secs(10));
        assert!(t.elapsed() < Duration::from_secs(5), "woken early");
        h.join().unwrap();
    }
}
