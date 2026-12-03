//! CIE XYZ, Lab and LCh for sRGB colours, and colour differences (Delta E).
//!
//! Everything here is plain `f64` maths on sRGB-ENCODED values (0..1), written from the CIE 15
//! definitions (CIELAB with the 216/24389 and 24389/27 constants), the sRGB primaries (IEC
//! 61966-2-1, matrices as published by Lindbloom) and the CIEDE2000 formula of Sharma, Wu and
//! Dalal (2005). The D50 variants adapt D65 XYZ with the Bradford transform, as ICC profiles
//! need; the Bradford matrix is the published one and the adaptation is computed here.
//! (It lives in `nvp-core`, not `nvp-color`, because the CPU reference of the Lab tone adjustment
//! needs it; `nvp_color::lab` re-exports it.) Nothing is taken from an ICC library, so the tests can use independent numbers.

/// The reference white of a Lab value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum White {
    /// The sRGB white (CIE standard illuminant D65).
    D65,
    /// The ICC profile connection space white (D50).
    D50,
}

impl White {
    /// The white point's XYZ with Y = 1.
    pub fn xyz(self) -> [f64; 3] {
        match self {
            White::D65 => [0.95047, 1.0, 1.08883],
            White::D50 => [0.96422, 1.0, 0.82521],
        }
    }
}

/// What to do with a Lab colour that sRGB cannot show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GamutMap {
    /// Clip each channel (the hue and lightness may shift).
    Clip,
    /// Lower the chroma at constant lightness and hue until the colour fits.
    ReduceChroma,
}

/// A colour from Lab, as sRGB.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FromLab {
    /// sRGB-encoded, 0..1.
    pub rgb: [f64; 3],
    /// Whether the Lab colour itself was inside sRGB (before any clipping or reduction).
    pub in_gamut: bool,
}

/// A 3x3 matrix, row by row.
pub type M3 = [[f64; 3]; 3];

pub const SRGB_TO_XYZ: M3 = [
    [0.4124564, 0.3575761, 0.1804375],
    [0.2126729, 0.7151522, 0.0721750],
    [0.0193339, 0.1191920, 0.9503041],
];
pub const XYZ_TO_SRGB: M3 = [
    [3.2404542, -1.5371385, -0.4985314],
    [-0.9692660, 1.8760108, 0.0415560],
    [0.0556434, -0.2040259, 1.0572252],
];
/// The Bradford cone response matrix.
const BRADFORD: M3 = [
    [0.8951, 0.2664, -0.1614],
    [-0.7502, 1.7135, 0.0367],
    [0.0389, -0.0685, 1.0296],
];

fn mul_v(m: &M3, v: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|i| m[i][0] * v[0] + m[i][1] * v[1] + m[i][2] * v[2])
}

fn mul_m(a: &M3, b: &M3) -> M3 {
    std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|k| a[i][k] * b[k][j]).sum()))
}

fn inverse(m: &M3) -> M3 {
    let c =
        |r1: usize, c1: usize, r2: usize, c2: usize| m[r1][c1] * m[r2][c2] - m[r1][c2] * m[r2][c1];
    let det = m[0][0] * c(1, 1, 2, 2) - m[0][1] * c(1, 0, 2, 2) + m[0][2] * c(1, 0, 2, 1);
    [
        [
            c(1, 1, 2, 2) / det,
            -c(0, 1, 2, 2) / det,
            c(0, 1, 1, 2) / det,
        ],
        [
            -c(1, 0, 2, 2) / det,
            c(0, 0, 2, 2) / det,
            -c(0, 0, 1, 2) / det,
        ],
        [
            c(1, 0, 2, 1) / det,
            -c(0, 0, 2, 1) / det,
            c(0, 0, 1, 1) / det,
        ],
    ]
}

/// The Bradford matrix that carries XYZ seen under white `from` to white `to`.
pub fn bradford_adaptation(from: White, to: White) -> [[f64; 3]; 3] {
    let s = mul_v(&BRADFORD, from.xyz());
    let d = mul_v(&BRADFORD, to.xyz());
    let scale: M3 = [
        [d[0] / s[0], 0.0, 0.0],
        [0.0, d[1] / s[1], 0.0],
        [0.0, 0.0, d[2] / s[2]],
    ];
    mul_m(&inverse(&BRADFORD), &mul_m(&scale, &BRADFORD))
}

