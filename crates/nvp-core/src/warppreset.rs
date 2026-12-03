//! Warp presets for Free Transform's Warp mode: smooth bends of a box described by a few
//! numbers (bend, horizontal and vertical distortion) instead of a hand-dragged grid.
//!
//! Every preset is an own formula (plain geometry: parabolas, circular arcs, sines, a radial
//! swell, a twist) that maps a point of the unit box to where it goes, also in box units.
//! The names are generic geometry words. A preset is used through `WarpSpec::mesh`, which
//! samples it on a 4 x 4 grid of control points; that grid becomes an ordinary mesh warp
//! (`WarpKind::Mesh`) for pixels and the same smooth surface is used for shapes, so every
//! target bends in the same way.

use std::f32::consts::PI;

/// The warp presets. `Custom` = a grid that was dragged by hand.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum WarpPreset {
    #[default]
    Custom,
    Arc,
    ArcLower,
    ArcUpper,
    Arch,
    Bulge,
    ShellLower,
    ShellUpper,
    Flag,
    Wave,
    Fish,
    Rise,
    Fisheye,
    Inflate,
    Squeeze,
    Twist,
}

impl WarpPreset {
    /// Every preset, `Custom` first.
    pub const ALL: [WarpPreset; 16] = [
        WarpPreset::Custom,
        WarpPreset::Arc,
        WarpPreset::ArcLower,
        WarpPreset::ArcUpper,
        WarpPreset::Arch,
        WarpPreset::Bulge,
        WarpPreset::ShellLower,
        WarpPreset::ShellUpper,
        WarpPreset::Flag,
        WarpPreset::Wave,
        WarpPreset::Fish,
        WarpPreset::Rise,
        WarpPreset::Fisheye,
        WarpPreset::Inflate,
        WarpPreset::Squeeze,
        WarpPreset::Twist,
    ];

    /// The name people see.
    pub fn label(self) -> &'static str {
        match self {
            WarpPreset::Custom => "Custom",
            WarpPreset::Arc => "Arc",
            WarpPreset::ArcLower => "Arc Lower",
            WarpPreset::ArcUpper => "Arc Upper",
            WarpPreset::Arch => "Arch",
            WarpPreset::Bulge => "Bulge",
            WarpPreset::ShellLower => "Shell Lower",
            WarpPreset::ShellUpper => "Shell Upper",
            WarpPreset::Flag => "Flag",
            WarpPreset::Wave => "Wave",
            WarpPreset::Fish => "Fish",
            WarpPreset::Rise => "Rise",
            WarpPreset::Fisheye => "Fisheye",
            WarpPreset::Inflate => "Inflate",
            WarpPreset::Squeeze => "Squeeze",
            WarpPreset::Twist => "Twist",
        }
    }

    /// The name in files and the agent API (`arc_lower`).
    pub fn code(self) -> &'static str {
        match self {
            WarpPreset::Custom => "custom",
            WarpPreset::Arc => "arc",
            WarpPreset::ArcLower => "arc_lower",
            WarpPreset::ArcUpper => "arc_upper",
            WarpPreset::Arch => "arch",
            WarpPreset::Bulge => "bulge",
            WarpPreset::ShellLower => "shell_lower",
            WarpPreset::ShellUpper => "shell_upper",
            WarpPreset::Flag => "flag",
            WarpPreset::Wave => "wave",
            WarpPreset::Fish => "fish",
            WarpPreset::Rise => "rise",
            WarpPreset::Fisheye => "fisheye",
            WarpPreset::Inflate => "inflate",
            WarpPreset::Squeeze => "squeeze",
            WarpPreset::Twist => "twist",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.code() == code)
    }
}

/// A preset with its numbers. `bend`, `h` and `v` are fractions in -1..=1 (shown as percent).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WarpSpec {
    pub preset: WarpPreset,
    /// How strongly the preset bends.
    pub bend: f32,
    /// Horizontal distortion: one side taller than the other (a flat perspective look).
    pub h: f32,
    /// Vertical distortion: the top wider than the bottom, or the other way round.
    pub v: f32,
}

