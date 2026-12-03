//! Help > About: who made the program, under which licence, and the licences of everything it
//! is built from (their copyright notices must travel with the program).

use std::sync::OnceLock;

use crate::app::Ui;

/// The program's own licence.
const LICENSE: &str = include_str!("../../../LICENSE");
/// The licence texts of all third-party crates, made by `tools/licenses.py`: sections that
/// start with a `==== ` line naming the crates the text belongs to.
const NOTICES: &str = include_str!("../../../assets/THIRD_PARTY_NOTICES.txt");

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum AboutTab {
    #[default]
    About,
    Licences,
}

/// One section of the notices: the crates and their licence text.
pub struct Notice {
    pub crates: Vec<String>,
    pub text: String,
}

/// The notices split into sections (once).
pub fn notices() -> &'static [Notice] {
    static PARSED: OnceLock<Vec<Notice>> = OnceLock::new();
    PARSED.get_or_init(|| parse_notices(NOTICES))
}

fn parse_notices(text: &str) -> Vec<Notice> {
    let mut out: Vec<Notice> = Vec::new();
    for line in text.lines() {
        if let Some(head) = line.strip_prefix("==== ") {
            out.push(Notice {
                crates: head.split(", ").map(str::to_string).collect(),
                text: String::new(),
            });
        } else if let Some(last) = out.last_mut() {
            last.text.push_str(line);
            last.text.push('\n');
        }
    }
    for n in &mut out {
        n.text = n.text.trim().to_string();
    }
    out
}

/// A short title for a section: the first crates and how many more there are.
fn title(n: &Notice) -> String {
    match n.crates.len() {
        0 => "Licence".to_string(),
        1..=3 => n.crates.join(", "),
        k => format!(
            "{}, {}, {} and {} more",
            n.crates[0],
            n.crates[1],
            n.crates[2],
            k - 3
        ),
    }
}

pub fn window(ctx: &egui::Context, app: &mut Ui) {
    if !app.about_open {
        return;
    }
    let mut open = true;
    let win_id = egui::Id::new("About Norse Vecpixel");
    crate::dialogshell::tool(ctx, win_id, egui::Window::new("About Norse Vecpixel"))
        .default_size([540.0, 600.0])
        .show(ctx, |ui| {
            if crate::dialogshell::title_row(ui, "About Norse Vecpixel", None, true) {
                open = false;
            }
            ui.horizontal(|ui| {
                for (tab, name) in [(AboutTab::About, "About"), (AboutTab::Licences, "Licences")] {
                    ui.selectable_value(&mut app.about_tab, tab, name);
                }
            });
            ui.separator();
            match app.about_tab {
                AboutTab::About => {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            about_page(ui);
                            ui.add_space(8.0);
                            crate::updateui::window_card(ui, app);
                        });
                }
                AboutTab::Licences => licence_page(ui),
            }
        });
    app.about_open = open;
}

fn about_page(ui: &mut egui::Ui) {
    crate::recentui::logo_with_name(ui, 64.0);
    powered_by(ui);
    ui.add_space(4.0);
    ui.label(format!("Version {}", crate::updateui::VERSION));
    ui.add_space(6.0);
    ui.label("A modular graphics editor for Linux: vector, pixel and layout work in one program.");
    ui.add_space(6.0);
    ui.label("Made by Norse Software");
    ui.label("Publisher: Norse Software");
    ui.add_space(6.0);
    ui.label("Free software under the MIT licence (see Licences).");
    ui.add_space(6.0);
    ui.weak("Nothing you do in the program is sent anywhere. The only network use is the AI services you set up yourself, and only after you confirm each request, and the update check below, only when you press its button.");
}