/// sRGB-encoded (0..1) to linear light; values outside 0..1 keep their sign.
pub fn decode(v: f64) -> f64 {
    let a = v.abs();
    let l = if a <= 0.04045 {
        a / 12.92
    } else {
        ((a + 0.055) / 1.055).powf(2.4)
    };
    l.copysign(v)
}

/// Linear light to sRGB-encoded; not clamped.
pub fn encode(v: f64) -> f64 {
    let a = v.abs();
    let e = if a <= 0.003_130_8 {
        a * 12.92
    } else {
        1.055 * a.powf(1.0 / 2.4) - 0.055
    };
    e.copysign(v)
}

/// sRGB-encoded colour to XYZ (Y = 1 for white) relative to `white`.
pub fn rgb_to_xyz(rgb: [f64; 3], white: White) -> [f64; 3] {
    let xyz = mul_v(&SRGB_TO_XYZ, rgb.map(decode));
    match white {
        White::D65 => xyz,
        White::D50 => mul_v(&bradford_adaptation(White::D65, White::D50), xyz),
    }
}

/// XYZ relative to `white` to linear sRGB (not clamped).
pub fn xyz_to_linear(xyz: [f64; 3], white: White) -> [f64; 3] {
    let d65 = match white {
        White::D65 => xyz,
        White::D50 => mul_v(&bradford_adaptation(White::D50, White::D65), xyz),
    };
    mul_v(&XYZ_TO_SRGB, d65)
}

pub const EPS: f64 = 216.0 / 24389.0;
pub const KAPPA: f64 = 24389.0 / 27.0;

fn f(t: f64) -> f64 {
    if t > EPS {
        t.cbrt()
    } else {
        (KAPPA * t + 16.0) / 116.0
    }
}

fn f_inv(t: f64) -> f64 {
    let t3 = t * t * t;
    if t3 > EPS {
        t3
    } else {
        (116.0 * t - 16.0) / KAPPA
    }
}

