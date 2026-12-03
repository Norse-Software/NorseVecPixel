//! DNG decoding and developing, checked against files made by the independent test writer.

mod common;

use common::{Comp, Lcg, Spec, write};
use nvp_raw::colour;
use nvp_raw::{
    Demosaic, Format, HighlightMode, RawError, Settings, ToneMode, WhiteBalance, WorkingSpace,
};

const PATTERNS: [[u8; 4]; 4] = [[0, 1, 1, 2], [2, 1, 1, 0], [1, 0, 2, 1], [1, 2, 0, 1]];

fn random_values(n: usize, bits: u32, seed: u64) -> Vec<u16> {
    let mut r = Lcg(seed);
    (0..n).map(|_| r.below(1u64 << bits) as u16).collect()
}

fn expect_normalised(raw: &nvp_raw::RawImage, values: &[u16], black: f32, white: f32) {
    assert_eq!(raw.data.len(), values.len());
    for (i, (&got, &v)) in raw.data.iter().zip(values).enumerate() {
        let want = ((f32::from(v) - black) / (white - black)).max(0.0);
        assert!((got - want).abs() < 1e-5, "sample {i}: {got} vs {want}");
    }
}

#[test]
fn uncompressed_cfa_of_every_bit_depth_order_and_phase() {
    for bits in [8, 10, 12, 14, 16] {
        for (k, pattern) in PATTERNS.iter().enumerate() {
            for big in [false, true] {
                let (w, h) = (13, 6); // odd width: rows end inside a byte for 10/12/14 bits
                let values = random_values(w * h, bits, 7 + bits as u64 + k as u64);
                let mut spec = Spec::cfa(w, h, bits, *pattern, values.clone());
                spec.big_endian = big;
                spec.rows_per_strip = 4; // two strips, the last one shorter
                let file = write(&spec);
                let raw = nvp_raw::decode(&file)
                    .unwrap_or_else(|e| panic!("{bits} bit {pattern:?}: {e}"));
                assert_eq!((raw.width, raw.height, raw.channels), (w, h, 1));
                let cfa = raw.cfa.expect("a CFA");
                assert_eq!(cfa.pattern, *pattern);
                let white = ((1u32 << bits) - 1) as f32;
                expect_normalised(&raw, &values, 0.0, white);
                assert_eq!(raw.info.format, Format::Dng);
                assert_eq!(raw.info.bits_per_sample, bits);
            }
        }
    }
}

#[test]
fn lossless_jpeg_with_every_predictor_and_component_layout() {
    for predictor in 1..=7u8 {
        for components in [1usize, 2] {
            for bits in [12u32, 14, 16] {
                let (w, h) = (16, 10);
                let values = random_values(w * h, bits, u64::from(predictor) * 31 + bits as u64);
                let mut spec = Spec::cfa(w, h, bits, [0, 1, 1, 2], values.clone());
                spec.comp = Comp::Lj92 {
                    predictor,
                    components,
                    pt: 0,
                    restart_rows: 0,
                };
                spec.rows_per_strip = 5;
                spec.big_endian = predictor % 2 == 0;
                let raw = nvp_raw::decode(&write(&spec)).unwrap_or_else(|e| {
                    panic!("predictor {predictor}, {components} comp, {bits} bit: {e}")
                });
                expect_normalised(&raw, &values, 0.0, ((1u32 << bits) - 1) as f32);
            }
        }
    }
}

#[test]
fn lossless_jpeg_tiles_restarts_and_point_transform() {
    // Tiles that overhang the image on the right and bottom, restart markers every two rows.
    let (w, h) = (21, 13);
    let values = random_values(w * h, 14, 99);
    let mut spec = Spec::cfa(w, h, 14, [1, 2, 0, 1], values.clone());
    spec.tiles = Some((8, 6));
    spec.comp = Comp::Lj92 {
        predictor: 6,
        components: 2,
        pt: 0,
        restart_rows: 2,
    };
    let raw = nvp_raw::decode(&write(&spec)).expect("tiled lossless JPEG");
    expect_normalised(&raw, &values, 0.0, 16383.0);

    // A point transform of 2: the values must be multiples of 4.
    let values: Vec<u16> = random_values(w * h, 14, 5)
        .into_iter()
        .map(|v| v & !3)
        .collect();
    let mut spec = Spec::cfa(w, h, 14, [0, 1, 1, 2], values.clone());
    spec.comp = Comp::Lj92 {
        predictor: 1,
        components: 1,
        pt: 2,
        restart_rows: 0,
    };
    let raw = nvp_raw::decode(&write(&spec)).expect("point transform");
    expect_normalised(&raw, &values, 0.0, 16383.0);
}

