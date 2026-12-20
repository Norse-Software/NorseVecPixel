//! The develop pipeline: decoded sensor data to a linear-light, linear-sRGB RGBA picture.
//!
//! Order of the stages (every one a pure function of its input):
//!
//! 1. white balance multipliers on the camera channels (from the as-shot neutral or a colour
//!    temperature and tint through the DNG colour model, `colour::CameraModel`);
//! 2. demosaic (`demosaic::malvar` or `bilinear`; previews use a half-size `superpixel`);
//! 3. the default crop of the file;
//! 4. highlight handling on the balanced camera values (clip, or clip-aware reconstruction);
//! 5. camera colour to the working space (linear sRGB or linear Rec. 2020, D50-adapted XYZ in
//!    between), exposure (plus the file's baseline exposure);
//! 6. orientation, vignetting correction, straightening and the user's crop;
//! 7. noise reduction (luminance: bilateral filter on the square root of luminance, which makes
//!    the photon noise roughly even; colour: Gaussian blur of the colour differences);
//! 8. shadows/highlights (global, luminance-based) and the tone curve (filmic: a curve in log
//!    exposure with power-law toe and shoulder, colour kept by scaling RGB by the luminance gain,
//!    out-of-range colours pulled towards grey);
//! 9. vibrance and saturation;
//! 10. sharpening (unsharp mask on the square root of luminance, with an edge mask);
//! 11. working space to linear sRGB (the document's colour space).

use crate::RawImage;
use crate::colour::{self, CameraModel, Mat3};
use crate::demosaic;
use crate::filters;
use crate::geometry::{self, Image};

