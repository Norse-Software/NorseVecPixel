//! Controls for the typesetting settings of a paragraph (hyphenation, justification, widows and
//! orphans, baseline grid, rules and shading): used by the Text window (values of the paragraph
//! at the caret) and by the Text Styles panel (a setting is part of the style only when ticked).

use crate::theme::FieldExt as _;
use nvp_core::{BaselineGrid, HyphenOpts, Lang, LastLine, ParaExtra, ParaRule, TextData};

use crate::theme::Named;

/// One setting. `styles`: a tick box says whether the setting is part of the style; otherwise the
/// value is shown (the paragraph's own or `default`) and editing it makes it the paragraph's own.
fn row<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    styles: bool,
    label: &str,
    value: &mut Option<T>,
    default: T,
    edit: impl FnOnce(&mut egui::Ui, &mut T),
) {
    ui.horizontal(|ui| {
        if styles {
            let mut on = value.is_some();
            if ui
                .checkbox(&mut on, "")
                .on_hover_text(
                    "Off: the value comes from the style this one is based on, or the text",
                )
                .named(&format!("{label} is part of the style"))
                .changed()
            {
                *value = on.then_some(default);
            }
            ui.label(label);
            if let Some(v) = value {
                edit(ui, v);
            }
        } else {
            ui.label(label);
            let mut cur = value.unwrap_or(default);
            let before = cur;
            edit(ui, &mut cur);
            if cur != before {
                *value = Some(cur);
            }
        }
    });
}

fn px_drag(label: &'static str, lo: f32, hi: f32) -> impl FnOnce(&mut egui::Ui, &mut f32) {
    move |ui, v| {
        ui.add_field(
            egui::DragValue::new(v)
                .range(lo..=hi)
                .speed(0.5)
                .suffix(" px"),
        )
        .named(label);
    }
}

fn count_drag(label: &'static str) -> impl FnOnce(&mut egui::Ui, &mut u8) {
    move |ui, v| {
        ui.add_field(egui::DragValue::new(v).range(1..=10).suffix(" lines"))
            .named(label);
    }
}

fn check(label: &'static str) -> impl FnOnce(&mut egui::Ui, &mut bool) {
    move |ui, v| {
        ui.checkbox(v, "").named(label);
    }
}

fn last_line_label(l: LastLine) -> &'static str {
    match l {
        LastLine::Left => "Left",
        LastLine::Centre => "Centre",
        LastLine::Right => "Right",
        LastLine::Justify => "Justify",
    }
}

fn rule_row(ui: &mut egui::Ui, styles: bool, label: &str, rule: &mut Option<ParaRule>) {
    ui.horizontal(|ui| {
        let mut on = rule.is_some_and(|r| r.width > 0.0);
        if ui.checkbox(&mut on, label).changed() {
            *rule = if on {
                Some(ParaRule::default())
            } else if styles {
                None
            } else {
                // A paragraph that turns off a rule of its style: a rule of no width.
                Some(ParaRule {
                    width: 0.0,
                    ..ParaRule::default()
                })
            };
        }
    });
    if let Some(r) = rule.as_mut().filter(|r| r.width > 0.0) {
        ui.horizontal(|ui| {
            ui.add_field(
                egui::DragValue::new(&mut r.width)
                    .range(0.25..=200.0)
                    .speed(0.1)
                    .suffix(" px"),
            )
            .named(&format!("{label} width"));
            crate::textui::pick_colour(ui, &mut r.color);
            ui.add_field(
                egui::DragValue::new(&mut r.offset)
                    .range(-500.0..=500.0)
                    .speed(0.5)
                    .prefix("gap "),
            )
            .named(&format!("{label} distance from the text"));
        });
        ui.horizontal(|ui| {
            ui.add_field(
                egui::DragValue::new(&mut r.indent_left)
                    .range(0.0..=5000.0)
                    .speed(1.0)
                    .prefix("left "),
            )
            .named(&format!("{label} left indent"));
            ui.add_field(
                egui::DragValue::new(&mut r.indent_right)
                    .range(0.0..=5000.0)
                    .speed(1.0)
                    .prefix("right "),
            )
            .named(&format!("{label} right indent"));
        });
    }
}

