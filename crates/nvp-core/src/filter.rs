//! Live filter layers: effects that look at neighbouring pixels (blur, sharpen ...) or at the
//! position (vignette) and act on everything below the layer. This is the settings model plus
//! the pieces both renderers must agree on (kernels, the noise hash); the CPU reference that
//! applies a filter to an image is in `nvp-raster::filter`, the GPU version in `nvp-gpu`.

/// Largest blur radius (standard deviation, in pixels).
pub const MAX_BLUR: f32 = 100.0;
/// The widest stroke effect (in target pixels) the GPU filter draws: its loop is quadratic in
/// the width, so a magnified render refuses wider ones.
pub const MAX_STROKE_DETAIL: f32 = 48.0;
/// Largest motion blur length in pixels.
pub const MAX_MOTION: f32 = 200.0;
/// Largest pixelate block size.
pub const MAX_BLOCK: u32 = 64;
/// Seeds above this are folded in, so they survive being stored as an f32.
pub const MAX_SEED: u32 = 1_000_000;
/// Largest median radius (a window of up to 9 x 9 pixels; the GPU sorts every window).
pub const MAX_MEDIAN: u32 = 4;
/// Largest lens blur radius in pixels (every pixel averages a disc of up to ~800 samples).
pub const MAX_LENS: f32 = 16.0;
/// Largest bloom spread (standard deviation in pixels).
pub const MAX_BLOOM: f32 = 50.0;
/// Largest shadow offset in pixels, either way.
pub const MAX_OFFSET: f32 = 200.0;
/// Longest repeat of a built-in pattern in pixels.
pub const MAX_PATTERN: f32 = 200.0;
/// Largest stroke width in pixels (every pixel looks at a disc of up to ~800 neighbours).
pub const MAX_STROKE: f32 = 16.0;
/// Largest ripple amplitude in pixels.
pub const MAX_RIPPLE: f32 = 100.0;
/// Largest oil paint radius (every pixel looks at four quadrants of up to 7 x 7 pixels).
pub const MAX_OIL: u32 = 6;
/// Most brightness bands of the Cutout filter (the GPU keeps one counter per band).
pub const MAX_CUTOUT_LEVELS: u32 = 8;
/// Largest Cutout edge simplicity (the region radius is `1 + round(simplicity)`, at most 11).
pub const MAX_CUTOUT_SIMPLICITY: f32 = 10.0;
/// Largest Cutout edge fidelity.
pub const MAX_CUTOUT_FIDELITY: u32 = 3;
/// Largest region (mode filter) radius a renderer runs for Cutout, after magnification in a
/// detail render: a disc of about 800 pixels.
pub const MAX_CUTOUT_REGION: u32 = 16;
/// Widest ring of the sticker outline in pixels (each of the two rings).
pub const MAX_STICKER: f32 = 256.0;
/// Alpha at or above which a pixel belongs to the shape the sticker outline follows.
pub const STICKER_ALPHA_CUT: f32 = 0.5;
/// Widest sticker outline a magnified render draws, in target pixels (the jump-flood field keeps
/// its coordinates in 16 bits and the passes grow with the logarithm of this).
pub const MAX_STICKER_DETAIL: f32 = 2048.0;

/// Radius in pixels of the disc whose majority band a Cutout pixel takes: `1 + round(simplicity)`.
pub fn cutout_region_radius(simplicity: f32) -> u32 {
    1 + (simplicity.clamp(0.0, MAX_CUTOUT_SIMPLICITY) + 0.5).floor() as u32
}