/// How the white balance is chosen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WhiteBalance {
    /// The camera's as-shot white (AsShotNeutral or AsShotWhiteXY), else daylight.
    AsShot,
    /// A colour temperature in kelvin and a tint (positive = magenta).
    Temperature { temp: f64, tint: f64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Demosaic {
    Bilinear,
    /// Malvar-He-Cutler gradient-corrected linear interpolation.
    Malvar,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HighlightMode {
    /// Every channel is cut at the lowest clip level (blown areas turn neutral white).
    Clip,
    /// Clipped channels are raised towards the brightest channel of the pixel, so blown areas
    /// keep their brightness without a colour cast and can be brought back with exposure.
    Reconstruct,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToneMode {
    /// No tone curve: scene-linear values (may exceed 1; meant for 32-bit documents).
    Linear,
    /// Filmic-like S curve in log exposure, white point at `white_ev` above mid grey.
    Filmic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkingSpace {
    Srgb,
    Rec2020,
}

/// Every setting of the develop pipeline. `Settings::default()` is a neutral starting point.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub white_balance: WhiteBalance,
    pub demosaic: Demosaic,
    pub highlight_mode: HighlightMode,
    /// Exposure in EV, added to the file's baseline exposure.
    pub exposure: f32,
    /// Vignetting correction: EV added at the corners (positive brightens them).
    pub vignette: f32,
    /// Straightening angle in degrees (positive = counter-clockwise).
    pub straighten: f32,
    /// Extra quarter turns clockwise on top of the file's orientation (0..=3).
    pub turns: u8,
    /// User crop as fractions: left, top, right, bottom.
    pub crop: [f32; 4],
    /// Luminance noise reduction, 0..1.
    pub noise_luma: f32,
    /// Colour noise reduction, 0..1.
    pub noise_chroma: f32,
    pub tone: ToneMode,
    /// -1..1.
    pub contrast: f32,
    /// Filmic white point in EV above mid grey (1..8).
    pub white_ev: f32,
    /// -1..1 (positive brightens the darks).
    pub shadows: f32,
    /// -1..1 (negative darkens the brights).
    pub highlights: f32,
    /// -1..1.
    pub saturation: f32,
    /// -1..1.
    pub vibrance: f32,
    /// Unsharp mask amount 0..3.
    pub sharpen_amount: f32,
    /// Unsharp mask radius (Gaussian sigma) in pixels, 0.3..3.
    pub sharpen_radius: f32,
    /// 0..1: how much of the flat areas is left unsharpened.
    pub sharpen_masking: f32,
    pub working: WorkingSpace,
}

impl Settings {
    /// The starting settings for a file: a camera that lifts its shadows with a gain table
    /// (phone ProRAW) also lifts their noise, so noise reduction starts on and sharpening is
    /// gentler.
    pub fn for_raw(raw: &RawImage) -> Settings {
        let mut s = Settings::default();
        if raw.colour.gain_map.is_some() {
            s.noise_luma = 0.45;
            s.noise_chroma = 0.6;
            s.sharpen_amount = 0.3;
            s.sharpen_masking = 0.5;
        }
        s
    }
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            white_balance: WhiteBalance::AsShot,
            demosaic: Demosaic::Malvar,
            highlight_mode: HighlightMode::Reconstruct,
            exposure: 0.0,
            vignette: 0.0,
            straighten: 0.0,
            turns: 0,
            crop: [0.0, 0.0, 1.0, 1.0],
            noise_luma: 0.0,
            noise_chroma: 0.25,
            tone: ToneMode::Filmic,
            contrast: 0.0,
            white_ev: 4.0,
            shadows: 0.0,
            highlights: 0.0,
            saturation: 0.0,
            vibrance: 0.0,
            sharpen_amount: 0.5,
            sharpen_radius: 1.0,
            sharpen_masking: 0.3,
            working: WorkingSpace::Rec2020,
        }
    }
}

/// Names and limits of the numeric settings, for storage, the API and the UI.
pub const NUMBERS: &[(&str, f32, f32)] = &[
    ("exposure", -5.0, 5.0),
    ("vignette", -2.0, 2.0),
    ("straighten", -45.0, 45.0),
    ("noise_luma", 0.0, 1.0),
    ("noise_chroma", 0.0, 1.0),
    ("contrast", -1.0, 1.0),
    ("white_ev", 1.0, 8.0),
    ("shadows", -1.0, 1.0),
    ("highlights", -1.0, 1.0),
    ("saturation", -1.0, 1.0),
    ("vibrance", -1.0, 1.0),
    ("sharpen_amount", 0.0, 3.0),
    ("sharpen_radius", 0.3, 3.0),
    ("sharpen_masking", 0.0, 1.0),
];

impl Settings {
    fn number_mut(&mut self, name: &str) -> Option<&mut f32> {
        Some(match name {
            "exposure" => &mut self.exposure,
            "vignette" => &mut self.vignette,
            "straighten" => &mut self.straighten,
            "noise_luma" => &mut self.noise_luma,
            "noise_chroma" => &mut self.noise_chroma,
            "contrast" => &mut self.contrast,
            "white_ev" => &mut self.white_ev,
            "shadows" => &mut self.shadows,
            "highlights" => &mut self.highlights,
            "saturation" => &mut self.saturation,
            "vibrance" => &mut self.vibrance,
            "sharpen_amount" => &mut self.sharpen_amount,
            "sharpen_radius" => &mut self.sharpen_radius,
            "sharpen_masking" => &mut self.sharpen_masking,
            _ => return None,
        })
    }

    /// Puts every number into its range and repairs nonsense (NaN becomes the default).
    pub fn sanitized(mut self) -> Settings {
        let d = Settings::default();
        for &(name, lo, hi) in NUMBERS {
            let def = d.clone().number_mut(name).map_or(0.0, |v| *v);
            if let Some(v) = self.number_mut(name) {
                *v = if v.is_finite() { v.clamp(lo, hi) } else { def };
            }
        }
        self.turns %= 4;
        if let WhiteBalance::Temperature { temp, tint } = &mut self.white_balance {
            *temp = if temp.is_finite() {
                temp.clamp(colour::MIN_TEMP, colour::MAX_TEMP)
            } else {
                5500.0
            };
            *tint = if tint.is_finite() {
                tint.clamp(-150.0, 150.0)
            } else {
                0.0
            };
        }
        let mut c = self.crop.map(|v| {
            if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                0.0
            }
        });
        if c[2] - c[0] < 0.01 || c[3] - c[1] < 0.01 {
            c = [0.0, 0.0, 1.0, 1.0];
        }
        self.crop = c;
        self
    }

    /// The settings as name/number pairs (enumerations as small integers).
    pub fn to_pairs(&self) -> Vec<(String, f64)> {
        let mut out = Vec::new();
        let mut s = self.clone();
        for &(name, _, _) in NUMBERS {
            if let Some(v) = s.number_mut(name) {
                out.push((name.to_string(), f64::from(*v)));
            }
        }
        match self.white_balance {
            WhiteBalance::AsShot => out.push(("wb_as_shot".into(), 1.0)),
            WhiteBalance::Temperature { temp, tint } => {
                out.push(("wb_as_shot".into(), 0.0));
                out.push(("temperature".into(), temp));
                out.push(("tint".into(), tint));
            }
        }
        out.push((
            "demosaic".into(),
            f64::from(u8::from(self.demosaic == Demosaic::Malvar)),
        ));
        out.push((
            "reconstruct".into(),
            f64::from(u8::from(self.highlight_mode == HighlightMode::Reconstruct)),
        ));
        out.push((
            "filmic".into(),
            f64::from(u8::from(self.tone == ToneMode::Filmic)),
        ));
        out.push((
            "rec2020".into(),
            f64::from(u8::from(self.working == WorkingSpace::Rec2020)),
        ));
        out.push(("turns".into(), f64::from(self.turns)));
        for (k, name) in ["crop_left", "crop_top", "crop_right", "crop_bottom"]
            .iter()
            .enumerate()
        {
            out.push(((*name).into(), f64::from(self.crop[k])));
        }
        out
    }

    /// Settings from name/number pairs; missing names keep their defaults, unknown ones are
    /// ignored, everything is sanitised.
    pub fn from_pairs(pairs: &[(String, f64)]) -> Settings {
        let mut s = Settings::default();
        let get = |n: &str| pairs.iter().find(|(k, _)| k == n).map(|(_, v)| *v);
        for (k, v) in pairs {
            if let Some(slot) = s.number_mut(k) {
                *slot = *v as f32;
            }
        }
        if get("wb_as_shot") == Some(0.0)
            || (get("wb_as_shot").is_none() && get("temperature").is_some())
        {
            s.white_balance = WhiteBalance::Temperature {
                temp: get("temperature").unwrap_or(5500.0),
                tint: get("tint").unwrap_or(0.0),
            };
        }
        let flag = |n: &str, def: bool| get(n).map_or(def, |v| v >= 0.5);
        s.demosaic = if flag("demosaic", true) {
            Demosaic::Malvar
        } else {
            Demosaic::Bilinear
        };
        s.highlight_mode = if flag("reconstruct", true) {
            HighlightMode::Reconstruct
        } else {
            HighlightMode::Clip
        };
        s.tone = if flag("filmic", true) {
            ToneMode::Filmic
        } else {
            ToneMode::Linear
        };
        s.working = if flag("rec2020", true) {
            WorkingSpace::Rec2020
        } else {
            WorkingSpace::Srgb
        };
        s.turns = get("turns")
            .filter(|v| v.is_finite())
            .map_or(0, |v| (v.round().rem_euclid(4.0)) as u8);
        for (k, name) in ["crop_left", "crop_top", "crop_right", "crop_bottom"]
            .iter()
            .enumerate()
        {
            if let Some(v) = get(name) {
                s.crop[k] = v as f32;
            }
        }
        s.sanitized()
    }
}

