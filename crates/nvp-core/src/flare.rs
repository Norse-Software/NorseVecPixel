//! Lens flare: the settings of the Lens Flare live filter and the list of light ELEMENTS a flare
//! is made of. Own design (no other program's flare or its presets copied).
//!
//! A flare is the light of one bright point (`x`, `y`, fractions of the canvas, which may lie off
//! the canvas) as a lens would spread it: a hot core and a soft glow round the light, a halo ring,
//! diffraction rays from the aperture blades, an anamorphic streak, and "ghosts" (reflections
//! between the lens elements, shaped like the aperture) on the line from the light through the
//! middle of the picture. Every element is a closed-form function of the canvas point, so the
//! picture is the same at every zoom and both renderers (`nvp-raster::flare` on the CPU, case 29
//! of `filter.wgsl` on the GPU) evaluate exactly the same list: the list is made here, once, from
//! the settings and the canvas size. Randomness (ghost places, sizes, colours, ray lengths) comes
//! from the shared integer hash with the flare's `seed`, so a flare always looks the same.
//!
//! The light is laid onto the picture in linear light: in 8- and 16-bit documents by "screen"
//! (`1 - (1 - b)(1 - F)` per channel, so nothing passes white), in 32-bit float documents by
//! adding it (the core may then be brighter than white). Where the backdrop is transparent the
//! light makes alpha (`a + f (1 - a)`, `f` = the strongest channel of the light), so a flare on
//! an empty layer shows over what is below it later.

use crate::filter::{MAX_SEED, noise_unit};
use crate::pixels::srgb_decode;

/// Names of the flare styles, in order (stored as the style number).
pub const FLARE_STYLES: [&str; 6] = [
    "classic",
    "anamorphic",
    "starburst",
    "sun",
    "ghosts",
    "halo",
];

/// What the styles are called in menus.
pub const FLARE_STYLE_LABELS: [&str; 6] = [
    "Classic",
    "Anamorphic streak",
    "Star burst",
    "Soft sun",
    "Ghost chain",
    "Rainbow halo",
];

/// Most ghosts a flare has.
pub const MAX_FLARE_GHOSTS: u32 = 16;
/// Most aperture blades (0 = a round aperture).
pub const MAX_FLARE_BLADES: u32 = 12;
/// Most elements in a flare's list (the GPU keeps the list in its kernel uniform).
pub const MAX_FLARE_ELEMENTS: usize = 48;
/// Floats per element in the encoded list (see `encode`).
pub const FLARE_ELEMENT_FLOATS: usize = 12;
/// Numbers of a Lens Flare filter in `Filter::params`.
pub const FLARE_PARAMS: usize = 19;
/// Numbers of a Lens Flare filter written before the ring settings existed (`from_params`
/// still reads them: the ring then keeps the look it had).
pub const FLARE_PARAMS_WITHOUT_RING: usize = 17;
/// Largest ring strength.
pub const MAX_FLARE_RING: f32 = 4.0;
/// Smallest and largest ring size.
pub const MIN_FLARE_RING_SIZE: f32 = 0.2;
pub const MAX_FLARE_RING_SIZE: f32 = 4.0;

/// The settings of a lens flare.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LensFlare {
    /// Index in `FLARE_STYLES`.
    pub style: u32,
    /// The light, as fractions of the canvas width and height (-1..=2: it may be off the canvas).
    pub x: f32,
    pub y: f32,
    /// Brightness, 0..=4 (0 = no flare).
    pub intensity: f32,
    /// Size of the core, glow, rings and ghosts, 0.1..=5 (1 = a glow of about 4 % of the
    /// canvas diagonal).
    pub size: f32,
    /// The colour of the light as displayed (sRGB 0..=1).
    pub tint: [f32; 3],
    /// Number of ghosts, 0..=16.
    pub ghosts: u32,
    /// How far the ghosts spread along the axis through the middle of the picture, 0..=2.
    pub spread: f32,
    /// Aperture blades: 0 = round, else 3..=12. Ghosts take this shape and rays come from the
    /// blades (an even number gives as many rays as blades, an odd number twice as many).
    pub blades: u32,
    /// Turn of the aperture (ghost polygons and rays), degrees -180..=180.
    pub rotation: f32,
    /// Length of the streak as a fraction of the canvas width, 0..=2 (0 = none).
    pub streak: f32,
    /// Direction of the streak, degrees -180..=180 (0 = horizontal).
    pub streak_angle: f32,
    /// Colour fringes of rings and ghosts, 0..=1.
    pub dispersion: f32,
    /// Seed of the ghosts' places, sizes and colours, 0..=1 000 000.
    pub seed: u32,
    /// How quickly the main glow falls off, 0.5..=4 (larger = tighter).
    pub falloff: f32,
    /// Strength of the halo ring(s) round the light, 0..=4: 1 = the ring the style was made
    /// with, 0 = no ring at all.
    pub ring: f32,
    /// Scale of the ring radius, 0.2..=4 (1 = the style's ring).
    pub ring_size: f32,
}