#[test]
fn uncompressed_tiles_with_overhang() {
    let (w, h) = (19, 11);
    let values = random_values(w * h, 12, 3);
    let mut spec = Spec::cfa(w, h, 12, [2, 1, 1, 0], values.clone());
    spec.tiles = Some((16, 8));
    spec.big_endian = true;
    let raw = nvp_raw::decode(&write(&spec)).expect("tiled");
    expect_normalised(&raw, &values, 0.0, 4095.0);
}

#[test]
fn black_levels_active_area_linearisation_and_crop() {
    // 12 x 8 stored, active area rows 2..8 and columns 2..12 (the masked border is dropped).
    let (w, h) = (12, 8);
    let values = random_values(w * h, 12, 11)
        .into_iter()
        .map(|v| v.max(400))
        .collect::<Vec<_>>();
    let mut spec = Spec::cfa(w, h, 12, [0, 1, 1, 2], values.clone());
    spec.active_area = Some([2, 2, 8, 12]);
    // A 2 x 2 repeating black level, plus per-column and per-row deltas.
    spec.black_dim = (2, 2);
    spec.black = vec![200, 210, 220, 230];
    let dh: Vec<f64> = (0..10).map(|x| x as f64 * 0.5).collect();
    let dv: Vec<f64> = (0..6).map(|y| y as f64).collect();
    spec.black_delta_h = Some(dh.clone());
    spec.black_delta_v = Some(dv.clone());
    spec.white = vec![4000];
    spec.crop = Some(([1, 1], [8, 4]));
    spec.orientation = 6;
    let raw = nvp_raw::decode(&write(&spec)).expect("active area");
    assert_eq!((raw.width, raw.height), (10, 6));
    assert_eq!(raw.crop, [1, 1, 8, 4]);
    assert_eq!(raw.orientation, 6);
    // Turned a quarter: the developed size is 4 x 8.
    assert_eq!((raw.info.width, raw.info.height), (4, 8));
    // Pattern phase moves with the active area (2, 2): even offsets keep RGGB.
    assert_eq!(raw.cfa.map(|c| c.name()), Some("RGGB".into()));
    for y in 0..6 {
        for x in 0..10 {
            let v = f32::from(values[(y + 2) * w + x + 2]);
            let b = [200.0, 210.0, 220.0, 230.0][(y % 2) * 2 + x % 2] + dh[x] as f32 + dv[y] as f32;
            let want = ((v - b) / (4000.0 - b)).max(0.0);
            assert!((raw.data[y * 10 + x] - want).abs() < 1e-5, "({x},{y})");
        }
    }

    // An odd active-area offset moves the pattern phase.
    let mut spec = Spec::cfa(w, h, 12, [0, 1, 1, 2], values.clone());
    spec.active_area = Some([1, 1, 8, 12]);
    let raw = nvp_raw::decode(&write(&spec)).expect("odd offset");
    assert_eq!(raw.cfa.map(|c| c.name()), Some("BGGR".into()));

    // A linearisation table (here: doubling, capped).
    let table: Vec<u16> = (0..4096u32).map(|v| (v * 2).min(4095) as u16).collect();
    let mut spec = Spec::cfa(w, h, 12, [0, 1, 1, 2], values.clone());
    spec.linearization = Some(table);
    let raw = nvp_raw::decode(&write(&spec)).expect("linearisation");
    let doubled: Vec<u16> = values
        .iter()
        .map(|&v| (u32::from(v) * 2).min(4095) as u16)
        .collect();
    expect_normalised(&raw, &doubled, 0.0, 4095.0);
}

#[test]
fn linear_rgb_uncompressed_and_lossless() {
    let (w, h) = (9, 5);
    let values = random_values(w * h * 3, 16, 21);
    let mut spec = Spec::cfa(w, h, 16, [0; 4], values.clone());
    spec.cfa = None;
    spec.white = vec![65535, 60000, 65000];
    let raw = nvp_raw::decode(&write(&spec)).expect("linear");
    assert_eq!((raw.channels, raw.cfa), (3, None));
    for (i, (&got, &v)) in raw.data.iter().zip(&values).enumerate() {
        let white = [65535.0, 60000.0, 65000.0][i % 3];
        assert!((got - f32::from(v) / white).abs() < 1e-5);
    }
    let mut spec = Spec::cfa(w, h, 16, [0; 4], values.clone());
    spec.cfa = None;
    spec.comp = Comp::Lj92 {
        predictor: 4,
        components: 3,
        pt: 0,
        restart_rows: 0,
    };
    let raw = nvp_raw::decode(&write(&spec)).expect("linear lossless");
    expect_normalised(&raw, &values, 0.0, 65535.0);
}

