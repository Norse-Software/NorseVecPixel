//! Colour science for developing: 3 x 3 matrices, chromaticities, correlated colour temperature,
//! chromatic adaptation and the DNG camera colour model.
//!
//! Sources: CIE 15 (xy, uv, Planckian locus), Krystek 1985 ("An algorithm to calculate correlated
//! colour temperature", Color Research & Application 10(1)) for the Planckian locus in CIE 1960
//! uv, Lam 1985 / ICC.1 annex E for the Bradford cone matrix, SMPTE RP 177 for RGB-to-XYZ from
//! primaries, ITU-R BT.709 / IEC 61966-2-1 (sRGB) and ITU-R BT.2020 primaries, and chapter 6 of
//! the Adobe DNG specification ("Mapping Camera Color Space to CIE XYZ Space").

use crate::ColourInfo;

pub type Mat3 = [f64; 9];

pub const IDENTITY: Mat3 = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];

/// The ICC profile connection space white (D50), XYZ with Y = 1.
pub const D50: [f64; 3] = [0.9642, 1.0, 0.8249];
/// CIE D65 chromaticity.
pub const D65_XY: [f64; 2] = [0.3127, 0.3290];

pub fn mul(a: &Mat3, b: &Mat3) -> Mat3 {
    let mut m = [0.0; 9];
    for r in 0..3 {
        for c in 0..3 {
            m[r * 3 + c] = (0..3).map(|k| a[r * 3 + k] * b[k * 3 + c]).sum();
        }
    }
    m
}

pub fn apply(m: &Mat3, v: [f64; 3]) -> [f64; 3] {
    [
        m[0] * v[0] + m[1] * v[1] + m[2] * v[2],
        m[3] * v[0] + m[4] * v[1] + m[5] * v[2],
        m[6] * v[0] + m[7] * v[1] + m[8] * v[2],
    ]
}

pub fn diag(d: [f64; 3]) -> Mat3 {
    [d[0], 0.0, 0.0, 0.0, d[1], 0.0, 0.0, 0.0, d[2]]
}

pub fn scale(m: &Mat3, k: f64) -> Mat3 {
    let mut o = *m;
    for v in &mut o {
        *v *= k;
    }
    o
}

/// The inverse, or `None` when the matrix is (nearly) singular.
pub fn invert(m: &Mat3) -> Option<Mat3> {
    let [a, b, c, d, e, f, g, h, i] = *m;
    let det = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g);
    if !det.is_finite() || det.abs() < 1e-12 {
        return None;
    }
    let k = 1.0 / det;
    Some([
        (e * i - f * h) * k,
        (c * h - b * i) * k,
        (b * f - c * e) * k,
        (f * g - d * i) * k,
        (a * i - c * g) * k,
        (c * d - a * f) * k,
        (d * h - e * g) * k,
        (b * g - a * h) * k,
        (a * e - b * d) * k,
    ])
}

pub fn lerp(a: &Mat3, b: &Mat3, w: f64) -> Mat3 {
    let mut m = [0.0; 9];
    for k in 0..9 {
        m[k] = a[k] * w + b[k] * (1.0 - w);
    }
    m
}

pub fn xy_to_xyz(xy: [f64; 2]) -> [f64; 3] {
    let y = xy[1].max(1e-9);
    [xy[0] / y, 1.0, (1.0 - xy[0] - xy[1]) / y]
}

pub fn xyz_to_xy(v: [f64; 3]) -> [f64; 2] {
    let s = v[0] + v[1] + v[2];
    if s.abs() < 1e-12 {
        return [D50[0] / 2.7891, 1.0 / 2.7891];
    }
    [v[0] / s, v[1] / s]
}

fn xy_to_uv(xy: [f64; 2]) -> [f64; 2] {
    let d = -2.0 * xy[0] + 12.0 * xy[1] + 3.0;
    [4.0 * xy[0] / d, 6.0 * xy[1] / d]
}

fn uv_to_xy(uv: [f64; 2]) -> [f64; 2] {
    let d = 2.0 * uv[0] - 8.0 * uv[1] + 4.0;
    [3.0 * uv[0] / d, 2.0 * uv[1] / d]
}

