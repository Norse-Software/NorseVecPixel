//! Help > Check for Updates… and the update card in the About window.
//!
//! Nothing happens by itself: no check at start-up, no timer. The person presses a button; the check and the download run on a
//! worker thread (`nvp_update::Job`), the window only reads the phase each frame and stays responsive.
//!
//! The reminder (window runs only): when this build is more than 60 days old (`nvp_update::remind`) and the person has not turned
//! it off, a small card ASKS once per run whether the program may make one request ("Check now", "Ask me later" = a week,
//! "Never check automatically"). Only "Check now" sends anything; its answer becomes a line in the status bar that opens the card.
//!
//! States: idle -> checking -> up to date / a newer version (version, short notes, release page) -> downloading (progress, Cancel)
//! -> installed and verified (restart hint, Restart Now) or an error (a plain text per kind; the installed program is untouched).
//! Installing needs an AppImage (`APPIMAGE`) that can be written and a build that trusts a release key; otherwise the card says why and
//! shows the release page address as text, with a button that copies it. Agents have no command for this (it is a network action
//! for a person, see `api/menucoverage.rs`).

use std::path::PathBuf;

use nvp_update::{Config, ErrorKind, Job, Phase, Relation, Target};

use crate::app::{Request, Ui};

/// The running version, as `--version` and the About window show it.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The update job and what the card needs between frames.
#[derive(Default)]
pub struct UpdateState {
    pub job: Job,
    /// Tests: other settings (a local server, own keys) instead of [`Config::vecpixel`].
    pub config: Option<Config>,
    /// Tests: another target instead of the running process (`APPIMAGE`).
    pub target: Option<Target>,
    /// "Restart Now" was pressed: the new AppImage is started when the window closes.
    pub restart_into: Option<PathBuf>,
    /// The reminder may ask in this run: set only for a window run (`RuneApp::new`), never in
    /// headless runs or tests unless a test sets it.
    pub reminder_armed: bool,
    /// The reminder was considered in this run (it asks at most once per run).
    pub reminder_decided: bool,
    /// The question is showing; the day and the age it was opened with.
    pub reminder_open: bool,
    pub reminder_day: Option<i64>,
    pub reminder_age: Option<i64>,
    /// The running check was allowed from the question: its answer goes to the status bar.
    pub from_reminder: bool,
    /// A short line in the status bar (a newer version, or a check that did not work); a click
    /// opens Help > About > Updates.
    pub notice: Option<String>,
}

/// The Preferences switch (General), also the reminder's own words for the setting.
pub const REMINDER_SETTING: &str =
    "Remind me to check for updates when this version is over 60 days old";

/// The buttons of the update question.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReminderAnswer {
    CheckNow,
    Later,
    Never,
}

/// What a button of the card asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CardAction {
    Check,
    Cancel,
    Install,
    NotNow,
    Restart,
    CopyLink(String),
}

impl UpdateState {
    pub fn config(&self) -> Config {
        self.config.clone().unwrap_or_else(|| {
            let c = Config::vecpixel(VERSION);
            // Debug builds only: another release server with the same API (a local test server), so the card can be tried
            // without GitHub. Plain HTTP is accepted only to the loopback address (`nvp_update::net`).
            #[cfg(debug_assertions)]
            let c = match std::env::var("NORSEVECPIXEL_UPDATE_FEED") {
                Ok(u) if !u.is_empty() => Config {
                    feed: nvp_update::Feed::Url(u),
                    ..c
                },
                _ => c,
            };
            // Unit tests never reach GitHub, even through a menu or palette line a test happens to run, and they
            // trust no key unless a test sets its own (the built-in list holds the real release key).
            #[cfg(test)]
            let c = Config {
                feed: nvp_update::Feed::Url("http://127.0.0.1:9/no-network-in-tests".into()),
                keys: nvp_update::TrustedKeys::new(),
                ..c
            };
            c
        })
    }

    pub fn target(&self) -> Target {
        self.target.clone().unwrap_or_else(Target::current)
    }

    /// Why this copy cannot install a release itself (`None`: it can).
    pub fn cannot_install(&self) -> Option<&'static str> {
        if !self.config().can_install() {
            return Some(
                "Updates cannot be installed yet: this version trusts no release signing key. \
                 Download the new version from the release page.",
            );
        }
        match self.target() {
            Target::AppImage(_) => None,
            Target::Elsewhere(e) if e.kind == ErrorKind::NotWritable => Some(
                "The AppImage file or its folder cannot be written, so the program cannot replace itself. \
                 Download the new version from the release page.",
            ),
            Target::Elsewhere(_) => Some(
                "This copy does not run from an AppImage (for example a build from source or a package), \
                 so it cannot replace itself. Download the new version from the release page.",
            ),
        }
    }

    /// The release page to show: the release found, else the newest release of the repository.
    pub fn page(&self, phase: &Phase) -> String {
        match phase {
            Phase::Checked(c) if !c.release.page_url.is_empty() => c.release.page_url.clone(),
            _ => self.config().feed.page(),
        }
    }
}

