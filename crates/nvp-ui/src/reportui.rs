//! Help > Report a Problem… and Help > Request a Feature…: one window that shows, in an editable
//! text box, exactly what a report holds, so the person can read and change it before copying it
//! into an issue on GitHub.
//!
//! Nothing is sent from the program and nothing goes over the network. The text is made by the
//! pure function `report_text` from a `SystemInfo`: the version, the build date, the operating
//! system, the kernel, the desktop and window system, the graphics adapter, the interface scale and
//! whether the program runs from an AppImage. It never holds paths, file names, the user name,
//! the computer's name, document contents or keys: every value is cleaned (`clean`) and the home
//! folder, the user name and the host name are hidden wherever they turn up.
//!
//! "Open GitHub page" is the only thing that starts another program, and only on a click: it hands
//! the FIXED address of the issue page (no query, no system information in it) to `xdg-open` on a
//! worker thread and gives up after five seconds. The address is always shown as text that can be
//! copied, so the page can be opened by hand when that fails.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::app::Ui;
use crate::theme::Named;

/// The page where a new issue is started (bug report or feature request templates).
pub const ISSUES_URL: &str = "https://github.com/Norse-Software/NorseVecPixel/issues/new/choose";

/// The longest value kept in a report line (in characters).
pub const MAX_VALUE: usize = 120;

/// How long `xdg-open` may take before the program stops waiting for it.
#[cfg_attr(test, allow(dead_code))]
pub const OPEN_TIMEOUT: Duration = Duration::from_secs(5);

/// What the report is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReportKind {
    Problem,
    Feature,
}

impl ReportKind {
    pub fn title(self) -> &'static str {
        match self {
            ReportKind::Problem => "Report a Problem",
            ReportKind::Feature => "Request a Feature",
        }
    }
}

/// The graphics adapter the program draws with (from wgpu's adapter information).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GpuInfo {
    pub name: String,
    pub driver: String,
    pub driver_info: String,
    pub backend: String,
}

impl GpuInfo {
    pub fn of(info: &eframe::egui_wgpu::wgpu::AdapterInfo) -> Self {
        Self {
            name: info.name.clone(),
            driver: info.driver.clone(),
            driver_info: info.driver_info.clone(),
            backend: format!("{:?}", info.backend),
        }
    }
}

/// The facts a report is made from. `private` holds the words that must never show (home
/// folder, user name, host name); they are only used to hide those words.
#[derive(Clone, Debug, Default)]
pub struct SystemInfo {
    pub version: String,
    pub build_date: Option<String>,
    pub os: Option<String>,
    pub kernel: Option<String>,
    pub desktop: Option<String>,
    pub session: Option<String>,
    pub window_system: Option<String>,
    pub gpu: GpuInfo,
    pub scale: Option<f32>,
    pub appimage: bool,
    pub private: Vec<String>,
}

/// Which window system the program started on (0 unknown, 1 Wayland, 2 X11).
static WINDOW_SYSTEM: AtomicU8 = AtomicU8::new(0);

/// Notes the window system the window was opened on (called by the start-up code).
pub fn note_window_system(wayland: bool) {
    WINDOW_SYSTEM.store(if wayland { 1 } else { 2 }, Ordering::Relaxed);
}

fn window_system() -> Option<String> {
    match WINDOW_SYSTEM.load(Ordering::Relaxed) {
        1 => Some("Wayland".into()),
        2 => Some("X11".into()),
        _ => None,
    }
}

/// The value of `key` in an os-release file (quotes removed).
fn os_release_value(text: &str, key: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let (k, v) = l.split_once('=')?;
        (k.trim() == key).then(|| v.trim().trim_matches(|c| c == '"' || c == '\'').to_string())
    })
}

