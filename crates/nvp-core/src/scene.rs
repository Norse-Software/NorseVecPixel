//! Scene-referred colour for 32-bit float documents: the WORKING SPACE the linear pixel values
//! are in, and the VIEW TRANSFORM that turns them into what the screen (or a display-referred
//! file) shows.
//!
//! * Working spaces are linear RGB spaces given by their published primaries and white point:
//!   sRGB / Rec. 709 (IEC 61966-2-1, ITU-R BT.709), Rec. 2020 (ITU-R BT.2020) and AP1 with the
//!   ACES white (the "ACEScg" space of SMPTE ST 2065-1 and the Academy's ACEScg specification).
//!   The RGB -> XYZ matrices are worked out here from those chromaticities (SMPTE RP 177), and a
//!   change of white point uses the Bradford transform (the published cone matrix). The tests
//!   compare the results with the matrices the specifications print.
//! * View transforms: `Standard` (the sRGB curve, values above white clip), `Filmic` (an own
//!   S-shaped curve in log2 exposure: 16.5 stops of scene light, mid grey 0.18 shown as sRGB
//!   0.18, a soft toe and shoulder), `Rec709` (the BT.1886 display curve, gamma 2.4, for video
//!   monitors) and `Pq` (Rec. 2020 primaries and the SMPTE ST 2084 "PQ" curve: on export the
//!   HDR10 signal itself; on the screen a preview that clips at the mastering peak, quantises to
//!   10 bits and shows the whole range scaled into the SDR screen).
//!
//! Everything here is the CPU reference of the GPU code in `nvp-gpu/src/shaders/view.wgsl`
//! (presenter and video frames): f32 maths in the same order.
//!
//! The pixels of a float document are working values; nothing in the compositor changes with
//! the working space (linear maths is the same in any linear RGB space). Filters and
//! adjustments that weigh channels (Rec. 709 luma) use the same weights in every space.

use crate::colour::ColorSetup;
use crate::document::{DocError, Document};
use crate::history::Command;
use crate::{LayerId, TiledImage};

/// A linear RGB space the values of a float document are in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum WorkingSpace {
    /// sRGB / Rec. 709 primaries, D65, linear (what float documents always were).
    #[default]
    SrgbLinear,
    /// AP1 primaries, ACES white, linear (ACEScg).
    AcesCg,
    /// Rec. 2020 primaries, D65, linear.
    Rec2020Linear,
}

/// CIE 1931 xy chromaticities of red, green, blue and the white point.
pub struct Primaries {
    pub red: [f64; 2],
    pub green: [f64; 2],
    pub blue: [f64; 2],
    pub white: [f64; 2],
}

const D65: [f64; 2] = [0.3127, 0.3290];
const ACES_WHITE: [f64; 2] = [0.32168, 0.33767];

impl WorkingSpace {
    pub const ALL: [WorkingSpace; 3] = [
        WorkingSpace::SrgbLinear,
        WorkingSpace::AcesCg,
        WorkingSpace::Rec2020Linear,
    ];

    /// The word in files and in the agent API.
    pub fn code(self) -> &'static str {
        match self {
            WorkingSpace::SrgbLinear => "srgb_linear",
            WorkingSpace::AcesCg => "acescg",
            WorkingSpace::Rec2020Linear => "rec2020_linear",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.code() == code)
    }

    /// The number a live filter stores (index in `ALL`).
    pub fn index(self) -> u32 {
        self as u32
    }

    pub fn from_index(i: u32) -> Option<Self> {
        Self::ALL.get(i as usize).copied()
    }

    pub fn label(self) -> &'static str {
        match self {
            WorkingSpace::SrgbLinear => "sRGB linear",
            WorkingSpace::AcesCg => "ACEScg (AP1 linear)",
            WorkingSpace::Rec2020Linear => "Rec. 2020 linear",
        }
    }

    pub fn primaries(self) -> Primaries {
        match self {
            WorkingSpace::SrgbLinear => Primaries {
                red: [0.640, 0.330],
                green: [0.300, 0.600],
                blue: [0.150, 0.060],
                white: D65,
            },
            WorkingSpace::AcesCg => Primaries {
                red: [0.713, 0.293],
                green: [0.165, 0.830],
                blue: [0.128, 0.044],
                white: ACES_WHITE,
            },
            WorkingSpace::Rec2020Linear => Primaries {
                red: [0.708, 0.292],
                green: [0.170, 0.797],
                blue: [0.131, 0.046],
                white: D65,
            },
        }
    }

    /// RGB -> XYZ (Y of white = 1), from the primaries (SMPTE RP 177).
    pub fn to_xyz(self) -> M3 {
        let p = self.primaries();
        let col = |xy: [f64; 2]| [xy[0] / xy[1], 1.0, (1.0 - xy[0] - xy[1]) / xy[1]];
        let (r, g, b) = (col(p.red), col(p.green), col(p.blue));
        let m: M3 = [[r[0], g[0], b[0]], [r[1], g[1], b[1]], [r[2], g[2], b[2]]];
        let s = mul_v(&inverse(&m), col(p.white));
        std::array::from_fn(|i| std::array::from_fn(|j| m[i][j] * s[j]))
    }
}