/// A plain text for each error kind.
pub fn error_text(k: ErrorKind) -> &'static str {
    match k {
        ErrorKind::Network => {
            "No connection to the release server. Check the network and try again."
        }
        ErrorKind::Http => "The release server answered with an error. Try again later.",
        ErrorKind::RateLimited => {
            "GitHub limits how often one address may ask. Try again in an hour."
        }
        ErrorKind::NoRelease => "No published release was found.",
        ErrorKind::BadResponse => "The answer of the release server could not be read.",
        ErrorKind::NoAsset => {
            "The release has no AppImage for this computer, or no signed checksum list."
        }
        ErrorKind::NoTrustedKeys => {
            "Updates cannot be installed yet: this version trusts no release signing key."
        }
        ErrorKind::BadSignature => {
            "The signature of the release is not valid. Nothing was installed: do not use this download."
        }
        ErrorKind::Checksum => {
            "The downloaded file does not match the signed checksum list. Nothing was installed."
        }
        ErrorKind::NotNewer => "The release is not newer than this version.",
        ErrorKind::NotAppImage => {
            "This copy does not run from an AppImage, so it cannot replace itself."
        }
        ErrorKind::NotWritable => "The AppImage file or its folder cannot be written.",
        ErrorKind::Io => "A file could not be read or written.",
        ErrorKind::Cancelled => "Cancelled.",
        ErrorKind::Busy => "An update is already running.",
    }
}

fn mb(n: u64) -> String {
    format!("{:.1}", n as f64 / 1_048_576.0)
}

impl Ui {
    /// Help > Check for Updates…: opens the About window and starts one check (unless one already runs).
    pub fn check_for_updates(&mut self, ctx: Option<&egui::Context>) {
        self.about_open = true;
        self.about_tab = crate::aboutui::AboutTab::About;
        self.update_action(CardAction::Check, ctx);
    }

    /// Carries out a button of the card.
    pub fn update_action(&mut self, action: CardAction, ctx: Option<&egui::Context>) {
        let repaint = {
            let ctx = ctx.cloned();
            move || {
                if let Some(c) = &ctx {
                    c.request_repaint();
                }
            }
        };
        let job = self.update.job.clone();
        match action {
            CardAction::Check => {
                job.start_check(self.update.config(), repaint);
            }
            CardAction::Cancel => job.cancel(),
            CardAction::Install => {
                if let Some(release) = job.phase().available().cloned()
                    && self.update.cannot_install().is_none()
                {
                    job.start_install(self.update.config(), release, self.update.target(), repaint);
                }
            }
            CardAction::NotNow => job.set_phase(Phase::Idle),
            CardAction::Restart => {
                if let Phase::Installed(i) = job.phase() {
                    self.update.restart_into = Some(i.path.clone());
                    // The ordinary quit: unsaved documents are asked about first.
                    self.request(Request::Quit);
                }
            }
            CardAction::CopyLink(url) => {
                if let Some(c) = ctx {
                    c.copy_text(url);
                }
                self.message = Some("Copied the address of the release page".into());
            }
        }
    }

    /// Every frame: a restart is forgotten when the person cancelled the quit (the save question).
    pub fn update_restart_tick(&mut self) {
        if self.update.restart_into.is_some() && !self.should_close && self.confirm.is_none() {
            self.update.restart_into = None;
        }
    }

    /// The reminder choice as the settings keep it.
    pub fn update_reminder(&self) -> nvp_update::remind::Reminder {
        nvp_update::remind::Reminder {
            enabled: self.settings.update_reminder,
            last_asked: self.settings.update_asked_day,
            last_checked: self.settings.update_checked_day,
        }
    }

    /// Every frame of a window run: follows a check allowed from the question and, once per run,
    /// asks whether an old version may check (today's date and the release day of this build).
    pub fn update_reminder_tick(&mut self, ctx: Option<&egui::Context>) {
        self.update_reminder_tick_at(
            nvp_update::remind::today(),
            nvp_update::remind::running_release_day(VERSION),
            ctx,
        );
    }

    /// [`Ui::update_reminder_tick`] with the dates given (tests). Sends nothing: it only opens the
    /// question.
    pub fn update_reminder_tick_at(
        &mut self,
        today: Option<i64>,
        release: Option<i64>,
        ctx: Option<&egui::Context>,
    ) {
        self.follow_reminder_check();
        if !self.update.reminder_armed || self.update.reminder_decided {
            return;
        }
        // The question waits until the windows of the start (New Document, recovery, the
        // welcome tour) are answered.
        if self.new_dialog.is_some()
            || self.recovery_dialog.is_some()
            || self.crashed_imports.is_some()
            || self.help.tour.is_some()
        {
            return;
        }
        self.update.reminder_decided = true;
        if nvp_update::remind::should_ask(release, today, &self.update_reminder()) {
            self.update.reminder_open = true;
            self.update.reminder_day = today;
            self.update.reminder_age = nvp_update::remind::age_days(release, today);
            if let Some(c) = ctx {
                c.request_repaint();
            }
        }
    }