/// A day count since 1970-01-01 as `YYYY-MM-DD` (proleptic Gregorian calendar).
pub fn date_of_day(days: i64) -> String {
    // Civil-from-days (Howard Hinnant's public-domain algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

impl SystemInfo {
    /// Gathers the facts through `env` (environment variables) and `read` (small system files),
    /// so tests can hand in their own values. The graphics adapter and the scale are set by the
    /// caller.
    pub fn gather(
        env: &dyn Fn(&str) -> Option<String>,
        read: &dyn Fn(&str) -> Option<String>,
    ) -> Self {
        let set = |k: &str| env(k).filter(|v| !v.trim().is_empty());
        let os = ["/etc/os-release", "/usr/lib/os-release"]
            .iter()
            .find_map(|f| read(f))
            .and_then(|t| {
                os_release_value(&t, "PRETTY_NAME").or_else(|| os_release_value(&t, "NAME"))
            });
        let mut private = Vec::new();
        for k in ["HOME", "USER", "LOGNAME", "USERNAME", "HOSTNAME"] {
            if let Some(v) = set(k) {
                let v = v.trim().trim_end_matches('/').to_string();
                // The last part of the home folder is usually the user name.
                if let Some(last) = v.rsplit('/').next() {
                    private.push(last.to_string());
                }
                private.push(v);
            }
        }
        for f in ["/etc/hostname", "/proc/sys/kernel/hostname"] {
            if let Some(h) = read(f) {
                private.push(h.trim().to_string());
            }
        }
        private.retain(|p| p.chars().count() >= 2);
        private.sort();
        private.dedup();
        Self {
            version: env!("CARGO_PKG_VERSION").to_string(),
            build_date: nvp_update::remind::build_day().map(date_of_day),
            os,
            kernel: read("/proc/sys/kernel/osrelease").map(|k| k.trim().to_string()),
            desktop: set("XDG_CURRENT_DESKTOP"),
            session: set("XDG_SESSION_TYPE"),
            window_system: window_system(),
            gpu: GpuInfo::default(),
            scale: None,
            // Only whether it is set: the variable holds the AppImage's path.
            appimage: set("APPIMAGE").is_some(),
            private,
        }
    }

    /// The facts of this machine and run.
    pub fn current() -> Self {
        Self::gather(&|k| std::env::var(k).ok(), &|f| {
            use std::io::Read;
            let mut s = String::new();
            std::fs::File::open(f)
                .ok()?
                .take(64 * 1024)
                .read_to_string(&mut s)
                .ok()?;
            Some(s)
        })
    }
}

/// Replaces every occurrence of `word` in `s` by `[hidden]`, ignoring case.
fn hide(s: &str, word: &str) -> String {
    let low = |c: char| c.to_lowercase().next().unwrap_or(c);
    let w: Vec<char> = word.chars().map(low).collect();
    let chars: Vec<char> = s.chars().collect();
    if w.is_empty() || chars.len() < w.len() {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        if i + w.len() <= chars.len()
            && chars[i..i + w.len()]
                .iter()
                .map(|c| low(*c))
                .eq(w.iter().copied())
        {
            out.push_str("[hidden]");
            i += w.len();
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

/// A value made safe for a report line: control characters become spaces, white space is
/// collapsed, anything that looks like a path is replaced, the private words are hidden, and
/// the result is cut to `MAX_VALUE` characters.
pub fn clean(value: &str, private: &[String]) -> String {
    let flat: String = value
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .filter(|c| !matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}'))
        .collect();
    let words: Vec<String> = flat
        .split_whitespace()
        .map(|w| {
            if w.contains('/') || w.contains('\\') || w.starts_with('~') {
                "[path]".to_string()
            } else {
                w.to_string()
            }
        })
        .collect();
    let mut s = words.join(" ");
    // Longest first, so a home folder is hidden before the user name inside it.
    let mut hidden: Vec<&String> = private.iter().filter(|p| p.chars().count() >= 2).collect();
    hidden.sort_by_key(|p| std::cmp::Reverse(p.chars().count()));
    for p in hidden {
        s = hide(&s, p);
    }
    if s.chars().count() > MAX_VALUE {
        s = s.chars().take(MAX_VALUE - 3).collect::<String>() + "...";
    }
    s
}

/// The report text for `kind`: a line to replace with the person's own words, then the facts.
pub fn report_text(info: &SystemInfo, kind: ReportKind) -> String {
    let p = &info.private;
    let val = |v: &Option<String>| {
        v.as_deref()
            .map(|s| clean(s, p))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "unknown".into())
    };
    let mut out = String::new();
    match kind {
        ReportKind::Problem => {
            out.push_str("Problem report for Norse Vecpixel\n\n");
            out.push_str(
                "What happened:\n(describe the problem)\n\nWhat I expected:\n\nSteps to reproduce:\n1.\n2.\n3.\n\n",
            );
        }
        ReportKind::Feature => {
            out.push_str("Feature request for Norse Vecpixel\n\n");
            out.push_str(
                "What I want to do (the goal or the problem):\n\nWhy it matters:\n\nAlternatives I tried:\n\n",
            );
        }
    }
    out.push_str("System\n");
    out.push_str(&format!("- Version: {}\n", clean(&info.version, p)));
    out.push_str(&format!("- Build date: {}\n", val(&info.build_date)));
    out.push_str(&format!("- Operating system: {}\n", val(&info.os)));
    if kind == ReportKind::Problem {
        out.push_str(&format!("- Kernel: {}\n", val(&info.kernel)));
    }
    out.push_str(&format!("- Desktop: {}\n", val(&info.desktop)));
    out.push_str(&format!(
        "- Session: {} (window: {})\n",
        val(&info.session),
        val(&info.window_system)
    ));
    if kind == ReportKind::Problem {
        let g = &info.gpu;
        let opt = |s: &str| (!s.trim().is_empty()).then(|| s.to_string());
        let mut driver = val(&opt(&g.driver));
        let extra = clean(&g.driver_info, p);
        if !extra.is_empty() {
            driver = format!("{driver} ({extra})");
        }
        out.push_str(&format!("- GPU: {}\n", val(&opt(&g.name))));
        out.push_str(&format!("- GPU driver: {driver}\n"));
        out.push_str(&format!("- Graphics backend: {}\n", val(&opt(&g.backend))));
        let scale = info
            .scale
            .filter(|s| s.is_finite() && *s > 0.0 && *s < 100.0)
            .map_or_else(|| "unknown".into(), |s| format!("{s:.2}"));
        out.push_str(&format!("- Interface scale: {scale}\n"));
        out.push_str(&format!(
            "- Runs as AppImage: {}\n",
            if info.appimage { "yes" } else { "no" }
        ));
    }
    out
}

/// What opening the browser came to.
type OpenSlot = Arc<Mutex<Option<Result<(), String>>>>;

/// Starts `xdg-open` with the fixed issue page and waits up to `OPEN_TIMEOUT` for it.
#[cfg_attr(test, allow(dead_code))]
pub fn open_with_xdg(url: &str) -> Result<(), String> {
    use std::process::{Command, Stdio};
    let mut child = Command::new("xdg-open")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("xdg-open could not be started: {e}"))?;
    let start = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => return Err(format!("xdg-open failed ({status})")),
            Ok(None) if start.elapsed() >= OPEN_TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("xdg-open did not answer within 5 seconds".into());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => return Err(format!("xdg-open: {e}")),
        }
    }
}