/// A 3x3 matrix, row by row.
pub type M3 = [[f64; 3]; 3];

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

/// The published Bradford cone response matrix.
const BRADFORD: M3 = [
    [0.8951, 0.2664, -0.1614],
    [-0.7502, 1.7135, 0.0367],
    [0.0389, -0.0685, 1.0296],
];

/// XYZ under white `from` -> XYZ under white `to` (Bradford; identity for the same white).
fn adapt(from: [f64; 2], to: [f64; 2]) -> M3 {
    if from == to {
        return [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    }
    let xyz = |w: [f64; 2]| [w[0] / w[1], 1.0, (1.0 - w[0] - w[1]) / w[1]];
    let s = mul_v(&BRADFORD, xyz(from));
    let d = mul_v(&BRADFORD, xyz(to));
    let scale: M3 = [
        [d[0] / s[0], 0.0, 0.0],
        [0.0, d[1] / s[1], 0.0],
        [0.0, 0.0, d[2] / s[2]],
    ];
    mul_m(&inverse(&BRADFORD), &mul_m(&scale, &BRADFORD))
}

/// The matrix that turns linear values of `from` into linear values of `to` (f64).
pub fn convert_matrix64(from: WorkingSpace, to: WorkingSpace) -> M3 {
    if from == to {
        return [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    }
    let a = adapt(from.primaries().white, to.primaries().white);
    mul_m(&inverse(&to.to_xyz()), &mul_m(&a, &from.to_xyz()))
}

/// `convert_matrix64` as f32 (what the GPU and the per-pixel code use).
pub fn convert_matrix(from: WorkingSpace, to: WorkingSpace) -> [[f32; 3]; 3] {
    convert_matrix64(from, to).map(|r| r.map(|v| v as f32))
}

/// `m` times `v`, the order every renderer uses.
#[inline]
pub fn apply(m: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

/// How scene light is turned into display values.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ViewTransform {
    /// The sRGB curve; values above white clip (what float documents always showed).
    #[default]
    Standard,
    /// A soft S curve over 16.5 stops: highlights roll off instead of clipping.
    Filmic,
    /// The BT.1886 display curve (gamma 2.4), Rec. 709 primaries.
    Rec709,
    /// Rec. 2020 primaries and the ST 2084 (PQ) curve, reference white 203 nits.
    Pq,
}

impl ViewTransform {
    pub const ALL: [ViewTransform; 4] = [
        ViewTransform::Standard,
        ViewTransform::Filmic,
        ViewTransform::Rec709,
        ViewTransform::Pq,
    ];

    pub fn code(self) -> &'static str {
        match self {
            ViewTransform::Standard => "standard",
            ViewTransform::Filmic => "filmic",
            ViewTransform::Rec709 => "rec709",
            ViewTransform::Pq => "pq",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.code() == code)
    }

    pub fn label(self) -> &'static str {
        match self {
            ViewTransform::Standard => "Standard (sRGB)",
            ViewTransform::Filmic => "Filmic",
            ViewTransform::Rec709 => "Rec. 709 (BT.1886)",
            ViewTransform::Pq => "Rec. 2020 PQ (HDR10 preview)",
        }
    }

    /// The short word of the status bar.
    pub fn short(self) -> &'static str {
        match self {
            ViewTransform::Standard => "Standard",
            ViewTransform::Filmic => "Filmic",
            ViewTransform::Rec709 => "Rec.709",
            ViewTransform::Pq => "PQ",
        }
    }

    /// The pipeline constant of the GPU code (`VIEW` in view.wgsl).
    pub fn index(self) -> u32 {
        self as u32
    }

    /// The primaries of the display the transform is made for.
    pub fn display_space(self) -> WorkingSpace {
        match self {
            ViewTransform::Pq => WorkingSpace::Rec2020Linear,
            _ => WorkingSpace::SrgbLinear,
        }
    }
}