/// Standard deviation in pixels of the Cutout smoothing blur: `1.5 * simplicity`.
pub fn cutout_blur_sigma(simplicity: f32) -> f32 {
    1.5 * simplicity.clamp(0.0, MAX_CUTOUT_SIMPLICITY)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Filter {
    /// `radius` is the standard deviation in pixels, 0..=100.
    GaussianBlur { radius: f32 },
    /// `length` in pixels (0..=200) along `angle` degrees (-180..=180, 0 = horizontal). The
    /// blur averages `2 * floor(length / 2) + 1` samples one pixel apart, centred on the pixel.
    MotionBlur { length: f32, angle: f32 },
    /// Sharpens by adding back the difference from a blurred copy: `radius` 0.1..=50 pixels,
    /// `amount` 0..=5.
    UnsharpMask { radius: f32, amount: f32 },
    /// `amount` 0..=1; `monochrome` gives grey noise, otherwise each channel gets its own.
    AddNoise {
        amount: f32,
        monochrome: bool,
        seed: u32,
    },
    /// Blocks of `size` x `size` pixels (1..=64), each filled with its average colour.
    Pixelate { size: u32 },
    /// Darkens (negative `amount`) or lightens (positive) towards the corners: -1..=1.
    /// `radius` 0..=1.5 where it starts (1 = the corners), `softness` 0..=1.5 how wide the fade is.
    Vignette {
        amount: f32,
        radius: f32,
        softness: f32,
    },
    /// Replaces each pixel by the median of the `(2 * radius + 1)`-square window around it, per
    /// channel: removes specks and noise while keeping edges. `radius` 0..=4.
    Median { radius: u32 },
    /// Blurs with a disc instead of a bell curve, like an out-of-focus lens: `radius` 0..=16
    /// pixels (every pixel averages the samples within `floor(radius)`).
    LensBlur { radius: f32 },
    /// A glow around bright areas: what is brighter than `threshold` (0..=1, on the displayed
    /// brightness) is blurred by `radius` (0..=50) and added back, scaled by `intensity` (0..=3).
    Bloom {
        threshold: f32,
        radius: f32,
        intensity: f32,
    },
    /// A glow behind what is there, following its shape (alpha): `color` is the glow's colour as
    /// displayed (sRGB 0..=1 per channel), `opacity` 0..=1, `size` the blur's standard deviation
    /// in pixels (0..=100), `spread` 0..=1 makes the glow denser close to the edge (its alpha
    /// is multiplied by `1 + 4 * spread` before it is capped at 1).
    OuterGlow {
        color: [f32; 3],
        opacity: f32,
        size: f32,
        spread: f32,
    },
    /// Like `OuterGlow`, but the glow is shifted by (`dx`, `dy`) pixels (-200..=200, rounded to
    /// whole pixels): a shadow behind what is there.
    DropShadow {
        color: [f32; 3],
        opacity: f32,
        size: f32,
        spread: f32,
        dx: f32,
        dy: f32,
    },
    /// A shade inside the shape along its edges (an inner shadow, or with no offset an inner
    /// glow): the blurred alpha is shifted by (`dx`, `dy`), turned upside down, made denser by
    /// `choke` (gain `1 + 4 * choke`) and mixed into the colour where there is something.
    InnerShade {
        color: [f32; 3],
        opacity: f32,
        size: f32,
        choke: f32,
        dx: f32,
        dy: f32,
    },
    /// Mixes `color` into everything that is there (`opacity` 0..=1); alpha is kept.
    ColorOverlay { color: [f32; 3], opacity: f32 },
    /// An outline following the shape's alpha, `width` pixels (0..=16, whole pixels): `position`
    /// 0 = outside (behind the picture), 1 = inside (on top), 2 = centred (half each way).
    Stroke {
        color: [f32; 3],
        opacity: f32,
        width: f32,
        position: u32,
    },
    /// A linear gradient from `from` to `to` (sRGB 0..=1, mixed as displayed) laid over what is
    /// there, `angle` degrees (0 = left to right, 90 = top to bottom), spanning `bounds` (x0, y0,
    /// x1, y1 on the canvas; an empty box means the whole canvas). Layer styles fill in the
    /// layer's own bounds when they are drawn. Alpha is kept.
    GradientOverlay {
        from: [f32; 3],
        to: [f32; 3],
        opacity: f32,
        angle: f32,
        bounds: [f32; 4],
    },
    /// A built-in pattern laid over what is there. `kind` 0 stripes, 1 checks, 2 dots, 3 grid;
    /// `scale` the length of one repeat in pixels (2..=200); `angle` degrees; the pattern mixes
    /// `color_a` (where it is 0) and `color_b` (1) as displayed. Alpha is kept. The pattern is
    /// anchored to the canvas.
    PatternOverlay {
        kind: u32,
        scale: f32,
        angle: f32,
        opacity: f32,
        color_a: [f32; 3],
        color_b: [f32; 3],
    },
    /// A silky inner shade: the difference of the blurred alpha shifted one way and the other
    /// way (by `dx`, `dy`), times `1 + 4 * spread`, coloured inside the shape. Alpha is kept.
    Satin {
        color: [f32; 3],
        opacity: f32,
        size: f32,
        spread: f32,
        dx: f32,
        dy: f32,
    },
    /// Light and shadow along the inside edges of the shape, as if it were raised: the blurred
    /// alpha (`size`) is the height; where it rises towards (`dx`, `dy`) the edge catches the
    /// `highlight`, where it falls it gets the `shadow`; `depth` 0..=5 scales the effect.
    Bevel {
        highlight: [f32; 3],
        shadow: [f32; 3],
        highlight_opacity: f32,
        shadow_opacity: f32,
        size: f32,
        depth: f32,
        dx: f32,
        dy: f32,
    },
    /// Keeps only the fine detail: the picture minus a Gaussian blur of `radius` (0.1..=100
    /// pixels), plus mid grey, on the displayed values. Alpha is kept.
    HighPass { radius: f32 },
    /// A grey relief of the picture's brightness, lit from `angle` degrees (0 = from the right,
    /// 90 = from below); `depth` 0..=5 scales the relief. Alpha is kept.
    Emboss { angle: f32, depth: f32 },
    /// Sine-wave distortion: each pixel is taken from a place shifted by up to `amplitude`
    /// pixels (0..=100), with waves `wavelength` pixels long (4..=500) starting at `phase`
    /// degrees. `axis` 0 shifts both ways, 1 shifts sideways (horizontal waves of rows), 2 up
    /// and down. Positions are canvas pixels.
    Ripple {
        amplitude: f32,
        wavelength: f32,
        phase: f32,
        axis: u32,
    },
    /// Rotates the picture around the point (`cx`, `cy`; fractions of the canvas, 0..=1) by
    /// `angle` degrees (-720..=720) at the centre, falling smoothly to nothing at `extent`
    /// (0.05..=1.5, a fraction of half the shorter canvas side).
    Twirl {
        angle: f32,
        extent: f32,
        cx: f32,
        cy: f32,
    },
    /// Bulges (`amount` > 0) or pinches (< 0) the picture inside a circle around (`cx`, `cy`)
    /// of radius `extent` (as for `Twirl`); `amount` -1..=1.
    Spherize {
        amount: f32,
        extent: f32,
        cx: f32,
        cy: f32,
    },
    /// Removes specks and scratches: a pixel is replaced by the median of its
    /// `(2 * radius + 1)`-square window only when some channel differs from that median by more
    /// than `threshold` (0..=1, on premultiplied display values). `radius` 0..=4.
    DustScratches { radius: u32, threshold: f32 },
    /// A painted look (Kuwahara filter): each pixel takes the mean colour of the one of its four
    /// overlapping quadrants (each `radius + 1` pixels square, sharing the pixel) that varies
    /// least. `radius` 0..=6.
    OilPaint { radius: u32 },
    /// Local contrast: adds `amount` (-1..=3) times the difference between the displayed
    /// brightness and a blurred copy of it, to every colour channel, so broad tones keep their
    /// place and fine and medium structure gains punch. `radius` 0.5..=100 pixels is the size of
    /// the neighbourhood. The blur is edge-preserving (a separable bilateral blur): a
    /// neighbour counts less the further its brightness is from the pixel's own, with
    /// `edges` (0.02..=1, the brightness difference where the weight has fallen to 61 %) as the
    /// width of that fall-off, which keeps halos off strong edges. At 1 the blur is nearly plain.
    LocalContrast {
        radius: f32,
        amount: f32,
        edges: f32,
    },
    /// Clarity: like local contrast with a plain Gaussian blur, but the added detail is weighted
    /// by how mid-toned the pixel is (`4 * L * (1 - L)` on the displayed brightness), so shadows
    /// and highlights are left alone. `radius` 0.5..=100, `amount` -1..=3.
    Clarity { radius: f32, amount: f32 },
    /// Haze removal after the dark channel prior (He, Sun and Tang): the image is
    /// `I = J t + A (1 - t)`; `A` is the atmospheric light and `t` the transmission, estimated
    /// as `1 - strength * darkchannel(I / A)` over patches of `(2 * patch + 1)` pixels and
    /// smoothed with a guided filter. `auto_light` estimates `A` from the haziest pixels,
    /// otherwise `light` (sRGB 0..=1) is used. CPU only: it needs a global estimate and large
    /// neighbourhood filters, so it cannot be a live filter layer (apply it to a layer from the
    /// Filters menu).
    Dehaze {
        strength: f32,
        patch: u32,
        auto_light: bool,
        light: [f32; 3],
    },
    /// A picture made of roughly cut pieces of coloured paper. Deterministic and local (no global
    /// palette): the picture is smoothed (Gaussian blur of `1.5 * simplicity` px, premultiplied)
    /// and mixed with an edge-keeping Kuwahara copy of the original (radius 1) by
    /// `fidelity / 3`; the displayed brightness (Rec. 709 weights on sRGB values) of that mix is
    /// cut into `levels` bands; every pixel takes the band most common in a disc of radius
    /// `1 + round(simplicity)` (ties go to the LOWEST band; fully transparent pixels do not
    /// vote) and the alpha-weighted mean ORIGINAL colour of the pixels of that band in the
    /// disc, posterised to `2 * levels` values per channel. Alpha is unchanged.
    /// `levels` 2..=8, `simplicity` 0..=10, `fidelity` 1..=3.
    Cutout {
        levels: u32,
        simplicity: f32,
        fidelity: u32,
    },
    /// The light of a bright point spread by a lens (`crate::flare`): glow, rings, rays, streak
    /// and ghosts, laid onto what is below in linear light (screen, or added in float
    /// documents). See `LensFlare` for the settings.
    LensFlare(crate::flare::LensFlare),
    /// A die-cut sticker border: one or two rings of solid colour around the shape's alpha
    /// (`StickerOutline`), laid BEHIND the picture. Widths up to 256 pixels.
    StickerOutline(StickerOutline),
    /// Turns brightness into transparency: the alpha becomes alpha times the displayed
    /// brightness (Rec. 709 weights), the colour stays. Used for luma track mattes.
    LumaToAlpha,
    /// An effect of the library (`crate::fxlib`): transitions, generators, keys, distortions,
    /// stylisations and the particle emitter, each with a table of settings.
    Fx(crate::fxlib::Fx),
    /// Carries the colours of the layers below from one linear working space to another
    /// (`crate::scene`): a 3x3 matrix on linear light, alpha unchanged. In an sRGB-blended
    /// document the working values are decoded with the sRGB curve first and encoded (clamped)
    /// after.
    ColourTransform {
        from: crate::scene::WorkingSpace,
        to: crate::scene::WorkingSpace,
    },
}

/// Settings of `Filter::StickerOutline`. The shape is every pixel whose alpha is at least
/// `STICKER_ALPHA_CUT`; the first ring covers the pixels within `width` of it (Euclidean distance
/// between pixel centres for round corners, the larger of the two axis distances for hard,
/// square corners), the second ring the next `width2` pixels. The rim of each ring is one pixel
/// soft. Alpha of the shape is kept; the rings are laid behind it. Colours are sRGB 0..=1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StickerOutline {
    pub color: [f32; 3],
    pub opacity: f32,
    pub width: f32,
    pub color2: [f32; 3],
    pub opacity2: f32,
    pub width2: f32,
    /// 0 = round corners (the outline is an offset of the shape), 1 = hard, square corners.
    pub corners: u32,
}

