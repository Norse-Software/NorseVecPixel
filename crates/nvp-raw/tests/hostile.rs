//! Damaged and hostile RAW files must never panic, overflow or allocate without bound: bit
//! flips, truncations, garbage, absurd sizes and offsets (fixed seeds, so failures repeat).

mod common;

use common::{Comp, Lcg, Spec, write};

fn samples() -> Vec<Vec<u8>> {
    let mut files = Vec::new();
    let mut r = Lcg(1);
    let values: Vec<u16> = (0..24 * 16).map(|_| r.below(4096) as u16).collect();
    let mut s = Spec::cfa(24, 16, 12, [0, 1, 1, 2], values.clone());
    s.preview_jpeg = Some(common::fake_jpeg(32, 24));
    s.color_matrix = vec![[0.8, -0.2, -0.1, -0.4, 1.2, 0.2, -0.1, 0.2, 0.7]];
    s.illuminants = vec![21];
    s.as_shot_neutral = Some([0.5, 1.0, 0.7]);
    files.push(write(&s));
    s.comp = Comp::Lj92 {
        predictor: 1,
        components: 2,
        pt: 0,
        restart_rows: 0,
    };
    s.tiles = Some((16, 8));
    files.push(write(&s));
    s.comp = Comp::Lj92 {
        predictor: 6,
        components: 1,
        pt: 0,
        restart_rows: 2,
    };
    s.tiles = None;
    s.rows_per_strip = 5;
    s.big_endian = true;
    files.push(write(&s));
    let mut lin = Spec::cfa(
        8,
        6,
        16,
        [0; 4],
        (0..8 * 6 * 3).map(|v| v as u16 * 100).collect(),
    );
    lin.cfa = None;
    files.push(write(&lin));
    files
}

/// Everything a caller may do with a file; must return (Ok or Err) and never panic.
fn exercise(data: &[u8]) {
    let _ = nvp_raw::read_info(data);
    let _ = nvp_raw::extract_preview(data);
    if let Ok(raw) = nvp_raw::decode(data) {
        assert!(raw.data.iter().all(|v| v.is_finite() && *v >= 0.0));
        // Develop only small results, to keep the test quick.
        if raw.width * raw.height <= 1 << 16 {
            let mut dev = nvp_raw::Developer::new(raw);
            let p = dev.preview(&nvp_raw::Settings::default(), 64);
            assert!(p.rgba.iter().all(|v| v.is_finite()));
        }
    }
}

#[test]
fn bit_flips_never_panic() {
    let mut r = Lcg(42);
    for file in samples() {
        exercise(&file);
        for _ in 0..300 {
            let mut d = file.clone();
            for _ in 0..1 + r.below(4) {
                let at = r.below(d.len() as u64) as usize;
                d[at] ^= 1 << r.below(8);
            }
            exercise(&d);
        }
    }
}

#[test]
fn byte_garbage_in_the_directories_never_panics() {
    let mut r = Lcg(7);
    for file in samples() {
        // Overwrite runs of bytes in the last third (where the directories are) with garbage.
        for _ in 0..300 {
            let mut d = file.clone();
            let start = d.len() * 2 / 3 + r.below((d.len() / 3) as u64) as usize;
            for k in 0..1 + r.below(12) as usize {
                if let Some(b) = d.get_mut(start + k) {
                    *b = r.below(256) as u8;
                }
            }
            exercise(&d);
        }
    }
}

#[test]
fn truncations_and_appended_garbage_never_panic() {
    let mut r = Lcg(3);
    for file in samples() {
        for cut in (0..file.len()).step_by((file.len() / 80).max(1)) {
            exercise(&file[..cut]);
        }
        let mut d = file.clone();
        d.extend((0..500).map(|_| r.below(256) as u8));
        exercise(&d);
    }
    exercise(&[]);
    exercise(b"II*\0");
    exercise(b"MM\0*\xff\xff\xff\xff");
}

/// Changes the value of the first entry with `tag` in every directory (any integer type).
fn patch_tag(file: &mut [u8], tag: u16, value: u32) {
    let big = &file[0..2] == b"MM";
    let rd16 = |b: &[u8], i: usize| {
        if big {
            u16::from_be_bytes([b[i], b[i + 1]])
        } else {
            u16::from_le_bytes([b[i], b[i + 1]])
        }
    };
    let rd32 = |b: &[u8], i: usize| {
        let a = [b[i], b[i + 1], b[i + 2], b[i + 3]];
        if big {
            u32::from_be_bytes(a)
        } else {
            u32::from_le_bytes(a)
        }
    };
    let mut queue = vec![rd32(file, 4) as usize];
    let mut seen = Vec::new();
    while let Some(at) = queue.pop() {
        if seen.contains(&at) || at + 2 > file.len() {
            continue;
        }
        seen.push(at);
        let n = rd16(file, at) as usize;
        for k in 0..n {
            let e = at + 2 + 12 * k;
            if e + 12 > file.len() {
                break;
            }
            let t = rd16(file, e);
            let typ = rd16(file, e + 2);
            if t == 330 {
                queue.push(rd32(file, e + 8) as usize);
            }
            if t == tag {
                match typ {
                    3 => {
                        let b = if big {
                            (value as u16).to_be_bytes()
                        } else {
                            (value as u16).to_le_bytes()
                        };
                        file[e + 8..e + 10].copy_from_slice(&b);
                    }
                    _ => {
                        let b = if big {
                            value.to_be_bytes()
                        } else {
                            value.to_le_bytes()
                        };
                        file[e + 8..e + 12].copy_from_slice(&b);
                    }
                }
            }
        }
    }
}

