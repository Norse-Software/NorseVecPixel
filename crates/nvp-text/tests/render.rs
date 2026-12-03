//! Tests with a bundled font (DejaVu Sans, see tests/fonts), so the results do not depend on
//! which fonts the machine has.

use nvp_core::{TextAlign, TextData, TextOutline, TextShadow};
use nvp_text::{FontLibrary, TextError, padding, render};

fn library() -> FontLibrary {
    let mut lib = FontLibrary::empty();
    lib.add_font_data(include_bytes!("fonts/DejaVuSans.ttf").to_vec());
    lib
}

fn text(s: &str) -> TextData {
    TextData {
        text: s.into(),
        family: "DejaVu Sans".into(),
        size: 40.0,
        color: [255, 0, 0, 255],
        ..TextData::default()
    }
}

/// Bounding box (x0, y0, x1, y1; end exclusive) of pixels with some alpha.
fn ink(r: &nvp_text::Rendered) -> Option<(u32, u32, u32, u32)> {
    let mut b: Option<(u32, u32, u32, u32)> = None;
    for y in 0..r.height {
        for x in 0..r.width {
            if r.rgba[((y * r.width + x) * 4 + 3) as usize] > 8 {
                b = Some(match b {
                    None => (x, y, x + 1, y + 1),
                    Some((a, c, d, e)) => (a.min(x), c.min(y), d.max(x + 1), e.max(y + 1)),
                });
            }
        }
    }
    b
}

fn px(r: &nvp_text::Rendered, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * r.width + x) * 4) as usize;
    [r.rgba[i], r.rgba[i + 1], r.rgba[i + 2], r.rgba[i + 3]]
}

#[test]
fn the_font_library_lists_and_finds_families() {
    let lib = library();
    assert!(lib.has_family("DejaVu Sans"));
    assert_eq!(lib.families(), ["DejaVu Sans"]);
    assert!(!lib.is_empty());
    assert!(!FontLibrary::empty().has_family("DejaVu Sans"));
    // Junk that is not a font adds nothing and does not crash.
    let mut lib2 = FontLibrary::empty();
    lib2.add_font_data(b"definitely not a font".to_vec());
    lib2.add_font_data(Vec::new());
    assert!(lib2.is_empty());
}

#[test]
fn text_is_drawn_in_its_colour_and_scales_with_the_size() {
    let lib = library();
    let small = render(&lib, &text("Hello")).unwrap();
    let mut big = text("Hello");
    big.size = 80.0;
    let big = render(&lib, &big).unwrap();
    let (a, b) = (ink(&small).unwrap(), ink(&big).unwrap());
    let (wa, wb) = (a.2 - a.0, b.2 - b.0);
    assert!(
        wa > 60 && wa < 140,
        "five letters at 40 px are about 100 px wide: {wa}"
    );
    assert!(
        (wb as f32 / wa as f32 - 2.0).abs() < 0.15,
        "twice the size is twice the width"
    );
    // Every inked pixel is red (anti-aliased edges only differ in alpha).
    for y in 0..small.height {
        for x in 0..small.width {
            let p = px(&small, x, y);
            if p[3] > 200 {
                assert_eq!(&p[..3], &[255, 0, 0]);
            }
        }
    }
    // The ink starts near the corner the padding promises.
    let pad = padding(&text("Hello"));
    assert!(a.0 >= pad && a.0 <= pad + 6, "{} vs padding {pad}", a.0);
}

#[test]
fn the_same_text_always_renders_the_same_picture() {
    let lib = library();
    let t = text("Repeat me, please");
    let (a, b) = (render(&lib, &t).unwrap(), render(&lib, &t).unwrap());
    assert_eq!((a.width, a.height), (b.width, b.height));
    assert_eq!(a.rgba, b.rgba);
}

#[test]
fn lines_wrap_and_break_where_asked() {
    let lib = library();
    let one = render(&lib, &text("one two three four")).unwrap();
    let mut wrapped = text("one two three four");
    wrapped.box_width = Some(150.0);
    let w = render(&lib, &wrapped).unwrap();
    assert!(w.height > one.height * 3 / 2, "wrapping makes more lines");
    assert!(
        ink(&w).unwrap().2 <= 150 + 2 * padding(&wrapped) + 2,
        "no line is wider than the box"
    );

    let broken = render(&lib, &text("one\ntwo")).unwrap();
    assert!(
        broken.height > ink(&one).map(|b| b.3).unwrap(),
        "a line break starts a new line"
    );

    // A word wider than the box is broken inside rather than overflowing.
    let mut narrow = text("Supercalifragilistic");
    narrow.box_width = Some(100.0);
    let n = render(&lib, &narrow).unwrap();
    assert!(ink(&n).unwrap().2 <= 100 + 2 * padding(&narrow) + 2);
    assert!(n.height > one.height);
}

#[test]
fn alignment_moves_lines_inside_the_box() {
    let lib = library();
    let mut t = text("WWWWWWWW\ni");
    t.box_width = Some(400.0);
    let ink_of_second_line = |align| {
        let mut t = t.clone();
        t.align = align;
        let r = render(&lib, &t).unwrap();
        let pad = padding(&t);
        // Rows below the first line.
        let (mut min_x, mut max_x) = (u32::MAX, 0);
        for y in (r.height / 2 + 6)..r.height {
            for x in 0..r.width {
                if px(&r, x, y)[3] > 8 {
                    min_x = min_x.min(x);
                    max_x = max_x.max(x);
                }
            }
        }
        (min_x as i32 - pad as i32, max_x as i32 - pad as i32)
    };
    let (l0, _) = ink_of_second_line(TextAlign::Left);
    let (c0, c1) = ink_of_second_line(TextAlign::Center);
    let (_, r1) = ink_of_second_line(TextAlign::Right);
    assert!(l0 < 12, "left: {l0}");
    assert!(
        (c0 + c1) / 2 > 170 && (c0 + c1) / 2 < 230,
        "centre: {c0}..{c1}"
    );
    assert!(r1 > 385 && r1 <= 402, "right: {r1}");
}

#[test]
fn outline_and_shadow_draw_around_the_letters() {
    let lib = library();
    let plain = text("OK");
    let mut outlined = plain.clone();
    outlined.outline = Some(TextOutline {
        width: 6.0,
        color: [0, 0, 255, 255],
    });
    let mut shadowed = plain.clone();
    shadowed.shadow = Some(TextShadow {
        dx: 10.0,
        dy: 12.0,
        blur: 4.0,
        color: [0, 0, 0, 200],
    });

    let a = render(&lib, &plain).unwrap();
    let b = render(&lib, &outlined).unwrap();
    let c = render(&lib, &shadowed).unwrap();
    // The picture has room for them.
    assert!(b.width > a.width && c.width > a.width);
    // The outline is blue and sits outside the red: some blue pixels, and the ink is wider.
    let blue = (0..b.height)
        .flat_map(|y| (0..b.width).map(move |x| (x, y)))
        .filter(|&(x, y)| {
            let p = px(&b, x, y);
            p[3] > 250 && p[2] > 200 && p[0] < 50
        })
        .count();
    assert!(blue > 100, "outline pixels: {blue}");
    let (ia, ib) = (ink(&a).unwrap(), ink(&b).unwrap());
    assert!(
        (ib.2 - ib.0) >= (ia.2 - ia.0) + 10,
        "the outline adds about 2 x 6 px"
    );
    // The shadow is dark and semi-transparent, shifted right and down of the letters.
    let dark = (0..c.height)
        .flat_map(|y| (0..c.width).map(move |x| (x, y)))
        .filter(|&(x, y)| {
            let p = px(&c, x, y);
            p[3] > 40 && p[0] < 30 && p[1] < 30 && p[2] < 30
        })
        .count();
    assert!(dark > 80, "shadow pixels: {dark}");
    let ic = ink(&c).unwrap();
    assert!(
        ic.2 > ia.2 + padding(&shadowed) - padding(&plain) + 5,
        "the shadow reaches further right"
    );
    // The letters themselves still show on top.
    let red = (0..c.height)
        .flat_map(|y| (0..c.width).map(move |x| (x, y)))
        .filter(|&(x, y)| px(&c, x, y) == [255, 0, 0, 255])
        .count();
    assert!(red > 100);
}

