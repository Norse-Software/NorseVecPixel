//! A quiet hint when a pen tablet may be mapped across several screens.
//!
//! Many compositors map a tablet over the whole desktop layout by default. With more than one
//! screen the tablet's millimetres then stand for different distances on the two axes, which
//! makes strokes less even in one direction. The program cannot change that (and never tries);
//! it only says where the setting is. Detection uses what the program already has: whether the
//! Wayland pen protocol has reported a pen, the screens the Wayland connection announces
//! (`wl_output`, read in `tablet.rs`), and the size of the window's own screen from egui.

/// One screen as the compositor announces it, in logical points of the desktop layout.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Output {
    /// The connector name (`DP-1`, `HDMI-A-1`), empty when the compositor does not say.
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// The desktop the program runs on, as far as the hint cares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Desktop {
    Hyprland,
    Kde,
    Gnome,
    Other,
}

impl Desktop {
    /// Reads `XDG_CURRENT_DESKTOP` (a `:` separated list, any case).
    pub fn from_name(value: &str) -> Desktop {
        for part in value.split(':') {
            match part.trim().to_ascii_lowercase().as_str() {
                "hyprland" => return Desktop::Hyprland,
                "kde" | "plasma" => return Desktop::Kde,
                "gnome" | "gnome-classic" | "ubuntu" => return Desktop::Gnome,
                _ => {}
            }
        }
        Desktop::Other
    }

    pub fn from_env() -> Desktop {
        Desktop::from_name(&std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default())
    }
}

/// How much the shapes may differ before the layout counts as "much wider or taller" than the
/// window's screen.
const ASPECT_SLACK: f32 = 1.2;

/// True when a tablet mapped over the whole layout would be stretched differently from the
/// window's screen: more than one screen, or a layout whose shape differs a lot from the
/// shape of the screen the window is on (`window_screen`, logical size).
pub fn layout_spans_screens(outputs: &[Output], window_screen: Option<(f32, f32)>) -> bool {
    let real: Vec<&Output> = outputs
        .iter()
        .filter(|o| o.width > 0 && o.height > 0)
        .collect();
    if real.len() > 1 {
        return true;
    }
    let (Some(o), Some((w, h))) = (real.first(), window_screen) else {
        return false;
    };
    if !(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0) {
        return false;
    }
    let layout = o.width as f32 / o.height as f32;
    let screen = w / h;
    let ratio = (layout / screen).max(screen / layout);
    ratio > ASPECT_SLACK
}

/// Whether the hint applies at all: a pen has been seen on Wayland and the layout spans
/// several screens (or is shaped very differently from the window's screen).
pub fn hint_applies(
    wayland_pen_seen: bool,
    outputs: &[Output],
    window_screen: Option<(f32, f32)>,
) -> bool {
    wayland_pen_seen && layout_spans_screens(outputs, window_screen)
}

impl crate::app::Ui {
    /// The pen has been seen on Wayland (samples only come from the Wayland tablet protocol)
    /// and its tablet may be mapped across several screens.
    pub fn pen_map_hint_applies(&self) -> bool {
        hint_applies(self.stylus.samples > 0, &self.pen_outputs, self.pen_screen)
    }

    /// The hint near the pen settings is shown (it applies and was not dismissed).
    pub fn pen_map_hint_shown(&self) -> bool {
        !self.settings.pen_map_hint_hidden && self.pen_map_hint_applies()
    }

    /// The dismissible hint near the pen settings; stores a dismissal at once.
    pub fn pen_map_hint(&mut self, ui: &mut egui::Ui) {
        if !self.pen_map_hint_shown() {
            return;
        }
        if dismissible(ui, self.pen_desktop, &self.pen_outputs) {
            self.settings.pen_map_hint_hidden = true;
            self.settings.save(self.settings_file.as_deref());
        }
    }
}

/// Labels of the Hyprland snippets: the Lua form first, the classic form second.
pub const HYPR_LUA: &str = "Hyprland (Lua config, hyprland.lua)";
pub const HYPR_CONF: &str = "Hyprland (classic hyprland.conf)";

/// The words of the hint.
pub const GENERAL: &str = "The pen may be mapped across all your screens, which makes strokes \
     less even in one direction. Map the tablet to one screen in your desktop's settings.";

/// What the hint says for one desktop: a sentence on where the setting is and, for desktops
/// set up in a text file, snippets to copy (label, text).
#[derive(Clone, Debug, PartialEq)]
pub struct HowTo {
    pub where_: String,
    pub snippets: Vec<(String, String)>,
}