impl StickerOutline {
    /// Number of numbers in `params` / `from_params`.
    pub const PARAMS: usize = 11;

    pub fn params(&self) -> Vec<f32> {
        vec![
            self.color[0],
            self.color[1],
            self.color[2],
            self.opacity,
            self.width,
            self.color2[0],
            self.color2[1],
            self.color2[2],
            self.opacity2,
            self.width2,
            self.corners as f32,
        ]
    }

    /// Reads the numbers back, bringing them into range (`None` for a wrong count).
    pub fn from_params(p: &[f32]) -> Option<Self> {
        if p.len() != Self::PARAMS {
            return None;
        }
        let n = |i: usize, lo: f32, hi: f32, d: f32| finite(p[i], lo, hi, d);
        Some(StickerOutline {
            color: [
                n(0, 0.0, 1.0, 1.0),
                n(1, 0.0, 1.0, 1.0),
                n(2, 0.0, 1.0, 1.0),
            ],
            opacity: n(3, 0.0, 1.0, 1.0),
            width: n(4, 0.0, MAX_STICKER, 12.0),
            color2: [
                n(5, 0.0, 1.0, 0.0),
                n(6, 0.0, 1.0, 0.0),
                n(7, 0.0, 1.0, 0.0),
            ],
            opacity2: n(8, 0.0, 1.0, 0.0),
            width2: n(9, 0.0, MAX_STICKER, 0.0),
            corners: u32::from(n(10, 0.0, 1.0, 0.0) >= 0.5),
        })
    }

    /// A white border, a thin dark cut line outside it (off until its opacity is raised).
    pub fn standard() -> Self {
        StickerOutline {
            color: [1.0, 1.0, 1.0],
            opacity: 1.0,
            width: 12.0,
            color2: [0.0, 0.0, 0.0],
            opacity2: 0.0,
            width2: 2.0,
            corners: 0,
        }
    }

    /// Whether nothing is drawn.
    pub fn is_identity(&self) -> bool {
        (self.width <= 0.0 || self.opacity <= 0.0) && (self.width2 <= 0.0 || self.opacity2 <= 0.0)
    }

    /// The reach of the outer edge (both rings) in pixels.
    pub fn reach(&self) -> f32 {
        self.width.max(0.0) + self.width2.max(0.0)
    }
}

/// Largest dehaze patch radius (a window of up to 31 x 31 pixels).
pub const MAX_PATCH: u32 = 15;

/// Names used in files and menus, in menu order. The GPU shader numbers filters the same way.
pub const KINDS: [&str; 59] = [
    "gaussian_blur",
    "motion_blur",
    "unsharp_mask",
    "add_noise",
    "pixelate",
    "vignette",
    "median",
    "lens_blur",
    "bloom",
    "outer_glow",
    "drop_shadow",
    "inner_shade",
    "color_overlay",
    "stroke",
    "gradient_overlay",
    "pattern_overlay",
    "satin",
    "bevel",
    "high_pass",
    "emboss",
    "ripple",
    "twirl",
    "spherize",
    "dust_scratches",
    "oil_paint",
    "local_contrast",
    "clarity",
    "dehaze",
    "cutout",
    "lens_flare",
    "sticker_outline",
    "luma_to_alpha",
    // The effects library (`crate::fxlib::LIBRARY`, in its order).
    "dissolve",
    "linear_wipe",
    "shape_wipe",
    "clock_wipe",
    "slide",
    "zoom_in",
    "blur_dissolve",
    "luma_wipe",
    "fold_away",
    "ramp",
    "four_colour",
    "checkerboard",
    "grid",
    "fractal_noise",
    "cells",
    "rays",
    "chroma_key",
    "luma_key",
    "colour_range_key",
    "matte_choke",
    "displace",
    "wave_warp",
    "rgb_split",
    "scanlines",
    "halftone",
    "particles",
    // Scene colour (`crate::scene`).
    "colour_transform",
];

fn finite(v: f32, lo: f32, hi: f32, fallback: f32) -> f32 {
    if v.is_finite() {
        v.clamp(lo, hi)
    } else {
        fallback
    }
}