impl Default for WarpSpec {
    fn default() -> Self {
        Self {
            preset: WarpPreset::Custom,
            bend: 0.5,
            h: 0.0,
            v: 0.0,
        }
    }
}

/// Grid points per side of the mesh a preset is sampled into.
pub const PRESET_GRID: u32 = 4;

impl WarpSpec {
    /// The numbers clamped to their range (non-finite = 0).
    pub fn cleaned(self) -> Self {
        let c = |v: f32| {
            if v.is_finite() {
                v.clamp(-1.0, 1.0)
            } else {
                0.0
            }
        };
        Self {
            preset: self.preset,
            bend: c(self.bend),
            h: c(self.h),
            v: c(self.v),
        }
    }

    /// Where the point (`u`, `v`) of the unit box (0..=1 each, y down) goes, in box units.
    /// `Custom` (and a spec of all zeros) leaves it where it is.
    pub fn map(&self, u: f32, v: f32) -> (f32, f32) {
        let s = self.cleaned();
        // Centred coordinates, -1..=1.
        let (x, y) = (2.0 * u - 1.0, 2.0 * v - 1.0);
        let b = s.bend;
        let (mut nx, mut ny) = match s.preset {
            WarpPreset::Custom => (x, y),
            WarpPreset::Arc => arc(x, y, b),
            WarpPreset::ArcLower => (x, y + b * (1.0 - x * x) * (y + 1.0) / 2.0),
            WarpPreset::ArcUpper => (x, y - b * (1.0 - x * x) * (1.0 - y) / 2.0),
            WarpPreset::Arch => (x, y - b * (1.0 - x * x)),
            WarpPreset::Bulge => (x, y * (1.0 + b * (1.0 - x * x))),
            WarpPreset::ShellLower => (x, y - b * x * x * (y + 1.0) / 2.0),
            WarpPreset::ShellUpper => (x, y + b * x * x * (1.0 - y) / 2.0),
            WarpPreset::Flag => (x, y + b * 0.4 * (PI * x).sin()),
            WarpPreset::Wave => (
                x,
                y + b * 0.35 * (PI * x + PI / 2.0 * y).sin() * (1.0 - 0.3 * y * y),
            ),
            WarpPreset::Fish => (x, y * (1.0 + b * 0.6 * (PI * (x + 1.0) / 2.0).cos())),
            WarpPreset::Rise => (x, y - b * 0.5 * (PI * x / 2.0).sin()),
            WarpPreset::Fisheye => {
                let r2 = x * x + y * y;
                let f = 1.0 + b * 0.5 * (1.0 - r2).max(0.0);
                (x * f, y * f)
            }
            WarpPreset::Inflate => (
                x * (1.0 + b * 0.5 * (1.0 - y * y)),
                y * (1.0 + b * 0.5 * (1.0 - x * x)),
            ),
            WarpPreset::Squeeze => (
                x * (1.0 - b * 0.5 * (1.0 - y * y)),
                y * (1.0 + b * 0.3 * (1.0 - x * x)),
            ),
            WarpPreset::Twist => {
                let r2 = (x * x + y * y) / 2.0;
                let a = b * PI / 2.0 * (1.0 - r2).max(0.0);
                let (sn, cs) = a.sin_cos();
                (x * cs - y * sn, x * sn + y * cs)
            }
        };
        // Horizontal distortion: the right side taller than the left (h > 0); vertical: the
        // bottom wider than the top (v > 0).
        if s.h != 0.0 {
            ny *= 1.0 + s.h * 0.5 * nx;
        }
        if s.v != 0.0 {
            nx *= 1.0 + s.v * 0.5 * ny;
        }
        ((nx + 1.0) / 2.0, (ny + 1.0) / 2.0)
    }

    /// The preset sampled on a `PRESET_GRID` x `PRESET_GRID` grid, row-major, in box units.
    pub fn mesh(&self) -> Vec<[f32; 2]> {
        let n = PRESET_GRID;
        let mut out = Vec::with_capacity((n * n) as usize);
        for j in 0..n {
            for i in 0..n {
                let (u, v) = (i as f32 / (n - 1) as f32, j as f32 / (n - 1) as f32);
                let (x, y) = self.map(u, v);
                out.push([x, y]);
            }
        }
        out
    }
}