/// A developed picture: linear-light, linear sRGB, RGBA (alpha 1), f32.
#[derive(Clone, Debug, PartialEq)]
pub struct Developed {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<f32>,
}

/// Develops a decoded file at full resolution.
pub fn develop(raw: &RawImage, s: &Settings) -> Developed {
    Developer::new(raw.clone()).develop(s)
}

/// A shared decoded file (decoded files are big; threads share one copy).
pub type SharedRaw = std::sync::Arc<RawImage>;

/// Keeps a decoded file and a reduced copy for quick previews.
pub struct Developer {
    raw: SharedRaw,
    model: CameraModel,
    /// Unbalanced camera RGB, default crop applied, reduced; with its scale against full size.
    preview_base: Option<(Image, f32, usize)>,
}

impl Developer {
    pub fn new(raw: RawImage) -> Developer {
        Developer::shared(std::sync::Arc::new(raw))
    }

    /// A developer over a shared decoded file.
    pub fn shared(raw: SharedRaw) -> Developer {
        let model = CameraModel::new(&raw.colour);
        Developer {
            raw,
            model,
            preview_base: None,
        }
    }

    pub fn raw(&self) -> &RawImage {
        &self.raw
    }

    /// The shared decoded file (for a full develop on another thread).
    pub fn shared_raw(&self) -> SharedRaw {
        self.raw.clone()
    }

    /// True when the file had no colour matrix (camera values are then treated as sRGB).
    pub fn colour_assumed(&self) -> bool {
        self.model.assumed
    }

    /// The camera neutral the settings ask for.
    fn neutral(&self, wb: WhiteBalance) -> [f64; 3] {
        match wb {
            WhiteBalance::AsShot => {
                if let Some(n) = self.raw.colour.as_shot_neutral {
                    n
                } else if let Some(xy) = self.raw.colour.as_shot_white_xy {
                    self.model.xy_to_neutral(xy)
                } else {
                    self.model
                        .xy_to_neutral(colour::temp_tint_to_xy(5500.0, 0.0))
                }
            }
            WhiteBalance::Temperature { temp, tint } => self
                .model
                .xy_to_neutral(colour::temp_tint_to_xy(temp, tint)),
        }
    }

