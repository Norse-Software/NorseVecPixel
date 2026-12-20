//! Puppets and bones in a `.nvp` (see `nvp_core::rig`). Both are optional fields of a layer
//! record; older programs ignore them. The bent mesh (a triangle warp) is not stored: it is
//! worked out again from the puppet when the file is opened. Damaged records are left out, the
//! layer still opens.

use std::sync::Arc;

use nvp_core::rig::{Bone, Ik, Puppet, PuppetPin, Skin};
use nvp_core::{LayerId, Transform};
use serde::{Deserialize, Serialize};

/// One pin: id, rest point, pulled-to point, stiffness, radius, bone (layer id and its place
/// when bound).
type PinRec = (u16, [f32; 2], [f32; 2], f32, f32, Option<(u32, [f32; 6])>);

/// Skin: bones, their places when bound, then four (bone index, weight) per mesh point.
type SkinRec = (Vec<u32>, Vec<[f32; 6]>, Vec<(u16, f32)>);

#[derive(Serialize, Deserialize)]
pub(super) struct PuppetRec {
    src: [i32; 4],
    cell: u32,
    /// x, y pairs.
    rest: Vec<f32>,
    /// Three point numbers per triangle.
    tris: Vec<u32>,
    #[serde(default)]
    pins: Vec<PinRec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    skin: Option<SkinRec>,
    #[serde(default)]
    bind_layer: Option<[f32; 6]>,
}

fn tf(p: &[f32; 6]) -> Option<Transform> {
    Transform::from_params(p).filter(|t| t.inverse().is_some())
}

impl PuppetRec {
    pub(super) fn of(p: &Puppet) -> PuppetRec {
        PuppetRec {
            src: p.src,
            cell: p.cell,
            rest: p.rest.iter().flatten().copied().collect(),
            tris: p.tris.iter().flatten().copied().collect(),
            pins: p
                .pins
                .iter()
                .map(|q| {
                    (
                        q.id,
                        q.rest,
                        q.pos,
                        q.stiffness,
                        q.radius,
                        q.bone.map(|(b, t)| (b.0, t.params())),
                    )
                })
                .collect(),
            skin: p.skin.as_ref().map(|s| {
                (
                    s.bones.iter().map(|b| b.0).collect(),
                    s.bind.iter().map(|t| t.params()).collect(),
                    s.weights.iter().flatten().copied().collect(),
                )
            }),
            bind_layer: (!p.bind_layer.is_identity()).then(|| p.bind_layer.params()),
        }
    }

    /// The puppet, made safe; `None` when it cannot be used.
    pub(super) fn to_puppet(&self) -> Option<Puppet> {
        if !self.rest.len().is_multiple_of(2) || !self.tris.len().is_multiple_of(3) {
            return None;
        }
        if self.rest.len() / 2 > nvp_core::warp::MAX_TRIANGLE_POINTS
            || self.tris.len() / 3 > nvp_core::rig::MAX_PUPPET_TRIANGLES
        {
            return None;
        }
        // Start from a tiny valid mesh and fill it in, so every field goes through `sanitize`.
        let mut p = Puppet::build([0, 0, 1, 1], 2, |_, _| 255)?;
        p.src = self.src;
        p.cell = self.cell;
        p.rest = Arc::new(
            self.rest
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| [c[0], c[1]])
                .collect(),
        );
        p.tris = Arc::new(
            self.tris
                .as_chunks::<3>()
                .0
                .iter()
                .map(|c| [c[0], c[1], c[2]])
                .collect(),
        );
        p.pins = self
            .pins
            .iter()
            .take(nvp_core::rig::MAX_PINS)
            .map(|&(id, rest, pos, stiffness, radius, bone)| PuppetPin {
                id,
                rest,
                pos,
                stiffness,
                radius,
                bone: bone.and_then(|(b, t)| Some((LayerId(b), tf(&t)?))),
            })
            .collect();
        p.skin = self.skin.as_ref().and_then(|(bones, bind, w)| {
            if w.len() != 4 * (self.rest.len() / 2) {
                return None;
            }
            Some(Skin {
                bones: bones.iter().map(|&b| LayerId(b)).collect(),
                bind: bind.iter().map(tf).collect::<Option<Vec<_>>>()?,
                weights: w
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|c| [c[0], c[1], c[2], c[3]])
                    .collect(),
            })
        });
        p.bind_layer = self
            .bind_layer
            .as_ref()
            .and_then(tf)
            .unwrap_or(Transform::IDENTITY);
        p.sanitize().then_some(p)
    }
}

/// A bone: length, and IK as target, bend, on.
#[derive(Serialize, Deserialize)]
pub(super) struct BoneRec {
    length: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ik: Option<([f32; 2], bool, bool)>,
}

