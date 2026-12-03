//! [`check`](crate::check) and [`install`](crate::install) on a background thread, for a GUI: the window reads [`Job::phase`] each frame
//! and never waits. `on_change` is called from the thread whenever the phase changes (a GUI passes «repaint»).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use crate::error::{Error, ErrorKind};
use crate::install::Target;
use crate::{Check, Config, Installed, Release};

/// Where an update stands.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum Phase {
    /// Nothing asked yet.
    #[default]
    Idle,
    Checking,
    /// The answer of a check: up to date, or a newer release.
    Checked(Box<Check>),
    /// Downloading the new version: bytes so far and in all (0 = unknown).
    Downloading {
        version: String,
        done: u64,
        total: u64,
    },
    /// The new version is in place; the app should offer to restart.
    Installed(Box<Installed>),
    Failed(Error),
}

impl Phase {
    /// A check or a download runs.
    pub fn busy(&self) -> bool {
        matches!(self, Phase::Checking | Phase::Downloading { .. })
    }

    /// The release of a check that found a newer version.
    pub fn available(&self) -> Option<&Release> {
        match self {
            Phase::Checked(c) if c.update_available() => Some(&c.release),
            _ => None,
        }
    }
}

type Notify = Arc<dyn Fn() + Send + Sync>;

/// One update job (a GUI keeps one for the life of the process).
#[derive(Clone)]
pub struct Job {
    phase: Arc<Mutex<Phase>>,
    /// The cancel flag of the running start (a new one for every start, so a late thread never sees a newer job's flag).
    cancel: Arc<Mutex<Arc<AtomicBool>>>,
    /// Bumped by every start and by [`Job::cancel`]: a thread that finds another generation says nothing more.
    generation: Arc<AtomicU64>,
}

impl Default for Job {
    fn default() -> Self {
        Job::new()
    }
}

impl Job {
    pub fn new() -> Job {
        Job {
            phase: Arc::new(Mutex::new(Phase::Idle)),
            cancel: Arc::new(Mutex::new(Arc::new(AtomicBool::new(false)))),
            generation: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn phase(&self) -> Phase {
        self.phase
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Puts a phase in place (tests, and «Not now», which goes back to [`Phase::Idle`]).
    pub fn set_phase(&self, p: Phase) {
        self.generation.fetch_add(1, Ordering::AcqRel);
        *self.phase.lock().unwrap_or_else(PoisonError::into_inner) = p;
    }

    fn begin(&self, p: Phase) -> u64 {
        *self.cancel.lock().unwrap_or_else(PoisonError::into_inner) =
            Arc::new(AtomicBool::new(false));
        let g = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
        *self.phase.lock().unwrap_or_else(PoisonError::into_inner) = p;
        g
    }

    fn put(phase: &Mutex<Phase>, generation: &AtomicU64, g: u64, p: Phase) -> bool {
        let mut cur = phase.lock().unwrap_or_else(PoisonError::into_inner);
        if generation.load(Ordering::Acquire) != g {
            return false;
        }
        *cur = p;
        true
    }

    /// Starts a check unless one already runs. Returns false when it could not start (busy, or no thread).
    pub fn start_check(&self, cfg: Config, on_change: impl Fn() + Send + Sync + 'static) -> bool {
        if self.phase().busy() {
            return false;
        }
        let g = self.begin(Phase::Checking);
        let (phase, generation): (Arc<Mutex<Phase>>, Arc<AtomicU64>) =
            (self.phase.clone(), self.generation.clone());
        let notify: Notify = Arc::new(on_change);
        let n2 = notify.clone();
        let started = std::thread::Builder::new()
            .name("update-check".into())
            .spawn(move || {
                let p = match crate::check(&cfg) {
                    Ok(c) => Phase::Checked(Box::new(c)),
                    Err(e) => Phase::Failed(e),
                };
                if Job::put(&phase, &generation, g, p) {
                    n2();
                }
            });
        if started.is_err() {
            self.set_phase(Phase::Failed(Error::new(
                ErrorKind::Io,
                "could not start a thread",
            )));
            notify();
            return false;
        }
        true
    }

    /// Starts downloading and installing `release` over `target`. Returns false when it could not start.
    pub fn start_install(
        &self,
        cfg: Config,
        release: Release,
        target: Target,
        on_change: impl Fn() + Send + Sync + 'static,
    ) -> bool {
        if self.phase().busy() {
            return false;
        }
        let version = release.version.clone();
        let g = self.begin(Phase::Downloading {
            version: version.clone(),
            done: 0,
            total: release.asset.as_ref().map_or(0, |a| a.size),
        });
        let (phase, generation) = (self.phase.clone(), self.generation.clone());
        let cancel = self
            .cancel
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let notify: Notify = Arc::new(on_change);
        let n2 = notify.clone();
        let started = std::thread::Builder::new()
            .name("update-install".into())
            .spawn(move || {
                let last = AtomicU64::new(0);
                let progress = |done: u64, total: u64| {
                    // At most about 200 updates for the whole file.
                    let step = (total / 200).max(256 * 1024);
                    if done == total || done >= last.load(Ordering::Relaxed) + step || done == 0 {
                        last.store(done, Ordering::Relaxed);
                        if Job::put(
                            &phase,
                            &generation,
                            g,
                            Phase::Downloading {
                                version: version.clone(),
                                done,
                                total,
                            },
                        ) {
                            n2();
                        }
                    }
                };
                let p = match crate::install(&cfg, &release, &target, false, &progress, &cancel) {
                    Ok(i) => Phase::Installed(Box::new(i)),
                    Err(e) => Phase::Failed(e),
                };
                if Job::put(&phase, &generation, g, p) {
                    n2();
                }
            });
        if started.is_err() {
            self.set_phase(Phase::Failed(Error::new(
                ErrorKind::Io,
                "could not start a thread",
            )));
            notify();
            return false;
        }
        true
    }

    /// Stops a running check or download. The phase becomes [`Phase::Failed`] with [`ErrorKind::Cancelled`] at once; a download's
    /// `.new` file is removed by its thread.
    pub fn cancel(&self) {
        self.cancel
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .store(true, Ordering::Release);
        if self.phase().busy() {
            self.set_phase(Phase::Failed(Error::new(ErrorKind::Cancelled, "cancelled")));
        }
    }
}