    /// The colour temperature and tint of the as-shot white balance.
    pub fn as_shot_temp_tint(&self) -> (f64, f64) {
        let b = self.model.balance(self.neutral(WhiteBalance::AsShot));
        colour::xy_to_temp_tint(b.white_xy)
    }

    /// The full-resolution develop.
    pub fn develop(&self, s: &Settings) -> Developed {
        let s = s.clone().sanitized();
        let bal = self.model.balance(self.neutral(s.white_balance));
        let r = &self.raw;
        let mul = bal.multipliers.map(|v| v as f32);
        let rgb = match r.cfa {
            Some(cfa) => {
                let mut m = r.data.clone();
                let w = r.width;
                crate::par::rows(&mut m, w, |y, row| {
                    for (x, v) in row.iter_mut().enumerate() {
                        *v *= mul[cfa.colour(x, y)];
                    }
                });
                let out = match s.demosaic {
                    Demosaic::Malvar => demosaic::malvar(&m, r.width, r.height, &cfa),
                    Demosaic::Bilinear => demosaic::bilinear(&m, r.width, r.height, &cfa),
                };
                Image::new(r.width, r.height, 3, out)
            }
            None => {
                let mut d = r.data.clone();
                balance_rgb(&mut d, mul);
                Image::new(r.width, r.height, 3, d)
            }
        };
        let [cx, cy, cw, ch] = r.crop;
        let rgb = geometry::crop(&rgb, cx, cy, cx + cw, cy + ch);
        finish(rgb, &bal, mul, &s, r, 1.0)
    }

    /// A develop reduced so its longest side is about `max_side` pixels (at least half size).
    pub fn preview(&mut self, s: &Settings, max_side: usize) -> Developed {
        let s = s.clone().sanitized();
        if self.preview_base.as_ref().is_none_or(|b| b.2 != max_side) {
            self.preview_base = Some(self.make_base(max_side));
        }
        let Some((base, scale, _)) = &self.preview_base else {
            return Developed {
                width: 0,
                height: 0,
                rgba: Vec::new(),
            };
        };
        let bal = self.model.balance(self.neutral(s.white_balance));
        let mul = bal.multipliers.map(|v| v as f32);
        let mut img = base.clone();
        balance_rgb(&mut img.data, mul);
        finish(img, &bal, mul, &s, &self.raw, *scale)
    }

    fn make_base(&self, max_side: usize) -> (Image, f32, usize) {
        let r = &self.raw;
        let [cx, cy, cw, ch] = r.crop;
        let (img, half) = match r.cfa {
            Some(cfa) => {
                let (d, w, h) = demosaic::superpixel(&r.data, r.width, r.height, &cfa);
                (Image::new(w, h, 3, d), 2)
            }
            None => (Image::new(r.width, r.height, 3, r.data.clone()), 1),
        };
        let img = geometry::crop(
            &img,
            cx / half,
            cy / half,
            (cx + cw) / half,
            (cy + ch) / half,
        );
        let longest = img.width.max(img.height);
        let f = longest.div_ceil(max_side.max(16)).max(1);
        let (d, w, h) = filters::reduce(&img.data, img.width, img.height, 3, f);
        let scale = w as f32 / cw.max(1) as f32;
        (Image::new(w, h, 3, d), scale, max_side)
    }
}

fn balance_rgb(d: &mut [f32], mul: [f32; 3]) {
    for px in d.as_chunks_mut::<3>().0.iter_mut() {
        for c in 0..3 {
            px[c] *= mul[c];
        }
    }
}

/// Multiplies every pixel by the gain the map gives for its place and brightness.
fn apply_gain_map(img: &mut Image, map: &crate::GainMap, baseline_ev: f64) {
    // The table is indexed by the brightness the pixel has after the baseline exposure.
    let sc = 2f32.powf(baseline_ev as f32);
    let (w, h) = (img.width.max(1), img.height.max(1));
    for (i, px) in img.data.as_chunks_mut::<3>().0.iter_mut().enumerate() {
        let fx = ((i % w) as f64 + 0.5) / w as f64;
        let fy = ((i / w) as f64 + 0.5) / h as f64;
        let g = map.gain(fx, fy, [px[0] * sc, px[1] * sc, px[2] * sc]);
        for c in px.iter_mut() {
            *c *= g;
        }
    }
}

/// The working space from XYZ (D50), its luminance row, and its matrix to linear sRGB.
fn working_matrices(ws: WorkingSpace) -> (Mat3, [f32; 3], Mat3) {
    let to_xyz = match ws {
        WorkingSpace::Srgb => colour::srgb_to_xyz_d50(),
        WorkingSpace::Rec2020 => colour::rec2020_to_xyz_d50(),
    };
    let from_xyz = colour::invert(&to_xyz).unwrap_or(colour::IDENTITY);
    let lum = [to_xyz[3] as f32, to_xyz[4] as f32, to_xyz[5] as f32];
    let srgb_from_xyz = colour::invert(&colour::srgb_to_xyz_d50()).unwrap_or(colour::IDENTITY);
    (from_xyz, lum, colour::mul(&srgb_from_xyz, &to_xyz))
}