#[cfg(not(test))]
fn default_opener(url: &str) -> Result<(), String> {
    open_with_xdg(url)
}

/// Tests never start a browser.
#[cfg(test)]
fn default_opener(_url: &str) -> Result<(), String> {
    Err("no browser in tests".into())
}

/// The window's state, kept in `Ui::report`.
pub struct State {
    pub open: bool,
    pub kind: ReportKind,
    /// The report as shown and edited.
    pub text: String,
    /// Whether "Copy report" was used since the window opened.
    pub copied: bool,
    /// The answer of the browser start in progress.
    opening: Option<OpenSlot>,
    /// The answer of the last browser start.
    pub opened: Option<Result<(), String>>,
    /// How the issue page is opened (replaced in tests).
    pub opener: fn(&str) -> Result<(), String>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            open: false,
            kind: ReportKind::Problem,
            text: String::new(),
            copied: false,
            opening: None,
            opened: None,
            opener: default_opener,
        }
    }
}

impl State {
    /// Whether a browser start is still waited for.
    pub fn is_opening(&self) -> bool {
        self.opening.is_some()
    }

    /// Takes the answer of a finished browser start.
    pub fn poll(&mut self) {
        let done = self
            .opening
            .as_ref()
            .and_then(|slot| slot.lock().ok().and_then(|mut s| s.take()));
        if let Some(r) = done {
            self.opened = Some(r);
            self.opening = None;
        }
    }

