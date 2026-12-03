//! Lab and LCh in the Colour panel: sliders and numbers, an "outside sRGB" marker for Lab
//! input the screen cannot show, and a Delta E readout against a reference colour.
//!
//! The panel's colour is always RGB (8 bits). Lab values that sRGB cannot hold are kept in a
//! small DRAFT next to the RGB colour they were mapped to; while the colour is still that RGB
//! colour the panel shows the draft's numbers (and the marker), so typing a=120 does not snap
//! back to 98 at once. Any other change to the colour drops the draft.

use crate::theme::FieldExt as _;
use egui::Color32;
use nvp_color::lab::{
    GamutMap, White, delta_e76, delta_e2000, lab_to_lch, lab_to_rgb, lch_to_lab, rgb_to_lab,
};

use crate::colorui::{to32, track_slider};
use crate::theme::label_as;

/// Lab is shown against D65, the sRGB white.
const WHITE: White = White::D65;

/// Lab numbers typed or dragged, and the RGB colour they were turned into.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Draft {
    pub lab: [f64; 3],
    pub rgb: [u8; 3],
}

fn to_f64(rgb: [u8; 3]) -> [f64; 3] {
    rgb.map(|v| f64::from(v) / 255.0)
}

fn to_u8(rgb: [f64; 3]) -> [u8; 3] {
    rgb.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
}

/// The Lab value of an 8-bit sRGB colour.
pub fn lab_of(rgb: [u8; 3]) -> [f64; 3] {
    rgb_to_lab(to_f64(rgb), WHITE)
}

/// An 8-bit sRGB colour for a Lab value, and whether the Lab value was inside sRGB.
pub fn rgb_of(lab: [f64; 3], map: GamutMap) -> ([u8; 3], bool) {
    let r = lab_to_rgb(lab, WHITE, map);
    (to_u8(r.rgb), r.in_gamut)
}

/// The Lab numbers to show for `rgb`, and whether they lie outside sRGB.
pub fn shown(rgb: [u8; 3], draft: Option<Draft>) -> ([f64; 3], bool) {
    match draft {
        Some(d) if d.rgb == rgb => (d.lab, !lab_to_rgb(d.lab, WHITE, GamutMap::Clip).in_gamut),
        _ => (lab_of(rgb), false),
    }
}

/// Turns edited Lab numbers into the draft to keep.
pub fn edited(lab: [f64; 3], map: GamutMap) -> Draft {
    Draft {
        lab,
        rgb: rgb_of(lab, map).0,
    }
}

/// CIE76 and CIEDE2000 between two 8-bit sRGB colours.
pub fn delta(a: [u8; 3], b: [u8; 3]) -> (f64, f64) {
    let (la, lb) = (lab_of(a), lab_of(b));
    (delta_e76(la, lb), delta_e2000(la, lb))
}

/// A few words for a CIEDE2000 value (the usual rule-of-thumb steps).
pub fn describe_delta(de2000: f64) -> &'static str {
    if de2000 < 1.0 {
        "not noticeable"
    } else if de2000 < 2.0 {
        "only close up"
    } else if de2000 < 10.0 {
        "noticeable"
    } else if de2000 < 50.0 {
        "clearly different"
    } else {
        "very different"
    }
}

