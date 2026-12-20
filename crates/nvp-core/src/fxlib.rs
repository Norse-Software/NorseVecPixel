//! The effects library (Effects persona): transitions, generators, keys, distortions and
//! stylisations, and the particle emitter. Every effect is a live filter (`Filter::Fx`) whose
//! settings are a table (`FxInfo::params`), so the panels, the agent commands and the
//! animation inspector are made from the table, and every setting can be keyed by its index
//! (`Prop::Filter(n)`). The CPU reference is `nvp-raster::fxlib`, the GPU version the cases
//! from 32 on in `nvp-gpu`'s `filter.wgsl` (the kind number is the index in `filter::KINDS`).
//!
//! Conventions shared by both renderers (all own designs):
//! * positions are canvas points (pixel centres at half-integers); fractions of the canvas for
//!   centres and points; lengths in canvas pixels;
//! * colours are sRGB 0..=1 and mixed as displayed;
//! * a transition's `progress` is how much of the picture is shown: 0 = none, 1 = all (it then
//!   leaves the picture exactly as it is). Key it from 0 to 1 for "in", from 1 to 0 for "out";
//! * the soft edge of a threshold `v < p` is `clamp((p * (1 + s) - v) / s, 0, 1)` with `s` the
//!   softness (at least 1e-4), so progress 0 shows nothing and 1 everything for any softness;
//! * `clock` is the layer's own time in seconds, written by `anim::pose` (never by a person);
//!   effects that move by themselves (noise, cells, rays, waves, particles) read it.

/// Most numbers an effect stores (a colour takes three).
pub const MAX_FX_PARAMS: usize = 40;

/// What kind of setting a row of the table is. A colour takes three numbers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PKind {
    /// A number between `min` and `max`.
    Num { min: f32, max: f32, def: f32 },
    /// A whole number between `min` and `max`.
    Int { min: f32, max: f32, def: f32 },
    /// One of the named choices (stored as its index).
    Choice {
        options: &'static [&'static str],
        def: u32,
    },
    /// On or off (stored as 0 or 1).
    Switch { def: bool },
    /// An sRGB colour (three numbers 0..=1).
    Colour { def: [f32; 3] },
    /// The layer's own time in seconds, written by the animation (not shown, not keyed).
    Clock,
}

/// One setting of an effect.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PSpec {
    /// Name in agent commands and files (`snake_case`).
    pub id: &'static str,
    /// Name on screen.
    pub label: &'static str,
    pub kind: PKind,
}

impl PSpec {
    /// How many numbers it takes.
    pub fn width(&self) -> usize {
        match self.kind {
            PKind::Colour { .. } => 3,
            _ => 1,
        }
    }

    /// Whether a person sets it (the clock is written by the animation).
    pub fn shown(&self) -> bool {
        !matches!(self.kind, PKind::Clock)
    }

    /// The default numbers.
    fn defaults(&self, out: &mut Vec<f32>) {
        match self.kind {
            PKind::Num { def, .. } | PKind::Int { def, .. } => out.push(def),
            PKind::Choice { def, .. } => out.push(def as f32),
            PKind::Switch { def } => out.push(if def { 1.0 } else { 0.0 }),
            PKind::Colour { def } => out.extend(def),
            PKind::Clock => out.push(0.0),
        }
    }

    /// One number of it brought into range (`j` = which of a colour's three).
    pub fn tame(&self, v: f32, j: usize) -> f32 {
        let fin = |lo: f32, hi: f32, d: f32| if v.is_finite() { v.clamp(lo, hi) } else { d };
        match self.kind {
            PKind::Num { min, max, def } => fin(min, max, def),
            PKind::Int { min, max, def } => fin(min, max, def).round(),
            PKind::Choice { options, def } => {
                fin(0.0, (options.len() - 1) as f32, def as f32).round()
            }
            PKind::Switch { def } => {
                if fin(0.0, 1.0, if def { 1.0 } else { 0.0 }) >= 0.5 {
                    1.0
                } else {
                    0.0
                }
            }
            PKind::Colour { def } => fin(0.0, 1.0, def[j.min(2)]),
            PKind::Clock => fin(-MAX_CLOCK, MAX_CLOCK, 0.0),
        }
    }
}

/// Longest clock in seconds (about 11.5 days); far beyond any timeline.
pub const MAX_CLOCK: f32 = 1_000_000.0;

/// Where an effect is listed in the browser.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Category {
    Transition,
    Generate,
    Keying,
    Distort,
    Stylise,
    Particles,
}

impl Category {
    pub const ALL: [Category; 6] = [
        Category::Transition,
        Category::Generate,
        Category::Keying,
        Category::Distort,
        Category::Stylise,
        Category::Particles,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Category::Transition => "transition",
            Category::Generate => "generate",
            Category::Keying => "keying",
            Category::Distort => "distort",
            Category::Stylise => "stylise",
            Category::Particles => "particles",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Category::Transition => "Transitions",
            Category::Generate => "Generate",
            Category::Keying => "Keying and matte",
            Category::Distort => "Distort",
            Category::Stylise => "Stylise",
            Category::Particles => "Particles",
        }
    }

    pub fn parse(s: &str) -> Option<Category> {
        Category::ALL.into_iter().find(|c| c.id() == s.trim())
    }
}

