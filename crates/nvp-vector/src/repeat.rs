//! Repeat a shape: copies along a line, round a centre, on a grid or along another path. This
//! file only works out where each copy goes (a transform per copy, the first being the shape
//! itself where that makes sense); the caller applies them with `VectorData::transformed`.

use nvp_core::Transform;

type P = (f32, f32);

/// The most copies one repeat may make.
pub const MAX_COPIES: usize = 400;
const LIMIT: f32 = 1.0e6;

#[derive(Clone, Debug, PartialEq)]
pub enum Repeat {
    /// `count` copies, each moved by (`dx`, `dy`) from the one before, turned by `angle` degrees
    /// and scaled by `scale` (1 = same size) more.
    Linear {
        count: usize,
        dx: f32,
        dy: f32,
        angle: f32,
        scale: f32,
    },
    /// `count` copies round `centre` over `sweep` degrees (360 = all the way round). With
    /// `turn` the copies are turned with the circle, otherwise they only move.
    Radial {
        count: usize,
        centre: P,
        sweep: f32,
        turn: bool,
    },
    /// `cols` x `rows` copies `dx` and `dy` apart.
    Grid {
        cols: usize,
        rows: usize,
        dx: f32,
        dy: f32,
    },
    /// `count` copies evenly spread along the line `path` (a flattened outline, `closed` or
    /// not), turned to follow it when `follow` is set, plus `angle` degrees.
    AlongPath {
        count: usize,
        path: Vec<P>,
        closed: bool,
        follow: bool,
        angle: f32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepeatError {
    /// A number is not finite or too big.
    BadNumber,
    /// Fewer than two or more than `MAX_COPIES` copies.
    Count,
    /// The path to follow has no length.
    NoPath,
}

impl std::fmt::Display for RepeatError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            RepeatError::BadNumber => "a number is out of range",
            RepeatError::Count => "make between 2 and 400 copies",
            RepeatError::NoPath => "the path to follow has no length",
        })
    }
}

fn ok(values: &[f32]) -> Result<(), RepeatError> {
    if values.iter().all(|v| v.is_finite() && v.abs() <= LIMIT) {
        Ok(())
    } else {
        Err(RepeatError::BadNumber)
    }
}

fn count_ok(n: usize) -> Result<(), RepeatError> {
    if (2..=MAX_COPIES).contains(&n) {
        Ok(())
    } else {
        Err(RepeatError::Count)
    }
}

