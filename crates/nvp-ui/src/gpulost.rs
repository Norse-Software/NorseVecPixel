//! A lost graphics device or drawing surface (driver reset, GPU removed, out of graphics memory).
//!
//! wgpu reports a lost device through the device-lost callback; egui-wgpu itself only recreates
//! a lost *surface* (`CurrentSurfaceTexture::Lost`) and cannot make a new device, so once the
//! device is gone nothing can be drawn in this window any more. What the program does then:
//!
//! 1. the callback (any thread, inside a wgpu call) only sets a flag in [`GpuWatch`];
//! 2. the UI thread sees the flag at the start of the next frame, or right after the frame in
//!    which it happened (before that frame is handed to the GPU), and writes a crash-recovery
//!    copy of every document with unsaved changes ([`Ui::write_recovery_now`]: plain files, no
//!    GPU);
//! 3. it prints what happened on stderr and shows a desktop notification that offers to start
//!    the program again ([`system_notice`]);
//! 4. the window closes without asking about unsaved changes, and the end of the run keeps the
//!    recovery copies ([`Ui::end_of_run`]), so the next start offers them. A watchdog ends the
//!    process if closing hangs.
//!
//! A panic anywhere in a frame also writes the recovery copies first ([`guarded`]) and then
//! carries on as before. Graphics out-of-memory errors that leave the device alive write the
//! copies once and show a message; the program keeps running.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui_wgpu::wgpu;

use crate::app::Ui;

/// This many lost surfaces within [`SURFACE_WINDOW`] count as a device that cannot draw.
pub const SURFACE_LOSSES: u32 = 30;
/// See [`SURFACE_LOSSES`].
pub const SURFACE_WINDOW: Duration = Duration::from_secs(10);
/// How long the window may take to close after a loss before the process is ended.
pub const EXIT_WATCHDOG: Duration = Duration::from_secs(8);
/// Environment variable given to a restarted program: the process number of the run that lost
/// its device. The new run waits for it to end before it looks for recovery copies.
pub const RECOVER_AFTER_VAR: &str = "NORSEVECPIXEL_RECOVER_AFTER";

/// Shared between the wgpu callbacks (any thread) and the UI thread.
#[derive(Default)]
pub struct GpuWatch {
    lost: AtomicBool,
    reason: Mutex<Option<String>>,
    oom: AtomicBool,
    surface: Mutex<(u32, Option<Instant>)>,
}

impl GpuWatch {
    /// Marks the device as lost. The first reason is kept.
    pub fn mark_lost(&self, reason: impl Into<String>) {
        if let Ok(mut r) = self.reason.lock()
            && r.is_none()
        {
            *r = Some(reason.into());
        }
        self.lost.store(true, Ordering::Release);
    }

    pub fn is_lost(&self) -> bool {
        self.lost.load(Ordering::Acquire)
    }

    pub fn reason(&self) -> Option<String> {
        self.reason.lock().ok().and_then(|r| r.clone())
    }

    /// Counts a lost surface. Returns true (and marks the device lost) when the surface was
    /// lost [`SURFACE_LOSSES`] times within [`SURFACE_WINDOW`]: then recreating it does not help.
    pub fn note_surface_lost_at(&self, now: Instant) -> bool {
        let Ok(mut s) = self.surface.lock() else {
            return false;
        };
        let (count, since) = &mut *s;
        match since {
            Some(t) if now.saturating_duration_since(*t) <= SURFACE_WINDOW => *count += 1,
            _ => {
                *since = Some(now);
                *count = 1;
            }
        }
        let gone = *count >= SURFACE_LOSSES;
        drop(s);
        if gone {
            self.mark_lost("the window's drawing surface was lost again and again");
        }
        gone
    }

    /// Notes a graphics out-of-memory error. Returns true the first time since the last take.
    pub fn note_out_of_memory(&self) -> bool {
        !self.oom.swap(true, Ordering::AcqRel)
    }

    /// Whether an out-of-memory error came since the last call.
    pub fn take_out_of_memory(&self) -> bool {
        self.oom.swap(false, Ordering::AcqRel)
    }
}

/// The words for a device-lost report.
pub fn describe_loss(reason: wgpu::DeviceLostReason, message: &str) -> String {
    let what = match reason {
        wgpu::DeviceLostReason::Destroyed => "the graphics device was destroyed",
        _ => "the graphics device was lost (driver reset, GPU removed or out of memory)",
    };
    let message = message.trim();
    if message.is_empty() {
        what.to_string()
    } else {
        format!("{what}: {message}")
    }
}

/// Asks egui for a frame from another thread: the callbacks run inside wgpu calls, possibly
/// while the UI thread holds egui's context lock, so asking from that thread could deadlock.
fn wake(ctx: &Option<egui::Context>) {
    if let Some(c) = ctx.clone() {
        let _ = std::thread::Builder::new()
            .name("gpu-lost-wake".into())
            .spawn(move || c.request_repaint());
    }
}