#[test]
fn things_that_are_not_supported_are_refused_clearly() {
    let base = || Spec::cfa(12, 12, 12, [0, 1, 1, 2], vec![100; 144]);
    // X-Trans.
    let mut s = base();
    s.cfa = None;
    s.cfa_raw = Some((vec![6, 6], vec![1; 36]));
    let e = nvp_raw::decode(&write(&s)).unwrap_err();
    assert!(
        matches!(&e, RawError::Unsupported(w) if w.contains("X-Trans")),
        "{e}"
    );
    // A cyan-magenta-yellow-green pattern is not red/green/blue.
    let mut s = base();
    s.cfa = Some([0, 1, 1, 1]);
    assert!(matches!(
        nvp_raw::decode(&write(&s)),
        Err(RawError::Unsupported(_))
    ));
    // Four colour planes.
    let mut s = base();
    s.extra.push((50721, 10, 12, vec![0; 96]));
    s.sub_ifd = false;
    assert!(matches!(
        nvp_raw::decode(&write(&s)),
        Err(RawError::Unsupported(_))
    ));
    // Floating point and other compressions.
    for (tag, value, word) in [
        (339u16, 3u16, "floating-point"),
        (259, 8, "deflate"),
        (259, 34892, "lossy"),
        (259, 52546, "JPEG XL"),
        (259, 5, "compression 5"),
        (317, 2, "predictor"),
        (50711, 2, "non-rectangular"),
    ] {
        let mut s = base();
        s.extra.push((tag, 3, 1, value.to_le_bytes().to_vec()));
        let file = write(&s);
        // Reading the metadata always works and says why the data cannot be decoded.
        let info = nvp_raw::read_info(&file).expect("info");
        assert!(!info.decodable);
        assert!(
            info.why_not.as_deref().is_some_and(|w| w.contains(word)),
            "{tag}: {:?}",
            info.why_not
        );
        let e = nvp_raw::decode(&file).unwrap_err();
        assert!(
            matches!(&e, RawError::Unsupported(w) if w.contains(word)),
            "{tag}: {e}"
        );
    }
    // A file from a camera format other than DNG: metadata yes, sensor data no.
    let mut s = base();
    s.dng = false;
    s.make = Some("Canon".into());
    s.preview_jpeg = Some(common::fake_jpeg(640, 480));
    let file = write(&s);
    let info = nvp_raw::read_info(&file).expect("info");
    assert_eq!(info.format, Format::Canon);
    assert!(!info.decodable && info.has_preview);
    assert_eq!((info.width, info.height), (640, 480));
    assert!(matches!(
        nvp_raw::decode(&file),
        Err(RawError::Unsupported(_))
    ));
    let p = nvp_raw::extract_preview(&file).expect("preview");
    assert_eq!((p.width, p.height), (640, 480));
    assert_eq!(&p.jpeg[..2], &[0xFF, 0xD8]);
    // Not TIFF at all.
    assert_eq!(
        nvp_raw::read_info(b"FUJIFILMCCD-RAW 0201").unwrap_err(),
        RawError::NotTiff
    );
}

#[test]
fn the_largest_preview_wins_and_lossless_jpeg_is_not_a_preview() {
    let mut s = Spec::cfa(16, 16, 12, [0, 1, 1, 2], vec![100; 256]);
    s.preview_jpeg = Some(common::fake_jpeg(160, 120));
    // The raw image itself is lossless JPEG: it must not be taken for a preview.
    s.comp = Comp::Lj92 {
        predictor: 1,
        components: 1,
        pt: 0,
        restart_rows: 0,
    };
    s.sub_ifd = false;
    let file = write(&s);
    let p = nvp_raw::extract_preview(&file).expect("preview");
    assert_eq!((p.width, p.height), (160, 120));
}

// ---- Developing ----

/// An invented camera: XYZ (D65 illuminant) to camera values.
const CM: [f64; 9] = [0.82, -0.22, -0.06, -0.38, 1.18, 0.20, -0.06, 0.21, 0.71];

