//! Text animators: per-letter (or per-word, per-line) changes of position, scale, rotation,
//! opacity, colour, letter spacing and blur, weighted by a range selector.
//!
//! The selector gives every unit (character, word or line) an AMOUNT from 0 to 1: the units
//! are spread evenly over 0..1 (unit i of n covers i/n .. (i + 1)/n), the selector's range is
//! `start + offset .. end + offset`, and its shape says how the amount follows the unit's
//! place in the range:
//! * square: the share of the unit inside the range (1 inside, 0 outside, a part at the edges),
//! * ramp up / ramp down: rising from 0 at the start of the range to 1 at its end (or falling);
//!   units past the end keep 1 (or 0),
//! * triangle: 0 at both ends of the range, 1 in its middle,
//! * smooth: like the triangle with a rounded (raised cosine) top.
//!
//! A unit's change is the animator's values scaled by its amount: an offset of `position *
//! amount`, a scale of `1 + (scale - 1) * amount`, opacity `1 + (opacity - 1) * amount` (times
//! the letter's own), the colour mixed in by `amount * colour alpha`, letter spacing added up
//! for every unit before, and a blur of `blur * amount` pixels. Several animators multiply or
//! add up in order. Everything is pure and the same on every machine.

/// Most animators on one text.
pub const MAX_ANIMATORS: usize = 8;

/// Room (pixels) around a text with animators for letters moved, scaled or blurred out of its
/// box. Fixed, so animating the settings never moves the picture.
pub const ANIMATOR_PADDING: u32 = 256;

/// The shape of a range selector.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SelShape {
    #[default]
    Square,
    RampUp,
    RampDown,
    Triangle,
    Smooth,
}

impl SelShape {
    pub const ALL: [SelShape; 5] = [
        SelShape::Square,
        SelShape::RampUp,
        SelShape::RampDown,
        SelShape::Triangle,
        SelShape::Smooth,
    ];

    pub fn id(self) -> &'static str {
        match self {
            SelShape::Square => "square",
            SelShape::RampUp => "ramp_up",
            SelShape::RampDown => "ramp_down",
            SelShape::Triangle => "triangle",
            SelShape::Smooth => "smooth",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SelShape::Square => "Square",
            SelShape::RampUp => "Ramp up",
            SelShape::RampDown => "Ramp down",
            SelShape::Triangle => "Triangle",
            SelShape::Smooth => "Smooth",
        }
    }

    pub fn parse(s: &str) -> Option<SelShape> {
        SelShape::ALL.into_iter().find(|x| x.id() == s.trim())
    }

    pub fn code(self) -> u8 {
        SelShape::ALL.iter().position(|x| *x == self).unwrap_or(0) as u8
    }

    pub fn from_code(c: u8) -> SelShape {
        SelShape::ALL.get(c as usize).copied().unwrap_or_default()
    }
}

/// What the selector counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SelUnits {
    /// Letters; spaces belong to the letter after them.
    #[default]
    Characters,
    Words,
    Lines,
}

impl SelUnits {
    pub const ALL: [SelUnits; 3] = [SelUnits::Characters, SelUnits::Words, SelUnits::Lines];

    pub fn id(self) -> &'static str {
        match self {
            SelUnits::Characters => "characters",
            SelUnits::Words => "words",
            SelUnits::Lines => "lines",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SelUnits::Characters => "Characters",
            SelUnits::Words => "Words",
            SelUnits::Lines => "Lines",
        }
    }

    pub fn parse(s: &str) -> Option<SelUnits> {
        SelUnits::ALL.into_iter().find(|x| x.id() == s.trim())
    }

    pub fn code(self) -> u8 {
        SelUnits::ALL.iter().position(|x| *x == self).unwrap_or(0) as u8
    }

    pub fn from_code(c: u8) -> SelUnits {
        SelUnits::ALL.get(c as usize).copied().unwrap_or_default()
    }
}