impl Default for LensFlare {
    fn default() -> Self {
        Self::preset(0)
    }
}

/// The kinds of light elements (stored as their number).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlareKind {
    /// Round glow `(1 + (r/R)^2)^-p`, ending smoothly at `w R`; `extra` = [p, w, -, -].
    Glow = 0,
    /// A ring of radius R; `extra` = [width px, colour spread (fraction of R), -, -]. Red is
    /// drawn larger, blue smaller.
    Ring = 1,
    /// An aperture-shaped disc of circumradius R, brighter towards its rim, edge softness `soft`
    /// (fraction of R); `extra` = [blades (0 = round), turn (radians), stretch along x (>= 1),
    /// colour spread (fraction of R)].
    Ghost = 2,
    /// A streak through the centre; `extra` = [angle (radians), fall-off length px, thickness
    /// px, -].
    Streak = 3,
    /// Rays: `extra` = [number of lines through the centre (each makes two rays), turn
    /// (radians), fall-off length px, thickness px]; `soft` holds the seed of the ray lengths.
    Rays = 4,
}

/// One element of a flare, in canvas pixels; `colour` is linear light, already scaled by the
/// flare's brightness.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FlareElement {
    pub kind: FlareKind,
    pub centre: [f32; 2],
    pub radius: f32,
    pub colour: [f32; 3],
    pub soft: f32,
    pub extra: [f32; 4],
}

fn finite(v: f32, lo: f32, hi: f32, fallback: f32) -> f32 {
    if v.is_finite() {
        v.clamp(lo, hi)
    } else {
        fallback
    }
}

fn mix3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

fn mul3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| a[i] * b[i])
}

fn scale3(a: [f32; 3], k: f32) -> [f32; 3] {
    a.map(|v| v * k)
}

/// Lens-coating colours of the ghosts (linear light, own choice).
const COATINGS: [[f32; 3]; 6] = [
    [0.2, 1.0, 0.55],
    [1.0, 0.45, 0.1],
    [0.6, 0.25, 1.0],
    [0.2, 0.5, 1.0],
    [0.75, 1.0, 0.25],
    [1.0, 0.3, 0.45],
];

/// Per-style weights of the parts of a flare.
struct Look {
    core: f32,
    core_radius: f32,
    glow: f32,
    glow_radius: f32,
    haze: f32,
    haze_radius: f32,
    ring: f32,
    ring_radius: f32,
    ring_width: f32,
    ring_spread: f32,
    second_ring: f32,
    rays: f32,
    ray_length: f32,
    streak: f32,
    streak_width: f32,
    streak_tint: [f32; 3],
    ghost: f32,
    ghost_stretch: f32,
    ghost_size: f32,
}

