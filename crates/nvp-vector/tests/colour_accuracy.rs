//! Colour accuracy reference cases.
//!
//! Every case is composited by the CPU reference (`nvp_raster::composite_document`, the answer
//! key the GPU is tested against) and compared with two independent answers worked out here:
//!
//! * "encoded": the sums done on sRGB-encoded values, which is what web browsers, SVG/CSS and
//!   the default settings of common photo editors do;
//! * "linear": the sums done in linear light, the model this program documents.
//!
//! Every document has a "Blend colours in" setting (`nvp_core::BlendSpace`). In linear-light
//! documents the asserts pin which of the two answers the program gives, so a change of the
//! colour model cannot happen unnoticed; in sRGB-blended documents every case must give the
//! encoded answer. `--nocapture` prints the tables of every case.

#![allow(clippy::unwrap_used)]

use nvp_core::blend::{BlendMode, blend_channel};
use nvp_core::fill::{FillData, GradientShape, Stop};
use nvp_core::filter::Filter;
use nvp_core::pixels::{srgb_decode, srgb_encode};
use nvp_core::{BlendSpace, Document, GradientStop, LayerId, LayerKind, Paint, Spread, VectorData};

const W: u32 = 101;
const H: u32 = 9;

/// An 8-bit code (0..=255) of a linear value, the way an export writes it.
fn code(lin: f32) -> f32 {
    (srgb_encode(lin.clamp(0.0, 1.0)) * 255.0).round()
}

fn dec(c: f32) -> f32 {
    srgb_decode(c / 255.0)
}

/// Mixing two codes by `a` on encoded values.
fn enc_mix(under: f32, over: f32, a: f32) -> f32 {
    (over * a + under * (1.0 - a)).round()
}

/// Mixing two codes by `a` in linear light.
fn lin_mix(under: f32, over: f32, a: f32) -> f32 {
    code(dec(over) * a + dec(under) * (1.0 - a))
}

fn page(sp: BlendSpace, colour: [u8; 4]) -> (Document, LayerId) {
    let mut doc = Document::new(W, H, 72.0);
    let mut setup = doc.colour().clone();
    setup.blend = sp;
    doc.set_colour(setup);
    let bg = doc.add_layer(None, "page", LayerKind::Pixel).unwrap();
    doc.pixels_mut(bg).unwrap().fill_rect(0, 0, W, H, colour);
    (doc, bg)
}

fn pixel_layer(doc: &mut Document, colour: [u8; 4]) -> LayerId {
    let id = doc.add_layer(None, "top", LayerKind::Pixel).unwrap();
    doc.pixels_mut(id).unwrap().fill_rect(0, 0, W, H, colour);
    id
}

/// The composite at (x, y) as 8-bit codes (red, green, blue).
fn shown(doc: &Document, x: u32, y: u32) -> [f32; 3] {
    let out = nvp_raster::composite_document(doc);
    let p = out[(y * W + x) as usize];
    [code(p[0]), code(p[1]), code(p[2])]
}

struct Row {
    case: &'static str,
    program: f32,
    encoded: f32,
    linear: f32,
}

fn report(rows: &[Row]) {
    eprintln!("| Case | Program | Encoded (browser / editor default) | Linear light |");
    eprintln!("|---|---:|---:|---:|");
    for r in rows {
        eprintln!(
            "| {} | {} | {} | {} |",
            r.case, r.program, r.encoded, r.linear
        );
    }
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() <= 1.0
}

fn fill_layer(doc: &mut Document, fill: FillData) -> LayerId {
    let id = doc.add_layer(None, "fill", LayerKind::Fill).unwrap();
    doc.set_fill(id, fill).unwrap();
    id
}

fn linear_fill(stops: Vec<Stop>) -> FillData {
    FillData::Gradient {
        shape: GradientShape::Linear,
        angle: 0.0,
        scale: 100.0,
        center: [0.5, 0.5],
        reverse: false,
        stops,
        seed: 0,
        roughness: 0.5,
    }
}

fn stop(pos: f32, color: [f32; 3], alpha: f32) -> Stop {
    Stop { pos, color, alpha }
}

