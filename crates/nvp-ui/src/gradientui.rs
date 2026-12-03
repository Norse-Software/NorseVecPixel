//! The gradient preset library: the built-in presets of `nvp_core::gradient_presets` plus the
//! user's own, kept in `~/.config/norsevecpixel/gradients.txt`, and the chooser the Fill Layer
//! window and the Shape panel show.

use crate::theme::FieldExt as _;
use std::path::PathBuf;

use nvp_core::fill::{Stop, gradient_at};
use nvp_core::gradient_presets::{self, GradientPreset, MAX_USER_PRESETS};

use crate::theme::Named;

#[derive(Default)]
pub struct GradientLib {
    loaded: bool,
    user: Vec<GradientPreset>,
    /// The name typed for the next "Save current" (kept between frames).
    pub new_name: String,
    /// Another folder for the user's file (tests).
    pub dir_override: Option<PathBuf>,
}

fn config_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("norsevecpixel"))
}

impl GradientLib {
    fn file(&self) -> Option<PathBuf> {
        Some(
            self.dir_override
                .clone()
                .or_else(config_dir)?
                .join("gradients.txt"),
        )
    }

    pub fn ensure_loaded(&mut self) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        if let Some(text) = self.file().and_then(|f| std::fs::read_to_string(f).ok()) {
            // A file is never trusted to be small.
            self.user = gradient_presets::parse(&text.chars().take(2_000_000).collect::<String>());
        }
    }

    /// Every preset, built-in ones first, with whether it is the user's own.
    pub fn all(&mut self) -> Vec<(GradientPreset, bool)> {
        self.ensure_loaded();
        gradient_presets::builtin()
            .into_iter()
            .map(|p| (p, false))
            .chain(self.user.iter().cloned().map(|p| (p, true)))
            .collect()
    }

    /// The preset with this name (upper and lower case do not matter).
    pub fn find(&mut self, name: &str) -> Option<GradientPreset> {
        self.all()
            .into_iter()
            .map(|(p, _)| p)
            .find(|p| p.name.eq_ignore_ascii_case(name.trim()))
    }

    fn write(&self) -> Result<(), String> {
        let file = self.file().ok_or("There is no place to keep presets")?;
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let part = file.with_extension("txt.part");
        std::fs::write(&part, gradient_presets::format(&self.user)).map_err(|e| e.to_string())?;
        std::fs::rename(&part, &file).map_err(|e| e.to_string())
    }

    /// Saves `stops` under `name`, replacing a preset of the user's with the same name.
    pub fn save(&mut self, name: &str, stops: Vec<Stop>) -> Result<(), String> {
        self.ensure_loaded();
        let preset = GradientPreset::new(name, stops)
            .ok_or("Give the preset a name (and at least two colour stops)")?;
        if gradient_presets::builtin()
            .iter()
            .any(|b| b.name.eq_ignore_ascii_case(&preset.name))
        {
            return Err("That name belongs to a built-in preset; choose another".into());
        }
        let existing = self
            .user
            .iter()
            .position(|p| p.name.eq_ignore_ascii_case(&preset.name));
        match existing {
            Some(i) => self.user[i] = preset,
            None if self.user.len() >= MAX_USER_PRESETS => {
                return Err("The preset list is full".into());
            }
            None => self.user.push(preset),
        }
        self.write()
    }

    /// Deletes one of the user's presets; false when there is no such preset (built-in ones
    /// cannot be deleted).
    pub fn remove(&mut self, name: &str) -> Result<bool, String> {
        self.ensure_loaded();
        let before = self.user.len();
        self.user
            .retain(|p| !p.name.eq_ignore_ascii_case(name.trim()));
        if self.user.len() == before {
            return Ok(false);
        }
        self.write()?;
        Ok(true)
    }
}