/// The advice for `desktop`. `outputs` gives the screen names used in snippets.
pub fn how_to(desktop: Desktop, outputs: &[Output]) -> HowTo {
    match desktop {
        Desktop::Hyprland => {
            let name = outputs
                .iter()
                .map(|o| o.name.trim())
                .find(|n| {
                    !n.is_empty()
                        && n.chars()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                })
                .unwrap_or("DP-1");
            let names: Vec<&str> = outputs
                .iter()
                .map(|o| o.name.trim())
                .filter(|n| !n.is_empty())
                .collect();
            let mut where_ = String::from(
                "Hyprland: set the tablet's output in your Hyprland configuration (put the \
                 name of the screen you draw on).",
            );
            if !names.is_empty() {
                where_.push_str(&format!(" Your screens: {}.", names.join(", ")));
            }
            where_.push_str(
                " With a modular configuration, put it in any file your hyprland.lua loads \
                 (for example your general or input module). More: the page \"Tablets\" of \
                 the Hyprland wiki.",
            );
            HowTo {
                where_,
                snippets: vec![
                    (
                        HYPR_LUA.into(),
                        format!(
                            "hl.config({{\n    input = {{\n        tablet = {{\n            \
                             output = \"{name}\",\n        }},\n    }},\n}})"
                        ),
                    ),
                    (
                        HYPR_CONF.into(),
                        format!("input {{\n    tablet {{\n        output = {name}\n    }}\n}}"),
                    ),
                ],
            }
        }
        Desktop::Kde => HowTo {
            where_: "KDE Plasma: System Settings > Drawing Tablet > Output (pick one screen)."
                .into(),
            snippets: Vec::new(),
        },
        Desktop::Gnome => HowTo {
            where_: "GNOME: Settings > Wacom Tablet > Map to Monitor (pick one screen).".into(),
            snippets: Vec::new(),
        },
        Desktop::Other => HowTo {
            where_: "Look for a tablet or pen page in your desktop's settings and map the \
                     tablet to the screen you draw on."
                .into(),
            snippets: Vec::new(),
        },
    }
}

/// Draws the advice: the sentence, the desktop's way, snippets as selectable text with a Copy
/// button each. Nothing is run and nothing is written.
pub fn advice(ui: &mut egui::Ui, desktop: Desktop, outputs: &[Output]) {
    use crate::theme::Named;
    ui.label(GENERAL);
    let how = how_to(desktop, outputs);
    ui.label(how.where_);
    for (label, text) in &how.snippets {
        ui.horizontal(|ui| {
            ui.weak(label.as_str());
            if ui
                .add(crate::dialogshell::secondary_button("Copy"))
                .named(&format!("Copy {label} snippet"))
                .clicked()
            {
                ui.ctx().copy_text(text.clone());
            }
        });
        let mut shown = text.as_str();
        ui.add(
            egui::TextEdit::multiline(&mut shown)
                .code_editor()
                .desired_rows(text.lines().count())
                .desired_width(f32::INFINITY),
        )
        .named(&format!("{label} snippet"));
    }
}