/// Stages 4..11 on balanced camera RGB (default crop already applied). `scale` = size of this
/// image against full resolution, for radii.
fn finish(
    mut img: Image,
    bal: &colour::Balance,
    mul: [f32; 3],
    s: &Settings,
    raw: &RawImage,
    scale: f32,
) -> Developed {
    // 4. Highlights.
    highlights(&mut img.data, mul, s.highlight_mode);
    // 4b. The camera's own local tone map (phone cameras), before the exposure it was made for.
    if let Some(map) = &raw.colour.gain_map {
        apply_gain_map(&mut img, map, raw.colour.baseline_exposure);
    }
    // 5. Colour and exposure.
    let (from_xyz, lum, to_srgb) = working_matrices(s.working);
    let m = colour::mul(&from_xyz, &bal.to_xyz);
    let gain = 2f64.powf(f64::from(s.exposure) + raw.colour.baseline_exposure);
    let m: [f32; 9] = colour::scale(&m, gain).map(|v| v as f32);
    apply_matrix(&mut img.data, &m);
    // 6. Geometry and vignetting.
    let orientation = combine_orientation(raw.orientation, s.turns);
    img = geometry::orient(&img, orientation);
    if s.vignette.abs() > 1e-4 {
        vignette(&mut img, s.vignette);
    }
    img = geometry::straighten(&img, s.straighten);
    img = geometry::crop_fraction(&img, s.crop);
    // 7. Noise reduction.
    noise_reduction(&mut img, lum, s.noise_luma, s.noise_chroma, scale);
    // 8. Shadows/highlights and tone.
    tone(&mut img.data, lum, s);
    // 9. Vibrance and saturation.
    saturation(&mut img.data, lum, s.saturation, s.vibrance);
    // 10. Sharpening.
    sharpen(
        &mut img,
        lum,
        s.sharpen_amount,
        s.sharpen_radius * scale,
        s.sharpen_masking,
    );
    // 11. To linear sRGB.
    let to_srgb: [f32; 9] = to_srgb.map(|v| v as f32);
    let clip_top = s.tone == ToneMode::Filmic;
    let mut rgba = vec![1f32; img.width * img.height * 4];
    for (o, px) in rgba
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(img.data.as_chunks::<3>().0.iter())
    {
        for c in 0..3 {
            let v =
                to_srgb[c * 3] * px[0] + to_srgb[c * 3 + 1] * px[1] + to_srgb[c * 3 + 2] * px[2];
            o[c] = if clip_top {
                v.clamp(0.0, 1.0)
            } else {
                v.max(0.0)
            };
        }
    }
    Developed {
        width: img.width,
        height: img.height,
        rgba,
    }
}

