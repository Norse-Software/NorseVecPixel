//! The particle emitter (`fxlib::FxKind::Particles`): a deterministic simulation in closed
//! form. Particle `i` is born at time `i / rate`; everything about it (where on the emitter,
//! direction, speed, size, wobble) comes from the noise hash of `i` and the seed, and its place
//! at age `a` is a formula of `a` (launch velocity, gravity, a smooth noise wobble). So any
//! frame can be drawn on its own, in any order, scrubbing gives the same picture as playing, and
//! the CPU reference and the GPU draw the same list (`simulate` runs once per frame for both).
//! At most `fxlib::MAX_PARTICLES` are alive (the oldest are dropped). Own design.

use crate::filter::noise_unit;
use crate::fxlib::{Fx, FxKind, MAX_PARTICLES, value_noise};

/// One particle as drawn: centre (canvas pixels), radius, direction of travel (cos, sin),
/// stretch along it (sparks), opacity, colour (sRGB) and shape (0 soft dot, 1 dot, 2 square,
/// 3 ring, 4 spark).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Particle {
    pub x: f32,
    pub y: f32,
    pub radius: f32,
    pub dir: [f32; 2],
    pub stretch: f32,
    pub alpha: f32,
    pub colour: [f32; 3],
    pub shape: u32,
}

impl Particle {
    /// How far from its centre (canvas pixels) the particle can colour a pixel.
    pub fn reach(&self) -> f32 {
        self.radius * self.stretch.max(1.0) + 1.5
    }

    /// Coverage (0..=1) of the pixel centre `(qx, qy)`. The shader's `particle_cover` is the
    /// same formula.
    pub fn cover(&self, qx: f32, qy: f32) -> f32 {
        cover(
            qx - self.x,
            qy - self.y,
            self.radius,
            self.dir,
            self.stretch,
            self.shape,
        )
    }
}