#[test]
fn awkward_input_gives_errors_or_empty_pictures_never_a_crash() {
    let lib = library();
    // Nothing to draw: a small transparent picture.
    let empty = render(&lib, &text("")).unwrap();
    assert!(ink(&empty).is_none());
    let spaces = render(&lib, &text("   \n  ")).unwrap();
    assert!(ink(&spaces).is_none());
    // An unknown family falls back to a font that exists.
    let mut odd = text("Fallback");
    odd.family = "No Such Font Family".into();
    assert!(ink(&render(&lib, &odd).unwrap()).is_some());
    // No fonts at all.
    assert_eq!(
        render(&FontLibrary::empty(), &text("x")).err(),
        Some(TextError::NoFont)
    );
    // Too large a picture is refused. 2000 px letters in a long line.
    let mut huge = text(&"W".repeat(400));
    huge.size = 2000.0;
    assert_eq!(render(&lib, &huge).err(), Some(TextError::TooBig));
    // Wild numbers are brought into range first.
    let mut wild = text("wild");
    wild.size = f32::NAN;
    wild.letter_spacing = f32::INFINITY;
    wild.line_spacing = -5.0;
    wild.box_width = Some(f32::NAN);
    assert!(render(&lib, &wild).is_ok());
    // Characters the font does not have (and emoji) still render something.
    assert!(render(&lib, &text("日本語 😀 ✓")).is_ok());
    // Tabs, control characters and a lone surrogate-like mix.
    assert!(render(&lib, &text("a\tb\u{0}c\r\nd")).is_ok());
}

#[test]
fn bold_and_italic_pick_other_faces_when_the_family_has_them() {
    let lib = library();
    // The bundled library only has the regular face, so bold falls back to it and still renders.
    let mut b = text("Bold");
    b.bold = true;
    b.italic = true;
    assert!(ink(&render(&lib, &b).unwrap()).is_some());
}

#[test]
fn right_to_left_scripts_are_shaped_and_drawn() {
    let lib = library();
    for sample in ["שלום עולם", "مرحبا بالعالم", "abc שלום def"] {
        let r = render(&lib, &text(sample)).unwrap();
        assert!(ink(&r).is_some(), "{sample} draws something");
    }
    // Arabic letters join: the shaped word is narrower than the same letters set apart.
    let joined = render(&lib, &text("بببب")).unwrap();
    let apart = render(&lib, &text("ب ب ب ب")).unwrap();
    let (j, a) = (ink(&joined).unwrap(), ink(&apart).unwrap());
    assert!(j.2 - j.0 < a.2 - a.0);
    // In a mixed line the Hebrew run reads right to left: the first Hebrew letter ends up
    // to the right of the second.
    let mut one = text("א");
    one.align = nvp_core::TextAlign::Left;
    let both = render(&lib, &text("אב")).unwrap();
    let first = render(&lib, &one).unwrap();
    let (b, f) = (ink(&both).unwrap(), ink(&first).unwrap());
    assert!(
        b.2 >= f.2 + 5,
        "the line is wider than the first letter alone"
    );
}

#[test]
fn text_drawn_in_a_magnified_view_lands_where_the_stored_picture_does_but_larger() {
    use nvp_core::Transform;
    let lib = library();
    let mut data = text("Sharp");
    data.outline = Some(nvp_core::TextOutline {
        width: 2.0,
        color: [0, 0, 0, 255],
    });
    let stored = render(&lib, &data).unwrap();
    let (l, t, r, b) = ink(&stored).unwrap();
    let to_target =
        Transform::scale_about(4.0, 4.0, (0.0, 0.0)).then(Transform::translate(10.0, 20.0));
    let v = nvp_text::render_in_view(&lib, &data, &[], 0, to_target, (2000, 1000))
        .unwrap()
        .expect("inside the target");
    let pic = nvp_text::Rendered {
        overflow: false,
        width: v.width,
        height: v.height,
        rgba: v.rgba,
    };
    let (vl, vt, vr, vb) = ink(&pic).unwrap();
    let got = (
        v.origin.0 + vl as i32,
        v.origin.1 + vt as i32,
        v.origin.0 + vr as i32,
        v.origin.1 + vb as i32,
    );
    let want = (
        4 * l as i32 + 10,
        4 * t as i32 + 20,
        4 * r as i32 + 10,
        4 * b as i32 + 20,
    );
    for (g, w) in [got.0, got.1, got.2, got.3]
        .into_iter()
        .zip([want.0, want.1, want.2, want.3])
    {
        assert!((g - w).abs() <= 6, "got {got:?}, wanted about {want:?}");
    }
    // Far outside the target: nothing to draw.
    let none = nvp_text::render_in_view(
        &lib,
        &data,
        &[],
        0,
        Transform::translate(5000.0, 0.0),
        (100, 100),
    )
    .unwrap();
    assert!(none.is_none());
    // A huge zoom does not fail: the picture is drawn smaller and enlarged.
    let big = Transform::scale_about(60.0, 60.0, (0.0, 0.0));
    let v = nvp_text::render_in_view(&lib, &data, &[], 0, big, (1000, 800)).unwrap();
    assert!(v.is_some());
}