/// Lowest and highest colour temperature handled (the range of Krystek's approximation).
pub const MIN_TEMP: f64 = 1000.0;
pub const MAX_TEMP: f64 = 15000.0;
/// One unit of tint is this distance in CIE 1960 uv, measured at right angles to the
/// Planckian locus (positive = towards magenta). The scale follows common raw-converter usage.
pub const TINT_SCALE: f64 = 3000.0;

/// The Planckian locus in CIE 1960 uv (Krystek 1985).
fn planck_uv(t: f64) -> [f64; 2] {
    let t = t.clamp(MIN_TEMP, MAX_TEMP);
    let u = (0.860117757 + 1.54118254e-4 * t + 1.28641212e-7 * t * t)
        / (1.0 + 8.42420235e-4 * t + 7.08145163e-7 * t * t);
    let v = (0.317398726 + 4.22806245e-5 * t + 4.20481691e-8 * t * t)
        / (1.0 - 2.89741816e-5 * t + 1.61456053e-7 * t * t);
    [u, v]
}

/// The unit normal of the locus at `t`, pointing to the green side (+v).
fn planck_normal(t: f64) -> [f64; 2] {
    let h = (t * 1e-3).max(1.0);
    let a = planck_uv(t - h);
    let b = planck_uv(t + h);
    let (du, dv) = (b[0] - a[0], b[1] - a[1]);
    let len = (du * du + dv * dv).sqrt().max(1e-12);
    let n = [-dv / len, du / len];
    if n[1] < 0.0 { [-n[0], -n[1]] } else { n }
}

/// The white point of a colour temperature (kelvin) and tint.
pub fn temp_tint_to_xy(temp: f64, tint: f64) -> [f64; 2] {
    let t = temp.clamp(MIN_TEMP, MAX_TEMP);
    let p = planck_uv(t);
    let n = planck_normal(t);
    let off = -tint / TINT_SCALE;
    uv_to_xy([p[0] + n[0] * off, p[1] + n[1] * off])
}

/// The colour temperature and tint of a white point: the nearest point of the locus (searched in
/// mired, where the locus is evenly spaced) and the signed distance to it.
pub fn xy_to_temp_tint(xy: [f64; 2]) -> (f64, f64) {
    let uv = xy_to_uv(xy);
    let dist = |mired: f64| {
        let p = planck_uv(1e6 / mired);
        (p[0] - uv[0]).powi(2) + (p[1] - uv[1]).powi(2)
    };
    let (lo, hi) = (1e6 / MAX_TEMP, 1e6 / MIN_TEMP);
    let steps = 400;
    let mut best = lo;
    let mut best_d = f64::MAX;
    for k in 0..=steps {
        let m = lo + (hi - lo) * k as f64 / steps as f64;
        let d = dist(m);
        if d < best_d {
            best_d = d;
            best = m;
        }
    }
    // Golden-section refinement around the best step.
    let step = (hi - lo) / steps as f64;
    let (mut a, mut b) = ((best - step).max(lo), (best + step).min(hi));
    let g = 0.618_033_988_749_895;
    for _ in 0..80 {
        let c = b - g * (b - a);
        let d = a + g * (b - a);
        if dist(c) < dist(d) {
            b = d;
        } else {
            a = c;
        }
    }
    let t = 1e6 / ((a + b) / 2.0);
    let p = planck_uv(t);
    let n = planck_normal(t);
    let off = (uv[0] - p[0]) * n[0] + (uv[1] - p[1]) * n[1];
    (t, -off * TINT_SCALE)
}

/// The correlated colour temperature of a white point.
pub fn xy_to_cct(xy: [f64; 2]) -> f64 {
    xy_to_temp_tint(xy).0
}

