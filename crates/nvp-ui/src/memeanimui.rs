//! The animation part of the Meme window: the caption animation chooser (with length and loop),
//! the animated share targets and the "Export animated..." button, and the animated sticker.
//! The work is done by `animui::memeanim` (the keys), `memeanimshare` (the export) and these
//! `Ui` methods; the commands agents use are in `api/memeanim.rs`.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::animui::memeanim::{CaptionAnim, MAX_SECONDS, MIN_SECONDS};
use crate::app::{FileAction, Ui};
use crate::memeanimshare::{self, AnimShared};
use crate::stickerui::StickerSpec;

/// The animation part of the Meme window's state (not saved).
#[derive(Default)]
pub struct AnimUi {
    /// The caption animation last chosen.
    pub kind: CaptionAnim,
    /// Its length in seconds (0 = the default, 3).
    pub seconds: f64,
    /// Play once instead of round and round.
    pub once: bool,
    /// A length or loop change waits for the control to be let go.
    pub pending: bool,
    /// The animated share target ("" = chat).
    pub target: String,
    /// An export running on a worker thread.
    pub job: Option<RunningExport>,
}

/// An animated export on its worker thread.
pub struct RunningExport {
    rx: std::sync::mpsc::Receiver<Result<AnimShared, String>>,
    cancel: Arc<AtomicBool>,
}

impl AnimUi {
    pub fn length(&self) -> f64 {
        if self.seconds >= MIN_SECONDS {
            self.seconds
        } else {
            3.0
        }
    }

    pub fn target_id(&self) -> &str {
        if self.target.is_empty() {
            "chat"
        } else {
            &self.target
        }
    }
}

impl Ui {
    /// Applies the chosen caption animation (length and loop from the window) to the open
    /// meme's captions: one undo step.
    pub fn meme_apply_animation(&mut self) -> Result<String, String> {
        let (kind, secs, looped) = (
            self.meme.anim.kind,
            self.meme.anim.length(),
            !self.meme.anim.once,
        );
        let d = self.meme_animate(kind, secs, looped, &[], &[])?;
        Ok(if kind == CaptionAnim::None {
            "Took the animation off the captions".to_string()
        } else {
            format!(
                "{} on {} caption(s), {:.1} s ({} frames). Press Space in the Effects persona to play it.",
                kind.label(),
                d.layers.len(),
                d.seconds,
                d.frames
            )
        })
    }

    /// The file extension of the chosen animated target.
    pub fn meme_anim_extension(&self) -> &'static str {
        memeanimshare::target(self.meme.anim.target_id()).map_or("gif", |t| t.kind.extension())
    }

    /// Starts exporting the animation for the chosen target into `path` on a worker thread.
    pub fn meme_anim_export_to(&mut self, path: &Path) -> Result<String, String> {
        if self.meme.anim.job.is_some() {
            return Err("an animated export is already running".into());
        }
        let id = self.meme.anim.target_id().to_string();
        let job = self.meme_anim_job(&id, path)?;
        let label = job.target.label;
        let cancel = Arc::new(AtomicBool::new(false));
        let theirs = cancel.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("meme-anim-export".into())
            .spawn(move || {
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job.run(theirs)))
                    .unwrap_or_else(|_| Err("the export crashed".into()));
                let _ = tx.send(r);
            })
            .map_err(|e| e.to_string())?;
        self.meme.anim.job = Some(RunningExport { rx, cancel });
        Ok(format!("Exporting the animation for {label} ..."))
    }

    /// Stops a running animated export.
    pub fn meme_anim_cancel(&mut self) {
        if let Some(j) = &self.meme.anim.job {
            j.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// Picks up a finished animated export. True while one runs.
    pub fn meme_anim_poll(&mut self) -> bool {
        let Some(job) = &self.meme.anim.job else {
            return false;
        };
        match job.rx.try_recv() {
            Ok(Ok(r)) => {
                let mut msg = format!(
                    "Exported {}: {} x {}, {} frames at {:.0} frames per second, {} KB ({})",
                    r.path.display(),
                    r.width,
                    r.height,
                    r.frames,
                    r.fps,
                    r.bytes.div_ceil(1000),
                    r.setting
                );
                if !r.fits {
                    msg.push_str(". Over the limit even at the lowest setting");
                }
                if let Some(n) = r.notes.first() {
                    msg.push_str(". ");
                    msg.push_str(n);
                }
                self.message = Some(msg);
                self.meme.anim.job = None;
                false
            }
            Ok(Err(e)) => {
                self.message = Some(format!("The animated export failed: {e}"));
                self.meme.anim.job = None;
                false
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => true,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.message = Some("The animated export stopped".into());
                self.meme.anim.job = None;
                false
            }
        }
    }
}

/// What the animation section asks for this frame.
#[derive(Default)]
struct Wants {
    animate: bool,
    export: bool,
    cancel: bool,
    sticker: bool,
    preview: bool,
}

/// Which part of the animation controls to draw.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// The caption animation chooser, preview and animated sticker (under "More").
    Animate,
    /// The animated share targets and the Export animated button (the main flow).
    Export,
}