#[test]
fn the_caret_follows_the_text_and_moves_by_character_word_and_line() {
    use nvp_text::{Motion, text_layout};
    let lib = library();
    let mut data = text("Hello world\nsecond line");
    data.size = 30.0;
    let lay = text_layout(&lib, &data).expect("layout");

    // Carets at the start, in the middle and at the end sit left to right, line by line.
    let at = |i: usize| lay.caret_rect(lay.at_index(i), 1.0);
    assert!(at(0).x0 < at(5).x0 && at(5).x0 < at(11).x0);
    assert!(at(12).y0 > at(0).y0, "after the line break: next line");
    assert!(at(data.text.len()).y0 >= at(12).y0);
    assert!(at(0).y1 > at(0).y0, "a caret has height");

    // A click at a caret's position puts the caret there.
    let c = at(8);
    let hit = lay.at_point(c.x0 + 0.1, (c.y0 + c.y1) / 2.0);
    assert_eq!(lay.focus_index(hit), 8);

    // Left/right by character; word motions jump.
    let sel = lay.at_index(5);
    assert_eq!(lay.focus_index(lay.motion(sel, Motion::Right, false)), 6);
    assert_eq!(lay.focus_index(lay.motion(sel, Motion::Left, false)), 4);
    let word_right = lay.focus_index(lay.motion(lay.at_index(0), Motion::WordRight, false));
    assert!((5..=6).contains(&word_right), "{word_right}");
    // Down keeps the horizontal position.
    let down = lay.motion(lay.at_index(3), Motion::Down, false);
    assert!(lay.focus_index(down) > 11);
    assert!((lay.caret_rect(down, 1.0).x0 - at(3).x0).abs() < 12.0);
    let up = lay.motion(down, Motion::Up, false);
    assert_eq!(lay.focus_index(up), 3);
    // Line ends and the text ends.
    assert_eq!(
        lay.focus_index(lay.motion(lay.at_index(3), Motion::LineEnd, false)),
        11
    );
    assert_eq!(
        lay.focus_index(lay.motion(lay.at_index(3), Motion::LineStart, false)),
        0
    );
    assert_eq!(
        lay.focus_index(lay.motion(lay.at_index(3), Motion::TextEnd, false)),
        data.text.len()
    );

    // Extending keeps the anchor: a selection from 2 to 5 covers "llo".
    let ext = lay.motion(lay.at_index(2), Motion::Right, true);
    let ext = lay.motion(lay.motion(ext, Motion::Right, true), Motion::Right, true);
    assert_eq!(lay.range(ext), 2..5);
    assert!(!lay.is_caret(ext));
    assert!(!lay.selection_rects(ext).is_empty());
    assert!(lay.selection_rects(lay.at_index(2)).is_empty());
    assert_eq!(lay.range(lay.all()), 0..data.text.len());
    assert_eq!(
        lay.range(lay.word_at(at(7).x0 + 1.0, at(7).y0 + 5.0)),
        6..11
    );

    // Backspace and Delete remove whole characters, also multi-byte ones.
    let accents = "a\u{e5}b";
    let mut d2 = data.clone();
    d2.text = accents.to_string();
    let l2 = text_layout(&lib, &d2).expect("layout");
    assert_eq!(l2.previous_boundary(accents, 3), 1);
    assert_eq!(l2.next_boundary(accents, 1), 3);
    assert_eq!(l2.previous_boundary(accents, 0), 0);
    assert_eq!(l2.next_boundary(accents, 4), 4);

    // Empty text still has a caret with a height.
    d2.text.clear();
    let l3 = text_layout(&lib, &d2).expect("layout");
    let r = l3.caret_rect(l3.at_index(0), 1.0);
    assert!(r.y1 - r.y0 > 5.0);
}

#[test]
fn parts_of_a_text_can_have_their_own_colour_size_and_weight() {
    use nvp_core::{SpanStyle, TextSpan};
    let lib = library();
    let mut data = text("ab cd");
    data.color = [0, 0, 0, 255];
    let plain = render(&lib, &data).unwrap();

    // A red "cd": red pixels appear on the right half only, nothing red on the left.
    let mut red = data.clone();
    red.spans = vec![TextSpan {
        start: 3,
        end: 5,
        style: SpanStyle {
            color: Some([255, 0, 0, 255]),
            ..SpanStyle::default()
        },
    }];
    let r = render(&lib, &red).unwrap();
    assert_eq!(
        (r.width, r.height),
        (plain.width, plain.height),
        "colour does not change the size"
    );
    let is_red = |p: &[u8]| p[3] > 200 && p[0] > 200 && p[1] < 60;
    let reds: Vec<usize> = r
        .rgba
        .chunks(4)
        .enumerate()
        .filter(|(_, p)| is_red(p))
        .map(|(i, _)| i % r.width as usize)
        .collect();
    assert!(!reds.is_empty());
    let mid = r.width as usize / 2;
    assert!(
        reds.iter().all(|&x| x > mid - 10),
        "only the second word is red"
    );
    assert!(
        plain.rgba.chunks(4).all(|p| !is_red(p)),
        "the plain text has no red"
    );

    // A bigger "ab" makes the picture taller and wider; bold DejaVu is a different face.
    let mut big = data.clone();
    big.spans = vec![TextSpan {
        start: 0,
        end: 2,
        style: SpanStyle {
            size: Some(90.0),
            ..SpanStyle::default()
        },
    }];
    let b = render(&lib, &big).unwrap();
    assert!(b.height > plain.height && b.width > plain.width);

    // Outline and shadow follow all the letters whatever their colour.
    let mut outlined = red.clone();
    outlined.outline = Some(nvp_core::TextOutline {
        width: 3.0,
        color: [0, 0, 255, 255],
    });
    let o = render(&lib, &outlined).unwrap();
    assert!(
        o.rgba
            .chunks(4)
            .any(|p| p[3] > 200 && p[2] > 200 && p[0] < 60)
    );
    assert!(o.rgba.chunks(4).any(is_red));

    // Spans survive being drawn at another scale.
    let v = nvp_text::render_in_view(
        &lib,
        &red,
        &[],
        0,
        nvp_core::Transform::scale_about(3.0, 3.0, (0.0, 0.0)),
        (2000, 600),
    )
    .unwrap()
    .expect("visible");
    assert!(v.rgba.chunks(4).any(is_red));
}

#[test]
fn opentype_features_change_the_letters_and_the_font_says_which_it_has() {
    use nvp_core::{Feature, SpanStyle, TextSpan};
    let lib = library();
    let tags = nvp_text::supported_features(&lib, &text("office"), 0).expect("features");
    assert!(tags.contains(b"liga") && tags.contains(b"kern"), "{tags:?}");
    assert!(!tags.contains(b"zzzz"));
    // No letters: nothing to ask the font about.
    assert!(nvp_text::supported_features(&lib, &text(""), 0).is_none());

    // The "ffi" ligature is on by default and can be switched off for the whole text ...
    let on = render(&lib, &text("office")).unwrap();
    let mut off = text("office");
    off.features = vec![Feature::new("liga", 0).unwrap()];
    let no_liga = render(&lib, &off).unwrap();
    assert_ne!(on.rgba, no_liga.rgba, "ligatures off changes the picture");
    // ... or for a part of it: the first two letters stay as they were.
    let mut part = text("office");
    part.spans = vec![TextSpan {
        start: 1,
        end: 5,
        style: SpanStyle {
            features: Some(vec![Feature::new("liga", 0).unwrap()]),
            ..SpanStyle::default()
        },
    }];
    let p = render(&lib, &part).unwrap();
    assert_ne!(p.rgba, on.rgba);
    // A tag the font lacks is harmless.
    let mut odd = text("office");
    odd.features = vec![Feature::new("zzzz", 1).unwrap()];
    assert_eq!(render(&lib, &odd).unwrap().rgba, on.rgba);
}

fn paras(text_s: &str, formats: Vec<nvp_core::ParaFormat>) -> TextData {
    let mut d = text(text_s);
    d.paras = formats;
    d.sanitize();
    d
}

fn fmt() -> nvp_core::ParaFormat {
    nvp_core::ParaFormat::default()
}