/// The whole box bent along circular arcs about one centre: the middle line becomes an arc
/// through the box's middle, lines across the box point at the centre.
fn arc(x: f32, y: f32, b: f32) -> (f32, f32) {
    // Half the angle the middle line spans.
    let k = b * PI / 3.0;
    if k.abs() < 1e-4 {
        return (x, y);
    }
    let r0 = 1.0 / k;
    let r = r0 - y;
    let phi = x * k;
    (r * phi.sin(), r0 - r * phi.cos())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: (f32, f32), b: (f32, f32)) -> bool {
        (a.0 - b.0).abs() < 1e-4 && (a.1 - b.1).abs() < 1e-4
    }

    #[test]
    fn a_zero_bend_leaves_the_box_as_it_is() {
        for p in WarpPreset::ALL {
            let s = WarpSpec {
                preset: p,
                bend: 0.0,
                h: 0.0,
                v: 0.0,
            };
            for (u, v) in [(0.0, 0.0), (0.3, 0.7), (1.0, 1.0), (0.5, 0.5)] {
                assert!(close(s.map(u, v), (u, v)), "{p:?} {u} {v}");
            }
        }
    }

    #[test]
    fn presets_bend_the_way_their_names_say() {
        let spec = |preset| WarpSpec {
            preset,
            bend: 0.5,
            h: 0.0,
            v: 0.0,
        };
        // Arch: the middle of the top edge rises, the corners stay.
        let a = spec(WarpPreset::Arch);
        assert!(a.map(0.5, 0.0).1 < -0.2);
        assert!(close(a.map(0.0, 0.0), (0.0, 0.0)));
        // Bulge: the top goes up and the bottom down in the middle.
        let b = spec(WarpPreset::Bulge);
        assert!(b.map(0.5, 0.0).1 < 0.0 && b.map(0.5, 1.0).1 > 1.0);
        // Arc Upper changes only the top, Arc Lower only the bottom.
        assert!(close(spec(WarpPreset::ArcUpper).map(0.5, 1.0), (0.5, 1.0)));
        assert!(close(spec(WarpPreset::ArcLower).map(0.5, 0.0), (0.5, 0.0)));
        // Arc: the middle stays, the ends drop for a positive bend.
        let arc = spec(WarpPreset::Arc);
        assert!(close(arc.map(0.5, 0.5), (0.5, 0.5)));
        assert!(arc.map(1.0, 0.5).1 > 0.6 && arc.map(0.0, 0.5).1 > 0.6);
        // Twist turns points about the middle and keeps the middle.
        let t = spec(WarpPreset::Twist);
        assert!(close(t.map(0.5, 0.5), (0.5, 0.5)));
        assert!(!close(t.map(0.75, 0.5), (0.75, 0.5)));
        // Horizontal distortion makes the right side taller.
        let h = WarpSpec {
            preset: WarpPreset::Custom,
            bend: 0.0,
            h: 0.5,
            v: 0.0,
        };
        let right = h.map(1.0, 1.0).1 - h.map(1.0, 0.0).1;
        let left = h.map(0.0, 1.0).1 - h.map(0.0, 0.0).1;
        assert!(right > left);
    }

    #[test]
    fn the_mesh_is_a_four_by_four_grid_and_codes_round_trip() {
        let s = WarpSpec {
            preset: WarpPreset::Flag,
            ..WarpSpec::default()
        };
        let m = s.mesh();
        assert_eq!(m.len(), 16);
        assert_eq!(m[0], [0.0, 0.0]);
        for p in WarpPreset::ALL {
            assert_eq!(WarpPreset::from_code(p.code()), Some(p));
        }
        assert_eq!(WarpPreset::from_code("nonsense"), None);
        let wild = WarpSpec {
            preset: WarpPreset::Bulge,
            bend: f32::NAN,
            h: 9.0,
            v: -9.0,
        }
        .cleaned();
        assert_eq!((wild.bend, wild.h, wild.v), (0.0, 1.0, -1.0));
    }
}