/// A shape layer covering the whole canvas with `paint`.
fn shape_layer(doc: &mut Document, paint: Paint) -> LayerId {
    let data = VectorData {
        paths: vec![nvp_vector::rectangle(
            -2.0,
            -2.0,
            W as f32 + 2.0,
            H as f32 + 2.0,
        )],
        fill: Some(paint),
        ..VectorData::default()
    };
    let r = nvp_vector::render(&data, Some((0, 0, W as i32, H as i32))).unwrap();
    let id = doc.add_layer(None, "shape", LayerKind::Pixel).unwrap();
    let (ox, oy) = (r.origin.0.max(0) as u32, r.origin.1.max(0) as u32);
    doc.pixels_mut(id)
        .unwrap()
        .blit_rgba8(ox, oy, r.width, r.height, &r.rgba);
    doc.replace_vector(id, Some(data)).unwrap();
    id
}

/// The mid pixel of a canvas-wide gradient (pixel 50 of 101 sits at t = 0.5).
const MID: u32 = 50;

#[test]
fn colour_accuracy_reference_table() {
    for sp in BlendSpace::ALL {
        eprintln!("\nBlend colours in: {}", sp.label());
        let rows = table(sp);
        report(&rows);
        if sp == BlendSpace::Srgb {
            // An sRGB-blended document mixes everything on encoded values, like other programs.
            for r in &rows {
                assert!(
                    near(r.program, r.encoded),
                    "{}: {} (encoded {})",
                    r.case,
                    r.program,
                    r.encoded
                );
            }
        }
    }
}

