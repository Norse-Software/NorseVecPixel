//! 2D affine transforms for layers: move, scale, rotate, flip, shear.
//!
//! A transform maps a point of the layer's own pixel grid to its parent (the canvas, or the
//! group the layer is in): `x' = a*x + c*y + tx`, `y' = b*x + d*y + ty`. Positive rotation
//! turns clockwise on screen (the y axis points down).

/// Largest absolute value accepted for any entry when loading from a file.
const LIMIT: f32 = 1.0e6;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transform {
    pub a: f32,
    pub b: f32,
    pub c: f32,
    pub d: f32,
    pub tx: f32,
    pub ty: f32,
}

impl Default for Transform {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Transform {
    pub const IDENTITY: Transform = Transform {
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 1.0,
        tx: 0.0,
        ty: 0.0,
    };

    pub fn translate(tx: f32, ty: f32) -> Self {
        Self {
            tx,
            ty,
            ..Self::IDENTITY
        }
    }

    /// Scale by (`sx`, `sy`) around the point `pivot`.
    pub fn scale_about(sx: f32, sy: f32, pivot: (f32, f32)) -> Self {
        Self {
            a: sx,
            b: 0.0,
            c: 0.0,
            d: sy,
            tx: pivot.0 - sx * pivot.0,
            ty: pivot.1 - sy * pivot.1,
        }
    }

    /// Rotate clockwise by `degrees` around the point `pivot`.
    pub fn rotate_about(degrees: f32, pivot: (f32, f32)) -> Self {
        let (s, c) = degrees.to_radians().sin_cos();
        Self {
            a: c,
            b: s,
            c: -s,
            d: c,
            tx: pivot.0 - (c * pivot.0 - s * pivot.1),
            ty: pivot.1 - (s * pivot.0 + c * pivot.1),
        }
    }

    /// The transform that applies `self` first and `next` second.
    pub fn then(self, next: Transform) -> Transform {
        Transform {
            a: next.a * self.a + next.c * self.b,
            b: next.b * self.a + next.d * self.b,
            c: next.a * self.c + next.c * self.d,
            d: next.b * self.c + next.d * self.d,
            tx: next.a * self.tx + next.c * self.ty + next.tx,
            ty: next.b * self.tx + next.d * self.ty + next.ty,
        }
    }

    pub fn apply(self, p: (f32, f32)) -> (f32, f32) {
        (
            self.a * p.0 + self.c * p.1 + self.tx,
            self.b * p.0 + self.d * p.1 + self.ty,
        )
    }

    pub fn determinant(self) -> f32 {
        self.a * self.d - self.b * self.c
    }

    /// The transform that undoes this one; `None` if it flattens the layer to a line or point.
    pub fn inverse(self) -> Option<Transform> {
        let det = self.determinant();
        if !det.is_finite() || det.abs() < 1e-9 {
            return None;
        }
        let (a, b, c, d) = (self.d / det, -self.b / det, -self.c / det, self.a / det);
        Some(Transform {
            a,
            b,
            c,
            d,
            tx: -(a * self.tx + c * self.ty),
            ty: -(b * self.tx + d * self.ty),
        })
    }

    pub fn is_identity(self) -> bool {
        self == Self::IDENTITY
    }

    /// `Some((dx, dy))` if this is a plain move by whole pixels: such layers are drawn without
    /// any resampling, pixel for pixel.
    pub fn integer_translation(self) -> Option<(i32, i32)> {
        let whole = |v: f32| v.fract() == 0.0 && v.abs() < 1.0e9;
        (self.a == 1.0
            && self.b == 0.0
            && self.c == 0.0
            && self.d == 1.0
            && whole(self.tx)
            && whole(self.ty))
        .then_some((self.tx as i32, self.ty as i32))
    }

    /// Rotation in degrees (clockwise) of the x axis.
    pub fn rotation_degrees(self) -> f32 {
        self.b.atan2(self.a).to_degrees()
    }

