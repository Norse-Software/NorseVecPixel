//! Symmetry (mirror) painting: every dab of a stroke is repeated in mirrored or rotated places
//! around a centre. The copies are plain affine maps of the canvas, so they work the same for
//! every kind of dab (paint, eraser, layer mask, clone) and belong to the same stroke (one undo
//! step).

use nvp_core::Transform;

/// The kind of symmetry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SymMode {
    #[default]
    Off,
    /// Mirrored left to right across a vertical line through the centre.
    Vertical,
    /// Mirrored top to bottom across a horizontal line through the centre.
    Horizontal,
    /// Both mirrors: four copies.
    Both,
    /// `axes` copies turned evenly around the centre (with `mirror`, each also mirrored:
    /// a kaleidoscope).
    Radial,
}

impl SymMode {
    pub const ALL: [SymMode; 5] = [
        SymMode::Off,
        SymMode::Vertical,
        SymMode::Horizontal,
        SymMode::Both,
        SymMode::Radial,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SymMode::Off => "Off",
            SymMode::Vertical => "Vertical",
            SymMode::Horizontal => "Horizontal",
            SymMode::Both => "Both",
            SymMode::Radial => "Radial",
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            SymMode::Off => "off",
            SymMode::Vertical => "vertical",
            SymMode::Horizontal => "horizontal",
            SymMode::Both => "both",
            SymMode::Radial => "radial",
        }
    }

    pub fn from_code(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.code() == s)
    }
}

/// Fewest and most copies of radial symmetry.
pub const MIN_AXES: u32 = 2;
pub const MAX_AXES: u32 = 16;

/// Symmetry settings, in canvas pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Symmetry {
    pub mode: SymMode,
    /// Radial only: number of copies, `MIN_AXES..=MAX_AXES`.
    pub axes: u32,
    /// Radial only: mirror every copy too.
    pub mirror: bool,
    pub centre: (f32, f32),
    /// Turn of the axes in degrees (0 = upright).
    pub angle: f32,
}

impl Default for Symmetry {
    fn default() -> Self {
        Self {
            mode: SymMode::Off,
            axes: 6,
            mirror: false,
            centre: (0.0, 0.0),
            angle: 0.0,
        }
    }
}

/// The mirror across the line through `c` at `angle` degrees from the vertical.
fn mirror_about(c: (f32, f32), angle_deg: f32) -> Transform {
    // Reflection across a line with direction (sin a, cos a)... written as R(a) F R(-a), where
    // F mirrors x (a vertical axis).
    let f = Transform {
        a: -1.0,
        b: 0.0,
        c: 0.0,
        d: 1.0,
        tx: 0.0,
        ty: 0.0,
    };
    Transform::translate(-c.0, -c.1)
        .then(Transform::rotate_about(-angle_deg, (0.0, 0.0)))
        .then(f)
        .then(Transform::rotate_about(angle_deg, (0.0, 0.0)))
        .then(Transform::translate(c.0, c.1))
}

impl Symmetry {
    pub fn active(&self) -> bool {
        self.mode != SymMode::Off
    }

    /// The same with every number in range.
    pub fn sanitized(self) -> Self {
        let finite = |v: f32| if v.is_finite() { v } else { 0.0 };
        Self {
            mode: self.mode,
            axes: self.axes.clamp(MIN_AXES, MAX_AXES),
            mirror: self.mirror,
            centre: (
                finite(self.centre.0).clamp(-1e6, 1e6),
                finite(self.centre.1).clamp(-1e6, 1e6),
            ),
            angle: finite(self.angle).clamp(-360.0, 360.0),
        }
    }

    /// The maps that place the copies, in canvas pixels, WITHOUT the identity (the dab itself).
    pub fn copies(&self) -> Vec<Transform> {
        let s = self.sanitized();
        let c = s.centre;
        match s.mode {
            SymMode::Off => Vec::new(),
            SymMode::Vertical => vec![mirror_about(c, s.angle)],
            SymMode::Horizontal => vec![mirror_about(c, s.angle + 90.0)],
            SymMode::Both => vec![
                mirror_about(c, s.angle),
                mirror_about(c, s.angle + 90.0),
                Transform::rotate_about(180.0, c),
            ],
            SymMode::Radial => {
                let n = s.axes;
                let step = 360.0 / n as f32;
                let mut out: Vec<Transform> = (1..n)
                    .map(|k| Transform::rotate_about(step * k as f32, c))
                    .collect();
                if s.mirror {
                    out.extend((0..n).map(|k| {
                        mirror_about(c, s.angle).then(Transform::rotate_about(step * k as f32, c))
                    }));
                }
                out
            }
        }
    }