/// Coverage of a particle at offset (`dx`, `dy`) from its centre.
pub fn cover(dx: f32, dy: f32, r: f32, dir: [f32; 2], stretch: f32, shape: u32) -> f32 {
    let r = r.max(0.0);
    match shape {
        1 => (r - (dx * dx + dy * dy).sqrt() + 0.5).clamp(0.0, 1.0),
        2 => (r - dx.abs().max(dy.abs()) + 0.5).clamp(0.0, 1.0),
        3 => {
            let d = (dx * dx + dy * dy).sqrt();
            let th = (r * 0.25).max(1.0);
            (th / 2.0 - (d - (r - th / 2.0)).abs() + 0.5).clamp(0.0, 1.0)
        }
        _ => {
            // Soft dot (spark = soft dot stretched along the direction of travel).
            let (along, across) = (dx * dir[0] + dy * dir[1], -dx * dir[1] + dy * dir[0]);
            let s = if shape == 4 { stretch.max(1.0) } else { 1.0 };
            let d = ((along / s) * (along / s) + across * across).sqrt();
            let t = (1.0 - d / r.max(0.5)).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        }
    }
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// The particles alive at the effect's clock, oldest first (`out` is cleared first and kept by
/// the caller, so a frame allocates nothing once it has room). `canvas` = width, height.
pub fn simulate(fx: &Fx, canvas: (f32, f32), out: &mut Vec<Particle>) {
    out.clear();
    if fx.kind != FxKind::Particles {
        return;
    }
    let g = |id: &str| fx.get(id);
    let (t, rate, life) = (g("clock"), g("rate"), g("lifetime").max(0.05));
    if rate <= 0.0 || !t.is_finite() || t < 0.0 {
        return;
    }
    let (w, h) = canvas;
    let seed = g("seed") as u32;
    let (ex, ey) = (g("x") * w, g("y") * h);
    let (ew, eh) = (g("emitter_width"), g("emitter_height"));
    let emitter = g("emitter") as u32;
    let shape = g("shape") as u32;
    let variation = g("variation");
    let (speed, direction, spread) = (g("speed"), g("direction"), g("spread"));
    let (gravity, turb) = (g("gravity"), g("turbulence"));
    let (s0, s1) = (g("size_start"), g("size_end"));
    let (o0, o1) = (g("opacity_start"), g("opacity_end"));
    let (c0, c1) = (fx.colour("color_start"), fx.colour("color_end"));
    // Births up to now, and the oldest still alive (f64: rate x time can pass 2^24).
    let (rate, life, t) = (f64::from(rate), f64::from(life), f64::from(t));
    let last = (t * rate).floor() as i64;
    let first = ((t - life) * rate).ceil().max(0.0) as i64;
    let first = first.max(last - MAX_PARTICLES as i64 + 1);
    for i in first..=last {
        let born = i as f64 / rate;
        let age = t - born;
        if age < 0.0 || age >= life {
            continue;
        }
        let (lo, hi) = (i as u32, (i >> 32) as u32 ^ seed.wrapping_mul(0x9e37));
        let hsh = |salt: u32| noise_unit(lo, hi, salt, seed);
        let (bx, by) = match emitter {
            1 => (ex + (hsh(0) - 0.5) * ew, ey),
            2 => {
                let a = hsh(0) * std::f32::consts::TAU;
                (ex + a.cos() * ew / 2.0, ey + a.sin() * ew / 2.0)
            }
            3 => (ex + (hsh(0) - 0.5) * ew, ey + (hsh(1) - 0.5) * eh),
            _ => (ex, ey),
        };
        let ang = (direction + (hsh(2) - 0.5) * spread).to_radians();
        let sp = speed * (1.0 + variation * (hsh(3) - 0.5));
        let (vx, vy) = (ang.cos() * sp, ang.sin() * sp);
        let a = age as f32;
        let u = (age / life) as f32;
        let mut x = bx + vx * a;
        let mut y = by + vy * a + 0.5 * gravity * a * a;
        if turb > 0.0 {
            let k = hsh(4) * 997.0;
            x += turb * (value_noise(a * 1.5, k, 11, seed) - 0.5) * 2.0;
            y += turb * (value_noise(a * 1.5, k, 12, seed) - 0.5) * 2.0;
        }
        let size = mix(s0, s1, u) * (1.0 + variation * (hsh(5) - 0.5));
        let alpha = mix(o0, o1, u).clamp(0.0, 1.0);
        if alpha <= 0.0 || size <= 0.0 {
            continue;
        }
        let (tvx, tvy) = (vx, vy + gravity * a);
        let v = (tvx * tvx + tvy * tvy).sqrt();
        let dir = if v > 1e-6 {
            [tvx / v, tvy / v]
        } else {
            [1.0, 0.0]
        };
        out.push(Particle {
            x,
            y,
            radius: size / 2.0,
            dir,
            stretch: (1.0 + v * 0.02).min(6.0),
            alpha,
            colour: [
                mix(c0[0], c1[0], u),
                mix(c0[1], c1[1], u),
                mix(c0[2], c1[2], u),
            ],
            shape,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn emitter(rate: f32, life: f32, t: f32) -> Fx {
        let mut fx = Fx::new(FxKind::Particles);
        fx.set("rate", rate);
        fx.set("lifetime", life);
        fx.set_clock(t);
        fx
    }

    #[test]
    fn the_same_frame_gives_the_same_particles_in_any_order() {
        let fx = emitter(200.0, 2.0, 3.25);
        let (mut a, mut b) = (Vec::new(), Vec::new());
        simulate(&fx, (640.0, 360.0), &mut a);
        // Another frame in between must not change the answer (no hidden state).
        simulate(&emitter(200.0, 2.0, 0.7), (640.0, 360.0), &mut b);
        simulate(&fx, (640.0, 360.0), &mut b);
        assert_eq!(a, b);
        assert!(
            (390..=401).contains(&a.len()),
            "about rate x life alive: {}",
            a.len()
        );
    }

    #[test]
    fn particles_are_born_over_time_and_fall_with_gravity() {
        let mut v = Vec::new();
        simulate(&emitter(10.0, 5.0, 0.0), (100.0, 100.0), &mut v);
        assert_eq!(v.len(), 1, "only particle 0 at t = 0");
        simulate(&emitter(10.0, 5.0, 1.0), (100.0, 100.0), &mut v);
        assert_eq!(v.len(), 11);
        let mut fx = emitter(10.0, 5.0, 2.0);
        fx.set("speed", 0.0);
        fx.set("turbulence", 0.0);
        fx.set("gravity", 100.0);
        fx.set("variation", 0.0);
        simulate(&fx, (100.0, 100.0), &mut v);
        // Particle 0 is 2 s old: it fell 0.5 * 100 * 4 = 200 px below the emitter.
        assert!((v[0].y - (70.0 + 200.0)).abs() < 1e-3, "{}", v[0].y);
        assert!(v[0].y > v[v.len() - 1].y, "older ones fell further");
    }

    #[test]
    fn the_count_is_bounded_and_hostile_settings_are_safe() {
        let mut v = Vec::new();
        simulate(&emitter(50_000.0, 30.0, 100.0), (1920.0, 1080.0), &mut v);
        assert!(v.len() <= MAX_PARTICLES);
        assert!(v.len() > MAX_PARTICLES - 10);
        let fx = Fx::from_params(
            FxKind::Particles,
            &vec![f32::NAN; FxKind::Particles.count()],
        )
        .unwrap();
        simulate(&fx, (100.0, 100.0), &mut v);
        for p in &v {
            assert!(p.x.is_finite() && p.y.is_finite() && p.radius.is_finite());
        }
        // A clock far in the future keeps exact birth times.
        simulate(&emitter(50_000.0, 0.05, 900_000.0), (100.0, 100.0), &mut v);
        assert!(v.len() <= 2500 && !v.is_empty());
        simulate(&emitter(10.0, 1.0, -5.0), (100.0, 100.0), &mut v);
        assert!(v.is_empty(), "nothing before time zero");
    }

    #[test]
    fn coverage_is_full_inside_and_none_far_away() {
        for shape in 0..5 {
            let p = Particle {
                x: 10.0,
                y: 10.0,
                radius: 6.0,
                dir: [1.0, 0.0],
                stretch: 3.0,
                alpha: 1.0,
                colour: [1.0; 3],
                shape,
            };
            assert_eq!(p.cover(10.0 + p.reach() + 0.1, 10.0), 0.0, "shape {shape}");
            assert_eq!(p.cover(10.0, 10.0 + p.reach() + 0.1), 0.0, "shape {shape}");
            if shape != 3 {
                assert!(p.cover(10.0, 10.0) > 0.99, "shape {shape}");
            } else {
                assert!(p.cover(10.0 + 5.25, 10.0) > 0.99, "ring");
                assert_eq!(p.cover(10.0, 10.0), 0.0, "ring has a hole");
            }
        }
    }
}
