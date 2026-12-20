//! Seeded, repeatable noise and random numbers: an integer hash (the SplitMix64 finaliser) on
//! lattice points, value noise with a quintic fade between them, and octaves of it.

/// The SplitMix64 finaliser: a good mix of the bits of `x`.
pub fn mix(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

/// A number in 0..1 from 53 bits of a hash.
pub fn unit(h: u64) -> f64 {
    (h >> 11) as f64 / (1u64 << 53) as f64
}

/// A value in -1..1 at lattice point `i`.
fn lattice(i: i64, seed: u64) -> f64 {
    unit(mix(seed ^ mix(i as u64))) * 2.0 - 1.0
}

fn lattice2(i: i64, j: i64, seed: u64) -> f64 {
    lattice(j, seed ^ mix(i as u64 ^ 0x2545_f491_4f6c_dd1d))
}

fn lattice3(i: i64, j: i64, k: i64, seed: u64) -> f64 {
    lattice2(j, k, seed ^ mix(i as u64 ^ 0x6c62_272e_07bb_0142))
}

fn fade(t: f64) -> f64 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

/// Lattice coordinates are kept in this range so they stay exact.
const SPAN: f64 = 1e12;

fn split(x: f64) -> (i64, f64) {
    let x = x.clamp(-SPAN, SPAN);
    let f = x.floor();
    (f as i64, fade(x - f))
}

/// Smooth noise in -1..1 along a line.
pub fn noise1(x: f64, seed: u64) -> f64 {
    let (i, s) = split(x);
    let (a, b) = (lattice(i, seed), lattice(i.wrapping_add(1), seed));
    a + (b - a) * s
}

pub fn noise2(x: f64, y: f64, seed: u64) -> f64 {
    let (i, s) = split(x);
    let (j, u) = split(y);
    let row = |j: i64| {
        let (a, b) = (lattice2(i, j, seed), lattice2(i.wrapping_add(1), j, seed));
        a + (b - a) * s
    };
    let (a, b) = (row(j), row(j.wrapping_add(1)));
    a + (b - a) * u
}

pub fn noise3(x: f64, y: f64, z: f64, seed: u64) -> f64 {
    let (i, s) = split(x);
    let (j, u) = split(y);
    let (k, w) = split(z);
    let plane = |k: i64| {
        let row = |j: i64| {
            let a = lattice3(i, j, k, seed);
            let b = lattice3(i.wrapping_add(1), j, k, seed);
            a + (b - a) * s
        };
        let (a, b) = (row(j), row(j.wrapping_add(1)));
        a + (b - a) * u
    };
    let (a, b) = (plane(k), plane(k.wrapping_add(1)));
    a + (b - a) * w
}

/// `octaves` layers of line noise, each twice as fast and `mult` times as strong as the one
/// before, scaled back to -1..1.
pub fn fractal1(x: f64, seed: u64, octaves: u32, mult: f64) -> f64 {
    let (mut sum, mut weight, mut amp, mut f) = (0.0, 0.0, 1.0, 1.0);
    for o in 0..octaves.max(1) {
        sum += amp * noise1(x * f + o as f64 * 31.7, mix(seed ^ o as u64));
        weight += amp;
        amp *= mult;
        f *= 2.0;
    }
    if weight.abs() < 1e-12 {
        0.0
    } else {
        sum / weight
    }
}