/// The small hint near the pen settings: the advice plus "Do not show again". Returns true
/// when the person dismissed it (the caller stores that in the settings).
pub fn dismissible(ui: &mut egui::Ui, desktop: Desktop, outputs: &[Output]) -> bool {
    use crate::theme::Named;
    ui.separator();
    ui.label(egui::RichText::new("Pen mapping").color(crate::theme::tokens().text_dim));
    advice(ui, desktop, outputs);
    ui.add(crate::dialogshell::secondary_button("Do not show again"))
        .named("Do not show the pen mapping hint again")
        .clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn out(name: &str, x: i32, w: i32, h: i32) -> Output {
        Output {
            name: name.into(),
            x,
            y: 0,
            width: w,
            height: h,
        }
    }

    #[test]
    fn several_screens_or_a_differently_shaped_layout_need_the_hint() {
        let two = [
            out("DP-1", 0, 2560, 1440),
            out("HDMI-A-1", 2560, 1920, 1080),
        ];
        assert!(layout_spans_screens(&two, None));
        assert!(hint_applies(true, &two, Some((2560.0, 1440.0))));
        // No pen seen: nothing to say.
        assert!(!hint_applies(false, &two, Some((2560.0, 1440.0))));
        // One screen whose shape matches the window's screen.
        let one = [out("DP-1", 0, 2560, 1440)];
        assert!(!layout_spans_screens(&one, Some((2560.0, 1440.0))));
        assert!(!layout_spans_screens(&one, None));
        // One announced layout far wider than the window's screen.
        let wide = [out("", 0, 5120, 1440)];
        assert!(layout_spans_screens(&wide, Some((2560.0, 1440.0))));
        // Nothing known, empty or odd sizes: no hint.
        assert!(!layout_spans_screens(&[], Some((1.0, 1.0))));
        let odd = [out("A", 0, 0, 0), out("B", 0, 1920, 1080)];
        assert!(!layout_spans_screens(&odd, Some((1920.0, 1080.0))));
        assert!(!layout_spans_screens(&one, Some((f32::NAN, 0.0))));
    }

    #[test]
    fn the_first_copy_button_copies_the_lua_form() {
        let outs = [
            out("DP-3", 0, 2560, 1440),
            out("HDMI-A-1", 2560, 1920, 1080),
        ];
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 900.0),
            )),
            ..Default::default()
        };
        // The copy buttons from top to bottom.
        let mut first = ctx.run_ui(raw.clone(), |ui| advice(ui, Desktop::Hyprland, &outs));
        first.textures_delta.clear();
        let update = first.platform_output.accesskit_update.expect("accesskit");
        let mut copies: Vec<(f64, f64, f64, String)> = update
            .nodes
            .iter()
            .filter_map(|(_, n)| {
                let l = n.label()?.to_string();
                let b = n.bounds()?;
                l.starts_with("Copy ")
                    .then(|| (b.y0, (b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0, l))
            })
            .collect();
        copies.sort_by(|a, b| a.0.total_cmp(&b.0));
        assert_eq!(copies.len(), 2);
        assert!(copies[0].3.contains(HYPR_LUA), "{copies:?}");
        assert!(copies[1].3.contains(HYPR_CONF), "{copies:?}");
        // A click on the first one puts the Lua form on the clipboard.
        let at = egui::pos2(copies[0].1 as f32, copies[0].2 as f32);
        let mut copied = None;
        for pressed in [true, false] {
            let mut r = raw.clone();
            r.events = vec![
                egui::Event::PointerMoved(at),
                egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                },
            ];
            let mut o = ctx.run_ui(r, |ui| advice(ui, Desktop::Hyprland, &outs));
            o.textures_delta.clear();
            for c in o.platform_output.commands {
                if let egui::OutputCommand::CopyText(t) = c {
                    copied = Some(t);
                }
            }
        }
        let copied = copied.expect("the first Copy button copies");
        assert!(copied.starts_with("hl.config({"), "{copied}");
        assert!(copied.contains("output = \"DP-3\""));
    }

    #[test]
    fn the_desktop_is_read_from_its_name() {
        assert_eq!(Desktop::from_name("Hyprland"), Desktop::Hyprland);
        assert_eq!(Desktop::from_name("KDE"), Desktop::Kde);
        assert_eq!(Desktop::from_name("ubuntu:GNOME"), Desktop::Gnome);
        assert_eq!(Desktop::from_name("X-Cinnamon"), Desktop::Other);
        assert_eq!(Desktop::from_name(""), Desktop::Other);
    }

    #[test]
    fn each_desktop_gets_its_own_words() {
        let outs = [
            out("DP-2", 0, 2560, 1440),
            out("HDMI-A-1", 2560, 1920, 1080),
        ];
        let h = how_to(Desktop::Hyprland, &outs);
        assert_eq!(h.snippets.len(), 2);
        assert_eq!(h.snippets[0].0, HYPR_LUA);
        assert_eq!(h.snippets[1].0, HYPR_CONF);
        assert_eq!(
            h.snippets[0].1,
            "hl.config({\n    input = {\n        tablet = {\n            output = \"DP-2\",\n        },\n    },\n})"
        );
        assert_eq!(
            h.snippets[1].1,
            "input {\n    tablet {\n        output = DP-2\n    }\n}"
        );
        assert!(h.where_.contains("DP-2, HDMI-A-1"));
        assert!(h.where_.contains("hyprland.lua loads"));
        assert!(h.where_.contains("Tablets"));
        assert!(!h.where_.contains("not know"));
        // Without names a placeholder name is used.
        let h = how_to(Desktop::Hyprland, &[]);
        assert!(h.snippets[0].1.contains("output = \"DP-1\""));
        assert!(h.snippets[1].1.contains("output = DP-1"));
        // A hostile name is never put into a snippet (also not one that would end the string).
        for bad in ["a b\n}", "DP\"-1", "x;os.exit()"] {
            let h = how_to(Desktop::Hyprland, &[out(bad, 0, 10, 10)]);
            assert!(h.snippets[0].1.contains("output = \"DP-1\""), "{bad}");
            assert!(h.snippets[1].1.contains("output = DP-1"), "{bad}");
        }

        let k = how_to(Desktop::Kde, &outs);
        assert!(k.where_.contains("Drawing Tablet > Output") && k.snippets.is_empty());
        let g = how_to(Desktop::Gnome, &outs);
        assert!(g.where_.contains("Wacom Tablet > Map to Monitor") && g.snippets.is_empty());
        let o = how_to(Desktop::Other, &outs);
        assert!(o.where_.contains("desktop's settings") && o.snippets.is_empty());
        assert!(GENERAL.contains("mapped across all your screens"));
    }
}