/// What the slider rows of a model are called and how far they go.
fn rows(lch: bool) -> [(&'static str, f64, f64); 3] {
    if lch {
        [("L", 0.0, 100.0), ("C", 0.0, 150.0), ("h", 0.0, 360.0)]
    } else {
        [
            ("L", 0.0, 100.0),
            ("a", -128.0, 127.0),
            ("b", -128.0, 127.0),
        ]
    }
}

/// Lab (or LCh) sliders, numbers, the gamut marker and the Delta E row. Returns whether the
/// colour changed.
pub fn sliders(ui: &mut egui::Ui, lch: bool, rgb: &mut [u8; 3], reference: [u8; 3]) -> bool {
    let draft_id = ui.id().with("lab_draft");
    let map_id = ui.id().with("lab_reduce");
    let draft: Option<Draft> = ui.data(|d| d.get_temp(draft_id));
    let reduce: bool = ui.data(|d| d.get_temp(map_id)).unwrap_or(true);
    let map = if reduce {
        GamutMap::ReduceChroma
    } else {
        GamutMap::Clip
    };
    let (lab, outside) = shown(*rgb, draft);
    let mut v = if lch { lab_to_lch(lab) } else { lab };
    let before = v;
    let width = (ui.available_width() - 70.0).clamp(80.0, 220.0);
    for (i, (name, lo, hi)) in rows(lch).into_iter().enumerate() {
        ui.horizontal(|ui| {
            ui.add_sized([14.0, 18.0], egui::Label::new(name));
            let base = v;
            let track = move |t: f32| {
                let mut x = base;
                x[i] = lo + f64::from(t) * (hi - lo);
                if lch && i == 2 {
                    x[0] = 60.0;
                    x[1] = x[1].max(60.0);
                }
                let lab = if lch { lch_to_lab(x) } else { x };
                to32(rgb_of(lab, GamutMap::ReduceChroma).0)
            };
            let mut t = ((v[i] - lo) / (hi - lo)).clamp(0.0, 1.0) as f32;
            if track_slider(ui, &mut t, width, &track) {
                v[i] = lo + f64::from(t) * (hi - lo);
            }
            let mut n = (v[i] * 10.0).round() / 10.0;
            let r = ui.add_field(
                egui::DragValue::new(&mut n)
                    .range(lo..=hi)
                    .speed(0.5)
                    .max_decimals(1),
            );
            if label_as(r, name).changed() {
                v[i] = n;
            }
        });
    }
    let mut changed = false;
    if v != before {
        let new_lab = if lch { lch_to_lab(v) } else { v };
        let d = edited(new_lab, map);
        ui.data_mut(|data| data.insert_temp(draft_id, d));
        if d.rgb != *rgb {
            *rgb = d.rgb;
            changed = true;
        }
    }
    let (_, now_outside) = shown(*rgb, ui.data(|d| d.get_temp(draft_id)));
    if outside || now_outside {
        ui.colored_label(
            Color32::from_rgb(0xe0, 0x9a, 0x30),
            "Out of sRGB gamut: showing the nearest colour",
        );
    }
    let mut r = reduce;
    label_as(
        ui.checkbox(&mut r, "Keep lightness and hue (reduce chroma)"),
        "Keep lightness and hue",
    );
    if r != reduce {
        ui.data_mut(|d| d.insert_temp(map_id, r));
    }
    delta_row(ui, *rgb, reference);
    changed
}

/// "Delta E to this swatch: 3.40 (CIEDE2000, noticeable) ..." against the reference colour.
pub fn delta_row(ui: &mut egui::Ui, rgb: [u8; 3], reference: [u8; 3]) {
    let (de76, de00) = delta(rgb, reference);
    ui.horizontal(|ui| {
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::hover());
        ui.painter().rect_filled(rect, 3.0, to32(reference));
        label_as(resp, "Reference colour")
            .on_hover_text("The last picked colour, or the other of fill and stroke");
        ui.label(format!(
            "Delta E to this swatch: {de00:.2} (CIEDE2000, {}), {de76:.2} (CIE76)",
            describe_delta(de00)
        ));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_gamut_colours_round_trip_through_lab() {
        for rgb in [[0, 0, 0], [255, 255, 255], [200, 30, 90], [12, 240, 120]] {
            let (back, ok) = rgb_of(lab_of(rgb), GamutMap::Clip);
            assert!(ok);
            assert_eq!(back, rgb);
        }
    }

    #[test]
    fn lab_input_outside_srgb_is_marked_and_kept_in_the_draft() {
        let d = edited([50.0, 120.0, -110.0], GamutMap::ReduceChroma);
        let (lab, outside) = shown(d.rgb, Some(d));
        assert!(outside);
        assert_eq!(lab, [50.0, 120.0, -110.0]);
        // Another colour drops the draft.
        let (lab2, outside2) = shown([1, 2, 3], Some(d));
        assert!(!outside2);
        assert_ne!(lab2, d.lab);
        // The reduced colour keeps the lightness.
        assert!((lab_of(d.rgb)[0] - 50.0).abs() < 1.0);
    }

    #[test]
    fn delta_between_identical_and_different_colours() {
        assert_eq!(delta([10, 20, 30], [10, 20, 30]), (0.0, 0.0));
        let (d76, d00) = delta([255, 0, 0], [0, 0, 255]);
        assert!(d76 > 100.0 && d00 > 50.0);
        assert_eq!(describe_delta(0.5), "not noticeable");
        assert_eq!(describe_delta(70.0), "very different");
    }
}