/// The view of a float document: transform, exposure and gamma.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewSettings {
    pub transform: ViewTransform,
    /// Stops: scene values are multiplied by 2^exposure first (-10..=10).
    pub exposure: f32,
    /// Display values are raised to 1/gamma last (0.2..=5, 1 = as the transform makes them).
    pub gamma: f32,
}

impl Default for ViewSettings {
    fn default() -> Self {
        Self {
            transform: ViewTransform::Standard,
            exposure: 0.0,
            gamma: 1.0,
        }
    }
}

pub const MIN_GAMMA: f32 = 0.2;
pub const MAX_GAMMA: f32 = 5.0;
pub const MAX_EXPOSURE: f32 = 10.0;

impl ViewSettings {
    /// Settings brought into range (odd files, agents).
    pub fn tamed(self) -> Self {
        let f = |v: f32, lo: f32, hi: f32, d: f32| if v.is_finite() { v.clamp(lo, hi) } else { d };
        Self {
            transform: self.transform,
            exposure: f(self.exposure, -MAX_EXPOSURE, MAX_EXPOSURE, 0.0),
            gamma: f(self.gamma, MIN_GAMMA, MAX_GAMMA, 1.0),
        }
    }
}

/// The scene settings of a document (kept in `ColorSetup::scene`; used by float documents).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SceneSetup {
    pub working: WorkingSpace,
    pub view: ViewSettings,
}

impl SceneSetup {
    /// What the renderers need: the transform, the matrix working -> display primaries, the
    /// exposure and gamma.
    pub fn view(&self) -> SceneView {
        let v = self.view.tamed();
        SceneView {
            transform: v.transform,
            matrix: convert_matrix(self.working, v.transform.display_space()),
            exposure: v.exposure,
            gamma: v.gamma,
        }
    }
}

/// A view transform made ready for drawing (see `SceneSetup::view`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SceneView {
    pub transform: ViewTransform,
    /// Working values -> linear values with the display's primaries.
    pub matrix: [[f32; 3]; 3],
    pub exposure: f32,
    pub gamma: f32,
}

// Settings are always brought into range (`ViewSettings::tamed`) and matrices are finite, so
// equality is total (needed by option structs that compare as `Eq`).
impl Eq for SceneView {}

impl Default for SceneView {
    fn default() -> Self {
        SceneSetup::default().view()
    }
}

impl SceneView {
    /// Whether this view shows the picture exactly as a document without scene settings does
    /// (sRGB curve, no matrix, no exposure, no gamma): the renderers then take their old path.
    pub fn is_plain(&self) -> bool {
        self.transform == ViewTransform::Standard
            && self.exposure == 0.0
            && self.gamma == 1.0
            && self.matrix == IDENTITY
    }

    /// The numbers the GPU reads: three matrix rows (w unused) and exposure, 1/gamma, 0, 0.
    pub fn uniform(&self) -> [[f32; 4]; 4] {
        let m = self.matrix;
        [
            [m[0][0], m[0][1], m[0][2], 0.0],
            [m[1][0], m[1][1], m[1][2], 0.0],
            [m[2][0], m[2][1], m[2][2], 0.0],
            [self.exposure, 1.0 / self.gamma, 0.0, 0.0],
        ]
    }