/// The table for a document that blends in `sp`. The asserts pin the linear-light model.
fn table(sp: BlendSpace) -> Vec<Row> {
    let lin_mode = sp == BlendSpace::Linear;
    let mut rows = Vec::new();

    // 1. Layer opacity: black at 50 % over white.
    let (mut d, _) = page(sp, [255, 255, 255, 255]);
    let top = pixel_layer(&mut d, [0, 0, 0, 255]);
    d.layer_mut(top).unwrap().opacity = 0.5;
    let p = shown(&d, MID, 4)[0];
    rows.push(Row {
        case: "Black layer, opacity 50 %, over white",
        program: p,
        encoded: enc_mix(255.0, 0.0, 0.5),
        linear: lin_mix(255.0, 0.0, 0.5),
    });
    assert!(
        !lin_mode || near(p, lin_mix(255.0, 0.0, 0.5)),
        "opacity mixes in linear light: {p}"
    );

    // 2. Opacity with colours: red at 50 % over blue (red channel shown).
    let (mut d, _) = page(sp, [0, 0, 255, 255]);
    let top = pixel_layer(&mut d, [255, 0, 0, 255]);
    d.layer_mut(top).unwrap().opacity = 0.5;
    let p = shown(&d, MID, 4);
    rows.push(Row {
        case: "Red layer, opacity 50 %, over blue (R and B each)",
        program: p[0],
        encoded: enc_mix(0.0, 255.0, 0.5),
        linear: lin_mix(0.0, 255.0, 0.5),
    });

    // 3. Pixel alpha (what a soft brush on its own layer or a placed PNG's edge leaves):
    //    black at alpha 128 on its own layer over white.
    let (mut d, _) = page(sp, [255, 255, 255, 255]);
    pixel_layer(&mut d, [0, 0, 0, 128]);
    let p = shown(&d, MID, 4)[0];
    rows.push(Row {
        case: "Black pixels with alpha 128 on their own layer, over white",
        program: p,
        encoded: enc_mix(255.0, 0.0, 128.0 / 255.0),
        linear: lin_mix(255.0, 0.0, 128.0 / 255.0),
    });
    assert!(!lin_mode || near(p, lin_mix(255.0, 0.0, 128.0 / 255.0)));

    // 4. The same black at alpha 128 painted ONTO the white layer (the brush mixes on the
    //    8-bit codes there): a different answer for the same stroke.
    let (mut d, bg) = page(sp, [255, 255, 255, 255]);
    {
        let img = d.pixels_mut(bg).unwrap();
        let mut rec = nvp_core::StrokeRecorder::new(bg);
        let brush = nvp_raster::Brush {
            radius: 200.0,
            hardness: 0.999,
            opacity: 128.0 / 255.0,
            color: [0, 0, 0],
            ..Default::default()
        };
        nvp_raster::stamp(img, &mut rec, &brush, None, 50.5, 4.5);
    }
    let direct = shown(&d, MID, 4)[0];
    rows.push(Row {
        case: "The same black at 50 % brushed straight onto the white layer",
        program: direct,
        encoded: enc_mix(255.0, 0.0, 128.0 / 255.0),
        linear: lin_mix(255.0, 0.0, 128.0 / 255.0),
    });
    assert!(
        !lin_mode || near(direct, enc_mix(255.0, 0.0, 128.0 / 255.0)),
        "{direct}"
    );

    // 5. Soft brush falloff: a soft black dab on its own layer vs straight on the page, at
    //    half the radius.
    let soft = nvp_raster::Brush {
        radius: 40.0,
        hardness: 0.0,
        opacity: 1.0,
        color: [0, 0, 0],
        ..Default::default()
    };
    // Hardness 0: at half the radius the smoothstep falloff is exactly one half.
    let cover = 0.5;
    let (mut own, _) = page(sp, [255, 255, 255, 255]);
    let layer = own.add_layer(None, "paint", LayerKind::Pixel).unwrap();
    {
        let img = own.pixels_mut(layer).unwrap();
        let mut rec = nvp_core::StrokeRecorder::new(layer);
        nvp_raster::stamp(img, &mut rec, &soft, None, 30.5, 4.5);
    }
    let on_layer = shown(&own, 50, 4)[0];
    let (mut flat, bg) = page(sp, [255, 255, 255, 255]);
    {
        let img = flat.pixels_mut(bg).unwrap();
        let mut rec = nvp_core::StrokeRecorder::new(bg);
        nvp_raster::stamp(img, &mut rec, &soft, None, 30.5, 4.5);
    }
    let on_page = shown(&flat, 50, 4)[0];
    rows.push(Row {
        case: "Soft black dab at half its radius, on its own layer",
        program: on_layer,
        encoded: enc_mix(255.0, 0.0, cover),
        linear: lin_mix(255.0, 0.0, cover),
    });
    rows.push(Row {
        case: "The same dab painted straight onto the white page",
        program: on_page,
        encoded: enc_mix(255.0, 0.0, cover),
        linear: lin_mix(255.0, 0.0, cover),
    });

    // 6. Gradient fill layer black -> white, middle.
    let (mut d, _) = page(sp, [255, 255, 255, 255]);
    fill_layer(
        &mut d,
        linear_fill(vec![stop(0.0, [0.0; 3], 1.0), stop(1.0, [1.0; 3], 1.0)]),
    );
    let p = shown(&d, MID, 4)[0];
    rows.push(Row {
        case: "Gradient fill layer black -> white, middle",
        program: p,
        encoded: 128.0,
        linear: code(0.5),
    });
    assert!(
        !lin_mode || near(p, 128.0),
        "fill gradients are mixed as displayed: {p}"
    );

    // 7. Gradient fill layer red -> green, middle (red channel; green is the same).
    let (mut d, _) = page(sp, [255, 255, 255, 255]);
    fill_layer(
        &mut d,
        linear_fill(vec![
            stop(0.0, [1.0, 0.0, 0.0], 1.0),
            stop(1.0, [0.0, 1.0, 0.0], 1.0),
        ]),
    );
    let p = shown(&d, MID, 4);
    rows.push(Row {
        case: "Gradient fill layer red -> green, middle (R; G the same)",
        program: p[0],
        encoded: 128.0,
        linear: code(0.5),
    });

    // 8. Gradient fill layer black -> transparent over white, middle.
    let (mut d, _) = page(sp, [255, 255, 255, 255]);
    fill_layer(
        &mut d,
        linear_fill(vec![stop(0.0, [0.0; 3], 1.0), stop(1.0, [0.0; 3], 0.0)]),
    );
    let p = shown(&d, MID, 4)[0];
    rows.push(Row {
        case: "Gradient fill layer black -> transparent, over white, middle",
        program: p,
        encoded: enc_mix(255.0, 0.0, 0.5),
        linear: lin_mix(255.0, 0.0, 0.5),
    });
    assert!(!lin_mode || near(p, lin_mix(255.0, 0.0, 0.5)), "{p}");

    // 9. Vector shape with a gradient black -> white, middle.
    let g = |c: [u8; 4], pos| GradientStop { pos, color: c };
    let (mut d, _) = page(sp, [255, 255, 255, 255]);
    shape_layer(
        &mut d,
        Paint::Linear {
            from: (0.0, 0.0),
            to: (W as f32, 0.0),
            stops: vec![g([0, 0, 0, 255], 0.0), g([255, 255, 255, 255], 1.0)],
            spread: Spread::Pad,
        },
    );
    let p = shown(&d, MID, 4)[0];
    rows.push(Row {
        case: "Shape with a linear gradient black -> white, middle",
        program: p,
        encoded: 128.0,
        linear: code(0.5),
    });

    // 10. Vector shape black -> transparent over white.
    let (mut d, _) = page(sp, [255, 255, 255, 255]);
    shape_layer(
        &mut d,
        Paint::Linear {
            from: (0.0, 0.0),
            to: (W as f32, 0.0),
            stops: vec![g([0, 0, 0, 255], 0.0), g([0, 0, 0, 0], 1.0)],
            spread: Spread::Pad,
        },
    );
    let p = shown(&d, MID, 4)[0];
    rows.push(Row {
        case: "Shape gradient black -> transparent, over white, middle",
        program: p,
        encoded: enc_mix(255.0, 0.0, 0.5),
        linear: lin_mix(255.0, 0.0, 0.5),
    });

    // 11. A shape filled with black at 50 % paint alpha vs a black shape at 50 % layer
    //     opacity: the same look in other programs.
    let (mut d, _) = page(sp, [255, 255, 255, 255]);
    shape_layer(&mut d, Paint::Solid([0, 0, 0, 128]));
    let paint_alpha = shown(&d, MID, 4)[0];
    rows.push(Row {
        case: "Black shape, paint alpha 50 %, over white",
        program: paint_alpha,
        encoded: enc_mix(255.0, 0.0, 128.0 / 255.0),
        linear: lin_mix(255.0, 0.0, 128.0 / 255.0),
    });
    let (mut d, _) = page(sp, [255, 255, 255, 255]);
    let s = shape_layer(&mut d, Paint::Solid([0, 0, 0, 255]));
    d.layer_mut(s).unwrap().opacity = 128.0 / 255.0;
    let layer_opacity = shown(&d, MID, 4)[0];
    rows.push(Row {
        case: "Black shape, layer opacity 50 %, over white",
        program: layer_opacity,
        encoded: enc_mix(255.0, 0.0, 128.0 / 255.0),
        linear: lin_mix(255.0, 0.0, 128.0 / 255.0),
    });

    // 12. Blend modes, mid grey (code 128) over mid grey.
    for (mode, name) in [
        (BlendMode::Multiply, "Multiply: grey 128 on grey 128"),
        (BlendMode::Screen, "Screen: grey 128 on grey 128"),
        (
            BlendMode::Overlay,
            "Overlay: grey 128 on grey 128 (neutral in editors)",
        ),
        (
            BlendMode::SoftLight,
            "Soft Light: grey 128 on grey 128 (neutral in editors)",
        ),
        (BlendMode::Overlay, "Overlay: grey 128 on code 200"),
    ] {
        let under = if name.contains("200") { 200u8 } else { 128 };
        let (mut d, _) = page(sp, [under, under, under, 255]);
        let top = pixel_layer(&mut d, [128, 128, 128, 255]);
        d.layer_mut(top).unwrap().blend = mode;
        let p = shown(&d, MID, 4)[0];
        let u = f32::from(under);
        let enc = (blend_channel(mode, u / 255.0, 128.0 / 255.0).unwrap() * 255.0).round();
        let lin = code(blend_channel(mode, dec(u), dec(128.0)).unwrap());
        rows.push(Row {
            case: name,
            program: p,
            encoded: enc,
            linear: lin,
        });
        assert!(
            !lin_mode || near(p, lin),
            "{name}: blend modes work in linear light: {p}"
        );
    }

    // 13. Gaussian blur of a hard black/white edge: the pixel where the edge was.
    let (mut d, bg) = page(sp, [255, 255, 255, 255]);
    d.pixels_mut(bg)
        .unwrap()
        .fill_rect(0, 0, 50, H, [0, 0, 0, 255]);
    let blur = d.add_layer(None, "blur", LayerKind::LiveFilter).unwrap();
    d.set_filter(blur, Filter::GaussianBlur { radius: 6.0 })
        .unwrap();
    let out = nvp_raster::composite_document(&d);
    // Pixels 49 and 50 sit on either side of the edge: their mean is the edge's middle.
    let row = |x: u32| out[(4 * W + x) as usize][0];
    let p = code((row(49) + row(50)) / 2.0);
    rows.push(Row {
        case: "Gaussian blur 6 of a black/white edge, at the edge",
        program: p,
        encoded: 128.0,
        linear: code(0.5),
    });

    // 14. Colour overlay effect, red at 50 % on a white layer.
    let (mut d, bg) = page(sp, [255, 255, 255, 255]);
    d.set_effects(
        bg,
        Some(nvp_core::LayerEffects {
            color_overlay: Some(Filter::ColorOverlay {
                color: [1.0, 0.0, 0.0],
                opacity: 0.5,
            }),
            ..Default::default()
        }),
    )
    .unwrap();
    let p = shown(&d, MID, 4);
    rows.push(Row {
        case: "Colour overlay red 50 % on white (G and B shown)",
        program: p[1],
        encoded: enc_mix(255.0, 0.0, 0.5),
        linear: lin_mix(255.0, 0.0, 0.5),
    });

    // 15. Drop shadow: black, opacity 50 %, size 1 with full spread (flat inside), offset 6, of a white square on white:
    //     the shadow's flat part.
    let (mut d, _) = page(sp, [255, 255, 255, 255]);
    let sq = d.add_layer(None, "square", LayerKind::Pixel).unwrap();
    d.pixels_mut(sq)
        .unwrap()
        .fill_rect(20, 0, 30, H, [255, 255, 255, 255]);
    d.set_effects(
        sq,
        Some(nvp_core::LayerEffects {
            drop_shadow: Some(Filter::DropShadow {
                color: [0.0; 3],
                opacity: 0.5,
                size: 1.0,
                spread: 1.0,
                dx: 6.0,
                dy: 0.0,
            }),
            ..Default::default()
        }),
    )
    .unwrap();
    let p = shown(&d, 53, 4)[0];
    rows.push(Row {
        case: "Drop shadow black 50 %, hard, on white",
        program: p,
        encoded: enc_mix(255.0, 0.0, 0.5),
        linear: lin_mix(255.0, 0.0, 0.5),
    });

    rows
}