/// One text animator: a range selector and the changes it weighs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextAnimator {
    /// Range of the selector, shares of the text 0..=1.
    pub start: f32,
    pub end: f32,
    /// Moves the range (shares; -1..=1).
    pub offset: f32,
    pub shape: SelShape,
    pub units: SelUnits,
    /// Offset of the units in pixels.
    pub position: [f32; 2],
    /// Scale of the units (1 = unchanged), about the middle of their baseline.
    pub scale: f32,
    /// Degrees, clockwise.
    pub rotation: f32,
    /// 0..=1: 1 leaves the units as they are, 0 hides them where the amount is 1.
    pub opacity: f32,
    /// A colour mixed in, sRGB 0..=1; its alpha (0..=1) is how strongly (0 = no colour change).
    pub colour: [f32; 4],
    /// Extra space after every unit, pixels.
    pub tracking: f32,
    /// A soft look: copies of the letters spread over this many pixels.
    pub blur: f32,
}

impl Default for TextAnimator {
    fn default() -> Self {
        TextAnimator {
            start: 0.0,
            end: 1.0,
            offset: 0.0,
            shape: SelShape::Square,
            units: SelUnits::Characters,
            position: [0.0; 2],
            scale: 1.0,
            rotation: 0.0,
            opacity: 1.0,
            colour: [0.0; 4],
            tracking: 0.0,
            blur: 0.0,
        }
    }
}

/// Numbers of the animatable settings of an animator (`anim::Prop::TextAnim(i, field)`).
pub mod field {
    pub const START: u8 = 0;
    pub const END: u8 = 1;
    pub const OFFSET: u8 = 2;
    pub const POSITION: u8 = 3;
    pub const SCALE: u8 = 4;
    pub const ROTATION: u8 = 5;
    pub const OPACITY: u8 = 6;
    pub const COLOUR: u8 = 7;
    pub const TRACKING: u8 = 8;
    pub const BLUR: u8 = 9;
    /// How many there are.
    pub const COUNT: u8 = 10;
    /// Text ids, by number.
    pub const IDS: [&str; COUNT as usize] = [
        "start", "end", "offset", "position", "scale", "rotation", "opacity", "colour", "tracking",
        "blur",
    ];
}

fn tame(v: f32, lo: f32, hi: f32, or: f32) -> f32 {
    if v.is_finite() { v.clamp(lo, hi) } else { or }
}

impl TextAnimator {
    pub fn cleaned(self) -> TextAnimator {
        TextAnimator {
            start: tame(self.start, 0.0, 1.0, 0.0),
            end: tame(self.end, 0.0, 1.0, 1.0),
            offset: tame(self.offset, -1.0, 1.0, 0.0),
            shape: self.shape,
            units: self.units,
            position: self.position.map(|v| tame(v, -100_000.0, 100_000.0, 0.0)),
            scale: tame(self.scale, 0.0, 100.0, 1.0),
            rotation: tame(self.rotation, -36_000.0, 36_000.0, 0.0),
            opacity: tame(self.opacity, 0.0, 1.0, 1.0),
            colour: self.colour.map(|v| tame(v, 0.0, 1.0, 0.0)),
            tracking: tame(self.tracking, -10_000.0, 10_000.0, 0.0),
            blur: tame(self.blur, 0.0, 200.0, 0.0),
        }
    }

    /// How many numbers setting `f` has (0 = no such setting).
    pub fn dims(f: u8) -> usize {
        match f {
            field::POSITION => 2,
            field::COLOUR => 4,
            f if f < field::COUNT => 1,
            _ => 0,
        }
    }

    /// Setting `f` as numbers.
    pub fn get(&self, f: u8) -> [f64; 4] {
        let one = |v: f32| [v as f64, 0.0, 0.0, 0.0];
        match f {
            field::START => one(self.start),
            field::END => one(self.end),
            field::OFFSET => one(self.offset),
            field::POSITION => [self.position[0] as f64, self.position[1] as f64, 0.0, 0.0],
            field::SCALE => one(self.scale),
            field::ROTATION => one(self.rotation),
            field::OPACITY => one(self.opacity),
            field::COLOUR => self.colour.map(|v| v as f64),
            field::TRACKING => one(self.tracking),
            field::BLUR => one(self.blur),
            _ => [0.0; 4],
        }
    }