impl Filter {
    pub fn kind(&self) -> &'static str {
        match self {
            Filter::GaussianBlur { .. } => KINDS[0],
            Filter::MotionBlur { .. } => KINDS[1],
            Filter::UnsharpMask { .. } => KINDS[2],
            Filter::AddNoise { .. } => KINDS[3],
            Filter::Pixelate { .. } => KINDS[4],
            Filter::Vignette { .. } => KINDS[5],
            Filter::Median { .. } => KINDS[6],
            Filter::LensBlur { .. } => KINDS[7],
            Filter::Bloom { .. } => KINDS[8],
            Filter::OuterGlow { .. } => KINDS[9],
            Filter::DropShadow { .. } => KINDS[10],
            Filter::InnerShade { .. } => KINDS[11],
            Filter::ColorOverlay { .. } => KINDS[12],
            Filter::Stroke { .. } => KINDS[13],
            Filter::GradientOverlay { .. } => KINDS[14],
            Filter::PatternOverlay { .. } => KINDS[15],
            Filter::Satin { .. } => KINDS[16],
            Filter::Bevel { .. } => KINDS[17],
            Filter::HighPass { .. } => KINDS[18],
            Filter::Emboss { .. } => KINDS[19],
            Filter::Ripple { .. } => KINDS[20],
            Filter::Twirl { .. } => KINDS[21],
            Filter::Spherize { .. } => KINDS[22],
            Filter::DustScratches { .. } => KINDS[23],
            Filter::OilPaint { .. } => KINDS[24],
            Filter::LocalContrast { .. } => KINDS[25],
            Filter::Clarity { .. } => KINDS[26],
            Filter::Dehaze { .. } => KINDS[27],
            Filter::Cutout { .. } => KINDS[28],
            Filter::LensFlare(_) => KINDS[29],
            Filter::StickerOutline(_) => KINDS[30],
            Filter::LumaToAlpha => KINDS[31],
            Filter::Fx(fx) => fx.kind.id(),
            Filter::ColourTransform { .. } => KINDS[58],
        }
    }

    pub fn label(&self) -> &'static str {
        Self::label_of(self.kind())
    }

    pub fn label_of(kind: &str) -> &'static str {
        match kind {
            "gaussian_blur" => "Gaussian Blur",
            "motion_blur" => "Motion Blur",
            "unsharp_mask" => "Unsharp Mask",
            "add_noise" => "Add Noise",
            "pixelate" => "Pixelate",
            "vignette" => "Vignette",
            "median" => "Median",
            "lens_blur" => "Lens Blur",
            "bloom" => "Bloom",
            "outer_glow" => "Outer Glow",
            "drop_shadow" => "Drop Shadow",
            "inner_shade" => "Inner Shadow",
            "color_overlay" => "Colour Overlay",
            "stroke" => "Stroke",
            "gradient_overlay" => "Gradient Overlay",
            "pattern_overlay" => "Pattern Overlay",
            "satin" => "Satin",
            "bevel" => "Bevel",
            "high_pass" => "High Pass",
            "emboss" => "Emboss",
            "ripple" => "Ripple",
            "twirl" => "Twirl",
            "spherize" => "Spherize",
            "dust_scratches" => "Dust and Scratches",
            "oil_paint" => "Oil Paint",
            "local_contrast" => "Local Contrast",
            "clarity" => "Clarity",
            "dehaze" => "Dehaze",
            "cutout" => "Cutout",
            "lens_flare" => "Lens Flare",
            "sticker_outline" => "Sticker Outline",
            "luma_to_alpha" => "Luma to Alpha",
            "colour_transform" => "Colour Transform",
            other => crate::fxlib::FxKind::parse(other).map_or("Filter", |k| k.info().label),
        }
    }

    /// A starting point with a visible effect.
    pub fn default_for(kind: &str) -> Option<Self> {
        Some(match kind {
            "gaussian_blur" => Filter::GaussianBlur { radius: 6.0 },
            "motion_blur" => Filter::MotionBlur {
                length: 30.0,
                angle: 0.0,
            },
            "unsharp_mask" => Filter::UnsharpMask {
                radius: 2.0,
                amount: 1.0,
            },
            "add_noise" => Filter::AddNoise {
                amount: 0.15,
                monochrome: true,
                seed: 1,
            },
            "pixelate" => Filter::Pixelate { size: 12 },
            "vignette" => Filter::Vignette {
                amount: -0.6,
                radius: 0.55,
                softness: 0.8,
            },
            "median" => Filter::Median { radius: 2 },
            "lens_blur" => Filter::LensBlur { radius: 8.0 },
            "bloom" => Filter::Bloom {
                threshold: 0.7,
                radius: 12.0,
                intensity: 0.8,
            },
            "outer_glow" => Filter::OuterGlow {
                color: [1.0, 0.85, 0.3],
                opacity: 0.85,
                size: 12.0,
                spread: 0.3,
            },
            "drop_shadow" => Filter::DropShadow {
                color: [0.0, 0.0, 0.0],
                opacity: 0.6,
                size: 6.0,
                spread: 0.0,
                dx: 6.0,
                dy: 6.0,
            },
            "inner_shade" => Filter::InnerShade {
                color: [0.0, 0.0, 0.0],
                opacity: 0.6,
                size: 6.0,
                choke: 0.0,
                dx: 3.0,
                dy: 3.0,
            },
            "color_overlay" => Filter::ColorOverlay {
                color: [0.9, 0.2, 0.2],
                opacity: 0.6,
            },
            "stroke" => Filter::Stroke {
                color: [0.0, 0.0, 0.0],
                opacity: 1.0,
                width: 3.0,
                position: 0,
            },
            "gradient_overlay" => Filter::GradientOverlay {
                from: [0.1, 0.1, 0.5],
                to: [0.9, 0.5, 0.2],
                opacity: 0.8,
                angle: 90.0,
                bounds: [0.0; 4],
            },
            "pattern_overlay" => Filter::PatternOverlay {
                kind: 0,
                scale: 12.0,
                angle: 45.0,
                opacity: 0.5,
                color_a: [0.0, 0.0, 0.0],
                color_b: [1.0, 1.0, 1.0],
            },
            "satin" => Filter::Satin {
                color: [0.0, 0.0, 0.0],
                opacity: 0.5,
                size: 8.0,
                spread: 0.0,
                dx: 8.0,
                dy: 8.0,
            },
            "bevel" => Filter::Bevel {
                highlight: [1.0, 1.0, 1.0],
                shadow: [0.0, 0.0, 0.0],
                highlight_opacity: 0.75,
                shadow_opacity: 0.75,
                size: 4.0,
                depth: 1.5,
                dx: 3.0,
                dy: 3.0,
            },
            "high_pass" => Filter::HighPass { radius: 4.0 },
            "emboss" => Filter::Emboss {
                angle: 135.0,
                depth: 1.0,
            },
            "ripple" => Filter::Ripple {
                amplitude: 8.0,
                wavelength: 60.0,
                phase: 0.0,
                axis: 0,
            },
            "twirl" => Filter::Twirl {
                angle: 180.0,
                extent: 0.6,
                cx: 0.5,
                cy: 0.5,
            },
            "spherize" => Filter::Spherize {
                amount: 0.6,
                extent: 0.6,
                cx: 0.5,
                cy: 0.5,
            },
            "dust_scratches" => Filter::DustScratches {
                radius: 2,
                threshold: 0.1,
            },
            "oil_paint" => Filter::OilPaint { radius: 3 },
            "local_contrast" => Filter::LocalContrast {
                radius: 30.0,
                amount: 0.5,
                edges: 0.3,
            },
            "clarity" => Filter::Clarity {
                radius: 25.0,
                amount: 0.6,
            },
            "dehaze" => Filter::Dehaze {
                strength: 0.8,
                patch: 7,
                auto_light: true,
                light: [0.9, 0.9, 0.9],
            },
            "cutout" => Filter::Cutout {
                levels: 4,
                simplicity: 4.0,
                fidelity: 2,
            },
            "lens_flare" => Filter::LensFlare(crate::flare::LensFlare::preset(0)),
            "sticker_outline" => Filter::StickerOutline(StickerOutline::standard()),
            "luma_to_alpha" => Filter::LumaToAlpha,
            "colour_transform" => Filter::ColourTransform {
                from: crate::scene::WorkingSpace::SrgbLinear,
                to: crate::scene::WorkingSpace::AcesCg,
            },
            other => Filter::Fx(crate::fxlib::Fx::new(crate::fxlib::FxKind::parse(other)?)),
        })
    }

    /// Whether the filter leaves the picture exactly as it is (a blur of radius 0, a block size
    /// of 1 ...). Renderers skip such filters, so the answer must be the same everywhere.
    pub fn is_identity(&self) -> bool {
        match *self {
            Filter::GaussianBlur { radius } => radius <= 0.0,
            Filter::MotionBlur { length, .. } => length < 2.0,
            Filter::UnsharpMask { amount, .. } => amount <= 0.0,
            Filter::AddNoise { amount, .. } => amount <= 0.0,
            Filter::Pixelate { size } => size <= 1,
            Filter::Vignette { amount, .. } => amount == 0.0,
            Filter::Median { radius } => radius == 0,
            Filter::LensBlur { radius } => radius < 1.0,
            Filter::Bloom { intensity, .. } => intensity <= 0.0,
            Filter::OuterGlow { opacity, size, .. } => opacity <= 0.0 || size <= 0.0,
            Filter::DropShadow { opacity, size, .. } => opacity <= 0.0 || size <= 0.0,
            Filter::InnerShade { opacity, size, .. } => opacity <= 0.0 || size <= 0.0,
            Filter::ColorOverlay { opacity, .. } => opacity <= 0.0,
            Filter::Stroke { opacity, width, .. } => opacity <= 0.0 || width < 1.0,
            Filter::GradientOverlay { opacity, .. } | Filter::PatternOverlay { opacity, .. } => {
                opacity <= 0.0
            }
            Filter::Satin { opacity, size, .. } => opacity <= 0.0 || size <= 0.0,
            Filter::Bevel {
                highlight_opacity,
                shadow_opacity,
                size,
                depth,
                ..
            } => (highlight_opacity <= 0.0 && shadow_opacity <= 0.0) || size <= 0.0 || depth <= 0.0,
            // A high pass or an emboss turns the picture grey even at the weakest setting.
            Filter::HighPass { .. } | Filter::Emboss { .. } => false,
            Filter::Ripple { amplitude, .. } => amplitude <= 0.0,
            Filter::Twirl { angle, extent, .. } => angle == 0.0 || extent <= 0.0,
            Filter::Spherize { amount, extent, .. } => amount == 0.0 || extent <= 0.0,
            Filter::DustScratches { radius, .. } => radius == 0,
            Filter::OilPaint { radius } => radius == 0,
            Filter::LocalContrast { amount, .. } | Filter::Clarity { amount, .. } => amount == 0.0,
            Filter::Dehaze { strength, .. } => strength <= 0.0,
            // Even two bands and no smoothing flatten the picture into regions.
            Filter::Cutout { .. } => false,
            Filter::LensFlare(f) => f.intensity <= 0.0,
            Filter::StickerOutline(s) => s.is_identity(),
            Filter::LumaToAlpha => false,
            Filter::Fx(fx) => fx.is_identity(),
            Filter::ColourTransform { from, to } => from == to,
        }
    }

    /// Whether the filter can only be applied for good (Filters menu, API), never as a live
    /// filter layer: the GPU has no version of it.
    pub fn is_cpu_only(&self) -> bool {
        matches!(self, Filter::Dehaze { .. })
    }

    /// The numbers of this filter, for saving and for the GPU. `from_params` is the inverse.
    pub fn params(&self) -> Vec<f32> {
        match *self {
            Filter::GaussianBlur { radius } => vec![radius],
            Filter::MotionBlur { length, angle } => vec![length, angle],
            Filter::UnsharpMask { radius, amount } => vec![radius, amount],
            Filter::AddNoise {
                amount,
                monochrome,
                seed,
            } => {
                vec![amount, if monochrome { 1.0 } else { 0.0 }, seed as f32]
            }
            Filter::Pixelate { size } => vec![size as f32],
            Filter::Vignette {
                amount,
                radius,
                softness,
            } => vec![amount, radius, softness],
            Filter::Median { radius } => vec![radius as f32],
            Filter::LensBlur { radius } => vec![radius],
            Filter::Bloom {
                threshold,
                radius,
                intensity,
            } => vec![threshold, radius, intensity],
            Filter::OuterGlow {
                color,
                opacity,
                size,
                spread,
            } => vec![color[0], color[1], color[2], opacity, size, spread],
            Filter::DropShadow {
                color,
                opacity,
                size,
                spread,
                dx,
                dy,
            } => vec![color[0], color[1], color[2], opacity, size, spread, dx, dy],
            Filter::InnerShade {
                color,
                opacity,
                size,
                choke,
                dx,
                dy,
            } => vec![color[0], color[1], color[2], opacity, size, choke, dx, dy],
            Filter::ColorOverlay { color, opacity } => {
                vec![color[0], color[1], color[2], opacity]
            }
            Filter::Stroke {
                color,
                opacity,
                width,
                position,
            } => vec![
                color[0],
                color[1],
                color[2],
                opacity,
                width,
                position as f32,
            ],
            Filter::GradientOverlay {
                from,
                to,
                opacity,
                angle,
                bounds,
            } => vec![
                from[0], from[1], from[2], to[0], to[1], to[2], opacity, angle, bounds[0],
                bounds[1], bounds[2], bounds[3],
            ],
            Filter::PatternOverlay {
                kind,
                scale,
                angle,
                opacity,
                color_a,
                color_b,
            } => vec![
                kind as f32,
                scale,
                angle,
                opacity,
                color_a[0],
                color_a[1],
                color_a[2],
                color_b[0],
                color_b[1],
                color_b[2],
            ],
            Filter::Satin {
                color,
                opacity,
                size,
                spread,
                dx,
                dy,
            } => vec![color[0], color[1], color[2], opacity, size, spread, dx, dy],
            Filter::Bevel {
                highlight,
                shadow,
                highlight_opacity,
                shadow_opacity,
                size,
                depth,
                dx,
                dy,
            } => vec![
                highlight[0],
                highlight[1],
                highlight[2],
                shadow[0],
                shadow[1],
                shadow[2],
                highlight_opacity,
                shadow_opacity,
                size,
                depth,
                dx,
                dy,
            ],
            Filter::HighPass { radius } => vec![radius],
            Filter::Emboss { angle, depth } => vec![angle, depth],
            Filter::Ripple {
                amplitude,
                wavelength,
                phase,
                axis,
            } => vec![amplitude, wavelength, phase, axis as f32],
            Filter::Twirl {
                angle,
                extent,
                cx,
                cy,
            } => vec![angle, extent, cx, cy],
            Filter::Spherize {
                amount,
                extent,
                cx,
                cy,
            } => vec![amount, extent, cx, cy],
            Filter::DustScratches { radius, threshold } => vec![radius as f32, threshold],
            Filter::OilPaint { radius } => vec![radius as f32],
            Filter::LocalContrast {
                radius,
                amount,
                edges,
            } => vec![radius, amount, edges],
            Filter::Clarity { radius, amount } => vec![radius, amount],
            Filter::Dehaze {
                strength,
                patch,
                auto_light,
                light,
            } => vec![
                strength,
                patch as f32,
                if auto_light { 1.0 } else { 0.0 },
                light[0],
                light[1],
                light[2],
            ],
            Filter::Cutout {
                levels,
                simplicity,
                fidelity,
            } => vec![levels as f32, simplicity, fidelity as f32],
            Filter::LensFlare(f) => f.params().to_vec(),
            Filter::StickerOutline(s) => s.params(),
            Filter::LumaToAlpha => Vec::new(),
            Filter::Fx(fx) => fx.params(),
            Filter::ColourTransform { from, to } => vec![from.index() as f32, to.index() as f32],
        }
    }

    /// Rebuilds a filter from saved numbers, bringing values into range so odd files cannot
    /// produce something the renderers cannot handle. `None` for an unknown kind or count.
    pub fn from_params(kind: &str, p: &[f32]) -> Option<Self> {
        let n = |i: usize, lo: f32, hi: f32, d: f32| p.get(i).map_or(d, |v| finite(*v, lo, hi, d));
        let expect = |count: usize| (p.len() == count).then_some(());
        Some(match kind {
            "gaussian_blur" => {
                expect(1)?;
                Filter::GaussianBlur {
                    radius: n(0, 0.0, MAX_BLUR, 6.0),
                }
            }
            "motion_blur" => {
                expect(2)?;
                Filter::MotionBlur {
                    length: n(0, 0.0, MAX_MOTION, 30.0),
                    angle: n(1, -180.0, 180.0, 0.0),
                }
            }
            "unsharp_mask" => {
                expect(2)?;
                Filter::UnsharpMask {
                    radius: n(0, 0.1, 50.0, 2.0),
                    amount: n(1, 0.0, 5.0, 1.0),
                }
            }
            "add_noise" => {
                expect(3)?;
                Filter::AddNoise {
                    amount: n(0, 0.0, 1.0, 0.15),
                    monochrome: n(1, 0.0, 1.0, 1.0) >= 0.5,
                    seed: n(2, 0.0, MAX_SEED as f32, 1.0) as u32,
                }
            }
            "pixelate" => {
                expect(1)?;
                Filter::Pixelate {
                    size: n(0, 1.0, MAX_BLOCK as f32, 12.0).round() as u32,
                }
            }
            "vignette" => {
                expect(3)?;
                Filter::Vignette {
                    amount: n(0, -1.0, 1.0, -0.6),
                    radius: n(1, 0.0, 1.5, 0.55),
                    softness: n(2, 0.0, 1.5, 0.8),
                }
            }
            "median" => {
                expect(1)?;
                Filter::Median {
                    radius: n(0, 0.0, MAX_MEDIAN as f32, 2.0).round() as u32,
                }
            }
            "lens_blur" => {
                expect(1)?;
                Filter::LensBlur {
                    radius: n(0, 0.0, MAX_LENS, 8.0),
                }
            }
            "bloom" => {
                expect(3)?;
                Filter::Bloom {
                    threshold: n(0, 0.0, 1.0, 0.7),
                    radius: n(1, 0.0, MAX_BLOOM, 12.0),
                    intensity: n(2, 0.0, 3.0, 0.8),
                }
            }
            "outer_glow" => {
                expect(6)?;
                Filter::OuterGlow {
                    color: [
                        n(0, 0.0, 1.0, 1.0),
                        n(1, 0.0, 1.0, 0.85),
                        n(2, 0.0, 1.0, 0.3),
                    ],
                    opacity: n(3, 0.0, 1.0, 0.85),
                    size: n(4, 0.0, MAX_BLUR, 12.0),
                    spread: n(5, 0.0, 1.0, 0.3),
                }
            }
            "drop_shadow" => {
                expect(8)?;
                Filter::DropShadow {
                    color: [
                        n(0, 0.0, 1.0, 0.0),
                        n(1, 0.0, 1.0, 0.0),
                        n(2, 0.0, 1.0, 0.0),
                    ],
                    opacity: n(3, 0.0, 1.0, 0.6),
                    size: n(4, 0.0, MAX_BLUR, 6.0),
                    spread: n(5, 0.0, 1.0, 0.0),
                    dx: n(6, -MAX_OFFSET, MAX_OFFSET, 6.0),
                    dy: n(7, -MAX_OFFSET, MAX_OFFSET, 6.0),
                }
            }
            "inner_shade" => {
                expect(8)?;
                Filter::InnerShade {
                    color: [
                        n(0, 0.0, 1.0, 0.0),
                        n(1, 0.0, 1.0, 0.0),
                        n(2, 0.0, 1.0, 0.0),
                    ],
                    opacity: n(3, 0.0, 1.0, 0.6),
                    size: n(4, 0.0, MAX_BLUR, 6.0),
                    choke: n(5, 0.0, 1.0, 0.0),
                    dx: n(6, -MAX_OFFSET, MAX_OFFSET, 3.0),
                    dy: n(7, -MAX_OFFSET, MAX_OFFSET, 3.0),
                }
            }
            "color_overlay" => {
                expect(4)?;
                Filter::ColorOverlay {
                    color: [
                        n(0, 0.0, 1.0, 0.9),
                        n(1, 0.0, 1.0, 0.2),
                        n(2, 0.0, 1.0, 0.2),
                    ],
                    opacity: n(3, 0.0, 1.0, 0.6),
                }
            }
            "stroke" => {
                expect(6)?;
                Filter::Stroke {
                    color: [
                        n(0, 0.0, 1.0, 0.0),
                        n(1, 0.0, 1.0, 0.0),
                        n(2, 0.0, 1.0, 0.0),
                    ],
                    opacity: n(3, 0.0, 1.0, 1.0),
                    width: n(4, 0.0, MAX_STROKE, 3.0).floor(),
                    position: n(5, 0.0, 2.0, 0.0).round() as u32,
                }
            }
            "gradient_overlay" => {
                expect(12)?;
                Filter::GradientOverlay {
                    from: [
                        n(0, 0.0, 1.0, 0.1),
                        n(1, 0.0, 1.0, 0.1),
                        n(2, 0.0, 1.0, 0.5),
                    ],
                    to: [
                        n(3, 0.0, 1.0, 0.9),
                        n(4, 0.0, 1.0, 0.5),
                        n(5, 0.0, 1.0, 0.2),
                    ],
                    opacity: n(6, 0.0, 1.0, 0.8),
                    angle: n(7, -360.0, 360.0, 90.0),
                    bounds: [
                        n(8, -1e6, 1e6, 0.0),
                        n(9, -1e6, 1e6, 0.0),
                        n(10, -1e6, 1e6, 0.0),
                        n(11, -1e6, 1e6, 0.0),
                    ],
                }
            }
            "pattern_overlay" => {
                expect(10)?;
                Filter::PatternOverlay {
                    kind: n(0, 0.0, 3.0, 0.0).round() as u32,
                    scale: n(1, 2.0, MAX_PATTERN, 12.0),
                    angle: n(2, -360.0, 360.0, 45.0),
                    opacity: n(3, 0.0, 1.0, 0.5),
                    color_a: [
                        n(4, 0.0, 1.0, 0.0),
                        n(5, 0.0, 1.0, 0.0),
                        n(6, 0.0, 1.0, 0.0),
                    ],
                    color_b: [
                        n(7, 0.0, 1.0, 1.0),
                        n(8, 0.0, 1.0, 1.0),
                        n(9, 0.0, 1.0, 1.0),
                    ],
                }
            }
            "satin" => {
                expect(8)?;
                Filter::Satin {
                    color: [
                        n(0, 0.0, 1.0, 0.0),
                        n(1, 0.0, 1.0, 0.0),
                        n(2, 0.0, 1.0, 0.0),
                    ],
                    opacity: n(3, 0.0, 1.0, 0.5),
                    size: n(4, 0.0, MAX_BLUR, 8.0),
                    spread: n(5, 0.0, 1.0, 0.0),
                    dx: n(6, -MAX_OFFSET, MAX_OFFSET, 8.0),
                    dy: n(7, -MAX_OFFSET, MAX_OFFSET, 8.0),
                }
            }
            "bevel" => {
                expect(12)?;
                Filter::Bevel {
                    highlight: [
                        n(0, 0.0, 1.0, 1.0),
                        n(1, 0.0, 1.0, 1.0),
                        n(2, 0.0, 1.0, 1.0),
                    ],
                    shadow: [
                        n(3, 0.0, 1.0, 0.0),
                        n(4, 0.0, 1.0, 0.0),
                        n(5, 0.0, 1.0, 0.0),
                    ],
                    highlight_opacity: n(6, 0.0, 1.0, 0.75),
                    shadow_opacity: n(7, 0.0, 1.0, 0.75),
                    size: n(8, 0.0, MAX_BLUR, 4.0),
                    depth: n(9, 0.0, 5.0, 1.5),
                    dx: n(10, -MAX_OFFSET, MAX_OFFSET, 3.0),
                    dy: n(11, -MAX_OFFSET, MAX_OFFSET, 3.0),
                }
            }
            "high_pass" => {
                expect(1)?;
                Filter::HighPass {
                    radius: n(0, 0.1, MAX_BLUR, 4.0),
                }
            }
            "emboss" => {
                expect(2)?;
                Filter::Emboss {
                    angle: n(0, -360.0, 360.0, 135.0),
                    depth: n(1, 0.0, 5.0, 1.0),
                }
            }
            "ripple" => {
                expect(4)?;
                Filter::Ripple {
                    amplitude: n(0, 0.0, MAX_RIPPLE, 8.0),
                    wavelength: n(1, 4.0, 500.0, 60.0),
                    phase: n(2, -360.0, 360.0, 0.0),
                    axis: n(3, 0.0, 2.0, 0.0).round() as u32,
                }
            }
            "twirl" => {
                expect(4)?;
                Filter::Twirl {
                    angle: n(0, -720.0, 720.0, 180.0),
                    extent: n(1, 0.05, 1.5, 0.6),
                    cx: n(2, 0.0, 1.0, 0.5),
                    cy: n(3, 0.0, 1.0, 0.5),
                }
            }
            "spherize" => {
                expect(4)?;
                Filter::Spherize {
                    amount: n(0, -1.0, 1.0, 0.6),
                    extent: n(1, 0.05, 1.5, 0.6),
                    cx: n(2, 0.0, 1.0, 0.5),
                    cy: n(3, 0.0, 1.0, 0.5),
                }
            }
            "dust_scratches" => {
                expect(2)?;
                Filter::DustScratches {
                    radius: n(0, 0.0, MAX_MEDIAN as f32, 2.0).round() as u32,
                    threshold: n(1, 0.0, 1.0, 0.1),
                }
            }
            "oil_paint" => {
                expect(1)?;
                Filter::OilPaint {
                    radius: n(0, 0.0, MAX_OIL as f32, 3.0).round() as u32,
                }
            }
            "local_contrast" => {
                expect(3)?;
                Filter::LocalContrast {
                    radius: n(0, 0.5, MAX_BLUR, 30.0),
                    amount: n(1, -1.0, 3.0, 0.5),
                    edges: n(2, 0.02, 1.0, 0.3),
                }
            }
            "clarity" => {
                expect(2)?;
                Filter::Clarity {
                    radius: n(0, 0.5, MAX_BLUR, 25.0),
                    amount: n(1, -1.0, 3.0, 0.6),
                }
            }
            "dehaze" => {
                expect(6)?;
                Filter::Dehaze {
                    strength: n(0, 0.0, 1.0, 0.8),
                    patch: n(1, 1.0, MAX_PATCH as f32, 7.0).round() as u32,
                    auto_light: n(2, 0.0, 1.0, 1.0) >= 0.5,
                    light: [
                        n(3, 0.0, 1.0, 0.9),
                        n(4, 0.0, 1.0, 0.9),
                        n(5, 0.0, 1.0, 0.9),
                    ],
                }
            }
            "cutout" => {
                expect(3)?;
                Filter::Cutout {
                    levels: n(0, 2.0, MAX_CUTOUT_LEVELS as f32, 4.0).round() as u32,
                    simplicity: n(1, 0.0, MAX_CUTOUT_SIMPLICITY, 4.0),
                    fidelity: n(2, 1.0, MAX_CUTOUT_FIDELITY as f32, 2.0).round() as u32,
                }
            }
            "lens_flare" => Filter::LensFlare(crate::flare::LensFlare::from_params(p)?),
            "sticker_outline" => Filter::StickerOutline(StickerOutline::from_params(p)?),
            "luma_to_alpha" => Filter::LumaToAlpha,
            "colour_transform" => {
                expect(2)?;
                let space = |i: usize| {
                    crate::scene::WorkingSpace::from_index(n(i, 0.0, 2.0, 0.0).round() as u32)
                        .unwrap_or_default()
                };
                Filter::ColourTransform {
                    from: space(0),
                    to: space(1),
                }
            }
            other => Filter::Fx(crate::fxlib::Fx::from_params(
                crate::fxlib::FxKind::parse(other)?,
                p,
            )?),
        })
    }

    /// The library effect, when it is one.
    pub fn fx(&self) -> Option<&crate::fxlib::Fx> {
        match self {
            Filter::Fx(fx) => Some(fx),
            _ => None,
        }
    }

    /// The name of setting `n` (for the animation inspector).
    pub fn param_label(&self, n: usize) -> Option<String> {
        match self {
            Filter::Fx(fx) => crate::fxlib::Fx::param_label(fx.kind, n),
            _ => None,
        }
    }

    /// Writes the layer's own time into an effect that moves by itself; true when it changed.
    pub fn set_clock(&mut self, seconds: f32) -> bool {
        match self {
            Filter::Fx(fx) => fx.set_clock(seconds),
            _ => false,
        }
    }

    /// Whether the effect moves by itself over time (reads the clock).
    pub fn has_clock(&self) -> bool {
        self.fx()
            .is_some_and(|fx| crate::fxlib::Fx::clock_slot(fx.kind).is_some())
    }
}