/// The file orientation followed by `turns` clockwise quarter turns, as one EXIF orientation.
pub fn combine_orientation(file: u8, turns: u8) -> u8 {
    // Each orientation as (mirror first?, clockwise quarter turns after).
    let parts = |o: u8| -> (bool, u8) {
        match o {
            2 => (true, 0),
            3 => (false, 2),
            4 => (true, 2),
            5 => (true, 3),
            6 => (false, 1),
            7 => (true, 1),
            8 => (false, 3),
            _ => (false, 0),
        }
    };
    let (mirror, t) = parts(file);
    let t = (t + turns) % 4;
    match (mirror, t) {
        (false, 0) => 1,
        (false, 1) => 6,
        (false, 2) => 3,
        (false, _) => 8,
        (true, 0) => 2,
        (true, 1) => 7,
        (true, 2) => 4,
        (true, _) => 5,
    }
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Stage 4. `mul` are the white-balance multipliers: channel c clips at `mul[c]`.
fn highlights(d: &mut [f32], mul: [f32; 3], mode: HighlightMode) {
    match mode {
        HighlightMode::Clip => {
            for v in d.iter_mut() {
                *v = v.min(1.0);
            }
        }
        HighlightMode::Reconstruct => {
            for px in d.as_chunks_mut::<3>().0.iter_mut() {
                let brightest = px[0].max(px[1]).max(px[2]);
                let mut out = [px[0], px[1], px[2]];
                for c in 0..3 {
                    // How clipped this channel is: 0 below 90 % of its clip level, 1 at it.
                    let w = smoothstep(0.9 * mul[c], mul[c], px[c]);
                    out[c] = px[c] + w * (brightest - px[c]).max(0.0);
                }
                px.copy_from_slice(&out);
            }
        }
    }
}

fn apply_matrix(d: &mut [f32], m: &[f32; 9]) {
    let n = d.len();
    crate::par::rows(d, 3 * 1024.min(n / 3).max(1), |_, chunk| {
        for px in chunk.as_chunks_mut::<3>().0.iter_mut() {
            let (r, g, b) = (px[0], px[1], px[2]);
            px[0] = m[0] * r + m[1] * g + m[2] * b;
            px[1] = m[3] * r + m[4] * g + m[5] * b;
            px[2] = m[6] * r + m[7] * g + m[8] * b;
        }
    });
}

fn vignette(img: &mut Image, ev: f32) {
    let (w, h) = (img.width as f32, img.height as f32);
    let half_diag2 = (w * w + h * h) / 4.0;
    let width = img.width;
    crate::par::rows(&mut img.data, width * 3, |y, row| {
        let dy = y as f32 + 0.5 - h / 2.0;
        for x in 0..width {
            let dx = x as f32 + 0.5 - w / 2.0;
            let r2 = (dx * dx + dy * dy) / half_diag2;
            let g = (ev * r2).exp2();
            for v in &mut row[x * 3..x * 3 + 3] {
                *v *= g;
            }
        }
    });
}

fn luminance(d: &[f32], lum: [f32; 3]) -> Vec<f32> {
    d.as_chunks::<3>()
        .0
        .iter()
        .map(|p| lum[0] * p[0] + lum[1] * p[1] + lum[2] * p[2])
        .collect()
}

/// Stage 7. `scale` shrinks the radii for reduced previews.
fn noise_reduction(img: &mut Image, lum: [f32; 3], luma: f32, chroma: f32, scale: f32) {
    let (w, h) = (img.width, img.height);
    if luma > 0.0 {
        let y = luminance(&img.data, lum);
        let root: Vec<f32> = y.iter().map(|v| v.max(0.0).sqrt()).collect();
        let sigma_s = (1.0 + 1.5 * luma) * scale.max(0.25);
        let sigma_r = 0.004 + 0.05 * luma;
        let f = filters::bilateral(&root, w, h, sigma_s, sigma_r);
        for (i, px) in img.data.as_chunks_mut::<3>().0.iter_mut().enumerate() {
            let delta = f[i] * f[i] - y[i].max(0.0);
            for v in px.iter_mut() {
                *v += delta;
            }
        }
    }
    if chroma > 0.0 {
        let sigma = 6.0 * chroma * scale;
        if sigma > 0.3 {
            let y = luminance(&img.data, lum);
            let c1: Vec<f32> = img
                .data
                .as_chunks::<3>()
                .0
                .iter()
                .zip(&y)
                .map(|(p, l)| p[0] - l)
                .collect();
            let c2: Vec<f32> = img
                .data
                .as_chunks::<3>()
                .0
                .iter()
                .zip(&y)
                .map(|(p, l)| p[2] - l)
                .collect();
            let c1 = filters::gaussian_blur(&c1, w, h, sigma);
            let c2 = filters::gaussian_blur(&c2, w, h, sigma);
            for (i, px) in img.data.as_chunks_mut::<3>().0.iter_mut().enumerate() {
                let r = y[i] + c1[i];
                let b = y[i] + c2[i];
                let g = (y[i] - lum[0] * r - lum[2] * b) / lum[1].max(1e-6);
                px[0] = r;
                px[1] = g;
                px[2] = b;
            }
        }
    }
}

/// The filmic curve on a scene-linear luminance (mid grey 0.18): display value 0..1, still
/// encoded (sRGB-like). `white_ev` and `black_ev` set the range in EV around grey; `slope` is
/// the steepness at grey. Toe and shoulder are power laws through (0, 0), grey and (1, 1).
pub fn filmic(y: f32, white_ev: f32, contrast: f32) -> f32 {
    const BLACK_EV: f32 = -8.0;
    const GREY_OUT: f32 = 0.4614; // sRGB encoding of 0.18
    let ev = (y.max(1e-9) / 0.18).log2();
    let range = white_ev - BLACK_EV;
    let l = ((ev - BLACK_EV) / range).clamp(0.0, 1.0);
    let lg = -BLACK_EV / range;
    let slope = 1.8 * contrast.clamp(-1.0, 1.0).exp2();
    let a = (slope * lg / GREY_OUT).max(1.0);
    let b = (slope * (1.0 - lg) / (1.0 - GREY_OUT)).max(1.0);
    if l <= lg {
        GREY_OUT * (l / lg).powf(a)
    } else {
        1.0 - (1.0 - GREY_OUT) * ((1.0 - l) / (1.0 - lg)).powf(b)
    }
}

/// Stage 8.
fn tone(d: &mut [f32], lum: [f32; 3], s: &Settings) {
    let n = d.len();
    let chunk = 3 * 1024.min(n / 3).max(1);
    let (shadows, highs, contrast, white) = (s.shadows, s.highlights, s.contrast, s.white_ev);
    let filmic_mode = s.tone == ToneMode::Filmic;
    crate::par::rows(d, chunk, |_, part| {
        for px in part.as_chunks_mut::<3>().0.iter_mut() {
            let y = lum[0] * px[0] + lum[1] * px[1] + lum[2] * px[2];
            if y <= 1e-9 {
                px.fill(0.0);
                continue;
            }
            let ev = (y / 0.18).log2();
            // Shadows/highlights: a luminance gain in EV, weighted towards darks or brights.
            let gain_ev = 1.5
                * (shadows * (1.0 - smoothstep(-5.0, 0.0, ev)) + highs * smoothstep(0.0, 2.5, ev));
            let y1 = y * gain_ev.exp2();
            let y2 = if filmic_mode {
                colour::srgb_decode(filmic(y1, white, contrast))
            } else {
                // Contrast as a power around mid grey.
                0.18 * (y1 / 0.18).powf((1.0 + 0.5 * contrast).max(0.1))
            };
            let k = y2 / y;
            let mut out = [px[0] * k, px[1] * k, px[2] * k];
            if filmic_mode {
                // Colours that would leave 0..1 are pulled towards their grey (same luminance).
                let hi = out[0].max(out[1]).max(out[2]);
                let lo = out[0].min(out[1]).min(out[2]);
                let mut t: f32 = 0.0;
                if hi > 1.0 && hi - y2 > 1e-9 {
                    t = t.max((hi - 1.0) / (hi - y2));
                }
                if lo < 0.0 && y2 - lo > 1e-9 {
                    t = t.max(-lo / (y2 - lo));
                }
                let t = t.clamp(0.0, 1.0);
                for v in &mut out {
                    *v += (y2 - *v) * t;
                }
            }
            px.copy_from_slice(&out);
        }
    });
}

/// Stage 9.
fn saturation(d: &mut [f32], lum: [f32; 3], sat: f32, vib: f32) {
    if sat.abs() < 1e-4 && vib.abs() < 1e-4 {
        return;
    }
    for px in d.as_chunks_mut::<3>().0.iter_mut() {
        let y = lum[0] * px[0] + lum[1] * px[1] + lum[2] * px[2];
        let hi = px[0].max(px[1]).max(px[2]);
        let lo = px[0].min(px[1]).min(px[2]);
        let current = if hi > 1e-6 {
            ((hi - lo) / hi).clamp(0.0, 1.0)
        } else {
            0.0
        };
        // Vibrance boosts dull colours more than saturated ones.
        let k = (1.0 + sat) * (1.0 + vib * (1.0 - current));
        for v in px.iter_mut() {
            *v = (y + (*v - y) * k).max(0.0);
        }
    }
}

/// Stage 10.
fn sharpen(img: &mut Image, lum: [f32; 3], amount: f32, sigma: f32, masking: f32) {
    if amount <= 0.0 || sigma < 0.2 {
        return;
    }
    let (w, h) = (img.width, img.height);
    let y = luminance(&img.data, lum);
    let p: Vec<f32> = y.iter().map(|v| v.max(0.0).sqrt()).collect();
    let b = filters::gaussian_blur(&p, w, h, sigma);
    for yy in 0..h {
        for x in 0..w {
            let i = yy * w + x;
            let weight = if masking > 0.0 {
                // Edge strength of the blurred picture: flat areas are left alone.
                let gx = b[yy * w + (x + 1).min(w - 1)] - b[yy * w + x.saturating_sub(1)];
                let gy = b[(yy + 1).min(h - 1) * w + x] - b[yy.saturating_sub(1) * w + x];
                let g = (gx * gx + gy * gy).sqrt();
                let t = 0.04 * masking;
                smoothstep(0.5 * t, t, g)
            } else {
                1.0
            };
            let sharp = (p[i] + amount * (p[i] - b[i]) * weight).max(0.0);
            let y_new = sharp * sharp;
            let px = &mut img.data[i * 3..i * 3 + 3];
            if y[i] > 1e-6 {
                let k = y_new / y[i];
                for v in px.iter_mut() {
                    *v *= k;
                }
            } else {
                for v in px.iter_mut() {
                    *v += y_new;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_filmic_curve_passes_its_anchors_and_rises() {
        for &c in &[-1.0, 0.0, 1.0] {
            for &w in &[2.5, 4.0, 7.0] {
                assert!((filmic(0.18, w, c) - 0.4614).abs() < 1e-4);
                assert!(filmic(1e-6, w, c) < 0.01);
                assert!(filmic(0.18 * w.exp2() * 1.01, w, c) > 0.999);
                let mut last = -1.0;
                for k in 0..200 {
                    let y = 1e-4 * (1.08f32).powi(k);
                    let v = filmic(y, w, c);
                    assert!(v >= last - 1e-6, "not rising at {y}");
                    last = v;
                }
            }
        }
        // More contrast makes the darks darker and the brights brighter.
        assert!(filmic(0.05, 4.0, 1.0) < filmic(0.05, 4.0, 0.0));
        assert!(filmic(0.6, 4.0, 1.0) > filmic(0.6, 4.0, 0.0));
    }

    #[test]
    fn settings_survive_pairs_and_are_sanitised() {
        let s = Settings {
            white_balance: WhiteBalance::Temperature {
                temp: 3200.0,
                tint: 12.0,
            },
            demosaic: Demosaic::Bilinear,
            highlight_mode: HighlightMode::Clip,
            exposure: 1.25,
            turns: 3,
            crop: [0.1, 0.2, 0.9, 0.8],
            tone: ToneMode::Linear,
            working: WorkingSpace::Srgb,
            ..Settings::default()
        };
        assert_eq!(Settings::from_pairs(&s.to_pairs()), s);
        let bad = Settings::from_pairs(&[
            ("exposure".into(), f64::NAN),
            ("contrast".into(), 50.0),
            ("crop_left".into(), 0.9),
            ("crop_right".into(), 0.1),
            ("temperature".into(), 1e9),
        ]);
        assert_eq!(bad.exposure, 0.0);
        assert_eq!(bad.contrast, 1.0);
        assert_eq!(bad.crop, [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(
            bad.white_balance,
            WhiteBalance::Temperature {
                temp: colour::MAX_TEMP,
                tint: 0.0
            }
        );
    }

    #[test]
    fn orientations_combine_with_turns() {
        assert_eq!(combine_orientation(1, 1), 6);
        assert_eq!(combine_orientation(6, 1), 3);
        assert_eq!(combine_orientation(8, 1), 1);
        assert_eq!(combine_orientation(2, 0), 2);
        // Check by doing it: orient(file) then turn == orient(combined).
        let img = Image::new(3, 2, 1, (0..6).map(|v| v as f32).collect());
        for file in 1..=8u8 {
            for turns in 0..4u8 {
                let mut a = geometry::orient(&img, file);
                for _ in 0..turns {
                    a = geometry::orient(&a, 6);
                }
                assert_eq!(
                    a,
                    geometry::orient(&img, combine_orientation(file, turns)),
                    "{file} {turns}"
                );
            }
        }
    }

    #[test]
    fn reconstruction_turns_a_clipped_channel_neutral_and_clip_cuts() {
        let mul = [2.0, 1.0, 1.5];
        // Blue clipped (at its level 1.5) while red (1.8, below its level 2.0) is brighter:
        // blue rises to red; red and green are not near their clip levels and stay.
        let mut d = vec![1.8, 0.5, 1.5];
        highlights(&mut d, mul, HighlightMode::Reconstruct);
        assert!((d[2] - 1.8).abs() < 1e-6 && (d[0] - 1.8).abs() < 1e-6);
        let mut d = vec![0.3, 0.2, 0.1];
        highlights(&mut d, mul, HighlightMode::Reconstruct);
        assert_eq!(d, vec![0.3, 0.2, 0.1]);
        let mut d = vec![1.8, 0.5, 1.5];
        highlights(&mut d, mul, HighlightMode::Clip);
        assert_eq!(d, vec![1.0, 0.5, 1.0]);
    }
}

#[cfg(test)]
mod start_settings_tests {
    use super::*;

    #[test]
    fn a_file_with_a_gain_map_starts_with_noise_reduction() {
        let mut raw = RawImage::test_pattern(8, 8);
        assert_eq!(Settings::for_raw(&raw), Settings::default());
        raw.colour.gain_map = Some(std::sync::Arc::new(crate::GainMap {
            points_v: 1,
            points_h: 1,
            spacing: [1.0; 2],
            origin: [0.0; 2],
            table: 2,
            weights: [0.0; 5],
            gains: vec![1.0; 2],
        }));
        let s = Settings::for_raw(&raw);
        assert!(s.noise_luma > 0.0 && s.sharpen_amount < Settings::default().sharpen_amount);
    }
}
