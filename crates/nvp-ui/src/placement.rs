//! Placing files without freezing the window: File > Place, files dropped on the window and
//! pasted file lists are READ on a worker thread ([`load_for_place`]; with isolation the readers
//! run in child processes) and PUT INTO the document on the UI thread, one file at a time, each
//! as its own undo step ([`Ui::apply_placed`], the same code `Ui::place_file` uses). A small card
//! shows the progress and has Cancel.
//!
//! Rules:
//! * Files are put in in the order they were given (one worker reads them in that order and
//!   hands them over through a short queue, so it never reads far ahead of what is placed).
//! * The job belongs to the document that was open when it started (`Ui::epoch`). When the tab
//!   changes, the document is closed or replaced, the job stops and says how far it came:
//!   nothing is ever placed into another document than the one the person placed into.
//! * Nothing is put in while an edit is half done (a stroke, a drag, a text being typed ...,
//!   `Ui::edit_in_progress`); it waits for the edit to end. Edits between files are fine: each
//!   file goes to the top of the root level like a synchronous place.
//! * A picture frame selected when the files were given still takes pictures (an SVG is then
//!   read as a picture for it); one that is no longer selected when a file arrives does not.
//! * RAW files (Develop window), plugin formats (their own sandbox) and documents that open a
//!   tab (`.nvp`, known problem files) keep their ordinary path, in their place in the order.
//! * Cancel stops the worker after the file it is reading (a reader in a child process is not
//!   killed; it ends by itself or by its time limit) and drops what was read but not placed.
//!
//! The agent API, headless runs and most tests call `Ui::place_file`, which waits.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::app::{Loaded, PlaceTarget, Placed, Ui, load_for_open_with, load_for_place};

/// How long one frame may spend putting finished files into the document before it lets the
/// window draw again (at least one file is always put in).
const APPLY_BUDGET: Duration = Duration::from_millis(25);

/// Files read but not yet placed that the worker may hold before it waits. Keeps memory low
/// when many big pictures are dropped.
const READ_AHEAD: usize = 2;

/// The progress card shows only for jobs that take longer than this (no flash for one icon).
const SHOW_AFTER: Duration = Duration::from_millis(250);

/// One file of a job.
#[derive(Clone, Debug)]
struct Item {
    path: PathBuf,
    /// Opened as the document (the first picture dropped on the untouched start page), not
    /// placed.
    open: bool,
    /// Done on the UI thread when its turn comes (RAW, plugin formats, `.nvp` ...).
    on_ui: bool,
    target: PlaceTarget,
}

/// What the worker read for one file.
enum Read {
    Open(Loaded),
    Place(Placed),
}

struct Reply {
    item: Item,
    /// `None` for items done on the UI thread.
    read: Option<Result<Read, String>>,
}

/// The files still to be read; `finished` once the worker took the last and stopped.
#[derive(Default)]
struct Queue {
    items: VecDeque<Item>,
    finished: bool,
}

/// One worker: its queue and what it hands over.
struct Worker {
    queue: Arc<Mutex<Queue>>,
    rx: Receiver<Reply>,
}

/// Files being placed in the background (`Ui::placing`).
pub struct PlaceJob {
    /// The document they go into.
    epoch: u64,
    /// Workers in order; a later one starts when files are added after the earlier one stopped.
    workers: VecDeque<Worker>,
    /// Places files after the opening of the first one (their target is the opened document).
    after_open: Vec<PathBuf>,
    /// A file that becomes the document is still to come (until then there may be no
    /// document at all: a drop on the empty workspace).
    opening: bool,
    cancel: Arc<AtomicBool>,
    /// The file the worker is reading now.
    reading: Arc<Mutex<Option<PathBuf>>>,
    started: Instant,
    total: usize,
    handled: usize,
    placed: usize,
    failures: Vec<String>,
    /// The message of the only file, when there is one.
    single: Option<String>,
    /// Pasted from the clipboard (the messages say "Pasted").
    pasted: bool,
}

impl PlaceJob {
    /// How many files are handled, of how many.
    pub fn progress(&self) -> (usize, usize) {
        (self.handled, self.total)
    }