/// The temperature of an EXIF LightSource code (0 = unknown). Fluorescent and weather classes
/// use the middle of the ranges given in the EXIF 2.3 specification.
pub fn illuminant_temp(code: u32) -> Option<f64> {
    Some(match code {
        1 | 4 | 9 => 5500.0,
        2 | 14 => 4150.0,
        3 | 17 => 2856.0,
        10 => 6500.0,
        11 => 7500.0,
        12 => 6400.0,
        13 => 5000.0,
        15 => 3525.0,
        16 => 2925.0,
        18 => 4874.0,
        19 => 6774.0,
        20 => 5503.0,
        21 => 6504.0,
        22 => 7504.0,
        23 => 5003.0,
        24 => 3200.0,
        _ => return None,
    })
}

/// Bradford chromatic adaptation from white `src` to white `dst` (both XYZ).
pub fn bradford(src: [f64; 3], dst: [f64; 3]) -> Mat3 {
    const B: Mat3 = [
        0.8951, 0.2664, -0.1614, -0.7502, 1.7135, 0.0367, 0.0389, -0.0685, 1.0296,
    ];
    let Some(bi) = invert(&B) else {
        return IDENTITY;
    };
    let s = apply(&B, src);
    let d = apply(&B, dst);
    let k = [d[0] / s[0], d[1] / s[1], d[2] / s[2]];
    mul(&bi, &mul(&diag(k), &B))
}

/// RGB (with these primaries and white) to XYZ (SMPTE RP 177).
pub fn rgb_to_xyz(r: [f64; 2], g: [f64; 2], b: [f64; 2], white: [f64; 2]) -> Mat3 {
    let col = |p: [f64; 2]| [p[0] / p[1], 1.0, (1.0 - p[0] - p[1]) / p[1]];
    let (cr, cg, cb) = (col(r), col(g), col(b));
    let p = [
        cr[0], cg[0], cb[0], cr[1], cg[1], cb[1], cr[2], cg[2], cb[2],
    ];
    let w = xy_to_xyz(white);
    let s = invert(&p).map_or([1.0; 3], |pi| apply(&pi, w));
    mul(&p, &diag(s))
}

/// Linear sRGB (D65) to XYZ adapted to D50.
pub fn srgb_to_xyz_d50() -> Mat3 {
    let m = rgb_to_xyz([0.64, 0.33], [0.30, 0.60], [0.15, 0.06], D65_XY);
    mul(&bradford(xy_to_xyz(D65_XY), D50), &m)
}

/// Linear Rec. 2020 (D65) to XYZ adapted to D50.
pub fn rec2020_to_xyz_d50() -> Mat3 {
    let m = rgb_to_xyz([0.708, 0.292], [0.170, 0.797], [0.131, 0.046], D65_XY);
    mul(&bradford(xy_to_xyz(D65_XY), D50), &m)
}

/// The camera colour model of one file, ready to answer white-balance questions.
#[derive(Clone, Debug)]
pub struct CameraModel {
    cm: [Option<Mat3>; 2],
    fm: [Option<Mat3>; 2],
    cc: [Option<Mat3>; 2],
    temps: [f64; 2],
    ab: Mat3,
    /// True when the file had no colour matrix: the camera is then taken to be linear sRGB.
    pub assumed: bool,
}

/// The colour transform for one white balance.
#[derive(Clone, Debug)]
pub struct Balance {
    /// Camera neutral (the raw values of a white object), largest = 1.
    pub neutral: [f64; 3],
    /// Multipliers applied to the camera channels (smallest = 1).
    pub multipliers: [f64; 3],
    /// White-balanced camera values to XYZ (D50), scaled so a white object at the clip point of
    /// its largest channel has Y = 1.
    pub to_xyz: Mat3,
    pub white_xy: [f64; 2],
}

impl CameraModel {
    pub fn new(c: &ColourInfo) -> CameraModel {
        let assumed = c.color_matrix.iter().all(Option::is_none);
        let mut cm = c.color_matrix;
        if assumed {
            // No calibration: the camera is taken to be linear sRGB.
            cm[0] = invert(&rgb_to_xyz(
                [0.64, 0.33],
                [0.30, 0.60],
                [0.15, 0.06],
                D65_XY,
            ));
        }
        let t1 = illuminant_temp(c.illuminant[0]).unwrap_or(if cm[1].is_some() {
            2856.0
        } else {
            6504.0
        });
        let t2 = illuminant_temp(c.illuminant[1]).unwrap_or(6504.0);
        CameraModel {
            cm,
            fm: c.forward_matrix,
            cc: c.camera_calibration,
            temps: [t1, t2],
            ab: diag(c.analog_balance),
            assumed,
        }
    }