    /// A button of the question. Only "Check now" makes a request (one, through the usual job);
    /// every answer is saved with the day, so the question does not come back too soon.
    pub fn answer_update_reminder(&mut self, answer: ReminderAnswer, ctx: Option<&egui::Context>) {
        self.update.reminder_open = false;
        let day = self.update.reminder_day.or_else(nvp_update::remind::today);
        match answer {
            ReminderAnswer::CheckNow => {
                self.settings.update_asked_day = day;
                self.settings.update_checked_day = day;
                self.update.from_reminder = true;
                if !self.update.job.phase().busy() {
                    self.update_action(CardAction::Check, ctx);
                }
                self.message = Some("Looking for a new version…".into());
            }
            ReminderAnswer::Later => {
                self.settings.update_asked_day = day;
            }
            ReminderAnswer::Never => {
                self.settings.update_reminder = false;
                self.message = Some(
                    "No more update reminders. Help > Check for Updates… still checks when you ask."
                        .into(),
                );
            }
        }
        self.settings.save(self.settings_file.as_deref());
    }

    /// A check allowed from the question has an answer: a newer version or a failure becomes a
    /// line in the status bar, "up to date" a passing message. Nothing is installed.
    fn follow_reminder_check(&mut self) {
        if !self.update.from_reminder {
            return;
        }
        let phase = self.update.job.phase();
        if phase.busy() {
            return;
        }
        self.update.from_reminder = false;
        match &phase {
            Phase::Checked(c) if c.update_available() => {
                self.update.notice = Some(format!(
                    "Version {} is available – click for details",
                    c.release.version
                ));
            }
            Phase::Checked(_) => {
                self.message = Some(format!("Norse Vecpixel {VERSION} is up to date"));
            }
            Phase::Failed(e) if e.kind != ErrorKind::Cancelled => {
                self.update.notice =
                    Some("The update check did not work – click for details".into());
            }
            _ => {}
        }
    }

    /// The status bar's update line was clicked: Help > About with the Updates card.
    pub fn open_update_notice(&mut self) {
        self.update.notice = None;
        self.about_open = true;
        self.about_tab = crate::aboutui::AboutTab::About;
    }
}

/// The update question: a small card at the bottom right that does not block the work. Opened
/// once per run by [`Ui::update_reminder_tick`] when this version is old and the person has not
/// turned the reminder off.
pub fn reminder_window(ctx: &egui::Context, app: &mut Ui) {
    if !app.update.reminder_open {
        return;
    }
    let subtitle = match app.update.reminder_age {
        Some(days) => format!("This version ({VERSION}) is {days} days old."),
        None => format!("This version is {VERSION}."),
    };
    let mut answer = None;
    crate::dialogshell::window_beside(ctx, "Check for updates?", "update_reminder")
        .anchor(egui::Align2::RIGHT_BOTTOM, [-16.0, -40.0])
        .show(ctx, |ui| {
            ui.set_max_width(400.0);
            if crate::dialogshell::title_row(ui, "Check for updates?", Some(&subtitle), true) {
                answer = Some(ReminderAnswer::Later);
            }
            ui.label(
                "Norse Vecpixel can ask GitHub once whether a newer version exists. \
                 That is ONE request to api.github.com: it carries no identifier, not your \
                 version and nothing about you or your documents. Nothing is downloaded or \
                 installed unless you choose to in Help > About.",
            );
            ui.weak("You can change this later in Preferences > General.");
            let (never, right) = crate::dialogshell::footer(
                ui,
                |ui| {
                    ui.add(crate::dialogshell::secondary_button(
                        "Never check automatically",
                    ))
                    .on_hover_text("Turns the reminder off; Help > Check for Updates… still works")
                    .clicked()
                },
                |ui| {
                    let now = ui
                        .add(crate::dialogshell::primary_button("Check now"))
                        .on_hover_text("Sends the one request to GitHub now")
                        .clicked();
                    let later = ui
                        .add(crate::dialogshell::secondary_button("Ask me later"))
                        .on_hover_text("Asks again in a week at the earliest")
                        .clicked();
                    if now {
                        Some(ReminderAnswer::CheckNow)
                    } else if later {
                        Some(ReminderAnswer::Later)
                    } else {
                        None
                    }
                },
            );
            if never {
                answer = Some(ReminderAnswer::Never);
            }
            if right.is_some() {
                answer = right;
            }
        });
    if let Some(a) = answer {
        app.answer_update_reminder(a, Some(ctx));
    }
}

/// The address of the release page as selectable text, with a button that copies it (the program never starts a browser).
fn page_line(ui: &mut egui::Ui, url: &str, act: &mut Option<CardAction>) {
    ui.horizontal_wrapped(|ui| {
        ui.add(egui::Label::new(egui::RichText::new(url).monospace().size(11.0)).selectable(true));
        if ui
            .small_button("Copy link")
            .on_hover_text("Copies the address of the release page")
            .clicked()
        {
            *act = Some(CardAction::CopyLink(url.to_string()));
        }
    });
}