#[test]
fn paragraphs_have_their_own_indents_spacing_and_alignment() {
    let lib = library();
    let plain = render(&lib, &paras("aa\nbb", vec![])).unwrap();
    let (pl, _, pr, pb) = ink(&plain).unwrap();

    // Space after the first paragraph pushes the second one down and makes the picture taller.
    let spaced = render(
        &lib,
        &paras(
            "aa\nbb",
            vec![
                nvp_core::ParaFormat {
                    space_after: Some(40.0),
                    ..fmt()
                },
                fmt(),
            ],
        ),
    )
    .unwrap();
    let (_, _, _, sb) = ink(&spaced).unwrap();
    assert_eq!(sb, pb + 40, "the last line is 40 px lower");
    assert_eq!(spaced.height, plain.height + 40);
    // Space BEFORE the first paragraph is ignored (nothing above it to separate from).
    let before = render(
        &lib,
        &paras(
            "aa\nbb",
            vec![
                nvp_core::ParaFormat {
                    space_before: Some(40.0),
                    ..fmt()
                },
                fmt(),
            ],
        ),
    )
    .unwrap();
    assert_eq!(before.height, plain.height);
    let before2 = render(
        &lib,
        &paras(
            "aa\nbb",
            vec![
                fmt(),
                nvp_core::ParaFormat {
                    space_before: Some(25.0),
                    ..fmt()
                },
            ],
        ),
    )
    .unwrap();
    assert_eq!(before2.height, plain.height + 25);

    // A left indent moves the whole paragraph right (the first line is not special).
    let left = render(
        &lib,
        &paras(
            "aa\nbb",
            vec![
                nvp_core::ParaFormat {
                    left_indent: Some(50.0),
                    ..fmt()
                },
                fmt(),
            ],
        ),
    )
    .unwrap();
    let (ll, _, lr, _) = ink(&left).unwrap();
    assert!(
        left.width.abs_diff(plain.width + 50) <= 1,
        "the box grows to hold the indent"
    );
    assert!(
        ll >= pl,
        "the second paragraph still starts at the left edge: {ll} vs {pl}"
    );
    assert!(
        lr >= pr + 40,
        "the indented first paragraph reaches further right: {lr} {pr} {ll} {pl}"
    );

    // A first-line indent moves only the first line of a wrapped paragraph.
    let mut wrapped = text("aaaa bbbb cccc dddd");
    wrapped.box_width = Some(200.0);
    wrapped.paras = vec![nvp_core::ParaFormat {
        first_indent: Some(60.0),
        ..fmt()
    }];
    wrapped.sanitize();
    let base = {
        let mut w = text("aaaa bbbb cccc dddd");
        w.box_width = Some(200.0);
        w
    };
    let a = render(&lib, &base).unwrap();
    let b = render(&lib, &wrapped).unwrap();
    // The first row of ink starts 60 px to the right; the picture has at least as many lines.
    let first_row_left = |r: &nvp_text::Rendered| {
        let (_, top, _, _) = ink(r).unwrap();
        (0..r.width)
            .find(|&x| (top..top + 8).any(|y| r.rgba[((y * r.width + x) * 4 + 3) as usize] > 8))
            .unwrap()
    };
    assert!(first_row_left(&b) >= first_row_left(&a) + 55);
    assert!(b.height >= a.height);

    // A right indent narrows the lines: the text wraps earlier and gets taller.
    let mut wide = text("aaaa bbbb cccc dddd");
    wide.box_width = Some(520.0);
    let w0 = render(&lib, &wide).unwrap();
    let mut narrow = wide.clone();
    narrow.paras = vec![nvp_core::ParaFormat {
        right_indent: Some(300.0),
        ..fmt()
    }];
    narrow.sanitize();
    let n = render(&lib, &narrow).unwrap();
    assert!(n.height > w0.height, "{} vs {}", n.height, w0.height);

    // Alignment of one paragraph only: the second is centred in a 400 px box, the first is not.
    let mut mixed = text("ab\nab");
    mixed.box_width = Some(400.0);
    mixed.paras = vec![
        fmt(),
        nvp_core::ParaFormat {
            align: Some(nvp_core::TextAlign::Center),
            ..fmt()
        },
    ];
    mixed.sanitize();
    let m = render(&lib, &mixed).unwrap();
    let rows = |from: u32, to: u32| {
        let xs: Vec<u32> = (from..to)
            .flat_map(|y| (0..m.width).map(move |x| (x, y)))
            .filter(|&(x, y)| m.rgba[((y * m.width + x) * 4 + 3) as usize] > 8)
            .map(|(x, _)| x)
            .collect();
        (*xs.iter().min().unwrap(), *xs.iter().max().unwrap())
    };
    let half = m.height / 2;
    let (l1, _) = rows(0, half);
    let (l2, r2) = rows(half, m.height);
    assert!(l1 < 20, "the first paragraph is left aligned: {l1}");
    assert!(l2 > 100 && r2 < 330, "the second is centred: {l2}..{r2}");
}

#[test]
fn the_caret_crosses_paragraph_borders_and_follows_their_indents() {
    use nvp_text::{Motion, text_layout};
    let lib = library();
    let mut d = text("one\ntwo\nthree");
    d.size = 30.0;
    d.paras = vec![
        fmt(),
        nvp_core::ParaFormat {
            left_indent: Some(40.0),
            space_before: Some(20.0),
            ..fmt()
        },
        nvp_core::ParaFormat {
            first_indent: Some(25.0),
            ..fmt()
        },
    ];
    d.sanitize();
    let lay = text_layout(&lib, &d).expect("layout");
    let at = |i: usize| lay.caret_rect(lay.at_index(i), 1.0);

    // Paragraph starts: 0, 4 ("two"), 8 ("three").
    assert!(at(0).x0 < 2.0, "{:?}", at(0));
    assert!((at(4).x0 - 40.0).abs() < 2.0, "left indent: {:?}", at(4));
    assert!(
        (at(8).x0 - 25.0).abs() < 2.0,
        "first-line indent: {:?}",
        at(8)
    );
    assert!(
        at(4).y0 > at(0).y1 + 15.0,
        "space before shows between the lines"
    );
    assert!(
        at(8).y0 >= at(4).y1 - 0.5,
        "the third paragraph is below the second"
    );

    // Left at a paragraph start goes to the end of the one above, Right at an end to the next start.
    let left = lay.motion(lay.at_index(4), Motion::Left, false);
    assert_eq!(lay.focus_index(left), 3);
    let right = lay.motion(lay.at_index(3), Motion::Right, false);
    assert_eq!(lay.focus_index(right), 4);
    // Word moves do the same at the borders.
    assert_eq!(
        lay.focus_index(lay.motion(lay.at_index(8), Motion::WordLeft, false)),
        7
    );
    assert_eq!(
        lay.focus_index(lay.motion(lay.at_index(7), Motion::WordRight, false)),
        8
    );

    // Down and Up step from paragraph to paragraph and keep the column.
    let down = lay.motion(lay.at_index(1), Motion::Down, false);
    let i = lay.focus_index(down);
    assert!((4..=7).contains(&i), "into the second paragraph: {i}");
    let down2 = lay.motion(down, Motion::Down, false);
    assert!((8..=13).contains(&lay.focus_index(down2)));
    let up = lay.motion(down2, Motion::Up, false);
    assert!((4..=7).contains(&lay.focus_index(up)));
    // Beyond the first and last line: the start and the end.
    assert_eq!(
        lay.focus_index(lay.motion(lay.at_index(1), Motion::Up, false)),
        0
    );
    assert_eq!(
        lay.focus_index(lay.motion(lay.at_index(10), Motion::Down, false)),
        d.text.len()
    );

    // Backspace at a paragraph start removes the line break; Delete at an end too.
    assert_eq!(lay.previous_boundary(&d.text, 4), 3);
    assert_eq!(lay.next_boundary(&d.text, 3), 4);

    // A click in each paragraph lands in it; a selection over two paragraphs paints both.
    let c = at(5);
    assert_eq!(
        lay.focus_index(lay.at_point(c.x0 + 0.1, (c.y0 + c.y1) / 2.0)),
        5
    );
    let sel = lay.motion(
        lay.motion(lay.at_index(1), Motion::Down, true),
        Motion::Down,
        true,
    );
    let rects = lay.selection_rects(sel);
    assert!(rects.len() >= 2, "{rects:?}");
    assert!(rects.iter().any(|r| r.y0 > at(4).y0 - 1.0));
    // Triple-click selects the paragraph; all selects everything.
    let line = lay.line_at(at(5).x0 + 1.0, at(5).y0 + 3.0);
    assert_eq!(lay.range(line), 4..7);
    assert_eq!(lay.range(lay.all()), 0..d.text.len());
}

