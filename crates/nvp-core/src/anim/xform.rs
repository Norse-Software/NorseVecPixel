//! A layer's transform split into the channels people animate: anchor point, position, scale,
//! rotation and skew.
//!
//! The channels describe a map from the layer's CONTENT space (its pixel grid, or for a shape
//! layer the shape's own coordinates, which do not move when the shape is drawn again) to its
//! parent: `content -> parent = T(position) * R(rotation) * K(skew) * S(scale) * T(-anchor)`,
//! where K slants x by tan(skew) * y. So the anchor is the point of the content that sits at
//! the position, and turning and scaling happen around it.

use crate::document::Document;
use crate::layer::LayerId;
use crate::transform::Transform;

/// The transform channels of one layer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct XfParts {
    pub anchor: [f64; 2],
    pub position: [f64; 2],
    /// 1 = 100 %; negative = mirrored.
    pub scale: [f64; 2],
    /// Degrees, clockwise on screen.
    pub rotation: f64,
    /// Degrees of horizontal slant.
    pub skew: f64,
}

impl Default for XfParts {
    fn default() -> Self {
        XfParts {
            anchor: [0.0; 2],
            position: [0.0; 2],
            scale: [1.0; 2],
            rotation: 0.0,
            skew: 0.0,
        }
    }
}

/// Smallest scale kept (a zero scale would make the map impossible to undo).
const MIN_SCALE: f64 = 1e-4;

fn fin(x: f64, or: f64) -> f64 {
    if x.is_finite() {
        x.clamp(-1e7, 1e7)
    } else {
        or
    }
}

impl XfParts {
    /// The channels made safe (finite, scales not zero, skew under 89 degrees).
    pub fn cleaned(self) -> XfParts {
        let sc = |s: f64| {
            let s = fin(s, 1.0);
            if s.abs() < MIN_SCALE {
                MIN_SCALE.copysign(if s == 0.0 { 1.0 } else { s })
            } else {
                s
            }
        };
        XfParts {
            anchor: self.anchor.map(|v| fin(v, 0.0)),
            position: self.position.map(|v| fin(v, 0.0)),
            scale: self.scale.map(sc),
            rotation: fin(self.rotation, 0.0),
            skew: fin(self.skew, 0.0).clamp(-89.0, 89.0),
        }
    }

    /// The map from content space to the parent.
    pub fn compose(&self) -> Transform {
        let p = self.cleaned();
        let (s, c) = p.rotation.to_radians().sin_cos();
        let t = p.skew.to_radians().tan();
        let (sx, sy) = (p.scale[0], p.scale[1]);
        let a = c * sx;
        let b = s * sx;
        let cc = c * t * sy - s * sy;
        let d = s * t * sy + c * sy;
        let (ax, ay) = (p.anchor[0], p.anchor[1]);
        let tx = p.position[0] - (a * ax + cc * ay);
        let ty = p.position[1] - (b * ax + d * ay);
        Transform {
            a: a as f32,
            b: b as f32,
            c: cc as f32,
            d: d as f32,
            tx: tx as f32,
            ty: ty as f32,
        }
    }

    /// The channels of map `m` with the given anchor (the inverse of `compose`).
    pub fn decompose(m: Transform, anchor: [f64; 2]) -> XfParts {
        let (a, b, c, d) = (m.a as f64, m.b as f64, m.c as f64, m.d as f64);
        let sx = a.hypot(b);
        let rot = if sx > 1e-12 { b.atan2(a) } else { 0.0 };
        let (s, co) = rot.sin_cos();
        let vx = co * c + s * d;
        let vy = -s * c + co * d;
        let skew = if vy.abs() > 1e-12 {
            (vx / vy).atan().to_degrees()
        } else {
            0.0
        };
        let px = a * anchor[0] + c * anchor[1] + m.tx as f64;
        let py = b * anchor[0] + d * anchor[1] + m.ty as f64;
        XfParts {
            anchor,
            position: [px, py],
            scale: [sx, vy],
            rotation: rot.to_degrees(),
            skew,
        }
        .cleaned()
    }
}

/// Where a layer's content space starts in its pixel grid: the shape's origin for a shape layer
/// (its pixels are drawn again with a new origin when the shape grows), else the grid itself.
pub fn content_origin(doc: &Document, id: LayerId) -> [f64; 2] {
    doc.vector(id)
        .map_or([0.0; 2], |v| [v.origin.0 as f64, v.origin.1 as f64])
}

/// The map from content space to the parent for a layer whose pixel grid is placed by `layer_t`.
pub fn content_transform(doc: &Document, id: LayerId, layer_t: Transform) -> Transform {
    let o = content_origin(doc, id);
    Transform::translate(-o[0] as f32, -o[1] as f32).then(layer_t)
}

/// The layer transform (pixel grid -> parent) for content map `m`.
pub fn layer_transform(doc: &Document, id: LayerId, m: Transform) -> Transform {
    let o = content_origin(doc, id);
    Transform::translate(o[0] as f32, o[1] as f32).then(m)
}

/// The anchor a layer gets when its transform is first animated: the middle of what it shows
/// (in content space), or the corner for a layer with nothing in it.
pub fn default_anchor(doc: &Document, id: LayerId) -> [f64; 2] {
    let o = content_origin(doc, id);
    if let Some(img) = doc.pixels(id)
        && let Some((x0, y0, x1, y1)) = img.content_bounds()
    {
        return [
            (x0 as f64 + x1 as f64) / 2.0 + o[0],
            (y0 as f64 + y1 as f64) / 2.0 + o[1],
        ];
    }
    o
}

/// The channels a layer shows now, with `anchor` (content space).
pub fn current_parts(doc: &Document, id: LayerId, anchor: [f64; 2]) -> Option<XfParts> {
    let t = doc.layer(id)?.transform;
    Some(XfParts::decompose(content_transform(doc, id, t), anchor))
}
