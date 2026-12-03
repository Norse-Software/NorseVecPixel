//! Adjustment layers: the blocks of the public PSD file format specification that have a
//! direct counterpart among our adjustment kinds (read and write), and the names of the ones
//! that do not (read, so the layer can be reported instead of silently vanishing).

use nvp_core::Adjustment;
use nvp_core::adjust::{Curve, MAX_CURVE_POINTS, clean_curve, identity_curve};

use super::Cursor;
use super::desc;

/// What an adjustment block turned into.
pub(crate) enum Adj {
    /// A matching adjustment, and a note when the mapping is only an approximation.
    Mapped(Adjustment, Option<&'static str>),
    /// An adjustment we have no counterpart for (or whose data is damaged): its name.
    Unsupported(&'static str),
}

/// The keys of adjustment layers we know by name.
const KNOWN: [(&[u8; 4], &str); 17] = [
    (b"brit", "Brightness/Contrast"),
    (b"levl", "Levels"),
    (b"curv", "Curves"),
    (b"hue2", "Hue/Saturation"),
    (b"hue ", "Hue/Saturation"),
    (b"nvrt", "Invert"),
    (b"thrs", "Threshold"),
    (b"post", "Posterize"),
    (b"blnc", "Color Balance"),
    (b"blwh", "Black & White"),
    (b"expA", "Exposure"),
    (b"vibA", "Vibrance"),
    (b"selc", "Selective Color"),
    (b"mixr", "Channel Mixer"),
    (b"phfl", "Photo Filter"),
    (b"grdm", "Gradient Map"),
    (b"clrL", "Color Lookup"),
];

fn name_of(key: &[u8]) -> Option<&'static str> {
    KNOWN
        .iter()
        .find(|(k, _)| k.as_slice() == key)
        .map(|(_, n)| *n)
}

pub(crate) fn is_adjustment_key(key: &[u8]) -> bool {
    name_of(key).is_some()
}

fn i16s(c: &mut Cursor, n: usize) -> Option<Vec<i16>> {
    (0..n)
        .map(|_| c.u16().map(|v| i16::from_be_bytes(v.to_be_bytes())))
        .collect()
}

/// Reads an adjustment block; `None` when `key` is not an adjustment key at all.
pub(crate) fn read(key: &[u8], data: &[u8]) -> Option<Adj> {
    let name = name_of(key)?;
    Some(read_known(key, data).unwrap_or(Adj::Unsupported(name)))
}

fn read_known(key: &[u8], data: &[u8]) -> Option<Adj> {
    let mut c = Cursor {
        bytes: data,
        pos: 0,
    };
    Some(match key {
        b"brit" => {
            let v = i16s(&mut c, 2)?;
            Adj::Mapped(
                Adjustment::BrightnessContrast {
                    brightness: (f32::from(v[0]) / 150.0).clamp(-1.0, 1.0),
                    contrast: (f32::from(v[1]) / 100.0).clamp(-1.0, 1.0),
                },
                Some("Brightness/Contrast was converted approximately"),
            )
        }
        b"levl" => {
            c.u16()?; // version
            let v = i16s(&mut c, 5)?; // the master record
            let (lo, hi) = (f32::from(v[0]) / 255.0, f32::from(v[1]) / 255.0);
            let (olo, ohi) = (f32::from(v[2]) / 255.0, f32::from(v[3]) / 255.0);
            // The per-channel records follow; a change in any of them is not carried over.
            let mut note = None;
            for _ in 0..3 {
                if let Some(r) = i16s(&mut c, 5)
                    && (r[..4] != [0, 255, 0, 255] || r[4] != 100)
                {
                    note = Some("Levels of single colour channels were not imported");
                }
            }
            Adj::Mapped(
                Adjustment::Levels {
                    in_black: lo.clamp(0.0, 0.99),
                    in_white: hi.clamp((lo + 0.01).min(1.0), 1.0),
                    gamma: (f32::from(v[4]) / 100.0).clamp(0.1, 10.0),
                    out_black: olo.clamp(0.0, 1.0),
                    out_white: ohi.clamp(0.0, 1.0),
                },
                note,
            )
        }
        b"curv" => {
            c.u8()?;
            c.u16()?; // version
            let mask = c.u32()?;
            let mut out: [Option<Curve>; 4] = [None, None, None, None];
            for (bit, slot) in out.iter_mut().enumerate() {
                if mask & (1 << bit) == 0 {
                    continue;
                }
                let n = c.u16()? as usize;
                if !(2..=MAX_CURVE_POINTS.max(19)).contains(&n) {
                    return None;
                }
                let mut pts = Vec::new();
                for _ in 0..n {
                    let o = f32::from(c.u16()?.min(255)) / 255.0;
                    let i = f32::from(c.u16()?.min(255)) / 255.0;
                    pts.push((i, o));
                }
                *slot = Some(clean_curve(&pts));
            }
            let [m, r, g, b] = out;
            Adj::Mapped(
                Adjustment::Curves {
                    master: m.unwrap_or_else(identity_curve),
                    red: r.unwrap_or_else(identity_curve),
                    green: g.unwrap_or_else(identity_curve),
                    blue: b.unwrap_or_else(identity_curve),
                },
                None,
            )
        }
        b"hue2" | b"hue " => {
            c.u16()?; // version
            let colorize = c.u8()? != 0;
            c.u8()?;
            let _colorize_values = i16s(&mut c, 3)?;
            let master = i16s(&mut c, 3)?;
            if colorize {
                return None;
            }
            let mut note = None;
            // 6 range definitions of 4 numbers, then 6 settings of 3 numbers.
            if let Some(rest) = i16s(&mut c, 24 + 18)
                && rest[24..].iter().any(|v| *v != 0)
            {
                note = Some("Hue/Saturation of single colour ranges was not imported");
            }
            Adj::Mapped(
                Adjustment::HueSaturation {
                    hue: f32::from(master[0]).clamp(-180.0, 180.0),
                    saturation: (f32::from(master[1]) / 100.0).clamp(-1.0, 1.0),
                    lightness: (f32::from(master[2]) / 100.0).clamp(-1.0, 1.0),
                },
                note,
            )
        }
        b"nvrt" => Adj::Mapped(Adjustment::Invert, None),
        b"thrs" => {
            let level = c.u16()?;
            Adj::Mapped(
                Adjustment::Threshold {
                    level: (f32::from(level.min(255)) / 255.0).clamp(0.0, 1.0),
                },
                None,
            )
        }
        b"post" => {
            let levels = u32::from(c.u16()?);
            Adj::Mapped(
                Adjustment::Posterize {
                    levels: levels.clamp(2, 255),
                },
                None,
            )
        }
        b"blnc" => {
            let v = i16s(&mut c, 9)?;
            let preserve = c.u8().is_none_or(|b| b != 0);
            let t = |a: &[i16]| [0, 1, 2].map(|i| (f32::from(a[i]) / 100.0).clamp(-1.0, 1.0));
            Adj::Mapped(
                Adjustment::ColorBalance {
                    shadows: t(&v[0..3]),
                    midtones: t(&v[3..6]),
                    highlights: t(&v[6..9]),
                    preserve_luminosity: preserve,
                },
                None,
            )
        }
        b"expA" => {
            c.u16()?; // version
            let f = |c: &mut Cursor| c.u32().map(f32::from_bits);
            let (e, o, g) = (f(&mut c)?, f(&mut c)?, f(&mut c)?);
            if !(e.is_finite() && o.is_finite() && g.is_finite()) {
                return None;
            }
            Adj::Mapped(
                Adjustment::Exposure {
                    stops: e.clamp(-5.0, 5.0),
                    offset: o.clamp(-0.5, 0.5),
                    gamma: g.clamp(0.1, 4.0),
                },
                Some("Exposure was converted approximately"),
            )
        }
        b"vibA" => {
            let d = desc::parse_tolerant(data)?;
            Adj::Mapped(
                Adjustment::Vibrance {
                    vibrance: (d.num("vibrance").unwrap_or(0.0) / 100.0).clamp(-1.0, 1.0) as f32,
                    saturation: (d.num("Strt").unwrap_or(0.0) / 100.0).clamp(-1.0, 1.0) as f32,
                },
                None,
            )
        }
        b"blwh" => {
            let d = desc::parse_tolerant(data)?;
            let w = |k: &str, def: f64| (d.num(k).unwrap_or(def) / 100.0).clamp(0.0, 2.0) as f32;
            Adj::Mapped(
                Adjustment::BlackAndWhite {
                    red: w("Rd  ", 40.0),
                    green: w("Grn ", 40.0),
                    blue: w("Bl  ", 20.0),
                },
                Some("Black & White was converted using the red, green and blue sliders only"),
            )
        }
        // Known by name, no counterpart (or no safe reading of their layout).
        _ => return None,
    })
}

// ---------------------------------------------------------------------------------------------
// Writing
// ---------------------------------------------------------------------------------------------

fn put16(out: &mut Vec<u8>, v: i32) {
    out.extend_from_slice(&(v.clamp(-32768, 32767) as i16).to_be_bytes());
}

fn byte(v: f32) -> i32 {
    (v.clamp(0.0, 1.0) * 255.0).round() as i32
}

fn curve_bytes(out: &mut Vec<u8>, c: &Curve) {
    out.extend_from_slice(&(c.len().clamp(2, 19) as u16).to_be_bytes());
    for (x, y) in c.iter().take(19) {
        put16(out, byte(*y));
        put16(out, byte(*x));
    }
}

/// The block (key and data) that stores `adj` in a layer record, if the specification has one
/// for it.
pub(crate) fn write(adj: &Adjustment) -> Option<([u8; 4], Vec<u8>)> {
    let mut d = Vec::new();
    let key = match adj {
        Adjustment::BrightnessContrast {
            brightness,
            contrast,
        } => {
            put16(&mut d, (brightness * 150.0).round() as i32);
            put16(&mut d, (contrast * 100.0).round() as i32);
            put16(&mut d, 127);
            d.extend_from_slice(&[0, 0]);
            *b"brit"
        }
        Adjustment::Levels {
            in_black,
            in_white,
            gamma,
            out_black,
            out_white,
        } => {
            put16(&mut d, 2);
            for rec in 0..29 {
                if rec == 0 {
                    put16(&mut d, byte(*in_black));
                    put16(&mut d, byte(*in_white));
                    put16(&mut d, byte(*out_black));
                    put16(&mut d, byte(*out_white));
                    put16(&mut d, (gamma * 100.0).round() as i32);
                } else {
                    for v in [0, 255, 0, 255, 100] {
                        put16(&mut d, v);
                    }
                }
            }
            *b"levl"
        }
        Adjustment::Curves {
            master,
            red,
            green,
            blue,
        } => {
            d.push(0);
            put16(&mut d, 1);
            d.extend_from_slice(&0b1111u32.to_be_bytes());
            for c in [master, red, green, blue] {
                curve_bytes(&mut d, c);
            }
            *b"curv"
        }
        Adjustment::HueSaturation {
            hue,
            saturation,
            lightness,
        } => {
            put16(&mut d, 2);
            d.extend_from_slice(&[0, 0]);
            for v in [0, 0, 0] {
                put16(&mut d, v); // colorize values
            }
            put16(&mut d, hue.round() as i32);
            put16(&mut d, (saturation * 100.0).round() as i32);
            put16(&mut d, (lightness * 100.0).round() as i32);
            for r in [
                [315, 345, 15, 45],
                [15, 45, 75, 105],
                [75, 105, 135, 165],
                [135, 165, 195, 225],
                [195, 225, 255, 285],
                [255, 285, 315, 345],
            ] {
                for v in r {
                    put16(&mut d, v);
                }
            }
            for _ in 0..18 {
                put16(&mut d, 0);
            }
            *b"hue2"
        }
        Adjustment::Invert => *b"nvrt",
        Adjustment::Threshold { level } => {
            put16(&mut d, byte(*level).max(1));
            put16(&mut d, 0);
            *b"thrs"
        }
        Adjustment::Posterize { levels } => {
            put16(&mut d, (*levels).clamp(2, 255) as i32);
            put16(&mut d, 0);
            *b"post"
        }
        Adjustment::ColorBalance {
            shadows,
            midtones,
            highlights,
            preserve_luminosity,
        } => {
            for t in [shadows, midtones, highlights] {
                for v in t {
                    put16(&mut d, (v * 100.0).round() as i32);
                }
            }
            d.push(u8::from(*preserve_luminosity));
            d.push(0);
            *b"blnc"
        }
        Adjustment::Exposure {
            stops,
            offset,
            gamma,
        } => {
            put16(&mut d, 1);
            for v in [stops, offset, gamma] {
                d.extend_from_slice(&v.to_bits().to_be_bytes());
            }
            *b"expA"
        }
        _ => return None,
    };
    Some((key, d))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round(adj: Adjustment) -> Adjustment {
        let (key, data) = write(&adj).expect("has a block");
        match read(&key, &data).expect("known key") {
            Adj::Mapped(a, _) => a,
            Adj::Unsupported(n) => panic!("{n} did not read back"),
        }
    }

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.01
    }