    /// Weight of the first calibration for a temperature (DNG: linear in inverse temperature).
    fn weight(&self, temp: f64) -> f64 {
        let (t1, t2) = (self.temps[0], self.temps[1]);
        if (t1 - t2).abs() < 1.0 {
            return 1.0;
        }
        let w = (1.0 / temp - 1.0 / t2) / (1.0 / t1 - 1.0 / t2);
        w.clamp(0.0, 1.0)
    }

    fn pick(&self, pair: &[Option<Mat3>; 2], temp: f64) -> Option<Mat3> {
        match (pair[0], pair[1]) {
            (Some(a), Some(b)) => Some(lerp(&a, &b, self.weight(temp))),
            (Some(a), None) | (None, Some(a)) => Some(a),
            (None, None) => None,
        }
    }

    /// AB * CC * CM for a temperature: XYZ to camera values.
    pub fn xyz_to_camera(&self, temp: f64) -> Mat3 {
        let cm = self.pick(&self.cm, temp).unwrap_or(IDENTITY);
        let cc = self.pick(&self.cc, temp).unwrap_or(IDENTITY);
        mul(&self.ab, &mul(&cc, &cm))
    }

    /// The white point whose camera values are `neutral` (DNG 6: iterated until it settles).
    pub fn neutral_to_xy(&self, neutral: [f64; 3]) -> [f64; 2] {
        let mut xy = xyz_to_xy(D50);
        for _ in 0..50 {
            let m = self.xyz_to_camera(xy_to_cct(xy));
            let Some(mi) = invert(&m) else { break };
            let next = xyz_to_xy(apply(&mi, neutral));
            if !(next[0].is_finite() && next[1].is_finite()) || next[0] <= 0.0 || next[1] <= 0.0 {
                break;
            }
            let done = (next[0] - xy[0]).abs() + (next[1] - xy[1]).abs() < 1e-9;
            xy = next;
            if done {
                break;
            }
        }
        xy
    }

    /// The camera values of a white point.
    pub fn xy_to_neutral(&self, xy: [f64; 2]) -> [f64; 3] {
        let m = self.xyz_to_camera(xy_to_cct(xy));
        normalise_max(apply(&m, xy_to_xyz(xy)))
    }

    /// The full transform for a camera neutral.
    pub fn balance(&self, neutral: [f64; 3]) -> Balance {
        let neutral = normalise_max(neutral.map(|v| v.max(1e-6)));
        let xy = self.neutral_to_xy(neutral);
        let temp = xy_to_cct(xy);
        let abcc = mul(&self.ab, &self.pick(&self.cc, temp).unwrap_or(IDENTITY));
        let to_xyz = match (self.pick(&self.fm, temp), invert(&abcc)) {
            (Some(fm), Some(abcc_i)) => {
                let reference = apply(&abcc_i, neutral).map(|v| 1.0 / v.max(1e-9));
                mul(&fm, &mul(&diag(reference), &abcc_i))
            }
            _ => {
                let m = self.xyz_to_camera(temp);
                let mi = invert(&m).unwrap_or(IDENTITY);
                mul(&bradford(xy_to_xyz(xy), D50), &mi)
            }
        };
        // Multipliers: 1 / neutral, smallest 1, so every channel clips at or above 1.
        let inv = neutral.map(|v| 1.0 / v);
        let lo = inv.iter().copied().fold(f64::MAX, f64::min);
        let multipliers = inv.map(|v| v / lo);
        // A white object at raw = neutral must land on Y = 1.
        let y = apply(&to_xyz, neutral)[1];
        let k = if y.abs() > 1e-9 { 1.0 / y } else { 1.0 };
        let to_xyz = mul(&scale(&to_xyz, k), &diag(multipliers.map(|m| 1.0 / m)));
        Balance {
            neutral,
            multipliers,
            to_xyz,
            white_xy: xy,
        }
    }
}