    /// Shows the progress card at once (tests of the card).
    #[cfg(test)]
    pub(crate) fn show_now(&mut self) {
        if let Some(t) = Instant::now().checked_sub(SHOW_AFTER * 2) {
            self.started = t;
        }
    }
}

fn spawn_worker(
    items: Vec<Item>,
    cancel: Arc<AtomicBool>,
    reading: Arc<Mutex<Option<PathBuf>>>,
) -> Result<Worker, String> {
    let queue = Arc::new(Mutex::new(Queue {
        items: items.into(),
        finished: false,
    }));
    let (tx, rx) = std::sync::mpsc::sync_channel(READ_AHEAD);
    let q = Arc::clone(&queue);
    std::thread::Builder::new()
        .name("place".into())
        .spawn(move || work(&q, &tx, &cancel, &reading))
        .map_err(|e| e.to_string())?;
    Ok(Worker { queue, rx })
}

fn work(
    queue: &Mutex<Queue>,
    tx: &SyncSender<Reply>,
    cancel: &AtomicBool,
    reading: &Mutex<Option<PathBuf>>,
) {
    loop {
        let next = {
            let mut q = queue.lock().unwrap_or_else(|e| e.into_inner());
            let next = if cancel.load(Ordering::Relaxed) {
                None
            } else {
                q.items.pop_front()
            };
            if next.is_none() {
                q.finished = true;
            }
            next
        };
        let Some(item) = next else { break };
        *reading.lock().unwrap_or_else(|e| e.into_inner()) = Some(item.path.clone());
        let read = if item.on_ui {
            None
        } else if item.open {
            Some(load_for_open_with(&item.path, &item.target.pdf).map(Read::Open))
        } else {
            Some(load_for_place(&item.path, item.target).map(Read::Place))
        };
        // The job was cancelled or dropped: nobody waits for more.
        if tx.send(Reply { item, read }).is_err() {
            queue.lock().unwrap_or_else(|e| e.into_inner()).finished = true;
            break;
        }
    }
    *reading.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

impl Ui {
    /// Places `paths` in the background (in that order) when the window runs, else at once like
    /// `place_file`. With `open_first` the first file becomes the document (a drop on the
    /// untouched start page) and the rest are placed into it. Files given while a job for the
    /// same document runs are added to it.
    pub(crate) fn place_files(&mut self, paths: Vec<PathBuf>, open_first: bool, pasted: bool) {
        if paths.is_empty() {
            return;
        }
        if !self.place_async {
            self.place_files_now(&paths, open_first, pasted);
            return;
        }
        if self.placing.as_ref().is_some_and(|j| j.epoch != self.epoch) {
            self.stop_placing("the document changed");
        }
        let (first, rest) = if open_first {
            (
                paths.first().map(|p| self.item(p, true)),
                paths[1..].to_vec(),
            )
        } else {
            (None, paths)
        };
        let items: Vec<Item> = match &first {
            Some(open) => vec![open.clone()],
            None => rest.iter().map(|p| self.item(p, false)).collect(),
        };
        let after_open = if first.is_some() { rest } else { Vec::new() };
        let count = items.len() + after_open.len();
        if let Some(job) = self.placing.as_mut() {
            job.total += count;
            job.after_open.extend(after_open);
            job.opening |= first.is_some();
            job.pasted |= pasted;
            add_items(job, items);
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let reading = Arc::new(Mutex::new(None));
        match spawn_worker(items, Arc::clone(&cancel), Arc::clone(&reading)) {
            Ok(worker) => {
                self.placing = Some(PlaceJob {
                    epoch: self.epoch,
                    workers: VecDeque::from([worker]),
                    after_open,
                    opening: first.is_some(),
                    cancel,
                    reading,
                    started: Instant::now(),
                    total: count,
                    handled: 0,
                    placed: 0,
                    failures: Vec::new(),
                    single: None,
                    pasted,
                });
            }
            Err(e) => self.message = Some(format!("The files could not be placed: {e}")),
        }
    }

    /// The same without a worker (tests, headless runs): every file is read and placed now.
    fn place_files_now(&mut self, paths: &[PathBuf], open_first: bool, pasted: bool) {
        let mut job = Summary::new(paths.len(), pasted);
        for (i, p) in paths.iter().enumerate() {
            let r = if i == 0 && open_first {
                self.open_any(p)
            } else {
                self.place_file(p)
            };
            job.note(p, r);
        }
        self.message = Some(job.message(false));
    }

    fn item(&mut self, path: &Path, open: bool) -> Item {
        let on_ui = if open {
            // The ordinary open for what it treats itself (`Ui::open_in_background` likewise).
            path.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("nvp"))
                || crate::rawui::is_raw_path(path)
                || crate::guardio::is_known_problem(path)
                || self.problem_ok.is_some()
                || (!crate::app::has_own_reader(path) && self.has_plugin_reader(path))
        } else {
            crate::rawui::is_raw_path(path)
                || (!crate::app::has_own_reader(path) && self.has_plugin_reader(path))
        };
        Item {
            path: path.to_path_buf(),
            open,
            on_ui,
            target: self.place_target(),
        }
    }

    /// Cancel on the progress card: the worker stops after the file it is reading, nothing more
    /// is placed; what is placed stays (each file is its own undo step).
    pub fn cancel_placing(&mut self) {
        self.stop_placing("cancelled");
    }

    fn stop_placing(&mut self, why: &str) {
        let Some(job) = self.placing.take() else {
            return;
        };
        job.cancel.store(true, Ordering::Relaxed);
        let mut s = Summary::from_job(&job);
        s.stopped = Some(why.to_string());
        self.message = Some(s.message(true));
    }

    /// Puts files the worker has read into the document. True while a job runs (the caller
    /// keeps looking).
    pub(crate) fn poll_placing(&mut self) -> bool {
        let Some(mut job) = self.placing.take() else {
            return false;
        };
        if job.epoch != self.epoch || (!self.has_document && !job.opening) {
            self.placing = Some(job);
            self.stop_placing("the document changed or was closed");
            return false;
        }
        // Never in the middle of a stroke, a drag or a text being typed: wait for it to end.
        if self.edit_in_progress() {
            self.placing = Some(job);
            return true;
        }
        let start = Instant::now();
        let mut applied = 0;
        loop {
            if applied > 0 && start.elapsed() >= APPLY_BUDGET {
                break;
            }
            let Some(worker) = job.workers.front() else {
                break;
            };
            match worker.rx.try_recv() {
                Ok(reply) => {
                    applied += 1;
                    self.apply_reply(&mut job, reply);
                    // A file done the ordinary way changed the document: the next look stops.
                    if job.epoch != self.epoch {
                        break;
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    job.workers.pop_front();
                }
            }
        }
        if job.workers.is_empty() && job.after_open.is_empty() {
            let s = Summary::from_job(&job);
            self.message = Some(s.message(false));
            return false;
        }
        self.placing = Some(job);
        true
    }

    fn apply_reply(&mut self, job: &mut PlaceJob, reply: Reply) {
        let Reply { item, read } = reply;
        let p = &item.path;
        let result = match read {
            None if item.open => self.open_any(p),
            None => self.place_file(p),
            Some(Err(e)) => Err(e),
            Some(Ok(Read::Open(loaded))) => self.apply_loaded(p, loaded),
            Some(Ok(Read::Place(placed))) => self.apply_placed(p, placed),
        };
        job.handled += 1;
        match result {
            Ok(m) => {
                job.placed += 1;
                job.single = Some(m);
            }
            Err(e) => job.failures.push(format!("{}: {e}", p.display())),
        }
        if item.open {
            // The opened file is now the document the rest goes into (when it failed, the
            // rest goes into the page that is still open, as a synchronous drop does).
            job.epoch = self.epoch;
            job.opening = false;
            let rest = std::mem::take(&mut job.after_open);
            let items: Vec<Item> = rest.iter().map(|p| self.item(p, false)).collect();
            add_items(job, items);
        }
    }
}

/// Adds files to a running job: to the queue of its last worker while that still reads, else to
/// a new worker after it (the order stays: workers are drained one after the other).
fn add_items(job: &mut PlaceJob, items: Vec<Item>) {
    if items.is_empty() {
        return;
    }
    if let Some(last) = job.workers.back() {
        let mut q = last.queue.lock().unwrap_or_else(|e| e.into_inner());
        if !q.finished {
            q.items.extend(items);
            return;
        }
    }
    match spawn_worker(items, Arc::clone(&job.cancel), Arc::clone(&job.reading)) {
        Ok(w) => job.workers.push_back(w),
        Err(e) => job
            .failures
            .push(format!("the files could not be read: {e}")),
    }
}

/// What a job did, as one status message.
struct Summary {
    total: usize,
    handled: usize,
    placed: usize,
    failures: Vec<String>,
    single: Option<String>,
    pasted: bool,
    stopped: Option<String>,
}

impl Summary {
    fn new(total: usize, pasted: bool) -> Self {
        Self {
            total,
            handled: 0,
            placed: 0,
            failures: Vec::new(),
            single: None,
            pasted,
            stopped: None,
        }
    }

    fn from_job(job: &PlaceJob) -> Self {
        Self {
            total: job.total,
            handled: job.handled,
            placed: job.placed,
            failures: job.failures.clone(),
            single: job.single.clone(),
            pasted: job.pasted,
            stopped: None,
        }
    }

    fn note(&mut self, path: &Path, r: Result<String, String>) {
        self.handled += 1;
        match r {
            Ok(m) => {
                self.placed += 1;
                self.single = Some(m);
            }
            Err(e) => self.failures.push(format!("{}: {e}", path.display())),
        }
    }

    fn message(&self, stopped: bool) -> String {
        let verb = if self.pasted { "Pasted" } else { "Placed" };
        let mut parts = Vec::new();
        if let Some(why) = self.stopped.as_ref().filter(|_| stopped) {
            let head = if why == "cancelled" {
                "Placing cancelled".to_string()
            } else {
                format!("Placing stopped ({why})")
            };
            parts.push(format!(
                "{head}: {} of {} file(s) placed",
                self.placed, self.total
            ));
        } else if self.total == 1 && self.failures.is_empty() {
            let one = self
                .single
                .clone()
                .unwrap_or_else(|| format!("{verb} 1 file"));
            parts.push(if self.pasted {
                one.replacen("Placed ", "Pasted ", 1)
            } else {
                one
            });
        } else if self.placed > 0 {
            parts.push(format!("{verb} {} file(s)", self.placed));
        }
        match self.failures.len() {
            0 => {}
            1 => parts.push(self.failures[0].clone()),
            n => parts.push(format!("{n} failed; the last: {}", self.failures[n - 1])),
        }
        if parts.is_empty() {
            parts.push(format!("Nothing was {}", verb.to_lowercase()));
        }
        parts.join(" · ")
    }
}

/// The progress card of files being placed: which file, how far, Cancel. Shows once a job takes
/// longer than a moment.
pub fn progress_window(ctx: &egui::Context, app: &mut Ui) {
    let Some(job) = &app.placing else {
        return;
    };
    if job.started.elapsed() < SHOW_AFTER {
        ctx.request_repaint_after(SHOW_AFTER);
        return;
    }
    let (done, total) = job.progress();
    let reading = job
        .reading
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned());
    let waiting = app.edit_in_progress();
    let subtitle = format!("{done} of {total} file(s) placed");
    let mut cancel = false;
    crate::dialogshell::window_beside(ctx, "Placing files", "placing_files")
        .anchor(egui::Align2::CENTER_BOTTOM, [0.0, -48.0])
        .show(ctx, |ui| {
            ui.set_width(360.0);
            if crate::dialogshell::title_row(ui, "Placing files", Some(&subtitle), false) {
                cancel = true;
            }
            let fraction = if total == 0 {
                0.0
            } else {
                done as f32 / total as f32
            };
            ui.add(egui::ProgressBar::new(fraction).desired_width(ui.available_width()));
            if waiting {
                ui.weak("Waiting until the current edit ends.");
            } else if let Some(name) = &reading {
                ui.weak(format!("Reading {name}"));
            }
            let (_, stop) = crate::dialogshell::footer(
                ui,
                |_| (),
                |ui| {
                    ui.add(crate::dialogshell::secondary_button("Cancel"))
                        .on_hover_text(
                            "Stops after the file being read; what is placed stays (Undo takes \
                             it back one file at a time)",
                        )
                        .clicked()
                },
            );
            cancel |= stop;
        });
    if cancel {
        app.cancel_placing();
    }
}