// ------------------------------------------------------------------ 8 bits against 16 bits

/// One row of a document's composite as 8-bit codes (red channel), `w` pixels wide.
fn row_codes(doc: &Document, w: u32, y: u32) -> Vec<f32> {
    let out = nvp_raster::composite_document(doc);
    (0..w).map(|x| code(out[(y * w + x) as usize][0])).collect()
}

/// The largest step between neighbouring codes in `codes[range]`.
fn largest_step(codes: &[f32], range: std::ops::Range<usize>) -> f32 {
    codes[range]
        .windows(2)
        .map(|p| (p[1] - p[0]).abs())
        .fold(0.0, f32::max)
}

/// How many neighbouring pixels repeat the code before them in `codes[range]` (flat runs: the
/// bands of a gradient that has run out of levels).
fn repeats(codes: &[f32], range: std::ops::Range<usize>) -> usize {
    codes[range].windows(2).filter(|p| p[0] == p[1]).count()
}

fn deep_doc(w: u32, h: u32, depth: nvp_core::Depth) -> (Document, LayerId) {
    let mut doc = Document::new(w, h, 72.0);
    doc.set_depth(depth);
    let bg = doc.add_layer(None, "page", LayerKind::Pixel).unwrap();
    doc.pixels_mut(bg)
        .unwrap()
        .fill_rect(0, 0, w, h, [255, 255, 255, 255]);
    (doc, bg)
}