fn look(style: u32) -> Look {
    let base = Look {
        core: 2.6,
        core_radius: 0.22,
        glow: 0.5,
        glow_radius: 1.2,
        haze: 0.035,
        haze_radius: 7.0,
        ring: 0.05,
        ring_radius: 5.0,
        ring_width: 0.22,
        ring_spread: 0.08,
        second_ring: 0.0,
        rays: 0.22,
        ray_length: 4.0,
        streak: 0.25,
        streak_width: 0.045,
        streak_tint: [0.65, 0.8, 1.0],
        ghost: 1.0,
        ghost_stretch: 1.0,
        ghost_size: 1.0,
    };
    match style {
        1 => Look {
            core: 2.2,
            glow: 0.45,
            glow_radius: 0.9,
            haze: 0.025,
            ring: 0.0,
            rays: 0.0,
            streak: 1.0,
            streak_width: 0.06,
            streak_tint: [0.5, 0.72, 1.0],
            ghost: 0.8,
            ghost_stretch: 2.0,
            ghost_size: 0.55,
            ..base
        },
        2 => Look {
            core: 3.0,
            core_radius: 0.3,
            glow: 0.4,
            glow_radius: 0.9,
            ring: 0.03,
            rays: 0.9,
            ray_length: 4.5,
            streak: 0.3,
            ghost: 0.7,
            ..base
        },
        3 => Look {
            core: 3.2,
            core_radius: 0.45,
            glow: 0.5,
            glow_radius: 2.6,
            haze: 0.03,
            haze_radius: 10.0,
            ring: 0.025,
            ring_radius: 7.5,
            ring_width: 0.9,
            rays: 0.12,
            ray_length: 5.0,
            streak: 0.25,
            ghost: 0.5,
            ghost_size: 1.3,
            ..base
        },
        4 => Look {
            core: 1.6,
            core_radius: 0.18,
            glow: 0.3,
            glow_radius: 0.9,
            haze: 0.02,
            ring: 0.02,
            rays: 0.1,
            ghost: 1.7,
            ghost_size: 0.9,
            ..base
        },
        5 => Look {
            core: 2.4,
            glow: 0.45,
            ring: 0.12,
            ring_radius: 4.2,
            ring_width: 0.4,
            ring_spread: 0.12,
            second_ring: 0.04,
            rays: 0.1,
            ghost: 0.6,
            ..base
        },
        _ => base,
    }
}

impl LensFlare {
    /// The starting settings of a style (index in `FLARE_STYLES`; unknown = classic), light a
    /// little up and left of the middle.
    pub fn preset(style: u32) -> Self {
        let classic = LensFlare {
            style: 0,
            x: 0.3,
            y: 0.3,
            intensity: 1.0,
            size: 1.0,
            tint: [1.0, 0.88, 0.7],
            ghosts: 7,
            spread: 1.0,
            blades: 6,
            rotation: 15.0,
            streak: 0.35,
            streak_angle: 0.0,
            dispersion: 0.35,
            seed: 1,
            falloff: 1.3,
            // A little fainter than the style's ring: over a dark sky round a small bright
            // light (a moon, a lamp) the full ring drew too much attention.
            ring: 0.5,
            ring_size: 1.0,
        };
        match style {
            1 => LensFlare {
                style,
                ring: 1.0,
                tint: [0.6, 0.78, 1.0],
                ghosts: 5,
                spread: 0.9,
                blades: 0,
                streak: 1.2,
                dispersion: 0.2,
                falloff: 1.6,
                seed: 3,
                ..classic
            },
            2 => LensFlare {
                style,
                ring: 1.0,
                tint: [1.0, 0.94, 0.82],
                ghosts: 3,
                blades: 8,
                rotation: 0.0,
                streak: 0.0,
                dispersion: 0.25,
                falloff: 1.5,
                seed: 2,
                ..classic
            },
            3 => LensFlare {
                style,
                ring: 1.0,
                tint: [1.0, 0.8, 0.52],
                ghosts: 4,
                size: 1.2,
                spread: 0.8,
                blades: 0,
                streak: 0.0,
                dispersion: 0.2,
                falloff: 1.0,
                seed: 5,
                ..classic
            },
            4 => LensFlare {
                style,
                ring: 1.0,
                tint: [0.9, 0.95, 1.0],
                ghosts: 12,
                spread: 1.2,
                blades: 6,
                rotation: 30.0,
                streak: 0.0,
                dispersion: 0.6,
                falloff: 1.8,
                seed: 7,
                ..classic
            },
            5 => LensFlare {
                style,
                ring: 1.0,
                tint: [1.0, 0.97, 0.92],
                ghosts: 3,
                blades: 0,
                streak: 0.0,
                dispersion: 0.8,
                falloff: 1.4,
                seed: 4,
                ..classic
            },
            _ => classic,
        }
    }