/// The card (About window). Returns the button pressed, if any; [`window_card`] carries it out.
pub fn card(ui: &mut egui::Ui, state: &UpdateState) -> Option<CardAction> {
    let t = crate::theme::tokens();
    let phase = state.job.phase();
    if phase.busy() {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(250));
    }
    let mut act = None;
    egui::Frame::new()
        .fill(t.raised)
        .stroke(egui::Stroke::new(1.0, t.hairline))
        .corner_radius(crate::theme::RADIUS)
        .inner_margin(egui::Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(egui::RichText::new("Updates").strong());
            body(ui, state, &phase, &mut act);
        });
    act
}

fn button(
    ui: &mut egui::Ui,
    act: &mut Option<CardAction>,
    text: &str,
    tip: &str,
    a: CardAction,
    primary: bool,
) {
    let r = if primary {
        ui.add(crate::theme::primary_button(text))
    } else {
        ui.add(egui::Button::new(text))
    };
    if r.on_hover_text(tip).clicked() {
        *act = Some(a);
    }
}

fn body(ui: &mut egui::Ui, state: &UpdateState, phase: &Phase, act: &mut Option<CardAction>) {
    let t = crate::theme::tokens();
    match phase {
        Phase::Idle => {
            ui.weak(format!(
                "You have version {VERSION}. Nothing is checked unless you ask: the check is one request to GitHub, \
                 without any data about you or your documents."
            ));
            button(
                ui,
                act,
                "Check for Updates",
                "Asks GitHub for the newest release",
                CardAction::Check,
                true,
            );
        }
        Phase::Checking => {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(14.0));
                ui.weak("Looking for a new version…");
            });
            button(
                ui,
                act,
                "Cancel",
                "Stops the check",
                CardAction::Cancel,
                false,
            );
        }
        Phase::Checked(c) if c.relation == Relation::Newer => {
            let r = &c.release;
            ui.label(
                egui::RichText::new(format!(
                    "Version {} is available (you have {}).",
                    r.version, c.current
                ))
                .strong()
                .color(t.accent),
            );
            let notes = nvp_update::plain_notes(&r.notes, 700);
            if !notes.is_empty() {
                egui::ScrollArea::vertical()
                    .id_salt("update_notes")
                    .max_height(120.0)
                    .show(ui, |ui| {
                        ui.weak(notes);
                    });
            }
            ui.weak("Release notes and downloads:");
            page_line(ui, &state.page(phase), act);
            match state.cannot_install() {
                None => {
                    ui.horizontal_wrapped(|ui| {
                        button(ui, act,
                            "Download and Install",
                            "Downloads the new AppImage, checks its signature and checksum and replaces this one; \
                             the current version is kept next to it as .old",
                            CardAction::Install,
                            true,
                        );
                        button(ui, act, "Not Now", "Closes this message", CardAction::NotNow, false);
                    });
                }
                Some(why) => {
                    ui.label(egui::RichText::new(why).color(t.warning));
                    button(
                        ui,
                        act,
                        "Not Now",
                        "Closes this message",
                        CardAction::NotNow,
                        false,
                    );
                }
            }
        }
        Phase::Checked(c) => {
            if c.relation == Relation::Same {
                ui.label(format!("Norse Vecpixel {} is up to date.", c.current));
            } else {
                ui.label(format!(
                    "You have {}, which is newer than the latest release {}.",
                    c.current, c.release.version
                ));
            }
            button(
                ui,
                act,
                "Check Again",
                "Asks GitHub for the newest release",
                CardAction::Check,
                false,
            );
        }
        Phase::Downloading {
            version,
            done,
            total,
        } => {
            let frac = if *total > 0 {
                (*done as f32 / *total as f32).clamp(0.0, 1.0)
            } else {
                0.0
            };
            ui.weak(format!(
                "Downloading version {version}: {} of {} MB…",
                mb(*done),
                mb(*total)
            ));
            ui.add(
                egui::ProgressBar::new(frac)
                    .desired_width(300.0)
                    .show_percentage(),
            );
            button(
                ui,
                act,
                "Cancel",
                "Stops the download; the installed program stays as it is",
                CardAction::Cancel,
                false,
            );
        }
        Phase::Installed(i) => {
            ui.label(
                egui::RichText::new(format!("Version {} is installed.", i.version))
                    .strong()
                    .color(t.accent),
            );
            ui.weak(format!(
                "Verified: the signature (key {}) and the checksum of the download match.",
                i.key
            ));
            match &i.old {
                Some(old) => ui.weak(format!(
                    "Restart the program to use it. The previous version is kept as {}.",
                    old.display()
                )),
                None => ui.weak("Restart the program to use it."),
            };
            ui.horizontal_wrapped(|ui| {
                button(
                    ui,
                    act,
                    "Restart Now",
                    "Quits (unsaved documents are asked about first) and starts the new version",
                    CardAction::Restart,
                    true,
                );
                button(
                    ui,
                    act,
                    "Later",
                    "The new version starts the next time you open the program",
                    CardAction::NotNow,
                    false,
                );
            });
        }
        Phase::Failed(e) => {
            if e.kind == ErrorKind::Cancelled {
                ui.weak("Cancelled. Nothing was changed.");
            } else {
                ui.label(egui::RichText::new("The update did not work.").color(t.danger));
                ui.label(error_text(e.kind));
                ui.add(
                    egui::Label::new(egui::RichText::new(&e.detail).small().weak())
                        .selectable(true),
                );
            }
            if matches!(
                e.kind,
                ErrorKind::BadSignature
                    | ErrorKind::Checksum
                    | ErrorKind::NoAsset
                    | ErrorKind::NotWritable
                    | ErrorKind::NotAppImage
                    | ErrorKind::NoTrustedKeys
            ) {
                ui.weak("Release page:");
                page_line(ui, &state.page(phase), act);
            }
            button(
                ui,
                act,
                "Try Again",
                "Asks GitHub for the newest release again",
                CardAction::Check,
                true,
            );
        }
    }
}