/// The point at distance `s` along the polyline and the direction there, in degrees.
fn along(path: &[P], closed: bool, s: f32) -> (P, f32) {
    let n = path.len();
    let segs = if closed { n } else { n - 1 };
    let mut left = s;
    for i in 0..segs {
        let (a, b) = (path[i], path[(i + 1) % n]);
        let l = (b.0 - a.0).hypot(b.1 - a.1);
        if left <= l || i + 1 == segs {
            let t = if l > 1.0e-9 {
                (left / l).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let angle = (b.1 - a.1).atan2(b.0 - a.0).to_degrees();
            return ((a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t), angle);
        }
        left -= l;
    }
    (path[0], 0.0)
}

/// One transform per copy for a shape whose middle is `centre`.
pub fn transforms(centre: P, kind: &Repeat) -> Result<Vec<Transform>, RepeatError> {
    ok(&[centre.0, centre.1])?;
    match kind {
        Repeat::Linear {
            count,
            dx,
            dy,
            angle,
            scale,
        } => {
            count_ok(*count)?;
            ok(&[*dx, *dy, *angle, *scale])?;
            if *scale <= 0.0 || *scale > 100.0 {
                return Err(RepeatError::BadNumber);
            }
            Ok((0..*count)
                .map(|i| {
                    let k = i as f32;
                    let s = scale.powf(k).clamp(1.0e-4, 1.0e4);
                    Transform::scale_about(s, s, centre)
                        .then(Transform::rotate_about(angle * k, centre))
                        .then(Transform::translate(dx * k, dy * k))
                })
                .collect())
        }
        Repeat::Radial {
            count,
            centre: c,
            sweep,
            turn,
        } => {
            count_ok(*count)?;
            ok(&[c.0, c.1, *sweep])?;
            let step = if sweep.abs() >= 360.0 {
                *sweep / *count as f32
            } else {
                *sweep / (*count - 1) as f32
            };
            Ok((0..*count)
                .map(|i| {
                    let a = step * i as f32;
                    if *turn {
                        Transform::rotate_about(a, *c)
                    } else {
                        let p = Transform::rotate_about(a, *c).apply(centre);
                        Transform::translate(p.0 - centre.0, p.1 - centre.1)
                    }
                })
                .collect())
        }
        Repeat::Grid { cols, rows, dx, dy } => {
            ok(&[*dx, *dy])?;
            if *cols == 0 || *rows == 0 || cols.saturating_mul(*rows) > MAX_COPIES {
                return Err(RepeatError::Count);
            }
            count_ok(cols * rows)?;
            Ok((0..cols * rows)
                .map(|i| {
                    let (col, row) = (i % cols, i / cols);
                    Transform::translate(*dx * col as f32, *dy * row as f32)
                })
                .collect())
        }
        Repeat::AlongPath {
            count,
            path,
            closed,
            follow,
            angle,
        } => {
            count_ok(*count)?;
            ok(&[*angle])?;
            if path.len() < 2 || path.iter().any(|p| ok(&[p.0, p.1]).is_err()) {
                return Err(RepeatError::NoPath);
            }
            let segs = if *closed { path.len() } else { path.len() - 1 };
            let total: f32 = (0..segs)
                .map(|i| {
                    let (a, b) = (path[i], path[(i + 1) % path.len()]);
                    (b.0 - a.0).hypot(b.1 - a.1)
                })
                .sum();
            if total < 1.0e-4 {
                return Err(RepeatError::NoPath);
            }
            Ok((0..*count)
                .map(|i| {
                    let s = if *closed {
                        total * i as f32 / *count as f32
                    } else {
                        total * i as f32 / (*count - 1) as f32
                    };
                    let (p, dir) = along(path, *closed, s);
                    let turn = if *follow { dir } else { 0.0 } + angle;
                    Transform::translate(-centre.0, -centre.1)
                        .then(Transform::rotate_about(turn, (0.0, 0.0)))
                        .then(Transform::translate(p.0, p.1))
                })
                .collect())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linear_copies_step_and_the_first_is_the_shape() {
        let t = transforms(
            (10.0, 10.0),
            &Repeat::Linear {
                count: 4,
                dx: 20.0,
                dy: 5.0,
                angle: 0.0,
                scale: 1.0,
            },
        )
        .expect("copies");
        assert_eq!(t.len(), 4);
        let p0 = t[0].apply((10.0, 10.0));
        assert!((p0.0 - 10.0).abs() < 1e-4 && (p0.1 - 10.0).abs() < 1e-4);
        let p = t[3].apply((10.0, 10.0));
        assert!((p.0 - 70.0).abs() < 1e-3 && (p.1 - 25.0).abs() < 1e-3);
    }

    #[test]
    fn radial_copies_lie_on_the_circle_and_grid_copies_on_the_grid() {
        let t = transforms(
            (100.0, 0.0),
            &Repeat::Radial {
                count: 4,
                centre: (0.0, 0.0),
                sweep: 360.0,
                turn: false,
            },
        )
        .expect("copies");
        let p = t[1].apply((100.0, 0.0));
        assert!(p.0.abs() < 1e-2 && (p.1 - 100.0).abs() < 1e-2, "{p:?}");
        let t = transforms(
            (0.0, 0.0),
            &Repeat::Grid {
                cols: 3,
                rows: 2,
                dx: 10.0,
                dy: 20.0,
            },
        )
        .expect("copies");
        assert_eq!(t.len(), 6);
        assert_eq!(t[5].apply((0.0, 0.0)), (20.0, 20.0));
    }

    #[test]
    fn along_a_path_the_copies_sit_on_it_and_turn_with_it() {
        let t = transforms(
            (0.0, 0.0),
            &Repeat::AlongPath {
                count: 3,
                path: vec![(0.0, 0.0), (100.0, 0.0), (100.0, 100.0)],
                closed: false,
                follow: true,
                angle: 0.0,
            },
        )
        .expect("copies");
        let p0 = t[0].apply((0.0, 0.0));
        assert!(p0.0.abs() < 1e-3 && p0.1.abs() < 1e-3);
        let p = t[1].apply((0.0, 0.0));
        assert!((p.0 - 100.0).abs() < 1e-2 && p.1.abs() < 1e-2, "{p:?}");
        let end = t[2].apply((10.0, 0.0));
        assert!(
            (end.0 - 100.0).abs() < 1e-2 && (end.1 - 110.0).abs() < 1e-2,
            "turned down: {end:?}"
        );
    }

    #[test]
    fn bad_input_is_refused() {
        let lin = |count, dx| Repeat::Linear {
            count,
            dx,
            dy: 0.0,
            angle: 0.0,
            scale: 1.0,
        };
        let c = (0.0, 0.0);
        assert_eq!(transforms(c, &lin(1, 1.0)).unwrap_err(), RepeatError::Count);
        assert_eq!(
            transforms(c, &lin(401, 1.0)).unwrap_err(),
            RepeatError::Count
        );
        assert_eq!(
            transforms(c, &lin(3, f32::NAN)).unwrap_err(),
            RepeatError::BadNumber
        );
        let big = Repeat::Grid {
            cols: 100,
            rows: 100,
            dx: 1.0,
            dy: 1.0,
        };
        assert_eq!(transforms(c, &big).unwrap_err(), RepeatError::Count);
        let flat = Repeat::AlongPath {
            count: 3,
            path: vec![(1.0, 1.0), (1.0, 1.0)],
            closed: false,
            follow: false,
            angle: 0.0,
        };
        assert_eq!(transforms(c, &flat).unwrap_err(), RepeatError::NoPath);
    }

    #[test]
    fn random_parameters_never_panic_and_give_finite_transforms() {
        let mut seed = 5u64;
        let mut rnd = move |lo: f32, hi: f32| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            lo + (hi - lo) * ((seed >> 33) as f32) / (u32::MAX >> 1) as f32
        };
        for i in 0..400 {
            let kind = match i % 4 {
                0 => Repeat::Linear {
                    count: rnd(0.0, 450.0) as usize,
                    dx: rnd(-1e7, 1e7),
                    dy: rnd(-50.0, 50.0),
                    angle: rnd(-720.0, 720.0),
                    scale: rnd(-1.0, 3.0),
                },
                1 => Repeat::Radial {
                    count: rnd(0.0, 450.0) as usize,
                    centre: (rnd(-100.0, 100.0), rnd(-100.0, 100.0)),
                    sweep: rnd(-720.0, 720.0),
                    turn: i % 8 == 1,
                },
                2 => Repeat::Grid {
                    cols: rnd(0.0, 30.0) as usize,
                    rows: rnd(0.0, 30.0) as usize,
                    dx: rnd(-50.0, 50.0),
                    dy: rnd(-50.0, 50.0),
                },
                _ => Repeat::AlongPath {
                    count: rnd(0.0, 450.0) as usize,
                    path: (0..rnd(0.0, 6.0) as usize)
                        .map(|_| (rnd(-100.0, 100.0), rnd(-100.0, 100.0)))
                        .collect(),
                    closed: i % 8 == 3,
                    follow: true,
                    angle: rnd(-90.0, 90.0),
                },
            };
            if let Ok(ts) = transforms((rnd(-50.0, 50.0), rnd(-50.0, 50.0)), &kind) {
                assert!((2..=MAX_COPIES).contains(&ts.len()));
                for t in ts {
                    let p = t.apply((3.0, 4.0));
                    assert!(p.0.is_finite() && p.1.is_finite());
                }
            }
        }
    }
}