/// The effects of the library. The order is the order of `filter::KINDS` from index
/// `FIRST_KIND` on (the GPU's kind numbers): append new ones at the end.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FxKind {
    Dissolve,
    LinearWipe,
    ShapeWipe,
    ClockWipe,
    Slide,
    ZoomIn,
    BlurDissolve,
    LumaWipe,
    FoldAway,
    Ramp,
    FourColour,
    Checkerboard,
    Grid,
    FractalNoise,
    Cells,
    Rays,
    ChromaKey,
    LumaKey,
    ColourRangeKey,
    MatteChoke,
    Displace,
    WaveWarp,
    RgbSplit,
    Scanlines,
    Halftone,
    Particles,
}

/// Index in `filter::KINDS` of the first library effect.
pub const FIRST_KIND: usize = 32;

/// The table row of one effect.
#[derive(Clone, Copy, Debug)]
pub struct FxInfo {
    pub kind: FxKind,
    pub id: &'static str,
    pub label: &'static str,
    pub category: Category,
    /// One sentence for the browser and the agent.
    pub help: &'static str,
    pub params: &'static [PSpec],
}

const fn num(id: &'static str, label: &'static str, min: f32, max: f32, def: f32) -> PSpec {
    PSpec {
        id,
        label,
        kind: PKind::Num { min, max, def },
    }
}

const fn int(id: &'static str, label: &'static str, min: f32, max: f32, def: f32) -> PSpec {
    PSpec {
        id,
        label,
        kind: PKind::Int { min, max, def },
    }
}

const fn choice(
    id: &'static str,
    label: &'static str,
    options: &'static [&'static str],
    def: u32,
) -> PSpec {
    PSpec {
        id,
        label,
        kind: PKind::Choice { options, def },
    }
}

const fn switch(id: &'static str, label: &'static str, def: bool) -> PSpec {
    PSpec {
        id,
        label,
        kind: PKind::Switch { def },
    }
}

const fn colour(id: &'static str, label: &'static str, def: [f32; 3]) -> PSpec {
    PSpec {
        id,
        label,
        kind: PKind::Colour { def },
    }
}

const CLOCK: PSpec = PSpec {
    id: "clock",
    label: "Clock",
    kind: PKind::Clock,
};

const PROGRESS: PSpec = num("progress", "Progress", 0.0, 1.0, 0.5);
const OPACITY: PSpec = num("opacity", "Opacity", 0.0, 1.0, 1.0);
const CX: PSpec = num("center_x", "Centre X", -1.0, 2.0, 0.5);
const CY: PSpec = num("center_y", "Centre Y", -1.0, 2.0, 0.5);
const SEED: PSpec = int("seed", "Seed", 0.0, 1_000_000.0, 1.0);
const EVOLUTION: PSpec = num("evolution", "Evolution", -100_000.0, 100_000.0, 0.0);
const SPEED: PSpec = num("speed", "Speed", -100.0, 100.0, 0.5);

/// Largest particle count alive at once.
pub const MAX_PARTICLES: usize = 50_000;