    /// Opens the fixed issue page on a worker thread (nothing else goes to the opener).
    pub fn open_page(&mut self, ctx: Option<&egui::Context>) {
        if self.opening.is_some() {
            return;
        }
        let slot: OpenSlot = Arc::new(Mutex::new(None));
        let back = slot.clone();
        let opener = self.opener;
        let ctx = ctx.cloned();
        self.opened = None;
        self.opening = Some(slot);
        let started = std::thread::Builder::new()
            .name("open-issue-page".into())
            .spawn(move || {
                let r = opener(ISSUES_URL);
                if let Ok(mut s) = back.lock() {
                    *s = Some(r);
                }
                if let Some(c) = ctx {
                    c.request_repaint();
                }
            });
        if let Err(e) = started {
            self.opening = None;
            self.opened = Some(Err(format!("could not start: {e}")));
        }
    }
}

impl Ui {
    /// Opens the report window for `kind` with a fresh report of this machine.
    pub fn open_report(&mut self, kind: ReportKind) {
        let mut info = SystemInfo::current();
        info.gpu = self.gpu_report.clone();
        if info.gpu.name.is_empty() && !self.gpu_label.is_empty() && self.gpu_label != "none" {
            info.gpu.name = self.gpu_label.clone();
        }
        info.scale = self.egui_ctx.as_ref().map(egui::Context::pixels_per_point);
        self.report.kind = kind;
        self.report.text = report_text(&info, kind);
        self.report.copied = false;
        self.report.opened = None;
        self.report.open = true;
    }
}