impl BoneRec {
    pub(super) fn of(b: &Bone) -> BoneRec {
        BoneRec {
            length: b.length,
            ik: b.ik.map(|i| (i.target, i.bend, i.enabled)),
        }
    }

    pub(super) fn to_bone(&self) -> Bone {
        Bone {
            length: self.length,
            ik: self.ik.map(|(target, bend, enabled)| Ik {
                target,
                bend,
                enabled,
            }),
        }
        .cleaned()
    }
}

#[cfg(test)]
mod tests {
    use nvp_core::rig::{Bone, Ik, Puppet, PuppetPin};
    use nvp_core::{Document, LayerKind, Transform};

    fn rigged() -> (Document, nvp_core::LayerId, nvp_core::LayerId) {
        let mut d = Document::new(120, 80, 72.0);
        let up = d.add_layer(None, "upper", LayerKind::Group).unwrap();
        d.layer_mut(up).unwrap().transform = Transform::translate(10.0, 40.0);
        d.set_bone(up, Some(Bone::new(40.0))).unwrap();
        let low = d.add_layer(Some(up), "lower", LayerKind::Group).unwrap();
        d.layer_mut(low).unwrap().transform = Transform::translate(40.0, 0.0);
        let mut b = Bone::new(40.0);
        b.ik = Some(Ik {
            target: [70.0, 60.0],
            bend: false,
            enabled: true,
        });
        d.set_bone(low, Some(b)).unwrap();
        let id = d.add_layer(None, "art", LayerKind::Pixel).unwrap();
        d.pixels_mut(id)
            .unwrap()
            .fill_rect(10, 10, 80, 50, [10, 200, 30, 255]);
        let img = d.pixels(id).unwrap().clone();
        let mut p = Puppet::build([10, 10, 80, 50], 10, |x, y| {
            if x < 0 || y < 0 || x >= 120 || y >= 80 {
                0
            } else {
                img.pixel(x as u32, y as u32)[3]
            }
        })
        .unwrap();
        let mut a = PuppetPin::new(0, [12.0, 12.0]);
        a.pos = [20.0, 5.0];
        a.stiffness = 3.0;
        p.pins.push(a);
        let mut b = PuppetPin::new(7, [80.0, 50.0]);
        b.bone = Some((low, d.effective_transform(low)));
        p.pins.push(b);
        d.set_puppet(id, Some(p)).unwrap();
        (d, id, low)
    }

    #[test]
    fn puppets_and_bones_survive_a_save_and_the_mesh_is_worked_out_again() {
        let (d, id, low) = rigged();
        let bytes = super::super::to_bytes_with(&d, &[]).unwrap();
        let back = super::super::load_bytes(&bytes).unwrap();
        assert_eq!(back.puppet(id), d.puppet(id));
        assert_eq!(back.bone(low), d.bone(low));
        assert_eq!(
            back.warp(id),
            d.warp(id),
            "the bent mesh is the same after loading"
        );
        assert_eq!(
            back.effective_transform(low),
            d.effective_transform(low),
            "IK turned the bones the same way"
        );
    }

    #[test]
    fn hostile_rig_records_are_left_out_and_the_document_opens() {
        let mut rec = super::PuppetRec::of(rigged().0.puppet(rigged().1).unwrap());
        rec.tris.push(999_999);
        rec.tris.push(0);
        rec.tris.push(1);
        assert!(rec.to_puppet().is_none(), "a triangle out of range");
        let mut rec = super::PuppetRec::of(rigged().0.puppet(rigged().1).unwrap());
        rec.rest.pop();
        assert!(rec.to_puppet().is_none(), "half a point");
        let mut rec = super::PuppetRec::of(rigged().0.puppet(rigged().1).unwrap());
        rec.rest[0] = f32::NAN;
        rec.pins[0].3 = f32::INFINITY;
        if let Some(p) = rec.to_puppet() {
            assert!(p.rest.iter().flatten().all(|v| v.is_finite()));
            assert!(p.pins.iter().all(|q| q.stiffness.is_finite()));
        }
        let bone = super::BoneRec {
            length: f32::NAN,
            ik: Some(([f32::INFINITY, 1.0], true, true)),
        };
        let b = bone.to_bone();
        assert!(b.length.is_finite());
        assert!(b.ik.is_none_or(|i| i.target.iter().all(|v| v.is_finite())));
        // Bytes flipped anywhere in the file: no panic.
        let (d, _, _) = rigged();
        let bytes = super::super::to_bytes_with(&d, &[]).unwrap();
        for i in (0..bytes.len()).step_by(97) {
            let mut b = bytes.clone();
            b[i] ^= 0x5a;
            let _ = super::super::load_bytes(&b);
        }
    }
}