/// All the paragraph settings. `layer_lang` is what a paragraph without a language of its own
/// uses.
pub(crate) fn para_rows(ui: &mut egui::Ui, t: &mut ParaExtra, styles: bool, layer_lang: Lang) {
    row(
        ui,
        styles,
        "Hyphenate",
        &mut t.hyphenate,
        false,
        check("Hyphenate"),
    );
    row(ui, styles, "Language", &mut t.lang, layer_lang, |ui, l| {
        egui::ComboBox::from_id_salt(("typo_lang", styles))
            .selected_text(l.label())
            .show_ui(ui, |ui| {
                for v in Lang::ALL {
                    ui.selectable_value(l, v, v.label());
                }
            })
            .named("Language");
    });
    row(
        ui,
        styles,
        "Last line",
        &mut t.last_line,
        LastLine::Left,
        |ui, l| {
            egui::ComboBox::from_id_salt(("typo_last", styles))
                .selected_text(last_line_label(*l))
                .show_ui(ui, |ui| {
                    for v in [
                        LastLine::Left,
                        LastLine::Centre,
                        LastLine::Right,
                        LastLine::Justify,
                    ] {
                        ui.selectable_value(l, v, last_line_label(v));
                    }
                })
                .named("Last line of a justified paragraph");
        },
    );
    row(
        ui,
        styles,
        "Word spacing",
        &mut t.word_spacing,
        0.0,
        px_drag("Word spacing", -200.0, 200.0),
    );
    row(
        ui,
        styles,
        "Smallest word spacing (justified)",
        &mut t.word_spacing_min,
        -2.0,
        px_drag("Smallest word spacing", -200.0, 200.0),
    );
    row(
        ui,
        styles,
        "Largest word spacing (justified)",
        &mut t.word_spacing_max,
        8.0,
        px_drag("Largest word spacing", -200.0, 200.0),
    );
    row(
        ui,
        styles,
        "Letter spacing",
        &mut t.letter_spacing,
        0.0,
        px_drag("Paragraph letter spacing", -200.0, 200.0),
    );
    row(ui, styles, "Widows", &mut t.widows, 2, count_drag("Widows"));
    row(
        ui,
        styles,
        "Orphans",
        &mut t.orphans,
        2,
        count_drag("Orphans"),
    );
    row(
        ui,
        styles,
        "Keep lines together",
        &mut t.keep_together,
        false,
        check("Keep lines together"),
    );
    row(
        ui,
        styles,
        "Keep with next",
        &mut t.keep_with_next,
        false,
        check("Keep with next paragraph"),
    );
    row(
        ui,
        styles,
        "Snap to baseline grid",
        &mut t.snap_to_grid,
        false,
        check("Snap to baseline grid"),
    );
    row(
        ui,
        styles,
        "Optical margin",
        &mut t.optical_margin,
        false,
        check("Optical margin"),
    );
    row(
        ui,
        styles,
        "Optical margin on the right",
        &mut t.optical_right,
        false,
        check("Optical margin on the right"),
    );
    ui.horizontal(|ui| {
        let mut on = t.shading.is_some_and(|c| c[3] > 0);
        if ui.checkbox(&mut on, "Shading").changed() {
            t.shading = if on {
                Some([235, 235, 120, 255])
            } else if styles {
                None
            } else {
                Some([0, 0, 0, 0])
            };
        }
        if let Some(c) = t.shading.as_mut().filter(|c| c[3] > 0) {
            crate::textui::pick_colour(ui, c);
        }
    });
    rule_row(ui, styles, "Rule above", &mut t.rule_above);
    rule_row(ui, styles, "Rule below", &mut t.rule_below);
}