    #[test]
    fn written_adjustments_read_back_the_same() {
        assert_eq!(round(Adjustment::Invert), Adjustment::Invert);
        match round(Adjustment::Levels {
            in_black: 0.1,
            in_white: 0.9,
            gamma: 1.5,
            out_black: 0.05,
            out_white: 0.95,
        }) {
            Adjustment::Levels {
                in_black,
                in_white,
                gamma,
                out_black,
                out_white,
            } => {
                assert!(near(in_black, 0.1) && near(in_white, 0.9) && near(gamma, 1.5));
                assert!(near(out_black, 0.05) && near(out_white, 0.95));
            }
            other => panic!("{other:?}"),
        }
        match round(Adjustment::HueSaturation {
            hue: 40.0,
            saturation: -0.3,
            lightness: 0.2,
        }) {
            Adjustment::HueSaturation {
                hue,
                saturation,
                lightness,
            } => assert!(near(hue, 40.0) && near(saturation, -0.3) && near(lightness, 0.2)),
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            round(Adjustment::Posterize { levels: 6 }),
            Adjustment::Posterize { levels: 6 }
        ));
        match round(Adjustment::Threshold { level: 0.5 }) {
            Adjustment::Threshold { level } => assert!(near(level, 0.5)),
            other => panic!("{other:?}"),
        }
        match round(Adjustment::Curves {
            master: vec![(0.0, 0.1), (0.5, 0.7), (1.0, 1.0)],
            red: identity_curve(),
            green: identity_curve(),
            blue: identity_curve(),
        }) {
            Adjustment::Curves { master, .. } => {
                assert_eq!(master.len(), 3);
                assert!(near(master[1].0, 0.5) && near(master[1].1, 0.7));
            }
            other => panic!("{other:?}"),
        }
        match round(Adjustment::ColorBalance {
            shadows: [0.2, 0.0, -0.1],
            midtones: [0.0; 3],
            highlights: [0.0, 0.3, 0.0],
            preserve_luminosity: true,
        }) {
            Adjustment::ColorBalance {
                shadows,
                highlights,
                preserve_luminosity,
                ..
            } => {
                assert!(near(shadows[0], 0.2) && near(shadows[2], -0.1));
                assert!(near(highlights[1], 0.3) && preserve_luminosity);
            }
            other => panic!("{other:?}"),
        }
        match round(Adjustment::Exposure {
            stops: 1.5,
            offset: 0.1,
            gamma: 1.2,
        }) {
            Adjustment::Exposure {
                stops,
                offset,
                gamma,
            } => assert!(near(stops, 1.5) && near(offset, 0.1) && near(gamma, 1.2)),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn unknown_keys_and_damaged_blocks_are_not_panics() {
        assert!(read(b"abcd", &[]).is_none());
        for key in KNOWN.iter().map(|(k, _)| **k) {
            for len in 0..40 {
                let junk: Vec<u8> = (0..len).map(|i| (i * 37 % 251) as u8).collect();
                let _ = read(&key, &junk);
            }
        }
        // Known but not mapped: reported by name.
        assert!(matches!(
            read(b"selc", &[0; 8]),
            Some(Adj::Unsupported("Selective Color"))
        ));
    }
}