fn normalise_max(v: [f64; 3]) -> [f64; 3] {
    let m = v.iter().copied().fold(0.0, f64::max);
    if m > 0.0 && m.is_finite() {
        v.map(|x| x / m)
    } else {
        [1.0; 3]
    }
}

/// sRGB encoding of a linear value (IEC 61966-2-1).
pub fn srgb_encode(v: f32) -> f32 {
    if v <= 0.003_130_8 {
        v.max(0.0) * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

/// sRGB decoding to a linear value.
pub fn srgb_decode(v: f32) -> f32 {
    if v <= 0.040_45 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inverse_and_product_give_identity() {
        let m = srgb_to_xyz_d50();
        let i = mul(&m, &invert(&m).unwrap());
        for k in 0..9 {
            assert!((i[k] - IDENTITY[k]).abs() < 1e-12);
        }
    }

    #[test]
    fn srgb_white_maps_to_d50() {
        let w = apply(&srgb_to_xyz_d50(), [1.0, 1.0, 1.0]);
        for k in 0..3 {
            assert!((w[k] - D50[k]).abs() < 2e-3, "{w:?}");
        }
        // The published ICC sRGB matrix (Bradford-adapted to D50), first row.
        let m = srgb_to_xyz_d50();
        assert!(
            (m[0] - 0.4360).abs() < 2e-3
                && (m[1] - 0.3851).abs() < 2e-3
                && (m[2] - 0.1431).abs() < 2e-3
        );
    }

    #[test]
    fn locus_points_match_published_values() {
        // CIE: 6504 K is close to D65's chromaticity (D65 lies just above the locus).
        let xy = temp_tint_to_xy(6504.0, 0.0);
        assert!(
            (xy[0] - 0.3135).abs() < 0.002 && (xy[1] - 0.3237).abs() < 0.002,
            "{xy:?}"
        );
        // Illuminant A (2856 K) lies on the locus: x 0.4476, y 0.4074.
        let a = temp_tint_to_xy(2856.0, 0.0);
        assert!(
            (a[0] - 0.4476).abs() < 0.001 && (a[1] - 0.4074).abs() < 0.001,
            "{a:?}"
        );
    }

    #[test]
    fn temperature_and_tint_round_trip() {
        for &t in &[2000.0, 2856.0, 4000.0, 5500.0, 6504.0, 9000.0, 14000.0] {
            for &tint in &[-60.0, -10.0, 0.0, 25.0, 80.0] {
                let (t2, tint2) = xy_to_temp_tint(temp_tint_to_xy(t, tint));
                assert!((t2 - t).abs() / t < 2e-3, "{t} {tint} -> {t2}");
                assert!((tint2 - tint).abs() < 0.5, "{t} {tint} -> {tint2}");
            }
        }
        // Positive tint is magenta: less green (lower v) than the locus.
        let g = temp_tint_to_xy(5000.0, 0.0);
        let m = temp_tint_to_xy(5000.0, 50.0);
        assert!(xy_to_uv(m)[1] < xy_to_uv(g)[1]);
    }

    #[test]
    fn camera_model_without_matrices_is_srgb() {
        let model = CameraModel::new(&ColourInfo {
            analog_balance: [1.0; 3],
            ..Default::default()
        });
        assert!(model.assumed);
        // A neutral of (1, 1, 1) is D65 white in sRGB; it must map to D50 with Y = 1.
        let b = model.balance([1.0, 1.0, 1.0]);
        let w = apply(&b.to_xyz, [1.0, 1.0, 1.0]);
        assert!((w[1] - 1.0).abs() < 1e-6);
        assert!(
            (w[0] - D50[0]).abs() < 3e-3 && (w[2] - D50[2]).abs() < 3e-3,
            "{w:?}"
        );
        let (t, _) = xy_to_temp_tint(b.white_xy);
        assert!((t - 6504.0).abs() < 150.0, "{t}");
    }
}