/// The table. The order of the rows is the order of `FxKind`.
pub const LIBRARY: &[FxInfo] = &[
    FxInfo {
        kind: FxKind::Dissolve,
        id: "dissolve",
        label: "Dissolve",
        category: Category::Transition,
        help: "Shows the picture speck by speck, in blocks or in soft blobs.",
        params: &[
            PROGRESS,
            choice("style", "Style", &["Specks", "Blocks", "Blobs"], 0),
            num("size", "Size", 1.0, 400.0, 12.0),
            num("softness", "Softness", 0.0, 1.0, 0.1),
            SEED,
        ],
    },
    FxInfo {
        kind: FxKind::LinearWipe,
        id: "linear_wipe",
        label: "Linear Wipe",
        category: Category::Transition,
        help: "A straight edge sweeps across and reveals the picture.",
        params: &[
            PROGRESS,
            num("angle", "Angle", -360.0, 360.0, 0.0),
            num("feather", "Feather", 0.0, 2000.0, 20.0),
        ],
    },
    FxInfo {
        kind: FxKind::ShapeWipe,
        id: "shape_wipe",
        label: "Iris Wipe",
        category: Category::Transition,
        help: "A circle, square or diamond grows from a point and reveals the picture.",
        params: &[
            PROGRESS,
            choice("shape", "Shape", &["Circle", "Square", "Diamond"], 0),
            CX,
            CY,
            num("feather", "Feather", 0.0, 2000.0, 20.0),
        ],
    },
    FxInfo {
        kind: FxKind::ClockWipe,
        id: "clock_wipe",
        label: "Clock Wipe",
        category: Category::Transition,
        help: "A hand sweeps round a centre and reveals the picture.",
        params: &[
            PROGRESS,
            num("start_angle", "Start angle", -360.0, 360.0, -90.0),
            CX,
            CY,
            num("feather", "Feather", 0.0, 90.0, 2.0),
            switch("reverse", "Anticlockwise", false),
        ],
    },
    FxInfo {
        kind: FxKind::Slide,
        id: "slide",
        label: "Slide In",
        category: Category::Transition,
        help: "The picture slides in from outside; turn the angle round to push it out.",
        params: &[
            PROGRESS,
            num("angle", "Direction", -360.0, 360.0, 0.0),
            num("distance", "Distance", 0.0, 400.0, 100.0),
        ],
    },
    FxInfo {
        kind: FxKind::ZoomIn,
        id: "zoom_in",
        label: "Zoom In",
        category: Category::Transition,
        help: "The picture grows from a small size (or shrinks from a large one) into place.",
        params: &[
            PROGRESS,
            num("start_scale", "Start size", 0.0, 10.0, 0.0),
            CX,
            CY,
            switch("fade", "Fade in", true),
        ],
    },
    FxInfo {
        kind: FxKind::BlurDissolve,
        id: "blur_dissolve",
        label: "Blur Dissolve",
        category: Category::Transition,
        help: "The picture fades in from a blur.",
        params: &[PROGRESS, num("radius", "Blur", 0.0, 100.0, 24.0)],
    },
    FxInfo {
        kind: FxKind::LumaWipe,
        id: "luma_wipe",
        label: "Brightness Wipe",
        category: Category::Transition,
        help: "Reveals the picture in the order of a brightness map: its own brightness, a ramp, a radial ramp or clouds.",
        params: &[
            PROGRESS,
            choice(
                "source",
                "Map",
                &["Picture brightness", "Ramp", "Radial ramp", "Clouds"],
                1,
            ),
            num("angle", "Angle", -360.0, 360.0, 0.0),
            num("softness", "Softness", 0.0, 1.0, 0.1),
            switch("invert", "Invert", false),
            num("scale", "Cloud size", 4.0, 2000.0, 120.0),
            SEED,
        ],
    },
    FxInfo {
        kind: FxKind::FoldAway,
        id: "fold_away",
        label: "Fold Away",
        category: Category::Transition,
        help: "The picture folds back over itself along a moving line, showing its back.",
        params: &[
            PROGRESS,
            num("angle", "Angle", -360.0, 360.0, 0.0),
            num("shade", "Shade", 0.0, 1.0, 0.5),
            colour("back", "Back colour", [0.95, 0.93, 0.88]),
            num("back_opacity", "Back colour amount", 0.0, 1.0, 0.6),
        ],
    },
    FxInfo {
        kind: FxKind::Ramp,
        id: "ramp",
        label: "Colour Ramp",
        category: Category::Generate,
        help: "A two-colour linear or radial ramp between two points.",
        params: &[
            choice("shape", "Shape", &["Linear", "Radial"], 0),
            num("start_x", "Start X", -1.0, 2.0, 0.0),
            num("start_y", "Start Y", -1.0, 2.0, 0.5),
            num("end_x", "End X", -1.0, 2.0, 1.0),
            num("end_y", "End Y", -1.0, 2.0, 0.5),
            colour("start_color", "Start colour", [0.05, 0.05, 0.2]),
            colour("end_color", "End colour", [0.95, 0.55, 0.2]),
            OPACITY,
        ],
    },
    FxInfo {
        kind: FxKind::FourColour,
        id: "four_colour",
        label: "Four-Point Colour",
        category: Category::Generate,
        help: "Four colours at four points blended into each other.",
        params: &[
            num("x1", "Point 1 X", -1.0, 2.0, 0.1),
            num("y1", "Point 1 Y", -1.0, 2.0, 0.1),
            colour("color1", "Point 1 colour", [0.95, 0.3, 0.35]),
            num("x2", "Point 2 X", -1.0, 2.0, 0.9),
            num("y2", "Point 2 Y", -1.0, 2.0, 0.1),
            colour("color2", "Point 2 colour", [0.98, 0.8, 0.2]),
            num("x3", "Point 3 X", -1.0, 2.0, 0.1),
            num("y3", "Point 3 Y", -1.0, 2.0, 0.9),
            colour("color3", "Point 3 colour", [0.2, 0.5, 0.95]),
            num("x4", "Point 4 X", -1.0, 2.0, 0.9),
            num("y4", "Point 4 Y", -1.0, 2.0, 0.9),
            colour("color4", "Point 4 colour", [0.3, 0.85, 0.5]),
            num("blend", "Blend", 0.5, 8.0, 2.0),
            OPACITY,
        ],
    },
    FxInfo {
        kind: FxKind::Checkerboard,
        id: "checkerboard",
        label: "Checkerboard",
        category: Category::Generate,
        help: "Squares of two colours.",
        params: &[
            num("size", "Square size", 2.0, 2000.0, 40.0),
            num("angle", "Angle", -360.0, 360.0, 0.0),
            num("offset_x", "Offset X", -100_000.0, 100_000.0, 0.0),
            num("offset_y", "Offset Y", -100_000.0, 100_000.0, 0.0),
            colour("color_a", "First colour", [0.1, 0.1, 0.1]),
            colour("color_b", "Second colour", [0.9, 0.9, 0.9]),
            OPACITY,
        ],
    },
    FxInfo {
        kind: FxKind::Grid,
        id: "grid",
        label: "Grid",
        category: Category::Generate,
        help: "Lines of a square grid over a background.",
        params: &[
            num("size", "Cell size", 2.0, 2000.0, 50.0),
            num("width", "Line width", 0.0, 200.0, 2.0),
            num("angle", "Angle", -360.0, 360.0, 0.0),
            num("offset_x", "Offset X", -100_000.0, 100_000.0, 0.0),
            num("offset_y", "Offset Y", -100_000.0, 100_000.0, 0.0),
            colour("line_color", "Line colour", [1.0, 1.0, 1.0]),
            num("line_opacity", "Line opacity", 0.0, 1.0, 1.0),
            colour("background", "Background colour", [0.1, 0.12, 0.2]),
            num("background_opacity", "Background opacity", 0.0, 1.0, 0.0),
        ],
    },
    FxInfo {
        kind: FxKind::FractalNoise,
        id: "fractal_noise",
        label: "Fractal Clouds",
        category: Category::Generate,
        help: "Clouds of layered noise between two colours; they drift on their own over time.",
        params: &[
            num("scale", "Size", 4.0, 4000.0, 160.0),
            int("detail", "Detail", 1.0, 8.0, 5.0),
            num("roughness", "Roughness", 0.0, 1.0, 0.5),
            num("contrast", "Contrast", 0.0, 4.0, 1.0),
            num("brightness", "Brightness", -1.0, 1.0, 0.0),
            choice("style", "Style", &["Soft", "Turbulent", "Ridged"], 0),
            EVOLUTION,
            SPEED,
            SEED,
            colour("color_a", "Dark colour", [0.0, 0.0, 0.0]),
            colour("color_b", "Light colour", [1.0, 1.0, 1.0]),
            OPACITY,
            CLOCK,
        ],
    },
    FxInfo {
        kind: FxKind::Cells,
        id: "cells",
        label: "Cells",
        category: Category::Generate,
        help: "Cells around scattered points: distance shading, cell walls or flat colours; the points wander over time.",
        params: &[
            num("scale", "Cell size", 4.0, 2000.0, 60.0),
            choice("style", "Style", &["Distance", "Walls", "Flat cells"], 0),
            EVOLUTION,
            SPEED,
            SEED,
            colour("color_a", "First colour", [0.05, 0.1, 0.2]),
            colour("color_b", "Second colour", [0.6, 0.9, 1.0]),
            OPACITY,
            CLOCK,
        ],
    },
    FxInfo {
        kind: FxKind::Rays,
        id: "rays",
        label: "Rays",
        category: Category::Generate,
        help: "Light rays from a centre, or straight stripes; they turn or roll over time.",
        params: &[
            choice("style", "Style", &["From a centre", "Stripes"], 0),
            CX,
            CY,
            int("count", "Count", 1.0, 200.0, 12.0),
            num("width", "Width", 0.0, 1.0, 0.4),
            num("softness", "Softness", 0.0, 1.0, 0.2),
            num("rotation", "Rotation", -360.0, 360.0, 0.0),
            num("speed", "Turn speed", -360.0, 360.0, 10.0),
            colour("color", "Colour", [1.0, 0.95, 0.7]),
            num("opacity", "Opacity", 0.0, 1.0, 0.6),
            CLOCK,
        ],
    },
    FxInfo {
        kind: FxKind::ChromaKey,
        id: "chroma_key",
        label: "Colour Screen Key",
        category: Category::Keying,
        help: "Removes a backing colour (green or blue screen) and pulls its colour cast off the edges.",
        params: &[
            colour("key", "Key colour", [0.1, 0.8, 0.2]),
            num("tolerance", "Tolerance", 0.0, 1.0, 0.15),
            num("softness", "Softness", 0.0, 1.0, 0.1),
            num("spill", "Spill removal", 0.0, 1.0, 0.5),
        ],
    },
    FxInfo {
        kind: FxKind::LumaKey,
        id: "luma_key",
        label: "Brightness Key",
        category: Category::Keying,
        help: "Removes the dark or the bright parts of the picture.",
        params: &[
            num("threshold", "Threshold", 0.0, 1.0, 0.2),
            num("softness", "Softness", 0.0, 1.0, 0.1),
            choice("keep", "Keep", &["Bright parts", "Dark parts"], 0),
        ],
    },
    FxInfo {
        kind: FxKind::ColourRangeKey,
        id: "colour_range_key",
        label: "Colour Range Key",
        category: Category::Keying,
        help: "Removes (or keeps) the colours near one colour by hue, saturation and lightness.",
        params: &[
            colour("color", "Colour", [0.2, 0.4, 0.9]),
            num("hue", "Hue range", 0.0, 180.0, 20.0),
            num("saturation", "Saturation range", 0.0, 1.0, 0.4),
            num("lightness", "Lightness range", 0.0, 1.0, 0.4),
            num("softness", "Softness", 0.0, 1.0, 0.2),
            switch("invert", "Keep only the range", false),
        ],
    },
    FxInfo {
        kind: FxKind::MatteChoke,
        id: "matte_choke",
        label: "Matte Choke",
        category: Category::Keying,
        help: "Cleans a matte: softens its edge and pulls it in (choke) or pushes it out (spread).",
        params: &[
            num("softness", "Softness", 0.0, 50.0, 2.0),
            num("choke", "Choke", -1.0, 1.0, 0.3),
        ],
    },
    FxInfo {
        kind: FxKind::Displace,
        id: "displace",
        label: "Displace",
        category: Category::Distort,
        help: "Moves pixels by a map: the picture's own brightness or drifting clouds.",
        params: &[
            num("amount_x", "Shift X", -200.0, 200.0, 12.0),
            num("amount_y", "Shift Y", -200.0, 200.0, 12.0),
            choice("source", "Map", &["Picture brightness", "Clouds"], 1),
            num("scale", "Cloud size", 4.0, 2000.0, 80.0),
            SEED,
            EVOLUTION,
            SPEED,
            CLOCK,
        ],
    },
    FxInfo {
        kind: FxKind::WaveWarp,
        id: "wave_warp",
        label: "Wave Warp",
        category: Category::Distort,
        help: "Waves that travel through the picture and bend it sideways.",
        params: &[
            num("amplitude", "Height", 0.0, 200.0, 10.0),
            num("wavelength", "Length", 4.0, 2000.0, 80.0),
            num("angle", "Direction", -360.0, 360.0, 0.0),
            num("speed", "Speed", -20.0, 20.0, 1.0),
            num("phase", "Phase", -360.0, 360.0, 0.0),
            choice("shape", "Shape", &["Smooth", "Zigzag", "Steps"], 0),
            CLOCK,
        ],
    },
    FxInfo {
        kind: FxKind::RgbSplit,
        id: "rgb_split",
        label: "Colour Fringe",
        category: Category::Stylise,
        help: "Pulls the red and blue parts apart, along a direction or out from a centre.",
        params: &[
            num("amount", "Amount", 0.0, 100.0, 6.0),
            num("angle", "Angle", -360.0, 360.0, 0.0),
            choice("mode", "Mode", &["Along a line", "From a centre"], 0),
            CX,
            CY,
        ],
    },
    FxInfo {
        kind: FxKind::Scanlines,
        id: "scanlines",
        label: "Old Screen",
        category: Category::Stylise,
        help: "Scan lines, a curved screen, dark corners and flicker.",
        params: &[
            num("spacing", "Line spacing", 2.0, 100.0, 4.0),
            num("thickness", "Line thickness", 0.0, 1.0, 0.5),
            num("darkness", "Line darkness", 0.0, 1.0, 0.4),
            num("curvature", "Curvature", 0.0, 1.0, 0.2),
            num("vignette", "Dark corners", 0.0, 1.0, 0.4),
            num("flicker", "Flicker", 0.0, 1.0, 0.1),
            num("roll", "Roll speed", -1000.0, 1000.0, 20.0),
            CLOCK,
        ],
    },
    FxInfo {
        kind: FxKind::Halftone,
        id: "halftone",
        label: "Print Dots",
        category: Category::Stylise,
        help: "Turns the picture into printed dots or lines whose size follows its darkness.",
        params: &[
            num("size", "Cell size", 2.0, 200.0, 8.0),
            num("angle", "Angle", -360.0, 360.0, 45.0),
            choice("style", "Style", &["Dots", "Lines"], 0),
            choice(
                "colours",
                "Colours",
                &["Ink on paper", "Picture colours"],
                0,
            ),
            colour("ink", "Ink colour", [0.05, 0.05, 0.08]),
            colour("paper", "Paper colour", [0.97, 0.95, 0.9]),
        ],
    },
    FxInfo {
        kind: FxKind::Particles,
        id: "particles",
        label: "Particle Emitter",
        category: Category::Particles,
        help: "Particles born at an emitter that fly, fall, wobble, grow, fade and change colour; repeatable from a seed.",
        params: &[
            choice("emitter", "Emitter", &["Point", "Line", "Circle", "Box"], 0),
            num("x", "Emitter X", -1.0, 2.0, 0.5),
            num("y", "Emitter Y", -1.0, 2.0, 0.7),
            num("emitter_width", "Emitter width", 0.0, 4000.0, 100.0),
            num("emitter_height", "Emitter height", 0.0, 4000.0, 100.0),
            num("rate", "Birth rate", 0.0, 50_000.0, 60.0),
            num("lifetime", "Lifetime", 0.05, 30.0, 2.0),
            num("speed", "Speed", 0.0, 5000.0, 220.0),
            num("direction", "Direction", -360.0, 360.0, -90.0),
            num("spread", "Spread", 0.0, 360.0, 40.0),
            num("gravity", "Gravity", -5000.0, 5000.0, 150.0),
            num("turbulence", "Wobble", 0.0, 2000.0, 20.0),
            num("size_start", "Size at birth", 0.0, 500.0, 10.0),
            num("size_end", "Size at end", 0.0, 500.0, 2.0),
            num("opacity_start", "Opacity at birth", 0.0, 1.0, 1.0),
            num("opacity_end", "Opacity at end", 0.0, 1.0, 0.0),
            colour("color_start", "Birth colour", [1.0, 0.85, 0.3]),
            colour("color_end", "End colour", [0.9, 0.2, 0.1]),
            choice(
                "shape",
                "Shape",
                &["Soft dot", "Dot", "Square", "Ring", "Spark"],
                0,
            ),
            num("variation", "Size variation", 0.0, 1.0, 0.3),
            SEED,
            CLOCK,
        ],
    },
];