/// "Powered by Norse RustGuard": the crash guard the program carries (`crates/nvp-guard`, a
/// trimmed copy), small, under the program's own wordmark, with its wordmark in the look's colours.
fn powered_by(ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.label(
            egui::RichText::new("Powered by")
                .size(11.0)
                .color(crate::theme::tokens().text_dim),
        );
        ui.add(crate::icons::rustguard_wordmark(13.0).alt_text("Norse RustGuard"))
            .on_hover_text(
                "Norse RustGuard: catches internal errors in file readers and keeps a crash log",
            );
        if let Some(g) = nvp_guard::global()
            && ui
                .small_button("Copy crash report")
                .on_hover_text(
                    "Copies the program version and the newest part of the crash log, with your \
                     home folder, user and computer names removed. Files that stopped the program \
                     appear only by their kind (for example svg), never by name or folder",
                )
                .clicked()
        {
            ui.ctx().copy_text(g.bug_report(32 * 1024));
        }
    });
}

/// The licence of Norse RustGuard, a trimmed copy of which is `crates/nvp-guard` (not a crate from
/// crates.io, so `tools/licenses.py` adds it to the notices by hand as well).
const GUARD_LICENSE: &str = include_str!("../../nvp-guard/LICENSE-MIT");

fn licence_page(ui: &mut egui::Ui) {
    // Scrolls both ways: a long section title or licence line scrolls sideways instead of
    // making the window wider than on the About tab.
    egui::ScrollArea::both()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::CollapsingHeader::new("Norse Vecpixel (MIT)")
                .default_open(true)
                .show(ui, |ui| {
                    ui.add(egui::Label::new(
                        egui::RichText::new(LICENSE).monospace().size(11.0),
                    ));
                });
            egui::CollapsingHeader::new("Norse RustGuard (MIT, trimmed copy as nvp-guard)")
                .default_open(false)
                .show(ui, |ui| {
                    ui.add(egui::Label::new(
                        egui::RichText::new(GUARD_LICENSE).monospace().size(11.0),
                    ));
                });
            ui.add_space(4.0);
            ui.label("Icons: own work of Norse Software (MIT, the licence above).");
            ui.add_space(4.0);
            ui.strong("Built with");
            ui.weak(
                "The licences of the libraries the program is made from, as they ask to be shown:",
            );
            for (i, n) in notices().iter().enumerate() {
                egui::CollapsingHeader::new(title(n))
                    .id_salt(("notice", i))
                    .show(ui, |ui| {
                        if n.crates.len() > 3 {
                            ui.weak(n.crates.join(", "));
                        }
                        ui.add(egui::Label::new(
                            egui::RichText::new(&n.text).monospace().size(11.0),
                        ));
                    });
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_notices_are_split_into_sections_that_name_their_crates() {
        let n = notices();
        assert!(n.len() > 100, "{} sections", n.len());
        assert!(n.iter().all(|s| !s.crates.is_empty() && !s.text.is_empty()));
        assert!(
            n.iter().any(|s| s.text.contains("egui 0.36")),
            "egui is listed (its source has no licence file of its own)"
        );
        assert!(
            n.iter()
                .any(|s| s.text.contains("Permission is hereby granted")),
            "the MIT text is there"
        );
        assert!(LICENSE.starts_with("MIT License"));
    }

    /// The window on `tab` after a few frames.
    fn about_rect(ctx: &egui::Context, app: &mut Ui, tab: AboutTab) -> egui::Rect {
        app.about_open = true;
        app.about_tab = tab;
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1400.0, 1000.0),
            )),
            ..Default::default()
        };
        for _ in 0..4 {
            let mut out = ctx.run_ui(raw.clone(), |e| {
                let ctx = e.ctx().clone();
                crate::theme::apply(&ctx, crate::theme::Mode::Dark);
                window(&ctx, app);
            });
            out.textures_delta.clear();
        }
        ctx.memory(|m| m.area_rect(egui::Id::new("About Norse Vecpixel")))
            .expect("shown")
    }

    /// Switching between About and Licences never changes the window's size.
    #[test]
    fn the_about_window_keeps_its_size_on_both_tabs() {
        let ctx = egui::Context::default();
        let mut app = Ui::new();
        let about = about_rect(&ctx, &mut app, AboutTab::About);
        let licences = about_rect(&ctx, &mut app, AboutTab::Licences);
        let back = about_rect(&ctx, &mut app, AboutTab::About);
        assert!(
            (about.size() - licences.size()).length() < 0.5
                && (about.size() - back.size()).length() < 0.5,
            "{about:?} {licences:?} {back:?}"
        );
    }
}