    /// Sets setting `f` from numbers (made safe).
    pub fn set(&mut self, f: u8, v: [f64; 4]) {
        let x = v[0] as f32;
        match f {
            field::START => self.start = x,
            field::END => self.end = x,
            field::OFFSET => self.offset = x,
            field::POSITION => self.position = [v[0] as f32, v[1] as f32],
            field::SCALE => self.scale = x,
            field::ROTATION => self.rotation = x,
            field::OPACITY => self.opacity = x,
            field::COLOUR => self.colour = v.map(|c| c as f32),
            field::TRACKING => self.tracking = x,
            field::BLUR => self.blur = x,
            _ => {}
        }
        *self = self.cleaned();
    }

    /// The amount (0..=1) of unit `i` of `n`.
    pub fn amount(&self, i: usize, n: usize) -> f32 {
        if n == 0 {
            return 0.0;
        }
        let (lo, hi) = (self.start.min(self.end), self.start.max(self.end));
        let (lo, hi) = (lo + self.offset, hi + self.offset);
        let w = 1.0 / n as f32;
        let u0 = i as f32 * w;
        let u1 = u0 + w;
        let c = u0 + w / 2.0;
        match self.shape {
            SelShape::Square => ((u1.min(hi) - u0.max(lo)) / w).clamp(0.0, 1.0),
            _ => {
                let span = hi - lo;
                if span <= 1e-6 {
                    // An empty range: the ramps are a step at its place.
                    return match self.shape {
                        SelShape::RampUp => f32::from(c >= hi),
                        SelShape::RampDown => f32::from(c < lo),
                        _ => 0.0,
                    };
                }
                let x = (c - lo) / span;
                match self.shape {
                    SelShape::RampUp => x.clamp(0.0, 1.0),
                    SelShape::RampDown => 1.0 - x.clamp(0.0, 1.0),
                    SelShape::Triangle => {
                        if (0.0..=1.0).contains(&x) {
                            1.0 - (2.0 * x - 1.0).abs()
                        } else {
                            0.0
                        }
                    }
                    _ => {
                        if (0.0..=1.0).contains(&x) {
                            0.5 - 0.5 * (std::f32::consts::TAU * x).cos()
                        } else {
                            0.0
                        }
                    }
                }
            }
        }
    }
}

/// The units of a text for a selector: for each character (in order) the unit number it is in,
/// and the number of units. `lines` gives the line of each character.
pub fn units_of(chars: &[char], lines: &[u32], units: SelUnits, out: &mut Vec<u32>) -> usize {
    out.clear();
    match units {
        SelUnits::Characters => {
            // A space takes the number of the letter after it.
            let mut n = 0u32;
            let mut pending = 0usize;
            for c in chars {
                if c.is_whitespace() {
                    pending += 1;
                    out.push(n);
                } else {
                    for v in out.iter_mut().rev().take(pending) {
                        *v = n;
                    }
                    pending = 0;
                    out.push(n);
                    n += 1;
                }
            }
            // Trailing spaces belong to the last letter.
            let last = n.saturating_sub(1);
            for v in out.iter_mut().rev().take(pending) {
                *v = last;
            }
            n.max(1) as usize
        }
        SelUnits::Words => {
            let mut n = 0u32;
            let mut in_word = false;
            for c in chars {
                if c.is_whitespace() {
                    if in_word {
                        n += 1;
                    }
                    in_word = false;
                    out.push(n);
                } else {
                    in_word = true;
                    out.push(n);
                }
            }
            (n as usize + usize::from(in_word)).max(1)
        }
        SelUnits::Lines => {
            let mut map: Vec<u32> = lines.to_vec();
            map.sort_unstable();
            map.dedup();
            for l in lines {
                out.push(map.binary_search(l).unwrap_or(0) as u32);
            }
            map.len().max(1)
        }
    }
}