    /// The numbers, in `Filter::params` order.
    pub fn params(&self) -> [f32; FLARE_PARAMS] {
        [
            self.style as f32,
            self.x,
            self.y,
            self.intensity,
            self.size,
            self.tint[0],
            self.tint[1],
            self.tint[2],
            self.ghosts as f32,
            self.spread,
            self.blades as f32,
            self.rotation,
            self.streak,
            self.streak_angle,
            self.dispersion,
            self.seed as f32,
            self.falloff,
            self.ring,
            self.ring_size,
        ]
    }

    /// Rebuilds the settings from `params` numbers, bringing them into range (non-finite
    /// numbers take the classic value). `None` for the wrong count. The 17 numbers of a flare
    /// saved before the ring settings existed are read too: its ring keeps its old look
    /// (strength 1, size 1).
    pub fn from_params(p: &[f32]) -> Option<Self> {
        if p.len() != FLARE_PARAMS && p.len() != FLARE_PARAMS_WITHOUT_RING {
            return None;
        }
        let d = Self::preset(0);
        let n = |i: usize, lo: f32, hi: f32, fallback: f32| finite(p[i], lo, hi, fallback);
        let blades = n(10, 0.0, MAX_FLARE_BLADES as f32, d.blades as f32).round() as u32;
        Some(LensFlare {
            style: n(0, 0.0, (FLARE_STYLES.len() - 1) as f32, 0.0).round() as u32,
            x: n(1, -1.0, 2.0, d.x),
            y: n(2, -1.0, 2.0, d.y),
            intensity: n(3, 0.0, 4.0, d.intensity),
            size: n(4, 0.1, 5.0, d.size),
            tint: [
                n(5, 0.0, 1.0, d.tint[0]),
                n(6, 0.0, 1.0, d.tint[1]),
                n(7, 0.0, 1.0, d.tint[2]),
            ],
            ghosts: n(8, 0.0, MAX_FLARE_GHOSTS as f32, d.ghosts as f32).round() as u32,
            spread: n(9, 0.0, 2.0, d.spread),
            // One or two blades make no polygon: round.
            blades: if blades < 3 { 0 } else { blades },
            rotation: n(11, -180.0, 180.0, d.rotation),
            streak: n(12, 0.0, 2.0, d.streak),
            streak_angle: n(13, -180.0, 180.0, d.streak_angle),
            dispersion: n(14, 0.0, 1.0, d.dispersion),
            seed: n(15, 0.0, MAX_SEED as f32, d.seed as f32) as u32,
            falloff: n(16, 0.5, 4.0, d.falloff),
            // Missing (an older flare): the ring as it was.
            ring: p
                .get(17)
                .map_or(1.0, |&v| finite(v, 0.0, MAX_FLARE_RING, d.ring)),
            ring_size: p.get(18).map_or(1.0, |&v| {
                finite(v, MIN_FLARE_RING_SIZE, MAX_FLARE_RING_SIZE, d.ring_size)
            }),
        })
    }

    /// The light in canvas pixels on a canvas of `size`.
    pub fn light_point(&self, size: (f32, f32)) -> (f32, f32) {
        (self.x * size.0, self.y * size.1)
    }

    /// The settings with the light at canvas point `p` (kept in range).
    pub fn with_light_at(mut self, p: (f32, f32), size: (f32, f32)) -> Self {
        let f = |v: f32, s: f32| finite(v / s.max(1.0), -1.0, 2.0, 0.5);
        self.x = f(p.0, size.0);
        self.y = f(p.1, size.1);
        self
    }