    /// How much the x axis is stretched, and how much the y axis (negative if flipped).
    pub fn scale(self) -> (f32, f32) {
        let sx = self.a.hypot(self.b);
        let sy = if sx > 0.0 {
            self.determinant() / sx
        } else {
            0.0
        };
        (sx, sy)
    }

    /// The six numbers, for saving: `[a, b, c, d, tx, ty]`.
    pub fn params(self) -> [f32; 6] {
        [self.a, self.b, self.c, self.d, self.tx, self.ty]
    }

    /// Rebuilds a transform from saved numbers. `None` if they are not finite, absurdly big, or
    /// describe a transform that cannot be undone.
    pub fn from_params(p: &[f32]) -> Option<Transform> {
        let [a, b, c, d, tx, ty]: [f32; 6] = p.try_into().ok()?;
        let t = Transform { a, b, c, d, tx, ty };
        t.params()
            .iter()
            .all(|v| v.is_finite() && v.abs() <= LIMIT)
            .then_some(t)?;
        t.inverse().map(|_| t)
    }
}

/// An axis-aligned rectangle, `x0 < x1`, `y0 < y1`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl Rect {
    pub fn width(self) -> f32 {
        self.x1 - self.x0
    }

    pub fn height(self) -> f32 {
        self.y1 - self.y0
    }

    pub fn center(self) -> (f32, f32) {
        ((self.x0 + self.x1) / 2.0, (self.y0 + self.y1) / 2.0)
    }

    /// The four corners, clockwise from the top left.
    pub fn corners(self) -> [(f32, f32); 4] {
        [
            (self.x0, self.y0),
            (self.x1, self.y0),
            (self.x1, self.y1),
            (self.x0, self.y1),
        ]
    }

    pub fn union(self, other: Rect) -> Rect {
        Rect {
            x0: self.x0.min(other.x0),
            y0: self.y0.min(other.y0),
            x1: self.x1.max(other.x1),
            y1: self.y1.max(other.y1),
        }
    }

    /// The smallest axis-aligned rectangle containing `self` after `t`.
    pub fn transformed_bounds(self, t: Transform) -> Rect {
        let pts = self.corners().map(|p| t.apply(p));
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for (x, y) in pts {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
        Rect { x0, y0, x1, y1 }
    }
}

/// Edits to a layer's transform as the numeric Transform panel presents them, all expressed in
/// canvas terms for a layer whose content occupies `content` (in the layer's own pixels) and
/// whose parent-space transform is `t`.
pub mod edit {
    use super::{Rect, Transform};

    /// Top-left of the transformed content's bounding box in the parent space.
    pub fn position(t: Transform, content: Rect) -> (f32, f32) {
        let b = content.transformed_bounds(t);
        (b.x0, b.y0)
    }

    /// Size of the content after scaling, before any rotation: (width, height).
    pub fn size(t: Transform, content: Rect) -> (f32, f32) {
        let (sx, sy) = t.scale();
        (content.width() * sx, content.height() * sy.abs())
    }

    /// Moves the transformed bounding box so its top-left is at `(x, y)`.
    pub fn with_position(t: Transform, content: Rect, x: f32, y: f32) -> Transform {
        let (cx, cy) = position(t, content);
        t.then(Transform::translate(x - cx, y - cy))
    }

    /// Sets the unrotated size, keeping the content's centre where it is. A zero or negative
    /// target is ignored.
    pub fn with_size(t: Transform, content: Rect, width: f32, height: f32) -> Transform {
        let (w, h) = size(t, content);
        if width <= 0.0 || height <= 0.0 || w <= 0.0 || h <= 0.0 {
            return t;
        }
        let center = t.apply(content.center());
        // Scale along the layer's own axes: undo the placement, scale, redo it.
        let local = Transform::scale_about(width / w, height / h, content.center());
        let moved = local.then(t);
        let new_center = moved.apply(content.center());
        moved.then(Transform::translate(
            center.0 - new_center.0,
            center.1 - new_center.1,
        ))
    }