impl FxKind {
    /// Every effect, in table order.
    pub fn all() -> impl Iterator<Item = FxKind> {
        LIBRARY.iter().map(|i| i.kind)
    }

    pub fn info(self) -> &'static FxInfo {
        &LIBRARY[self as usize]
    }

    pub fn id(self) -> &'static str {
        self.info().id
    }

    pub fn parse(id: &str) -> Option<FxKind> {
        LIBRARY.iter().find(|i| i.id == id).map(|i| i.kind)
    }

    /// Index in `filter::KINDS` (and the GPU's kind number).
    pub fn kind_index(self) -> usize {
        FIRST_KIND + self as usize
    }

    /// How many numbers it stores.
    pub fn count(self) -> usize {
        self.info().params.iter().map(PSpec::width).sum()
    }
}

/// A library effect: its kind and its numbers (`params` order of the table; unused slots 0).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fx {
    pub kind: FxKind,
    pub p: [f32; MAX_FX_PARAMS],
}

impl Fx {
    /// The effect with its default settings.
    pub fn new(kind: FxKind) -> Fx {
        let mut v = Vec::with_capacity(MAX_FX_PARAMS);
        for s in kind.info().params {
            s.defaults(&mut v);
        }
        let mut p = [0.0; MAX_FX_PARAMS];
        p[..v.len()].copy_from_slice(&v);
        Fx { kind, p }
    }