/// Draws the card and carries out its button.
pub fn window_card(ui: &mut egui::Ui, app: &mut Ui) {
    if let Some(a) = card(ui, &app.update) {
        let ctx = ui.ctx().clone();
        app.update_action(a, Some(&ctx));
    }
}

/// Phases for the window tests (`menus.rs` naming tests).
#[cfg(test)]
pub mod tests_support {
    use nvp_update::{Check, Installed, Phase, Relation, Release};

    pub fn release(version: &str) -> Release {
        Release {
            version: version.into(),
            tag: format!("v{version}"),
            name: String::new(),
            notes: "## New\n- Faster export".into(),
            page_url: format!(
                "https://github.com/Norse-Software/NorseVecPixel/releases/tag/v{version}"
            ),
            prerelease: true,
            asset: None,
            sums: None,
            sig: None,
        }
    }

    pub fn checked(relation: Relation) -> Phase {
        Phase::Checked(Box::new(Check {
            current: super::VERSION.into(),
            release: release("26.12.1"),
            relation,
        }))
    }

    pub fn newer() -> Phase {
        checked(Relation::Newer)
    }

    pub fn installed() -> Phase {
        Phase::Installed(Box::new(Installed {
            path: "/apps/NorseVecpixel.AppImage".into(),
            old: Some("/apps/NorseVecpixel.AppImage.old".into()),
            version: "26.12.1".into(),
            key: "test".into(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::tests_support::{checked, installed};
    use super::*;
    use egui::accesskit::Role;
    use nvp_update::{Error, Feed, Installed};
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    /// Every text and control name the card shows in this phase.
    fn texts(state: &UpdateState) -> (Vec<String>, Vec<String>) {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(700.0, 700.0),
            )),
            ..Default::default()
        };
        let (mut words, mut buttons) = (Vec::new(), Vec::new());
        for _ in 0..2 {
            let mut out = ctx.run_ui(raw.clone(), |ui| {
                let _ = card(ui, state);
            });
            out.textures_delta.clear();
            let Some(update) = out.platform_output.accesskit_update else {
                continue;
            };
            words.clear();
            buttons.clear();
            for (_, node) in &update.nodes {
                let text = node
                    .label()
                    .or(node.value())
                    .unwrap_or_default()
                    .to_string();
                if node.role() == Role::Button {
                    buttons.push(text);
                } else if !text.is_empty() {
                    words.push(text);
                }
            }
        }
        buttons.sort();
        (words, buttons)
    }

    fn has(words: &[String], part: &str) -> bool {
        words.iter().any(|w| w.contains(part))
    }

    fn state_with(phase: Phase) -> UpdateState {
        let s = UpdateState {
            target: Some(Target::from_env(None)),
            ..Default::default()
        };
        s.job.set_phase(phase);
        s
    }

    #[test]
    fn every_state_has_its_words_and_buttons() {
        let (w, b) = texts(&state_with(Phase::Idle));
        assert!(
            has(&w, VERSION) && has(&w, "Nothing is checked unless you ask"),
            "{w:?}"
        );
        assert_eq!(b, ["Check for Updates"]);

        let (w, b) = texts(&state_with(Phase::Checking));
        assert!(has(&w, "Looking for a new version"), "{w:?}");
        assert_eq!(b, ["Cancel"]);

        let (w, b) = texts(&state_with(checked(Relation::Same)));
        assert!(has(&w, "is up to date"), "{w:?}");
        assert_eq!(b, ["Check Again"]);
        let (w, _) = texts(&state_with(checked(Relation::Older)));
        assert!(has(&w, "newer than the latest release"), "{w:?}");

        // A newer version, but this build trusts no key: no install button, the reason and the page as text.
        let (w, b) = texts(&state_with(checked(Relation::Newer)));
        assert!(
            has(&w, "Version 26.12.1 is available") && has(&w, "cannot be installed yet"),
            "{w:?}"
        );
        assert!(
            has(&w, "releases/tag/v26.12.1") && has(&w, "Faster export"),
            "{w:?}"
        );
        assert_eq!(b, ["Copy link", "Not Now"]);

        let (w, b) = texts(&state_with(Phase::Downloading {
            version: "26.12.1".into(),
            done: 1 << 20,
            total: 4 << 20,
        }));
        assert!(
            has(&w, "Downloading version 26.12.1: 1.0 of 4.0 MB"),
            "{w:?}"
        );
        assert_eq!(b, ["Cancel"]);

        let (w, b) = texts(&state_with(installed()));
        assert!(
            has(&w, "Version 26.12.1 is installed")
                && has(&w, "Verified")
                && has(&w, "Restart the program"),
            "{w:?}"
        );
        assert!(has(&w, "AppImage.old"), "{w:?}");
        assert_eq!(b, ["Later", "Restart Now"]);

        for (kind, part) in [
            (ErrorKind::Network, "No connection"),
            (ErrorKind::NoTrustedKeys, "cannot be installed yet"),
            (
                ErrorKind::BadSignature,
                "signature of the release is not valid",
            ),
            (ErrorKind::NotAppImage, "does not run from an AppImage"),
        ] {
            let (w, b) = texts(&state_with(Phase::Failed(Error::new(kind, "detail text"))));
            assert!(has(&w, part) && has(&w, "detail text"), "{kind:?}: {w:?}");
            assert!(b.contains(&"Try Again".to_string()), "{kind:?}: {b:?}");
            assert_eq!(
                b.contains(&"Copy link".to_string()),
                kind != ErrorKind::Network,
                "{kind:?}"
            );
        }
        let (w, _) = texts(&state_with(Phase::Failed(Error::new(
            ErrorKind::Cancelled,
            "x",
        ))));
        assert!(has(&w, "Nothing was changed"), "{w:?}");
        for k in ErrorKind::ALL {
            assert!(!error_text(k).is_empty());
        }
    }

    /// One version everywhere: the AppStream release entry names the version the program reports.
    #[test]
    fn the_metainfo_release_is_this_version() {
        let meta = include_str!("../../../assets/no.norsesoftware.norsevecpixel.metainfo.xml");
        assert!(
            meta.contains(&format!("<release version=\"{VERSION}\"")),
            "add a <release> for {VERSION}"
        );
        assert!(
            nvp_update::Version::parse(VERSION).is_some(),
            "{VERSION} is a YEAR.MONTH.N[-tag] version"
        );
    }

    #[test]
    fn reasons_not_to_install() {
        let d = std::env::temp_dir().join(format!("nvp-update-ui-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("NorseVecpixel-1-x86_64.AppImage");
        std::fs::write(&f, b"x").unwrap();
        let mut s = UpdateState {
            target: Some(Target::from_env(Some(f.clone().into()))),
            ..Default::default()
        };
        assert!(
            s.cannot_install()
                .unwrap()
                .contains("trusts no release signing key"),
            "no trusted key in unit tests unless a test sets one"
        );
        // The Ed25519 base point: a valid public key that no one signs with.
        let keys = nvp_update::TrustedKeys::parse(
            "release t WGZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY=\n",
        )
        .unwrap();
        s.config = Some(Config {
            keys,
            ..Config::vecpixel(VERSION)
        });
        assert_eq!(s.cannot_install(), None);
        s.target = Some(Target::from_env(None));
        assert!(
            s.cannot_install()
                .unwrap()
                .contains("does not run from an AppImage")
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_menu_opens_about_and_checks_against_a_local_server_only_when_asked() {
        // A one-route server on 127.0.0.1 that answers like GitHub's release list.
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
        let body = format!(
            r#"[{{"tag_name":"v99.1.1-alpha","html_url":"{base}/page","draft":false,"prerelease":true,"body":"Big news","assets":[]}}]"#
        );
        let requests = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let r2 = requests.clone();
        std::thread::spawn(move || {
            for c in l.incoming().flatten() {
                r2.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let mut r = BufReader::new(c.try_clone().unwrap());
                let mut line = String::new();
                while r.read_line(&mut line).unwrap_or(0) > 0 && line != "\r\n" {
                    line.clear();
                }
                let mut w = c;
                let _ = write!(
                    w,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        let mut app = Ui::demo();
        app.update.config = Some(Config {
            feed: Feed::Url(format!("{base}/repos/o/r")),
            prerelease: true,
            ..Config::vecpixel(VERSION)
        });
        app.update.target = Some(Target::from_env(None));
        assert!(!app.about_open);
        assert_eq!(app.update.job.phase(), Phase::Idle, "nothing at start");
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert_eq!(
            requests.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "no request until asked"
        );
        app.check_for_updates(None);
        assert!(app.about_open);
        let mut phase = app.update.job.phase();
        for _ in 0..500 {
            if !phase.busy() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
            phase = app.update.job.phase();
        }
        assert_eq!(
            phase.available().map(|r| r.version.as_str()),
            Some("99.1.1-alpha"),
            "{phase:?}"
        );
        // Install is refused here (no key, not an AppImage): the button is not offered and the action does nothing.
        app.update_action(CardAction::Install, None);
        assert!(app.update.job.phase().available().is_some());
        app.update_action(CardAction::NotNow, None);
        assert_eq!(app.update.job.phase(), Phase::Idle);
    }

    /// A server on 127.0.0.1 that answers like GitHub's release list with a newer pre-release and
    /// counts the requests it gets.
    fn counting_server() -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
        let body = format!(
            r#"[{{"tag_name":"v99.1.1-alpha","html_url":"{base}/page","draft":false,"prerelease":true,"body":"","assets":[]}}]"#
        );
        let requests = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let r2 = requests.clone();
        std::thread::spawn(move || {
            for c in l.incoming().flatten() {
                r2.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let mut r = BufReader::new(c.try_clone().unwrap());
                let mut line = String::new();
                while r.read_line(&mut line).unwrap_or(0) > 0 && line != "\r\n" {
                    line.clear();
                }
                let mut w = c;
                let _ = write!(
                    w,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        (format!("{base}/repos/o/r"), requests)
    }

    /// A window run (armed reminder) of an old build, checking against `feed`.
    fn reminder_app(feed: &str) -> Ui {
        let mut app = Ui::demo();
        app.update.config = Some(Config {
            feed: Feed::Url(feed.into()),
            prerelease: true,
            ..Config::vecpixel(VERSION)
        });
        app.update.target = Some(Target::from_env(None));
        app.update.reminder_armed = true;
        app
    }

    fn wait_idle(app: &Ui) {
        for _ in 0..500 {
            if !app.update.job.phase().busy() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    const RELEASE: i64 = 20_800;

    /// A new run of the same program (the settings are kept, the per-run flags are not).
    fn restart(app: &mut Ui) {
        app.update.reminder_decided = false;
        app.update.reminder_open = false;
    }

    #[test]
    fn the_reminder_asks_only_when_old_and_sends_nothing_before_check_now() {
        let (feed, requests) = counting_server();
        let count = || requests.load(std::sync::atomic::Ordering::SeqCst);
        let mut app = reminder_app(&feed);
        // Young version: no question.
        app.update_reminder_tick_at(Some(RELEASE + 60), Some(RELEASE), None);
        assert!(!app.update.reminder_open);
        assert!(app.update.reminder_decided, "considered once per run");
        // Old version, but the startup New Document window is open: the question waits.
        restart(&mut app);
        app.new_dialog = Some(crate::newdoc::NewDocDialog::default());
        app.update_reminder_tick_at(Some(RELEASE + 61), Some(RELEASE), None);
        assert!(!app.update.reminder_open && !app.update.reminder_decided);
        app.new_dialog = None;
        app.update_reminder_tick_at(Some(RELEASE + 61), Some(RELEASE), None);
        assert!(app.update.reminder_open);
        assert_eq!(app.update.reminder_age, Some(61));
        // Many frames with the question open: still nothing sent, it opens once.
        for _ in 0..5 {
            app.update_reminder_tick_at(Some(RELEASE + 61), Some(RELEASE), None);
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert_eq!(count(), 0, "a question is no request");
        // Ask me later: saved, nothing sent, not asked again for a week.
        app.answer_update_reminder(ReminderAnswer::Later, None);
        assert!(!app.update.reminder_open);
        assert_eq!(app.settings.update_asked_day, Some(RELEASE + 61));
        assert_eq!(app.update.job.phase(), Phase::Idle);
        restart(&mut app);
        app.update_reminder_tick_at(Some(RELEASE + 67), Some(RELEASE), None);
        assert!(!app.update.reminder_open, "six days later");
        restart(&mut app);
        app.update_reminder_tick_at(Some(RELEASE + 68), Some(RELEASE), None);
        assert!(app.update.reminder_open, "a week later");
        // Never check automatically: saved, nothing sent, never asked again.
        app.answer_update_reminder(ReminderAnswer::Never, None);
        assert!(!app.settings.update_reminder);
        for d in [100, 1000, 10_000] {
            restart(&mut app);
            app.update_reminder_tick_at(Some(RELEASE + d), Some(RELEASE), None);
            assert!(!app.update.reminder_open);
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert_eq!(count(), 0, "nothing sent without consent");
        assert_eq!(app.update.job.phase(), Phase::Idle);
        assert!(app.update.notice.is_none());
    }

    #[test]
    fn check_now_makes_one_request_and_a_newer_version_becomes_a_status_line() {
        let (feed, requests) = counting_server();
        let mut app = reminder_app(&feed);
        app.update_reminder_tick_at(Some(RELEASE + 90), Some(RELEASE), None);
        assert!(app.update.reminder_open);
        assert_eq!(requests.load(std::sync::atomic::Ordering::SeqCst), 0);
        app.answer_update_reminder(ReminderAnswer::CheckNow, None);
        assert_eq!(app.settings.update_checked_day, Some(RELEASE + 90));
        assert!(!app.about_open, "the check runs without opening a window");
        wait_idle(&app);
        app.update_reminder_tick_at(Some(RELEASE + 90), Some(RELEASE), None);
        assert_eq!(requests.load(std::sync::atomic::Ordering::SeqCst), 1);
        let notice = app.update.notice.clone().unwrap_or_default();
        assert!(notice.contains("99.1.1-alpha"), "{notice:?}");
        assert!(
            app.update.job.phase().available().is_some(),
            "found, not installed"
        );
        app.open_update_notice();
        assert!(app.about_open && app.update.notice.is_none());
        // The next question waits 30 days after a check.
        restart(&mut app);
        app.update_reminder_tick_at(Some(RELEASE + 110), Some(RELEASE), None);
        assert!(!app.update.reminder_open);
        restart(&mut app);
        app.update_reminder_tick_at(Some(RELEASE + 120), Some(RELEASE), None);
        assert!(app.update.reminder_open);
    }

    #[test]
    fn a_failed_check_from_the_reminder_is_a_status_line_too() {
        // Nothing listens on this port.
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let mut app = reminder_app(&format!("http://127.0.0.1:{port}/repos/o/r"));
        app.update_reminder_tick_at(Some(RELEASE + 90), Some(RELEASE), None);
        app.answer_update_reminder(ReminderAnswer::CheckNow, None);
        wait_idle(&app);
        app.update_reminder_tick_at(Some(RELEASE + 90), Some(RELEASE), None);
        assert!(
            app.update
                .notice
                .as_deref()
                .is_some_and(|n| n.contains("did not work")),
            "{:?}",
            app.update.notice
        );
        assert!(matches!(app.update.job.phase(), Phase::Failed(e) if e.kind == ErrorKind::Network));
    }

    #[test]
    fn without_a_window_run_the_reminder_never_asks() {
        // Tests and headless runs do not arm the reminder.
        let mut app = Ui::demo();
        assert!(!app.update.reminder_armed);
        app.update_reminder_tick_at(Some(RELEASE + 5000), Some(RELEASE), None);
        assert!(!app.update.reminder_open);
        // A wrong clock: before the release, or unknown.
        let mut app = reminder_app("http://127.0.0.1:9/x");
        app.update_reminder_tick_at(Some(RELEASE - 3000), Some(RELEASE), None);
        assert!(!app.update.reminder_open);
        restart(&mut app);
        app.update_reminder_tick_at(None, Some(RELEASE), None);
        assert!(!app.update.reminder_open);
    }

    #[test]
    fn the_question_names_its_buttons_and_says_what_is_sent() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut app = Ui::demo();
        app.update.reminder_open = true;
        app.update.reminder_age = Some(75);
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            )),
            ..Default::default()
        };
        let (mut words, mut buttons) = (Vec::new(), Vec::new());
        for _ in 0..3 {
            let mut out = ctx.run_ui(raw.clone(), |ui| reminder_window(ui.ctx(), &mut app));
            out.textures_delta.clear();
            let Some(update) = out.platform_output.accesskit_update else {
                continue;
            };
            words.clear();
            buttons.clear();
            for (_, node) in &update.nodes {
                let text = node
                    .label()
                    .or(node.value())
                    .unwrap_or_default()
                    .to_string();
                if node.role() == Role::Button {
                    buttons.push(text);
                } else if !text.is_empty() {
                    words.push(text);
                }
            }
        }
        buttons.sort();
        assert_eq!(
            buttons,
            [
                "Ask me later",
                "Check now",
                "Close",
                "Never check automatically"
            ]
        );
        assert!(
            has(&words, "api.github.com") && has(&words, "no identifier"),
            "{words:?}"
        );
        assert!(has(&words, "75 days old"), "{words:?}");
        assert!(app.update.reminder_open, "drawing it answers nothing");
        assert_eq!(app.update.job.phase(), Phase::Idle);
    }

    #[test]
    fn a_rate_limit_has_its_own_words() {
        assert!(error_text(ErrorKind::RateLimited).contains("limits how often"));
    }

    #[test]
    fn restart_waits_for_the_quit_and_is_forgotten_when_it_is_cancelled() {
        let mut app = Ui::demo();
        let installed = Installed {
            path: "/a/X.AppImage".into(),
            old: None,
            version: "2".into(),
            key: "k".into(),
        };
        app.update
            .job
            .set_phase(Phase::Installed(Box::new(installed)));
        app.update_action(CardAction::Restart, None);
        assert_eq!(
            app.update.restart_into,
            Some(PathBuf::from("/a/X.AppImage"))
        );
        assert!(app.should_close || app.confirm.is_some());
        if app.confirm.is_some() {
            app.confirm = None; // The person cancelled the save question.
            app.update_restart_tick();
            assert_eq!(app.update.restart_into, None);
        }
    }
}