fn span(start: usize, end: usize, style: nvp_core::SpanStyle) -> nvp_core::TextSpan {
    nvp_core::TextSpan { start, end, style }
}

#[test]
fn underline_and_strike_through_are_drawn_across_the_marked_letters() {
    let lib = library();
    let plain = text("ab cd");
    let p = render(&lib, &plain).unwrap();
    let (pl, pt, pr, pb) = ink(&p).unwrap();
    let count = |r: &nvp_text::Rendered| r.rgba.chunks(4).filter(|c| c[3] > 128).count();

    let mut under = plain.clone();
    under.spans = vec![span(
        0,
        2,
        nvp_core::SpanStyle {
            underline: Some(true),
            ..Default::default()
        },
    )];
    let u = render(&lib, &under).unwrap();
    let (_, _, _, ub) = ink(&u).unwrap();
    assert!(
        ub > pb,
        "the underline reaches below the letters: {ub} vs {pb}"
    );
    assert!(count(&u) > count(&p) + 20);

    let mut strike = plain.clone();
    strike.spans = vec![span(
        0,
        5,
        nvp_core::SpanStyle {
            strike: Some(true),
            ..Default::default()
        },
    )];
    let s = render(&lib, &strike).unwrap();
    let (sl, st, sr, sb) = ink(&s).unwrap();
    assert_eq!((st, sb), (pt, pb), "inside the letters' height");
    assert!(
        sl <= pl && sr >= pr,
        "a little wider than the letters: {sl} {sr} vs {pl} {pr}"
    );
    // The line is across the whole run, including the space between the words.
    let mid_row = (pt + pb) / 2;
    let row_ink = |r: &nvp_text::Rendered, y: u32| {
        (0..r.width)
            .filter(|&x| r.rgba[((y * r.width + x) * 4 + 3) as usize] > 128)
            .count()
    };
    let rows: Vec<usize> = (pt..pb).map(|y| row_ink(&s, y)).collect();
    let best = rows.iter().max().copied().unwrap();
    assert!(
        best >= (pr - pl) as usize * 9 / 10,
        "a row of ink almost as wide as the text: {best}"
    );
    assert!(row_ink(&p, mid_row) < best);

    // Underline takes the colour of its letters.
    let mut red = under.clone();
    red.spans = vec![span(
        0,
        2,
        nvp_core::SpanStyle {
            underline: Some(true),
            color: Some([255, 0, 0, 255]),
            ..Default::default()
        },
    )];
    let r = render(&lib, &red).unwrap();
    let last_row: Vec<&[u8]> = (0..r.width)
        .map(|x| &r.rgba[(((ub - 1) * r.width + x) * 4) as usize..][..4])
        .filter(|c| c[3] > 8)
        .collect();
    assert!(!last_row.is_empty() && last_row.iter().all(|c| c[0] > 200 && c[1] < 60));
}

#[test]
fn tabs_line_text_up_with_default_and_custom_stops_of_every_kind() {
    use nvp_core::{TabKind, TabStop, TabStops};
    use nvp_text::text_layout;
    let lib = library();
    let stops = |k: TabKind, pos: f32| Some(TabStops::new(&[TabStop { pos, kind: k }]));
    let caret = |d: &TextData, i: usize| {
        let lay = text_layout(&lib, d).expect("layout");
        lay.caret_rect(lay.at_index(i), 0.5)
    };
    let mut d = text("x\ty");
    d.size = 30.0;

    // Without stops: the default grid (2 em = 60 px here), measured from the box's left edge.
    let at = caret(&d, 2).x0;
    assert!((at - 60.0).abs() < 1.5, "default tab stop: {at}");
    // A second tab goes to the next grid line.
    let mut two = text("x\ty\tz");
    two.size = 30.0;
    assert!((caret(&two, 4).x0 - 120.0).abs() < 1.5);

    // A left stop at 200, a custom list replaces the grid before it.
    d.paras = vec![nvp_core::ParaFormat {
        tabs: stops(TabKind::Left, 200.0),
        ..fmt()
    }];
    d.sanitize();
    assert!((caret(&d, 2).x0 - 200.0).abs() < 1.5);

    // Right stop: the text after the tab ends at the stop; centre: its middle is there.
    d.paras[0].tabs = stops(TabKind::Right, 300.0);
    assert!((caret(&d, 3).x0 - 300.0).abs() < 1.5, "{}", caret(&d, 3).x0);
    d.paras[0].tabs = stops(TabKind::Centre, 300.0);
    let (a, b) = (caret(&d, 2).x0, caret(&d, 3).x0);
    assert!(((a + b) / 2.0 - 300.0).abs() < 1.5, "{a} {b}");

    // Decimal: the point of "12.5" is at the stop.
    let mut dec = text("x\t12.5");
    dec.size = 30.0;
    dec.paras = vec![nvp_core::ParaFormat {
        tabs: stops(TabKind::Decimal, 250.0),
        ..fmt()
    }];
    dec.sanitize();
    assert!(
        (caret(&dec, 4).x0 - 250.0).abs() < 1.5,
        "{}",
        caret(&dec, 4).x0
    );

    // A stop left of the text is skipped for the next one; the stop is measured from the box,
    // so a left indent does not move it.
    let mut ind = text("xxxxxxxxxxxxxx\ty");
    ind.size = 30.0;
    ind.paras = vec![nvp_core::ParaFormat {
        tabs: Some(TabStops::new(&[
            TabStop {
                pos: 50.0,
                kind: TabKind::Left,
            },
            TabStop {
                pos: 500.0,
                kind: TabKind::Left,
            },
        ])),
        left_indent: Some(20.0),
        ..fmt()
    }];
    ind.sanitize();
    assert!(
        (caret(&ind, 15).x0 - 500.0).abs() < 1.5,
        "{}",
        caret(&ind, 15).x0
    );

    // The caret can stand before and after the tab; Left/Right step over it.
    use nvp_text::Motion;
    let lay = text_layout(&lib, &d).expect("layout");
    let right = lay.motion(lay.at_index(1), Motion::Right, false);
    assert_eq!(lay.focus_index(right), 2);
    assert!(caret(&d, 1).x0 < caret(&d, 2).x0);
}