    /// Sets the rotation to `degrees`, keeping the centre of the content in place.
    pub fn with_rotation(t: Transform, content: Rect, degrees: f32) -> Transform {
        let center = t.apply(content.center());
        let delta = degrees - t.rotation_degrees();
        t.then(Transform::rotate_about(delta, center))
    }

    /// Mirrors the content left-right (`horizontal`) or top-bottom, around its centre.
    pub fn flipped(t: Transform, content: Rect, horizontal: bool) -> Transform {
        let (cx, cy) = content.center();
        let flip = if horizontal {
            Transform::scale_about(-1.0, 1.0, (cx, cy))
        } else {
            Transform::scale_about(1.0, -1.0, (cx, cy))
        };
        flip.then(t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: (f32, f32), b: (f32, f32)) -> bool {
        (a.0 - b.0).abs() < 1e-3 && (a.1 - b.1).abs() < 1e-3
    }

    #[test]
    fn identity_translation_and_composition_order() {
        assert_eq!(Transform::IDENTITY.apply((3.0, 4.0)), (3.0, 4.0));
        let t = Transform::translate(10.0, -5.0);
        assert_eq!(t.apply((1.0, 2.0)), (11.0, -3.0));
        assert_eq!(t.integer_translation(), Some((10, -5)));
        assert_eq!(Transform::translate(0.5, 0.0).integer_translation(), None);
        assert_eq!(
            Transform::scale_about(2.0, 1.0, (0.0, 0.0)).integer_translation(),
            None
        );
        // `then` applies the left one first.
        let scale = Transform::scale_about(2.0, 2.0, (0.0, 0.0));
        assert_eq!(scale.then(t).apply((1.0, 1.0)), (12.0, -3.0));
        assert_eq!(t.then(scale).apply((1.0, 1.0)), (22.0, -8.0));
    }

    #[test]
    fn rotation_is_clockwise_on_screen_and_around_the_pivot() {
        // The point to the right of the pivot moves below it (y points down).
        let r = Transform::rotate_about(90.0, (10.0, 10.0));
        assert!(
            close(r.apply((20.0, 10.0)), (10.0, 20.0)),
            "{:?}",
            r.apply((20.0, 10.0))
        );
        assert!(
            close(r.apply((10.0, 10.0)), (10.0, 10.0)),
            "the pivot stays"
        );
        assert!((r.rotation_degrees() - 90.0).abs() < 1e-3);
        let s = Transform::scale_about(3.0, 0.5, (4.0, 4.0));
        assert!(close(s.apply((4.0, 4.0)), (4.0, 4.0)));
        assert!(close(s.apply((5.0, 6.0)), (7.0, 5.0)));
    }

    #[test]
    fn inverse_undoes_the_transform_and_degenerate_ones_have_none() {
        let t = Transform::rotate_about(33.0, (5.0, 7.0))
            .then(Transform::scale_about(1.7, 0.6, (1.0, 2.0)))
            .then(Transform::translate(-8.0, 12.0));
        let inv = t.inverse().expect("invertible");
        for p in [(0.0, 0.0), (100.0, -40.0), (3.5, 9.25)] {
            assert!(close(inv.apply(t.apply(p)), p), "{p:?}");
            assert!(close(t.apply(inv.apply(p)), p), "{p:?}");
        }
        assert!(
            Transform::scale_about(0.0, 1.0, (0.0, 0.0))
                .inverse()
                .is_none()
        );
        assert!(
            Transform {
                a: f32::NAN,
                ..Transform::IDENTITY
            }
            .inverse()
            .is_none()
        );
        assert!(
            Transform {
                a: 1.0,
                b: 2.0,
                c: 2.0,
                d: 4.0,
                tx: 0.0,
                ty: 0.0
            }
            .inverse()
            .is_none()
        );
    }

    #[test]
    fn params_round_trip_and_hostile_values_are_refused() {
        let t = Transform::rotate_about(12.0, (3.0, 3.0)).then(Transform::translate(5.0, 6.0));
        assert_eq!(Transform::from_params(&t.params()), Some(t));
        assert_eq!(Transform::from_params(&[1.0, 0.0]), None, "wrong count");
        assert_eq!(
            Transform::from_params(&[f32::NAN, 0.0, 0.0, 1.0, 0.0, 0.0]),
            None
        );
        assert_eq!(
            Transform::from_params(&[1e9, 0.0, 0.0, 1.0, 0.0, 0.0]),
            None
        );
        assert_eq!(
            Transform::from_params(&[0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
            None,
            "not invertible"
        );
    }

    #[test]
    fn bounds_of_a_rotated_rectangle() {
        let r = Rect {
            x0: 0.0,
            y0: 0.0,
            x1: 10.0,
            y1: 4.0,
        };
        let b = r.transformed_bounds(Transform::rotate_about(90.0, r.center()));
        assert!(
            (b.width() - 4.0).abs() < 1e-3 && (b.height() - 10.0).abs() < 1e-3,
            "{b:?}"
        );
        assert!(close(b.center(), r.center()));
        let u = r.union(Rect {
            x0: -2.0,
            y0: 1.0,
            x1: 3.0,
            y1: 9.0,
        });
        assert_eq!(
            u,
            Rect {
                x0: -2.0,
                y0: 0.0,
                x1: 10.0,
                y1: 9.0
            }
        );
    }

    #[test]
    fn panel_style_edits() {
        let content = Rect {
            x0: 10.0,
            y0: 20.0,
            x1: 110.0,
            y1: 70.0,
        }; // 100 x 50
        let t = Transform::IDENTITY;
        assert_eq!(edit::position(t, content), (10.0, 20.0));
        assert_eq!(edit::size(t, content), (100.0, 50.0));

        // Move so the top-left lands on (0, 0).
        let moved = edit::with_position(t, content, 0.0, 0.0);
        assert!(close(edit::position(moved, content), (0.0, 0.0)));
        assert_eq!(moved.integer_translation(), Some((-10, -20)));

        // Resize to 200 x 25 around the centre.
        let resized = edit::with_size(t, content, 200.0, 25.0);
        assert!(close(edit::size(resized, content), (200.0, 25.0)));
        assert!(
            close(resized.apply(content.center()), content.center()),
            "centre stays"
        );

        // Rotating by 90 degrees keeps the centre and swaps the bounding box.
        let rotated = edit::with_rotation(t, content, 90.0);
        assert!((rotated.rotation_degrees() - 90.0).abs() < 1e-2);
        assert!(close(rotated.apply(content.center()), content.center()));
        let b = content.transformed_bounds(rotated);
        assert!((b.width() - 50.0).abs() < 1e-2 && (b.height() - 100.0).abs() < 1e-2);
        // Setting it again changes nothing.
        let again = edit::with_rotation(rotated, content, 90.0);
        assert!(close(again.apply((0.0, 0.0)), rotated.apply((0.0, 0.0))));

        // Flipping mirrors around the centre and twice is the identity.
        let flipped = edit::flipped(t, content, true);
        assert!(close(flipped.apply((10.0, 30.0)), (110.0, 30.0)));
        let twice = edit::flipped(flipped, content, true);
        assert!(close(twice.apply((12.0, 33.0)), (12.0, 33.0)));
        assert!(
            edit::flipped(t, content, false).scale().1 < 0.0,
            "vertical flip gives a negative y scale"
        );

        // Impossible sizes are ignored.
        assert_eq!(edit::with_size(t, content, 0.0, 10.0), t);
        assert_eq!(edit::with_size(t, content, -5.0, 10.0), t);
    }
}