    /// The numbers, for saving, animating and the GPU.
    pub fn params(&self) -> Vec<f32> {
        self.p[..self.kind.count()].to_vec()
    }

    /// Rebuilds from numbers, each brought into range (`None` for a wrong count).
    pub fn from_params(kind: FxKind, v: &[f32]) -> Option<Fx> {
        if v.len() != kind.count() {
            return None;
        }
        let mut p = [0.0; MAX_FX_PARAMS];
        let mut i = 0;
        for s in kind.info().params {
            for j in 0..s.width() {
                p[i] = s.tame(v[i], j);
                i += 1;
            }
        }
        Some(Fx { kind, p })
    }

    /// Where the setting `id` starts in the numbers, and its row.
    pub fn slot(kind: FxKind, id: &str) -> Option<(usize, &'static PSpec)> {
        let mut i = 0;
        for s in kind.info().params {
            if s.id == id {
                return Some((i, s));
            }
            i += s.width();
        }
        None
    }

    /// The number of setting `id` (the first of a colour).
    pub fn get(&self, id: &str) -> f32 {
        Fx::slot(self.kind, id).map_or(0.0, |(i, _)| self.p[i])
    }

    /// The colour of setting `id`.
    pub fn colour(&self, id: &str) -> [f32; 3] {
        Fx::slot(self.kind, id).map_or([0.0; 3], |(i, _)| [self.p[i], self.p[i + 1], self.p[i + 2]])
    }