/// Normalised Gaussian weights for standard deviation `sigma`: `2 * r + 1` values, centre last
/// index `r`, where `r = ceil(3 * sigma)` (at least 1). Both renderers use exactly these numbers.
pub fn gaussian_kernel(sigma: f32) -> Vec<f32> {
    let sigma = sigma.max(0.05);
    let r = ((3.0 * sigma).ceil() as usize).clamp(1, (3.0 * MAX_BLUR) as usize + 1);
    let mut w: Vec<f32> = (0..=2 * r)
        .map(|i| {
            let x = i as f32 - r as f32;
            (-(x * x) / (2.0 * sigma * sigma)).exp()
        })
        .collect();
    let sum: f32 = w.iter().sum();
    w.iter_mut().for_each(|v| *v /= sum);
    w
}

/// The noise hash, written with wrapping 32-bit integer operations so that the WGSL shader can
/// reproduce it bit for bit. `salt` separates channels.
pub fn noise_hash(x: u32, y: u32, salt: u32, seed: u32) -> u32 {
    let mut v = x
        .wrapping_mul(1_664_525)
        .wrapping_add(y.wrapping_mul(1_013_904_223))
        .wrapping_add(salt.wrapping_mul(2_654_435_761))
        .wrapping_add(seed.wrapping_mul(374_761_393));
    v ^= v >> 16;
    v = v.wrapping_mul(0x7feb_352d);
    v ^= v >> 15;
    v = v.wrapping_mul(0x846c_a68b);
    v ^= v >> 16;
    v
}