/// Installs the device-lost callback and the uncaptured-error handler on `device`.
pub fn watch_device(device: &wgpu::Device, watch: Arc<GpuWatch>, ctx: Option<egui::Context>) {
    let w = watch.clone();
    let c = ctx.clone();
    device.set_device_lost_callback(move |reason, message| {
        let why = describe_loss(reason, &message);
        eprintln!("norsevecpixel: {why}");
        w.mark_lost(why);
        wake(&c);
    });
    // A graphics error (a texture the card cannot make, say) is written to the log; by default
    // wgpu would end the program with a panic.
    device.on_uncaptured_error(Arc::new(move |e: wgpu::Error| {
        eprintln!("graphics error: {e}");
        if matches!(e, wgpu::Error::OutOfMemory { .. }) && watch.note_out_of_memory() {
            wake(&ctx);
        }
    }));
}

/// What could be done with the unsaved work.
#[derive(Clone, Debug, PartialEq)]
pub enum RecoverySaved {
    /// This many documents with unsaved changes are on disk as recovery copies.
    Written(usize),
    /// No document had unsaved changes.
    NothingUnsaved,
    /// There is no recovery folder (no home folder).
    NoFolder,
    /// Some copies could not be written.
    Failed { written: usize, failed: usize },
}

/// The state after a loss was handled.
#[derive(Clone, Debug)]
pub struct LostState {
    pub reason: String,
    pub saved: RecoverySaved,
}

/// A program to start again after a loss.
#[derive(Clone, Debug, PartialEq)]
pub struct RestartCmd {
    pub program: PathBuf,
    /// This run's process number (see [`RECOVER_AFTER_VAR`]).
    pub after_pid: u32,
}

/// What the person is told.
#[derive(Clone, Debug, PartialEq)]
pub struct LossNotice {
    pub title: String,
    pub body: String,
    pub restart: Option<RestartCmd>,
}

/// How a notice reaches the person (the desktop in the window, a recorder in tests).
pub type Notifier = Arc<dyn Fn(&LossNotice) + Send + Sync>;

/// A notifier that does nothing (tests and headless runs).
pub fn silent() -> Notifier {
    Arc::new(|_| {})
}

/// Title and text of the notice.
pub fn notice_text(reason: &str, saved: &RecoverySaved) -> (String, String) {
    let title = "Norse Vecpixel lost its graphics device".to_string();
    let work = match saved {
        RecoverySaved::Written(1) => {
            "Your document with unsaved changes was kept and will be offered when the program \
             starts again."
                .to_string()
        }
        RecoverySaved::Written(n) => format!(
            "Your {n} documents with unsaved changes were kept and will be offered when the \
             program starts again."
        ),
        RecoverySaved::NothingUnsaved => "No work was unsaved.".to_string(),
        RecoverySaved::NoFolder => {
            "Unsaved work could NOT be kept: there is no folder for recovery copies.".to_string()
        }
        RecoverySaved::Failed { written, failed } => format!(
            "{written} document(s) were kept, but {failed} could NOT be written as recovery \
             copies."
        ),
    };
    let body = format!("The window cannot draw any more ({reason}). {work}");
    (title, body)
}

/// The program to start again: the AppImage when running from one (its mounted copy vanishes
/// with this process), else this program.
pub fn restart_program() -> Option<PathBuf> {
    std::env::var_os("APPIMAGE")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute() && p.is_file())
        .or_else(|| std::env::current_exe().ok())
}

/// The shell script that shows the notice with a "Start again" action and, when it is chosen,
/// starts the program. Arguments: `$0` program, `$1` title, `$2` text, `$3` process number.
/// A notification service without actions gets a plain notice.
pub const NOTICE_SCRIPT: &str = r#"a=$(notify-send --app-name="Norse Vecpixel" --urgency=critical --wait --action=restart="Start again" "$1" "$2" 2>/dev/null) || { notify-send --app-name="Norse Vecpixel" --urgency=critical "$1" "$2" 2>/dev/null; exit 0; }
[ "$a" = restart ] || exit 0
exec env -u APPIMAGE -u APPDIR -u ARGV0 -u OWD NORSEVECPIXEL_RECOVER_AFTER="$3" "$0""#;

/// The command that shows `n` (without running it). Values are passed as arguments, never put
/// into the script.
pub fn notice_command(n: &LossNotice) -> std::process::Command {
    match &n.restart {
        Some(r) => {
            let mut c = std::process::Command::new("sh");
            c.arg("-c")
                .arg(NOTICE_SCRIPT)
                .arg(&r.program)
                .arg(&n.title)
                .arg(&n.body)
                .arg(r.after_pid.to_string());
            c
        }
        None => {
            let mut c = std::process::Command::new("notify-send");
            c.args([
                "--app-name=Norse Vecpixel",
                "--urgency=critical",
                &n.title,
                &n.body,
            ]);
            c
        }
    }
}