    /// Line segments (canvas pixels) to draw as the symmetry guides, each from the centre
    /// outwards `reach` pixels (mirror lines go both ways).
    pub fn axis_lines(&self, reach: f32) -> Vec<[(f32, f32); 2]> {
        let s = self.sanitized();
        let c = s.centre;
        let ray = |deg: f32| {
            let (sn, cs) = deg.to_radians().sin_cos();
            // 0 degrees points up.
            (c.0 + sn * reach, c.1 - cs * reach)
        };
        let line = |deg: f32| [ray(deg), ray(deg + 180.0)];
        match s.mode {
            SymMode::Off => Vec::new(),
            SymMode::Vertical => vec![line(s.angle)],
            SymMode::Horizontal => vec![line(s.angle + 90.0)],
            SymMode::Both => vec![line(s.angle), line(s.angle + 90.0)],
            SymMode::Radial => {
                let n = s.axes;
                let step = 360.0 / n as f32;
                (0..n)
                    .map(|k| [c, ray(s.angle + step * k as f32)])
                    .collect()
            }
        }
    }
}

/// The same maps for a layer whose pixels reach the canvas through `layer_to_canvas`: a dab at
/// layer pixel `p` lands at canvas `T p`, is copied by `M`, and goes back into the layer, so the
/// copy is `T^-1 M T`. A layer that cannot be inverted keeps no copies.
pub fn copies_in_layer(copies: &[Transform], layer_to_canvas: Transform) -> Vec<Transform> {
    let Some(inv) = layer_to_canvas.inverse() else {
        return Vec::new();
    };
    copies
        .iter()
        .map(|m| layer_to_canvas.then(*m).then(inv))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: (f32, f32), b: (f32, f32)) -> bool {
        (a.0 - b.0).abs() < 1e-3 && (a.1 - b.1).abs() < 1e-3
    }

    #[test]
    fn mirrors_and_rotations_land_where_expected() {
        let mut s = Symmetry {
            mode: SymMode::Vertical,
            centre: (100.0, 50.0),
            ..Symmetry::default()
        };
        let c = s.copies();
        assert_eq!(c.len(), 1);
        assert!(close(c[0].apply((80.0, 10.0)), (120.0, 10.0)));
        s.mode = SymMode::Horizontal;
        assert!(close(s.copies()[0].apply((80.0, 10.0)), (80.0, 90.0)));
        s.mode = SymMode::Both;
        let both: Vec<_> = s.copies().iter().map(|m| m.apply((80.0, 10.0))).collect();
        assert_eq!(both.len(), 3);
        for want in [(120.0, 10.0), (80.0, 90.0), (120.0, 90.0)] {
            assert!(both.iter().any(|p| close(*p, want)), "{want:?} in {both:?}");
        }
        s.mode = SymMode::Radial;
        s.axes = 4;
        let r: Vec<_> = s.copies().iter().map(|m| m.apply((100.0, 0.0))).collect();
        assert_eq!(r.len(), 3);
        for want in [(150.0, 50.0), (100.0, 100.0), (50.0, 50.0)] {
            assert!(r.iter().any(|p| close(*p, want)), "{want:?} in {r:?}");
        }
        s.mirror = true;
        assert_eq!(s.copies().len(), 7);
        // Every copy keeps distances to the centre.
        for m in s.copies() {
            let p = m.apply((130.0, 20.0));
            let d = (p.0 - 100.0).hypot(p.1 - 50.0);
            assert!((d - 30.0f32.hypot(30.0)).abs() < 1e-3);
        }
    }

    #[test]
    fn axes_are_limited_and_off_has_no_copies() {
        let s = Symmetry {
            mode: SymMode::Radial,
            axes: 99,
            ..Symmetry::default()
        };
        assert_eq!(s.copies().len(), (MAX_AXES - 1) as usize);
        let s = Symmetry { axes: 0, ..s };
        assert_eq!(s.copies().len(), (MIN_AXES - 1) as usize);
        assert!(Symmetry::default().copies().is_empty());
        assert_eq!(
            Symmetry {
                mode: SymMode::Both,
                ..Symmetry::default()
            }
            .axis_lines(10.0)
            .len(),
            2
        );
    }

    #[test]
    fn copies_follow_a_moved_layer() {
        let s = Symmetry {
            mode: SymMode::Vertical,
            centre: (100.0, 0.0),
            ..Symmetry::default()
        };
        // The layer sits 30 px to the right on the canvas.
        let t = Transform::translate(30.0, 0.0);
        let m = copies_in_layer(&s.copies(), t)[0];
        // Layer x 40 = canvas 70, mirrored to canvas 130 = layer 100.
        assert!(close(m.apply((40.0, 5.0)), (100.0, 5.0)));
    }
}