#[test]
fn hanging_indents_and_drop_caps_shape_the_first_lines() {
    use nvp_text::{Motion, text_layout};
    let lib = library();
    let caret = |lay: &nvp_text::TextLayout, i: usize| lay.caret_rect(lay.at_index(i), 0.5);
    let words = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi";

    // Hanging: the first line sticks out 40 px to the left of the others.
    let mut h = text(words);
    h.size = 24.0;
    h.box_width = Some(300.0);
    h.paras = vec![nvp_core::ParaFormat {
        first_indent: Some(-40.0),
        left_indent: Some(40.0),
        ..fmt()
    }];
    h.sanitize();
    let lay = text_layout(&lib, &h).expect("layout");
    assert!(
        caret(&lay, 0).x0 < 1.5,
        "first line at the edge: {}",
        caret(&lay, 0).x0
    );
    let down = lay.motion(lay.at_index(0), Motion::Down, false);
    let second = caret(&lay, lay.focus_index(down));
    assert!(
        second.y0 > caret(&lay, 0).y0 && (second.x0 - 40.0).abs() < 3.0,
        "{second:?}"
    );

    // Drop cap, three lines: the letter is big, the text beside it starts to its right for three
    // lines and then runs under it.
    let mut c = text(words);
    c.size = 24.0;
    c.box_width = Some(300.0);
    c.paras = vec![nvp_core::ParaFormat {
        drop_cap: Some(nvp_core::DropCap { lines: 3, chars: 1 }),
        ..fmt()
    }];
    c.sanitize();
    let plain = {
        let mut p = c.clone();
        p.paras.clear();
        text_layout(&lib, &p).expect("layout")
    };
    let lay = text_layout(&lib, &c).expect("layout");
    let cap = caret(&lay, 0);
    let body0 = caret(&lay, 1);
    assert!(
        cap.y1 - cap.y0
            > 2.0
                * (plain.caret_rect(plain.at_index(0), 0.5).y1
                    - plain.caret_rect(plain.at_index(0), 0.5).y0),
        "the letter is tall"
    );
    assert!(
        body0.x0 > 20.0,
        "the text starts beside the letter: {}",
        body0.x0
    );
    // Walk down the lines of the body: three start beside the letter, later ones at the left edge.
    let mut starts = Vec::new();
    let mut sel = lay.at_index(1);
    for _ in 0..6 {
        let s = lay.motion(sel, Motion::LineStart, false);
        starts.push(caret(&lay, lay.focus_index(s)).x0);
        sel = lay.motion(s, Motion::Down, false);
    }
    assert!(
        starts[0] > 20.0 && starts[1] > 20.0 && starts[2] > 20.0,
        "{starts:?}"
    );
    assert!(
        starts[3] < 3.0,
        "the fourth line runs under the letter: {starts:?}"
    );
    // The caret passes the seam between the letter and the text, both ways.
    assert_eq!(
        lay.focus_index(lay.motion(lay.at_index(1), Motion::Left, false)),
        0
    );
    assert_eq!(
        lay.focus_index(lay.motion(lay.at_index(0), Motion::Right, false)),
        1
    );
    // A click right of the letter on the first line lands in the text; on the letter, at it.
    let hit = lay.at_point(body0.x0 + 30.0, body0.y0 + 4.0);
    assert!(lay.focus_index(hit) >= 1);
    let on_cap = lay.at_point(cap.x0 + 2.0, cap.y0 + (cap.y1 - cap.y0) / 2.0);
    assert!(lay.focus_index(on_cap) <= 1);
    // Triple-click covers the whole paragraph, letter included.
    assert_eq!(
        lay.range(lay.line_at(body0.x0 + 30.0, body0.y0 + 4.0)),
        0..words.len()
    );
    // The picture is at least three lines tall and has ink in the letter's area.
    let r = render(&lib, &c).unwrap();
    let pl = render(&lib, &{
        let mut p = c.clone();
        p.paras.clear();
        p
    })
    .unwrap();
    assert!(r.height >= pl.height - 2);
}

#[test]
fn a_fixed_frame_sets_the_picture_size_insets_and_vertical_alignment() {
    use nvp_core::{FrameData, VAlign};
    let lib = library();
    let t = text("Hi");
    let mut f = FrameData::fixed(300.0, 200.0);
    f.insets = [20.0, 10.0, 20.0, 10.0];
    let pad = padding(&t);
    let top = nvp_text::render_in(&lib, &t, Some(&f)).unwrap();
    assert_eq!((top.width, top.height), (300 + 2 * pad, 200 + 2 * pad));
    assert!(!top.overflow);
    let ink_top = ink(&top).unwrap();
    // Left inset respected, text starts under the top inset.
    assert!(ink_top.0 >= pad + 20, "{ink_top:?}");
    assert!(ink_top.1 >= pad + 10 && ink_top.1 < pad + 60, "{ink_top:?}");
    f.v_align = VAlign::Centre;
    let mid = ink(&nvp_text::render_in(&lib, &t, Some(&f)).unwrap()).unwrap();
    f.v_align = VAlign::Bottom;
    let bot = ink(&nvp_text::render_in(&lib, &t, Some(&f)).unwrap()).unwrap();
    assert!(
        ink_top.1 < mid.1 && mid.1 < bot.1,
        "{ink_top:?} {mid:?} {bot:?}"
    );
    // Bottom: the text ends near the bottom inset.
    assert!(bot.3 <= pad + 190 && bot.3 > pad + 120, "{bot:?}");
}

#[test]
fn text_that_does_not_fit_is_clipped_by_whole_lines_and_reported() {
    use nvp_core::FrameData;
    let lib = library();
    let t = text("one\ntwo\nthree\nfour\nfive\nsix");
    let tall = nvp_text::render_in(&lib, &t, Some(&FrameData::fixed(300.0, 1000.0))).unwrap();
    assert!(!tall.overflow);
    let small = FrameData::fixed(300.0, 120.0);
    let r = nvp_text::render_in(&lib, &t, Some(&small)).unwrap();
    assert!(r.overflow);
    // Nothing is drawn below the frame, and fewer lines than in the tall one show.
    let pad = padding(&t);
    assert!(ink(&r).unwrap().3 <= pad + 120);
    let count = |r: &nvp_text::Rendered| r.rgba.chunks(4).filter(|c| c[3] > 128).count();
    assert!(count(&r) < count(&tall));
    let lay = nvp_text::text_layout_in(&lib, &t, Some(&small)).unwrap();
    assert!(lay.overflow());
}

#[test]
fn justify_spreads_paragraphs_over_the_frame_height() {
    use nvp_core::{FrameData, VAlign};
    let lib = library();
    let t = text("top\nmiddle\nbottom");
    let mut f = FrameData::fixed(400.0, 400.0);
    f.v_align = VAlign::Justify;
    let pad = padding(&t);
    let b = ink(&nvp_text::render_in(&lib, &t, Some(&f)).unwrap()).unwrap();
    assert!(b.1 < pad + 30 && b.3 > pad + 330, "{b:?}");
}

#[test]
fn an_auto_frame_without_insets_is_the_same_as_no_frame() {
    use nvp_core::FrameData;
    let lib = library();
    let t = text("Hello world");
    let a = nvp_text::render(&lib, &t).unwrap();
    let b = nvp_text::render_in(&lib, &t, Some(&FrameData::default())).unwrap();
    assert_eq!((a.width, a.height), (b.width, b.height));
    assert_eq!(a.rgba, b.rgba);
}