/// A small bar showing the gradient, over a grey so that see-through stops show.
fn paint_bar(painter: &egui::Painter, rect: egui::Rect, stops: &[Stop]) {
    let n = 32;
    for i in 0..n {
        let t = (i as f32 + 0.5) / n as f32;
        let c = gradient_at(stops, t);
        let e = |v: f32| (nvp_color::linear_to_srgb(v) * 255.0).round() as u8;
        let over = |v: u8| (f32::from(v) * c[3] + 128.0 * (1.0 - c[3])).round() as u8;
        let col = egui::Color32::from_rgb(over(e(c[0])), over(e(c[1])), over(e(c[2])));
        let x0 = rect.left() + rect.width() * i as f32 / n as f32;
        let x1 = rect.left() + rect.width() * (i + 1) as f32 / n as f32;
        painter.rect_filled(
            egui::Rect::from_min_max(
                egui::pos2(x0, rect.top()),
                egui::pos2(x1 + 0.5, rect.bottom()),
            ),
            0.0,
            col,
        );
    }
}

/// The preset chooser: a list of small gradient bars (click one to use it; right-click one of
/// your own to delete it) and a row to save the current colour stops under a name. Returns the
/// stops to use when one was picked.
pub fn chooser(
    ui: &mut egui::Ui,
    lib: &mut GradientLib,
    current: &[Stop],
    message: &mut Option<String>,
) -> Option<Vec<Stop>> {
    let mut picked = None;
    let mut delete = None;
    egui::CollapsingHeader::new("Gradient presets")
        .id_salt("gradient_presets")
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .max_height(150.0)
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for (p, mine) in lib.all() {
                            let (rect, r) = ui
                                .allocate_exact_size(egui::vec2(72.0, 22.0), egui::Sense::click());
                            paint_bar(&ui.painter_at(rect), rect, &p.stops);
                            ui.painter().rect_stroke(
                                rect,
                                2.0,
                                ui.visuals().widgets.noninteractive.bg_stroke,
                                egui::StrokeKind::Inside,
                            );
                            let r = r
                                .on_hover_text(p.name.clone())
                                .named(&format!("Gradient preset {}", p.name));
                            if r.clicked() {
                                picked = Some(p.stops.clone());
                            }
                            if mine {
                                r.context_menu(|ui| {
                                    if ui.button("Delete this preset").clicked() {
                                        delete = Some(p.name.clone());
                                        ui.close();
                                    }
                                });
                            }
                        }
                    });
                });
            ui.weak("Right-click one of your own presets to delete it.");
            ui.horizontal(|ui| {
                ui.add_field(
                    egui::TextEdit::singleline(&mut lib.new_name)
                        .hint_text("Preset name")
                        .desired_width(130.0),
                )
                .named("Preset name");
                if ui.button("Save current as preset").clicked() {
                    let name = lib.new_name.clone();
                    match lib.save(&name, current.to_vec()) {
                        Ok(()) => *message = Some(format!("Saved the preset \"{}\"", name.trim())),
                        Err(e) => *message = Some(e),
                    }
                }
            });
        });
    if let Some(name) = delete
        && let Err(e) = lib.remove(&name)
    {
        *message = Some(e);
    }
    picked
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lib_in_temp(tag: &str) -> GradientLib {
        let dir = std::env::temp_dir().join(format!("nvp-gradients-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        GradientLib {
            dir_override: Some(dir),
            ..Default::default()
        }
    }

    #[test]
    fn user_presets_are_saved_found_replaced_and_deleted() {
        let mut lib = lib_in_temp("save");
        let builtin = lib.all().len();
        assert!(builtin >= 10);
        let stops = gradient_presets::builtin()[0].stops.clone();
        lib.save("My sky", stops.clone()).unwrap();
        assert_eq!(lib.all().len(), builtin + 1);
        assert!(lib.find("my SKY").is_some());
        // A new library reads the file back.
        let mut again = GradientLib {
            dir_override: lib.dir_override.clone(),
            ..Default::default()
        };
        assert!(again.find("My sky").is_some());
        // Same name replaces; a built-in name is refused; nonsense is refused.
        lib.save("My sky", stops[..2].to_vec()).unwrap();
        assert_eq!(lib.all().len(), builtin + 1);
        assert!(lib.save("Sunset", stops.clone()).is_err());
        assert!(lib.save("  ", stops.clone()).is_err());
        assert!(lib.save("one", stops[..1].to_vec()).is_err());
        assert_eq!(lib.remove("Sunset"), Ok(false), "built-in ones stay");
        assert_eq!(lib.remove("my sky"), Ok(true));
        assert_eq!(lib.all().len(), builtin);
        let _ = std::fs::remove_dir_all(lib.dir_override.unwrap());
    }
}