/// The desktop notifier: stderr, and a notification left running after this process ends.
pub fn system_notice() -> Notifier {
    Arc::new(|n: &LossNotice| {
        eprintln!("norsevecpixel: {}\n{}", n.title, n.body);
        let spawn = |mut c: std::process::Command| {
            c.stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .is_ok()
        };
        if !spawn(notice_command(n)) && n.restart.is_some() {
            let plain = LossNotice {
                restart: None,
                ..n.clone()
            };
            let _ = spawn(notice_command(&plain));
        }
    })
}

/// Ends the process after [`EXIT_WATCHDOG`] if closing the window hangs on the lost device. The
/// recovery copies are already written.
pub fn exit_watchdog() {
    let _ = std::thread::Builder::new()
        .name("gpu-lost-exit".into())
        .spawn(|| {
            std::thread::sleep(EXIT_WATCHDOG);
            eprintln!("norsevecpixel: the window did not close after the graphics device was lost");
            std::process::exit(2);
        });
}

/// A restarted run waits (up to 10 s) for the run that lost its device to end, so its recovery
/// copies count as left behind.
pub fn wait_for_previous_run() {
    let Some(pid) = std::env::var(RECOVER_AFTER_VAR)
        .ok()
        .and_then(|v| v.trim().parse::<u32>().ok())
    else {
        return;
    };
    if pid == std::process::id() {
        return;
    }
    let until = Instant::now() + Duration::from_secs(10);
    while std::path::Path::new(&format!("/proc/{pid}")).exists() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Runs `frame` (one frame of the program); if it panics, the recovery copies are written
/// before the panic goes on.
pub fn guarded<T>(app: &mut T, ui_of: fn(&mut T) -> &mut Ui, frame: impl FnOnce(&mut T)) {
    let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| frame(app)));
    if let Err(p) = run {
        ui_of(app).save_after_panic();
        std::panic::resume_unwind(p);
    }
}

impl Ui {
    /// Writes recovery copies of every document with unsaved changes now (no GPU needed).
    pub fn write_recovery_now(&mut self) -> RecoverySaved {
        let Some(dir) = self.autosave.dir.clone() else {
            return RecoverySaved::NoFolder;
        };
        let c = self.write_recovery_copies(&dir);
        if c.failed > 0 {
            RecoverySaved::Failed {
                written: c.dirty - c.failed,
                failed: c.failed,
            }
        } else if c.dirty == 0 {
            RecoverySaved::NothingUnsaved
        } else {
            RecoverySaved::Written(c.dirty)
        }
    }

    /// A frame panicked: keep the unsaved work.
    pub fn save_after_panic(&mut self) {
        self.keep_recovery = true;
        let saved = self.write_recovery_now();
        eprintln!("norsevecpixel: recovery copies before the crash: {saved:?}");
    }

    /// Handles a loss once. Returns true while the device is lost: then no GPU work may be done.
    pub fn gpu_loss_tick(&mut self) -> bool {
        if self.gpu_lost.is_some() {
            return true;
        }
        if self.gpu_watch.take_out_of_memory() {
            let saved = self.write_recovery_now();
            self.message = Some(match saved {
                RecoverySaved::Written(_) | RecoverySaved::NothingUnsaved => {
                    "The graphics card ran out of memory. Unsaved work was written as recovery \
                     copies; save, and close large documents."
                        .to_string()
                }
                _ => "The graphics card ran out of memory, and unsaved work could not be written \
                      as recovery copies. Save now."
                    .to_string(),
            });
        }
        if !self.gpu_watch.is_lost() {
            return false;
        }
        // The copies first: nothing after this may stand between the loss and the saving.
        self.keep_recovery = true;
        let saved = self.write_recovery_now();
        let reason = self
            .gpu_watch
            .reason()
            .unwrap_or_else(|| "the graphics device was lost".into());
        let (title, body) = notice_text(&reason, &saved);
        let notice = LossNotice {
            title,
            body,
            restart: restart_program().map(|program| RestartCmd {
                program,
                after_pid: std::process::id(),
            }),
        };
        (self.gpu_notifier)(&notice);
        self.gpu_lost = Some(LostState { reason, saved });
        true
    }

    /// The end of a run: a normal end removes this run's recovery copies, an end after a lost
    /// device or a crash keeps them for the next start.
    pub fn end_of_run(&mut self) {
        if !self.keep_recovery {
            self.clear_recovery();
        }
    }
}

#[cfg(test)]
#[path = "gpulost_tests.rs"]
mod tests;