#[test]
fn absurd_sizes_and_offsets_are_refused_without_allocating() {
    for file in samples() {
        for (tag, value) in [
            (256u16, 0xFFFF_FFFFu32),
            (257, 0xFFFF_FFFF),
            (256, 100_000),
            (256, 60_000),
            (257, 60_000),
            (256, 9_999),
            (322, 0xFFFF_FFFF),
            (323, 1),
            (273, 0xFFFF_FFF0),
            (279, 0xFFFF_FFFF),
            (324, 0xFFFF_FFF0),
            (325, 0),
            (278, 0),
            (258, 0),
            (258, 64),
            (277, 4000),
            (50829, 0xFFFF_FFFF),
            (33421, 0xFFFF),
            (50713, 0xFFFF),
        ] {
            let mut d = file.clone();
            patch_tag(&mut d, tag, value);
            let start = std::time::Instant::now();
            exercise(&d);
            assert!(
                start.elapsed().as_secs() < 5,
                "tag {tag} = {value} took too long"
            );
        }
    }
}

/// Rewrites every value of the (out-of-line) array of `tag` in the first directory that has it.
fn set_array(file: &mut [u8], tag: u16, f: impl Fn(&[u32]) -> Vec<u32>) {
    let big = &file[0..2] == b"MM";
    let rd = |b: &[u8], i: usize, n: usize| -> u32 {
        let mut v = 0u32;
        for k in 0..n {
            let byte = u32::from(b[if big { i + k } else { i + n - 1 - k }]);
            v = (v << 8) | byte;
        }
        v
    };
    let mut queue = vec![rd(file, 4, 4) as usize];
    let mut seen = Vec::new();
    while let Some(at) = queue.pop() {
        if seen.contains(&at) || at + 2 > file.len() {
            continue;
        }
        seen.push(at);
        for k in 0..rd(file, at, 2) as usize {
            let e = at + 2 + 12 * k;
            let t = rd(file, e, 2) as u16;
            if t == 330 {
                queue.push(rd(file, e + 8, 4) as usize);
            }
            if t != tag {
                continue;
            }
            assert_eq!(rd(file, e + 2, 2), 4, "a LONG array");
            let n = rd(file, e + 4, 4) as usize;
            let arr = rd(file, e + 8, 4) as usize;
            let old: Vec<u32> = (0..n).map(|i| rd(file, arr + 4 * i, 4)).collect();
            for (i, v) in f(&old).into_iter().enumerate() {
                let b = if big {
                    v.to_be_bytes()
                } else {
                    v.to_le_bytes()
                };
                file[arr + 4 * i..arr + 4 * i + 4].copy_from_slice(&b);
            }
            return;
        }
    }
    panic!("no tag {tag}");
}

#[test]
fn tiles_that_share_their_bytes_are_refused() {
    // Many tiles pointing at the same compressed bytes would let a small file claim a big
    // sensor: the length check must count every byte only once.
    let mut r = Lcg(5);
    let values: Vec<u16> = (0..32 * 16).map(|_| r.below(4096) as u16).collect();
    let mut s = Spec::cfa(32, 16, 12, [0, 1, 1, 2], values);
    s.comp = Comp::Lj92 {
        predictor: 1,
        components: 2,
        pt: 0,
        restart_rows: 0,
    };
    s.tiles = Some((16, 8));
    let good = write(&s);
    assert!(nvp_raw::decode(&good).is_ok(), "the untouched file reads");
    let mut d = good.clone();
    set_array(&mut d, 324, |o| vec![o[0]; o.len()]);
    set_array(&mut d, 325, |c| vec![c[0]; c.len()]);
    let e = nvp_raw::decode(&d).unwrap_err();
    assert!(e.to_string().contains("overlap"), "{e}");
}

#[test]
fn a_100_megapixel_claim_without_data_is_refused_quickly() {
    // A tiny file that claims a 10 000 x 10 000 sensor: exactly the cap, but the strips are far
    // too short, which must be noticed before 200 MB are allocated.
    let mut s = Spec::cfa(4, 4, 12, [0, 1, 1, 2], vec![1; 16]);
    s.sub_ifd = false;
    let mut d = write(&s);
    patch_tag(&mut d, 256, 10_000);
    patch_tag(&mut d, 257, 10_000);
    patch_tag(&mut d, 278, 10_000);
    let start = std::time::Instant::now();
    let e = nvp_raw::decode(&d).unwrap_err();
    assert!(start.elapsed().as_millis() < 500, "{e}");
    // Above the cap: refused as too big.
    patch_tag(&mut d, 256, 10_001);
    assert!(matches!(
        nvp_raw::decode(&d),
        Err(nvp_raw::RawError::TooBig(_))
    ));
}