/// XYZ to Lab for the given white.
pub fn xyz_to_lab(xyz: [f64; 3], white: White) -> [f64; 3] {
    let w = white.xyz();
    let (fx, fy, fz) = (f(xyz[0] / w[0]), f(xyz[1] / w[1]), f(xyz[2] / w[2]));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

/// Lab to XYZ for the given white.
pub fn lab_to_xyz(lab: [f64; 3], white: White) -> [f64; 3] {
    let w = white.xyz();
    let fy = (lab[0] + 16.0) / 116.0;
    let fx = fy + lab[1] / 500.0;
    let fz = fy - lab[2] / 200.0;
    [w[0] * f_inv(fx), w[1] * f_inv(fy), w[2] * f_inv(fz)]
}

/// An sRGB-encoded colour (0..1 per channel) as Lab (L 0..100).
pub fn rgb_to_lab(rgb: [f64; 3], white: White) -> [f64; 3] {
    xyz_to_lab(rgb_to_xyz(rgb, white), white)
}

fn fits(linear: [f64; 3]) -> bool {
    linear.iter().all(|v| (-1e-5..=1.0 + 1e-5).contains(v))
}

fn clipped(linear: [f64; 3]) -> [f64; 3] {
    linear.map(|v| encode(v.clamp(0.0, 1.0)))
}

/// A Lab colour as sRGB-encoded values, with the chosen way of handling colours that sRGB
/// cannot show.
pub fn lab_to_rgb(lab: [f64; 3], white: White, map: GamutMap) -> FromLab {
    let linear = xyz_to_linear(lab_to_xyz(lab, white), white);
    let in_gamut = fits(linear);
    if in_gamut || map == GamutMap::Clip {
        return FromLab {
            rgb: clipped(linear),
            in_gamut,
        };
    }
    // Chroma reduction: keep L and the hue angle, search the largest chroma that fits.
    let l = lab[0].clamp(0.0, 100.0);
    let at = |t: f64| {
        let c = [l, lab[1] * t, lab[2] * t];
        xyz_to_linear(lab_to_xyz(c, white), white)
    };
    let (mut lo, mut hi) = (0.0f64, 1.0f64);
    for _ in 0..48 {
        let mid = 0.5 * (lo + hi);
        if fits(at(mid)) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    FromLab {
        rgb: clipped(at(lo)),
        in_gamut: false,
    }
}

/// Lab to LCh (hue in degrees, 0..360).
pub fn lab_to_lch(lab: [f64; 3]) -> [f64; 3] {
    let c = lab[1].hypot(lab[2]);
    let mut h = lab[2].atan2(lab[1]).to_degrees();
    if h < 0.0 {
        h += 360.0;
    }
    if c < 1e-9 {
        h = 0.0;
    }
    [lab[0], c, h]
}

/// LCh (hue in degrees) to Lab.
pub fn lch_to_lab(lch: [f64; 3]) -> [f64; 3] {
    let h = lch[2].to_radians();
    [lch[0], lch[1] * h.cos(), lch[1] * h.sin()]
}

/// CIE76: the distance in Lab.
pub fn delta_e76(a: [f64; 3], b: [f64; 3]) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// CIEDE2000 (kL = kC = kH = 1), after Sharma, Wu and Dalal.
pub fn delta_e2000(a: [f64; 3], b: [f64; 3]) -> f64 {
    let (l1, a1, b1) = (a[0], a[1], a[2]);
    let (l2, a2, b2) = (b[0], b[1], b[2]);
    let c1 = a1.hypot(b1);
    let c2 = a2.hypot(b2);
    let cm = 0.5 * (c1 + c2);
    let cm7 = cm.powi(7);
    let g = 0.5 * (1.0 - (cm7 / (cm7 + 25f64.powi(7))).sqrt());
    let (ap1, ap2) = ((1.0 + g) * a1, (1.0 + g) * a2);
    let (cp1, cp2) = (ap1.hypot(b1), ap2.hypot(b2));
    let hue = |b: f64, ap: f64| {
        if b == 0.0 && ap == 0.0 {
            0.0
        } else {
            let h = b.atan2(ap).to_degrees();
            if h < 0.0 { h + 360.0 } else { h }
        }
    };
    let (hp1, hp2) = (hue(b1, ap1), hue(b2, ap2));
    let dl = l2 - l1;
    let dc = cp2 - cp1;
    let dh_deg = if cp1 * cp2 == 0.0 {
        0.0
    } else {
        let d = hp2 - hp1;
        if d > 180.0 {
            d - 360.0
        } else if d < -180.0 {
            d + 360.0
        } else {
            d
        }
    };
    let dh = 2.0 * (cp1 * cp2).sqrt() * (dh_deg.to_radians() / 2.0).sin();
    let lm = 0.5 * (l1 + l2);
    let cpm = 0.5 * (cp1 + cp2);
    let hpm = if cp1 * cp2 == 0.0 {
        hp1 + hp2
    } else if (hp1 - hp2).abs() <= 180.0 {
        0.5 * (hp1 + hp2)
    } else if hp1 + hp2 < 360.0 {
        0.5 * (hp1 + hp2 + 360.0)
    } else {
        0.5 * (hp1 + hp2 - 360.0)
    };
    let t = 1.0 - 0.17 * (hpm - 30.0).to_radians().cos()
        + 0.24 * (2.0 * hpm).to_radians().cos()
        + 0.32 * (3.0 * hpm + 6.0).to_radians().cos()
        - 0.20 * (4.0 * hpm - 63.0).to_radians().cos();
    let d_theta = 30.0 * (-((hpm - 275.0) / 25.0).powi(2)).exp();
    let cpm7 = cpm.powi(7);
    let rc = 2.0 * (cpm7 / (cpm7 + 25f64.powi(7))).sqrt();
    let sl = 1.0 + 0.015 * (lm - 50.0).powi(2) / (20.0 + (lm - 50.0).powi(2)).sqrt();
    let sc = 1.0 + 0.045 * cpm;
    let sh = 1.0 + 0.015 * cpm * t;
    let rt = -(2.0 * d_theta).to_radians().sin() * rc;
    let (x, y, z) = (dl / sl, dc / sc, dh / sh);
    (x * x + y * y + z * z + rt * y * z).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: [f64; 3], b: [f64; 3], tol: f64) {
        for i in 0..3 {
            assert!((a[i] - b[i]).abs() <= tol, "{a:?} vs {b:?}");
        }
    }

    // Values for the sRGB primaries under D65 as published by Lindbloom's calculator and used
    // by CSS Color 4 test suites (not computed by this code or by an ICC library).
    #[test]
    fn srgb_primaries_have_the_published_lab_values() {
        close(
            rgb_to_lab([1.0, 1.0, 1.0], White::D65),
            [100.0, 0.0, 0.0],
            0.01,
        );
        close(
            rgb_to_lab([0.0, 0.0, 0.0], White::D65),
            [0.0, 0.0, 0.0],
            1e-9,
        );
        close(
            rgb_to_lab([1.0, 0.0, 0.0], White::D65),
            [53.2408, 80.0925, 67.2032],
            0.02,
        );
        close(
            rgb_to_lab([0.0, 1.0, 0.0], White::D65),
            [87.7347, -86.1827, 83.1793],
            0.02,
        );
        close(
            rgb_to_lab([0.0, 0.0, 1.0], White::D65),
            [32.2970, 79.1875, -107.8602],
            0.02,
        );
    }

    #[test]
    fn d50_values_follow_the_bradford_adaptation() {
        // sRGB red adapted to D50 (the ICC PCS), as in the commonly quoted tables.
        close(
            rgb_to_lab([1.0, 0.0, 0.0], White::D50),
            [54.2917, 80.8125, 69.8851],
            0.03,
        );
        close(
            rgb_to_lab([1.0, 1.0, 1.0], White::D50),
            [100.0, 0.0, 0.0],
            0.01,
        );
        // The adaptation maps white to white.
        let m = bradford_adaptation(White::D65, White::D50);
        close(mul_v(&m, White::D65.xyz()), White::D50.xyz(), 1e-9);
    }

    #[test]
    fn mid_grey_is_about_l50() {
        let g = 119.0 / 255.0;
        let l = rgb_to_lab([g, g, g], White::D65);
        assert!(
            (l[0] - 50.0).abs() < 0.2 && l[1].abs() < 0.02 && l[2].abs() < 0.02,
            "{l:?}"
        );
    }

    #[test]
    fn round_trip_inside_the_gamut() {
        for r in [0.0, 0.1, 0.5, 0.9, 1.0] {
            for g in [0.0, 0.3, 0.7, 1.0] {
                for b in [0.0, 0.2, 0.6, 1.0] {
                    for w in [White::D65, White::D50] {
                        let lab = rgb_to_lab([r, g, b], w);
                        let back = lab_to_rgb(lab, w, GamutMap::Clip);
                        close(back.rgb, [r, g, b], 1e-4);
                        assert!(back.in_gamut);
                    }
                }
            }
        }
    }

    #[test]
    fn colours_outside_srgb_are_flagged_and_mapped() {
        let lab = [50.0, 100.0, -100.0];
        let clip = lab_to_rgb(lab, White::D65, GamutMap::Clip);
        let red = lab_to_rgb(lab, White::D65, GamutMap::ReduceChroma);
        assert!(!clip.in_gamut && !red.in_gamut);
        assert!(red.rgb.iter().all(|v| (0.0..=1.0).contains(v)));
        // Chroma reduction keeps lightness and hue.
        let got = rgb_to_lab(red.rgb, White::D65);
        assert!((got[0] - 50.0).abs() < 0.2, "{got:?}");
        let (h0, h1) = (lab_to_lch(lab)[2], lab_to_lch(got)[2]);
        assert!((h0 - h1).abs() < 0.5, "{h0} {h1}");
        assert!(lab_to_lch(got)[1] < lab_to_lch(lab)[1]);
        // Clipping does not keep the lightness as well.
        let c = rgb_to_lab(clip.rgb, White::D65);
        assert!((c[0] - 50.0).abs() > (got[0] - 50.0).abs());
    }

    #[test]
    fn lightness_outside_the_range_goes_to_black_or_white() {
        let w = lab_to_rgb([120.0, 0.0, 0.0], White::D65, GamutMap::ReduceChroma);
        let k = lab_to_rgb([-5.0, 0.0, 0.0], White::D65, GamutMap::ReduceChroma);
        assert!(!w.in_gamut && !k.in_gamut);
        close(w.rgb, [1.0; 3], 1e-6);
        close(k.rgb, [0.0; 3], 1e-6);
    }

    #[test]
    fn lch_round_trip_and_hue_range() {
        let lab = [60.0, -30.0, -40.0];
        let lch = lab_to_lch(lab);
        assert!((0.0..360.0).contains(&lch[2]) && (lch[1] - 50.0).abs() < 1e-9);
        close(lch_to_lab(lch), lab, 1e-9);
        assert_eq!(lab_to_lch([50.0, 0.0, 0.0])[2], 0.0);
    }

    #[test]
    fn delta_e76_is_the_lab_distance() {
        assert!((delta_e76([50.0, 0.0, 0.0], [53.0, 4.0, 0.0]) - 5.0).abs() < 1e-12);
    }

    // Pairs from the supplementary test data of Sharma, Wu, Dalal, "The CIEDE2000
    // Color-Difference Formula: Implementation Notes, Supplementary Test Data, and
    // Mathematical Observations" (2005).
    #[test]
    fn ciede2000_matches_the_published_test_data() {
        let data: [([f64; 3], [f64; 3], f64); 20] = [
            ([50.0, 2.6772, -79.7751], [50.0, 0.0, -82.7485], 2.0425),
            ([50.0, 3.1571, -77.2803], [50.0, 0.0, -82.7485], 2.8615),
            ([50.0, 2.8361, -74.0200], [50.0, 0.0, -82.7485], 3.4412),
            ([50.0, -1.3802, -84.2814], [50.0, 0.0, -82.7485], 1.0000),
            ([50.0, -1.1848, -84.8006], [50.0, 0.0, -82.7485], 1.0000),
            ([50.0, -0.9009, -85.5211], [50.0, 0.0, -82.7485], 1.0000),
            ([50.0, 0.0, 0.0], [50.0, -1.0, 2.0], 2.3669),
            ([50.0, -1.0, 2.0], [50.0, 0.0, 0.0], 2.3669),
            ([50.0, 2.49, -0.001], [50.0, -2.49, 0.0009], 7.1792),
            ([50.0, 2.5, 0.0], [73.0, 25.0, -18.0], 27.1492),
            ([50.0, 2.5, 0.0], [61.0, -5.0, 29.0], 22.8977),
            ([50.0, 2.5, 0.0], [56.0, -27.0, -3.0], 31.9030),
            ([50.0, 2.5, 0.0], [58.0, 24.0, 15.0], 19.4535),
            (
                [60.2574, -34.0099, 36.2677],
                [60.4626, -34.1751, 39.4387],
                1.2644,
            ),
            (
                [63.0109, -31.0961, -5.8663],
                [62.8187, -29.7946, -4.0864],
                1.2630,
            ),
            (
                [61.2901, 3.7196, -5.3901],
                [61.4292, 2.2480, -4.9620],
                1.8731,
            ),
            (
                [35.0831, -44.1164, 3.7933],
                [35.0232, -40.0716, 1.5901],
                1.8645,
            ),
            (
                [22.7233, 20.0904, -46.6940],
                [23.0331, 14.9730, -42.5619],
                2.0373,
            ),
            (
                [90.8027, -2.0831, 1.4410],
                [91.1528, -1.6435, 0.0447],
                1.4441,
            ),
            (
                [6.7747, -0.2908, -2.4247],
                [5.8714, -0.0985, -2.2286],
                0.6377,
            ),
        ];
        for (a, b, want) in data {
            let got = delta_e2000(a, b);
            assert!((got - want).abs() < 6e-5, "{a:?} {b:?}: {got} vs {want}");
            let rev = delta_e2000(b, a);
            assert!((rev - got).abs() < 1e-9, "symmetry");
        }
    }

    #[test]
    fn delta_e_of_equal_colours_is_zero() {
        let c = [42.0, 13.0, -7.0];
        assert_eq!(delta_e2000(c, c), 0.0);
        assert_eq!(delta_e76(c, c), 0.0);
    }
}
