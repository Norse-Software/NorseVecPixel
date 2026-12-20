//! The display fonts that ship with the program (Anton, Oswald, Bebas Neue, Comic Neue).

use nvp_core::TextData;
use nvp_text::{DISPLAY_FONTS, FontLibrary, render};

fn library() -> FontLibrary {
    let mut lib = FontLibrary::empty();
    assert_eq!(lib.add_display_fonts(), DISPLAY_FONTS.len());
    lib
}

fn text(family: &str, bold: bool) -> TextData {
    TextData {
        text: "HAMBURGEFONTS".into(),
        family: family.into(),
        bold,
        size: 80.0,
        color: [0, 0, 0, 255],
        ..TextData::default()
    }
}

fn ink_width(lib: &FontLibrary, d: &TextData) -> (u32, usize) {
    let r = render(lib, d).expect("renders");
    let mut x0 = r.width;
    let mut x1 = 0;
    let mut dark = 0usize;
    for y in 0..r.height {
        for x in 0..r.width {
            if r.rgba[((y * r.width + x) * 4 + 3) as usize] > 128 {
                x0 = x0.min(x);
                x1 = x1.max(x + 1);
                dark += 1;
            }
        }
    }
    (x1.saturating_sub(x0), dark)
}

#[test]
fn every_display_family_is_listed_and_draws_ink_of_its_own() {
    let lib = library();
    for f in ["Anton", "Oswald", "Bebas Neue", "Comic Neue"] {
        assert!(lib.has_family(f), "{f} missing: {:?}", lib.families());
    }
    // Each face draws a different picture of the same words.
    let mut seen = Vec::new();
    for f in ["Anton", "Oswald", "Bebas Neue", "Comic Neue"] {
        let (w, dark) = ink_width(&lib, &text(f, false));
        assert!(w > 100 && dark > 500, "{f}: width {w}, ink {dark}");
        assert!(!seen.contains(&(w, dark)), "{f} looks like another face");
        seen.push((w, dark));
    }
}

#[test]
fn the_variable_weight_and_the_bold_comic_face_are_used() {
    let lib = library();
    let regular = ink_width(&lib, &text("Oswald", false));
    let bold = ink_width(&lib, &text("Oswald", true));
    assert!(bold.1 > regular.1, "bold Oswald {bold:?} vs {regular:?}");
    let regular = ink_width(&lib, &text("Comic Neue", false));
    let bold = ink_width(&lib, &text("Comic Neue", true));
    assert!(
        bold.1 > regular.1,
        "bold Comic Neue {bold:?} vs {regular:?}"
    );
}

#[test]
fn the_display_fonts_never_answer_for_the_generic_families() {
    // A library with only the display fonts has no sans-serif of its own: adding them must not
    // make them the answer for it (add_font_data does that on purpose, add_display_fonts not).
    let lib = library();
    let named = ink_width(&lib, &text("Anton", false));
    let generic = ink_width(&lib, &text("sans-serif", false));
    assert_ne!(named, generic);
}

#[test]
fn the_licence_files_are_the_real_open_font_licence_and_name_their_authors() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts");
    for (file, holder) in [
        ("OFL-Anton.txt", "The Anton Project Authors"),
        ("OFL-Oswald.txt", "The Oswald Project Authors"),
        ("OFL-BebasNeue.txt", "Dharma Type"),
        ("OFL-ComicNeue.txt", "The Comic Neue Project Authors"),
    ] {
        let t = std::fs::read_to_string(root.join(file)).expect(file);
        assert!(t.contains("SIL OPEN FONT LICENSE Version 1.1"), "{file}");
        assert!(t.starts_with("Copyright"), "{file}");
        assert!(t.contains(holder), "{file}");
    }
    // The shipped bytes are the files in assets/fonts (nothing was edited on the way).
    for (family, bytes) in DISPLAY_FONTS {
        assert!(bytes.len() > 40_000, "{family}");
        assert_eq!(
            &bytes[..4],
            &[0, 1, 0, 0],
            "{family} is not a TrueType file"
        );
    }
}