    /// The light elements of this flare on a canvas of `size` (pixels). Empty when the flare
    /// gives no light.
    pub fn elements(&self, size: (f32, f32)) -> Vec<FlareElement> {
        let mut out = Vec::new();
        if self.intensity <= 0.0 || !self.intensity.is_finite() {
            return out;
        }
        let (w, h) = (size.0.max(1.0), size.1.max(1.0));
        let diag = w.hypot(h);
        let base = self.size * 0.035 * diag;
        let lk = look(self.style);
        let light = [self.x * w, self.y * h];
        let i = self.intensity;
        let tint = self.tint.map(srgb_decode);
        let hot = mix3(tint, [1.0; 3], 0.65);
        let disp = self.dispersion;
        // Ring strength and size (sanitised again: the fields are public).
        let ring = finite(self.ring, 0.0, MAX_FLARE_RING, 1.0);
        let ring_size = finite(
            self.ring_size,
            MIN_FLARE_RING_SIZE,
            MAX_FLARE_RING_SIZE,
            1.0,
        );
        let mut push = |kind, centre, radius: f32, colour: [f32; 3], soft, extra| {
            if out.len() < MAX_FLARE_ELEMENTS
                && radius.is_finite()
                && colour.iter().any(|c| *c > 0.0)
            {
                out.push(FlareElement {
                    kind,
                    centre,
                    radius,
                    colour,
                    soft,
                    extra,
                });
            }
        };
        // The wide, faint veil first, the hot core last: sums do not care, but it reads well.
        if lk.haze > 0.0 {
            push(
                FlareKind::Glow,
                light,
                lk.haze_radius * base,
                scale3(tint, i * lk.haze),
                0.0,
                [1.0, 6.0, 0.0, 0.0],
            );
        }
        push(
            FlareKind::Glow,
            light,
            lk.glow_radius * base,
            scale3(tint, i * lk.glow),
            0.0,
            [self.falloff, 14.0, 0.0, 0.0],
        );
        if lk.ring > 0.0 && ring > 0.0 {
            push(
                FlareKind::Ring,
                light,
                lk.ring_radius * ring_size * base,
                scale3(tint, i * lk.ring * ring),
                0.0,
                [
                    (lk.ring_width * base).max(0.8),
                    lk.ring_spread * disp,
                    0.0,
                    0.0,
                ],
            );
        }
        if lk.second_ring > 0.0 && ring > 0.0 {
            push(
                FlareKind::Ring,
                light,
                lk.ring_radius * 1.7 * ring_size * base,
                scale3(tint, i * lk.second_ring * ring),
                0.0,
                [
                    (lk.ring_width * 0.6 * base).max(0.8),
                    lk.ring_spread * 0.7 * disp,
                    0.0,
                    0.0,
                ],
            );
        }
        if self.streak > 0.0 && lk.streak > 0.0 {
            let colour = mul3(mix3([1.0; 3], lk.streak_tint, 0.6), tint);
            let angle = self.streak_angle.to_radians();
            let length = self.streak * w * 0.3;
            let thick = (lk.streak_width * base).max(0.6);
            push(
                FlareKind::Streak,
                light,
                length,
                scale3(colour, i * lk.streak),
                0.0,
                [angle, length, thick, 0.0],
            );
            // A wide, faint sheath round the bright line.
            push(
                FlareKind::Streak,
                light,
                length,
                scale3(colour, i * lk.streak * 0.12),
                0.0,
                [angle, length * 0.6, thick * 9.0, 0.0],
            );
        }
        if self.blades >= 3 && lk.rays > 0.0 {
            let rays = if self.blades.is_multiple_of(2) {
                self.blades
            } else {
                2 * self.blades
            };
            let length = lk.ray_length * base;
            push(
                FlareKind::Rays,
                light,
                length,
                scale3(hot, i * lk.rays),
                self.seed as f32,
                [
                    (rays / 2) as f32,
                    self.rotation.to_radians(),
                    length,
                    (0.035 * base).max(0.5),
                ],
            );
        }
        // Ghosts on the line from the light through the middle of the picture.
        let axis = [w / 2.0 - light[0], h / 2.0 - light[1]];
        let n = self.ghosts.min(MAX_FLARE_GHOSTS);
        for g in 0..n {
            let r = |salt: u32| noise_unit(g, salt, 11, self.seed);
            let t = 1.0 + self.spread * (((g as f32 + 0.15 + 0.7 * r(1)) / n as f32) * 2.6 - 1.3);
            let centre = [light[0] + axis[0] * t, light[1] + axis[1] * t];
            let radius = base * lk.ghost_size * (0.3 + 1.9 * r(2) * r(2));
            let coat = COATINGS[(r(3) * COATINGS.len() as f32) as usize % COATINGS.len()];
            let colour = mul3(mix3([1.0; 3], coat, 0.9), mix3([1.0; 3], tint, 0.5));
            // Small ghosts are brighter than big ones; ones near the light a little more so.
            let gain = 0.16 * lk.ghost / (0.55 + radius / base).sqrt()
                * (1.0 + 0.4 * (1.0 - (t - 1.0).abs().min(1.0)));
            let soft = (0.06 + 0.55 * r(4) * r(4)).max(1.2 / radius.max(1e-3));
            push(
                FlareKind::Ghost,
                centre,
                radius,
                scale3(colour, i * gain),
                soft.min(1.0),
                [
                    self.blades as f32,
                    self.rotation.to_radians(),
                    lk.ghost_stretch,
                    0.1 * disp,
                ],
            );
        }
        // The hot core: small, very bright, nearly white.
        push(
            FlareKind::Glow,
            light,
            (lk.core_radius * base).max(0.5),
            scale3(hot, i * lk.core),
            0.0,
            [2.2, 30.0, 0.0, 0.0],
        );
        out
    }
}