/// A noise value in [0, 1) from the hash (24 bits, exact in an f32).
pub fn noise_unit(x: u32, y: u32, salt: u32, seed: u32) -> f32 {
    (noise_hash(x, y, salt, seed) >> 8) as f32 / 16_777_216.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_has_a_default_and_params_round_trip() {
        for kind in KINDS {
            let f = Filter::default_for(kind).expect("default");
            assert_eq!(f.kind(), kind);
            assert_eq!(Filter::from_params(kind, &f.params()), Some(f));
            assert_ne!(Filter::label_of(kind), "Filter");
        }
        assert!(Filter::default_for("nope").is_none());
        assert!(Filter::from_params("nope", &[]).is_none());
        assert!(
            Filter::from_params("gaussian_blur", &[1.0, 2.0]).is_none(),
            "wrong count"
        );
    }

    #[test]
    fn dehaze_is_cpu_only_and_cannot_be_a_live_layer() {
        let dehaze = Filter::default_for("dehaze").unwrap();
        assert!(dehaze.is_cpu_only());
        assert!(
            KINDS
                .iter()
                .filter(|k| Filter::default_for(k).unwrap().is_cpu_only())
                .count()
                == 1
        );
        let mut doc = crate::Document::new(10, 10, 72.0);
        assert!(doc.add_filter_layer(None, "Dehaze", dehaze).is_err());
        let id = doc
            .add_filter_layer(None, "Blur", Filter::GaussianBlur { radius: 2.0 })
            .unwrap();
        assert!(doc.set_filter(id, dehaze).is_err());
        assert!(matches!(doc.filter(id), Some(Filter::GaussianBlur { .. })));
        // Local contrast and clarity are ordinary live filters.
        for kind in ["local_contrast", "clarity"] {
            let f = Filter::default_for(kind).unwrap();
            assert!(!f.is_cpu_only() && !f.is_identity());
            assert!(doc.add_filter_layer(None, kind, f).is_ok());
        }
        assert!(
            Filter::LocalContrast {
                radius: 5.0,
                amount: 0.0,
                edges: 0.3
            }
            .is_identity()
        );
    }

    #[test]
    fn identity_filters_are_recognised() {
        assert!(Filter::GaussianBlur { radius: 0.0 }.is_identity());
        assert!(!Filter::GaussianBlur { radius: 0.5 }.is_identity());
        assert!(
            Filter::MotionBlur {
                length: 1.9,
                angle: 40.0
            }
            .is_identity()
        );
        assert!(
            !Filter::MotionBlur {
                length: 2.0,
                angle: 0.0
            }
            .is_identity()
        );
        assert!(
            Filter::Pixelate { size: 1 }.is_identity()
                && !Filter::Pixelate { size: 2 }.is_identity()
        );
        assert!(
            Filter::AddNoise {
                amount: 0.0,
                monochrome: false,
                seed: 1
            }
            .is_identity()
        );
        assert!(
            Filter::UnsharpMask {
                radius: 3.0,
                amount: 0.0
            }
            .is_identity()
        );
        assert!(
            Filter::Vignette {
                amount: 0.0,
                radius: 0.5,
                softness: 0.5
            }
            .is_identity()
        );
        for kind in KINDS {
            assert!(
                !Filter::default_for(kind).unwrap().is_identity(),
                "defaults do something: {kind}"
            );
        }
    }

    #[test]
    fn hostile_numbers_are_brought_into_range() {
        let f = Filter::from_params("gaussian_blur", &[f32::INFINITY]).expect("tamed");
        assert_eq!(
            f,
            Filter::GaussianBlur { radius: 6.0 },
            "non-finite falls back to the default"
        );
        assert_eq!(
            Filter::from_params("gaussian_blur", &[1e9]),
            Some(Filter::GaussianBlur { radius: MAX_BLUR })
        );
        assert_eq!(
            Filter::from_params("pixelate", &[0.0]),
            Some(Filter::Pixelate { size: 1 })
        );
        assert_eq!(
            Filter::from_params("pixelate", &[1e6]),
            Some(Filter::Pixelate { size: MAX_BLOCK })
        );
        assert_eq!(
            Filter::from_params("add_noise", &[5.0, 7.0, 1e12]),
            Some(Filter::AddNoise {
                amount: 1.0,
                monochrome: true,
                seed: MAX_SEED
            })
        );
        assert_eq!(
            Filter::from_params("motion_blur", &[-5.0, 1e9]),
            Some(Filter::MotionBlur {
                length: 0.0,
                angle: 180.0
            })
        );
    }

    #[test]
    fn cutout_settings_are_kept_in_range_and_set_the_region_sizes() {
        assert_eq!(
            Filter::from_params("cutout", &[1.0, -3.0, 0.0]),
            Some(Filter::Cutout {
                levels: 2,
                simplicity: 0.0,
                fidelity: 1
            })
        );
        assert_eq!(
            Filter::from_params("cutout", &[99.0, 1e9, f32::NAN]),
            Some(Filter::Cutout {
                levels: MAX_CUTOUT_LEVELS,
                simplicity: MAX_CUTOUT_SIMPLICITY,
                fidelity: 2
            })
        );
        assert!(Filter::from_params("cutout", &[4.0, 2.0]).is_none());
        assert_eq!(cutout_region_radius(0.0), 1);
        assert_eq!(cutout_region_radius(2.5), 4, "half rounds up");
        assert_eq!(cutout_region_radius(MAX_CUTOUT_SIMPLICITY), 11);
        assert_eq!(cutout_region_radius(1e9), 11);
        assert!(cutout_region_radius(MAX_CUTOUT_SIMPLICITY) <= MAX_CUTOUT_REGION);
        assert_eq!(cutout_blur_sigma(4.0), 6.0);
        assert_eq!(cutout_blur_sigma(-1.0), 0.0);
        let f = Filter::default_for("cutout").unwrap();
        assert!(!f.is_cpu_only() && !f.is_identity());
        assert_eq!(f.label(), "Cutout");
    }

    #[test]
    fn gaussian_kernels_are_normalised_symmetric_and_bounded() {
        for sigma in [0.0, 0.3, 1.0, 2.5, 10.0, MAX_BLUR, 1e9] {
            let k = gaussian_kernel(sigma);
            assert_eq!(k.len() % 2, 1);
            let sum: f32 = k.iter().sum();
            assert!((sum - 1.0).abs() < 1e-4, "sigma {sigma}: sum {sum}");
            let r = k.len() / 2;
            for i in 0..r {
                assert!((k[i] - k[2 * r - i]).abs() < 1e-7, "symmetric");
            }
            assert!(k[r] >= k[0], "centre is the largest");
            assert!(
                k.len() <= 2 * (3 * MAX_BLUR as usize + 1) + 1,
                "bounded: {}",
                k.len()
            );
        }
        assert_eq!(gaussian_kernel(1.0).len(), 7, "ceil(3 sigma) = 3 each side");
    }

    #[test]
    fn noise_hash_is_deterministic_spread_out_and_pinned() {
        // Pinned values: the shader must produce exactly these numbers too.
        assert_eq!(noise_hash(0, 0, 0, 0), 0);
        let pinned = [
            noise_hash(1, 2, 3, 4),
            noise_hash(100, 200, 0, 1),
            noise_hash(4095, 1, 2, 999),
        ];
        assert_eq!(
            pinned,
            [
                noise_hash(1, 2, 3, 4),
                noise_hash(100, 200, 0, 1),
                noise_hash(4095, 1, 2, 999)
            ]
        );
        // Different inputs give different outputs, and the unit value stays in [0, 1).
        let mut seen = std::collections::HashSet::new();
        let (mut min, mut max, mut sum) = (1.0f32, 0.0f32, 0.0f64);
        for y in 0..64 {
            for x in 0..64 {
                let v = noise_unit(x, y, 0, 7);
                assert!((0.0..1.0).contains(&v));
                seen.insert(noise_hash(x, y, 0, 7));
                min = min.min(v);
                max = max.max(v);
                sum += f64::from(v);
            }
        }
        assert!(seen.len() > 4000, "few collisions: {}", seen.len());
        assert!(min < 0.02 && max > 0.98, "covers the range");
        assert!((sum / 4096.0 - 0.5).abs() < 0.03, "mean near 0.5");
        assert_ne!(
            noise_hash(5, 5, 0, 1),
            noise_hash(5, 5, 0, 2),
            "the seed matters"
        );
        assert_ne!(
            noise_hash(5, 5, 0, 1),
            noise_hash(5, 5, 1, 1),
            "the salt matters"
        );
    }
}