fn soft_brush(flow: f32) -> nvp_raster::Brush {
    nvp_raster::Brush {
        radius: 190.0,
        hardness: 0.0,
        flow,
        color: [0, 0, 0],
        ..Default::default()
    }
}

#[test]
fn eight_and_sixteen_bit_documents_compared() {
    use nvp_core::Depth;
    let mut lines = Vec::new();

    // A. A black layer whose alpha falls smoothly from 1 to 0 over 1024 pixels (a soft edge,
    //    a feathered fill, a placed picture's fade), over white. The 8-bit layer has only 256
    //    alpha levels; mixed in linear light the darkest of them are far apart.
    const RAMP: u32 = 1024;
    let dark = 0..(RAMP as usize / 10);
    let mut dark_step = [0.0; 2];
    for (k, depth) in [Depth::U8, Depth::U16].into_iter().enumerate() {
        let (mut d, _) = deep_doc(RAMP, 1, depth);
        let id = d.add_layer(None, "fade", LayerKind::Pixel).unwrap();
        let img = d.pixels_mut(id).unwrap();
        for x in 0..RAMP {
            let a = 1.0 - x as f32 / (RAMP - 1) as f32;
            if depth == Depth::U8 {
                img.set_pixel(x, 0, [0, 0, 0, (a * 255.0).round() as u8]);
            } else {
                img.set_pixel16(x, 0, [0, 0, 0, (a * 65535.0).round() as u16]);
            }
        }
        let codes = row_codes(&d, RAMP, 0);
        dark_step[k] = largest_step(&codes, dark.clone());
        lines.push(format!(
            "| Black, alpha 1 -> 0 over {RAMP} px on its own layer, over white, {depth:?}: darkest tenth | largest step {} codes, {} of {} neighbours equal |",
            dark_step[k],
            repeats(&codes, dark.clone()),
            dark.len() - 1
        ));
    }
    // 8-bit: the first alpha step below 1 already jumps from code 0 to about 13.
    assert!(dark_step[0] >= 10.0, "{dark_step:?}");
    assert!(dark_step[1] <= 4.0, "{dark_step:?}");
    // The same 8-bit fade in an sRGB-blended document: 256 encoded alpha levels are enough.
    {
        let (mut d, _) = deep_doc(RAMP, 1, Depth::U8);
        let mut setup = d.colour().clone();
        setup.blend = BlendSpace::Srgb;
        d.set_colour(setup);
        let id = d.add_layer(None, "fade", LayerKind::Pixel).unwrap();
        let img = d.pixels_mut(id).unwrap();
        for x in 0..RAMP {
            let a = 1.0 - x as f32 / (RAMP - 1) as f32;
            img.set_pixel(x, 0, [0, 0, 0, (a * 255.0).round() as u8]);
        }
        let codes = row_codes(&d, RAMP, 0);
        let step = largest_step(&codes, dark.clone());
        lines.push(format!(
            "| The same 8-bit fade in an sRGB-blended document: darkest tenth | largest step {step} codes, {} of {} neighbours equal |",
            repeats(&codes, dark.clone()),
            dark.len() - 1
        ));
        assert!(step <= 1.0, "sRGB blending: {step}");
    }

    // B. The same fade mixed into the white layer itself (encoded values, 8 bits).
    let (mut d, bg) = deep_doc(RAMP, 1, Depth::U8);
    {
        let img = d.pixels_mut(bg).unwrap();
        for x in 0..RAMP {
            let a = 1.0 - x as f32 / (RAMP - 1) as f32;
            let v = (255.0 * (1.0 - a)).round() as u8;
            img.set_pixel(x, 0, [v, v, v, 255]);
        }
    }
    let codes = row_codes(&d, RAMP, 0);
    let flat_step = largest_step(&codes, dark.clone());
    lines.push(format!(
        "| The same fade as grey codes in the white layer itself, U8: darkest tenth | largest step {flat_step} codes, {} of {} neighbours equal |",
        repeats(&codes, dark.clone()),
        dark.len() - 1
    ));
    assert!(flat_step <= 1.0);

    // C. A big soft black dab (hardness 0) on its own layer over white: the steps in the row
    //    through its middle, in the dark core.
    let mut dab_step = [0.0; 2];
    for (k, depth) in [Depth::U8, Depth::U16].into_iter().enumerate() {
        let (mut d, _) = deep_doc(W * 4, 3, depth);
        let id = d.add_layer(None, "paint", LayerKind::Pixel).unwrap();
        {
            let img = d.pixels_mut(id).unwrap();
            let mut rec = nvp_core::StrokeRecorder::new(id);
            nvp_raster::stamp(img, &mut rec, &soft_brush(1.0), None, 200.5, 1.5);
        }
        let codes = row_codes(&d, W * 4, 1);
        let end = (200..W as usize * 4)
            .find(|&x| codes[x] > 128.0)
            .unwrap_or(W as usize * 4);
        dab_step[k] = largest_step(&codes, 200..end);
        lines.push(format!(
            "| Soft black dab r 190 on its own layer over white, {depth:?}: core (codes 0..128) | largest step {} codes over {} px |",
            dab_step[k],
            end - 200
        ));
    }
    assert!(dab_step[0] > dab_step[1] + 3.0, "{dab_step:?}");

    // D. Building up paint with a low flow: 300 dabs at 2 % flow in one place (what a slow
    //    stroke with close spacing does). 8-bit pixels round every dab, so where one dab adds
    //    less than half a level the paint stops growing.
    let mut built = [0.0f32; 2];
    for (k, depth) in [Depth::U8, Depth::U16].into_iter().enumerate() {
        let (mut d, _) = deep_doc(W * 4, 3, depth);
        let id = d.add_layer(None, "paint", LayerKind::Pixel).unwrap();
        {
            let img = d.pixels_mut(id).unwrap();
            let mut rec = nvp_core::StrokeRecorder::new(id);
            for _ in 0..300 {
                nvp_raster::stamp(img, &mut rec, &soft_brush(0.02), None, 200.5, 1.5);
            }
        }
        let p = d.pixels(id).unwrap();
        // Three quarters of the radius out (where one dab only adds a little).
        built[k] = if depth == Depth::U8 {
            f32::from(p.pixel(200 + 142, 1)[3]) / 255.0
        } else {
            f32::from(p.pixel16(200 + 142, 1)[3]) / 65535.0
        };
        lines.push(format!(
            "| 300 dabs at 2 % flow, soft r 190, {depth:?}: layer alpha at 3/4 radius | {:.3} |",
            built[k]
        ));
    }
    // The coverage there, worked out like the brush does (pixel centre 142.5 px out).
    let d = 142.5f32 / 190.0;
    let t = 1.0 - d;
    let c = t * t * (3.0 - 2.0 * t) * 0.02;
    let exact = 1.0 - (1.0 - c).powi(300);
    lines.push(format!("| 300 dabs without rounding | {exact:.3} |"));
    assert!((built[1] - exact).abs() < 0.02, "{built:?} {exact}");
    assert!(
        built[0] < exact - 0.1,
        "8 bits stop growing: {built:?} {exact}"
    );

    // E. Layer masks are 8-bit in every document: a black layer faded out by a mask ramp over
    //    white bands in the darks in a 16-bit document too.
    const MASK: u32 = 256;
    let (mut d, _) = deep_doc(MASK * 4, 1, Depth::U16);
    let id = d.add_layer(None, "black", LayerKind::Pixel).unwrap();
    d.pixels_mut(id)
        .unwrap()
        .fill_rect(0, 0, MASK * 4, 1, [0, 0, 0, 255]);
    let mut m = nvp_core::LayerMask::hide_all(MASK * 4, 1);
    for x in 0..MASK * 4 {
        let v = (255.0 * (1.0 - x as f32 / (MASK * 4 - 1) as f32)).round() as u8;
        let (tx, px) = (x / nvp_core::TILE_SIZE, x % nvp_core::TILE_SIZE);
        m.tile_for_edit((tx, 0))[px as usize] = v;
    }
    d.set_mask(id, Some(m)).unwrap();
    let codes = row_codes(&d, MASK * 4, 0);
    let mask_step = largest_step(&codes, 0..(MASK as usize * 4 / 10));
    lines.push(format!(
        "| Black layer faded by an 8-bit mask ramp over {} px, over white, U16: darkest tenth | largest step {mask_step} codes |",
        MASK * 4
    ));
    assert!(mask_step >= 10.0, "{mask_step}");

    eprintln!("| Case | Result |");
    eprintln!("|---|---|");
    for l in lines {
        eprintln!("{l}");
    }
}