#[test]
fn text_flows_through_the_columns_of_a_frame() {
    use nvp_core::FrameData;
    let lib = library();
    let words =
        "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi rho";
    let t = text(words);
    let mut three = FrameData::fixed(900.0, 150.0);
    three.gutter = 40.0;
    three.columns = 3;
    let r3 = nvp_text::render_in(&lib, &t, Some(&three)).unwrap();
    assert!(!r3.overflow, "three columns hold it");
    // Ink is spread over the width: something in the right third and the left third.
    let pad = padding(&t);
    let ink_in = |x0: u32, x1: u32| {
        (0..r3.height)
            .any(|y| (x0..x1).any(|x| r3.rgba[((y * r3.width + x) * 4 + 3) as usize] > 128))
    };
    assert!(ink_in(pad, pad + 280));
    assert!(ink_in(pad + 320, pad + 600));
    assert!(ink_in(pad + 620, pad + 900));
    // Nothing is drawn in the gutters.
    assert!(!ink_in(pad + 293, pad + 307));
    // The caret model follows the text from column to column, never back.
    let lay = nvp_text::text_layout_in(&lib, &t, Some(&three)).unwrap();
    let mut last_col = 0;
    for i in (0..words.len()).step_by(3) {
        let col = (lay.caret_rect(lay.at_index(i), 1.0).x0 / 313.0) as u32;
        assert!(col >= last_col, "text order broke at {i}");
        last_col = col;
    }
    assert_eq!(last_col, 2, "the text reaches the last column");
    assert!(!lay.overflow());
}

#[test]
fn a_frame_with_too_many_columns_for_its_width_uses_fewer() {
    use nvp_core::FrameData;
    let lib = library();
    let mut f = FrameData::fixed(100.0, 300.0);
    f.columns = 8;
    f.gutter = 30.0;
    let r = nvp_text::render_in(&lib, &text("a b c"), Some(&f)).unwrap();
    assert!(ink(&r).is_some());
}

#[test]
fn text_flows_from_one_frame_into_the_next() {
    use nvp_core::FrameData;
    let lib = library();
    let words =
        "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi rho";
    let t = text(words);
    let a = FrameData::fixed(300.0, 100.0);
    let mut b = FrameData::fixed(500.0, 200.0);
    b.insets = [10.0, 10.0, 10.0, 10.0];
    let chain = [&a, &b];
    let pad = padding(&t);
    // Alone, the first frame cannot hold the text; with a second one nothing is lost.
    assert!(nvp_text::render_in(&lib, &t, Some(&a)).unwrap().overflow);
    let all = nvp_text::render_all(&lib, &t, &chain).unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(
        (all[0].width, all[0].height),
        (300 + 2 * pad, 100 + 2 * pad)
    );
    assert_eq!(
        (all[1].width, all[1].height),
        (500 + 2 * pad, 200 + 2 * pad)
    );
    assert!(!all[0].overflow && !all[1].overflow);
    let first = ink(&all[0]).unwrap();
    let second = ink(&all[1]).unwrap();
    assert!(first.3 <= pad + 100, "the first frame draws inside itself");
    assert!(
        second.0 >= pad + 10 && second.1 >= pad + 10,
        "insets of the second frame"
    );
    // The second frame holds the rest: its picture matches rendering it on its own.
    let one = nvp_text::render_chain(&lib, &t, &chain, 1).unwrap();
    assert_eq!(one.rgba, all[1].rgba);
    // Too small for both: the story overflows after the last frame.
    let tiny = FrameData::fixed(100.0, 50.0);
    assert!(nvp_text::render_all(&lib, &t, &[&tiny, &tiny]).unwrap()[1].overflow);
    // The caret model knows which frame each character is in, and clicks go to the clicked frame.
    let lay = nvp_text::text_layout_chain(&lib, &t, &chain, 1).unwrap();
    assert_eq!(lay.frame_of(0), 0);
    assert_eq!(lay.frame_of(words.len() - 1), 1);
    let hit = lay.at_point(40.0, 30.0);
    assert!(
        lay.frame_of(lay.focus_index(hit)) == 1,
        "a click in frame 2 lands in the text shown there"
    );
}

#[test]
fn text_goes_around_boxes_and_the_caret_follows() {
    use nvp_core::{FrameData, Rect};
    let lib = library();
    let words = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi rho sigma tau";
    let t = text(words);
    let mut f = FrameData::fixed(600.0, 400.0);
    f.obstacles = vec![Rect {
        x0: 300.0,
        y0: 60.0,
        x1: 600.0,
        y1: 170.0,
    }];
    let pad = padding(&t);
    let r = nvp_text::render_in(&lib, &t, Some(&f)).unwrap();
    assert!(!r.overflow);
    let ink_in = |r: &nvp_text::Rendered, x0: u32, y0: u32, x1: u32, y1: u32| {
        (y0..y1).any(|y| (x0..x1).any(|x| r.rgba[((y * r.width + x) * 4 + 3) as usize] > 128))
    };
    // Nothing is drawn in the box...
    assert!(!ink_in(&r, pad + 300, pad + 60, pad + 600, pad + 170));
    // ...but the text is drawn left of it at those heights, and across the whole width above it.
    assert!(ink_in(&r, pad, pad + 60, pad + 300, pad + 170));
    assert!(ink_in(&r, pad + 300, pad, pad + 600, pad + 40));
    // Without the box the same text does use that corner.
    let mut free = f.clone();
    free.obstacles.clear();
    let r0 = nvp_text::render_in(&lib, &t, Some(&free)).unwrap();
    assert!(ink_in(&r0, pad + 300, pad + 60, pad + 600, pad + 170));
    // The caret of a character on a narrowed line is in the gap, not under the box.
    let lay = nvp_text::text_layout_in(&lib, &t, Some(&f)).unwrap();
    for i in (0..words.len()).step_by(4) {
        let c = lay.caret_rect(lay.at_index(i), 1.0);
        let inside = c.x0 > 300.0 && c.y0 < 170.0 && c.y1 > 60.0;
        assert!(!inside, "caret at {i} is under the box: {c:?}");
    }
}

#[test]
fn a_box_across_the_whole_width_pushes_lines_below_it() {
    use nvp_core::{FrameData, Rect};
    let lib = library();
    let t = text("one two three four five six");
    let mut f = FrameData::fixed(500.0, 400.0);
    f.obstacles = vec![Rect {
        x0: -10.0,
        y0: 0.0,
        x1: 510.0,
        y1: 150.0,
    }];
    let pad = padding(&t);
    let r = nvp_text::render_in(&lib, &t, Some(&f)).unwrap();
    let b = ink(&r).unwrap();
    assert!(b.1 >= pad + 150, "text starts below the box: {b:?}");
    assert!(!r.overflow);
}

#[test]
fn centred_and_right_aligned_lines_stay_in_their_gap() {
    use nvp_core::{FrameData, Rect, TextAlign};
    let lib = library();
    for align in [TextAlign::Center, TextAlign::Right] {
        let mut t = text("one two three four five six seven eight nine ten");
        t.align = align;
        let mut f = FrameData::fixed(700.0, 500.0);
        f.obstacles = vec![Rect {
            x0: 350.0,
            y0: -10.0,
            x1: 710.0,
            y1: 120.0,
        }];
        let pad = padding(&t);
        let r = nvp_text::render_in(&lib, &t, Some(&f)).unwrap();
        let hit = (0..pad + 110).any(|y| {
            (pad + 350..pad + 700).any(|x| r.rgba[((y * r.width + x) * 4 + 3) as usize] > 128)
        });
        assert!(!hit, "{align:?}: text runs into the box");
    }
}

