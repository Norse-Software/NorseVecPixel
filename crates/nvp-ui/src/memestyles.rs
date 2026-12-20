//! Caption styles in the style sheet, and the settings of a style for the text commands.
//!
//! The ONE table of caption styles is `nvp_core::meme::CaptionStyle::ALL` (font families,
//! colour, outline share, alignment, fit range). This module only turns an entry into things
//! the registry understands: `text_args` (the settings of `text_add` / `text_set`) and
//! `register_styles` ("Meme: <name>" paragraph styles in a document's style sheet).

use nvp_core::meme::{CaptionStyle, StyleAlign};
use serde_json::{Value, json};

use crate::app::Ui;

/// The style with this id.
pub fn style(id: &str) -> Option<&'static CaptionStyle> {
    CaptionStyle::by_id(id)
}

/// `#rrggbb`, or `#rrggbbaa` when the colour is not opaque.
pub fn hex(c: [u8; 4]) -> String {
    if c[3] == 255 {
        format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
    } else {
        format!("#{:02x}{:02x}{:02x}{:02x}", c[0], c[1], c[2], c[3])
    }
}

/// Whether the placeholder words of a style are typed in capital letters (the stored text is
/// what was typed, so templates type them that way).
pub fn uses_capitals(s: &CaptionStyle) -> bool {
    matches!(s.id, "classic" | "condensed" | "headline")
}

/// The words as a template types them for `s`.
pub fn display_text(s: &CaptionStyle, text: &str) -> String {
    if uses_capitals(s) {
        text.to_uppercase()
    } else {
        text.to_string()
    }
}

/// The settings of `text_add` / `text_set` for `s` at `size` pixels, in the family `family` (the
/// first of `s.families` the library has). `tint` replaces the letter colour.
pub fn text_args(
    s: &CaptionStyle,
    family: &str,
    size: f32,
    tint: Option<[u8; 4]>,
) -> serde_json::Map<String, Value> {
    let mut m = serde_json::Map::new();
    m.insert("font".into(), json!(family));
    m.insert("size".into(), json!(size));
    m.insert("color".into(), json!(hex(tint.unwrap_or(s.color))));
    m.insert("bold".into(), json!(s.bold));
    m.insert(
        "align".into(),
        json!(match s.align {
            StyleAlign::Left => "left",
            StyleAlign::Centre => "center",
        }),
    );
    match s.outline {
        Some((colour, ratio)) => {
            // Half pixels: the command's grain.
            let w = f64::from(((ratio * size * 2.0).round() / 2.0).max(0.5));
            m.insert("outline_width".into(), json!(w));
            m.insert("outline_color".into(), json!(hex(colour)));
        }
        None => {
            m.insert("outline".into(), json!(false));
        }
    }
    m
}

/// Puts the styles into the open document's style sheet as paragraph styles named
/// "Meme: <name>" (font, weight, colour and alignment; no size, so every caption keeps its
/// own). Styles the sheet already has are left alone. Returns how many were added.
pub fn register_styles(ui: &mut Ui) -> Result<usize, String> {
    let have: Vec<String> = ui
        .api_dispatch_wait("style_list", json!({}))
        .map_err(|e| e.0)?
        .value["paragraph_styles"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|s| s["name"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let mut added = 0;
    for s in &CaptionStyle::ALL {
        let name = format!("Meme: {}", s.name);
        if have.contains(&name) {
            continue;
        }
        let family = crate::memeui::pick_family(ui.fonts.get(), s.families);
        let a = text_args(s, &family, 0.0, None);
        ui.api_dispatch_wait(
            "style_add",
            json!({
                "kind": "paragraph",
                "name": name,
                "font": family,
                "bold": s.bold,
                "color": a["color"],
                "align": a["align"],
            }),
        )
        .map_err(|e| e.0)?;
        added += 1;
    }
    Ok(added)
}

/// A `Ui` for tests of the Meme parts: agents on, only the shipped display fonts installed (so
/// text looks the same on every machine).
#[cfg(test)]
pub(crate) fn test_ui() -> Ui {
    let mut ui = Ui::demo();
    ui.settings.agents_enabled = true;
    ui.settings.agents_groups = crate::api::ALL_GROUPS;
    let mut lib = nvp_text::FontLibrary::empty();
    lib.add_display_fonts();
    ui.set_fonts(lib);
    ui
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_style_names_a_shipped_font_first() {
        let shipped: Vec<_> = nvp_text::DISPLAY_FONTS.iter().map(|f| f.0).collect();
        for s in &CaptionStyle::ALL {
            assert!(
                shipped.contains(&s.families[0]),
                "{} uses {:?}",
                s.id,
                s.families
            );
            assert!(style(s.id) == Some(s));
        }
        assert!(style("nope").is_none());
        // The seven looks the templates and the Meme panel use.
        assert_eq!(CaptionStyle::ALL.len(), 7);
    }

    #[test]
    fn the_classic_look_is_white_capitals_with_an_outline_that_follows_the_size() {
        let c = style("classic").unwrap();
        assert_eq!(display_text(c, "hello there"), "HELLO THERE");
        let a = text_args(c, "Anton", 100.0, None);
        assert_eq!(a["outline_width"], json!(8.0));
        assert_eq!(a["color"], json!("#ffffff"));
        assert_eq!(a["outline_color"], json!("#000000"));
        let a = text_args(c, "Anton", 50.0, Some([255, 0, 0, 255]));
        assert_eq!(a["outline_width"], json!(4.0));
        assert_eq!(a["color"], json!("#ff0000"));
        assert!(
            text_args(c, "Anton", 1.0, None)["outline_width"]
                .as_f64()
                .unwrap()
                >= 0.5
        );
        assert_eq!(display_text(style("bar").unwrap(), "Hello"), "Hello");
    }

    #[test]
    fn every_style_makes_arguments_the_registry_accepts() {
        let mut ui = test_ui();
        ui.api_dispatch_wait("doc_new", json!({"width": 400, "height": 300}))
            .unwrap();
        for s in &CaptionStyle::ALL {
            let fam = crate::memeui::pick_family(ui.fonts.get(), s.families);
            let mut args = text_args(s, &fam, 48.0, None);
            args.insert("text".into(), json!(display_text(s, "A caption")));
            let out = ui
                .api_dispatch_wait("text_add", Value::Object(args.clone()))
                .unwrap_or_else(|e| panic!("{}: {}", s.id, e.0));
            let id = out.value["layer"].as_u64().unwrap();
            args.remove("text");
            args.insert("layer".into(), json!(id));
            ui.api_dispatch_wait("text_set", Value::Object(args))
                .unwrap_or_else(|e| panic!("{} text_set: {}", s.id, e.0));
            let got = ui
                .api_dispatch_wait("layer_get", json!({"layer": id}))
                .unwrap()
                .value;
            assert_eq!(got["text"]["font"], json!(fam), "{got}");
        }
    }

    #[test]
    fn the_styles_go_into_the_style_sheet_once() {
        let mut ui = test_ui();
        ui.api_dispatch_wait("doc_new", json!({"width": 200, "height": 200}))
            .unwrap();
        assert_eq!(register_styles(&mut ui), Ok(CaptionStyle::ALL.len()));
        assert_eq!(register_styles(&mut ui), Ok(0));
        let list = ui
            .api_dispatch_wait("style_list", json!({}))
            .unwrap()
            .value
            .to_string();
        assert!(
            list.contains("Meme: Classic") && list.contains("Meme: Subtitle"),
            "{list}"
        );
    }
}