fn srgb_to_xyz_d65() -> colour::Mat3 {
    colour::rgb_to_xyz([0.64, 0.33], [0.30, 0.60], [0.15, 0.06], colour::D65_XY)
}

/// A mosaic of flat patches of linear sRGB colours under D65, stored 16-bit through `CM`.
fn scene(colours: &[[f64; 3]], patch: usize, pattern: [u8; 4]) -> (Spec, [f64; 3]) {
    let m = colour::mul(&CM, &srgb_to_xyz_d65());
    let white = colour::apply(&m, [1.0, 1.0, 1.0]);
    let k = white.iter().copied().fold(0.0, f64::max);
    let neutral = white.map(|v| v / k);
    let (w, h) = (patch * colours.len(), patch);
    let mut values = vec![0u16; w * h];
    for y in 0..h {
        for x in 0..w {
            let cam = colour::apply(&m, colours[x / patch]);
            let c = pattern[(y % 2) * 2 + x % 2] as usize;
            values[y * w + x] = ((cam[c] / k).clamp(0.0, 1.0) * 65535.0).round() as u16;
        }
    }
    let mut spec = Spec::cfa(w, h, 16, pattern, values);
    spec.color_matrix = vec![CM];
    spec.illuminants = vec![21];
    spec.as_shot_neutral = Some(neutral);
    (spec, neutral)
}

fn plain() -> Settings {
    Settings {
        tone: ToneMode::Linear,
        noise_chroma: 0.0,
        noise_luma: 0.0,
        sharpen_amount: 0.0,
        ..Settings::default()
    }
}

fn centre(d: &nvp_raw::Developed, patch: usize, i: usize) -> [f32; 3] {
    let (x, y) = (i * patch + patch / 2, patch / 2);
    let p = &d.rgba[(y * d.width + x) * 4..][..4];
    assert_eq!(p[3], 1.0);
    [p[0], p[1], p[2]]
}