    /// Display values (0..=1, encoded) of a scene colour. `screen` = what the SDR screen shows
    /// (the PQ transform then gives its preview); otherwise what a display-referred file holds
    /// (for PQ the HDR10 signal). Mirrors `sv_encode` of view.wgsl.
    pub fn encode(&self, rgb: [f32; 3], screen: bool) -> [f32; 3] {
        let k = self.exposure.exp2();
        let v = apply(&self.matrix, [rgb[0] * k, rgb[1] * k, rgb[2] * k]);
        let e = match self.transform {
            ViewTransform::Standard => v.map(|c| srgb_oetf(c.clamp(0.0, 1.0))),
            ViewTransform::Filmic => v.map(filmic),
            ViewTransform::Rec709 => v.map(|c| c.clamp(0.0, 1.0).powf(1.0 / 2.4)),
            ViewTransform::Pq => {
                if screen {
                    pq_preview(v)
                } else {
                    v.map(|c| pq_oetf(c * (PQ_WHITE_NITS / 10000.0)))
                }
            }
        };
        let ig = 1.0 / self.gamma;
        e.map(|c| c.max(0.0).powf(ig))
    }

    /// `encode`d values turned back into the linear sRGB values that the sRGB encoders of the
    /// file writers make exactly those display values from (straight alpha kept).
    pub fn bake(&self, px: [f32; 4], screen: bool) -> [f32; 4] {
        let e = self.encode([px[0], px[1], px[2]], screen);
        [srgb_eotf(e[0]), srgb_eotf(e[1]), srgb_eotf(e[2]), px[3]]
    }
}