    /// Sets setting `id` (brought into range); false when there is no such setting.
    pub fn set(&mut self, id: &str, v: f32) -> bool {
        match Fx::slot(self.kind, id) {
            Some((i, s)) => {
                self.p[i] = s.tame(v, 0);
                true
            }
            None => false,
        }
    }

    /// Sets colour setting `id`.
    pub fn set_colour(&mut self, id: &str, c: [f32; 3]) -> bool {
        match Fx::slot(self.kind, id) {
            Some((i, s)) if s.width() == 3 => {
                for j in 0..3 {
                    self.p[i + j] = s.tame(c[j], j);
                }
                true
            }
            _ => false,
        }
    }

    /// Index of the clock among the numbers, for effects that move by themselves.
    pub fn clock_slot(kind: FxKind) -> Option<usize> {
        Fx::slot(kind, "clock").map(|(i, _)| i)
    }

    /// Writes the layer's own time; true when it changed.
    pub fn set_clock(&mut self, seconds: f32) -> bool {
        match Fx::clock_slot(self.kind) {
            Some(i) => {
                let v = if seconds.is_finite() {
                    seconds.clamp(-MAX_CLOCK, MAX_CLOCK)
                } else {
                    0.0
                };
                let changed = self.p[i] != v;
                self.p[i] = v;
                changed
            }
            None => false,
        }
    }