/// The report window (drawn every frame; does nothing while closed).
pub fn window(ctx: &egui::Context, app: &mut Ui) {
    if !app.report.open {
        return;
    }
    app.report.poll();
    if app.report.is_opening() {
        ctx.request_repaint_after(Duration::from_millis(100));
    }
    let title = app.report.kind.title();
    let mut close = false;
    crate::dialogshell::window(ctx, title, "report_window")
        .min_width(560.0)
        .max_width(560.0)
        .show(ctx, |ui| {
            close |= crate::dialogshell::title_row(
                ui,
                title,
                Some("Nothing is sent from the program: you copy the report yourself."),
                true,
            );
            ui.add(
                egui::Label::new(
                    "This is everything the report holds. Read it, write your own words into it \
                     and remove anything you do not want to share. It never holds file names, \
                     folders, your user name, the computer's name or your documents; do not paste \
                     those into an issue either.",
                )
                .wrap(),
            );
            ui.add_space(crate::theme::SPACE_MD);
            egui::ScrollArea::vertical()
                .max_height(320.0)
                .show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(&mut app.report.text)
                            .desired_width(f32::INFINITY)
                            .desired_rows(16)
                            .font(egui::TextStyle::Monospace),
                    )
                    .named("Report text");
                });
            ui.add_space(crate::theme::SPACE_MD);
            ui.horizontal_wrapped(|ui| {
                ui.label("Issue page:");
                ui.add(egui::Label::new(egui::RichText::new(ISSUES_URL).monospace()).selectable(true))
                    .named("Issue page address");
                if ui
                    .small_button("Copy link")
                    .on_hover_text("Copies the address of the issue page")
                    .clicked()
                {
                    ui.ctx().copy_text(ISSUES_URL.to_string());
                }
            });
            if app.report.is_opening() {
                ui.label("Opening the page in your browser...");
            }
            match &app.report.opened {
                Some(Ok(())) => {
                    ui.label("The issue page was handed to your browser.");
                }
                Some(Err(e)) => {
                    ui.colored_label(
                        crate::theme::tokens().warning,
                        format!(
                            "The browser could not be opened ({e}). Copy the link above and open it yourself."
                        ),
                    );
                }
                None => {}
            }
            let copied = app.report.copied;
            let opening = app.report.is_opening();
            let (_, (copy, open, shut)) = crate::dialogshell::footer(
                ui,
                |ui| {
                    if copied {
                        ui.weak("Copied to the clipboard");
                    }
                },
                |ui| {
                    let copy = ui
                        .add(crate::dialogshell::primary_button("Copy report"))
                        .on_hover_text("Copies the text above to the clipboard")
                        .clicked();
                    let open = ui
                        .add_enabled(
                            !opening,
                            crate::dialogshell::secondary_button("Open GitHub page"),
                        )
                        .on_hover_text("Opens the issue page in your browser; nothing is filled in")
                        .clicked();
                    let shut = ui
                        .add(crate::dialogshell::secondary_button("Close"))
                        .clicked();
                    (copy, open, shut)
                },
            );
            if copy {
                ui.ctx().copy_text(app.report.text.clone());
                app.report.copied = true;
            }
            if open {
                app.report.open_page(Some(ui.ctx()));
            }
            close |= shut;
        });
    if close {
        app.report.open = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: &str = "/srv/people/frodo-tester";
    const USER: &str = "frodo-tester";
    const HOST: &str = "shire-workstation";

    /// A machine whose user name, home folder and host name try to leak into every value.
    fn leaky_env(k: &str) -> Option<String> {
        Some(
            match k {
                "HOME" => HOME,
                "USER" | "LOGNAME" => USER,
                "XDG_CURRENT_DESKTOP" => "Hyprland:shire-workstation",
                "XDG_SESSION_TYPE" => "wayland",
                "APPIMAGE" => "/srv/people/frodo-tester/Apps/NorseVecpixel.AppImage",
                _ => return None,
            }
            .to_string(),
        )
    }

    fn leaky_read(f: &str) -> Option<String> {
        Some(
            match f {
                "/etc/os-release" => {
                    "NAME=\"Test\"\nPRETTY_NAME=\"Test Linux on FRODO-TESTER's box\"\n"
                }
                "/etc/hostname" => "shire-workstation\n",
                "/proc/sys/kernel/osrelease" => "6.9.1-shire-workstation\n",
                _ => return None,
            }
            .to_string(),
        )
    }

    fn leaky_info() -> SystemInfo {
        let mut i = SystemInfo::gather(&leaky_env, &leaky_read);
        i.gpu = GpuInfo {
            name: "Test GPU".into(),
            driver: "testdrv".into(),
            driver_info: "built in /srv/people/frodo-tester/src by frodo-tester@shire-workstation"
                .into(),
            backend: "Vulkan".into(),
        };
        i.scale = Some(1.5);
        i
    }

    fn assert_private(text: &str) {
        let low = text.to_lowercase();
        for bad in [HOME, USER, HOST, "/srv/people", "frodo", "shire"] {
            assert!(!low.contains(bad), "{bad:?} leaked into:\n{text}");
        }
    }

    #[test]
    fn no_home_user_or_host_name_reaches_the_report() {
        let info = leaky_info();
        for kind in [ReportKind::Problem, ReportKind::Feature] {
            let t = report_text(&info, kind);
            assert_private(&t);
            assert!(t.contains("Session: wayland"), "{t}");
        }
        let t = report_text(&info, ReportKind::Problem);
        assert!(t.contains("Runs as AppImage: yes"), "{t}");
        assert!(t.contains("GPU: Test GPU") && t.contains("testdrv"), "{t}");
        assert!(t.contains("Graphics backend: Vulkan"), "{t}");
        assert!(t.contains("Interface scale: 1.50"), "{t}");
        assert!(t.contains("Kernel: 6.9.1-[hidden]"), "{t}");
        assert!(
            t.contains(&format!("Version: {}", env!("CARGO_PKG_VERSION"))),
            "{t}"
        );
        // A feature request needs less.
        let f = report_text(&info, ReportKind::Feature);
        assert!(!f.contains("GPU") && !f.contains("Kernel"), "{f}");
    }

    /// The real environment of the test run: whatever this machine's names are, none shows.
    #[test]
    fn the_real_machine_names_never_show() {
        let mut info = SystemInfo::current();
        info.gpu.driver_info = std::env::var("HOME").unwrap_or_default();
        let t = report_text(&info, ReportKind::Problem);
        for k in ["HOME", "USER", "LOGNAME"] {
            if let Ok(v) = std::env::var(k)
                && v.len() >= 2
            {
                assert!(!t.contains(&v), "{k} leaked:\n{t}");
            }
        }
        if let Ok(h) = std::fs::read_to_string("/etc/hostname") {
            let h = h.trim();
            if h.len() >= 2 {
                assert!(!t.contains(h), "host name leaked:\n{t}");
            }
        }
    }

    #[test]
    fn hostile_values_are_cleaned_and_cut() {
        let mut info = SystemInfo {
            version: "1.0\u{1b}[31m\nInjected: line".into(),
            os: Some("X".repeat(10_000)),
            desktop: Some("KDE\r\n- GPU: fake\u{202e}evil".into()),
            kernel: Some("\u{0}\u{7}".into()),
            scale: Some(f32::NAN),
            ..Default::default()
        };
        info.gpu.name = "Card\twith\ttabs".into();
        let t = report_text(&info, ReportKind::Problem);
        assert!(
            !t.contains('\u{1b}') && !t.contains('\r') && !t.contains('\u{0}'),
            "{t:?}"
        );
        assert!(!t.contains('\u{202e}'), "{t:?}");
        // Every value stays on its own line.
        assert_eq!(
            t.lines().filter(|l| l.starts_with("- GPU:")).count(),
            1,
            "{t}"
        );
        assert!(!t.lines().any(|l| l.starts_with("Injected")), "{t}");
        for line in t.lines() {
            assert!(line.chars().count() <= MAX_VALUE + 30, "too long: {line}");
        }
        assert!(t.contains("XXX..."), "{t}");
        assert!(t.contains("Kernel: unknown"), "{t}");
        assert!(t.contains("Interface scale: unknown"), "{t}");
        assert!(t.contains("GPU: Card with tabs"), "{t}");
    }

    #[test]
    fn paths_are_replaced_and_private_words_hidden_in_any_case() {
        let p = vec!["alice".to_string()];
        assert_eq!(
            clean("built in /opt/x and ~/y", &p),
            "built in [path] and [path]"
        );
        assert_eq!(clean("ALICE and Alice", &p), "[hidden] and [hidden]");
        assert_eq!(clean("Mesa 24.1.0", &p), "Mesa 24.1.0");
        // A long private word is hidden before it could be cut in half.
        let long = "z".repeat(MAX_VALUE + 10);
        let c = clean(&format!("x{long}"), std::slice::from_ref(&long));
        assert_eq!(c, "x[hidden]");
    }

    #[test]
    fn dates_and_os_release_are_read() {
        assert_eq!(date_of_day(0), "1970-01-01");
        assert_eq!(date_of_day(20_403), "2025-11-11");
        assert_eq!(date_of_day(11_016), "2000-02-29");
        let t = "NAME=Foo\nPRETTY_NAME='Foo Linux 1'\n";
        assert_eq!(
            os_release_value(t, "PRETTY_NAME").as_deref(),
            Some("Foo Linux 1")
        );
        assert_eq!(os_release_value(t, "ID"), None);
    }

    static SEEN: Mutex<Vec<String>> = Mutex::new(Vec::new());

    fn fake_ok(url: &str) -> Result<(), String> {
        SEEN.lock().unwrap().push(url.to_string());
        Ok(())
    }

    fn wait(s: &mut State) {
        for _ in 0..200 {
            s.poll();
            if !s.is_opening() {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("the opener never answered");
    }

    #[test]
    fn the_page_opens_only_the_fixed_address_without_a_query() {
        assert!(!ISSUES_URL.contains('?') && !ISSUES_URL.contains('#'));
        assert!(ISSUES_URL.starts_with("https://github.com/Norse-Software/NorseVecPixel/"));
        let mut s = State {
            opener: fake_ok,
            text: "secret words typed by the person".into(),
            ..Default::default()
        };
        s.open_page(None);
        wait(&mut s);
        assert_eq!(s.opened, Some(Ok(())));
        assert_eq!(SEEN.lock().unwrap().as_slice(), [ISSUES_URL]);
        // In tests the default opener never starts a browser and says so.
        let mut d = State::default();
        d.open_page(None);
        wait(&mut d);
        assert!(matches!(d.opened, Some(Err(_))));
    }

    fn draw(app: &mut Ui) -> impl FnMut(&mut egui::Ui) + '_ {
        move |u: &mut egui::Ui| window(&u.ctx().clone(), app)
    }

    fn copied_text(rig: &crate::colourfield_tests::Rig) -> Option<String> {
        rig.out.as_ref().and_then(|o| {
            o.platform_output.commands.iter().find_map(|c| match c {
                egui::OutputCommand::CopyText(t) => Some(t.clone()),
                _ => None,
            })
        })
    }

    fn press(rig: &mut crate::colourfield_tests::Rig, name: &str, app: &mut Ui) {
        // Let the window settle first: a new line (the browser answer) moves the centred window.
        let mut d = draw(app);
        rig.frame(vec![], &mut d);
        rig.frame(vec![], &mut d);
        let at = rig.find(name).center();
        rig.frame(vec![egui::Event::PointerMoved(at)], &mut d);
        for pressed in [true, false] {
            rig.frame(
                vec![egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }],
                &mut d,
            );
        }
    }

    #[test]
    fn the_window_names_its_controls_and_copies_what_is_shown() {
        let mut app = Ui::new();
        app.report.opener = fake_ok;
        app.open_report(ReportKind::Problem);
        assert!(app.report.text.contains("Problem report"));
        app.report.text.push_str("\nMy own words");
        let mut rig = crate::colourfield_tests::Rig::new();
        for _ in 0..4 {
            rig.frame(vec![], &mut draw(&mut app));
        }
        for n in [
            "Report text",
            "Issue page address",
            "Copy link",
            "Copy report",
            "Open GitHub page",
            "Close",
        ] {
            rig.find(n);
        }
        press(&mut rig, "Copy report", &mut app);
        assert!(app.report.copied, "Copy report was clicked");
        let copied = copied_text(&rig).expect("the report was copied");
        assert!(
            copied.contains("My own words") && copied.contains("System"),
            "{copied}"
        );
        assert!(app.report.copied);

        press(&mut rig, "Copy link", &mut app);
        assert_eq!(copied_text(&rig).as_deref(), Some(ISSUES_URL));

        press(&mut rig, "Open GitHub page", &mut app);
        wait(&mut app.report);
        assert_eq!(app.report.opened, Some(Ok(())));

        press(&mut rig, "Close", &mut app);
        assert!(!app.report.open);
        // The feature request has its own title and words.
        app.open_report(ReportKind::Feature);
        assert_eq!(app.report.kind.title(), "Request a Feature");
        assert!(app.report.text.contains("Feature request"));
    }
}