const IDENTITY: [[f32; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

/// The sRGB encoding (IEC 61966-2-1) of a value in 0..=1.
pub fn srgb_oetf(v: f32) -> f32 {
    if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

/// The sRGB decoding of a value in 0..=1.
pub fn srgb_eotf(e: f32) -> f32 {
    let e = e.clamp(0.0, 1.0);
    if e <= 0.040_45 {
        e / 12.92
    } else {
        ((e + 0.055) / 1.055).powf(2.4)
    }
}

/// Darkest and brightest scene value of the filmic curve, in stops around mid grey.
pub const FILMIC_LOW: f32 = -10.0;
pub const FILMIC_HIGH: f32 = 6.5;
/// Steepness of the toe and shoulder (a power; 1 = straight).
pub const FILMIC_CONTRAST: f32 = 1.4;

/// The own filmic curve: scene value -> display value (encoded, 0..=1). Mid grey 0.18 gives
/// the sRGB encoding of 0.18; 2^-10 x 0.18 and below are black, 2^6.5 x 0.18 and above white.
pub fn filmic(v: f32) -> f32 {
    let range = FILMIC_HIGH - FILMIC_LOW;
    let u = (((v.max(1e-10) / 0.18).log2() - FILMIC_LOW) / range).clamp(0.0, 1.0);
    let p = -FILMIC_LOW / range;
    let s = if u < p {
        p * (u / p).powf(FILMIC_CONTRAST)
    } else {
        1.0 - (1.0 - p) * ((1.0 - u) / (1.0 - p)).powf(FILMIC_CONTRAST)
    };
    // Lift so that the pivot lands on mid grey: p^g = srgb(0.18).
    let g = srgb_oetf(0.18).ln() / p.ln();
    s.max(0.0).powf(g)
}

/// Scene value 1.0 in nits in the PQ transform (ITU-R BT.2408 reference white).
pub const PQ_WHITE_NITS: f32 = 203.0;
/// The mastering peak of the PQ preview, nits.
pub const PQ_PEAK_NITS: f32 = 1000.0;

const PQ_M1: f32 = 2610.0 / 16384.0;
const PQ_M2: f32 = 2523.0 / 4096.0 * 128.0;
const PQ_C1: f32 = 3424.0 / 4096.0;
const PQ_C2: f32 = 2413.0 / 4096.0 * 32.0;
const PQ_C3: f32 = 2392.0 / 4096.0 * 32.0;

/// SMPTE ST 2084 inverse EOTF: luminance as a fraction of 10 000 nits -> signal 0..=1.
pub fn pq_oetf(y: f32) -> f32 {
    let p = y.clamp(0.0, 1.0).powf(PQ_M1);
    ((PQ_C1 + PQ_C2 * p) / (1.0 + PQ_C3 * p)).powf(PQ_M2)
}

/// SMPTE ST 2084 EOTF: signal 0..=1 -> luminance as a fraction of 10 000 nits.
pub fn pq_eotf(e: f32) -> f32 {
    let p = e.clamp(0.0, 1.0).powf(1.0 / PQ_M2);
    ((p - PQ_C1).max(0.0) / (PQ_C2 - PQ_C3 * p)).powf(1.0 / PQ_M1)
}

/// Rec. 2020 linear -> Rec. 709 linear (the constant the preview and view.wgsl use).
pub fn rec2020_to_709() -> [[f32; 3]; 3] {
    convert_matrix(WorkingSpace::Rec2020Linear, WorkingSpace::SrgbLinear)
}

/// The PQ preview on an SDR screen: Rec. 2020 scene values in nits (1.0 = 203), clipped at the
/// 1000-nit peak, encoded with PQ and quantised to 10 bits, decoded again, scaled so the peak is
/// screen white, back to Rec. 709 primaries and sRGB-encoded.
fn pq_preview(v: [f32; 3]) -> [f32; 3] {
    let l = v.map(|c| {
        let nits = (c * PQ_WHITE_NITS).clamp(0.0, PQ_PEAK_NITS);
        let e = (pq_oetf(nits / 10000.0) * 1023.0).round() / 1023.0;
        pq_eotf(e) * (10000.0 / PQ_PEAK_NITS)
    });
    apply(&rec2020_to_709(), l).map(|c| srgb_oetf(c.clamp(0.0, 1.0)))
}

impl ColorSetup {
    /// The view of a float document (`None` for the plain sRGB-linear / Standard setup).
    pub fn scene_view(&self) -> Option<SceneView> {
        let v = self.scene.view();
        (!v.is_plain()).then_some(v)
    }
}

impl Document {
    /// The scene settings that apply: those of the colour setup in a 32-bit float document,
    /// none in 8-bit and 16-bit ones (their values are display-referred).
    pub fn scene(&self) -> Option<SceneSetup> {
        self.is_float().then_some(self.colour().scene)
    }

    /// Sets the view (transform, exposure, gamma). Like the zoom, this is how the document is
    /// LOOKED AT: kept in the file but not an undo step and no change of the picture (the
    /// revision stays, so nothing is composited again).
    pub fn set_view_settings(&mut self, view: ViewSettings) {
        self.colour.scene.view = view.tamed();
    }

    /// The view transform the screen and display-referred exports use (`None` = the plain sRGB
    /// curve, as before scene settings existed).
    pub fn scene_view(&self) -> Option<SceneView> {
        if self.is_float() {
            self.colour().scene_view()
        } else {
            None
        }
    }
}

/// A float image's values carried from one working space to another (other depths unchanged:
/// their values are display-referred sRGB). Only tiles holding data are touched.
pub fn convert_image(img: &TiledImage, m: &[[f32; 3]; 3]) -> TiledImage {
    let mut out = img.clone();
    if !img.is_float() {
        return out;
    }
    let keys: Vec<_> = img.tiles().map(|(k, _)| k).collect();
    let t = crate::pixels::TILE_SIZE;
    for (tx, ty) in keys {
        for y in ty * t..((ty + 1) * t).min(img.height()) {
            for x in tx * t..((tx + 1) * t).min(img.width()) {
                let p = img.pixel_f32(x, y);
                let c = apply(m, [p[0], p[1], p[2]]);
                out.set_pixel_f32(x, y, [c[0], c[1], c[2], p[3]]);
            }
        }
    }
    out
}

/// Sets the working space of a float document, either keeping the numbers (they are read as the
/// new space: a picture that was in that space all along) or converting every float pixel layer
/// so the colours stay the same. One undo step.
pub struct SetWorkingSpace {
    space: WorkingSpace,
    convert: bool,
    old: Option<(ColorSetup, Vec<(LayerId, TiledImage)>)>,
}

impl SetWorkingSpace {
    pub fn new(space: WorkingSpace, convert: bool) -> Self {
        Self {
            space,
            convert,
            old: None,
        }
    }
}

impl Command for SetWorkingSpace {
    fn label(&self) -> &str {
        if self.convert {
            "Convert working space"
        } else {
            "Working space"
        }
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let before = doc.colour().clone();
        let mut swapped = Vec::new();
        if self.convert && doc.is_float() && before.scene.working != self.space {
            let m = convert_matrix(before.scene.working, self.space);
            for id in doc.walk() {
                let Some(img) = doc.pixels(id) else { continue };
                if !img.is_float() || img.tiles().next().is_none() {
                    continue;
                }
                let new = convert_image(img, &m);
                swapped.push((id, doc.replace_pixels(id, new)?));
            }
        }
        let mut setup = before.clone();
        setup.scene.working = self.space;
        doc.set_colour(setup);
        self.old = Some((before, swapped));
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        if let Some((mut setup, swapped)) = self.old.take() {
            for (id, img) in swapped {
                doc.replace_pixels(id, img)?;
            }
            // The view is not an undo step: it stays as it is now.
            setup.scene.view = doc.colour().scene.view;
            doc.set_colour(setup);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: &M3, b: &M3, tol: f64) {
        for i in 0..3 {
            for j in 0..3 {
                assert!(
                    (a[i][j] - b[i][j]).abs() < tol,
                    "{i},{j}: {} vs {}",
                    a[i][j],
                    b[i][j]
                );
            }
        }
    }

    #[test]
    fn rgb_to_xyz_matrices_match_the_published_ones() {
        // IEC 61966-2-1 (as tabulated with four-digit primaries).
        close(
            &WorkingSpace::SrgbLinear.to_xyz(),
            &[
                [0.4124564, 0.3575761, 0.1804375],
                [0.2126729, 0.7151522, 0.0721750],
                [0.0193339, 0.1191920, 0.9503041],
            ],
            // The tabulated matrix rounds the D65 white differently (Z 1.08883).
            3e-4,
        );
        // The AP1 -> XYZ matrix printed in the ACEScg specification.
        close(
            &WorkingSpace::AcesCg.to_xyz(),
            &[
                [0.6624541811, 0.1340042065, 0.1561876870],
                [0.2722287168, 0.6740817658, 0.0536895174],
                [-0.0055746495, 0.0040607335, 1.0103391003],
            ],
            1e-6,
        );
        // ITU-R BT.2020 (as printed in BT.2087).
        close(
            &WorkingSpace::Rec2020Linear.to_xyz(),
            &[
                [0.6369580, 0.1446169, 0.1688810],
                [0.2627002, 0.6779981, 0.0593017],
                [0.0, 0.0280727, 1.0609851],
            ],
            2e-6,
        );
    }

    #[test]
    fn conversions_follow_bt2087_and_round_trip() {
        // BT.2087 Rec. 709 -> Rec. 2020.
        close(
            &convert_matrix64(WorkingSpace::SrgbLinear, WorkingSpace::Rec2020Linear),
            &[
                [0.6274, 0.3293, 0.0433],
                [0.0691, 0.9195, 0.0114],
                [0.0164, 0.0880, 0.8956],
            ],
            1e-4,
        );
        for a in WorkingSpace::ALL {
            for b in WorkingSpace::ALL {
                let there = convert_matrix64(a, b);
                let back = convert_matrix64(b, a);
                close(
                    &mul_m(&back, &there),
                    &[[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    1e-9,
                );
                // White stays white (rows sum to 1).
                for row in there {
                    assert!((row.iter().sum::<f64>() - 1.0).abs() < 1e-9);
                }
            }
        }
    }

    #[test]
    fn curves_hit_their_anchor_points() {
        // Filmic: mid grey shows as sRGB mid grey, ends black and white, monotone.
        assert!((filmic(0.18) - srgb_oetf(0.18)).abs() < 1e-5);
        assert_eq!(filmic(0.0), 0.0);
        assert!((filmic(0.18 * 2f32.powf(FILMIC_HIGH)) - 1.0).abs() < 1e-6);
        assert!(filmic(4.0) < 1.0 && filmic(4.0) > srgb_oetf(1.0) * 0.8);
        let mut last = -1.0;
        for i in 0..2000 {
            let v = 1e-5 * 1.01f32.powi(i);
            let f = filmic(v);
            assert!(f >= last, "{v}");
            last = f;
        }
        // PQ: published anchor values (100 nits -> 0.5081, 1000 -> 0.7518, 10000 -> 1).
        assert!((pq_oetf(0.01) - 0.508_08).abs() < 1e-4);
        assert!((pq_oetf(0.1) - 0.751_83).abs() < 1e-4);
        assert!((pq_oetf(1.0) - 1.0).abs() < 1e-6);
        for e in [0.0, 0.1, 0.5, 0.75, 1.0] {
            assert!((pq_oetf(pq_eotf(e)) - e).abs() < 1e-4);
        }
        // BT.1886 and sRGB.
        let v = SceneView {
            transform: ViewTransform::Rec709,
            ..SceneView::default()
        };
        assert!((v.encode([0.5; 3], false)[0] - 0.5f32.powf(1.0 / 2.4)).abs() < 1e-6);
        assert!((srgb_eotf(srgb_oetf(0.3)) - 0.3).abs() < 1e-6);
    }

    #[test]
    fn the_default_view_is_plain_and_exposure_and_gamma_act() {
        let s = SceneSetup::default();
        assert!(s.view().is_plain());
        let mut c = ColorSetup::default();
        assert!(c.scene_view().is_none());
        c.scene.working = WorkingSpace::AcesCg;
        let v = c.scene_view().expect("a matrix");
        // AP1 white stays white through the matrix.
        let w = v.encode([1.0; 3], true);
        assert!(w.iter().all(|c| (c - 1.0).abs() < 1e-4), "{w:?}");
        let e = SceneView {
            exposure: 1.0,
            ..SceneView::default()
        };
        assert!((e.encode([0.25; 3], true)[0] - srgb_oetf(0.5)).abs() < 1e-6);
        let g = SceneView {
            gamma: 2.0,
            ..SceneView::default()
        };
        assert!((g.encode([0.25; 3], true)[0] - srgb_oetf(0.25).sqrt()).abs() < 1e-6);
        // Hostile settings are tamed.
        let t = ViewSettings {
            transform: ViewTransform::Filmic,
            exposure: f32::NAN,
            gamma: 0.0,
        }
        .tamed();
        assert_eq!((t.exposure, t.gamma), (0.0, MIN_GAMMA));
    }

    #[test]
    fn converting_the_working_space_keeps_colours_and_undoes() {
        let mut doc = Document::new(4, 4, 72.0);
        doc.set_depth(crate::Depth::F32);
        let id = doc
            .add_layer(None, "p", crate::LayerKind::Pixel)
            .expect("layer");
        doc.pixels_mut(id)
            .expect("pixels")
            .set_pixel_f32(1, 1, [0.8, 0.2, 0.1, 1.0]);
        let mut cmd = SetWorkingSpace::new(WorkingSpace::AcesCg, true);
        cmd.apply(&mut doc).expect("apply");
        assert_eq!(doc.colour().scene.working, WorkingSpace::AcesCg);
        let p = doc.pixels(id).expect("pixels").pixel_f32(1, 1);
        let back = apply(
            &convert_matrix(WorkingSpace::AcesCg, WorkingSpace::SrgbLinear),
            [p[0], p[1], p[2]],
        );
        assert!((back[0] - 0.8).abs() < 1e-4 && (back[2] - 0.1).abs() < 1e-4);
        assert!((p[0] - 0.8).abs() > 0.01, "the numbers changed");
        cmd.revert(&mut doc).expect("revert");
        assert_eq!(doc.colour().scene.working, WorkingSpace::SrgbLinear);
        assert_eq!(
            doc.pixels(id).expect("p").pixel_f32(1, 1),
            [0.8, 0.2, 0.1, 1.0]
        );
        // Reinterpreting keeps the numbers.
        let mut keep = SetWorkingSpace::new(WorkingSpace::Rec2020Linear, false);
        keep.apply(&mut doc).expect("apply");
        assert_eq!(
            doc.pixels(id).expect("p").pixel_f32(1, 1),
            [0.8, 0.2, 0.1, 1.0]
        );
    }
}