    /// Whether the effect leaves the picture exactly as it is.
    pub fn is_identity(&self) -> bool {
        use FxKind::*;
        match self.kind {
            Dissolve | LinearWipe | ShapeWipe | ClockWipe | Slide | ZoomIn | BlurDissolve
            | LumaWipe | FoldAway => self.get("progress") >= 1.0,
            Ramp | FourColour | Checkerboard | FractalNoise | Cells => self.get("opacity") <= 0.0,
            Grid => self.get("line_opacity") <= 0.0 && self.get("background_opacity") <= 0.0,
            Rays => self.get("opacity") <= 0.0,
            ChromaKey | LumaKey | ColourRangeKey => false,
            MatteChoke => self.get("softness") <= 0.0 && self.get("choke") == 0.0,
            Displace => self.get("amount_x") == 0.0 && self.get("amount_y") == 0.0,
            WaveWarp => self.get("amplitude") <= 0.0,
            RgbSplit => self.get("amount") <= 0.0,
            Scanlines => {
                self.get("darkness") <= 0.0
                    && self.get("curvature") <= 0.0
                    && self.get("vignette") <= 0.0
                    && self.get("flicker") <= 0.0
            }
            Halftone => false,
            Particles => {
                self.get("rate") <= 0.0
                    || self.get("opacity_start").max(self.get("opacity_end")) <= 0.0
            }
        }
    }

    /// Settings a person sets (the clock left out), with their first number's index.
    pub fn shown_params(kind: FxKind) -> impl Iterator<Item = (usize, &'static PSpec)> {
        let mut i = 0;
        kind.info().params.iter().filter_map(move |s| {
            let at = i;
            i += s.width();
            s.shown().then_some((at, s))
        })
    }

    /// The label of number `n` (for the animation inspector): "Colour 1 (green)" for colours.
    pub fn param_label(kind: FxKind, n: usize) -> Option<String> {
        let mut i = 0;
        for s in kind.info().params {
            if n < i + s.width() {
                return Some(if s.width() == 3 {
                    let c = ["red", "green", "blue"][n - i];
                    format!("{} ({c})", s.label)
                } else {
                    s.label.to_string()
                });
            }
            i += s.width();
        }
        None
    }
}

// ---------------------------------------------------------------------------------------------
// Pieces both renderers share bit for bit (the WGSL versions are in filter.wgsl).

/// Smooth value noise (bilinear lattice values with a smoothstep), the same as
/// `nvp-raster::fill_layer::value_noise` and the shader's `value_noise`.
pub fn value_noise(px: f32, py: f32, salt: u32, seed: u32) -> f32 {
    use crate::filter::noise_unit;
    let (fx, fy) = (px.floor(), py.floor());
    let (ax, ay) = (px - fx, py - fy);
    let (ix, iy) = (fx as i32 as u32, fy as i32 as u32);
    let v00 = noise_unit(ix, iy, salt, seed);
    let v10 = noise_unit(ix.wrapping_add(1), iy, salt, seed);
    let v01 = noise_unit(ix, iy.wrapping_add(1), salt, seed);
    let v11 = noise_unit(ix.wrapping_add(1), iy.wrapping_add(1), salt, seed);
    let sx = ax * ax * (3.0 - 2.0 * ax);
    let sy = ay * ay * (3.0 - 2.0 * ay);
    let top = v00 + (v10 - v00) * sx;
    let bottom = v01 + (v11 - v01) * sx;
    top + (bottom - top) * sy
}

/// Value noise that changes smoothly with `ev` (a third axis): two slices mixed by a
/// smoothstep of the fraction.
pub fn moving_noise(px: f32, py: f32, ev: f32, salt: u32, seed: u32) -> f32 {
    let z0 = ev.floor();
    let f = ev - z0;
    let s = f * f * (3.0 - 2.0 * f);
    let zs = (z0 as i32 as u32).wrapping_mul(7919);
    let a = value_noise(px, py, salt.wrapping_add(zs), seed);
    let b = value_noise(px, py, salt.wrapping_add(zs).wrapping_add(7919), seed);
    a + (b - a) * s
}

/// Layered moving noise: `octaves` layers, each twice as fine and `roughness` times as strong;
/// `style` 0 soft, 1 turbulent (folded), 2 ridged. Result about 0..1.
pub fn fractal(
    px: f32,
    py: f32,
    ev: f32,
    octaves: u32,
    roughness: f32,
    style: u32,
    seed: u32,
) -> f32 {
    let mut sum = 0.0f32;
    let mut norm = 0.0f32;
    let mut amp = 1.0f32;
    let mut freq = 1.0f32;
    for o in 0..octaves.clamp(1, 8) {
        let n = moving_noise(px * freq, py * freq, ev, o.wrapping_mul(131), seed);
        let v = match style {
            1 => (2.0 * n - 1.0).abs(),
            2 => 1.0 - (2.0 * n - 1.0).abs(),
            _ => n,
        };
        sum += amp * v;
        norm += amp;
        amp *= roughness;
        freq *= 2.0;
    }
    sum / norm.max(1e-6)
}

/// The soft threshold of transitions: how much of a point with map value `v` shows at
/// `progress` with `softness` (see the module comment).
pub fn reveal(progress: f32, v: f32, softness: f32) -> f32 {
    let s = softness.max(1e-4);
    ((progress * (1.0 + s) - v) / s).clamp(0.0, 1.0)
}