/// The animation controls of the Meme window.
pub fn section(ui: &mut egui::Ui, app: &mut Ui, part: Part) {
    let mut wants = Wants::default();
    if part == Part::Animate {
        animate_part(ui, app, &mut wants);
    } else {
        export_part(ui, app, &mut wants);
    }
    act(app, wants);
}

fn animate_part(ui: &mut egui::Ui, app: &mut Ui, wants: &mut Wants) {
    crate::dialogshell::group_caption(ui, "Animation");
    ui.horizontal_wrapped(|ui| {
        for k in CaptionAnim::ALL {
            let on = app.meme.anim.kind == k;
            let r = ui
                .selectable_label(on, k.label())
                .on_hover_text(k.description());
            let r = crate::theme::named(r, &format!("Caption animation {}", k.label()));
            if r.clicked() && !on {
                app.meme.anim.kind = k;
                wants.animate = true;
            }
        }
    });
    if app.meme.anim.kind != CaptionAnim::None {
        let mut secs = app.meme.anim.length();
        ui.horizontal(|ui| {
            let r = ui.add(
                crate::slider::Slider::new(&mut secs, MIN_SECONDS..=MAX_SECONDS)
                    .text("Length")
                    .suffix(" s"),
            );
            let r = crate::theme::named(r, "Animation length in seconds");
            if r.changed() {
                app.meme.anim.seconds = secs;
                app.meme.anim.pending = true;
            }
            let mut looped = !app.meme.anim.once;
            let t = crate::theme::toggle_switch(ui, &mut looped);
            let t = crate::theme::named(t, "Loop the animation");
            ui.label("Loop");
            if t.changed() {
                app.meme.anim.once = !looped;
                app.meme.anim.pending = true;
            }
        });
        // A drag of the length makes one step, when it is let go.
        let busy = ui.input(|i| i.pointer.any_down()) || ui.memory(|m| m.focused().is_some());
        if app.meme.anim.pending && !busy {
            app.meme.anim.pending = false;
            wants.animate = true;
        }
        let r = ui
            .button(if app.anim.playing { "Stop" } else { "Preview" })
            .on_hover_text("Play the animation on the canvas");
        let r = crate::theme::named(r, "Preview the animation");
        wants.preview = r.clicked();
    }
    crate::dialogshell::group_caption(ui, "Animated sticker");
    let r = ui
        .add_enabled(
            app.selected.is_some(),
            egui::Button::new("Make animated sticker"),
        )
        .on_hover_text("Outline the selected layer and make it pulse");
    let r = crate::theme::named(r, "Make animated sticker of the selected layer");
    wants.sticker = r.clicked();
}

fn export_part(ui: &mut egui::Ui, app: &mut Ui, wants: &mut Wants) {
    if !app.doc.anim().is_empty() {
        crate::dialogshell::group_caption(ui, "Export animated");
        ui.horizontal_wrapped(|ui| {
            for t in memeanimshare::TARGETS {
                let on = app.meme.anim.target_id() == t.id;
                let r = ui
                    .selectable_label(on, short(t.label))
                    .on_hover_text(t.note);
                let r = crate::theme::named(r, &format!("Animated target {}", t.label));
                if r.clicked() {
                    app.meme.anim.target = t.id.to_string();
                }
            }
        });
        if let Some(t) = memeanimshare::target(app.meme.anim.target_id()) {
            ui.label(egui::RichText::new(t.label).small());
            if !t.confirmed {
                ui.label(
                    egui::RichText::new("Some figures are defaults, not the service's rules.")
                        .small()
                        .weak(),
                );
            }
            if let Err(why) = nvp_video::format_available(t.kind.video()) {
                ui.label(egui::RichText::new(why).small().weak());
            }
        }
        ui.horizontal(|ui| {
            if app.meme.anim.job.is_some() {
                ui.spinner();
                ui.label("Exporting...");
                let c = ui.button("Cancel");
                let c = crate::theme::named(c, "Cancel the animated export");
                wants.cancel = c.clicked();
            } else {
                let b = ui
                    .button("Export animated...")
                    .on_hover_text("GIF, WebP, APNG, WebM or MP4 for the chosen target");
                let b = crate::theme::named(b, "Export animated");
                wants.export = b.clicked();
            }
        });
    }
}

fn short(label: &str) -> &str {
    label.split(" (").next().unwrap_or(label)
}

fn act(app: &mut Ui, wants: Wants) {
    if wants.animate {
        app.message = Some(match app.meme_apply_animation() {
            Ok(m) | Err(m) => m,
        });
    }
    if wants.preview {
        app.anim_toggle_play();
    }
    if wants.cancel {
        app.meme_anim_cancel();
    }
    if wants.export {
        app.ask_for_path(FileAction::MemeAnimated);
    }
    if wants.sticker
        && let Some(layer) = app.selected
    {
        let kind = match app.meme.anim.kind {
            CaptionAnim::None => CaptionAnim::Pulse,
            k if k.text_only() => CaptionAnim::Pulse,
            k => k,
        };
        let secs = app.meme.anim.length();
        app.message = Some(
            match app.meme_animated_sticker(layer, &StickerSpec::default(), kind, secs) {
                Ok(_) => format!("Animated sticker made ({})", kind.label()),
                Err(e) => e,
            },
        );
    }
}