/// The element list as floats for the GPU: the count first (then three zeros), then
/// `FLARE_ELEMENT_FLOATS` floats per element: kind, centre x, y, radius, colour r, g, b, soft,
/// extra[0..4].
pub fn encode(elements: &[FlareElement]) -> Vec<f32> {
    let n = elements.len().min(MAX_FLARE_ELEMENTS);
    let mut v = vec![n as f32, 0.0, 0.0, 0.0];
    for e in &elements[..n] {
        v.extend_from_slice(&[
            e.kind as u32 as f32,
            e.centre[0],
            e.centre[1],
            e.radius,
            e.colour[0],
            e.colour[1],
            e.colour[2],
            e.soft,
            e.extra[0],
            e.extra[1],
            e.extra[2],
            e.extra[3],
        ]);
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_round_trip_through_their_numbers() {
        for s in 0..FLARE_STYLES.len() as u32 {
            let f = LensFlare::preset(s);
            assert_eq!(f.style, s);
            assert_eq!(LensFlare::from_params(&f.params()), Some(f));
        }
        assert!(LensFlare::from_params(&[1.0; 16]).is_none());
        assert_eq!(FLARE_STYLES.len(), FLARE_STYLE_LABELS.len());
    }

    #[test]
    fn hostile_numbers_are_brought_into_range() {
        let mut p = [f32::NAN; FLARE_PARAMS];
        let f = LensFlare::from_params(&p).unwrap();
        assert_eq!(f, LensFlare::preset(0));
        p = [1e30; FLARE_PARAMS];
        let f = LensFlare::from_params(&p).unwrap();
        assert_eq!(f.style, 5);
        assert_eq!(f.ghosts, MAX_FLARE_GHOSTS);
        assert_eq!(f.blades, MAX_FLARE_BLADES);
        assert!(f.x <= 2.0 && f.intensity <= 4.0 && f.size <= 5.0 && f.seed <= MAX_SEED);
        p = [-1e30; FLARE_PARAMS];
        let f = LensFlare::from_params(&p).unwrap();
        assert_eq!((f.style, f.ghosts, f.blades), (0, 0, 0));
        assert!(f.size >= 0.1 && f.falloff >= 0.5);
        // Two blades are no polygon.
        let mut q = LensFlare::preset(0).params();
        q[10] = 2.0;
        assert_eq!(LensFlare::from_params(&q).unwrap().blades, 0);
        for f in [
            LensFlare::from_params(&[1e30; FLARE_PARAMS]).unwrap(),
            LensFlare::from_params(&[-1e30; FLARE_PARAMS]).unwrap(),
        ] {
            for e in f.elements((0.0, 0.0)) {
                assert!(e.radius.is_finite() && e.centre.iter().all(|v| v.is_finite()));
                assert!(e.colour.iter().all(|c| c.is_finite() && *c >= 0.0));
            }
        }
    }

    #[test]
    fn element_lists_fit_the_gpu_and_follow_the_settings() {
        for s in 0..FLARE_STYLES.len() as u32 {
            let mut f = LensFlare::preset(s);
            f.ghosts = MAX_FLARE_GHOSTS;
            f.blades = 7;
            f.streak = 2.0;
            let e = f.elements((4000.0, 3000.0));
            assert!(e.len() <= MAX_FLARE_ELEMENTS);
            let ghosts = e.iter().filter(|e| e.kind == FlareKind::Ghost).count();
            assert_eq!(ghosts, MAX_FLARE_GHOSTS as usize, "style {s}");
            let enc = encode(&e);
            assert_eq!(enc.len(), 4 + e.len() * FLARE_ELEMENT_FLOATS);
            assert!(enc.len() <= 604);
        }
        let mut f = LensFlare::preset(0);
        f.intensity = 0.0;
        assert!(f.elements((100.0, 100.0)).is_empty());
        // Same settings, same list; another seed moves the ghosts.
        let f = LensFlare::preset(0);
        assert_eq!(f.elements((640.0, 480.0)), f.elements((640.0, 480.0)));
        let other = LensFlare { seed: 99, ..f };
        assert_ne!(f.elements((640.0, 480.0)), other.elements((640.0, 480.0)));
        // Ghosts lie on the line from the light through the middle.
        let f = LensFlare {
            x: 0.1,
            y: 0.2,
            ..LensFlare::preset(4)
        };
        let (w, h) = (800.0, 600.0);
        let (lx, ly) = (80.0, 120.0);
        for e in f.elements((w, h)) {
            if e.kind == FlareKind::Ghost {
                let cross =
                    (e.centre[0] - lx) * (h / 2.0 - ly) - (e.centre[1] - ly) * (w / 2.0 - lx);
                assert!(cross.abs() < 1.0, "{e:?}");
            }
        }
        // Odd blades give twice as many rays as blades.
        let rays = |blades| {
            LensFlare {
                blades,
                ..LensFlare::preset(2)
            }
            .elements((500.0, 500.0))
            .into_iter()
            .find(|e| e.kind == FlareKind::Rays)
            .map(|e| e.extra[0])
        };
        assert_eq!(rays(8), Some(4.0));
        assert_eq!(rays(5), Some(5.0));
        assert_eq!(rays(0), None);
    }

    /// FNV-1a over the bits of the encoded element list.
    fn fingerprint(f: &LensFlare, size: (f32, f32)) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for v in encode(&f.elements(size)) {
            for b in v.to_bits().to_le_bytes() {
                h ^= b as u64;
                h = h.wrapping_mul(0x0100_0000_01b3);
            }
        }
        h
    }

    /// Fingerprints of every style's element list on two canvases, captured before the ring
    /// settings existed (ring strength 1 and size 1 must give exactly the same list).
    const BEFORE_RING_SETTINGS: [(u64, u64); 6] = [
        (0xfc23_2d92_1554_5c66, 0x7fbc_fcf9_fbf1_09f0),
        (0x935e_df4e_418f_257f, 0x1292_8f13_755e_4051),
        (0xca28_9108_17c1_dfc6, 0x8ea3_93d6_c65a_0649),
        (0x63a2_fc5d_0be0_c1a9, 0xd558_f2b7_756f_7fb1),
        (0x64ae_dc84_6ece_a9d1, 0xb9e2_0eaa_1545_0a1a),
        (0xa752_3a5b_e602_9161, 0x6b9d_fe74_1e62_cefb),
    ];

    #[test]
    fn the_old_ring_is_kept_exactly_by_strength_one_and_by_old_files() {
        for s in 0..FLARE_STYLES.len() as u32 {
            let f = LensFlare {
                ring: 1.0,
                ring_size: 1.0,
                ..LensFlare::preset(s)
            };
            let prints = (
                fingerprint(&f, (1600.0, 900.0)),
                fingerprint(&f, (333.0, 777.0)),
            );
            assert_eq!(prints, BEFORE_RING_SETTINGS[s as usize], "style {s}");
            // A flare saved before the ring settings (17 numbers) loads with the old ring.
            let old = LensFlare::from_params(&f.params()[..FLARE_PARAMS_WITHOUT_RING]).unwrap();
            assert_eq!(old, f);
        }
        // Only the classic style starts with a fainter ring than before; the others are as
        // they were.
        for s in 0..FLARE_STYLES.len() as u32 {
            let f = LensFlare::preset(s);
            assert_eq!(f.ring_size, 1.0);
            assert_eq!(f.ring, if s == 0 { 0.5 } else { 1.0 }, "style {s}");
        }
        assert!(LensFlare::from_params(&[1.0; 18]).is_none());
    }

    #[test]
    fn ring_strength_and_size_change_only_the_rings() {
        let size = (1200.0, 800.0);
        let rings = |f: &LensFlare| -> Vec<FlareElement> {
            f.elements(size)
                .into_iter()
                .filter(|e| e.kind == FlareKind::Ring)
                .collect()
        };
        let others = |f: &LensFlare| -> Vec<FlareElement> {
            f.elements(size)
                .into_iter()
                .filter(|e| e.kind != FlareKind::Ring)
                .collect()
        };
        // The rainbow halo has two rings.
        let halo = LensFlare::preset(5);
        let base = rings(&halo);
        assert_eq!(base.len(), 2);
        // No ring at all.
        let off = LensFlare { ring: 0.0, ..halo };
        assert!(rings(&off).is_empty());
        assert_eq!(others(&off), others(&halo));
        // Strength scales the light of the rings, size their radius (width and fringes in
        // proportion to the radius stay as they were).
        let tuned = LensFlare {
            ring: 2.0,
            ring_size: 0.5,
            ..halo
        };
        let t = rings(&tuned);
        assert_eq!(t.len(), 2);
        for (a, b) in base.iter().zip(&t) {
            assert!((b.radius - a.radius * 0.5).abs() <= 1e-3 * a.radius);
            for c in 0..3 {
                assert!((b.colour[c] - a.colour[c] * 2.0).abs() <= 1e-5 * a.colour[c].max(1.0));
            }
            assert_eq!((a.centre, a.extra), (b.centre, b.extra));
        }
        assert_eq!(others(&tuned), others(&halo));
        // A style without a ring gets none from the strength.
        let streak = LensFlare {
            ring: MAX_FLARE_RING,
            ..LensFlare::preset(1)
        };
        assert!(rings(&streak).is_empty());
        // Hostile values set on the fields directly are kept in range.
        for (ring, ring_size) in [
            (f32::NAN, f32::NAN),
            (f32::INFINITY, f32::INFINITY),
            (-1.0, -1.0),
            (1e30, 1e30),
        ] {
            let f = LensFlare {
                ring,
                ring_size,
                ..halo
            };
            for e in f.elements(size) {
                assert!(e.radius.is_finite() && e.radius >= 0.0);
                assert!(e.colour.iter().all(|c| c.is_finite() && *c >= 0.0));
            }
            let back = LensFlare::from_params(&f.params()).unwrap();
            assert!((0.0..=MAX_FLARE_RING).contains(&back.ring));
            assert!((MIN_FLARE_RING_SIZE..=MAX_FLARE_RING_SIZE).contains(&back.ring_size));
        }
    }

    #[test]
    fn the_light_can_be_put_at_a_canvas_point() {
        let f = LensFlare::preset(1).with_light_at((150.0, 50.0), (300.0, 200.0));
        assert_eq!((f.x, f.y), (0.5, 0.25));
        assert_eq!(f.light_point((300.0, 200.0)), (150.0, 50.0));
        let far = f.with_light_at((1e9, -1e9), (300.0, 200.0));
        assert_eq!((far.x, far.y), (2.0, -1.0));
        let nan = f.with_light_at((f32::NAN, 0.0), (300.0, 200.0));
        assert_eq!(nan.x, 0.5);
    }
}