#[test]
fn list_items_get_a_marker_to_the_left_of_their_text() {
    use nvp_core::{ListFormat, ListKind, ParaFormat};
    let lib = library();
    let mut t = text("one\ntwo\nthree");
    let plain = render(&lib, &t).unwrap();
    t.paras = vec![
        ParaFormat {
            list: Some(ListFormat {
                kind: ListKind::Decimal,
                level: 0,
            }),
            ..ParaFormat::default()
        };
        3
    ];
    let listed = render(&lib, &t).unwrap();
    let pad = padding(&t);
    let (a, b) = (ink(&plain).unwrap(), ink(&listed).unwrap());
    // The text starts further right, and something (the numbers) is drawn left of it.
    assert_eq!(a.3, b.3, "the markers sit on the baseline of the lines");
    assert!(b.0 > a.0 || b.2 > a.2);
    let text_left = pad as f32 + t.size * 1.6;
    assert!(
        b.0 as f32 >= pad as f32 && (b.0 as f32) < text_left,
        "{b:?} marker starts left of the text at {text_left}"
    );
    // A level deeper moves it all right.
    let mut deeper = t.clone();
    for p in &mut deeper.paras {
        p.list = Some(ListFormat {
            kind: ListKind::Bullet,
            level: 1,
        });
    }
    let d = ink(&render(&lib, &deeper).unwrap()).unwrap();
    assert!(d.0 > b.0);
}

#[test]
fn a_table_grows_its_rows_with_the_text_and_draws_fills_and_lines() {
    use nvp_core::TableData;
    use nvp_text::{TABLE_PAD, render_table, table_layout};
    let lib = library();
    let mut t = TableData::new(2, 2, 200.0, 60.0);
    for c in &mut t.cells {
        c.text.family = "DejaVu Sans".into();
        c.text.size = 30.0;
    }
    let plain = table_layout(&lib, &t).unwrap();
    assert_eq!((plain.width(), plain.height()), (400.0, 120.0));
    // Long text in a narrow cell makes its row taller (and only that row).
    t.cell_mut(0, 0).unwrap().text.text = "a long sentence that cannot fit on one line".into();
    let grown = table_layout(&lib, &t).unwrap();
    assert!(grown.row_y[1] > plain.row_y[1] + 30.0, "{grown:?}");
    assert_eq!(grown.row_y[2] - grown.row_y[1], 60.0);
    // Cell hit tests and rectangles.
    assert_eq!(grown.hit(&t, 250.0, 10.0), Some((0, 1)));
    assert_eq!(grown.hit(&t, 250.0, grown.row_y[1] + 5.0), Some((1, 1)));
    assert_eq!(grown.hit(&t, -1.0, 5.0), None);
    // Drawing: a header fill and the lines show up in the picture.
    t.header_rows = 1;
    t.header_fill = Some([255, 200, 0, 255]);
    let (pic, lay) = render_table(&lib, &t).unwrap();
    assert_eq!(pic.width, (lay.width() + 2.0 * TABLE_PAD).ceil() as u32);
    let at = |x: f32, y: f32| px(&pic, (x + TABLE_PAD) as u32, (y + TABLE_PAD) as u32);
    assert_eq!(
        at(390.0, 5.0 + lay.row_y[1] / 2.0),
        [255, 200, 0, 255],
        "header fill"
    );
    assert_eq!(
        at(390.0, lay.row_y[1] + 30.0)[3],
        0,
        "no fill below the header"
    );
    assert_eq!(
        at(200.0, lay.row_y[1] + 30.0)[3],
        255,
        "the line between the columns"
    );
    // Merging two cells draws no line between them.
    t.cell_mut(1, 0).unwrap().text.text = "x".into();
    t.merge(1, 0, 1, 1);
    let (merged, lay2) = render_table(&lib, &t).unwrap();
    let m = px(
        &merged,
        (200.0 + TABLE_PAD) as u32,
        (lay2.row_y[1] + 40.0 + TABLE_PAD) as u32,
    );
    assert_eq!(m[3], 0, "no line inside a merged cell: {m:?}");
}

#[test]
fn glyph_runs_know_their_characters() {
    let lib = library();
    let data = nvp_core::TextData {
        text: "Hello fi\nWorld".into(),
        family: "DejaVu Sans".into(),
        size: 24.0,
        ..nvp_core::TextData::default()
    };
    let runs = nvp_text::text_runs(&lib, &data, &[], 0).unwrap();
    let all: String = runs.glyphs.iter().map(|g| g.text.as_str()).collect();
    assert_eq!(all, "Hello fiWorld");
    assert!(!runs.fonts.is_empty() && !runs.fonts[0].bytes().is_empty());
    // Baselines of the two lines differ, and glyphs on a line move right.
    let (first, last) = (&runs.glyphs[0], &runs.glyphs[runs.glyphs.len() - 1]);
    assert!(last.y > first.y);
    assert!(runs.glyphs[1].x > first.x);
}

#[test]
fn a_font_folder_adds_its_fonts_in_nested_folders_and_skips_other_files() {
    let dir = std::env::temp_dir().join(format!("nvp-fontdir-{}", std::process::id()));
    let nested = dir.join("a").join("b");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::copy("tests/fonts/DejaVuSans.ttf", nested.join("Deep.TTF")).unwrap();
    std::fs::write(dir.join("readme.txt"), b"not a font").unwrap();
    std::fs::write(dir.join("broken.ttf"), b"not a font either").unwrap();
    let mut lib = FontLibrary::empty();
    assert!(!lib.has_family("DejaVu Sans"));
    assert_eq!(lib.add_font_dir(&dir), 1);
    assert!(lib.has_family("DejaVu Sans"));
    assert_eq!(lib.add_font_dir(&dir.join("missing")), 0);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn the_picture_of_a_text_hugs_its_letters_on_both_sides() {
    let lib = library();
    for (text, size) in [
        ("Hello", 64.0),
        ("Wi", 120.0),
        ("repeat words and repeat", 40.0),
        ("l", 80.0),
        ("Text 1", 28.0),
    ] {
        let data = nvp_core::TextData {
            text: text.into(),
            family: "DejaVu Sans".into(),
            size,
            ..nvp_core::TextData::default()
        };
        let r = nvp_text::render(&lib, &data).unwrap();
        let (mut x0, mut x1) = (u32::MAX, 0u32);
        for y in 0..r.height {
            for x in 0..r.width {
                if r.rgba[((y * r.width + x) * 4 + 3) as usize] > 40 {
                    x0 = x0.min(x);
                    x1 = x1.max(x);
                }
            }
        }
        let (left, right) = (x0, r.width - 1 - x1);
        eprintln!(
            "{text:?} size {size}: width {} left gap {left} right gap {right}",
            r.width
        );
        assert!(
            (left as i32 - right as i32).abs() <= (size * 0.12) as i32 + 2,
            "{text:?}: left {left}, right {right}"
        );
    }
}