/// The settings of the whole text: its language and how words are hyphenated. True when changed.
pub(crate) fn text_rows(ui: &mut egui::Ui, data: &mut TextData) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label("Language of the text");
        egui::ComboBox::from_id_salt("text_lang")
            .selected_text(data.lang.label())
            .show_ui(ui, |ui| {
                for v in Lang::ALL {
                    changed |= ui.selectable_value(&mut data.lang, v, v.label()).changed();
                }
            })
            .named("Language of the text");
    });
    let h: &mut HyphenOpts = &mut data.hyphen;
    ui.horizontal(|ui| {
        ui.label("Hyphenate words of at least");
        changed |= ui
            .add_field(
                egui::DragValue::new(&mut h.min_word)
                    .range(4..=40)
                    .suffix(" letters"),
            )
            .named("Shortest word to hyphenate")
            .changed();
    });
    ui.horizontal(|ui| {
        ui.label("Letters before / after the hyphen");
        changed |= ui
            .add_field(egui::DragValue::new(&mut h.before).range(1..=10))
            .named("Letters before the hyphen")
            .changed();
        changed |= ui
            .add_field(egui::DragValue::new(&mut h.after).range(1..=10))
            .named("Letters after the hyphen")
            .changed();
    });
    changed |= ui
        .checkbox(&mut h.skip_last_word, "Not the last word of a paragraph")
        .changed();
    ui.horizontal(|ui| {
        ui.label("Hyphenation zone");
        changed |= ui
            .add_field(
                egui::DragValue::new(&mut h.zone)
                    .range(0.0..=2000.0)
                    .speed(1.0)
                    .suffix(" px"),
            )
            .named("Hyphenation zone")
            .on_hover_text(
                "Only hyphenate when the line would otherwise end this far short; 0 = always",
            )
            .changed();
    });
    changed
}

/// The baseline grid of the frame. True when changed.
pub(crate) fn grid_row(ui: &mut egui::Ui, grid: &mut Option<BaselineGrid>) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        let mut on = grid.is_some();
        if ui.checkbox(&mut on, "Baseline grid").changed() {
            *grid = on.then_some(BaselineGrid {
                first: 0.0,
                step: 20.0,
            });
            changed = true;
        }
        if let Some(g) = grid {
            changed |= ui
                .add_field(
                    egui::DragValue::new(&mut g.step)
                        .range(BaselineGrid::MIN_STEP..=2000.0)
                        .speed(0.5)
                        .prefix("every ")
                        .suffix(" px"),
                )
                .named("Baseline grid step")
                .changed();
            changed |= ui
                .add_field(
                    egui::DragValue::new(&mut g.first)
                        .range(0.0..=10000.0)
                        .speed(0.5)
                        .prefix("start ")
                        .suffix(" px"),
                )
                .named("Baseline grid start")
                .changed();
        }
    });
    if grid.is_some() {
        ui.colored_label(
            crate::theme::tokens().text_dim,
            "Paragraphs with \"Snap to baseline grid\" put their lines on it",
        );
    }
    changed
}

/// What differs between two sets of settings, as a change to merge into paragraphs.
pub(crate) fn diff(old: &ParaExtra, new: &ParaExtra) -> ParaExtra {
    fn d<T: Copy + PartialEq>(o: &Option<T>, n: &Option<T>) -> Option<T> {
        if o == n { None } else { *n }
    }
    ParaExtra {
        hyphenate: d(&old.hyphenate, &new.hyphenate),
        lang: d(&old.lang, &new.lang),
        last_line: d(&old.last_line, &new.last_line),
        word_spacing: d(&old.word_spacing, &new.word_spacing),
        letter_spacing: d(&old.letter_spacing, &new.letter_spacing),
        widows: d(&old.widows, &new.widows),
        orphans: d(&old.orphans, &new.orphans),
        keep_together: d(&old.keep_together, &new.keep_together),
        keep_with_next: d(&old.keep_with_next, &new.keep_with_next),
        snap_to_grid: d(&old.snap_to_grid, &new.snap_to_grid),
        rule_above: d(&old.rule_above, &new.rule_above),
        rule_below: d(&old.rule_below, &new.rule_below),
        shading: d(&old.shading, &new.shading),
        optical_margin: d(&old.optical_margin, &new.optical_margin),
        optical_right: d(&old.optical_right, &new.optical_right),
        word_spacing_min: d(&old.word_spacing_min, &new.word_spacing_min),
        word_spacing_max: d(&old.word_spacing_max, &new.word_spacing_max),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_diff_only_carries_what_changed() {
        let old = ParaExtra {
            hyphenate: Some(false),
            widows: Some(2),
            ..ParaExtra::default()
        };
        let new = ParaExtra {
            hyphenate: Some(true),
            widows: Some(2),
            orphans: Some(3),
            ..ParaExtra::default()
        };
        let d = diff(&old, &new);
        assert_eq!(d.hyphenate, Some(true));
        assert_eq!(d.widows, None);
        assert_eq!(d.orphans, Some(3));
        assert!(diff(&new, &new).is_default());
    }
}