/// Half the extent of the canvas along direction (`c`, `s`).
pub fn half_extent(w: f32, h: f32, c: f32, s: f32) -> f32 {
    ((c.abs() * w + s.abs() * h) / 2.0).max(0.5)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_matches_the_kinds_and_every_default_round_trips() {
        for (i, info) in LIBRARY.iter().enumerate() {
            assert_eq!(info.kind as usize, i, "table order: {}", info.id);
            assert!(info.kind.count() <= MAX_FX_PARAMS, "{}", info.id);
            let fx = Fx::new(info.kind);
            assert_eq!(Fx::from_params(info.kind, &fx.params()), Some(fx));
            assert!(!fx.is_identity(), "defaults do something: {}", info.id);
            assert_eq!(FxKind::parse(info.id), Some(info.kind));
            assert_eq!(
                crate::filter::KINDS[info.kind.kind_index()],
                info.id,
                "KINDS lists the library in order"
            );
            // Ids are unique within a kind.
            let mut ids: Vec<&str> = info.params.iter().map(|s| s.id).collect();
            ids.sort_unstable();
            ids.dedup();
            assert_eq!(ids.len(), info.params.len(), "{}", info.id);
        }
        assert_eq!(
            crate::filter::KINDS.len(),
            FIRST_KIND + LIBRARY.len() + 1,
            "every library effect has a kind (and the colour transform comes after them)"
        );
    }

    #[test]
    fn hostile_numbers_are_brought_into_range() {
        for info in LIBRARY {
            let n = info.kind.count();
            for bad in [f32::NAN, f32::INFINITY, -f32::INFINITY, 1e30, -1e30] {
                let fx = Fx::from_params(info.kind, &vec![bad; n]).expect("count fits");
                for (i, v) in fx.params().iter().enumerate() {
                    assert!(v.is_finite(), "{} slot {i}", info.id);
                }
                assert_eq!(fx.params().len(), n);
            }
            assert!(Fx::from_params(info.kind, &vec![0.0; n + 1]).is_none());
        }
        let mut fx = Fx::new(FxKind::Particles);
        assert!(fx.set("rate", 1e12));
        assert_eq!(fx.get("rate"), 50_000.0);
        assert!(!fx.set("nope", 1.0));
        assert!(fx.set_clock(2.5));
        assert!(!fx.set_clock(2.5), "same time: no change");
        assert!(fx.set_clock(f32::NAN));
        assert_eq!(fx.get("clock"), 0.0);
        assert!(Fx::new(FxKind::Ramp).clock_slot_none());
    }

    impl Fx {
        fn clock_slot_none(&self) -> bool {
            Fx::clock_slot(self.kind).is_none()
        }
    }

    #[test]
    fn transitions_are_identity_when_fully_shown() {
        for k in [
            FxKind::Dissolve,
            FxKind::Slide,
            FxKind::FoldAway,
            FxKind::BlurDissolve,
        ] {
            let mut fx = Fx::new(k);
            fx.set("progress", 1.0);
            assert!(fx.is_identity());
            fx.set("progress", 0.999);
            assert!(!fx.is_identity());
        }
        assert_eq!(reveal(0.0, 0.0, 0.0), 0.0);
        assert_eq!(reveal(1.0, 0.9999, 0.0), 1.0);
        assert_eq!(reveal(1.0, 0.99, 0.5), 1.0);
        assert_eq!(reveal(0.0, 0.0, 0.5), 0.0);
    }

    #[test]
    fn noise_is_smooth_bounded_and_moves_with_evolution() {
        let a = moving_noise(3.3, 4.4, 0.0, 0, 5);
        let b = moving_noise(3.3, 4.4, 0.5, 0, 5);
        let c = moving_noise(3.3, 4.4, 1.0, 0, 5);
        assert!((0.0..1.0).contains(&a) && (0.0..1.0).contains(&c));
        assert_ne!(a, c);
        assert!(b >= a.min(c) - 1e-6 && b <= a.max(c) + 1e-6);
        for style in 0..3 {
            let v = fractal(10.5, -3.25, 2.7, 8, 0.7, style, 9);
            assert!((0.0..=1.0).contains(&v), "style {style}: {v}");
        }
        // Far-away points and negative coordinates stay finite.
        assert!(fractal(-1e7, 1e7, -1e5, 5, 1.0, 1, 3).is_finite());
    }

    #[test]
    fn labels_name_every_number() {
        assert_eq!(
            Fx::param_label(FxKind::Ramp, 5).as_deref(),
            Some("Start colour (red)")
        );
        assert_eq!(Fx::param_label(FxKind::Ramp, 0).as_deref(), Some("Shape"));
        assert!(Fx::param_label(FxKind::Ramp, 99).is_none());
        let shown: Vec<_> = Fx::shown_params(FxKind::Rays).map(|(_, s)| s.id).collect();
        assert!(!shown.contains(&"clock") && shown.contains(&"count"));
    }
}