#[test]
fn colours_come_back_through_the_camera_matrix() {
    let colours = [
        [0.18, 0.18, 0.18],
        [0.6, 0.2, 0.1],
        [0.1, 0.4, 0.15],
        [0.12, 0.15, 0.55],
        [0.9, 0.85, 0.3],
    ];
    for pattern in PATTERNS {
        let (spec, _) = scene(&colours, 12, pattern);
        let raw = nvp_raw::decode(&write(&spec)).expect("scene");
        for ws in [WorkingSpace::Srgb, WorkingSpace::Rec2020] {
            for dm in [Demosaic::Malvar, Demosaic::Bilinear] {
                let s = Settings {
                    working: ws,
                    demosaic: dm,
                    ..plain()
                };
                let d = nvp_raw::develop(&raw, &s);
                assert_eq!((d.width, d.height), (60, 12));
                for (i, c) in colours.iter().enumerate() {
                    let got = centre(&d, 12, i);
                    for k in 0..3 {
                        assert!(
                            (f64::from(got[k]) - c[k]).abs() < 2e-3,
                            "{pattern:?} {ws:?} {dm:?} patch {i}: {got:?} vs {c:?}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn a_forward_matrix_and_two_calibrations_give_the_same_colours() {
    let colours = [[0.18, 0.18, 0.18], [0.6, 0.2, 0.1], [0.12, 0.15, 0.55]];
    let (mut spec, neutral) = scene(&colours, 10, [0, 1, 1, 2]);
    // ForwardMatrix (DNG 6): white-balanced camera values to XYZ D50, (1, 1, 1) -> D50 white.
    let inv = colour::invert(&CM).expect("invertible");
    let fm = colour::mul(
        &colour::bradford(colour::xy_to_xyz(colour::D65_XY), colour::D50),
        &colour::mul(&inv, &colour::diag(neutral)),
    );
    let y = colour::apply(&fm, [1.0, 1.0, 1.0])[1];
    spec.forward_matrix = vec![colour::scale(&fm, 1.0 / y)];
    // A second calibration under illuminant A that is wildly different: at D65 its weight is 0.
    spec.color_matrix = vec![[1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0], CM];
    spec.forward_matrix.insert(0, colour::IDENTITY);
    spec.illuminants = vec![17, 21];
    let raw = nvp_raw::decode(&write(&spec)).expect("scene");
    assert!(raw.colour.forward_matrix[1].is_some());
    let d = nvp_raw::develop(&raw, &plain());
    for (i, c) in colours.iter().enumerate() {
        let got = centre(&d, 10, i);
        for k in 0..3 {
            assert!(
                (f64::from(got[k]) - c[k]).abs() < 3e-3,
                "patch {i}: {got:?} vs {c:?}"
            );
        }
    }
}

#[test]
fn exposure_baseline_and_the_tone_curve_keep_mid_grey() {
    let (mut spec, _) = scene(
        &[[0.18, 0.18, 0.18], [0.045, 0.045, 0.045]],
        10,
        [0, 1, 1, 2],
    );
    spec.baseline_exposure = Some(0.5);
    let raw = nvp_raw::decode(&write(&spec)).expect("scene");
    // Baseline +0.5 EV and exposure +0.5 EV: twice as bright.
    let d = nvp_raw::develop(
        &raw,
        &Settings {
            exposure: 0.5,
            ..plain()
        },
    );
    assert!((centre(&d, 10, 0)[1] - 0.36).abs() < 2e-3);
    // The filmic curve leaves mid grey where it is and keeps grey neutral.
    let d = nvp_raw::develop(
        &raw,
        &Settings {
            exposure: -0.5,
            tone: ToneMode::Filmic,
            ..plain()
        },
    );
    let g = centre(&d, 10, 0);
    assert!((g[1] - 0.18).abs() < 3e-3, "{g:?}");
    assert!((g[0] - g[1]).abs() < 2e-3 && (g[2] - g[1]).abs() < 2e-3);
    // Shadows lift the dark patch, contrast lowers it.
    let dark = |s: Settings| centre(&nvp_raw::develop(&raw, &s), 10, 1)[1];
    let base = Settings {
        exposure: -0.5,
        tone: ToneMode::Filmic,
        ..plain()
    };
    assert!(
        dark(Settings {
            shadows: 0.8,
            ..base.clone()
        }) > dark(base.clone())
    );
    assert!(
        dark(Settings {
            contrast: 0.8,
            ..base.clone()
        }) < dark(base)
    );
}

#[test]
fn temperature_white_balance_equal_to_as_shot_gives_the_same_picture() {
    let (spec, _) = scene(&[[0.3, 0.3, 0.3], [0.5, 0.2, 0.1]], 8, [0, 1, 1, 2]);
    let raw = nvp_raw::decode(&write(&spec)).expect("scene");
    let dev = nvp_raw::Developer::new(raw.clone());
    let (t, tint) = dev.as_shot_temp_tint();
    // The scene was lit by D65.
    assert!((t - 6504.0).abs() < 100.0, "{t}");
    let a = nvp_raw::develop(&raw, &plain());
    let b = nvp_raw::develop(
        &raw,
        &Settings {
            white_balance: WhiteBalance::Temperature { temp: t, tint },
            ..plain()
        },
    );
    for (x, y) in a.rgba.iter().zip(&b.rgba) {
        assert!((x - y).abs() < 2e-3);
    }
    // A warmer setting makes the grey patch yellower (more red than blue).
    let warm = nvp_raw::develop(
        &raw,
        &Settings {
            white_balance: WhiteBalance::Temperature {
                temp: t + 2500.0,
                tint,
            },
            ..plain()
        },
    );
    let g = centre(&warm, 8, 0);
    assert!(g[0] > g[2] * 1.05, "{g:?}");
}

#[test]
fn clipped_highlights_turn_neutral_and_keep_their_brightness() {
    // A bright patch: green clips, red and blue do not (cast in "clip all" would be magenta).
    let (spec, neutral) = scene(&[[1.6, 1.6, 1.6]], 10, [0, 1, 1, 2]);
    let raw = nvp_raw::decode(&write(&spec)).expect("scene");
    let _ = neutral;
    for mode in [HighlightMode::Clip, HighlightMode::Reconstruct] {
        let d = nvp_raw::develop(
            &raw,
            &Settings {
                highlight_mode: mode,
                ..plain()
            },
        );
        let p = centre(&d, 10, 0);
        assert!(
            (p[0] - p[1]).abs() < 0.02 && (p[2] - p[1]).abs() < 0.02,
            "{mode:?} {p:?}"
        );
    }
}

#[test]
fn preview_matches_the_full_develop_and_threads_do_not_matter() {
    let colours = [[0.18, 0.18, 0.18], [0.6, 0.2, 0.1], [0.1, 0.4, 0.15]];
    let (spec, _) = scene(&colours, 40, [1, 0, 2, 1]);
    let raw = nvp_raw::decode(&write(&spec)).expect("scene");
    let mut dev = nvp_raw::Developer::new(raw.clone());
    let s = plain();
    let p = dev.preview(&s, 30);
    assert!(
        p.width <= 32 && p.height <= 32 && p.width > 0,
        "{}x{}",
        p.width,
        p.height
    );
    // Patch centres agree with the full-size develop.
    let full = dev.develop(&s);
    for i in 0..3 {
        let fx = i * 40 + 20;
        let px = (fx as f32 / full.width as f32 * p.width as f32) as usize;
        let py = p.height / 2;
        let a = &p.rgba[(py * p.width + px) * 4..][..3];
        let b = &full.rgba[(20 * full.width + fx) * 4..][..3];
        for k in 0..3 {
            assert!((a[k] - b[k]).abs() < 5e-3, "patch {i}: {a:?} {b:?}");
        }
    }
    // With every stage on, one thread and many give the same bytes.
    let busy = Settings {
        noise_luma: 0.5,
        noise_chroma: 0.5,
        sharpen_amount: 1.0,
        vignette: 0.5,
        straighten: 3.0,
        saturation: 0.3,
        vibrance: 0.3,
        ..Settings::default()
    };
    nvp_raw::set_threads(1);
    let one = dev.develop(&busy);
    nvp_raw::set_threads(0);
    let many = dev.develop(&busy);
    assert_eq!(one, many);
}

#[test]
fn every_stage_runs_on_odd_sizes_without_trouble() {
    for (w, h) in [(1usize, 1usize), (2, 2), (3, 5), (7, 2)] {
        let values = random_values(w * h, 12, (w * 10 + h) as u64);
        let raw =
            nvp_raw::decode(&write(&Spec::cfa(w, h, 12, [0, 1, 1, 2], values))).expect("small");
        let busy = Settings {
            noise_luma: 1.0,
            noise_chroma: 1.0,
            sharpen_amount: 3.0,
            vignette: 2.0,
            straighten: 30.0,
            turns: 1,
            crop: [0.2, 0.2, 0.8, 0.8],
            ..Settings::default()
        };
        let d = nvp_raw::develop(&raw, &busy);
        assert!(d.width >= 1 && d.height >= 1);
        assert!(d.rgba.iter().all(|v| v.is_finite() && *v >= 0.0));
        let mut dev = nvp_raw::Developer::new(raw);
        let p = dev.preview(&busy, 64);
        assert!(p.rgba.iter().all(|v| v.is_finite()));
    }
}

/// Reads real files when present (never part of the repository): set NVP_RAW_SAMPLES to a list
/// of paths separated by ':'.
#[test]
#[ignore]
fn real_files_from_the_environment() {
    let Ok(list) = std::env::var("NVP_RAW_SAMPLES") else {
        return;
    };
    for path in list.split(':').filter(|p| !p.is_empty()) {
        let data = nvp_raw::read_file(std::path::Path::new(path)).expect("read");
        let info = nvp_raw::read_info(&data);
        println!("{path}: {info:#?}");
        if let Some(p) = nvp_raw::extract_preview(&data) {
            println!(
                "  preview {} x {}, {} bytes",
                p.width,
                p.height,
                p.jpeg.len()
            );
        }
        match nvp_raw::decode(&data) {
            Ok(raw) => {
                let mut dev = nvp_raw::Developer::new(raw);
                let d = dev.preview(&Settings::default(), 512);
                println!("  developed preview {} x {}", d.width, d.height);
            }
            Err(e) => println!("  not decoded: {e}"),
        }
    }
}

/// Timing of a full develop and a preview of a 24-megapixel picture (run by hand).
#[test]
#[ignore]
fn time_a_24_megapixel_develop() {
    let raw = nvp_raw::RawImage::test_pattern(6000, 4000);
    let mut dev = nvp_raw::Developer::new(raw);
    let t = std::time::Instant::now();
    let p = dev.preview(&Settings::default(), 900);
    println!(
        "first preview {} x {}: {:?}",
        p.width,
        p.height,
        t.elapsed()
    );
    let t = std::time::Instant::now();
    dev.preview(
        &Settings {
            exposure: 0.5,
            ..Settings::default()
        },
        900,
    );
    println!("next preview: {:?}", t.elapsed());
    let t = std::time::Instant::now();
    let d = dev.develop(&Settings {
        noise_luma: 0.5,
        ..Settings::default()
    });
    println!("full develop {} x {}: {:?}", d.width, d.height, t.elapsed());
}
